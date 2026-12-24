//! MCP apps: pages an MCP server's tools show in the chat. A page may call the tools of its
//! own server, read its resources and tell the model something; it does so through the agent's
//! connection to that server, and never starts an agent for it.

pub mod notes;
pub mod page;

use std::sync::Arc;

use serde_json::{Value, json};
use zerux_protocol::Exit;

use crate::threads::array;
use crate::{State, acp, claude, codex, instances};

const MAX_NOTE: usize = 16 * 1024;

/// Why a page's request was not carried out, by the contract's names.
#[derive(Debug, PartialEq)]
pub enum Refusal {
    NotAnApp,
    Unsupported,
    Stopped,
    NotCallable,
    UnsupportedContent,
    Failed(String),
}

impl From<String> for Refusal {
    fn from(message: String) -> Refusal {
        Refusal::Failed(message)
    }
}

/// The agent's connection to its MCP servers.
enum Host {
    Claude(claude::apps::Connection),
    Codex(codex::apps::Connection),
}

impl Host {
    async fn tools(&self, server: &str) -> Result<Vec<Value>, Refusal> {
        match self {
            Host::Claude(claude) => claude.tools(server).await,
            Host::Codex(codex) => codex.tools(server).await,
        }
    }

    async fn call(&self, server: &str, tool: &str, arguments: &Value) -> Result<Value, Refusal> {
        let result = match self {
            Host::Claude(claude) => claude.call(server, tool, arguments).await,
            Host::Codex(codex) => codex.call(server, tool, arguments).await,
        };
        Ok(call_result(&result?))
    }

    async fn read(&self, server: &str, uri: &str) -> Result<Value, Refusal> {
        match self {
            Host::Claude(claude) => claude.read(server, uri).await,
            Host::Codex(codex) => codex.read(server, uri).await,
        }
    }
}

/// An MCP `CallToolResult`, also from an agent that makes its text content a plain string.
pub fn call_result(value: &Value) -> Value {
    let content = if value.is_object() { &value["content"] } else { value };
    let content = match content {
        Value::String(text) => json!([{ "type": "text", "text": text }]),
        Value::Array(_) => content.clone(),
        _ => json!([]),
    };
    let mut result = json!({ "content": content });
    for key in ["structuredContent", "_meta"] {
        if !value[key].is_null() {
            result[key] = value[key].clone();
        }
    }
    if value["isError"] == true {
        result["isError"] = json!(true);
    }
    result
}

/// A tool row that shows an app.
struct App {
    server: String,
    instance: String,
    native: String,
}

fn stored(state: &State, thread_id: &str) -> Result<Value, Refusal> {
    let found = state.projects.store.thread(thread_id).map_err(|error| Refusal::Failed(error.to_string()))?;
    found.map(|(projection, _)| projection).filter(|projection| projection["thread"]["deletedAt"].is_null()).ok_or(Refusal::NotAnApp)
}

fn app_of(state: &State, thread_id: &str, item_id: &Value) -> Result<App, Refusal> {
    let projection = stored(state, thread_id)?;
    let item = array(&projection, "turnItems").iter().find(|item| item["id"] == *item_id && item["type"] == "dynamic_tool").ok_or(Refusal::NotAnApp)?;
    let app = &item["output"][page::OUTPUT_KEY];
    let (Some(server), Some(tool), Some(name)) = (app["server"].as_str(), app["tool"].as_str(), item["toolName"].as_str()) else { return Err(Refusal::NotAnApp) };
    if name != format!("{server}.{tool}") && name != claude::apps::tool_name(server, tool) {
        return Err(Refusal::NotAnApp);
    }
    let provider = array(&projection, "providerThreads").iter().find(|provider| provider["id"] == item["providerThreadId"]).ok_or(Refusal::NotAnApp)?;
    let text = |value: &Value| value.as_str().map(str::to_owned).ok_or(Refusal::NotAnApp);
    Ok(App { server: server.to_owned(), instance: text(&provider["providerInstanceId"])?, native: text(&provider["nativeThreadRef"]["nativeId"])? })
}

async fn host(state: &State, thread_id: &str, app: &App) -> Result<Host, Refusal> {
    match instances::driver(state, &app.instance) {
        Some(claude::INSTANCE_ID) => state.claude.app_connection(thread_id, &app.native).map(Host::Claude),
        Some(codex::INSTANCE_ID) => codex::apps::connect(state, &app.instance, thread_id, &app.native).await.map(Host::Codex),
        Some(driver) if acp::runs(driver) => Err(Refusal::Unsupported),
        _ => Err(Refusal::Stopped),
    }
}

