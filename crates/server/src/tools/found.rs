//! The MCP servers agents load from config files of their own, to add to the settings. Written
//! values stay in those files: the user enters them again.

use std::collections::{BTreeSet, HashSet};
use std::path::{Path, PathBuf};

use serde_json::{Map, Value, json};

use super::REFERENCE;
use crate::claude::files;
use crate::{State, agent, claude, codex, instances, paths};

struct Found {
    /// The entry as listed, without its sources.
    server: Map<String, Value>,
    dropped: Vec<String>,
    project: Option<String>,
    disabled: bool,
}

fn text(value: &Value) -> Option<&str> {
    value.as_str().filter(|text| !text.trim().is_empty())
}

/// Variables or headers, the first of each name. A written value is left out and named in
/// `enter`; a reference to a variable comes along.
fn variables(record: &Value, header: bool, enter: &mut Vec<String>) -> Vec<Value> {
    let mut seen = HashSet::new();
    let mut kept = Vec::new();
    for (name, value) in record.as_object().into_iter().flatten() {
        let name = name.trim();
        let Some(value) = value.as_str().filter(|_| !name.is_empty() && seen.insert(key(name, header))) else { continue };
        let open = value.is_empty() || REFERENCE.is_match(value);
        if !open {
            enter.push(if header { format!("{name} header") } else { name.to_owned() });
        }
        kept.push(json!({ "name": name, "value": if open { value } else { "" }, "sensitive": !open }));
    }
    kept
}

fn key(name: &str, header: bool) -> String {
    if header { name.to_lowercase() } else { name.to_owned() }
}

/// Adds variables the agent passes on, unless one of that name is written out.
fn pass(kept: &mut Vec<Value>, header: bool, passed: impl Iterator<Item = (String, String)>) {
    for (name, value) in passed {
        if !name.is_empty() && !kept.iter().any(|known| key(known["name"].as_str().unwrap_or_default(), header) == key(&name, header)) {
            kept.push(json!({ "name": name, "value": value, "sensitive": false }));
        }
    }
}

fn args(entry: &Value) -> Vec<&Value> {
    entry["args"].as_array().into_iter().flatten().filter(|arg| arg.is_string()).collect()
}

fn left_out(entry: &Value, known: &[&str]) -> Vec<String> {
    entry.as_object().into_iter().flatten().map(|(name, _)| name).filter(|name| !known.contains(&name.as_str())).cloned().collect()
}

fn entry(name: &str, transport: Option<Value>, enter: Vec<String>) -> Map<String, Value> {
    let mut server = Map::from_iter([("name".to_owned(), json!(name)), ("valuesToEnter".to_owned(), json!(enter))]);
    match transport {
        Some(transport) => server.insert("transport".into(), transport),
        None => server.insert("unsupported".into(), json!("sse")),
    };
    server
}

/// The `mcpServers` shape Claude, Cursor, Kiro, Antigravity and fx share.
fn json_servers(servers: &Value, project: Option<&str>) -> Vec<Found> {
    let read = |(name, given): (&String, &Value)| {
        given.as_object()?;
        let mut enter = Vec::new();
        let transport = if let Some(command) = text(&given["command"]) {
            Some(json!({ "type": "stdio", "command": command, "args": args(given), "env": variables(&given["env"], false, &mut enter) }))
        } else {
            let url = ["url", "serverUrl", "httpUrl"].iter().find_map(|key| text(&given[*key]))?;
            match given["type"].as_str() {
                Some("ws") => return None,
                Some("sse") => None,
                _ => Some(json!({ "type": "http", "url": url, "headers": variables(&given["headers"], true, &mut enter) })),
            }
        };
        // `enabled` wins when both are there.
        let disabled = given.get("enabled").map_or(given["disabled"] == true, |enabled| *enabled == false);
        let dropped = left_out(given, &["type", "command", "args", "env", "url", "serverUrl", "httpUrl", "headers", "disabled", "enabled"]);
        Some(Found { server: entry(name, transport, enter), dropped, project: project.map(str::to_owned), disabled })
    };
    servers.as_object().into_iter().flatten().filter_map(read).collect()
}

