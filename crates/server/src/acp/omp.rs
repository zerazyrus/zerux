//! What is particular to OMP, whose CLI speaks the protocol by itself. It runs the models of many
//! vendors, each with a sign-in of its own that OMP keeps.

use std::path::{Path, PathBuf};

use serde_json::{Value, json};

use super::cloudgo;
use super::config::Setup;
use super::rpc::Launch;
use super::session::{Agent, CALL_WAIT};
use crate::threads::new_id;

/// Models looked at one by one for the thinking levels they take.
const MAX_LOOKED_AT: usize = 64;

/// OMP signs in to a model vendor in a terminal, or to the team's gateway with a key; what it
/// advertises only uses the sign-ins it has.
pub fn auth_methods() -> Value {
    json!([{ "id": "login", "name": "All model providers", "description": "Pick a model provider and sign in to it, or enter its API key.", "type": "terminal", "args": ["auth-broker", "login"] },
        { "id": cloudgo::METHOD, "name": "CloudGO AI Gateway", "description": "Sets up ckit and signs in with your gateway key.", "type": "env_var" }])
}

/// The arguments that make OMP ask for what the thread's policy decides on. The user's own OMP
/// settings may allow everything.
pub fn approval(runtime_mode: &str, plan_mode: bool) -> [String; 2] {
    let asks = plan_mode || matches!(runtime_mode, "approval-required" | "auto-accept-edits");
    ["--approval-mode".to_owned(), if asks { "always-ask" } else { "yolo" }.to_owned()]
}

/// A folder for the sessions of a check, which OMP would keep among the user's own. Removed when
/// dropped, so it must outlive the agent.
pub struct Sessions(PathBuf);

impl Sessions {
    pub fn aside(launch: &mut Launch, folder: &Path) -> Sessions {
        let sessions = folder.join(format!("sessions-{}", new_id()));
        launch.args.extend(["--session-dir".to_owned(), sessions.to_string_lossy().into_owned()]);
        Sessions(sessions)
    }
}

impl Drop for Sessions {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// The models with the thinking levels of each, which OMP only tells of the model in use.
pub async fn models(agent: &mut Agent, session: &str, setup: &Setup) -> Vec<Value> {
    let mut models = setup.shown_models();
    let mut now = setup.clone();
    for model in models.iter_mut().filter(|model| model["isDefault"] != true).take(MAX_LOOKED_AT) {
        let Some(change) = model["slug"].as_str().and_then(|slug| now.set_model(slug).ok().flatten()) else { continue };
        let mut params = change.params.clone();
        params["sessionId"] = json!(session);
        let Ok((reply, updates)) = agent.call(change.method, params, CALL_WAIT).await else { break };
        now.made(&change, &reply);
        for update in &updates { now.update(update); }
        if let Some(own) = now.shown_models().into_iter().find(|own| own["slug"] == model["slug"]) {
            model["capabilities"] = own["capabilities"].clone();
        }
    }
    for model in &mut models {
        // The same model may come from two vendors.
        if let Some((vendor, _)) = model["slug"].as_str().and_then(|slug| slug.split_once('/')) {
            let name = cloudgo::VENDORS.iter().find(|(id, _)| *id == vendor).map_or(vendor, |(_, name)| name);
            model["subProvider"] = json!(name);
        }
        // Plan mode is the thread's.
        if let Some(options) = model["capabilities"]["optionDescriptors"].as_array_mut() {
            options.retain(|option| option["role"] != "mode");
        }
    }
    models
}

/// The vendors of `models`, in their order, for the UI to group them by.
pub fn vendors(models: &[Value]) -> Vec<Value> {
    let mut names: Vec<&str> = Vec::new();
    for name in models.iter().filter_map(|model| model["subProvider"].as_str()) {
        if !names.contains(&name) {
            names.push(name);
        }
    }
    names.into_iter().map(|name| json!({ "name": name })).collect()
}

/// The plan OMP asks to carry out. It does so with a form, where the thread shows the plan and
/// ends its turn.
pub fn proposed_plan(params: &Value) -> Option<&str> {
    let (_, plan) = params["message"].as_str()?.strip_prefix("Approve plan \"")?.split_once("\" and start implementation?")?;
    Some(plan.trim()).filter(|plan| !plan.is_empty())
}

/// Puts what a command printed where other agents have it: OMP repeats the command there.
pub fn tidy(call: &mut Value) {
    if call["kind"] != "execute" {
        return;
    }
    let result = &call["rawOutput"];
    let details = &result["details"];
    // Only a failed command tells its exit code.
    let code = details["exitCode"].as_i64().or_else(|| (call["status"] == "completed" && details["wallTimeMs"].is_number()).then_some(0));
    let texts = result["content"].as_array().into_iter().flatten().filter_map(|part| part["text"].as_str());
    let printed = texts.collect::<Vec<_>>().join("\n");
    let notice = code.map(|code| format!("[exit code {code}]")).unwrap_or_default();
    let printed = printed.strip_suffix(&notice).map_or(printed.as_str(), str::trim_end).to_owned();
    let mut content: Vec<Value> = call["content"].as_array().into_iter().flatten().filter(|part| part["type"] != "content").cloned().collect();
    // A terminal shows its output by itself.
    if !printed.is_empty() && !content.iter().any(|part| part["type"] == "terminal") {
        content.push(json!({ "type": "content", "content": { "type": "text", "text": printed } }));
    }
    call["content"] = json!(content);
    if let Some(code) = code {
        call["rawOutput"]["exitCode"] = json!(code);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_command_shows_what_it_printed_and_its_exit_code() {
        let echo = json!([{ "type": "content", "content": { "type": "text", "text": "$ echo hi; exit 3" } }]);
        let mut call = json!({ "kind": "execute", "status": "pending", "content": echo });
        tidy(&mut call);
        assert_eq!(call["content"], json!([]));
        call["status"] = json!("failed");
        call["content"] = echo;
        call["rawOutput"] = json!({ "content": [{ "type": "text", "text": "hi\n\n[exit code 3]" }], "details": { "exitCode": 3, "wallTimeMs": 9.5 } });
        // Reported again with nothing new, it must stay as it is.
        for _ in 0..2 {
            tidy(&mut call);
            assert_eq!((&call["content"][0]["content"]["text"], &call["rawOutput"]["exitCode"]), (&json!("hi"), &json!(3)));
        }
        call["status"] = json!("completed");
        call["rawOutput"] = json!({ "content": [{ "type": "text", "text": "fine\n" }], "details": { "wallTimeMs": 4 } });
        tidy(&mut call);
        assert_eq!((&call["content"][0]["content"]["text"], &call["rawOutput"]["exitCode"]), (&json!("fine\n"), &json!(0)));
    }

    #[test]
    fn a_plan_is_read_from_the_question_about_it() {
        let asked = json!({ "message": "Approve plan \"a-b\" and start implementation?\n\n1. Do \"it\".\n" });
        assert_eq!(proposed_plan(&asked), Some("1. Do \"it\"."));
        assert_eq!(proposed_plan(&json!({ "message": "Which colour?" })), None);
    }
}
