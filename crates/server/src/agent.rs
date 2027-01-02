//! What a run of a real agent records, whichever agent runs it: timeline items, assistant messages,
//! and an approval's node, request and row. Each agent maps its own messages onto [`Records`]; the
//! records changed since the last write become events, and the run's end settles whatever is still
//! open.

use std::collections::HashMap;
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde_json::{Value, json};
use tokio::sync::OnceCell;
use tokio::time::Instant;

use crate::handoff::{self, Fork, History, Opened};
use crate::instances::{self, Program};
use crate::os;
pub use crate::paths::expand_home;
use crate::streaming::{Gate, Mode};
use crate::text::setting;
use crate::tools::Tools;
use crate::threads::{apply, array, event, new_id, next_ordinal, now, record_run, settle_events};
use crate::{State, acp, claude, codex};

/// A command's output is kept up to this many bytes, the end of it.
pub const MAX_OUTPUT: usize = 256 * 1024;

/// Reasoning effort names as the UI shows them.
pub fn effort_label(effort: &str) -> String {
    match effort {
        "none" => "None",
        "minimal" => "Minimal",
        "low" => "Low",
        "medium" => "Medium",
        "high" => "High",
        "xhigh" => "Extra High",
        "max" => "Max",
        "ultra" => "Ultra",
        "persistent" => "Persistent",
        other => other,
    }
    .to_owned()
}

/// The user's settings for the agent `instance` (`providerInstances.<instance>`).
pub fn instance(state: &State, instance: &str) -> Value {
    state.settings.full().get("providerInstances").map(|all| all[instance].clone()).unwrap_or(Value::Null)
}

/// Whether instance `id` is on. Like the UI, takes Antigravity and OMP as off until turned on.
pub fn enabled(state: &State, id: &str) -> bool {
    instance(state, id)["enabled"].as_bool().unwrap_or_else(|| !matches!(instances::driver(state, id), Some(acp::ANTIGRAVITY | acp::OMP)))
}

/// `PATH` of the user's login shell: an app opened from the Dock gets a bare one, without
/// the folders where agent CLIs and `node` usually are.
pub async fn login_path() -> Option<OsString> {
    static PATH: OnceCell<Option<OsString>> = OnceCell::const_new();
    // Not kept: `process::learn_git` adds to it.
    if cfg!(windows) {
        return std::env::var_os("PATH");
    }
    PATH.get_or_init(|| async {
        let shell = std::env::var("SHELL").unwrap_or_else(|_| if cfg!(target_os = "macos") { "/bin/zsh" } else { "/bin/bash" }.to_owned());
        let output = crate::process::background(shell).args(["-ilc", "printf '%s' \"$PATH\""]).stdin(std::process::Stdio::null()).output();
        let login = match tokio::time::timeout(Duration::from_secs(5), output).await {
            Ok(Ok(out)) if out.status.success() => String::from_utf8(out.stdout).ok().map(|text| text.trim().to_owned()),
            _ => None,
        };
        let current = std::env::var_os("PATH");
        match (login.filter(|p| !p.is_empty()), current) {
            (Some(login), Some(current)) => std::env::join_paths(std::env::split_paths(&OsString::from(login)).chain(std::env::split_paths(&current))).ok(),
            (Some(login), None) => Some(login.into()),
            (None, current) => current,
        }
    })
    .await
    .clone()
}

/// The program file `path` names. Windows leaves out the ending, and npm puts a script for
/// other systems beside its `.cmd`.
pub fn program_file(path: &Path) -> Option<PathBuf> {
    const ENDINGS: [&str; 3] = ["exe", "cmd", "bat"];
    if cfg!(windows) && !path.extension().is_some_and(|found| ENDINGS.iter().any(|ending| found.eq_ignore_ascii_case(ending))) {
        let name = path.file_name()?.to_string_lossy();
        return ENDINGS.iter().map(|ending| path.with_file_name(format!("{name}.{ending}"))).find(|file| file.is_file());
    }
    os::is_executable(path).then(|| path.to_owned())
}

/// The program `name` on `path`.
pub fn find_program(path: Option<&OsString>, name: &str) -> Option<PathBuf> {
    std::env::split_paths(path?).find_map(|dir| program_file(&dir.join(name)))
}

/// The version a CLI prints for `--version`: the first word that starts with a digit.
pub async fn version(program: &Program) -> Option<String> {
    let mut command = program.command();
    command.arg("--version").stdin(std::process::Stdio::null());
    let out = tokio::time::timeout(Duration::from_secs(20), command.output()).await.ok()?.ok()?;
    // `2.1.0 (Claude Code)`, `codex-cli 0.166.0`, `omp/19.8.12`.
    String::from_utf8_lossy(&out.stdout).split(|c: char| c.is_whitespace() || c == '/').find(|word| word.starts_with(|c: char| c.is_ascii_digit())).map(str::to_owned)
}

/// What a run needs to tell its agent, from the thread as stored.
#[derive(Default)]
pub struct Plan {
    pub cwd: String,
    /// Folders beside `cwd` the thread works in too.
    pub folders: Vec<String>,
    pub model: Option<String>,
    /// The run's model selection, with its options (effort, thinking...).
    pub selection: Value,
    pub runtime_mode: String,
    /// The agent plans and does not change anything.
    pub plan_mode: bool,
    /// The agent's own id for the conversation an earlier run of this thread had.
    pub native_thread: Option<String>,
    /// The point of that conversation to continue from, after a rewind; else its end.
    pub native_head: Option<String>,
    /// The conversation to branch, for the first run of a fork.
    pub fork: Option<Fork>,
    pub history: History,
    /// The steps of the thread's current to-do list.
    pub steps: Vec<Value>,
    pub ordinal: u64,
    /// The MCP servers and skill switches of the session.
    pub tools: Tools,
    pub streaming: Mode,
    /// The run takes up one the app's stop cut short.
    pub goes_on: bool,
}

