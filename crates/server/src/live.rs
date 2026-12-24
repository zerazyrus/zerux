//! Agents that work on past the end of a run. A background subagent or command keeps the agent's
//! process with its thread: the next message goes to that process, and when the agent takes up
//! the work's outcome by itself, a run of its own shows it.

use std::collections::HashMap;
use std::sync::Mutex;

use serde_json::{Value, json};
use tokio::sync::mpsc;

use crate::State;
use crate::attachments::prompt::Prompt;
use crate::queue::Steer;
use crate::threads::{Message, array, is_active_run, message_events, new_id, now};

/// A label in a notice is cut to this many characters.
const LABEL_CHARS: usize = 80;

/// A run on its way to the agent.
pub struct Next {
    /// The agent instance that answers.
    pub instance: String,
    pub run_id: String,
    pub prompt: Prompt,
    /// What the user sends while it runs.
    pub mailbox: mpsc::UnboundedReceiver<Steer>,
}

/// The threads whose agent takes its next runs itself, by app thread.
#[derive(Default)]
pub struct Sessions {
    open: Mutex<HashMap<String, mpsc::UnboundedSender<Next>>>,
}

impl Sessions {
    fn lock(&self) -> std::sync::MutexGuard<'_, HashMap<String, mpsc::UnboundedSender<Next>>> {
        self.open.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// Gives the run to the thread's session, or back when there is none.
    pub fn hand(&self, thread_id: &str, next: Next) -> Option<Next> {
        match self.lock().get(thread_id) {
            Some(session) => session.send(next).err().map(|error| error.0),
            None => Some(next),
        }
    }

    pub fn open(&self, thread_id: &str) -> mpsc::UnboundedReceiver<Next> {
        let (sender, runs) = mpsc::unbounded_channel();
        self.lock().insert(thread_id.to_owned(), sender);
        runs
    }

    /// Ends the session; returns the runs it was handed and never began.
    pub fn close(&self, thread_id: &str, mut runs: mpsc::UnboundedReceiver<Next>) -> Vec<Next> {
        self.lock().remove(thread_id);
        std::iter::from_fn(|| runs.try_recv().ok()).collect()
    }
}

/// Background work that ended.
#[derive(Clone, Debug)]
pub struct Report {
    /// `subagent`, `command`, `monitor` or `background_task`.
    pub kind: &'static str,
    pub label: Option<String>,
    /// `completed`, `failed`, `cancelled` or `unknown`.
    pub outcome: &'static str,
    pub child_thread: Option<String>,
    pub exit_code: Option<i64>,
}

/// What the timeline says about `reports`.
pub fn notification(reports: &[Report]) -> Value {
    let Some(first) = reports.first() else {
        return json!({ "source": { "kind": "background_task" }, "outcome": "updated", "summary": "Background activity updated" });
    };
    let said = |report: &Report| {
        let noun = match report.kind {
            "subagent" => "Subagent",
            "command" => "Command",
            "monitor" => "Monitor",
            _ => "Background task",
        };
        let verb = match report.outcome {
            "failed" => "failed",
            "cancelled" => "was stopped",
            _ => "finished",
        };
        let line = report.label.as_deref().and_then(|label| label.trim().lines().next()).map(str::trim).filter(|line| !line.is_empty());
        let label = line.map(|line| if line.chars().count() > LABEL_CHARS { format!(" \"{}…\"", line.chars().take(LABEL_CHARS - 1).collect::<String>()) } else { format!(" \"{line}\"") });
        let exit = report.exit_code.map(|code| format!(" (exit {code})")).unwrap_or_default();
        format!("{noun}{} {verb}{exit}", label.unwrap_or_default())
    };
    let same_kind = reports.iter().all(|report| report.kind == first.kind);
    let source = match (first.kind, same_kind) {
        (_, false) => json!({ "kind": "background_task" }),
        ("subagent", _) => match first.child_thread.as_ref().filter(|_| reports.len() == 1) {
            Some(child) => json!({ "kind": "subagent", "childThreadId": child }),
            None => json!({ "kind": "subagent" }),
        },
        (kind, _) => json!({ "kind": kind }),
    };
    let any = |outcome: &str| reports.iter().any(|report| report.outcome == outcome);
    let outcome = if any("failed") {
        "failed"
    } else if any("cancelled") {
        "cancelled"
    } else if any("unknown") {
        "unknown"
    } else {
        "completed"
    };
    let summary = if reports.len() > 3 { format!("{} background tasks finished", reports.len()) } else { reports.iter().map(said).collect::<Vec<_>>().join(", ") };
    json!({ "source": source, "outcome": outcome, "summary": summary })
}

/// Shows the message in `events` as `notification`, not as something the user said.
pub fn as_notice(events: &mut [Value], notification: &Value) {
    for event in events {
        let payload = &mut event["payload"];
        if payload["type"] == "user_message" {
            if let Some(item) = payload.as_object_mut() {
                ["messageId", "inputIntent", "text", "attachments", "createdBy", "creationSource"].iter().for_each(|key| drop(item.remove(*key)));
            }
            payload["type"] = json!("notification");
            for (key, value) in notification.as_object().into_iter().flatten() {
                payload[key] = value.clone();
            }
        } else if payload["role"] == "user" {
            payload["notification"] = notification.clone();
        }
    }
}

/// Starts a run the agent began by itself, shown under `notification` in place of a message of
/// the user. None when the thread does something else meanwhile: another run, another agent.
pub async fn wake(state: &State, thread_id: &str, instance: &str, text: &str, notification: Value) -> Option<Next> {
    let run_id = new_id();
    let at = now();
    let mut started = false;
    let written = state
        .threads
        .write(state, thread_id, None, |projection| {
            let Some(projection) = projection.filter(|p| p["thread"]["deletedAt"].is_null()) else { return Ok(Vec::new()) };
            let selection = &projection["thread"]["modelSelection"];
            if selection["instanceId"] != instance || array(projection, "runs").iter().any(is_active_run) {
                return Ok(Vec::new());
            }
            started = true;
            let message_id = new_id();
            let message = Message {
                message_id: &message_id,
                text,
                attachments: &json!([]),
                context: None,
                created_by: "agent",
                creation_source: "provider",
                model_selection: selection,
            };
            let mut events = message_events(projection, &message, &run_id, &at);
            as_notice(&mut events, &notification);
            Ok(events)
        })
        .await;
    if let Err(error) = written {
        eprintln!("[agent] {thread_id}: {error}");
        return None;
    }
    if !started {
        return None;
    }
    let mailbox = state.threads.open_mailbox(&run_id);
    let _ = state.threads.snapshot_start(thread_id, &run_id).await;
    Some(Next { instance: instance.to_owned(), run_id, prompt: Prompt::of(&json!({ "text": text })), mailbox })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_notice_says_what_ended_and_how() {
        let report = |kind, label: &str, outcome| Report { kind, label: Some(label.into()), outcome, child_thread: Some("c".into()), exit_code: None };
        let one = notification(&[report("subagent", "Find it", "completed")]);
        assert_eq!(one, json!({ "source": { "kind": "subagent", "childThreadId": "c" }, "outcome": "completed", "summary": "Subagent \"Find it\" finished" }));
        let two = notification(&[report("subagent", "a", "completed"), Report { exit_code: Some(2), ..report("command", "make\nx", "failed") }]);
        assert_eq!(two, json!({ "source": { "kind": "background_task" }, "outcome": "failed", "summary": "Subagent \"a\" finished, Command \"make\" failed (exit 2)" }));
    }
}
