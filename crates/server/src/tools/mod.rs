//! The MCP servers and skill switches the user gives every agent:
//! those of the settings, changed by the project's, then by the thread's own. Agents get them
//! when a session starts; their own config files are never written.
//!
//! - [`found`]: the servers agents already have in config files of their own.

mod found;

use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Arc, LazyLock};

use regex::Regex;
use serde_json::{Map, Value, json};
use zerux_protocol::Exit;

use crate::app_tools::{HARMLESS, SERVER};
use crate::providers::skills;
use crate::settings::Object;
use crate::{State, agent, instances, paths, secrets};

/// What a session gets. Two alike need no restart in between.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Tools {
    /// Name and transport of the servers that are on, secrets filled in.
    servers: Vec<(String, Value)>,
    skills_off: Vec<String>,
    /// The agent's own servers it must leave alone.
    pub servers_off: Vec<String>,
    /// Codex shortens a long conversation beside the turn, not in the middle of it.
    compacts_beside: bool,
}

fn is_own(settings: &Object, name: &str) -> bool {
    let projects = settings.get("projectSettingsOverrides").and_then(Value::as_object);
    !settings["mcpServers"][name].is_null() || projects.into_iter().flatten().any(|(_, project)| !project["mcpServers"][name]["transport"].is_null())
}

/// The environment's servers with the project's added, replaced or switched. Each comes with
/// the owner its secrets are kept under.
fn servers_for(settings: &Object, project: Option<&str>) -> BTreeMap<String, (String, Value)> {
    let own = |servers: &Value| servers.as_object().cloned().unwrap_or_default();
    let mut all: BTreeMap<String, (String, Value)> = own(&settings["mcpServers"]).into_iter().map(|(name, server)| (name, (secrets::EVERYWHERE.to_owned(), server))).collect();
    let Some(project) = project else { return all };
    for (name, entry) in own(&settings["projectSettingsOverrides"][project]["mcpServers"]) {
        if !entry["transport"].is_null() {
            all.insert(name, (secrets::project_owner(project), entry));
        } else if let Some((_, server)) = all.get_mut(&name) {
            server["enabled"] = entry["enabled"].clone();
        }
    }
    all
}

/// The names in `off`, changed by `switches` (true is off); names match in any case.
fn skills_off(off: impl IntoIterator<Item = String>, switches: impl IntoIterator<Item = (String, bool)>) -> BTreeMap<String, String> {
    let mut names: BTreeMap<String, String> = off.into_iter().map(|name| (name.to_lowercase(), name)).collect();
    for (name, off) in switches {
        let key = name.to_lowercase();
        if off {
            names.entry(key).or_insert(name);
        } else {
            names.remove(&key);
        }
    }
    names
}

fn switches(value: &Value) -> Vec<(String, bool)> {
    value.as_object().into_iter().flatten().filter_map(|(name, on)| Some((name.clone(), on.as_bool()?))).collect()
}

fn project_skills_off(settings: &Object, project: Option<&str>) -> BTreeMap<String, String> {
    let off = settings["disabledSkills"].as_array().into_iter().flatten().filter_map(|name| name.as_str().map(str::to_owned));
    let own = project.map(|project| switches(&settings["projectSettingsOverrides"][project]["disabledSkills"])).unwrap_or_default();
    skills_off(off, own)
}

fn thread_skills_off(project: &BTreeMap<String, String>, overrides: &Value) -> BTreeMap<String, String> {
    skills_off(project.values().cloned(), switches(&overrides["skills"]).into_iter().map(|(name, on)| (name, !on)))
}

/// `${NAME}` and `${NAME:-default}` as in Claude Code's `.mcp.json`, `${env:NAME}` as in Cursor's.
static REFERENCE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\$\{(?:env:)?([A-Za-z_][A-Za-z0-9_]*)(?::-([^}]*))?\}").expect("a valid pattern"));

