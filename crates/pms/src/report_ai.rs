//! Rewrites a report description with an AI agent (`pms-report-ai.ts`).
//!
//! The source app runs the user's Source Control AI agent from its settings. Zerux installs the agent
//! through [`ReportGenerator`]; the default runs Claude Code in print mode (`claude -p`), the
//! default Source Control AI agent, with the prompt on stdin.

use std::path::PathBuf;
use std::pin::Pin;
use std::process::Stdio;
use std::sync::{Arc, LazyLock, Mutex};
use std::time::Duration;

use regex::Regex;
use serde_json::{Map, Value, json};
use tokio::io::AsyncWriteExt;

use crate::args::{self, Res};
use crate::core::Pms;
use crate::js;
use crate::reports::report_prompt;

/// What a generation run ends with; failures carry the wire fields (`error`, `errorCode`, …).
pub enum Generation {
    Success { raw_output: String, agent_label: Option<String> },
    Failure(Map<String, Value>),
}

pub type GenerationFuture = Pin<Box<dyn Future<Output = Generation> + Send>>;
/// Runs one prompt in `cwd`. Dropping the future must stop the agent (cancel).
pub type ReportGenerator = Arc<dyn Fn(String, PathBuf) -> GenerationFuture + Send + Sync>;

pub struct WriterState {
    generator: Mutex<ReportGenerator>,
    cancel: Mutex<Option<tokio::sync::watch::Sender<bool>>>,
}

impl WriterState {
    pub fn new(generator: ReportGenerator) -> Self {
        Self { generator: Mutex::new(generator), cancel: Mutex::new(None) }
    }

    pub fn set_generator(&self, generator: ReportGenerator) {
        *self.generator.lock().unwrap() = generator;
    }
}

fn failure(error: impl Into<String>, code: Option<(&str, Value)>, detail: Option<String>) -> Generation {
    let mut out = Map::new();
    out.insert("error".into(), json!(error.into()));
    if let Some((code, params)) = code {
        out.insert("errorCode".into(), json!(code));
        if params.as_object().is_some_and(|p| !p.is_empty()) {
            out.insert("errorParams".into(), params);
        }
    }
    if let Some(detail) = detail {
        out.insert("errorDetail".into(), json!(detail));
    }
    Generation::Failure(out)
}

const CLI_TIMEOUT: Duration = Duration::from_secs(300);

/// A CLI agent that reads the prompt on stdin and prints the answer on stdout.
pub fn cli_generator(binary: &'static str, args: Vec<&'static str>, label: &'static str) -> ReportGenerator {
    Arc::new(move |prompt: String, cwd: PathBuf| {
        let args = args.clone();
        Box::pin(async move {
            let spawned = tokio::process::Command::new(binary)
                .args(&args)
                .current_dir(&cwd)
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .kill_on_drop(true)
                .spawn();
            let mut child = match spawned {
                Ok(child) => child,
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                    return failure(
                        format!("{binary} not found on PATH. Install {label} to use AI commit messages."),
                        Some(("agentBinaryNotFound", json!({ "binary": binary, "label": label }))),
                        None,
                    );
                }
                Err(_) => {
                    return failure(
                        format!("{label} could not be started. Check the agent command in Settings and try again."),
                        Some(("agentCouldNotStart", json!({ "label": label }))),
                        None,
                    );
                }
            };
            if let Some(mut stdin) = child.stdin.take() {
                let _ = stdin.write_all(prompt.as_bytes()).await;
            }
            let output = match tokio::time::timeout(CLI_TIMEOUT, child.wait_with_output()).await {
                Ok(Ok(output)) => output,
                Ok(Err(_)) => {
                    return failure(
                        format!("{label} CLI command was terminated before exiting."),
                        Some(("cliTerminated", json!({ "label": label }))),
                        None,
                    );
                }
                Err(_) => {
                    let seconds = CLI_TIMEOUT.as_secs();
                    return failure(
                        format!("Generation timed out after {seconds}s."),
                        Some(("timedOut", json!({ "seconds": seconds }))),
                        None,
                    );
                }
            };
            let stdout = String::from_utf8_lossy(&output.stdout).into_owned();
            match output.status.code() {
                Some(0) => Generation::Success { raw_output: stdout, agent_label: Some(label.into()) },
                code => {
                    let stderr = String::from_utf8_lossy(&output.stderr);
                    let detail = js::trim(&stderr).to_string();
                    let exit = code.map_or_else(|| "null".to_string(), |c| c.to_string());
                    if detail.is_empty() {
                        failure(
                            format!("{label} CLI command failed with code {exit}."),
                            Some(("cliFailed", json!({ "label": label, "exitCode": exit }))),
                            None,
                        )
                    } else {
                        failure(
                            format!("{label} CLI command failed with code {exit}: {detail}"),
                            Some(("cliFailedWithDetail", json!({ "label": label, "exitCode": exit }))),
                            Some(detail),
                        )
                    }
                }
            }
        }) as GenerationFuture
    })
}

/// Claude Code in print mode, tool-free text output (the source app's default Source Control AI agent).
pub fn default_generator() -> ReportGenerator {
    cli_generator(
        "claude",
        vec!["-p", "--no-session-persistence", "--output-format", "text", "--model", "sonnet"],
        "Claude",
    )
}

