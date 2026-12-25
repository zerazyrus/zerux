//! Threads: the commands the UI sends, the events they record, and the projection and sidebar row
//! the UI reads. Every event carries the whole record after the change (`run.updated` holds the
//! run), so the projection is those records gathered by id, folded the way the UI folds them. Zerux
//! keeps the events (for `afterSequence` resumes) and the folded projection per thread, rather than
//! a table per record kind.

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};

use chrono::Utc;
use serde_json::{Map, Value, json};
use tokio::sync::{broadcast, mpsc, oneshot};

use crate::State;
use crate::auth::iso;
use crate::echo;
use crate::projects::ShellItem;
use crate::queue::{self, Steer};
use crate::store::ThreadWrite;
use crate::vcs::checkpoints::Work;

/// Runs in these are going; `queued` ones wait, the rest have ended.
const ACTIVE_RUN: [&str; 4] = ["preparing", "starting", "running", "waiting"];
/// The sidebar's preview of the latest message is cut to this many characters.
const PREVIEW_CHARS: usize = 280;
/// The title of a deleted thread, whose own may quote its first message.
const DELETED_TITLE: &str = "Deleted thread";

/// One recorded event of one thread, as the thread stream sends it.
#[derive(Clone, Debug)]
pub struct ThreadChange {
    pub thread_id: String,
    pub sequence: u64,
    pub event: Value,
}

/// A command's outcome: the sequence the thread is current through, and its projection.
pub struct Written {
    pub sequence: u64,
    pub projection: Value,
    /// The command was already recorded; nothing new happened.
    pub replayed: bool,
}

pub struct Threads {
    pub changes: broadcast::Sender<ThreadChange>,
    /// One command plans and commits at a time, so each plans against the latest state.
    lock: tokio::sync::Mutex<()>,
    /// The agent task answering each active run, by run id, with the run's thread.
    running: Mutex<HashMap<String, (String, tokio::task::AbortHandle)>>,
    /// Folder snapshots to take as runs start and end.
    snapshots: mpsc::UnboundedSender<Work>,
    /// Threads going back to an earlier message.
    rewinding: Mutex<HashSet<String>>,
    /// Where the agent of each active run takes messages into its turn, by run id.
    mailboxes: Mutex<HashMap<String, mpsc::UnboundedSender<Steer>>>,
    /// Threads whose run ended, for `queue::serve`.
    ended: mpsc::UnboundedSender<String>,
}

/// What `Threads::new` leaves for the server's background tasks to work through.
pub struct Pending {
    pub snapshots: mpsc::UnboundedReceiver<Work>,
    pub ended: mpsc::UnboundedReceiver<String>,
}

pub fn new_id() -> String {
    uuid::Uuid::new_v4().to_string()
}

/// Waits for `at`; for a `select!` branch that is off without it.
pub async fn sleep_until(at: Option<tokio::time::Instant>) {
    match at {
        Some(at) => tokio::time::sleep_until(at).await,
        None => std::future::pending().await,
    }
}

pub fn now() -> String {
    iso(Utc::now())
}

/// An event of `kind` on `thread_id`, carrying `payload` whole.
pub fn event(kind: &str, thread_id: &str, run_id: Option<&str>, payload: Value, at: &str) -> Value {
    let mut event = json!({ "id": new_id(), "type": kind, "threadId": thread_id, "occurredAt": at, "payload": payload });
    if let Some(run_id) = run_id {
        event["runId"] = json!(run_id);
    }
    event
}

pub fn is_active_run(run: &Value) -> bool {
    run["status"].as_str().is_some_and(|status| ACTIVE_RUN.contains(&status))
}

/// A run whose message was never sent: waiting in the queue, or cancelled there. Its message is
/// not on the timeline.
fn is_unsent(run: &Value) -> bool {
    run["status"] == "queued" || (run["status"] == "cancelled" && run["startedAt"].is_null())
}

pub fn array<'a>(projection: &'a Value, key: &str) -> &'a [Value] {
    projection[key].as_array().map(Vec::as_slice).unwrap_or_default()
}

/// The newest run that was sent to its agent and not taken back.
pub fn latest_run(projection: &Value) -> Option<&Value> {
    array(projection, "runs").iter().filter(|run| run["status"] != "rolled_back" && !is_unsent(run)).max_by_key(|run| run["ordinal"].as_u64())
}

pub fn next_run_ordinal(projection: &Value) -> u64 {
    array(projection, "runs").iter().filter_map(|run| run["ordinal"].as_u64()).max().unwrap_or(0) + 1
}

/// Replaces the record with the same id, or appends it.
fn upsert(list: &mut Value, record: &Value) {
    let Some(items) = list.as_array_mut() else {
        *list = json!([record]);
        return;
    };
    match items.iter_mut().rev().find(|item| item["id"] == record["id"]) {
        Some(item) => *item = record.clone(),
        None => items.push(record.clone()),
    }
}

