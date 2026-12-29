//! One run of a thread as an ACP prompt: the agent is started on the thread's session, set to the
//! run's model and mode, prompted, and what it reports becomes the UI's records.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use serde_json::{Value, json};
use tokio::sync::{mpsc, watch};
use tokio::time::Instant;

use super::client::{Terminals, command_line, read_text_file};
use super::config::{DEFAULT_MODEL, MODE_OPTION, Setup, web_url};
use super::form::Form;
use super::policy::{self, Policy, Verdict};
use super::rpc::{Connection, Failure, Incoming, Launch, NO_METHOD};
use super::session::{Agent, CALL_WAIT};
use super::{ANTIGRAVITY_MODEL, Approval, accounts, antigravity, is_antigravity, is_omp, DRIVER, Question, launch, message_of, omp};
use crate::mcp_apps::notes::Unsaid;
use crate::acp_mcp_call::{self, redacted};
use crate::app_tools;
use crate::local_servers::THREAD_ENV;
use crate::paths;
use crate::State;
use crate::agent::{self, Failure as RunFailure, Plan, Records};
use crate::limit_recovery::{antigravity_limit, omp_limit};
use crate::attachments::prompt::Prompt;
use crate::goal;
use crate::handoff::Opened;
use crate::instances;
use crate::providers;
use crate::queue::{self, Steer};
use crate::threads::{new_id, now, record_run, sleep_until};

/// How long the agent gets to confirm a Stop before the run is ended without it.
const STOP_GRACE: Duration = Duration::from_secs(10);
/// How often the output of an open terminal is shown.
const TERMINAL_TICK: Duration = Duration::from_millis(500);
/// Messages handled before the change is recorded, at most.
const MAX_BATCH: usize = 512;
/// A longer file change is shown without its text.
const MAX_DIFF: usize = 256 * 1024;

pub const PAGE_OPENED: &str = "Opened";

pub fn start(state: Arc<State>, instance: String, thread_id: String, run_id: String, prompt: Prompt, mut mailbox: mpsc::UnboundedReceiver<Steer>) {
    tokio::spawn(async move {
        let lane = state.acp.lane(&thread_id);
        let _lane = lane.lock().await;
        let stopped = state.acp.begin_run(&thread_id, instances::driver(&state, &instance));
        let result = drive(&state, &instance, &thread_id, &run_id, &prompt, stopped).await;
        state.acp.end_run(&thread_id);
        accounts::settle(&state, Some(&thread_id)).await;
        queue::give_back(&state, &thread_id, Vec::new(), &mut mailbox).await;
        if let Err(message) = result {
            let driver = instances::driver(&state, &instance).unwrap_or(DRIVER);
            agent::fail_run(&state, driver, &thread_id, &run_id, message).await;
        }
    });
}

/// Sets the session to what the run asks for.
async fn configure(state: &State, agent: &mut Agent, session: &str, setup: &mut Setup, plan: &Plan, thread_id: &str, is_omp: bool) -> Result<(), String> {
    let mut make = async |setup: &mut Setup, change: super::config::Change| {
        let mut params = change.params.clone();
        params["sessionId"] = json!(session);
        let (reply, updates) = agent.call(change.method, params, CALL_WAIT).await.map_err(|failure| failure.message)?;
        setup.made(&change, &reply);
        for update in &updates { setup.update(update); }
        Ok::<_, String>(())
    };
    // OMP changes its model with its mode, and keeps both: the mode goes first, and is always set.
    if is_omp {
        if let Some(change) = setup.set_mode(if plan.plan_mode { "plan" } else { "default" }) {
            make(setup, change).await?;
        }
    }
    if let Some(model) = plan.model.as_deref().filter(|model| ![DEFAULT_MODEL, ANTIGRAVITY_MODEL].contains(model)) {
        if let Some(change) = setup.set_model(model)? {
            make(setup, change).await?;
        }
    }
    // Where the session was before a plan, then what the user picked, then the plan itself.
    let before = if plan.plan_mode { None } else { super::lock(&state.acp.before_plan).remove(thread_id) };
    let picked = match &plan.selection["options"] {
        Value::Array(list) => list.iter().filter_map(|option| option["id"].as_str().map(str::to_owned)).collect(),
        Value::Object(map) => map.keys().cloned().collect::<Vec<_>>(),
        _ => Vec::new(),
    };
    let picked = picked.into_iter().filter_map(|id| agent::option(&plan.selection, &id).map(|value| (id, value)));
    for (id, value) in before.into_iter().flatten().chain(picked) {
        let change = if id == MODE_OPTION { setup.set_mode(&value) } else { setup.set_option(&id, &value) };
        if let Some(change) = change {
            make(setup, change).await?;
        }
    }
    if plan.plan_mode {
        let modes = setup.modes_now();
        let changes = setup.plan_changes();
        if !changes.is_empty() {
            super::lock(&state.acp.before_plan).entry(thread_id.to_owned()).or_insert(modes);
        }
        for change in changes {
            make(setup, change).await?;
        }
    } else if let Some(change) = setup.auto_change(plan.runtime_mode == "auto") {
        make(setup, change).await?;
    }
    Ok(())
}

