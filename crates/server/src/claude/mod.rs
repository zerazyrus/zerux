//! Claude: the `claude` CLI, driven over stdio the way the Claude Agent SDK drives it. No process
//! stays up: a run starts one for its turn, and a status check starts one just to read the account
//! and models from `initialize`.
//!
//! - [`cli`]: the process and its stream-json.
//! - [`turn`]: one run of a thread as a Claude turn, mapped to the UI's records.
//! - [`background`]: subagents and commands, which may go on past the turn that started them.
//! - [`workflow`]: the state of a script that runs agents.
//! - [`auth`]: signing in and out with `claude auth`.

pub mod apps;
pub mod auth;
mod background;
mod cli;
pub mod files;
pub mod limits;
pub mod skills;
pub mod turn;
mod workflow;

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, Weak};
use std::time::Duration;

use serde_json::{Value, json};
use tokio::sync::watch;

use crate::live::Sessions;
use crate::instances::{self, Program};
use crate::mcp_apps::Refusal;
use crate::threads::{Answer, now};
use crate::providers::skills as skills_of;
use crate::{State, agent, sign_in, usage_limits};
use cli::{Cli, Launch};

/// The driver, and the id of its default instance.
pub const INSTANCE_ID: &str = "claudeAgent";

/// The folder of Claude's own settings, skills and conversations.
pub fn config_folder(program: &Program) -> PathBuf {
    let home = || program.variable("HOME").map_or_else(crate::paths::home, PathBuf::from).join(".claude");
    program.variable("CLAUDE_CONFIG_DIR").map_or_else(home, PathBuf::from)
}

/// Where Claude reads settings from: a home of the user's own leaves out the host's user settings.
pub(crate) fn setting_sources(program: &Program) -> &'static str {
    if program.variable("CLAUDE_CONFIG_DIR").is_some() { "project,local" } else { "user,project,local" }
}

const UNCHECKED: &str = "Claude has not been checked yet.";

/// A tool call Claude waits on, by the runtime request id the UI answers.
struct Approval {
    cli: Arc<Cli>,
    ask: turn::Ask,
    /// The thread that shows it: a subagent's own, or `owner`.
    thread_id: String,
    /// The thread whose process asks.
    owner: String,
}

/// The process at work for a thread, and the shell commands it runs.
struct Work {
    cli: Weak<Cli>,
    /// Claude's session, and each command's timeline row with its task id.
    native: String,
    commands: Vec<(String, String)>,
    cwd: std::path::PathBuf,
    /// No run or background work: only what may follow the last turn.
    waiting: bool,
}

/// One set-up of Claude: its sign-in and last check.
pub struct Instance {
    pub id: String,
    snapshot: Mutex<Value>,
    pub auth: Arc<sign_in::Flows>,
}

impl Instance {
    /// The provider entry as last checked.
    pub fn provider(&self) -> Value {
        lock(&self.snapshot).clone()
    }
}

pub struct Claude {
    instances: Mutex<BTreeMap<String, Arc<Instance>>>,
    /// The instance and the Stop of each running run, by app thread.
    runs: Mutex<HashMap<String, (String, watch::Sender<bool>)>>,
    approvals: Mutex<HashMap<String, Approval>>,
    /// One run per app thread at a time: a new run waits until the stopped one has ended.
    lanes: Mutex<HashMap<String, Arc<tokio::sync::Mutex<()>>>>,
    /// By app thread.
    work: Mutex<HashMap<String, Work>>,
    pub sessions: Sessions,
}

fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|p| p.into_inner())
}

impl Claude {
    pub fn new() -> Claude {
        Claude {
            instances: Mutex::new(BTreeMap::new()),
            runs: Mutex::new(HashMap::new()),
            approvals: Mutex::new(HashMap::new()),
            lanes: Mutex::new(HashMap::new()),
            work: Mutex::new(HashMap::new()),
            sessions: Sessions::default(),
        }
    }

    pub fn instance(&self, id: &str) -> Arc<Instance> {
        let unchecked = || {
            let snapshot = Mutex::new(entry(&Probe::message(false, None, UNCHECKED), &now()));
            Arc::new(Instance { id: id.to_owned(), snapshot, auth: Arc::new(auth::flows(id)) })
        };
        Arc::clone(lock(&self.instances).entry(id.to_owned()).or_insert_with(unchecked))
    }

