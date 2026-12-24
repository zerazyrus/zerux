//! Running `git` the way every VCS method does: no prompts, plain-English messages, a deadline,
//! and failures reported as

use std::path::Path;
use std::process::Stdio;
use std::time::Duration;

use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncRead, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::sync::mpsc::UnboundedSender;
use zerux_protocol::Exit;

pub struct Output {
    pub code: Option<i32>,
    pub stdout: String,
    pub stderr: String,
    /// stdout ran past the limit it was given and was cut there.
    pub truncated: bool,
}

impl Output {
    pub fn ok(&self) -> bool {
        self.code == Some(0)
    }
}

/// Reads run with this deadline; commands that change the checkout get none, so a big checkout is
/// never killed half-written.
pub const READ: Option<Duration> = Some(Duration::from_secs(30));

/// What a run needs beyond its arguments.
#[derive(Default)]
pub struct Extra<'a> {
    pub env: &'a [(&'a str, &'a str)],
    pub stdin: Option<&'a str>,
    /// Keep at most this many bytes of stdout; git is stopped once it writes more.
    pub max_stdout: Option<usize>,
}

/// Runs `git args` in `cwd`. Err when git could not be started or ran past `timeout`.
pub async fn run(cwd: &Path, args: &[&str], timeout: Option<Duration>) -> Result<Output, String> {
    run_with(cwd, args, timeout, Extra::default()).await
}

pub async fn run_with(cwd: &Path, args: &[&str], timeout: Option<Duration>, extra: Extra<'_>) -> Result<Output, String> {
    let mut command = tokio::process::Command::new("git");
    command
        .args(args)
        .current_dir(cwd)
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GIT_OPTIONAL_LOCKS", "0")
        .env("LC_ALL", "C")
        .envs(extra.env.iter().copied())
        .stdin(if extra.stdin.is_some() { Stdio::piped() } else { Stdio::null() })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    let work = collect(command, extra.stdin, extra.max_stdout);
    let output = match timeout {
        Some(limit) => tokio::time::timeout(limit, work).await.map_err(|_| format!("git {} took too long", args.first().unwrap_or(&"")))?,
        None => work.await,
    };
    output.map_err(|e| format!("Could not run git: {e}"))
}

async fn collect(mut command: tokio::process::Command, stdin: Option<&str>, max_stdout: Option<usize>) -> std::io::Result<Output> {
    let mut child = command.spawn()?;
    let (input, out, err) = (child.stdin.take(), child.stdout.take(), child.stderr.take());
    let feed = async {
        if let (Some(mut input), Some(text)) = (input, stdin) {
            // A git that stops reading reports why on stderr.
            let _ = input.write_all(text.as_bytes()).await;
        }
    };
    let limit = max_stdout.unwrap_or(usize::MAX);
    let read_out = async {
        let mut bytes = Vec::new();
        if let Some(out) = out {
            out.take((limit as u64).saturating_add(1)).read_to_end(&mut bytes).await?;
        }
        std::io::Result::Ok(bytes)
    };
    let read_err = async {
        let mut bytes = Vec::new();
        if let Some(mut err) = err {
            err.read_to_end(&mut bytes).await?;
        }
        std::io::Result::Ok(bytes)
    };
    // Past the limit `read_out` closes the pipe, which ends git.
    let ((), stdout, stderr) = tokio::join!(feed, read_out, read_err);
    let (mut stdout, stderr) = (stdout?, stderr?);
    let truncated = stdout.len() > limit;
    let status = child.wait().await?;
    if truncated {
        stdout.truncate(limit);
        if let Err(error) = std::str::from_utf8(&stdout) {
            if error.error_len().is_none() {
                stdout.truncate(error.valid_up_to());
            }
        }
    }
    Ok(Output {
        code: if truncated { Some(0) } else { status.code() },
        stdout: String::from_utf8_lossy(&stdout).into_owned(),
        stderr: String::from_utf8_lossy(&stderr).into_owned(),
        truncated,
    })
}

/// Runs a read and returns its stdout when it succeeded.
pub async fn read(cwd: &Path, args: &[&str]) -> Option<String> {
    run(cwd, args, READ).await.ok().filter(Output::ok).map(|o| o.stdout)
}

/// What a failed run says: git's own message (its first lines), else `fallback`.
pub fn detail(output: &Output, fallback: &str) -> String {
    let text: Vec<&str> = output.stderr.lines().map(str::trim).filter(|l| !l.is_empty() && !l.starts_with("hint:")).take(3).collect();
    if text.is_empty() { fallback.to_owned() } else { text.join("\n") }
}

/// A `GitCommandError`.
pub fn error(operation: &str, command: &str, cwd: &str, detail: impl Into<String>) -> Value {
    json!({ "_tag": "GitCommandError", "operation": operation, "command": command, "cwd": cwd, "detail": detail.into() })
}

