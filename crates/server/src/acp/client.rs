//! What Zerux does for an agent on its request: commands in terminals of its own (`terminal/*`),
//! and reading text files (`fs/read_text_file`).

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde_json::{Value, json};
use tokio::io::{AsyncRead, AsyncReadExt};
use tokio::sync::watch;

use super::policy::is_inside;
use super::rpc::{Failure, Launch};
use crate::acp_mcp_call::redacted;
use crate::process::{self, Signal};

const MAX_LIVE: usize = 16;
const MAX_KEPT: usize = 64;
const DEFAULT_OUTPUT: usize = 1024 * 1024;
const MAX_OUTPUT: usize = 4 * 1024 * 1024;
/// How long a command told to stop gets before it is killed.
const KILL_GRACE: Duration = Duration::from_secs(5);
/// How long output may still arrive once the command ended.
const DRAIN_GRACE: Duration = Duration::from_secs(1);
const MAX_FILE: u64 = 8 * 1024 * 1024;

const INVALID_PARAMS: i64 = -32602;

struct Terminal {
    command: String,
    output: Mutex<Output>,
    /// The exit status, once there is one.
    exit: watch::Receiver<Option<Value>>,
    kill: watch::Sender<bool>,
}

struct Output {
    bytes: Vec<u8>,
    limit: usize,
    truncated: bool,
    /// [`Launch::secret`].
    secret: String,
}

impl Output {
    fn add(&mut self, bytes: &[u8]) {
        self.bytes.extend_from_slice(bytes);
        // Cut in larger steps, so a chatty command does not move the whole buffer every time.
        if self.bytes.len() > self.limit + self.limit / 4 {
            self.trim();
        }
    }

    fn trim(&mut self) {
        if self.bytes.len() > self.limit {
            let mut cut = self.bytes.len() - self.limit;
            while cut < self.bytes.len() && self.bytes[cut] & 0b1100_0000 == 0b1000_0000 {
                cut += 1;
            }
            self.bytes.drain(..cut);
            self.truncated = true;
        }
    }

    fn text(&mut self) -> String {
        self.trim();
        redacted(String::from_utf8_lossy(&self.bytes).into_owned(), &self.secret)
    }
}

fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|p| p.into_inner())
}

/// The terminals of one agent; dropped, they stop with it.
#[derive(Default)]
pub struct Terminals {
    all: Mutex<HashMap<String, Arc<Terminal>>>,
    next: std::sync::atomic::AtomicU64,
    /// The agent sends a shell line as the command (Devin), not a program and its arguments.
    pub shell_lines: bool,
}

async fn pump(mut from: impl AsyncRead + Unpin, terminal: Arc<Terminal>) {
    let mut buffer = vec![0; 8 * 1024];
    while let Ok(read @ 1..) = from.read(&mut buffer).await {
        lock(&terminal.output).add(&buffer[..read]);
    }
}

/// The command a `terminal/create` asks for, as one line.
pub fn command_line(params: &Value) -> String {
    let args = params["args"].as_array().into_iter().flatten().filter_map(Value::as_str);
    params["command"].as_str().into_iter().chain(args).collect::<Vec<_>>().join(" ")
}

impl Terminals {
    fn get(&self, params: &Value) -> Result<Arc<Terminal>, Failure> {
        let id = params["terminalId"].as_str().unwrap_or_default();
        lock(&self.all).get(id).cloned().ok_or_else(|| Failure { code: INVALID_PARAMS, message: format!("Unknown terminal '{id}'.") })
    }

