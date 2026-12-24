//! Secrets the user typed into settings: sensitive variables of agent instances and tokens of
//! source control sites. They are kept apart from `settings.json`, in a file only the user can
//! read, and settings only say that one is saved. So the UI never gets them back, and a setting it
//! returns unchanged keeps the saved value.

use std::collections::BTreeMap;
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::path::PathBuf;
use std::sync::Mutex;

use serde_json::{Value, json};

use crate::settings::Object;

/// What a saved token shows as.
pub const REDACTED: &str = "\u{2022}\u{2022}\u{2022}\u{2022}\u{2022}\u{2022}";

/// The fields of a source control site that hold a secret: one value, or one per host.
const SITE_FIELDS: [&str; 5] = ["tokens", "signIns", "token", "accessToken", "apiToken"];

type Values = BTreeMap<String, String>;

pub struct Secrets {
    path: PathBuf,
    values: Mutex<Values>,
}

pub fn variable_key(instance: &str, name: &str) -> String {
    format!("provider-env/{instance}/{name}")
}

pub fn site_key(kind: &str, field: &str, host: &str) -> String {
    format!("source-control/{kind}/{field}/{}", host.trim().to_lowercase())
}

/// The owner of the MCP servers of the environment, beside [`project_owner`].
pub const EVERYWHERE: &str = "env";

pub fn project_owner(project: &str) -> String {
    format!("project-{project}")
}

fn mcp_key(owner: &str, server: &str, kind: &str, name: &str) -> String {
    format!("mcp/{owner}/{server}/{kind}/{name}")
}

/// Every value of an MCP server that may be a secret: its kind and name, and what holds it.
fn mcp_values(transport: &mut Value) -> Vec<(&'static str, String, &mut Object)> {
    let Some(transport) = transport.as_object_mut() else { return Vec::new() };
    let mut found = Vec::new();
    for (field, value) in transport {
        let kind = match field.as_str() {
            "env" => "env",
            "headers" => "header",
            "oauth" => {
                let secret = value.get_mut("clientSecret").and_then(Value::as_object_mut);
                found.extend(secret.map(|secret| ("oauth", "clientSecret".to_owned(), secret)));
                continue;
            }
            _ => continue,
        };
        for variable in value.as_array_mut().into_iter().flatten().filter_map(Value::as_object_mut) {
            if let Some(name) = variable.get("name").and_then(Value::as_str).map(str::to_owned) {
                found.push((kind, name, variable));
            }
        }
    }
    found
}

pub fn generator_key(id: &str) -> String {
    format!("text-generator/{id}")
}

pub fn source_key(id: &str) -> String {
    format!("usage-limit-source/{id}")
}

/// Takes a secret typed into `value`, or keeps the `saved` one its mark stands for.
fn take(value: &mut Value, key: String, saved: &Values, kept: &mut Values) {
    let Some(text) = value.as_str().filter(|text| !text.is_empty()) else { return };
    let secret = if text == REDACTED { saved.get(&key).cloned() } else { Some(text.to_owned()) };
    *value = json!(if secret.is_some() { REDACTED } else { "" });
    if let Some(secret) = secret {
        kept.insert(key, secret);
    }
}

impl Secrets {
    pub fn load(path: PathBuf) -> Secrets {
        let values = std::fs::read(&path).ok().and_then(|text| serde_json::from_slice(&text).ok()).unwrap_or_default();
        Secrets { path, values: Mutex::new(values) }
    }

    pub fn get(&self, key: &str) -> Option<String> {
        self.values.lock().unwrap_or_else(|p| p.into_inner()).get(key).cloned()
    }

    /// Puts the saved secrets of MCP server `name` back into its transport.
    pub fn fill_mcp(&self, owner: &str, name: &str, transport: &mut Value) {
        for (kind, variable, fields) in mcp_values(transport) {
            if fields.get("valueRedacted") == Some(&json!(true)) {
                if let Some(value) = self.get(&mcp_key(owner, name, kind, &variable)) {
                    fields.insert("value".into(), json!(value));
                }
            }
        }
    }

    /// Takes the secrets typed into `settings` out of it, and drops the saved ones it no
    /// longer names. `save` writes the settings; when it fails the secrets stay as they were.
    pub fn store(&self, settings: &mut Object, save: impl FnOnce(&Object) -> Result<(), String>) -> Result<(), String> {
        let mut values = self.values.lock().unwrap_or_else(|p| p.into_inner());
        let next = extract(settings, &values);
        if *values == next {
            return save(settings);
        }
        self.write(&next)?;
        if let Err(error) = save(settings) {
            self.write(&values)?;
            return Err(error);
        }
        *values = next;
        Ok(())
    }

