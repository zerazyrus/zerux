//! Threads that were at work when Zerux stopped go on when it starts again, as
//! `continueThreadsAfterServerUpdate` asks.

use std::sync::Arc;

use chrono::Utc;
use serde_json::{Value, json};

use crate::storage::ms;
use crate::text::setting;
use crate::threads::{array, is_active_run, latest_run, now};
use crate::{State, orchestration, queue};

const PROMPT: &str = "Continue where you left off. Your last turn was cut short, so a command or other action it started may have finished or may still be running. Before you repeat one that changes state, confirm it did not take effect and is not still running; if you cannot tell, say so instead of repeating it.";
/// A turn that crashes the app each time is taken up this often at most, within the window.
const MAX_IN_A_ROW: usize = 3;
const WINDOW_MS: i64 = 5 * 60 * 1000;

/// The message that takes up what `projection` was at when the app stopped, if anything.
fn plan(projection: &Value, at: i64) -> Option<Value> {
    let thread = &projection["thread"];
    let asleep = ms(&thread["snoozedUntil"]).is_some_and(|until| until > at);
    let owned = thread["lineage"]["relationshipToParent"] == "subagent" && thread["creationSource"] == "provider";
    let asks = array(projection, "runtimeRequests").iter().any(|request| request["status"] == "pending");
    if owned || asks || asleep || !thread["archivedAt"].is_null() || thread["settledOverride"] == "settled" {
        return None;
    }
    let active = array(projection, "runs").iter().rev().find(|run| is_active_run(run));
    let run = active.or_else(|| latest_run(projection))?;
    let owner = array(projection, "providerThreads").iter().find(|thread| !run["providerThreadId"].is_null() && thread["id"] == run["providerThreadId"])?;
    if owner["nativeThreadRef"]["nativeId"].is_null() || run["providerInstanceId"] != thread["providerInstanceId"] {
        return None;
    }
    let work: Vec<&str> = array(owner, "pendingBackgroundTasks")
        .iter()
        .filter(|task| task["awaited"] == true || matches!(task["kind"].as_str(), Some("subagent" | "background_task")))
        .map(|task| task["label"].as_str().or(task["description"].as_str()).unwrap_or("Background task"))
        .collect();
    match run["status"].as_str() {
        Some("running") => {}
        Some("starting") if run["restartContinuationOfRunId"].is_string() => {}
        Some("completed") if !work.is_empty() => {}
        _ => return None,
    }
    let runs = array(projection, "runs");
    let since = ms(&run["requestedAt"]).unwrap_or(at) - WINDOW_MS;
    let earlier = |run: &&Value| runs.iter().find(|other| !run["restartContinuationOfRunId"].is_null() && other["id"] == run["restartContinuationOfRunId"]);
    let in_a_row = std::iter::successors(Some(run), earlier).take_while(|run| run["restartContinuationOfRunId"].is_string() && ms(&run["requestedAt"]) >= Some(since)).take(MAX_IN_A_ROW).count();
    if in_a_row >= MAX_IN_A_ROW {
        return None;
    }
    let note = (!work.is_empty()).then(|| format!("Zerux restarted, which stopped background work you had started:\n- {}\nIts results are lost. Start it again if you still need it.", work.join("\n- ")));
    let text = [note.as_deref(), active.map(|_| PROMPT)].into_iter().flatten().collect::<Vec<_>>().join("\n\n");
    let id = format!("restart-continuation:{}", run["id"].as_str()?);
    Some(json!({
        "type": "message.dispatch", "commandId": id, "messageId": id, "threadId": thread["id"], "text": text, "attachments": [],
        "notification": {
            "source": { "kind": "system" }, "outcome": "updated", "detail": text,
            "summary": if active.is_some() { "Zerux restarted and resumed this turn" } else { "Zerux restarted and stopped background work" },
        },
        "modelSelection": run["modelSelection"], "dispatchMode": { "type": "start_immediately" }, "createdBy": "agent", "creationSource": "server",
        "restartContinuationOfRunId": run["id"],
    }))
}

