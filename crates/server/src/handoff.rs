//! What an agent is told about the part of a thread it was not there for: the history of a fork,
//! the turns another agent answered, or the work merged back from a fork. It goes as one text ahead of the message. A fork whose agent can branch its own
//! conversation does that instead (see [`Fork`]).

use serde_json::{Map, Value, json};

use crate::State;
use crate::threads::{array, event, is_active_run, latest_run, new_id, now};

/// The history told is cut to its last this many bytes.
const MAX_CONTEXT: usize = 32_000;
const SIDE_CHAT: &str = "You are in a side chat beside the main thread. The main thread may still be running in the same worktree. Answer the user's questions; do not continue or redo the main thread's task.";
const EARLIER: &str = "Earlier conversation in this thread that you have not seen. Use it as context; do not repeat it unless the user asks.";

/// How the agent's conversation for a run came to be.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Opened {
    Resumed,
    /// Branched off the source thread's conversation.
    Forked,
    New,
}

/// The agent's own conversation of the thread this one was forked from, and the turn it was
/// forked at.
#[derive(Clone, Debug)]
pub struct Fork {
    pub native: String,
    pub turn: String,
}

struct Line {
    /// The run's place in the thread; 0 for what a fork inherited.
    ordinal: u64,
    text: String,
}

#[derive(Default)]
pub struct History {
    lines: Vec<Line>,
    /// The last run the agent's own conversation holds.
    seen: u64,
    side_chat: bool,
    /// Threads merged back: title and conversation.
    merged: Vec<(String, Vec<Line>)>,
}

/// The messages of the timeline, without those of run `except`.
fn lines(projection: &Value, except: &str) -> Vec<Line> {
    let ordinal = |run: &Value| array(projection, "runs").iter().find(|r| r["id"] == *run).and_then(|r| r["ordinal"].as_u64()).unwrap_or(0);
    array(projection, "visibleTurnItems")
        .iter()
        .filter(|row| row["item"]["runId"] != except)
        .filter_map(|row| {
            let item = &row["item"];
            let who = match item["type"].as_str()? {
                "user_message" => "User",
                "assistant_message" => "Assistant",
                _ => return None,
            };
            let text = item["text"].as_str().filter(|text| !text.trim().is_empty())?;
            Some(Line { ordinal: if row["visibility"] == "inherited" { 0 } else { ordinal(&item["runId"]) }, text: format!("{who}:\n{text}") })
        })
        .collect()
}

/// The end of what was said in thread `thread_id`, for a message that refers to it.
pub fn conversation(state: &State, thread_id: &str) -> Option<String> {
    let (projection, _) = state.projects.store.thread(thread_id).ok()??;
    let is_deleted = !projection["thread"]["deletedAt"].is_null();
    if is_deleted { None } else { section("The last messages:", lines(&projection, "").iter()) }
}

/// `header` and the last of `lines` that fit.
fn section<'a>(header: &str, lines: impl DoubleEndedIterator<Item = &'a Line>) -> Option<String> {
    let mut left = MAX_CONTEXT;
    let mut kept = Vec::new();
    for line in lines.rev() {
        if line.text.len() > left {
            let mut cut = line.text.len() - left;
            while !line.text.is_char_boundary(cut) {
                cut += 1;
            }
            kept.push(format!("... {}", &line.text[cut..]));
            break;
        }
        left -= line.text.len();
        kept.push(line.text.clone());
    }
    kept.push(header.to_owned());
    kept.reverse();
    (kept.len() > 1).then(|| kept.join("\n\n"))
}

