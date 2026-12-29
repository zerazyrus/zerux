//! Agents that speak the Agent Client Protocol: those of the ACP Registry, and any local
//! command that speaks it. Like Claude, no process stays up: a
//! run starts one, goes back to the thread's session in it, and stops it when the turn ends.
//!
//! - [`rpc`]: the process and its JSON-RPC.
//! - [`session`]: `initialize`, and opening a session.
//! - [`config`]: the models, modes and options of a session.
//! - [`catalog`]: the registry, and installing its agents.
//! - [`turn`]: one run of a thread as a prompt, mapped to the UI's records.
//! - [`policy`], [`form`], [`client`]: answering what the agent asks for.
//! - [`auth`]: signing in and out.
//! - [`accounts`]: the Google accounts of Antigravity, and going from one to another.
//! - [`manage`]: the agent's own sessions and model providers, for the settings.

pub mod accounts;
pub mod auth;
pub mod catalog;
mod antigravity;
mod client;
pub mod cloudgo;
mod cloudgo_vpn;
mod config;
mod form;
mod manage;
mod omp;
mod policy;
mod rpc;
mod session;
pub mod turn;

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde_json::{Value, json};
use tokio::sync::watch;

pub use manage::command;

use crate::threads::{Answer, now};
use crate::{State, agent, instances, sign_in, usage_limits};
use catalog::Catalog;
use rpc::{Connection, Failure, Launch};
use session::Agent;

/// The driver of any agent. It has no default instance: each one names its agent.
pub const DRIVER: &str = "acpRegistry";
/// Google's Antigravity, whose CLI `agy` speaks the protocol by itself.
pub const ANTIGRAVITY: &str = "antigravity";
/// OMP, whose CLI speaks it too and runs the models of many vendors.
pub const OMP: &str = "omp";
/// What the UI calls Antigravity's own choice of model.
const ANTIGRAVITY_MODEL: &str = "antigravity-default";

/// Whether agents of `driver` are run from here.
pub fn runs(driver: &str) -> bool {
    [DRIVER, ANTIGRAVITY, OMP].contains(&driver)
}

fn is_antigravity(state: &State, id: &str) -> bool {
    instances::driver(state, id) == Some(ANTIGRAVITY)
}

fn is_omp(state: &State, id: &str) -> bool {
    instances::driver(state, id) == Some(OMP)
}

/// Whether the agent is a CLI Zerux knows, rather than one the user names.
fn has_own_cli(state: &State, id: &str) -> bool {
    is_antigravity(state, id) || is_omp(state, id)
}

const USAGE_WAIT: Duration = Duration::from_secs(30);
/// How long a checked agent gets to list its commands, which come after the session opens.
const COMMANDS_WAIT: Duration = Duration::from_secs(3);

/// What the agent waits on, by the runtime request id the UI answers.
pub(crate) enum Question {
    /// Its own choices, as `session/request_permission` listed them. A command approved here may
    /// open its terminal unasked, counted in `granted`.
    Permission { options: Value, is_command: bool, granted: Arc<AtomicUsize> },
    /// A command it wants to run in a terminal of Zerux.
    Terminal { terminals: Arc<client::Terminals>, params: Value, launch: Launch, cwd: PathBuf },
    Form(form::Form),
    /// A page the user should open.
    Page,
}

struct Approval {
    connection: Arc<Connection>,
    rpc_id: Value,
    question: Question,
    thread_id: String,
}

struct Run {
    stop: watch::Sender<bool>,
    driver: Option<&'static str>,
    /// The process, once it started, and its program.
    pid: Option<u32>,
    binary: PathBuf,
}

/// One set-up agent: its sign-in and last check.
pub struct Instance {
    pub id: String,
    snapshot: Mutex<Value>,
    pub auth: Arc<sign_in::Flows>,
}