static TOKENS_LINE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\n\[Tokens\]\s").unwrap());
static PROGRESS_LINE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)^(generating|thinking)(?-u:\b)").unwrap());
static DOTS_LINE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^[.\u{2026}]+$").unwrap());
static LIST_MARKER: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^(\s*)(?:[-*\u{2022}\u{25CF}]\s+|\d+[.)]\s+)").unwrap());
static LINE_START_BRACKET: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?m)^\[").unwrap());

const REASONING_TAGS: [(&str, &str); 2] = [("<think>", "</think>"), ("◁think▷", "◁/think▷")];

fn strip_leading_reasoning(text: &str) -> String {
    for (open, close) in REASONING_TAGS {
        if !text.starts_with(open) {
            continue;
        }
        return match text[open.len()..].find(close) {
            Some(index) => js::trim(&text[open.len() + index + close.len()..]).to_string(),
            None => text.to_string(),
        };
    }
    text.to_string()
}

fn enclosing_fence_body(text: &str) -> Option<&str> {
    let b = text.as_bytes();
    if !text.starts_with("```") {
        return None;
    }
    let ws = |c: u8| c == b' ' || c == b'\t';
    let info = |c: u8| c.is_ascii_alphanumeric() || c == b'-' || c == b'_';
    let mut h = 3;
    while h < b.len() && ws(b[h]) {
        h += 1;
    }
    while h < b.len() && info(b[h]) {
        h += 1;
    }
    while h < b.len() && ws(b[h]) {
        h += 1;
    }
    if h >= b.len() || b[h] != b'\n' {
        return None;
    }
    let closing = b.len() - 3;
    if closing <= h || !text.ends_with("```") {
        return None;
    }
    let mut line_start = closing;
    while line_start > h + 1 && ws(b[line_start - 1]) {
        line_start -= 1;
    }
    if b[line_start - 1] != b'\n' {
        return None;
    }
    Some(if line_start - 1 > h + 1 { &text[h + 1..line_start - 1] } else { "" })
}

/// `cleanGeneratedCommitMessage`: drop envelopes, preambles, reasoning, one fence, a list marker.
pub fn clean_generated(raw: &str) -> String {
    let mut text = js::trim(raw).to_string();
    if text.starts_with('{')
        && let Ok(Value::Object(parsed)) = serde_json::from_str::<Value>(&text)
        && let Some(Value::String(inner)) = parsed.get("text")
    {
        text = inner.clone();
    }
    text = js::trim(&text.replace("\r\n", "\n")).to_string();
    if let Some(m) = TOKENS_LINE.find(&text) {
        text = text[..m.start()].trim_end_matches(js::is_js_whitespace).to_string();
    }
    if let Some(newline) = text.find('\n') {
        let first = &text[..newline];
        if PROGRESS_LINE.is_match(first) || DOTS_LINE.is_match(js::trim(first)) {
            text = js::trim(&text[newline + 1..]).to_string();
        }
    }
    text = strip_leading_reasoning(&text);
    if let Some(body) = enclosing_fence_body(&text) {
        text = js::trim(body).to_string();
    }
    js::trim(&LIST_MARKER.replace(&text, "$1")).to_string()
}

impl Pms {
    /// Rewrites the description in the team's style with the report AI agent.
    pub async fn write_report(&self, input: Option<&Value>) -> Res<Value> {
        let map = args::object(input)?;
        let kind = args::one_of(map.get("type"), "type", &["day", "week"])?;
        let date = args::string(map.get("date"), "date", 0, usize::MAX)?;
        let notes = args::string(map.get("notes"), "notes", 0, usize::MAX)?;
        let date = args::date(Some(&json!(date)), "date")?;
        let preview = self.report_preview_data(&kind, &date).await?;
        if preview.entries.is_empty() {
            return Ok(json!({ "success": false, "error": "No time logged in this period." }));
        }
        let prompt = report_prompt(&preview.kind, &preview.entries, &notes);
        let generator = self.report_writer.generator.lock().unwrap().clone();
        let (cancel_tx, mut cancel_rx) = tokio::sync::watch::channel(false);
        *self.report_writer.cancel.lock().unwrap() = Some(cancel_tx);
        let run = generator(prompt, self.data_dir.clone());
        let result = tokio::select! {
            result = run => result,
            _ = cancel_rx.wait_for(|canceled| *canceled) => {
                let mut out = Map::new();
                out.insert("error".into(), json!("Generation canceled."));
                out.insert("canceled".into(), json!(true));
                Generation::Failure(out)
            }
        };
        match result {
            Generation::Failure(fields) => {
                let mut out = Map::new();
                out.insert("success".into(), json!(false));
                out.extend(fields);
                Ok(Value::Object(out))
            }
            Generation::Success { raw_output, agent_label } => {
                // The cleaner trims a leading "- " off the first line; every "[Project] …" line is a bullet.
                let description =
                    LINE_START_BRACKET.replace_all(&clean_generated(&raw_output), "- [").into_owned();
                if description.is_empty() {
                    return Ok(json!({ "success": false, "error": "The agent returned an empty report." }));
                }
                let mut out = json!({ "success": true, "description": description });
                if let Some(label) = agent_label {
                    out["agentLabel"] = json!(label);
                }
                Ok(out)
            }
        }
    }

    pub fn cancel_write_report(&self) {
        if let Some(cancel) = self.report_writer.cancel.lock().unwrap().as_ref() {
            let _ = cancel.send(true);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cleans_agent_output_like_the_ts() {
        assert_eq!(
            clean_generated("Thinking...\n```text\n- [Nova] Fix\n[XYZ] Popup\n```"),
            "[Nova] Fix\n[XYZ] Popup"
        );
        assert_eq!(clean_generated("<think>hmm</think>\n\n- [A] x"), "[A] x");
        assert_eq!(clean_generated(r#"{"text":"- [A] y"}"#), "[A] y");
        assert_eq!(clean_generated("[A] z\n[Tokens] 12 in"), "[A] z");
    }
}
