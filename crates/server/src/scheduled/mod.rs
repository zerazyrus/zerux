//! Scheduled tasks: prompts sent to an agent at set times, or when a webhook is called. A run
//! starts a thread or posts into one through the commands the UI itself sends. Nothing runs between
//! two occurrences: the scheduler sleeps until the next one.
//!
//! Zerux has no relay, so a webhook's address works on this computer only, and no request is
//! ever delivered late.

mod hooks;
mod request;
mod schedule;
mod store;

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::process::Stdio;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use chrono::{Local, Utc};
use rusqlite::Connection;
use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};
use tokio::sync::{Notify, broadcast};
use tokio::task::AbortHandle;
use zerux_protocol::Exit;

pub use hooks::receive;
pub use request::{hex, hmac, same_secret};
use schedule::{iso_ms, parse_iso};
use store::{Pending, Task};

use crate::rpc::Reply;
use crate::threads::{array, is_active_run, new_id};
use crate::{State, agent, orchestration};

const GATE_TIMEOUT: Duration = Duration::from_secs(60);
/// The runtime's clock stops while the computer sleeps, so a wait looks at the wall clock this
/// often.
const LONGEST_SLEEP: Duration = Duration::from_secs(60);
const HELD: &str = "A previous occurrence is held in the thread queue. Resume or remove it to run this task again.";
const MISSED: &str = "Missed a scheduled run because the server was not running at that time.";
const INTERRUPTED: &str = "Run was interrupted by a server restart.";
const NOT_FOUND: &str = "Schedule task not found.";

pub struct Scheduled {
    /// The next occurrence may have changed.
    wake: Notify,
    changes: broadcast::Sender<()>,
    /// Tasks starting a run now.
    active: Mutex<HashSet<String>>,
    /// Follows the turn of each task's last run.
    watches: Mutex<HashMap<String, AbortHandle>>,
    hooks: hooks::Hooks,
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

pub fn error(message: impl Into<String>, task_id: Option<&str>) -> Value {
    let mut error = json!({ "_tag": "ScheduledTaskError", "message": message.into() });
    if let Some(id) = task_id {
        error["taskId"] = json!(id);
    }
    error
}

fn now_ms() -> i64 {
    Utc::now().timestamp_millis()
}

fn random_token() -> Result<String, String> {
    let mut bytes = [0u8; 32];
    getrandom::fill(&mut bytes).map_err(|e| format!("Could not generate webhook token: {e}"))?;
    Ok(URL_SAFE_NO_PAD.encode(bytes))
}

/// An id that is the same each time a command is sent, so that a resent launch finds its thread.
pub fn id_for(command_id: &str) -> String {
    let digest = Sha256::digest(command_id.as_bytes());
    let mut bytes = [0u8; 16];
    bytes.copy_from_slice(&digest[..16]);
    uuid::Builder::from_random_bytes(bytes).into_uuid().to_string()
}

fn next_run(task: &Task, from: i64, due: Option<i64>) -> Option<String> {
    if !task.enabled { None } else { schedule::next(&task.schedule, from, due, &Local).and_then(iso_ms) }
}

/// The next run after one that started at `started`. A one-time task counts from that start, so
/// running it by hand before its time does not use it up. The others never count from before
/// it, so a clock set back does not bring the same occurrence again.
fn next_after_run(task: &Task, started: i64, now: i64, due: Option<i64>) -> Option<String> {
    next_run(task, if task.schedule["type"] == "once" { started } else { started.max(now) }, due)
}

enum Trigger {
    /// The occurrence it runs for.
    Scheduled(i64),
    Manual,
    Webhook { delivery: String, prompt: String, task_created_at: String },
}

struct Ran {
    task: Option<Task>,
    /// Whether the agent got the prompt; None when the run was skipped.
    sent: Option<bool>,
}

/// Holds a task while it starts a run.
struct Busy<'a> {
    scheduled: &'a Scheduled,
    id: &'a str,
}

impl Drop for Busy<'_> {
    fn drop(&mut self) {
        lock(&self.scheduled.active).remove(self.id);
        self.scheduled.wake.notify_one();
    }
}

impl Scheduled {
    pub fn new() -> Scheduled {
        Scheduled {
            wake: Notify::new(),
            changes: broadcast::channel(1).0,
            active: Mutex::default(),
            watches: Mutex::default(),
            hooks: hooks::Hooks::default(),
        }
    }

    fn changed(&self) {
        self.wake.notify_one();
        let _ = self.changes.send(());
    }

    fn reserve<'a>(&'a self, id: &'a str) -> Option<Busy<'a>> {
        lock(&self.active).insert(id.to_owned()).then_some(Busy { scheduled: self, id })
    }

    fn forget(&self, id: &str) {
        self.hooks.forget(id);
        if let Some(watch) = lock(&self.watches).remove(id) {
            watch.abort();
        }
    }

    /// The thread was deleted, and with it the tasks that post into it.
    pub fn thread_deleted(&self, state: &State, thread_id: &str) {
        let deleted = db(state, |conn| {
            let ids = store::bound_to(conn, thread_id)?;
            ids.iter().try_for_each(|id| store::delete(conn, id)).map(|()| ids)
        });
        match deleted {
            Ok(ids) if !ids.is_empty() => {
                ids.iter().for_each(|id| self.forget(id));
                self.changed();
            }
            Ok(_) => {}
            Err(error) => eprintln!("[scheduled] {thread_id}: {error}"),
        }
    }
}

