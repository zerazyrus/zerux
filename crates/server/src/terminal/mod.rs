//! Terminals: one shell per thread and terminal id, on a PTY. Output streams to every viewer as
//! numbered events; a viewer that attaches gets a snapshot (the replay history plus state) and the
//! events after it. History is kept on disk, so a terminal opened again after a restart shows its
//! earlier output above a new shell.

mod history;
pub mod script;

use std::collections::HashMap;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use portable_pty::{ChildKiller, MasterPty, PtySize, native_pty_system};
use serde_json::{Value, json};
use tokio::sync::broadcast;
use zerux_protocol::Exit;

use crate::local_servers::THREAD_ENV;
use crate::process;
use crate::rpc::Reply;
use crate::threads::now;
use history::{History, Sanitizer, Utf8};

/// Events a viewer may fall behind by before it is sent a new snapshot instead.
const EVENT_BACKLOG: usize = 1024;
/// How often running terminals are checked for a foreground program.
const ACTIVITY_TICK: Duration = Duration::from_secs(1);
/// History of a busy terminal is saved at most this often (in activity ticks).
const SAVE_TICKS: u64 = 5;
/// Room left for the shell before the slave closes, so its last output is read.
const EXIT_DRAIN: Duration = Duration::from_millis(500);
const LABEL_MAX: usize = 64;

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|p| p.into_inner())
}

type Key = (String, String);
type Writer = Arc<Mutex<Box<dyn Write + Send>>>;

struct Pty {
    master: Box<dyn MasterPty + Send>,
    writer: Writer,
    killer: Box<dyn ChildKiller + Send + Sync>,
}

struct Inner {
    cwd: String,
    worktree: Option<String>,
    status: &'static str,
    error: Option<String>,
    pid: Option<u32>,
    exit_code: Option<i64>,
    exit_signal: Option<i64>,
    /// Name of the program in the foreground, when it is not the shell.
    subprocess: Option<String>,
    updated_at: String,
    sequence: u64,
    generation: String,
    history: History,
    sanitizer: Sanitizer,
    utf8: Utf8,
    cols: u16,
    rows: u16,
    /// The program asked for bracketed paste (`CSI ? 2004 h`).
    bracketed: bool,
    /// History changed since it was saved.
    dirty: bool,
    /// Counts the shells started, so a stopped shell's late output is ignored.
    run: u64,
    pty: Option<Pty>,
}

struct Session {
    thread_id: String,
    terminal_id: String,
    inner: Mutex<Inner>,
    events: broadcast::Sender<Value>,
}

impl Session {
    fn event(&self, inner: &mut Inner, kind: &str, fields: Value) {
        inner.sequence += 1;
        inner.updated_at = now();
        let mut event = json!({ "type": kind, "threadId": self.thread_id, "terminalId": self.terminal_id, "sequence": inner.sequence });
        if let (Some(event), Value::Object(fields)) = (event.as_object_mut(), fields) {
            event.extend(fields);
        }
        let _ = self.events.send(event);
    }

    fn label(&self, inner: &Inner) -> String {
        let label = match &inner.subprocess {
            Some(name) if !name.trim().is_empty() => name.trim().to_owned(),
            _ => default_label(&self.terminal_id),
        };
        label.chars().take(LABEL_MAX).collect()
    }

    fn snapshot(&self, inner: &Inner, max_history: Option<usize>) -> Value {
        let history = inner.history.text();
        json!({
            "threadId": self.thread_id,
            "terminalId": self.terminal_id,
            "cwd": inner.cwd,
            "worktreePath": inner.worktree,
            "status": inner.status,
            "pid": inner.pid,
            "supportsConditionalWrites": true,
            "history": max_history.map_or(history, |max| history::tail(history, max)),
            "exitCode": inner.exit_code,
            "exitSignal": inner.exit_signal,
            "label": self.label(inner),
            "updatedAt": inner.updated_at,
            "sequence": inner.sequence,
            "sessionGeneration": inner.generation,
            "incremental": false,
            "cols": inner.cols,
            "rows": inner.rows,
            "error": inner.error,
        })
    }

