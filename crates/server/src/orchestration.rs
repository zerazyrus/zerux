//! The `orchestration.*` commands of the UI: `launchThread` and `dispatchCommand`, planned
//! against the thread as stored and recorded through `Threads::write`. Commands Zerux has no
//! use for yet are refused by name.

use std::collections::HashSet;
use std::sync::Arc;

use serde_json::{Map, Value, json};

use crate::attachments::{claims, prompt::Prompt, store as attachment_store};
use crate::thread_changes::{self, thread_event};
use crate::threads::{Answer, Message, Written, answer_events, apply, array, event, is_active_run, message_events, new_id, new_thread, now, settle_events};
use crate::text::titles;
use crate::vcs::{checkpoints, worktrees};
use crate::{State, acp, agent, claude, codex, goal, handoff, instances, limit_recovery, managed_folders, preparation, queue, rewind, scheduled, subagents};

type Command = Map<String, Value>;

fn text<'a>(command: &'a Command, key: &str) -> &'a str {
    command.get(key).and_then(Value::as_str).unwrap_or_default()
}

/// Codex, Claude and Echo answer; other providers come with their own steps.
fn check_provider(state: &State, selection: &Value) -> Result<(), String> {
    let id = selection["instanceId"].as_str().ok_or("The command names no model.")?;
    match instances::driver(state, id) {
        Some(_) if agent::enabled(state, id) => Ok(()),
        Some(_) => Err(format!("The provider '{id}' is disabled in settings.")),
        None => Err(format!("The provider '{id}' is not available in Zerux.")),
    }
}

/// The thread, unless it was deleted.
fn live(projection: Option<&Value>, thread_id: &str) -> Result<Value, String> {
    projection
        .filter(|p| p["thread"]["deletedAt"].is_null())
        .cloned()
        .ok_or_else(|| format!("Thread {thread_id} was not found."))
}

fn ensure_not_rewinding(state: &State, thread_id: &str) -> Result<(), String> {
    if state.threads.rewinding(thread_id) { Err("The thread is going back to an earlier message. Try again in a moment.".to_owned()) } else { Ok(()) }
}

fn has_history(projection: &Value) -> bool {
    [&projection["runs"], &projection["messages"]].iter().any(|list| list.as_array().is_some_and(|l| !l.is_empty()))
}

/// The message a `message.dispatch` (or a launch's first message) carries.
fn message<'a>(input: &'a Command, thread: &'a Value) -> Message<'a> {
    static EMPTY: Value = Value::Array(Vec::new());
    Message {
        message_id: text(input, "messageId"),
        text: text(input, "text"),
        attachments: input.get("attachments").unwrap_or(&EMPTY),
        context: input.get("context"),
        created_by: input.get("createdBy").and_then(Value::as_str).unwrap_or("user"),
        creation_source: input.get("creationSource").and_then(Value::as_str).unwrap_or("web"),
        model_selection: input.get("modelSelection").filter(|m| !m.is_null()).unwrap_or(&thread["modelSelection"]),
    }
}

/// Plans a new thread, and its first run when the command carries a message.
fn plan_create(state: &State, command: &Command, initial: Option<&Command>, waits_for: Option<&Value>, run_id: &str, current: Option<&Value>) -> Result<Vec<Value>, String> {
    let thread_id = text(command, "threadId");
    if current.is_some() {
        return Err(format!("Thread {thread_id} already exists."));
    }
    let project_id = text(command, "projectId");
    let project = state.projects.store.project(project_id).map_err(|e| format!("Project store failed: {e}"))?;
    if project.is_none_or(|p| p.deleted_at.is_some()) {
        return Err(format!("Project {project_id} was not found."));
    }
    check_provider(state, &command["modelSelection"])?;
    let at = now();
    let created = event("thread.created", thread_id, None, new_thread(command, &at), &at);
    let mut events = vec![created];
    if let Some(initial) = initial {
        let mut projection = Value::Null;
        apply(&mut projection, &events[0]);
        let mut initial = initial.clone();
        initial.insert("createdBy".into(), command.get("createdBy").cloned().unwrap_or(json!("user")));
        initial.insert("creationSource".into(), command.get("creationSource").cloned().unwrap_or(json!("web")));
        let message = message(&initial, &projection["thread"]);
        events.extend(match waits_for {
            Some(strategy) => preparation::message_events_waiting(&projection, &message, strategy, run_id, &at),
            None => message_events(&projection, &message, run_id, &at),
        });
        scheduled::tag_message(&mut events, &initial);
    }
    Ok(events)
}

