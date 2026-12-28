//! One run of a thread as a Claude turn. Each run starts its own `claude` process on the thread's
//! Claude session (`--session-id` for a new one, `--resume` after), sends the message, maps what
//! Claude streams back onto the UI's records (see [`Records`]), and closes the process when the
//! turn ends. A Claude process holds hundreds of MB, so Zerux does not keep it waiting between
//! messages.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use serde_json::{Value, json};
use tokio::sync::{mpsc, watch};
use tokio::time::Instant;

use super::{INSTANCE_ID, apps};
use super::background::{Background, Handled, WAKE_GRACE, starts_subagent};
use super::cli::{Cli, Incoming, Launch};
use crate::tools::Tools;
use crate::State;
use crate::agent::{self, Failure, Plan, Records};
use crate::attachments::prompt::Prompt;
use crate::app_tools::delegate;
use crate::goal;
use crate::handoff::Opened;
use crate::limit_recovery::reset_of;
use crate::live::{self, Next, notification};
use crate::instances;
use crate::mcp_apps::{notes::Unsaid, page::OUTPUT_KEY};
use crate::queue::{self, Steer, Steers};
use crate::suggestions;
use crate::threads::{new_id, now, record_run, sleep_until};
use crate::usage_limits::claude_event;

/// How long Claude gets to confirm a Stop before the run is ended without it.
const STOP_GRACE: Duration = Duration::from_secs(10);
/// Messages handled before the change is recorded, at most.
const MAX_BATCH: usize = 512;
/// What the CLI says when `--resume` names a session it does not have.
const NO_SESSION: &str = "No conversation found";

/// The message of a run Claude began by itself, about work it had left running.
const WAKE_TEXT: &str = "Background task completed.";
/// The message with Claude's guess of what the user says next, which follows the turn's end.
const SUGGESTION: &str = "prompt_suggestion";
const GUESS_GRACE: Duration = Duration::from_secs(20);
/// What Claude hears once its plan is recorded: the user goes on from there.
const PLAN_CAPTURED: &str = "The client captured your proposed plan. Stop here and wait for the user's feedback or implementation request in a later turn.";
const NO_APPROVALS: &str = "This tool requires approval in Plan mode, but approvals are disabled for this thread.";

/// Claude's permission mode for a thread's modes.
fn permission_mode(plan: &Plan) -> &'static str {
    match plan.runtime_mode.as_str() {
        _ if plan.plan_mode => "plan",
        "approval-required" => "default",
        "auto-accept-edits" => "acceptEdits",
        "auto" => "auto",
        _ => "bypassPermissions",
    }
}

/// The CLI arguments of a run: how it asks for permission, streams, and which session it
/// continues, branches or starts.
fn args(plan: &Plan, session_id: &str, opened: Opened, sources: &str) -> Vec<String> {
    let mode = permission_mode(plan);
    let mut args: Vec<String> = [
        "--permission-prompt-tool=stdio",
        "--include-partial-messages",
        "--setting-sources",
        sources,
        "--thinking=adaptive",
        "--thinking-display",
        "summarized",
        "--permission-mode",
        mode,
    ]
    .map(str::to_owned)
    .to_vec();
    if mode == "bypassPermissions" {
        args.push("--allow-dangerously-skip-permissions".to_owned());
    }
    let mut flag = |name: &str, value: &str| args.extend([name.to_owned(), value.to_owned()]);
    for folder in &plan.folders {
        flag("--add-dir", folder);
    }
    match (opened, &plan.fork) {
        (Opened::Resumed, _) => {
            flag("--resume", session_id);
            // After a rewind: without the messages past this one.
            if let Some(head) = &plan.native_head {
                flag("--resume-session-at", head);
            }
        }
        (Opened::Forked, Some(fork)) => {
            flag("--resume", &fork.native);
            flag("--resume-session-at", &fork.turn);
            flag("--session-id", session_id);
            args.push("--fork-session".to_owned());
        }
        _ => flag("--session-id", session_id),
    }
    if let Some(model) = plan.model.as_deref().filter(|m| *m != "default") {
        args.extend(["--model".to_owned(), model.to_owned()]);
    }
    if let Some(effort) = agent::option(&plan.selection, "effort").filter(|e| e != "default") {
        args.extend(["--effort".to_owned(), effort]);
    }
    if let Some(allowed) = plan.tools.claude_allowed() {
        args.extend(["--allowedTools".to_owned(), allowed]);
    }
    if let Some(settings) = plan.tools.claude_settings() {
        args.extend(["--settings".to_owned(), settings.to_string()]);
    }
    args
}

/// Starts the run on Claude; it ends by itself, or by Stop through [`super::Claude::interrupt`].
/// What the user sends meanwhile arrives in `mailbox`. A process still busy with background work
/// of the thread takes the run itself.
pub fn start(state: Arc<State>, instance: String, thread_id: String, run_id: String, prompt: Prompt, mailbox: mpsc::UnboundedReceiver<Steer>) {
    let Some(next) = state.claude.sessions.hand(&thread_id, Next { instance, run_id, prompt, mailbox }) else { return };
    tokio::spawn(async move {
        let lane = state.claude.lane(&thread_id);
        let _lane = lane.lock().await;
        let mut runs = state.claude.sessions.open(&thread_id);
        session(&state, &thread_id, next, &mut runs).await;
        state.claude.end_run(&thread_id);
        for next in state.claude.sessions.close(&thread_id, runs) {
            start(Arc::clone(&state), next.instance, thread_id.clone(), next.run_id, next.prompt, next.mailbox);
        }
    });
}

/// A process and what it does beside the turns it is given.
struct Live {
    instance: String,
    cli: Arc<Cli>,
    incoming: mpsc::UnboundedReceiver<Incoming>,
    /// Claude's session.
    native: String,
    /// Names the process: the session the UI answers approvals in.
    process_id: String,
    background: Background,
    stopped: watch::Receiver<bool>,
    /// What the process was started or last set to.
    model: Option<String>,
    mode: &'static str,
    effort: Option<String>,
    cwd: String,
    folders: Vec<String>,
    tools: Tools,
    /// The process was asked to guess the user's next message after each turn.
    guesses: bool,
    /// Until when it may say its guess after the last turn.
    guess_until: Option<Instant>,
    /// A turn Claude began by itself, up to where it was noticed.
    begun: Vec<Value>,
    goal: Value,
}

/// Runs `first`, and what follows as long as the process has work of its own.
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
            Some(run) => {
                state.claude.set_waiting(thread_id, false);
                next = run;
            }
            None => break,
        }
    }
    if let Some(live) = live {
        end(state, live).await;
    }
}

/// Closes the process; what it still ran in the background ends with it.
async fn end(state: &State, mut live: Live) {
    live.cli.close().await;
    live.background.lose(state).await;
}

