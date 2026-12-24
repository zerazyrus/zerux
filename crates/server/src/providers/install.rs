//! Installing a CLI the user does not have: the vendor's own script, or for Codex instances
//! in the `managed` set-up a copy Zerux keeps for itself (see [`codex_runtime`]).

use std::collections::HashMap;
use std::process::Stdio;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde_json::{Value, json};
use tokio::sync::watch;
use zerux_protocol::Exit;

use super::{codex_runtime, download, lock, refresh, setup_error};
use crate::instances::{self, Program};
use crate::rpc::Reply;
use crate::threads::new_id;
use crate::{State, acp, agent, claude, codex};

const SCRIPT_WAIT: Duration = Duration::from_secs(15 * 60);

/// One install at a time per route; its state is what every subscriber sees.
#[derive(Default)]
pub struct Installs(Mutex<HashMap<&'static str, Arc<Slot>>>);

struct Slot {
    state: watch::Sender<Value>,
    cancel: watch::Sender<bool>,
}

/// How an instance is installed.
#[derive(Clone, Copy, PartialEq)]
enum Route {
    /// The vendor's script for this driver.
    Script(&'static str),
    Managed,
}

impl Route {
    fn key(self) -> &'static str {
        match self {
            Route::Script(driver) => driver,
            Route::Managed => "codex-managed",
        }
    }

    fn driver(self) -> &'static str {
        match self {
            Route::Script(driver) => driver,
            Route::Managed => codex::INSTANCE_ID,
        }
    }
}

fn idle(driver: &str) -> Value {
    json!({
        "driver": driver, "operationId": null, "phase": "idle", "downloadedBytes": 0, "totalBytes": null, "version": null, "installedVersion": null,
        "canRemove": false, "message": null,
    })
}

fn going(state: &Value) -> bool {
    matches!(state["phase"].as_str(), Some("downloading" | "extracting" | "verifying"))
}

impl Installs {
    fn slot(&self, state: &State, route: Route) -> Arc<Slot> {
        let new = || {
            let mut first = idle(route.driver());
            if route == Route::Managed {
                describe_managed(state, &mut first);
            }
            Arc::new(Slot { state: watch::channel(first).0, cancel: watch::channel(false).0 })
        };
        Arc::clone(lock(&self.0).entry(route.key()).or_insert_with(new))
    }
}

/// Puts the copy Zerux has on the state of a managed install.
fn describe_managed(state: &State, value: &mut Value) {
    let active = codex_runtime::active(state);
    value["canRemove"] = json!(codex_runtime::is_installed(state));
    value["installedVersion"] = json!(active.as_ref().map(|(version, _)| version));
    value["executablePath"] = json!(active.as_ref().map(|(_, program)| program.to_string_lossy()));
    value["source"] = json!(active.as_ref().map(|_| "managed"));
    if value["version"].is_null() || active.is_some() {
        value["version"] = json!(active.map(|(version, _)| version).or_else(|| codex_runtime::pinned().map(|release| release.version)));
    }
}

fn route(state: &State, id: &str, operation: &str) -> Result<Route, Value> {
    let config = &agent::instance(state, id)["config"];
    match instances::driver(state, id) {
        Some(codex::INSTANCE_ID) if codex::is_managed(config) => Ok(Route::Managed),
        Some(driver @ (codex::INSTANCE_ID | claude::INSTANCE_ID | acp::ANTIGRAVITY | acp::OMP)) => Ok(Route::Script(driver)),
        _ => Err(setup_error(id, operation, "Installation is not available for this provider instance.")),
    }
}

