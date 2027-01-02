//! Server settings, stored in `settings.json` as the changes from the UI's defaults.
//! `server.updateSettings` patches are a deep merge, where a
//! few keys replace whole or merge entry by entry; the keys that are operations are in
//! [`settings_ops`]. Secrets never reach the file or the UI (see [`secrets`]).

use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use serde_json::{Map, Value, json};
use tokio::sync::broadcast;

use crate::defaults::DEFAULTS;
use crate::paths::write_atomically;
use crate::secrets::{self, Secrets};
use crate::settings_ops::{self, Ops};

pub type Object = Map<String, Value>;

/// Keys whose patched value replaces the stored one whole instead of merging into it.
const REPLACED: [&str; 9] = [
    "providerInstances",
    "defaultSidebarRowLayout",
    "defaultModelSelection",
    "fallbackModelSelection",
    "defaultProjectScripts",
    "disabledSkills",
    "sourceControlWriterModelSelection",
    "reviewGuideModelSelection",
    "speechPostProcessingModelSelection",
];

/// Maps merged entry by entry, where a `null` entry removes it.
const BY_ENTRY: [&str; 6] = ["usageLimitSources", "textGenerators", "secretProviders", "usagePriceOverrides", "usageModelAliases", "mcpServers"];

pub struct Settings {
    path: PathBuf,
    sparse: Mutex<Arc<Object>>,
    secrets: Secrets,
    /// The stored (sparse) settings after each change.
    /// Whether Echo is among the agents (see [`crate::Options::echo`]).
    echo: bool,
    pub changes: broadcast::Sender<Arc<Object>>,
}

impl Settings {
    /// Reads the file. One that does not parse leaves every setting at its default and stays on
    /// disk for the user to repair.
    pub fn load(path: PathBuf, echo: bool) -> Self {
        let sparse = match std::fs::read_to_string(&path) {
            Ok(text) => match serde_json::from_str::<Value>(&text) {
                Ok(Value::Object(stored)) => stored,
                _ => {
                    eprintln!("[server] {} is not a JSON object; using default settings", path.display());
                    Object::new()
                }
            },
            Err(_) => Object::new(),
        };
        let secrets = Secrets::load(path.with_file_name("secrets.json"));
        Self { path, secrets, echo, sparse: Mutex::new(Arc::new(with_builtin(sparse, echo))), changes: broadcast::channel(16).0 }
    }

    pub fn sparse(&self) -> Arc<Object> {
        Arc::clone(&self.sparse.lock().unwrap())
    }

    pub fn full(&self) -> Object {
        hydrate(&self.sparse())
    }

    /// Applies `patch`, then `mutation` of the provider instances (null for none), saves, and
    /// returns the full settings.
    pub fn update(&self, patch: &Object, mutation: &Value) -> Result<Object, Value> {
        self.change(&mut self.sparse.lock().unwrap(), patch, mutation)
    }

    /// Changes the settings a project has of its own: `change` gets what is stored and returns
    /// what is to be, null for none.
    pub fn update_project(&self, project_id: &str, change: impl FnOnce(Object) -> Value) -> Result<(), Value> {
        // Held from the read to the write, so that two changes do not undo each other.
        let mut stored = self.sparse.lock().unwrap();
        let own = stored.get("projectSettingsOverrides").and_then(|all| all[project_id].as_object()).cloned().unwrap_or_default();
        let next = change(own.clone());
        if next == Value::Object(own.clone()) || (next.is_null() && own.is_empty()) {
            return Ok(());
        }
        let patch = Object::from_iter([("projectSettingsOverrides".to_owned(), json!({ project_id: next }))]);
        self.change(&mut stored, &patch, &Value::Null).map(drop)
    }