/// `.claude.json`: the user's servers, then those of each project.
fn claude_servers(file: &Value) -> Vec<Found> {
    let projects = file["projects"].as_object().into_iter().flatten();
    json_servers(&file["mcpServers"], None).into_iter().chain(projects.flat_map(|(folder, project)| json_servers(&project["mcpServers"], Some(folder)))).collect()
}

/// The `[mcp_servers.<name>]` tables of Codex's `config.toml`.
fn codex_servers(file: &Value) -> Vec<Found> {
    let read = |(name, given): (&String, &Value)| {
        given.as_object()?;
        let mut enter = Vec::new();
        let transport = if let Some(command) = text(&given["command"]) {
            let mut env = variables(&given["env"], false, &mut enter);
            // Codex skips one that is not set; the empty default does the same.
            let passed = given["env_vars"].as_array().into_iter().flatten().filter_map(|item| item.as_str().or_else(|| item["name"].as_str()));
            pass(&mut env, false, passed.map(|name| (name.trim().to_owned(), format!("${{{}:-}}", name.trim()))));
            json!({ "type": "stdio", "command": command, "args": args(given), "env": env })
        } else {
            let url = text(&given["url"])?;
            let mut headers = variables(&given["http_headers"], true, &mut enter);
            let bearer = text(&given["bearer_token_env_var"]).map(|name| ("Authorization".to_owned(), format!("Bearer ${{{}}}", name.trim())));
            let named = given["env_http_headers"].as_object().into_iter().flatten().filter_map(|(header, name)| Some((header.trim().to_owned(), format!("${{{}:-}}", text(name)?.trim()))));
            pass(&mut headers, true, bearer.into_iter().chain(named));
            json!({ "type": "http", "url": url, "headers": headers })
        };
        let dropped = left_out(given, &["command", "args", "env", "env_vars", "url", "bearer_token_env_var", "http_headers", "env_http_headers", "enabled"]);
        Some(Found { server: entry(name, Some(transport), enter), dropped, project: None, disabled: given["enabled"] == false })
    };
    file["mcp_servers"].as_object().into_iter().flatten().filter_map(read).collect()
}

struct File {
    agent: &'static str,
    driver: &'static str,
    path: PathBuf,
}

async fn config_files(state: &State) -> Vec<File> {
    let home = paths::home();
    let (mut claudes, mut codexes) = (BTreeSet::new(), BTreeSet::new());
    for (id, driver) in instances::all(state).into_iter().filter(|(id, _)| agent::enabled(state, id)) {
        if driver == codex::INSTANCE_ID {
            codexes.insert(instances::home(state, &id, driver).await.join("config.toml"));
        } else if driver == claude::INSTANCE_ID {
            // Without a folder of its own Claude keeps this file beside `~/.claude`, not in it.
            let folder = instances::home(state, &id, driver).await;
            claudes.insert(if folder == home.join(".claude") { home.join(".claude.json") } else { folder.join(".claude.json") });
        }
    }
    let file = |agent, driver, path| File { agent, driver, path };
    let fx = std::env::var_os("FX_HOME").filter(|folder| !folder.is_empty()).map_or_else(|| home.join(".fx"), PathBuf::from);
    let mut files: Vec<File> = claudes.into_iter().map(|path| file("Claude", claude::INSTANCE_ID, path)).collect();
    files.extend(codexes.into_iter().map(|path| file("Codex", codex::INSTANCE_ID, path)));
    files.push(file("Cursor", "cursor", home.join(".cursor/mcp.json")));
    files.push(file("Kiro", "kiro", home.join(".kiro/settings/mcp.json")));
    files.push(file("Antigravity", "antigravity", home.join(".gemini/antigravity/mcp_config.json")));
    files.push(file("fx", "fx", fx.join("mcp.json")));
    files
}

fn tilde(path: &str, home: &Path) -> String {
    match Path::new(path).strip_prefix(home) {
        Ok(rest) if rest.as_os_str().is_empty() => "~".to_owned(),
        Ok(rest) => format!("~/{}", rest.display()),
        Err(_) => path.to_owned(),
    }
}