    fn write(&self, values: &Values) -> Result<(), String> {
        let failed = |error: std::io::Error| format!("Could not save secrets: {error}");
        let staged = self.path.with_extension("tmp");
        let mut file = std::fs::OpenOptions::new().write(true).create(true).truncate(true).mode(0o600).open(&staged).map_err(failed)?;
        // A file left by a crash keeps its old mode.
        file.set_permissions(std::fs::Permissions::from_mode(0o600)).map_err(failed)?;
        serde_json::to_writer(&mut file, values).map_err(|error| failed(error.into()))?;
        file.sync_all().map_err(failed)?;
        std::fs::rename(&staged, &self.path).map_err(failed)
    }
}

/// The secrets `settings` keeps, given the `saved` ones; `settings` is left with their marks.
fn extract(settings: &mut Object, saved: &Values) -> Values {
    let mut kept = Values::new();
    for (id, instance) in settings.get_mut("providerInstances").and_then(Value::as_object_mut).into_iter().flatten() {
        for variable in instance.get_mut("environment").and_then(Value::as_array_mut).into_iter().flatten() {
            let Some(name) = variable["name"].as_str() else { continue };
            let key = variable_key(id, name);
            let typed = variable["value"].as_str().unwrap_or_default().to_owned();
            let redacted = variable["valueRedacted"] == true;
            let Some(fields) = variable.as_object_mut() else { continue };
            fields.remove("valueRedacted");
            if fields.get("sensitive") != Some(&json!(true)) {
                continue;
            }
            let value = if typed.is_empty() { saved.get(&key).filter(|_| redacted).cloned() } else { Some(typed) };
            if let Some(value) = value {
                fields.insert("value".into(), json!(""));
                fields.insert("valueRedacted".into(), json!(true));
                kept.insert(key, value);
            }
        }
    }
    extract_mcp(settings.get_mut("mcpServers"), EVERYWHERE, saved, &mut kept);
    for (id, project) in settings.get_mut("projectSettingsOverrides").and_then(Value::as_object_mut).into_iter().flatten() {
        extract_mcp(project.get_mut("mcpServers"), &project_owner(id), saved, &mut kept);
    }
    for (id, generator) in settings.get_mut("textGenerators").and_then(Value::as_object_mut).into_iter().flatten() {
        take(&mut generator["apiKey"], generator_key(id), saved, &mut kept);
    }
    for (id, source) in settings.get_mut("usageLimitSources").and_then(Value::as_object_mut).into_iter().flatten() {
        take(&mut source["managementKey"], source_key(id), saved, &mut kept);
    }
    for (kind, site) in settings.get_mut("sourceControlHosts").and_then(Value::as_object_mut).into_iter().flatten() {
        for field in SITE_FIELDS {
            let mut keep = |host: &str, value: &mut Value| take(value, site_key(kind, field, host), saved, &mut kept);
            match site.get_mut(field) {
                Some(Value::Object(hosts)) => {
                    hosts.iter_mut().for_each(|(host, value)| keep(host, value));
                    hosts.retain(|_, value| *value != "");
                }
                Some(value) => keep("", value),
                None => {}
            }
        }
    }
    kept
}

/// Clears a kept secret of `next` when the address it is sent to is no longer the one of
/// `current`: a saved secret goes only to the address it was saved for.
pub fn drop_redirected(current: &Object, next: &mut Object) {
    let address = |url: &Value| {
        let text = url.as_str().unwrap_or_default();
        url::Url::parse(text).map_or(text.to_owned(), |mut url| {
            let path = url.path().trim_end_matches('/').to_owned();
            url.set_path(&path);
            url.into()
        })
    };
    for (list, secret, url) in [("usageLimitSources", "managementKey", "url"), ("textGenerators", "apiKey", "baseUrl")] {
        for (id, entry) in next.get_mut(list).and_then(Value::as_object_mut).into_iter().flatten() {
            let Some(before) = current.get(list).and_then(|list| list.get(id)) else { continue };
            let kept = entry[secret] == REDACTED || (entry[secret].is_object() && entry[secret] == before[secret]);
            if kept && address(&entry[url]) != address(&before[url]) {
                entry[secret] = json!("");
            }
        }
    }
}