impl Plan {
    /// The user's message, after what the agent's conversation lacks of the thread. A slash
    /// command must start the message, so it goes alone.
    pub fn prompt(&self, opened: Opened, text: &str) -> String {
        match self.history.context(opened).filter(|_| !is_slash_command(text)) {
            Some(context) => format!("<thread_context>\n{context}\n</thread_context>\n\n{text}"),
            None => text.to_owned(),
        }
    }
}

/// `/compact`, not a path such as `/usr/bin`.
pub fn is_slash_command(text: &str) -> bool {
    let word = text.split_whitespace().next().unwrap_or_default();
    word.len() > 1 && word.starts_with('/') && !word[1..].contains('/')
}

/// Whether a message can join a running turn of agent `instance`.
pub fn can_steer(state: &State, instance: &Value) -> bool {
    matches!(instance.as_str().and_then(|id| instances::driver(state, id)), Some(codex::INSTANCE_ID | claude::INSTANCE_ID))
}

/// What the agent `driver` can do, for the UI.
fn capabilities(driver: &str) -> Value {
    let codex = driver == codex::INSTANCE_ID;
    let real = codex || driver == claude::INSTANCE_ID || acp::runs(driver);
    let steers = real && !acp::runs(driver);
    let strength = |strong: bool| if strong { "strong" } else { "none" };
    json!({
        "sessions": {
            "supportsMultipleProviderThreadsPerSession": codex, "supportsModelSwitchInSession": true, "supportsProviderSwitchingViaHandoff": true,
            "supportsRuntimeModeSwitchInSession": true, "pendingRequestsSurviveRestart": false,
        },
        "threads": {
            "canCreateEmptyThread": true, "canReadThreadSnapshot": false, "canRollbackThread": true, "canForkThread": true, "canForkFromTurn": true,
            "canForkWhileSourceRunning": true, "canForkFromSubagentThread": false, "exposesNativeThreadId": real,
        },
        "turns": {
            "exposesNativeTurnId": codex, "emitsTurnStarted": true, "emitsTurnCompleted": true, "supportsInterrupt": true, "supportsNativeResume": false,
            "supportsActiveSteering": steers, "activeSteeringInterruptsTools": false, "activeSteeringDuringCompaction": steers,
            "supportsSteeringByInterruptRestart": false, "supportsQueuedMessages": true, "terminalStatusQuality": "strong",
        },
        "streaming": {
            "streamsAssistantText": true, "streamsReasoning": real, "streamsToolOutput": codex, "streamsPlanText": codex, "emitsMessageCompleted": true,
        },
        "tools": {
            "exposesToolItemIds": real, "emitsToolStarted": real, "emitsToolCompleted": real, "emitsToolOutput": real, "supportsMcpTools": real,
            "supportsDynamicToolCallbacks": false,
        },
        "approvals": {
            "supportsCommandApproval": real, "supportsFileReadApproval": real, "supportsFileChangeApproval": real, "supportsApplyPatchApproval": codex,
            "approvalsHaveNativeRequestIds": real, "approvalCallbacksAreLiveOnly": true, "approvalsCanOriginateFromSubagents": real,
        },
        "planning": {
            "emitsPlanUpdated": real, "emitsTodoList": real, "emitsProposedPlan": real, "supportsStructuredQuestions": real, "planDeltasHaveItemIds": codex,
        },
        "subagents": {
            "supportsSubagents": real, "exposesSubagentThreadIds": codex, "emitsSubagentLifecycle": real, "canWaitForSubagents": false,
            "canCloseSubagents": false, "canForkSubagentThread": false,
        },
        "context": {
            "acceptsSystemContext": false, "acceptsDeveloperContext": false, "acceptsSyntheticUserContext": true, "canGenerateSummaries": false,
            "canConsumeHandoffSummaries": true, "supportsDeltaHandoff": true, "supportsFullThreadHandoff": true, "maxRecommendedHandoffChars": null,
        },
        "checkpointing": {
            "appCanCheckpointFilesystem": true, "supportsNestedCheckpointScopes": false, "providerCanRollbackConversation": real,
            "providerRollbackReturnsSnapshot": false, "providerCanReadConversationSnapshot": false,
        },
        "identity": {
            "nativeThreadIds": strength(real), "nativeTurnIds": strength(codex), "nativeItemIds": strength(real), "nativeRequestIds": strength(real),
        },
        "runtimePolicy": { "enforcement": "native" },
    })
}