/// Read before the work the last start left open is ended.
pub fn find(state: &State) -> rusqlite::Result<Vec<Value>> {
    let store = &state.projects.store;
    let settings = state.settings.full();
    let mut ids: Vec<String> = store.threads_with_active_run()?.iter().filter_map(|projection| projection["thread"]["id"].as_str().map(str::to_owned)).collect();
    ids.extend(store.threads_with_background_work()?.into_iter().filter(|id| !ids.contains(id)).collect::<Vec<_>>());
    let mut found = Vec::new();
    for id in ids {
        let Some((projection, _)) = store.thread(&id)? else { continue };
        if setting(&settings, projection["thread"]["projectId"].as_str(), "continueThreadsAfterServerUpdate") != false {
            found.extend(plan(&projection, Utc::now().timestamp_millis()));
        }
    }
    Ok(found)
}

pub async fn go_on(state: Arc<State>, work: Vec<Value>) {
    for command in work {
        let id = command["threadId"].as_str().unwrap_or_default().to_owned();
        if let Err(error) = orchestration::dispatch_command(Arc::clone(&state), command).await {
            eprintln!("[restart] {id}: {}", error["message"]);
            // What was queued would now follow a turn that was cut short.
            let _ = state.threads.write(&state, &id, None, |projection| Ok(projection.map(|p| queue::hold(p, &now())).unwrap_or_default())).await;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn thread(status: &str) -> Value {
        json!({
            "thread": { "id": "t", "providerInstanceId": "codex" }, "runtimeRequests": [],
            "runs": [{ "id": "r", "ordinal": 1, "status": status, "providerThreadId": "p", "providerInstanceId": "codex", "requestedAt": "2026-01-01T00:00:00.000Z" }],
            "providerThreads": [{ "id": "p", "nativeThreadRef": { "nativeId": "n" }, "pendingBackgroundTasks": [] }],
        })
    }

    #[test]
    fn only_work_cut_short_goes_on() {
        assert_eq!(plan(&thread("running"), 0).unwrap()["text"], PROMPT);
        assert_eq!(plan(&thread("completed"), 0), None);
        let mut waits = thread("completed");
        waits["providerThreads"][0]["pendingBackgroundTasks"] = json!([{ "kind": "subagent", "label": "Look" }]);
        assert!(plan(&waits, 0).unwrap()["text"].as_str().unwrap().contains("- Look\n"));
        for held in [json!({ "archivedAt": "x" }), json!({ "settledOverride": "settled" }), json!({ "snoozedUntil": "2026-01-01T00:00:00.000Z" })] {
            let mut thread = thread("running");
            thread["thread"].as_object_mut().unwrap().extend(held.as_object().unwrap().clone());
            assert_eq!(plan(&thread, 0), None, "{held}");
        }
        let mut asks = thread("running");
        asks["runtimeRequests"] = json!([{ "status": "pending" }]);
        assert_eq!(plan(&asks, 0), None);
    }

    #[test]
    fn a_turn_that_keeps_crashing_the_app_is_left() {
        let mut thread = thread("running");
        let first = thread["runs"][0].clone();
        thread["runs"][0]["status"] = json!("interrupted");
        for n in 1..=3 {
            let mut run = first.clone();
            (run["id"], run["ordinal"]) = (json!(format!("r{n}")), json!(n + 1));
            run["restartContinuationOfRunId"] = json!(if n == 1 { "r".to_owned() } else { format!("r{}", n - 1) });
            run["status"] = json!(if n == 3 { "running" } else { "interrupted" });
            thread["runs"].as_array_mut().unwrap().push(run);
        }
        assert_eq!(plan(&thread, 0), None);
        thread["runs"][1]["requestedAt"] = json!("2025-12-31T00:00:00.000Z");
        assert!(plan(&thread, 0).is_some(), "the first of them was yesterday");
    }
}
