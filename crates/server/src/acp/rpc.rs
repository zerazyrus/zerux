//! An ACP agent's process and the JSON-RPC it speaks over stdio, one JSON object per line.
//! Responses settle the request that asked; what the agent sends by itself goes, in order, to
//! the receiver [`Connection::start`] returns.

use std::collections::HashMap;
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::process::{ChildStdin, Command};
use tokio::sync::{mpsc, oneshot, watch};

/// How long an agent told to stop gets before it is killed.
const STOP_GRACE: Duration = Duration::from_secs(2);
/// The end of what the agent printed to stderr, kept to explain why it stopped.
const MAX_STDERR: usize = 2_000;

/// JSON-RPC's code for a method the other side lacks.
pub const NO_METHOD: i64 = -32601;
/// ACP's code for a session that needs signing in first.
const AUTH_REQUIRED: i64 = -32000;

/// How to run one agent.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Launch {
    pub binary: PathBuf,
    pub args: Vec<String>,
    /// Variables over the server's own.
    pub env: Vec<(String, OsString)>,
}

impl Launch {
    pub fn command(&self, args: &[String]) -> Command {
        let mut command = Command::new(&self.binary);
        command.args(args).envs(self.env.iter().map(|(name, value)| (name, value)));
        command
    }
}

/// Why a request got no result.
#[derive(Clone, Debug, PartialEq)]
pub struct Failure {
    /// The agent's JSON-RPC error code; 0 when it never answered.
    pub code: i64,
    pub message: String,
}

impl Failure {
    pub fn local(message: impl Into<String>) -> Failure {
        Failure { code: 0, message: message.into() }
    }

    /// The SDKs put the reason behind a generic message in `data`, as text or as `details`.
    fn of(error: &Value) -> Failure {
        let message = error["message"].as_str().unwrap_or("The agent reported an error.").trim();
        let detail = error["data"].as_str().or(error["data"]["details"].as_str()).or(error["data"]["message"].as_str()).map(str::trim).unwrap_or_default();
        let message = if detail.is_empty() || message.contains(detail) { message.to_owned() } else { format!("{message}: {detail}") };
        Failure { code: error["code"].as_i64().unwrap_or(0), message }
    }

    pub fn needs_sign_in(&self) -> bool {
        // The last two are what OMP says without a sign-in, or without one for the model's vendor.
        self.code == AUTH_REQUIRED || self.message.to_lowercase().contains("authentication required") || ["No model selected", "No API key found for "].iter().any(|said| self.message.contains(said))
    }
}

/// What the agent sent by itself.
#[derive(Debug)]
pub enum Incoming {
    Notification { method: String, params: Value },
    /// A request the agent waits on, answered with [`Connection::respond`].
    Request { id: Value, method: String, params: Value },
    /// The process ended; nothing more will come.
    Closed,
}

type Pending = HashMap<u64, oneshot::Sender<Result<Value, Failure>>>;

/// Dropped, it stops the process and whatever the process started.
pub struct Connection {
    stdin: tokio::sync::Mutex<ChildStdin>,
    next_id: AtomicU64,
    pending: Mutex<Pending>,
    closed: AtomicBool,
    stderr: Mutex<String>,
    pub pid: Option<u32>,
    _stop: watch::Sender<()>,
}

fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|p| p.into_inner())
}

/// Signals the process group `group`: agents installed by npm run behind a launcher, and only
/// the group reaches the agent itself.
pub fn signal_group(group: Option<u32>, signal: i32) {
    if let Some(group) = group.and_then(|id| i32::try_from(id).ok()).filter(|id| *id > 1) {
        // SAFETY: `kill` takes plain integers and touches no memory of ours.
        unsafe { libc::kill(-group, signal) };
    }
}

impl Connection {
    pub fn start(launch: &Launch, cwd: &Path) -> Result<(Arc<Connection>, mpsc::UnboundedReceiver<Incoming>), Failure> {
        let mut command = launch.command(&launch.args);
        command.current_dir(cwd).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped()).process_group(0).kill_on_drop(true);
        let mut child = command.spawn().map_err(|error| Failure::local(format!("Could not start {}: {error}", launch.binary.display())))?;
        let (Some(stdin), Some(stdout), Some(mut stderr)) = (child.stdin.take(), child.stdout.take(), child.stderr.take()) else {
            return Err(Failure::local("The agent has no standard input or output."));
        };
        let (stop, mut stopped) = watch::channel(());
        let pid = child.id();
        let connection = Arc::new(Connection {
            stdin: tokio::sync::Mutex::new(stdin),
            next_id: AtomicU64::new(1),
            pending: Mutex::new(HashMap::new()),
            closed: AtomicBool::new(false),
            stderr: Mutex::new(String::new()),
            pid,
            _stop: stop,
        });
        let (sender, incoming) = mpsc::unbounded_channel();