/// How a message reaches the agent.
#[derive(Debug, PartialEq)]
enum Delivery {
    /// It starts a run now.
    Start,
    /// It waits behind the running turn.
    Queue,
    /// It joins the running turn of this run.
    Steer(String),
    /// It stops the running turn and starts a run in its place.
    Restart,
}

fn delivery(state: &State, command: &Command, projection: &Value, selection: &Value) -> Result<Delivery, String> {
    let mode = &command["dispatchMode"];
    let intent = command.get("deliveryIntent").and_then(Value::as_str);
    let created_by = text(command, "createdBy");
    let Some(active) = array(projection, "runs").iter().rev().find(|run| is_active_run(run)) else {
        let held = preparation::is_missing(projection) || (mode["type"] == "queue_after_active" && !queue::queued(projection).is_empty());
        return Ok(if held { Delivery::Queue } else { Delivery::Start });
    };
    // A command runs in a turn of its own, and another agent answers in one.
    let joins = command.get("freshContext") != Some(&json!(true)) && active["status"] != "preparing" && agent::can_steer(state, &active["providerInstanceId"]) && active["providerInstanceId"] == selection["instanceId"] && !agent::is_slash_command(text(command, "text"));
    let instance = selection["instanceId"].as_str().unwrap_or_default();
    if let Some(command) = goal::command(state, instance, text(command, "text"), command.get("attachments").is_some_and(|files| files.as_array().is_some_and(|files| !files.is_empty())))? {
        // A goal command never joins a turn. Only one the user wants done now stops it.
        let now = intent.is_some() || matches!(mode["type"].as_str(), Some("steer_active" | "restart_active"));
        let by_user = created_by != "agent";
        return Ok(if now && by_user && active["status"] == "running" && command.stops_run(&goal::of_thread(projection)) { Delivery::Restart } else { Delivery::Queue });
    }
    let steer = || Delivery::Steer(active["id"].as_str().unwrap_or_default().to_owned());
    Ok(match (intent, mode["type"].as_str()) {
        (Some("restart"), _) | (None, Some("restart_active")) => Delivery::Restart,
        (Some("steer"), _) | (None, Some("steer_active")) if joins => steer(),
        (Some("auto"), _) if joins && active["status"] == "running" => steer(),
        (Some(_), _) | (None, Some("steer_active" | "queue_after_active")) => Delivery::Queue,
        _ => return Err("A run is still going on this thread; stop it or wait for it to finish.".to_owned()),
    })
}

/// Plans a message of the user as `run_id`, or into the turn that is running.
fn plan_message(state: &State, input: &Command, run_id: &str, current: Option<&Value>) -> Result<(Delivery, Vec<Value>), String> {
    let mut projection = live(current, text(input, "threadId"))?;
    limit_recovery::check_continuation(&projection, input)?;
    let mut events: Vec<Value> = thread_changes::reopen(&projection).into_iter().collect();
    events.iter().for_each(|event| apply(&mut projection, event));
    let thread = projection["thread"].clone();
    if thread["lineage"]["relationshipToParent"] == "subagent" && thread["creationSource"] == "provider" {
        return Err("A subagent takes messages only from the agent that started it.".to_owned());
    }
    if !array(&projection, "runs").iter().any(is_active_run) && !preparation::is_missing(&projection) {
        let thread_id = text(input, "threadId");
        if state.setups.is_held(thread_id) {
            return Err("The thread is still preparing its worktree. Send the message once the worktree is set up.".to_owned());
        }
        if let Some(failure) = state.setups.failure(thread_id) {
            return Err(failure);
        }
    }
    if let Some(reason) = state.clones.blocks(thread["projectId"].as_str().unwrap_or_default()) {
        return Err(reason.to_owned());
    }
    let message = message(input, &thread);
    check_provider(state, message.model_selection)?;
    // Refused before anything is recorded, also with no turn running.
    goal::command(state, message.model_selection["instanceId"].as_str().unwrap_or_default(), message.text, message.attachments.as_array().is_some_and(|files| !files.is_empty()))?;
    let delivery = delivery(state, input, &projection, message.model_selection)?;
    let at = now();
    if delivery == Delivery::Restart {
        let stopped = settle_events(&projection, "interrupted", &at);
        stopped.iter().for_each(|event| apply(&mut projection, event));
        events.extend(stopped);
    }
    let mut planned = match &delivery {
        Delivery::Start | Delivery::Restart => message_events(&projection, &message, run_id, &at),
        Delivery::Queue => queue::queue_events(&projection, &message, run_id, input.contains_key("explicitQueue"), &at),
        Delivery::Steer(target) => queue::steer_events(&projection, &message, target, &at),
    };
    if delivery == Delivery::Queue && preparation::is_missing(&projection) {
        for run in planned.iter_mut().filter(|event| event["type"] == "run.created") {
            run["payload"]["queueHeld"] = json!(true);
        }
    }
    for key in ["usageLimitContinuationOfRunId", "restartContinuationOfRunId"] {
        if let (Some(run), Some(of)) = (planned.iter_mut().find(|event| event["type"] == "run.created"), input.get(key)) {
            run["payload"][key] = of.clone();
        }
    }
    if let Some(notification) = input.get("notification") {
        crate::live::as_notice(&mut planned, notification);
    }
    if let (Some(run), Some(plan)) = (planned.iter_mut().find(|event| event["type"] == "run.created"), input.get("sourcePlanRef")) {
        run["payload"]["sourcePlanRef"] = plan.clone();
    }
    scheduled::tag_message(&mut planned, input);
    events.extend(planned);
    Ok((delivery, events))
}

