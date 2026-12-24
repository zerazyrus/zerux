//! Work an agent hands to another one. The child is a thread of its own
//! below its parent; the parent keeps a record of the task on its timeline. When the child is
//! done the record gets its result, and the parent's agent is told in a run of its own.

use std::collections::HashMap;
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde_json::{Map, Value, json};
use tokio::sync::broadcast::{self, error::RecvError};
use tokio::time::Instant;

use super::{Caller, dispatch, id_for, refusal, required, text};
use crate::threads::{ThreadChange, array, event, is_active_run, latest_run, new_id, next_ordinal, now};
use crate::vcs::git;
use crate::{State, agent, orchestration, providers};

const TITLE_CHARS: usize = 80;
const MAX_WAIT: Duration = Duration::from_secs(45);
/// What the parent is told of a result; `task_status` has all of it.
const RESULT_CHARS: usize = 20_000;
const MODELS_SHOWN: usize = 12;
const MAX_THREADS: usize = 20;
const RUNNING_NEXT: &str = "Completion wakes this thread. Do not wait on it or poll it. Continue other work, and end your turn when none is left.";

/// Whether a task `thread_id` handed on still runs: its end will wake the thread.
pub fn is_waiting(state: &State, thread_id: &str) -> bool {
    state.projects.store.delegated_tasks().is_ok_and(|tasks| tasks.iter().any(|(parent, ..)| parent == thread_id))
}

/// The tasks a call is waiting for: their end is its answer, so it wakes nobody.
#[derive(Default)]
pub struct Waits(Mutex<HashMap<String, usize>>);

struct Waiting<'a>(&'a Waits, String);

impl Waits {
    fn begin(&self, task_id: &str) -> Waiting<'_> {
        *self.lock().entry(task_id.to_owned()).or_default() += 1;
        Waiting(self, task_id.to_owned())
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, HashMap<String, usize>> {
        self.0.lock().unwrap_or_else(|p| p.into_inner())
    }
}

impl Drop for Waiting<'_> {
    fn drop(&mut self) {
        let mut waits = self.0.lock();
        if let Some(count) = waits.get_mut(&self.1) {
            *count -= 1;
            if *count == 0 {
                waits.remove(&self.1);
            }
        }
    }
}

fn load(state: &State, thread_id: &str) -> Option<Value> {
    state.projects.store.thread(thread_id).ok().flatten().map(|(projection, _)| projection)
}

fn find<'a>(projection: &'a Value, task_id: &str) -> Option<&'a Value> {
    array(projection, "subagents").iter().find(|task| task["id"] == task_id && task["origin"] == "app_owned")
}

fn is_open(record: &Value) -> bool {
    matches!(record["status"].as_str(), Some("pending" | "running" | "waiting"))
}

fn cut(text: &str, chars: usize) -> String {
    match text.char_indices().nth(chars) {
        Some((end, _)) => format!("{}…", &text[..end]),
        None => text.to_owned(),
    }
}

pub fn title_of(input: &Value, prompt: &str) -> String {
    let line = prompt.trim().lines().next().unwrap_or_default();
    cut(text(input, "title").unwrap_or(line), TITLE_CHARS)
}

/// Options as the UI keeps them, from a list or a map.
fn options(given: &Value) -> Option<Vec<Value>> {
    match given {
        Value::Array(list) => Some(list.clone()),
        Value::Object(map) => Some(map.iter().map(|(id, value)| json!({ "id": id, "value": value })).collect()),
        _ => None,
    }
}

