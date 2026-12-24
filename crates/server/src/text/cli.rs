//! One question to an agent's CLI, answered as JSON of a schema. No tools, hooks or saved
//! conversation: the agent only writes.

use std::process::Stdio;
use std::path::Path;

use serde_json::Value;
use tokio::io::AsyncWriteExt;

use super::TIMEOUT;
use crate::instances::Program;
use crate::threads::new_id;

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
        let (stdout, failed) = self.run(command, "Claude").await?;
        let answer: Value = serde_json::from_str(&stdout).unwrap_or_default();
        // Verbose settings print every message; the result is the last.
        let result = answer.as_array().and_then(|list| list.last()).unwrap_or(&answer);
        if let Some(failed) = failed.or_else(|| (result["is_error"] == true).then(|| "Claude failed.".to_owned())) {
            return Err(result["result"].as_str().filter(|r| !r.is_empty()).map_or(failed, str::to_owned));
        }
        Ok(result["structured_output"].clone())
    }

    pub async fn codex(&self) -> Result<Value, String> {
        let folder = std::env::temp_dir().join(format!("zerux-writer-{}", new_id()));
        let (schema_file, answer_file) = (folder.join("schema.json"), folder.join("answer.json"));
        let prepared = async {
            tokio::fs::create_dir(&folder).await?;
            tokio::fs::write(&schema_file, self.schema).await
        };
        prepared.await.map_err(|e: std::io::Error| format!("Could not prepare the question: {e}"))?;
        let mut command = self.program.command();
        command.args(&self.program.args).args(["exec", "--ephemeral", "--skip-git-repo-check", "-s", "read-only"]);
        if self.model != "default" {
            command.args(["--model", self.model]);
        }
        if let Some(effort) = self.effort {
            command.arg("--config").arg(format!("model_reasoning_effort=\"{effort}\""));
        }
        command.arg("--output-schema").arg(&schema_file).arg("--output-last-message").arg(&answer_file).arg("-");
        let ran = self.run(command, "Codex").await;
        let answer = tokio::fs::read(&answer_file).await.unwrap_or_default();
        let _ = tokio::fs::remove_dir_all(&folder).await;
        match ran? {
            (_, Some(failed)) => Err(failed),
            _ => Ok(serde_json::from_slice(&answer).unwrap_or_default()),
        }
    }

    /// Runs the CLI with the prompt on stdin: its stdout, and what it said if it failed.
    async fn run(&self, mut command: tokio::process::Command, label: &str) -> Result<(String, Option<String>), String> {
        command.current_dir(self.cwd).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped()).kill_on_drop(true);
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
        let stderr = String::from_utf8_lossy(&output.stderr);
        let last = stderr.lines().map(str::trim).rfind(|l| !l.is_empty()).map_or_else(|| format!("{label} failed."), str::to_owned);
        Ok((String::from_utf8_lossy(&output.stdout).into_owned(), (!output.status.success()).then_some(last)))
    }
}
