//! One run of a thread as a Codex turn. The run's Codex thread is started (or resumed after a
//! restart) with the thread's runtime mode, the message goes in with `turn/start`, and what Codex
//! streams back becomes the UI's records (see [`Records`]): assistant messages, reasoning,
//! commands, file changes, tool calls, approvals. Streamed pieces that arrive together are recorded
//! as one change, so a fast reply does not rewrite the thread once per token.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

use serde_json::{Value, json};
use tokio::sync::{mpsc, watch};
use tokio::time::Instant;

use super::background::{Background, Handled};
use super::{AppServer, INSTANCE_ID, Incoming, apps};
use crate::app_tools::{self, delegate};
use crate::State;
use crate::local_servers::THREAD_ENV;
use crate::agent::{self, Failure, Plan, Records};
use crate::attachments::prompt::Prompt;
use crate::goal::{self, Command};
use crate::handoff::Opened;
use crate::limit_recovery::codex_reset;
use crate::live::{self, Next, Report, notification};
use crate::mcp_apps::notes;
use crate::queue::{self, Steer, Steers};
use crate::suggestions;
use crate::tools::Tools;
use crate::threads::{new_id, now, record_run, sleep_until};

/// How long Codex may take to close a thread let go.
const CLOSE_GRACE: Duration = Duration::from_secs(10);
/// How long Codex gets to confirm a Stop before the run is ended without it.
const STOP_GRACE: Duration = Duration::from_secs(10);
/// How long a run already recorded gets to reach the session.
const HANDOVER: Duration = Duration::from_secs(5);
/// Codex starts the next turn of a goal within milliseconds after the last one.
const GOAL_GRACE: Duration = Duration::from_secs(5);
const MAX_OBJECTIVE: usize = 4000;
/// Pieces handled before the change is recorded, at most.
const MAX_BATCH: usize = 512;

/// Codex's approval policy, reviewer and sandbox for a thread's runtime mode.
fn permissions(runtime_mode: &str) -> (Value, &'static str, Value) {
    match runtime_mode {
        "approval-required" => (json!("untrusted"), "user", json!({ "type": "readOnly" })),
        "auto-accept-edits" => (json!("on-request"), "user", json!({ "type": "workspaceWrite" })),
        "auto" => (json!("on-request"), "auto_review", json!({ "type": "workspaceWrite" })),
        // Full access. `never` would also refuse the prompts Codex must still show.
        _ => (
            json!({ "granular": { "mcp_elicitations": true, "request_permissions": false, "rules": false, "sandbox_approval": false, "skill_approval": false } }),
            "user",
            json!({ "type": "dangerFullAccess" }),
        ),
    }
}

/// Starts the run on Codex; it ends by itself, or by Stop through [`super::Codex::interrupt`].
/// What the user sends meanwhile arrives in `mailbox`. While work of an earlier run goes on in
/// the background, the task that follows it takes the run.
pub fn start(state: Arc<State>, instance: String, thread_id: String, run_id: String, prompt: Prompt, mailbox: mpsc::UnboundedReceiver<Steer>) {
    let Some(next) = state.codex.sessions.hand(&thread_id, Next { instance, run_id, prompt, mailbox }) else { return };
    tokio::spawn(async move {
        // A stopped turn of this thread may still be ending in Codex.
        let lane = state.codex.lane(&thread_id);
        let _lane = lane.lock().await;
        let mut runs = state.codex.sessions.open(&thread_id);
        session(&state, &thread_id, next, &mut runs).await;
        state.codex.end_turn(&thread_id);
        for next in state.codex.sessions.close(&thread_id, runs) {
            start(Arc::clone(&state), next.instance, thread_id.clone(), next.run_id, next.prompt, next.mailbox);
        }
    });
}

/// A Codex thread that is followed, and what it does beside its turns.
struct Live {
    instance: String,
    server: Arc<AppServer>,
    native: String,
    incoming: mpsc::UnboundedReceiver<Incoming>,
    background: Background,
    stopped: watch::Receiver<bool>,
}

impl Drop for Live {
    fn drop(&mut self) {
        self.server.unroute(&self.native);
    }
}

/// Runs `first`, and what follows as long as the Codex thread has work of its own.
async fn session(state: &Arc<State>, thread_id: &str, first: Next, runs: &mut mpsc::UnboundedReceiver<Next>) {
    let mut live: Option<Live> = None;
    let mut next = first;
    loop {
        if let Err(message) = drive(state, thread_id, &mut next, &mut live).await {
            queue::give_back(state, thread_id, Vec::new(), &mut next.mailbox).await;
            agent::fail_run(state, INSTANCE_ID, thread_id, &next.run_id, message).await;
        }
        let Some(session) = &mut live else { return };
        match idle(state, thread_id, session, runs).await {
            Some(run) => next = run,
            None => break,
        }
    }
    if let Some(mut live) = live {
        live.background.stop(state, &live.server).await;
    }
}

/// Follows the background work between runs, until the next run or the end of the work. Work
/// that ends starts a run that tells Codex.
async fn idle(state: &Arc<State>, thread_id: &str, live: &mut Live, runs: &mut mpsc::UnboundedReceiver<Next>) -> Option<Next> {
    loop {
        if *live.stopped.borrow() {
            return None;
        }
        // A run that is already on its way goes first; Codex hears of the work after it.
        if let Ok(run) = runs.try_recv() {
            return Some(run);
        }
        if !live.background.ended.is_empty() {
            let reports: Vec<Report> = live.background.ended.iter().map(|ended| ended.report.clone()).collect();
            let details: Vec<&str> = live.background.ended.iter().map(|ended| ended.detail.as_str()).collect();
            let run = live::wake(state, thread_id, &live.instance, &details.join("\n\n"), notification(&reports)).await;
            if run.is_some() {
                live.background.ended.clear();
                return run;
            }
            // Something else runs on the thread: a run about to be handed over, or another agent.
            match tokio::time::timeout(HANDOVER, runs.recv()).await {
                Ok(run) => return run,
                Err(_) => live.background.ended.clear(),
            }
        }
        if !live.background.working() {
            return None;
        }
        let due = live.background.children.due();
        tokio::select! {
            () = sleep_until(due), if due.is_some() => live.background.record(state, true).await,
            message = live.incoming.recv() => {
                let Some(message) = message.filter(|message| !matches!(message, Incoming::Closed)) else { return None };
                if let Handled::Here(action, thread) = live.background.handle(message, None, &live.server) {
                    act(state, &live.server, &thread, thread_id, action).await;
                }
                live.background.record(state, true).await;
            }
            run = runs.recv() => return run,
            changed = live.stopped.changed() => if changed.is_err() { return None },
        }
    }
}