impl History {
    /// What run `run_id` must tell its agent, whose conversation of this thread is
    /// `provider_thread`, if it has one.
    pub fn new(state: &State, projection: &Value, run_id: &str, provider_thread: Option<&Value>) -> History {
        let merged = array(projection, "contextTransfers").iter().filter(|t| t["type"] == "merge_back" && t["status"] == "pending").filter_map(|transfer| {
            let (source, _) = state.projects.store.thread(transfer["sourceThreadId"].as_str()?).ok()??;
            let own = lines(&source, "").into_iter().filter(|line| line.ordinal > 0).collect();
            Some((source["thread"]["title"].as_str().unwrap_or_default().to_owned(), own))
        });
        History {
            lines: lines(projection, run_id),
            seen: provider_thread.and_then(|p| p["lastRunOrdinal"].as_u64()).unwrap_or(0),
            side_chat: projection["thread"]["lineage"]["sideChat"] == true,
            merged: merged.collect(),
        }
    }

    /// Without what was said before run `boundary`.
    pub fn after(mut self, boundary: u64) -> History {
        self.lines.retain(|line| line.ordinal >= boundary);
        self
    }

    pub fn context(&self, opened: Opened) -> Option<String> {
        let missed = self.lines.iter().filter(|line| match opened {
            Opened::Resumed => line.ordinal > self.seen,
            Opened::Forked => line.ordinal > 0,
            Opened::New => true,
        });
        let framing = (self.side_chat && opened != Opened::Resumed).then(|| SIDE_CHAT.to_owned());
        let merged = self.merged.iter().filter_map(|(title, lines)| section(&format!("Conversation of the thread \"{title}\", which was forked from this one and is now merged back:"), lines.iter()));
        let parts: Vec<String> = framing.into_iter().chain(section(EARLIER, missed)).chain(merged).collect();
        (!parts.is_empty()).then(|| parts.join("\n\n"))
    }
}

/// The conversation of `instance` to branch for the first run of a fork, when the run it was
/// forked at was answered by that agent.
pub fn native_fork(state: &State, projection: &Value, instance: &str) -> Option<Fork> {
    let from = &projection["thread"]["forkedFrom"];
    if array(projection, "providerThreads").iter().any(|p| p["providerInstanceId"] == instance) {
        return None;
    }
    let (source, _) = state.projects.store.thread(from["threadId"].as_str()?).ok()??;
    let run = array(&source, "runs").iter().find(|run| run["id"] == from["runId"])?;
    let provider_thread = array(&source, "providerThreads").iter().find(|p| p["id"] == run["providerThreadId"] && p["providerInstanceId"] == instance)?;
    let turn = array(&source, "providerTurns").iter().rev().find(|turn| turn["runAttemptId"] == run["activeAttemptId"])?;
    Some(Fork { native: provider_thread["nativeThreadRef"]["nativeId"].as_str()?.to_owned(), turn: turn["nativeTurnRef"]["nativeId"].as_str()?.to_owned() })
}

/// The transfers the run just told its agent about are done.
pub fn consumed_events(projection: &Value, run_id: &str, instance: &str, at: &str) -> Vec<Value> {
    let thread_id = projection["thread"]["id"].as_str().unwrap_or_default();
    array(projection, "contextTransfers")
        .iter()
        .filter(|transfer| transfer["status"] == "pending")
        .map(|transfer| {
            let mut transfer = transfer.clone();
            transfer["status"] = json!("consumed");
            transfer["targetRunId"] = json!(run_id);
            transfer["targetProviderInstanceId"] = json!(instance);
            transfer["updatedAt"] = json!(at);
            transfer["consumedAt"] = json!(at);
            event("context-transfer.updated", thread_id, None, transfer, at)
        })
        .collect()
}

/// The run `point` names; `latest_stable` is the newest that has ended.
fn source_run<'a>(source: &'a Value, point: &Value) -> Option<&'a Value> {
    let run = |id: &Value| array(source, "runs").iter().find(|run| !id.is_null() && run["id"] == *id);
    match point["type"].as_str()? {
        "run" => run(&point["runId"]),
        "checkpoint" => run(&array(source, "checkpoints").iter().find(|c| c["id"] == point["checkpointId"])?["runId"]),
        _ => {
            let ended = array(source, "runs").iter().filter(|run| matches!(run["status"].as_str(), Some("completed" | "failed" | "interrupted")));
            ended.max_by_key(|run| run["ordinal"].as_u64())
        }
    }
}