fn empty_projection(thread: &Value, at: &Value) -> Value {
    json!({
        "thread": thread,
        "runs": [], "attempts": [], "nodes": [], "subagents": [], "providerSessions": [],
        "providerThreads": [], "providerTurns": [], "runtimeRequests": [], "messages": [],
        "plans": [], "turnItems": [], "checkpointScopes": [], "checkpoints": [],
        "contextHandoffs": [], "contextTransfers": [], "visibleTurnItems": [],
        "updatedAt": at,
    })
}

/// Folds one event into the projection, as the UI does (`applyOrchestrationV2ProjectionEvent`), for
/// the event kinds Zerux records.
pub fn apply(projection: &mut Value, event: &Value) {
    let payload = &event["payload"];
    let at = &event["occurredAt"];
    let kind = event["type"].as_str().unwrap_or_default();
    match kind {
        "thread.created" => {
            *projection = empty_projection(payload, at);
            if let Some(rows) = event.get("inherited") {
                projection["visibleTurnItems"] = rows.clone();
            }
        }
        // Read state and the like are not activity: the thread's activity time stays.
        _ if crate::thread_changes::is_quiet(kind) => projection["thread"] = payload.clone(),
        _ if kind.starts_with("thread.") => {
            projection["thread"] = payload.clone();
            projection["updatedAt"] = at.clone();
        }
        "run.created" | "run.updated" => {
            let hidden = |run: &Value| run["status"] == "rolled_back" || is_unsent(run);
            let was_hidden = array(projection, "runs").iter().any(|run| run["id"] == payload["id"] && hidden(run));
            upsert(&mut projection["runs"], payload);
            if was_hidden != hidden(payload) {
                projection["visibleTurnItems"] = visible_items(projection);
            }
            projection["updatedAt"] = at.clone();
        }
        "run-attempt.created" | "run-attempt.updated" => {
            upsert(&mut projection["attempts"], payload);
            projection["updatedAt"] = at.clone();
        }
        "provider-turn.updated" => {
            upsert(&mut projection["providerTurns"], payload);
            projection["updatedAt"] = at.clone();
        }
        "message.updated" => {
            upsert(&mut projection["messages"], payload);
            projection["updatedAt"] = at.clone();
        }
        "turn-item.updated" => {
            upsert(&mut projection["turnItems"], payload);
            projection["visibleTurnItems"] = visible_items(projection);
            projection["updatedAt"] = at.clone();
        }
        "checkpoint-scope.created" => {
            upsert(&mut projection["checkpointScopes"], payload);
            projection["updatedAt"] = at.clone();
        }
        "checkpoint.captured" => {
            upsert(&mut projection["checkpoints"], payload);
            projection["updatedAt"] = at.clone();
        }
        "subagent.updated" => {
            upsert(&mut projection["subagents"], payload);
            projection["updatedAt"] = at.clone();
        }
        "node.updated" => {
            upsert(&mut projection["nodes"], payload);
            projection["updatedAt"] = at.clone();
        }
        "runtime-request.updated" => {
            upsert(&mut projection["runtimeRequests"], payload);
            projection["updatedAt"] = at.clone();
        }
        "plan.updated" => {
            upsert(&mut projection["plans"], payload);
            projection["updatedAt"] = at.clone();
        }
        "context-transfer.created" | "context-transfer.updated" => {
            upsert(&mut projection["contextTransfers"], payload);
            projection["updatedAt"] = at.clone();
        }
        "provider-session.attached" | "provider-session.updated" => upsert(&mut projection["providerSessions"], payload),
        "provider-session.detached" => {
            if let Some(sessions) = projection["providerSessions"].as_array_mut() {
                sessions.retain(|session| session["id"] != payload["providerSessionId"]);
            }
        }
        "provider-thread.updated" => {
            if payload["appThreadId"] == projection["thread"]["id"] {
                projection["thread"]["activeProviderThreadId"] = payload["id"].clone();
            }
            upsert(&mut projection["providerThreads"], payload);
            projection["updatedAt"] = at.clone();
        }
        _ => {}
    }
}

/// The ids of the runs a rewind took back.
fn rolled_back(projection: &Value) -> Vec<&Value> {
    array(projection, "runs").iter().filter(|run| run["status"] == "rolled_back").map(|run| &run["id"]).collect()
}

/// The timeline rows: what a fork inherited, then the items of this thread in turn order,
/// without those of runs a rewind took back and messages still in the queue.
fn visible_items(projection: &Value) -> Value {
    let gone = rolled_back(projection);
    let unsent: Vec<&Value> = array(projection, "runs").iter().filter(|run| is_unsent(run)).map(|run| &run["id"]).collect();
    let shown = |item: &&Value| !gone.contains(&&item["runId"]) && !(item["inputIntent"] == "queued_turn" && unsent.contains(&&item["runId"]));
    let mut items: Vec<&Value> = array(projection, "turnItems").iter().filter(shown).collect();
    items.sort_by(|a, b| {
        let ordinal = |item: &Value| item["ordinal"].as_u64().unwrap_or(0);
        ordinal(a).cmp(&ordinal(b)).then_with(|| a["id"].as_str().cmp(&b["id"].as_str()))
    });
    let thread_id = &projection["thread"]["id"];
    let inherited: Vec<Value> = array(projection, "visibleTurnItems").iter().filter(|row| row["visibility"] == "inherited").cloned().collect();
    let first = inherited.len();
    let local = items.into_iter().zip(first..).map(|(item, position)| {
        json!({ "position": position, "visibility": "local", "sourceThreadId": thread_id, "sourceItemId": item["id"], "item": item })
    });
    inherited.into_iter().chain(local).collect()
}