    /// `terminal/create`.
    pub fn create(&self, params: &Value, launch: &Launch, cwd: &Path) -> Result<Value, Failure> {
        let program = params["command"].as_str().filter(|command| !command.trim().is_empty()).ok_or(Failure { code: INVALID_PARAMS, message: "The terminal has no command.".into() })?;
        let args: Vec<&str> = params["args"].as_array().into_iter().flatten().filter_map(Value::as_str).collect();
        let mut all = lock(&self.all);
        if all.len() >= MAX_KEPT || all.values().filter(|terminal| terminal.exit.borrow().is_none()).count() >= MAX_LIVE {
            return Err(Failure::local("Too many terminals are open. Release some first."));
        }
        let mut command = if self.shell_lines && args.is_empty() {
            process::shell(program)
        } else {
            let mut command = process::background(program);
            command.args(&args);
            command
        };
        let folder = params["cwd"].as_str().map_or_else(|| cwd.to_owned(), PathBuf::from);
        command.envs(launch.env.iter().map(|(name, value)| (name, value))).current_dir(folder);
        for variable in params["env"].as_array().into_iter().flatten() {
            if let (Some(name), Some(value)) = (variable["name"].as_str().filter(|name| !name.is_empty() && !name.contains(['=', '\0'])), variable["value"].as_str()) {
                command.env(name, value);
            }
        }
        command.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped()).kill_on_drop(true);
        let (mut child, group) = process::spawn_group(&mut command).map_err(|error| Failure::local(format!("Could not start '{program}': {error}")))?;
        let (exited, exit) = watch::channel(None);
        let (kill, mut killed) = watch::channel(false);
        let limit = params["outputByteLimit"].as_u64().map_or(DEFAULT_OUTPUT, |limit| (limit as usize).min(MAX_OUTPUT));
        let output = Output { bytes: Vec::new(), limit, truncated: false, secret: launch.secret() };
        let terminal = Arc::new(Terminal { command: command_line(params), output: Mutex::new(output), exit, kill });
        let id = format!("terminal-{}", self.next.fetch_add(1, std::sync::atomic::Ordering::Relaxed) + 1);
        let stdout = child.stdout.take().map(|out| tokio::spawn(pump(out, Arc::clone(&terminal))));
        let stderr = child.stderr.take().map(|err| tokio::spawn(pump(err, Arc::clone(&terminal))));
        tokio::spawn(async move {
            let status = tokio::select! {
                status = child.wait() => status,
                // Told to stop, or released with the agent.
                _ = async { while !*killed.borrow() && killed.changed().await.is_ok() {} } => {
                    group.signal(Signal::Terminate);
                    match tokio::time::timeout(KILL_GRACE, child.wait()).await {
                        Ok(status) => status,
                        Err(_) => {
                            group.signal(Signal::Kill);
                            child.wait().await
                        }
                    }
                }
            };
            // A process left behind may hold the pipes open for good.
            let pumps = [stdout, stderr].into_iter().flatten().collect::<Vec<_>>();
            let stops: Vec<_> = pumps.iter().map(|pump| pump.abort_handle()).collect();
            let _ = tokio::time::timeout(DRAIN_GRACE, async { for pump in pumps { let _ = pump.await; } }).await;
            stops.iter().for_each(|pump| pump.abort());
            let status = status.ok();
            #[cfg(unix)]
            let signal = status.and_then(|status| std::os::unix::process::ExitStatusExt::signal(&status));
            #[cfg(windows)]
            let signal = None::<i32>;
            let _ = exited.send(Some(json!({ "exitCode": status.and_then(|status| status.code()), "signal": signal.map(|signal| signal.to_string()) })));
        });
        all.insert(id.clone(), terminal);
        Ok(json!({ "terminalId": id }))
    }

    /// `terminal/output`, `kill` and `release`.
    pub fn answer(&self, method: &str, params: &Value) -> Result<Value, Failure> {
        let terminal = self.get(params)?;
        match method {
            "terminal/output" => {
                let mut output = lock(&terminal.output);
                let mut answer = json!({ "output": output.text(), "truncated": output.truncated });
                if let Some(exit) = &*terminal.exit.borrow() {
                    answer["exitStatus"] = exit.clone();
                }
                Ok(answer)
            }
            _ => {
                let _ = terminal.kill.send(true);
                if method == "terminal/release" {
                    lock(&self.all).remove(params["terminalId"].as_str().unwrap_or_default());
                }
                Ok(json!({}))
            }
        }
    }

    /// `terminal/wait_for_exit`: resolves when the command ends.
    pub fn wait(&self, params: &Value) -> Result<impl Future<Output = Value> + Send + use<>, Failure> {
        let mut exit = self.get(params)?.exit.clone();
        Ok(async move {
            let ended = exit.wait_for(Option::is_some).await.ok().and_then(|status| status.clone());
            ended.unwrap_or_else(|| json!({ "exitCode": null, "signal": null }))
        })
    }

    /// The command, output so far and exit code of terminal `id`.
    pub fn snapshot(&self, id: &str) -> Option<(String, String, Option<i64>)> {
        let terminal = lock(&self.all).get(id).cloned()?;
        let output = lock(&terminal.output).text();
        let code = terminal.exit.borrow().as_ref().and_then(|exit| exit["exitCode"].as_i64());
        Some((terminal.command.clone(), output, code))
    }
}