fn transfer(kind: &str, source: &Value, run: Option<&Value>, target: &str, created_by: &Value, at: &str) -> Value {
    let source_id = &source["thread"]["id"];
    let mut point = json!({ "threadId": source_id });
    if let Some(run) = run {
        point["runId"] = run["id"].clone();
    }
    json!({
        "id": new_id(), "type": kind, "sourceThreadId": source_id, "targetThreadId": target, "sourcePoint": point, "basePoint": null,
        "sourceProviderInstanceId": run.map_or(&source["thread"]["providerInstanceId"], |run| &run["providerInstanceId"]),
        "targetProviderInstanceId": null, "targetRunId": null, "status": "pending", "resolution": null, "createdBy": created_by, "error": null,
        "createdAt": at, "updatedAt": at, "consumedAt": null,
    })
}

fn live<'a>(projection: Option<&'a Value>, thread_id: &str) -> Result<&'a Value, String> {
    projection.filter(|p| p["thread"]["deletedAt"].is_null()).ok_or_else(|| format!("Thread {thread_id} was deleted."))
}

/// `thread.fork`: a new thread that starts with the source's timeline up to a run. A side chat may
/// start before the source has an ended run.
pub fn plan_fork(command: &Map<String, Value>, source: Option<&Value>, target: &str) -> Result<Vec<Value>, String> {
    let source_id = command["sourceThreadId"].as_str().unwrap_or_default();
    let source = live(source, source_id)?;
    let side_chat = command.get("sideChat") == Some(&json!(true));
    let point = &command["sourcePoint"];
    let run = source_run(source, point);
    if run.is_none() && !(side_chat && point["type"] == "latest_stable") {
        return Err(format!("No stable source run was found for fork source {}.", point["type"].as_str().unwrap_or_default()));
    }
    if let Some(run) = run.filter(|run| is_active_run(run) || matches!(run["status"].as_str(), Some("queued" | "rolled_back"))) {
        return Err(format!("Fork source run is {}; in-progress and rolled-back runs cannot be forked.", run["status"].as_str().unwrap_or_default()));
    }
    let lineage = &source["thread"]["lineage"];
    if side_chat && lineage["sideChat"] == true {
        return Err("A side chat cannot start another side chat.".to_owned());
    }
    let at = now();
    let mut thread = source["thread"].clone();
    // These stay with the source.
    let own = [
        "activeProviderThreadId", "archivedAt", "settledOverride", "settledAt", "unsettledAt", "snoozedUntil", "snoozedAt", "lastSnoozeWakeAt", "rollbackFailure",
        "rollbackUnrestored", "pinnedAt", "pinOrderKey", "activeOrderKey", "activeOrderAt", "autoSettleDisabledAt", "lastVisitedAt",
    ];
    own.iter().for_each(|key| thread[*key] = Value::Null);
    if let Some(fields) = thread.as_object_mut() {
        fields.remove("rollbackRequestId");
        if side_chat {
            fields.remove("group");
        }
    }
    let created_by = command.get("createdBy").cloned().unwrap_or(json!("user"));
    thread["createdBy"] = created_by.clone();
    thread["creationSource"] = command.get("creationSource").cloned().unwrap_or(json!("web"));
    thread["id"] = json!(target);
    thread["title"] = command.get("title").cloned().unwrap_or_else(|| json!(format!("{} fork", source["thread"]["title"].as_str().unwrap_or_default())));
    thread["titleRenamed"] = json!(false);
    thread["lineage"] = json!({ "parentThreadId": source_id, "relationshipToParent": "fork", "rootThreadId": lineage["rootThreadId"] });
    if side_chat {
        thread["lineage"]["sideChat"] = json!(true);
    }
    thread["forkedFrom"] = run.map_or(Value::Null, |run| json!({ "type": "run", "threadId": source_id, "runId": run["id"] }));
    thread["createdAt"] = json!(at);
    thread["updatedAt"] = json!(at);
    let mut created = event("thread.created", target, None, thread, &at);
    created["inherited"] = inherited(source, run);
    let transfer = transfer("fork", source, run, target, &created_by, &at);
    Ok(vec![created, event("context-transfer.created", target, None, transfer, &at)])
}