/// The plan a message asks to carry out is done being proposed. It may be another thread's.
async fn complete_source_plan(state: &State, command: &Command) {
    let Some(plan) = command.get("sourcePlanRef") else { return };
    let thread_id = plan["threadId"].as_str().unwrap_or_default();
    let written = state.threads.write(state, thread_id, None, |current| {
        let found = current.filter(|p| p["thread"]["deletedAt"].is_null()).and_then(|p| array(p, "plans").iter().find(|other| other["id"] == plan["planId"] && other["status"] == "active"));
        Ok(found
            .map(|found| {
                let mut found = found.clone();
                found["status"] = json!("completed");
                event("plan.updated", thread_id, None, found, &now())
            })
            .into_iter()
            .collect())
    });
    if let Err(error) = written.await {
        eprintln!("[plan] {thread_id}: {error}");
    }
}

/// Starts the agent when the command just recorded a run.
pub fn start_run(state: &Arc<State>, written: &Written, thread_id: &str, run_id: &str) {
    if written.replayed {
        return;
    }
    let runs = written.projection["runs"].as_array().map(Vec::as_slice).unwrap_or_default();
    if let Some(run) = runs.iter().find(|run| run["id"] == run_id && run["status"] == "starting") {
        let prompt = array(&written.projection, "messages").iter().find(|m| m["id"] == run["userMessageId"]).map(Prompt::of).unwrap_or_default();
        let instance = run["providerInstanceId"].clone();
        let (state, thread_id, run_id) = (Arc::clone(state), thread_id.to_owned(), run_id.to_owned());
        // The agent starts once the folder is snapshotted. A run stopped meanwhile has ended,
        // which the agent finds as it begins.
        let mailbox = state.threads.open_mailbox(&run_id);
        let thread = &written.projection["thread"];
        let gone = thread["worktreePath"].as_str().filter(|path| crate::task_folders::is_missing(&state, std::path::Path::new(path))).map(|_| json!({ "thread": thread }));
        let ready = gone.is_none().then(|| state.threads.snapshot_start(&thread_id, &run_id));
        tokio::spawn(async move {
            if let Some(projection) = gone {
                worktrees::restore(&state, &projection).await;
            }
            let _ = ready.unwrap_or_else(|| state.threads.snapshot_start(&thread_id, &run_id)).await;
            let instance = instance.as_str().unwrap_or_default().to_owned();
            let driver = instances::driver(&state, &instance);
            if driver == Some(codex::INSTANCE_ID) {
                codex::turn::start(state, instance, thread_id, run_id, prompt, mailbox);
            } else if driver == Some(claude::INSTANCE_ID) {
                claude::turn::start(state, instance, thread_id, run_id, prompt, mailbox);
            } else if driver.is_some_and(acp::runs) {
                acp::turn::start(state, instance, thread_id, run_id, prompt, mailbox);
            } else {
                state.threads.start(Arc::clone(&state), &thread_id, &run_id, &prompt.text);
            }
        });
    }
}

/// Stops whatever agent answers the thread. Codex and Claude are asked to stop their turn and
/// confirm it in their own time; the caller's events end the run at once.
pub fn stop_agents(state: &State, thread_id: &str) {
    state.setups.interrupt(thread_id);
    state.codex.interrupt(thread_id);
    state.claude.interrupt(thread_id);
    state.acp.interrupt(thread_id);
    state.threads.halt(thread_id);
}

