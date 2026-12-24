//! Commands that change one thread's own record: modes, model, settling, snoozing, pinning,
//! grouping, tags and read state. The rules are those of

use chrono::{DateTime, Duration, Utc};
use serde_json::{Map, Value, json};

use crate::auth::iso;
use crate::threads::{array, event, is_active_run, now, selection_event, shell_row};

/// Changes of the thread that are not activity: its `updatedAt` stays.
const QUIET: [&str; 5] = ["thread.visited", "thread.marked-unread", "thread.tags-updated", "thread.tool-overrides-updated", "thread.active-reordered"];

pub fn is_quiet(kind: &str) -> bool {
    QUIET.contains(&kind)
}

/// The thread's record changed by `change`, as one event of `kind`.
pub fn thread_event(projection: &Value, kind: &str, change: impl FnOnce(&mut Value, &str)) -> Value {
    let at = now();
    let mut thread = projection["thread"].clone();
    change(&mut thread, &at);
    if !is_quiet(kind) {
        thread["updatedAt"] = json!(at);
    }
    let thread_id = thread["id"].as_str().unwrap_or_default().to_owned();
    event(kind, &thread_id, None, thread, &at)
}

fn time(value: &Value) -> Option<DateTime<Utc>> {
    DateTime::parse_from_rfc3339(value.as_str()?).ok().map(|time| time.to_utc())
}

/// The user wrote on the thread: it is neither settled nor snoozed any more.
pub fn reopen(projection: &Value) -> Option<Value> {
    let thread = &projection["thread"];
    let settled = thread["settledOverride"] == "settled";
    (settled || !thread["snoozedUntil"].is_null()).then(|| {
        thread_event(projection, if settled { "thread.unsettled" } else { "thread.unsnoozed" }, |thread, at| {
            if settled {
                thread["settledOverride"] = Value::Null;
                thread["settledAt"] = Value::Null;
                thread["unsettledAt"] = json!(at);
            }
            thread["snoozedUntil"] = Value::Null;
            thread["snoozedAt"] = Value::Null;
        })
    })
}

/// Awake again, if it was snoozed.
fn wake(thread: &mut Value, at: &str) {
    if !thread["snoozedUntil"].is_null() {
        thread["lastSnoozeWakeAt"] = json!(at);
    }
    thread["snoozedUntil"] = Value::Null;
    thread["snoozedAt"] = Value::Null;
}