fn db<T>(state: &State, work: impl FnOnce(&mut Connection) -> rusqlite::Result<T>) -> Result<T, String> {
    state.projects.store.with(work).map_err(|e| format!("Schedule store failed: {e}"))
}

fn projection(state: &State, thread_id: &str) -> Option<Value> {
    state.projects.store.thread(thread_id).ok().flatten().map(|(projection, _)| projection).filter(|p| p["thread"]["deletedAt"].is_null())
}

fn list(state: &State) -> Result<Value, String> {
    let tasks = db(state, |conn| store::all(conn))?;
    let mut list = json!({ "tasks": tasks.iter().map(Task::wire).collect::<Vec<_>>() });
    if let Ok(zone) = iana_time_zone::get_timezone() {
        list["timeZone"] = json!(zone);
    }
    Ok(list)
}

/// Every task as the UI reads it.
pub fn tasks(state: &State) -> Result<Vec<Value>, String> {
    Ok(db(state, |conn| store::all(conn))?.iter().map(Task::wire).collect())
}

pub fn save(state: &State, input: &Value) -> Result<Value, String> {
    upsert(state, input).map(|task| task.wire())
}

pub fn delete(state: &State, id: &str) -> Result<(), String> {
    db(state, |conn| store::delete(conn, id))?;
    state.scheduled.forget(id);
    state.scheduled.changed();
    Ok(())
}

pub async fn start_run(state: &Arc<State>, id: &str) -> Result<Value, String> {
    run_now(state, id).await.map(|task| task.wire())
}

/// The `scheduledTasks.*` methods.
pub async fn command(state: &Arc<State>, tag: &str, payload: &Value, reply: &Reply) -> Exit {
    let id = payload["id"].as_str().unwrap_or_default();
    let result = match tag {
        "scheduledTasks.subscribe" => return subscribe(state, reply).await,
        "scheduledTasks.upsert" => upsert(state, payload).map(|task| json!({ "task": task.wire() })),
        "scheduledTasks.setEnabled" => set_enabled(state, id, payload["enabled"] == true).map(|task| json!({ "task": task.wire() })),
        "scheduledTasks.delete" => delete(state, id).map(|()| json!({ "id": id })),
        "scheduledTasks.runNow" => run_now(state, id).await.map(|task| json!({ "task": task.wire() })),
        "scheduledTasks.rotateWebhookToken" => rotate_token(state, id).map(|task| json!({ "task": task.wire() })),
        "scheduledTasks.listWebhookDeliveries" => db(state, |conn| store::deliveries(conn, id)).map(|mut all| {
            all.retain(|delivery| shown(payload, delivery));
            json!({ "deliveries": all })
        }),
        "scheduledTasks.getWebhookDelivery" => db(state, |conn| store::delivery(conn, id, payload["deliveryId"].as_str().unwrap_or_default()))
            .and_then(|found| found.filter(|delivery| shown(payload, delivery)).ok_or_else(|| "Webhook delivery not found.".to_owned()))
            .map(|delivery| json!({ "delivery": delivery })),
        _ => return Exit::die(format!("Unknown request tag: {tag}")),
    };
    match result {
        Ok(value) => Exit::Success { value },
        Err(message) => Exit::fail(error(message, Some(id).filter(|id| !id.is_empty()))),
    }
}

/// A client that does not say it takes any outcome fails on ones added later.
fn shown(payload: &Value, delivery: &Value) -> bool {
    payload["acceptAnyOutcome"] == true || matches!(delivery["outcome"].as_str(), Some("accepted" | "dispatch_failed" | "rejected_signature" | "disabled" | "rate_limited" | "expired"))
}

async fn subscribe(state: &State, reply: &Reply) -> Exit {
    let mut changes = state.scheduled.changes.subscribe();
    loop {
        match list(state) {
            Ok(list) => reply.chunk(vec![list]).await,
            Err(message) => return Exit::fail(error(message, None)),
        }
        // Behind by more than one change is still one new list.
        if let Err(broadcast::error::RecvError::Closed) = changes.recv().await {
            return std::future::pending().await;
        }
    }
}

fn require_text(payload: &Value, key: &str, what: &str) -> Result<String, String> {
    payload[key].as_str().map(str::trim).filter(|text| !text.is_empty()).map(str::to_owned).ok_or_else(|| format!("The task has no {what}."))
}

fn require_thread(state: &State, thread_id: &str, project_id: &str) -> Result<(), String> {
    let thread = projection(state, thread_id).ok_or("That thread no longer exists.")?;
    if !thread["thread"]["archivedAt"].is_null() {
        return Err("That thread is archived. Unarchive it or pick another destination.".to_owned());
    }
    if thread["thread"]["projectId"] != project_id {
        return Err("That thread belongs to a different project.".to_owned());
    }
    Ok(())
}