fn extract_mcp(servers: Option<&mut Value>, owner: &str, saved: &Values, kept: &mut Values) {
    for (server, config) in servers.and_then(Value::as_object_mut).into_iter().flatten() {
        let Some(transport) = config.get_mut("transport") else { continue };
        for (kind, name, fields) in mcp_values(transport) {
            let redacted = fields.remove("valueRedacted") == Some(json!(true));
            // Where the value was before the server or the variable was renamed.
            let old = fields.remove("storedAs");
            if fields.get("sensitive") != Some(&json!(true)) {
                continue;
            }
            let typed = fields.get("value").and_then(Value::as_str).unwrap_or_default().to_owned();
            let old = old.map(|old| mcp_key(owner, old["server"].as_str().unwrap_or(server), kind, old["variable"].as_str().unwrap_or(&name)));
            let key = mcp_key(owner, server, kind, &name);
            let value = if typed.is_empty() { saved.get(old.as_ref().unwrap_or(&key)).filter(|_| redacted).cloned() } else { Some(typed) };
            if let Some(value) = value {
                fields.insert("value".into(), json!(""));
                fields.insert("valueRedacted".into(), json!(true));
                kept.insert(key, value);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn settings(value: Value) -> Object {
        value.as_object().unwrap().clone()
    }

    #[test]
    fn typed_secrets_leave_the_settings_and_returned_marks_keep_them() {
        let dir = tempfile::tempdir().unwrap();
        let secrets = Secrets::load(dir.path().join("secrets.json"));
        let mut first = settings(json!({
            "providerInstances": { "work": { "driver": "codex", "environment": [{ "name": "KEY", "value": "s1", "sensitive": true }, { "name": "PLAIN", "value": "p", "sensitive": false }] } },
            "sourceControlHosts": { "github": { "tokens": { "GitHub.com": "t1" } } },
            "textGenerators": { "cheap": { "kind": "anthropic", "baseUrl": "https://x.test", "apiKey": "k1" } },
        }));
        secrets.store(&mut first, |_| Ok(())).unwrap();
        assert!(!json!(first).to_string().contains("s1") && !json!(first).to_string().contains("t1") && first["textGenerators"]["cheap"]["apiKey"] == REDACTED);
        assert_eq!(first["providerInstances"]["work"]["environment"][1]["value"], "p");
        // The UI sends the marks back; both survive a restart.
        secrets.store(&mut first, |_| Ok(())).unwrap();
        let again = Secrets::load(dir.path().join("secrets.json"));
        assert_eq!(again.get(&variable_key("work", "KEY")).as_deref(), Some("s1"));
        assert_eq!(again.get(&site_key("github", "tokens", "github.com")).as_deref(), Some("t1"));
        assert_eq!(again.get(&generator_key("cheap")).as_deref(), Some("k1"));
        assert_eq!(std::fs::metadata(dir.path().join("secrets.json")).unwrap().permissions().mode() & 0o777, 0o600);
        // Settings that cannot be saved leave the secrets alone; removing the instance drops its own.
        let mut removed = settings(json!({ "sourceControlHosts": first["sourceControlHosts"] }));
        assert!(again.store(&mut removed, |_| Err("disk".into())).is_err());
        assert!(again.get(&variable_key("work", "KEY")).is_some());
        again.store(&mut removed, |_| Ok(())).unwrap();
        assert_eq!(again.get(&variable_key("work", "KEY")), None);
        assert!(again.get(&site_key("github", "tokens", "github.com")).is_some());
    }

    #[test]
    fn a_saved_key_stays_with_its_address() {
        let hub = |url: &str, key: &str| settings(json!({ "usageLimitSources": { "h": { "kind": "cliproxy", "url": url, "managementKey": key } } }));
        let after = |url: &str, key: &str| {
            let mut next = hub(url, key);
            drop_redirected(&hub("https://hub.test/a", REDACTED), &mut next);
            next["usageLimitSources"]["h"]["managementKey"].clone()
        };
        assert_eq!(after("https://hub.test/a/", REDACTED), REDACTED);
        assert_eq!(after("https://evil.test/a", REDACTED), "");
        assert_eq!(after("https://evil.test/a", "typed"), "typed");
    }

    #[test]
    fn secrets_of_mcp_servers_follow_a_rename() {
        let dir = tempfile::tempdir().unwrap();
        let secrets = Secrets::load(dir.path().join("secrets.json"));
        let server = json!({ "enabled": true, "transport": { "type": "http", "url": "https://x", "headers": [{ "name": "Key", "value": "s1", "sensitive": true }, { "name": "P", "value": "p", "sensitive": false }],
            "oauth": { "clientId": "c", "clientSecret": { "value": "s2", "sensitive": true } } } });
        let mut first = settings(json!({ "mcpServers": { "a": server }, "projectSettingsOverrides": { "p": { "mcpServers": { "a": server, "b": { "enabled": false } } } } }));
        secrets.store(&mut first, |_| Ok(())).unwrap();
        assert!(!json!(first).to_string().contains("s1") && !json!(first).to_string().contains("s2"));
        let mut renamed = first["mcpServers"]["a"].clone();
        renamed["transport"]["headers"][0] = json!({ "name": "Key2", "value": "", "sensitive": true, "valueRedacted": true, "storedAs": { "server": "a", "variable": "Key" } });
        renamed["transport"]["oauth"]["clientSecret"]["storedAs"] = json!({ "server": "a" });
        let mut second = settings(json!({ "mcpServers": { "z": renamed } }));
        secrets.store(&mut second, |_| Ok(())).unwrap();
        let mut transport = second["mcpServers"]["z"]["transport"].clone();
        assert!(transport["headers"][0].get("storedAs").is_none());
        secrets.fill_mcp(EVERYWHERE, "z", &mut transport);
        assert_eq!((&transport["headers"][0]["value"], &transport["oauth"]["clientSecret"]["value"]), (&json!("s1"), &json!("s2")));
        // The project's own went with it.
        assert_eq!(secrets.values.lock().unwrap().len(), 2);
    }
}
