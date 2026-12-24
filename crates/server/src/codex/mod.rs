//! Codex: the `codex app-server` agent. One process serves every thread of an instance; it starts
//! when first needed and stops after a quiet spell, since it holds some 50 MB.
//!
//! - [`rpc`]: the process and its JSON-RPC.
//! - [`background`]: subagents and commands, which may go on past the turn that started them.
//! - [`turn`]: one run of a thread as a Codex turn, mapped to the UI's records.
//! - [`auth`]: signing in and out.
//! - [`home`]: the `CODEX_HOME` of an instance.

pub mod apps;
pub mod auth;
mod background;
pub mod home;
mod rpc;
pub mod turn;

use std::collections::{BTreeMap, HashMap};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use tokio::sync::broadcast::error::RecvError;
use tokio::sync::watch;

use crate::live::Sessions;
use crate::threads::{Answer, now};
use crate::instances;
use crate::usage_limits::{self, codex_windows};
use crate::{State, agent, sign_in};
pub use rpc::{AppServer, Incoming};

/// The driver, and the id of its default instance.
pub const INSTANCE_ID: &str = "codex";

/// The process stops after this long with no turn, question or sign-in going on.
const IDLE_STOP: Duration = Duration::from_secs(5 * 60);

/// A turn Codex is running for an app thread, so Stop can reach it.
pub(crate) struct ActiveTurn {
    instance: Arc<Instance>,
    server: Arc<AppServer>,
    codex_thread: String,
    turn_id: Option<String>,
    /// Set by Stop; the turn task interrupts Codex and gives it a few seconds to confirm.
    stop: watch::Sender<bool>,
}

/// An approval Codex waits on, by the runtime request id the UI answers.
pub(crate) struct Approval {
    server: Arc<AppServer>,
    rpc_id: Value,
    kind: turn::Question,
    /// The thread that shows it: a subagent's own, or `owner`.
    thread_id: String,
    owner: String,
}

/// One set-up of Codex: its process, sign-in and last check.
pub struct Instance {
    pub id: String,
    server: tokio::sync::Mutex<Option<(Value, Arc<AppServer>)>>,
    snapshot: Mutex<Value>,
    last_used: Mutex<Instant>,
    /// The key of a limit reset that was asked for and not answered yet.
    credit_key: tokio::sync::Mutex<Option<String>>,
    pub auth: Arc<sign_in::Flows>,
}

pub struct Codex {
    instances: Mutex<BTreeMap<String, Arc<Instance>>>,
    turns: Mutex<HashMap<String, ActiveTurn>>,
    approvals: Mutex<HashMap<String, Approval>>,
    /// One turn per app thread at a time: a new run waits until the stopped one has ended.
    lanes: Mutex<HashMap<String, Arc<tokio::sync::Mutex<()>>>>,
    pub sessions: Sessions,
}

/// Whether the instance is set up by Zerux rather than on the user's own Codex home.
pub fn is_managed(config: &Value) -> bool {
    config["setupMode"] == "managed"
}

fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|p| p.into_inner())
}

impl Instance {
    fn new(id: &str) -> Instance {
        Instance {
            id: id.to_owned(),
            server: tokio::sync::Mutex::new(None),
            snapshot: Mutex::new(entry(&Probe::unchecked(), &now())),
            last_used: Mutex::new(Instant::now()),
            credit_key: tokio::sync::Mutex::new(None),
            auth: Arc::new(auth::flows(id)),
        }
    }

    /// The provider entry as last checked.
    pub fn provider(&self) -> Value {
        lock(&self.snapshot).clone()
    }

    /// The running process, started (and initialized) if there is none.
    pub async fn server(&self, state: &State) -> Result<Arc<AppServer>, String> {
        *lock(&self.last_used) = Instant::now();
        let mut slot = self.server.lock().await;
        // Changed settings take effect with the next use; a turn still going keeps the old process.
        let set_up = agent::instance(state, &self.id);
        if let Some((_, server)) = slot.as_ref().filter(|(with, server)| server.alive() && !instances::runs_differently(with, &set_up)) {
            return Ok(Arc::clone(server));
        }
        let server = AppServer::start(&instances::program(state, &self.id).await?).await?;
        // Codex tells of the account's limits during every turn. Ends with the process.
        let (id, limits, mut told) = (self.id.clone(), Arc::clone(&state.providers.limits), server.global.subscribe());
        tokio::spawn(async move {
            loop {
                match told.recv().await {
                    Ok((method, params)) if method == "account/rateLimits/updated" => limits.told(&id, codex_windows(&params["rateLimits"])),
                    Ok(_) | Err(RecvError::Lagged(_)) => {}
                    Err(RecvError::Closed) => return,
                }
            }
        });
        *slot = Some((set_up, Arc::clone(&server)));
        Ok(server)
    }