/// The source's timeline up to `run`, as rows of a fork.
fn inherited(source: &Value, run: Option<&Value>) -> Value {
    let Some(run) = run else { return json!([]) };
    let kept: Vec<&Value> = array(source, "runs").iter().filter(|other| other["ordinal"].as_u64() <= run["ordinal"].as_u64()).map(|other| &other["id"]).collect();
    let rows = array(source, "visibleTurnItems").iter().filter(|row| row["visibility"] == "inherited" || row["item"]["runId"].is_null() || kept.contains(&&row["item"]["runId"]));
    rows.zip(0u64..)
        .map(|(row, position)| {
            let mut row = row.clone();
            row["visibility"] = json!("inherited");
            row["position"] = json!(position);
            row
        })
        .collect()
}

/// `thread.merge_back`: the next message of the fork's parent tells its agent what was said in
/// the fork.
pub fn plan_merge_back(command: &Map<String, Value>, source: Option<&Value>, target: Option<&Value>) -> Result<Vec<Value>, String> {
    let (source_id, target_id) = (command["sourceThreadId"].as_str().unwrap_or_default(), command["targetThreadId"].as_str().unwrap_or_default());
    let (source, target) = (live(source, source_id)?, live(target, target_id)?);
    let lineage = &source["thread"]["lineage"];
    if lineage["relationshipToParent"] != "fork" || lineage["parentThreadId"] != target_id {
        return Err(format!("Thread {source_id} is not a fork of {target_id}."));
    }
    if array(target, "runs").iter().any(|run| is_active_run(run) || run["status"] == "queued") {
        return Err("Finish or stop the target thread's active work and clear its queue before merging back.".to_owned());
    }
    let run = source_run(source, &command["sourcePoint"]).or_else(|| latest_run(source)).ok_or("The fork has no answer to merge back yet.")?;
    let at = now();
    // Merging back again replaces what still waits.
    let mut events: Vec<Value> = array(target, "contextTransfers")
        .iter()
        .filter(|t| t["type"] == "merge_back" && t["status"] == "pending" && t["sourceThreadId"] == source_id)
        .map(|old| {
            let mut old = old.clone();
            old["status"] = json!("superseded");
            old["updatedAt"] = json!(at);
            event("context-transfer.updated", target_id, None, old, &at)
        })
        .collect();
    let created_by = command.get("createdBy").cloned().unwrap_or(json!("user"));
    events.push(event("context-transfer.created", target_id, None, transfer("merge_back", source, Some(run), target_id, &created_by, &at), &at));
    Ok(events)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_agent_is_told_only_what_its_conversation_lacks() {
        let line = |ordinal, text: &str| Line { ordinal, text: text.into() };
        let history = History { lines: vec![line(0, "from the source"), line(1, "first"), line(2, "second")], seen: 1, ..History::default() };
        let told = |opened| history.context(opened).unwrap_or_default();
        assert!(!told(Opened::Resumed).contains("first") && told(Opened::Resumed).contains("second"));
        assert!(!told(Opened::Forked).contains("source") && told(Opened::Forked).contains("first"));
        assert!(told(Opened::New).contains("source"));
        assert_eq!(History { seen: 2, ..history }.context(Opened::Resumed), None);
    }

    #[test]
    fn a_long_history_keeps_its_end() {
        let lines = [Line { ordinal: 1, text: "đ".repeat(MAX_CONTEXT) }, Line { ordinal: 2, text: "end".into() }];
        let text = section("H", lines.iter()).unwrap();
        assert!(text.len() < MAX_CONTEXT + 20 && text.starts_with("H\n\n... đ") && text.ends_with("end"));
    }
}
