//! The tools Zerux itself gives an agent: hand work to other agents, schedule
//! it, ask the user for a secret, and drive the thread's browser. An agent reaches them as an MCP
//! server on this one's port, with a token that names its thread.
//!
//! - [`delegate`]: `delegate_task` and what follows it, `create_threads`.
//! - [`projects`]: `zerux_project_*`.
//! - [`schedule`]: scheduled tasks.
//! - [`secret`]: `request_secret`.
//! - [`browser`]: `preview_*`, done by the desktop shell.

pub mod browser;
pub mod delegate;
mod projects;
mod schedule;
mod secret;

use std::convert::Infallible;
use std::sync::{Arc, LazyLock, OnceLock};
use std::time::Duration;

use axum::Json;
use axum::extract::State as Extract;
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::sse::{Event, KeepAlive, Sse};
use axum::response::{IntoResponse, Response};
use serde_json::{Value, json};

use crate::scheduled::{hex, hmac};
use crate::text::setting;
use crate::threads::{array, is_active_run, latest_run};
use crate::{State, orchestration};
use browser::Browser;

/// The server's name with the agents. The UI knows its tools by it.
pub const SERVER: &str = "zerux";
/// `request_secret` waits up to an hour.
const TIMEOUT_SECS: u64 = 65 * 60;
/// Keeps a slow call's connection from looking dead.
const PING: Duration = Duration::from_secs(15);
/// JSON-RPC's code for wrong parameters, which MCP answers a tool it does not know with.
pub const UNKNOWN_TOOL: i64 = -32602;
const VERSIONS: [&str; 4] = ["2025-11-25", "2025-06-18", "2025-03-26", "2024-11-05"];
/// These only read, or ask the user themselves, so no agent needs to ask before them.
pub const HARMLESS: [&str; 8] = [
    "orchestrator_capabilities", "task_status", "list_scheduled_tasks", "zerux_project_list", "zerux_project_read", "request_secret", "preview_status", "preview_wait_for",
];

const INSTRUCTIONS: &str = "Tools of Zerux, the app this conversation runs in. `delegate_task` starts another agent in a thread of its own; its end wakes you. `schedule_task` runs a prompt later or repeatedly. `request_secret` asks the user for a password or key without it entering the chat. `zerux_project_*` list, read, add, change, delete and clone the app's projects. `preview_*` drive the browser the user sees in the app; use them only when the request asks for browser work.";

static DEFINITIONS: LazyLock<Vec<Value>> = LazyLock::new(|| serde_json::from_str(include_str!("tools.json")).expect("tools.json is a list"));

/// The desktop shell's browser, given once it is there; without it the browser tools are off.
pub type Shell = Arc<OnceLock<Arc<dyn Browser>>>;

pub struct AppTools {
    key: [u8; 32],
    port: u16,
    pub shell: Shell,
    pub tasks: delegate::Waits,
    pub tabs: browser::Tabs,
}

impl AppTools {
    pub fn new(port: u16) -> std::io::Result<AppTools> {
        let mut key = [0u8; 32];
        getrandom::fill(&mut key).map_err(std::io::Error::other)?;
        Ok(AppTools { key, port, shell: Shell::default(), tasks: Default::default(), tabs: Default::default() })
    }

    fn token(&self, thread_id: &str) -> String {
        format!("{thread_id}.{}", hex(&hmac(&self.key, thread_id.as_bytes())))
    }

    /// The server's transport for the agent of `thread_id`. The same each time while Zerux runs.
    pub fn transport(&self, thread_id: &str) -> Value {
        json!({
            "type": "http", "url": format!("http://127.0.0.1:{}/mcp", self.port), "timeoutSecs": TIMEOUT_SECS,
            "headers": [{ "name": "Authorization", "value": format!("Bearer {}", self.token(thread_id)) }],
        })
    }

    fn thread_of(&self, headers: &HeaderMap) -> Option<String> {
        let token = headers.get(header::AUTHORIZATION)?.to_str().ok()?.strip_prefix("Bearer ")?;
        let (thread_id, _) = token.rsplit_once('.')?;
        crate::scheduled::same_secret(token.as_bytes(), self.token(thread_id).as_bytes()).then(|| thread_id.to_owned())
    }
}

/// The thread whose agent calls, as it is now.
pub struct Caller {
    pub id: String,
    pub projection: Value,
}