/// The model a new thread answers with: the caller's, changed by `target`.
fn selection(state: &State, caller: &Caller, target: &Value) -> Result<Value, String> {
    // Some agents send the object as JSON text.
    let parsed = target.as_str().and_then(|text| serde_json::from_str(text).ok());
    let target = parsed.as_ref().unwrap_or(target);
    let run = caller.run_id().and_then(|id| array(&caller.projection, "runs").iter().find(|run| run["id"] == id));
    let own = run.map_or(&caller.thread()["modelSelection"], |run| &run["modelSelection"]);
    if target["environmentId"].as_str().is_some_and(|id| id != state.environment.id) {
        return Err("Zerux has no linked environments. Leave out `environmentId`.".to_owned());
    }
    let known = providers::list(state);
    let instance = match (text(target, "providerInstanceId"), text(target, "driverKind")) {
        (Some(id), _) => id,
        (None, Some(kind)) if own["instanceId"] != kind => {
            known.iter().find(|entry| entry["driver"] == kind && entry["status"] == "ready").and_then(|entry| entry["instanceId"].as_str()).ok_or_else(|| format!("No agent of kind {kind} is ready."))?
        }
        _ => own["instanceId"].as_str().unwrap_or_default(),
    };
    let entry = known.iter().find(|entry| entry["instanceId"] == instance).filter(|_| agent::enabled(state, instance)).ok_or_else(|| format!("There is no agent {instance}. See `orchestrator_capabilities`."))?;
    let same = own["instanceId"] == instance;
    let models = array(entry, "models");
    let model = match text(target, "model") {
        Some(model) if models.is_empty() || models.iter().any(|known| known["slug"] == model) || own["model"] == model => model,
        Some(model) => return Err(format!("{instance} has no model {model}. Look it up with `orchestrator_capabilities` and `search`.")),
        None if same => own["model"].as_str().unwrap_or_default(),
        None => models.iter().find(|model| model["isDefault"] == true).or(models.first()).and_then(|model| model["slug"].as_str()).ok_or_else(|| format!("{instance} lists no models; name one."))?,
    };
    let mut picked = if same && own["model"] == model { options(&own["options"]).unwrap_or_default() } else { Vec::new() };
    if let Some(given) = options(&target["options"]) {
        if given.is_empty() {
            picked.clear();
        }
        picked.retain(|old| !given.iter().any(|new| new["id"] == old["id"]));
        picked.extend(given);
    }
    let mut selection = json!({ "instanceId": instance, "model": model });
    if !picked.is_empty() {
        selection["options"] = json!(picked);
    }
    Ok(selection)
}

/// The caller's own checkout, for a thread that shares it.
pub fn same_checkout(caller: &Caller) -> Value {
    let thread = caller.thread();
    let mut strategy = match thread["worktreePath"].as_str() {
        Some(path) => json!({ "type": "existing_worktree", "worktreePath": path }),
        None => json!({ "type": "root" }),
    };
    if thread["branch"].is_string() {
        strategy["branch"] = thread["branch"].clone();
    }
    strategy
}

/// A checkout of its own, from the commit the caller is on.
async fn own_checkout(state: &State, caller: &Caller) -> Result<Value, String> {
    let cwd = agent::thread_cwd(state, &caller.projection)?;
    let head = git::run(Path::new(&cwd), &["rev-parse", "HEAD"], git::READ).await?;
    if !head.ok() {
        return Err("`isolation: 'worktree'` needs a Git repository with a commit.".to_owned());
    }
    Ok(json!({ "type": "worktree", "baseRef": head.stdout.trim(), "startFromOrigin": false }))
}