    fn change(&self, stored: &mut Arc<Object>, patch: &Object, mutation: &Value) -> Result<Object, Value> {
        let current = hydrate(stored);
        let mut next = apply_patch(&current, patch).map_err(|cause| self.error("normalize", cause))?;
        if !mutation.is_null() {
            settings_ops::mutate_instance(&mut next, mutation).map_err(|(operation, cause)| {
                let mut error = self.error(operation, cause);
                error["providerInstanceId"] = mutation["instanceId"].clone();
                error
            })?;
            derive_legacy(&mut next);
        }
        secrets::drop_redirected(&current, &mut next);
        let mut sparse = Object::new();
        self.secrets
            .store(&mut next, |next| {
                sparse = with_builtin(strip(next), self.echo);
                let text = format!("{}\n", serde_json::to_string_pretty(&without_builtin(&sparse)).unwrap_or_default());
                write_atomically(&self.path, text.as_bytes()).map_err(|error| error.to_string())
            })
            .map_err(|cause| self.error("write-file", cause))?;
        let sparse = Arc::new(sparse);
        *stored = Arc::clone(&sparse);
        let _ = self.changes.send(Arc::clone(&sparse));
        Ok(hydrate(&sparse))
    }

    /// The environment variables the user set for the agent `instance`, secrets included.
    pub fn instance_environment(&self, id: &str, instance: &Value) -> Vec<(String, String)> {
        let variables = instance["environment"].as_array().into_iter().flatten().filter_map(|variable| {
            let name = variable["name"].as_str()?;
            let value = if variable["valueRedacted"] == true { self.secrets.get(&secrets::variable_key(id, name))? } else { variable["value"].as_str()?.to_owned() };
            Some((name.to_owned(), value))
        });
        variables.collect()
    }

    /// Puts the saved secrets of an MCP server back into its transport.
    pub fn fill_mcp_secrets(&self, owner: &str, name: &str, transport: &mut Value) {
        self.secrets.fill_mcp(owner, name, transport);
    }

    /// The API key saved for the text generator `id`.
    pub fn generator_key(&self, id: &str) -> Option<String> {
        self.secrets.get(&secrets::generator_key(id))
    }

    /// The key saved for the cloud transcription service `provider`.
    pub fn cloud_speech_key(&self, provider: &str) -> Option<String> {
        self.secrets.get(&secrets::cloud_speech_key(provider))
    }

    /// The key saved for the usage limit source `id`.
    pub fn source_key(&self, id: &str) -> Option<String> {
        self.secrets.get(&secrets::source_key(id))
    }

    fn error(&self, operation: &str, cause: String) -> Value {
        json!({ "_tag": "ServerSettingsError", "settingsPath": self.path.to_string_lossy(), "operation": operation, "cause": cause })
    }
}