/// `orchestration.dispatchCommand`: `{ sequence }`, or a dispatch error.
pub async fn dispatch_command(state: Arc<State>, payload: Value) -> Result<Value, Value> {
    let command = payload.as_object().cloned().unwrap_or_default();
    let kind = text(&command, "type").to_owned();
    let command_id = text(&command, "commandId").to_owned();
    // A fork or merge is recorded on the thread it goes to.
    let thread_id = [text(&command, "threadId"), text(&command, "targetThreadId")].into_iter().find(|id| !id.is_empty()).unwrap_or_default().to_owned();
    let refuse = |message: String| json!({ "_tag": "OrchestrationV2DispatchCommandError", "commandId": command_id, "commandType": kind, "message": message });
    let (command, claimed) = claims::take(&state, &kind, &command_id, &thread_id, command).await.map_err(&refuse)?;
    let receipt = Some((command_id.as_str(), kind.as_str()));
    let mut dropped = HashSet::new();
    let mut run_id = new_id();
    let mut steer = None;
    let mut titled = None;
    let threads = &state.threads;
    let source = || state.projects.store.thread(text(&command, "sourceThreadId")).map(|found| found.map(|(p, _)| p)).map_err(|e| format!("Thread store failed: {e}"));
    let written = match kind.as_str() {
        "thread.create" => {
            let initial = command.get("initialMessage").and_then(Value::as_object);
            threads.write(&state, &thread_id, receipt, |current| plan_create(&state, &command, initial, None, &run_id, current)).await
        }
        "message.dispatch" => {
            let mut restart = false;
            let written = threads
                .write(&state, &thread_id, receipt, |current| {
                    ensure_not_rewinding(&state, &thread_id)?;
                    let (delivery, mut events) = plan_message(&state, &command, &run_id, current)?;
                    let seed = command.get("titleSeed").and_then(Value::as_str);
                    if let (Some(projection), Some(seed)) = (current, seed.filter(|_| !titles::is_maintenance(text(&command, "text"))))
                        && titles::wants_title(projection, seed)
                    {
                        // Planned on the thread as the message leaves it.
                        let mut projection = projection.clone();
                        events.iter().for_each(|event| apply(&mut projection, event));
                        events.push(titles::begin(&projection, &command_id, Some(seed)));
                        titled = Some(titles::Kind::First(text(&command, "messageId").to_owned()));
                    }
                    restart = delivery == Delivery::Restart;
                    if let Delivery::Steer(target) = delivery {
                        steer = Some((target, queue::Steer { message_id: text(&command, "messageId").to_owned(), prompt: Prompt::of(&message_of(&command)) }));
                    }
                    Ok(events)
                })
                .await;
            if restart && written.is_ok() {
                stop_agents(&state, &thread_id);
            }
            if written.as_ref().is_ok_and(|written| !written.replayed) {
                complete_source_plan(&state, &command).await;
            }
            written
        }
        "queued-message.promote-to-steer" => {
            let target = text(&command, "targetRunId").to_owned();
            let mut starting = None;
            let written = threads
                .write(&state, &thread_id, receipt, |current| {
                    let mut projection = live(current, &thread_id)?;
                    let queued = text(&command, "queuedRunId");
                    if let Some(message) = queue::message_of_run(&projection, queued).filter(|message| agent::is_slash_command(message["text"].as_str().unwrap_or_default())) {
                        let instance = array(&projection, "runs").iter().find(|run| run["id"] == queued).and_then(|run| run["providerInstanceId"].as_str()).unwrap_or_default();
                        let goal = goal::command(&state, instance, message["text"].as_str().unwrap_or_default(), !array(message, "attachments").is_empty())?;
                        if !goal.is_some_and(|goal| goal.stops_run(&goal::of_thread(&projection))) {
                            return Err("Commands can't be sent into a running turn; it will run next.".to_owned());
                        }
                        let at = now();
                        let mut events = settle_events(&projection, "interrupted", &at);
                        events.iter().for_each(|event| apply(&mut projection, event));
                        let (run, started) = queue::resume(&projection, Some(queued), &at)?;
                        starting = run;
                        events.extend(started);
                        return Ok(events);
                    }
                    let runs = array(&projection, "runs");
                    let instance = |id: &str| runs.iter().find(|run| run["id"] == id).map(|run| &run["providerInstanceId"]);
                    if !instance(&target).is_some_and(|instance| agent::can_steer(&state, instance)) || instance(&target) != instance(text(&command, "queuedRunId")) {
                        return Err("The running agent cannot take this message; it stays queued.".to_owned());
                    }
                    let (message, events) = queue::promote(&projection, text(&command, "queuedRunId"), &target, &now())?;
                    steer = Some((target, message));
                    Ok(events)
                })
                .await;
            if let Some(run) = starting.filter(|_| written.is_ok()) {
                stop_agents(&state, &thread_id);
                run_id = run;
            }
            written
        }
        "queue.resume" | "queued-run.start" => {
            let chosen = command.get("runId").and_then(Value::as_str);
            let mut starting = None;
            let written = threads
                .write(&state, &thread_id, receipt, |current| {
                    ensure_not_rewinding(&state, &thread_id)?;
                    let (run, events) = queue::resume(&live(current, &thread_id)?, chosen, &now())?;
                    starting = run;
                    Ok(events)
                })
                .await;
            run_id = starting.unwrap_or(run_id);
            written
        }
        "queued-run.cancel" | "queued-run.edit" | "queued-run.reorder" => {
            let queued = text(&command, "runId");
            threads
                .write(&state, &thread_id, receipt, |current| {
                    let (projection, at) = (live(current, &thread_id)?, now());
                    match kind.as_str() {
                        "queued-run.cancel" => queue::cancel(&projection, queued, &at),
                        "queued-run.edit" => {
                            dropped = attachment_store::of_thread(&projection);
                            queue::edit(&projection, &command, queued, &at)
                        }
                        _ => queue::reorder(&projection, queued, command.get("beforeRunId").and_then(Value::as_str), &at),
                    }
                })
                .await
        }
        "thread.fork" => match source() {
            Ok(source) => {
                threads
                    .write(&state, &thread_id, receipt, |current| match current {
                        Some(_) => Err(format!("Thread {thread_id} already exists.")),
                        None => handoff::plan_fork(&command, source.as_ref(), &thread_id),
                    })
                    .await
            }
            Err(error) => Err(error),
        },
        "thread.merge_back" => match source() {
            Ok(source) => threads.write(&state, &thread_id, receipt, |current| handoff::plan_merge_back(&command, source.as_ref(), current)).await,
            Err(error) => Err(error),
        },
        "provider-session.detach" => {
            let session_id = text(&command, "providerSessionId");
            threads
                .write(&state, &thread_id, receipt, |current| {
                    let projection = live(current, &thread_id)?;
                    if !array(&projection, "providerSessions").iter().any(|session| session["id"] == session_id) {
                        return Err(format!("Provider session {session_id} does not belong to thread {thread_id}."));
                    }
                    let at = now();
                    Ok(vec![event("provider-session.detached", &thread_id, None, json!({ "providerSessionId": session_id, "detachedAt": at }), &at)])
                })
                .await
        }
        "thread.user-input.dismiss" => return Err(refuse("This question needs an answer. Answer it or stop the turn.".to_owned())),
        "thread.stop" | "run.interrupt" => {
            stop_agents(&state, &thread_id);
            threads
                .write(&state, &thread_id, receipt, |current| {
                    let (projection, at) = (live(current, &thread_id)?, now());
                    Ok(settle_events(&projection, "interrupted", &at).into_iter().chain(queue::hold(&projection, &at)).chain(limit_recovery::stop_events(&projection, &command_id)).collect())
                })
                .await
        }
        "prepared-run.retry" => {
            // What the last try left is still being removed.
            state.setups.released(&thread_id).await;
            let mut work = None;
            let written = threads
                .write(&state, &thread_id, receipt, |current| {
                    let (planned, events) = preparation::plan_retry(&live(current, &thread_id)?, text(&command, "runId"))?;
                    work = Some(planned);
                    Ok(events)
                })
                .await;
            if let Some(work) = work.filter(|_| written.is_ok()) {
                preparation::start(&state, work);
            }
            written
        }
        "thread.workspace.move" => threads.write(&state, &thread_id, receipt, |current| crate::thread_workspace::plan_move(&state, &command, &live(current, &thread_id)?)).await,
        "subagent.stop" => {
            let mut task_id = None;
            let written = threads
                .write(&state, &thread_id, receipt, |current| {
                    let (task, events) = crate::child_work::plan_stop(&live(current, &thread_id)?, text(&command, "runId"), text(&command, "subagentId"))?;
                    task_id = task;
                    Ok(events)
                })
                .await;
            if let Some(task_id) = task_id.filter(|_| written.is_ok()) {
                match state.claude.stop_task(&thread_id, &task_id).await {
                    Some(Ok(())) => {}
                    Some(Err(error)) => return Err(refuse(error)),
                    None => return Err(refuse("The requested native subagent has no owning provider session.".to_owned())),
                }
            }
            written
        }
        "thread.metadata.update" => {
            threads
                .write(&state, &thread_id, receipt, |current| {
                    let projection = live(current, &thread_id)?;
                    if command.get("expectedEmpty") == Some(&json!(true)) && has_history(&projection) {
                        return Err("The thread already has messages.".to_owned());
                    }
                    if command.get("regenerateTitle") == Some(&json!(true)) {
                        titled = Some(titles::Kind::Again);
                        return Ok(vec![titles::begin(&projection, &command_id, None)]);
                    }
                    if let Some(recovery) = command.get("limitRecovery") {
                        return limit_recovery::plan_update(&projection, recovery, &command_id);
                    }
                    let fields: Vec<(&str, Value)> = ["title", "branch", "worktreePath"]
                        .into_iter()
                        .filter_map(|key| command.get(key).map(|value| (key, value.clone())))
                        .filter(|(key, value)| projection["thread"][*key] != *value)
                        .collect();
                    if fields.is_empty() {
                        return Ok(Vec::new());
                    }
                    Ok(vec![thread_event(&projection, "thread.metadata-updated", |thread, _| {
                        for (key, value) in fields {
                            if key == "title" {
                                thread["titleRenamed"] = json!(true);
                                thread["titleRegeneration"] = Value::Null;
                            }
                            thread[key] = value;
                        }
                    })])
                })
                .await
        }
        "thread.archive" | "thread.unarchive" => {
            let archive = kind == "thread.archive";
            if archive {
                stop_agents(&state, &thread_id);
            }
            threads
                .write(&state, &thread_id, receipt, |current| {
                    let projection = live(current, &thread_id)?;
                    if projection["thread"]["archivedAt"].is_null() != archive {
                        return Ok(Vec::new());
                    }
                    let mut events = if archive { end_all(&projection) } else { Vec::new() };
                    let kind = if archive { "thread.archived" } else { "thread.unarchived" };
                    events.push(thread_event(&projection, kind, |thread, at| thread["archivedAt"] = if archive { json!(at) } else { Value::Null }));
                    Ok(events)
                })
                .await
        }
        "thread.delete" => {
            let only_if_unused = command.get("onlyIfUnused") == Some(&json!(true));
            if !only_if_unused {
                stop_agents(&state, &thread_id);
            }
            let written = threads.write(&state, &thread_id, receipt, |current| plan_delete(current, &thread_id, only_if_unused)).await;
            if written.as_ref().is_ok_and(|written| !written.projection["thread"]["deletedAt"].is_null()) {
                delete_below(&state, &thread_id).await.map_err(&refuse)?;
            }
            written
        }
        "runtime-request.respond" => {
            let request_id = text(&command, "requestId").to_owned();
            let answer = match (command.get("decision").and_then(Value::as_str), command.get("answers")) {
                (Some(decision), _) => Answer::Decision(decision.to_owned()),
                (None, Some(answers)) => Answer::Answers(answers.clone()),
                (None, None) => return Err(refuse("The command holds no answer.".to_owned())),
            };
            // The agent hears the answer first: a request it no longer waits on is refused.
            let heard = if state.claude.waits_on(&request_id) {
                state.claude.answer(&thread_id, &request_id, &answer).await
            } else if state.acp.waits_on(&request_id) {
                state.acp.answer(&thread_id, &request_id, &answer).await
            } else {
                state.codex.answer(&thread_id, &request_id, &answer).await
            };
            if let Err(message) = heard {
                return Err(refuse(message));
            }
            threads.write(&state, &thread_id, receipt, |current| {
                let mut events = answer_events(&live(current, &thread_id)?, &request_id, &answer, &now())?;
                note_answers(&mut events, &command);
                Ok(events)
            }).await
        }
        "checkpoint.rollback" => {
            let request = rewind::Request::new(&command);
            let mut begun = false;
            let written = threads
                .write(&state, &thread_id, receipt, |current| {
                    ensure_not_rewinding(&state, &thread_id)?;
                    let events = rewind::plan(&state, &live(current, &thread_id)?, &request)?;
                    threads.rewind_begins(&thread_id);
                    begun = true;
                    Ok(events)
                })
                .await;
            match &written {
                Ok(_) if begun => threads.rewind(request),
                Err(_) if begun => threads.rewind_ended(&thread_id),
                _ => {}
            }
            written
        }
        _ => {
            let unknown = || Err(format!("Zerux does not handle '{kind}' yet."));
            threads.write(&state, &thread_id, receipt, |current| thread_changes::plan(&kind, &command, &live(current, &thread_id)?).unwrap_or_else(unknown)).await
        }
    };
    let written = written.map_err(&refuse)?;
    if !written.replayed {
        claimed.keep();
        let kept = attachment_store::of_thread(&written.projection);
        attachment_store::release(&state, dropped.into_iter().filter(|id| !kept.contains(id)));
    }
    start_run(&state, &written, &thread_id, &run_id);
    if let Some(kind) = titled.filter(|_| !written.replayed) {
        titles::start(Arc::clone(&state), thread_id.clone(), command_id.clone(), kind);
    }
    if matches!(kind.as_str(), "thread.settle" | "thread.auto-settle") && !written.replayed {
        preparation::settled(&state, &written.projection);
    }
    if let Some((target, message)) = steer {
        threads.steer(&state, &thread_id, &target, message).await;
    }
    Ok(json!({ "sequence": written.sequence }))
}