/// Does what a message asks for. `thread` shows it; `owner` is the thread of the session.
async fn act(state: &State, server: &Arc<AppServer>, thread: &str, owner: &str, action: Action) {
    match action {
        Action::None => {}
        Action::Ask { request_id, rpc_id, kind } => state.codex.wait_for_answer(&request_id, server, rpc_id, kind, thread, owner),
        Action::Reply { rpc_id, result } => drop(server.respond(&rpc_id, Ok(result)).await),
        Action::Refuse { rpc_id, message } => {
            let _ = server.respond(&rpc_id, Err((-32601, message))).await;
        }
    }
}

/// The MCP servers Codex's own config names in `cwd`. Codex splits a key at every dot, so one
/// with a dot in its name cannot be switched.
async fn own_servers(server: &AppServer, cwd: &str) -> Vec<String> {
    let config = server.request("config/read", json!({ "cwd": cwd, "includeLayers": false })).await.unwrap_or_default();
    config["config"]["mcp_servers"].as_object().into_iter().flatten().filter(|(name, server)| !name.contains('.') && server.is_object()).map(|(name, _)| name.clone()).collect()
}

/// The `config` of a Codex thread with `tools`.
pub(super) async fn config(server: &AppServer, thread_id: &str, tools: &Tools, cwd: &str) -> Value {
    // One Codex process serves every thread, so the shells it starts are told theirs.
    let mut config = json!({ (format!("shell_environment_policy.set.{THREAD_ENV}")): thread_id });
    let known = if tools.servers_off.is_empty() { Vec::new() } else { own_servers(server, cwd).await };
    config.as_object_mut().expect("an object").extend(tools.codex_config(&known));
    config
}

/// Resumes a thread; one just let go refuses until it is closed.
pub(super) async fn resumed(server: &AppServer, params: Value) -> Result<Value, String> {
    let deadline = Instant::now() + CLOSE_GRACE;
    loop {
        match server.request("thread/resume", params.clone()).await {
            Err(error) if error.contains("is closing") && Instant::now() < deadline => tokio::time::sleep(Duration::from_millis(100)).await,
            result => return result,
        }
    }
}

/// The Codex thread for the run: the one an earlier run used, else a branch of the one this
/// thread was forked from, else a new one.
async fn codex_thread(server: &AppServer, thread_id: &str, plan: &Plan) -> Result<(String, Opened), String> {
    let (approval, reviewer, sandbox) = permissions(&plan.runtime_mode);
    let sandbox = if sandbox["type"] == "dangerFullAccess" { "danger-full-access" } else { "read-only" };
    let mut params = json!({ "cwd": plan.cwd, "approvalPolicy": approval, "approvalsReviewer": reviewer, "sandbox": sandbox });
    params["config"] = config(server, thread_id, &plan.tools, &plan.cwd).await;
    if let Some(model) = &plan.model {
        params["model"] = json!(model);
    }
    if let Some(native) = &plan.native_thread {
        match server.loaded_with(native) {
            Some(tools) if tools == plan.tools => return Ok((native.clone(), Opened::Resumed)),
            // Only a fresh load takes other tools.
            Some(_) => server.unload(native).await?,
            None => {}
        }
        let mut resume = params.clone();
        resume["threadId"] = json!(native);
        resume["excludeTurns"] = json!(true);
        match resumed(server, resume).await {
            Ok(_) => {
                server.mark_loaded(native, &plan.tools);
                return Ok((native.clone(), Opened::Resumed));
            }
            // Codex no longer has it (deleted, other home): continue in a new one.
            Err(error) => eprintln!("[codex] resume {native}: {error}"),
        }
    }
    let mut opened = Opened::New;
    let mut started = Value::Null;
    if let Some(fork) = &plan.fork {
        let mut params = params.clone();
        params["threadId"] = json!(fork.native);
        params["lastTurnId"] = json!(fork.turn);
        params["excludeTurns"] = json!(true);
        match server.request("thread/fork", params).await {
            Ok(forked) => (opened, started) = (Opened::Forked, forked),
            // The new thread is told the history instead.
            Err(error) => eprintln!("[codex] fork {}: {error}", fork.native),
        }
    }
    if opened == Opened::New {
        started = server.request("thread/start", params).await?;
    }
    let id = started["thread"]["id"].as_str().ok_or("Codex started a thread without an id.")?.to_owned();
    server.mark_loaded(&id, &plan.tools);
    Ok((id, opened))
}

/// Codex's goal as the UI shows it.
fn goal_of(goal: &Value) -> Value {
    let Some(objective) = goal["objective"].as_str().map(str::trim).filter(|objective| !objective.is_empty()) else { return Value::Null };
    let status = match goal["status"].as_str() {
        Some("usageLimited") => "usage_limited",
        Some("budgetLimited") => "budget_limited",
        Some(status) => status,
        None => return Value::Null,
    };
    let count = |key: &str| goal[key].as_i64().unwrap_or(0).max(0);
    json!({ "objective": objective, "status": status, "tokensUsed": count("tokensUsed"), "tokenBudget": goal["tokenBudget"], "timeUsedSeconds": count("timeUsedSeconds") })
}

async fn set_goal(server: &AppServer, native: &str, status: &str) -> Result<Value, String> {
    server.request("thread/goal/set", json!({ "threadId": native, "status": status })).await.map(|answer| goal_of(&answer["goal"]))
}

/// The goal of `native`; none in a Codex without goals.
pub(super) async fn read_goal(server: &AppServer, native: &str) -> Value {
    server.request("thread/goal/get", json!({ "threadId": native })).await.map(|answer| goal_of(&answer["goal"])).unwrap_or_default()
}