/// Whether thread `thread_id` is `ancestor` or a fork that goes back to it.
fn descends(state: &State, thread_id: &str, ancestor: &str) -> Result<bool, Refusal> {
    let mut seen = vec![thread_id.to_owned()];
    while let Some(current) = seen.last().filter(|current| *current != ancestor) {
        let lineage = &stored(state, current)?["thread"]["lineage"];
        let parent = lineage["parentThreadId"].as_str().filter(|_| lineage["relationshipToParent"] == "fork");
        match parent.map(str::to_owned).filter(|parent| !seen.contains(parent)) {
            Some(parent) => seen.push(parent),
            None => return Ok(false),
        }
    }
    Ok(true)
}

fn note(state: &State, thread_id: &str, payload: &Value) -> Result<(), Refusal> {
    app_of(state, thread_id, &payload["itemId"])?;
    let conversation = payload["conversationThreadId"].as_str().unwrap_or_default();
    if !descends(state, conversation, thread_id)? {
        return Err(Refusal::NotAnApp);
    }
    let mut texts = Vec::new();
    for block in payload["content"].as_array().into_iter().flatten() {
        let text = block["text"].as_str().filter(|_| block["type"] == "text").ok_or(Refusal::UnsupportedContent)?;
        texts.push(text.to_owned());
    }
    if !payload["structuredContent"].is_null() {
        texts.push(payload["structuredContent"].to_string());
    }
    let text = texts.join("\n");
    if text.len() > MAX_NOTE {
        return Err(Refusal::Failed("Model context is too large.".to_owned()));
    }
    let item = payload["itemId"].as_str().unwrap_or_default();
    state.projects.store.set_app_note(conversation, item, &text, &crate::threads::now()).map_err(|error| Refusal::Failed(error.to_string()))
}

async fn answer(state: &Arc<State>, tag: &str, thread_id: &str, payload: &Value) -> Result<Value, Refusal> {
    if tag == "mcpApps.updateModelContext" {
        return note(state, thread_id, payload).map(|()| Value::Null);
    }
    let app = app_of(state, thread_id, &payload["itemId"])?;
    let host = host(state, thread_id, &app).await?;
    if tag == "mcpApps.readResource" {
        let read = host.read(&app.server, payload["uri"].as_str().unwrap_or_default()).await?;
        return Ok(json!({ "contents": read["contents"].as_array().ok_or_else(|| Refusal::Failed("The server sent no contents.".to_owned()))? }));
    }
    let name = payload["name"].as_str().unwrap_or_default();
    let tool = host.tools(&app.server).await?.into_iter().find(|tool| tool["name"] == name);
    let callable = tool.as_ref().is_some_and(|tool| page::callable_by_app(&tool["_meta"]));
    match tag {
        "mcpApps.toolInfo" => {
            let hints = tool.as_ref().map_or(&Value::Null, |tool| &tool["annotations"]);
            let mut info = json!({ "callable": callable, "readOnly": hints["readOnlyHint"] == true });
            if hints["title"].is_string() {
                info["title"] = hints["title"].clone();
            }
            if let Some(tool) = tool {
                info["tool"] = tool;
            }
            Ok(info)
        }
        // Checked here too: the page's own word that it may is not enough.
        "mcpApps.callTool" if callable => host.call(&app.server, name, &payload["arguments"]).await,
        "mcpApps.callTool" => Err(Refusal::NotCallable),
        _ => Err(Refusal::Failed(format!("{tag} is unknown."))),
    }
}

pub async fn command(state: &Arc<State>, tag: &str, payload: &Value) -> Exit {
    let thread_id = payload["threadId"].as_str().unwrap_or_default();
    let reason = match answer(state, tag, thread_id, payload).await {
        Ok(value) => return Exit::Success { value },
        Err(Refusal::NotAnApp) => "not-an-app",
        Err(Refusal::Unsupported) => "provider-unsupported",
        Err(Refusal::Stopped) => "session-stopped",
        Err(Refusal::NotCallable) => "tool-not-callable",
        Err(Refusal::UnsupportedContent) => "unsupported-content",
        Err(Refusal::Failed(message)) => {
            eprintln!("[mcp-apps] {tag} in {thread_id}: {message}");
            "request-failed"
        }
    };
    Exit::fail(json!({ "_tag": "McpAppRequestError", "threadId": thread_id, "reason": reason }))
}