/// The events of command `kind`, or None when it is not one of these. A command that changes
/// nothing records nothing.
pub fn plan(kind: &str, command: &Map<String, Value>, projection: &Value) -> Option<Result<Vec<Value>, String>> {
    let thread = &projection["thread"];
    let field = |key: &str| command.get(key).cloned().unwrap_or(Value::Null);
    let set = |event: &str, key: &'static str, value: Value| Ok(if thread[key] == value { Vec::new() } else { vec![thread_event(projection, event, |thread, _| thread[key] = value)] });
    let archived = !thread["archivedAt"].is_null();
    let needs_active = ["thread.settle", "thread.unsettle", "thread.snooze", "thread.unsnooze", "thread.auto-settle", "thread.auto-settle.set", "thread.pin", "thread.unpin", "thread.pin.reorder", "thread.active.reorder"];
    if archived && needs_active.contains(&kind) {
        return Some(Err(format!("Thread {} is archived.", thread["id"].as_str().unwrap_or_default())));
    }
    Some(match kind {
        "thread.runtime-mode.set" => set("thread.runtime-mode-updated", "runtimeMode", field("runtimeMode")),
        "thread.interaction-mode.set" => set("thread.interaction-mode-updated", "interactionMode", field("interactionMode")),
        "thread.model-selection.set" => Ok(selection_event(projection, &command["modelSelection"], &now()).into_iter().collect()),
        "thread.settle" | "thread.auto-settle" => settle(kind, command, projection),
        "thread.unsettle" => Ok(if thread["settledOverride"] == "active" {
            Vec::new()
        } else {
            let restored = command.get("restoreUnsettledAt").cloned();
            vec![thread_event(projection, "thread.unsettled", |thread, at| {
                thread["settledOverride"] = json!("active");
                thread["settledAt"] = Value::Null;
                thread["unsettledAt"] = restored.unwrap_or(json!(at));
            })]
        }),
        "thread.snooze" => {
            let until = field("snoozedUntil");
            if time(&until).is_none_or(|until| until <= Utc::now()) {
                return Some(Err("A thread can only be snoozed until a later time.".to_owned()));
            }
            if array(projection, "runtimeRequests").iter().any(|request| request["status"] == "pending" && request["kind"] != "user_input") {
                return Some(Err("The thread has a pending approval. Answer it before you snooze the thread.".to_owned()));
            }
            // One held behind a usage limit cannot start before the reset.
            if crate::queue::queued(projection).iter().any(|run| is_users(projection, run)) && !crate::limit_recovery::is_limited(projection) {
                return Some(Err("The thread has a queued message. Send or cancel it before you snooze the thread.".to_owned()));
            }
            Ok(vec![thread_event(projection, "thread.snoozed", |thread, at| {
                thread["snoozedUntil"] = until;
                if thread["limitRecovery"].is_object() {
                    thread["limitRecovery"]["snooze"] = json!(false);
                }
                thread["snoozedAt"] = json!(at);
            })])
        }
        "thread.unsnooze" => Ok(if thread["snoozedUntil"].is_null() { Vec::new() } else { vec![thread_event(projection, "thread.unsnoozed", wake)] }),
        "thread.auto-settle.set" => {
            let enabled = command.get("enabled") == Some(&json!(true));
            Ok(if enabled == thread["autoSettleDisabledAt"].is_null() {
                Vec::new()
            } else {
                vec![thread_event(projection, "thread.auto-settle-set", |thread, at| thread["autoSettleDisabledAt"] = if enabled { Value::Null } else { json!(at) })]
            })
        }
        "thread.pin" => {
            let settled = thread["settledOverride"] == "settled";
            if !thread["pinnedAt"].is_null() && !settled && thread["snoozedUntil"].is_null() {
                return Some(Ok(Vec::new()));
            }
            Ok(vec![thread_event(projection, "thread.pinned", |thread, at| {
                if thread["pinnedAt"].is_null() {
                    thread["pinnedAt"] = json!(at);
                    if let Some(key) = command.get("orderKey") {
                        thread["pinOrderKey"] = key.clone();
                    }
                }
                if settled {
                    thread["settledOverride"] = json!("active");
                    thread["settledAt"] = Value::Null;
                    thread["unsettledAt"] = json!(at);
                }
                wake(thread, at);
            })])
        }
        "thread.unpin" => Ok(if thread["pinnedAt"].is_null() {
            Vec::new()
        } else {
            vec![thread_event(projection, "thread.unpinned", |thread, _| {
                thread["pinnedAt"] = Value::Null;
                thread["pinOrderKey"] = Value::Null;
            })]
        }),
        // A reorder sent before an unpin must not bring the pin back.
        "thread.pin.reorder" if thread["pinnedAt"].is_null() => Err("The thread is not pinned.".to_owned()),
        "thread.pin.reorder" => set("thread.pin-reordered", "pinOrderKey", field("orderKey")),
        "thread.active.reorder" => Ok(vec![thread_event(projection, "thread.active-reordered", |thread, at| {
            thread["activeOrderKey"] = field("orderKey");
            thread["activeOrderAt"] = json!(at);
        })]),
        "thread.tool-overrides.set" => set("thread.tool-overrides-updated", "toolOverrides", field("toolOverrides")),
        "thread.group.set" => {
            let expected = command.get("expectedGroup");
            if expected.is_some_and(|expected| expected["id"] != thread["group"]["id"]) {
                return Some(Err("The thread is in another group now.".to_owned()));
            }
            set("thread.tags-updated", "group", field("group"))
        }
        "thread.tag.set" => {
            let tag = field("tag");
            let mut tags = array(thread, "tags").to_vec();
            tags.retain(|other| *other != tag);
            if command.get("tagged") == Some(&json!(true)) {
                tags.push(tag);
            }
            set("thread.tags-updated", "tags", Value::Array(tags))
        }
        "thread.visit" => set("thread.visited", "lastVisitedAt", field("visitedAt")),
        "thread.mark-unread" => {
            let Some(completed) = time(&shell_row(projection)["latestRunCompletedAt"]) else {
                return Some(Err("The thread has no completed run to mark unread.".to_owned()));
            };
            let expired = time(&thread["snoozedUntil"]).is_some_and(|until| until <= Utc::now());
            Ok(vec![thread_event(projection, "thread.marked-unread", |thread, _| {
                thread["lastVisitedAt"] = json!(iso(completed - Duration::milliseconds(1)));
                if expired {
                    thread["lastSnoozeWakeAt"] = thread["snoozedUntil"].take();
                    thread["snoozedAt"] = Value::Null;
                }
            })])
        }
        _ => return None,
    })
}