/// An enabled one-time task whose time has passed would never run.
fn require_future(task: &Task, now: i64) -> Result<(), String> {
    if task.enabled && task.schedule["type"] == "once" && next_run(task, now, None).is_none() {
        return Err("The run time has passed. Pick a time in the future.".to_owned());
    }
    Ok(())
}

fn upsert(state: &State, input: &Value) -> Result<Task, String> {
    let text = |key: &str| input[key].as_str().map(str::to_owned);
    let id = text("id").unwrap_or_else(|| format!("scheduled-task:{}", text("commandId").unwrap_or_else(new_id)));
    let project_id = require_text(input, "projectId", "project")?;
    let stored = db(state, |conn| store::find(conn, &id))?;
    if stored.is_none() && input["requireExisting"] == true {
        return Err(NOT_FOUND.to_owned());
    }
    let known = stored.as_ref();
    // An unchanged destination is not checked: it may be archived by now.
    let chosen = text("threadId").filter(|thread| known.and_then(|task| task.thread_id.as_ref()) != Some(thread));
    let given_mode = text("threadMode");
    if let Some(thread) = chosen.as_ref().filter(|_| given_mode.as_deref() != Some("new_thread")) {
        require_thread(state, thread, &project_id)?;
    }
    // A client may send a thread without a mode; binding one continues it.
    let stored_mode = known.map_or("new_thread", |task| task.thread_mode.as_str());
    let thread_mode = given_mode.unwrap_or_else(|| if stored_mode == "new_thread" && input["threadId"].is_string() { "continue" } else { stored_mode }.to_owned());
    let kept = known.and_then(|task| task.thread_id.clone()).filter(|_| input["unbindThread"] != true || input["threadId"].is_string());
    // A thread belongs to its project, so a task moved to another gets a new one.
    let moved = known.is_some_and(|task| task.project_id != project_id);
    let thread_id = chosen.or(kept.filter(|_| !moved)).filter(|_| thread_mode != "new_thread");

    let at = now_ms();
    let empty = Value::Null;
    let stored_schedule = known.map_or(&empty, |task| &task.schedule);
    let webhook = input["schedule"]["type"] == "webhook";
    let schedule = if webhook { request::checked_schedule(&input["schedule"], stored_schedule)? } else { schedule::checked(&input["schedule"])? };
    let (mut token, mut secret) = (None, None);
    if webhook {
        token = Some(known.and_then(|task| task.token.clone()).map_or_else(random_token, Ok)?);
        let signature = &input["schedule"]["signature"];
        if !signature.is_null() {
            let stored_secret = known.and_then(|task| task.secret.clone());
            secret = match signature["secretRef"].as_str() {
                // A replayed save has used the reference up; it keeps what the first one stored.
                Some(reference) => match state.secret_requests.consume(reference, &project_id) {
                    Ok(value) => Some(value),
                    Err(_) if input["commandId"].is_string() && stored_secret.is_some() => stored_secret,
                    Err(message) => return Err(message),
                },
                None => signature["secret"].as_str().map(str::trim).filter(|secret| !secret.is_empty()).map(str::to_owned).or(stored_secret),
            };
            if secret.is_none() {
                return Err("A webhook signature check needs a signing secret.".to_owned());
            }
        }
    }
    let now = iso_ms(at).unwrap_or_default();
    let mut task = Task {
        id: id.clone(),
        title: require_text(input, "title", "title")?,
        prompt: require_text(input, "prompt", "prompt")?,
        enabled: input["enabled"] == true,
        schedule,
        project_id,
        thread_id,
        thread_mode,
        send_mode: text("sendMode").or(known.map(|task| task.send_mode.clone())).unwrap_or_else(|| "queue".to_owned()),
        workspace_strategy: input["workspaceStrategy"].clone(),
        model_selection: input["modelSelection"].clone(),
        runtime_mode: require_text(input, "runtimeMode", "runtime mode")?,
        interaction_mode: require_text(input, "interactionMode", "interaction mode")?,
        created_by: known.map(|task| task.created_by.clone()).or(text("createdBy")).unwrap_or_else(|| "user".to_owned()),
        creation_source: text("creationSource").unwrap_or_else(|| "web".to_owned()),
        created_at: known.map_or_else(|| now.clone(), |task| task.created_at.clone()),
        updated_at: now,
        next_run_at: None,
        last_run_at: None,
        last_run_status: "never".to_owned(),
        last_run_error: None,
        last_run_queued: false,
        run_count: 0,
        gate_script: match &input["gateScript"] {
            Value::String(script) => Some(script.trim().to_owned()).filter(|script| !script.is_empty()),
            Value::Null if input.get("gateScript").is_some() => None,
            _ => known.and_then(|task| task.gate_script.clone()),
        },
        token,
        secret,
        pending: None,
        delivery: None,
    };
    let saved = db(state, |conn| {
        let tx = conn.transaction()?;
        // Read again: a run may have started or ended since, and it wrote its own fields.
        if let Some(current) = store::find(&tx, &id)? {
            if known.is_some_and(|known| known.enabled == task.enabled) {
                task.enabled = current.enabled;
            }
            // Only a new schedule restarts the clock; a new title leaves a due run due.
            task.next_run_at = if current.enabled == task.enabled && schedule::same(&current.schedule, &task.schedule) { current.next_run_at } else { next_run(&task, at, None) };
            task.last_run_at = current.last_run_at;
            task.last_run_status = current.last_run_status;
            task.last_run_error = current.last_run_error;
            task.last_run_queued = current.last_run_queued;
            task.run_count = current.run_count;
            task.pending = current.pending;
            task.delivery = current.delivery;
        } else {
            task.next_run_at = next_run(&task, at, None);
        }
        let spent = known.is_some_and(|known| known.enabled == task.enabled && schedule::same(&known.schedule, &task.schedule));
        if let Err(message) = require_future(&task, at) {
            if !spent {
                return Ok(Err(message));
            }
        }
        store::save(&tx, &task)?;
        tx.commit()?;
        Ok(Ok(task))
    })??;
    state.scheduled.changed();
    Ok(saved)
}

