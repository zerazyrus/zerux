//! What the UI asks of work an agent does on the side: stopping a subagent or a workflow, and
//! reading a workflow's script.

use std::io::Read;
use std::path::{Path, PathBuf};

use serde_json::{Value, json};
use zerux_protocol::Exit;

use crate::threads::{array, event, now};
use crate::{State, agent, claude, instances, os};

/// A script is shown up to this many bytes.
const SCRIPT_CAP: u64 = 256 * 1024;

pub async fn command(state: &State, tag: &str, payload: &Value) -> Exit {
    let result = match tag {
        "orchestration.getNativeChildWork" => native_child_work(state, payload),
        "orchestration.getWorkflowScript" => {
            let path = payload["scriptPath"].as_str().unwrap_or_default().to_owned();
            let home = claude_home(state, payload["threadId"].as_str().unwrap_or_default()).await;
            match tokio::task::spawn_blocking(move || script(&path, &home.join("projects"))).await {
                Ok(result) => result,
                Err(error) => return Exit::die(format!("{tag} failed: {error}")),
            }
        }
        _ => stop_workflow(state, payload).await,
    };
    match result {
        Ok(value) => Exit::Success { value },
        Err(error) => Exit::fail(error),
    }
}

/// The config folder of the Claude instance the thread is on.
async fn claude_home(state: &State, thread_id: &str) -> PathBuf {
    let thread = state.projects.store.thread(thread_id).ok().flatten().map(|(projection, _)| projection);
    let instance = thread.as_ref().and_then(|projection| projection["thread"]["modelSelection"]["instanceId"].as_str());
    let instance = instance.filter(|id| instances::driver(state, id) == Some(claude::INSTANCE_ID)).unwrap_or(claude::INSTANCE_ID);
    match instances::program(state, instance).await {
        Ok(program) => claude::config_folder(&program),
        Err(_) => agent::expand_home("~/.claude"),
    }
}

/// The agents a subagent started that have no thread. Codex and Claude give each a thread of
/// its own, so there are none.
fn native_child_work(state: &State, payload: &Value) -> Result<Value, Value> {
    match state.projects.store.thread(payload["threadId"].as_str().unwrap_or_default()) {
        Ok(Some(_)) => Ok(json!({ "children": [] })),
        _ => Err(json!({ "_tag": "OrchestrationV2GetNativeChildWorkError", "threadId": payload["threadId"] })),
    }
}

/// Reads a workflow's script, which has to be in Claude's own folder `root`.
fn script(path: &str, root: &Path) -> Result<Value, Value> {
    let fail = |reason: &str, path: &Path| json!({ "_tag": "OrchestrationGetWorkflowScriptError", "reason": reason, "scriptPath": path.to_string_lossy() });
    let asked = Path::new(path);
    let is_script = |path: &Path| path.extension().is_some_and(|extension| extension == "js");
    if !asked.is_absolute() || !is_script(asked) {
        return Err(fail("invalid-path", asked));
    }
    let root = dunce::canonicalize(root).map_err(|_| fail("root-unavailable", asked))?;
    // The file itself is resolved: a link inside the folder may lead out of it.
    let real: PathBuf = dunce::canonicalize(asked).map_err(|_| fail("not-found", asked))?;
    if !real.starts_with(&root) {
        return Err(fail("outside-root", &real));
    }
    if !is_script(&real) {
        return Err(fail("not-js", &real));
    }
    let unreadable = |_| fail("read-failed", &real);
    // Opening a pipe would otherwise wait for its writer.
    let file = os::no_follow(std::fs::OpenOptions::new().read(true)).open(&real).map_err(unreadable)?;
    let opened = file.metadata().map_err(unreadable)?;
    if !opened.is_file() {
        return Err(fail("not-regular-file", &real));
    }
    // Opened by the name a second time, it has to be the same file still.
    let named = os::no_follow(std::fs::OpenOptions::new().read(true)).open(&real).map_err(unreadable)?;
    if os::identity(&file).map_err(unreadable)? != os::identity(&named).map_err(unreadable)? {
        return Err(fail("changed-during-read", &real));
    }
    let mut bytes = Vec::new();
    file.take(SCRIPT_CAP).read_to_end(&mut bytes).map_err(unreadable)?;
    let truncated = opened.len() > bytes.len() as u64;
    if let Err(error) = std::str::from_utf8(&bytes) {
        if truncated && error.error_len().is_none() {
            bytes.truncate(error.valid_up_to());
        }
    }
    Ok(json!({ "scriptPath": real.to_string_lossy(), "contents": String::from_utf8_lossy(&bytes), "truncated": truncated }))
}

/// Plans the stop of a subagent: the id Claude knows it by, or none when it has ended already.
pub fn plan_stop(projection: &Value, run_id: &str, subagent_id: &str) -> Result<(Option<String>, Vec<Value>), String> {
    let task = array(projection, "subagents").iter().find(|task| task["id"] == subagent_id && task["runId"] == run_id && task["driver"] == claude::INSTANCE_ID);
    let task = task.ok_or("The requested native subagent cannot be stopped on this run.")?;
    if task["status"] != "running" {
        return Ok((None, Vec::new()));
    }
    let at = now();
    let mut touched = task.clone();
    touched["updatedAt"] = json!(at);
    let event = event("subagent.updated", projection["thread"]["id"].as_str().unwrap_or_default(), Some(run_id), touched, &at);
    Ok((task["nativeTaskRef"]["nativeId"].as_str().map(str::to_owned), vec![event]))
}

async fn stop_workflow(state: &State, payload: &Value) -> Result<Value, Value> {
    let fail = |reason: &str| json!({ "_tag": "OrchestrationV2StopWorkflowError", "threadId": payload["threadId"], "subagentId": payload["subagentId"], "reason": reason });
    let thread_id = payload["threadId"].as_str().unwrap_or_default();
    let projection = state.projects.store.thread(thread_id).ok().flatten().map(|(p, _)| p).filter(|p| p["thread"]["deletedAt"].is_null());
    let projection = projection.ok_or_else(|| fail("unavailable"))?;
    let task = array(&projection, "subagents").iter().find(|task| task["id"] == payload["subagentId"] && task.get("workflow").is_some() && task["status"] == "running");
    let task = task.ok_or_else(|| fail("not-running"))?;
    if task["driver"] != claude::INSTANCE_ID {
        return Err(fail("unsupported"));
    }
    let task_id = task["nativeTaskRef"]["nativeId"].as_str().ok_or_else(|| fail("unavailable"))?;
    match state.claude.stop_task(thread_id, task_id).await {
        None => Err(fail("unavailable")),
        Some(Err(_)) => Err(fail("stop-failed")),
        Some(Ok(())) => Ok(Value::Null),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_script_is_read_only_inside_claudes_folder() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("projects");
        std::fs::create_dir(&root).unwrap();
        let (inside, outside, link) = (root.join("a.js"), dir.path().join("b.js"), root.join("c.js"));
        std::fs::write(&inside, "go()").unwrap();
        std::fs::write(&outside, "no()").unwrap();
        os::symlink(&outside, &link).unwrap();
        let read = |path: &Path| script(path.to_str().unwrap(), &root);
        assert_eq!(read(&inside).unwrap()["contents"], "go()");
        assert_eq!(read(&outside).unwrap_err()["reason"], "outside-root");
        assert_eq!(read(&link).unwrap_err()["reason"], "outside-root");
        assert_eq!(read(&root.join("d.js")).unwrap_err()["reason"], "not-found");
        assert_eq!(script("a.txt", &root).unwrap_err()["reason"], "invalid-path");
    }
}