async fn drive(state: &Arc<State>, instance: &str, thread_id: &str, run_id: &str, prompt: &Prompt, mut stopped: watch::Receiver<bool>) -> Result<(), String> {
    let plan = agent::plan(state, thread_id, run_id, instance)?;
    let mut launch = launch(state, instance, true).await.map_err(|error| message_of(&error))?;
    accounts::settle(state, None).await;
    let is_omp = is_omp(state, instance);
    if is_omp {
        launch.args.extend(omp::approval(&plan.runtime_mode, plan.plan_mode));
    }
    // Last, over what the user set. The commands it runs in Zerux's terminals get them too.
    let tools = state.app_tools.transport(thread_id);
    let given = [(acp_mcp_call::ENDPOINT, &tools["url"]), (acp_mcp_call::AUTHORIZATION, &tools["headers"][0]["value"]), (THREAD_ENV, &json!(thread_id))];
    launch.env.extend(given.map(|(name, value)| (name.to_owned(), value.as_str().unwrap_or_default().into())));
    launch.env.extend(paths::own_cli().map(|cli| (acp_mcp_call::CLI.to_owned(), cli.into())));
    let has_cli = launch.env.iter().any(|(name, _)| name == acp_mcp_call::CLI);
    let sign_in = |failure: Failure| if failure.needs_sign_in() { "The agent is not signed in. Sign in to it in Settings → Providers, then try again.".to_owned() } else { failure.message };
    let prepared = async {
        let mut agent = Agent::start(&launch, Path::new(&plan.cwd)).await.map_err(sign_in)?;
        state.acp.attach(thread_id, &launch, agent.connection.pid);
        let servers = plan.tools.acp_servers(agent.takes_http_servers());
        let mut opened = agent.open(&plan.cwd, servers, plan.native_thread.as_deref()).await.map_err(sign_in)?;
        if let Some(commands) = super::session::commands_in(&opened.updates) {
            state.acp.set_commands(state, instance, commands);
        }
        configure(state, &mut agent, &opened.id, &mut opened.setup, &plan, thread_id, is_omp).await?;
        let how = if opened.resumed { Opened::Resumed } else { Opened::New };
        let content = prompt.acp(state, agent.takes_images(), |text| plan.prompt(how, text)).await?;
        let notes = Unsaid::new(state, thread_id, &opened.id, !opened.resumed, &prompt.text);
        let mut content = notes.ahead_of(content);
        // Behind the message, which some agents name the session after. A slash command must be alone.
        let tell = has_cli && !agent::is_slash_command(&prompt.text) && !super::lock(&state.acp.told_of_tools).contains(&opened.id);
        if let Some(blocks) = content.as_array_mut().filter(|_| tell) {
            blocks.push(json!({ "type": "text", "text": format!("\n\n{}", acp_mcp_call::guidance()) }));
        }
        Ok::<_, String>((agent, opened, how, content, notes, tell))
    };
    let (mut agent, opened, how, content, notes, tell) = tokio::select! {
        prepared = prepared => prepared?,
        // The caller of Stop ended the run already.
        _ = async { while !*stopped.borrow() && stopped.changed().await.is_ok() {} } => return Ok(()),
    };
    let (alive, provider_thread) = agent::begin_run(state, instance, thread_id, run_id, &plan, &opened.id, how, None).await;
    if !alive {
        return Ok(());
    }
    // ACP tells nothing of goals: one lasts as long as the prompt that set it.
    let objective = match goal::command(state, instance, &prompt.text, prompt.has_files()) {
        Ok(Some(goal::Command::Set(objective))) => json!({ "objective": objective, "status": "active" }),
        _ => Value::Null,
    };
    goal::publish(state, thread_id, &opened.id, &objective).await;
    let connection = Arc::clone(&agent.connection);
    let antigravity = is_antigravity(state, instance);
    let last_step = if antigravity { antigravity::last_step(&opened.id) } else { None };
    let cwd = PathBuf::from(&plan.cwd);
    let mut turn = Turn {
        records: Records::new(instances::driver(state, instance).unwrap_or(DRIVER), thread_id, run_id, provider_thread, plan.ordinal),
        session_id: new_id(),
        policy: Policy { runtime_mode: plan.runtime_mode.clone(), plan_mode: plan.plan_mode, reviews_itself: opened.setup.is_auto(), cwd: cwd.clone() },
        terminals: Arc::new(Terminals::default()),
        granted: Arc::default(),
        secret: launch.secret(),
        launch,
        cwd,
        text: None,
        parts: 0,
        calls: HashMap::new(),
        is_omp,
        planned: false,
    };
    turn.records.stream_as(plan.streaming);
    let mut answer = connection.request("session/prompt", json!({ "sessionId": opened.id, "prompt": content })).await.map_err(sign_in)?;
    notes.told(state, thread_id, &opened.id);
    if tell {
        super::lock(&state.acp.told_of_tools).insert(opened.id.clone());
    }
    let mut deadline: Option<Instant> = None;
    let mut tick = tokio::time::interval(TERMINAL_TICK);
    let outcome = loop {
        let due = turn.records.due();
        tokio::select! {
            () = sleep_until(due), if due.is_some() => {}
            message = agent.incoming.recv() => {
                let mut batch: Vec<Incoming> = message.into_iter().collect();
                while let Some(message) = agent.incoming.try_recv().ok().filter(|_| batch.len() < MAX_BATCH) {
                    batch.push(message);
                }
                let closed = batch.is_empty() || batch.iter().any(|message| matches!(message, Incoming::Closed));
                for message in batch {
                    turn.handle(state, instance, &connection, &opened.id, message, deadline.is_some()).await;
                }
                if closed {
                    break Err(connection.stopped());
                }
            }
            result = &mut answer => {
                // What it sent before this answer is in the queue already.
                while let Ok(message) = agent.incoming.try_recv() {
                    turn.handle(state, instance, &connection, &opened.id, message, deadline.is_some()).await;
                }
                break result.unwrap_or_else(|_| Err(connection.stopped()));
            }
            changed = stopped.changed(), if deadline.is_none() => {
                if changed.is_ok() {
                    deadline = Some(Instant::now() + STOP_GRACE);
                    connection.notify("session/cancel", json!({ "sessionId": opened.id })).await;
                    state.acp.withdraw(thread_id).await;
                }
                continue;
            }
            _ = tick.tick(), if turn.watches_terminal() => turn.show_terminals(),
            () = tokio::time::sleep_until(deadline.unwrap_or_else(Instant::now)), if deadline.is_some() => break Ok(json!({ "stopReason": "cancelled" })),
        }
        let at = now();
        let recorded = record_run(state, thread_id, run_id, |_, projection| turn.records.changes(projection, &at)).await;
        if !recorded && deadline.is_none() {
            deadline = Some(Instant::now() + STOP_GRACE);
            connection.notify("session/cancel", json!({ "sessionId": opened.id })).await;
            state.acp.withdraw(thread_id).await;
        }
    };
    goal::publish(state, thread_id, &opened.id, &Value::Null).await;
    turn.show_terminals();
    turn.end_text();
    let quota = if antigravity { antigravity::quota(&opened.id, last_step, outcome.as_ref().is_ok_and(|answer| answer["stopReason"] == "refusal")) } else { None };
    let status = match outcome {
        _ if deadline.is_some() => "interrupted",
        _ if turn.planned => "completed",
        Ok(answer) => match unfinished(answer["stopReason"].as_str().unwrap_or("end_turn")) {
            None if quota.is_some() => {
                turn.records.failure = quota;
                "failed"
            }
            None => "completed",
            Some("") => "interrupted",
            Some(message) => {
                turn.records.failure = Some(quota.unwrap_or_else(|| message.into()));
                "failed"
            }
        },
        Err(failure) => {
            turn.records.failure = Some(quota.unwrap_or_else(|| match antigravity_limit(&failure.message).filter(|_| antigravity) {
                Some(reset) => RunFailure::limit(failure.message, reset),
                None => match omp_limit(&failure.message).filter(|_| is_omp) {
                    Some((message, reset)) => RunFailure::limit(message, reset),
                    None => sign_in(failure).into(),
                },
            }));
            "failed"
        }
    };
    let at = now();
    record_run(state, thread_id, run_id, |_, projection| turn.records.finish(projection, status, &at)).await;
    if is_omp {
        // The gateway tells of its budget only when asked.
        let (state, instance) = (Arc::clone(state), instance.to_owned());
        tokio::spawn(async move { providers::read_limits(&state, &instance).await });
    }
    Ok(())
}

