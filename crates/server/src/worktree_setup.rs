//! What the UI shows while a thread's workspace is made: the
//! stages of the setup, how each went, and Cancel. Known only while it runs and a little after.
//! It also says which threads still wait for their workspace, so nothing starts in them.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use serde_json::{Value, json};
use tokio::sync::{Notify, watch};
use zerux_protocol::Exit;

use crate::State;
use crate::clones::clamp;
use crate::rpc::Reply;
use crate::threads::{new_id, now};

/// A finished setup stays shown this long.
const RETENTION: Duration = Duration::from_secs(30);
const DETAIL_MAX: usize = 200;
const LINE_MAX: usize = 400;
const ERROR_MAX: usize = 1000;
const TAIL_LINES: usize = 4;
pub const STAGES: [&str; 5] = ["fetch", "checkout", "submodules", "setup-script", "agent"];

#[derive(Default)]
struct Lists {
    snapshots: HashMap<String, Value>,
    /// The threads whose workspace is being made, and how to stop it. None once it is too late.
    working: HashMap<String, Option<Arc<Notify>>>,
    /// Why a thread without a run did not get its workspace; its messages are refused.
    failures: HashMap<String, String>,
    sequence: u64,
}

pub struct Setups {
    lists: Mutex<Lists>,
    /// Told of every change; each viewer then looks at its own thread.
    changed: watch::Sender<()>,
}

impl Default for Setups {
    fn default() -> Setups {
        Setups { lists: Mutex::default(), changed: watch::Sender::new(()) }
    }
}

fn stage(id: &str) -> Value {
    json!({ "id": id, "status": "pending", "startedAt": null, "endedAt": null, "percent": null, "detail": null, "tail": [] })
}

impl Setups {
    fn lists(&self) -> MutexGuard<'_, Lists> {
        self.lists.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    /// Claims the making of the thread's workspace; None when it is being made already.
    pub fn hold(&self, thread_id: &str) -> Option<Arc<Notify>> {
        let mut lists = self.lists();
        if lists.working.contains_key(thread_id) {
            return None;
        }
        lists.failures.remove(thread_id);
        let cancel = Arc::new(Notify::new());
        lists.working.insert(thread_id.to_owned(), Some(Arc::clone(&cancel)));
        Some(cancel)
    }

    /// The workspace is there, or given up with `failure`.
    pub fn release(&self, thread_id: &str, failure: Option<String>) {
        let mut lists = self.lists();
        lists.working.remove(thread_id);
        if let Some(failure) = failure {
            lists.failures.insert(thread_id.to_owned(), failure);
        }
        drop(lists);
        self.changed.send_replace(());
    }

    pub fn is_held(&self, thread_id: &str) -> bool {
        self.lists().working.contains_key(thread_id)
    }

    pub fn failure(&self, thread_id: &str) -> Option<String> {
        self.lists().failures.get(thread_id).cloned()
    }

    pub async fn released(&self, thread_id: &str) {
        let mut changes = self.changed.subscribe();
        while self.is_held(thread_id) {
            if changes.changed().await.is_err() {
                return;
            }
        }
    }

    /// From here on the setup is not stopped. False when it was asked to stop already.
    pub fn commit(&self, thread_id: &str) -> bool {
        self.lists().working.get_mut(thread_id).is_some_and(|cancel| cancel.take().is_some())
    }

    /// Stops the making of the thread's workspace. False when there is nothing left to stop.
    pub fn interrupt(&self, thread_id: &str) -> bool {
        let cancel = self.lists().working.get_mut(thread_id).and_then(Option::take);
        if let Some(cancel) = &cancel {
            cancel.notify_one();
        }
        cancel.is_some()
    }

    pub fn begin(&self, thread_id: &str, branch: Option<&str>, base: Option<&str>, stages: &[&str], checked_since: Option<&str>) {
        let at = now();
        let mut stages: Vec<Value> = stages.iter().map(|id| stage(id)).collect();
        if let Some(since) = checked_since {
            let mut check = stage("check-project");
            (check["status"], check["startedAt"], check["endedAt"]) = (json!("done"), json!(since), json!(at));
            stages.insert(0, check);
        }
        let mut lists = self.lists();
        lists.sequence += 1;
        let snapshot = json!({
            "threadId": thread_id, "phase": "running", "startedAt": checked_since.unwrap_or(&at), "endedAt": null, "branch": branch, "baseRef": base,
            "worktreePath": null, "setupScript": null, "stages": stages, "error": null, "sequence": lists.sequence, "attemptId": new_id(),
        });
        lists.snapshots.insert(thread_id.to_owned(), snapshot);
        drop(lists);
        self.changed.send_replace(());
    }

    pub fn update(&self, thread_id: &str, change: impl FnOnce(&mut Value)) {
        let mut lists = self.lists();
        lists.sequence += 1;
        let sequence = lists.sequence;
        let Some(snapshot) = lists.snapshots.get_mut(thread_id) else { return };
        change(snapshot);
        snapshot["sequence"] = json!(sequence);
        drop(lists);
        self.changed.send_replace(());
    }