/// Follows the background work between runs, until the next run or the end of the work.
async fn idle(state: &Arc<State>, thread_id: &str, live: &mut Live, runs: &mut mpsc::UnboundedReceiver<Next>) -> Option<Next> {
    let mut quiet: Option<Instant> = None;
    // A turn of Claude's own that has no run to show it: the thread was busy with something else.
    let mut unseen = false;
    loop {
        if *live.stopped.borrow() {
            return None;
        }
        if live.background.working() {
            quiet = None;
        } else if !live.background.owes_turn() && !unseen {
            quiet = live.guess_until.max(live.cli.apps_until());
            if quiet.is_none() {
                return None;
            }
        } else if quiet.is_none() {
            quiet = Some(Instant::now() + WAKE_GRACE);
        }
        state.claude.set_waiting(thread_id, !live.background.working());
        let due = live.background.children.due();
        tokio::select! {
            () = sleep_until(due), if due.is_some() => live.background.record(state, true).await,
            message = live.incoming.recv() => {
                let Some(Incoming::Message(message)) = message else { return None };
                note_usage(state, &live.instance, &message);
                if answer_hook(state, &live.cli, thread_id, &live.goal, &message).await {
                    continue;
                }
                if message["type"] == SUGGESTION {
                    if live.guess_until.take().is_some() {
                        suggestions::offer(state, thread_id, &live.background.run_id, message["suggestion"].as_str().unwrap_or_default());
                    }
                    continue;
                }
                // The text of the notice goes before the reports are cleared by the turn itself.
                let begins = message["parent_tool_use_id"].is_null() && matches!(message["type"].as_str(), Some("assistant" | "stream_event"));
                if begins && !unseen {
                    let notice = notification(&live.background.take_reports());
                    match live::wake(state, thread_id, &live.instance, WAKE_TEXT, notice).await {
                        Some(run) => {
                            live.begun.push(message);
                            return Some(run);
                        }
                        None => unseen = true,
                    }
                }
                if message["type"] == "result" {
                    unseen = false;
                }
                match live.background.handle(&message, None, &live.process_id) {
                    Handled::Here(action, thread) => act(state, &live.cli, &thread, thread_id, action).await,
                    // Nobody would see the question.
                    Handled::Turn if message["type"] == "control_request" => {
                        let id = message["request_id"].as_str().unwrap_or_default();
                        let _ = live.cli.respond(id, Err("No run shows this request.".to_owned())).await;
                    }
                    Handled::Turn if message["type"] == "control_cancel_request" => state.claude.withdraw(message["request_id"].as_str().unwrap_or_default()),
                    Handled::Turn => {}
                }
                live.background.record(state, true).await;
                state.claude.set_commands(thread_id, live.background.commands());
            }
            run = runs.recv() => return run,
            changed = live.stopped.changed() => if changed.is_err() { return None },
            _ = tokio::time::sleep_until(quiet.unwrap_or_else(Instant::now)), if quiet.is_some() => {
                // An app asked for something meanwhile.
                if live.cli.apps_until().is_none() {
                    return None;
                }
                (quiet, unseen, live.guess_until) = (None, false, None);
            }
        }
    }
}

/// Does what a message asks for. `thread` shows it; `owner` runs the process.
async fn act(state: &State, cli: &Arc<Cli>, thread: &str, owner: &str, action: Action) {
    match action {
        Action::None => {}
        Action::Ask(ask) => state.claude.wait_for_answer(ask, cli, thread, owner),
        Action::Refuse { request_id, message } => {
            let _ = cli.respond(&request_id, Err(message)).await;
        }
        Action::Deny { request_id, message } => {
            let _ = cli.respond(&request_id, Ok(json!({ "behavior": "deny", "message": message }))).await;
        }
        Action::Withdraw { request_id } => state.claude.withdraw(&request_id),
    }
}

/// Starts the CLI on the session and sends `initialize`. A session the CLI no longer has
/// (its history was deleted) is replaced by a new one.
async fn open(state: &State, instance: &str, thread_id: &str, plan: &Plan) -> Result<(Arc<Cli>, mpsc::UnboundedReceiver<Incoming>, String, Opened), String> {
    let program = instances::program(state, instance).await?;
    let sources = super::setting_sources(&program);
    let continued = match (&plan.native_thread, &plan.fork) {
        (Some(id), _) => Some((id.clone(), Opened::Resumed)),
        (None, Some(_)) => Some((new_id(), Opened::Forked)),
        (None, None) => None,
    };
    let mut attempts = continued.into_iter().chain([(new_id(), Opened::New)]);
    loop {
        let Some((session_id, opened)) = attempts.next() else { return Err("Claude could not open the session.".to_owned()) };
        let args = args(plan, &session_id, opened, sources);
        let launch = Launch { program: program.clone(), cwd: PathBuf::from(&plan.cwd), args, thread_id: Some(thread_id.to_owned()) };
        let (cli, mut incoming) = Cli::start(&launch)?;
        match cli.request(json!({ "subtype": "initialize", "hooks": { "Stop": [{ "matcher": null, "hookCallbackIds": [STOP_HOOK] }] }, "promptSuggestions": suggestions::enabled(state) })).await {
            Ok(_) => {
                // Not on the command line, where other programs could read their secrets. An
                // error may quote them too.
                if let Some(servers) = plan.tools.claude_servers() {
                    if cli.request(json!({ "subtype": "mcp_set_servers", "servers": servers })).await.is_err() {
                        eprintln!("[claude] {thread_id}: MCP servers of the settings were not taken");
                    }
                }
                return Ok((cli, incoming, session_id, opened));
            }
            Err(error) => {
                cli.close().await;
                let mut stderr = String::new();
                while let Ok(message) = incoming.try_recv() {
                    if let Incoming::Closed { stderr: text } = message {
                        stderr = text;
                    }
                }
                if opened != Opened::New && stderr.contains(NO_SESSION) {
                    eprintln!("[claude] session {session_id} is gone; starting a new one");
                    continue;
                }
                return Err(if stderr.is_empty() { format!("Claude did not start: {error}") } else { format!("Claude did not start: {stderr}") });
            }
        }
    }
}

/// Sets a running process to what the run asks for. False when it cannot take the run.
async fn adjust(live: &mut Live, instance: &str, plan: &Plan) -> bool {
    let same = live.instance == instance && plan.native_thread.as_deref() == Some(live.native.as_str()) && plan.native_head.is_none() && plan.cwd == live.cwd && plan.folders == live.folders && plan.tools == live.tools;
    if !same {
        return false;
    }
    let mode = permission_mode(plan);
    if mode != live.mode {
        if live.cli.request(json!({ "subtype": "set_permission_mode", "mode": mode })).await.is_err() {
            return false;
        }
        live.mode = mode;
    }
    if plan.model != live.model {
        let model = plan.model.as_deref().filter(|model| *model != "default");
        if live.cli.request(json!({ "subtype": "set_model", "model": model })).await.is_err() {
            return false;
        }
        live.model = plan.model.clone();
    }
    let effort = agent::option(&plan.selection, "effort").filter(|effort| effort != "default");
    if effort != live.effort {
        if live.cli.request(json!({ "subtype": "apply_flag_settings", "settings": { "effortLevel": effort } })).await.is_err() {
            return false;
        }
        live.effort = effort;
    }
    true
}

/// One run: in the process that is there, else in a new one, which is left in `live`.
async fn drive(state: &Arc<State>, thread_id: &str, run: &mut Next, live: &mut Option<Live>) -> Result<(), String> {
    let plan = agent::plan(state, thread_id, &run.run_id, &run.instance)?;
    let stopped = state.claude.begin_run(thread_id, &run.instance);
    let mut opened = Opened::Resumed;
    if let Some(session) = live {
        session.stopped = stopped.clone();
        if session.begun.is_empty() && !adjust(session, &run.instance, &plan).await {
            if let Some(old) = live.take() {
                end(state, old).await;
            }
        }
    }
    if live.is_none() {
        let (cli, incoming, native, how) = open(state, &run.instance, thread_id, &plan).await?;
        opened = how;
        *live = Some(Live {
            goal: if how == Opened::Resumed { goal::stored(state, thread_id, &native) } else { Value::Null },
            instance: run.instance.clone(),
            cli,
            incoming,
            native,
            process_id: new_id(),
            background: Background::new(thread_id),
            stopped,
            model: plan.model.clone(),
            mode: permission_mode(&plan),
            effort: agent::option(&plan.selection, "effort").filter(|effort| effort != "default"),
            cwd: plan.cwd.clone(),
            folders: plan.folders.clone(),
            tools: plan.tools.clone(),
            guesses: suggestions::enabled(state),
            guess_until: None,
            begun: Vec::new(),
        });
    }
    let Some(session) = live else { return Err("Claude did not start.".to_owned()) };
    state.claude.attach(thread_id, &session.cli, &session.native, &session.cwd);
    let result = turn(state, thread_id, run, &plan, session, opened).await;
    if result.is_err() {
        if let Some(live) = live.take() {
            end(state, live).await;
        }
    }
    result
}

