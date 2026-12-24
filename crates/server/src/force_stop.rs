//! `orchestration.forceStopThread`: for an agent that ignores Stop. Its run is ended and its
//! process killed with everything it started. Codex answers all threads from one process, so
//! that one stays while other threads have a turn in it.

use std::collections::HashMap;
use std::process::{Command, Stdio};
use std::sync::Arc;

use serde_json::{Value, json};

use crate::threads::{array, is_active_run, now, settle_events};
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
    let listed = Command::new("/bin/ps").args(["-axo", "pid=,ppid="]).stdin(Stdio::null()).output().map_err(|error| format!("Could not list processes: {error}"))?;
    let targets = tree(&String::from_utf8_lossy(&listed.stdout), roots);
    if targets.is_empty() {
        return Ok(());
    }
    // One that ended by itself meanwhile makes `kill` complain; the others are killed all the same.
    let killed = Command::new("/bin/kill").arg("-9").args(targets.iter().map(u32::to_string)).stdin(Stdio::null()).stderr(Stdio::null()).status();
    killed.map(|_| ()).map_err(|error| format!("Could not kill the agent: {error}"))
}

/// Those of `roots` in `ps`'s list of `pid ppid` lines, with all their descendants.
fn tree(listing: &str, roots: &[u32]) -> Vec<u32> {
    let mut children: HashMap<u32, Vec<u32>> = HashMap::new();
    let mut found = Vec::new();
    for line in listing.lines() {
        let mut ids = line.split_whitespace().map(str::parse::<u32>);
        let (Some(Ok(pid)), Some(Ok(parent))) = (ids.next(), ids.next()) else { continue };
        if roots.contains(&pid) {
            found.push(pid);
        } else {
            children.entry(parent).or_default().push(pid);
        }
    }
    let mut next = 0;
    while let Some(pid) = found.get(next).copied() {
        found.extend(children.remove(&pid).unwrap_or_default());
        next += 1;
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_process_goes_with_all_it_started() {
        let listing = "    1     0\n   10     1\n   11    10\n   12    11\n   20     1\n   21    20\n";
        assert_eq!(tree(listing, &[10]), [10, 11, 12]);
        assert_eq!(tree(listing, &[99]), Vec::<u32>::new());
    }
}