/// Asks Codex to stop. A goal is paused first, or Codex would go on with its next turn.
async fn stop(state: &State, live: &Live, turn: &mut Turn, thread_id: &str) -> Option<Instant> {
    turn.stopping = true;
    if goal::is_active(&turn.goal) {
        match set_goal(&live.server, &live.native, "paused").await {
            Ok(goal) => turn.goal = goal,
            Err(error) => eprintln!("[codex] pause the goal of {thread_id}: {error}"),
        }
    }
    if turn.held.is_some() {
        // Between two turns. One may have begun meanwhile, which is stopped when it shows.
        turn.held = Some(Instant::now() + Duration::from_millis(300));
    } else {
        state.codex.send_interrupt(thread_id).await;
    }
    Some(Instant::now() + STOP_GRACE)
}

/// Ends a run whose goal goes no further now. `waits`: until work it handed on wakes it.
async fn leave_goal(live: &mut Live, turn: &mut Turn, thread_id: &str, waits: bool) {
    turn.held = None;
    turn.records.ended = Some(if turn.stopping { "interrupted" } else { "completed" }.to_owned());
    if goal::is_active(&turn.goal) {
        match set_goal(&live.server, &live.native, "paused").await {
            Ok(goal) => turn.goal = goal,
            Err(error) => eprintln!("[codex] pause the goal of {thread_id}: {error}"),
        }
        if waits && turn.goal["status"] == "paused" {
            turn.goal["resumeOnWake"] = json!(true);
        }
    }
    // A turn Codex began before it heard of the pause has no run to show it.
    while let Ok(message) = live.incoming.try_recv() {
        if let Handled::Turn(Incoming::Notification { method, params }) = live.background.handle(message, None, &live.server) {
            if let ("turn/started", Some(id)) = (method.as_str(), params["turn"]["id"].as_str()) {
                let _ = live.server.request("turn/interrupt", json!({ "threadId": live.native, "turnId": id })).await;
            }
        }
    }
}

/// Carries out the goal commands that start no turn; the reply, if the goal's row does not say
/// it all.
async fn change_goal(server: &AppServer, native: &str, command: Command<'_>, goal: &mut Value) -> Result<Option<String>, String> {
    let none = || Some("No goal is set.".to_owned());
    if goal.is_null() {
        return Ok(none());
    }
    match command {
        Command::Clear => {
            server.request("thread/goal/clear", json!({ "threadId": native })).await?;
            *goal = Value::Null;
        }
        Command::Pause => *goal = set_goal(server, native, "paused").await?,
        _ => return Ok(Some(format!("Goal {}: {}", goal["status"].as_str().unwrap_or_default().replace('_', " "), goal["objective"].as_str().unwrap_or_default()))),
    }
    Ok(None)
}