impl Caller {
    fn load(state: &State, id: &str) -> Result<Caller, String> {
        let found = state.projects.store.thread(id).map_err(|e| format!("Thread store failed: {e}"))?;
        let projection = found.map(|(projection, _)| projection).filter(|p| p["thread"]["deletedAt"].is_null()).ok_or("This thread was deleted.")?;
        Ok(Caller { id: id.to_owned(), projection })
    }

    pub fn thread(&self) -> &Value {
        &self.projection["thread"]
    }

    pub fn project_id(&self) -> &str {
        self.thread()["projectId"].as_str().unwrap_or_default()
    }

    /// The run that is going on, else the last one: background work may call after its run.
    pub fn run_id(&self) -> Option<&str> {
        let runs = array(&self.projection, "runs");
        runs.iter().rev().find(|run| is_active_run(run)).or_else(|| latest_run(&self.projection))?["id"].as_str()
    }

    pub fn active_run(&self) -> Result<&str, String> {
        let run = array(&self.projection, "runs").iter().rev().find(|run| is_active_run(run));
        run.and_then(|run| run["id"].as_str()).ok_or_else(|| "This needs a turn that is going on.".to_owned())
    }

    /// The access asked for, the caller's own when none is. More than the caller has is refused.
    pub fn runtime_mode(&self, asked: &Value) -> Result<String, String> {
        let own = self.thread()["runtimeMode"].as_str().unwrap_or("approval-required");
        let mode = asked.as_str().filter(|mode| *mode != "inherit").unwrap_or(own);
        if rank(mode)? > rank(own)? {
            return Err(format!("Runtime mode {mode} allows more than this thread's own, {own}. Only the user can raise it."));
        }
        Ok(mode.to_owned())
    }

    pub fn interaction_mode(&self, asked: &Value) -> Result<String, String> {
        let own = self.thread()["interactionMode"].as_str().unwrap_or("default");
        match asked.as_str().filter(|mode| *mode != "inherit").unwrap_or(own) {
            "default" if own == "plan" => Err("This thread is in Plan mode, so what it starts is too.".to_owned()),
            mode @ ("default" | "plan") => Ok(mode.to_owned()),
            other => Err(format!("There is no interaction mode {other}.")),
        }
    }
}

/// How much a runtime mode allows.
fn rank(mode: &str) -> Result<usize, String> {
    ["approval-required", "auto-accept-edits", "auto", "full-access"].iter().position(|known| *known == mode).ok_or_else(|| format!("There is no runtime mode {mode}."))
}

/// What a tool gives back: data, and an image to look at.
pub struct Output {
    value: Value,
    png: Option<String>,
}

impl From<Value> for Output {
    fn from(value: Value) -> Output {
        Output { value, png: None }
    }
}

fn browser_allowed(state: &State, project_id: &str) -> bool {
    state.app_tools.shell.get().is_some() && setting(&state.settings.full(), Some(project_id), "enableAgentBrowserAccess") != false
}

async fn run(state: &Arc<State>, thread_id: &str, name: &str, input: &Value) -> Result<Output, String> {
    let caller = Caller::load(state, thread_id)?;
    match name {
        "orchestrator_capabilities" => Ok(delegate::capabilities(state, &caller, input).into()),
        "delegate_task" => delegate::delegate(state, &caller, input).await.map(Output::from),
        "task_status" => delegate::status(state, &caller, input).map(Output::from),
        "task_cancel" => delegate::cancel(state, &caller, input).await.map(Output::from),
        "create_threads" => delegate::create_threads(state, &caller, input).await.map(Output::from),
        "schedule_task" => schedule::save(state, &caller, input).await.map(Output::from),
        "list_scheduled_tasks" => schedule::list(state, &caller, input).map(Output::from),
        "delete_scheduled_task" => schedule::delete(state, &caller, input).await.map(Output::from),
        "run_scheduled_task_now" => schedule::run_now(state, &caller, input).await.map(Output::from),
        "request_secret" => secret::request(state, &caller, input).await.map(Output::from),
        "zerux_project_list" => projects::list(state, input).map(Output::from),
        "zerux_project_read" => projects::read(state, input).map(Output::from),
        "zerux_project_create" => projects::create(state, &caller, input).await.map(Output::from),
        "zerux_project_update" => projects::update(state, &caller, input).await.map(Output::from),
        "zerux_project_delete" => projects::delete(state, &caller, input).await.map(Output::from),
        "zerux_project_clone" => projects::clone(state, &caller, input).await.map(Output::from),
        _ if name.starts_with("preview_") => {
            if !browser_allowed(state, caller.project_id()) {
                return Err("The browser is off for agents here. The user can turn on \"Agent browser access\" in Settings.".to_owned());
            }
            browser::run(state, &caller, name, input).await
        }
        _ => Err(format!("There is no tool {name}.")),
    }
}

