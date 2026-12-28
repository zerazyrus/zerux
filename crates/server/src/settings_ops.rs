//! Patch keys of `server.updateSettings` that are operations rather than values: model lists, the
//! model that writes texts, background activity, idle compaction, worktree cleanup, tool approvals;
//! and `providerInstanceMutation`.

use serde_json::{Map, Value, json};

use crate::background_settings;
use crate::settings::Object;

/// Every key this module takes out of a patch.
const KEYS: [&str; 17] = [
    "textGenerationModelSelection",
    "migrateModelPreferences",
    "setModelFavorites",
    "setModelsHidden",
    "setProviderModelOrder",
    "automaticGitFetchInterval",
    "providerHealthRefreshInterval",
    "backgroundActivityProfile",
    "backgroundActivity",
    "worktreeCleanup",
    "sourceControlHosts",
    "rememberCodexMcpToolApproval",
    "revokeCodexMcpToolApprovals",
    "removeProjectMcpServer",
    "setProjectMcpServer",
    "idleCompaction",
    "compactIdleThreads",
];

const COMPACTION_MODES: [&str; 3] = ["onReturn", "beforeCacheExpires", "off"];

pub struct Ops(Object);

fn is_text(value: &Value) -> bool {
    value.as_str().is_some_and(|text| !text.trim().is_empty())
}

/// The slug of an instance id or a driver.
fn is_slug(text: &str) -> bool {
    text.len() <= 64 && text.starts_with(|c: char| c.is_ascii_alphabetic()) && text.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
}

fn is_variable_name(text: &str) -> bool {
    text.len() <= 128 && text.starts_with(|c: char| c.is_ascii_alphabetic() || c == '_') && text.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
}

fn is_selection(value: &Value) -> bool {
    is_text(&value["instanceId"]) && is_text(&value["model"])
}

fn is_approval(value: &Value) -> bool {
    ["projectId", "instanceId", "tool"].iter().all(|key| is_text(&value[*key])) && matches!(value["server"].as_str(), Some("zerux" | "zerux-direct"))
}

fn is_cleanup(value: &Value) -> bool {
    let rules = &value["rules"];
    let days = |key: &str, least: u64| rules[key].is_null() || rules[key].as_u64().is_some_and(|days| (least..=3650).contains(&days));
    let flags = ["worktreeOnMerge", "worktreeOnDelete", "worktreeUnchanged"];
    match value["mode"].as_str() {
        None => value.is_null(),
        Some("off") => true,
        Some("custom") => {
            days("worktreeAfterDays", 1)
                && days("worktreeSettledAfterDays", 0)
                && flags.iter().all(|flag| rules[*flag].is_null() || rules[*flag].is_boolean())
                && matches!(rules["worktreeKeepWhen"].as_str(), None | Some("any-local-files" | "uncommitted-changes" | "tracked-changes"))
        }
        Some(_) => false,
    }
}

fn is_background(value: &Value) -> bool {
    let profile = |key: &str, custom: bool| match value[key].as_str() {
        None => value[key].is_null(),
        Some("balanced" | "performance" | "battery-saver") => true,
        Some("custom") => custom,
        Some(_) => false,
    };
    value.is_object() && profile("profile", true) && profile("baseProfile", false) && (value["overrides"].is_null() || value["overrides"].is_object())
}

/// Why an instance cannot be stored would refuse it.
pub fn check_instance(id: &str, instance: &Value) -> Result<(), String> {
    if !is_slug(id) {
        return Err(format!("'{id}' is not a provider instance id."));
    }
    if !instance["driver"].as_str().is_some_and(is_slug) {
        return Err(format!("The provider instance '{id}' names no driver."));
    }
    for variable in instance["environment"].as_array().into_iter().flatten() {
        if !variable["name"].as_str().is_some_and(is_variable_name) {
            return Err(format!("'{}' is not an environment variable name.", variable["name"].as_str().unwrap_or_default()));
        }
    }
    Ok(())
}

