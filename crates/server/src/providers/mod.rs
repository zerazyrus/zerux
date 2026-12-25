//! What the UI sees and does with agent instances, whichever agent they run: the provider
//! entries, their checks, sign-in, installs and updates.
//!
//! - [`advisory`]: whether a newer version of a CLI is out, how it was installed, and updating it.
//! - [`install`]: installing a CLI that is missing.
//! - [`skills`]: the skills and commands a CLI offers in a folder.
//! - [`background`]: checks while the UI is open.

pub mod advisory;
pub mod auto_update;
pub mod background;
pub mod codex_runtime;
pub mod download;
pub mod install;
pub mod skills;

use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::sync::{Arc, Mutex};

use serde_json::{Value, json};
use tokio::sync::broadcast;
use zerux_protocol::Exit;

use crate::rpc::Reply;
use crate::usage_limits::Limits;
use crate::usage_limits::sources::Sources;
use crate::{State, acp, agent, claude, codex, echo, instances, sign_in};

/// What is known of an instance beside its agent's own entry.
#[derive(Clone, Default)]
struct Extra {
    /// `versionAdvisory`.
    advisory: Option<Value>,
    /// `updateState`.
    update: Option<Value>,
}

pub struct Providers {
    /// Sent after a provider entry changed.
    pub changes: broadcast::Sender<()>,
    extras: Mutex<HashMap<String, Extra>>,
    pub activity: background::Activity,
    pub installs: install::Installs,
    latest: advisory::Latest,
    /// Package managers with an update going.
    updating: tokio::sync::Mutex<HashSet<String>>,
    pub limits: Arc<Limits>,
    pub sources: Sources,
}

fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|p| p.into_inner())
}

pub fn setup_error(instance: &str, operation: &str, detail: impl Into<String>) -> Value {
    json!({ "_tag": "ProviderSetupError", "instanceId": instance, "operation": operation, "detail": detail.into() })
}

impl Providers {
    pub fn new() -> Providers {
        let changes = broadcast::channel(16).0;
        Providers {
            limits: Arc::new(Limits::new(changes.clone())),
            sources: Sources::default(),
            changes,
            extras: Mutex::default(),
            activity: background::Activity::default(),
            installs: install::Installs::default(),
            latest: advisory::Latest::default(),
            updating: tokio::sync::Mutex::default(),
        }
    }

    pub fn changed(&self) {
        let _ = self.changes.send(());
    }

    fn set_extra(&self, id: &str, change: impl FnOnce(&mut Extra)) {
        change(lock(&self.extras).entry(id.to_owned()).or_default());
        self.changed();
    }
}

/// The entry of instance `id` as its agent last reported it.
pub fn entry(state: &State, id: &str) -> Value {
    match instances::driver(state, id) {
        Some(codex::INSTANCE_ID) => state.codex.instance(id).provider(),
        Some(claude::INSTANCE_ID) => state.claude.instance(id).provider(),
        Some(acp::DRIVER | acp::ANTIGRAVITY | acp::OMP) => state.acp.provider(id),
        Some(_) => echo::provider(&crate::threads::now()),
        None => Value::Null,
    }
}

/// Whether instance `id` is installed and signed in.
pub fn ready(state: &State, id: &str) -> bool {
    entry(state, id)["status"] == "ready"
}

/// Every instance the UI can pick, as last checked.
pub fn list(state: &State) -> Vec<Value> {
    let extras = lock(&state.providers.extras).clone();
    let dressed = |(id, driver): (String, &'static str)| {
        let entry = entry(state, &id);
        let limits = state.providers.limits.of(&id, &entry["auth"]);
        let mut entry = instances::dress(state, &id, driver, entry);
        if let Some(limits) = limits {
            entry["usageLimits"] = limits;
        }
        if let Some(extra) = extras.get(&id) {
            if let Some(advisory) = extra.advisory.as_ref().filter(|advisory| advisory["currentVersion"] == entry["version"]) {
                entry["versionAdvisory"] = advisory.clone();
            }
            if let Some(update) = &extra.update {
                entry["updateState"] = update.clone();
            }
        }
        entry
    };
    instances::all(state).into_iter().map(dressed).collect()
}