/// The message a `message.dispatch` command will be recorded as, as far as its agent goes.
fn message_of(command: &Command) -> Value {
    json!({ "id": command.get("messageId"), "text": command.get("text"), "attachments": command.get("attachments"), "context": command.get("context"), "scheduledTaskId": command.get("scheduledTaskId") })
}

/// Records the answers on the question's row, whose card shows them and their files.
fn note_answers(events: &mut [Value], command: &Command) {
    let Some(answers) = command.get("answers") else { return };
    for item in events.iter_mut().filter(|event| event["type"] == "turn-item.updated").map(|event| &mut event["payload"]).filter(|item| item["type"] == "user_input_request") {
        let asked: Command = array(item, "questions").iter().filter_map(|question| Some((question["id"].as_str()?.to_owned(), question["question"].clone()))).collect();
        let files = command.get("attachmentsByQuestionId").cloned().unwrap_or_else(|| json!({}));
        item["questionAnswer"] = json!({ "requestId": command["requestId"], "answers": answers, "attachmentsByQuestionId": files, "questionTextById": asked });
    }
}

/// Ends the thread's run and empties its queue.
fn end_all(projection: &Value) -> Vec<Value> {
    let at = now();
    settle_events(projection, "cancelled", &at).into_iter().chain(queue::cancel_all(projection, &at)).collect()
}

