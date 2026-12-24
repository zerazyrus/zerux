//! A `claude` child speaking stream-json, as the Claude Agent SDK drives it: one JSON object per
//! line each way. Answers to Zerux's own control requests (`initialize`, `interrupt`) settle
//! the request that asked; every other line goes to the run reading [`Incoming`].

use std::collections::HashMap;
use std::path::PathBuf;
use std::process::Stdio;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, Weak};
use std::time::Duration;

use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::process::{Child, ChildStdin};
use tokio::sync::{mpsc, oneshot};
use tokio::time::Instant;

use crate::instances::Program;

/// How long the CLI gets to answer a control request.
const REQUEST_TIMEOUT: Duration = Duration::from_secs(30);
/// How long the CLI gets to exit after its input ends, before it is killed.
const EXIT_GRACE: Duration = Duration::from_secs(5);
/// How long the process stays for an MCP app after the last it asked for.
const APPS_KEEP: Duration = Duration::from_secs(5 * 60);
/// The end of stderr kept, to explain a CLI that stopped.
const STDERR_TAIL: usize = 4 * 1024;

/// The SDK names itself to the CLI by these; the CLI then speaks to a host, not a terminal.
const ENTRYPOINT: &str = "sdk-ts";
const SDK_VERSION: &str = "0.3.321";

pub struct Launch {
    pub program: Program,
    pub cwd: PathBuf,
    /// Arguments after the stream-json ones.
    pub args: Vec<String>,
    /// The thread the CLI works for, which the servers it starts are listed under.
    pub thread_id: Option<String>,
}

#[derive(Debug)]
pub enum Incoming {
    Message(Value),
    /// The CLI's output ended; `stderr` holds the end of what it printed there.
    Closed { stderr: String },
}

pub struct Cli {
    stdin: tokio::sync::Mutex<Option<ChildStdin>>,
    child: Mutex<Option<Child>>,
    pending: Mutex<HashMap<String, oneshot::Sender<Result<Value, String>>>>,
    next_id: AtomicU64,
    serves_apps: AtomicBool,
    /// Until when an MCP app may ask something of the process.
    apps_until: Mutex<Option<Instant>>,
}

fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|p| p.into_inner())
}

/// The text of a control request the CLI refused.
fn refusal(response: &Value) -> String {
    response["error"].as_str().unwrap_or("Claude refused the request.").to_owned()
}

impl Cli {
    /// Starts the CLI; its messages arrive on the receiver.
    pub fn start(launch: &Launch) -> Result<(Arc<Cli>, mpsc::UnboundedReceiver<Incoming>), String> {
        let mut command = launch.program.command();
        command
            .args(["--output-format", "stream-json", "--verbose", "--input-format", "stream-json"])
            .args(&launch.args)
            .args(&launch.program.args)
            .current_dir(&launch.cwd)
            .env("CLAUDE_CODE_ENTRYPOINT", ENTRYPOINT)
            .env("CLAUDE_AGENT_SDK_VERSION", SDK_VERSION)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        if let Some(thread_id) = &launch.thread_id {
            command.env(crate::local_servers::THREAD_ENV, thread_id);
        }
        let mut child = command.spawn().map_err(|error| format!("Could not start Claude: {error}"))?;
        let stdin = child.stdin.take();
        let stdout = child.stdout.take().ok_or("Claude has no output.")?;
        let stderr = child.stderr.take().ok_or("Claude has no error output.")?;
        let cli = Arc::new(Cli {
            stdin: tokio::sync::Mutex::new(stdin),
            child: Mutex::new(Some(child)),
            pending: Mutex::new(HashMap::new()),
            next_id: AtomicU64::new(1),
            serves_apps: AtomicBool::new(false),
            apps_until: Mutex::new(None),
        });
        let tail = Arc::new(Mutex::new(String::new()));
        let sink = Arc::clone(&tail);
        tokio::spawn(async move {
            let mut lines = BufReader::new(stderr).lines();
            while let Ok(Some(line)) = lines.next_line().await {
                let mut tail = lock(&sink);
                tail.push_str(&line);
                tail.push('\n');
                if tail.len() > STDERR_TAIL {
                    let mut cut = tail.len() - STDERR_TAIL;
                    while !tail.is_char_boundary(cut) {
                        cut += 1;
                    }
                    tail.drain(..cut);
                }
            }
        });
        let (sender, receiver) = mpsc::unbounded_channel();
        tokio::spawn(read_loop(Arc::downgrade(&cli), BufReader::new(stdout), sender, tail));
        Ok((cli, receiver))
    }

    async fn write(&self, message: &Value) -> Result<(), String> {
        let mut line = message.to_string();
        line.push('\n');
        let mut stdin = self.stdin.lock().await;
        let stdin = stdin.as_mut().ok_or("Claude's input has ended.")?;
        stdin.write_all(line.as_bytes()).await.map_err(|_| "Claude stopped.".to_owned())?;
        stdin.flush().await.map_err(|_| "Claude stopped.".to_owned())
    }