/// Why the agent stopped short; empty when it was told to.
fn unfinished(reason: &str) -> Option<&'static str> {
    match reason {
        "cancelled" => Some(""),
        "max_tokens" => Some("The agent reached its token limit before it finished."),
        "max_turn_requests" => Some("The agent reached its limit of model requests for one turn before it finished."),
        "refusal" => Some("The agent refused to go on with this message."),
        _ => None,
    }
}

/// The text of a tool call's content.
fn content_text(call: &Value) -> String {
    let texts = call["content"].as_array().into_iter().flatten().filter(|part| part["type"] == "content").filter_map(|part| part["content"]["text"].as_str());
    texts.collect::<Vec<_>>().join("\n")
}

fn terminal_ids(call: &Value) -> impl Iterator<Item = &str> {
    call["content"].as_array().into_iter().flatten().filter(|part| part["type"] == "terminal").filter_map(|part| part["terminalId"].as_str())
}

/// The change from `old` to `new` as diff lines, without the lines both begin and end with.
fn diff(old: &str, new: &str) -> (String, usize, usize) {
    let (old, new): (Vec<&str>, Vec<&str>) = (old.lines().collect(), new.lines().collect());
    let same = old.iter().zip(&new).take_while(|(a, b)| a == b).count();
    let tail = old[same..].iter().rev().zip(new[same..].iter().rev()).take_while(|(a, b)| a == b).count();
    let (gone, come) = (&old[same..old.len() - tail], &new[same..new.len() - tail]);
    let text = gone.iter().map(|line| format!("-{line}\n")).chain(come.iter().map(|line| format!("+{line}\n"))).collect();
    (text, gone.len(), come.len())
}

