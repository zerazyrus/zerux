//! Commit messages and pull request texts written by the user's agent (see [`crate::text`]).

use std::path::Path;

use serde_json::Value;

use super::git;
use crate::text::{self, limit};
use crate::{State, claude};

const REPO_STYLE: [&str; 2] = [
    "Follow the repository's established commit message style when examples are available.",
    "Follow the repository's established change request title and body style when examples are available.",
];
const CONVENTIONAL_STYLE: [&str; 2] = [
    "Use Conventional Commits when generating commit subjects. Prefer the narrowest accurate type and include a scope only when it is obvious from the diff. Start the description after the colon with a lowercase word, never a proper noun or acronym, because commitlint rejects a capitalized description.",
    "Keep the change request title concise. When the listed commits use Conventional Commits, write the title as a Conventional Commit subject too, for example 'feat(web): add a recorder', with the narrowest accurate type, a scope only when obvious, and a lowercase description. Otherwise do not force Conventional Commit syntax into the title.",
];

/// The agent that writes, and the style the user chose.
pub struct Writer<'a> {
    state: &'a State,
    cwd: &'a Path,
    model: text::Model,
    style: Value,
}

impl<'a> Writer<'a> {
    /// The writer model of the settings, else the one for all texts, else another agent that is
    /// signed in. None when no agent can write.
    pub fn new(state: &'a State, cwd: &'a Path, project_id: Option<&str>) -> Option<Writer<'a>> {
        let settings = state.settings.full();
        let setting = |key: &str| text::setting(&settings, project_id, key);
        let chosen = Some(setting("sourceControlWriterModelSelection")).filter(|chosen| !chosen.is_null()).unwrap_or_else(|| setting("textGenerationModelSelection"));
        Some(Writer { state, cwd, model: text::choose(state, &chosen)?, style: setting("sourceControlWritingStyle") })
    }

    /// The style instructions, for commits (`which` 0) or pull requests (1).
    async fn instructions(&self, which: usize) -> Vec<String> {
        let text = match self.style["mode"].as_str() {
            Some("conventional_commits") => CONVENTIONAL_STYLE[which].to_owned(),
            Some("custom") => self.style["customInstructions"].as_str().unwrap_or_default().trim().to_owned(),
            _ => {
                let mut text = REPO_STYLE[which].to_owned();
                if let Some(subjects) = git::read(self.cwd, &["log", "-10", "--no-merges", "--format=%s"]).await.filter(|s| !s.trim().is_empty()) {
                    text.push_str(&format!("\n\nRecent commit subjects from this repository:\n{}", subjects.trim()));
                }
                let root = git::read(self.cwd, &["rev-parse", "--show-toplevel"]).await.unwrap_or_default();
                let mut seen = String::new();
                for name in if self.model.driver == Some(claude::INSTANCE_ID) { &["AGENTS.md", "CLAUDE.md"][..] } else { &["AGENTS.md"][..] } {
                    let Ok(file) = tokio::fs::read_to_string(Path::new(root.trim_end_matches('\n')).join(name)).await else { continue };
                    if !file.trim().is_empty() && file != seen {
                        text.push_str(&format!("\n\nLocal {name}:\n{}", limit(file.trim(), 8_000)));
                        seen = file;
                    }
                }
                text
            }
        };
        if text.is_empty() { Vec::new() } else { vec![String::new(), "Additional instructions:".to_owned(), limit(&text, 20_000)] }
    }

    /// `{ subject, body }`, with `branch` when asked for.
    pub async fn commit_message(&self, branch: Option<&str>, summary: &str, patch: &str, with_branch: bool) -> Result<Value, String> {
        let mut lines = vec![
            "You write concise git commit messages.".to_owned(),
            format!("Return a JSON object with keys: subject, body{}.", if with_branch { ", branch" } else { "" }),
            "Rules:".to_owned(),
            "- subject must be imperative, <= 72 chars, and no trailing period".to_owned(),
            "- body can be empty string or short bullet points".to_owned(),
        ];
        if with_branch {
            lines.push("- branch must be a short semantic git branch fragment for this change".to_owned());
        }
        lines.push("- capture the primary user-visible or developer-visible change".to_owned());
        lines.extend(self.instructions(0).await);
        lines.extend([
            String::new(),
            format!("Branch: {}", branch.unwrap_or("(detached)")),
            String::new(),
            "Staged files:".to_owned(),
            limit(summary, 6_000),
            String::new(),
            "Staged patch:".to_owned(),
            limit(patch, 40_000),
        ]);
        self.ask(&lines.join("\n"), if with_branch { &["subject", "body", "branch"] } else { &["subject", "body"] }).await
    }

    /// `{ title, body }` of a pull request from `head` into `base`.
    pub async fn pull_request(&self, base: &str, head: &str, commits: &str, stat: &str, patch: &str, template: Option<&str>) -> Result<Value, String> {
        let template = template.filter(|_| self.style["followChangeRequestTemplates"] != false);
        let custom = self.style["mode"] == "custom" && self.style["customInstructions"].as_str().is_some_and(|s| !s.trim().is_empty());
        let body_rules: &[&str] = if template.is_some() {
            &[
                "- body must be markdown and follow the repository change request template structure",
                "- fill in the template sections appropriately for this change",
                "- drop HTML comments from the template in the generated body",
                "- keep the template's markdown structure",
            ]
        } else if custom {
            &[
                "- by default, the body is markdown with headings '## Summary' (short bullet points) and '## Testing' (bullet points with concrete checks or 'Not run' where appropriate)",
                "- follow the additional instructions below; where they conflict with this default body format, including asking for an empty body, they win",
            ]
        } else {
            &[
                "- body must be markdown and include headings '## Summary' and '## Testing'",
                "- under Summary, provide short bullet points",
                "- under Testing, include bullet points with concrete checks or 'Not run' where appropriate",
            ]
        };
        let mut lines: Vec<String> = ["You write source control change request content.", "Return a JSON object with keys: title, body.", "Rules:", "- title should be concise and specific"]
            .iter()
            .chain(body_rules)
            .map(|line| (*line).to_owned())
            .collect();
        lines.extend(self.instructions(1).await);
        if let Some(template) = template {
            lines.extend([String::new(), "Repository change request template:".to_owned(), limit(template.trim(), 8_000)]);
        }
        lines.extend([String::new(), format!("Base branch: {base}"), format!("Head branch: {head}")]);
        for (heading, text, max) in [("Commits:", commits, 12_000), ("Diff stat:", stat, 12_000), ("Diff patch:", patch, 40_000)] {
            lines.extend([String::new(), heading.to_owned(), limit(text, max)]);
        }
        self.ask(&lines.join("\n"), &["title", "body"]).await
    }

    async fn ask(&self, prompt: &str, keys: text::Keys<'_>) -> Result<Value, String> {
        text::ask(self.state, &self.model, self.cwd, prompt, keys).await
    }
}
