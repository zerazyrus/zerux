//! The state of a Claude workflow run (a script that starts agents), which the CLI reports in
//! pieces on its task's messages.

use serde_json::{Map, Value, json};

pub const TASK_TYPE: &str = "local_workflow";

fn text(value: &Value) -> Option<&str> {
    value.as_str().map(str::trim).filter(|text| !text.is_empty())
}

fn phase(entry: &Value) -> Option<Value> {
    Some(json!({ "index": entry["index"].as_u64()?, "title": text(&entry["title"])? }))
}

fn agent(entry: &Value) -> Option<Value> {
    let started = entry["startedAt"].as_u64();
    let state = match text(&entry["state"]) {
        // Started members wait for a free slot; they run once one gives them a start time.
        Some("queued") => "queued",
        Some("start") if started.is_none() => "queued",
        Some("done") => "completed",
        Some("error") => "failed",
        _ => "running",
    };
    let mut agent = json!({ "index": entry["index"].as_u64()?, "label": text(&entry["label"])?, "state": state });
    let mut set = |key: &str, value: Option<Value>| {
        if let Some(value) = value {
            agent[key] = value;
        }
    };
    set("stopped", (state == "failed" && entry["endedWithRun"] == "stopped").then_some(json!(true)));
    set("cached", (entry["cached"] == true).then_some(json!(true)));
    for (key, from) in [("agentId", "agentId"), ("phaseTitle", "phaseTitle"), ("model", "model"), ("prompt", "promptPreview"), ("result", "resultPreview")] {
        set(key, text(&entry[from]).map(|text| json!(text)));
    }
    for (key, from) in [("phaseIndex", "phaseIndex"), ("attempt", "attempt"), ("totalTokens", "tokens"), ("toolCalls", "toolCalls"), ("durationMs", "durationMs"), ("queuedAt", "queuedAt")] {
        set(key, entry[from].as_u64().map(|count| json!(count)));
    }
    set("startedAt", started.map(|at| json!(at)));
    if matches!(state, "completed" | "failed") {
        set("completedAt", entry["lastProgressAt"].as_u64().map(|at| json!(at)));
    }
    Some(agent)
}

/// The run's files, from the result of the tool call that launched it.
pub fn handles(result: &Value) -> Option<Value> {
    if result["taskType"] != TASK_TYPE {
        return None;
    }
    let fields: Map<String, Value> = ["runId", "transcriptDir", "scriptPath"].into_iter().filter_map(|key| Some((key.to_owned(), json!(text(&result[key])?)))).collect();
    (!fields.is_empty()).then_some(Value::Object(fields))
}

/// `list` with `entry` in the place of its `index`.
fn put(list: &mut Value, entry: Value) {
    let Some(items) = list.as_array_mut() else { return };
    let index = entry["index"].as_u64();
    match items.binary_search_by_key(&index, |item| item["index"].as_u64()) {
        Ok(at) => items[at] = entry,
        Err(at) => items.insert(at, entry),
    }
}

fn merged(prior: Option<&Value>, mut agent: Value) -> Value {
    let Some(prior) = prior else { return agent };
    let attempt = |agent: &Value| agent["attempt"].as_u64().unwrap_or(1);
    if agent.get("attempt").is_some() && attempt(&agent) < attempt(prior) {
        return prior.clone();
    }
    let restarted = attempt(&agent) > attempt(prior);
    let ended = matches!(prior["state"].as_str(), Some("completed" | "failed"));
    // A late frame does not take a member back.
    let regressed = !restarted && ((ended && agent["state"] != prior["state"]) || (prior["state"] == "running" && agent["state"] == "queued"));
    for (key, value) in prior.as_object().into_iter().flatten() {
        let keep = if restarted { matches!(key.as_str(), "phaseIndex" | "phaseTitle") && agent.get(key).is_none() } else { regressed || agent.get(key).is_none() };
        if keep {
            agent[key] = value.clone();
        }
    }
    agent
}

/// `workflow` after `message`, a `task_started`, `task_progress` or `task_notification`.
pub fn merge(workflow: Option<&Value>, message: &Value) -> Value {
    let mut next = workflow.cloned().unwrap_or_else(|| json!({ "phases": [], "agents": [] }));
    if let Some(name) = text(&message["workflow_name"]) {
        next["name"] = json!(name);
    }
    for entry in message["workflow_progress"].as_array().into_iter().flatten() {
        match entry["type"].as_str() {
            Some("workflow_phase") => phase(entry).into_iter().for_each(|phase| put(&mut next["phases"], phase)),
            Some("workflow_agent") => {
                let Some(agent) = agent(entry) else { continue };
                let prior = next["agents"].as_array().and_then(|agents| agents.iter().find(|other| other["index"] == agent["index"])).cloned();
                put(&mut next["agents"], merged(prior.as_ref(), agent));
            }
            _ => {}
        }
    }
    for (key, from) in [("totalTokens", "total_tokens"), ("toolCalls", "tool_uses"), ("durationMs", "duration_ms")] {
        if let Some(count) = message["usage"][from].as_u64() {
            next[key] = json!(count);
        }
    }
    next
}

/// Whether `message` tells of a workflow run.
pub fn is_of(message: &Value) -> bool {
    message["task_type"] == TASK_TYPE || message["workflow_progress"].as_array().is_some_and(|entries| !entries.is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn members_move_forward_only() {
        let frame = |state: &str, attempt: u64| json!({ "workflow_progress": [
            { "type": "workflow_phase", "index": 0, "title": "Plan" },
            { "type": "workflow_agent", "index": 1, "label": "b", "state": state, "attempt": attempt, "startedAt": 5, "lastProgressAt": 9, "phaseIndex": 0 },
        ], "usage": { "total_tokens": 7 } });
        let running = merge(None, &frame("start", 1));
        assert_eq!((running["agents"][0]["state"].as_str(), running["phases"][0]["title"].as_str(), running["totalTokens"].as_u64()), (Some("running"), Some("Plan"), Some(7)));
        let failed = merge(Some(&running), &frame("error", 1));
        assert_eq!((failed["agents"][0]["state"].as_str(), failed["agents"][0]["completedAt"].as_u64()), (Some("failed"), Some(9)));
        assert_eq!(merge(Some(&failed), &frame("start", 1))["agents"][0]["state"], "failed");
        let again = merge(Some(&failed), &frame("start", 2));
        assert_eq!((again["agents"][0]["state"].as_str(), again["agents"][0].get("completedAt")), (Some("running"), None));
        assert_eq!(merge(Some(&again), &frame("done", 1)), again);
    }
}
