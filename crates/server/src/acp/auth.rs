//! Signing an ACP agent in and out. The agent keeps its own
//! credentials; it signs in by itself, through a page it asks the user to open, or by a command
//! of its own in a terminal.

use std::io::{Read, Write};
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use portable_pty::{PtySize, native_pty_system};
use serde_json::{Value, json};
use tokio::sync::{mpsc, watch};

use super::rpc::{Failure, Incoming, Launch, NO_METHOD};
use super::session::{Agent, CALL_WAIT};
use super::{Instance, accounts, cloudgo, config, is_antigravity, is_omp, launch, message_of, omp, scratch};
use crate::{State, process};
use crate::sign_in::{Answer, until_cancelled};
use crate::terminal::script::plain;

/// What of a sign-in terminal the UI is given, in characters.
const MAX_SHOWN: usize = 16_000;

pub fn start(state: &Arc<State>, instance: &str, method: Option<&str>) -> Value {
    let acp = state.acp.instance(instance);
    let (flow_id, mut cancelled, wire) = acp.auth.begin();
    let chosen = method.map(str::to_owned).or_else(|| crate::instances::text(&crate::agent::instance(state, instance)["config"], "authMethodId").map(str::to_owned));
    let state = Arc::clone(state);
    tokio::spawn(async move {
        let mut stop = cancelled.clone();
        let outcome = tokio::select! {
            outcome = login(&state, &acp, &flow_id, chosen.as_deref(), &mut stop) => outcome,
            () = until_cancelled(&mut cancelled) => return,
        };
        if let Err(message) = outcome {
            return acp.auth.end(&flow_id, Err(message));
        }
        refresh(&state, &acp.id).await;
        acp.auth.end(&flow_id, Ok("Signed in.".to_owned()));
    });
    wire
}

/// Checks the agent again, and those that share its sign-in.
async fn refresh(state: &Arc<State>, instance: &str) {
    if is_antigravity(state, instance) {
        accounts::refresh(state).await;
    } else {
        state.acp.refresh(state, instance).await;
    }
}

async fn login(state: &State, acp: &Instance, flow_id: &str, chosen: Option<&str>, cancelled: &mut watch::Receiver<bool>) -> Result<(), String> {
    let said = |failure: Failure| failure.message;
    let mut launch = launch(state, &acp.id, true).await.map_err(|error| message_of(&error))?;
    let folder = scratch(state).map_err(|error| error.to_string())?;
    let is_antigravity = is_antigravity(state, &acp.id);
    let apart = if is_antigravity { accounts::Apart::prepare(state, &acp.id, &mut launch, chosen).await? } else { None };
    let is_omp = is_omp(state, &acp.id);
    let command = Launch { args: if is_omp { Vec::new() } else { launch.args.clone() }, ..launch.clone() };
    let _aside = is_omp.then(|| omp::Sessions::aside(&mut launch, &folder));
    let mut agent = Agent::start(&launch, &folder).await.map_err(said)?;
    let methods = if is_omp { omp::auth_methods() } else { agent.init["authMethods"].clone() };
    let methods = methods.as_array().cloned().unwrap_or_default();
    let is_own = |method: &&Value| !matches!(method["type"].as_str(), Some("terminal" | "env_var"));
    let method = match chosen.or(apart.as_ref().map(|_| accounts::GOOGLE)) {
        Some(id) => methods.iter().find(|method| method["id"] == id),
        None => methods.iter().find(is_own).or(methods.first()),
    };
    let method = method.ok_or("The agent no longer offers this way to sign in.")?;
    let gateway = is_omp && method["id"] == cloudgo::METHOD;
    match method["type"].as_str() {
        _ if gateway => {
            drop(agent);
            cloudgo::login(state, acp, flow_id, &command, async |run: Launch| terminal(acp, flow_id, &run, &Value::Null, &folder, cancelled).await).await?;
            agent = Agent::start(&launch, &folder).await.map_err(said)?;
        }
        Some("terminal") => {
            drop(agent);
            terminal(acp, flow_id, &command, method, &folder, cancelled).await?;
            // Its sign-in was another process; this one reads what that left.
            agent = Agent::start(&launch, &folder).await.map_err(said)?;
        }
        // The key is a variable of the settings; there is nothing to do but try it.
        Some("env_var") => {}
        _ => authenticate(acp, flow_id, &mut agent, &method["id"]).await?,
    }
    acp.auth.verifying(flow_id);
    let opened = agent.open(&folder.to_string_lossy(), json!([]), None).await.map_err(|failure| format!("The agent could not open a session after signing in: {}", failure.message))?;
    if gateway && !opened.setup.shown_models().iter().any(|model| cloudgo::serves(&model["slug"])) {
        return Err("OMP saved the key but lists no model of the gateway. Update OMP, then sign in again.".to_owned());
    }
    match &apart {
        Some(apart) => apart.adopt(state, &acp.id).await?,
        None if is_antigravity => accounts::signed_in(state, &acp.id).await,
        None => {}
    }
    Ok(())
}