fn command_of(call: &Value) -> String {
    match &call["rawInput"]["command"] {
        Value::String(command) => command.clone(),
        Value::Array(words) => words.iter().filter_map(Value::as_str).collect::<Vec<_>>().join(" "),
        _ => call["title"].as_str().unwrap_or_default().trim_matches('`').to_owned(),
    }
}

fn path_of(call: &Value) -> Option<&str> {
    let diffs = call["content"].as_array().into_iter().flatten().filter(|part| part["type"] == "diff").map(|part| &part["path"]);
    let places = call["locations"].as_array().into_iter().flatten().map(|place| &place["path"]);
    let named = ["path", "filePath", "file_path"].iter().map(|key| &call["rawInput"][*key]);
    diffs.chain(places).chain(named).find_map(Value::as_str).filter(|path| !path.trim().is_empty())
}

/// The MCP server and tool of a call, which Antigravity reports as a command.
fn mcp_tool(call: &Value) -> Option<(&str, &str)> {
    Some((call["rawInput"]["ServerName"].as_str()?, call["rawInput"]["ToolName"].as_str()?))
}

/// A tool of Zerux itself that only looks, or asks the user by itself.
fn is_harmless(call: &Value) -> bool {
    mcp_tool(call).is_some_and(|(server, tool)| server == app_tools::SERVER && app_tools::HARMLESS.contains(&tool))
}

