//! One question to an agent's CLI, answered as JSON of a schema. No tools, hooks or saved
//! conversation: the agent only writes.

use std::path::{Path, PathBuf};
use std::process::Stdio;

use serde_json::Value;
use tokio::io::AsyncWriteExt;

use super::TIMEOUT;
use crate::instances::Program;
use crate::threads::new_id;

/// The model OMP keeps for small tasks; it picks one itself when the user named none.
pub const OMP_SMALL_MODEL: &str = "@smol";

/// Lets OMP only write: `--no-tools` would also drop the extensions that bring the user's models,
/// so tools that ask are refused instead, and nothing of the question reaches its memory.
const OMP_CONFIG: &str = "tools:\n  approvalMode: always-ask\nmemory:\n  backend: \"off\"\nautolearn:\n  enabled: false\nadvisor:\n  enabled: false\n";

/// A folder for the files of one question, removed when dropped.
struct Folder(PathBuf);

impl Folder {
    async fn new() -> Result<Folder, String> {
        let folder = Folder(std::env::temp_dir().join(format!("zerux-writer-{}", new_id())));
        tokio::fs::create_dir(&folder.0).await.map_err(|e| format!("Could not prepare the question: {e}"))?;
        Ok(folder)
    }

    async fn write(&self, name: &str, text: &str) -> Result<PathBuf, String> {
        let file = self.0.join(name);
        tokio::fs::write(&file, text).await.map_err(|e| format!("Could not prepare the question: {e}"))?;
        Ok(file)
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn last_line(stderr: &str, label: &str) -> String {
    stderr.lines().map(str::trim).rfind(|l| !l.is_empty()).map_or_else(|| format!("{label} failed."), str::to_owned)
}

pub struct Question<'a> {
    pub program: &'a Program,
    pub model: &'a str,
    pub effort: Option<&'a str>,
    pub cwd: &'a Path,
    pub prompt: &'a str,
    pub schema: &'a str,
}

impl Question<'_> {
    pub async fn claude(&self) -> Result<Value, String> {
        let mut command = self.program.command();
        command.args(&self.program.args).args(["-p", "--output-format", "json", "--json-schema", self.schema]);
        if self.model != "default" {
            command.args(["--model", self.model]);
        }
        if let Some(effort) = self.effort {
            command.args(["--effort", effort]);
        }
        command.args(["--settings", r#"{"disableAllHooks":true}"#, "--tools", "", "--disable-slash-commands", "--no-session-persistence", "--strict-mcp-config", "--permission-mode", "dontAsk"]);
        let (stdout, failed) = self.run(command, self.cwd, "Claude").await?;
        let answer: Value = serde_json::from_str(&stdout).unwrap_or_default();
        // Verbose settings print every message; the result is the last.
        let result = answer.as_array().and_then(|list| list.last()).unwrap_or(&answer);
        if let Some(failed) = failed.map(|stderr| last_line(&stderr, "Claude")).or_else(|| (result["is_error"] == true).then(|| "Claude failed.".to_owned())) {
            return Err(result["result"].as_str().filter(|r| !r.is_empty()).map_or(failed, str::to_owned));
        }
        Ok(result["structured_output"].clone())
    }

    pub async fn codex(&self) -> Result<Value, String> {
        let folder = Folder::new().await?;
        let (schema_file, answer_file) = (folder.write("schema.json", self.schema).await?, folder.0.join("answer.json"));
        let mut command = self.program.command();
        command.args(&self.program.args).args(["exec", "--ephemeral", "--skip-git-repo-check", "-s", "read-only"]);
        if self.model != "default" {
            command.args(["--model", self.model]);
        }
        if let Some(effort) = self.effort {
            command.arg("--config").arg(format!("model_reasoning_effort=\"{effort}\""));
        }
        command.arg("--output-schema").arg(&schema_file).arg("--output-last-message").arg(&answer_file).arg("-");
        match self.run(command, self.cwd, "Codex").await? {
            (_, Some(stderr)) => Err(last_line(&stderr, "Codex")),
            _ => Ok(serde_json::from_slice(&tokio::fs::read(&answer_file).await.unwrap_or_default()).unwrap_or_default()),
        }
    }

    /// Runs outside the project, whose own OMP settings could allow tools.
    pub async fn omp(&self) -> Result<Value, String> {
        let folder = Folder::new().await?;
        let (schema, config) = (folder.write("schema.json", self.schema).await?, folder.write("config.yml", OMP_CONFIG).await?);
        let mut command = self.program.command();
        command.args(&self.program.args).args(["-p", "--no-session", "--no-title", "--no-lsp", "--no-skills", "--no-rules", "--no-context-files", "--tools=", "--only-mcp=none", "--approval-mode=always-ask"]);
        command.args(["--system-prompt", "You write short texts. You have no other task.", "--append-system-prompt="]);
        command.arg("--config").arg(&config).arg("--output-schema").arg(&schema);
        if self.model != "default" {
            command.arg(format!("--model={}", self.model));
        }
        if let Some(effort) = self.effort {
            command.arg(format!("--thinking={effort}"));
        }
        let (stdout, failed) = self.run(command, &folder.0, "OMP").await?;
        match failed {
            // The reason comes first, then advice for a terminal.
            Some(stderr) => Err(stderr.lines().map(str::trim).find(|l| !l.is_empty() && *l != "Working...").unwrap_or("OMP failed.").to_owned()),
            None => Ok(serde_json::from_str(&stdout).unwrap_or_default()),
        }
    }

    /// Runs the CLI in `cwd` with the prompt on stdin: its stdout, and its stderr if it failed.
    async fn run(&self, mut command: tokio::process::Command, cwd: &Path, label: &str) -> Result<(String, Option<String>), String> {
        command.current_dir(cwd).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped()).kill_on_drop(true);
        let work = async {
            let mut child = command.spawn()?;
            let input = child.stdin.take();
            let feed = async {
                if let Some(mut input) = input {
                    let _ = input.write_all(self.prompt.as_bytes()).await;
                }
            };
            tokio::join!(feed, child.wait_with_output()).1
        };
        let output = tokio::time::timeout(TIMEOUT, work).await.map_err(|_| format!("{label} took too long to answer."))?.map_err(|e| format!("Could not start {label}: {e}"))?;
        let failed = (!output.status.success()).then(|| String::from_utf8_lossy(&output.stderr).into_owned());
        Ok((String::from_utf8_lossy(&output.stdout).into_owned(), failed))
    }
}
