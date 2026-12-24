//! Scheduled tasks as an agent handles them: those of its own project, through the same calls
//! the UI makes.

use std::sync::Arc;

use serde_json::{Value, json};

use super::{Caller, id_for, required, text};
use crate::{State, scheduled};

/// The caller's task `id`; one of another project is not its business.
fn own_task(state: &State, caller: &Caller, id: &str) -> Result<Value, String> {
    let task = scheduled::tasks(state)?.into_iter().find(|task| task["id"] == id && task["projectId"] == caller.project_id());
    task.ok_or_else(|| "This project has no scheduled task with this id. See `list_scheduled_tasks`.".to_owned())
}

/// What the agent reads: a webhook's address holds its key, which belongs in the settings only.
fn shown(mut task: Value) -> Value {
    if let Some(fields) = task.as_object_mut() {
        fields.remove("webhook");
        fields.remove("modelSelection");
    }
    task
}

/// `schedule_task`: a new task, or changes to one.
pub async fn save(state: &Arc<State>, caller: &Caller, input: &Value) -> Result<Value, String> {
    let known = match text(input, "scheduledTaskId") {
        Some(id) => Some(own_task(state, caller, id)?),
        None => None,
    };
    let kept = |key: &str| known.as_ref().map(|task| task[key].clone()).filter(|value| !value.is_null());
    // Some agents send the object as JSON text.
    let parsed = input["schedule"].as_str().and_then(|text| serde_json::from_str::<Value>(text).ok());
    let schedule = parsed.or_else(|| input["schedule"].is_object().then(|| input["schedule"].clone())).or_else(|| kept("schedule")).ok_or("`schedule` is missing.")?;
    let prompt = match text(input, "prompt") {
        Some(prompt) => json!(prompt),
        None => kept("prompt").ok_or("`prompt` is missing.")?,
    };
    let title = text(input, "title").map(|title| json!(title)).or_else(|| kept("title")).unwrap_or_else(|| json!(super::delegate::title_of(input, prompt.as_str().unwrap_or_default())));
    // Its access is never more than the thread's that asks: a task runs with nobody watching.
    let mode = caller.runtime_mode(&kept("runtimeMode").unwrap_or_default())?;
    let id = match &known {
        Some(task) => task["id"].clone(),
        None => json!(format!("scheduled-task:{}", id_for(caller, "schedule", input))),
    };
    let fresh = input["freshSession"] == true;
    let mut task = json!({
        "id": id, "projectId": caller.project_id(), "title": title, "prompt": prompt, "schedule": schedule,
        "enabled": input["enabled"].as_bool().or_else(|| kept("enabled")?.as_bool()).unwrap_or(true),
        "modelSelection": kept("modelSelection").unwrap_or_else(|| caller.thread()["modelSelection"].clone()),
        "runtimeMode": mode, "interactionMode": kept("interactionMode").unwrap_or_else(|| caller.thread()["interactionMode"].clone()),
        "workspaceStrategy": kept("workspaceStrategy").unwrap_or_else(|| super::delegate::same_checkout(caller)),
        "createdBy": "agent", "creationSource": "mcp", "requireExisting": known.is_some(),
    });
    // A new task posts into the caller's thread unless told not to; a known one stays put.
    match (input["bindToCurrentThread"].as_bool(), &known) {
        (Some(true), _) | (None, None) => {
            task["threadId"] = json!(caller.id);
            task["threadMode"] = json!(if fresh { "fresh_session" } else { "continue" });
        }
        (Some(false), _) => {
            task["unbindThread"] = json!(true);
            task["threadMode"] = json!(if fresh { "fresh_session" } else { "new_thread" });
        }
        (None, Some(_)) if fresh => task["threadMode"] = json!("fresh_session"),
        _ => {}
    }
    if let Some(mode) = input["sendMode"].as_str() {
        task["sendMode"] = json!(mode);
    }
    Ok(json!({ "task": shown(scheduled::save(state, &task)?) }))
}

/// `list_scheduled_tasks`.
pub fn list(state: &State, caller: &Caller, _input: &Value) -> Result<Value, String> {
    let tasks = scheduled::tasks(state)?.into_iter().filter(|task| task["projectId"] == caller.project_id()).map(shown);
    Ok(json!({ "tasks": tasks.collect::<Vec<_>>() }))
}

/// `delete_scheduled_task`.
pub async fn delete(state: &State, caller: &Caller, input: &Value) -> Result<Value, String> {
    let id = required(input, "scheduledTaskId")?;
    own_task(state, caller, id)?;
    scheduled::delete(state, id)?;
    Ok(json!({ "scheduledTaskId": id, "deleted": true }))
}

/// `run_scheduled_task_now`.
pub async fn run_now(state: &Arc<State>, caller: &Caller, input: &Value) -> Result<Value, String> {
    let id = required(input, "scheduledTaskId")?;
    let task = own_task(state, caller, id)?;
    caller.runtime_mode(&task["runtimeMode"])?;
    Ok(json!({ "task": shown(scheduled::start_run(state, id).await?) }))
}