/// An agent's questions as the UI shows them. A question without an id goes by its text.
pub fn questions(raw: &Value) -> Vec<Value> {
    let text = |value: &Value| value.as_str().map(str::trim).filter(|text| !text.is_empty()).map(str::to_owned);
    let question = |(index, raw): (usize, &Value)| {
        let question = text(&raw["question"])?;
        let options = raw["options"].as_array().into_iter().flatten().filter_map(|option| {
            let label = text(&option["label"])?;
            let mut shown = json!({ "label": label, "description": text(&option["description"]).unwrap_or_else(|| label.clone()) });
            if option["preview"].is_string() {
                shown["preview"] = option["preview"].clone();
            }
            Some(shown)
        });
        Some(json!({
            "id": text(&raw["id"]).unwrap_or_else(|| question.clone()), "header": text(&raw["header"]).unwrap_or_else(|| format!("Question {}", index + 1)),
            "question": question, "options": options.collect::<Vec<_>>(), "multiSelect": raw["multiSelect"] == true,
        }))
    };
    raw.as_array().into_iter().flatten().enumerate().filter_map(question).collect()
}

/// The user's answer to one question, which may pick several options.
pub fn answer_texts(answer: &Value) -> Vec<String> {
    match answer {
        Value::String(text) => vec![text.clone()],
        Value::Array(list) => list.iter().filter_map(|text| text.as_str().map(str::to_owned)).collect(),
        _ => Vec::new(),
    }
}

/// The option the model selection picked, whether sent as a list or a map.
pub fn option(selection: &Value, id: &str) -> Option<String> {
    let value = match &selection["options"] {
        Value::Array(list) => list.iter().find(|o| o["id"] == id).map(|o| &o["value"]),
        Value::Object(map) => map.get(id),
        _ => None,
    }?;
    match value {
        Value::String(text) => Some(text.clone()),
        Value::Bool(flag) => Some(flag.to_string()),
        _ => None,
    }
}

/// The folder of the thread's project.
pub fn project_root(state: &State, projection: &Value) -> Result<String, String> {
    let project_id = projection["thread"]["projectId"].as_str().unwrap_or_default();
    let project = state.projects.store.project(project_id).map_err(|e| format!("Project store failed: {e}"))?;
    project.map(|p| p.workspace_root).ok_or_else(|| "The thread's project was not found.".to_owned())
}

/// The folder the thread works in: its worktree, else its project's folder.
pub fn thread_cwd(state: &State, projection: &Value) -> Result<String, String> {
    match projection["thread"]["worktreePath"].as_str() {
        Some(path) if !Path::new(path).is_dir() => Err(format!("The worktree of this thread is gone and could not be made again: {path}")),
        Some(path) => Ok(path.to_owned()),
        None => project_root(state, projection),
    }
}

/// The plan of run `run_id`, for the agent `instance`.
pub fn plan(state: &State, thread_id: &str, run_id: &str, instance: &str) -> Result<Plan, String> {
    let (projection, _) = state.projects.store.thread(thread_id).map_err(|e| format!("Thread store failed: {e}"))?.ok_or("The thread was deleted.")?;
    let thread = &projection["thread"];
    let run = projection["runs"].as_array().into_iter().flatten().find(|run| run["id"] == run_id).ok_or("The run was not found.")?;
    let cwd = thread_cwd(state, &projection)?;
    // The agent hears nothing from before the last run that asked for a new conversation.
    let ordinal = &run["ordinal"];
    let fresh = |run: &&Value| run["freshContext"] == true && run["status"] != "rolled_back" && run["ordinal"].as_u64() <= ordinal.as_u64();
    let boundary = array(&projection, "runs").iter().filter(fresh).filter_map(|run| run["ordinal"].as_u64()).max().unwrap_or(0);
    let provider_thread = array(&projection, "providerThreads").iter().rev().find(|p| p["providerInstanceId"] == instance && p["firstRunOrdinal"].as_u64().unwrap_or(0) >= boundary);
    let native = |key: &str| provider_thread.and_then(|p| p[key]["nativeId"].as_str()).map(str::to_owned);
    let todo = array(&projection, "plans").iter().rev().find(|plan| plan["kind"] == "todo_list" && plan["status"] != "superseded");
    Ok(Plan {
        folders: crate::task_folders::beside(state, &projection, &cwd),
        cwd,
        model: run["modelSelection"]["model"].as_str().map(str::to_owned),
        selection: run["modelSelection"].clone(),
        runtime_mode: thread["runtimeMode"].as_str().unwrap_or("full-access").to_owned(),
        plan_mode: thread["interactionMode"] == "plan",
        native_thread: native("nativeThreadRef"),
        native_head: native("nativeConversationHeadRef"),
        fork: handoff::native_fork(state, &projection, instance).filter(|_| boundary == 0),
        history: History::new(state, &projection, run_id, provider_thread).after(boundary),
        steps: todo.map(|plan| array(plan, "steps").to_vec()).unwrap_or_default(),
        goes_on: run["restartContinuationOfRunId"].is_string(),
        ordinal: next_ordinal(&projection),
        tools: Tools::resolve(state, instance, thread["projectId"].as_str(), &thread["toolOverrides"], thread_id),
        streaming: Mode::of(setting(&state.settings.full(), thread["projectId"].as_str(), "responseStreamingMode").as_str().unwrap_or_default()),
    })
}

fn native_ref(driver: &str, id: &str) -> Value {
    json!({ "driver": driver, "nativeId": id, "strength": "strong" })
}