        let reader = Arc::downgrade(&connection);
        tokio::spawn(async move {
            let mut stdout = BufReader::new(stdout);
            let mut line = Vec::new();
            while matches!(stdout.read_until(b'\n', &mut line).await, Ok(read) if read > 0) {
                let message = serde_json::from_slice::<Value>(&line);
                line.clear();
                let Some(connection) = reader.upgrade() else { return };
                // Some agents print to stdout as they start; only JSON objects are messages.
                if let Ok(message @ Value::Object(_)) = message {
                    connection.dispatch(message, &sender);
                }
            }
            if let Some(connection) = reader.upgrade() {
                // The reason it stopped may still be on its way through stderr.
                tokio::time::sleep(Duration::from_millis(50)).await;
                connection.close();
            }
            let _ = sender.send(Incoming::Closed);
        });

        let printed = Arc::downgrade(&connection);
        tokio::spawn(async move {
            let mut buffer = [0; 1024];
            while let Ok(read @ 1..) = stderr.read(&mut buffer).await {
                let Some(connection) = printed.upgrade() else { return };
                let mut kept = lock(&connection.stderr);
                kept.push_str(&String::from_utf8_lossy(&buffer[..read]));
                if kept.len() > MAX_STDERR {
                    let cut = kept.len() - MAX_STDERR;
                    let cut = (cut..=kept.len()).find(|at| kept.is_char_boundary(*at)).unwrap_or(0);
                    kept.drain(..cut);
                }
            }
        });

        tokio::spawn(async move {
            let group = child.id();
            tokio::select! {
                _ = child.wait() => {}
                // Fails once the connection is dropped, which is the signal to stop.
                _ = async { while stopped.changed().await.is_ok() {} } => {
                    signal_group(group, libc::SIGTERM);
                    let _ = tokio::time::timeout(STOP_GRACE, child.wait()).await;
                }
            }
            // What the agent started must not outlive it.
            signal_group(group, libc::SIGKILL);
            let _ = child.wait().await;
        });
        Ok((connection, incoming))
    }

    fn dispatch(&self, mut message: Value, sender: &mpsc::UnboundedSender<Incoming>) {
        let id = message["id"].take();
        if let Some(method) = message["method"].as_str().map(str::to_owned) {
            let params = message["params"].take();
            let _ = sender.send(if id.is_null() { Incoming::Notification { method, params } } else { Incoming::Request { id, method, params } });
            return;
        }
        let waiting = id.as_u64().and_then(|id| lock(&self.pending).remove(&id));
        if let Some(waiting) = waiting {
            let _ = waiting.send(if message["error"].is_object() { Err(Failure::of(&message["error"])) } else { Ok(message["result"].take()) });
        }
    }

    fn close(&self) {
        self.closed.store(true, Ordering::Release);
        let failure = self.stopped();
        for (_, waiting) in lock(&self.pending).drain() {
            let _ = waiting.send(Err(failure.clone()));
        }
    }

    /// That the agent stopped, with the last thing it printed.
    pub fn stopped(&self) -> Failure {
        let printed = lock(&self.stderr);
        let last = printed.lines().rev().map(str::trim).find(|line| !line.is_empty()).unwrap_or_default();
        Failure::local(if last.is_empty() { "The agent stopped unexpectedly.".to_owned() } else { format!("The agent stopped unexpectedly: {last}") })
    }

    pub fn alive(&self) -> bool {
        !self.closed.load(Ordering::Acquire)
    }

    async fn send(&self, message: &Value) -> Result<(), Failure> {
        let mut line = message.to_string();
        line.push('\n');
        let mut stdin = self.stdin.lock().await;
        let written = async {
            stdin.write_all(line.as_bytes()).await?;
            stdin.flush().await
        };
        written.await.map_err(|_| self.stopped())
    }

    /// Sends a request; its outcome arrives on the receiver, after everything the agent sent
    /// before answering is in the incoming queue.
    pub async fn request(&self, method: &str, params: Value) -> Result<oneshot::Receiver<Result<Value, Failure>>, Failure> {
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        let (sender, outcome) = oneshot::channel();
        lock(&self.pending).insert(id, sender);
        let sent = self.send(&json!({ "jsonrpc": "2.0", "id": id, "method": method, "params": params })).await;
        // Closed between the insert and here: nothing would settle the request any more.
        if sent.is_err() || !self.alive() {
            lock(&self.pending).remove(&id);
            return Err(self.stopped());
        }
        Ok(outcome)
    }

    pub async fn notify(&self, method: &str, params: Value) {
        let _ = self.send(&json!({ "jsonrpc": "2.0", "method": method, "params": params })).await;
    }

    pub async fn respond(&self, id: &Value, result: Result<Value, Failure>) {
        let message = match result {
            Ok(result) => json!({ "jsonrpc": "2.0", "id": id, "result": result }),
            Err(failure) => json!({ "jsonrpc": "2.0", "id": id, "error": { "code": if failure.code == 0 { -32603 } else { failure.code }, "message": failure.message } }),
        };
        let _ = self.send(&message).await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_failure_tells_the_reason_the_agent_gave() {
        let failure = Failure::of(&json!({ "code": -32603, "message": "Internal error", "data": { "details": "Quota reached" } }));
        assert_eq!(failure, Failure { code: -32603, message: "Internal error: Quota reached".into() });
        assert!(Failure::of(&json!({ "code": -32000, "message": "Authentication required" })).needs_sign_in());
    }
}