/// Puts variables in place of their references in every text of `value`. Names one that is not
/// set and has no default: a server must not start without its credential.
fn expand(value: &mut Value, lookup: &dyn Fn(&str) -> Option<String>) -> Result<(), String> {
    match value {
        Value::String(text) if text.contains("${") => {
            let mut missing = None;
            let expanded = REFERENCE.replace_all(text, |found: &regex::Captures| {
                let known = lookup(&found[1]);
                match found.get(2) {
                    // As in a shell, a default also stands in for an empty variable.
                    Some(default) => known.filter(|value| !value.is_empty()).unwrap_or_else(|| default.as_str().to_owned()),
                    None => known.unwrap_or_else(|| {
                        missing = Some(found[1].to_owned());
                        String::new()
                    }),
                }
            });
            *text = expanded.into_owned();
            missing.map_or(Ok(()), Err)
        }
        Value::Array(items) => items.iter_mut().try_for_each(|item| expand(item, lookup)),
        Value::Object(fields) => fields.values_mut().try_for_each(|field| expand(field, lookup)),
        _ => Ok(()),
    }
}

impl Tools {
    /// What a session of `instance` gets in a thread of `project` with the thread's `overrides`.
    pub fn resolve(state: &State, instance: &str, project: Option<&str>, overrides: &Value, thread_id: &str) -> Tools {
        let settings = state.settings.full();
        let own = state.settings.instance_environment(instance, &agent::instance(state, instance));
        let lookup = |name: &str| own.iter().rev().find(|(known, _)| known == name).map(|(_, value)| value.clone()).or_else(|| std::env::var(name).ok());
        let mut servers = Vec::new();
        for (name, (owner, server)) in servers_for(&settings, project) {
            if overrides["mcpServers"][&name].as_bool().unwrap_or(server["enabled"] != false) {
                let mut transport = server["transport"].clone();
                state.settings.fill_mcp_secrets(&owner, &name, &mut transport);
                match expand(&mut transport, &lookup) {
                    Ok(()) => servers.push((name, transport)),
                    Err(variable) => eprintln!("[tools] MCP server {name} left out: {variable} is not set"),
                }
            }
        }
        servers.retain(|(name, _)| name != SERVER);
        servers.push((SERVER.to_owned(), state.app_tools.transport(thread_id)));
        // A server Zerux itself gives has a switch of its own.
        let off = settings["disabledAgentMcpServers"].as_array().into_iter().flatten().filter_map(Value::as_str);
        let servers_off = off.filter(|name| !is_own(&settings, name)).map(str::to_owned).collect::<BTreeSet<_>>();
        let skills_off = thread_skills_off(&project_skills_off(&settings, project), overrides);
        let compacts_beside = settings["backgroundCompactionEnabled"] == true && instances::driver(state, instance) == Some(crate::codex::INSTANCE_ID);
        Tools { servers, skills_off: skills_off.into_values().collect(), servers_off: servers_off.into_iter().collect(), compacts_beside }
    }

    /// The servers as Claude's `mcp_set_servers` takes them; none when there are none.
    pub fn claude_servers(&self) -> Option<Value> {
        let server = |transport: &Value| {
            if transport["type"] == "stdio" {
                return json!({ "type": "stdio", "command": transport["command"], "args": transport["args"], "env": record(&transport["env"]) });
            }
            let mut server = json!({ "type": "http", "url": transport["url"], "headers": record(&transport["headers"]) });
            if let Some(oauth) = client(transport, "clientId", "clientSecret") {
                server["oauth"] = oauth;
            }
            server
        };
        (!self.servers.is_empty()).then(|| self.servers.iter().map(|(name, transport)| (name.clone(), server(transport))).collect::<Map<_, _>>().into())
    }

    /// The servers as an ACP session takes them; one over HTTP only where the agent can reach it.
    pub fn acp_servers(&self, http: bool) -> Value {
        let pairs = |variables: &Value| record(variables).as_object().into_iter().flatten().map(|(name, value)| json!({ "name": name, "value": value })).collect::<Vec<_>>();
        let server = |(name, transport): &(String, Value)| {
            if transport["type"] == "stdio" {
                return Some(json!({ "name": name, "command": transport["command"], "args": transport["args"], "env": pairs(&transport["env"]) }));
            }
            http.then(|| json!({ "type": "http", "name": name, "url": transport["url"], "headers": pairs(&transport["headers"]) }))
        };
        self.servers.iter().filter_map(server).collect()
    }