async fn turn(state: &Arc<State>, thread_id: &str, run: &mut Next, plan: &Plan, live: &mut Live, opened: Opened) -> Result<(), String> {
    let run_id = run.run_id.as_str();
    live.guess_until = None;
    let cli = Arc::clone(&live.cli);
    let begun = std::mem::take(&mut live.begun);
    let own = !begun.is_empty();
    let prompt_id = new_id();
    if !own {
        let content = run.prompt.claude(state, thread_id, opened == Opened::New, |text| plan.prompt(opened, text)).await?;
        let notes = Unsaid::new(state, thread_id, &live.native, plan.native_head.is_some(), &run.prompt.text);
        cli.send_user(notes.ahead_of(content), &prompt_id, false).await?;
        notes.told(state, thread_id, &live.native);
    }
    let (alive, provider_thread) = agent::begin_run(state, &run.instance, thread_id, run_id, plan, &live.native, opened, None).await;
    live.background.run_id = run_id.to_owned();
    live.background.children.enter(run_id, provider_thread.clone(), plan.streaming);
    let mut turn = Turn::new(thread_id, run_id, provider_thread, plan.ordinal);
    turn.records.stream_as(plan.streaming);
    let mut guess: Option<String> = None;
    turn.goal = live.goal.clone();
    turn.asked = (!own).then_some(prompt_id);
    turn.own = own;
    turn.refuse_tools = plan.plan_mode && plan.runtime_mode == "full-access";
    turn.tasks = plan.steps.iter().filter(|step| step["id"].as_str().is_some_and(|id| id.starts_with(TASK))).cloned().collect();

    let interrupt = |turn: &mut Turn| {
        turn.interrupted = true;
        let cli = Arc::clone(&cli);
        tokio::spawn(async move {
            if let Err(error) = cli.request(json!({ "subtype": "interrupt" })).await {
                eprintln!("[claude] interrupt: {error}");
            }
        });
        Some(Instant::now() + STOP_GRACE)
    };
    let mut deadline = if !alive || *live.stopped.borrow() { interrupt(&mut turn) } else { None };
    let mut early: Vec<Incoming> = begun.into_iter().map(Incoming::Message).collect();
    loop {
        let due = turn.records.due().into_iter().chain(live.background.children.due()).min();
        tokio::select! {
            batch = next_batch(&mut early, &mut live.incoming) => {
                for message in batch {
                    if let Incoming::Message(message) = &message {
                        note_usage(state, &live.instance, message);
                    }
                    if let Incoming::Message(message) = &message && message["type"] == SUGGESTION {
                        // One that comes before the turn's end is a late one of the turn before.
                        if turn.records.ended.is_some() {
                            guess = message["suggestion"].as_str().map(str::to_owned);
                        }
                        continue;
                    }
                    if let Incoming::Message(message) = &message && answer_hook(state, &cli, thread_id, &turn.goal, message).await {
                        continue;
                    }
                    let taken = match &message {
                        Incoming::Message(message) => live.background.handle(message, Some(&mut turn), &live.process_id),
                        Incoming::Closed { .. } => Handled::Turn,
                    };
                    match taken {
                        Handled::Here(action, thread) => act(state, &cli, &thread, thread_id, action).await,
                        // Messages past the end of the turn belong to the next one.
                        Handled::Turn if turn.records.ended.is_some() => live.begun.extend(match message {
                            Incoming::Message(message) => Some(message),
                            Incoming::Closed { .. } => None,
                        }.filter(begins_turn)),
                        Handled::Turn => {
                            let shown = apps_shown(state, live, &turn, &message, thread_id).await;
                            let action = turn.handle(message, &live.process_id);
                            for (id, output) in shown {
                                turn.records.item(&id, "dynamic_tool", json!({}))["output"] = output;
                            }
                            act(state, &cli, thread_id, thread_id, action).await;
                        }
                    }
                }
                if turn.records.ended.is_some() {
                    break;
                }
                if turn.goal != live.goal {
                    live.goal = turn.goal.clone();
                    goal::publish(state, thread_id, &live.native, &live.goal).await;
                }
                let at = now();
                let recorded = record_run(state, thread_id, run_id, |_, projection| {
                    let mut events = turn.steers.events(projection, &at);
                    events.extend(turn.records.changes(projection, &at));
                    events
                })
                .await;
                live.background.record(state, false).await;
                state.claude.set_commands(thread_id, live.background.commands());
                if !recorded && deadline.is_none() {
                    deadline = interrupt(&mut turn);
                }
            }
            () = sleep_until(due), if due.is_some() => {
                let at = now();
                record_run(state, thread_id, run_id, |_, projection| turn.records.changes(projection, &at)).await;
                live.background.record(state, false).await;
            }
            Some(steer) = run.mailbox.recv(), if deadline.is_none() => {
                let id = new_id();
                let content = steer.prompt.claude(state, thread_id, false, str::to_owned).await;
                let notes = Unsaid::new(state, thread_id, &live.native, false, &steer.prompt.text);
                turn.steers.sent(id.clone(), steer);
                let sent = match content {
                    Ok(content) => {
                        let sent = cli.send_user(notes.ahead_of(content), &id, true).await;
                        if sent.is_ok() {
                            notes.told(state, thread_id, &live.native);
                        }
                        sent
                    }
                    Err(error) => Err(error),
                };
                if let Err(error) = sent {
                    eprintln!("[claude] steer {thread_id}: {error}");
                    turn.steers.dropped(&id);
                }
            }
            changed = live.stopped.changed(), if deadline.is_none() => {
                if changed.is_ok() {
                    deadline = interrupt(&mut turn);
                }
            }
            _ = tokio::time::sleep_until(deadline.unwrap_or_else(Instant::now)), if deadline.is_some() => {
                turn.records.ended = Some("interrupted".to_owned());
                break;
            }
        }
    }
    let status = turn.records.ended.clone().unwrap_or_else(|| "interrupted".to_owned());
    if goal::is_active(&turn.goal) && turn.goal_checked && status == "completed" && !live.background.working() {
        turn.goal = json!({ "objective": turn.goal["objective"], "status": "complete", "checks": turn.goal["checks"].as_u64().unwrap_or(0) });
    }
    if turn.goal != live.goal {
        live.goal = turn.goal.clone();
        goal::publish(state, thread_id, &live.native, &live.goal).await;
    }
    let at = now();
    record_run(state, thread_id, run_id, |_, projection| {
        let mut events = turn.steers.events(projection, &at);
        events.extend(turn.records.changes(projection, &at));
        events
    })
    .await;
    // What goes on is known as such before the run ends, so its end leaves it open.
    live.background.record(state, true).await;
    queue::give_back(state, thread_id, std::mem::take(&mut turn.steers).unread(), &mut run.mailbox).await;
    record_run(state, thread_id, run_id, |_, projection| turn.records.finish(projection, &status, &at)).await;
    match guess {
        Some(guess) => suggestions::offer(state, thread_id, run_id, &guess),
        None if status == "completed" && live.guesses && suggestions::wanted(state, thread_id, run_id) => live.guess_until = Some(Instant::now() + GUESS_GRACE),
        None => {}
    }
    Ok(())
}

/// The tool calls answered in `message` that show an app, with the output that does. A Stop does
/// not wait for the pages.
async fn apps_shown(state: &State, live: &Live, turn: &Turn, message: &Incoming, thread_id: &str) -> Vec<(String, Value)> {
    let mut shown = Vec::new();
    let Incoming::Message(message) = message else { return shown };
    if message["type"] != "user" || !message["parent_tool_use_id"].is_null() {
        return shown;
    }
    let answers = message["message"]["content"].as_array().map_or(&[][..], Vec::as_slice);
    let mut stopped = live.stopped.clone();
    for block in answers.iter().filter(|block| block["type"] == "tool_result" && block["is_error"] != true) {
        let Some((id, name)) = block["tool_use_id"].as_str().and_then(|id| Some((id, turn.tool_name(id)?))) else { continue };
        // The structured answer is that of the message's one tool call.
        let result = Some(&message["tool_use_result"]).filter(|result| !result.is_null() && answers.len() == 1).unwrap_or(&block["content"]);
        tokio::select! {
            output = apps::shown(&live.cli, name, result, &state.options.data_dir, thread_id) => shown.extend(output.map(|output| (id.to_owned(), output))),
            _ = stopped.wait_for(|stopped| *stopped) => return shown,
        }
    }
    shown
}