/// Marks the run running on the agent's conversation `native`. A conversation not `opened`
/// before gets its provider thread record, which a later run resumes from. Returns whether the run
/// is still going, and the provider thread the run's records name. `native_turn` is the agent's
/// id for the turn, when it has one from the start; a rewind needs the turn's record.
pub async fn begin_run(state: &State, instance: &str, thread_id: &str, run_id: &str, plan: &Plan, native: &str, opened: Opened, native_turn: Option<&str>) -> (bool, Option<String>) {
    let at = now();
    let driver = instances::driver(state, instance).unwrap_or_default();
    let new_provider_thread = new_id();
    let mut session_id = new_id();
    let mut provider_thread = None;
    let alive = record_run(state, thread_id, run_id, |run, projection| {
        let mut events = Vec::new();
        let mut run = run.clone();
        let known = array(projection, "providerThreads").iter().find(|p| p["providerInstanceId"] == instance && p["nativeThreadRef"]["nativeId"] == native);
        if opened != Opened::Resumed || known.is_none() {
            let record = json!({
                "id": new_provider_thread, "driver": driver, "providerInstanceId": instance, "providerSessionId": session_id,
                "appThreadId": thread_id, "ownerNodeId": null,
                "nativeThreadRef": { "driver": driver, "nativeId": native, "strength": "strong" },
                "nativeConversationHeadRef": null, "status": "idle", "firstRunOrdinal": run["ordinal"], "lastRunOrdinal": run["ordinal"],
                "handoffIds": [], "forkedFrom": null, "createdAt": at, "updatedAt": at,
            });
            events.push(event("provider-thread.updated", thread_id, None, record, &at));
            run["providerThreadId"] = json!(new_provider_thread);
        } else if let Some(record) = known {
            // The resumed conversation now reaches this run.
            run["providerThreadId"] = record["id"].clone();
            let mut record = record.clone();
            record["lastRunOrdinal"] = run["ordinal"].clone();
            match record["providerSessionId"].as_str() {
                Some(id) => session_id = id.to_owned(),
                None => record["providerSessionId"] = json!(session_id),
            }
            record["updatedAt"] = json!(at);
            events.push(event("provider-thread.updated", thread_id, None, record, &at));
        }
        let attached = array(projection, "providerSessions").iter().find(|session| session["id"] == session_id.as_str());
        let session = json!({
            "id": session_id, "driver": driver, "providerInstanceId": instance, "status": "running", "cwd": plan.cwd, "model": plan.model,
            "capabilities": capabilities(driver), "createdAt": attached.map_or(json!(at), |session| session["createdAt"].clone()), "updatedAt": at, "lastError": null,
        });
        events.push(event(if attached.is_some() { "provider-session.updated" } else { "provider-session.attached" }, thread_id, None, session, &at));
        events.extend(handoff::consumed_events(projection, run_id, instance, &at));
        provider_thread = run["providerThreadId"].as_str().map(str::to_owned);
        let (attempt_id, turn_id, node_id) = (new_id(), new_id(), format!("turn-node:{run_id}"));
        let attempt = json!({
            "id": attempt_id, "runId": run_id, "attemptOrdinal": 1, "rootNodeId": node_id, "providerInstanceId": instance,
            "providerThreadId": provider_thread, "providerTurnId": turn_id, "reason": "initial", "status": "running", "startedAt": at, "completedAt": null,
        });
        let turn = json!({
            "id": turn_id, "providerThreadId": provider_thread, "nodeId": node_id, "runAttemptId": attempt_id,
            "nativeTurnRef": native_turn.map(|id| native_ref(driver, id)),
            "ordinal": projection["providerTurns"].as_array().map_or(0, Vec::len) + 1, "status": "running", "startedAt": at, "completedAt": null,
        });
        events.push(event("run-attempt.created", thread_id, Some(run_id), attempt, &at));
        events.push(event("provider-turn.updated", thread_id, Some(run_id), turn, &at));
        run["activeAttemptId"] = json!(attempt_id);
        run["status"] = json!("running");
        run["startedAt"] = json!(at);
        events.push(event("run.updated", thread_id, Some(run_id), run, &at));
        events
    })
    .await;
    (alive, provider_thread)
}

/// Records the run as failed with `message`, before the agent produced anything.
pub async fn fail_run(state: &State, driver: &'static str, thread_id: &str, run_id: &str, message: String) {
    let at = now();
    record_run(state, thread_id, run_id, |_, projection| {
        let mut records = Records::new(driver, thread_id, run_id, None, next_ordinal(projection));
        records.failure = Some(message.into());
        records.finish(projection, "failed", &at)
    })
    .await;
}

#[derive(Clone, Copy, PartialEq)]
enum Kind {
    Item,
    Message,
    Node,
    Request,
    Plan,
}

/// The records of one run, and which of them changed since last recorded.
pub struct Records {
    driver: &'static str,
    pub thread_id: String,
    /// Empty on a subagent's thread, whose work belongs to no run.
    run_id: String,
    /// The node a subagent's records hang from.
    node: Option<String>,
    pub provider_thread: Option<String>,
    next_ordinal: u64,
    records: HashMap<String, Value>,
    /// Our item id for each of the agent's item ids.
    native: HashMap<String, String>,
    /// The message each assistant item shows.
    message_of: HashMap<String, String>,
    /// The plans and to-do lists of this run.
    plans: Vec<String>,
    dirty: Vec<(Kind, String)>,
    /// Holds text back while it is written.
    gate: Option<Gate>,
    /// Nothing is held back in the next [`Self::events`].
    all: bool,
    /// The agent's newest message, which the conversation can later be taken back to (Claude;
    /// Codex goes back by turn).
    pub cursor: Option<String>,
    /// How the run ended: `completed`, `interrupted` or `failed`.
    pub ended: Option<String>,
    pub failure: Option<Failure>,
}