async fn drive(state: &Arc<State>, thread_id: &str, run: &mut Next, live: &mut Option<Live>) -> Result<(), String> {
    let run_id = run.run_id.as_str();
    let plan = agent::plan(state, thread_id, run_id, &run.instance)?;
    let codex = &state.codex;
    let owner = codex.instance(&run.instance);
    let server = owner.server(state).await?;
    let prompt = run.prompt.clone();
    let command = goal::parse(&prompt.text, prompt.has_files());
    if let Some(length) = command.and_then(|command| if let Command::Set(objective) = command { Some(objective.chars().count()) } else { None }).filter(|length| *length > MAX_OBJECTIVE) {
        return Err(format!("The goal objective is {length} characters; Codex supports at most {MAX_OBJECTIVE}. Shorten it and send /goal again. The current goal was not changed."));
    }
    let compacts = prompt.text.trim() == "/compact" && !prompt.has_files();
    // The app stopped while Codex worked on a goal. Loaded as it is, Codex would go on at once.
    let mut cut_short = false;
    if let Some(native) = plan.native_thread.as_ref().filter(|native| server.loaded_with(native).is_none()) {
        cut_short = goal::is_active(&read_goal(&server, native).await) && set_goal(&server, native, "paused").await.is_ok();
    }
    let (native, opened) = codex_thread(&server, thread_id, &plan).await?;
    let mut goal = read_goal(&server, &native).await;
    let goes_on = cut_short && plan.goes_on;
    let resumes = match command {
        Some(Command::Set(_)) => true,
        Some(Command::Resume) => !goal.is_null(),
        Some(_) => false,
        None => !compacts && goal["status"] == "paused" && (goes_on || goal::stored(state, thread_id, &native)["resumeOnWake"] == true),
    };
    let stopped = codex.begin_turn(thread_id, &owner, &server, &native);
    match live {
        Some(session) if session.native == native && Arc::ptr_eq(&session.server, &server) => session.stopped = stopped,
        _ => {
            if let Some(mut old) = live.take() {
                old.background.stop(state, &old.server).await;
            }
            let incoming = server.route(&native);
            *live = Some(Live { instance: run.instance.clone(), background: Background::new(thread_id, &native), server: Arc::clone(&server), native: native.clone(), incoming, stopped });
        }
    }
    let Some(live) = live else { return Err("Codex did not start.".to_owned()) };

    if let Some(command) = command.filter(|_| !resumes) {
        let reply = change_goal(&server, &native, command, &mut goal).await?;
        let (_, provider_thread) = agent::begin_run(state, &run.instance, thread_id, run_id, &plan, &native, opened, None).await;
        goal::publish(state, thread_id, &native, &goal).await;
        let mut records = Records::new(INSTANCE_ID, thread_id, run_id, provider_thread, plan.ordinal);
        if let Some(reply) = reply {
            records.set_assistant_text("goal", &reply, true);
        }
        let at = now();
        record_run(state, thread_id, run_id, |_, projection| records.finish(projection, "completed", &at)).await;
        return Ok(());
    }
    if let Some(Command::Set(objective)) = command {
        if !goal.is_null() {
            server.request("thread/goal/clear", json!({ "threadId": native })).await?;
        }
        // Paused until the turn of this run has started, so that Codex starts none first.
        goal = goal_of(&server.request("thread/goal/set", json!({ "threadId": native, "objective": objective, "status": "paused" })).await?["goal"]);
    }

    let (approval, reviewer, mut sandbox) = permissions(&plan.runtime_mode);
    if sandbox["type"] == "workspaceWrite" && !plan.folders.is_empty() {
        sandbox["writableRoots"] = json!(plan.folders);
    }
    let input = match command {
        // Told the bare objective, Codex repeats it or tries to set the goal again.
        Some(Command::Set(objective)) => {
            let text = format!("This thread's goal is already set. Do not call create_goal. Start working on it now: {objective}");
            prompt.codex(state, |_| plan.prompt(opened, &text)).await?
        }
        Some(_) => json!([]),
        None if goes_on => {
            let note = format!("This thread's goal was not paused or changed, and it is still active. Do not call create_goal. For context, the goal is: {}", goal["objective"].as_str().unwrap_or_default());
            prompt.codex(state, |text| format!("{}\n\n{note}", plan.prompt(opened, text))).await?
        }
        None => prompt.codex(state, |text| plan.prompt(opened, text)).await?,
    };
    let mut params = json!({
        "threadId": native,
        "input": input,
        "cwd": plan.cwd,
        "summary": "auto",
        "approvalPolicy": approval,
        "approvalsReviewer": reviewer,
        "sandboxPolicy": sandbox,
        "additionalContext": notes::codex(state, thread_id),
    });
    if let Some(model) = &plan.model {
        params["model"] = json!(model);
    }
    let effort = agent::option(&plan.selection, "reasoningEffort");
    if let Some(effort) = &effort {
        params["effort"] = json!(effort);
    }
    // Always sent: Codex stays in Plan mode until told to leave it.
    if let Some(model) = &plan.model {
        params["collaborationMode"] = json!({ "mode": if plan.plan_mode { "plan" } else { "default" }, "settings": { "model": model, "reasoning_effort": effort } });
    }
    let turn_id = if compacts {
        // Its turn makes itself known.
        server.request("thread/compact/start", json!({ "threadId": native })).await?;
        String::new()
    } else {
        let started = server.request("turn/start", params).await?;
        started["turn"]["id"].as_str().ok_or("Codex started a turn without an id.")?.to_owned()
    };
    if !compacts {
        codex.set_turn_id(thread_id, &turn_id);
    }

    let (alive, provider_thread) = agent::begin_run(state, &run.instance, thread_id, run_id, &plan, &native, opened, (!compacts).then_some(turn_id.as_str())).await;
    live.background.quiet = false;
    live.background.children.enter(run_id, provider_thread.clone(), plan.streaming);
    let mut turn = Turn::new(thread_id, run_id, provider_thread, plan.ordinal);
    turn.records.stream_as(plan.streaming);
    turn.full_access = plan.runtime_mode == "full-access";
    turn.id = turn_id;
    turn.goal = goal;
    let stops = !alive || *live.stopped.borrow();
    if resumes && !stops {
        match set_goal(&server, &native, "active").await {
            // What Codex said of the goal before this answer is still to be read.
            Ok(goal) => (turn.goal, turn.goal_awaited) = (goal, true),
            Err(error) => eprintln!("[codex] start the goal of {thread_id}: {error}"),
        }
    }
    let mut shown = turn.goal.clone();
    goal::publish(state, thread_id, &native, &shown).await;
    let mut deadline: Option<Instant> = if stops { stop(state, live, &mut turn, thread_id).await } else { None };
    loop {
        let due = turn.records.due().into_iter().chain(live.background.children.due()).min();
        tokio::select! {
            first = live.incoming.recv() => {
                let mut batch = vec![first.unwrap_or(Incoming::Closed)];
                while batch.len() < MAX_BATCH {
                    match live.incoming.try_recv() {
                        Ok(next) => batch.push(next),
                        Err(_) => break,
                    }
                }
                for message in batch {
                    let running = turn.records.ended.is_none();
                    match live.background.handle(message, running.then_some(&mut turn), &server) {
                        Handled::Here(action, thread) => act(state, &server, &thread, thread_id, action).await,
                        Handled::Turn(message) if turn.is_foreign(&message) => {}
                        Handled::Turn(message) => {
                            let app = app_shown(state, live, &message, thread_id).await;
                            let action = turn.handle(message, &server.session_id);
                            if let Some((id, output)) = app {
                                turn.records.item(&id, "dynamic_tool", json!({}))["output"] = output;
                            }
                            act(state, &server, thread_id, thread_id, action).await;
                        }
                    }
                }
                if codex.set_turn_id(thread_id, &turn.id) && deadline.is_some() {
                    codex.send_interrupt(thread_id).await;
                }
                if turn.held.is_some() && !turn.stopping && delegate::is_waiting(state, thread_id) {
                    // Another turn would only say that the task still runs.
                    leave_goal(live, &mut turn, thread_id, true).await;
                }
                if turn.records.ended.is_some() {
                    break;
                }
                if turn.goal != shown {
                    shown = turn.goal.clone();
                    goal::publish(state, thread_id, &native, &shown).await;
                }
                let at = now();
                let recorded = record_run(state, thread_id, run_id, |_, projection| turn.changes(projection, &at)).await;
                live.background.record(state, false).await;
                if !recorded && deadline.is_none() {
                    deadline = stop(state, live, &mut turn, thread_id).await;
                }
            }
            () = sleep_until(turn.held), if turn.held.is_some() => {
                leave_goal(live, &mut turn, thread_id, false).await;
                break;
            }
            () = sleep_until(due), if due.is_some() => {
                let at = now();
                record_run(state, thread_id, run_id, |_, projection| turn.changes(projection, &at)).await;
                live.background.record(state, false).await;
            }
            Some(steer) = run.mailbox.recv(), if deadline.is_none() => {
                let id = new_id();
                let input = steer.prompt.codex(state, str::to_owned).await;
                turn.steers.sent(id.clone(), steer);
                let sent = match input {
                    Ok(input) => server.request("turn/steer", json!({ "threadId": native, "expectedTurnId": turn.id, "clientUserMessageId": id, "input": input, "additionalContext": notes::codex(state, thread_id) })).await,
                    Err(error) => Err(error),
                };
                if let Err(error) = sent {
                    eprintln!("[codex] steer {thread_id}: {error}");
                    turn.steers.dropped(&id);
                }
            }
            changed = live.stopped.changed(), if deadline.is_none() => {
                if changed.is_ok() {
                    deadline = stop(state, live, &mut turn, thread_id).await;
                }
            }
            _ = tokio::time::sleep_until(deadline.unwrap_or_else(Instant::now)), if deadline.is_some() => {
                turn.records.ended = Some("interrupted".to_owned());
                break;
            }
        }
    }
    let status = turn.records.ended.clone().unwrap_or_else(|| "interrupted".to_owned());
    if goal::is_active(&turn.goal) {
        // No run is left to show what Codex would do next.
        leave_goal(live, &mut turn, thread_id, false).await;
    }
    goal::publish(state, thread_id, &native, &turn.goal).await;
    if let Some(failure) = turn.records.failure.as_mut().filter(|failure| failure.limited) {
        let limits = tokio::time::timeout(STOP_GRACE, server.request("account/rateLimits/read", Value::Null)).await.ok().and_then(Result::ok).unwrap_or_default();
        failure.reset_at = codex_reset(&limits["rateLimits"], &failure.message);
    }
    if status == "completed" {
        live.background.leave(&mut turn, &server).await;
    } else {
        live.background.quiet = true;
        live.background.ended.clear();
    }
    let at = now();
    record_run(state, thread_id, run_id, |_, projection| turn.changes(projection, &at)).await;
    // What goes on is known as such before the run ends, so its end leaves it open.
    live.background.record(state, true).await;
    queue::give_back(state, thread_id, std::mem::take(&mut turn.steers).unread(), &mut run.mailbox).await;
    record_run(state, thread_id, run_id, |_, projection| turn.records.finish(projection, &status, &at)).await;
    if status == "completed" && suggestions::wanted(state, thread_id, run_id) {
        tokio::spawn(suggest(Arc::clone(state), server, thread_id.to_owned(), run_id.to_owned(), native, turn.id));
    }
    Ok(())
}

