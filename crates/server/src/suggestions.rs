//! What the user may want to say next, as the agent guesses it once a turn is done
//! (`promptSuggestionsEnabled`). Kept in memory; the composer offers it while the turn is the
//! thread's last.

use std::collections::HashMap;

use serde_json::{Value, json};
use tokio::sync::watch;
use zerux_protocol::Exit;

use crate::State;
use crate::rpc::Reply;
use crate::threads::array;

/// For an agent that has no guess of its own.
pub const INSTRUCTION: &str = "Predict the human user's next message in their own words, under 20 words. Never mimic automatic notifications. If there's no clear follow-up, reply with nothing. Output only the message. Do not use tools.";
/// How the text sent with a message of files alone begins.
const FILES_ONLY: &str = "[user attached";
const MAX_THREADS: usize = 200;

/// The last guess of each thread, with its run.
pub struct Suggestions {
    last: watch::Sender<HashMap<String, Value>>,
}

impl Suggestions {
    pub fn new() -> Suggestions {
        Suggestions { last: watch::channel(HashMap::new()).0 }
    }
}

pub fn enabled(state: &State) -> bool {
    state.settings.full().get("promptSuggestionsEnabled") != Some(&json!(false))
}

/// What the user sent last for the run, if they did it by hand: a guess is of use only then.
fn asked<'a>(projection: &'a Value, run_id: &str) -> Option<&'a Value> {
    let thread = &projection["thread"];
    let run = array(projection, "runs").iter().find(|run| run["id"] == run_id)?;
    let delegated = thread["lineage"]["relationshipToParent"] == "subagent" || !thread["delegatedFrom"].is_null();
    let message = array(projection, "messages").iter().rev().find(|message| message["role"] == "user" && message["runId"] == run_id)?;
    let by_hand = message["createdBy"] == "user" && matches!(message["creationSource"].as_str(), Some("web" | "mobile")) && message["scheduledTaskId"].is_null();
    (by_hand && !delegated && run["restartContinuationOfRunId"].is_null() && message["text"].as_str().map(str::trim) != Some("/compact")).then_some(message)
}

pub fn wanted(state: &State, thread_id: &str, run_id: &str) -> bool {
    enabled(state) && state.projects.store.thread(thread_id).ok().flatten().is_some_and(|(projection, _)| asked(&projection, run_id).is_some())
}

/// The guess worth offering after `message`.
fn worth<'a>(message: &Value, guess: &'a str) -> Option<&'a str> {
    let guess = guess.trim();
    let lower = guess.to_lowercase();
    let echoes = !array(message, "attachments").is_empty() && message["text"].as_str().is_some_and(|text| text.trim().to_lowercase() == lower);
    let mimics = guess.starts_with("Delegated task") || lower.starts_with("update on pull request #") || lower.starts_with(FILES_ONLY);
    (guess.chars().any(char::is_alphanumeric) && !echoes && !mimics).then_some(guess)
}

pub fn offer(state: &State, thread_id: &str, run_id: &str, guess: &str) {
    let Ok(Some((projection, _))) = state.projects.store.thread(thread_id) else { return };
    let Some(text) = asked(&projection, run_id).and_then(|message| worth(message, guess)).filter(|_| enabled(state)) else { return };
    state.suggestions.last.send_modify(|last| {
        if last.len() >= MAX_THREADS {
            last.clear();
        }
        last.insert(thread_id.to_owned(), json!({ "runId": run_id, "text": text }));
    });
}

pub async fn subscribe(state: &State, payload: &Value, reply: &Reply) -> Exit {
    let thread_id = payload["threadId"].as_str().unwrap_or_default();
    let mut changes = state.suggestions.last.subscribe();
    let mut sent = None;
    loop {
        let now = changes.borrow_and_update().get(thread_id).cloned().unwrap_or_default();
        if sent.as_ref() != Some(&now) {
            reply.chunk(vec![now.clone()]).await;
            sent = Some(now);
        }
        if changes.changed().await.is_err() {
            return std::future::pending().await;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_message_sent_by_hand_gets_a_guess() {
        let thread = |message: Value| {
            let mut thread = json!({ "thread": { "lineage": {} }, "runs": [{ "id": "r" }], "messages": [{ "role": "user", "runId": "r", "text": "fix it", "createdBy": "user", "creationSource": "web" }] });
            thread["messages"][0].as_object_mut().unwrap().extend(message.as_object().unwrap().clone());
            thread
        };
        assert!(asked(&thread(json!({})), "r").is_some());
        for other in [json!({ "createdBy": "agent" }), json!({ "scheduledTaskId": "s" }), json!({ "text": "/compact" }), json!({ "creationSource": "server" })] {
            assert!(asked(&thread(other.clone()), "r").is_none(), "{other}");
        }
    }

    #[test]
    fn empty_and_echoed_guesses_are_dropped() {
        let message = json!({ "text": "Look", "attachments": [{}] });
        assert_eq!(worth(&message, " Chạy test đi \n"), Some("Chạy test đi"));
        for guess in ["", "...", "—", "look", "Delegated task done"] {
            assert_eq!(worth(&message, guess), None, "{guess}");
        }
    }
}