/// `delegate_task`.
pub async fn delegate(state: &Arc<State>, caller: &Caller, input: &Value) -> Result<Value, String> {
    let prompt = required(input, "task")?;
    let task_id = id_for(caller, "delegate", input);
    let wait = input["mode"] == "wait";
    if find(&caller.projection, &task_id).is_none() {
        let run_id = caller.active_run()?.to_owned();
        let selection = selection(state, caller, &input["target"])?;
        let (runtime_mode, interaction_mode) = (caller.runtime_mode(&input["runtimeMode"])?, caller.interaction_mode(&input["interactionMode"])?);
        let strategy = if input["isolation"] == "worktree" { own_checkout(state, caller).await? } else { same_checkout(caller) };
        let (child_id, title) = (new_id(), title_of(input, prompt));
        record(state, caller, &run_id, &task_id, &child_id, &title, prompt, &selection).await?;
        let root = &caller.thread()["lineage"]["rootThreadId"];
        let launch = json!({
            "commandId": format!("delegate:{task_id}"), "projectId": caller.project_id(), "threadId": child_id, "title": title,
            "modelSelection": selection, "runtimeMode": runtime_mode, "interactionMode": interaction_mode, "workspaceStrategy": strategy,
            "createdBy": "agent", "creationSource": "mcp",
            "lineage": { "parentThreadId": caller.id, "relationshipToParent": "subagent", "rootThreadId": root },
            "forkedFrom": { "type": "node", "nodeId": task_id },
            "initialMessage": { "messageId": new_id(), "text": prompt, "attachments": [] },
        });
        if let Err(error) = orchestration::launch_thread(Arc::clone(state), launch).await {
            let message = refusal(error);
            close(state, &caller.id, &task_id, "failed", Some(&message)).await?;
            return Err(message);
        }
    }
    let timed_out = if wait { wait_for(state, caller, &task_id, input).await? } else { false };
    view(state, &caller.id, &task_id, timed_out)
}

/// Waits until the task ends or needs the user. True when the time ran out first.
async fn wait_for(state: &State, caller: &Caller, task_id: &str, input: &Value) -> Result<bool, String> {
    let asked = input["timeoutMs"].as_f64().map_or(MAX_WAIT, |ms| Duration::from_millis(ms.max(0.0) as u64));
    let deadline = Instant::now() + asked.min(MAX_WAIT);
    let mut changes = state.threads.changes.subscribe();
    let _waiting = state.app_tools.tasks.begin(task_id);
    loop {
        let parent = load(state, &caller.id).ok_or("This thread was deleted.")?;
        let task = find(&parent, task_id).ok_or("The task was not found.")?;
        let child = task["childThreadId"].as_str().and_then(|id| load(state, id)).unwrap_or_default();
        if !is_open(task) || array(&child, "runtimeRequests").iter().any(|request| request["status"] == "pending") {
            return Ok(false);
        }
        let ids = [json!(caller.id), task["childThreadId"].clone()];
        loop {
            match tokio::time::timeout_at(deadline, changes.recv()).await {
                Err(_) => return Ok(true),
                Ok(Ok(change)) if !ids.iter().any(|id| *id == change.thread_id.as_str()) || !matters(&change) => {}
                Ok(Err(RecvError::Closed)) => return Err("Zerux is closing.".to_owned()),
                Ok(_) => break,
            }
        }
    }
}

/// Whether a change may end a task or make it wait for the user.
fn matters(change: &ThreadChange) -> bool {
    let payload = &change.event["payload"];
    match change.event["type"].as_str().unwrap_or_default() {
        "run.updated" => !is_active_run(payload),
        "subagent.updated" => !is_open(payload),
        "provider-thread.updated" => array(payload, "pendingBackgroundTasks").is_empty(),
        "runtime-request.updated" | "thread.deleted" => true,
        _ => false,
    }
}