fn set_enabled(state: &State, id: &str, enabled: bool) -> Result<Task, String> {
    let task = db(state, |conn| store::find(conn, id))?.ok_or(NOT_FOUND)?;
    if task.enabled == enabled {
        return Ok(task);
    }
    let at = now_ms();
    require_future(&Task { enabled, ..task }, at)?;
    let task = db(state, |conn| {
        store::update(conn, id, |task| {
            task.enabled = enabled;
            task.next_run_at = next_run(task, at, None);
            task.updated_at = iso_ms(at).unwrap_or_default();
            true
        })
    })?
    .ok_or(NOT_FOUND)?;
    state.scheduled.changed();
    Ok(task)
}

fn rotate_token(state: &State, id: &str) -> Result<Task, String> {
    let task = db(state, |conn| store::find(conn, id))?.ok_or(NOT_FOUND)?;
    if !task.is_webhook() {
        return Err("Only webhook tasks have a URL token.".to_owned());
    }
    let token = random_token()?;
    let rotated = db(state, |conn| {
        store::update(conn, id, |current| {
            current.token = Some(token);
            current.updated_at = iso_ms(now_ms()).unwrap_or_default();
            current.created_at == task.created_at && current.is_webhook()
        })
    })?;
    state.scheduled.changed();
    rotated.ok_or_else(|| "Schedule task was deleted or replaced.".to_owned())
}

async fn run_now(state: &Arc<State>, id: &str) -> Result<Task, String> {
    let task = db(state, |conn| store::find(conn, id))?.ok_or(NOT_FOUND)?;
    if task.is_webhook() {
        return Err("Webhook tasks run when their URL receives a request.".to_owned());
    }
    // On a task of its own: a client that leaves does not cut the run short.
    let (state, id) = (Arc::clone(state), id.to_owned());
    let ran = tokio::spawn(async move { run(&state, &id, Trigger::Manual).await }).await.map_err(|e| format!("Could not run schedule task: {e}"))??;
    ran.task.ok_or_else(|| NOT_FOUND.to_owned())
}

/// Moves a task on to its next occurrence without running it, unless it changed meanwhile.
fn skip(state: &State, seen: &Task, now: i64, why: Option<&str>) -> Result<Ran, String> {
    let moved = db(state, |conn| {
        store::update(conn, &seen.id, |task| {
            if task.updated_at != seen.updated_at || task.next_run_at != seen.next_run_at || task.last_run_at != seen.last_run_at {
                return false;
            }
            task.next_run_at = next_run(task, now, task.next_run_at.as_deref().and_then(parse_iso));
            task.updated_at = iso_ms(now).unwrap_or_default();
            if let Some(why) = why {
                task.last_run_status = "failed".to_owned();
                task.last_run_error = Some(why.to_owned());
            }
            true
        })
    })?;
    if moved.is_some() {
        state.scheduled.changed();
    }
    Ok(Ran { task: moved, sent: None })
}

enum Waiting {
    Held,
    /// This run has not reached the agent.
    Queued { run_id: String, slash: bool },
}

/// The task's last message, when it still waits in the thread's queue.
fn waiting(projection: &Value, task_id: &str) -> Option<Waiting> {
    let message = |run: &Value| array(projection, "messages").iter().find(|m| m["id"] == run["userMessageId"] && m["scheduledTaskId"] == task_id);
    let queued: Vec<(&Value, &Value)> = crate::queue::queued(projection).into_iter().filter_map(|run| Some((run, message(run)?))).collect();
    if queued.iter().any(|(run, _)| run["queueHeld"] == true) {
        return Some(Waiting::Held);
    }
    let (run, message) = queued.first()?;
    Some(Waiting::Queued { run_id: run["id"].as_str()?.to_owned(), slash: agent::is_slash_command(message["text"].as_str().unwrap_or_default()) })
}

/// Whether the message was sent into a running turn that has not read it.
fn unread(projection: &Value, message_id: &str) -> bool {
    array(projection, "turnItems").iter().any(|item| item["type"] == "user_message" && item["messageId"] == message_id && item["status"] == "pending")
}

/// Sends a waiting message into the turn that is running; false when it cannot join.
async fn steer(state: &Arc<State>, projection: &Value, thread_id: &str, run_id: &str) -> bool {
    let Some(active) = array(projection, "runs").iter().find(|run| is_active_run(run)) else { return false };
    let command = json!({
        "type": "queued-message.promote-to-steer", "commandId": format!("scheduled-task-steer-queued:{}", new_id()),
        "threadId": thread_id, "queuedRunId": run_id, "targetRunId": active["id"],
    });
    orchestration::dispatch_command(Arc::clone(state), command).await.is_ok()
}