    /// The process, if one runs.
    pub async fn running(&self) -> Option<Arc<AppServer>> {
        let server = self.server.lock().await.as_ref().map(|(_, server)| Arc::clone(server)).filter(|server| server.alive())?;
        *lock(&self.last_used) = Instant::now();
        Some(server)
    }

    /// Lets go of the process, so the next use starts one with the program of then. A turn
    /// still going keeps the old one until it ends.
    pub async fn restart(&self) {
        *self.server.lock().await = None;
    }

    async fn stop_if_idle(&self) {
        if self.auth.active() || lock(&self.last_used).elapsed() < IDLE_STOP {
            return;
        }
        let mut slot = self.server.lock().await;
        if slot.as_ref().is_some_and(|(_, server)| !server.has_routes()) {
            *slot = None;
        }
    }

    /// How much of the account's plan is used. An API key has no plan.
    pub async fn limits(&self, state: &State) -> Value {
        if self.provider()["auth"]["type"] != "chatgpt" {
            return usage_limits::unavailable("unsupported", None);
        }
        let read = async { self.server(state).await?.request("account/rateLimits/read", Value::Null).await };
        match read.await {
            Ok(answer) => usage_limits::codex(&answer),
            Err(error) => usage_limits::unavailable("probeFailed", Some(&error)),
        }
    }

    /// Spends a banked reset of the account's limits: what came of it.
    pub async fn consume_reset_credit(&self, state: &State) -> Result<Value, String> {
        // One at a time, under one key until Codex answers, so a retry cannot spend two.
        let mut key = self.credit_key.lock().await;
        let known = key.get_or_insert_with(|| uuid::Uuid::new_v4().to_string()).clone();
        let answer = self.server(state).await?.request("account/rateLimitResetCredit/consume", json!({ "idempotencyKey": known })).await?;
        *key = None;
        Ok(answer["outcome"].clone())
    }

    /// Sends the conversation `native` and Codex's logs to OpenAI; returns the feedback's id.
    pub async fn upload_feedback(&self, state: &State, native: &str, reason: Option<&str>) -> Result<Value, String> {
        let mut params = json!({ "classification": "bug", "includeLogs": true, "threadId": native });
        if let Some(reason) = reason {
            params["reason"] = json!(reason);
        }
        Ok(self.server(state).await?.request("feedback/upload", params).await?["threadId"].clone())
    }

    async fn probe(&self, state: &State) -> Probe {
        let program = match instances::program(state, &self.id).await {
            Ok(program) => program,
            Err(message) => return Probe::failed(false, None, message),
        };
        let version = agent::version(&program).await;
        let server = match self.server(state).await {
            Ok(server) => server,
            Err(message) => return Probe::failed(true, version, message),
        };
        let account = server.request("account/read", json!({ "refreshToken": false })).await;
        let models = server.request("model/list", json!({})).await;
        match account {
            Ok(account) => Probe { installed: true, version, account: Some(account), models: models.ok(), message: None },
            Err(message) => Probe::failed(true, version, format!("Codex did not report its account: {message}")),
        }
    }
}

impl Codex {
    pub fn new() -> Codex {
        Codex {
            instances: Mutex::new(BTreeMap::new()),
            turns: Mutex::new(HashMap::new()),
            approvals: Mutex::new(HashMap::new()),
            lanes: Mutex::new(HashMap::new()),
            sessions: Sessions::default(),
        }
    }

    pub fn instance(&self, id: &str) -> Arc<Instance> {
        Arc::clone(lock(&self.instances).entry(id.to_owned()).or_insert_with(|| Arc::new(Instance::new(id))))
    }

    /// Forgets an instance the user removed; its process stops once no turn uses it.
    pub fn forget(&self, id: &str) {
        lock(&self.instances).remove(id);
    }

    /// Stops the processes nothing has used for a while.
    pub async fn stop_if_idle(&self) {
        let instances: Vec<Arc<Instance>> = lock(&self.instances).values().cloned().collect();
        for instance in instances {
            instance.stop_if_idle().await;
        }
    }