impl Ops {
    /// Takes the operations out of `patch`, or says which one it does not understand.
    pub fn take(patch: &mut Object) -> Result<Ops, String> {
        let ops: Object = KEYS.iter().filter_map(|key| patch.remove(*key).map(|value| ((*key).to_owned(), value))).collect();
        for (key, value) in &ops {
            let list = |check: fn(&Value) -> bool| value.as_array().is_some_and(|list| list.iter().all(check));
            let valid = match key.as_str() {
                "textGenerationModelSelection" => value.is_object() && ["instanceId", "model"].iter().all(|k| value[*k].is_null() || is_text(&value[*k])),
                "setModelFavorites" => list(|c| is_text(&c["provider"]) && is_text(&c["model"]) && c["favorite"].is_boolean()),
                "setModelsHidden" => list(|c| is_text(&c["provider"]) && is_text(&c["model"]) && c["hidden"].is_boolean()),
                "setProviderModelOrder" => is_text(&value["provider"]) && value["modelOrder"].is_array(),
                "automaticGitFetchInterval" | "providerHealthRefreshInterval" => value.is_u64(),
                "backgroundActivityProfile" => matches!(value.as_str(), Some("balanced" | "performance" | "battery-saver")),
                "backgroundActivity" => is_background(value),
                "worktreeCleanup" => is_cleanup(value),
                "rememberCodexMcpToolApproval" => is_approval(value),
                "revokeCodexMcpToolApprovals" => list(is_approval),
                "removeProjectMcpServer" => is_text(&value["projectId"]) && is_text(&value["name"]),
                "setProjectMcpServer" => is_text(&value["projectId"]) && is_text(&value["name"]) && value["server"].is_object(),
                "idleCompaction" => value.as_str().is_some_and(|mode| COMPACTION_MODES.contains(&mode)),
                "compactIdleThreads" => value.is_boolean() || value.as_str().is_some_and(|mode| COMPACTION_MODES.contains(&mode)),
                _ => value.is_object(),
            };
            if !valid {
                return Err(format!("The `{key}` setting has a value Zerux does not understand."));
            }
        }
        for (key, value) in patch.iter().filter(|(key, value)| key.as_str() == "fallbackModelSelection" && !value.is_null()) {
            if !is_selection(value) {
                return Err(format!("The `{key}` setting has a value Zerux does not understand."));
            }
        }
        for (id, instance) in patch.get("providerInstances").and_then(Value::as_object).into_iter().flatten() {
            check_instance(id, instance)?;
        }
        Ok(Ops(ops))
    }

    /// Applies the operations to `next`: `current` with the plain values of the patch merged.
    pub fn apply(&self, current: &Object, next: &mut Object) {
        let ops = &self.0;
        self.model_lists(next);
        if background_settings::LEGACY.iter().chain(&["backgroundActivity"]).any(|key| ops.contains_key(*key)) {
            background_settings::apply(next, ops);
        }
        if let Some(change) = ops.get("textGenerationModelSelection") {
            next.insert("textGenerationModelSelection".into(), patched_selection(current.get("textGenerationModelSelection").unwrap_or(&Value::Null), change));
        }
        if let Some(cleanup) = ops.get("worktreeCleanup") {
            next.insert("worktreeCleanup".into(), patched_cleanup(current, next, cleanup));
        }
        if let Some(Value::Object(sites)) = ops.get("sourceControlHosts") {
            let mut saved = current.get("sourceControlHosts").and_then(Value::as_object).cloned().unwrap_or_default();
            for (kind, fields) in sites {
                merge_site(saved.entry(kind.clone()).or_insert_with(|| json!({})), fields);
            }
            next.insert("sourceControlHosts".into(), Value::Object(saved));
        }
        let mut approvals = current.get("codexMcpToolApprovals").and_then(Value::as_array).cloned().unwrap_or_default();
        let key = |approval: &Value| ["projectId", "instanceId", "server", "tool"].map(|k| approval[k].clone());
        if let Some(approval) = ops.get("rememberCodexMcpToolApproval") {
            if !approvals.iter().any(|saved| key(saved) == key(approval)) {
                approvals.push(approval.clone());
            }
        }
        if let Some(Value::Array(revoked)) = ops.get("revokeCodexMcpToolApprovals") {
            approvals.retain(|saved| !revoked.iter().any(|gone| key(gone) == key(saved)));
        }
        next.insert("codexMcpToolApprovals".into(), Value::Array(approvals));
        if let Some(gone) = ops.get("removeProjectMcpServer") {
            let project = next.get_mut("projectSettingsOverrides").and_then(|all| all.get_mut(gone["projectId"].as_str().unwrap_or_default()));
            if let Some(Value::Object(servers)) = project.and_then(|project| project.get_mut("mcpServers")) {
                servers.remove(gone["name"].as_str().unwrap_or_default());
            }
        }
        if let Some(set) = ops.get("setProjectMcpServer") {
            let projects = next.entry("projectSettingsOverrides").or_insert_with(|| json!({}));
            projects[set["projectId"].as_str().unwrap_or_default()]["mcpServers"][set["name"].as_str().unwrap_or_default()] = set["server"].clone();
        }
        let mode = match (ops.get("idleCompaction"), ops.get("compactIdleThreads")) {
            (Some(Value::String(mode)), _) | (None, Some(Value::String(mode))) => mode.as_str(),
            (None, Some(Value::Bool(true))) => "beforeCacheExpires",
            // An older client's switch turned off keeps "Never".
            (None, Some(_)) if compaction_mode(current) != "off" => "onReturn",
            _ => return,
        };
        next.insert("idleCompaction".into(), json!(mode));
        next.insert("compactIdleThreads".into(), json!(mode == "beforeCacheExpires"));
    }