/// Deletes the subagents and side chats of a deleted thread.
async fn delete_below(state: &State, thread_id: &str) -> Result<(), String> {
    for child in subagents::below(state, thread_id)? {
        stop_agents(state, &child);
        state.threads.write(state, &child, None, |current| plan_delete(current, &child, false)).await?;
    }
    Ok(())
}

/// Finishes deletions a stop cut short, and those from before deleting removed the conversation.
pub async fn finish_deletions(state: Arc<State>) {
    let unfinished = state.projects.store.unpurged_threads().unwrap_or_else(|error| {
        eprintln!("[threads] unfinished deletions: {error}");
        Vec::new()
    });
    for thread_id in unfinished {
        if let Err(error) = delete_below(&state, &thread_id).await {
            eprintln!("[threads] {thread_id}: {error}");
        }
        state.threads.clean_up(&thread_id);
    }
}

/// Deletes the thread, ending its run first. With `only_if_unused`, a thread that has messages
/// or runs stays as it is.
pub fn plan_delete(current: Option<&Value>, thread_id: &str, only_if_unused: bool) -> Result<Vec<Value>, String> {
    let projection = live(current, thread_id)?;
    if only_if_unused && has_history(&projection) {
        return Ok(Vec::new());
    }
    let mut events = end_all(&projection);
    events.push(thread_event(&projection, "thread.deleted", |thread, at| (thread["deletedAt"], thread["titleRegeneration"]) = (json!(at), Value::Null)));
    Ok(events)
}