    /// Zerux's own tools Claude need not ask before, as its permission rules name them.
    pub fn claude_allowed(&self) -> Option<String> {
        let ours = self.servers.iter().any(|(name, _)| name == SERVER);
        ours.then(|| HARMLESS.map(|tool| format!("mcp__{SERVER}__{tool}")).join(","))
    }

    /// Settings over all of Claude's own that keep skills and servers off.
    pub fn claude_settings(&self) -> Option<Value> {
        let mut settings = Map::new();
        if !self.skills_off.is_empty() {
            settings.insert("skillOverrides".into(), self.skills_off.iter().map(|name| (name.clone(), json!("off"))).collect::<Map<_, _>>().into());
        }
        if !self.servers_off.is_empty() {
            settings.insert("deniedMcpServers".into(), self.servers_off.iter().map(|name| json!({ "serverName": name })).collect());
        }
        (!settings.is_empty()).then(|| settings.into())
    }

    /// The same as keys of a Codex thread's `config`. `known` are the servers Codex's own config
    /// names: switching off one it lacks fails the thread.
    pub fn codex_config(&self, known: &[String]) -> Map<String, Value> {
        let mut config = Map::new();
        if self.compacts_beside {
            config.insert("features.async_compaction".into(), json!(true));
            config.insert("suppress_unstable_features_warning".into(), json!(true));
        }
        for (name, transport) in &self.servers {
            let server = if transport["type"] == "stdio" {
                json!({ "command": transport["command"], "args": transport["args"], "env": record(&transport["env"]) })
            } else {
                let mut server = json!({ "url": transport["url"], "http_headers": record(&transport["headers"]) });
                if let Some(oauth) = client(transport, "client_id", "client_secret") {
                    server["oauth"] = oauth;
                }
                if !transport["timeoutSecs"].is_null() {
                    server["tool_timeout_sec"] = transport["timeoutSecs"].clone();
                }
                server
            };
            config.insert(format!("mcp_servers.{name}"), server);
        }
        for name in self.servers_off.iter().filter(|name| known.contains(name)) {
            config.insert(format!("mcp_servers.{name}.enabled"), json!(false));
        }
        if !self.skills_off.is_empty() {
            let off: Vec<Value> = self.skills_off.iter().map(|name| json!({ "name": name, "enabled": false })).collect();
            config.insert("skills".into(), json!({ "config": off }));
        }
        config
    }
}

/// Variables by name. A secret that is marked saved but is gone is left out.
fn record(variables: &Value) -> Value {
    let kept = variables.as_array().into_iter().flatten().filter(|variable| variable["valueRedacted"] != true || variable["value"] != "");
    kept.filter_map(|variable| Some((variable["name"].as_str()?.to_owned(), variable["value"].clone()))).collect::<Map<_, _>>().into()
}

/// The OAuth client the user registered for the server.
fn client(transport: &Value, id: &str, secret: &str) -> Option<Value> {
    let oauth = transport.get("oauth")?;
    let mut client = json!({ id: oauth["clientId"] });
    if let Some(value) = oauth["clientSecret"]["value"].as_str().filter(|value| !value.is_empty()) {
        client[secret] = json!(value);
    }
    Some(client)
}

/// Its command line or address, never a secret.
fn summary(transport: &Value) -> String {
    if transport["type"] != "stdio" {
        return transport["url"].as_str().unwrap_or_default().to_owned();
    }
    let args = transport["args"].as_array().into_iter().flatten();
    std::iter::once(&transport["command"]).chain(args).filter_map(Value::as_str).collect::<Vec<_>>().join(" ")
}