/// `provider.install.subscribe`: the state of the instance's install, then each change.
pub async fn subscribe(state: &Arc<State>, id: &str, reply: &Reply) -> Exit {
    let route = match route(state, id, "install") {
        Ok(route) => route,
        Err(error) => return Exit::fail(error),
    };
    let slot = state.providers.installs.slot(state, route);
    if route == Route::Managed {
        let (state, slot) = (Arc::clone(state), Arc::clone(&slot));
        tokio::spawn(async move {
            let Some(release) = codex_runtime::newest(&state).await else { return };
            slot.state.send_if_modified(|value| {
                let offered = !going(value) && codex_runtime::is_newer(&state, &release) && value["version"] != release.version.as_str();
                if offered {
                    value["version"] = json!(release.version);
                }
                offered
            });
        });
    }
    let mut changes = slot.state.subscribe();
    loop {
        let value = changes.borrow_and_update().clone();
        reply.chunk(vec![value]).await;
        if changes.changed().await.is_err() {
            return std::future::pending().await;
        }
    }
}

/// `provider.install.start`: starts the install, or returns the one going.
pub async fn start(state: &Arc<State>, id: &str) -> Result<Value, Value> {
    let route = route(state, id, "install")?;
    let config = agent::instance(state, id)["config"].clone();
    if instances::text(&config, "binaryPath").is_some_and(|path| path != instances::program_name(route.driver())) {
        return Err(setup_error(id, "install", "This instance uses a custom executable. Clear its binary path to manage installation in Zerux."));
    }
    let slot = state.providers.installs.slot(state, route);
    let operation = new_id();
    let mut started = false;
    slot.state.send_if_modified(|value| {
        started = !going(value);
        if started {
            let version = value["version"].clone();
            *value = idle(route.driver());
            if route == Route::Managed {
                value["version"] = version;
                describe_managed(state, value);
            }
            value["operationId"] = json!(operation);
            value["phase"] = json!("verifying");
            value["message"] = json!(format!("Checking for {}.", name(route.driver())));
        }
        started
    });
    if started {
        slot.cancel.send_replace(false);
        let (state, slot, id) = (Arc::clone(state), Arc::clone(&slot), id.to_owned());
        tokio::spawn(async move { run(&state, route, &slot, &id).await });
    }
    let now = slot.state.borrow().clone();
    Ok(now)
}

fn name(driver: &str) -> &'static str {
    if driver == claude::INSTANCE_ID { "Claude Code" } else { instances::label(driver) }
}

async fn run(state: &Arc<State>, route: Route, slot: &Slot, id: &str) {
    let mut cancelled = slot.cancel.subscribe();
    let work = async {
        match route {
            Route::Script(driver) => script(state, driver, slot, id).await,
            Route::Managed => managed(state, slot, id).await,
        }
    };
    let result = tokio::select! {
        result = work => Some(result),
        () = crate::sign_in::until_cancelled(&mut cancelled) => None,
    };
    let ok = matches!(result, Some(Ok(())));
    slot.state.send_modify(|value| {
        let (phase, message) = match result {
            Some(Ok(())) => ("succeeded", Value::Null),
            Some(Err(message)) => ("failed", json!(message)),
            None => ("cancelled", json!("Installation cancelled.")),
        };
        value["phase"] = json!(phase);
        value["message"] = message;
    });
    if ok {
        for (id, _) in instances::all(state).into_iter().filter(|(_, driver)| *driver == route.driver()) {
            refresh(state, &id).await;
        }
    }
}

fn set(slot: &Slot, phase: &str, message: &str) {
    slot.state.send_modify(|value| {
        value["phase"] = json!(phase);
        value["message"] = json!(message);
    });
}

/// The instance's CLI, if it is there and starts.
async fn found(state: &State, id: &str) -> Option<(Program, String)> {
    let program = instances::program(state, id).await.ok()?;
    let version = agent::version(&program).await?;
    Some((program, version))
}

fn show_found(slot: &Slot, program: &Program, version: &str) {
    slot.state.send_modify(|value| {
        value["source"] = json!("local");
        value["executablePath"] = json!(program.binary.to_string_lossy());
        value["installedVersion"] = json!(version);
        value["version"] = json!(version);
    });
}

