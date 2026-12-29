//! `sftp-sudo-command.ts`: root writes through `sudo su root`.

use crate::js::quote_posix_shell;
use crate::types::{SFTP_SUDO_PASSWORD_REQUIRED, SFTP_SUDO_PASSWORD_WRONG};
use regex::Regex;
use std::sync::LazyLock;

/// One root write: create a folder, or move an uploaded temp file's content to `path`.
#[derive(Debug, Clone, PartialEq)]
pub enum SudoWriteOp {
    Dir { path: String },
    File { temp: String, path: String },
}

const SCRIPT_HELPERS: [&str; 2] = [
    "cz_dir() { [ -d \"$1\" ] && return 0; cz_dir \"$(dirname \"$1\")\" || return; mkdir \"$1\" && chown --reference=\"$(dirname \"$1\")\" \"$1\" && chmod 755 \"$1\"; }",
    "cz_put() { if [ -e \"$2\" ]; then cat \"$1\" > \"$2\"; else cz_dir \"$(dirname \"$2\")\" && cat \"$1\" > \"$2\" && chown --reference=\"$(dirname \"$2\")\" \"$2\" && chmod 644 \"$2\"; fi; }",
];

fn op_line(op: &SudoWriteOp) -> String {
    match op {
        SudoWriteOp::Dir { path } => format!("cz_dir {} || return", quote_posix_shell(path)),
        SudoWriteOp::File { temp, path } => format!("cz_put {} {} || return", quote_posix_shell(temp), quote_posix_shell(path)),
    }
}

/// Shell script run as root: applies `ops` in order, stops at the first failure, always removes the temps.
pub fn build_sudo_write_script(ops: &[SudoWriteOp]) -> String {
    let temps: Vec<String> = ops
        .iter()
        .filter_map(|op| match op {
            SudoWriteOp::File { temp, .. } => Some(quote_posix_shell(temp)),
            SudoWriteOp::Dir { .. } => None,
        })
        .collect();
    let mut lines: Vec<String> = SCRIPT_HELPERS.iter().map(|s| s.to_string()).collect();
    lines.push("cz_ops() {".into());
    lines.extend(ops.iter().map(op_line));
    lines.push("}".into());
    lines.push("cz_ops; rc=$?".into());
    if !temps.is_empty() {
        lines.push(format!("rm -f -- {}", temps.join(" ")));
    }
    lines.push("exit $rc".into());
    lines.join("\n")
}

pub fn build_sudo_command(script: &str) -> String {
    format!("LC_ALL=C sudo -S -p '' su root -c {}", quote_posix_shell(script))
}

/// Bytes of script text one exec may carry; Linux caps a single argument at 128 KiB.
pub const MAX_SUDO_SCRIPT_BYTES: usize = 48 * 1024;

/// Splits ops into scripts that stay under `max_bytes` each, keeping order.
pub fn batch_sudo_ops<T: Clone>(ops: &[T], as_op: impl Fn(&T) -> &SudoWriteOp, max_bytes: usize) -> Vec<Vec<T>> {
    let mut batches = Vec::new();
    let mut current: Vec<T> = Vec::new();
    let mut size = 0;
    for item in ops {
        let op = as_op(item);
        let line_bytes = quote_posix_shell(&op_line(op)).len()
            + match op {
                // JS `temp.length` counts UTF-16 units.
                SudoWriteOp::File { temp, .. } => temp.encode_utf16().count() + 1,
                SudoWriteOp::Dir { .. } => 0,
            };
        if !current.is_empty() && size + line_bytes > max_bytes {
            batches.push(std::mem::take(&mut current));
            size = 0;
        }
        current.push(item.clone());
        size += line_bytes;
    }
    if !current.is_empty() {
        batches.push(current);
    }
    batches
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum SudoFailureKind {
    PasswordWrong,
    PasswordRequired,
    NotAllowed,
    Failed,
}

static WRONG: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)incorrect password|Sorry, try again|no password was provided").unwrap());
static REQUIRED: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)a password is required").unwrap());
static NOT_ALLOWED: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)is not in the sudoers file|is not allowed to execute|may not run sudo").unwrap());
static RESOLVE_NOISE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)unable to resolve host").unwrap());

pub fn classify_sudo_failure(stderr: &str) -> SudoFailureKind {
    if WRONG.is_match(stderr) {
        SudoFailureKind::PasswordWrong
    } else if REQUIRED.is_match(stderr) {
        SudoFailureKind::PasswordRequired
    } else if NOT_ALLOWED.is_match(stderr) {
        SudoFailureKind::NotAllowed
    } else {
        SudoFailureKind::Failed
    }
}

/// Stderr without sudo's harmless noise, e.g. `sudo: unable to resolve host web01`.
pub fn meaningful_sudo_stderr(stderr: &str) -> String {
    stderr
        .split('\n')
        .map(|line| crate::ignore::js_trim(line.strip_suffix('\r').unwrap_or(line)))
        .filter(|line| !line.is_empty() && !RESOLVE_NOISE.is_match(line))
        .collect::<Vec<_>>()
        .join("\n")
}

/// A failed root write; `code` is set when the renderer must ask for the sudo password.
#[derive(Debug, Clone, PartialEq)]
pub struct SftpSudoError {
    pub message: String,
    pub code: Option<&'static str>,
}

impl SftpSudoError {
    fn new(message: String, code: Option<&'static str>) -> Self {
        let message = match code {
            Some(code) => format!("{message} ({code})"),
            None => message,
        };
        SftpSudoError { message, code }
    }
}

pub fn sudo_password_required_error(account: &str) -> SftpSudoError {
    SftpSudoError::new(format!("Sudo password needed for {account}"), Some(SFTP_SUDO_PASSWORD_REQUIRED))
}

/// Maps a non-zero exit of the sudo command to a typed error.
pub fn sudo_failure_error(exit_code: Option<u32>, stderr: &str, account: &str) -> SftpSudoError {
    match classify_sudo_failure(stderr) {
        SudoFailureKind::PasswordWrong => SftpSudoError::new(format!("Wrong sudo password for {account}"), Some(SFTP_SUDO_PASSWORD_WRONG)),
        SudoFailureKind::PasswordRequired => sudo_password_required_error(account),
        SudoFailureKind::NotAllowed => SftpSudoError::new(format!("{account} is not allowed to run \"sudo su\" on the server"), None),
        SudoFailureKind::Failed => {
            let detail = meaningful_sudo_stderr(stderr);
            let exit = exit_code.map_or_else(|| "signal".to_owned(), |c| c.to_string());
            let suffix = if detail.is_empty() { String::new() } else { format!(": {detail}") };
            SftpSudoError::new(format!("Upload as root failed (exit {exit}){suffix}"), None)
        }
    }
}
