//! The `server.*AcpRegistry*` methods: finding and installing agents, and what an agent keeps
//! itself: its sessions, which can become threads, and the model providers it talks to.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

use rusqlite::params;
use serde_json::{Value, json};
use zerux_protocol::Exit;

use super::catalog::error;
use super::config::{bounded, opaque, web_url};
use super::session::{Agent, CALL_WAIT, START_WAIT};
use super::{DRIVER, auth, launch};
use crate::agent_sessions::{self, Message};
use crate::threads::new_id;
use crate::{State, instances};

const MAX_SESSIONS: usize = 256;
/// The longest cursor older UIs take under `nextCursor`.
const SHORT_CURSOR: usize = 2_048;

pub async fn command(state: &Arc<State>, tag: &str, payload: &Value) -> Exit {
    let text = |key: &str| payload[key].as_str().unwrap_or_default();
    let catalog = &state.acp.catalog;
    let result = match tag {
        "server.searchAcpRegistry" => catalog.search(state, text("query"), payload["limit"].as_u64()).await,
        "server.prepareAcpRegistryAgent" => {
            let prepared = catalog.prepare(state, text("agentId"), payload["distribution"].as_str().unwrap_or("auto")).await;
            if prepared.is_ok() {
                check_agents(state, text("agentId"));
            }
            prepared
        }
        "server.uninstallAcpRegistryManagedBinary" => catalog.uninstall(state, text("agentId")).await,
        // Pages open from the sign-in itself; a check in the background never asks for one.
        "server.acceptAcpRegistryUrlAuth" => Ok(json!({ "accepted": false })),
        "server.listAcpRegistrySessions" => list(state, payload).await,
        "server.importAcpRegistrySession" => import(state, payload).await,
        "server.deleteAcpRegistrySession" => delete(state, payload).await,
        "server.listAcpRegistryProviders" => providers(state, payload).await,
        "server.setAcpRegistryProvider" => {
            let mut params = json!({ "providerId": payload["providerId"], "apiType": payload["apiType"], "baseUrl": payload["baseUrl"] });
            if payload["headers"].is_object() {
                params["headers"] = payload["headers"].clone();
            }
            configure(state, payload, "providers/set", params).await.map(|()| json!({ "configured": true }))
        }
        "server.disableAcpRegistryProvider" => configure(state, payload, "providers/disable", json!({ "providerId": payload["providerId"] })).await.map(|()| json!({ "disabled": true })),
        "server.logoutAcpRegistry" => match instances::driver(state, text("instanceId")) {
            Some(DRIVER) => auth::sign_out(state, text("instanceId")).await.map(|()| json!({ "loggedOut": true })).map_err(|(reason, message)| error(reason, message)),
            _ => Err(error("instance_not_found", "This provider is not an ACP agent.")),
        },
        _ => return Exit::die(format!("Unknown method {tag}")),
    };
    match result {
        Ok(value) => Exit::Success { value },
        Err(error) => Exit::fail(error),
    }
}

/// Checks the instances of agent `id` again, without waiting for them.
fn check_agents(state: &Arc<State>, id: &str) {
    for (instance, _) in instances::all(state).into_iter().filter(|(_, driver)| *driver == DRIVER) {
        if crate::agent::instance(state, &instance)["config"]["agentId"] == id {
            let state = Arc::clone(state);
            tokio::spawn(async move { state.acp.refresh(&state, &instance).await });
        }
    }
}

/// The agent of the call, started in the folder of its project, with that folder.
async fn agent_of(state: &State, payload: &Value) -> Result<(Agent, String), Value> {
    let instance = payload["instanceId"].as_str().unwrap_or_default();
    if instances::driver(state, instance) != Some(DRIVER) {
        return Err(error("instance_not_found", "This provider is not an ACP agent."));
    }
    let project = state.projects.store.project(payload["projectId"].as_str().unwrap_or_default()).ok().flatten().filter(|project| project.deleted_at.is_none());
    let root = project.ok_or_else(|| error("project_not_found", "The project was not found."))?.workspace_root;
    let launch = launch(state, instance, false).await?;
    let agent = Agent::start(&launch, std::path::Path::new(&root)).await.map_err(|failure| error("probe_failed", failure.message))?;
    Ok((agent, root))
}