async fn script(state: &State, driver: &str, slot: &Slot, id: &str) -> Result<(), String> {
    if let Some((program, version)) = found(state, id).await {
        show_found(slot, &program, &version);
        return Ok(());
    }
    let label = name(driver);
    set(slot, "downloading", &format!("Running the {label} installer."));
    let (url, shell) = match driver {
        codex::INSTANCE_ID => ("https://chatgpt.com/codex/install", "sh"),
        acp::ANTIGRAVITY => ("https://antigravity.google/cli/install", "bash"),
        acp::OMP => ("https://omp.sh/install", "sh"),
        _ => ("https://claude.ai/install", "bash"),
    };
    let url = &format!("{url}.{}", if cfg!(windows) { "ps1" } else { "sh" });
    let text = download::text(state, url, Duration::from_secs(60)).await.ok_or_else(|| format!("Could not download the {label} installer. Check your internet connection, then try again."))?;
    let env = instances::environment(state, id).await;
    // Windows allows a command line of 32,767 characters, so the script is read from its file.
    let file = std::env::temp_dir().join(format!("zerux-install-{}.ps1", new_id()));
    let _file = Scrap(&file);
    let (shell, args) = if cfg!(windows) {
        std::fs::write(&file, format!("\u{feff}{text}")).map_err(|error| format!("Could not write the {label} installer: {error}"))?;
        ("powershell.exe", vec!["-NoLogo", "-NoProfile", "-NonInteractive", "-ExecutionPolicy", "Bypass", "-File", file.to_str().ok_or("The folder for temporary files has an unreadable name.")?])
    } else {
        (shell, vec!["-c", &text])
    };
    let mut command = crate::process::background(shell);
    // Without a terminal or input, a script that asks a question reads its end and stops.
    command.args(args).envs(env.iter().map(|(name, value)| (name, value))).env("CODEX_NON_INTERACTIVE", "1");
    command.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
    if let Some((_, home)) = env.iter().rev().find(|(name, _)| name == "HOME") {
        command.current_dir(home);
    }
    let (mut child, group) = crate::process::spawn_group(&mut command).map_err(|error| format!("Could not run the {label} installer: {error}"))?;
    let mut group = Unfinished(Some(group));
    let status = tokio::time::timeout(SCRIPT_WAIT, child.wait()).await.map_err(|_| format!("The {label} installer took too long and was stopped."))?;
    group.0 = None;
    let status = status.map_err(|error| error.to_string())?;
    if !status.success() {
        return Err(match status.code() {
            Some(code) => format!("The {label} installer failed (exit code {code})."),
            None => format!("The {label} installer was stopped."),
        });
    }
    set(slot, "verifying", &format!("Checking the new {label} CLI."));
    let (program, version) = found(state, id).await.ok_or_else(|| format!("The {label} installer finished, but Zerux cannot start the CLI."))?;
    show_found(slot, &program, &version);
    Ok(())
}

/// A file removed when the install ends, however it ends.
struct Scrap<'a>(&'a std::path::Path);

impl Drop for Scrap<'_> {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(self.0);
    }
}

/// Stops the script and all it started when the install is cancelled or takes too long.
struct Unfinished(Option<crate::process::Group>);

impl Drop for Unfinished {
    fn drop(&mut self) {
        if let Some(group) = &self.0 {
            group.signal(crate::process::Signal::Terminate);
        }
    }
}