/// Why a run failed.
#[derive(Clone, Debug, PartialEq)]
pub struct Failure {
    pub message: String,
    /// The agent's usage limit stopped it.
    pub limited: bool,
    /// When that limit is over, if the agent says.
    pub reset_at: Option<String>,
}

impl Failure {
    pub fn limit(message: impl Into<String>, reset_at: Option<String>) -> Failure {
        Failure { message: message.into(), limited: true, reset_at }
    }
}

impl<T: Into<String>> From<T> for Failure {
    fn from(message: T) -> Failure {
        Failure { message: message.into(), limited: false, reset_at: None }
    }
}

impl Records {
    pub fn new(driver: &'static str, thread_id: &str, run_id: &str, provider_thread: Option<String>, next_ordinal: u64) -> Records {
        Records {
            driver,
            thread_id: thread_id.to_owned(),
            run_id: run_id.to_owned(),
            node: None,
            provider_thread,
            next_ordinal,
            records: HashMap::new(),
            native: HashMap::new(),
            message_of: HashMap::new(),
            plans: Vec::new(),
            dirty: Vec::new(),
            gate: None,
            all: false,
            cursor: None,
            ended: None,
            failure: None,
        }
    }

    /// The records of a subagent's own thread, under its root node.
    pub fn of_subagent(driver: &'static str, thread_id: &str, node: &str) -> Records {
        Records { node: Some(node.to_owned()), ..Records::new(driver, thread_id, "", None, 100) }
    }

    pub fn stream_as(&mut self, mode: Mode) {
        self.gate = Some(Gate::new(mode));
    }

    /// When [`Self::changes`] has held text to show though the agent is quiet.
    pub fn due(&self) -> Option<Instant> {
        self.gate.as_ref().and_then(Gate::next_due)
    }

    /// The text of a record that is being written, and whether it is reasoning.
    fn written(record: &Value) -> Option<(&str, bool)> {
        let kind = record["type"].as_str();
        let text = record["role"] == "assistant" || matches!(kind, Some("assistant_message" | "reasoning"));
        (text && record["streaming"] == true).then(|| (record["text"].as_str().unwrap_or_default(), kind == Some("reasoning")))
    }

    /// The next changes show all there is.
    pub fn show_all(&mut self) {
        self.all = true;
    }

    fn run(&self) -> Option<&str> {
        Some(self.run_id.as_str()).filter(|id| !id.is_empty())
    }

    fn touch(&mut self, kind: Kind, id: &str) {
        if !self.dirty.iter().any(|(k, i)| *k == kind && i == id) {
            self.dirty.push((kind, id.to_owned()));
        }
        if let Some(record) = self.records.get_mut(id).filter(|r| r.get("updatedAt").is_some()) {
            record["updatedAt"] = json!(now());
        }
    }

    /// The place on the timeline after everything the run has shown so far.
    pub fn take_ordinal(&mut self) -> u64 {
        self.next_ordinal += 1;
        self.next_ordinal - 1
    }

    /// The commands still running, as the agent's id and the timeline item of each.
    pub fn open_commands(&self) -> Vec<(String, Value)> {
        let open = |item: &Value| item["type"] == "command_execution" && item["status"] == "running";
        self.native.iter().filter_map(|(native, id)| Some((native.clone(), self.records.get(id).filter(|item| open(item))?.clone()))).collect()
    }

    /// The timeline item of the agent's item `native_id`, if there is one yet.
    pub fn get(&self, native_id: &str) -> Option<&Value> {
        self.native.get(native_id).and_then(|id| self.records.get(id))
    }

    /// The timeline item of the agent's item `native_id`, made with `fields` the first time.
    pub fn item(&mut self, native_id: &str, kind: &str, fields: Value) -> &mut Value {
        let id = match self.native.get(native_id) {
            Some(id) => id.clone(),
            None => {
                let id = new_id();
                let at = now();
                let mut item = json!({
                    "id": id, "threadId": self.thread_id, "runId": self.run(), "nodeId": self.node,
                    "providerThreadId": self.provider_thread, "providerTurnId": null,
                    "nativeItemRef": { "driver": self.driver, "nativeId": native_id, "strength": "strong" },
                    "parentItemId": null, "ordinal": self.next_ordinal, "status": "running", "title": null,
                    "startedAt": at, "completedAt": null, "updatedAt": at, "type": kind,
                });
                self.next_ordinal += 1;
                for (key, value) in fields.as_object().into_iter().flatten() {
                    item[key] = value.clone();
                }
                self.native.insert(native_id.to_owned(), id.clone());
                self.records.insert(id.clone(), item);
                id
            }
        };
        self.touch(Kind::Item, &id);
        self.records.get_mut(&id).expect("item just made")
    }

    pub fn settle(item: &mut Value, status: &str) {
        item["status"] = json!(status);
        if status != "running" {
            item["completedAt"] = json!(now());
            if item.get("streaming").is_some() {
                item["streaming"] = json!(false);
            }
        }
    }

    /// Adds `delta` to the text under `key`, keeping its last [`MAX_OUTPUT`] bytes.
    pub fn append_capped(item: &mut Value, key: &str, delta: &str) {
        let mut text = item[key].as_str().unwrap_or_default().to_owned();
        text.push_str(delta);
        if text.len() > MAX_OUTPUT {
            let mut cut = text.len() - MAX_OUTPUT;
            while !text.is_char_boundary(cut) {
                cut += 1;
            }
            text.drain(..cut);
        }
        item[key] = json!(text);
    }