    /// Checks the instance `id` again (installed, version, account, models) and tells the UI.
    pub async fn refresh(&self, state: &State, id: &str) -> Value {
        let instance = self.instance(id);
        let probe = if agent::enabled(state, id) { instance.probe(state).await } else { Probe::disabled() };
        let entry = entry(&probe, &now());
        *lock(&instance.snapshot) = entry.clone();
        state.providers.changed();
        entry
    }

    /// Whether a turn of instance `id` is going, or its sign-in.
    pub fn is_busy(&self, id: &str) -> bool {
        lock(&self.turns).values().any(|turn| turn.instance.id == id) || lock(&self.instances).get(id).is_some_and(|instance| instance.auth.active())
    }

    pub(crate) fn lane(&self, thread_id: &str) -> Arc<tokio::sync::Mutex<()>> {
        Arc::clone(lock(&self.lanes).entry(thread_id.to_owned()).or_default())
    }

    pub(crate) fn begin_turn(&self, thread_id: &str, instance: &Arc<Instance>, server: &Arc<AppServer>, codex_thread: &str) -> watch::Receiver<bool> {
        let (stop, stopped) = watch::channel(false);
        let turn = ActiveTurn { instance: Arc::clone(instance), server: Arc::clone(server), codex_thread: codex_thread.to_owned(), turn_id: None, stop };
        lock(&self.turns).insert(thread_id.to_owned(), turn);
        stopped
    }

    /// Whether the turn is another one than before.
    pub(crate) fn set_turn_id(&self, thread_id: &str, turn_id: &str) -> bool {
        let mut turns = lock(&self.turns);
        let Some(turn) = turns.get_mut(thread_id).filter(|turn| !turn_id.is_empty() && turn.turn_id.as_deref() != Some(turn_id)) else { return false };
        turn.turn_id = Some(turn_id.to_owned());
        true
    }

    /// The turn of the thread ended: it can no longer be stopped or answered.
    pub(crate) fn end_turn(&self, thread_id: &str) {
        let turn = lock(&self.turns).remove(thread_id);
        lock(&self.approvals).retain(|_, approval| approval.owner != thread_id);
        if let Some(turn) = turn {
            *lock(&turn.instance.last_used) = Instant::now();
        }
    }

    /// Asks Codex to stop the thread's turn, if one is going.
    pub fn interrupt(&self, thread_id: &str) {
        if let Some(turn) = lock(&self.turns).get(thread_id) {
            let _ = turn.stop.send(true);
        }
    }

    /// The other threads with a turn going, when `thread_id` has one: they share its process.
    pub fn other_turns(&self, thread_id: &str) -> Option<Vec<String>> {
        let turns = lock(&self.turns);
        let shared: Vec<String> = turns.keys().filter(|id| *id != thread_id).cloned().collect();
        (turns.contains_key(thread_id) && !shared.is_empty()).then_some(shared)
    }

    /// The process, when the turn of `thread_id` is the only one in it.
    pub fn process_only_for(&self, thread_id: &str) -> Option<u32> {
        let turns = lock(&self.turns);
        turns.get(thread_id).filter(|_| turns.len() == 1)?.server.process()
    }

    /// Sends `turn/interrupt` for the thread's turn, once its id is known.
    pub(crate) async fn send_interrupt(&self, thread_id: &str) {
        let target = lock(&self.turns).get(thread_id).and_then(|turn| {
            turn.turn_id.clone().map(|turn_id| (Arc::clone(&turn.server), turn.codex_thread.clone(), turn_id))
        });
        if let Some((server, codex_thread, turn_id)) = target {
            if let Err(error) = server.request("turn/interrupt", json!({ "threadId": codex_thread, "turnId": turn_id })).await {
                eprintln!("[codex] interrupt {thread_id}: {error}");
            }
        }
    }

    /// Removes turn `turn_id` and all after it from the conversation `native` of `thread_id`.
    pub async fn revert(&self, state: &State, instance: &str, thread_id: &str, native: &str, turn_id: &str) -> Result<(), String> {
        // Work left in the background holds the lane.
        self.interrupt(thread_id);
        let lane = self.lane(thread_id);
        let _lane = lane.lock().await;
        let server = self.instance(instance).server(state).await?;
        if server.loaded_with(native).is_none() {
            server.request("thread/resume", json!({ "threadId": native, "excludeTurns": true })).await?;
            // Without the tools of a run: the next one loads it again if it has any.
            server.mark_loaded(native, &Default::default());
        }
        match server.request("thread/revert", json!({ "threadId": native, "beforeTurnId": turn_id })).await {
            Ok(_) => Ok(()),
            // Gone already: an earlier rewind got this far and then failed on the files.
            Err(error) if error.contains("turn not found") => Ok(()),
            Err(error) => Err(format!("Codex did not go back: {error}")),
        }
    }