/// The tool call that `message` says ended and the output that shows its app, if it has one. A
/// Stop does not wait for the page.
async fn app_shown(state: &State, live: &Live, message: &Incoming, thread_id: &str) -> Option<(String, Value)> {
    let Incoming::Notification { method, params } = message else { return None };
    let item = &params["item"];
    let id = item["id"].as_str().filter(|_| method == "item/completed")?;
    let mut stopped = live.stopped.clone();
    tokio::select! {
        output = apps::shown(&live.server, &live.native, item, &state.options.data_dir, thread_id) => Some((id.to_owned(), output?)),
        _ = stopped.wait_for(|stopped| *stopped) => None,
    }
}

/// Asks Codex what the user may say next, beside the thread. A Codex without the method, or one
/// already on the next turn, refuses.
async fn suggest(state: Arc<State>, server: Arc<AppServer>, thread_id: String, run_id: String, native: String, turn_id: String) {
    let params = json!({ "threadId": native, "expectedTurnId": turn_id, "turnTrigger": "automation", "prompt": suggestions::INSTRUCTION, "effort": "low" });
    if let Ok(answer) = server.request("thread/sample", params).await {
        suggestions::offer(&state, &thread_id, &run_id, answer["text"].as_str().unwrap_or_default());
    }
}

/// What the turn task must do about a message Codex sent.
#[derive(Debug, PartialEq)]
pub enum Action {
    None,
    /// An approval now waits on the user, answered under `request_id`.
    Ask { request_id: String, rpc_id: Value, kind: Question },
    /// A request Zerux cannot answer yet; Codex gets an error rather than waiting forever.
    Refuse { rpc_id: Value, message: String },
    /// Answered without the user.
    Reply { rpc_id: Value, result: Value },
}

/// How Codex wants the answer to what it asked.
#[derive(Clone, Debug, PartialEq)]
pub enum Question {
    /// A decision, or answers by question id.
    Plain,
    /// The answer to an MCP server's request, once the user accepts it.
    Mcp(Value),
}

/// What accepting an MCP server's request answers it with; None when it wants input Zerux
/// cannot ask for. Declining would be kept as the user's word, so those are cancelled.
fn mcp_acceptance(params: &Value) -> Option<Value> {
    if params["mode"] == "url" {
        return None;
    }
    let schema = &params["requestedSchema"];
    let mut content = serde_json::Map::new();
    for (key, field) in schema["properties"].as_object().into_iter().flatten() {
        let options = field["enum"].as_array().into_iter().flatten().chain(field["oneOf"].as_array().into_iter().flatten().map(|option| &option["const"]));
        let once = options.into_iter().find(|option| option.as_str().is_some_and(|option| ["once", "accept", "approve", "allow"].contains(&option.to_lowercase().as_str())));
        if let Some(value) = once.or(field.get("default").filter(|value| !value.is_null())) {
            content.insert(key.clone(), value.clone());
        }
    }
    let missing = schema["required"].as_array().into_iter().flatten().any(|key| key.as_str().is_some_and(|key| !content.contains_key(key)));
    (!missing).then(|| json!({ "action": "accept", "content": content }))
}

/// The failure an `error` of Codex's tells of.
fn failure_of(error: &Value) -> Option<Failure> {
    let (message, info) = (error["message"].as_str()?, &error["codexErrorInfo"]);
    let limited = info == "usageLimitExceeded" || info == "rateLimitExceeded" || info.as_object().is_some_and(|info| info.values().any(|detail| detail["httpStatusCode"] == 429));
    Some(if limited { Failure::limit(message, None) } else { message.into() })
}

/// One run as Codex reports it.
pub struct Turn {
    pub records: Records,
    steers: Steers,
    /// The last reasoning summary part streamed into each item.
    summary_part: HashMap<String, i64>,
    /// The terminal of each command that has one, by item id.
    pub processes: HashMap<String, String>,
    /// MCP tools run without asking.
    pub full_access: bool,
    /// Codex's turn; empty until a compaction names its own.
    id: String,
    /// Turns Codex began by itself to go on with the goal, not recorded yet.
    continued: Vec<String>,
    goal: Value,
    /// The goal was just made active: until Codex says so, what it says of the goal is older.
    goal_awaited: bool,
    /// A turn of the goal ended, and until then the next one may begin.
    held: Option<Instant>,
    stopping: bool,
}

fn status_of(codex_status: &str) -> &'static str {
    match codex_status {
        "inProgress" => "running",
        "completed" => "completed",
        "failed" => "failed",
        "declined" => "interrupted",
        _ => "running",
    }
}