    /// Forgets an instance the user removed.
    pub fn forget(&self, id: &str) {
        lock(&self.instances).remove(id);
    }

    /// Checks the instance `id` again (installed, version, account, models) and tells the UI.
    pub async fn refresh(&self, state: &State, id: &str) -> Value {
        let probe = if agent::enabled(state, id) { probe(state, id).await } else { Probe::message(false, None, "Claude is disabled in settings.") };
        let entry = entry(&probe, &now());
        *lock(&self.instance(id).snapshot) = entry.clone();
        if let Some(usage) = &probe.usage {
            let limits = usage.as_ref().map_or_else(|error| usage_limits::unavailable("probeFailed", Some(error)), usage_limits::claude);
            state.providers.limits.checked(id, &entry["auth"], limits);
        }
        state.providers.changed();
        entry
    }

    /// Whether a run of instance `id` is going, or its sign-in.
    pub fn is_busy(&self, id: &str) -> bool {
        lock(&self.runs).values().any(|(instance, _)| instance == id) || lock(&self.instances).get(id).is_some_and(|instance| instance.auth.active())
    }

    pub(crate) fn lane(&self, thread_id: &str) -> Arc<tokio::sync::Mutex<()>> {
        Arc::clone(lock(&self.lanes).entry(thread_id.to_owned()).or_default())
    }

    pub(crate) fn begin_run(&self, thread_id: &str, instance: &str) -> watch::Receiver<bool> {
        let (stop, stopped) = watch::channel(false);
        lock(&self.runs).insert(thread_id.to_owned(), (instance.to_owned(), stop));
        stopped
    }

    /// The run of the thread ended: it can no longer be stopped or answered.
    pub(crate) fn end_run(&self, thread_id: &str) {
        lock(&self.runs).remove(thread_id);
        lock(&self.work).remove(thread_id);
        lock(&self.approvals).retain(|_, approval| approval.owner != thread_id);
    }

    /// `cli` works for the thread, on Claude's session `native`.
    fn attach(&self, thread_id: &str, cli: &Arc<Cli>, native: &str, cwd: &str) {
        lock(&self.work).insert(thread_id.to_owned(), Work { cli: Arc::downgrade(cli), native: native.to_owned(), commands: Vec::new(), cwd: cwd.into(), waiting: false });
    }

    fn set_waiting(&self, thread_id: &str, waiting: bool) {
        if let Some(work) = lock(&self.work).get_mut(thread_id) {
            work.waiting = waiting;
        }
    }

    /// Ends the processes that only wait in `folder`, which is about to be removed: Windows keeps
    /// a folder some process works in, and elsewhere the next run would find itself nowhere.
    pub async fn leave(&self, folder: &std::path::Path) {
        let waiting: Vec<String> = lock(&self.work).iter().filter(|(_, work)| work.waiting && work.cwd.starts_with(folder)).map(|(thread, _)| thread.clone()).collect();
        for thread in waiting {
            self.interrupt(&thread);
            for _ in 0..50 {
                if self.process(&thread).is_none() {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(100)).await;
            }
        }
    }

    fn set_commands(&self, thread_id: &str, commands: Vec<(String, String)>) {
        if let Some(work) = lock(&self.work).get_mut(thread_id) {
            work.commands = commands;
        }
    }

    /// Claude's session and task id of the running command shown by timeline row `item`.
    pub fn command_task(&self, item: &str) -> Option<(String, String)> {
        lock(&self.work).values().find_map(|work| Some((work.native.clone(), work.commands.iter().find(|(id, _)| id == item)?.1.clone())))
    }

    /// Stops a subagent or workflow of the thread. None when no process works for the thread.
    pub async fn stop_task(&self, thread_id: &str, task_id: &str) -> Option<Result<(), String>> {
        let cli = lock(&self.work).get(thread_id).and_then(|work| work.cli.upgrade())?;
        Some(cli.request(json!({ "subtype": "stop_task", "task_id": task_id })).await.map(|_| ()))
    }

    /// The process answering the thread, if one is.
    pub fn process(&self, thread_id: &str) -> Option<u32> {
        lock(&self.work).get(thread_id)?.cli.upgrade()?.process()
    }