#[derive(Default)]
pub struct Acp {
    pub catalog: Catalog,
    accounts: accounts::Accounts,
    gateway_proxies: cloudgo_vpn::Proxies,
    instances: Mutex<BTreeMap<String, Arc<Instance>>>,
    /// By app thread.
    runs: Mutex<HashMap<String, Run>>,
    approvals: Mutex<HashMap<String, Approval>>,
    lanes: Mutex<HashMap<String, Arc<tokio::sync::Mutex<()>>>>,
    /// The session's modes before a thread went into plan mode, to go back to after.
    before_plan: Mutex<HashMap<String, Vec<(String, String)>>>,
    /// The sessions told how to reach the app's tools from a terminal.
    told_of_tools: Mutex<HashSet<String>>,
}

fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|p| p.into_inner())
}

/// How to run the agent of instance `id`. A registry agent is installed first when `install`.
async fn launch(state: &State, id: &str, install: bool) -> Result<Launch, Value> {
    let config = &agent::instance(state, id)["config"];
    let mut env = instances::environment(state, id).await;
    let override_path = instances::text(config, "commandPath");
    let args = || config["commandArgs"].as_array().into_iter().flatten().filter_map(|arg| arg.as_str().map(str::to_owned)).collect::<Vec<_>>();
    let path = env.iter().rev().find(|(name, _)| name == "PATH").map(|(_, path)| path.clone());
    let find = |name: &str| {
        if crate::paths::is_path(name) { Some(agent::expand_home(name)).map(|path| agent::program_file(&path).unwrap_or(path)).filter(|path| path.is_file()) } else { agent::find_program(path.as_ref(), name) }
            .ok_or_else(|| catalog::error("runner_unavailable", format!("The program '{name}' was not found on this computer.")))
    };
    if has_own_cli(state, id) {
        if is_omp(state, id) {
            // Asked for a terminal, OMP would draw one that ACP cannot show.
            env.push(("PI_NO_PTY".to_owned(), "1".into()));
        }
        let program = instances::program(state, id).await.map_err(|message| catalog::error("runner_unavailable", message))?;
        let mut args = vec!["acp".to_owned()];
        if is_omp(state, id) {
            cloudgo::route(state, &mut env, &mut args).await;
        }
        return Ok(Launch { binary: program.binary, args, env });
    }
    if config["source"] == "local" {
        let name = override_path.ok_or_else(|| catalog::error("agent_not_configured", "Set the command of this ACP agent in Settings → Providers."))?;
        return Ok(Launch { binary: find(name)?, args: args(), env });
    }
    let agent_id = instances::text(config, "agentId").ok_or_else(|| catalog::error("agent_not_configured", "Pick an agent of the ACP Registry in Settings → Providers."))?;
    let preference = config["distribution"].as_str().unwrap_or("auto");
    let mut launch = match state.acp.catalog.installed(state, agent_id, preference) {
        Some(launch) => launch,
        None if install => state.acp.catalog.launch(state, agent_id, preference).await?,
        None => return Err(catalog::error("install_failed", format!("'{agent_id}' is not installed on this computer yet. It is installed when a thread first uses it."))),
    };
    // What the user set comes over what the registry says.
    launch.env.append(&mut env);
    if let Some(name) = override_path {
        launch.binary = find(name)?;
    }
    launch.args.extend(args());
    Ok(launch)
}

/// How much of the Antigravity account's plan is used, from `agy usage`.
pub async fn antigravity_limits(state: &State, id: &str) -> Value {
    let read = async {
        let mut command = instances::program(state, id).await?.command();
        command.args(["usage", "--json"]).current_dir(std::env::temp_dir()).stdin(std::process::Stdio::null()).kill_on_drop(true);
        let output = tokio::time::timeout(USAGE_WAIT, command.output()).await.map_err(|_| "Antigravity did not answer in time.".to_owned())?.map_err(|error| error.to_string())?;
        serde_json::from_slice(&output.stdout).map_err(|_| "This Antigravity CLI does not report usage. Update it to see limits.".to_owned())
    };
    match read.await {
        Ok(answer) => usage_limits::antigravity(&answer),
        Err(error) => usage_limits::unavailable("probeFailed", Some(&error)),
    }
}

fn message_of(error: &Value) -> String {
    error["message"].as_str().unwrap_or("The agent could not be started.").to_owned()
}