/// Puts the task on the parent's timeline.
#[allow(clippy::too_many_arguments)]
async fn record(state: &State, caller: &Caller, run_id: &str, task_id: &str, child_id: &str, title: &str, prompt: &str, selection: &Value) -> Result<(), String> {
    let at = now();
    let instance = &selection["instanceId"];
    let driver = crate::instances::driver(state, instance.as_str().unwrap_or_default());
    let parent_node = format!("turn-node:{run_id}");
    let task = json!({
        "id": task_id, "threadId": caller.id, "runId": run_id, "parentNodeId": parent_node, "origin": "app_owned", "createdBy": "agent",
        "driver": driver, "providerInstanceId": instance, "providerThreadId": null, "childThreadId": child_id, "nativeTaskRef": null,
        "prompt": prompt, "title": title, "model": selection["model"], "modelSelection": selection, "status": "running", "result": null,
        "startedAt": at, "completedAt": null, "updatedAt": at,
    });
    let node = json!({
        "id": task_id, "threadId": caller.id, "runId": run_id, "parentNodeId": parent_node, "rootNodeId": parent_node, "kind": "subagent",
        "status": "running", "countsForRun": false, "providerThreadId": null, "providerTurnId": null, "nativeItemRef": null,
        "runtimeRequestId": null, "checkpointScopeId": null, "startedAt": at, "completedAt": null,
    });
    let mut item = json!({
        "id": new_id(), "threadId": caller.id, "runId": run_id, "nodeId": task_id, "providerThreadId": null, "providerTurnId": null,
        "nativeItemRef": null, "parentItemId": null, "status": "running", "title": title, "startedAt": at, "completedAt": null, "updatedAt": at,
        "type": "subagent", "subagentId": task_id, "origin": "app_owned", "driver": driver, "providerInstanceId": instance,
        "childThreadId": child_id, "prompt": prompt, "result": null,
    });
    let plan = |projection: Option<&Value>| {
        let projection = projection.ok_or("This thread was deleted.")?;
        if !array(projection, "runs").iter().any(|run| run["id"] == run_id && is_active_run(run)) {
            return Err("The turn was stopped.".to_owned());
        }
        item["ordinal"] = json!(next_ordinal(projection));
        let run = Some(run_id);
        Ok(vec![event("node.updated", &caller.id, run, node, &at), event("subagent.updated", &caller.id, run, task, &at), event("turn-item.updated", &caller.id, run, item, &at)])
    };
    state.threads.write(state, &caller.id, None, plan).await.map(drop)
}

/// Ends the parent's record of a task that is still open; false when it was not.
async fn close(state: &State, parent_id: &str, task_id: &str, status: &str, result: Option<&str>) -> Result<bool, String> {
    let at = now();
    let mut closed = false;
    let plan = |projection: Option<&Value>| {
        let Some(projection) = projection.filter(|p| p["thread"]["deletedAt"].is_null()) else { return Ok(Vec::new()) };
        let Some(task) = find(projection, task_id).filter(|task| is_open(task)) else { return Ok(Vec::new()) };
        closed = true;
        let node = array(projection, "nodes").iter().filter(|node| node["id"] == task_id).map(|node| ("node.updated", node));
        let item = array(projection, "turnItems").iter().filter(|item| item["type"] == "subagent" && item["subagentId"] == task_id).map(|item| ("turn-item.updated", item));
        let records = node.chain([("subagent.updated", task)]).chain(item);
        Ok(records
            .map(|(kind, record)| {
                let mut record = record.clone();
                record["status"] = json!(status);
                record["completedAt"] = json!(at);
                if kind != "node.updated" {
                    record["result"] = json!(result);
                    record["updatedAt"] = json!(at);
                }
                event(kind, parent_id, task["runId"].as_str(), record, &at)
            })
            .collect())
    };
    state.threads.write(state, parent_id, None, plan).await?;
    Ok(closed)
}

/// How the child ended and what it said last; None while it still has work.
fn outcome(child: &Value) -> Option<(&'static str, Option<String>)> {
    if !child["thread"]["deletedAt"].is_null() {
        return Some(("cancelled", None));
    }
    let runs = array(child, "runs");
    let waits = |run: &Value| run["status"] == "queued" && run["queueHeld"] != true;
    let works_on = |task: &Value| task["awaited"] == true || matches!(task["kind"].as_str(), Some("subagent" | "background_task"));
    let behind = array(child, "providerThreads").iter().any(|thread| array(thread, "pendingBackgroundTasks").iter().any(works_on));
    let delegated = array(child, "subagents").iter().any(|task| task["origin"] == "app_owned" && is_open(task));
    if behind || delegated || runs.iter().any(|run| is_active_run(run) || waits(run)) {
        return None;
    }
    let run = latest_run(child)?;
    let status = match run["status"].as_str() {
        Some("completed") => "completed",
        Some("failed") => "failed",
        _ => "interrupted",
    };
    let said = array(child, "messages").iter().rev().find(|message| message["role"] == "assistant" && message["runId"] == run["id"]).and_then(|message| message["text"].as_str());
    let error = array(child, "turnItems").iter().rev().find(|item| item["type"] == "error" && item["runId"] == run["id"]).and_then(|item| item["failure"]["message"].as_str());
    let result = if status == "failed" { error.or(said) } else { said };
    Some((status, result.map(str::trim).filter(|text| !text.is_empty()).map(str::to_owned)))
}

