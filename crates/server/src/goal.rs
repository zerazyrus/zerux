//! `/goal`: an objective the agent keeps working toward over as many turns as it takes. Codex,
//! Claude and Antigravity run goals themselves; Zerux reads the command, shows the goal on the
//! thread and makes room for it.

use serde_json::{Value, json};

use crate::threads::{array, event, now};
use crate::{State, acp, claude, codex, instances, providers};

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Command<'a> {
    Show,
    Clear,
    Pause,
    Resume,
    Set(&'a str),
}

/// The goal command `text` is. A message with files is an ordinary prompt.
pub fn parse(text: &str, has_files: bool) -> Option<Command<'_>> {
    let rest = text.trim().strip_prefix("/goal").filter(|rest| !has_files && rest.chars().next().is_none_or(char::is_whitespace))?.trim();
    Some(match rest.to_lowercase().as_str() {
        "" | "edit" => Command::Show,
        "clear" => Command::Clear,
        "pause" => Command::Pause,
        "resume" => Command::Resume,
        _ => Command::Set(rest),
    })
}

impl Command<'_> {
    /// Whether the command ends the running turn, whose goal is `goal`: it starts goal work, or
    /// stops the goal that drives the turn.
    pub fn stops_run(self, goal: &Value) -> bool {
        match self {
            Command::Set(_) | Command::Resume => true,
            Command::Clear | Command::Pause => is_active(goal),
            Command::Show => false,
        }
    }
}

pub fn is_active(goal: &Value) -> bool {
    goal["status"] == "active"
}

/// The goal command a message to `instance` is, if that agent knows goals. Refuses the ones the
/// agent would take for a new objective.
pub fn command<'a>(state: &State, instance: &str, text: &'a str, has_files: bool) -> Result<Option<Command<'a>>, String> {
    let Some(command) = parse(text, has_files) else { return Ok(None) };
    match instances::driver(state, instance) {
        Some(codex::INSTANCE_ID) => {}
        Some(claude::INSTANCE_ID) if matches!(command, Command::Pause | Command::Resume) => {
            return Err("Claude goals cannot be paused or resumed. Send /goal clear to remove the goal.".to_owned());
        }
        Some(claude::INSTANCE_ID) => {}
        Some(acp::ANTIGRAVITY) if array(&providers::entry(state, instance), "slashCommands").iter().any(|known| known["name"] == "goal") => {
            if !matches!(command, Command::Set(_)) {
                return Err("Antigravity accepts /goal followed by an objective. Interrupt the running turn, then ask Antigravity to stop the current goal.".to_owned());
            }
        }
        _ => return Ok(None),
    }
    Ok(Some(command))
}

/// The goal of the conversation the thread uses now.
pub fn of_thread(projection: &Value) -> Value {
    let active = &projection["thread"]["activeProviderThreadId"];
    array(projection, "providerThreads").iter().find(|thread| !active.is_null() && thread["id"] == *active).map(|thread| thread["goal"].clone()).unwrap_or_default()
}

/// The goal recorded for the agent's conversation `native`.
pub fn stored(state: &State, thread_id: &str, native: &str) -> Value {
    let projection = state.projects.store.thread(thread_id).ok().flatten().map(|(projection, _)| projection).unwrap_or_default();
    array(&projection, "providerThreads").iter().find(|thread| thread["nativeThreadRef"]["nativeId"] == native).map(|thread| thread["goal"].clone()).unwrap_or_default()
}

/// Shows `goal`, or none, as the goal of the agent's conversation `native`.
pub async fn publish(state: &State, thread_id: &str, native: &str, goal: &Value) {
    let written = state.threads.write(state, thread_id, None, |projection| {
        let Some(projection) = projection.filter(|p| p["thread"]["deletedAt"].is_null()) else { return Ok(Vec::new()) };
        let known = array(projection, "providerThreads").iter().find(|thread| thread["nativeThreadRef"]["nativeId"] == native && thread["goal"] != *goal);
        Ok(known
            .map(|thread| {
                let (mut thread, at) = (thread.clone(), now());
                thread["goal"] = goal.clone();
                thread["updatedAt"] = json!(at);
                event("provider-thread.updated", thread_id, None, thread, &at)
            })
            .into_iter()
            .collect())
    });
    if let Err(error) = written.await {
        eprintln!("[goal] {thread_id}: {error}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_goal_commands_only() {
        assert_eq!(parse(" /goal  Make it green\nand fast ", false), Some(Command::Set("Make it green\nand fast")));
        assert_eq!(parse("/goal", false), Some(Command::Show));
        assert_eq!(parse("/goal PAUSE", false), Some(Command::Pause));
        assert_eq!((parse("/goals x", false), parse("/goal x", true), parse("a /goal x", false)), (None, None, None));
    }

    #[test]
    fn only_a_command_about_the_running_goal_stops_the_turn() {
        let (active, paused) = (json!({ "status": "active" }), json!({ "status": "paused" }));
        assert!(Command::Set("x").stops_run(&Value::Null) && Command::Clear.stops_run(&active));
        assert!(!Command::Clear.stops_run(&paused) && !Command::Show.stops_run(&active));
    }
}