/// The ways to sign in as the settings show them, from `initialize`.
fn auth_methods(init: &Value) -> Vec<Value> {
    let method = |method: &Value| {
        let id = config::opaque(&method["id"], 128)?;
        let kind = match method["type"].as_str() {
            Some("terminal") => "terminal",
            Some("env_var") => "credentials",
            _ => "agent",
        };
        let mut shown = json!({ "id": id, "name": config::bounded(&method["name"], 256).unwrap_or_else(|| id.to_owned()), "type": kind });
        if let Some(description) = config::bounded(&method["description"], config::MAX_DESCRIPTION) {
            shown["description"] = json!(description);
        }
        Some(shown)
    };
    init["authMethods"].as_array().into_iter().flatten().filter_map(method).take(32).collect()
}

/// An empty folder to start agents in when no project is concerned.
fn scratch(state: &State) -> std::io::Result<PathBuf> {
    let folder = state.options.data_dir.join("providers/acp-check");
    std::fs::create_dir_all(&folder)?;
    Ok(folder)
}

impl Acp {
    pub fn instance(&self, id: &str) -> Arc<Instance> {
        let unchecked = || {
            Arc::new(Instance { id: id.to_owned(), snapshot: Mutex::new(unchecked_entry()), auth: Arc::new(sign_in::Flows::new(id, json!([]))) })
        };
        Arc::clone(lock(&self.instances).entry(id.to_owned()).or_insert_with(unchecked))
    }

    pub fn provider(&self, id: &str) -> Value {
        lock(&self.instance(id).snapshot).clone()
    }

    pub fn forget(&self, id: &str) {
        lock(&self.instances).remove(id);
    }

    /// Checks instance `id` again by opening a session in it, and tells the UI.
    pub async fn refresh(&self, state: &State, id: &str) -> Value {
        let instance = self.instance(id);
        let was_off = lock(&instance.snapshot)["status"] == "disabled";
        if was_off && agent::enabled(state, id) {
            // Just turned on: the check takes seconds, and must not look like it is still off.
            *lock(&instance.snapshot) = unchecked_entry();
            state.providers.changed();
        }
        let mut found = if agent::enabled(state, id) { check(state, id).await } else { entry("disabled", None, &now()) };
        let config = &agent::instance(state, id)["config"];
        if has_own_cli(state, id) {
            // The vendor's script puts the CLI in place; a program of the user's own is theirs to install.
            found["setup"] = json!({ "canAuthenticate": true, "canInstall": instances::text(config, "binaryPath").is_none() });
        }
        if let Some(agent_id) = instances::text(config, "agentId").filter(|id| config["source"] != "local" && catalog::is_id(id)) {
            found["iconUrl"] = json!(format!("https://cdn.agentclientprotocol.com/registry/v1/latest/{agent_id}.svg"));
        }
        if is_antigravity(state, id) && found["installed"] == true {
            accounts::describe(state, id, &mut found).await;
        }
        *lock(&self.instance(id).snapshot) = found.clone();
        state.providers.changed();
        found
    }

    /// Whether a process runs from `folder`.
    fn uses(&self, folder: &Path) -> bool {
        lock(&self.runs).values().any(|run| run.binary.starts_with(folder))
    }

    pub(crate) fn lane(&self, thread_id: &str) -> Arc<tokio::sync::Mutex<()>> {
        Arc::clone(lock(&self.lanes).entry(thread_id.to_owned()).or_default())
    }

    fn begin_run(&self, thread_id: &str, driver: Option<&'static str>) -> watch::Receiver<bool> {
        let (stop, stopped) = watch::channel(false);
        lock(&self.runs).insert(thread_id.to_owned(), Run { stop, driver, pid: None, binary: PathBuf::new() });
        stopped
    }

    /// The threads whose turn runs on `driver` now.
    fn running(&self, driver: &str) -> Vec<String> {
        lock(&self.runs).iter().filter(|(_, run)| run.driver == Some(driver)).map(|(thread, _)| thread.clone()).collect()
    }

    /// Reads again who is signed in to Antigravity, without checking the CLI.
    async fn describe_accounts(&self, state: &State) {
        for (id, _) in instances::all(state).into_iter().filter(|(_, driver)| *driver == ANTIGRAVITY) {
            let mut found = self.provider(&id);
            if found["installed"] == true {
                accounts::describe(state, &id, &mut found).await;
                *lock(&self.instance(&id).snapshot) = found;
            }
        }
        state.providers.changed();
    }