/// The thread's sidebar row: the thread's own fields plus
/// what its runs and messages add up to.
pub fn shell_row(projection: &Value) -> Value {
    let mut row = projection["thread"].as_object().cloned().unwrap_or_default();
    let runs = array(projection, "runs");
    let gone = rolled_back(projection);
    let latest = latest_run(projection);
    let active = runs.iter().rev().find(|run| is_active_run(run));
    // A subagent's thread has no runs: its root node says whether it works.
    let runless = active.is_none().then(|| array(projection, "nodes").iter().rev().find(|node| node["kind"] == "root_turn" && node["runId"].is_null())).flatten();
    let runless = runless.filter(|node| matches!(node["status"].as_str(), Some("pending" | "running" | "waiting")));
    let runless_status = runless.map(|node| if node["status"] == "pending" { json!("starting") } else { node["status"].clone() });
    let background: Vec<&Value> = array(projection, "providerThreads").iter().flat_map(|thread| array(thread, "pendingBackgroundTasks")).collect();
    let field = |run: Option<&Value>, key: &str| run.map(|run| run[key].clone()).unwrap_or(Value::Null);
    // The latest run's status, `idle` only before the first run. The active run, if any, is the one
    // the activity fields describe.
    let status = latest.and_then(|run| run["status"].as_str()).unwrap_or("idle");
    let messages = || array(projection, "messages").iter().rev().filter(|m| !gone.contains(&&m["runId"]));
    let latest_message = messages().find(|m| matches!(m["role"].as_str(), Some("user" | "assistant")));
    let latest_user = messages().find(|m| m["role"] == "user");
    let mut history: Vec<Value> = Vec::new();
    for instance in runs.iter().map(|run| &run["providerInstanceId"]).chain([&projection["thread"]["providerInstanceId"]]) {
        if !instance.is_null() && !history.contains(instance) {
            history.push(instance.clone());
        }
    }
    let extra = json!({
        "latestRunId": field(latest, "id"),
        "latestRunRequestedAt": field(latest, "requestedAt"),
        "latestRunStartedAt": field(latest, "startedAt"),
        "latestRunCompletedAt": field(latest, "completedAt"),
        "activeRunId": field(active, "id"),
        "activityRunStartedAt": field(active.or(runless), "startedAt"),
        "activityRunStatus": active.map(|run| run["status"].clone()).or(runless_status),
        "status": status,
        "pendingRuntimeRequest": array(projection, "runtimeRequests").iter().rev().find(|r| r["status"] == "pending").map(|r| json!({
            "id": r["id"], "kind": r["kind"], "createdAt": r["createdAt"],
        })),
        "latestVisibleMessage": latest_message.map(|m| json!({
            "id": m["id"],
            "role": m["role"],
            "text": m["text"].as_str().unwrap_or_default().chars().take(PREVIEW_CHARS).collect::<String>(),
            "updatedAt": m["updatedAt"],
        })),
        "latestUserMessageAt": field(latest_user, "createdAt"),
        "latestUserAuthoredMessageAt": field(latest_user.filter(|m| m["createdBy"] == "user"), "createdAt"),
        "hasActionableProposedPlan": array(projection, "plans").iter().any(|plan| plan["kind"] == "proposed_plan" && plan["status"] == "active"),
        "pendingBackgroundTasks": background,
        "providerInstanceHistory": history,
        "goal": crate::goal::of_thread(projection),
        "itemCount": array(projection, "turnItems").len(),
        "visibleItemCount": array(projection, "visibleTurnItems").len(),
        "updatedAt": projection["updatedAt"],
    });
    let errors = crate::limit_recovery::summary(projection);
    for (key, value) in extra.as_object().into_iter().chain(errors.as_object()).flatten() {
        row.insert(key.clone(), value.clone());
    }
    Value::Object(row)
}

/// What a new message starts: the user's message, its timeline item and the run that answers it.
pub struct Message<'a> {
    pub message_id: &'a str,
    pub text: &'a str,
    pub attachments: &'a Value,
    pub context: Option<&'a Value>,
    pub created_by: &'a str,
    pub creation_source: &'a str,
    pub model_selection: &'a Value,
}

/// The thread now uses the model `selection`, unless it already does.
pub fn selection_event(projection: &Value, selection: &Value, at: &str) -> Option<Value> {
    let thread = &projection["thread"];
    if thread["modelSelection"] == *selection {
        return None;
    }
    let mut changed = thread.clone();
    changed["modelSelection"] = selection.clone();
    changed["providerInstanceId"] = selection["instanceId"].clone();
    changed["updatedAt"] = json!(at);
    Some(event("thread.model-selection-updated", thread["id"].as_str().unwrap_or_default(), None, changed, at))
}