    /// The process at work for the thread, for the MCP apps shown in its session `native`.
    pub(crate) fn app_connection(&self, thread_id: &str, native: &str) -> Result<apps::Connection, Refusal> {
        let cli = lock(&self.work).get(thread_id).filter(|work| work.native == native).and_then(|work| work.cli.upgrade()).ok_or(Refusal::Stopped)?;
        if cli.serves_apps() { Ok(apps::Connection(cli)) } else { Err(Refusal::Failed("This Claude Code does not support MCP apps.".to_owned())) }
    }

    /// Asks Claude to stop the thread's run, if one is going.
    pub fn interrupt(&self, thread_id: &str) {
        if let Some((_, stop)) = lock(&self.runs).get(thread_id) {
            let _ = stop.send(true);
        }
    }

    pub(crate) fn wait_for_answer(&self, ask: turn::Ask, cli: &Arc<Cli>, thread_id: &str, owner: &str) {
        let request_id = ask.request_id.clone();
        lock(&self.approvals).insert(request_id, Approval { cli: Arc::clone(cli), ask, thread_id: thread_id.to_owned(), owner: owner.to_owned() });
    }

    /// Claude took back its question (the CLI's request id): it can no longer be answered.
    pub(crate) fn withdraw(&self, cli_request_id: &str) {
        lock(&self.approvals).retain(|_, approval| approval.ask.cli_request_id != cli_request_id);
    }

    /// Whether Claude waits on the runtime request `request_id`.
    pub fn waits_on(&self, request_id: &str) -> bool {
        lock(&self.approvals).contains_key(request_id)
    }

    /// Gives Claude the user's answer to a request of `thread_id`.
    pub async fn answer(&self, thread_id: &str, request_id: &str, answer: &Answer) -> Result<(), String> {
        let approval = {
            let mut approvals = lock(&self.approvals);
            match approvals.get(request_id) {
                Some(approval) if approval.thread_id == thread_id => approvals.remove(request_id),
                _ => None,
            }
        };
        let approval = approval.ok_or("This request is no longer waiting for an answer.")?;
        let result = match answer {
            Answer::Decision(decision) => permission_result(&approval.ask, decision)?,
            Answer::Answers(answers) => {
                let answers: serde_json::Map<String, Value> =
                    answers.as_object().into_iter().flatten().map(|(question, answer)| (question.clone(), json!(agent::answer_texts(answer).join(", ")))).collect();
                json!({ "behavior": "allow", "updatedInput": { "questions": approval.ask.input["questions"], "answers": answers } })
            }
        };
        approval.cli.respond(&approval.ask.cli_request_id, Ok(result)).await
    }
}

/// The UI's approval decision as the answer to Claude's `can_use_tool`.
fn permission_result(ask: &turn::Ask, decision: &str) -> Result<Value, String> {
    Ok(match decision {
        "accept" => json!({ "behavior": "allow", "updatedInput": ask.input }),
        "acceptForSession" | "acceptAlways" => {
            let suggestions: Vec<Value> = ask
                .suggestions
                .as_array()
                .into_iter()
                .flatten()
                .map(|suggestion| {
                    let mut suggestion = suggestion.clone();
                    suggestion["destination"] = json!("session");
                    suggestion
                })
                .collect();
            let rules = if suggestions.is_empty() {
                vec![json!({ "type": "addRules", "rules": [{ "toolName": ask.tool_name }], "behavior": "allow", "destination": "session" })]
            } else {
                suggestions
            };
            json!({ "behavior": "allow", "updatedInput": ask.input, "updatedPermissions": rules })
        }
        "decline" => json!({ "behavior": "deny", "message": "User declined tool execution." }),
        "cancel" => json!({ "behavior": "deny", "message": "User cancelled tool execution.", "interrupt": true }),
        other => return Err(format!("Claude does not take the answer '{other}'.")),
    })
}

/// What a check of Claude found.
struct Probe {
    installed: bool,
    version: Option<String>,
    /// The `initialize` answer: account, models.
    init: Option<Value>,
    /// The `get_usage` answer.
    usage: Option<Result<Value, String>>,
    message: Option<String>,
}

impl Probe {
    fn message(installed: bool, version: Option<String>, message: &str) -> Probe {
        Probe { installed, version, init: None, usage: None, message: Some(message.to_owned()) }
    }
}

/// Claude's `initialize` answer in `cwd` (account, models, commands), from a process of its own.
pub async fn initialize(program: Program, cwd: &Path) -> Result<Value, String> {
    Ok(ask(program, cwd, false).await?.0)
}