    fn summary(&self, inner: &Inner) -> Value {
        json!({
            "threadId": self.thread_id,
            "terminalId": self.terminal_id,
            "cwd": inner.cwd,
            "worktreePath": inner.worktree,
            "status": inner.status,
            "pid": inner.pid,
            "exitCode": inner.exit_code,
            "exitSignal": inner.exit_signal,
            "hasRunningSubprocess": inner.subprocess.is_some(),
            "label": self.label(inner),
            "updatedAt": inner.updated_at,
        })
    }

    /// Output of shell `run`: sent as it came, kept in history without its queries.
    fn output(&self, run: u64, bytes: &[u8]) {
        let mut inner = lock(&self.inner);
        if inner.run != run {
            return;
        }
        let text = inner.utf8.decode(bytes);
        if text.is_empty() {
            return;
        }
        if let Some(on) = last_mode(&text, "2004") {
            inner.bracketed = on;
        }
        let kept = inner.sanitizer.push(&text);
        inner.history.push(&kept);
        inner.dirty = true;
        self.event(&mut inner, "output", json!({ "data": text }));
    }
}

/// `Terminal 3` for `term-3` or `terminal-3-<uuid>`, else the id.
fn default_label(terminal_id: &str) -> String {
    let lower = terminal_id.to_ascii_lowercase();
    let rest = lower.strip_prefix("terminal-").or_else(|| lower.strip_prefix("term-"));
    if let Some(rest) = rest {
        let digits = rest.chars().take_while(char::is_ascii_digit).count();
        let tail = &rest[digits..];
        let uuid = tail.strip_prefix('-').is_some_and(|u| {
            let parts: Vec<&str> = u.split('-').collect();
            parts.iter().map(|p| p.len()).eq([8, 4, 4, 4, 12]) && u.chars().all(|c| c == '-' || c.is_ascii_hexdigit())
        });
        if digits > 0 && (tail.is_empty() || uuid) {
            return format!("Terminal {}", &rest[..digits]);
        }
    }
    terminal_id.to_owned()
}

/// Whether the text last sets (`h`) or resets (`l`) DEC private mode `mode`.
fn last_mode(text: &str, mode: &str) -> Option<bool> {
    let on = text.rfind(&format!("\u{1b}[?{mode}h"));
    let off = text.rfind(&format!("\u{1b}[?{mode}l"));
    match (on, off) {
        (None, None) => None,
        (on, off) => Some(on > off),
    }
}

/// The signal number of a name `strsignal` gives.
fn signal_number(name: &str) -> Option<i64> {
    Some(match name {
        "Hangup" => 1,
        "Interrupt" => 2,
        "Quit" => 3,
        "Abort trap" | "Aborted" => 6,
        "Killed" => 9,
        "Segmentation fault" => 11,
        "Broken pipe" => 13,
        "Terminated" => 15,
        _ => return None,
    })
}

/// Deletes a saved history.
#[cfg(unix)]
fn forget(path: PathBuf) {
    let _ = std::fs::remove_file(path);
}

/// Deletes a saved history. A virus scanner holds a file for a moment after it was written, and
/// Windows deletes no file another program holds.
#[cfg(windows)]
fn forget(path: PathBuf) {
    let gone = |path: &Path| !matches!(std::fs::remove_file(path), Err(error) if error.kind() != std::io::ErrorKind::NotFound);
    if gone(&path) {
        return;
    }
    std::thread::spawn(move || {
        for _ in 0..50 {
            std::thread::sleep(Duration::from_millis(200));
            if gone(&path) {
                return;
            }
        }
        eprintln!("[terminal] could not delete {}", path.display());
    });
}

/// The shell and its arguments: a login shell on macOS, as its own terminals start.
#[cfg(unix)]
fn shell() -> (String, Vec<&'static str>) {
    let usual = if cfg!(target_os = "macos") { "/bin/zsh" } else { "/bin/bash" };
    let shell = std::env::var("SHELL").ok().filter(|s| !s.is_empty()).unwrap_or_else(|| usual.to_owned());
    let name = Path::new(&shell).file_name().and_then(|n| n.to_str()).unwrap_or_default().to_ascii_lowercase();
    let args = match name.as_str() {
        "zsh" => vec!["-l", "-o", "nopromptsp"],
        "bash" | "fish" => vec!["-l"],
        _ => vec![],
    };
    (shell, args)
}