    /// Sends control request `request` (its `subtype` and fields) and waits for the answer.
    pub async fn request(&self, request: Value) -> Result<Value, String> {
        self.request_within(request, REQUEST_TIMEOUT).await
    }

    pub async fn request_within(&self, request: Value, limit: Duration) -> Result<Value, String> {
        let id = format!("zerux-{}", self.next_id.fetch_add(1, Ordering::Relaxed));
        let (sender, answer) = oneshot::channel();
        lock(&self.pending).insert(id.clone(), sender);
        if let Err(error) = self.write(&json!({ "type": "control_request", "request_id": id, "request": request })).await {
            lock(&self.pending).remove(&id);
            return Err(error);
        }
        match tokio::time::timeout(limit, answer).await {
            Ok(Ok(result)) => result,
            Ok(Err(_)) => Err("Claude stopped.".to_owned()),
            Err(_) => {
                lock(&self.pending).remove(&id);
                Err("Claude did not answer in time.".to_owned())
            }
        }
    }

    /// Answers the CLI's control request `request_id`: `Ok` with the response body, or `Err`.
    pub async fn respond(&self, request_id: &str, result: Result<Value, String>) -> Result<(), String> {
        let response = match result {
            Ok(body) => json!({ "subtype": "success", "request_id": request_id, "response": body }),
            Err(error) => json!({ "subtype": "error", "request_id": request_id, "error": error }),
        };
        self.write(&json!({ "type": "control_response", "response": response })).await
    }

    /// A message from the user as content blocks, the text last, known to the CLI as `uuid`: it starts the next turn, or with
    /// `steer` joins the running one once the current tool or reply is done.
    pub async fn send_user(&self, content: Value, uuid: &str, steer: bool) -> Result<(), String> {
        let is_path = content.as_array().and_then(|blocks| blocks.last()).and_then(|block| block["text"].as_str()).is_some_and(|text| text.starts_with('/'));
        let mut message = json!({
            "type": "user", "session_id": "", "parent_tool_use_id": null, "uuid": uuid,
            "message": { "role": "user", "content": content },
        });
        if steer {
            message["priority"] = json!("next");
            // The CLI would keep a message that starts with a path for a turn of its own.
            if is_path {
                message["client_composed"] = json!(true);
            }
        }
        self.write(&message).await
    }

    pub fn serves_apps(&self) -> bool {
        self.serves_apps.load(Ordering::Relaxed)
    }

    /// Keeps the process a while for the MCP apps it showed.
    pub fn keep_for_apps(&self) {
        *lock(&self.apps_until) = Some(Instant::now() + APPS_KEEP);
    }

    pub fn apps_until(&self) -> Option<Instant> {
        lock(&self.apps_until).filter(|until| *until > Instant::now())
    }

    pub fn process(&self) -> Option<u32> {
        lock(&self.child).as_ref()?.id()
    }

    /// Ends the CLI's input, then its process: the CLI exits by itself once its input ends;
    /// one that does not is killed.
    pub async fn close(&self) {
        self.stdin.lock().await.take();
        let child = lock(&self.child).take();
        if let Some(mut child) = child {
            if tokio::time::timeout(EXIT_GRACE, child.wait()).await.is_err() {
                let _ = child.kill().await;
            }
        }
    }
}

async fn read_loop(cli: Weak<Cli>, stdout: BufReader<tokio::process::ChildStdout>, sender: mpsc::UnboundedSender<Incoming>, stderr: Arc<Mutex<String>>) {
    let mut lines = stdout.lines();
    while let Ok(Some(line)) = lines.next_line().await {
        let Ok(message) = serde_json::from_str::<Value>(&line) else {
            // The CLI prints a few plain lines too ("No conversation found…"): kept with stderr.
            let mut tail = lock(&stderr);
            tail.push_str(&line);
            tail.push('\n');
            continue;
        };
        if message["type"] == "control_response" {
            let response = &message["response"];
            let waiting = response["request_id"].as_str().and_then(|id| cli.upgrade().and_then(|cli| lock(&cli.pending).remove(id)));
            if let Some(waiting) = waiting {
                let _ = waiting.send(if response["subtype"] == "success" { Ok(response["response"].clone()) } else { Err(refusal(response)) });
                continue;
            }
        }
        if message["type"] == "system" && message["subtype"] == "init" {
            if let Some(cli) = cli.upgrade() {
                cli.serves_apps.store(super::apps::supported(&message), Ordering::Relaxed);
            }
        }
        if sender.send(Incoming::Message(message)).is_err() {
            break;
        }
    }
    if let Some(cli) = cli.upgrade() {
        lock(&cli.pending).clear();
    }
    let stderr = lock(&stderr).trim().to_owned();
    let _ = sender.send(Incoming::Closed { stderr });
}