    /// The message of the assistant item `native_id`, both made the first time.
    fn assistant(&mut self, native_id: &str) -> String {
        if let Some(id) = self.native.get(native_id).and_then(|id| self.message_of.get(id)) {
            let id = id.clone();
            self.touch(Kind::Message, &id);
            return id;
        }
        let message_id = new_id();
        let at = now();
        let message = json!({
            "id": message_id, "threadId": self.thread_id, "runId": self.run(), "nodeId": self.node, "role": "assistant",
            "text": "", "attachments": [], "streaming": true, "createdAt": at, "updatedAt": at,
            "createdBy": "agent", "creationSource": "provider",
        });
        self.records.insert(message_id.clone(), message);
        self.touch(Kind::Message, &message_id);
        let item_id = self.item(native_id, "assistant_message", json!({ "messageId": message_id, "text": "", "streaming": true }))["id"].as_str().unwrap_or_default().to_owned();
        self.message_of.insert(item_id, message_id.clone());
        message_id
    }

    /// Sets the whole text of the assistant item `native_id`; `done` ends its streaming.
    pub fn set_assistant_text(&mut self, native_id: &str, text: &str, done: bool) {
        let message_id = self.assistant(native_id);
        let item_id = self.native[native_id].clone();
        self.touch(Kind::Item, &item_id);
        for id in [&message_id, &item_id] {
            let record = self.records.get_mut(id).expect("assistant records");
            record["text"] = json!(text);
            if done {
                record["streaming"] = json!(false);
            }
        }
        if done {
            Self::settle(self.records.get_mut(&item_id).expect("item"), "completed");
        }
    }

    pub fn append_assistant(&mut self, native_id: &str, delta: &str) {
        let message_id = self.assistant(native_id);
        let text = format!("{}{delta}", self.records[&message_id]["text"].as_str().unwrap_or_default());
        self.set_assistant_text(native_id, &text, false);
    }

    /// The agent's plan or to-do list `native_id` with its content `body`: the plan, its node
    /// and its timeline row. It replaces the one before of its `kind`.
    pub fn plan(&mut self, kind: &'static str, native_id: &str, body: Value, done: bool) {
        let key = format!("{kind}:{native_id}");
        let fresh = self.get(&key).is_none().then(|| json!({ "planId": new_id(), "nodeId": new_id() }));
        let is_new = fresh.is_some();
        let item = self.item(&key, kind, fresh.unwrap_or_default());
        let finished = kind == "todo_list" && body["steps"].as_array().is_some_and(|steps| steps.iter().all(|step| step["status"] == "completed"));
        if kind == "proposed_plan" {
            item["streaming"] = json!(!done);
        }
        for (key, value) in body.as_object().into_iter().flatten() {
            item[key] = value.clone();
        }
        Self::settle(item, if done { "completed" } else { "running" });
        let (plan_id, node_id) = (item["planId"].as_str().unwrap_or_default().to_owned(), item["nodeId"].as_str().unwrap_or_default().to_owned());
        let node = json!({
            "id": node_id, "threadId": item["threadId"], "runId": item["runId"], "parentNodeId": null, "rootNodeId": node_id,
            "kind": if kind == "todo_list" { kind } else { "plan" }, "status": item["status"], "countsForRun": false, "providerThreadId": item["providerThreadId"],
            "providerTurnId": null, "nativeItemRef": item["nativeItemRef"], "runtimeRequestId": null, "checkpointScopeId": null,
            "startedAt": item["startedAt"], "completedAt": item["completedAt"],
        });
        let mut plan = body;
        plan["id"] = json!(plan_id);
        plan["threadId"] = json!(self.thread_id);
        plan["runId"] = json!(self.run());
        plan["nodeId"] = json!(node_id);
        plan["kind"] = json!(kind);
        plan["status"] = json!(if finished { "completed" } else { "active" });
        if is_new {
            for id in self.plans.clone() {
                let earlier = self.records.get_mut(&id).filter(|plan| plan["kind"] == kind && plan["status"] == "active");
                if let Some(earlier) = earlier {
                    earlier["status"] = json!("superseded");
                    self.touch(Kind::Plan, &id);
                }
            }
            self.plans.push(plan_id.clone());
        }
        self.records.insert(node_id.clone(), node);
        self.touch(Kind::Node, &node_id);
        self.records.insert(plan_id.clone(), plan);
        self.touch(Kind::Plan, &plan_id);
    }

    /// Plans of earlier runs that this run's new ones replace.
    fn superseded(&self, projection: &Value, at: &str) -> Vec<Value> {
        let changed: Vec<&Value> = self.dirty.iter().filter(|(kind, _)| *kind == Kind::Plan).filter_map(|(_, id)| self.records.get(id)).collect();
        let earlier = array(projection, "plans").iter().filter(|plan| plan["status"] == "active" && !self.plans.iter().any(|id| plan["id"] == id.as_str()));
        earlier
            .filter(|plan| changed.iter().any(|new| new["kind"] == plan["kind"]))
            .map(|plan| {
                let mut plan = plan.clone();
                plan["status"] = json!("superseded");
                event("plan.updated", &self.thread_id, None, plan, at)
            })
            .collect()
    }

