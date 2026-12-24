//! Settles threads the user is done with: the pull request of the
//! thread's branch was merged or closed, or the thread was not used for the days the settings say.

use std::sync::Arc;
use std::time::Duration;

use chrono::Utc;
use serde_json::{Value, json};
use tokio::sync::broadcast::error::RecvError;

use crate::storage::{DAY_MS, is_idle, last_activity, ms};
use crate::text::setting;
use crate::threads::{array, new_id, now};
use crate::vcs::host::{Host, Pull};
use crate::{State, orchestration};

const EVERY: Duration = Duration::from_secs(15 * 60);

fn may_settle(thread: &Value, at: i64) -> bool {
    let snoozed = ms(&thread["snoozedUntil"]).is_some_and(|until| until > at);
    is_idle(thread)
        && thread["archivedAt"].is_null()
        && thread["pinnedAt"].is_null()
        && thread["autoSettleDisabledAt"].is_null()
        && thread["settledOverride"] != "settled"
        && (thread["settledOverride"] != "active" || snoozed)
}

/// When the thread was last of use, if it was not used for `days` since.
fn unused_since(thread: &Value, days: Option<f64>, at: i64) -> Option<i64> {
    let woke = ms(&thread["snoozedUntil"]);
    if woke.is_some_and(|until| until > at) {
        return None;
    }
    let last = last_activity(thread).max(woke.unwrap_or(0)).max(ms(&thread["lastSnoozeWakeAt"]).unwrap_or(0));
    (last < at - (days? * DAY_MS as f64) as i64).then_some(last)
}

/// Whether the pull request ended the thread's work: it ended after the user's last message.
fn is_done(thread: &Value, pull: &Pull, on_merge: bool) -> bool {
    let ended = pull.ended_at.as_deref().and_then(|time| ms(&json!(time)));
    let asked = ms(&thread["latestUserMessageAt"]).max(ms(&thread["createdAt"])).max(ms(&thread["snoozedAt"]).filter(|_| thread["settledOverride"] == "active"));
    (pull.state == "closed" || pull.state == "merged" && on_merge) && ended >= asked && ended.is_some()
}

async fn sweep(state: &Arc<State>) {
    let Ok((projects, threads, _, _)) = state.projects.store.shell() else { return };
    let settings = state.settings.full();
    for thread in threads {
        let (at, snapshot) = (Utc::now().timestamp_millis(), now());
        if !may_settle(&thread, at) {
            continue;
        }
        let project_id = thread["projectId"].as_str();
        let read = |key: &str| setting(&settings, project_id, key);
        let (on_merge, keep_pulls) = (read("sidebarAutoSettleOnMerge") != false, read("sidebarAutoSettleKeepPullRequests") == true);
        // Without the setting stored, the UI's default holds.
        let days = match read("sidebarAutoSettleAfterDays") {
            Value::Null if settings.contains_key("sidebarAutoSettleAfterDays") => None,
            days => Some(days.as_f64().unwrap_or(7.0)),
        };
        let pull = match (thread["branch"].as_str(), projects.iter().find(|project| Some(project.project_id.as_str()) == project_id)) {
            // A thread in the project's own folder shares its branch with others.
            (Some(branch), Some(project)) if !thread["worktreePath"].is_null() => match Host::of(state, project.workspace_root.as_ref(), None).await {
                Ok(host) => host.pulls(branch).await.ok().and_then(|pulls| pulls.into_iter().next()),
                Err(_) => None,
            },
            _ => None,
        };
        let done = pull.as_ref().is_some_and(|pull| is_done(&thread, pull, on_merge));
        let has_pull = pull.is_some() || !array(&thread, "pullRequests").is_empty() || !thread["linkedPullRequest"].is_null();
        let since = if done { Some(last_activity(&thread)) } else { unused_since(&thread, days.filter(|_| !(keep_pulls && has_pull)), at) };
        let Some(since) = since.and_then(chrono::DateTime::from_timestamp_millis) else { continue };
        let command = json!({
            "type": "thread.auto-settle", "commandId": format!("auto-settle:{}", new_id()), "threadId": thread["id"],
            "snapshotAt": snapshot, "settledAt": crate::auth::iso(since),
        });
        // Refused when the thread was used meanwhile, which is right.
        let _ = orchestration::dispatch_command(Arc::clone(state), command).await;
    }
}

pub async fn serve(state: Arc<State>) {
    let mut changes = state.settings.changes.subscribe();
    let wanted = |state: &State| {
        let settings = state.settings.full();
        let of = |values: &Value| ["sidebarAutoSettleOnMerge", "sidebarAutoSettleAfterDays", "sidebarAutoSettleKeepPullRequests"].map(|key| values[key].clone());
        let own: Vec<_> = settings.get("projectSettingsOverrides").and_then(Value::as_object).into_iter().flatten().map(|(id, own)| (id.clone(), of(own))).collect();
        (of(&Value::Object(settings.clone())), own)
    };
    let mut known = wanted(&state);
    loop {
        sweep(&state).await;
        let next = tokio::time::Instant::now() + EVERY;
        loop {
            tokio::select! {
                () = tokio::time::sleep_until(next) => break,
                change = changes.recv() => {
                    if matches!(change, Err(RecvError::Closed)) {
                        return;
                    }
                    let rules = wanted(&state);
                    if rules != known {
                        known = rules;
                        break;
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn thread(more: Value) -> Value {
        let mut thread = json!({ "status": "completed", "createdAt": "2026-01-01T00:00:00.000Z", "latestUserMessageAt": "2026-01-02T00:00:00.000Z" });
        thread.as_object_mut().unwrap().extend(more.as_object().unwrap().clone());
        thread
    }

    #[test]
    fn a_thread_in_use_is_left_alone() {
        let at = ms(&json!("2026-01-10T00:00:00.000Z")).unwrap();
        assert!(may_settle(&thread(json!({})), at));
        for held in [json!({ "pinnedAt": "x" }), json!({ "settledOverride": "active" }), json!({ "activeRunId": "r" }), json!({ "autoSettleDisabledAt": "x" })] {
            assert!(!may_settle(&thread(held.clone()), at), "{held}");
        }
        assert!(unused_since(&thread(json!({})), Some(7.0), at).is_some());
        assert!(unused_since(&thread(json!({})), Some(9.0), at).is_none());
        assert!(unused_since(&thread(json!({})), None, at).is_none());
        assert!(unused_since(&thread(json!({ "snoozedUntil": "2026-01-09T00:00:00.000Z" })), Some(7.0), at).is_none(), "it woke yesterday");
    }

    #[test]
    fn a_pull_request_from_before_the_last_message_settles_nothing() {
        let pull = |state, at: &str| Pull { number: 1, title: String::new(), url: String::new(), base: String::new(), head: String::new(), state, draft: false, cross_repository: false, ended_at: Some(at.to_owned()) };
        let thread = thread(json!({}));
        assert!(is_done(&thread, &pull("merged", "2026-01-03T00:00:00Z"), true));
        assert!(!is_done(&thread, &pull("merged", "2026-01-03T00:00:00Z"), false));
        assert!(!is_done(&thread, &pull("merged", "2026-01-01T12:00:00Z"), true));
        assert!(!is_done(&thread, &pull("open", "2026-01-03T00:00:00Z"), true));
    }
}