/// The timeline row of a tool call: its type and fields.
fn row(call: &Value) -> (&'static str, Value) {
    let title = call["title"].as_str().map(str::trim).filter(|title| !title.is_empty());
    if let Some((server, tool)) = mcp_tool(call) {
        let mut fields = json!({ "toolName": format!("{server}.{tool}"), "input": call["rawInput"]["Arguments"] });
        let text = content_text(call);
        if !text.is_empty() {
            fields["output"] = json!(text);
        }
        return ("dynamic_tool", fields);
    }
    match call["kind"].as_str().unwrap_or("other") {
        "execute" => ("command_execution", json!({ "input": command_of(call) })),
        "edit" | "delete" | "move" if path_of(call).is_some() => {
            let mut fields = json!({ "fileName": path_of(call) });
            let (mut text, mut gone, mut come) = (String::new(), 0, 0);
            for part in call["content"].as_array().into_iter().flatten().filter(|part| part["type"] == "diff") {
                let (more, removed, added) = diff(part["oldText"].as_str().unwrap_or_default(), part["newText"].as_str().unwrap_or_default());
                text.push_str(&more);
                (gone, come) = (gone + removed, come + added);
            }
            if gone + come > 0 {
                (fields["additions"], fields["deletions"]) = (json!(come), json!(gone));
                if text.len() <= MAX_DIFF {
                    fields["diffStr"] = json!(text);
                }
            }
            ("file_change", fields)
        }
        "fetch" => {
            let target = call["rawInput"]["query"].as_str().or(call["rawInput"]["url"].as_str()).or(title);
            ("web_search", json!({ "patterns": target.into_iter().collect::<Vec<_>>() }))
        }
        kind => {
            let mut fields = json!({ "toolName": title.unwrap_or(kind), "input": if call["rawInput"].is_null() { json!({}) } else { call["rawInput"].clone() } });
            let text = content_text(call);
            if !text.is_empty() {
                fields["output"] = json!(text);
            } else if !call["rawOutput"].is_null() {
                fields["output"] = call["rawOutput"].clone();
            }
            ("dynamic_tool", fields)
        }
    }
}

/// One run as the agent reports it.
struct Turn {
    records: Records,
    /// Names the process the UI answers in.
    session_id: String,
    policy: Policy,
    terminals: Arc<Terminals>,
    /// Commands the user allowed that have not opened their terminal yet.
    granted: Arc<AtomicUsize>,
    launch: Launch,
    /// [`Launch::secret`].
    secret: String,
    cwd: PathBuf,
    /// The message or thought being written: its kind and item.
    text: Option<(&'static str, Value, String)>,
    parts: usize,
    /// The tool calls as last reported, by id.
    calls: HashMap<String, Value>,
    is_omp: bool,
    /// OMP proposed its plan, which ends the turn.
    planned: bool,
}

impl Turn {
    /// Ends the message or thought being written.
    fn end_text(&mut self) {
        match self.text.take() {
            Some(("reasoning", _, id)) => Records::settle(self.records.item(&id, "reasoning", json!({})), "completed"),
            Some((_, _, id)) => {
                let text = self.records.get(&id).and_then(|item| item["text"].as_str()).unwrap_or_default().to_owned();
                self.records.set_assistant_text(&id, &text, true);
            }
            None => {}
        }
    }

