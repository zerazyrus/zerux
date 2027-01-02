//! Short texts Zerux asks a model for: commit messages, pull requests, branch names and thread
//! titles. The model is the one of the settings; when its agent cannot answer, another agent that
//! can.
//!
//! - [`cli`]: asking the `codex`, `claude` or `omp` CLI.
//! - [`generators`]: asking a model API the user added.
//! - [`titles`] and [`branches`]: thread titles and the branches of new worktrees.

pub mod branches;
mod cli;
pub mod generators;
pub mod titles;

use std::path::Path;
use std::time::Duration;

use serde_json::{Map, Value, json};

use crate::settings::Object;
use crate::{State, acp, agent, claude, codex, instances, providers};

const TIMEOUT: Duration = Duration::from_secs(180);

/// The model an agent writes with when the chosen one cannot.
fn default_model(driver: &str) -> &'static str {
    match driver {
        codex::INSTANCE_ID => "gpt-6-luna",
        acp::OMP => cli::OMP_SMALL_MODEL,
        _ => "haiku",
    }
}

/// Setting `key` for a project: its own value, else everyone's.
pub fn setting(settings: &Object, project_id: Option<&str>, key: &str) -> Value {
    let own = project_id.and_then(|id| settings.get("projectSettingsOverrides")?.get(id)?.get(key));
    own.or_else(|| settings.get(key)).cloned().unwrap_or_default()
}

/// Who writes: a model of an agent instance, or of a text generator.
#[derive(Clone, Debug)]
pub struct Model {
    pub instance: String,
    pub driver: Option<&'static str>,
    model: String,
    effort: Option<String>,
}

/// What an answer has to look like: an object of these strings.
pub type Keys<'a> = &'a [&'a str];

/// Whether Zerux can ask the agent for a text.
pub fn writes(driver: Option<&str>) -> bool {
    matches!(driver, Some(codex::INSTANCE_ID | claude::INSTANCE_ID | acp::OMP))
}

/// Whether instance `id` is known to be unable to answer. One not checked yet may still.
fn unusable(state: &State, id: &str) -> bool {
    let entry = providers::entry(state, id);
    !agent::enabled(state, id) || !writes(instances::driver(state, id)) || (entry["status"] == "error" && (entry["installed"] != true || entry["auth"]["status"] == "unauthenticated"))
}

/// The model `selection` names, else another agent that is signed in: the default instances
/// first, then the ones the user added. None when nobody can write.
pub fn choose(state: &State, selection: &Value) -> Option<Model> {
    let id = selection["instanceId"].as_str().unwrap_or_default();
    let of = |id: &str, driver: Option<&'static str>, model: &str, effort| Model { instance: id.to_owned(), driver, model: model.to_owned(), effort };
    let model = selection["model"].as_str().unwrap_or("default");
    if generators::configured(state, id).is_some() {
        return Some(of(id, None, model, None));
    }
    if !unusable(state, id) {
        let driver = instances::driver(state, id);
        let option = match driver {
            Some(codex::INSTANCE_ID) => "reasoningEffort",
            Some(acp::OMP) => "thinking",
            _ => "effort",
        };
        let effort = agent::option(selection, option);
        return Some(of(id, driver, model, effort));
    }
    let other = instances::all(state).into_iter().find(|(other, driver)| other != id && writes(Some(driver)) && providers::ready(state, other))?;
    let model = default_model(other.1);
    Some(of(&other.0, Some(other.1), model, None))
}

/// Asks `model` in `cwd` for an object of the strings `keys`.
pub async fn ask(state: &State, model: &Model, cwd: &Path, prompt: &str, keys: Keys<'_>) -> Result<Value, String> {
    let answer = match model.driver {
        None => generators::generate(state, &model.instance, &model.model, prompt).await?,
        Some(driver) => {
            let properties: Map<String, Value> = keys.iter().map(|key| ((*key).to_owned(), json!({ "type": "string" }))).collect();
            let schema = json!({ "type": "object", "properties": properties, "required": keys, "additionalProperties": false }).to_string();
            let mut program = instances::program(state, &model.instance).await?;
            if driver == acp::OMP {
                program.args.clear();
                acp::cloudgo::route(state, &mut program.env, &mut program.args).await;
            }
            let question = cli::Question { program: &program, model: &model.model, effort: model.effort.as_deref(), cwd, prompt, schema: &schema };
            match driver {
                codex::INSTANCE_ID => question.codex().await?,
                acp::OMP => question.omp().await?,
                _ => question.claude().await?,
            }
        }
    };
    if keys.iter().all(|key| answer[*key].is_string()) { Ok(answer) } else { Err("The model's answer was not in the form asked for.".to_owned()) }
}

/// The first `max` characters, marked when something was left out.
pub fn limit(text: &str, max: usize) -> String {
    match text.char_indices().nth(max) {
        Some((end, _)) => format!("{}\n\n[truncated]", &text[..end]),
        None => text.to_owned(),
    }
}

/// What the user attached, for a prompt: names, not contents.
fn attachment_lines(attachments: &Value) -> Option<String> {
    let line = |a: &Value| format!("- {} ({}, {} bytes)", a["name"].as_str().unwrap_or("file"), a["mimeType"].as_str().unwrap_or("unknown"), a["sizeBytes"].as_u64().unwrap_or(0));
    let lines: Vec<String> = attachments.as_array().into_iter().flatten().map(line).collect();
    (!lines.is_empty()).then(|| format!("\n\nAttachment metadata:\n{}", limit(&lines.join("\n"), 4_000)))
}