/// Keeps what Claude says of the account's limits for the UI's bars.
fn note_usage(state: &State, instance: &str, message: &Value) {
    if message["type"] == "rate_limit_event" {
        state.providers.limits.told(instance, claude_event(&message["rate_limit_info"]).into_iter().collect());
    }
}

/// The next messages, those kept in `early` first.
async fn next_batch(early: &mut Vec<Incoming>, incoming: &mut mpsc::UnboundedReceiver<Incoming>) -> Vec<Incoming> {
    if !early.is_empty() {
        return std::mem::take(early);
    }
    let mut batch = vec![incoming.recv().await.unwrap_or(Incoming::Closed { stderr: String::new() })];
    while batch.len() < MAX_BATCH {
        match incoming.try_recv() {
            Ok(next) => batch.push(next),
            Err(_) => break,
        }
    }
    batch
}

/// Whether Claude says something itself with `message`, not one of its subagents.
fn begins_turn(message: &Value) -> bool {
    message["parent_tool_use_id"].is_null() && matches!(message["type"].as_str(), Some("assistant" | "stream_event"))
}

/// A tool call waiting on the user's approval.
#[derive(Debug)]
pub struct Ask {
    /// The runtime request id the UI answers.
    pub request_id: String,
    /// The CLI's `can_use_tool` request.
    pub cli_request_id: String,
    pub tool_name: String,
    pub input: Value,
    /// The CLI's own "always allow" rules for this call.
    pub suggestions: Value,
}

/// What the run must do about a message Claude sent.
#[derive(Debug)]
pub enum Action {
    None,
    Ask(Ask),
    /// A request Zerux cannot answer yet; Claude gets an error rather than waiting forever.
    Refuse { request_id: String, message: String },
    /// A tool call answered without asking the user.
    Deny { request_id: String, message: &'static str },
    /// Claude took back its question `request_id` (the CLI request id).
    Withdraw { request_id: String },
}

/// A content block of the message being streamed.
enum Block {
    Text(String),
    Thinking(String),
    Tool { id: String, name: String, json: String },
}

/// What a tool is in the timeline: its item type and, when it asks first, its request kind.
fn classify(name: &str) -> (&'static str, &'static str) {
    let normalized: String = name.chars().filter(|c| !c.is_whitespace() && *c != '_' && *c != '-').collect::<String>().to_lowercase();
    match normalized.as_str() {
        "bash" | "powershell" => ("command_execution", "command"),
        "edit" | "multiedit" | "write" | "notebookedit" => ("file_change", "file-change"),
        "webfetch" | "websearch" => ("web_search", "command"),
        "read" | "glob" | "grep" | "ls" => ("dynamic_tool", "file-read"),
        _ => ("dynamic_tool", "command"),
    }
}

/// These show as a question, as a plan and as a subagent, not as tool calls.
fn is_shown_otherwise(name: &str) -> bool {
    matches!(name, "AskUserQuestion" | "ExitPlanMode") || starts_subagent(name)
}

/// Claude Code asks this hook before it ends a turn.
const STOP_HOOK: &str = "stop";

/// Answers the hook; whether `message` asked it. A goal would prompt Claude again and again
/// while work it handed on through Zerux runs, whose end wakes the thread.
async fn answer_hook(state: &State, cli: &Cli, thread_id: &str, goal: &Value, message: &Value) -> bool {
    if message["type"] != "control_request" || message["request"]["subtype"] != "hook_callback" {
        return false;
    }
    let waits = goal::is_active(goal) && delegate::is_waiting(state, thread_id);
    let _ = cli.respond(message["request_id"].as_str().unwrap_or_default(), Ok(if waits { json!({ "continue": false }) } else { json!({}) })).await;
    true
}

const GOAL_SET: &str = "Goal set: ";
const GOAL_CLEARED: &str = "Goal cleared: ";

/// The text of a message the CLI wrote itself, not the model.
fn synthetic_text(message: &Value) -> Option<String> {
    let own = message["type"] == "assistant" && message["parent_tool_use_id"].is_null() && message["message"]["model"] == "<synthetic>";
    own.then(|| result_text(&message["message"]["content"]).trim().to_owned())
}

/// The goal after `message`, when that changes it: the CLI tells of
/// goals only in what it writes into the conversation.
fn next_goal(goal: &Value, message: &Value) -> Option<Value> {
    if message["type"] == "system" {
        let dropped = message["subtype"] == "informational" && message["content"].as_str().is_some_and(|text| text.starts_with("Goal cleared after an unrecoverable error ("));
        return dropped.then_some(Value::Null);
    }
    if message["type"] == "assistant" {
        let text = synthetic_text(message)?;
        if let Some(objective) = text.strip_prefix(GOAL_SET) {
            return Some(json!({ "objective": objective.trim(), "status": "active", "checks": 0 })).filter(|goal| goal["objective"] != "");
        }
        if text.starts_with(GOAL_CLEARED) || text.starts_with("No goal set") {
            return Some(Value::Null);
        }
        // "Goal active: <objective> (not yet evaluated)" or "(3 turns)".
        let (objective, state) = text.strip_prefix("Goal active: ")?.split_once(')').and_then(|(line, _)| line.rsplit_once(" ("))?;
        let checks = if state == "not yet evaluated" { 0 } else { state.split_once(" turn")?.0.parse::<u64>().ok()? };
        let mut next = if goal["objective"] == objective { goal.clone() } else { json!({ "objective": objective }) };
        (next["status"], next["checks"]) = (json!("active"), json!(checks));
        return Some(next);
    }
    if message["type"] != "user" || !message["parent_tool_use_id"].is_null() || message["isSynthetic"] != true {
        return None;
    }
    let text = result_text(&message["message"]["content"]);
    let check = text.strip_prefix("Stop hook feedback:\n")?.strip_prefix(&format!("[{}]: ", goal["objective"].as_str()?))?;
    let mut next = goal.clone();
    (next["status"], next["checks"], next["lastCheck"]) = (json!("active"), json!(goal["checks"].as_u64().unwrap_or(0) + 1), json!(check.trim()));
    Some(next)
}

/// The id of a to-do step that is one of Claude's tasks starts with this.
const TASK: &str = "task-";

fn step_status(status: &Value) -> Option<&'static str> {
    match status.as_str()? {
        "pending" => Some("pending"),
        "in_progress" => Some("running"),
        "completed" => Some("completed"),
        _ => None,
    }
}

fn trimmed(value: &Value) -> Option<&str> {
    value.as_str().map(str::trim).filter(|text| !text.is_empty())
}

/// The to-do list a `TodoWrite` call writes.
fn todo_steps(input: &Value) -> Vec<Value> {
    let todos = input["todos"].as_array().into_iter().flatten().enumerate();
    todos.filter_map(|(index, todo)| Some(json!({ "id": format!("todo-{index}"), "text": trimmed(&todo["content"])?, "status": step_status(&todo["status"]).unwrap_or("pending") }))).collect()
}

/// `tasks` after a task tool answered with `result`, its structured answer, or `text`. None
/// when the list stays as it was.
fn apply_task_tool(tasks: &[Value], name: &str, input: &Value, result: &Value, text: &str) -> Option<Vec<Value>> {
    let step = |id: &str, text: &str, status: &str| json!({ "id": format!("{TASK}{id}"), "text": text, "status": status });
    let mut next = tasks.to_vec();
    match name {
        "TaskList" => {
            let listed = result["tasks"].as_array()?;
            next = listed.iter().filter_map(|task| Some(step(trimmed(&task["id"])?, trimmed(&task["subject"])?, step_status(&task["status"])?))).collect();
        }
        "TaskCreate" => {
            // "Task #3 created successfully: <subject>"
            let said = text.strip_prefix("Task #").and_then(|rest| rest.split_once(" created successfully: "));
            let id = trimmed(&result["task"]["id"]).or(said.map(|(id, _)| id))?;
            let subject = trimmed(&result["task"]["subject"]).or(said.map(|(_, subject)| subject.trim())).or(trimmed(&input["subject"]))?;
            next.push(step(id, subject, "pending"));
        }
        "TaskUpdate" => {
            let id = format!("{TASK}{}", trimmed(&input["taskId"])?);
            let index = next.iter().position(|task| task["id"] == id.as_str()).filter(|_| result["success"] != false)?;
            if input["status"] == "deleted" {
                next.remove(index);
            } else {
                if let Some(subject) = trimmed(&input["subject"]) {
                    next[index]["text"] = json!(subject);
                }
                if let Some(status) = step_status(&input["status"]) {
                    next[index]["status"] = json!(status);
                }
            }
        }
        _ => return None,
    }
    (next != tasks).then_some(next)
}