/// The folder a task's gate script runs in: its thread's or worktree's, else the project's.
fn gate_folder(state: &State, task: &Task) -> Result<PathBuf, String> {
    let root = |project_id: &str| state.projects.store.project(project_id).ok().flatten().filter(|p| p.deleted_at.is_none()).map(|p| p.workspace_root);
    let (project_id, worktree) = match &task.thread_id {
        Some(thread_id) => {
            let thread = projection(state, thread_id).ok_or("Could not find the thread for the gate script.")?["thread"].take();
            (thread["projectId"].as_str().unwrap_or_default().to_owned(), thread["worktreePath"].as_str().map(PathBuf::from))
        }
        None => (task.project_id.clone(), Some(&task.workspace_strategy).filter(|s| s["type"] == "existing_worktree").and_then(|s| s["worktreePath"].as_str()).map(PathBuf::from)),
    };
    let root = root(&project_id).map(PathBuf::from);
    // Storage cleanup removes a thread's worktree; its next run makes it again.
    worktree.filter(|path| path.is_dir() || root.is_none()).or(root).ok_or_else(|| "Could not find the project folder for the gate script.".to_owned())
}

/// Whether the task's script lets this occurrence run: it does when it exits with 0.
async fn gate(state: &State, task: &Task, script: &str) -> Result<bool, String> {
    let folder = gate_folder(state, task)?;
    let mut command = tokio::process::Command::new("/bin/sh");
    command.args(["-c", script]).current_dir(folder).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).kill_on_drop(true).process_group(0);
    if let Some(path) = agent::login_path().await {
        command.env("PATH", path);
    }
    let mut child = command.spawn().map_err(|e| format!("Gate script could not run: {e}"))?;
    let group = child.id();
    match tokio::time::timeout(GATE_TIMEOUT, child.wait()).await {
        Ok(Ok(status)) => Ok(status.success()),
        Ok(Err(e)) => Err(format!("Gate script could not run: {e}")),
        Err(_) => {
            // The script's own children too.
            if let Some(group) = group {
                crate::process::signal_group(group, libc::SIGKILL);
            }
            Err("Gate script timed out after 60 seconds.".to_owned())
        }
    }
}

/// Sends the prompt as the UI would: a new thread, or a message on the task's own. Returns the
/// thread and whether the message waits in its queue.
async fn send(state: &Arc<State>, task: &Task, command_id: &str, message_id: &str, prompt: &str) -> Result<(String, bool), String> {
    let message = |error: Value| error["message"].as_str().unwrap_or("The run failed to start.").to_owned();
    let Some(thread_id) = &task.thread_id else {
        let launch = json!({
            "commandId": command_id, "threadId": id_for(command_id), "projectId": task.project_id, "title": task.title, "titleRenamed": true,
            "modelSelection": task.model_selection, "runtimeMode": task.runtime_mode, "interactionMode": task.interaction_mode, "workspaceStrategy": task.workspace_strategy,
            "initialMessage": { "messageId": message_id, "scheduledTaskId": task.id, "text": prompt, "attachments": [] },
            "createdBy": task.created_by, "creationSource": task.creation_source,
        });
        let launched = orchestration::launch_thread(Arc::clone(state), launch).await.map_err(message)?;
        return Ok((launched["threadId"].as_str().unwrap_or_default().to_owned(), false));
    };
    let mut command = json!({
        "type": "message.dispatch", "commandId": command_id, "threadId": thread_id, "messageId": message_id, "scheduledTaskId": task.id, "text": prompt, "attachments": [],
        "dispatchMode": { "type": "queue_after_active" }, "createdBy": task.created_by, "creationSource": task.creation_source,
    });
    match task.thread_mode.as_str() {
        // A new conversation has no turn to join.
        "fresh_session" => command["freshContext"] = json!(true),
        _ if task.send_mode == "auto" => command["deliveryIntent"] = json!("auto"),
        _ => {}
    }
    orchestration::dispatch_command(Arc::clone(state), command).await.map_err(message)?;
    let queued = projection(state, thread_id).is_some_and(|p| run_of(&p, message_id).is_some_and(|run| run["status"] == "queued"));
    Ok((thread_id.clone(), queued))
}

/// The run that answers the message, whichever it is by now.
fn run_of<'a>(projection: &'a Value, message_id: &str) -> Option<&'a Value> {
    let message = array(projection, "messages").iter().find(|m| m["id"] == message_id)?;
    array(projection, "runs").iter().find(|run| run["id"] == message["runId"])
}