/// The events of a message that starts a run now, on a thread in the state `projection`.
pub fn message_events(projection: &Value, message: &Message, run_id: &str, at: &str) -> Vec<Value> {
    let thread_id = projection["thread"]["id"].as_str().unwrap_or_default();
    let mut events: Vec<Value> = selection_event(projection, message.model_selection, at).into_iter().collect();
    let (user, item, run) = message_records(projection, message, run_id, "turn_start", at);
    events.push(event("message.updated", thread_id, Some(run_id), user, at));
    events.push(event("turn-item.updated", thread_id, Some(run_id), item, at));
    events.push(event("run.created", thread_id, Some(run_id), run, at));
    events
}

/// The user's message, its timeline item sent as `intent`, and the run that answers it.
pub fn message_records(projection: &Value, message: &Message, run_id: &str, intent: &str, at: &str) -> (Value, Value, Value) {
    let thread_id = projection["thread"]["id"].as_str().unwrap_or_default();
    let mut user = json!({
        "createdBy": message.created_by,
        "creationSource": message.creation_source,
        "id": message.message_id,
        "threadId": thread_id,
        "runId": run_id,
        "nodeId": null,
        "role": "user",
        "text": message.text,
        "attachments": message.attachments,
        "streaming": false,
        "createdAt": at,
        "updatedAt": at,
    });
    let mut item = json!({
        "id": new_id(),
        "threadId": thread_id,
        "runId": run_id,
        "nodeId": null,
        "providerThreadId": null,
        "providerTurnId": null,
        "nativeItemRef": null,
        "parentItemId": null,
        "ordinal": next_ordinal(projection),
        "status": "completed",
        "title": null,
        "startedAt": at,
        "completedAt": at,
        "updatedAt": at,
        "createdBy": message.created_by,
        "creationSource": message.creation_source,
        "type": "user_message",
        "messageId": message.message_id,
        "inputIntent": intent,
        "text": message.text,
        "attachments": message.attachments,
    });
    if let Some(context) = message.context {
        user["context"] = context.clone();
        item["context"] = context.clone();
    }
    let run = json!({
        "id": run_id,
        "threadId": thread_id,
        "ordinal": next_run_ordinal(projection),
        "providerInstanceId": message.model_selection["instanceId"],
        "modelSelection": message.model_selection,
        "providerThreadId": null,
        "userMessageId": message.message_id,
        "rootNodeId": null,
        "activeAttemptId": null,
        "status": "starting",
        "requestedAt": at,
        "startedAt": null,
        "completedAt": null,
        "checkpointId": null,
        "contextHandoffId": null,
    });
    (user, item, run)
}

/// The ordinal the next timeline item takes.
pub fn next_ordinal(projection: &Value) -> u64 {
    array(projection, "turnItems").iter().filter_map(|item| item["ordinal"].as_u64()).max().map_or(0, |max| max + 1)
}

/// Whether a node, row or subagent record is of a task handed to an agent through Zerux.
pub fn is_delegated(projection: &Value, record: &Value) -> bool {
    record["origin"] == "app_owned" || array(projection, "subagents").iter().any(|task| task["origin"] == "app_owned" && task["id"] == record["id"])
}

/// Ends every active run of the thread with `status`, with the replies it was streaming and the
/// questions it was waiting on. A completed run leaves its background work open: subagents and
/// commands that go on past it settle on their own.
pub fn settle_events(projection: &Value, status: &str, at: &str) -> Vec<Value> {
    // Work handed to another agent goes on in its own thread, even after a Stop.
    let goes_on = |record: &Value| is_delegated(projection, record) || status == "completed" && (record["kind"] == "subagent" || matches!(record["type"].as_str(), Some("subagent" | "command_execution")));
    let thread_id = projection["thread"]["id"].as_str().unwrap_or_default();
    let mut events = Vec::new();
    if array(projection, "runs").iter().any(is_active_run) {
        for request in array(projection, "runtimeRequests").iter().filter(|r| r["status"] == "pending") {
            let mut request = request.clone();
            request["status"] = json!("cancelled");
            request["resolvedAt"] = json!(at);
            events.push(event("runtime-request.updated", thread_id, None, request, at));
        }
        for session in array(projection, "providerSessions").iter().filter(|s| s["status"] == "running") {
            let mut session = session.clone();
            session["status"] = json!("ready");
            session["updatedAt"] = json!(at);
            events.push(event("provider-session.updated", thread_id, None, session, at));
        }
        for node in array(projection, "nodes").iter().filter(|n| matches!(n["status"].as_str(), Some("pending" | "running" | "waiting")) && !goes_on(n)) {
            let mut node = node.clone();
            node["status"] = json!("cancelled");
            node["completedAt"] = json!(at);
            events.push(event("node.updated", thread_id, None, node, at));
        }
    }
    for run in array(projection, "runs").iter().filter(|run| is_active_run(run)) {
        let run_id = run["id"].as_str();
        for message in array(projection, "messages").iter().filter(|m| m["runId"] == run["id"] && m["streaming"] == true) {
            let mut message = message.clone();
            message["streaming"] = json!(false);
            message["updatedAt"] = json!(at);
            events.push(event("message.updated", thread_id, run_id, message, at));
        }
        // A steered message the turn has not read stays open: it is queued again.
        let open = |item: &&Value| item["runId"] == run["id"] && item["type"] != "user_message" && matches!(item["status"].as_str(), Some("pending" | "running" | "waiting"));
        for item in array(projection, "turnItems").iter().filter(open).filter(|item| !goes_on(item)) {
            let mut item = item.clone();
            item["status"] = json!(status);
            item["completedAt"] = json!(at);
            item["updatedAt"] = json!(at);
            if item.get("streaming").is_some() {
                item["streaming"] = json!(false);
            }
            events.push(event("turn-item.updated", thread_id, run_id, item, at));
        }
        let attempt = |record: &&Value, key: &str| !run["activeAttemptId"].is_null() && record[key] == run["activeAttemptId"];
        let attempts = array(projection, "attempts").iter().filter(|a| attempt(a, "id")).map(|a| ("run-attempt.updated", a));
        let turns = array(projection, "providerTurns").iter().filter(|t| attempt(t, "runAttemptId")).map(|t| ("provider-turn.updated", t));
        for (kind, record) in attempts.chain(turns) {
            let mut record = record.clone();
            record["status"] = json!(status);
            record["completedAt"] = json!(at);
            events.push(event(kind, thread_id, run_id, record, at));
        }
        let mut run = run.clone();
        run["status"] = json!(status);
        run["completedAt"] = json!(at);
        events.push(event("run.updated", thread_id, run_id, run, at));
    }
    events
}

