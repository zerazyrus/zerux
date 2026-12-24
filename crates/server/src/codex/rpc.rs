//! A `codex app-server` child and the JSON-RPC it speaks over stdio: one JSON object per line.
//! Responses settle the request that asked; notifications and the server's own requests go to
//! the route of the Codex thread they name, or to `global` (sign-in notifications) when none.

use std::collections::{HashMap, VecDeque};
use std::process::Stdio;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, Weak};
use std::time::Duration;

use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::process::{Child, ChildStdin};
use tokio::sync::{broadcast, mpsc, oneshot};

use crate::mcp_apps::page;
use crate::tools::Tools;
use crate::instances::Program;

/// How long a request waits for its response.
const REQUEST_TIMEOUT: Duration = Duration::from_secs(60);
/// Notifications kept of threads nobody follows yet, at most.
const MAX_EARLY: usize = 1024;

/// What Codex sent that belongs to one Codex thread.
#[derive(Debug)]
pub enum Incoming {
    Notification { method: String, params: Value },
    /// A request Codex waits on, answered with [`AppServer::respond`].
    Request { id: Value, method: String, params: Value },
    /// The process ended; nothing more will come.
    Closed,
}

pub struct AppServer {
    stdin: tokio::sync::Mutex<ChildStdin>,
    next_id: AtomicU64,
    pending: Mutex<HashMap<u64, oneshot::Sender<Result<Value, String>>>>,
    routes: Mutex<HashMap<String, mpsc::UnboundedSender<Incoming>>>,
    /// What a subagent's thread said before the turn that started it learned of the thread.
    early: Mutex<VecDeque<(String, Incoming)>>,
    /// Notifications that name no routed thread, such as `account/login/completed`.
    pub global: broadcast::Sender<(String, Value)>,
    closed: AtomicBool,
    /// Codex threads this process has started or resumed, with the tools each was given.
    loaded: Mutex<HashMap<String, Tools>>,
    /// Killed when the last handle goes.
    child: Mutex<Child>,
    /// Names this process for the UI (`responseCapability.providerSessionId`).
    pub session_id: String,
}

fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|p| p.into_inner())
}