    fn attach(&self, thread_id: &str, launch: &Launch, pid: Option<u32>) {
        if let Some(run) = lock(&self.runs).get_mut(thread_id) {
            (run.pid, run.binary) = (pid, launch.binary.clone());
        }
    }

    fn end_run(&self, thread_id: &str) {
        lock(&self.runs).remove(thread_id);
        lock(&self.approvals).retain(|_, approval| approval.thread_id != thread_id);
    }

    pub fn process(&self, thread_id: &str) -> Option<u32> {
        lock(&self.runs).get(thread_id)?.pid
    }

    pub fn interrupt(&self, thread_id: &str) {
        if let Some(run) = lock(&self.runs).get(thread_id) {
            let _ = run.stop.send(true);
        }
    }

    fn wait_for_answer(&self, request_id: String, approval: Approval) {
        lock(&self.approvals).insert(request_id, approval);
    }

    /// Tells the agent that nobody will answer what it still asks for the thread.
    async fn withdraw(&self, thread_id: &str) {
        let open: Vec<Approval> = {
            let mut approvals = lock(&self.approvals);
            let ids: Vec<String> = approvals.iter().filter(|(_, approval)| approval.thread_id == thread_id).map(|(id, _)| id.clone()).collect();
            ids.iter().filter_map(|id| approvals.remove(id)).collect()
        };
        for approval in open {
            let _ = approval.settle(&Answer::Decision("cancel".to_owned())).await;
        }
    }

    pub fn waits_on(&self, request_id: &str) -> bool {
        lock(&self.approvals).contains_key(request_id)
    }

    /// Gives the agent the user's answer to a request of `thread_id`.
    pub async fn answer(&self, thread_id: &str, request_id: &str, answer: &Answer) -> Result<(), String> {
        let approval = {
            let mut approvals = lock(&self.approvals);
            if approvals.get(request_id).is_some_and(|approval| approval.thread_id == thread_id) { approvals.remove(request_id) } else { None }
        };
        let approval = approval.ok_or("This request is no longer waiting for an answer.")?;
        approval.settle(answer).await;
        if matches!(answer, Answer::Decision(decision) if decision == "cancel") {
            self.interrupt(thread_id);
        }
        Ok(())
    }

    /// The commands and skills the agent lists for a session.
    fn set_commands(&self, state: &State, id: &str, advertised: &Value) {
        let (commands, skills) = config::commands(advertised);
        let instance = self.instance(id);
        let mut snapshot = lock(&instance.snapshot);
        if snapshot["slashCommands"] != json!(commands) || snapshot["skills"] != json!(skills) {
            snapshot["slashCommands"] = json!(commands);
            snapshot["skills"] = json!(skills);
            state.providers.changed();
        }
    }
}

impl Approval {
    async fn settle(&self, answer: &Answer) {
        let reply = match (&self.question, answer) {
            (Question::Permission { options, is_command, granted }, Answer::Decision(decision)) => {
                if *is_command && decision.starts_with("accept") {
                    granted.fetch_add(1, Ordering::Relaxed);
                }
                Ok(policy::outcome(options, decision))
            }
            (Question::Terminal { terminals, params, launch, cwd }, Answer::Decision(decision)) if decision.starts_with("accept") => terminals.create(params, launch, cwd),
            (Question::Terminal { .. }, _) => Err(Failure::local("The user did not allow this command.")),
            (Question::Form(form), Answer::Answers(answers)) => Ok(form.respond(answers)),
            (Question::Page, Answer::Answers(answers)) => {
                let opened = answers.as_object().into_iter().flatten().any(|(_, answer)| agent::answer_texts(answer).iter().any(|text| text == turn::PAGE_OPENED));
                Ok(json!({ "action": if opened { "accept" } else { "decline" } }))
            }
            (Question::Permission { .. }, _) => Ok(policy::cancelled()),
            (Question::Form(_) | Question::Page, _) => Ok(json!({ "action": "cancel" })),
        };
        self.connection.respond(&self.rpc_id, reply).await;
    }
}