/// `authenticate`, with the pages the agent asks to open meanwhile.
async fn authenticate(acp: &Instance, flow_id: &str, agent: &mut Agent, method: &Value) -> Result<(), String> {
    let connection = Arc::clone(&agent.connection);
    let mut done = connection.request("authenticate", json!({ "methodId": method })).await.map_err(|failure| failure.message)?;
    loop {
        tokio::select! {
            result = &mut done => return result.unwrap_or_else(|_| Err(connection.stopped())).map(drop).map_err(|failure| failure.message),
            message = agent.incoming.recv() => match message {
                Some(Incoming::Request { id, method, params }) if method == "elicitation/create" => {
                    let page = config::web_url(&params["url"]).filter(|_| params["mode"] == "url");
                    let Some(page) = page else {
                        connection.respond(&id, Ok(json!({ "action": "decline" }))).await;
                        continue;
                    };
                    let shown = json!({ "type": "browser", "id": "page", "url": page, "requiresConsent": true });
                    let answer = acp.auth.wait(flow_id, Some(page.to_owned()), shown);
                    let connection = Arc::clone(&connection);
                    tokio::spawn(async move {
                        let accepted = matches!(answer.await, Ok(Answer::Response(response)) if response["action"] == "accept");
                        connection.respond(&id, Ok(json!({ "action": if accepted { "accept" } else { "decline" } }))).await;
                    });
                }
                Some(Incoming::Request { id, method, .. }) => connection.respond(&id, Err(Failure { code: NO_METHOD, message: format!("{method} is not available while signing in.") })).await,
                Some(Incoming::Notification { .. }) => {}
                Some(Incoming::Closed) | None => return Err(connection.stopped().message),
            },
        }
    }
}

/// Stops the sign-in command when the flow ends first.
struct Stop(Box<dyn portable_pty::ChildKiller + Send + Sync>);

impl Drop for Stop {
    fn drop(&mut self) {
        let _ = self.0.kill();
    }
}

fn cannot_open(error: &dyn std::fmt::Display) -> String {
    format!("Could not open the sign-in terminal: {error}")
}