fn file_of(input: &Value) -> Option<&str> {
    ["file_path", "notebook_path", "path"].iter().find_map(|key| input[key].as_str()).filter(|path| !path.is_empty())
}

fn lines_with(prefix: char, text: &str) -> String {
    text.lines().map(|line| format!("{prefix}{line}\n")).collect()
}

/// The change an editing tool makes, as diff lines.
fn change_text(name: &str, input: &Value) -> Option<String> {
    let edit = |edit: &Value| -> String {
        format!("{}{}", lines_with('-', edit["old_string"].as_str().unwrap_or_default()), lines_with('+', edit["new_string"].as_str().unwrap_or_default()))
    };
    match name {
        "Edit" => Some(edit(input)),
        "MultiEdit" => Some(input["edits"].as_array().into_iter().flatten().map(edit).collect::<Vec<_>>().join("\n")),
        "Write" => input["content"].as_str().map(|content| lines_with('+', content)),
        "NotebookEdit" => input["new_source"].as_str().map(|source| lines_with('+', source)),
        _ => None,
    }
    .filter(|text| !text.is_empty())
}

/// The text of a tool result's content: a string, or its text blocks.
pub fn result_text(content: &Value) -> String {
    match content {
        Value::String(text) => text.clone(),
        Value::Array(blocks) => blocks.iter().filter_map(|block| block["text"].as_str()).collect::<Vec<_>>().join("\n"),
        _ => String::new(),
    }
}

/// One run as Claude reports it.
pub struct Turn {
    pub records: Records,
    /// The API message being streamed, and its blocks by index.
    message: String,
    blocks: HashMap<u64, Block>,
    /// Messages whose text came through stream events, so the full message adds nothing.
    streamed: HashSet<String>,
    /// Each tool call's tool name, by tool use id.
    tools: HashMap<String, String>,
    /// Commands that go on after their tool call answered; their rows stay open.
    left: HashSet<String>,
    /// Claude's task list, as to-do steps.
    tasks: Vec<Value>,
    /// Plan mode without approvals: a tool that would ask is denied.
    refuse_tools: bool,
    steers: Steers,
    /// The message that began the turn, until Claude is known to have read it. None in a turn
    /// Claude began itself.
    asked: Option<String>,
    /// Claude began the turn itself.
    own: bool,
    /// Claude answered, and goes on with a steered message it had not read by then.
    held: bool,
    /// Set by Stop: the turn's end is an interruption, whatever Claude calls it.
    pub interrupted: bool,
    /// The usage limits that turn Claude away, with when each is over.
    limits: HashMap<String, Option<String>>,
    /// Claude's last message says a limit was hit.
    limited: bool,
    goal: Value,
    /// Claude worked on the goal in this turn, so the turn's end means it was found met.
    goal_checked: bool,
    /// The row of the compaction going on.
    compaction: Option<String>,
}

impl Turn {
    pub fn new(thread_id: &str, run_id: &str, provider_thread: Option<String>, next_ordinal: u64) -> Turn {
        Turn::of(Records::new(INSTANCE_ID, thread_id, run_id, provider_thread, next_ordinal))
    }

    /// A turn, or a subagent's transcript, kept in `records`.
    pub fn of(records: Records) -> Turn {
        Turn {
            records,
            message: String::new(),
            blocks: HashMap::new(),
            streamed: HashSet::new(),
            tools: HashMap::new(),
            left: HashSet::new(),
            tasks: Vec::new(),
            refuse_tools: false,
            steers: Steers::default(),
            asked: None,
            own: false,
            held: false,
            interrupted: false,
            limits: HashMap::new(),
            limited: false,
            goal: Value::Null,
            goal_checked: false,
            compaction: None,
        }
    }

    fn track_goal(&mut self, message: &Value) {
        if message["type"] == "assistant" && message["parent_tool_use_id"].is_null() && message["message"]["model"] != "<synthetic>" && goal::is_active(&self.goal) {
            self.goal_checked = true;
        }
        // Claude Code overrode the goal to end the turn.
        if message["type"] == "system" && message["subtype"] == "notification" && message["key"] == "stop-hook-block-cap" {
            self.goal_checked = false;
        }
        if message["type"] == "result" && !matches!(message["terminal_reason"].as_str(), None | Some("completed")) {
            self.goal_checked = false;
        }
        if let Some(goal) = next_goal(&self.goal, message) {
            self.goal = goal;
        }
    }

    /// What the CLI says of a compaction: that one runs, how it ended.
    fn compacting(&mut self, message: &Value) {
        let done = message["subtype"] == "compact_boundary";
        let result = message["compact_result"].as_str();
        if done || message["status"] == "compacting" {
            let native = self.compaction.clone().unwrap_or_else(|| message["uuid"].as_str().map_or_else(new_id, str::to_owned));
            let item = self.records.item(&native, "compaction", json!({ "driver": INSTANCE_ID }));
            item["title"] = json!(if done { "Context compacted" } else { "Compacting context" });
            for (key, field) in [("beforeTokenCount", "pre_tokens"), ("afterTokenCount", "post_tokens")] {
                if let Some(tokens) = message["compact_metadata"][field].as_u64().filter(|tokens| *tokens > 0) {
                    item[key] = json!(tokens);
                }
            }
            Records::settle(item, if done { "completed" } else { "running" });
            self.compaction = (!done).then_some(native);
        } else if let Some(native) = self.compaction.clone().filter(|_| result.is_some_and(|result| result != "success")) {
            let failed = !self.interrupted;
            let item = self.records.item(&native, "compaction", json!({}));
            item["title"] = json!(if failed { "Context compaction failed" } else { "Context compaction stopped" });
            if let Some(error) = message["compact_error"].as_str().filter(|_| failed) {
                item["summary"] = json!(error);
            }
            Records::settle(item, if failed { "failed" } else { "interrupted" });
            self.compaction = None;
        }
    }

    /// Leaves the row of command `tool` open when its tool call answers.
    pub fn leave(&mut self, tool: &str) {
        self.left.insert(tool.to_owned());
    }

    pub fn tool_name(&self, id: &str) -> Option<&str> {
        self.tools.get(id).map(String::as_str)
    }

    /// The timeline item of tool call `id`, with what its input says (once known).
    fn tool(&mut self, id: &str, name: &str, input: &Value) {
        self.tools.insert(id.to_owned(), name.to_owned());
        if is_shown_otherwise(name) {
            return;
        }
        let known = input.as_object().is_some_and(|fields| !fields.is_empty());
        if name == "TodoWrite" && known {
            self.records.plan("todo_list", id, json!({ "steps": todo_steps(input) }), true);
        }
        let (kind, _) = classify(name);
        let item = self.records.item(id, kind, json!({}));
        match kind {
            "command_execution" => {
                item["input"] = json!(input["command"].as_str().unwrap_or_default());
                if let Some(description) = input["description"].as_str() {
                    item["title"] = json!(description);
                }
            }
            "file_change" => {
                if let Some(path) = file_of(input) {
                    item["fileName"] = json!(path);
                }
                if let Some(diff) = change_text(name, input) {
                    item["diffStr"] = json!(diff);
                }
            }
            "web_search" => {
                if let Some(target) = input["query"].as_str().or(input["url"].as_str()) {
                    item["patterns"] = json!([target]);
                }
            }
            _ => {
                item["toolName"] = json!(name);
                // A tool without arguments never says more: the row needs an input all the same.
                if known || item["input"].is_null() {
                    item["input"] = if known { input.clone() } else { json!({}) };
                }
            }
        }
    }