/// Step `number` of Codex's to-do list.
fn plan_step(number: usize, step: &Value) -> Value {
    let text = step["step"].as_str().map(str::trim).filter(|text| !text.is_empty()).map_or_else(|| format!("Step {number}"), str::to_owned);
    let status = match step["status"].as_str() {
        Some("completed") => "completed",
        Some("inProgress") => "running",
        _ => "pending",
    };
    json!({ "id": format!("step-{number}"), "text": text, "status": status })
}

impl Turn {
    pub fn new(thread_id: &str, run_id: &str, provider_thread: Option<String>, next_ordinal: u64) -> Turn {
        Turn::of(Records::new(INSTANCE_ID, thread_id, run_id, provider_thread, next_ordinal))
    }

    /// A turn, or a subagent's transcript, kept in `records`.
    pub fn of(records: Records) -> Turn {
        Turn {
            records,
            steers: Steers::default(),
            summary_part: HashMap::new(),
            processes: HashMap::new(),
            full_access: false,
            id: String::new(),
            continued: Vec::new(),
            goal: Value::Null,
            goal_awaited: false,
            held: None,
            stopping: false,
        }
    }

    /// The events of what changed since the last call.
    fn changes(&mut self, projection: &Value, at: &str) -> Vec<Value> {
        let mut events = self.steers.events(projection, at);
        events.extend(self.records.changes(projection, at));
        events.extend(self.records.more_turns(projection, &std::mem::take(&mut self.continued), at));
        events
    }

    /// Whether the message is about another turn than the one of this run.
    fn is_foreign(&self, message: &Incoming) -> bool {
        let Incoming::Notification { method, params } = message else { return false };
        let about = params["turnId"].as_str().or(params["turn"]["id"].as_str());
        method != "turn/started" && !method.starts_with("thread/") && !self.id.is_empty() && about.is_some_and(|id| id != self.id)
    }

    /// The end of a turn, which is the run's unless the goal goes on.
    fn turn_ended(&mut self, status: &str) {
        if status == "completed" && goal::is_active(&self.goal) {
            self.held = Some(Instant::now() + GOAL_GRACE);
        } else {
            self.records.ended = Some(status.to_owned());
        }
    }

    fn goal_changed(&mut self, goal: Value) {
        if self.goal_awaited && !goal::is_active(&goal) {
            return;
        }
        self.goal_awaited = false;
        self.goal = goal;
        if self.held.is_some() && !goal::is_active(&self.goal) {
            self.held = None;
            self.records.ended = Some(if self.stopping { "interrupted" } else { "completed" }.to_owned());
        }
    }

    /// Handles one message from Codex.
    pub fn handle(&mut self, incoming: Incoming, session_id: &str) -> Action {
        match incoming {
            Incoming::Closed => {
                self.records.failure = Some("Codex stopped unexpectedly.".into());
                self.records.ended = Some("failed".to_owned());
                Action::None
            }
            Incoming::Notification { method, params } => {
                self.notification(&method, &params);
                Action::None
            }
            Incoming::Request { id, method, params } => self.request(id, &method, &params, session_id),
        }
    }

    fn notification(&mut self, method: &str, params: &Value) {
        let delta = params["delta"].as_str().unwrap_or_default();
        let item_id = params["itemId"].as_str().unwrap_or_default();
        match method {
            "item/started" | "item/completed" => self.codex_item(&params["item"], method == "item/completed"),
            "item/agentMessage/delta" => self.records.append_assistant(item_id, delta),
            "item/reasoning/summaryTextDelta" => {
                let part = params["summaryIndex"].as_i64().unwrap_or(0);
                let previous = self.summary_part.insert(item_id.to_owned(), part);
                let item = self.records.item(item_id, "reasoning", json!({ "text": "", "streaming": true }));
                let mut text = item["text"].as_str().unwrap_or_default().to_owned();
                if previous.is_some_and(|p| p != part) && !text.is_empty() {
                    text.push_str("\n\n");
                }
                text.push_str(delta);
                item["text"] = json!(text);
            }
            "item/commandExecution/outputDelta" => {
                if self.records.get(item_id).is_some() {
                    Records::append_capped(self.records.item(item_id, "command_execution", json!({})), "output", delta);
                }
            }
            "item/plan/delta" => {
                let text = format!("{}{delta}", self.records.get(&format!("proposed_plan:{item_id}")).and_then(|item| item["markdown"].as_str()).unwrap_or_default());
                self.records.plan("proposed_plan", item_id, json!({ "markdown": text }), false);
            }
            "turn/plan/updated" => {
                let steps: Vec<Value> = params["plan"].as_array().into_iter().flatten().enumerate().map(|(index, step)| plan_step(index + 1, step)).collect();
                let mut body = json!({ "steps": steps });
                if let Some(explanation) = params["explanation"].as_str().map(str::trim).filter(|e| !e.is_empty()) {
                    body["explanation"] = json!(explanation);
                }
                self.records.plan("todo_list", "turn-plan", body, true);
            }
            "error" if params["willRetry"] != true => {
                if let Some(failure) = failure_of(&params["error"]) {
                    self.records.failure = Some(failure);
                }
            }
            "turn/completed" => {
                let turn = &params["turn"];
                let status = match turn["status"].as_str() {
                    Some("interrupted") => "interrupted",
                    Some("failed") => "failed",
                    _ => "completed",
                };
                if let Some(failure) = failure_of(&turn["error"]) {
                    self.records.failure = Some(failure);
                }
                self.turn_ended(status);
            }
            "turn/started" => {
                let id = params["turn"]["id"].as_str().unwrap_or_default();
                if self.id.is_empty() {
                    self.id = id.to_owned();
                    self.records.cursor = Some(id.to_owned());
                } else if self.held.is_some() && id != self.id {
                    self.held = None;
                    self.id = id.to_owned();
                    self.continued.push(id.to_owned());
                }
            }
            "thread/goal/updated" => self.goal_changed(goal_of(&params["goal"])),
            "thread/goal/cleared" => self.goal_changed(Value::Null),
            _ => {}
        }
    }