/// Runs the agent's own sign-in command, with the user at its terminal.
async fn terminal(acp: &Instance, flow_id: &str, launch: &Launch, method: &Value, cwd: &Path, cancelled: &mut watch::Receiver<bool>) -> Result<(), String> {
    let pair = native_pty_system().openpty(PtySize { rows: 24, cols: 80, pixel_width: 0, pixel_height: 0 }).map_err(|error| cannot_open(&error))?;
    let mut command = process::pty_command(&launch.binary);
    command.args(&launch.args);
    command.args(method["args"].as_array().into_iter().flatten().filter_map(Value::as_str));
    command.cwd(cwd);
    command.env("TERM", "xterm-256color");
    launch.env.iter().for_each(|(name, value)| command.env(name, value));
    for (name, value) in method["env"].as_object().into_iter().flatten() {
        if let Some(value) = value.as_str() {
            command.env(name, value);
        }
    }
    let mut child = pair.slave.spawn_command(command).map_err(|error| cannot_open(&error))?;
    drop(pair.slave);
    let mut reader = pair.master.try_clone_reader().map_err(|error| cannot_open(&error))?;
    let writer = Arc::new(Mutex::new(pair.master.take_writer().map_err(|error| error.to_string())?));
    let _stop = Stop(child.clone_killer());
    let (printed, mut output) = mpsc::unbounded_channel::<Vec<u8>>();
    let answers = Arc::clone(&writer);
    std::thread::spawn(move || {
        let mut buffer = [0; 8 * 1024];
        let mut asked = false;
        while let Ok(read @ 1..) = reader.read(&mut buffer) {
            let mut read = &buffer[..read];
            if !std::mem::replace(&mut asked, true) {
                read = process::after_first_question(read, &answers);
            }
            if printed.send(read.to_vec()).is_err() {
                break;
            }
        }
    });
    let ended = tokio::task::spawn_blocking(move || child.wait());
    tokio::pin!(ended);
    let mut typed = acp.auth.open_terminal();
    let (mut shown, mut offset, mut partial) = (String::new(), 0, Vec::new());
    acp.auth.show_terminal(flow_id, "", 0);
    let mut show = |bytes: Vec<u8>| {
        partial.extend(bytes);
        // A character may be cut between two reads.
        let whole = match std::str::from_utf8(&partial) {
            Err(error) if error.error_len().is_none() => error.valid_up_to(),
            _ => partial.len(),
        };
        let text = String::from_utf8_lossy(&partial[..whole]).into_owned();
        partial.drain(..whole);
        shown.push_str(&text);
        offset += text.encode_utf16().count();
        let over = shown.encode_utf16().count().saturating_sub(MAX_SHOWN);
        if over > 0 {
            let (mut units, mut cut) = (0, 0);
            for (at, c) in shown.char_indices() {
                if units >= over {
                    break;
                }
                units += c.len_utf16();
                cut = at + c.len_utf8();
            }
            shown.drain(..cut);
        }
        acp.auth.show_terminal(flow_id, &shown, offset);
    };
    loop {
        tokio::select! {
            Some(bytes) = output.recv() => show(bytes),
            Some(answer) = typed.recv() => {
                if let (Some(cols), Some(rows)) = (answer["size"]["cols"].as_u64(), answer["size"]["rows"].as_u64()) {
                    let _ = pair.master.resize(PtySize { rows: rows as u16, cols: cols as u16, pixel_width: 0, pixel_height: 0 });
                }
                let data = answer["data"].as_str().unwrap_or_default();
                let bytes: Vec<u8> = if answer["binary"] == true { data.chars().map(|c| c as u8).collect() } else { data.as_bytes().to_vec() };
                let mut writer = writer.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
                let _ = writer.write_all(&bytes).and_then(|()| writer.flush());
            }
            status = &mut ended => {
                // The last words may still be on their way.
                while let Ok(Some(bytes)) = tokio::time::timeout(Duration::from_millis(200), output.recv()).await {
                    show(bytes);
                }
                let ok = status.ok().and_then(Result::ok).is_some_and(|status| status.success());
                if ok {
                    return Ok(());
                }
                // The terminal closes with the flow, and with it what the command said was wrong.
                let last = shown.lines().rev().map(plain).find(|line| !line.trim().is_empty());
                return Err(last.map_or_else(|| "The agent's sign-in command did not finish. Start again.".to_owned(), |line| format!("The agent's sign-in command did not finish: {}", line.trim())));
            }
            () = until_cancelled(cancelled) => return Err("Cancelled.".to_owned()),
        }
    }
}

/// Signs out. Err with why it could not.
pub async fn sign_out(state: &Arc<State>, instance: &str) -> Result<(), (&'static str, String)> {
    let failed = |message: String| ("logout_failed", message);
    if is_antigravity(state, instance) && accounts::sign_out(state, instance).await.map_err(failed)? {
        refresh(state, instance).await;
        return Ok(());
    }
    let launch = launch(state, instance, false).await.map_err(|error| failed(message_of(&error)))?;
    let folder = scratch(state).map_err(|error| failed(error.to_string()))?;
    let mut agent = Agent::start(&launch, &folder).await.map_err(|failure| failed(failure.message))?;
    if !agent.can_log_out() {
        return Err(("logout_unsupported", "This agent has no way to sign out from here. Use its own command.".to_owned()));
    }
    agent.call("logout", json!({}), CALL_WAIT).await.map_err(|failure| failed(failure.message))?;
    drop(agent);
    refresh(state, instance).await;
    Ok(())
}

pub async fn logout(state: &Arc<State>, instance: &str) -> Result<Value, Value> {
    let flows = Arc::clone(&state.acp.instance(instance).auth);
    sign_out(state, instance).await.map_err(|(_, message)| flows.error("logout", &message))?;
    Ok(flows.signed_out("Signed out."))
}