/// PowerShell: the one the user installed, else the one of Windows.
#[cfg(windows)]
fn shell() -> (String, Vec<&'static str>) {
    let path = std::env::var_os("PATH");
    let found = ["pwsh", "powershell"].into_iter().find_map(|name| crate::agent::find_program(path.as_ref(), name));
    (found.map_or_else(|| "powershell.exe".to_owned(), |shell| shell.to_string_lossy().into_owned()), vec!["-NoLogo"])
}

/// Name of the program leading the terminal's foreground process group, when it is not the shell.
#[cfg(unix)]
fn foreground(pty: &Pty, shell_pid: Option<u32>) -> Option<String> {
    let leader = pty.master.process_group_leader()?;
    if leader <= 0 || Some(leader as u32) == shell_pid {
        return None;
    }
    process_name(leader)
}

/// Name of the program the shell runs.
#[cfg(windows)]
fn foreground(_: &Pty, shell_pid: Option<u32>) -> Option<String> {
    let shell = shell_pid?;
    let program = crate::process::running().into_iter().rfind(|process| process.parent == shell && !process.name.eq_ignore_ascii_case("conhost.exe"))?;
    Some(program.name.to_ascii_lowercase().trim_end_matches(".exe").to_owned())
}

#[cfg(target_os = "macos")]
fn process_name(pid: i32) -> Option<String> {
    let mut buffer = [0u8; 256];
    // SAFETY: the buffer is writable for its whole length.
    let len = unsafe { libc::proc_name(pid, buffer.as_mut_ptr().cast(), buffer.len() as u32) };
    (len > 0).then(|| String::from_utf8_lossy(&buffer[..len as usize]).into_owned())
}

#[cfg(all(unix, not(target_os = "macos")))]
fn process_name(pid: i32) -> Option<String> {
    std::fs::read_to_string(format!("/proc/{pid}/comm")).ok().map(|s| s.trim().to_owned())
}

/// What `terminal.open` and `terminal.attach` ask of a shell.
pub struct Launch {
    pub cwd: String,
    pub worktree: Option<String>,
    pub cols: Option<u16>,
    pub rows: Option<u16>,
    pub env: Vec<(String, String)>,
}

impl Launch {
    pub fn from_payload(payload: &Value) -> Option<Launch> {
        let size = |key: &str| payload[key].as_u64().filter(|n| *n > 0).map(|n| n.min(u16::MAX as u64) as u16);
        Some(Launch {
            cwd: payload["cwd"].as_str()?.to_owned(),
            worktree: payload["worktreePath"].as_str().map(str::to_owned),
            cols: size("cols"),
            rows: size("rows"),
            env: payload["env"].as_object().into_iter().flatten().filter_map(|(k, v)| Some((k.clone(), v.as_str()?.to_owned()))).collect(),
        })
    }
}

pub struct Terminals {
    manager_id: String,
    generations: AtomicU64,
    sessions: Mutex<HashMap<Key, Arc<Session>>>,
    metadata: broadcast::Sender<Value>,
    logs: PathBuf,
}

fn error(tag: &str, fields: Value) -> Exit {
    let mut value = json!({ "_tag": tag });
    if let (Some(value), Value::Object(fields)) = (value.as_object_mut(), fields) {
        value.extend(fields);
    }
    Exit::fail(value)
}

fn lookup_error(thread_id: &str, terminal_id: &str, tag: &str) -> Exit {
    error(tag, json!({ "threadId": thread_id, "terminalId": terminal_id }))
}

impl Terminals {
    /// Starts the activity watch, which runs as long as the server.
    pub fn new(data_dir: &Path) -> Arc<Terminals> {
        let terminals = Arc::new(Terminals {
            manager_id: uuid::Uuid::new_v4().to_string(),
            generations: AtomicU64::new(0),
            sessions: Mutex::new(HashMap::new()),
            metadata: broadcast::channel(EVENT_BACKLOG).0,
            logs: data_dir.join("terminals"),
        });
        let watched = Arc::downgrade(&terminals);
        tokio::spawn(async move {
            let mut ticks = tokio::time::interval(ACTIVITY_TICK);
            let mut tick = 0u64;
            loop {
                ticks.tick().await;
                tick += 1;
                let Some(terminals) = watched.upgrade() else { return };
                terminals.watch(tick % SAVE_TICKS == 0);
            }
        });
        terminals
    }

