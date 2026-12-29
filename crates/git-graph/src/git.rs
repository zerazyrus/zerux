//! Runs the `git` CLI the way the source's local git runner does on macOS: English output, default
//! pathspec semantics, no credential prompts, and failures reported as trimmed stderr.

use std::process::Stdio;

use tokio::process::Command;

pub struct GitOutput {
    pub stdout: String,
    pub stderr: String,
}

pub async fn git(args: &[String], cwd: &str) -> Result<GitOutput, String> {
    let mut command = Command::new("git");
    command
        .args(args)
        .current_dir(cwd)
        .stdin(Stdio::null())
        .env("LANGUAGE", "en")
        .env("LC_ALL", "en_US.UTF-8")
        .env("LANG", "en_US.UTF-8")
        .env("GIT_LITERAL_PATHSPECS", "0")
        .env("GIT_GLOB_PATHSPECS", "0")
        .env("GIT_NOGLOB_PATHSPECS", "0")
        .env("GIT_ICASE_PATHSPECS", "0")
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GCM_INTERACTIVE", "never");
    for key in ["GIT_ASKPASS", "SSH_ASKPASS"] {
        if std::env::var_os(key).is_none() {
            command.env(key, "");
        }
    }
    if std::env::var_os("GIT_SSH_COMMAND").is_none_or(|v| v.is_empty())
        && std::env::var_os("GIT_SSH").is_none_or(|v| v.is_empty())
    {
        command.env("GIT_SSH_COMMAND", "ssh -o BatchMode=yes");
    }
    let output = command.output().await.map_err(|error| error.to_string())?;
    let stdout = String::from_utf8_lossy(&output.stdout).into_owned();
    let stderr = String::from_utf8_lossy(&output.stderr).into_owned();
    if output.status.success() {
        return Ok(GitOutput { stdout, stderr });
    }
    let trimmed = crate::js::trim(&stderr);
    Err(if trimmed.is_empty() {
        match output.status.code() {
            Some(code) => format!("git exited with {code}"),
            None => "git exited with null".into(),
        }
    } else {
        trimmed.to_string()
    })
}

pub fn argv<const N: usize>(args: [&str; N]) -> Vec<String> {
    args.iter().map(|s| (*s).to_string()).collect()
}
