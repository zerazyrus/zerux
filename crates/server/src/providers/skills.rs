//! What an agent offers in one folder, for the composer's `/` and `$` menus: the
//! `workspaceSnapshots` of a provider entry. Read when the composer asks; the UI keeps the
//! answer for a few minutes, so nothing is cached here.

use std::path::{Path, PathBuf};

use serde_json::{Value, json};

use crate::threads::now;
use crate::{State, acp, agent, claude, codex, instances};

/// Codex is asked for it by its own request; Claude knows the command itself.
pub fn compact() -> Value {
    json!({ "name": "compact", "description": "Summarize the conversation and reduce context usage" })
}

/// Commands of Codex threads. Codex's own server has none; Zerux runs these.
pub fn codex_commands() -> Vec<Value> {
    vec![
        compact(),
        json!({ "name": "goal", "description": "Set a goal Codex keeps working toward until it is done", "input": { "hint": "Objective, or pause, resume, clear" } }),
        json!({ "name": "feedback", "description": "Send this thread and Codex logs to OpenAI", "input": { "hint": "Describe the issue (optional)" } }),
    ]
}

/// The commands of Claude's `initialize` answer, after Zerux's own.
pub fn claude_commands(init: &Value) -> Vec<Value> {
    let mut commands = vec![compact()];
    for command in init["commands"].as_array().into_iter().flatten() {
        let text = |key: &str| command[key].as_str().map(str::trim).filter(|text| !text.is_empty());
        let Some(name) = text("name") else { continue };
        if commands.iter().any(|known| known["name"].as_str().is_some_and(|known| known.eq_ignore_ascii_case(name))) {
            continue;
        }
        let mut entry = json!({ "name": name });
        if let Some(description) = text("description") {
            entry["description"] = json!(description);
        }
        if let Some(hint) = text("argumentHint") {
            entry["input"] = json!({ "hint": hint });
        }
        commands.push(entry);
    }
    commands
}

/// Codex's `skills/list` answer for `cwd`.
fn codex_skills(answer: &Value, cwd: &str) -> Vec<Value> {
    let entries = answer["data"].as_array().map(Vec::as_slice).unwrap_or_default();
    let own: Vec<&Value> = entries.iter().filter(|entry| entry["cwd"] == cwd).collect();
    let entries = if own.is_empty() { entries.iter().collect() } else { own };
    let skills = entries.into_iter().flat_map(|entry| entry["skills"].as_array().into_iter().flatten());
    skills
        .map(|skill| {
            let mut found = json!({ "name": skill["name"], "path": skill["path"], "enabled": skill["enabled"] != false });
            let fields = [
                ("description", &skill["description"]),
                ("scope", &skill["scope"]),
                ("displayName", &skill["interface"]["displayName"]),
                ("shortDescription", if skill["shortDescription"].is_string() { &skill["shortDescription"] } else { &skill["interface"]["shortDescription"] }),
            ];
            for (key, value) in fields {
                if let Some(text) = value.as_str().map(str::trim).filter(|text| !text.is_empty()) {
                    found[key] = json!(text);
                }
            }
            found
        })
        .collect()
}

/// The skills instance `id` finds in `cwd`; none when it cannot be asked.
pub async fn skills_in(state: &State, id: &str, cwd: &str) -> Option<Vec<Value>> {
    match instances::driver(state, id)? {
        codex::INSTANCE_ID => {
            let answer = match state.codex.instance(id).server(state).await {
                Ok(server) => server.request("skills/list", json!({ "cwds": [cwd], "forceReload": true })).await,
                Err(error) => Err(error),
            };
            match answer {
                Ok(answer) => Some(codex_skills(&answer, cwd)),
                Err(error) => {
                    eprintln!("[codex] skills of {cwd}: {error}");
                    None
                }
            }
        }
        claude::INSTANCE_ID => {
            let program = instances::program(state, id).await.ok()?;
            let (config, folder) = (claude::config_folder(&program), PathBuf::from(cwd));
            tokio::task::spawn_blocking(move || claude::skills::discover(&config, Some(&folder), &program.args)).await.ok()
        }
        _ => None,
    }
}

/// What instance `id` offers in `cwd`; none for an instance that is off or unknown.
pub async fn snapshot(state: &State, id: &str, cwd: &str) -> Option<Value> {
    if !agent::enabled(state, id) {
        return None;
    }
    let mut snapshot = json!({ "cwd": cwd, "checkedAt": now(), "slashCommands": [], "skills": [] });
    match instances::driver(state, id)? {
        codex::INSTANCE_ID => {
            snapshot["slashCommands"] = json!(codex_commands());
            snapshot["skills"] = json!(skills_in(state, id, cwd).await?);
        }
        claude::INSTANCE_ID => {
            let program = instances::program(state, id).await.ok()?;
            // A folder that is gone cannot be asked; "pending" would make the UI ask forever.
            let exists = Path::new(cwd).is_dir();
            let init = async { if exists { claude::initialize(program, Path::new(cwd)).await.ok() } else { None } };
            let (skills, init) = tokio::join!(skills_in(state, id, cwd), init);
            snapshot["skills"] = json!(skills.unwrap_or_default());
            snapshot["slashCommandsPending"] = json!(exists && init.is_none());
            snapshot["slashCommands"] = match init {
                Some(init) => json!(claude_commands(&init)),
                None => super::entry(state, id)["slashCommands"].clone(),
            };
        }
        // An ACP agent lists them when it is checked, and again in each session.
        acp::DRIVER | acp::ANTIGRAVITY | acp::OMP => {
            let entry = super::entry(state, id);
            snapshot["slashCommands"] = entry["slashCommands"].clone();
            snapshot["skills"] = entry["skills"].clone();
        }
        _ => {}
    }
    Some(snapshot)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn commands_are_listed_once() {
        let init = json!({ "commands": [{ "name": "Compact" }, { "name": "review", "description": " Look ", "argumentHint": "[pr]" }, { "name": "" }] });
        assert_eq!(claude_commands(&init), [compact(), json!({ "name": "review", "description": "Look", "input": { "hint": "[pr]" } })]);
    }
}