/// Ends the task of the delegated thread `child_id` once it is done, and tells its parent.
async fn settle(state: &Arc<State>, child_id: &str) {
    let Some(child) = load(state, child_id) else { return };
    let thread = &child["thread"];
    if thread["creationSource"] != "mcp" || thread["lineage"]["relationshipToParent"] != "subagent" {
        return;
    }
    let (Some(parent_id), Some(task_id)) = (thread["lineage"]["parentThreadId"].as_str(), thread["forkedFrom"]["nodeId"].as_str()) else { return };
    let Some((status, result)) = outcome(&child) else { return };
    match close(state, parent_id, task_id, status, result.as_deref()).await {
        Ok(true) if !state.app_tools.tasks.lock().contains_key(task_id) => wake(state, parent_id, task_id, child_id, status, result.as_deref()).await,
        Ok(_) => {}
        Err(error) => eprintln!("[delegate] {parent_id}: {error}"),
    }
}

/// Tells the parent's agent that its task ended. After a Stop the user has the word.
async fn wake(state: &Arc<State>, parent_id: &str, task_id: &str, child_id: &str, status: &str, result: Option<&str>) {
    let Some(parent) = load(state, parent_id) else { return };
    let thread = &parent["thread"];
    let stopped = !array(&parent, "runs").iter().any(is_active_run) && latest_run(&parent).is_some_and(|run| run["status"] == "interrupted");
    if stopped || !thread["archivedAt"].is_null() {
        return;
    }
    let title = find(&parent, task_id).and_then(|task| task["title"].as_str()).unwrap_or("Task").to_owned();
    let (outcome, verb) = match status {
        "completed" => ("completed", "finished"),
        "failed" => ("failed", "failed"),
        _ => ("cancelled", "was stopped"),
    };
    let summary = format!("Delegated task \"{title}\" {verb}");
    let body = result.map(|result| format!("\n\n{}", cut(result, RESULT_CHARS))).unwrap_or_default();
    let id = format!("delegated:{task_id}");
    let command = json!({
        "type": "message.dispatch", "commandId": id, "messageId": id, "threadId": parent_id, "attachments": [],
        "text": format!("{summary}. taskId: {task_id}{body}"), "modelSelection": thread["modelSelection"],
        "deliveryIntent": "queue", "dispatchMode": { "type": "queue_after_active" }, "createdBy": "agent", "creationSource": "mcp",
        "notification": { "source": { "kind": "delegated_task", "taskIds": [task_id], "childThreadId": child_id }, "outcome": outcome, "summary": summary },
    });
    if let Err(error) = dispatch(state, command).await {
        eprintln!("[delegate] {parent_id}: {error}");
    }
}

/// Follows every delegated thread to its end, from those the last start left open on.
pub async fn serve(state: Arc<State>, mut changes: broadcast::Receiver<ThreadChange>) {
    let sweep = async |state: &Arc<State>| match state.projects.store.delegated_tasks() {
        Ok(tasks) => {
            for (parent, task, child) in tasks {
                match load(state, &child) {
                    Some(_) => settle(state, &child).await,
                    // The app closed between the record and its thread.
                    None => drop(close(state, &parent, &task, "failed", Some("The task did not start.")).await),
                }
            }
        }
        Err(error) => eprintln!("[delegate] {error}"),
    };
    sweep(&state).await;
    loop {
        match changes.recv().await {
            Ok(change) if matters(&change) => settle(&state, &change.thread_id).await,
            Ok(_) => {}
            Err(RecvError::Lagged(_)) => sweep(&state).await,
            Err(RecvError::Closed) => return,
        }
    }
}