/// Runs the task once, for `trigger`.
async fn run(state: &Arc<State>, id: &str, trigger: Trigger) -> Result<Ran, String> {
    let Some(_busy) = state.scheduled.reserve(id) else {
        return if matches!(trigger, Trigger::Scheduled(_)) { Ok(Ran { task: None, sent: None }) } else { Err("Schedule task is already running.".to_owned()) };
    };
    let started = now_ms();
    let load = || db(state, |conn| store::find(conn, id));
    let Some(task) = load()? else {
        return if matches!(trigger, Trigger::Webhook { .. }) { Err("The task was deleted before this delivery ran.".to_owned()) } else { Ok(Ran { task: None, sent: None }) };
    };
    if let Trigger::Scheduled(slot) = trigger {
        let due = task.next_run_at.as_deref().and_then(parse_iso);
        if !task.enabled || due.is_none_or(|due| due > started) || slot > started {
            return Ok(Ran { task: Some(task), sent: None });
        }
        // A thread that stays busy would collect one copy of the prompt per occurrence.
        let thread = task.thread_id.as_deref().filter(|_| task.schedule["type"] != "once").and_then(|thread| Some((thread, projection(state, thread)?)));
        if let Some((thread_id, projection)) = thread {
            let joins = task.thread_mode == "continue" && task.send_mode == "auto";
            if joins && task.pending.as_ref().is_some_and(|pending| unread(&projection, &pending.message_id)) {
                return skip(state, &task, started, None);
            }
            match waiting(&projection, id) {
                Some(Waiting::Held) => return skip(state, &task, started, Some(HELD)),
                Some(Waiting::Queued { run_id, slash }) => {
                    // A steering task sends the copy that waits instead of adding another.
                    if joins && !slash {
                        steer(state, &projection, thread_id, &run_id).await;
                    }
                    return skip(state, &task, started, None);
                }
                None => {}
            }
        }
        if let Some(script) = &task.gate_script {
            match gate(state, &task, script).await {
                Ok(true) => {}
                Ok(false) => return skip(state, &task, started.max(now_ms()), None),
                Err(why) => return skip(state, &task, started.max(now_ms()), Some(&why)),
            }
            // A pause or edit while the script ran wins.
            let current = load()?;
            if current.as_ref().is_none_or(|current| current.updated_at != task.updated_at) {
                return Ok(Ran { task: current, sent: None });
            }
        }
    }
    if let Trigger::Webhook { task_created_at, .. } = &trigger {
        let refused = if task.created_at != *task_created_at {
            Some("The task was replaced before this delivery ran.")
        } else if !task.is_webhook() {
            Some("The task's trigger changed before this delivery ran.")
        } else if !task.enabled {
            Some("The task was paused before this delivery ran.")
        } else {
            None
        };
        if let Some(reason) = refused {
            return Err(reason.to_owned());
        }
    }

    let started_at = iso_ms(started).unwrap_or_default();
    let (fire_key, prompt) = match &trigger {
        Trigger::Scheduled(_) => (format!("{id}:{started}:scheduled"), task.prompt.clone()),
        Trigger::Manual => (format!("{id}:{started}:manual"), task.prompt.clone()),
        Trigger::Webhook { delivery, prompt, .. } => (format!("{id}:webhook:{delivery}"), prompt.clone()),
    };
    let marked = db(state, |conn| {
        store::update(conn, id, |task| {
            task.updated_at = started_at.clone();
            task.last_run_at = Some(started_at.clone());
            task.last_run_status = "running".to_owned();
            task.last_run_error = None;
            task.last_run_queued = false;
            task.pending = None;
            task.delivery = if let Trigger::Webhook { delivery, .. } = &trigger { Some(delivery.clone()) } else { None };
            true
        })
    })?;
    if marked.is_none() {
        return Err(NOT_FOUND.to_owned());
    }
    state.scheduled.changed();

    let message_id = format!("scheduled-task-message:{fire_key}");
    let sent = send(state, &task, &format!("scheduled-task:{fire_key}"), &message_id, &prompt).await;
    let ended = now_ms();
    let bound = sent.as_ref().ok().map(|(thread_id, _)| thread_id.clone()).filter(|thread_id| task.thread_id.is_none() && projection(state, thread_id).is_some());
    let recorded = db(state, |conn| {
        store::update(conn, id, |current| {
            // Deleted and made again meanwhile: not this run's.
            if !current.running() || current.last_run_at.as_ref() != Some(&started_at) {
                return false;
            }
            if current.thread_id.is_none() && current.thread_mode != "new_thread" && current.project_id == task.project_id {
                current.thread_id = bound.clone();
            }
            // A run by hand starts the interval anew, unless an edit just set its next run.
            let keeps = matches!(trigger, Trigger::Scheduled(_)) || !schedule::same(&task.schedule, &current.schedule);
            let due = current.next_run_at.as_deref().and_then(parse_iso).filter(|_| keeps);
            current.next_run_at = next_after_run(current, started, ended, due);
            current.updated_at = iso_ms(ended).unwrap_or_default();
            current.run_count += 1;
            match &sent {
                Ok((thread_id, queued)) => {
                    current.last_run_status = "succeeded".to_owned();
                    current.last_run_queued = *queued;
                    current.pending = Some(Pending { thread_id: thread_id.clone(), message_id: message_id.clone() });
                }
                Err(message) => {
                    current.last_run_status = "failed".to_owned();
                    current.last_run_error = Some(message.clone());
                }
            }
            true
        })
    })?;
    if let Some(Pending { thread_id, message_id }) = recorded.as_ref().and_then(|task| task.pending.clone()) {
        watch(state, id, thread_id, message_id);
    }
    state.scheduled.changed();
    let task = if recorded.is_some() { recorded } else { load()? };
    Ok(Ran { task, sent: Some(sent.is_ok()) })
}