/// The error of a run that failed or could not start.
pub fn failure(operation: &str, command: &str, cwd: &str, result: &Result<Output, String>, fallback: &str) -> Value {
    match result {
        Ok(output) => {
            let mut value = error(operation, command, cwd, detail(output, fallback));
            value["exitCode"] = json!(output.code);
            value["stdoutLength"] = json!(output.stdout.len());
            value["stderrLength"] = json!(output.stderr.len());
            value
        }
        Err(message) => error(operation, command, cwd, message.clone()),
    }
}

pub fn failed(operation: &str, command: &str, cwd: &str, result: &Result<Output, String>, fallback: &str) -> Exit {
    Exit::fail(failure(operation, command, cwd, result, fallback))
}

/// A line git or one of its hooks printed, with the stream it came on.
pub type Line = (&'static str, String);

/// Runs a commit or push, passing on each line as it is printed. Hooks run with the login
/// `PATH`, so they find `node` and the like when the app was opened from the Dock.
pub async fn run_live(cwd: &Path, args: &[&str], stdin: Option<&str>, lines: &UnboundedSender<Line>) -> Result<Output, String> {
    let mut command = tokio::process::Command::new("git");
    command
        .args(args)
        .current_dir(cwd)
        .env("GIT_TERMINAL_PROMPT", "0")
        .stdin(if stdin.is_some() { Stdio::piped() } else { Stdio::null() })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    if let Some(path) = crate::agent::login_path().await {
        command.env("PATH", path);
    }
    let started = |e: std::io::Error| format!("Could not run git: {e}");
    let mut child = command.spawn().map_err(started)?;
    let (input, out, err) = (child.stdin.take(), child.stdout.take(), child.stderr.take());
    let feed = async {
        if let (Some(mut input), Some(text)) = (input, stdin) {
            let _ = input.write_all(text.as_bytes()).await;
        }
    };
    let ((), stdout, stderr) = tokio::join!(feed, forward(out, "stdout", lines), forward(err, "stderr", lines));
    let status = child.wait().await.map_err(started)?;
    Ok(Output { code: status.code(), stdout, stderr, truncated: false })
}

async fn forward(stream: Option<impl AsyncRead + Unpin>, name: &'static str, lines: &UnboundedSender<Line>) -> String {
    let mut text = String::new();
    let Some(stream) = stream else { return text };
    let mut reader = BufReader::new(stream);
    let mut bytes = Vec::new();
    while reader.read_until(b'\n', &mut bytes).await.is_ok_and(|n| n > 0) {
        let line = String::from_utf8_lossy(&bytes);
        let line = line.trim_end();
        text.push_str(line);
        text.push('\n');
        let _ = lines.send((name, line.to_owned()));
        bytes.clear();
    }
    text
}

/// Why a remote refused, by what git printed.
pub fn reason(stderr: &str) -> Option<&'static str> {
    let reasons = [
        ("non-fast-forward", "push_rejected_non_fast_forward"),
        ("(fetch first)", "push_rejected_non_fast_forward"),
        ("[remote rejected]", "push_rejected_by_remote"),
        ("Host key verification failed", "host_key_unverified"),
        ("Permission denied (publickey", "authentication_failed"),
        ("Authentication failed", "authentication_failed"),
        ("could not read Username", "authentication_failed"),
        ("Could not resolve host", "remote_unreachable"),
        ("Connection refused", "remote_unreachable"),
        ("could not read Password", "authentication_failed"),
    ];
    reasons.iter().find(|(text, _)| stderr.contains(text)).map(|(_, reason)| *reason)
}

/// What a failed commit or push says. Hooks print first, so git's own `error:` lines win, else
/// the last lines, where hooks say what they refused.
pub fn live_failure(operation: &str, command: &str, cwd: &str, result: &Result<Output, String>) -> Value {
    let mut value = failure(operation, command, cwd, result, &format!("{command} failed"));
    let Ok(output) = result else { return value };
    let lines: Vec<&str> = output.stderr.lines().map(str::trim).filter(|l| !l.is_empty() && !l.starts_with("hint:")).collect();
    let own: Vec<&str> = lines.iter().copied().filter(|l| ["error:", "fatal:", "! ["].iter().any(|p| l.starts_with(p))).take(3).collect();
    let said = if own.is_empty() { &lines[lines.len().saturating_sub(5)..] } else { &own[..] };
    if !said.is_empty() {
        value["detail"] = json!(said.join("\n"));
    }
    if let Some(reason) = reason(&output.stderr) {
        value["reason"] = json!(reason);
    }
    value
}

/// A short stable hash, as hex (FNV-1a, 64 bits).
pub fn digest(text: &str) -> String {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in text.bytes() {
        hash ^= u64::from(byte);
        hash = hash.wrapping_mul(0x0100_0000_01b3);
    }
    format!("{hash:016x}")
}