/// `fs/read_text_file`, inside the session's folder only.
pub fn read_text_file(params: &Value, cwd: &Path) -> Result<Value, Failure> {
    let path = params["path"].as_str().unwrap_or_default();
    let refuse = |message: String| Failure { code: INVALID_PARAMS, message };
    if path.is_empty() || !is_inside(cwd, path) {
        return Err(refuse(format!("Path '{path}' is outside the session workspace.")));
    }
    let file = cwd.join(path);
    let meta = std::fs::metadata(&file).map_err(|_| Failure { code: -32002, message: format!("File '{path}' not found.") })?;
    if !meta.is_file() || meta.len() > MAX_FILE {
        return Err(refuse(format!("File '{path}' is not a readable text file under {MAX_FILE} bytes.")));
    }
    let bytes = std::fs::read(&file).map_err(|error| Failure::local(format!("Could not read '{path}': {error}")))?;
    let text = String::from_utf8(bytes).ok().filter(|text| !text.contains('\0')).ok_or_else(|| refuse(format!("File '{path}' is not a UTF-8 text file.")))?;
    let (line, limit) = (params["line"].as_u64(), params["limit"].as_u64());
    if line.is_none() && limit.is_none() {
        return Ok(json!({ "content": text }));
    }
    let skipped = line.unwrap_or(1).saturating_sub(1) as usize;
    let lines: Vec<&str> = text.split('\n').skip(skipped).take(limit.map_or(usize::MAX, |limit| limit as usize)).collect();
    Ok(json!({ "content": lines.join("\n") }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn a_command_runs_and_ends() {
        let terminals = Terminals::default();
        let made = terminals.create(&json!({ "command": "sh", "args": ["-c", "echo $WORD; exit 3"], "env": [{ "name": "WORD", "value": "hi" }] }), &Launch::default(), Path::new("/")).unwrap();
        assert_eq!(terminals.wait(&made).unwrap().await["exitCode"], 3);
        assert_eq!(terminals.answer("terminal/output", &made).unwrap()["output"], "hi\n");
        terminals.answer("terminal/release", &made).unwrap();
        assert!(terminals.answer("terminal/output", &made).is_err());
    }

    #[tokio::test]
    async fn a_killed_command_takes_what_it_started_with_it() {
        let terminals = Terminals::default();
        let made = terminals.create(&json!({ "command": "sh", "args": ["-c", "sleep 60 & wait"] }), &Launch::default(), Path::new("/")).unwrap();
        terminals.answer("terminal/kill", &made).unwrap();
        let exit = tokio::time::timeout(Duration::from_secs(4), terminals.wait(&made).unwrap()).await.unwrap();
        #[cfg(unix)]
        assert_eq!(exit["signal"], libc::SIGTERM.to_string());
        #[cfg(windows)]
        assert!(exit["exitCode"].is_number());
    }

    #[test]
    fn output_keeps_its_end_in_whole_characters() {
        let mut output = Output { bytes: Vec::new(), limit: 4, truncated: false, secret: String::new() };
        output.add("aađđ".as_bytes());
        assert_eq!((output.text(), output.truncated), ("đđ".to_owned(), true));
        output.add("x".as_bytes());
        assert_eq!(output.text(), "đx");
    }

    #[test]
    fn files_are_read_by_line_and_only_inside() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("a.txt"), "1\n2\n3").unwrap();
        let read = |params: Value| read_text_file(&params, dir.path());
        assert_eq!(read(json!({ "path": "a.txt", "line": 2, "limit": 1 })).unwrap()["content"], "2");
        assert_eq!(read(json!({ "path": "/etc/hosts" })).unwrap_err().code, INVALID_PARAMS);
    }
}