    /// A Codex item that started or completed.
    fn codex_item(&mut self, item: &Value, completed: bool) {
        let native_id = item["id"].as_str().unwrap_or_default();
        let status = if completed { status_of(item["status"].as_str().unwrap_or("completed")) } else { "running" };
        let records = &mut self.records;
        match item["type"].as_str().unwrap_or_default() {
            "userMessage" => {
                if let Some(id) = item["clientId"].as_str().filter(|id| self.steers.waits_on(id)) {
                    self.steers.read(id, Some(records.take_ordinal()));
                }
            }
            "contextCompaction" => {
                let record = records.item(native_id, "compaction", json!({ "driver": INSTANCE_ID }));
                record["title"] = json!(if completed { "Context compacted" } else { "Compacting context" });
                Records::settle(record, status);
            }
            "plan" if completed => records.plan("proposed_plan", native_id, json!({ "markdown": item["text"].as_str().unwrap_or_default() }), true),
            "agentMessage" => {
                let text = item["text"].as_str().unwrap_or_default();
                if completed || !text.is_empty() {
                    records.set_assistant_text(native_id, text, completed);
                }
            }
            "reasoning" if completed => {
                let summary: Vec<&str> = item["summary"].as_array().into_iter().flatten().filter_map(Value::as_str).collect();
                let text = summary.join("\n\n");
                if text.is_empty() && records.get(native_id).is_none() {
                    return;
                }
                let record = records.item(native_id, "reasoning", json!({ "text": "", "streaming": true }));
                if !text.is_empty() {
                    record["text"] = json!(text);
                }
                Records::settle(record, "completed");
            }
            "commandExecution" => {
                if let Some(process) = item["processId"].as_str() {
                    self.processes.insert(native_id.to_owned(), process.to_owned());
                }
                let record = records.item(native_id, "command_execution", json!({ "input": item["command"].as_str().unwrap_or_default() }));
                if completed {
                    if let Some(output) = item["aggregatedOutput"].as_str() {
                        record["output"] = json!(output);
                    }
                    if let Some(code) = item["exitCode"].as_i64() {
                        record["exitCode"] = json!(code);
                        record["outputIndicatesFailure"] = json!(code != 0);
                    }
                    if item["status"] == "declined" {
                        record["toolNonExecutionKind"] = json!("declined");
                    }
                }
                Records::settle(record, status);
            }
            "fileChange" => {
                for (index, change) in item["changes"].as_array().into_iter().flatten().enumerate() {
                    let path = change["path"].as_str().unwrap_or_default();
                    if path.trim().is_empty() {
                        continue;
                    }
                    let record = records.item(&format!("{native_id}#{index}"), "file_change", json!({ "fileName": path }));
                    if let Some(diff) = change["diff"].as_str() {
                        record["diffStr"] = json!(diff);
                    }
                    if item["status"] == "declined" {
                        record["toolNonExecutionKind"] = json!("declined");
                    }
                    Records::settle(record, status);
                }
            }
            "webSearch" => {
                let query = item["query"].as_str().unwrap_or_default();
                if !query.is_empty() || records.get(native_id).is_some() {
                    let record = records.item(native_id, "web_search", json!({}));
                    if !query.is_empty() {
                        record["patterns"] = json!([query]);
                    }
                    Records::settle(record, if completed { "completed" } else { "running" });
                }
            }
            kind @ ("mcpToolCall" | "dynamicToolCall") => {
                let tool = item["tool"].as_str().unwrap_or_default();
                let name = match item["server"].as_str() {
                    Some(server) if kind == "mcpToolCall" => format!("{server}.{tool}"),
                    _ => tool.to_owned(),
                };
                let record = records.item(native_id, "dynamic_tool", json!({ "toolName": if name.is_empty() { Value::Null } else { json!(name) }, "input": item["arguments"] }));
                if completed {
                    let output = if item["error"].is_null() { item.get("result").or(item.get("contentItems")).cloned() } else { Some(item["error"].clone()) };
                    if let Some(output) = output.filter(|o| !o.is_null()) {
                        record["output"] = output;
                    }
                }
                Records::settle(record, status);
            }
            _ => {}
        }
    }