    fn generation(&self) -> String {
        format!("{}:{}", self.manager_id, self.generations.fetch_add(1, Ordering::Relaxed) + 1)
    }

    fn log_path(&self, thread_id: &str, terminal_id: &str) -> PathBuf {
        let name: String = format!("{thread_id}\u{0}{terminal_id}")
            .bytes()
            .map(|b| if b.is_ascii_alphanumeric() || b == b'-' || b == b'_' { (b as char).to_string() } else { format!("%{b:02x}") })
            .collect();
        self.logs.join(format!("{name}.log"))
    }

    fn save(&self, session: &Session, inner: &mut Inner) {
        if !inner.dirty {
            return;
        }
        inner.dirty = false;
        let path = self.log_path(&session.thread_id, &session.terminal_id);
        let saved = std::fs::create_dir_all(&self.logs).and_then(|()| {
            let temp = path.with_extension("tmp");
            std::fs::write(&temp, inner.history.text())?;
            std::fs::rename(temp, &path)
        });
        if let Err(error) = saved {
            eprintln!("[terminal] saving history of {}: {error}", session.terminal_id);
        }
    }

    fn get(&self, thread_id: &str, terminal_id: &str) -> Option<Arc<Session>> {
        lock(&self.sessions).get(&(thread_id.to_owned(), terminal_id.to_owned())).cloned()
    }

    /// The running shells' process ids, with the thread and terminal of each.
    pub fn shells(&self) -> HashMap<u32, Key> {
        let sessions = lock(&self.sessions);
        sessions.iter().filter_map(|(key, session)| Some((lock(&session.inner).pid?, key.clone()))).collect()
    }

    fn upsert(&self, session: &Session, inner: &Inner) {
        let _ = self.metadata.send(json!({ "type": "upsert", "terminal": session.summary(inner) }));
    }

    /// Checks each running terminal's foreground program, and saves changed history.
    fn watch(&self, save: bool) {
        let sessions: Vec<Arc<Session>> = lock(&self.sessions).values().cloned().collect();
        for session in sessions {
            let mut inner = lock(&session.inner);
            if save {
                self.save(&session, &mut inner);
            }
            let Some(pty) = &inner.pty else { continue };
            let program = foreground(pty, inner.pid);
            if program != inner.subprocess {
                inner.subprocess = program;
                let fields = json!({ "hasRunningSubprocess": inner.subprocess.is_some(), "label": session.label(&inner) });
                session.event(&mut inner, "activity", fields);
                self.upsert(&session, &inner);
            }
        }
    }

    /// The session, made (with the history saved by an earlier run) when there is none.
    fn session(&self, thread_id: &str, terminal_id: &str, launch: &Launch) -> Arc<Session> {
        let key = (thread_id.to_owned(), terminal_id.to_owned());
        let mut sessions = lock(&self.sessions);
        if let Some(session) = sessions.get(&key) {
            return Arc::clone(session);
        }
        let saved = std::fs::read_to_string(self.log_path(thread_id, terminal_id)).unwrap_or_default();
        let session = Arc::new(Session {
            thread_id: thread_id.to_owned(),
            terminal_id: terminal_id.to_owned(),
            inner: Mutex::new(Inner {
                cwd: launch.cwd.clone(),
                worktree: launch.worktree.clone(),
                status: "starting",
                error: None,
                pid: None,
                exit_code: None,
                exit_signal: None,
                subprocess: None,
                updated_at: now(),
                sequence: 0,
                generation: self.generation(),
                history: History::from_text(&history::inherited(&saved)),
                sanitizer: Sanitizer::default(),
                utf8: Utf8::default(),
                cols: launch.cols.unwrap_or(80),
                rows: launch.rows.unwrap_or(24),
                bracketed: false,
                dirty: false,
                run: 0,
                pty: None,
            }),
            events: broadcast::channel(EVENT_BACKLOG).0,
        });
        sessions.insert(key, Arc::clone(&session));
        session
    }