/// The task as its parent reads it.
fn view(state: &State, parent_id: &str, task_id: &str, timed_out: bool) -> Result<Value, String> {
    let parent = load(state, parent_id).ok_or("This thread was deleted.")?;
    let task = find(&parent, task_id).ok_or("You started no task with this `taskId`.")?;
    let child = task["childThreadId"].as_str().and_then(|id| load(state, id)).unwrap_or_default();
    let runs = array(&child, "runs");
    let ended = runs.iter().rev().find(|run| matches!(run["status"].as_str(), Some("completed" | "failed" | "interrupted" | "cancelled")));
    let open = is_open(task);
    let active = runs.iter().find(|run| is_active_run(run));
    let status = match active.and_then(|run| run["status"].as_str()) {
        _ if !open => task["status"].clone(),
        Some("starting" | "preparing") => json!("starting"),
        Some("waiting") => json!("waiting"),
        _ => json!("running"),
    };
    let pending = || array(&child, "runtimeRequests").iter().filter(|request| request["status"] == "pending");
    let approval = pending().find(|request| request["kind"] != "user_input").map(|request| json!({ "requestId": request["id"], "kind": request["kind"], "runId": active.map(|run| &run["id"]) }));
    let mut view = json!({
        "taskId": task_id, "childThreadId": task["childThreadId"], "childRunId": latest_run(&child).map(|run| &run["id"]), "status": status,
        "workState": if !open { "result_available" } else if active.is_none() && ended.is_some() { "waiting_for_children" } else { "working" },
        "providerInstanceId": task["providerInstanceId"], "model": task["model"], "summary": task["result"],
        "hasPendingQuestion": pending().any(|request| request["kind"] == "user_input"), "pendingApproval": approval, "waitTimedOut": timed_out && open,
    });
    if open {
        view["next"] = json!(RUNNING_NEXT);
    }
    Ok(view)
}

/// `task_status`.
pub fn status(state: &State, caller: &Caller, input: &Value) -> Result<Value, String> {
    view(state, &caller.id, required(input, "taskId")?, false)
}

/// `task_cancel`: the child and all it started in turn.
pub async fn cancel(state: &Arc<State>, caller: &Caller, input: &Value) -> Result<Value, String> {
    let task_id = required(input, "taskId")?;
    let task = find(&caller.projection, task_id).ok_or("You started no task with this `taskId`.")?;
    if !close(state, &caller.id, task_id, "cancelled", text(input, "reason")).await? {
        return Ok(json!({ "taskId": task_id, "status": task["status"] }));
    }
    let mut stopping = vec![task["childThreadId"].as_str().unwrap_or_default().to_owned()];
    while let Some(thread_id) = stopping.pop() {
        let Some(child) = load(state, &thread_id).filter(|child| child["thread"]["deletedAt"].is_null()) else { continue };
        for task in array(&child, "subagents").iter().filter(|task| task["origin"] == "app_owned" && is_open(task)) {
            close(state, &thread_id, task["id"].as_str().unwrap_or_default(), "cancelled", None).await?;
            stopping.extend(task["childThreadId"].as_str().map(str::to_owned));
        }
        dispatch(state, json!({ "type": "run.interrupt", "commandId": new_id(), "threadId": thread_id })).await?;
    }
    Ok(json!({ "taskId": task_id, "status": "cancelled" }))
}