/// Records one step of run `run_id`, planned by `step` from the run and the thread as they now
/// are. False when the run has ended (stopped, deleted) or the store failed: the agent stops.
pub async fn record_run<F>(state: &State, thread_id: &str, run_id: &str, step: F) -> bool
where
    F: FnOnce(&Value, &Value) -> Vec<Value>,
{
    let mut alive = false;
    let written = state
        .threads
        .write(state, thread_id, None, |projection| {
            let Some(projection) = projection.filter(|p| p["thread"]["deletedAt"].is_null()) else { return Ok(Vec::new()) };
            let Some(run) = array(projection, "runs").iter().find(|run| run["id"] == run_id && matches!(run["status"].as_str(), Some("starting" | "running" | "waiting"))) else {
                return Ok(Vec::new());
            };
            alive = true;
            Ok(step(run, projection))
        })
        .await;
    if let Err(error) = &written {
        eprintln!("[agent] {thread_id}: {error}");
    }
    alive && written.is_ok()
}

/// The user's answer to a request of the agent.
pub enum Answer {
    /// To an approval.
    Decision(String),
    /// To questions, by question id.
    Answers(Value),
}

/// The request `request_id` answered: the request resolved, and its node and timeline row done.
/// The agent has heard the answer by now, and may even have ended the run, which cancels what was
/// still pending.
pub fn answer_events(projection: &Value, request_id: &str, answer: &Answer, at: &str) -> Result<Vec<Value>, String> {
    let thread_id = projection["thread"]["id"].as_str().unwrap_or_default();
    let request = array(projection, "runtimeRequests")
        .iter()
        .find(|r| r["id"] == request_id && r["status"] != "resolved")
        .ok_or("This request is no longer waiting for an answer.")?;
    let mut request = request.clone();
    request["status"] = json!("resolved");
    request["resolvedAt"] = json!(at);
    let refused = match answer {
        Answer::Decision(decision) => {
            request["decision"] = json!(decision);
            matches!(decision.as_str(), "decline" | "cancel")
        }
        Answer::Answers(answers) => {
            request["answers"] = answers.clone();
            false
        }
    };
    let mut events = Vec::new();
    if let Some(node) = array(projection, "nodes").iter().find(|n| n["id"] == request["nodeId"]) {
        let mut node = node.clone();
        node["status"] = json!("completed");
        node["completedAt"] = json!(at);
        events.push(event("node.updated", thread_id, None, node, at));
    }
    if let Some(item) = array(projection, "turnItems").iter().find(|i| i["requestId"] == request_id) {
        let mut item = item.clone();
        item["status"] = json!(if refused { "interrupted" } else { "completed" });
        item["completedAt"] = json!(at);
        item["updatedAt"] = json!(at);
        let run = item["runId"].as_str().map(str::to_owned);
        events.push(event("turn-item.updated", thread_id, run.as_deref(), item, at));
    }
    events.push(event("runtime-request.updated", thread_id, None, request, at));
    Ok(events)
}

impl Threads {
    pub fn new() -> (Threads, Pending) {
        let (snapshots, snapshots_queue) = mpsc::unbounded_channel();
        let (ended, ended_queue) = mpsc::unbounded_channel();
        let threads = Threads {
            changes: broadcast::channel(1024).0,
            lock: tokio::sync::Mutex::new(()),
            running: Mutex::new(HashMap::new()),
            snapshots,
            rewinding: Mutex::new(HashSet::new()),
            mailboxes: Mutex::new(HashMap::new()),
            ended,
        };
        (threads, Pending { snapshots: snapshots_queue, ended: ended_queue })
    }