impl AppServer {
    /// Starts `codex app-server` and runs the `initialize` handshake.
    pub async fn start(program: &Program) -> Result<Arc<AppServer>, String> {
        let mut command = program.command();
        command.arg("app-server").args(&program.args).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null()).kill_on_drop(true);
        let mut child = command.spawn().map_err(|error| format!("Could not start Codex ({}): {error}", program.binary.display()))?;
        let stdin = child.stdin.take().ok_or("Codex has no stdin")?;
        let stdout = child.stdout.take().ok_or("Codex has no stdout")?;
        let server = Arc::new(AppServer {
            stdin: tokio::sync::Mutex::new(stdin),
            next_id: AtomicU64::new(1),
            pending: Mutex::new(HashMap::new()),
            routes: Mutex::new(HashMap::new()),
            early: Mutex::new(VecDeque::new()),
            global: broadcast::channel(64).0,
            closed: AtomicBool::new(false),
            loaded: Mutex::new(HashMap::new()),
            child: Mutex::new(child),
            session_id: uuid::Uuid::new_v4().to_string(),
        });
        tokio::spawn(read_loop(Arc::downgrade(&server), BufReader::new(stdout)));
        let info = json!({
            "clientInfo": { "name": "zerux", "title": "Zerux", "version": env!("CARGO_PKG_VERSION") },
            // MCP servers are told that their tools may show pages.
            "capabilities": { "experimentalApi": true, "extensions": { (page::EXTENSION): { "mimeTypes": [page::MIME] } } },
        });
        server.request("initialize", info).await?;
        server.notify("initialized", Value::Null).await?;
        Ok(server)
    }

    pub fn process(&self) -> Option<u32> {
        lock(&self.child).id()
    }

    pub fn alive(&self) -> bool {
        !self.closed.load(Ordering::Acquire)
    }

    pub fn has_routes(&self) -> bool {
        !lock(&self.routes).is_empty()
    }

    async fn send(&self, message: &Value) -> Result<(), String> {
        let mut line = serde_json::to_vec(message).map_err(|e| e.to_string())?;
        line.push(b'\n');
        let mut stdin = self.stdin.lock().await;
        stdin.write_all(&line).await.map_err(|e| format!("Codex stopped: {e}"))?;
        stdin.flush().await.map_err(|e| format!("Codex stopped: {e}"))
    }

    /// Sends a request and waits for its result; a JSON-RPC error comes back as its message.
    pub async fn request(&self, method: &str, params: Value) -> Result<Value, String> {
        self.request_within(method, params, REQUEST_TIMEOUT).await
    }

    pub async fn request_within(&self, method: &str, params: Value, limit: Duration) -> Result<Value, String> {
        if !self.alive() {
            return Err("Codex stopped.".to_owned());
        }
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        let (tx, rx) = oneshot::channel();
        lock(&self.pending).insert(id, tx);
        let message = json!({ "id": id, "method": method, "params": params });
        if let Err(error) = self.send(&message).await {
            lock(&self.pending).remove(&id);
            return Err(error);
        }
        match tokio::time::timeout(limit, rx).await {
            Ok(Ok(result)) => result,
            Ok(Err(_)) => Err("Codex stopped.".to_owned()),
            Err(_) => {
                lock(&self.pending).remove(&id);
                Err(format!("Codex did not answer {method} in time."))
            }
        }
    }

    pub async fn notify(&self, method: &str, params: Value) -> Result<(), String> {
        let mut message = json!({ "method": method });
        if !params.is_null() {
            message["params"] = params;
        }
        self.send(&message).await
    }

    /// Answers a request Codex sent.
    pub async fn respond(&self, id: &Value, result: Result<Value, (i64, String)>) -> Result<(), String> {
        let message = match result {
            Ok(result) => json!({ "id": id, "result": result }),
            Err((code, message)) => json!({ "id": id, "error": { "code": code, "message": message } }),
        };
        self.send(&message).await
    }

    /// Sends what Codex says about `thread_id` to the returned receiver, until it is dropped
    /// or another route takes the thread.
    pub fn route(&self, thread_id: &str) -> mpsc::UnboundedReceiver<Incoming> {
        let (tx, rx) = mpsc::unbounded_channel();
        if self.alive() {
            lock(&self.routes).insert(thread_id.to_owned(), tx);
        } else {
            let _ = tx.send(Incoming::Closed);
        }
        rx
    }

    /// Sends what Codex says about `thread_id` to the route of `parent` too.
    pub fn follow(&self, thread_id: &str, parent: &str) {
        let mut routes = lock(&self.routes);
        if routes.contains_key(thread_id) {
            return;
        }
        let Some(route) = routes.get(parent).cloned() else { return };
        let mut early = lock(&self.early);
        for (thread, message) in std::mem::take(&mut *early) {
            if thread == thread_id {
                let _ = route.send(message);
            } else {
                early.push_back((thread, message));
            }
        }
        routes.insert(thread_id.to_owned(), route);
    }

    /// Ends the route of `thread_id`, with those of its subagents.
    pub fn unroute(&self, thread_id: &str) {
        let mut routes = lock(&self.routes);
        if let Some(route) = routes.remove(thread_id) {
            routes.retain(|_, other| !other.same_channel(&route));
        }
        if routes.is_empty() {
            *lock(&self.early) = VecDeque::new();
        }
    }

    /// The tools the thread was loaded with; None when this process does not have it.
    pub fn loaded_with(&self, thread_id: &str) -> Option<Tools> {
        lock(&self.loaded).get(thread_id).cloned()
    }

    pub fn mark_loaded(&self, thread_id: &str, tools: &Tools) {
        lock(&self.loaded).insert(thread_id.to_owned(), tools.clone());
    }

    /// Lets the thread go, so that it can be resumed with other settings.
    pub async fn unload(&self, thread_id: &str) -> Result<(), String> {
        self.request("thread/unsubscribe", json!({ "threadId": thread_id })).await?;
        lock(&self.loaded).remove(thread_id);
        Ok(())
    }

    /// Hands `message` on; returns the error to send back for a request nothing here takes.
    fn dispatch(&self, message: Value) -> Option<(Value, String)> {
        let id = message.get("id").cloned();
        let method = message.get("method").and_then(Value::as_str).map(str::to_owned);
        match (id, method) {
            (Some(id), None) => {
                let Some(sender) = id.as_u64().and_then(|id| lock(&self.pending).remove(&id)) else { return None };
                let result = match message.get("error") {
                    Some(error) => Err(error["message"].as_str().unwrap_or("Codex refused the request.").to_owned()),
                    None => Ok(message.get("result").cloned().unwrap_or(Value::Null)),
                };
                let _ = sender.send(result);
                None
            }
            (id, Some(method)) => {
                let params = message.get("params").cloned().unwrap_or(Value::Null);
                let routes = lock(&self.routes);
                let route = params["threadId"].as_str().and_then(|thread| routes.get(thread).cloned());
                let incoming = match &id {
                    Some(id) => Incoming::Request { id: id.clone(), method: method.clone(), params: params.clone() },
                    None => Incoming::Notification { method: method.clone(), params: params.clone() },
                };
                if let Some(route) = route {
                    if route.send(incoming).is_ok() {
                        return None;
                    }
                }
                if let (None, Some(thread), false) = (&id, params["threadId"].as_str(), routes.is_empty()) {
                    let mut early = lock(&self.early);
                    if early.len() == MAX_EARLY {
                        early.pop_front();
                    }
                    early.push_back((thread.to_owned(), Incoming::Notification { method: method.clone(), params: params.clone() }));
                }
                drop(routes);
                match id {
                    // A request nobody here can answer would hold Codex's turn forever.
                    Some(id) => Some((id, format!("Zerux does not handle {method}."))),
                    None => {
                        let _ = self.global.send((method, params));
                        None
                    }
                }
            }
            (None, None) => None,
        }
    }

    fn close(&self) {
        self.closed.store(true, Ordering::Release);
        for (_, sender) in lock(&self.pending).drain() {
            let _ = sender.send(Err("Codex stopped.".to_owned()));
        }
        for (_, route) in lock(&self.routes).drain() {
            let _ = route.send(Incoming::Closed);
        }
    }
}

async fn read_loop(server: Weak<AppServer>, stdout: BufReader<tokio::process::ChildStdout>) {
    let mut lines = stdout.lines();
    while let Ok(Some(line)) = lines.next_line().await {
        let Some(server) = server.upgrade() else { return };
        match serde_json::from_str::<Value>(&line) {
            Ok(message) => {
                if let Some((id, refusal)) = server.dispatch(message) {
                    let _ = server.respond(&id, Err((-32601, refusal))).await;
                }
            }
            Err(_) => eprintln!("[codex] not JSON: {}", line.chars().take(200).collect::<String>()),
        }
    }
    if let Some(server) = server.upgrade() {
        server.close();
    }
}