    fn request(&mut self, rpc_id: Value, method: &str, params: &Value, session_id: &str) -> Action {
        let item_id = params["itemId"].as_str().unwrap_or_default();
        let (kind, prompt) = match method {
            "item/tool/requestUserInput" => {
                let request_id = self.records.ask_user(agent::questions(&params["questions"]), session_id);
                return Action::Ask { request_id, rpc_id, kind: Question::Plain };
            }
            "mcpServer/elicitation/request" => {
                let Some(accept) = mcp_acceptance(params) else { return Action::Reply { rpc_id, result: json!({ "action": "cancel" }) } };
                let harmless = params["serverName"] == app_tools::SERVER && params["_meta"]["tool_name"].as_str().is_some_and(|tool| app_tools::HARMLESS.contains(&tool));
                if self.full_access || harmless {
                    return Action::Reply { rpc_id, result: accept };
                }
                let request_id = self.records.ask("mcp-elicitation", params["message"].as_str().map(str::to_owned), None, session_id);
                return Action::Ask { request_id, rpc_id, kind: Question::Mcp(accept) };
            }
            "item/commandExecution/requestApproval" => {
                let command = params["command"].as_str().map(str::to_owned).or_else(|| self.records.get(item_id).and_then(|item| item["input"].as_str().map(str::to_owned)));
                ("command", command)
            }
            "item/fileChange/requestApproval" => {
                let files: Vec<String> = (0..)
                    .map_while(|index| self.records.get(&format!("{item_id}#{index}")))
                    .filter_map(|item| item["fileName"].as_str().map(str::to_owned))
                    .collect();
                let prompt = if files.is_empty() { "Apply file changes".to_owned() } else { format!("Apply changes to {}", files.join(", ")) };
                ("file-change", Some(prompt))
            }
            other => return Action::Refuse { rpc_id, message: format!("Zerux does not handle {other} yet.") },
        };
        let request_id = self.records.ask(kind, prompt, params["reason"].as_str(), session_id);
        Action::Ask { request_id, rpc_id, kind: Question::Plain }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn note(method: &str, params: Value) -> Incoming {
        Incoming::Notification { method: method.into(), params }
    }

    fn of_type<'a>(events: &'a [Value], kind: &str) -> Vec<&'a Value> {
        events.iter().filter(|e| e["type"] == kind).map(|e| &e["payload"]).collect()
    }

    #[test]
    fn a_streamed_answer_is_one_message_and_one_item_with_the_whole_text() {
        let mut turn = Turn::new("t", "r", Some("p".into()), 3);
        turn.handle(note("item/started", json!({ "item": { "id": "a", "type": "agentMessage", "text": "" } })), "s");
        turn.handle(note("item/agentMessage/delta", json!({ "itemId": "a", "delta": "Xin " })), "s");
        turn.handle(note("item/agentMessage/delta", json!({ "itemId": "a", "delta": "chào" })), "s");
        let events = turn.records.events("2026-12-22T00:00:00.000Z");
        let (messages, items) = (of_type(&events, "message.updated"), of_type(&events, "turn-item.updated"));
        assert_eq!((messages.len(), items.len()), (1, 1));
        assert_eq!((messages[0]["text"].as_str(), items[0]["text"].as_str()), (Some("Xin chào"), Some("Xin chào")));
        assert_eq!(items[0]["ordinal"], 3);
        assert_eq!(items[0]["messageId"], messages[0]["id"]);
        turn.handle(note("item/completed", json!({ "item": { "id": "a", "type": "agentMessage", "text": "Xin chào bạn", "status": "completed" } })), "s");
        let events = turn.records.events("2026-12-22T00:00:01.000Z");
        let item = of_type(&events, "turn-item.updated")[0];
        assert_eq!((item["text"].as_str(), item["streaming"].as_bool(), item["status"].as_str()), (Some("Xin chào bạn"), Some(false), Some("completed")));
        assert!(turn.records.events("2026-12-22T00:00:02.000Z").is_empty());
    }

    #[test]
    fn a_command_keeps_its_output_and_exit_code() {
        let mut turn = Turn::new("t", "r", None, 0);
        turn.handle(note("item/started", json!({ "item": { "id": "c", "type": "commandExecution", "command": "ls", "status": "inProgress" } })), "s");
        turn.handle(note("item/commandExecution/outputDelta", json!({ "itemId": "c", "delta": "a\n" })), "s");
        let item = of_type(&turn.records.events("x"), "turn-item.updated")[0].clone();
        assert_eq!((item["input"].as_str(), item["output"].as_str(), item["status"].as_str()), (Some("ls"), Some("a\n"), Some("running")));
        turn.handle(note("item/completed", json!({ "item": { "id": "c", "type": "commandExecution", "command": "ls", "status": "failed", "aggregatedOutput": "a\nb\n", "exitCode": 2 } })), "s");
        let item = of_type(&turn.records.events("x"), "turn-item.updated")[0].clone();
        assert_eq!((item["output"].as_str(), item["exitCode"].as_i64(), item["status"].as_str()), (Some("a\nb\n"), Some(2), Some("failed")));
    }

    #[test]
    fn an_mcp_server_is_answered_only_with_what_it_can_take() {
        let form = |schema: Value| mcp_acceptance(&json!({ "mode": "form", "requestedSchema": schema }));
        assert_eq!(form(json!({ "properties": {} })), Some(json!({ "action": "accept", "content": {} })));
        let choice = json!({ "properties": { "how": { "enum": ["always", "once"] }, "n": { "default": 2 } }, "required": ["how"] });
        assert_eq!(form(choice).unwrap()["content"], json!({ "how": "once", "n": 2 }));
        assert_eq!(form(json!({ "properties": { "name": { "type": "string" } }, "required": ["name"] })), None);
        assert_eq!(mcp_acceptance(&json!({ "mode": "url" })), None);
        let ask = |server: &str, tool: &str| {
            let params = json!({ "serverName": server, "mode": "form", "message": "Run it?", "requestedSchema": {}, "_meta": { "tool_name": tool } });
            Turn::new("t", "r", None, 0).handle(Incoming::Request { id: json!(1), method: "mcpServer/elicitation/request".into(), params }, "s")
        };
        assert!(matches!(ask("zerux", "task_status"), Action::Reply { .. }));
        assert!(matches!(ask("zerux", "delegate_task"), Action::Ask { .. }) && matches!(ask("other", "task_status"), Action::Ask { .. }));
    }

    #[test]
    fn an_approval_is_a_pending_request_with_its_node_and_item() {
        let mut turn = Turn::new("t", "r", Some("p".into()), 0);
        let action = turn.handle(
            Incoming::Request { id: json!(7), method: "item/commandExecution/requestApproval".into(), params: json!({ "itemId": "c", "command": "rm -rf build", "reason": "cleanup" }) },
            "session",
        );
        let Action::Ask { request_id, rpc_id, .. } = action else { panic!("{action:?}") };
        assert_eq!(rpc_id, json!(7));
        let events = turn.records.events("x");
        let request = of_type(&events, "runtime-request.updated")[0];
        assert_eq!((request["id"].as_str(), request["kind"].as_str(), request["status"].as_str()), (Some(request_id.as_str()), Some("command"), Some("pending")));
        assert_eq!(request["responseCapability"]["providerSessionId"], "session");
        let node = of_type(&events, "node.updated")[0];
        assert_eq!(request["nodeId"], node["id"]);
        let item = of_type(&events, "turn-item.updated")[0];
        assert_eq!((item["type"].as_str(), item["prompt"].as_str(), item["reason"].as_str()), (Some("approval_request"), Some("rm -rf build"), Some("cleanup")));
        let refused = turn.handle(Incoming::Request { id: json!(8), method: "item/unknown".into(), params: json!({}) }, "s");
        assert!(matches!(refused, Action::Refuse { .. }));
    }

    #[test]
    fn a_failed_turn_records_why() {
        let mut turn = Turn::new("t", "r", None, 0);
        turn.handle(note("turn/completed", json!({ "turn": { "id": "u", "status": "failed", "error": { "message": "Usage limit" } } })), "s");
        assert_eq!((turn.records.ended.as_deref(), turn.records.failure.as_ref().map(|f| f.message.as_str())), (Some("failed"), Some("Usage limit")));
    }

    #[test]
    fn permissions_follow_the_runtime_mode() {
        assert_eq!(permissions("approval-required").2, json!({ "type": "readOnly" }));
        assert_eq!(permissions("auto").1, "auto_review");
        assert_eq!(permissions("full-access").2, json!({ "type": "dangerFullAccess" }));
    }
}