fn entry(status: &str, message: Option<&str>, checked_at: &str) -> Value {
    let mut entry = json!({
        "enabled": status != "disabled", "installed": false, "version": null, "status": status, "auth": { "status": "unknown" }, "checkedAt": checked_at,
        "models": config::Setup::default().shown_models(), "slashCommands": [], "skills": [],
        "setup": { "canAuthenticate": false, "canInstall": false },
    });
    if let Some(message) = message {
        entry["message"] = json!(message);
    }
    entry
}

fn unchecked_entry() -> Value {
    entry("warning", Some("This agent has not been checked yet."), &now())
}

/// The provider entry of instance `id`, from a session opened in it and removed again.
async fn check(state: &State, id: &str) -> Value {
    let at = now();
    let mut launch = match launch(state, id, false).await {
        Ok(launch) => launch,
        // The UI takes a "warning" of an agent it knows for a check still going on.
        Err(error) => return entry(if has_own_cli(state, id) { "error" } else { "warning" }, Some(&message_of(&error)), &at),
    };
    let folder = match scratch(state) {
        Ok(folder) => folder,
        Err(error) => return entry("error", Some(&format!("Could not prepare a folder for the agent: {error}")), &at),
    };
    let is_omp = is_omp(state, id);
    let _aside = is_omp.then(|| omp::Sessions::aside(&mut launch, &folder));
    let mut found = entry("ready", None, &at);
    found["installed"] = json!(true);
    let mut agent = match Agent::start(&launch, &folder).await {
        Ok(agent) => agent,
        Err(failure) => {
            found["status"] = json!("error");
            found["message"] = json!(failure.message);
            return found;
        }
    };
    let methods = if is_omp { auth_methods(&json!({ "authMethods": omp::auth_methods() })) } else { auth_methods(&agent.init) };
    found["version"] = json!(config::bounded(&agent.init["agentInfo"]["version"], 128));
    found["setup"]["canAuthenticate"] = json!(!methods.is_empty());
    found["nativeSessions"] = json!({ "canList": agent.can("list"), "canLoad": agent.can_load(), "canResume": agent.can("resume"), "canDelete": agent.can("delete") });
    found["configurableProviders"] = json!(agent.can_configure_providers());
    let instance = state.acp.instance(id);
    instance.auth.set_methods(json!(methods));
    match agent.open(&folder.to_string_lossy(), json!([]), None).await {
        Ok(mut opened) => {
            let deadline = tokio::time::Instant::now() + COMMANDS_WAIT;
            while session::commands_in(&opened.updates).is_none() && tokio::time::Instant::now() < deadline && agent.connection.alive() {
                tokio::time::sleep(Duration::from_millis(100)).await;
                let more = agent.waiting();
                for update in &more { opened.setup.update(update); }
                opened.updates.extend(more);
            }
            let (commands, skills) = config::commands(session::commands_in(&opened.updates).unwrap_or(&Value::Null));
            found["slashCommands"] = json!(commands);
            found["skills"] = json!(skills);
            if is_omp && !opened.setup.has_models() {
                found["status"] = json!("error");
                found["auth"] = json!({ "status": "unauthenticated" });
                found["message"] = json!("OMP is not signed in to any model provider. Sign in here, or set an API key as a variable below.");
                return found;
            }
            if is_omp {
                let models = omp::models(&mut agent, &opened.id, &opened.setup).await;
                found["subProviders"] = json!(omp::vendors(&models));
                found["models"] = json!(models);
            } else {
                found["models"] = json!(opened.setup.shown_models());
            }
            found["auth"] = json!({ "status": "authenticated", "canLogout": agent.can_log_out() });
            if agent.can("delete") {
                let _ = agent.call("session/delete", json!({ "sessionId": opened.id }), Duration::from_secs(5)).await;
            }
        }
        Err(failure) => {
            found["status"] = json!("error");
            let sign_in = failure.needs_sign_in();
            found["auth"] = json!({ "status": if sign_in { "unauthenticated" } else { "unknown" } });
            found["message"] = json!(if sign_in { "The agent is not signed in. Sign in here, or set its API key as a variable below.".to_owned() } else { failure.message });
        }
    }
    found
}