/// The threads that go on with a session of `instance`, by session.
fn imported(state: &State, instance: &str) -> Result<HashMap<String, String>, Value> {
    let read = state.projects.store.with(|conn| {
        let mut rows = conn.prepare(
            "SELECT json_extract(p.value, '$.nativeThreadRef.nativeId'), thread_id FROM threads, json_each(threads.projection_json, '$.providerThreads') p
             WHERE deleted = 0 AND json_extract(p.value, '$.providerInstanceId') = ?1 AND json_extract(p.value, '$.nativeThreadRef.nativeId') IS NOT NULL",
        )?;
        rows.query_map(params![instance], |row| Ok((row.get(0)?, row.get(1)?)))?.collect()
    });
    read.map_err(|cause: rusqlite::Error| error("session_import_failed", format!("Thread store failed: {cause}")))
}

async fn list(state: &State, payload: &Value) -> Result<Value, Value> {
    let (mut agent, root) = agent_of(state, payload).await?;
    if !agent.can("list") {
        return Err(error("session_list_unsupported", "This agent does not list its sessions."));
    }
    let mut params = json!({ "cwd": root });
    if payload["cursor"].is_string() {
        params["cursor"] = payload["cursor"].clone();
    }
    let (page, _) = agent.call("session/list", params, CALL_WAIT).await.map_err(|failure| error("probe_failed", failure.message))?;
    let threads = imported(state, payload["instanceId"].as_str().unwrap_or_default())?;
    let shown = |session: &Value| {
        let id = opaque(&session["sessionId"], 1_024)?;
        let cwd = session["cwd"].as_str().filter(|cwd| !cwd.trim().is_empty() && cwd.len() <= 4_096).unwrap_or(&root);
        let more: Vec<&Value> = session["additionalDirectories"].as_array().into_iter().flatten().filter(|path| path.as_str().is_some_and(|path| !path.trim().is_empty())).take(32).collect();
        Some(json!({
            "sessionId": id, "cwd": cwd, "additionalDirectories": more, "title": bounded(&session["title"], 1_024), "updatedAt": bounded(&session["updatedAt"], 128),
            "importedThreadId": threads.get(id),
        }))
    };
    let sessions: Vec<Value> = page["sessions"].as_array().into_iter().flatten().filter_map(shown).take(MAX_SESSIONS).collect();
    let cursor = page["nextCursor"].as_str().filter(|cursor| cursor.len() <= 65_536);
    let mut answer = json!({
        "sessions": sessions, "nextCursor": cursor.filter(|cursor| cursor.len() <= SHORT_CURSOR),
        "canLoad": agent.can_load(), "canResume": agent.can("resume"), "canDelete": agent.can("delete"),
    });
    if let Some(long) = cursor.filter(|cursor| cursor.len() > SHORT_CURSOR) {
        answer["longNextCursor"] = json!(long);
    }
    Ok(answer)
}

/// What a `session/load` replays, as messages.
fn messages(updates: &[Value]) -> Vec<Message> {
    let mut messages: Vec<Message> = Vec::new();
    let mut last = Value::Null;
    for update in updates {
        let is_user = match update["sessionUpdate"].as_str() {
            Some("user_message_chunk") => true,
            Some("agent_message_chunk") => false,
            // Work between two texts separates them.
            Some("tool_call") => {
                last = Value::Null;
                continue;
            }
            _ => continue,
        };
        let Some(text) = update["content"]["text"].as_str() else { continue };
        let of = json!([is_user, update["messageId"]]);
        match messages.last_mut() {
            Some(message) if last == of => message.text.push_str(text),
            _ => messages.push(Message { is_user, text: text.to_owned(), at: None }),
        }
        last = of;
    }
    messages.retain(|message| !message.text.trim().is_empty());
    messages
}