    fn write(&mut self, kind: &'static str, update: &Value) {
        let Some(text) = update["content"]["text"].as_str().filter(|text| !text.is_empty()) else { return };
        let goes_on = self.text.as_ref().is_some_and(|(open, message, _)| *open == kind && *message == update["messageId"]);
        if !goes_on {
            self.end_text();
            self.parts += 1;
            self.text = Some((kind, update["messageId"].clone(), format!("{kind}:{}", self.parts)));
        }
        let Some((_, _, id)) = self.text.clone() else { return };
        if kind == "reasoning" {
            let item = self.records.item(&id, "reasoning", json!({ "text": "", "streaming": true }));
            let whole = format!("{}{text}", item["text"].as_str().unwrap_or_default());
            item["text"] = json!(redacted(whole, &self.secret));
        } else {
            let before = self.records.get(&id).and_then(|item| item["text"].as_str()).unwrap_or_default();
            // Whole only once the parts it came in are together.
            self.records.set_assistant_text(&id, &redacted(format!("{before}{text}"), &self.secret), false);
        }
    }

    /// Takes what is new of a tool call, and shows the call as it is now.
    fn call(&mut self, update: &Value) {
        let Some(id) = update["toolCallId"].as_str().map(str::to_owned) else { return };
        let call = self.calls.entry(id.clone()).or_insert_with(|| json!({}));
        for (key, value) in update.as_object().into_iter().flatten().filter(|(key, value)| !value.is_null() && *key != "sessionUpdate") {
            call[key] = value.clone();
        }
        if self.is_omp {
            omp::tidy(call);
        }
        self.show(&id);
    }

    fn show(&mut self, id: &str) {
        let Some(call) = self.calls.get(id) else { return };
        let (kind, fields) = row(call);
        let mut fields = fields;
        let failed = call["status"] == "failed";
        if kind == "command_execution" {
            let mut output = content_text(call);
            let mut code = call["rawOutput"]["exitCode"].as_i64().or(call["rawOutput"]["exit_code"].as_i64());
            for (command, printed, exit) in terminal_ids(call).filter_map(|id| self.terminals.snapshot(id)) {
                output.push_str(&printed);
                code = code.or(exit);
                if call["rawInput"]["command"].is_null() {
                    fields["input"] = json!(command);
                }
            }
            if !output.is_empty() {
                fields["output"] = json!(output);
            }
            if let Some(code) = code {
                fields["exitCode"] = json!(code);
            }
            fields["outputIndicatesFailure"] = json!(failed);
        }
        let status = match call["status"].as_str() {
            Some("completed") => "completed",
            Some("failed") => "failed",
            _ => "running",
        };
        let ended = status != "running" && self.records.get(id).is_some_and(|item| item["status"] == status);
        let item = self.records.item(id, kind, json!({}));
        // A call may be reported before its kind is known.
        if item["type"] != kind {
            item["type"] = json!(kind);
            for key in ["toolName", "input", "output"] {
                item.as_object_mut().map(|item| item.remove(key));
            }
        }
        for (key, value) in fields.as_object().into_iter().flatten() {
            item[key] = value.clone();
        }
        if !ended {
            Records::settle(item, status);
        }
    }

    fn open_terminals(&self) -> impl Iterator<Item = &String> {
        self.calls.iter().filter(|(_, call)| !matches!(call["status"].as_str(), Some("completed" | "failed")) && terminal_ids(call).next().is_some()).map(|(id, _)| id)
    }

    fn watches_terminal(&self) -> bool {
        self.open_terminals().next().is_some()
    }

    fn show_terminals(&mut self) {
        for id in self.open_terminals().cloned().collect::<Vec<_>>() {
            self.show(&id);
        }
    }

    /// Shows the plan as the thread's own, for the user to carry out or not.
    fn propose(&mut self, plan: &str) {
        self.end_text();
        self.records.plan("proposed_plan", "plan", json!({ "markdown": plan }), true);
        self.planned = true;
        // The command that asked is told no, which is no failure.
        let open: Vec<String> = self.calls.iter().filter(|(_, call)| !matches!(call["status"].as_str(), Some("completed" | "failed"))).map(|(id, _)| id.clone()).collect();
        for id in open {
            self.call(&json!({ "toolCallId": id, "status": "completed" }));
        }
    }