    /// An approval the user must answer, while `session_id` lives. Returns the request id the
    /// UI answers.
    pub fn ask(&mut self, kind: &str, prompt: Option<String>, reason: Option<&str>, session_id: &str) -> String {
        let mut fields = json!({ "requestKind": kind });
        if let Some(prompt) = prompt {
            fields["prompt"] = json!(prompt);
        }
        if let Some(reason) = reason.filter(|r| !r.trim().is_empty()) {
            fields["reason"] = json!(reason);
        }
        self.request(kind, "approval_request", fields, session_id)
    }

    /// Questions the user must answer (see [`questions`]), as [`Self::ask`].
    pub fn ask_user(&mut self, questions: Vec<Value>, session_id: &str) -> String {
        self.request("user_input", "user_input_request", json!({ "questions": questions }), session_id)
    }

    /// A request of `kind`: its node, its pending request, and its row of type `shown` with
    /// `fields`.
    fn request(&mut self, kind: &str, shown: &str, mut fields: Value, session_id: &str) -> String {
        let at = now();
        let request_id = new_id();
        let node_id = new_id();
        let node = json!({
            "id": node_id, "threadId": self.thread_id, "runId": self.run(), "parentNodeId": null, "rootNodeId": node_id,
            "kind": shown, "status": "waiting", "countsForRun": false, "providerThreadId": self.provider_thread,
            "providerTurnId": null, "nativeItemRef": null, "runtimeRequestId": request_id, "checkpointScopeId": null,
            "startedAt": at, "completedAt": null,
        });
        let request = json!({
            "id": request_id, "nodeId": node_id, "providerTurnId": null, "nativeRequestRef": null, "kind": kind,
            "status": "pending", "responseCapability": { "type": "live", "providerSessionId": session_id },
            "createdAt": at, "resolvedAt": null,
        });
        self.records.insert(node_id.clone(), node);
        self.touch(Kind::Node, &node_id);
        self.records.insert(request_id.clone(), request);
        self.touch(Kind::Request, &request_id);
        fields["requestId"] = json!(request_id);
        fields["nodeId"] = json!(node_id);
        let item = self.item(&format!("request:{request_id}"), shown, fields);
        item["status"] = json!("waiting");
        request_id
    }

    /// The events of every record changed since the last call.
    pub fn events(&mut self, at: &str) -> Vec<Value> {
        let mut dirty = std::mem::take(&mut self.dirty);
        let mut gate = self.gate.take();
        // Records whose text shows only in part.
        let mut cut: HashMap<String, usize> = HashMap::new();
        if std::mem::take(&mut self.all) || self.ended.is_some() {
            let hidden = self.records.iter().filter(|(id, record)| Self::written(record).is_some() && !dirty.iter().any(|(_, dirty)| dirty == *id));
            let hidden: Vec<_> = hidden.map(|(id, record)| (if record["role"].is_null() { Kind::Item } else { Kind::Message }, id.clone())).collect();
            dirty.extend(hidden.into_iter().filter(|_| gate.is_some()));
        } else if let Some(gate) = &mut gate {
            let at = Instant::now();
            let due = gate.take_due(at, |id| self.records.get(id).and_then(Self::written).map_or(0, |(text, _)| text.len()));
            dirty.retain(|(_, id)| {
                if due.contains(id) {
                    return false;
                }
                let Some((text, steady)) = self.records.get(id).and_then(Self::written) else {
                    gate.forget(id);
                    return true;
                };
                gate.pass(id, text, steady, at).map(|length| cut.insert(id.clone(), length)).is_some()
            });
            dirty.extend(due.into_iter().map(|id| (if self.records[&id]["role"].is_null() { Kind::Item } else { Kind::Message }, id)));
        }
        self.gate = gate;
        let run = self.run();
        dirty
            .into_iter()
            .filter_map(|(kind, id)| {
                let mut record = self.records.get(&id)?.clone();
                if let Some(length) = cut.get(&id) {
                    record["text"] = json!(&record["text"].as_str()?[..*length]);
                }
                let name = match kind {
                    Kind::Item => "turn-item.updated",
                    Kind::Message => "message.updated",
                    Kind::Node => "node.updated",
                    // Answered elsewhere; this copy only ever holds the question.
                    Kind::Request => "runtime-request.updated",
                    Kind::Plan => "plan.updated",
                };
                Some(event(name, &self.thread_id, run, record, at))
            })
            .collect()
    }

    /// [`Self::events`], and what they change of the thread as stored.
    pub fn changes(&mut self, projection: &Value, at: &str) -> Vec<Value> {
        let mut events = self.superseded(projection, at);
        events.extend(self.events(at));
        events.extend(self.cursor_events(projection, at));
        events
    }

    /// The turns the agent began by itself in this run, after its first.
    pub fn more_turns(&self, projection: &Value, natives: &[String], at: &str) -> Vec<Value> {
        let Some(run) = array(projection, "runs").iter().find(|run| run["id"] == self.run_id.as_str()).filter(|_| !natives.is_empty()) else { return Vec::new() };
        let known = array(projection, "providerTurns").len();
        let turns = natives.iter().zip(known + 1..).map(|(native, ordinal)| {
            let turn = json!({
                "id": new_id(), "providerThreadId": self.provider_thread, "nodeId": format!("turn-node:{}", self.run_id), "runAttemptId": run["activeAttemptId"],
                "nativeTurnRef": native_ref(self.driver, native), "ordinal": ordinal, "status": "running", "startedAt": at, "completedAt": null,
            });
            event("provider-turn.updated", &self.thread_id, Some(&self.run_id), turn, at)
        });
        turns.collect()
    }