/// Claude's `initialize` answer, and when `usage` is wanted what a signed-in account has used.
async fn ask(program: Program, cwd: &Path, usage: bool) -> Result<(Value, Option<Result<Value, String>>), String> {
    let args = vec!["--setting-sources".into(), setting_sources(&program).into()];
    let (cli, _incoming) = Cli::start(&Launch { program, cwd: cwd.to_owned(), args, thread_id: None })?;
    let init = cli.request(json!({ "subtype": "initialize", "hooks": null })).await;
    let signed_in = init.as_ref().is_ok_and(|init| auth_of(&init["account"])["status"] == "authenticated");
    let usage = if usage && signed_in {
        // The check must not wait long for it: a sign-in shows only once the check is done.
        let read = tokio::time::timeout(Duration::from_secs(10), cli.request(json!({ "subtype": "get_usage" }))).await;
        Some(read.unwrap_or_else(|_| Err("Claude did not answer in time.".to_owned())))
    } else {
        None
    };
    cli.close().await;
    Ok((init?, usage))
}

async fn probe(state: &State, id: &str) -> Probe {
    let program = match instances::program(state, id).await {
        Ok(program) => program,
        Err(message) => return Probe { installed: false, version: None, init: None, usage: None, message: Some(message) },
    };
    let version = agent::version(&program).await;
    let home = crate::paths::home();
    match ask(program, &home, true).await {
        Ok((init, usage)) => Probe { installed: true, version, init: Some(init), usage, message: None },
        Err(error) => Probe::message(true, version, &format!("Claude did not report its account: {error}")),
    }
}

/// How the UI names a Claude plan ("Claude Pro Subscription").
fn plan_label(plan: &str) -> String {
    let name = match plan.to_lowercase().as_str() {
        "claudemaxsubscription" | "max" | "max5" => "Max".to_owned(),
        "max20" => "Ultra".to_owned(),
        "enterprise" => "Enterprise".to_owned(),
        "team" => "Team".to_owned(),
        "pro" => "Pro".to_owned(),
        "free" => "Free".to_owned(),
        other => {
            let mut chars = other.chars();
            chars.next().map(|first| first.to_uppercase().chain(chars).collect()).unwrap_or_default()
        }
    };
    format!("Claude {name} Subscription")
}

/// The auth state of a Claude account from `initialize`.
fn auth_of(account: &Value) -> Value {
    let set = |key: &str| account[key].as_str().filter(|v| !v.is_empty() && *v != "none");
    let provider = set("apiProvider").filter(|p| *p != "firstParty");
    let signed_in = provider.is_some() || set("tokenSource").is_some() || set("apiKeySource").is_some() || set("email").is_some() || set("subscriptionType").is_some();
    if !signed_in {
        return json!({ "status": "unauthenticated" });
    }
    let mut auth = json!({ "status": "authenticated" });
    let api_key = set("apiKeySource").is_some() || set("tokenSource").is_some_and(|source| source.to_lowercase().contains("key") || source.to_lowercase().contains("authtoken"));
    if provider == Some("bedrock") {
        auth["type"] = json!("bedrock");
        auth["label"] = json!("Amazon Bedrock");
    } else if api_key {
        auth["type"] = json!("apiKey");
        auth["label"] = json!("Claude API Key");
    } else if let Some(plan) = set("subscriptionType") {
        auth["type"] = json!(plan);
        auth["label"] = json!(plan_label(plan));
    }
    if let Some(email) = set("email") {
        auth["email"] = json!(email);
    }
    auth
}

/// A model Claude reported, with its efforts as the UI's option descriptor.
fn model_entry(model: &Value) -> Value {
    let slug = model["value"].as_str().unwrap_or_default();
    let mut options = vec![json!({ "id": "default", "label": "Default", "isDefault": true })];
    options.extend(model["supportedEffortLevels"].as_array().into_iter().flatten().filter_map(Value::as_str).map(|level| json!({ "id": level, "label": agent::effort_label(level) })));
    let descriptors = if model["supportsEffort"] == true && options.len() > 1 {
        vec![json!({ "id": "effort", "label": "Reasoning", "type": "select", "options": options, "currentValue": "default" })]
    } else {
        Vec::new()
    };
    let mut entry = json!({
        "slug": slug,
        "name": model["displayName"].as_str().unwrap_or(slug),
        "isCustom": false,
        "capabilities": { "optionDescriptors": descriptors },
    });
    if slug == "default" {
        entry["isDefault"] = json!(true);
    }
    entry
}