    /// Starts a shell for the session. A session that had one before keeps that output above it.
    fn start(&self, session: &Arc<Session>, inner: &mut Inner, launch: &Launch, path: Option<&std::ffi::OsStr>) {
        let restart = inner.run > 0;
        inner.cwd = launch.cwd.clone();
        inner.worktree = launch.worktree.clone().or(inner.worktree.take());
        if let Some(cols) = launch.cols {
            inner.cols = cols;
        }
        if let Some(rows) = launch.rows {
            inner.rows = rows;
        }
        inner.run += 1;
        inner.subprocess = None;
        inner.exit_code = None;
        inner.exit_signal = None;
        inner.bracketed = false;
        inner.utf8 = Utf8::default();
        inner.sanitizer.clear();
        if restart {
            let earlier = history::inherited(inner.history.text());
            inner.history = History::from_text(&earlier);
            inner.generation = self.generation();
            inner.dirty = true;
        }
        match spawn(session, inner, launch, path) {
            Ok(()) => {
                inner.status = "running";
                inner.error = None;
            }
            Err(message) => {
                inner.status = "error";
                inner.pid = None;
                inner.error = Some(message.clone());
                session.event(inner, "error", json!({ "message": message }));
            }
        }
        if restart {
            let snapshot = session.snapshot(inner, None);
            session.event(inner, "restarted", json!({ "snapshot": snapshot }));
        } else {
            inner.updated_at = now();
        }
        self.upsert(session, inner);
    }

    /// `terminal.open`: the terminal, with a shell started when it has none running.
    pub async fn open(self: &Arc<Self>, payload: &Value) -> Exit {
        let (Some(thread_id), Some(terminal_id)) = (payload["threadId"].as_str(), payload["terminalId"].as_str()) else {
            return Exit::die("terminal.open needs threadId and terminalId");
        };
        let Some(launch) = Launch::from_payload(payload) else { return Exit::die("terminal.open needs cwd") };
        if let Err(exit) = check_cwd(&launch.cwd) {
            return exit;
        }
        let path = crate::agent::login_path().await;
        let session = self.session(thread_id, terminal_id, &launch);
        let mut inner = lock(&session.inner);
        if inner.pty.is_some() {
            resize(&session, &mut inner, launch.cols, launch.rows);
        } else {
            self.start(&session, &mut inner, &launch, path.as_deref());
        }
        Exit::Success { value: session.snapshot(&inner, None) }
    }

    /// `terminal.attach` (`launch` set: the terminal is opened when missing) and
    /// `terminal.observe`: a snapshot, then the terminal's events until it is closed.
    pub async fn attach(self: &Arc<Self>, payload: &Value, opens: bool, reply: &Reply) -> Exit {
        let (Some(thread_id), Some(terminal_id)) = (payload["threadId"].as_str(), payload["terminalId"].as_str()) else {
            return Exit::die("terminal.attach needs threadId and terminalId");
        };
        let launch = if opens { Launch::from_payload(payload) } else { None };
        let session = match (self.get(thread_id, terminal_id), launch) {
            (Some(session), launch) => {
                let restart = payload["restartIfNotRunning"].as_bool() == Some(true);
                if let Some(launch) = launch.filter(|_| restart) {
                    let path = crate::agent::login_path().await;
                    let mut inner = lock(&session.inner);
                    if inner.pty.is_none() && check_cwd(&launch.cwd).is_ok() {
                        self.start(&session, &mut inner, &launch, path.as_deref());
                    }
                }
                session
            }
            (None, Some(launch)) => {
                if let Err(exit) = check_cwd(&launch.cwd) {
                    return exit;
                }
                let path = crate::agent::login_path().await;
                let session = self.session(thread_id, terminal_id, &launch);
                let mut inner = lock(&session.inner);
                if inner.pty.is_none() && inner.status == "starting" {
                    self.start(&session, &mut inner, &launch, path.as_deref());
                }
                drop(inner);
                session
            }
            (None, None) => return lookup_error(thread_id, terminal_id, "TerminalSessionLookupError"),
        };
        let max_history = payload["maxHistoryBytes"].as_u64().map(|n| n as usize);
        stream(&session, max_history, reply).await
    }