/// The provider instances the server brings itself (Echo). The UI enables only its own default
/// instances unconfigured, so these are reported as if the user had added them; the file keeps only
/// what the user changed about them.
fn builtin_instances() -> [(&'static str, Value); 1] {
    [(crate::echo::INSTANCE_ID, json!({ "driver": crate::echo::INSTANCE_ID }))]
}

fn with_builtin(mut sparse: Object, echo: bool) -> Object {
    if echo {
        let instances = sparse.entry("providerInstances").or_insert_with(|| json!({}));
        if let Value::Object(instances) = instances {
            for (id, config) in builtin_instances() {
                instances.entry(id).or_insert(config);
            }
        }
    } else if let Some(Value::Object(instances)) = sparse.get_mut("providerInstances") {
        instances.retain(|_, instance| instance["driver"] != crate::echo::INSTANCE_ID);
    }
    // Not among the defaults, but the UI takes a server without it for an older one.
    let mode = settings_ops::compaction_mode(&sparse).to_owned();
    sparse.insert("idleCompaction".into(), json!(mode));
    sparse
}

fn without_builtin(sparse: &Object) -> Object {
    let mut stored = sparse.clone();
    if let Some(Value::Object(instances)) = stored.get_mut("providerInstances") {
        for (id, config) in builtin_instances() {
            if instances.get(id) == Some(&config) {
                instances.remove(id);
            }
        }
        if instances.is_empty() {
            stored.remove("providerInstances");
        }
    }
    if stored.get("idleCompaction") == Some(&json!("onReturn")) {
        stored.remove("idleCompaction");
    }
    stored
}

/// Whether a client compiled the same defaults, so it can take settings as changes from them.
pub fn sparse_wanted(payload: &Value, flag: &str) -> bool {
    payload[flag] == Value::Bool(true) && payload["settingsDefaultsDigest"].as_str() == Some(DEFAULTS.settings.digest.as_str())
}

fn is_nested(key: &str) -> bool {
    DEFAULTS.settings.nested_keys.iter().any(|k| k == key)
}

/// Every setting: the defaults with the stored changes over them.
pub fn hydrate(sparse: &Object) -> Object {
    let mut full = DEFAULTS.settings.defaults.clone();
    for (key, value) in sparse {
        match (full.get_mut(key), value) {
            (Some(Value::Object(fields)), Value::Object(changed)) if is_nested(key) => {
                fields.extend(changed.iter().map(|(k, v)| (k.clone(), v.clone())));
            }
            _ => {
                full.insert(key.clone(), value.clone());
            }
        }
    }
    derive_legacy(&mut full);
    full
}

/// The settings that differ from their defaults; object settings stored field by field keep
/// only their changed fields. The older per-project maps are derived, so never stored.
pub fn strip(full: &Object) -> Object {
    let defaults = &DEFAULTS.settings.defaults;
    let mut sparse = Object::new();
    for (key, value) in full {
        if DEFAULTS.settings.legacy_keys.contains(key) {
            continue;
        }
        let default = defaults.get(key);
        if let (true, Value::Object(fields), Some(Value::Object(default))) = (is_nested(key), value, default) {
            let changed: Object = fields.iter().filter(|(k, v)| default.get(*k) != Some(v)).map(|(k, v)| (k.clone(), v.clone())).collect();
            if !changed.is_empty() {
                sparse.insert(key.clone(), Value::Object(changed));
            }
        } else if default != Some(value) {
            sparse.insert(key.clone(), value.clone());
        }
    }
    sparse
}

/// What a client holding `previous` needs to reach `next`: keys to set and keys back at their
/// default.
pub fn diff(previous: &Object, next: &Object) -> Value {
    let set: Object = next.iter().filter(|(k, v)| previous.get(*k) != Some(v)).map(|(k, v)| (k.clone(), v.clone())).collect();
    let reset: Vec<&String> = previous.keys().filter(|k| !next.contains_key(*k)).collect();
    if reset.is_empty() { json!({ "set": set }) } else { json!({ "set": set, "reset": reset }) }
}

/// Objects merge key by key; anything else, `null` and arrays included, replaces.
fn deep_merge(current: &mut Value, patch: &Value) {
    match (current, patch) {
        (Value::Object(current), Value::Object(patch)) => {
            for (key, value) in patch {
                match current.get_mut(key) {
                    Some(existing) if existing.is_object() && value.is_object() => deep_merge(existing, value),
                    _ => {
                        current.insert(key.clone(), value.clone());
                    }
                }
            }
        }
        (current, patch) => *current = patch.clone(),
    }
}

/// The patched settings, or why the patch cannot be applied.
pub fn apply_patch(current: &Object, patch: &Object) -> Result<Object, String> {
    let mut patch = patch.clone();
    let ops = Ops::take(&mut patch)?;
    translate_legacy(current, &mut patch);
    for key in &DEFAULTS.settings.legacy_keys {
        patch.remove(key);
    }
    let agent_server_off = patch.remove("setAgentMcpServerOff");
    let project_overrides = patch.remove("projectSettingsOverrides");
    let model_preferences = patch.remove("providerModelPreferences");
    let by_entry: Vec<(&str, Value)> = BY_ENTRY.iter().filter_map(|key| patch.remove(*key).map(|v| (*key, v))).collect();

    let mut next = Value::Object(current.clone());
    deep_merge(&mut next, &Value::Object(patch.clone()));
    let Value::Object(mut next) = next else { unreachable!("a merged object stays an object") };

    if let Some(Value::Object(change)) = agent_server_off {
        let name = change.get("name").cloned().unwrap_or(Value::Null);
        let off = change.get("off") == Some(&Value::Bool(true));
        if let Some(Value::Array(disabled)) = next.get_mut("disabledAgentMcpServers") {
            let present = disabled.contains(&name);
            if off && !present {
                disabled.push(name);
            } else if !off && present {
                disabled.retain(|n| n != &name);
            }
        }
    }
    // A `null` keeps what is stored.
    for (key, value) in [("favorites", patch.get("favorites").cloned()), ("providerModelPreferences", model_preferences)] {
        let kept = value.filter(|v| !v.is_null()).or_else(|| current.get(key).cloned()).unwrap_or(Value::Null);
        next.insert(key.into(), kept);
    }
    for key in REPLACED {
        if let Some(value) = patch.get(key) {
            next.insert(key.into(), value.clone());
        }
    }
    if let Some(Value::String(directory)) = patch.get("worktreesDirectory") {
        let previous_directory = current.get("worktreesDirectory").and_then(Value::as_str).unwrap_or_default();
        if directory != previous_directory {
            let mut history: Vec<Value> = current
                .get("previousWorktreesDirectories")
                .and_then(Value::as_array)
                .map(|list| list.iter().filter(|d| d.as_str() != Some(directory)).cloned().collect())
                .unwrap_or_default();
            let known = current.get("previousWorktreesDirectories").and_then(Value::as_array).is_some_and(|l| l.iter().any(|d| d.as_str() == Some(previous_directory)));
            if !previous_directory.is_empty() && !known {
                history.push(Value::String(previous_directory.into()));
            }
            next.insert("previousWorktreesDirectories".into(), Value::Array(history));
        }
    }
    if let Some(Value::Object(entries)) = project_overrides {
        let merged = merge_project_overrides(current.get("projectSettingsOverrides"), &entries);
        next.insert("projectSettingsOverrides".into(), Value::Object(merged));
    }
    for (key, entries) in by_entry {
        let Value::Object(entries) = entries else { continue };
        let mut map = current.get(key).and_then(Value::as_object).cloned().unwrap_or_default();
        for (id, entry) in entries {
            match entry {
                Value::Null => {
                    map.remove(&id);
                }
                // A text generator update applies only to one that exists.
                Value::Object(fields) if key == "textGenerators" && fields.contains_key("update") => {
                    if map.contains_key(&id) {
                        map.insert(id, fields["update"].clone());
                    }
                }
                entry => {
                    map.insert(id, entry);
                }
            }
        }
        next.insert(key.into(), Value::Object(map));
    }
    ops.apply(current, &mut next);
    derive_legacy(&mut next);
    Ok(next)
}

/// The per-project fields the older maps carried, by legacy key.
const LEGACY_FIELDS: [(&str, &str); 3] = [
    ("projectAgentBrowserAccessOverrides", "enableAgentBrowserAccess"),
    ("projectAutoPullOverrides", "defaultAutoPull"),
    ("projectScriptOverrides", "defaultProjectScripts"),
];

/// Sets the older per-project maps from `projectSettingsOverrides`, for clients that read them.
fn derive_legacy(settings: &mut Object) {
    let overrides = settings.get("projectSettingsOverrides").and_then(Value::as_object).cloned().unwrap_or_default();
    for (legacy, field) in LEGACY_FIELDS {
        let map: Object = overrides.iter().filter_map(|(id, entry)| entry.get(field).map(|v| (id.clone(), v.clone()))).collect();
        settings.insert(legacy.into(), Value::Object(map));
    }
}

/// An older client patches the per-project maps; their entries become `projectSettingsOverrides`
/// changes, unless the same patch sets that project's entry itself.
fn translate_legacy(current: &Object, patch: &mut Object) {
    if !LEGACY_FIELDS.iter().any(|(legacy, _)| patch.contains_key(*legacy)) {
        return;
    }
    let stored = current.get("projectSettingsOverrides").and_then(Value::as_object).cloned().unwrap_or_default();
    let mut entries = patch.get("projectSettingsOverrides").and_then(Value::as_object).cloned().unwrap_or_default();
    let canonical: Vec<String> = entries.keys().cloned().collect();
    for (legacy, field) in LEGACY_FIELDS {
        let Some(Value::Object(map)) = patch.get(legacy) else { continue };
        for (project, value) in map {
            if canonical.contains(project) {
                continue;
            }
            let mut entry = match entries.get(project).or_else(|| stored.get(project)) {
                Some(Value::Object(entry)) => entry.clone(),
                _ => Object::new(),
            };
            if value.is_null() {
                entry.remove(field);
            } else {
                entry.insert(field.into(), value.clone());
            }
            let value = if entry.is_empty() { Value::Null } else { Value::Object(entry) };
            entries.insert(project.clone(), value);
        }
    }
    patch.insert("projectSettingsOverrides".into(), Value::Object(entries));
}

/// Each patched project entry replaces the stored one, so cleared fields go away; fields this
/// build does not know and a stored `providerInstances` the patch leaves out are kept. A `null`
/// or emptied entry is removed.
fn merge_project_overrides(current: Option<&Value>, patch: &Object) -> Object {
    let known = |key: &str| DEFAULTS.settings.project_override_keys.iter().any(|k| k == key);
    let mut merged = current.and_then(Value::as_object).cloned().unwrap_or_default();
    for (project, entry) in patch {
        let Value::Object(entry) = entry else {
            merged.remove(project);
            continue;
        };
        let stored = merged.get(project).and_then(Value::as_object).cloned().unwrap_or_default();
        let mut next: Object = stored.iter().filter(|(k, _)| !known(k)).map(|(k, v)| (k.clone(), v.clone())).collect();
        next.extend(entry.iter().filter(|(k, _)| known(k)).map(|(k, v)| (k.clone(), v.clone())));
        if !entry.contains_key("providerInstances") {
            if let Some(instances) = stored.get("providerInstances") {
                next.insert("providerInstances".into(), instances.clone());
            }
        }
        if next.is_empty() {
            merged.remove(project);
        } else {
            merged.insert(project.clone(), Value::Object(next));
        }
    }
    merged
}

#[cfg(test)]
mod tests {
    use super::*;

    fn object(value: Value) -> Object {
        value.as_object().unwrap().clone()
    }

    #[test]
    fn defaults_store_as_nothing_and_changes_round_trip() {
        let defaults = hydrate(&Object::new());
        assert!(strip(&defaults).is_empty());
        let next = apply_patch(&defaults, &object(json!({ "fastWorktreeCheckout": true, "storageCleanup": {} }))).unwrap();
        let sparse = strip(&next);
        assert_eq!(hydrate(&sparse), next);
        // Setting a value back to its default removes it from the stored form.
        let back = apply_patch(&next, &object(json!({ "fastWorktreeCheckout": defaults["fastWorktreeCheckout"] }))).unwrap();
        assert_eq!(strip(&back).get("fastWorktreeCheckout"), None);
    }

    #[test]
    fn nested_settings_keep_only_changed_fields() {
        let key = &"storageCleanup".to_owned();
        assert!(is_nested(key));
        let Some(Value::Object(fields)) = DEFAULTS.settings.defaults.get(key) else { panic!("{key} defaults to an object") };
        let (field, value) = fields.iter().find(|(_, v)| v.is_boolean()).expect("a boolean field");
        let patch = object(json!({ key.clone(): { field.clone(): !value.as_bool().unwrap() } }));
        let next = apply_patch(&hydrate(&Object::new()), &patch).unwrap();
        assert_eq!(strip(&next), patch);
        assert_eq!(next[key].as_object().unwrap().len(), fields.len());
    }

    #[test]
    fn entry_maps_replace_and_remove_entries() {
        let current = apply_patch(&hydrate(&Object::new()), &object(json!({ "mcpServers": { "a": { "x": 1, "y": 2 }, "b": { "x": 3 } } }))).unwrap();
        let next = apply_patch(&current, &object(json!({ "mcpServers": { "a": { "x": 9 }, "b": null } }))).unwrap();
        assert_eq!(next["mcpServers"], json!({ "a": { "x": 9 } }));
    }

    #[test]
    fn project_overrides_replace_entries_and_derive_the_older_maps() {
        let defaults = hydrate(&Object::new());
        let set = apply_patch(&defaults, &object(json!({ "projectSettingsOverrides": { "p1": { "defaultAutoPull": true, "branchNamePrefix": "x" } } }))).unwrap();
        assert_eq!(set["projectAutoPullOverrides"], json!({ "p1": true }));
        let replaced = apply_patch(&set, &object(json!({ "projectSettingsOverrides": { "p1": { "branchNamePrefix": "y" } } }))).unwrap();
        assert_eq!(replaced["projectSettingsOverrides"], json!({ "p1": { "branchNamePrefix": "y" } }));
        assert_eq!(replaced["projectAutoPullOverrides"], json!({}));
        // An older client's map becomes the same change.
        let legacy = apply_patch(&replaced, &object(json!({ "projectAutoPullOverrides": { "p1": false } }))).unwrap();
        assert_eq!(legacy["projectSettingsOverrides"], json!({ "p1": { "branchNamePrefix": "y", "defaultAutoPull": false } }));
        let cleared = apply_patch(&legacy, &object(json!({ "projectSettingsOverrides": { "p1": null } }))).unwrap();
        assert_eq!(cleared["projectSettingsOverrides"], json!({}));
        assert!(strip(&cleared).is_empty());
    }

    #[test]
    fn moving_the_worktrees_folder_remembers_the_old_one() {
        let first = apply_patch(&hydrate(&Object::new()), &object(json!({ "worktreesDirectory": "/a" }))).unwrap();
        let second = apply_patch(&first, &object(json!({ "worktreesDirectory": "/b" }))).unwrap();
        assert_eq!(second["previousWorktreesDirectories"], json!(["/a"]));
        let back = apply_patch(&second, &object(json!({ "worktreesDirectory": "/a" }))).unwrap();
        assert_eq!(back["previousWorktreesDirectories"], json!(["/b"]));
    }

    #[test]
    fn diffs_name_what_changed_and_what_went_back() {
        let previous = object(json!({ "a": 1, "b": 2 }));
        let next = object(json!({ "a": 1, "c": 3 }));
        assert_eq!(diff(&previous, &next), json!({ "set": { "c": 3 }, "reset": ["b"] }));
        assert_eq!(diff(&next, &next), json!({ "set": {} }));
    }

    #[test]
    fn saves_the_changes_and_survives_a_broken_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("settings.json");
        std::fs::write(&path, "{ broken").unwrap();
        let settings = Settings::load(path.clone(), true);
        // Only the built-in Echo instance, which the UI needs to offer it, and the compaction mode.
        assert_eq!(Value::Object((*settings.sparse()).clone()), json!({ "providerInstances": { "echo": { "driver": "echo" } }, "idleCompaction": "onReturn" }));
        let error = settings.update(&object(json!({ "backgroundActivity": 1 })), &Value::Null).unwrap_err();
        assert_eq!(error["operation"], "normalize");
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "{ broken");
        settings.update(&object(json!({ "branchNamePrefix": "zx" })), &Value::Null).unwrap();
        let stored: Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(stored, json!({ "branchNamePrefix": "zx" }));
        // A change the user made to it is kept.
        settings.update(&object(json!({ "providerInstances": { "echo": { "driver": "echo", "enabled": false } } })), &Value::Null).unwrap();
        let stored: Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(stored["providerInstances"], json!({ "echo": { "driver": "echo", "enabled": false } }));
        assert_eq!(Settings::load(path, true).full()["branchNamePrefix"], "zx");
    }
}
