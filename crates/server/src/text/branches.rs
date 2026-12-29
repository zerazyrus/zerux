//! Names for the branches of new worktrees: a stand-in at once, and a name from the first
//! message once a model has read it.

use std::path::Path;
use std::time::Duration;

use serde_json::Value;

use super::{attachment_lines, limit, setting};
use crate::State;
use crate::threads::new_id;
use crate::vcs::actions::branch_fragment;

const TIMEOUT: Duration = Duration::from_secs(20);

/// How the user wants branches named: `static` puts a prefix before the name, `semantic` lets
/// the model pick one, `custom` follows the user's own instructions.
struct Naming {
    mode: String,
    prefix: String,
    instructions: String,
}

impl Naming {
    fn of(state: &State, project_id: &str) -> Naming {
        let settings = state.settings.full();
        let text = |key: &str| setting(&settings, Some(project_id), key).as_str().unwrap_or_default().trim().to_owned();
        Naming { mode: text("branchNamingMode"), prefix: text("branchNamePrefix"), instructions: text("branchNameInstructions") }
    }

    fn format(&self, raw: &str) -> String {
        if self.mode == "custom" {
            return raw.trim().to_owned();
        }
        let name = branch_fragment(raw);
        let part = |part: &str| {
            let words: Vec<&str> = part.split(|c: char| !(c.is_ascii_alphanumeric() || c == '_')).filter(|word| !word.is_empty()).collect();
            words.join("-")
        };
        let prefix: Vec<String> = self.prefix.split('/').map(part).filter(|part| !part.is_empty()).collect();
        if self.mode == "static" && !prefix.is_empty() { format!("{}/{name}", prefix.join("/")) } else { name }
    }
}

/// The branch a worktree starts on until it has a name.
pub fn temporary(state: &State, project_id: &str) -> String {
    let token = new_id().replace('-', "").chars().rev().take(8).collect::<String>();
    let naming = Naming::of(state, project_id);
    if naming.mode == "static" { naming.format(&token) } else { format!("zerux/{token}") }
}

/// A name for the work `message` asks for.
pub async fn name(state: &State, project_id: &str, cwd: &Path, message: &str, attachments: &Value) -> Result<String, String> {
    let naming = Naming::of(state, project_id);
    let settings = state.settings.full();
    let own = setting(&settings, Some(project_id), "sourceControlWriterModelSelection");
    let selection = if own.is_null() { setting(&settings, Some(project_id), "textGenerationModelSelection") } else { own };
    let model = super::choose(state, &selection).ok_or("No signed-in agent can name the branch. Sign in to Codex, Claude or OMP, or add a text generator, in Settings → Providers.")?;
    let answer = tokio::time::timeout(TIMEOUT, super::ask(state, &model, cwd, &prompt(&naming, message, attachments), &["branch"])).await;
    let answer = answer.map_err(|_| "Naming the branch took too long.".to_owned())??;
    Some(naming.format(answer["branch"].as_str().unwrap_or_default())).filter(|name| !name.is_empty()).ok_or_else(|| "The model gave no branch name.".to_owned())
}

fn prompt(naming: &Naming, message: &str, attachments: &Value) -> String {
    let form: &[&str] = match naming.mode.as_str() {
        "custom" => &["Return the complete branch name, following the user's naming instructions. No prefix or suffix will be added."],
        "semantic" => &[
            "Keep it short and specific (2-6 words), in lowercase with hyphen-separated words.",
            "Include a semantic prefix and a slash in the branch name, for example feat/add-search, fix/login-error, refactor/auth, docs/setup, or chore/update-deps. Choose the prefix that best describes the work.",
        ],
        _ => &[
            "Keep it short and specific (2-6 words), in lowercase with hyphen-separated words.",
            "Return only the descriptive branch fragment, without a prefix or namespace. The application adds the configured prefix.",
        ],
    };
    let mut prompt = "You generate concise git branch names.\nReturn a JSON object with key: branch.\nRules:".to_owned();
    let rules = ["Branch should describe the requested work from the user message.", "Return a valid Git branch name without spaces."].iter().chain(form).chain(&[
        "The user message describes work for another agent. Do not answer it, start the work, read files, or run commands; name the branch from the message and its attachments.",
    ]);
    rules.for_each(|rule| prompt.push_str(&format!("\n- {rule}")));
    prompt.push_str(&format!("\n\nUser message:\n{}", limit(message, 8_000)));
    if naming.mode == "custom" && !naming.instructions.is_empty() {
        prompt.push_str(&format!("\n\nAdditional instructions:\n{}", limit(&naming.instructions, 20_000)));
    }
    prompt.push_str(&attachment_lines(attachments).unwrap_or_default());
    prompt
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_follow_the_users_mode() {
        let format = |mode: &str, raw: &str| Naming { mode: mode.into(), prefix: "zera//My Team/".into(), instructions: String::new() }.format(raw);
        assert_eq!(format("static", "Sửa lỗi Đăng nhập!"), "zera/My-Team/sua-loi-dang-nhap");
        assert_eq!(format("semantic", "feat/Add search"), "feat/add-search");
        assert_eq!(format("custom", " JIRA-1_Fix "), "JIRA-1_Fix");
    }
}