    /// Starts the thread's next queued run, if it has one and nothing holds it.
    pub fn run_next(&self, thread_id: &str) {
        let _ = self.ended.send(thread_id.to_owned());
    }

    /// The mailbox of a run about to start. What arrives before the agent is up waits in it.
    pub fn open_mailbox(&self, run_id: &str) -> mpsc::UnboundedReceiver<Steer> {
        let (sender, mailbox) = mpsc::unbounded_channel();
        self.mailboxes.lock().unwrap_or_else(|p| p.into_inner()).insert(run_id.to_owned(), sender);
        mailbox
    }

    /// Whether an agent is at work in any thread.
    pub fn running(&self) -> bool {
        !self.mailboxes.lock().unwrap_or_else(|p| p.into_inner()).is_empty()
    }

    /// Hands a message to the running turn; one that has just ended leaves it to the queue.
    pub async fn steer(&self, state: &State, thread_id: &str, run_id: &str, steer: Steer) {
        let sender = self.mailboxes.lock().unwrap_or_else(|p| p.into_inner()).get(run_id).cloned();
        let unread = match sender {
            Some(sender) => sender.send(steer).err().map(|error| error.0),
            None => Some(steer),
        };
        if let Some(steer) = unread {
            queue::give_back(state, thread_id, vec![steer], &mut mpsc::unbounded_channel().1).await;
        }
    }

    /// Snapshots the folder before the run's agent starts; done when the receiver resolves.
    pub fn snapshot_start(&self, thread_id: &str, run_id: &str) -> oneshot::Receiver<()> {
        let (ready, wait) = oneshot::channel();
        let _ = self.snapshots.send(Work::Started { thread_id: thread_id.to_owned(), run_id: run_id.to_owned(), ready });
        wait
    }

    /// Waits for the snapshots asked for so far on the thread.
    pub async fn snapshots_done(&self, thread_id: &str) {
        let (done, wait) = oneshot::channel();
        let _ = self.snapshots.send(Work::Settled { thread_id: thread_id.to_owned(), done });
        let _ = wait.await;
    }

    /// Whether the thread is going back to an earlier message; it takes no new one meanwhile.
    pub fn rewinding(&self, thread_id: &str) -> bool {
        self.rewinding.lock().unwrap_or_else(|p| p.into_inner()).contains(thread_id)
    }

    /// Marks the thread as going back. Called while its request is recorded, so no message
    /// gets in between.
    pub fn rewind_begins(&self, thread_id: &str) {
        self.rewinding.lock().unwrap_or_else(|p| p.into_inner()).insert(thread_id.to_owned());
    }

    pub fn rewind_ended(&self, thread_id: &str) {
        self.rewinding.lock().unwrap_or_else(|p| p.into_inner()).remove(thread_id);
    }

    pub fn rewind(&self, request: crate::rewind::Request) {
        let _ = self.snapshots.send(Work::Rewind(request));
    }