/// Follows the turn of the task's last run to its end; a newer run takes its place.
fn watch(state: &Arc<State>, id: &str, thread_id: String, message_id: String) {
    let (state_, id_) = (Arc::clone(state), id.to_owned());
    let task = tokio::spawn(async move {
        if let Err(error) = follow(&state_, &id_, &thread_id, &message_id).await {
            eprintln!("[scheduled] {id_}: {error}");
        }
    });
    if let Some(before) = lock(&state.scheduled.watches).insert(id.to_owned(), task.abort_handle()) {
        before.abort();
    }
}

async fn follow(state: &State, id: &str, thread_id: &str, message_id: &str) -> Result<(), String> {
    let mut events = state.threads.changes.subscribe();
    let ours = |task: &Task| task.pending.as_ref().is_some_and(|pending| pending.message_id == message_id);
    loop {
        let projection = projection(state, thread_id);
        let run = projection.as_ref().and_then(|p| run_of(p, message_id));
        let status = run.and_then(|run| run["status"].as_str());
        let ended = !status.is_some_and(|status| matches!(status, "queued" | "preparing" | "starting" | "running" | "waiting"));
        // The message was sent into a turn that ended before the agent read it.
        let dropped = projection.as_ref().is_some_and(|p| unread(p, message_id));
        let failure = match status {
            Some("completed") if dropped => Some("The turn ended without reading this prompt.".to_owned()),
            Some(status) if ended && status != "completed" => {
                let failed = |item: &&Value| item["runId"] == *run.map_or(&Value::Null, |run| &run["id"]) && item["type"] == "error" && item["status"] == "failed";
                let told = projection.iter().flat_map(|p| array(p, "turnItems")).rev().find(failed).and_then(|item| item["failure"]["message"].as_str());
                let plain = match status {
                    "interrupted" => "The run was stopped.",
                    "cancelled" => "The run was cancelled.",
                    "rolled_back" => "The run was rolled back.",
                    _ => "The run failed.",
                };
                Some(told.unwrap_or(plain).to_owned())
            }
            _ => None,
        };
        let mut spent = false;
        let mut current = true;
        let changed = db(state, |conn| {
            let changed = store::update(conn, id, |task| {
                current = ours(task);
                if !current {
                    return false;
                }
                let queued = status == Some("queued");
                let was = (task.last_run_queued, task.last_run_error.clone());
                task.last_run_queued = queued;
                if !queued && task.last_run_error.as_deref() == Some(HELD) {
                    task.last_run_status = "succeeded".to_owned();
                    task.last_run_error = None;
                }
                if ended {
                    task.pending = None;
                    if let Some(message) = failure.filter(|_| task.last_run_status == "succeeded") {
                        task.last_run_status = "failed".to_owned();
                        task.last_run_error = Some(message);
                    } else {
                        let time = task.schedule["runAt"].as_str().and_then(parse_iso);
                        spent = status == Some("completed")
                            && task.schedule["type"] == "once"
                            && task.next_run_at.is_none()
                            && task.last_run_status == "succeeded"
                            && time.is_some_and(|time| task.last_run_at.as_deref().and_then(parse_iso).is_some_and(|started| started >= time));
                    }
                }
                ended || was != (task.last_run_queued, task.last_run_error.clone())
            })?;
            // A one-time task that has run is done; its thread stays.
            if spent {
                store::delete(conn, id)?;
            }
            Ok(changed.is_some())
        })?;
        if changed {
            state.scheduled.changed();
        }
        if ended || !current {
            return Ok(());
        }
        loop {
            match events.recv().await {
                Ok(change) if change.thread_id != thread_id => {}
                Ok(change) => {
                    let kind = change.event["type"].as_str().unwrap_or_default();
                    if kind.starts_with("run.") || kind == "thread.deleted" || (kind == "message.updated" && change.event["payload"]["id"] == message_id) {
                        break;
                    }
                }
                Err(broadcast::error::RecvError::Lagged(_)) => break,
                Err(broadcast::error::RecvError::Closed) => return Ok(()),
            }
        }
    }
}

