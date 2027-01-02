//! Runs one of the project's scripts in a terminal of the thread, so the user sees it and can
//! answer it, and tells when it ended and how. The shell is the user's own, with its aliases.

use std::path::PathBuf;
use std::sync::{Arc, LazyLock};
use std::time::Duration;

use regex::Regex;
use serde_json::json;
use tokio::sync::broadcast::error::RecvError;
use zerux_protocol::Exit;

use super::{Launch, Terminals, check_cwd, lock, shell};
use crate::threads::new_id;

const MARK: &str = "__ZERUX_SCRIPT_DONE_";
/// A shell that never says it reads a line is written to after this long.
const READY: Duration = Duration::from_secs(3);
const READY_POLL: Duration = Duration::from_millis(30);
/// An unfinished line longer than this is progress output, not a line.
const PARTIAL_MAX: usize = 4096;

pub struct Script<'a> {
    pub thread_id: &'a str,
    pub terminal_id: &'a str,
    pub cwd: &'a str,
    pub env: Vec<(String, String)>,
    pub command: &'a str,
}

/// The script's file, gone when the run is over. A file, since a terminal line is cut at 1 KB.
struct ScriptFile(PathBuf);

impl Drop for ScriptFile {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

fn quote(text: &str) -> String {
    format!("'{}'", text.replace('\'', r"'\''"))
}

/// The line typed into the shell. A subshell keeps an `exit` of the script from ending it.
fn typed(program: &str, file: &str, mark: &str) -> String {
    if cfg!(windows) {
        let quote = |text: &str| format!("'{}'", text.replace('\'', "''"));
        return format!(" & {} -NoLogo -NoProfile -ExecutionPolicy Bypass -File {}; Write-Host \"`n{mark}$LASTEXITCODE\"", quote(program), quote(file));
    }
    let file = quote(file);
    match program.rsplit('/').next().unwrap_or(program) {
        "fish" => format!(" fish {file}; printf '\\n{mark}%s\\n' $status"),
        "nu" => format!(" try {{ ^nu {file} }}; print $\"\\n{mark}($env.LAST_EXIT_CODE)\""),
        _ => format!(" ( . {file} ); printf '\\n{mark}%s\\n' \"$?\""),
    }
}

/// The script as its file holds it. PowerShell reads a file as UTF-8 only by its first bytes, and
/// tells how the last command ended only when asked to.
fn contents(command: &str) -> String {
    let command = command.replace("\r\n", "\n");
    if cfg!(windows) {
        format!("\u{feff}{command}\nif ($?) {{ exit 0 }} elseif ($LASTEXITCODE) {{ exit $LASTEXITCODE }} else {{ exit 1 }}\n")
    } else {
        format!("{command}\n")
    }
}

/// `line` as the user reads it: without escapes, and what the last redraw left.
pub fn plain(line: &str) -> String {
    static CONTROL: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\x1b\[[0-?]*[ -/]*[@-~]|\x1b\][^\x07\x1b]*(?:\x07|\x1b\\)|\x1b[ -/]*[0-~]").expect("a valid pattern"));
    let text = CONTROL.replace_all(line, "");
    let last = text.split('\r').rev().find(|part| !part.trim().is_empty()).unwrap_or_default();
    last.chars().filter(|c| !c.is_control() || *c == '\t').collect::<String>().trim_end().to_owned()
}

/// The exit code after `mark`. The line as typed has `%s` there.
fn code(text: &str, mark: &str) -> Option<i64> {
    text.match_indices(mark).find_map(|(at, _)| {
        let digits: String = text[at + mark.len()..].chars().take_while(char::is_ascii_digit).collect();
        digits.parse().ok()
    })
}

impl Terminals {
    /// Runs the script and returns its exit code; None when its terminal ended first. `line`
    /// gets each line it prints. A caller that goes away closes the terminal itself.
    pub async fn run_script(self: &Arc<Self>, script: &Script<'_>, line: &(dyn Fn(&str) + Send + Sync)) -> Result<Option<i64>, String> {
        let key = json!({ "threadId": script.thread_id, "terminalId": script.terminal_id });
        // An earlier shell may stand in a folder that is gone.
        self.close(&key);
        if check_cwd(script.cwd).is_err() {
            return Err(format!("The folder {} is not available.", script.cwd));
        }
        let token = new_id().replace('-', "");
        let mark = format!("{MARK}{token}:");
        let file = ScriptFile(std::env::temp_dir().join(format!("zerux-script-{token}{}", if cfg!(windows) { ".ps1" } else { "" })));
        std::fs::write(&file.0, contents(script.command)).map_err(|error| format!("Could not write the script: {error}"))?;
        let path = file.0.to_string_lossy().into_owned();
        let launch = Launch { cwd: script.cwd.to_owned(), worktree: Some(script.cwd.to_owned()), cols: None, rows: None, env: script.env.clone() };
        let login = crate::agent::login_path().await;
        let session = self.session(script.thread_id, script.terminal_id, &launch);
        let mut events = session.events.subscribe();
        let run = {
            let mut inner = lock(&session.inner);
            self.start(&session, &mut inner, &launch, login.as_deref());
            if inner.pty.is_none() {
                return Err(inner.error.clone().unwrap_or_else(|| "The terminal did not start.".to_owned()));
            }
            inner.run
        };
        // Written before the shell reads a line, the command could answer a startup question.
        let since = tokio::time::Instant::now();
        while since.elapsed() < READY {
            let ready = {
                let inner = lock(&session.inner);
                inner.bracketed || inner.pty.is_none() || inner.run != run
            };
            if ready {
                break;
            }
            tokio::time::sleep(READY_POLL).await;
        }
        let mut input = key.clone();
        input["data"] = json!(format!("{}\r", typed(&shell().0, &path, &mark)));
        if !matches!(self.write(&input).await, Exit::Success { .. }) {
            return Ok(None);
        }
        let mut open = String::new();
        loop {
            match events.recv().await {
                Ok(event) => match event["type"].as_str() {
                    Some("output") => {
                        open.push_str(event["data"].as_str().unwrap_or_default());
                        if let Some(code) = open.ends_with('\n').then(|| code(&open, &mark)).flatten() {
                            show(&mut open, line, &token);
                            return Ok(Some(code));
                        }
                        let found = code(&open, &mark).filter(|_| open.rfind(&mark).is_some_and(|at| open[at..].contains('\n')));
                        show(&mut open, line, &token);
                        if found.is_some() {
                            return Ok(found);
                        }
                    }
                    Some("exited" | "closed") => return Ok(None),
                    _ => {}
                },
                // The mark may be among what was missed.
                Err(RecvError::Lagged(_)) => {
                    open.clear();
                    let found = code(lock(&session.inner).history.text(), &mark);
                    if found.is_some() {
                        return Ok(found);
                    }
                }
                Err(RecvError::Closed) => return Ok(None),
            }
        }
    }
}

/// Hands on the finished lines of `open`, but not the ones about running the script.
fn show(open: &mut String, line: &(dyn Fn(&str) + Send + Sync), token: &str) {
    if let Some(end) = open.rfind('\n') {
        let rest = open.split_off(end + 1);
        for text in open.lines().filter(|text| !text.contains(token)).map(plain).filter(|text| !text.is_empty()) {
            line(&text);
        }
        *open = rest;
    }
    if open.len() > PARTIAL_MAX {
        open.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_exit_code_is_not_read_from_the_line_as_typed() {
        let mark = "__ZERUX_SCRIPT_DONE_abc:";
        let echo = typed("/bin/zsh", "/tmp/it's", mark);
        assert_eq!(code(&echo, mark), None);
        assert_eq!(code(&format!("{echo}\r\nhi\r\n{mark}12\r\n"), mark), Some(12));
    }

    #[test]
    fn lines_are_shown_as_read() {
        assert_eq!(plain("\u{1b}[32m10%\r50%\r\u{1b}[1mdone\u{1b}[0m\r"), "done");
        let seen = std::sync::Mutex::new(Vec::new());
        let mut open = "a\r\n( . '/tmp/tok' )\r\n\r\nb\r\npart".to_owned();
        show(&mut open, &|line| seen.lock().unwrap().push(line.to_owned()), "tok");
        assert_eq!((seen.into_inner().unwrap(), open.as_str()), (vec!["a".to_owned(), "b".to_owned()], "part"));
    }
}