/// [`list`] for a client that asked for `/usage-limits` among the commands: agents whose limits
/// are known, by themselves or from a hub, offer it.
pub fn list_for(state: &State, payload: &Value) -> Vec<Value> {
    let mut providers = list(state);
    if payload["usageLimitsCommand"] == true {
        offer_limits(&mut providers, &state.providers.sources.current.borrow());
    }
    providers
}

fn offer_limits(providers: &mut [Value], sources: &[Value]) {
    let hub_accounts = sources.iter().flat_map(|source| source["accounts"].as_array().into_iter().flatten());
    let own = providers.iter().filter(|provider| provider["enabled"] == true && provider["installed"] == true && provider["availability"] != "unavailable" && !provider["usageLimits"].is_null());
    let known: HashSet<Value> = own.chain(hub_accounts).map(|account| account["driver"].clone()).collect();
    // The accounts of a hub that cannot be read could be anyone's.
    let unread = sources.iter().any(|source| source["kind"] == "cliproxy" && !source["error"].is_null() && source["accounts"].as_array().is_none_or(Vec::is_empty));
    for provider in providers.iter_mut().filter(|provider| unread || known.contains(&provider["driver"])) {
        if let Some(commands) = provider["slashCommands"].as_array_mut() {
            commands.push(json!({ "name": "usage-limits", "description": "Show this provider's usage limits" }));
        }
    }
}

/// Checks one instance again, and whether its CLI has a newer version.
pub async fn refresh(state: &State, id: &str) {
    match instances::driver(state, id) {
        Some(codex::INSTANCE_ID) => state.codex.refresh(state, id).await,
        Some(claude::INSTANCE_ID) => state.claude.refresh(state, id).await,
        Some(acp::DRIVER | acp::ANTIGRAVITY | acp::OMP) => state.acp.refresh(state, id).await,
        _ => return,
    };
    // Claude tells its limits with the check.
    if instances::driver(state, id) != Some(claude::INSTANCE_ID) {
        read_limits(state, id).await;
    }
    advisory::check(state, id).await;
}

/// Reads how much of its plan instance `id` has used.
pub async fn read_limits(state: &State, id: &str) {
    let driver = instances::driver(state, id);
    if driver == Some(claude::INSTANCE_ID) {
        state.claude.refresh(state, id).await;
        return;
    }
    let provider = entry(state, id);
    if provider["status"] != "ready" {
        return;
    }
    let limits = match driver {
        Some(codex::INSTANCE_ID) => state.codex.instance(id).limits(state).await,
        Some(acp::ANTIGRAVITY) => acp::antigravity_limits(state, id).await,
        Some(acp::OMP) => match acp::cloudgo::limits(state, id).await {
            Some(limits) => limits,
            None => return state.providers.limits.forget(id),
        },
        _ => return,
    };
    state.providers.limits.checked(id, &provider["auth"], limits);
}

pub async fn refresh_all(state: &State) {
    futures_util::future::join_all(instances::all(state).iter().map(|(id, _)| refresh(state, id))).await;
}

/// The sign-in flows of `instance`, for the agents that sign in from the UI.
fn flows(state: &State, instance: &str) -> Option<(&'static str, Arc<sign_in::Flows>)> {
    match instances::driver(state, instance)? {
        codex::INSTANCE_ID => Some((codex::INSTANCE_ID, Arc::clone(&state.codex.instance(instance).auth))),
        claude::INSTANCE_ID => Some((claude::INSTANCE_ID, Arc::clone(&state.claude.instance(instance).auth))),
        driver @ (acp::DRIVER | acp::ANTIGRAVITY | acp::OMP) => Some((driver, Arc::clone(&state.acp.instance(instance).auth))),
        _ => None,
    }
}

fn answer(result: Result<Value, Value>) -> Exit {
    match result {
        Ok(value) => Exit::Success { value },
        Err(error) => Exit::fail(error),
    }
}