    /// `structured` is the result as data, which some tools give beside its text.
    fn tool_result(&mut self, block: &Value, structured: &Value) {
        let Some(id) = block["tool_use_id"].as_str() else { return };
        let Some(name) = self.tools.get(id).filter(|name| !is_shown_otherwise(name) && !self.left.contains(id)).cloned() else { return };
        let failed = block["is_error"] == true;
        let text = result_text(&block["content"]);
        let (kind, _) = classify(&name);
        let item = self.records.item(id, kind, json!({}));
        match kind {
            "command_execution" => {
                Records::append_capped(item, "output", &text);
                item["outputIndicatesFailure"] = json!(failed);
            }
            // Only Zerux says that a row shows an app, never what a server answers.
            "dynamic_tool" if text.contains(OUTPUT_KEY) => item["output"] = json!({ "result": text }),
            "dynamic_tool" if !text.is_empty() => item["output"] = json!(text),
            _ => {}
        }
        Records::settle(item, if failed { "failed" } else { "completed" });
        let input = &item["input"];
        if let Some(tasks) = apply_task_tool(&self.tasks, &name, input, structured, &text).filter(|_| !failed) {
            self.records.plan("todo_list", "tasks", json!({ "steps": tasks }), true);
            self.tasks = tasks;
        }
    }

    /// What `message` says about the steered messages: read, or put aside unread.
    fn note_steers(&mut self, message: &Value) {
        let mut read = Vec::new();
        if message["type"] == "command_lifecycle" {
            let id = message["command_uuid"].as_str().unwrap_or_default();
            match message["state"].as_str() {
                Some("started") => read.push(id),
                Some("cancelled" | "discarded" | "refused") => self.steers.dropped(id),
                _ => {}
            }
        } else {
            let listed = message["user_message_uuids"].as_array().into_iter().flatten();
            read.extend(listed.chain([&message["user_message_uuid"]]).filter_map(Value::as_str));
        }
        for id in read {
            if self.asked.as_deref() == Some(id) {
                self.asked = None;
            }
            if self.steers.waits_on(id) {
                // A result names it only after the reply, too late to place it before.
                let ordinal = (message["type"] != "result").then(|| self.records.take_ordinal());
                self.steers.read(id, ordinal);
                self.held = false;
            }
        }
        if self.held && !self.steers.waiting() {
            self.records.ended = Some("completed".to_owned());
        }
    }

    /// Handles one message from Claude. `session_id` names the process the UI answers in.
    pub fn handle(&mut self, incoming: Incoming, session_id: &str) -> Action {
        let message = match incoming {
            Incoming::Message(message) => message,
            Incoming::Closed { stderr } => {
                if self.records.ended.is_none() {
                    let why = stderr.lines().last().unwrap_or("").trim().to_owned();
                    self.records.failure = Some(if why.is_empty() { "Claude stopped unexpectedly.".into() } else { format!("Claude stopped unexpectedly: {why}").into() });
                    self.records.ended = Some(if self.interrupted { "interrupted" } else { "failed" }.to_owned());
                }
                return Action::None;
            }
        };
        self.note_steers(&message);
        self.track_goal(&message);
        match message["type"].as_str().unwrap_or_default() {
            "stream_event" => self.stream_event(&message["event"]),
            "system" if message["subtype"] == "compact_boundary" || message["subtype"] == "status" => self.compacting(&message),
            // The goal's row says it.
            "assistant" if synthetic_text(&message).is_some_and(|text| text.starts_with(GOAL_SET) || text.starts_with(GOAL_CLEARED)) => {}
            "assistant" => {
                if let Some(id) = message["uuid"].as_str() {
                    self.records.cursor = Some(id.to_owned());
                }
                self.limited = message["error"] == "rate_limit";
                self.assistant(&message["message"]);
            }
            "rate_limit_event" => self.note_limit(&message["rate_limit_info"]),
            "user" => {
                for block in message["message"]["content"].as_array().into_iter().flatten() {
                    if block["type"] == "tool_result" {
                        self.tool_result(block, &message["tool_use_result"]);
                    }
                }
            }
            "result" => self.result(&message),
            "control_request" => return self.control_request(&message, session_id),
            "control_cancel_request" => {
                if let Some(id) = message["request_id"].as_str() {
                    return Action::Withdraw { request_id: id.to_owned() };
                }
            }
            _ => {}
        }
        Action::None
    }

    fn stream_event(&mut self, event: &Value) {
        let index = event["index"].as_u64().unwrap_or(0);
        match event["type"].as_str().unwrap_or_default() {
            "message_start" => {
                self.message = event["message"]["id"].as_str().unwrap_or_default().to_owned();
                self.streamed.insert(self.message.clone());
                self.blocks.clear();
            }
            "content_block_start" => {
                let block = &event["content_block"];
                let native = |kind: &str| format!("{}:{kind}:{index}", self.message);
                let started = match block["type"].as_str().unwrap_or_default() {
                    "text" => {
                        let id = native("text");
                        self.records.append_assistant(&id, block["text"].as_str().unwrap_or_default());
                        Block::Text(id)
                    }
                    "thinking" => {
                        let id = native("thinking");
                        self.records.item(&id, "reasoning", json!({ "text": block["thinking"].as_str().unwrap_or_default(), "streaming": true }));
                        Block::Thinking(id)
                    }
                    "tool_use" => {
                        let (id, name) = (block["id"].as_str().unwrap_or_default().to_owned(), block["name"].as_str().unwrap_or_default().to_owned());
                        self.tool(&id, &name, &block["input"]);
                        Block::Tool { id, name, json: String::new() }
                    }
                    _ => return,
                };
                self.blocks.insert(index, started);
            }
            "content_block_delta" => {
                let delta = &event["delta"];
                match (self.blocks.get_mut(&index), delta["type"].as_str()) {
                    (Some(Block::Text(id)), Some("text_delta")) => {
                        let id = id.clone();
                        self.records.append_assistant(&id, delta["text"].as_str().unwrap_or_default());
                    }
                    (Some(Block::Thinking(id)), Some("thinking_delta")) => {
                        let id = id.clone();
                        let item = self.records.item(&id, "reasoning", json!({}));
                        let text = format!("{}{}", item["text"].as_str().unwrap_or_default(), delta["thinking"].as_str().unwrap_or_default());
                        item["text"] = json!(text);
                    }
                    (Some(Block::Tool { json, .. }), Some("input_json_delta")) => json.push_str(delta["partial_json"].as_str().unwrap_or_default()),
                    _ => {}
                }
            }
            "content_block_stop" => match self.blocks.remove(&index) {
                Some(Block::Text(id)) => {
                    let text = self.records.get(&id).and_then(|item| item["text"].as_str()).unwrap_or_default().to_owned();
                    self.records.set_assistant_text(&id, &text, true);
                }
                Some(Block::Thinking(id)) => Records::settle(self.records.item(&id, "reasoning", json!({})), "completed"),
                Some(Block::Tool { id, name, json }) => {
                    if let Ok(input) = serde_json::from_str::<Value>(&json) {
                        self.tool(&id, &name, &input);
                    }
                }
                None => {}
            },
            _ => {}
        }
    }

    /// A whole assistant message: tool calls with their full input, and the text of a message
    /// that did not stream (an error Claude writes itself, such as "Not logged in").
    fn assistant(&mut self, message: &Value) {
        let id = message["id"].as_str().unwrap_or_default().to_owned();
        let streamed = self.streamed.contains(&id);
        for (index, block) in message["content"].as_array().into_iter().flatten().enumerate() {
            match block["type"].as_str().unwrap_or_default() {
                "tool_use" => {
                    let (tool_id, name) = (block["id"].as_str().unwrap_or_default(), block["name"].as_str().unwrap_or_default());
                    self.tool(tool_id, name, &block["input"]);
                }
                "text" if !streamed => self.records.set_assistant_text(&format!("{id}:text:{index}"), block["text"].as_str().unwrap_or_default(), true),
                "thinking" if !streamed => {
                    let item = self.records.item(&format!("{id}:thinking:{index}"), "reasoning", json!({ "text": block["thinking"].as_str().unwrap_or_default() }));
                    Records::settle(item, "completed");
                }
                _ => {}
            }
        }
    }