    pub async fn write(&self, payload: &Value) -> Exit {
        let (Some(thread_id), Some(terminal_id), Some(data)) =
            (payload["threadId"].as_str(), payload["terminalId"].as_str(), payload["data"].as_str())
        else {
            return Exit::die("terminal.write needs threadId, terminalId and data");
        };
        let Some(session) = self.get(thread_id, terminal_id) else {
            return lookup_error(thread_id, terminal_id, "TerminalSessionLookupError");
        };
        let (writer, pid, bracketed) = {
            let inner = lock(&session.inner);
            let Some(pty) = &inner.pty else { return lookup_error(thread_id, terminal_id, "TerminalNotRunningError") };
            (Arc::clone(&pty.writer), inner.pid, inner.bracketed)
        };
        if let Some(expected) = payload["expectedPid"].as_u64()
            && pid.map(u64::from) != Some(expected)
        {
            return error("TerminalProcessChangedError", json!({}));
        }
        let mut bytes: Vec<u8> = if payload["binary"].as_bool() == Some(true) {
            data.chars().map(|c| c as u32 as u8).collect()
        } else {
            data.as_bytes().to_vec()
        };
        // The UI sends a paste in pieces; the markers go around the whole of it.
        if bracketed {
            match payload["bracketedPaste"].as_str() {
                Some("start") => drop(bytes.splice(0..0, *b"\x1b[200~")),
                Some("end" | "abort") => bytes.extend_from_slice(b"\x1b[201~"),
                _ => {}
            }
        }
        // A program that does not read its input fills the PTY, so the write may block.
        let written = tokio::task::spawn_blocking(move || {
            let mut writer = lock(&writer);
            writer.write_all(&bytes).and_then(|()| writer.flush())
        })
        .await;
        match written {
            Ok(Ok(())) => Exit::Success { value: Value::Null },
            Ok(Err(cause)) => error(
                "TerminalWriteError",
                json!({ "threadId": thread_id, "terminalId": terminal_id, "terminalPid": pid, "cause": cause.to_string() }),
            ),
            Err(cause) => Exit::die(cause.to_string()),
        }
    }

    pub fn resize(&self, payload: &Value) -> Exit {
        let (Some(thread_id), Some(terminal_id)) = (payload["threadId"].as_str(), payload["terminalId"].as_str()) else {
            return Exit::die("terminal.resize needs threadId and terminalId");
        };
        let Some(session) = self.get(thread_id, terminal_id) else {
            return lookup_error(thread_id, terminal_id, "TerminalSessionLookupError");
        };
        let size = |key: &str| payload[key].as_u64().filter(|n| *n > 0).map(|n| n.min(u16::MAX as u64) as u16);
        let mut inner = lock(&session.inner);
        resize(&session, &mut inner, size("cols"), size("rows"));
        Exit::Success { value: Value::Null }
    }

    /// `terminal.clear`: forgets the output so far; viewers clear their screens.
    pub fn clear(&self, payload: &Value) -> Exit {
        let (Some(thread_id), Some(terminal_id)) = (payload["threadId"].as_str(), payload["terminalId"].as_str()) else {
            return Exit::die("terminal.clear needs threadId and terminalId");
        };
        let Some(session) = self.get(thread_id, terminal_id) else {
            return lookup_error(thread_id, terminal_id, "TerminalSessionLookupError");
        };
        let mut inner = lock(&session.inner);
        inner.history.clear();
        inner.dirty = true;
        inner.generation = self.generation();
        session.event(&mut inner, "cleared", json!({}));
        Exit::Success { value: Value::Null }
    }