/// `orchestration.launchThread`: a new thread and its first message in one command, or the
/// first message on an empty thread the UI already made (`reuseExistingThread`).
pub async fn launch_thread(state: Arc<State>, payload: Value) -> Result<Value, Value> {
    let input = payload.as_object().cloned().unwrap_or_default();
    let command_id = text(&input, "commandId").to_owned();
    let project_id = text(&input, "projectId").to_owned();
    let refuse = |message: String| json!({ "_tag": "OrchestrationV2ThreadLaunchError", "commandId": command_id, "projectId": project_id, "message": message });
    let thread_id = input.get("threadId").and_then(Value::as_str).map_or_else(new_id, str::to_owned);
    if let Some(reason) = state.clones.blocks(&project_id) {
        return Err(refuse(reason.to_owned()));
    }
    let strategy = input.get("workspaceStrategy").cloned().unwrap_or_default();
    let project = state.projects.store.project(&project_id).ok().flatten();
    let holds_repositories = match &project {
        Some(project) => !crate::workspace_folders::repositories(project).await.is_empty(),
        None => false,
    };
    let root = project.map(|project| std::path::PathBuf::from(project.workspace_root)).unwrap_or_default();
    let is_scratch = managed_folders::is_scratch(&state, &project_id);
    // A folder without a repository has nothing to check out, so its threads work in it.
    let waits_for = (strategy["type"] == "worktree" && !is_scratch && (checkpoints::is_repository(&root).await || holds_repositories)).then_some(&strategy);
    let worktree_path = if strategy["type"] == "existing_worktree" { strategy["worktreePath"].clone() } else { Value::Null };
    let branch = match (waits_for, strategy["branch"].as_str()) {
        (Some(_), _) => Value::Null,
        (None, Some(branch)) if strategy["type"] != "worktree" => json!(branch),
        (None, _) => json!(worktrees::current_branch(worktree_path.as_str().map_or(root.as_path(), std::path::Path::new)).await),
    };
    let (input, claimed) = claims::take(&state, "launch", &command_id, &thread_id, input).await.map_err(&refuse)?;
    let mut initial = input.get("initialMessage").and_then(Value::as_object).cloned();
    if let Some(initial) = &mut initial {
        if !initial.get("messageId").is_some_and(Value::is_string) {
            initial.insert("messageId".into(), json!(new_id()));
        }
        initial.insert("modelSelection".into(), input["modelSelection"].clone());
    }
    let run_id = new_id();
    // The UI's title is a stand-in, which a model replaces.
    let titled = initial.as_ref().filter(|initial| input.get("generateTitle") == Some(&json!(true)) && !titles::is_maintenance(text(initial, "text"))).map(|initial| text(initial, "messageId").to_owned());
    let with_title = |current: Option<&Value>, mut events: Vec<Value>| {
        if titled.is_some() {
            let mut projection = current.cloned().unwrap_or(Value::Null);
            events.iter().for_each(|event| apply(&mut projection, event));
            events.push(titles::begin(&projection, &command_id, Some(text(&input, "title"))));
        }
        events
    };
    let threads = &state.threads;
    let reuse = input.get("reuseExistingThread") == Some(&json!(true))
        && state.projects.store.thread(&thread_id).ok().flatten().is_some_and(|(p, _)| p["thread"]["deletedAt"].is_null());
    let written = if reuse {
        let strategy_moves = !strategy.is_null();
        threads
            .write(&state, &thread_id, Some((&command_id, "message.dispatch")), |current| {
                let projection = live(current, &thread_id)?;
                if has_history(&projection) {
                    return Err("The thread already has messages.".to_owned());
                }
                let mut events = Vec::new();
                if strategy_moves && (projection["thread"]["worktreePath"] != worktree_path || projection["thread"]["branch"] != branch) {
                    events.push(thread_event(&projection, "thread.metadata-updated", |thread, _| (thread["worktreePath"], thread["branch"]) = (worktree_path, branch)));
                }
                let mut projection = projection;
                events.iter().for_each(|event| apply(&mut projection, event));
                events.extend(match (&initial, waits_for) {
                    (Some(initial), Some(strategy)) => {
                        let message = message(initial, &projection["thread"]);
                        check_provider(&state, message.model_selection)?;
                        preparation::message_events_waiting(&projection, &message, strategy, &run_id, &now())
                    }
                    (Some(initial), None) => plan_message(&state, initial, &run_id, Some(&projection))?.1,
                    (None, _) => Vec::new(),
                });
                Ok(with_title(current, events))
            })
            .await
    } else {
        let mut command = input.clone();
        command.insert("threadId".into(), json!(thread_id));
        command.insert("branch".into(), branch);
        let folder = managed_folders::folder_for_thread(&state, &project_id, &thread_id, initial.as_ref().map_or(text(&input, "title"), |initial| text(initial, "text"))).map_err(&refuse)?;
        command.insert("worktreePath".into(), folder.map_or(worktree_path, Value::String));
        threads.write(&state, &thread_id, Some((&command_id, "thread.create")), |current| plan_create(&state, &command, initial.as_ref(), waits_for, &run_id, current).map(|events| with_title(None, events))).await
    };
    let written = written.map_err(&refuse)?;
    if !written.replayed {
        claimed.keep();
    }
    start_run(&state, &written, &thread_id, &run_id);
    if let Some(strategy) = waits_for.filter(|_| !written.replayed) {
        let message = initial.clone().unwrap_or_default();
        preparation::start(&state, preparation::Preparation {
            thread_id: thread_id.clone(),
            project_id: project_id.clone(),
            run_id: initial.is_some().then(|| run_id.clone()),
            strategy: strategy.clone(),
            reused: None,
            text: text(&message, "text").to_owned(),
            attachments: message.get("attachments").cloned().unwrap_or_default(),
        });
    }
    if let Some(message_id) = titled.filter(|_| !written.replayed) {
        titles::start(Arc::clone(&state), thread_id.clone(), command_id.clone(), titles::Kind::First(message_id));
    }
    Ok(json!({ "threadId": thread_id, "projection": written.projection, "resumed": written.replayed, "sequence": written.sequence }))
}