/// `create_threads`: threads of the user's own, in the caller's checkout.
pub async fn create_threads(state: &Arc<State>, caller: &Caller, input: &Value) -> Result<Value, String> {
    let wanted = input["threads"].as_array().filter(|list| (1..=MAX_THREADS).contains(&list.len())).ok_or_else(|| format!("`threads` takes 1 to {MAX_THREADS} threads."))?;
    let mut launches = Vec::new();
    // All are checked before the first one starts.
    for (index, wanted) in wanted.iter().enumerate() {
        let prompt = text(wanted, "prompt");
        let title = title_of(wanted, prompt.unwrap_or("New thread"));
        let id = id_for(caller, &format!("create:{index}"), input);
        let mut launch = json!({
            "commandId": format!("create:{id}"), "projectId": caller.project_id(), "threadId": id, "title": title, "generateTitle": prompt.is_some() && text(wanted, "title").is_none(),
            "modelSelection": selection(state, caller, &wanted["target"])?, "runtimeMode": caller.runtime_mode(&wanted["runtimeMode"])?,
            "interactionMode": caller.interaction_mode(&wanted["interactionMode"])?, "workspaceStrategy": same_checkout(caller),
            "createdBy": "agent", "creationSource": "mcp",
        });
        if let Some(prompt) = prompt {
            launch["initialMessage"] = json!({ "messageId": format!("first:{id}"), "text": prompt, "attachments": [] });
        }
        launches.push(launch);
    }
    let mut created = Vec::new();
    for launch in launches {
        let done = orchestration::launch_thread(Arc::clone(state), launch.clone()).await.map_err(|error| format!("{} ({} threads were created before it.)", refusal(error), created.len()))?;
        let run = latest_run(&done["projection"]);
        created.push(json!({
            "threadId": done["threadId"], "runId": run.map(|run| &run["id"]), "status": run.map_or(json!("idle"), |run| run["status"].clone()), "title": launch["title"],
            "createdBy": "agent", "creationSource": "mcp", "providerInstanceId": launch["modelSelection"]["instanceId"], "model": launch["modelSelection"]["model"],
        }));
    }
    Ok(json!({ "threads": created }))
}

/// `orchestrator_capabilities`.
pub fn capabilities(state: &State, caller: &Caller, input: &Value) -> Value {
    let search = text(input, "search").map(str::to_lowercase);
    let own = &caller.thread()["modelSelection"];
    let shown = |model: &&Value| search.as_ref().is_none_or(|words| [&model["slug"], &model["name"]].iter().any(|name| name.as_str().is_some_and(|name| name.to_lowercase().contains(words))));
    let option = |descriptor: &Value| {
        let values: Vec<Value> = match descriptor["options"].as_array() {
            Some(options) => options.iter().map(|option| option["id"].clone()).collect(),
            None => vec![json!(true), json!(false)],
        };
        json!({ "id": descriptor["id"], "values": values })
    };
    let providers: Vec<Value> = providers::list(state)
        .iter()
        .filter(|entry| entry["status"] == "ready" && agent::enabled(state, entry["instanceId"].as_str().unwrap_or_default()))
        .map(|entry| {
            let models = array(entry, "models");
            let list: Vec<Value> = models
                .iter()
                .filter(shown)
                .take(MODELS_SHOWN)
                .map(|model| {
                    let mut row = Map::from_iter([("model".to_owned(), model["slug"].clone()), ("label".to_owned(), model["name"].clone())]);
                    let options: Vec<Value> = array(&model["capabilities"], "optionDescriptors").iter().map(option).collect();
                    if !options.is_empty() {
                        row.insert("options".into(), json!(options));
                    }
                    if model["isDefault"] == true {
                        row.insert("isDefault".into(), json!(true));
                    }
                    row.into()
                })
                .collect();
            json!({ "providerInstanceId": entry["instanceId"], "driverKind": entry["driver"], "displayName": entry["displayName"], "modelCount": models.len(), "models": list })
        })
        .collect();
    json!({
        "providers": providers, "current": { "providerInstanceId": own["instanceId"], "model": own["model"], "runtimeMode": caller.thread()["runtimeMode"], "interactionMode": caller.thread()["interactionMode"] },
    })
}