/// The provider entry for a probe, as the UI reads it.
fn entry(probe: &Probe, checked_at: &str) -> Value {
    let (status, auth, message) = match &probe.init {
        Some(init) => {
            let auth = auth_of(&init["account"]);
            if auth["status"] == "authenticated" {
                ("ready", auth, None)
            } else {
                ("error", auth, Some("Claude Code is not signed in. Sign in to Claude Code in this provider's settings, or run `claude auth login`, then try again.".to_owned()))
            }
        }
        None => (if probe.installed || probe.message.as_deref() == Some(UNCHECKED) { "warning" } else { "error" }, json!({ "status": "unknown" }), probe.message.clone()),
    };
    let models: Vec<Value> = probe.init.as_ref().and_then(|init| init["models"].as_array()).into_iter().flatten().map(model_entry).collect();
    let mut entry = json!({
        "enabled": probe.message.as_deref() != Some("Claude is disabled in settings."),
        "installed": probe.installed,
        "version": probe.version,
        "status": status,
        "auth": auth,
        "checkedAt": checked_at,
        "models": models,
        "slashCommands": probe.init.as_ref().map(skills_of::claude_commands).unwrap_or_else(|| vec![skills_of::compact()]),
        "skills": [],
    });
    if let Some(message) = message {
        entry["message"] = json!(message);
    }
    entry
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ask(suggestions: Value) -> turn::Ask {
        turn::Ask { request_id: "r".into(), cli_request_id: "c".into(), tool_name: "Bash".into(), input: json!({ "command": "ls" }), suggestions }
    }

    #[test]
    fn decisions_become_claude_permission_results() {
        assert_eq!(permission_result(&ask(Value::Null), "accept").unwrap(), json!({ "behavior": "allow", "updatedInput": { "command": "ls" } }));
        let session = permission_result(&ask(json!([{ "type": "addRules", "destination": "localSettings" }])), "acceptForSession").unwrap();
        assert_eq!(session["updatedPermissions"][0]["destination"], "session");
        let fallback = permission_result(&ask(Value::Null), "acceptForSession").unwrap();
        assert_eq!(fallback["updatedPermissions"][0]["rules"][0]["toolName"], "Bash");
        assert_eq!(permission_result(&ask(Value::Null), "cancel").unwrap()["interrupt"], true);
        assert!(permission_result(&ask(Value::Null), "maybe").is_err());
    }

    #[test]
    fn the_account_decides_the_sign_in() {
        assert_eq!(auth_of(&json!({ "tokenSource": "none", "apiProvider": "firstParty" })), json!({ "status": "unauthenticated" }));
        let pro = auth_of(&json!({ "tokenSource": "claude.ai", "subscriptionType": "pro", "email": "a@b.c", "apiProvider": "firstParty" }));
        assert_eq!(pro, json!({ "status": "authenticated", "type": "pro", "label": "Claude Pro Subscription", "email": "a@b.c" }));
        assert_eq!(auth_of(&json!({ "apiKeySource": "ANTHROPIC_API_KEY" }))["label"], "Claude API Key");
    }

    #[test]
    fn a_signed_out_claude_still_lists_its_models() {
        let init = json!({
            "account": { "tokenSource": "none", "apiProvider": "firstParty" },
            "models": [{ "value": "default", "displayName": "Default (recommended)", "supportsEffort": true, "supportedEffortLevels": ["low", "xhigh"] }],
        });
        let entry = entry(&Probe { installed: true, version: Some("2.1.354".into()), init: Some(init), usage: None, message: None }, "x");
        assert_eq!((entry["status"].as_str(), entry["auth"]["status"].as_str()), (Some("error"), Some("unauthenticated")));
        let model = &entry["models"][0];
        assert_eq!((model["slug"].as_str(), model["isDefault"].as_bool()), (Some("default"), Some(true)));
        let labels: Vec<&str> = model["capabilities"]["optionDescriptors"][0]["options"].as_array().unwrap().iter().map(|o| o["label"].as_str().unwrap()).collect();
        assert_eq!(labels, ["Default", "Low", "Extra High"]);
    }
}