fn read(files: &[File], home: &Path) -> Value {
    let mut listed: Vec<(Map<String, Value>, Vec<String>, Vec<Value>)> = Vec::new();
    for file in files {
        // A file that cannot be read names nothing worth offering.
        let found = match file.driver {
            codex::INSTANCE_ID => std::fs::read_to_string(&file.path).ok().and_then(|text| toml::from_str::<Value>(&text).ok()).map(|value| codex_servers(&value)).unwrap_or_default(),
            claude::INSTANCE_ID => claude_servers(&files::read(&file.path)),
            _ => json_servers(&files::read(&file.path)["mcpServers"], None),
        };
        for Found { server, dropped, project, disabled } in found {
            let mut source = json!({ "agent": file.agent, "driver": file.driver, "file": tilde(&paths::text(&file.path), home) });
            if let Some(project) = project {
                source["project"] = json!(tilde(&project, home));
            }
            if disabled {
                source["disabled"] = json!(true);
            }
            // The same server in several files is listed once.
            match listed.iter_mut().find(|(known, ..)| *known == server) {
                Some((_, all, sources)) => {
                    let new: Vec<String> = dropped.into_iter().filter(|name| !all.contains(name)).collect();
                    all.extend(new);
                    sources.push(source);
                }
                None => listed.push((server, dropped, vec![source])),
            }
        }
    }
    let servers = listed.into_iter().map(|(mut server, dropped, sources)| {
        server.insert("dropped".into(), json!(dropped));
        server.insert("sources".into(), json!(sources));
        Value::Object(server)
    });
    json!({ "servers": servers.collect::<Vec<_>>() })
}

pub async fn list(state: &State) -> Value {
    let files = config_files(state).await;
    tokio::task::spawn_blocking(move || read(&files, &paths::home())).await.unwrap_or_else(|_| json!({ "servers": [] }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn servers_of_several_files_are_listed_once_without_their_values() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path();
        let at = |name: &str, text: &str| {
            std::fs::write(home.join(name), text).unwrap();
            home.join(name)
        };
        let claude = at("c.json", r#"{ "mcpServers": { "docs": { "type": "http", "url": "https://d", "headers": { "Authorization": "secret", "X": "${X}" } }, "old": { "type": "sse", "url": "https://o" } },
            "projects": { "/w": { "mcpServers": { "db": { "command": "db", "args": ["-v"], "env": { "PASS": "p" }, "cwd": "/x" } } } } }"#);
        let codex = at("c.toml", "[mcp_servers.db]\ncommand = \"db\"\nargs = [\"-v\"]\nenabled = false\nstartup_timeout_sec = 3\n[mcp_servers.db.env]\nPASS = \"q\"\n[mcp_servers.web]\nurl = \"https://w\"\nbearer_token_env_var = \"TOKEN\"\n");
        let files = [File { agent: "Claude", driver: claude::INSTANCE_ID, path: claude }, File { agent: "Codex", driver: codex::INSTANCE_ID, path: codex }, File { agent: "Kiro", driver: "kiro", path: home.join("none") }];
        let answer = read(&files, home);
        assert!(!answer.to_string().contains("secret"));
        let by = |name: &str| answer["servers"].as_array().unwrap().iter().find(|server| server["name"] == name).unwrap().clone();
        assert_eq!(answer["servers"].as_array().unwrap().len(), 4);
        assert_eq!((&by("docs")["valuesToEnter"], &by("old")["unsupported"]), (&json!(["Authorization header"]), &json!("sse")));
        assert_eq!(by("db")["dropped"], json!(["cwd", "startup_timeout_sec"]));
        assert_eq!(by("db")["sources"], json!([{ "agent": "Claude", "driver": "claudeAgent", "file": "~/c.json", "project": "/w" }, { "agent": "Codex", "driver": "codex", "file": "~/c.toml", "disabled": true }]));
        assert_eq!(by("web")["transport"]["headers"], json!([{ "name": "Authorization", "value": "Bearer ${TOKEN}", "sensitive": false }]));
    }
}