/// Ends the runs a server stop cut off. One whose prompt was never sent runs again when it is
/// still on time; else the task goes on to its next occurrence.
fn recover(state: &State) -> Result<(), String> {
    let now = now_ms();
    for task in db(state, |conn| store::all(conn))?.into_iter().filter(Task::running) {
        let started = task.last_run_at.as_deref().and_then(parse_iso).unwrap_or(now);
        let from = now.max(started);
        let due = task.next_run_at.as_deref().and_then(parse_iso);
        let accepted = |trigger: &str| {
            let command = format!("scheduled-task:{}:{started}:{trigger}", task.id);
            state.projects.store.thread_receipt(&command).ok().flatten().is_some_and(|receipt| receipt.outcome.is_ok())
        };
        let (scheduled, manual) = (accepted("scheduled"), accepted("manual"));
        let slot = schedule::current_slot(&task.schedule, from, &Local);
        let unsent = match task.schedule["type"].as_str() {
            _ if !task.enabled || scheduled || manual => None,
            Some("once") => due.filter(|_| next_after_run(&task, started, from, None).is_none()),
            Some("fixed_time") => slot.filter(|slot| due.is_some_and(|due| due <= *slot)),
            _ => due.filter(|due| *due <= started),
        };
        let next = match unsent {
            Some(slot) => iso_ms(slot),
            None => next_after_run(&task, started, from, due.filter(|_| scheduled)),
        };
        db(state, |conn| {
            // A coalesced request is sent again with the same ids, and counted then.
            let again = task.delivery.as_ref().map_or(Ok(false), |delivery| store::has_window(conn, delivery))?;
            store::update(conn, &task.id, |task| {
                task.last_run_status = "failed".to_owned();
                task.last_run_error = Some(INTERRUPTED.to_owned());
                task.next_run_at = next;
                task.updated_at = iso_ms(now).unwrap_or_default();
                task.run_count += u64::from(unsent.is_none() && !again);
                true
            })
        })?;
    }
    Ok(())
}

/// Called once as the server starts, after the threads' own runs were settled.
pub fn start(state: &Arc<State>) -> Result<(), String> {
    db(state, |conn| conn.execute_batch(store::TABLES))?;
    recover(state)?;
    for task in db(state, |conn| store::all(conn))? {
        if let Some(Pending { thread_id, message_id }) = task.pending {
            watch(state, &task.id, thread_id, message_id);
        }
    }
    tokio::spawn(serve(Arc::clone(state)));
    Ok(())
}

/// Starts each run when it is due, for as long as the server runs.
async fn serve(state: Arc<State>) {
    loop {
        let (mut runs, mut windows) = db(&state, |conn| store::due(conn)).unwrap_or_else(|error| {
            eprintln!("[scheduled] {error}");
            Default::default()
        });
        // Each wakes the scheduler again when it is through.
        runs.retain(|(id, _)| !lock(&state.scheduled.active).contains(id));
        windows.retain(|(id, _)| !state.scheduled.hooks.draining(id));
        let next = runs.iter().chain(&windows).map(|(_, due)| *due).min();
        let Some(next) = next else {
            state.scheduled.wake.notified().await;
            continue;
        };
        let left = next - now_ms();
        if left > 0 {
            let nap = Duration::from_millis(left as u64).min(LONGEST_SLEEP);
            let _ = tokio::time::timeout(nap, state.scheduled.wake.notified()).await;
            continue;
        }
        let now = now_ms();
        for (id, due) in runs.into_iter().filter(|(_, due)| *due <= now) {
            let state = Arc::clone(&state);
            // Not waited for: one that hangs does not hold up the other tasks.
            tokio::spawn(async move {
                if let Err(error) = occurrence(&state, &id, due, now).await {
                    eprintln!("[scheduled] {id}: {error}");
                }
            });
        }
        for (id, _) in windows.into_iter().filter(|(_, due)| *due <= now) {
            hooks::drain(&state, id);
        }
        // A task that cannot be moved on must not spin.
        tokio::time::sleep(Duration::from_secs(1)).await;
    }
}

async fn occurrence(state: &Arc<State>, id: &str, due: i64, now: i64) -> Result<(), String> {
    let Some(task) = db(state, |conn| store::find(conn, id))? else { return Ok(()) };
    match schedule::on_time(&task.schedule, due, now, &Local) {
        Some(slot) => run(state, id, Trigger::Scheduled(slot)).await.map(drop),
        None => skip(state, &task, now, Some(MISSED)).map(drop),
    }
}

/// Marks the message of `command`: which scheduled task sent it, for the timeline's label, and
/// that its run starts a new conversation.
pub fn tag_message(events: &mut [Value], command: &Map<String, Value>) {
    let task_id = command.get("scheduledTaskId").filter(|id| id.is_string());
    let fresh = command.get("freshContext") == Some(&json!(true));
    for event in events {
        let kind = event["type"].as_str().unwrap_or_default().to_owned();
        let payload = &mut event["payload"];
        let item = kind == "turn-item.updated" && payload["messageId"] == command["messageId"];
        let message = kind == "message.updated" && payload["id"] == command["messageId"];
        if let Some(task_id) = task_id.filter(|_| item || message) {
            payload["scheduledTaskId"] = task_id.clone();
        }
        if fresh && (item || (kind == "run.created" && payload["userMessageId"] == command["messageId"])) {
            payload["freshContext"] = json!(true);
        }
    }
}

/// What the agent reads of a message: one a scheduled task sent says so, unless it begins with
/// a command or skill, which agents only find at the start.
pub fn prompt_text(message: &Value) -> String {
    let text = message["text"].as_str().unwrap_or_default();
    let start = text.trim_start();
    let command = start.starts_with('/') || (start.starts_with('$') && start[1..].chars().take_while(|c| c.is_ascii_alphanumeric() || ":_-".contains(*c)).any(|c| c.is_ascii_alphabetic()));
    match &message["scheduledTaskId"] {
        id @ Value::String(_) if !command => format!("[Zerux: scheduled task {id} sent this prompt, not the user typing in this chat.]\n\n{text}"),
        _ => text.to_owned(),
    }
}