    /// Plans and records one change of one thread. `plan` gets the thread as stored (None when
    /// there is none) and returns the events to record, or why the command is refused. A
    /// command with an id is recorded once; sent again, it gets its first outcome.
    pub async fn write<F>(&self, state: &State, thread_id: &str, receipt: Option<(&str, &str)>, plan: F) -> Result<Written, String>
    where
        F: FnOnce(Option<&Value>) -> Result<Vec<Value>, String>,
    {
        let _guard = self.lock.lock().await;
        let store = &state.projects.store;
        let failed = |error: rusqlite::Error| format!("Thread store failed: {error}");
        if let Some((command_id, command_type)) = receipt {
            if let Some(stored) = store.thread_receipt(command_id).map_err(failed)? {
                if stored.thread_id != thread_id || stored.command_type != command_type {
                    return Err(format!("Command {command_id} was already used by {} for {}.", stored.command_type, stored.thread_id));
                }
                let sequence = stored.outcome.map_err(|rejection| rejection.as_str().unwrap_or("Command was rejected.").to_owned())?;
                let projection = store.thread(thread_id).map_err(failed)?.map(|(p, _)| p).unwrap_or(Value::Null);
                return Ok(Written { sequence, projection, replayed: true });
            }
        }
        let current = store.thread(thread_id).map_err(failed)?;
        let events = match plan(current.as_ref().map(|(projection, _)| projection)) {
            Ok(events) => events,
            Err(rejection) => {
                store.commit_thread(receipt, Err((thread_id, &json!(rejection)))).map_err(failed)?;
                return Err(rejection);
            }
        };
        let (mut projection, sequence) = current.unwrap_or((Value::Null, 0));
        // What an agent still says must not refill a deleted thread; only an import makes it anew.
        let is_deleted = !projection["thread"]["deletedAt"].is_null();
        let events = if is_deleted && events.first().is_some_and(|event| event["type"] != "thread.created") { Vec::new() } else { events };
        if events.is_empty() && receipt.is_none() {
            return Ok(Written { sequence, projection, replayed: false });
        }
        let was_archived = !projection["thread"]["archivedAt"].is_null();
        let was_active: Vec<String> = array(&projection, "runs").iter().filter(|r| is_active_run(r)).filter_map(|r| r["id"].as_str().map(str::to_owned)).collect();
        for event in &events {
            apply(&mut projection, event);
        }
        if projection.is_null() {
            return Err(format!("Thread {thread_id} was not found."));
        }
        let thread = &projection["thread"];
        let shell = shell_row(&projection);
        let archived = !thread["archivedAt"].is_null();
        let deleted = !thread["deletedAt"].is_null();
        let write = ThreadWrite {
            thread_id,
            project_id: thread["projectId"].as_str().unwrap_or_default(),
            archived,
            deleted,
            projection: &projection,
            shell: &shell,
            events: &events,
        };
        let sequences = store.commit_thread(receipt, Ok(&write)).map_err(failed)?;
        for (event, sequence) in events.into_iter().zip(&sequences) {
            // No subscriber is fine.
            let _ = self.changes.send(ThreadChange { thread_id: thread_id.to_owned(), sequence: *sequence, event });
        }
        let Some(&last) = sequences.last() else {
            let sequence = store.sequence().map_err(failed)?;
            return Ok(Written { sequence, projection, replayed: false });
        };
        if deleted {
            self.clean_up(thread_id);
            state.scheduled.thread_deleted(state, thread_id);
            if let Err(error) = store.forget_app_notes(thread_id) {
                eprintln!("[threads] {thread_id}: {error}");
            }
        } else {
            for run in array(&projection, "runs").iter().filter(|r| !is_active_run(r)) {
                if let Some(run_id) = was_active.iter().find(|id| run["id"] == id.as_str()) {
                    self.mailboxes.lock().unwrap_or_else(|p| p.into_inner()).remove(run_id);
                    self.run_next(thread_id);
                    let _ = self.snapshots.send(Work::Ended { thread_id: thread_id.to_owned(), run_id: run_id.clone() });
                }
            }
        }
        let location = |archived: bool| if archived { "archive" } else { "active" };
        let item = if deleted {
            json!({ "kind": "thread.removed", "sequence": last, "location": location(was_archived), "threadId": thread_id })
        } else {
            if was_archived != archived {
                let removed = json!({ "kind": "thread.removed", "sequence": last, "location": location(was_archived), "threadId": thread_id });
                let _ = state.projects.changes.send(ShellItem { sequence: last, item: removed });
            }
            json!({ "kind": "thread.updated", "sequence": last, "location": location(archived), "thread": shell })
        };
        let _ = state.projects.changes.send(ShellItem { sequence: last, item });
        Ok(Written { sequence: last, projection, replayed: false })
    }

    /// Removes what a deleted thread leaves behind, once its snapshots asked for so far are done.
    pub fn clean_up(&self, thread_id: &str) {
        let _ = self.snapshots.send(Work::Deleted { thread_id: thread_id.to_owned() });
    }

    /// Removes the conversation of the deleted thread, and of deleted threads kept only for it.
    pub async fn purge(&self, state: &State, thread_id: &str) -> rusqlite::Result<()> {
        // An import may make the thread anew; it does not come between the check and the removal.
        let _guard = self.lock.lock().await;
        let store = &state.projects.store;
        for id in store.purgeable_threads(thread_id)? {
            let Some((projection, _)) = store.thread(&id)? else { continue };
            crate::attachments::store::release(state, crate::attachments::store::of_thread(&projection));
            let mut thread = projection["thread"].clone();
            (thread["title"], thread["titleRegeneration"]) = (json!(DELETED_TITLE), Value::Null);
            let rest = empty_projection(&thread, &projection["updatedAt"]);
            store.purge_thread(&id, DELETED_TITLE, &rest, &shell_row(&rest))?;
        }
        Ok(())
    }

    /// Starts the agent on a run that was just recorded.
    pub fn start(&self, state: Arc<State>, thread_id: &str, run_id: &str, text: &str) {
        let task = tokio::spawn(echo::answer(Arc::clone(&state), thread_id.to_owned(), run_id.to_owned(), text.to_owned()));
        self.running.lock().unwrap_or_else(|p| p.into_inner()).insert(run_id.to_owned(), (thread_id.to_owned(), task.abort_handle()));
    }

    /// Called by the agent task when its run has ended on its own.
    pub fn finished(&self, run_id: &str) {
        self.running.lock().unwrap_or_else(|p| p.into_inner()).remove(run_id);
    }

    /// Stops the agents answering the thread, if any. Their runs are then ended by the caller's
    /// events.
    pub fn halt(&self, thread_id: &str) {
        self.running.lock().unwrap_or_else(|p| p.into_inner()).retain(|_, (thread, task)| {
            if thread != thread_id {
                return true;
            }
            task.abort();
            false
        });
    }