    fn model_lists(&self, next: &mut Object) {
        let ops = &self.0;
        let migrated = |key: &str| ops.get("migrateModelPreferences").and_then(|m| m.get(key)).cloned().unwrap_or(Value::Null);
        for key in ["favorites", "providerModelPreferences"] {
            if next.get(key).is_none_or(Value::is_null) {
                next.insert(key.into(), migrated(key));
            }
        }
        if let Some(Value::Array(changes)) = ops.get("setModelFavorites") {
            let mut favorites = next["favorites"].as_array().cloned().unwrap_or_default();
            for change in changes {
                let known = favorites.iter().position(|f| f["provider"] == change["provider"] && f["model"] == change["model"]);
                match (known, change["favorite"] == true) {
                    (None, true) => favorites.push(json!({ "provider": change["provider"], "model": change["model"] })),
                    (Some(_), false) => favorites.retain(|f| f["provider"] != change["provider"] || f["model"] != change["model"]),
                    _ => {}
                }
            }
            next.insert("favorites".into(), Value::Array(favorites));
        }
        let hidden = ops.get("setModelsHidden").and_then(Value::as_array).into_iter().flatten();
        for change in hidden {
            let preferences = preferences(next, &change["provider"]);
            let mut models = preferences["hiddenModels"].as_array().cloned().unwrap_or_default();
            models.retain(|model| *model != change["model"]);
            if change["hidden"] == true {
                models.push(change["model"].clone());
            }
            preferences["hiddenModels"] = Value::Array(models);
        }
        if let Some(order) = ops.get("setProviderModelOrder") {
            preferences(next, &order["provider"])["modelOrder"] = order["modelOrder"].clone();
        }
    }
}

/// The model preferences of `provider`, made when there are none.
fn preferences<'a>(settings: &'a mut Object, provider: &Value) -> &'a mut Value {
    let all = settings.entry("providerModelPreferences").or_insert(Value::Null);
    if !all.is_object() {
        *all = json!({});
    }
    let entry = &mut all[provider.as_str().unwrap_or_default()];
    if !entry.is_object() {
        *entry = json!({ "hiddenModels": [], "modelOrder": [] });
    }
    entry
}

/// A new instance or model comes with its own options; options alone change the saved ones.
fn patched_selection(current: &Value, change: &Value) -> Value {
    let or_current = |key: &str| if change[key].is_null() { current[key].clone() } else { change[key].clone() };
    let mut selection = json!({ "instanceId": or_current("instanceId"), "model": or_current("model") });
    let options = if change["instanceId"].is_null() && change["model"].is_null() {
        match change["options"].as_array() {
            Some(changed) if !changed.is_empty() => {
                let mut options = current["options"].as_array().cloned().unwrap_or_default();
                for option in changed {
                    match options.iter_mut().find(|saved| saved["id"] == option["id"]) {
                        Some(saved) => *saved = option.clone(),
                        None => options.push(option.clone()),
                    }
                }
                Value::Array(options)
            }
            Some(_) => Value::Null,
            None => current["options"].clone(),
        }
    } else {
        change["options"].clone()
    };
    if options.as_array().is_some_and(|options| !options.is_empty()) {
        selection["options"] = options;
    }
    selection
}

/// Custom rules start from the ones saved before, or those of `storageCleanup`.
fn patched_cleanup(current: &Object, next: &Object, cleanup: &Value) -> Value {
    if cleanup["mode"] != "custom" {
        return cleanup.clone();
    }
    let storage = next.get("storageCleanup").and_then(Value::as_object);
    let mut rules: Map<String, Value> = storage.into_iter().flatten().filter(|(key, _)| key.starts_with("worktree")).map(|(k, v)| (k.clone(), v.clone())).collect();
    let saved = current.get("worktreeCleanup").filter(|saved| saved["mode"] == "custom").and_then(|saved| saved["rules"].as_object());
    for (key, value) in saved.into_iter().chain(cleanup["rules"].as_object()).flatten() {
        rules.insert(key.clone(), value.clone());
    }
    json!({ "mode": "custom", "rules": rules })
}

