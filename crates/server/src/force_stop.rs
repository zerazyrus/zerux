//! `orchestration.forceStopThread`: for an agent that ignores Stop. Its run is ended and its
//! process killed with everything it started. Codex answers all threads from one process, so
//! that one stays while other threads have a turn in it.

use std::sync::Arc;

use serde_json::{Value, json};

use crate::threads::{array, is_active_run, now, settle_events};
use crate::process::{self, Signal};
use crate::{State, orchestration, queue};

pub async fn run(state: &Arc<State>, payload: &Value) -> Result<Value, Value> {
    let thread_id = payload["threadId"].as_str().unwrap_or_default();
    let refused = |fields: Value| {
        let mut error = json!({ "_tag": "OrchestrationV2ForceStopThreadError", "threadId": thread_id });
        for (key, value) in fields.as_object().into_iter().flatten() {
            error[key] = value.clone();
        }
        error
    };
    let mut superseded = false;
    let written = state
        .threads
        .write(state, thread_id, None, |current| {
            let projection = current.filter(|projection| projection["thread"]["deletedAt"].is_null()).ok_or("Thread was not found.")?;
            // Queued messages never ran: they are neither stopped nor newer.
            let runs = || array(projection, "runs").iter().filter(|run| run["status"] != "queued");
            let target = runs().rfind(|run| is_active_run(run)).or_else(|| runs().max_by_key(|run| run["ordinal"].as_u64()));
            if payload["runId"].is_string() && target.is_none_or(|run| run["id"] != payload["runId"]) {
                superseded = true;
                return Err("A new turn started, so nothing was force stopped.".to_owned());
            }
            if !target.is_some_and(is_active_run) {
                return Ok(Vec::new());
            }
            let at = now();
            Ok(settle_events(projection, "interrupted", &at).into_iter().chain(queue::hold(projection, &at)).collect())
        })
        .await;
    if let Err(message) = written {
        return Err(refused(if superseded { json!({ "reason": "superseded" }) } else { json!({ "cause": message }) }));
    }
    let shared_with = state.codex.other_turns(thread_id);
    let mut processes: Vec<u32> = state.claude.process(thread_id).into_iter().collect();
    processes.extend(state.acp.process(thread_id));
    processes.extend(state.codex.process_only_for(thread_id));
    orchestration::stop_agents(state, thread_id);
    let outcome = if let Some(shared_with) = shared_with.filter(|_| processes.is_empty()) {
        json!({ "outcome": "shared", "sharedWithThreadIds": shared_with })
    } else if processes.is_empty() {
        json!({ "outcome": "released", "sharedWithThreadIds": [] })
    } else {
        let killed = tokio::task::spawn_blocking(move || kill(&processes)).await;
        if let Err(error) = killed.map_err(|error| error.to_string()).and_then(|killed| killed) {
            return Err(refused(json!({ "cause": error })));
        }
        json!({ "outcome": "killed", "sharedWithThreadIds": [] })
    };
    Ok(outcome)
}

/// Kills the processes and all they started, however deep.
fn kill(roots: &[u32]) -> Result<(), String> {
    for pid in process::family(roots).map_err(|error| format!("Could not list processes: {error}"))? {
        // One that ended by itself meanwhile is as good as killed.
        process::signal(pid, Signal::Kill).or_else(|error| if process::is_gone(&error) { Ok(()) } else { Err(format!("Could not kill the agent: {error}")) })?;
    }
    Ok(())
}