    /// `terminal.close`: stops one terminal of a thread, or all of them when no id is given.
    pub fn close(&self, payload: &Value) -> Exit {
        let Some(thread_id) = payload["threadId"].as_str() else { return Exit::die("terminal.close needs threadId") };
        let terminal_id = payload["terminalId"].as_str();
        let delete = payload["deleteHistory"].as_bool() == Some(true);
        let closed: Vec<Arc<Session>> = {
            let mut sessions = lock(&self.sessions);
            let keys: Vec<Key> = sessions
                .keys()
                .filter(|(thread, terminal)| thread == thread_id && terminal_id.is_none_or(|id| id == terminal))
                .cloned()
                .collect();
            keys.iter().filter_map(|key| sessions.remove(key)).collect()
        };
        for session in &closed {
            let mut inner = lock(&session.inner);
            inner.run += 1;
            if let Some(mut pty) = inner.pty.take() {
                let _ = pty.killer.kill();
            }
            if delete {
                // The periodic save may still hold this session.
                inner.dirty = false;
                forget(self.log_path(&session.thread_id, &session.terminal_id));
            } else {
                self.save(session, &mut inner);
            }
            session.event(&mut inner, "closed", json!({}));
            let _ = self.metadata.send(json!({ "type": "remove", "threadId": session.thread_id, "terminalId": session.terminal_id }));
        }
        // A closed terminal that was never opened in this run still has its history on disk.
        if delete {
            match terminal_id {
                Some(id) => {
                    forget(self.log_path(thread_id, id));
                }
                None => {
                    let prefix = self.log_path(thread_id, "");
                    let prefix = prefix.file_stem().and_then(|s| s.to_str()).unwrap_or_default().to_owned();
                    for entry in std::fs::read_dir(&self.logs).into_iter().flatten().flatten() {
                        if entry.file_name().to_str().is_some_and(|name| name.starts_with(&prefix)) {
                            forget(entry.path());
                        }
                    }
                }
            }
        }
        Exit::Success { value: Value::Null }
    }

    /// `subscribeTerminalMetadata`: every terminal, then changes.
    pub async fn subscribe_metadata(&self, reply: &Reply) -> Exit {
        let mut changes = self.metadata.subscribe();
        reply.chunk(vec![self.metadata_snapshot()]).await;
        loop {
            match changes.recv().await {
                Ok(change) => {
                    let mut batch = vec![change];
                    while let Ok(change) = changes.try_recv() {
                        batch.push(change);
                    }
                    reply.chunk(batch).await;
                }
                Err(broadcast::error::RecvError::Lagged(_)) => reply.chunk(vec![self.metadata_snapshot()]).await,
                Err(broadcast::error::RecvError::Closed) => return Exit::Success { value: Value::Null },
            }
        }
    }

    fn metadata_snapshot(&self) -> Value {
        let sessions: Vec<Arc<Session>> = lock(&self.sessions).values().cloned().collect();
        let terminals: Vec<Value> = sessions.iter().map(|s| s.summary(&lock(&s.inner))).collect();
        json!({ "type": "snapshot", "terminals": terminals, "managerId": self.manager_id })
    }

}

fn check_cwd(cwd: &str) -> Result<(), Exit> {
    match std::fs::metadata(cwd) {
        Ok(meta) if meta.is_dir() => Ok(()),
        Ok(_) => Err(error("TerminalCwdNotDirectoryError", json!({ "cwd": cwd }))),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Err(error("TerminalCwdNotFoundError", json!({ "cwd": cwd }))),
        Err(e) => Err(error("TerminalCwdStatError", json!({ "cwd": cwd, "cause": e.to_string() }))),
    }
}

fn resize(session: &Session, inner: &mut Inner, cols: Option<u16>, rows: Option<u16>) {
    let (cols, rows) = (cols.unwrap_or(inner.cols), rows.unwrap_or(inner.rows));
    if (cols, rows) == (inner.cols, inner.rows) {
        return;
    }
    inner.cols = cols;
    inner.rows = rows;
    if let Some(pty) = &inner.pty {
        let _ = pty.master.resize(PtySize { rows, cols, pixel_width: 0, pixel_height: 0 });
    }
    let fields = json!({ "hasRunningSubprocess": inner.subprocess.is_some(), "label": session.label(inner), "cols": cols, "rows": rows });
    session.event(inner, "activity", fields);
}