/// The `provider.*` methods and the `server.*` ones about providers.
pub async fn command(state: &Arc<State>, tag: &str, payload: &Value, reply: &Reply) -> Exit {
    let instance = payload["instanceId"].as_str().unwrap_or_default();
    match tag {
        "server.reportClientActivity" => {
            state.providers.activity.report(payload);
            Exit::Success { value: Value::Null }
        }
        "server.refreshProviders" => Exit::Success { value: refresh_command(state, payload).await },
        "server.getProviderRuntimeModeLimits" => {
            let limits = if instances::driver(state, instance) == Some(claude::INSTANCE_ID) {
                claude::limits::runtime_modes(state, instance, Path::new(payload["cwd"].as_str().unwrap_or("/"))).await
            } else {
                Vec::new()
            };
            Exit::Success { value: json!({ "limits": limits }) }
        }
        "server.updateProvider" => answer(advisory::update(state, payload).await),
        // The UI asks for the server's version on npm; Zerux is not published there.
        "server.getNpmRelease" => Exit::Success { value: Value::Null },
        "provider.install.subscribe" => install::subscribe(state, instance, reply).await,
        "provider.install.start" => answer(install::start(state, instance).await),
        "provider.install.cancel" => answer(install::cancel(state, instance, payload["operationId"].as_str().unwrap_or_default()).await),
        "provider.install.remove" => answer(install::remove(state, instance).await),
        "provider.auth.subscribe" => auth_subscribe(state, instance, reply).await,
        "provider.consumeResetCredit" => answer(consume_reset_credit(state, payload).await),
        "provider.uploadFeedback" => answer(upload_feedback(state, payload).await),
        _ => answer(auth(state, tag, instance, payload).await),
    }
}

/// `server.refreshProviders`: checks again, or reads what one agent offers in one folder.
async fn refresh_command(state: &State, payload: &Value) -> Value {
    let instance = payload["instanceId"].as_str();
    let cwd = payload["cwd"].as_str();
    let (Some(id), Some(cwd)) = (instance, cwd) else {
        // The model manifest is read elsewhere, and needs no check of the CLIs.
        if payload["modelCatalogOnly"] != true {
            let limits_only = payload["limitsOnly"] == true;
            match instance {
                Some(id) if limits_only => read_limits(state, id).await,
                Some(id) => refresh(state, id).await,
                None => {
                    let all = async {
                        if limits_only {
                            futures_util::future::join_all(instances::all(state).iter().map(|(id, _)| read_limits(state, id))).await;
                        } else {
                            refresh_all(state).await;
                        }
                    };
                    tokio::join!(all, state.providers.sources.refresh(state, true));
                }
            }
        }
        return json!({ "providers": if payload["omitProviders"] == true { Vec::new() } else { list_for(state, payload) } });
    };
    let snapshot = skills::snapshot(state, id, cwd).await;
    let mut providers = list_for(state, payload);
    if payload["workspaceSnapshotsOnDemand"] == true {
        providers.retain(|provider| provider["instanceId"] == id);
        for provider in &mut providers {
            // Only the folder's snapshot is read from this answer.
            for list in ["models", "slashCommands", "skills"] {
                provider[list] = json!([]);
            }
        }
    }
    if let (Some(snapshot), Some(provider)) = (snapshot, providers.iter_mut().find(|provider| provider["instanceId"] == id)) {
        provider["workspaceSnapshots"] = json!([snapshot]);
    }
    json!({ "providers": providers })
}

async fn auth_subscribe(state: &State, instance: &str, reply: &Reply) -> Exit {
    let Some((_, auth)) = flows(state, instance) else {
        let idle = json!({
            "instanceId": instance, "phase": "idle", "flowId": null, "authorizationUrl": null, "expiresAt": null, "message": null, "interaction": null,
            "credentialOwner": "provider",
        });
        reply.chunk(vec![idle]).await;
        return std::future::pending().await;
    };
    let mut changes = auth.changes.subscribe();
    reply.chunk(vec![auth.wire()]).await;
    loop {
        match changes.recv().await {
            Ok(flow) => reply.chunk(vec![flow]).await,
            Err(broadcast::error::RecvError::Lagged(_)) => reply.chunk(vec![auth.wire()]).await,
            Err(broadcast::error::RecvError::Closed) => return std::future::pending().await,
        }
    }
}

