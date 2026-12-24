//! Echo: a stand-in agent that answers each message with the message itself, streamed a few
//! words at a time. It drives a run through the states a real agent does (starting, running,
//! a streaming reply, completed), so the chat works end to end before real agents exist.

use std::sync::Arc;
use std::time::Duration;

use serde_json::{Value, json};

use crate::handoff::Opened;
use crate::{State, agent};
use crate::threads::{event, new_id, next_ordinal, now, record_run as record, settle_events};

pub const INSTANCE_ID: &str = "echo";

/// How long Echo waits before each piece of its reply, like a model producing tokens.
const PACE: Duration = Duration::from_millis(40);

/// The provider entry the UI lists, so the composer can send to Echo.
pub fn provider(checked_at: &str) -> Value {
    json!({
        "instanceId": INSTANCE_ID,
        "driver": INSTANCE_ID,
        "displayName": "Echo",
        "enabled": true,
        "installed": true,
        "version": null,
        "status": "ready",
        "auth": { "status": "authenticated" },
        "checkedAt": checked_at,
        "models": [{ "slug": INSTANCE_ID, "name": "Echo", "isCustom": false, "isDefault": true, "capabilities": null }],
        "slashCommands": [],
        "skills": [],
    })
}

/// The reply in the pieces it streams in: the message, a word (with the space before it) at a
/// time.
fn pieces(text: &str) -> Vec<String> {
    let reply = format!("Echo: {text}");
    let mut out = Vec::new();
    let mut piece = String::new();
    for character in reply.chars() {
        if character.is_whitespace() && !piece.trim().is_empty() {
            out.push(std::mem::take(&mut piece));
        }
        piece.push(character);
    }
    if !piece.is_empty() {
        out.push(piece);
    }
    out
}

/// Answers run `run_id` of the thread, then marks the run completed.
pub async fn answer(state: Arc<State>, thread_id: String, run_id: String, text: String) {
    let run = Some(run_id.as_str());
    tokio::time::sleep(PACE).await;
    let Ok(plan) = agent::plan(&state, &thread_id, &run_id, INSTANCE_ID) else { return state.threads.finished(&run_id) };
    let native = plan.native_thread.clone().unwrap_or_else(new_id);
    let opened = if plan.native_thread.is_some() { Opened::Resumed } else { Opened::New };
    let (started, _) = agent::begin_run(&state, INSTANCE_ID, &thread_id, &run_id, &plan, &native, opened, None).await;
    if !started {
        return state.threads.finished(&run_id);
    }

    let message_id = new_id();
    let item_id = new_id();
    let mut message = Value::Null;
    let mut item = Value::Null;
    let opened = record(&state, &thread_id, &run_id, |_, projection| {
        let at = now();
        message = json!({
            "id": message_id, "threadId": thread_id, "runId": run_id, "nodeId": null, "role": "assistant",
            "text": "", "attachments": [], "streaming": true, "createdAt": at, "updatedAt": at,
            "createdBy": "agent", "creationSource": "provider",
        });
        item = json!({
            "id": item_id, "threadId": thread_id, "runId": run_id, "nodeId": null, "providerThreadId": null,
            "providerTurnId": null, "nativeItemRef": null, "parentItemId": null, "ordinal": next_ordinal(projection),
            "status": "running", "title": null, "startedAt": at, "completedAt": null, "updatedAt": at,
            "type": "assistant_message", "messageId": message_id, "text": "", "streaming": true,
        });
        vec![event("message.updated", &thread_id, run, message.clone(), &at), event("turn-item.updated", &thread_id, run, item.clone(), &at)]
    })
    .await;
    if !opened {
        return state.threads.finished(&run_id);
    }

    let mut reply = String::new();
    for piece in pieces(&text) {
        tokio::time::sleep(PACE).await;
        reply.push_str(&piece);
        let streamed = record(&state, &thread_id, &run_id, |_, _| {
            let at = now();
            for record in [&mut message, &mut item] {
                record["text"] = json!(reply);
                record["updatedAt"] = json!(at);
            }
            vec![event("message.updated", &thread_id, run, message.clone(), &at), event("turn-item.updated", &thread_id, run, item.clone(), &at)]
        })
        .await;
        if !streamed {
            return state.threads.finished(&run_id);
        }
    }

    record(&state, &thread_id, &run_id, |_, projection| settle_events(projection, "completed", &now())).await;
    state.threads.finished(&run_id);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_reply_streams_word_by_word_and_adds_up_to_the_message() {
        let pieces = pieces("xin  chào bạn");
        assert_eq!(pieces, ["Echo:", " xin", "  chào", " bạn"]);
        assert_eq!(pieces.concat(), "Echo: xin  chào bạn");
    }
}
