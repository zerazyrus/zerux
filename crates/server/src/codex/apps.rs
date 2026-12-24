//! MCP apps through Codex: its app-server reads a tool's page and carries out what the page
//! asks of the tool's server.

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use serde_json::{Value, json};
use tokio::time::Instant;

use super::{AppServer, turn};
use crate::mcp_apps::{Refusal, page};
use crate::tools::Tools;
use crate::{State, agent, goal};

/// How long the page of a tool may keep the thread waiting.
const CAPTURE: Duration = Duration::from_secs(20);
/// How long a tool a page calls may take.
const CALL: Duration = Duration::from_secs(10 * 60);
/// How long a run that is just starting gets to load the thread.
const LOADING: Duration = Duration::from_secs(10);

/// The output of the row for `item`, a tool call that ended, when the tool shows an app.
pub async fn shown(server: &AppServer, native: &str, item: &Value, data_dir: &Path, thread_id: &str) -> Option<Value> {
    if item["type"] != "mcpToolCall" || item["result"].is_null() || !item["error"].is_null() {
        return None;
    }
    let uri = [&item["mcpAppUi"]["resourceUri"], &item["mcpAppResourceUri"], &item["appContext"]["resourceUri"]].into_iter().find_map(Value::as_str).filter(|uri| page::is_app_uri(uri))?;
    let (from, tool) = (item["server"].as_str()?, item["tool"].as_str()?);
    let read = server.request("mcpServer/resource/read", json!({ "threadId": native, "server": from, "uri": uri }));
    let contents = match tokio::time::timeout(CAPTURE, read).await {
        Ok(Ok(answer)) => answer["contents"].clone(),
        Ok(Err(error)) => return failed(uri, &error),
        Err(_) => return failed(uri, "no answer in time"),
    };
    let app = page::keep(data_dir, thread_id, from, tool, uri, &contents)?;
    let mut result = item["result"].clone();
    if item["status"] == "failed" {
        result["isError"] = json!(true);
    }
    Some(page::output(app, result))
}

fn failed(uri: &str, error: &str) -> Option<Value> {
    eprintln!("[codex] the page {uri}: {error}");
    None
}

pub struct Connection {
    server: Arc<AppServer>,
    native: String,
}

/// The process that has, or can load, the Codex thread `native`.
pub async fn connect(state: &State, instance: &str, thread_id: &str, native: &str) -> Result<Connection, Refusal> {
    let server = state.codex.instance(instance).running().await.ok_or(Refusal::Stopped)?;
    let deadline = Instant::now() + LOADING;
    let lane = state.codex.lane(thread_id);
    while server.loaded_with(native).is_none() {
        // A run has the lane while it loads the thread itself.
        if let Ok(_lane) = lane.try_lock() {
            load(state, &server, instance, thread_id, native).await?;
            break;
        }
        if Instant::now() > deadline {
            return Err(Refusal::Stopped);
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    Ok(Connection { server, native: native.to_owned() })
}

/// Resumes the thread with the tools its next run would have, so the run need not load it again.
async fn load(state: &State, server: &AppServer, instance: &str, thread_id: &str, native: &str) -> Result<(), Refusal> {
    // Codex would go on with the goal at once, and no run would show it.
    if goal::is_active(&turn::read_goal(server, native).await) {
        return Err(Refusal::Stopped);
    }
    let (projection, _) = state.projects.store.thread(thread_id).map_err(|error| Refusal::Failed(error.to_string()))?.ok_or(Refusal::NotAnApp)?;
    let thread = &projection["thread"];
    let cwd = agent::thread_cwd(state, &projection)?;
    let tools = Tools::resolve(state, instance, thread["projectId"].as_str(), &thread["toolOverrides"], thread_id);
    let config = turn::config(server, thread_id, &tools, &cwd).await;
    turn::resumed(server, json!({ "threadId": native, "excludeTurns": true, "cwd": cwd, "config": config })).await?;
    server.mark_loaded(native, &tools);
    Ok(())
}

impl Connection {
    async fn ask(&self, method: &str, mut params: Value, limit: Duration) -> Result<Value, Refusal> {
        params["threadId"] = json!(self.native);
        Ok(self.server.request_within(method, params, limit).await?)
    }

    pub async fn tools(&self, server: &str) -> Result<Vec<Value>, Refusal> {
        let answer = self.ask("mcpServerStatus/list", json!({ "serverName": server, "detail": "toolsAndAuthOnly" }), CAPTURE).await?;
        let found = answer["data"].as_array().into_iter().flatten().find(|entry| entry["name"] == server);
        Ok(found.and_then(|entry| entry["tools"].as_object()).into_iter().flatten().map(|(_, tool)| tool.clone()).collect())
    }

    pub async fn call(&self, server: &str, tool: &str, arguments: &Value) -> Result<Value, Refusal> {
        self.ask("mcpServer/tool/call", json!({ "server": server, "tool": tool, "arguments": arguments }), CALL).await
    }

    pub async fn read(&self, server: &str, uri: &str) -> Result<Value, Refusal> {
        self.ask("mcpServer/resource/read", json!({ "server": server, "uri": uri }), CALL).await
    }
}