/// Starts the shell on a new PTY. One thread reads its output; another waits for it to end.
fn spawn(session: &Arc<Session>, inner: &mut Inner, launch: &Launch, path: Option<&std::ffi::OsStr>) -> Result<(), String> {
    let pair = native_pty_system()
        .openpty(PtySize { rows: inner.rows, cols: inner.cols, pixel_width: 0, pixel_height: 0 })
        .map_err(|e| format!("Could not open a terminal: {e}"))?;
    let (program, args) = shell();
    let mut command = process::pty_command(&program);
    command.args(args);
    command.cwd(&launch.cwd);
    command.env("TERM", "xterm-256color");
    command.env("COLORTERM", "truecolor");
    command.env("TERM_PROGRAM", "Zerux");
    command.env(THREAD_ENV, &session.thread_id);
    // A server started by launchd has no locale; a C locale mismeasures non-ASCII prompts.
    if cfg!(unix) && ["LC_ALL", "LC_CTYPE", "LANG"].iter().all(|k| std::env::var_os(k).is_none()) {
        command.env("LC_CTYPE", if cfg!(target_os = "macos") { "en_US.UTF-8" } else { "C.UTF-8" });
    }
    if let Some(path) = path {
        command.env("PATH", path);
    }
    for (key, value) in &launch.env {
        command.env(key, value);
    }
    let mut child = pair.slave.spawn_command(command).map_err(|e| format!("Could not start {program}: {e}"))?;
    drop(pair.slave);
    let mut reader = pair.master.try_clone_reader().map_err(|e| e.to_string())?;
    let writer = pair.master.take_writer().map_err(|e| e.to_string())?;
    let killer = child.clone_killer();
    inner.pid = child.process_id();
    let writer = Arc::new(Mutex::new(writer));
    inner.pty = Some(Pty { master: pair.master, writer: Arc::clone(&writer), killer });
    let run = inner.run;

    let (drained, drain) = std::sync::mpsc::channel::<()>();
    let output = Arc::clone(session);
    std::thread::spawn(move || {
        let mut buffer = vec![0u8; 64 * 1024];
        let mut asked = false;
        while let Ok(n) = reader.read(&mut buffer) {
            if n == 0 {
                break;
            }
            let mut read = &buffer[..n];
            if !std::mem::replace(&mut asked, true) {
                read = process::after_first_question(read, &writer);
            }
            output.output(run, read);
        }
        let _ = drained.send(());
    });
    let ended = Arc::clone(session);
    std::thread::spawn(move || {
        let status = child.wait();
        // A background job may keep the PTY open; the exit is not held for it.
        let _ = drain.recv_timeout(EXIT_DRAIN);
        let mut inner = lock(&ended.inner);
        if inner.run != run {
            return;
        }
        let (code, signal) = match &status {
            Ok(status) => (Some(status.exit_code() as i64), status.signal().and_then(signal_number)),
            Err(_) => (None, None),
        };
        inner.status = "exited";
        inner.exit_code = code;
        inner.exit_signal = signal;
        inner.pid = None;
        inner.pty = None;
        inner.subprocess = None;
        ended.event(&mut inner, "exited", json!({ "exitCode": code, "exitSignal": signal }));
    });
    Ok(())
}

/// A viewer's stream: a snapshot, then the events after it. A viewer too far behind is sent a
/// fresh snapshot. The stream ends when the terminal is closed.
async fn stream(session: &Session, max_history: Option<usize>, reply: &Reply) -> Exit {
    let take = || {
        let inner = lock(&session.inner);
        (session.events.subscribe(), json!({ "type": "snapshot", "snapshot": session.snapshot(&inner, max_history) }))
    };
    let (mut events, first) = take();
    reply.chunk(vec![first]).await;
    loop {
        match events.recv().await {
            Ok(event) => {
                let mut batch = vec![event];
                while batch.len() < 256
                    && let Ok(event) = events.try_recv()
                {
                    batch.push(event);
                }
                let closed = batch.iter().any(|e| e["type"] == "closed");
                reply.chunk(batch).await;
                if closed {
                    return Exit::Success { value: Value::Null };
                }
            }
            Err(broadcast::error::RecvError::Lagged(_)) => {
                let (next, snapshot) = take();
                events = next;
                reply.chunk(vec![snapshot]).await;
            }
            Err(broadcast::error::RecvError::Closed) => return Exit::Success { value: Value::Null },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn labels_follow_zerux() {
        assert_eq!(default_label("term-1"), "Terminal 1");
        assert_eq!(default_label("terminal-12-0123abcd-0000-1111-2222-333344445555"), "Terminal 12");
        assert_eq!(default_label("term-x"), "term-x");
        assert_eq!(default_label("logs"), "logs");
    }

    #[test]
    fn the_last_mode_change_wins() {
        assert_eq!(last_mode("a\u{1b}[?2004h", "2004"), Some(true));
        assert_eq!(last_mode("\u{1b}[?2004h\u{1b}[?2004l", "2004"), Some(false));
        assert_eq!(last_mode("plain", "2004"), None);
    }
}