async fn auth(state: &Arc<State>, tag: &str, instance: &str, payload: &Value) -> Result<Value, Value> {
    let operation = tag.rsplit('.').next().unwrap_or_default();
    let (driver, auth) = flows(state, instance).ok_or_else(|| setup_error(instance, operation, "This provider has no sign-in."))?;
    let is_claude = driver == claude::INSTANCE_ID;
    let flow_id = payload["flowId"].as_str().unwrap_or_default();
    let method = payload["methodId"].as_str();
    match operation {
        "start" if acp::runs(driver) => Ok(acp::auth::start(state, instance, method)),
        "start" if is_claude => Ok(claude::auth::start(state, instance, method.unwrap_or("claudeai"))),
        "start" => Ok(codex::auth::start(state, instance, method.unwrap_or("chatgpt"), payload["callbackMode"].as_str().unwrap_or("server"))),
        "respond" => auth.respond(flow_id, &payload["response"]),
        "complete" => auth.complete(flow_id, payload["callbackUrl"].as_str().unwrap_or_default()),
        "cancel" => Ok(auth.cancel(flow_id)),
        // Codex and Claude keep one sign-in per home, which "Sign out" removes
        "removeMethod" => Err(setup_error(instance, "remove-method", "This provider does not keep removable sign-in accounts.")),
        "saveAccount" | "selectAccount" | "removeAccount" if driver == acp::ANTIGRAVITY => {
            let account = payload["accountId"].as_str().unwrap_or_default();
            acp::accounts::command(state, operation, instance, account).await.map_err(|message| auth.error(operation, &message))?;
            Ok(auth.wire())
        }
        "saveAccount" | "selectAccount" | "removeAccount" => Err(setup_error(instance, operation, "This provider does not keep several accounts.")),
        _ if acp::runs(driver) => acp::auth::logout(state, instance).await,
        _ if is_claude => claude::auth::logout(state, instance).await,
        _ => codex::auth::logout(state, instance).await,
    }
}

/// Spends a banked reset of the Codex account's limits.
async fn consume_reset_credit(state: &State, payload: &Value) -> Result<Value, Value> {
    let Some(id) = payload["instanceId"].as_str() else {
        return state.providers.sources.consume(state, payload).await;
    };
    let failed = |detail: &str| setup_error(id, "consume-reset-credit", detail);
    let driver = instances::driver(state, id).ok_or_else(|| failed("Provider instance not found."))?;
    if !agent::enabled(state, id) {
        return Err(failed("This provider is disabled."));
    }
    if driver != codex::INSTANCE_ID {
        return Err(failed("This provider does not bank reset credits."));
    }
    let outcome = state.codex.instance(id).consume_reset_credit(state).await.map_err(|error| {
        eprintln!("[codex] reset credit: {error}");
        failed("Codex could not redeem the reset credit.")
    })?;
    refresh(state, id).await;
    Ok(json!({ "outcome": outcome }))
}

/// Sends the thread's Codex conversation and logs to OpenAI.
async fn upload_feedback(state: &State, payload: &Value) -> Result<Value, Value> {
    let thread_id = payload["threadId"].as_str().unwrap_or_default();
    let failed = |cause: String| json!({ "_tag": "ProviderUploadFeedbackError", "threadId": thread_id, "cause": cause });
    let (projection, _) = state.projects.store.thread(thread_id).map_err(|e| failed(e.to_string()))?.ok_or_else(|| failed("Thread was not found.".into()))?;
    let id = projection["thread"]["modelSelection"]["instanceId"].as_str().unwrap_or_default();
    if instances::driver(state, id) != Some(codex::INSTANCE_ID) {
        return Err(failed(format!("Provider '{id}' does not support feedback uploads.")));
    }
    let native = projection["providerThreads"].as_array().into_iter().flatten().rev().find(|t| t["providerInstanceId"] == id);
    let native = native.and_then(|t| t["nativeThreadRef"]["nativeId"].as_str()).ok_or_else(|| failed("The thread has no Codex conversation yet.".into()))?;
    let feedback = state.codex.instance(id).upload_feedback(state, native, payload["reason"].as_str()).await.map_err(failed)?;
    Ok(json!({ "feedbackId": feedback }))
}