    pub(crate) fn wait_for_answer(&self, request_id: &str, server: &Arc<AppServer>, rpc_id: Value, kind: turn::Question, thread_id: &str, owner: &str) {
        let approval = Approval { server: Arc::clone(server), rpc_id, kind, thread_id: thread_id.to_owned(), owner: owner.to_owned() };
        lock(&self.approvals).insert(request_id.to_owned(), approval);
    }

    /// Gives Codex the user's answer to a request of `thread_id`.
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
            Answer::Decision(decision) if matches!(approval.kind, turn::Question::Mcp(_)) => match (&approval.kind, codex_decision(decision)?) {
                (turn::Question::Mcp(accept), "accept") => accept.clone(),
                (turn::Question::Mcp(accept), "acceptForSession") => {
                    let mut accept = accept.clone();
                    accept["_meta"] = json!({ "persist": "session" });
                    accept
                }
                (_, refused) => json!({ "action": refused }),
            },
            Answer::Decision(decision) => json!({ "decision": codex_decision(decision)? }),
            Answer::Answers(answers) => {
                let answers: serde_json::Map<String, Value> =
                    answers.as_object().into_iter().flatten().map(|(id, answer)| (id.clone(), json!({ "answers": agent::answer_texts(answer) }))).collect();
                json!({ "answers": answers })
            }
        };
        approval.server.respond(&approval.rpc_id, Ok(result)).await
    }
}

/// The UI's approval decision as Codex takes it. Codex has no "always" outside its session.
fn codex_decision(decision: &str) -> Result<&'static str, String> {
    match decision {
        "accept" => Ok("accept"),
        "acceptForSession" | "acceptAlways" => Ok("acceptForSession"),
        "decline" => Ok("decline"),
        "cancel" => Ok("cancel"),
        other => Err(format!("Codex does not take the answer '{other}'.")),
    }
}

/// What a check of Codex found.
struct Probe {
    installed: bool,
    version: Option<String>,
    /// `account/read`.
    account: Option<Value>,
    /// `model/list`.
    models: Option<Value>,
    message: Option<String>,
}

impl Probe {
    fn unchecked() -> Probe {
        Probe { installed: false, version: None, account: None, models: None, message: Some("Codex has not been checked yet.".to_owned()) }
    }

    fn disabled() -> Probe {
        Probe { installed: false, version: None, account: None, models: None, message: Some("Codex is disabled in settings.".to_owned()) }
    }

    fn failed(installed: bool, version: Option<String>, message: String) -> Probe {
        Probe { installed, version, account: None, models: None, message: Some(message) }
    }
}

pub fn plan_label(plan: &str) -> Option<&'static str> {
    Some(match plan {
        "free" => "ChatGPT Free Subscription",
        "go" => "ChatGPT Go Subscription",
        "plus" => "ChatGPT Plus Subscription",
        "pro" => "ChatGPT Pro 200 Subscription",
        "prolite" => "ChatGPT Pro 100 Subscription",
        "team" | "business" => "ChatGPT Business Subscription",
        "enterprise" => "ChatGPT Enterprise Subscription",
        "edu" => "ChatGPT Edu Subscription",
        _ => return None,
    })
}

/// A Codex model from `model/list`, with its reasoning efforts as the UI's option descriptor.
fn model_entry(model: &Value) -> Value {
    let default_effort = model["defaultReasoningEffort"].as_str();
    let options: Vec<Value> = model["supportedReasoningEfforts"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|effort| effort["reasoningEffort"].as_str())
        .map(|effort| {
            let mut option = json!({ "id": effort, "label": agent::effort_label(effort) });
            if Some(effort) == default_effort {
                option["isDefault"] = json!(true);
            }
            option
        })
        .collect();
    let mut descriptors = Vec::new();
    if !options.is_empty() {
        let mut descriptor = json!({ "id": "reasoningEffort", "label": "Reasoning", "type": "select", "options": options });
        if let Some(effort) = default_effort {
            descriptor["currentValue"] = json!(effort);
        }
        descriptors.push(descriptor);
    }
    let mut entry = json!({
        "slug": model["model"],
        "name": model["displayName"].as_str().or(model["model"].as_str()).unwrap_or_default(),
        "isCustom": false,
        "capabilities": { "optionDescriptors": descriptors },
    });
    if model["isDefault"] == true {
        entry["isDefault"] = json!(true);
    }
    entry
}