/// A Codex of the user's own is used as it is; Zerux's copy is fetched when there is none,
/// and replaced when a newer release is out.
async fn managed(state: &State, slot: &Slot, id: &str) -> Result<(), String> {
    let own = codex_runtime::active(state);
    if own.is_none() {
        if let Some((program, version)) = found(state, id).await {
            show_found(slot, &program, &version);
            return Ok(());
        }
    }
    let release = codex_runtime::newest(state).await.or_else(|| codex_runtime::pinned().filter(|_| own.is_none()));
    let release = release.filter(|release| codex_runtime::is_newer(state, release));
    let Some(release) = release else {
        // Nothing newer: the copy is there, and must start.
        let (_, program) = own.ok_or("OpenAI does not publish Codex for this computer.")?;
        let program = Program { binary: program, env: Vec::new(), args: Vec::new() };
        agent::version(&program).await.ok_or("The installed Codex could not start. Remove it and reinstall.")?;
        slot.state.send_modify(|value| describe_managed(state, value));
        return Ok(());
    };
    slot.state.send_modify(|value| {
        value["version"] = json!(release.version);
        value["totalBytes"] = json!(release.bytes);
        value["phase"] = json!("downloading");
        value["message"] = json!("Downloading Codex.");
    });
    codex_runtime::prune(state);
    codex_runtime::install(state, &release, |phase, read| {
        slot.state.send_modify(|value| {
            value["phase"] = json!(phase);
            value["downloadedBytes"] = json!(read);
            value["message"] = json!(match phase {
                "extracting" => "Extracting Codex.",
                "verifying" => "Checking Codex.",
                _ => "Downloading Codex.",
            });
        });
    })
    .await?;
    slot.state.send_modify(|value| describe_managed(state, value));
    Ok(())
}

/// Updates Zerux's own copy, from the provider's update button.
pub async fn update_managed(state: &Arc<State>) -> Result<(), String> {
    let slot = state.providers.installs.slot(state, Route::Managed);
    if going(&slot.state.borrow()) {
        return Err("Codex is being installed already.".to_owned());
    }
    slot.cancel.send_replace(false);
    slot.state.send_modify(|value| value["operationId"] = json!(new_id()));
    run(state, Route::Managed, &slot, codex::INSTANCE_ID).await;
    let end = slot.state.borrow().clone();
    if end["phase"] == "succeeded" { Ok(()) } else { Err(end["message"].as_str().unwrap_or("The update failed.").to_owned()) }
}

/// `provider.install.cancel`: stops the install `operation`.
pub async fn cancel(state: &State, id: &str, operation: &str) -> Result<Value, Value> {
    let slot = state.providers.installs.slot(state, route(state, id, "cancel")?);
    let mut changes = slot.state.subscribe();
    let current = changes.borrow_and_update().clone();
    if current["operationId"] != operation {
        return Err(setup_error(id, "cancel", "This installation is no longer current. Refresh its status before cancelling."));
    }
    if going(&current) {
        slot.cancel.send_replace(true);
        let _ = tokio::time::timeout(Duration::from_secs(10), changes.wait_for(|value| !going(value))).await;
    }
    let now = slot.state.borrow().clone();
    Ok(now)
}

/// `provider.install.remove`: removes Zerux's own copy of Codex.
pub async fn remove(state: &Arc<State>, id: &str) -> Result<Value, Value> {
    let route = route(state, id, "remove")?;
    if route != Route::Managed {
        return Err(setup_error(id, "remove", "Zerux did not install this CLI. Remove it with the tool that installed it."));
    }
    let slot = state.providers.installs.slot(state, route);
    let folder = codex_runtime::folder(state);
    let mut using = Vec::new();
    for (id, _) in instances::all(state).into_iter().filter(|(_, driver)| *driver == codex::INSTANCE_ID) {
        let config = agent::instance(state, &id)["config"].clone();
        if instances::text(&config, "binaryPath").is_some_and(|path| agent::expand_home(path).starts_with(&folder)) {
            return Err(setup_error(&id, "remove", "A provider instance uses a custom path inside managed Codex. Clear that path before removing it."));
        }
        if codex::is_managed(&config) {
            using.push(id);
        }
    }
    if going(&slot.state.borrow()) || using.iter().any(|id| state.codex.is_busy(id)) {
        return Err(setup_error(id, "remove", "Stop Codex sessions and sign-in flows before removing its managed runtime."));
    }
    for id in &using {
        state.codex.instance(id).restart().await;
    }
    codex_runtime::remove(state).map_err(|error| setup_error(id, "remove", format!("Could not remove the managed Codex runtime: {error}")))?;
    slot.state.send_modify(|value| {
        *value = idle(route.driver());
        describe_managed(state, value);
    });
    for id in &using {
        refresh(state, id).await;
    }
    let now = slot.state.borrow().clone();
    Ok(now)
}
