//! The address of a webhook task, `/api/hooks/<task>/<token>` on the server's own loopback port.
//! Each request is checked, logged and then run: the token, a rate limit, the signature, the
//! filters, then the dedupe keys, which drop a repeated request or gather a burst of them into one
//! run.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::{Arc, Mutex};

use axum::Json;
use axum::body::{Body, to_bytes};
use axum::extract::{Path, State as Extract};
use axum::http::{Method, Request as HttpRequest, StatusCode};
use axum::response::{IntoResponse, Response};
use rusqlite::params;
use serde_json::{Value, json};

use super::request::{self, Request, redact_headers, redact_query, render};
use super::store::{self, Task};
use super::{Trigger, db, lock, now_ms, run};
use crate::State;
use crate::threads::new_id;

const MAX_BODY: usize = 1024 * 1024;
/// What the log keeps of a body, and of a filled-in prompt.
const MAX_LOGGED: usize = 64 * 1024;
const MAX_PROMPT_CHARS: usize = 120_000;
const MAX_PER_MINUTE: usize = 60;
const MAX_WAITING: usize = 20;
const MAX_LOGGED_PER_MINUTE: usize = 10;
pub const PROMPT_TOO_LONG: &str = "The filled-in prompt is too long.";
const NOT_STARTED: &str = "The run failed to start.";

/// The last minute of one task.
#[derive(Default)]
struct Recent {
    /// Requests that may start work, and those not found valid yet.
    runs: Limit,
    unchecked: Limit,
    repeats_logged: Limit,
    filtered_logged: Limit,
    /// Requests waiting for the run before them.
    waiting: usize,
}

#[derive(Default)]
struct Limit {
    at: Vec<i64>,
    /// The first refusal is logged, not each.
    told: bool,
}

impl Limit {
    fn full(&mut self, now: i64, max: usize) -> bool {
        self.at.retain(|at| now - at < 60_000);
        self.at.len() >= max
    }

    /// Takes a place; Err says whether this refusal is the first.
    fn take(&mut self, now: i64, max: usize) -> Result<(), bool> {
        if self.full(now, max) {
            return Err(!std::mem::replace(&mut self.told, true));
        }
        self.told = false;
        self.at.push(now);
        Ok(())
    }
}

#[derive(Default)]
pub struct Hooks {
    recent: Mutex<HashMap<String, Recent>>,
    /// One request of a task runs at a time.
    turns: Mutex<HashMap<String, Arc<tokio::sync::Mutex<()>>>>,
    draining: Mutex<HashSet<String>>,
}

impl Hooks {
    pub fn forget(&self, id: &str) {
        lock(&self.recent).remove(id);
        lock(&self.turns).remove(id);
    }

    pub fn draining(&self, id: &str) -> bool {
        lock(&self.draining).contains(id)
    }

    fn turn(&self, id: &str) -> Arc<tokio::sync::Mutex<()>> {
        Arc::clone(lock(&self.turns).entry(id.to_owned()).or_default())
    }
}

fn cut(text: &str, max: usize) -> &str {
    let mut end = max.min(text.len());
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    &text[..end]
}