/// The provider entry for a probe, as the UI reads it.
fn entry(probe: &Probe, checked_at: &str) -> Value {
    let account = probe.account.as_ref().map(|a| &a["account"]).filter(|a| a.is_object());
    let needs_sign_in = probe.account.as_ref().is_some_and(|a| a["account"].is_null() && a["requiresOpenaiAuth"] == true);
    let (status, auth, message) = if let Some(account) = account {
        let mut auth = json!({ "status": "authenticated", "type": account["type"] });
        let label = match account["type"].as_str() {
            Some("apiKey") => Some("OpenAI API Key"),
            Some("chatgpt") => account["planType"].as_str().and_then(plan_label),
            _ => None,
        };
        if let Some(label) = label {
            auth["label"] = json!(label);
        }
        if let Some(email) = account["email"].as_str().filter(|e| !e.is_empty()) {
            auth["email"] = json!(email);
        }
        ("ready", auth, probe.message.clone())
    } else if needs_sign_in {
        ("error", json!({ "status": "unauthenticated" }), Some("Codex CLI is not signed in. Sign in from Codex's provider settings, or run `codex login`.".to_owned()))
    } else if probe.account.is_some() {
        ("ready", json!({ "status": "unknown" }), probe.message.clone())
    } else {
        let status = if probe.installed || probe.message.as_deref() == Some("Codex has not been checked yet.") { "warning" } else { "error" };
        (status, json!({ "status": "unknown" }), probe.message.clone())
    };
    let models: Vec<Value> = probe.models.as_ref().and_then(|m| m["data"].as_array()).into_iter().flatten().filter(|m| m["hidden"] != true).map(model_entry).collect();
    let mut entry = json!({
        "enabled": message.as_deref() != Some("Codex is disabled in settings."),
        "installed": probe.installed,
        "version": probe.version,
        "status": status,
        "auth": auth,
        "checkedAt": checked_at,
        "models": models,
        "slashCommands": crate::providers::skills::codex_commands(),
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

    #[test]
    fn a_signed_in_account_and_its_models_make_a_ready_entry() {
        let probe = Probe {
            installed: true,
            version: Some("0.179.0".into()),
            account: Some(json!({ "account": { "type": "chatgpt", "email": "a@b.c", "planType": "plus" }, "requiresOpenaiAuth": true })),
            models: Some(json!({ "data": [
                { "model": "gpt-x", "displayName": "GPT-X", "isDefault": true, "hidden": false, "defaultReasoningEffort": "medium",
                  "supportedReasoningEfforts": [{ "reasoningEffort": "low" }, { "reasoningEffort": "medium" }] },
                { "model": "old", "displayName": "Old", "hidden": true, "supportedReasoningEfforts": [] },
            ] })),
            message: None,
        };
        let entry = entry(&probe, "2026-12-22T00:00:00.000Z");
        assert_eq!(entry["status"], "ready");
        assert_eq!(entry["auth"], json!({ "status": "authenticated", "type": "chatgpt", "label": "ChatGPT Plus Subscription", "email": "a@b.c" }));
        let models = entry["models"].as_array().unwrap();
        assert_eq!(models.len(), 1);
        assert_eq!(models[0]["isDefault"], true);
        let reasoning = &models[0]["capabilities"]["optionDescriptors"][0];
        assert_eq!(reasoning["currentValue"], "medium");
        assert_eq!(reasoning["options"][1], json!({ "id": "medium", "label": "Medium", "isDefault": true }));
    }

    #[test]
    fn a_signed_out_codex_asks_to_sign_in() {
        let probe = Probe { installed: true, version: None, account: Some(json!({ "account": null, "requiresOpenaiAuth": true })), models: Some(json!({ "data": [] })), message: None };
        let entry = entry(&probe, "2026-12-22T00:00:00.000Z");
        assert_eq!((entry["status"].as_str(), entry["auth"]["status"].as_str()), (Some("error"), Some("unauthenticated")));
        assert!(entry["message"].as_str().unwrap().contains("codex login"));
    }

    #[test]
    fn decisions_codex_lacks_map_to_its_nearest() {
        assert_eq!(codex_decision("acceptAlways"), Ok("acceptForSession"));
        assert!(codex_decision("maybe").is_err());
    }
}