    fn update(&mut self, state: &State, instance: &str, update: &Value) {
        if self.planned {
            return;
        }
        match update["sessionUpdate"].as_str().unwrap_or_default() {
            "agent_message_chunk" => self.write("assistant", update),
            "agent_thought_chunk" => self.write("reasoning", update),
            "tool_call" | "tool_call_update" => {
                if update["sessionUpdate"] == "tool_call" {
                    self.end_text();
                }
                self.call(update);
            }
            "plan" => {
                let steps: Vec<Value> = update["entries"].as_array().into_iter().flatten().enumerate().filter_map(|(index, entry)| {
                    let text = entry["content"].as_str().map(str::trim).filter(|text| !text.is_empty())?;
                    let status = match entry["status"].as_str() {
                        Some("completed") => "completed",
                        Some("in_progress") => "running",
                        _ => "pending",
                    };
                    Some(json!({ "id": format!("step-{index}"), "text": text, "status": status }))
                }).collect();
                self.records.plan("todo_list", "plan", json!({ "steps": steps }), true);
            }
            "available_commands_update" => state.acp.set_commands(state, instance, &update["availableCommands"]),
            _ => {}
        }
    }

    async fn handle(&mut self, state: &State, instance: &str, connection: &Arc<Connection>, session: &str, message: Incoming, stopping: bool) {
        match message {
            Incoming::Notification { method, params } if method == "session/update" && params["sessionId"] == session => self.update(state, instance, &params["update"]),
            Incoming::Request { id, method, params } => {
                let plan = if self.is_omp && self.policy.plan_mode && !stopping && method == "elicitation/create" { omp::proposed_plan(&params) } else { None };
                let Some(plan) = plan else { return self.request(state, connection, id, &method, params, stopping).await };
                self.propose(plan);
                connection.respond(&id, Ok(json!({ "action": "cancel" }))).await;
                // Told no, OMP would go on to refine the plan.
                connection.notify("session/cancel", json!({ "sessionId": session })).await;
            }
            _ => {}
        }
    }

    /// Answers what the agent asks for, or shows it to the user.
    async fn request(&mut self, state: &State, connection: &Arc<Connection>, id: Value, method: &str, params: Value, stopping: bool) {
        let reply = match method {
            "session/request_permission" => {
                self.call(&params["toolCall"]);
                let known = params["toolCall"]["toolCallId"].as_str().and_then(|id| self.calls.get(id)).cloned().unwrap_or_default();
                let allowed = policy::allowed(&params["options"]);
                if stopping {
                    Ok(policy::cancelled())
                } else if (self.policy.on_tool(&known) == Verdict::Allow || is_harmless(&known)) && allowed != policy::cancelled() {
                    Ok(allowed)
                } else {
                    return self.ask_permission(state, connection, id, &params["options"], &known);
                }
            }
            "terminal/create" => {
                let granted = self.granted.try_update(Ordering::Relaxed, Ordering::Relaxed, |count| count.checked_sub(1)).is_ok();
                if stopping {
                    Err(Failure::local("The turn was stopped."))
                } else if granted || self.policy.on_terminal() == Verdict::Allow {
                    self.terminals.create(&params, &self.launch, &self.cwd)
                } else {
                    let request = self.records.ask("command", Some(command_line(&params)), None, &self.session_id);
                    let question = Question::Terminal { terminals: Arc::clone(&self.terminals), params, launch: self.launch.clone(), cwd: self.cwd.clone() };
                    return self.wait(state, connection, request, id, question);
                }
            }
            "terminal/wait_for_exit" => match self.terminals.wait(&params) {
                Ok(ended) => {
                    let connection = Arc::clone(connection);
                    tokio::spawn(async move { connection.respond(&id, Ok(ended.await)).await });
                    return;
                }
                Err(failure) => Err(failure),
            },
            "terminal/output" | "terminal/kill" | "terminal/release" => {
                // Once released, its output can no longer be read.
                self.show_terminals();
                self.terminals.answer(method, &params)
            }
            "fs/read_text_file" => read_text_file(&params, &self.cwd),
            "elicitation/create" if stopping => Ok(json!({ "action": "cancel" })),
            "elicitation/create" => {
                let said = params["message"].as_str().unwrap_or("The agent needs an answer.");
                let page = web_url(&params["url"]).filter(|_| params["mode"] == "url");
                if let Some(page) = page {
                    let question = json!([{ "id": "page", "header": "Open a page", "question": format!("{said}\n\n{page}"), "options": [{ "label": PAGE_OPENED, "description": "I opened the page" }, { "label": "Decline", "description": "Do not open it" }] }]);
                    let request = self.records.ask_user(agent::questions(&question), &self.session_id);
                    return self.wait(state, connection, request, id, Question::Page);
                }
                match Form::read(&params["requestedSchema"], said) {
                    Some(form) => {
                        let request = self.records.ask_user(form.questions.clone(), &self.session_id);
                        return self.wait(state, connection, request, id, Question::Form(form));
                    }
                    None => Ok(json!({ "action": "decline" })),
                }
            }
            _ => Err(Failure { code: NO_METHOD, message: format!("{method} is not available in Zerux.") }),
        };
        connection.respond(&id, reply).await;
    }