/// What became of a request: the status and body it is answered with, and what to do next.
enum Outcome {
    Refused(StatusCode, &'static str),
    Accepted { delivery: String, run: Option<(String, String)> },
}

pub async fn receive(Extract(state): Extract<Arc<State>>, Path((id, token)): Path<(String, String)>, http: HttpRequest<Body>) -> Response {
    let refuse = |status: StatusCode, error: &str| (status, Json(json!({ "error": error }))).into_response();
    let (parts, body) = http.into_parts();
    if ![Method::GET, Method::POST, Method::PUT, Method::PATCH].contains(&parts.method) {
        return refuse(StatusCode::METHOD_NOT_ALLOWED, "method_not_allowed");
    }
    let Ok(body) = to_bytes(body, MAX_BODY).await else { return refuse(StatusCode::PAYLOAD_TOO_LARGE, "body_too_large_or_unreadable") };
    let mut headers: BTreeMap<String, String> = BTreeMap::new();
    for (name, value) in &parts.headers {
        // Senders have no use for cookies, so a task sees none.
        if name.as_str() == "cookie" {
            continue;
        }
        let value = String::from_utf8_lossy(value.as_bytes());
        headers.entry(name.as_str().to_owned()).and_modify(|all| *all = format!("{all}, {value}")).or_insert_with(|| value.into_owned());
    }
    let path = parts.uri.path();
    let request = Request {
        method: parts.method.to_string(),
        // Without the token, which is what lets a caller in.
        path: path.rsplit_once('/').map_or(path, |(path, _)| path).to_owned(),
        query: parts.uri.query().unwrap_or_default().to_owned(),
        headers,
        body: String::from_utf8_lossy(&body).into_owned(),
    };
    match admit(&state, &id, &token, &request, &body) {
        Ok(Outcome::Refused(status, error)) => refuse(status, error),
        Ok(Outcome::Accepted { delivery, run }) => {
            if let Some((prompt, created_at)) = run {
                let (state, delivery) = (Arc::clone(&state), delivery.clone());
                tokio::spawn(async move {
                    deliver(&state, &id, &delivery, prompt, created_at).await;
                    if let Some(recent) = lock(&state.scheduled.hooks.recent).get_mut(&id) {
                        recent.waiting = recent.waiting.saturating_sub(1);
                    }
                });
            }
            (StatusCode::ACCEPTED, Json(json!({ "deliveryId": delivery }))).into_response()
        }
        Err(error) => {
            eprintln!("[scheduled] webhook: {error}");
            refuse(StatusCode::INTERNAL_SERVER_ERROR, "internal_error")
        }
    }
}

/// The log's record of a request, without its credentials.
fn log(task: &Task, id: &str, now: i64, request: &Request, bytes: usize, outcome: &str) -> Value {
    json!({
        "id": id, "taskId": task.id, "receivedAt": super::iso_ms(now), "method": request.method, "contentType": request.headers.get("content-type"),
        "bodyBytes": bytes, "outcome": outcome, "signatureVerified": false, "missingFields": [], "error": null, "query": redact_query(&request.query),
        "headers": redact_headers(&request.headers), "body": cut(&request.body, MAX_LOGGED), "bodyTruncated": bytes > MAX_LOGGED, "renderedPrompt": null,
    })
}

/// Decides about a request and records the decision.
fn admit(state: &State, id: &str, token: &str, request: &Request, body: &[u8]) -> Result<Outcome, String> {
    const UNKNOWN: Outcome = Outcome::Refused(StatusCode::NOT_FOUND, "hook_not_found");
    const TOO_MANY: Outcome = Outcome::Refused(StatusCode::TOO_MANY_REQUESTS, "rate_limited");
    const FULL: Outcome = Outcome::Refused(StatusCode::TOO_MANY_REQUESTS, "queue_full");
    let Some(task) = db(state, |conn| store::find(conn, id))?.filter(Task::is_webhook) else { return Ok(UNKNOWN) };
    // A wrong token gets the answer of an unknown address.
    if !task.token.as_ref().is_some_and(|known| request::same_secret(known.as_bytes(), token.as_bytes())) {
        return Ok(UNKNOWN);
    }
    let now = now_ms();
    let delivery = format!("delivery:{}", new_id());
    let mut record = log(&task, &delivery, now, request, body.len(), "accepted");
    let mut all = lock(&state.scheduled.hooks.recent);
    let recent = all.entry(id.to_owned()).or_default();
    let write = |record: &Value| db(state, |conn| store::record_delivery(conn, record));
    let refuse = |record: &mut Value, outcome: &str, answer: Outcome| {
        record["outcome"] = json!(outcome);
        write(record).map(|()| answer)
    };
    let accepted = |run| Outcome::Accepted { delivery: delivery.clone(), run };

    if let Err(first) = recent.unchecked.take(now, MAX_PER_MINUTE) {
        return if first { refuse(&mut record, "rate_limited", TOO_MANY) } else { Ok(TOO_MANY) };
    }
    if !task.enabled {
        return refuse(&mut record, "disabled", Outcome::Refused(StatusCode::CONFLICT, "hook_disabled"));
    }
    let signature = &task.schedule["signature"];
    if !signature.is_null() {
        if !task.secret.as_ref().is_some_and(|secret| request::verified(signature, secret, &request.headers, body)) {
            return refuse(&mut record, "rejected_signature", Outcome::Refused(StatusCode::UNAUTHORIZED, "invalid_signature"));
        }
        record["signatureVerified"] = json!(true);
    }
    // Valid, so it does not count towards the limit on those that are not.
    recent.unchecked.at.pop();
    if let Some(why) = request::failed_filter(&task.schedule["filters"], request) {
        record["error"] = json!(why);
        return if recent.filtered_logged.take(now, MAX_LOGGED_PER_MINUTE).is_ok() { refuse(&mut record, "filtered", accepted(None)) } else { Ok(accepted(None)) };
    }
    let dedupe = &task.schedule["dedupe"];
    let replay = request::dedupe_key(&dedupe["replayKey"], request);
    if let Some(key) = &replay {
        if db(state, |conn| store::replayed(conn, id, key, now))? {
            return if recent.repeats_logged.take(now, MAX_LOGGED_PER_MINUTE).is_ok() { refuse(&mut record, "duplicate", accepted(None)) } else { Ok(accepted(None)) };
        }
    }
    let gather = request::dedupe_key(&dedupe["coalesceKey"], request);
    if let Some(key) = &gather {
        if let Some(owner) = db(state, |conn| store::open_window(conn, id, key, now))? {
            // The window runs once, with its newest request.
            record["outcome"] = json!("coalesced");
            let logged = recent.repeats_logged.take(now, MAX_LOGGED_PER_MINUTE).is_ok();
            db(state, |conn| {
                let tx = conn.transaction()?;
                tx.execute("UPDATE scheduled_webhook_pending SET request_json = ?2 WHERE delivery_id = ?1", params![owner, json!(request).to_string()])?;
                store::change_delivery(&tx, &owner, |owned| {
                    for field in ["method", "contentType", "bodyBytes", "query", "headers", "body", "bodyTruncated"] {
                        owned[field] = record[field].clone();
                    }
                })?;
                if let Some(replay) = &replay {
                    store::claim_replay(&tx, id, replay, &owner, now)?;
                }
                if logged {
                    store::record_delivery(&tx, &record)?;
                }
                tx.commit()
            })?;
            return Ok(accepted(None));
        }
    }
    let rendered = render(&task.prompt, request, Some(&new_id()[..12].replace('-', "")));
    if gather.is_none() && rendered.prompt.trim().chars().count() > MAX_PROMPT_CHARS {
        record["missingFields"] = json!(rendered.missing);
        record["renderedPrompt"] = json!(cut(&rendered.prompt, MAX_LOGGED));
        record["error"] = json!(PROMPT_TOO_LONG);
        return refuse(&mut record, "dispatch_failed", accepted(None));
    }
    let windows: usize = db(state, |conn| conn.query_row("SELECT COUNT(*) FROM scheduled_webhook_pending WHERE task_id = ?1", [id], |row| row.get(0)))?;
    if windows + recent.waiting >= MAX_WAITING {
        return Ok(FULL);
    }
    if let Err(first) = recent.runs.take(now, MAX_PER_MINUTE) {
        return if first { refuse(&mut record, "rate_limited", TOO_MANY) } else { Ok(TOO_MANY) };
    }
    if gather.is_none() {
        record["missingFields"] = json!(rendered.missing);
        record["renderedPrompt"] = json!(cut(&rendered.prompt, MAX_LOGGED));
    }
    db(state, |conn| {
        let tx = conn.transaction()?;
        if let Some(replay) = &replay {
            store::claim_replay(&tx, id, replay, &delivery, now)?;
        }
        if let Some(key) = &gather {
            let window = dedupe["coalesceWindowSeconds"].as_i64().unwrap_or(120) * 1000;
            tx.execute(
                "INSERT INTO scheduled_webhook_pending (delivery_id, task_id, task_created_at, coalesce_key, due_ms, request_json) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                params![delivery, id, task.created_at, key, now + window, json!(request).to_string()],
            )?;
        }
        store::record_delivery(&tx, &record)?;
        tx.commit()
    })?;
    if gather.is_some() {
        state.scheduled.wake.notify_one();
        return Ok(accepted(None));
    }
    recent.waiting += 1;
    Ok(accepted(Some((rendered.prompt, task.created_at))))
}

/// Runs the task on one request, after those before it.
async fn deliver(state: &Arc<State>, id: &str, delivery: &str, prompt: String, task_created_at: String) {
    let turn = state.scheduled.hooks.turn(id);
    let _turn = turn.lock().await;
    let failed = match run(state, id, Trigger::Webhook { delivery: delivery.to_owned(), prompt, task_created_at }).await {
        Ok(ran) if ran.sent == Some(true) => None,
        Ok(_) => Some(NOT_STARTED.to_owned()),
        Err(reason) => Some(reason),
    };
    if let Some(reason) = failed {
        if let Err(error) = db(state, |conn| store::fail_delivery(conn, delivery, &reason)) {
            eprintln!("[scheduled] {id}: {error}");
        }
    }
}

/// Runs the task's windows that have ended, oldest first. A server stop in between leaves the
/// window, and running it again finds what was sent already.
pub fn drain(state: &Arc<State>, id: String) {
    if !lock(&state.scheduled.hooks.draining).insert(id.clone()) {
        return;
    }
    let state = Arc::clone(state);
    tokio::spawn(async move {
        if let Err(error) = drain_windows(&state, &id).await {
            eprintln!("[scheduled] {id}: {error}");
        }
        lock(&state.scheduled.hooks.draining).remove(&id);
        state.scheduled.wake.notify_one();
    });
}

async fn drain_windows(state: &Arc<State>, id: &str) -> Result<(), String> {
    while let Some(window) = db(state, |conn| store::ended_window(conn, id, now_ms()))? {
        let task = db(state, |conn| store::find(conn, id))?;
        let request = serde_json::from_str::<Request>(&window.request).ok();
        if let (Some(task), Some(request)) = (task, request) {
            // With the prompt as it is now.
            let rendered = render(&task.prompt, &request, Some(&new_id()[..12].replace('-', "")));
            if rendered.prompt.trim().chars().count() > MAX_PROMPT_CHARS {
                db(state, |conn| store::fail_delivery(conn, &window.delivery_id, PROMPT_TOO_LONG))?;
            } else {
                db(state, |conn| {
                    store::change_delivery(conn, &window.delivery_id, |delivery| {
                        delivery["renderedPrompt"] = json!(cut(&rendered.prompt, MAX_LOGGED));
                        delivery["missingFields"] = json!(rendered.missing);
                    })
                })?;
                deliver(state, id, &window.delivery_id, rendered.prompt, window.task_created_at).await;
            }
        } else {
            db(state, |conn| store::fail_delivery(conn, &window.delivery_id, "The pending webhook payload could not be prepared."))?;
        }
        db(state, |conn| conn.execute("DELETE FROM scheduled_webhook_pending WHERE delivery_id = ?1", [&window.delivery_id]))?;
    }
    Ok(())
}