    /// Notes a new [`Self::cursor`] on the run's turn. The conversation has moved past the
    /// point a rewind left it at, so that point is dropped.
    fn cursor_events(&mut self, projection: &Value, at: &str) -> Vec<Value> {
        let Some(cursor) = self.cursor.take() else { return Vec::new() };
        let find = |list: &str, key: &str, id: &Value| projection[list].as_array().into_iter().flatten().find(|r| !id.is_null() && r[key] == *id).cloned();
        let run = find("runs", "id", &json!(self.run_id)).unwrap_or_default();
        let mut events = Vec::new();
        if let Some(mut turn) = find("providerTurns", "runAttemptId", &run["activeAttemptId"]) {
            turn["nativeTurnRef"] = native_ref(self.driver, &cursor);
            events.push(event("provider-turn.updated", &self.thread_id, Some(&self.run_id), turn, at));
        }
        if let Some(mut thread) = find("providerThreads", "id", &run["providerThreadId"]).filter(|t| !t["nativeConversationHeadRef"].is_null()) {
            thread["nativeConversationHeadRef"] = Value::Null;
            events.push(event("provider-thread.updated", &self.thread_id, None, thread, at));
        }
        events
    }

    /// The last changes, the failure (if any), and the run ended as `status` with whatever
    /// was still open.
    pub fn finish(&mut self, projection: &Value, status: &str, at: &str) -> Vec<Value> {
        self.show_all();
        let mut events = self.changes(projection, at);
        let mut after = projection.clone();
        for event in &events {
            apply(&mut after, event);
        }
        if let Some(failure) = self.failure.take().filter(|_| status == "failed") {
            let error = json!({
                "id": new_id(), "threadId": self.thread_id, "runId": self.run_id, "nodeId": null,
                "providerThreadId": self.provider_thread, "providerTurnId": null, "nativeItemRef": null, "parentItemId": null,
                "ordinal": next_ordinal(&after).max(self.next_ordinal), "status": "failed", "title": null,
                "startedAt": at, "completedAt": at, "updatedAt": at, "type": "error",
                "failure": {
                    "class": if failure.limited { "usage_limit" } else { "provider_error" }, "message": failure.message.chars().take(4096).collect::<String>(),
                    "code": null, "retryable": failure.limited.then_some(true), "resetAt": failure.reset_at,
                },
            });
            let error = event("turn-item.updated", &self.thread_id, Some(&self.run_id), error, at);
            apply(&mut after, &error);
            events.push(error);
        }
        events.extend(settle_events(&after, status, at));
        events
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn of_type<'a>(events: &'a [Value], kind: &str) -> Vec<&'a Value> {
        events.iter().filter(|e| e["type"] == kind).map(|e| &e["payload"]).collect()
    }

    #[test]
    fn a_failed_run_shows_its_error_and_ends() {
        let mut records = Records::new("codex", "t", "r", None, 0);
        records.failure = Some("Usage limit".into());
        let projection = json!({
            "thread": { "id": "t" }, "turnItems": [], "messages": [], "runtimeRequests": [],
            "runs": [{ "id": "r", "status": "running" }],
        });
        let events = records.finish(&projection, "failed", "x");
        let error = of_type(&events, "turn-item.updated")[0];
        assert_eq!((error["type"].as_str(), error["failure"]["message"].as_str()), (Some("error"), Some("Usage limit")));
        assert_eq!(of_type(&events, "run.updated")[0]["status"], "failed");
    }

    #[test]
    fn a_new_plan_replaces_the_one_before() {
        let mut records = Records::new("codex", "t", "r", None, 0);
        let earlier = json!({ "plans": [
            { "id": "p1", "kind": "proposed_plan", "status": "active" }, { "id": "p2", "kind": "todo_list", "status": "active" }
        ] });
        records.plan("proposed_plan", "a", json!({ "markdown": "A" }), true);
        records.plan("proposed_plan", "b", json!({ "markdown": "B" }), false);
        let events = records.changes(&earlier, "x");
        let plans: Vec<_> = of_type(&events, "plan.updated").into_iter().map(|p| (p["markdown"].as_str(), p["status"].as_str().unwrap())).collect();
        assert_eq!(plans, [(None, "superseded"), (Some("A"), "superseded"), (Some("B"), "active")]);
        let rows = of_type(&events, "turn-item.updated");
        assert_eq!((rows[0]["streaming"].as_bool(), rows[1]["streaming"].as_bool()), (Some(false), Some(true)));
    }

    #[test]
    fn a_slash_command_is_not_a_path() {
        assert!(is_slash_command("/compact now") && !is_slash_command("/usr/bin is") && !is_slash_command("a /b"));
    }

    #[test]
    fn output_keeps_its_end() {
        let mut item = json!({});
        Records::append_capped(&mut item, "output", &"a".repeat(MAX_OUTPUT));
        Records::append_capped(&mut item, "output", "đ");
        let output = item["output"].as_str().unwrap();
        assert!(output.len() <= MAX_OUTPUT && output.ends_with("ađ"));
    }

    #[test]
    fn options_come_as_a_list_or_a_map() {
        assert_eq!(option(&json!({ "options": [{ "id": "effort", "value": "high" }] }), "effort").as_deref(), Some("high"));
        assert_eq!(option(&json!({ "options": { "thinking": false } }), "thinking").as_deref(), Some("false"));
    }
}