    fn ask_permission(&mut self, state: &State, connection: &Arc<Connection>, id: Value, options: &Value, call: &Value) {
        let tool = mcp_tool(call);
        let is_command = call["kind"] == "execute" && tool.is_none();
        let (kind, prompt) = match call["kind"].as_str() {
            _ if let Some((server, tool)) = tool => ("permission", format!("{server}.{tool}")),
            Some("execute") => ("command", command_of(call)),
            Some("read") => ("file-read", path_of(call).unwrap_or_default().to_owned()),
            Some("edit" | "delete" | "move") => ("file-change", path_of(call).unwrap_or_default().to_owned()),
            _ => ("permission", String::new()),
        };
        let title = call["title"].as_str().unwrap_or("Use a tool").to_owned();
        let prompt = if prompt.is_empty() { title.clone() } else { prompt };
        let request = self.records.ask(kind, Some(prompt.clone()), Some(title.as_str()).filter(|title| *title != prompt), &self.session_id);
        self.records.item(&format!("request:{request}"), "approval_request", json!({}))["options"] = policy::choices(options);
        self.wait(state, connection, request, id, Question::Permission { options: options.clone(), is_command, granted: Arc::clone(&self.granted) });
    }

    fn wait(&self, state: &State, connection: &Arc<Connection>, request: String, rpc_id: Value, question: Question) {
        state.acp.wait_for_answer(request, Approval { connection: Arc::clone(connection), rpc_id, question, thread_id: self.records.thread_id.clone() });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_whole_file_diff_shows_only_what_changed() {
        assert_eq!(diff("a\nb\nc\n", "a\nx\ny\nc\n"), ("-b\n+x\n+y\n".to_owned(), 1, 2));
        assert_eq!(diff("", "a\n"), ("+a\n".to_owned(), 0, 1));
        assert_eq!(diff("a\na\n", "a\n"), ("-a\n".to_owned(), 1, 0));
    }

    #[test]
    fn calls_become_rows_of_their_kind() {
        assert_eq!(row(&json!({ "kind": "execute", "title": "`ls -a`" })), ("command_execution", json!({ "input": "ls -a" })));
        assert_eq!(row(&json!({ "kind": "edit", "title": "Edit" })).0, "dynamic_tool");
        let tool = json!({ "kind": "execute", "title": "MCP Tool status", "rawInput": { "ServerName": "docs", "ToolName": "status", "Arguments": { "a": 1 } } });
        assert_eq!(row(&tool), ("dynamic_tool", json!({ "toolName": "docs.status", "input": { "a": 1 } })));
        let edit = json!({ "kind": "edit", "content": [{ "type": "diff", "path": "a", "oldText": null, "newText": "x" }] });
        assert_eq!(row(&edit), ("file_change", json!({ "fileName": "a", "additions": 1, "deletions": 0, "diffStr": "+x\n" })));
    }
}
