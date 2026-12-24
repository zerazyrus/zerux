//! Signing Codex in and out: Codex itself runs the sign-in (`account/login/*`) and keeps owning its
//! `auth.json`. [`Flows`] shows the flow to the UI.

use std::sync::Arc;

use serde_json::{Value, json};
use tokio::sync::{broadcast, watch};

use super::Instance;
use crate::State;
use crate::sign_in::{Answer, Flows, until_cancelled};

const SIGN_IN_URL_PREFIXES: [&str; 2] = ["https://", "http://"];

pub fn flows(instance: &str) -> Flows {
    Flows::new(
        instance,
        json!([
            { "id": "chatgpt", "name": "ChatGPT account", "description": null, "type": "agent" },
            { "id": "apiKey", "name": "API key", "description": null, "type": "credentials" },
        ]),
    )
}

/// Starts a sign-in with `method_id`, ending any flow still going.
pub fn start(state: &Arc<State>, instance: &str, method_id: &str, callback_mode: &str) -> Value {
    let codex = state.codex.instance(instance);
    let (flow_id, cancelled, wire) = codex.auth.begin();
    let state = Arc::clone(state);
    let api_key = method_id == "apiKey";
    let device_code = callback_mode == "client";
    tokio::spawn(async move {
        let flows = &codex.auth;
        let outcome = if api_key { with_api_key(&state, &codex, &flow_id, cancelled).await } else { chatgpt(&state, &codex, &flow_id, device_code, cancelled).await };
        match outcome {
            Ok(true) => {
                flows.verifying(&flow_id);
                let entry = state.codex.refresh(&state, &codex.id).await;
                flows.end(
                    &flow_id,
                    if entry["auth"]["status"] == "authenticated" { Ok("Signed in to Codex.".to_owned()) } else { Err("Codex did not report a signed-in account. Start again.".to_owned()) },
                );
            }
            Ok(false) => {}
            Err(message) => flows.end(&flow_id, Err(message)),
        }
    });
    wire
}

pub async fn logout(state: &Arc<State>, instance: &str) -> Result<Value, Value> {
    let codex = state.codex.instance(instance);
    let flows = &codex.auth;
    let server = codex.server(state).await.map_err(|detail| flows.error("logout", &detail))?;
    server.request("account/logout", Value::Null).await.map_err(|_| flows.error("logout", "Codex could not sign out. Try again."))?;
    state.codex.refresh(state, instance).await;
    Ok(flows.signed_out("Signed out of Codex."))
}

/// ChatGPT sign-in: the browser link (or a device code when the UI is on another machine),
/// then Codex's `account/login/completed`. True once Codex says it worked.
async fn chatgpt(state: &Arc<State>, codex: &Instance, flow_id: &str, device_code: bool, mut cancelled: watch::Receiver<bool>) -> Result<bool, String> {
    let server = codex.server(state).await?;
    // Subscribed before starting: Codex may finish before the start answer is read.
    let mut completions = server.global.subscribe();
    let kind = if device_code { "chatgptDeviceCode" } else { "chatgpt" };
    let started = server.request("account/login/start", json!({ "type": kind })).await.map_err(|error| {
        if error.to_lowercase().contains("device code") {
            "ChatGPT refused device code sign-in. Turn on device code sign-in for Codex in ChatGPT security settings, or use an API key.".to_owned()
        } else {
            "Codex could not start ChatGPT sign-in. Start again.".to_owned()
        }
    })?;
    let login_id = started["loginId"].as_str().ok_or("Codex returned an unexpected sign-in response.")?.to_owned();
    let url = started["authUrl"].as_str().or(started["verificationUrl"].as_str()).unwrap_or_default().to_owned();
    if !SIGN_IN_URL_PREFIXES.iter().any(|prefix| url.to_lowercase().starts_with(prefix)) {
        return Err("Codex returned an invalid sign-in link.".to_owned());
    }
    let interaction = match started["userCode"].as_str() {
        Some(code) => json!({ "type": "deviceCode", "id": "deviceCode", "url": url, "userCode": code.trim() }),
        None => json!({ "type": "browser", "id": "browser", "url": url, "requiresConsent": false, "acceptsCallback": false }),
    };
    // Codex ends the sign-in by itself; nothing waits on the user's answer.
    drop(codex.auth.wait(flow_id, Some(url), interaction));
    loop {
        tokio::select! {
            notification = completions.recv() => match notification {
                Ok((method, params)) if method == "account/login/completed" && params["loginId"].as_str().is_none_or(|id| id == login_id) => {
                    return if params["success"] == true {
                        Ok(true)
                    } else {
                        Err(params["error"].as_str().map_or("Codex could not finish ChatGPT sign-in. Start again.".to_owned(), str::to_owned))
                    };
                }
                Ok(_) | Err(broadcast::error::RecvError::Lagged(_)) => {}
                Err(broadcast::error::RecvError::Closed) => return Err("Codex stopped before sign-in finished. Start again.".to_owned()),
            },
            () = until_cancelled(&mut cancelled) => {
                let _ = server.request("account/login/cancel", json!({ "loginId": login_id })).await;
                return Ok(false);
            }
        }
    }
}

/// API key sign-in: the UI asks for the key, Codex checks it.
async fn with_api_key(state: &Arc<State>, codex: &Instance, flow_id: &str, mut cancelled: watch::Receiver<bool>) -> Result<bool, String> {
    let interaction = json!({ "type": "credentials", "id": "apiKey", "fields": [{ "name": "apiKey", "label": "OpenAI API key", "secret": true }] });
    let answer = codex.auth.wait(flow_id, None, interaction);
    let answer = tokio::select! {
        answer = answer => answer.map_err(|_| "This sign-in has ended. Start again.".to_owned())?,
        () = until_cancelled(&mut cancelled) => return Ok(false),
    };
    let key = match &answer {
        Answer::Response(response) => response["values"]["apiKey"].as_str().map(str::trim).unwrap_or_default().to_owned(),
        Answer::Callback(_) => String::new(),
    };
    if key.is_empty() {
        return Err("Enter an OpenAI API key.".to_owned());
    }
    let server = codex.server(state).await?;
    // The key is in the request, so Codex's error text is not passed on.
    server.request("account/login/start", json!({ "type": "apiKey", "apiKey": key })).await.map_err(|_| "Codex did not accept the API key.".to_owned())?;
    Ok(true)
}