/// A patched field replaces the saved one. A token map only adds to it, since older clients
/// leave out hosts they do not know; an empty one clears it.
fn merge_site(site: &mut Value, fields: &Value) {
    for (field, value) in fields.as_object().into_iter().flatten() {
        let tokens = value.as_object().filter(|tokens| field == "tokens" && !tokens.is_empty());
        let Some(tokens) = tokens else {
            site[field] = value.clone();
            continue;
        };
        let saved = site[field].as_object().cloned().unwrap_or_default();
        site[field] = saved.iter().chain(tokens).map(|(host, token)| (host.trim().to_lowercase(), token.clone())).collect::<Map<_, _>>().into();
    }
}

/// When idle threads are compacted: `onReturn`, `beforeCacheExpires` or `off`.
pub fn compaction_mode(settings: &Object) -> &str {
    let known = |key: &str| settings.get(key).and_then(Value::as_str).filter(|mode| COMPACTION_MODES.contains(mode));
    known("idleCompaction").or(known("compactIdleThreads")).unwrap_or(if settings.get("compactIdleThreads") == Some(&json!(true)) { "beforeCacheExpires" } else { "onReturn" })
}

/// `providerInstanceMutation`: one instance added, changed or removed. Err has the failed
/// operation and why.
pub fn mutate_instance(settings: &mut Object, mutation: &Value) -> Result<(), (&'static str, String)> {
    let id = mutation["instanceId"].as_str().unwrap_or_default();
    let instances = settings.entry("providerInstances").or_insert_with(|| json!({}));
    let Some(instances) = instances.as_object_mut() else { return Err(("normalize", "The saved provider instances are not readable.".to_owned())) };
    match mutation["operation"].as_str() {
        Some(operation @ ("create" | "upsert")) => {
            check_instance(id, &mutation["instance"]).map_err(|why| ("normalize", why))?;
            if operation == "create" && instances.contains_key(id) {
                return Err(("create-provider-instance", format!("There is already a provider instance '{id}'.")));
            }
            instances.insert(id.to_owned(), mutation["instance"].clone());
        }
        Some("remove") => {
            let removed = instances.remove(id);
            // A built-in default that is reset keeps its per-project switches. Another id may be
            // used again, and must not inherit them.
            if removed.is_some_and(|instance| instance["driver"] != id) {
                for (_, project) in settings.get_mut("projectSettingsOverrides").and_then(Value::as_object_mut).into_iter().flatten() {
                    if let Some(own) = project.get_mut("providerInstances").and_then(Value::as_object_mut) {
                        own.remove(id);
                    }
                }
            }
        }
        _ => return Err(("normalize", "This change of provider instances is not known.".to_owned())),
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::settings::{apply_patch, hydrate};

    fn patched(current: &Object, patch: Value) -> Object {
        apply_patch(current, patch.as_object().unwrap()).unwrap()
    }

    #[test]
    fn model_lists_change_one_entry_at_a_time() {
        let defaults = hydrate(&Object::new());
        let first = patched(&defaults, json!({ "setModelFavorites": [{ "provider": "codex", "model": "a", "favorite": true }, { "provider": "codex", "model": "b", "favorite": true }] }));
        let second = patched(&first, json!({
            "setModelFavorites": [{ "provider": "codex", "model": "a", "favorite": false }],
            "setModelsHidden": [{ "provider": "codex", "model": "x", "hidden": true }],
            "setProviderModelOrder": { "provider": "codex", "modelOrder": ["b", "a"] },
        }));
        assert_eq!(second["favorites"], json!([{ "provider": "codex", "model": "b" }]));
        assert_eq!(second["providerModelPreferences"], json!({ "codex": { "hiddenModels": ["x"], "modelOrder": ["b", "a"] } }));
        // Preferences a browser kept before are taken once, and never over saved ones.
        let migrate = json!({ "migrateModelPreferences": { "favorites": [{ "provider": "p", "model": "m" }] } });
        assert_eq!(patched(&defaults, migrate.clone())["favorites"][0]["provider"], "p");
        assert_eq!(patched(&second, migrate)["favorites"], second["favorites"]);
    }

    #[test]
    fn a_new_text_model_brings_its_options_and_options_alone_merge() {
        let defaults = hydrate(&Object::new());
        let effort = patched(&defaults, json!({ "textGenerationModelSelection": { "options": [{ "id": "reasoningEffort", "value": "high" }] } }));
        let selection = &effort["textGenerationModelSelection"];
        assert_eq!((&selection["model"], &selection["options"][0]["value"]), (&defaults["textGenerationModelSelection"]["model"], &json!("high")));
        let model = patched(&effort, json!({ "textGenerationModelSelection": { "instanceId": "claudeAgent", "model": "haiku" } }));
        assert_eq!(model["textGenerationModelSelection"], json!({ "instanceId": "claudeAgent", "model": "haiku" }));
    }

    #[test]
    fn compaction_modes_keep_the_older_switch_in_step() {
        let defaults = hydrate(&Object::new());
        assert_eq!(compaction_mode(&defaults), "onReturn");
        let on = patched(&defaults, json!({ "compactIdleThreads": true }));
        assert_eq!((&on["idleCompaction"], &on["compactIdleThreads"]), (&json!("beforeCacheExpires"), &json!(true)));
        let never = patched(&on, json!({ "idleCompaction": "off" }));
        assert_eq!(patched(&never, json!({ "compactIdleThreads": false }))["idleCompaction"], "off");
    }

    #[test]
    fn cleanup_rules_start_from_the_storage_ones() {
        let defaults = hydrate(&Object::new());
        let custom = patched(&defaults, json!({ "worktreeCleanup": { "mode": "custom", "rules": { "worktreeAfterDays": 7 } } }));
        let rules = &custom["worktreeCleanup"]["rules"];
        assert_eq!((&rules["worktreeAfterDays"], &rules["worktreeOnMerge"], &rules["worktreeKeepWhen"]), (&json!(7), &json!(false), &json!("uncommitted-changes")));
        let more = patched(&custom, json!({ "worktreeCleanup": { "mode": "custom", "rules": { "worktreeOnMerge": true } } }));
        assert_eq!(more["worktreeCleanup"]["rules"]["worktreeAfterDays"], 7);
        assert!(apply_patch(&defaults, json!({ "worktreeCleanup": { "mode": "custom", "rules": { "worktreeAfterDays": 0 } } }).as_object().unwrap()).is_err());
    }

    #[test]
    fn approvals_and_project_servers_come_and_go() {
        let defaults = hydrate(&Object::new());
        let approval = json!({ "projectId": "p", "instanceId": "codex", "server": "zerux", "tool": "x" });
        let once = patched(&defaults, json!({ "rememberCodexMcpToolApproval": approval }));
        assert_eq!(patched(&once, json!({ "rememberCodexMcpToolApproval": approval }))["codexMcpToolApprovals"], json!([approval]));
        assert_eq!(patched(&once, json!({ "revokeCodexMcpToolApprovals": [approval] }))["codexMcpToolApprovals"], json!([]));
        let servers = patched(&defaults, json!({ "projectSettingsOverrides": { "p": { "mcpServers": { "a": { "enabled": false }, "b": { "enabled": false } } } } }));
        let left = patched(&servers, json!({ "removeProjectMcpServer": { "projectId": "p", "name": "a" } }));
        assert_eq!(left["projectSettingsOverrides"]["p"]["mcpServers"], json!({ "b": { "enabled": false } }));
        let own = json!({ "enabled": true, "transport": { "type": "http", "url": "https://a.test", "headers": [] } });
        let set = |project: &str| patched(&left, json!({ "setProjectMcpServer": { "projectId": project, "name": "a", "server": own } }));
        assert_eq!(set("p")["projectSettingsOverrides"]["p"]["mcpServers"], json!({ "a": own, "b": { "enabled": false } }));
        assert_eq!(set("q")["projectSettingsOverrides"]["q"]["mcpServers"], json!({ "a": own }));
    }

    #[test]
    fn removing_an_instance_forgets_its_project_switches() {
        let mut settings = patched(&hydrate(&Object::new()), json!({ "projectSettingsOverrides": { "p": { "providerInstances": { "work": { "enabled": false }, "codex": { "enabled": false } } } } }));
        let create = json!({ "operation": "create", "instanceId": "work", "instance": { "driver": "codex" } });
        mutate_instance(&mut settings, &create).unwrap();
        assert_eq!(mutate_instance(&mut settings, &create).unwrap_err().0, "create-provider-instance");
        mutate_instance(&mut settings, &json!({ "operation": "remove", "instanceId": "work" })).unwrap();
        assert_eq!(settings["projectSettingsOverrides"]["p"]["providerInstances"], json!({ "codex": { "enabled": false } }));
        assert!(mutate_instance(&mut settings, &json!({ "operation": "upsert", "instanceId": "1x", "instance": { "driver": "codex" } })).is_err());
    }
}