fn listed(state: &State, thread_id: &str) -> Vec<&'static Value> {
    let browser = Caller::load(state, thread_id).is_ok_and(|caller| browser_allowed(state, caller.project_id()));
    DEFINITIONS.iter().filter(|tool| browser || !tool["name"].as_str().is_some_and(|name| name.starts_with("preview_"))).collect()
}

/// `POST /mcp`: MCP's streamable HTTP, without sessions, as nothing outlives a call.
pub async fn post(Extract(state): Extract<Arc<State>>, headers: HeaderMap, Json(message): Json<Value>) -> Response {
    let Some(thread_id) = state.app_tools.thread_of(&headers) else { return StatusCode::UNAUTHORIZED.into_response() };
    let Some(id) = message.get("id").filter(|_| message["method"].is_string()).cloned() else { return StatusCode::ACCEPTED.into_response() };
    let params = message["params"].clone();
    let result = match message["method"].as_str().unwrap_or_default() {
        "initialize" => {
            let asked = params["protocolVersion"].as_str().filter(|version| VERSIONS.contains(version));
            json!({
                "protocolVersion": asked.unwrap_or(VERSIONS[1]), "capabilities": { "tools": {} }, "instructions": INSTRUCTIONS,
                "serverInfo": { "name": SERVER, "title": "Zerux", "version": env!("CARGO_PKG_VERSION") },
            })
        }
        "ping" => json!({}),
        "tools/list" => json!({ "tools": listed(&state, &thread_id) }),
        "tools/call" => {
            let name = params["name"].as_str().unwrap_or_default();
            if !DEFINITIONS.iter().any(|tool| tool["name"] == name) {
                return Json(json!({ "jsonrpc": "2.0", "id": id, "error": { "code": UNKNOWN_TOOL, "message": format!("Tool '{name}' not found") } })).into_response();
            }
            let answer = async move {
                let input = Some(&params["arguments"]).filter(|input| input.is_object()).cloned().unwrap_or_else(|| json!({}));
                let result = match run(&state, &thread_id, params["name"].as_str().unwrap_or_default(), &input).await {
                    Ok(output) => {
                        let text = json!({ "type": "text", "text": output.value.to_string() });
                        let image = output.png.map(|data| json!({ "type": "image", "data": data, "mimeType": "image/png" }));
                        let content: Vec<Value> = [text].into_iter().chain(image).collect();
                        json!({ "content": content })
                    }
                    Err(message) => json!({ "content": [{ "type": "text", "text": message }], "isError": true }),
                };
                Ok::<_, Infallible>(Event::default().event("message").data(json!({ "jsonrpc": "2.0", "id": id, "result": result }).to_string()))
            };
            // A stream, so that a call may take longer than a client waits for a reply to begin.
            return Sse::new(futures_util::stream::once(answer)).keep_alive(KeepAlive::new().interval(PING)).into_response();
        }
        other => return Json(json!({ "jsonrpc": "2.0", "id": id, "error": { "code": -32601, "message": format!("Unknown method {other}") } })).into_response(),
    };
    Json(json!({ "jsonrpc": "2.0", "id": id, "result": result })).into_response()
}

/// An id that follows from the thread and the agent's own id for the call, so that a call sent
/// again finds what the first one made.
fn id_for(caller: &Caller, tool: &str, input: &Value) -> String {
    match input["clientRequestId"].as_str() {
        Some(request) => crate::scheduled::id_for(&format!("{tool}\0{}\0{request}", caller.id)),
        None => crate::threads::new_id(),
    }
}

/// The error text of a refused command.
fn refusal(error: Value) -> String {
    error["message"].as_str().map_or_else(|| error.to_string(), str::to_owned)
}

async fn dispatch(state: &Arc<State>, command: Value) -> Result<Value, String> {
    orchestration::dispatch_command(Arc::clone(state), command).await.map_err(refusal)
}

fn text<'a>(input: &'a Value, key: &str) -> Option<&'a str> {
    input[key].as_str().map(str::trim).filter(|text| !text.is_empty())
}

fn required<'a>(input: &'a Value, key: &str) -> Result<&'a str, String> {
    text(input, key).ok_or_else(|| format!("`{key}` is missing."))
}