/// Whether the user wrote the message of `run`, not a schedule or an agent's report.
fn is_users(projection: &Value, run: &Value) -> bool {
    let message = array(projection, "messages").iter().find(|message| message["id"] == run["userMessageId"]);
    message.is_none_or(|message| message["notification"].is_null() && message["scheduledTaskId"].is_null())
}

fn settle(kind: &str, command: &Map<String, Value>, projection: &Value) -> Result<Vec<Value>, String> {
    let thread = &projection["thread"];
    if array(projection, "runs").iter().any(|run| is_active_run(run) || run["status"] == "queued") {
        return Err("The thread still has work going on or queued.".to_owned());
    }
    if command.get("expectedLatestRunId").is_some_and(|id| *id != shell_row(projection)["latestRunId"]) {
        return Err("The thread received another run before settlement.".to_owned());
    }
    if kind == "thread.auto-settle" && time(&projection["updatedAt"]) > time(&command["snapshotAt"]) {
        return Err("The thread changed before it was settled.".to_owned());
    }
    if thread["settledOverride"] == "settled" && !thread["settledAt"].is_null() && thread["pinnedAt"].is_null() && thread["snoozedUntil"].is_null() {
        return Ok(Vec::new());
    }
    let settled_at = command.get("settledAt").cloned();
    Ok(vec![thread_event(projection, "thread.settled", |thread, at| {
        thread["settledOverride"] = json!("settled");
        thread["settledAt"] = settled_at.unwrap_or(json!(at));
        if !thread["activeOrderKey"].is_null() {
            thread["unsettledAt"] = Value::Null;
        }
        if thread["limitRecovery"].is_object() {
            (thread["limitRecovery"]["autoResume"], thread["limitRecovery"]["snooze"]) = (json!(false), json!(false));
        }
        ["pinnedAt", "pinOrderKey", "activeOrderKey", "activeOrderAt", "snoozedUntil", "snoozedAt"].iter().for_each(|key| thread[*key] = Value::Null);
    })])
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(projection: &mut Value, command: Value) -> Result<usize, String> {
        let events = plan(command["type"].as_str().unwrap(), command.as_object().unwrap(), projection).expect("known command")?;
        for event in &events {
            projection["thread"] = event["payload"].clone();
        }
        Ok(events.len())
    }

    #[test]
    fn pinning_reopens_a_settled_thread_and_settling_unpins_it() {
        let mut p = json!({ "thread": { "id": "t", "snoozedUntil": null }, "runs": [] });
        assert_eq!(run(&mut p, json!({ "type": "thread.settle" })), Ok(1));
        assert_eq!(run(&mut p, json!({ "type": "thread.settle" })), Ok(0));
        assert_eq!(run(&mut p, json!({ "type": "thread.pin", "orderKey": "a" })), Ok(1));
        assert_eq!((p["thread"]["settledOverride"].as_str(), p["thread"]["pinOrderKey"].as_str()), (Some("active"), Some("a")));
        run(&mut p, json!({ "type": "thread.settle" })).unwrap();
        assert!(p["thread"]["pinnedAt"].is_null());
        assert!(run(&mut p, json!({ "type": "thread.pin.reorder", "orderKey": "b" })).is_err());
    }

    #[test]
    fn marking_unread_puts_the_visit_before_the_last_answer() {
        let mut p = json!({ "thread": { "id": "t", "updatedAt": "u" }, "runs": [] });
        assert!(run(&mut p, json!({ "type": "thread.mark-unread" })).is_err());
        p["runs"] = json!([{ "id": "r", "ordinal": 1, "status": "completed", "startedAt": "x", "completedAt": "2026-12-22T00:00:01.000Z" }]);
        run(&mut p, json!({ "type": "thread.mark-unread" })).unwrap();
        assert_eq!((p["thread"]["lastVisitedAt"].as_str(), p["thread"]["updatedAt"].as_str()), (Some("2026-12-22T00:00:00.999Z"), Some("u")));
    }

    #[test]
    fn a_thread_with_work_going_on_does_not_settle() {
        let mut p = json!({ "thread": { "id": "t" }, "runs": [{ "id": "r", "ordinal": 1, "status": "running" }] });
        assert!(run(&mut p, json!({ "type": "thread.settle" })).is_err());
    }
}