async fn import(state: &State, payload: &Value) -> Result<Value, Value> {
    let instance = payload["instanceId"].as_str().unwrap_or_default();
    let session = payload["sessionId"].as_str().unwrap_or_default();
    if let Some(thread) = imported(state, instance)?.get(session) {
        return Ok(json!({ "threadId": thread, "imported": false }));
    }
    let (mut agent, root) = agent_of(state, payload).await?;
    let failed = |message: String| error("session_import_failed", message);
    let mut said = Vec::new();
    if agent.can_load() {
        let (_, updates) = agent.call("session/load", json!({ "sessionId": session, "cwd": root, "mcpServers": [] }), START_WAIT).await.map_err(|failure| failed(failure.message))?;
        said = messages(&updates);
    } else if !agent.can("resume") {
        return Err(error("session_resume_unsupported", "This agent cannot go back to a session."));
    }
    drop(agent);
    let first = said.iter().find(|message| message.is_user).map(|message| message.text.trim().lines().next().unwrap_or_default().chars().take(100).collect::<String>());
    let title = payload["title"].as_str().map(str::to_owned).or(first).unwrap_or_else(|| "Imported session".to_owned());
    let ended = payload["updatedAt"].as_str().and_then(|at| chrono::DateTime::parse_from_rfc3339(at).ok()).map_or_else(chrono::Utc::now, |at| at.to_utc());
    let thread_id = new_id();
    let conversation = agent_sessions::Brought { instance, driver: DRIVER, session, title, messages: said, ended_ms: ended.timestamp_millis() };
    agent_sessions::bring_in(state, conversation, &thread_id, payload["projectId"].as_str().unwrap_or_default()).await.map_err(failed)?;
    Ok(json!({ "threadId": thread_id, "imported": true }))
}

async fn delete(state: &State, payload: &Value) -> Result<Value, Value> {
    let (mut agent, _) = agent_of(state, payload).await?;
    if !agent.can("delete") {
        return Err(error("session_delete_unsupported", "This agent does not delete sessions."));
    }
    agent.call("session/delete", json!({ "sessionId": payload["sessionId"] }), CALL_WAIT).await.map_err(|failure| error("session_delete_failed", failure.message))?;
    Ok(json!({ "deleted": true }))
}

async fn providers(state: &State, payload: &Value) -> Result<Value, Value> {
    let (mut agent, _) = agent_of(state, payload).await?;
    if !agent.can_configure_providers() {
        return Err(error("providers_unsupported", "This agent's model providers cannot be set from here."));
    }
    let (listed, _) = agent.call("providers/list", json!({}), CALL_WAIT).await.map_err(|failure| error("providers_list_failed", failure.message))?;
    let shown = |provider: &Value| {
        let current = &provider["current"];
        let current = opaque(&current["apiType"], 64).zip(web_url(&current["baseUrl"])).map(|(api, url)| json!({ "apiType": api, "baseUrl": url }));
        let supported: Vec<&str> = provider["supported"].as_array().into_iter().flatten().filter_map(|api| opaque(api, 64)).take(16).collect();
        Some(json!({ "providerId": opaque(&provider["providerId"], 256)?, "supported": supported, "required": provider["required"] == true, "current": current }))
    };
    Ok(json!({ "providers": listed["providers"].as_array().into_iter().flatten().filter_map(shown).take(64).collect::<Vec<_>>() }))
}

async fn configure(state: &State, payload: &Value, method: &str, params: Value) -> Result<(), Value> {
    let (mut agent, _) = agent_of(state, payload).await?;
    if !agent.can_configure_providers() {
        return Err(error("providers_unsupported", "This agent's model providers cannot be set from here."));
    }
    agent.call(method, params, Duration::from_secs(60)).await.map(drop).map_err(|failure| error("provider_configuration_failed", failure.message))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_replayed_session_becomes_its_messages() {
        let chunk = |kind: &str, text: &str| json!({ "sessionUpdate": kind, "content": { "type": "text", "text": text } });
        let said = messages(&[chunk("user_message_chunk", "hi"), chunk("agent_message_chunk", "a"), chunk("agent_message_chunk", "b"), json!({ "sessionUpdate": "tool_call" }), chunk("agent_message_chunk", "c")]);
        assert_eq!(said.iter().map(|m| (m.is_user, m.text.as_str())).collect::<Vec<_>>(), [(true, "hi"), (false, "ab"), (false, "c")]);
    }
}
