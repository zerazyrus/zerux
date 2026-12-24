//! `request_secret`: a card the user types a password or key into. The agent only learns the
//! file that holds it, or a one-use reference for `schedule_task`.

use std::sync::Arc;
use std::time::Duration;

use serde_json::{Value, json};
use tokio::sync::broadcast::error::RecvError;
use tokio::time::Instant;

use super::{Caller, id_for, required, text};
use crate::State;
use crate::threads::{array, event, is_active_run, next_ordinal, now};

const DEFAULT_WAIT_MS: u64 = 10 * 60 * 1000;
const MAX_WAIT_MS: u64 = 60 * 60 * 1000;
const MAX_FIELDS: usize = 8;

fn check_fields(input: &Value) -> Result<Option<&Vec<Value>>, String> {
    let Some(fields) = input["fields"].as_array() else { return Ok(None) };
    if input["delivery"] != "file" {
        return Err("`fields` needs `delivery: \"file\"`.".to_owned());
    }
    if fields.is_empty() || fields.len() > MAX_FIELDS {
        return Err(format!("`fields` takes 1 to {MAX_FIELDS} fields."));
    }
    let mut names = std::collections::HashSet::new();
    for field in fields {
        let name = required(field, "name")?;
        required(field, "label")?;
        if !names.insert(name) {
            return Err("Field names must be unique.".to_owned());
        }
    }
    Ok(Some(fields))
}

pub async fn request(state: &Arc<State>, caller: &Caller, input: &Value) -> Result<Value, String> {
    let (label, reason) = (required(input, "label")?, required(input, "reason")?);
    let fields = check_fields(input)?;
    let url = text(input, "url");
    if url.is_some_and(|url| !url.starts_with("https://") && !url.starts_with("http://")) {
        return Err("`url` must be an http(s) address.".to_owned());
    }
    let file = input["delivery"] == "file";
    let secrets = &state.secret_requests;
    let item_id = id_for(caller, "secret", input);
    if let Some(value) = text(input, "value") {
        return secrets.keep_for_agent(&caller.id, &json!({ "id": item_id }), &caller.thread()["projectId"], value, file);
    }
    if !array(&caller.projection, "turnItems").iter().any(|item| item["id"] == item_id) {
        let run_id = caller.active_run()?;
        let at = now();
        let mut item = json!({
            "id": item_id, "threadId": caller.id, "runId": run_id, "nodeId": null, "providerThreadId": null, "providerTurnId": null, "nativeItemRef": null,
            "parentItemId": null, "status": "waiting", "title": null, "startedAt": at, "completedAt": null, "updatedAt": at,
            "type": "secret_request", "label": label, "reason": reason, "secretStatus": "pending",
        });
        for (key, value) in [("url", url.map(|url| json!(url))), ("placeholder", text(input, "placeholder").map(|text| json!(text))), ("delivery", file.then(|| json!("file"))), ("fields", fields.map(|fields| json!(fields)))] {
            if let Some(value) = value {
                item[key] = value;
            }
        }
        let plan = |projection: Option<&Value>| {
            let projection = projection.filter(|p| array(p, "runs").iter().any(|run| run["id"] == run_id && is_active_run(run))).ok_or("The turn was stopped.")?;
            item["ordinal"] = json!(next_ordinal(projection));
            Ok(vec![event("turn-item.updated", &caller.id, Some(run_id), item, &at)])
        };
        state.threads.write(state, &caller.id, None, plan).await?;
    }
    let wait = input["timeoutMs"].as_u64().unwrap_or(DEFAULT_WAIT_MS).clamp(1000, MAX_WAIT_MS);
    // An agent that hangs up leaves the card behind; the end of its run closes it.
    let item = answered(state, &caller.id, &item_id, Instant::now() + Duration::from_millis(wait)).await?;
    match item["secretStatus"].as_str() {
        Some("saved") => secrets.hand_out(&caller.id, &item, &caller.thread()["projectId"], file),
        Some("declined") => Ok(json!({ "status": "declined", "note": "The user chose not to. Do not ask again; go on without it or say what is missing." })),
        Some("timed_out") => Ok(json!({ "status": "timed_out", "note": "No answer in time. Ask again only if it is still needed." })),
        _ => Ok(json!({ "status": "cancelled" })),
    }
}

/// The card once it is not pending any more; one nobody answers in time is closed.
async fn answered(state: &State, thread_id: &str, item_id: &str, deadline: Instant) -> Result<Value, String> {
    let mut changes = state.threads.changes.subscribe();
    loop {
        let (projection, _) = state.projects.store.thread(thread_id).map_err(|e| format!("Thread store failed: {e}"))?.ok_or("This thread was deleted.")?;
        let item = array(&projection, "turnItems").iter().find(|item| item["id"] == item_id).ok_or("The request was taken back.")?;
        if item["secretStatus"] != "pending" {
            return Ok(item.clone());
        }
        loop {
            match tokio::time::timeout_at(deadline, changes.recv()).await {
                Err(_) => {
                    let card = json!({ "threadId": thread_id, "turnItemId": item_id });
                    // False when the answer came at the last moment.
                    if crate::secret_requests::record(state, &card, "secretStatus", "cancelled").await? {
                        return Ok(json!({ "secretStatus": "timed_out" }));
                    }
                    break;
                }
                Ok(Ok(change)) if change.thread_id != thread_id || (change.event["payload"]["id"] != item_id && change.event["type"] != "thread.deleted") => {}
                Ok(Err(RecvError::Closed)) => return Err("Zerux is closing.".to_owned()),
                Ok(_) => break,
            }
        }
    }
}