    fn result(&mut self, result: &Value) {
        // The end of a turn Claude had begun about its background work before it read the message.
        let about_work = result["origin"]["kind"] == "task-notification";
        if about_work && !self.own && !self.interrupted && (self.asked.is_some() || result["num_turns"] == 0) {
            return;
        }
        let ok = result["subtype"] == "success" && result["is_error"] != true;
        let errors: Vec<&str> = result["errors"].as_array().into_iter().flatten().filter_map(Value::as_str).collect();
        let status = if ok {
            // A result that names the messages it answered leaves the others to a next one.
            let names = !result["user_message_uuid"].is_null() || result["user_message_uuids"].as_array().is_some_and(|ids| !ids.is_empty());
            if names && self.steers.waiting() && !self.interrupted {
                self.held = true;
                return;
            }
            "completed"
        } else if self.interrupted || errors.iter().any(|e| e.to_lowercase().contains("interrupt")) {
            "interrupted"
        } else {
            let why = result["result"].as_str().filter(|r| !r.trim().is_empty()).map(str::to_owned).unwrap_or_else(|| errors.join("\n"));
            self.records.failure = Some(match self.usage_limit(result) {
                Some(reset) => Failure::limit(if why.trim().is_empty() { "Claude usage limit reached.".to_owned() } else { why }, reset),
                None if why.trim().is_empty() => "Claude ended the turn with an error.".into(),
                None => why.into(),
            });
            "failed"
        };
        self.records.ended = Some(status.to_owned());
    }

    /// Whether a usage limit ended the turn, and when it is over: every limit hit has to be.
    fn usage_limit(&self, result: &Value) -> Option<Option<String>> {
        let named = |key: &str, limits: &[&str]| result[key].as_str().is_none_or(|value| limits.contains(&value));
        let refused = named("terminal_reason", &["api_error", "blocking_limit"]) && (result["api_error_status"].is_null() || result["api_error_status"] == 429);
        if !refused || (self.limits.is_empty() && !self.limited) {
            return None;
        }
        Some(self.limits.values().cloned().collect::<Option<Vec<_>>>().and_then(|resets| resets.into_iter().max()))
    }

    /// Claude's word on one of the account's limits.
    fn note_limit(&mut self, info: &Value) {
        let kind = info["rateLimitType"].as_str().unwrap_or("unknown").to_owned();
        let paid = matches!(info["overageStatus"].as_str(), Some("allowed" | "allowed_warning")) || info["isUsingOverage"] == true || info["overageInUse"] == true;
        if info["status"] == "rejected" && !paid {
            self.limits.insert(kind, reset_of(&info["resetsAt"]));
        } else {
            self.limits.remove(&kind);
        }
    }