/// `tools.list`: what a thread's agents get, or those of a new thread in a project.
async fn list(state: &State, payload: &Value) -> Result<Value, String> {
    let store = &state.projects.store;
    let failed = |error: rusqlite::Error| format!("Thread store failed: {error}");
    let mut project = payload["projectId"].as_str().map(str::to_owned);
    let mut overrides = Value::Null;
    let mut cwd = None;
    if let Some(id) = payload["threadId"].as_str() {
        let (projection, _) = store.thread(id).map_err(failed)?.ok_or("The thread was not found.")?;
        project = projection["thread"]["projectId"].as_str().map(str::to_owned);
        overrides = projection["thread"]["toolOverrides"].clone();
        cwd = projection["thread"]["worktreePath"].as_str().map(str::to_owned);
    }
    if let (Some(project), None) = (&project, &cwd) {
        cwd = store.project(project).map_err(failed)?.map(|project| project.workspace_root);
    }
    let settings = state.settings.full();
    let project = project.as_deref();
    let of_project = |name: &str| project.is_some_and(|project| !settings["projectSettingsOverrides"][project]["mcpServers"][name]["transport"].is_null());
    let servers = servers_for(&settings, project).into_iter().map(|(name, (_, server))| {
        let on = server["enabled"] != false;
        json!({
            "name": name, "summary": summary(&server["transport"]), "definedBy": if of_project(&name) { "project" } else { "settings" },
            "settingsEnabled": on, "enabled": overrides["mcpServers"][&name].as_bool().unwrap_or(on),
        })
    });
    let servers: Vec<Value> = servers.collect();

    let cwd = cwd.unwrap_or_else(|| paths::text(&paths::home()));
    let project_off = project_skills_off(&settings, project);
    let off = thread_skills_off(&project_off, &overrides);
    let mut found: BTreeMap<String, Value> = BTreeMap::new();
    for (id, _) in instances::all(state).into_iter().filter(|(id, _)| agent::enabled(state, id)) {
        for skill in skills::skills_in(state, &id, &cwd).await.unwrap_or_default() {
            let Some(name) = skill["name"].as_str().filter(|_| skill["enabled"] != false) else { continue };
            let key = name.to_lowercase();
            let entry = found.entry(key.clone()).or_insert_with(|| {
                let mut entry = json!({ "name": name, "providers": [], "settingsEnabled": !project_off.contains_key(&key), "enabled": !off.contains_key(&key) });
                if skill["description"].is_string() {
                    entry["description"] = skill["description"].clone();
                }
                entry
            });
            if let Some(providers) = entry["providers"].as_array_mut().filter(|providers| !providers.contains(&json!(id))) {
                providers.push(json!(id));
            }
        }
    }
    Ok(json!({ "mcpServers": servers, "skills": found.into_values().collect::<Vec<_>>() }))
}

/// `mcpGateway.servers`: the servers of the environment, or a project's own. Agents reach them
/// by themselves and sign in to them by themselves: Zerux has no gateway in between.
fn gateway_servers(state: &State, payload: &Value) -> Value {
    let settings = state.settings.full();
    let project = payload["projectId"].as_str();
    let servers = match project {
        Some(project) => settings["projectSettingsOverrides"][project]["mcpServers"].as_object().cloned(),
        None => settings["mcpServers"].as_object().cloned(),
    };
    let listed = servers.unwrap_or_default().into_iter().filter(|(_, server)| !server["transport"].is_null()).map(|(name, server)| {
        let reason = match (&server["enabled"], server["transport"]["type"].as_str()) {
            (Value::Bool(false), _) => "turned-off",
            (_, Some("stdio")) => "runs-locally",
            _ => "labs-off",
        };
        json!({ "name": name, "summary": summary(&server["transport"]), "unavailable": reason, "signIn": "no-sign-in" })
    });
    let mut answer = json!({ "enabled": false, "servers": listed.collect::<Vec<_>>() });
    if let Some(project) = project {
        answer["projectId"] = json!(project);
    }
    answer
}