    fn change_stage(&self, thread_id: &str, id: &str, change: impl FnOnce(&mut Value)) {
        self.update(thread_id, |snapshot| {
            if let Some(stage) = snapshot["stages"].as_array_mut().into_iter().flatten().find(|stage| stage["id"] == id) {
                change(stage);
            }
        });
    }

    pub fn stage(&self, thread_id: &str, id: &str, status: &str, detail: Option<&str>) {
        let at = now();
        self.change_stage(thread_id, id, |stage| {
            if stage["startedAt"].is_null() {
                stage["startedAt"] = json!(at);
            }
            if status == "running" {
                stage["endedAt"] = Value::Null;
            } else if stage["endedAt"].is_null() {
                stage["endedAt"] = json!(at);
            }
            stage["status"] = json!(status);
            if let Some(detail) = detail {
                stage["detail"] = json!(clamp(detail, DETAIL_MAX));
            }
        });
    }

    /// A stage still pending as the one after it starts had nothing to do.
    pub fn skip_pending(&self, thread_id: &str, id: &str, detail: &str) {
        self.change_stage(thread_id, id, |stage| {
            if stage["status"] == "pending" {
                (stage["status"], stage["detail"]) = (json!("skipped"), json!(detail));
            }
        });
    }

    pub fn percent(&self, thread_id: &str, id: &str, percent: u8) {
        self.change_stage(thread_id, id, |stage| stage["percent"] = json!(percent));
    }

    pub fn detail(&self, thread_id: &str, id: &str, detail: &str) {
        self.change_stage(thread_id, id, |stage| stage["detail"] = json!(clamp(detail, DETAIL_MAX)));
    }

    /// Adds a line of output; the last few are kept.
    pub fn line(&self, thread_id: &str, id: &str, line: &str) {
        self.change_stage(thread_id, id, |stage| {
            if let Some(tail) = stage["tail"].as_array_mut() {
                tail.push(json!(clamp(line, LINE_MAX)));
                if tail.len() > TAIL_LINES {
                    tail.remove(0);
                }
            }
        });
    }

    fn attempt(&self, thread_id: &str) -> Option<Value> {
        self.lists().snapshots.get(thread_id).map(|snapshot| snapshot["attemptId"].clone())
    }
}

/// Ends the setup as `done`, `failed` or `cancelled`, and forgets it after a while.
pub fn finish(state: &Arc<State>, thread_id: &str, phase: &str, error: Option<&str>) {
    let Some(attempt) = state.setups.attempt(thread_id) else { return };
    let at = now();
    state.setups.update(thread_id, |snapshot| {
        (snapshot["phase"], snapshot["endedAt"]) = (json!(phase), json!(at));
        snapshot["error"] = json!(error.map(|error| clamp(error, ERROR_MAX)));
        for stage in snapshot["stages"].as_array_mut().into_iter().flatten().filter(|stage| stage["status"] == "running") {
            let status = match phase {
                "done" => "done",
                "cancelled" => "skipped",
                _ => "failed",
            };
            (stage["status"], stage["endedAt"]) = (json!(status), json!(at));
        }
    });
    let (state, thread_id) = (Arc::clone(state), thread_id.to_owned());
    tokio::spawn(async move {
        tokio::time::sleep(RETENTION).await;
        // A retry has a setup of its own by now.
        if state.setups.attempt(&thread_id) == Some(attempt) {
            state.setups.lists().snapshots.remove(&thread_id);
            state.setups.changed.send_replace(());
        }
    });
}

/// `subscribeWorktreeSetup`: the thread's setup, null while it has none.
pub async fn subscribe(state: &State, payload: &Value, reply: &Reply) -> Exit {
    let thread_id = payload["threadId"].as_str().unwrap_or_default();
    let mut changes = state.setups.changed.subscribe();
    let mut shown = None;
    loop {
        let mut snapshot = state.setups.lists().snapshots.get(thread_id).cloned().unwrap_or_default();
        if payload["includeProjectCheck"] != true
            && let Some(stages) = snapshot["stages"].as_array_mut()
        {
            stages.retain(|stage| stage["id"] != "check-project");
        }
        if shown.as_ref() != Some(&snapshot) {
            reply.chunk(vec![snapshot.clone()]).await;
            shown = Some(snapshot);
        }
        if changes.changed().await.is_err() {
            return std::future::pending().await;
        }
    }
}

/// `worktreeSetup.cancel`.
pub fn cancel(state: &State, payload: &Value) -> Exit {
    let thread_id = payload["threadId"].as_str().unwrap_or_default();
    let running = state.setups.lists().snapshots.get(thread_id).is_some_and(|snapshot| snapshot["phase"] == "running");
    Exit::Success { value: json!({ "cancelled": running && state.setups.interrupt(thread_id) }) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_setup_is_stopped_until_it_is_committed() {
        let setups = Setups::default();
        assert!(setups.hold("t").is_some() && setups.hold("t").is_none());
        assert!(setups.commit("t") && !setups.interrupt("t"));
        setups.release("t", Some("no".into()));
        assert_eq!((setups.is_held("t"), setups.failure("t").as_deref()), (false, Some("no")));
        // Asked to stop first, it may not go on; a new attempt forgets the failure.
        assert!(setups.hold("t").is_some() && setups.failure("t").is_none());
        assert!(setups.interrupt("t") && !setups.commit("t"));
    }
}