    /// Runs a server stop cut off cannot go on: their agent is gone. Ends them as interrupted.
    pub async fn recover(&self, state: &State, going_on: &[Value]) -> Result<(), String> {
        let stuck = state.projects.store.threads_with_active_run().map_err(|e| format!("Thread store failed: {e}"))?;
        for projection in stuck {
            let Some(thread_id) = projection["thread"]["id"].as_str() else { continue };
            let at = now();
            // A thread that goes on takes up its queue after that.
            let goes_on = going_on.iter().any(|command| command["threadId"] == thread_id);
            self.write(state, thread_id, None, |current| {
                Ok(current.map(|p| settle_events(p, "interrupted", &at).into_iter().chain(if goes_on { Vec::new() } else { queue::hold(p, &at) }).collect()).unwrap_or_default())
            })
            .await?;
        }
        Ok(())
    }
}

/// A new thread from a `thread.create` command.
pub fn new_thread(command: &Map<String, Value>, at: &str) -> Value {
    let id = &command["threadId"];
    let mut thread = json!({
        "createdBy": command.get("createdBy").cloned().unwrap_or(json!("user")),
        "creationSource": command.get("creationSource").cloned().unwrap_or(json!("web")),
        "id": id,
        "projectId": command["projectId"],
        "title": command["title"].as_str().unwrap_or_default().trim(),
        "providerInstanceId": command["modelSelection"]["instanceId"],
        "modelSelection": command["modelSelection"],
        "runtimeMode": command["runtimeMode"],
        "interactionMode": command["interactionMode"],
        "branch": command.get("branch").cloned().unwrap_or(Value::Null),
        "worktreePath": command.get("worktreePath").cloned().unwrap_or(Value::Null),
        "activeProviderThreadId": null,
        "lineage": { "parentThreadId": null, "relationshipToParent": null, "rootThreadId": id },
        "forkedFrom": null,
        "createdAt": at,
        "updatedAt": at,
        "archivedAt": null,
        "settledOverride": null,
        "settledAt": null,
        "lastVisitedAt": null,
        "deletedAt": null,
    });
    for key in ["titleRenamed", "group", "toolOverrides", "lineage", "forkedFrom"] {
        if let Some(value) = command.get(key) {
            thread[key] = value.clone();
        }
    }
    thread
}

#[cfg(test)]
mod tests {
    use super::*;

    fn created() -> Value {
        let command = json!({
            "type": "thread.create", "commandId": "c1", "threadId": "t1", "projectId": "p1", "title": " Hello ",
            "modelSelection": { "instanceId": "echo", "model": "echo" }, "runtimeMode": "full-access",
            "interactionMode": "default", "branch": null, "worktreePath": null, "createdBy": "user", "creationSource": "web",
        });
        let at = "2026-12-22T00:00:00.000Z";
        let mut projection = Value::Null;
        apply(&mut projection, &event("thread.created", "t1", None, new_thread(command.as_object().unwrap(), at), at));
        projection
    }

    #[test]
    fn a_message_starts_a_run_shown_in_the_sidebar_until_it_ends() {
        let mut projection = created();
        let message = Message {
            message_id: "m1",
            text: "hi",
            attachments: &json!([]),
            context: None,
            created_by: "user",
            creation_source: "web",
            model_selection: &json!({ "instanceId": "echo", "model": "echo" }),
        };
        let at = "2026-12-22T00:00:01.000Z";
        for event in message_events(&projection, &message, "r1", at) {
            apply(&mut projection, &event);
        }
        assert_eq!(projection["thread"]["title"], "Hello");
        assert_eq!(projection["runs"][0]["ordinal"], 1);
        assert_eq!(projection["visibleTurnItems"][0]["item"]["type"], "user_message");
        let row = shell_row(&projection);
        assert_eq!((row["activeRunId"].as_str(), row["status"].as_str()), (Some("r1"), Some("starting")));
        assert_eq!(row["latestUserMessageAt"], at);
        assert_eq!(row["itemCount"], 1);

        for event in settle_events(&projection, "interrupted", "2026-12-22T00:00:02.000Z") {
            apply(&mut projection, &event);
        }
        let row = shell_row(&projection);
        // The row keeps the ended run's status; only a thread with no run is `idle`.
        assert_eq!((row["activeRunId"].clone(), row["status"].as_str(), row["activityRunStatus"].clone()), (Value::Null, Some("interrupted"), Value::Null));
        assert_eq!(projection["runs"][0]["status"], "interrupted");
        assert_eq!(projection["runs"].as_array().unwrap().len(), 1);
    }

    #[test]
    fn timeline_rows_follow_item_order_and_renumber() {
        let mut projection = created();
        let item = |id: &str, ordinal: u64| json!({ "id": id, "ordinal": ordinal, "type": "assistant_message" });
        for (id, ordinal) in [("b", 2), ("a", 1), ("c", 3)] {
            apply(&mut projection, &event("turn-item.updated", "t1", None, item(id, ordinal), "2026-12-22T00:00:01.000Z"));
        }
        let rows: Vec<(u64, &str)> = projection["visibleTurnItems"]
            .as_array()
            .unwrap()
            .iter()
            .map(|row| (row["position"].as_u64().unwrap(), row["sourceItemId"].as_str().unwrap()))
            .collect();
        assert_eq!(rows, [(0, "a"), (1, "b"), (2, "c")]);
        assert_eq!(next_ordinal(&projection), 4);
    }
}