pub async fn command(state: &Arc<State>, tag: &str, payload: &Value) -> Exit {
    let value = match tag {
        "tools.list" => match list(state, payload).await {
            Ok(value) => value,
            Err(message) => return Exit::fail(json!({ "_tag": "AgentToolsListError", "message": message })),
        },
        "tools.agentMcpServers" => found::list(state).await,
        "mcpGateway.servers" => gateway_servers(state, payload),
        "mcpGateway.serverIcons" => json!({ "icons": {} }),
        // Removing a server signs out of it first; there is no sign-in to end.
        "mcpGateway.signOut" => Value::Null,
        _ => return Exit::die(format!("Unknown method {tag}")),
    };
    Exit::Success { value }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn object(value: Value) -> Object {
        value.as_object().unwrap().clone()
    }

    #[test]
    fn projects_and_threads_change_what_the_settings_give() {
        let settings = object(json!({
            "mcpServers": { "a": { "enabled": true, "transport": { "type": "http", "url": "https://a" } }, "b": { "enabled": false, "transport": { "type": "http", "url": "https://b" } } },
            "disabledSkills": ["Deploy", "lint"],
            "projectSettingsOverrides": { "p": {
                "mcpServers": { "a": { "enabled": false }, "b": { "enabled": true, "transport": { "type": "stdio", "command": "b" } }, "gone": { "enabled": true } },
                "disabledSkills": { "deploy": false, "review": true },
            } },
        }));
        let servers = servers_for(&settings, Some("p"));
        assert_eq!(servers.keys().collect::<Vec<_>>(), ["a", "b"]);
        assert_eq!((&servers["a"].1["enabled"], servers["b"].0.as_str(), &servers["b"].1["transport"]["command"]), (&json!(false), "project-p", &json!("b")));
        let off = project_skills_off(&settings, Some("p"));
        assert_eq!(off.values().collect::<Vec<_>>(), ["lint", "review"]);
        let off = thread_skills_off(&off, &json!({ "skills": { "LINT": true, "x": false } }));
        assert_eq!(off.values().collect::<Vec<_>>(), ["review", "x"]);
        assert!(is_own(&settings, "a") && !is_own(&settings, "gone"));
    }

    #[test]
    fn references_take_the_variable_the_default_or_fail() {
        let lookup = |name: &str| match name {
            "KEY" => Some("k".to_owned()),
            "EMPTY" => Some(String::new()),
            _ => None,
        };
        let mut value = json!({ "headers": [{ "name": "A", "value": "Bearer ${KEY}" }], "args": ["${env:KEY}", "${EMPTY:-d}", "${NO:-}", "$KEY", "${EMPTY}"] });
        expand(&mut value, &lookup).unwrap();
        assert_eq!(value, json!({ "headers": [{ "name": "A", "value": "Bearer k" }], "args": ["k", "d", "", "$KEY", ""] }));
        assert_eq!(expand(&mut json!("${NO} ${KEY}"), &lookup), Err("NO".to_owned()));
    }

    #[test]
    fn each_agent_gets_its_own_shape() {
        let http = json!({ "type": "http", "url": "https://h", "headers": [{ "name": "X", "value": "1" }, { "name": "Y", "value": "", "valueRedacted": true }], "oauth": { "clientId": "c", "clientSecret": { "value": "s" } } });
        let stdio = json!({ "type": "stdio", "command": "npx", "args": ["-y"], "env": [{ "name": "E", "value": "2" }] });
        let tools = Tools { servers: vec![("h".into(), http), ("s".into(), stdio)], skills_off: vec!["lint".into()], servers_off: vec!["mine".into(), "other".into()], compacts_beside: true };
        assert_eq!(tools.claude_servers().unwrap(), json!({
            "h": { "type": "http", "url": "https://h", "headers": { "X": "1" }, "oauth": { "clientId": "c", "clientSecret": "s" } },
            "s": { "type": "stdio", "command": "npx", "args": ["-y"], "env": { "E": "2" } },
        }));
        assert_eq!(tools.claude_settings().unwrap(), json!({ "skillOverrides": { "lint": "off" }, "deniedMcpServers": [{ "serverName": "mine" }, { "serverName": "other" }] }));
        assert_eq!(Value::from(tools.codex_config(&["mine".into()])), json!({
            "mcp_servers.h": { "url": "https://h", "http_headers": { "X": "1" }, "oauth": { "client_id": "c", "client_secret": "s" } },
            "mcp_servers.s": { "command": "npx", "args": ["-y"], "env": { "E": "2" } },
            "mcp_servers.mine.enabled": false, "skills": { "config": [{ "name": "lint", "enabled": false }] },
            "features.async_compaction": true, "suppress_unstable_features_warning": true,
        }));
        let none = Tools::default();
        assert!(none.claude_servers().is_none() && none.claude_settings().is_none() && none.codex_config(&[]).is_empty());
    }
}