    fn control_request(&mut self, message: &Value, session_id: &str) -> Action {
        let request_id = message["request_id"].as_str().unwrap_or_default().to_owned();
        let request = &message["request"];
        let subtype = request["subtype"].as_str().unwrap_or_default();
        if subtype != "can_use_tool" {
            return Action::Refuse { request_id, message: format!("Zerux does not handle {subtype} yet.") };
        }
        let name = request["tool_name"].as_str().unwrap_or_default().to_owned();
        let input = request["input"].clone();
        let tool_id = request["tool_use_id"].as_str();
        if let Some(tool_id) = tool_id {
            self.tool(tool_id, &name, &input);
        }
        if name == "AskUserQuestion" {
            let runtime_request = self.records.ask_user(agent::questions(&input["questions"]), session_id);
            return Action::Ask(Ask { request_id: runtime_request, cli_request_id: request_id, tool_name: name, input, suggestions: Value::Null });
        }
        if name == "ExitPlanMode" {
            if let Some(plan) = trimmed(&input["plan"]) {
                self.records.plan("proposed_plan", tool_id.unwrap_or(&request_id), json!({ "markdown": plan }), true);
            }
            return Action::Deny { request_id, message: PLAN_CAPTURED };
        }
        if self.refuse_tools {
            return Action::Deny { request_id, message: NO_APPROVALS };
        }
        let (_, kind) = classify(&name);
        let prompt = match kind {
            "command" if classify(&name).0 == "command_execution" => input["command"].as_str().map(str::to_owned),
            "file-change" => Some(file_of(&input).map_or_else(|| "Apply file changes".to_owned(), |path| format!("Apply changes to {path}"))),
            _ => Some(match file_of(&input).or(input["pattern"].as_str()).or(input["url"].as_str()).or(input["query"].as_str()) {
                Some(target) => format!("{name} {target}"),
                None => format!("Use {name}"),
            }),
        };
        let reason = request["decision_reason"].as_str().or(request["title"].as_str());
        let runtime_request = self.records.ask(kind, prompt, reason, session_id);
        Action::Ask(Ask { request_id: runtime_request, cli_request_id: request_id, tool_name: name, input, suggestions: request["permission_suggestions"].clone() })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn message(value: Value) -> Incoming {
        Incoming::Message(value)
    }

    fn event(value: Value) -> Incoming {
        message(json!({ "type": "stream_event", "parent_tool_use_id": null, "event": value }))
    }

    fn of_type<'a>(events: &'a [Value], kind: &str) -> Vec<&'a Value> {
        events.iter().filter(|e| e["type"] == kind).map(|e| &e["payload"]).collect()
    }

    #[test]
    fn streamed_text_and_thinking_become_one_message_and_one_reasoning_item() {
        let mut turn = Turn::new("t", "r", Some("p".into()), 0);
        turn.handle(event(json!({ "type": "message_start", "message": { "id": "m1" } })), "s");
        turn.handle(event(json!({ "type": "content_block_start", "index": 0, "content_block": { "type": "thinking", "thinking": "" } })), "s");
        turn.handle(event(json!({ "type": "content_block_delta", "index": 0, "delta": { "type": "thinking_delta", "thinking": "Hmm" } })), "s");
        turn.handle(event(json!({ "type": "content_block_stop", "index": 0 })), "s");
        turn.handle(event(json!({ "type": "content_block_start", "index": 1, "content_block": { "type": "text", "text": "" } })), "s");
        for piece in ["Xin ", "chào"] {
            turn.handle(event(json!({ "type": "content_block_delta", "index": 1, "delta": { "type": "text_delta", "text": piece } })), "s");
        }
        turn.handle(event(json!({ "type": "content_block_stop", "index": 1 })), "s");
        // The whole message repeats the streamed text; it must not show twice.
        turn.handle(message(json!({ "type": "assistant", "parent_tool_use_id": null, "message": { "id": "m1", "content": [{ "type": "text", "text": "Xin chào" }] } })), "s");
        let events = turn.records.events("x");
        let messages = of_type(&events, "message.updated");
        assert_eq!(messages.len(), 1);
        assert_eq!((messages[0]["text"].as_str(), messages[0]["streaming"].as_bool()), (Some("Xin chào"), Some(false)));
        let items = of_type(&events, "turn-item.updated");
        assert_eq!(items.iter().map(|i| i["type"].as_str().unwrap()).collect::<Vec<_>>(), ["reasoning", "assistant_message"]);
        assert_eq!((items[0]["text"].as_str(), items[0]["status"].as_str()), (Some("Hmm"), Some("completed")));
    }

    #[test]
    fn a_bash_call_asks_then_shows_its_output() {
        let mut turn = Turn::new("t", "r", None, 0);
        turn.handle(message(json!({ "type": "assistant", "parent_tool_use_id": null, "message": { "id": "m1", "content": [
            { "type": "tool_use", "id": "tu1", "name": "Bash", "input": { "command": "ls", "description": "List files" } }
        ] } })), "s");
        let action = turn.handle(
            message(json!({ "type": "control_request", "request_id": "c1", "request": {
                "subtype": "can_use_tool", "tool_name": "Bash", "input": { "command": "ls" }, "tool_use_id": "tu1", "permission_suggestions": [{ "type": "addRules" }]
            } })),
            "proc",
        );
        let Action::Ask(ask) = action else { panic!("{action:?}") };
        assert_eq!((ask.cli_request_id.as_str(), ask.tool_name.as_str()), ("c1", "Bash"));
        let events = turn.records.events("x");
        let request = of_type(&events, "runtime-request.updated")[0];
        assert_eq!((request["kind"].as_str(), request["responseCapability"]["providerSessionId"].as_str()), (Some("command"), Some("proc")));
        let approval = of_type(&events, "turn-item.updated").into_iter().find(|i| i["type"] == "approval_request").unwrap();
        assert_eq!(approval["prompt"], "ls");
        turn.handle(message(json!({ "type": "user", "parent_tool_use_id": null, "message": { "content": [
            { "type": "tool_result", "tool_use_id": "tu1", "content": "a.txt\n", "is_error": false }
        ] } })), "s");
        let item = of_type(&turn.records.events("x"), "turn-item.updated")[0].clone();
        assert_eq!((item["type"].as_str(), item["input"].as_str(), item["output"].as_str(), item["status"].as_str()), (Some("command_execution"), Some("ls"), Some("a.txt\n"), Some("completed")));
        assert_eq!(item["title"], "List files");
    }

    #[test]
    fn an_edit_is_a_file_change_with_its_diff() {
        let mut turn = Turn::new("t", "r", None, 0);
        turn.handle(event(json!({ "type": "message_start", "message": { "id": "m1" } })), "s");
        turn.handle(event(json!({ "type": "content_block_start", "index": 0, "content_block": { "type": "tool_use", "id": "e1", "name": "Edit", "input": {} } })), "s");
        for piece in [r#"{"file_path":"/a/b.rs","old_s"#, r#"tring":"x","new_string":"y"}"#] {
            turn.handle(event(json!({ "type": "content_block_delta", "index": 0, "delta": { "type": "input_json_delta", "partial_json": piece } })), "s");
        }
        turn.handle(event(json!({ "type": "content_block_stop", "index": 0 })), "s");
        let item = of_type(&turn.records.events("x"), "turn-item.updated")[0].clone();
        assert_eq!((item["type"].as_str(), item["fileName"].as_str(), item["diffStr"].as_str()), (Some("file_change"), Some("/a/b.rs"), Some("-x\n+y\n")));
    }

    #[test]
    fn results_end_the_turn() {
        let mut turn = Turn::new("t", "r", None, 0);
        turn.handle(message(json!({ "type": "result", "subtype": "success", "is_error": true, "result": "Not logged in · Please run /login" })), "s");
        assert_eq!((turn.records.ended.as_deref(), turn.records.failure.as_ref().map(|f| f.message.as_str())), (Some("failed"), Some("Not logged in · Please run /login")));
        let mut stopped = Turn::new("t", "r", None, 0);
        stopped.interrupted = true;
        stopped.handle(message(json!({ "type": "result", "subtype": "error_during_execution", "is_error": true, "errors": ["aborted"] })), "s");
        assert_eq!(stopped.records.ended.as_deref(), Some("interrupted"));
        let mut done = Turn::new("t", "r", None, 0);
        done.handle(message(json!({ "type": "result", "subtype": "success", "is_error": false })), "s");
        assert_eq!(done.records.ended.as_deref(), Some("completed"));
    }

    #[test]
    fn a_turn_goes_on_for_a_steered_message_it_had_not_read() {
        let mut turn = Turn::new("t", "r", None, 0);
        let steer = |id: &str| Steer { message_id: id.into(), prompt: Prompt::default() };
        turn.steers.sent("u1".into(), steer("m1"));
        let result = |ids: Value| message(json!({ "type": "result", "subtype": "success", "is_error": false, "user_message_uuids": ids }));
        turn.handle(result(json!(["u0"])), "s");
        assert_eq!(turn.records.ended, None);
        turn.handle(message(json!({ "type": "command_lifecycle", "command_uuid": "u1", "state": "started" })), "s");
        turn.steers.sent("u2".into(), steer("m2"));
        turn.handle(result(json!(["u1"])), "s");
        assert_eq!(turn.records.ended, None);
        // Claude put the second one aside: the turn is over, the message goes back to the queue.
        turn.handle(message(json!({ "type": "command_lifecycle", "command_uuid": "u2", "state": "discarded" })), "s");
        assert_eq!(turn.records.ended.as_deref(), Some("completed"));
        assert_eq!(turn.steers.unread().iter().map(|s| s.message_id.as_str()).collect::<Vec<_>>(), ["m2"]);
    }

    #[test]
    fn task_tools_keep_one_list() {
        let run = |tasks: &[Value], name: &str, input: Value, result: Value, text: &str| apply_task_tool(tasks, name, &input, &result, text);
        let one = run(&[], "TaskCreate", json!({ "subject": "A" }), json!({ "task": { "id": "1", "subject": "A" } }), "").unwrap();
        let two = run(&one, "TaskCreate", json!({}), Value::Null, "Task #2 created successfully: B").unwrap();
        let done = run(&two, "TaskUpdate", json!({ "taskId": "1", "status": "completed" }), json!({ "success": true }), "").unwrap();
        assert_eq!(done, [json!({ "id": "task-1", "text": "A", "status": "completed" }), json!({ "id": "task-2", "text": "B", "status": "pending" })]);
        assert_eq!(run(&done, "TaskUpdate", json!({ "taskId": "1", "status": "completed" }), json!({ "success": true }), ""), None);
        assert_eq!(run(&done, "TaskUpdate", json!({ "taskId": "2", "status": "deleted" }), Value::Null, "").unwrap().len(), 1);
    }

    #[test]
    fn a_plan_is_recorded_and_its_tool_denied() {
        let mut turn = Turn::new("t", "r", None, 0);
        let ask = |name: &str, input: Value| message(json!({ "type": "control_request", "request_id": "c", "request": { "subtype": "can_use_tool", "tool_name": name, "tool_use_id": "x", "input": input } }));
        assert!(matches!(turn.handle(ask("ExitPlanMode", json!({ "plan": "# Do it" })), "s"), Action::Deny { .. }));
        let events = turn.records.events("x");
        assert_eq!(of_type(&events, "plan.updated")[0]["markdown"], "# Do it");
        assert_eq!(of_type(&events, "turn-item.updated").iter().map(|i| i["type"].as_str().unwrap()).collect::<Vec<_>>(), ["proposed_plan"]);
    }

    #[test]
    fn unknown_requests_are_refused() {
        let mut turn = Turn::new("t", "r", None, 0);
        let refused = turn.handle(message(json!({ "type": "control_request", "request_id": "c2", "request": { "subtype": "hook_callback" } })), "s");
        assert!(matches!(refused, Action::Refuse { .. }));
    }

    #[test]
    fn runs_name_their_session_and_mode() {
        let fork = Some(crate::handoff::Fork { native: "s0".into(), turn: "m0".into() });
        let plan = Plan { model: Some("default".into()), selection: json!({ "options": [{ "id": "effort", "value": "high" }] }), runtime_mode: "full-access".into(), native_head: Some("m1".into()), fork, ..Plan::default() };
        let forked = args(&plan, "s1", Opened::Forked, "user").join(" ");
        assert!(forked.contains("--resume s0 --resume-session-at m0 --session-id s1 --fork-session"), "{forked}");
        let planning = args(&Plan { runtime_mode: "full-access".into(), plan_mode: true, ..Plan::default() }, "s1", Opened::New, "user").join(" ");
        assert!(planning.contains("--permission-mode plan --session-id s1"), "{planning}");
        let joined = args(&plan, "s1", Opened::New, "user,project,local").join(" ");
        assert!(joined.contains("--permission-mode bypassPermissions --allow-dangerously-skip-permissions --session-id s1"), "{joined}");
        assert!(joined.contains("--effort high") && !joined.contains("--model"), "{joined}");
        let resumed = args(&Plan { runtime_mode: "approval-required".into(), ..plan }, "s1", Opened::Resumed, "project,local").join(" ");
        assert!(resumed.contains("--setting-sources project,local --thinking=adaptive") && resumed.contains("--permission-mode default --resume s1 --resume-session-at m1") && !joined.contains("--resume-session-at"), "{resumed}");
    }
}
