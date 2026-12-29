//! Zerux's own tools, called over MCP the way an agent does.

mod common;

use std::time::Duration;

use common::*;
use serde_json::{Value, json};

struct Agent {
    url: String,
    token: String,
}

impl Agent {
    async fn post(&self, method: &str, params: Value) -> Value {
        let body = json!({ "jsonrpc": "2.0", "id": 1, "method": method, "params": params });
        let reply = reqwest::Client::new().post(&self.url).header("authorization", &self.token).json(&body).send().await.unwrap();
        assert_eq!(reply.status(), 200);
        let text = reply.text().await.unwrap();
        // A tool's answer is a stream of one event.
        let data = text.lines().find_map(|line| line.strip_prefix("data:")).unwrap_or(&text);
        serde_json::from_str::<Value>(data).unwrap()["result"].take()
    }

    async fn tool(&self, name: &str, input: Value) -> Result<Value, String> {
        let result = self.post("tools/call", json!({ "name": name, "arguments": input })).await;
        let text = result["content"][0]["text"].as_str().unwrap();
        if result["isError"] == true { Err(text.to_owned()) } else { Ok(serde_json::from_str(text).unwrap()) }
    }
}

async fn launch(ws: &mut Socket, thread: &str, text: &str, mode: &str) {
    ok(ws, 20, "orchestration.launchThread", json!({
        "commandId": format!("l-{thread}"), "projectId": "p1", "threadId": thread, "title": "T", "modelSelection": { "instanceId": "codex", "model": "default" },
        "runtimeMode": mode, "interactionMode": "default", "workspaceStrategy": { "type": "root" },
        "initialMessage": { "messageId": format!("m-{thread}"), "text": text, "attachments": [] },
    })).await;
}

async fn send(ws: &mut Socket, thread: &str, id: &str, text: &str) {
    ok(ws, 21, "orchestration.dispatchCommand", json!({
        "type": "message.dispatch", "commandId": id, "threadId": thread, "messageId": id, "text": text, "attachments": [], "dispatchMode": { "type": "start-immediately" },
        "modelSelection": { "instanceId": "codex", "model": "default" }, "createdBy": "user", "creationSource": "web",
    })).await;
}

/// A thread whose turn goes on until it is stopped, and its agent's way to the tools.
async fn working(ws: &mut Socket, root: &std::path::Path, mode: &str) -> Agent {
    let codex = json!({ "driver": "codex", "config": { "binaryPath": common::fake("fake_codex.py"), "homePath": root.join("codex") } });
    let claude = json!({ "driver": "claudeAgent", "config": { "binaryPath": common::fake("fake_claude.py") } });
    ok(ws, 10, "server.updateSettings", json!({ "patch": { "providerInstances": { "codex": codex, "claudeAgent": claude } } })).await;
    launch(ws, "parent", "tools", mode).await;
    let projection = until(ws, "parent", "answered", |p| run(p, 0) == "completed").await;
    let said = projection["messages"].as_array().unwrap().iter().find(|m| m["role"] == "assistant").unwrap()["text"].as_str().unwrap().to_owned();
    let config: Value = serde_json::from_str(said.split_once(": ").unwrap().1.rsplit_once(" @ ").unwrap().0).unwrap();
    let server = &config["mcp_servers.zerux"];
    let text = |value: &Value| value.as_str().unwrap().to_owned();
    send(ws, "parent", "hold", "hold on").await;
    until(ws, "parent", "running", |p| run(p, 1) == "running").await;
    Agent { url: text(&server["url"]), token: text(&server["http_headers"]["Authorization"]) }
}

#[tokio::test]
async fn an_agent_delegates_and_hears_the_result() {
    let Setup { mut ws, root, _server, _dir, .. } = setup().await;
    let agent = working(&mut ws, &root, "auto-accept-edits").await;

    let forged = agent.token.replace("parent", "other");
    let refused = reqwest::Client::new().post(&agent.url).header("authorization", forged).json(&json!({ "id": 1, "method": "ping" })).send().await.unwrap();
    assert_eq!(refused.status(), 401);
    assert_eq!(agent.post("initialize", json!({ "protocolVersion": "2025-06-18" })).await["serverInfo"]["name"], "zerux");
    // No desktop app here, so no browser.
    let listed = agent.post("tools/list", json!({})).await;
    let names: Vec<&str> = listed["tools"].as_array().unwrap().iter().filter_map(|tool| tool["name"].as_str()).collect();
    assert!(names.contains(&"delegate_task") && !names.iter().any(|name| name.starts_with("preview_")), "{names:?}");

    assert!(agent.tool("delegate_task", json!({ "task": "x", "runtimeMode": "full-access" })).await.unwrap_err().contains("allows more"));
    assert!(agent.tool("delegate_task", json!({ "task": "x", "target": { "providerInstanceId": "nobody" } })).await.unwrap_err().contains("no agent nobody"));

    // Waited for: the answer has the result, and nothing else wakes the parent.
    let done = agent.tool("delegate_task", json!({ "task": "Count the files", "mode": "wait", "clientRequestId": "a" })).await.unwrap();
    assert_eq!((done["status"].as_str(), done["workState"].as_str()), (Some("completed"), Some("result_available")), "{done}");
    assert!(done["summary"].as_str().unwrap().contains("Count the files"), "{done}");
    let again = agent.tool("delegate_task", json!({ "task": "Count the files", "clientRequestId": "a" })).await.unwrap();
    assert_eq!(again["taskId"], done["taskId"]);

    // Not waited for: its end is queued behind the parent's turn. A Stop of the parent leaves it.
    let held = agent.tool("delegate_task", json!({ "task": "hold it", "title": "Slow" })).await.unwrap();
    assert_eq!(held["workState"], "working");
    let quick = agent.tool("delegate_task", json!({ "task": "Look around" })).await.unwrap();
    let projection = until(&mut ws, "parent", "told", |p| p["runs"].as_array().unwrap().len() == 3).await;
    let queued = projection["messages"].as_array().unwrap().iter().filter(|m| m["creationSource"] == "mcp").count();
    assert_eq!((queued, run(&projection, 2)), (1, "queued"), "{projection}");
    assert_eq!(agent.tool("task_status", json!({ "taskId": quick["taskId"] })).await.unwrap()["status"], "completed");

    let cancelled = agent.tool("task_cancel", json!({ "taskId": held["taskId"] })).await.unwrap();
    assert_eq!(cancelled["status"], "cancelled");
    let child = held["childThreadId"].as_str().unwrap();
    until(&mut ws, child, "stopped", |p| run(p, 0) == "interrupted").await;
    let projection = ok(&mut ws, 30, "orchestration.getThreadProjection", json!({ "threadId": "parent" })).await;
    let states: Vec<&str> = projection["subagents"].as_array().unwrap().iter().filter_map(|task| task["status"].as_str()).collect();
    assert_eq!(states, ["completed", "cancelled", "completed"]);
}

#[tokio::test]
async fn a_stopped_parent_leaves_its_tasks_and_deleting_it_ends_them() {
    let Setup { mut ws, root, _server, _dir, .. } = setup().await;
    let agent = working(&mut ws, &root, "full-access").await;
    // Not Codex: the stand-in has one turn at a time, so a Stop would reach the wrong one.
    let held = agent.tool("delegate_task", json!({ "task": "hold it", "target": { "providerInstanceId": "claudeAgent", "model": "default" } })).await.unwrap();
    let child = held["childThreadId"].as_str().unwrap().to_owned();
    until(&mut ws, &child, "running", |p| run(p, 0) == "running").await;
    ok(&mut ws, 31, "orchestration.dispatchCommand", json!({ "type": "run.interrupt", "commandId": "stop", "threadId": "parent" })).await;
    let projection = until(&mut ws, "parent", "stopped", |p| run(p, 1) == "interrupted").await;
    assert_eq!(projection["subagents"][0]["status"], "running", "{projection}");
    assert_eq!(agent.tool("task_status", json!({ "taskId": held["taskId"] })).await.unwrap()["workState"], "working");
    assert!(agent.tool("delegate_task", json!({ "task": "more" })).await.unwrap_err().contains("turn"));
    ok(&mut ws, 32, "orchestration.dispatchCommand", json!({ "type": "thread.delete", "commandId": "gone", "threadId": "parent" })).await;
    assert!(agent.tool("task_status", json!({ "taskId": held["taskId"] })).await.unwrap_err().contains("deleted"));
}

#[tokio::test]
async fn an_agent_schedules_work_and_opens_threads() {
    let Setup { mut ws, root, _server, _dir, .. } = setup().await;
    let agent = working(&mut ws, &root, "full-access").await;
    let schedule = json!({ "type": "interval", "everyMs": 3_600_000 });
    let made = agent.tool("schedule_task", json!({ "prompt": "Check the build", "schedule": schedule })).await.unwrap();
    let list = agent.tool("list_scheduled_tasks", json!({})).await.unwrap();
    assert!(list.to_string().contains("Check the build"), "{list}");
    let id = list.pointer("/tasks/0/id").or(list.pointer("/scheduledTasks/0/id")).unwrap_or_else(|| panic!("{made} {list}")).clone();
    let paused = agent.tool("schedule_task", json!({ "scheduledTaskId": id, "enabled": false })).await.unwrap();
    assert!(paused.to_string().contains("\"enabled\":false"), "{paused}");
    agent.tool("delete_scheduled_task", json!({ "scheduledTaskId": id })).await.unwrap();
    assert!(!agent.tool("list_scheduled_tasks", json!({})).await.unwrap().to_string().contains("Check the build"));

    let made = agent.tool("create_threads", json!({ "threads": [{ "prompt": "Say hi", "title": "One" }, { "title": "Two" }] })).await.unwrap();
    assert_eq!((made["threads"][0]["title"].as_str(), made["threads"][1]["status"].as_str()), (Some("One"), Some("idle")), "{made}");
    until(&mut ws, made["threads"][0]["threadId"].as_str().unwrap(), "answered", |p| run(p, 0) == "completed").await;
}

#[tokio::test]
async fn a_secret_reaches_the_agent_as_a_file_and_never_the_thread() {
    let Setup { mut ws, root, _server, _dir, .. } = setup().await;
    let agent = working(&mut ws, &root, "full-access").await;
    let asked = tokio::spawn(async move { agent.tool("request_secret", json!({ "label": "Key", "reason": "To sign in", "delivery": "file" })).await });
    let card = |p: &Value| p["turnItems"].as_array().unwrap().iter().find(|item| item["type"] == "secret_request").cloned();
    let projection = until(&mut ws, "parent", "asked", |p| card(p).is_some()).await;
    let item = card(&projection).unwrap();
    assert_eq!(item["secretStatus"], "pending");
    ok(&mut ws, 40, "secrets.answerRequest", json!({ "threadId": "parent", "turnItemId": item["id"], "answer": { "type": "save", "secret": "hush-hush" } })).await;
    let given = tokio::time::timeout(Duration::from_secs(5), asked).await.unwrap().unwrap().unwrap();
    assert_eq!(std::fs::read_to_string(given["file"].as_str().unwrap()).unwrap(), "hush-hush");
    let projection = ok(&mut ws, 41, "orchestration.getThreadProjection", json!({ "threadId": "parent" })).await;
    assert_eq!(card(&projection).unwrap()["secretStatus"], "saved");
    assert!(!projection.to_string().contains("hush-hush") && !given.to_string().contains("hush-hush"));
}

async fn settings_of(ws: &mut Socket, project: &str) -> Value {
    ok(ws, 60, "server.getSettings", json!({})).await["projectSettingsOverrides"][project].clone()
}

const WRITES: [&str; 4] = ["zerux_project_create", "zerux_project_update", "zerux_project_delete", "zerux_project_clone"];

#[tokio::test]
async fn an_agent_reads_and_adds_projects() {
    let Setup { mut ws, root, repo, _server, _dir, .. } = setup().await;
    let agent = working(&mut ws, &root, "full-access").await;
    let script = json!({ "id": "dev", "name": " Dev ", "command": "make dev", "icon": "play", "runOnWorktreeCreate": false });

    // From a folder that is not there yet.
    let extra = root.join("extra");
    let input = json!({ "title": " Extra ", "workspaceRoot": extra, "scripts": [script] });
    assert_eq!(agent.tool("zerux_project_create", input.clone()).await.unwrap_err(), "The operation could not be completed.");
    let mut input = input;
    input["createWorkspaceRootIfMissing"] = json!(true);
    let made = agent.tool("zerux_project_create", input).await.unwrap();
    assert!(extra.is_dir());
    assert_eq!((made["title"].as_str(), made["scripts"][0]["name"].as_str()), (Some("Extra"), Some("Dev")), "{made}");
    // New threads take the scripts from the project's settings.
    assert_eq!(settings_of(&mut ws, made["id"].as_str().unwrap()).await["defaultProjectScripts"], made["scripts"]);
    let twin = agent.tool("zerux_project_create", json!({ "title": "Twin", "workspaceRoot": repo })).await;
    assert_eq!(twin.unwrap_err(), "The workspace is already registered to a project.");

    // From a title alone.
    let named = agent.tool("zerux_project_create", json!({ "title": "Fresh Start" })).await.unwrap();
    assert!(std::path::Path::new(named["workspaceRoot"].as_str().unwrap()).join("README.md").is_file(), "{named}");
    for more in [json!({ "scripts": [script] }), json!({ "createWorkspaceRootIfMissing": false }), json!({ "defaultModelSelection": { "instanceId": "codex", "model": "m" } })] {
        let mut input = json!({ "title": "No" });
        input.as_object_mut().unwrap().extend(more.as_object().unwrap().clone());
        assert!(agent.tool("zerux_project_create", input).await.unwrap_err().contains("takes only a title"));
    }
    let model = json!({ "title": "No", "workspaceRoot": root.join("ui"), "defaultModelSelection": { "instanceId": "codex", "model": "m" } });
    assert!(agent.tool("zerux_project_create", model).await.unwrap_err().contains("does not set its default model"));

    // Pages, in the order the projects were added.
    let mut seen = Vec::new();
    let mut cursor = json!(0);
    while !cursor.is_null() {
        let page = agent.tool("zerux_project_list", json!({ "cursor": cursor, "limit": 2 })).await.unwrap();
        seen.push(page["projects"].as_array().unwrap().iter().map(|project| project["title"].as_str().unwrap().to_owned()).collect::<Vec<_>>());
        cursor = page["nextCursor"].clone();
    }
    assert_eq!(seen, [vec!["Demo", "Extra"], vec!["Fresh Start"]]);
    assert_eq!(agent.tool("zerux_project_list", json!({ "limit": 1000 })).await.unwrap()["projects"].as_array().unwrap().len(), 3);
    assert!(agent.tool("zerux_project_list", json!({ "limit": 0 })).await.is_err());
    assert!(agent.tool("zerux_project_list", json!({ "cursor": -1 })).await.is_err());

    // What the user set in Settings is what an agent reads.
    let own = json!({ "defaultAutoPull": true, "defaultModelSelection": { "instanceId": "codex", "model": "m" }, "defaultProjectScripts": [script] });
    ok(&mut ws, 61, "server.updateSettings", json!({ "patch": { "projectSettingsOverrides": { "p1": own } } })).await;
    let read = agent.tool("zerux_project_read", json!({ "projectId": "p1" })).await.unwrap();
    assert_eq!((&read["autoPull"], &read["defaultModelSelection"]["model"], &read["scripts"][0]["id"]), (&json!(true), &json!("m"), &json!("dev")), "{read}");
    assert_eq!(agent.tool("zerux_project_read", json!({ "projectId": "none" })).await.unwrap_err(), "The project was not found.");

    // A tool that is not there is an error of the call itself.
    let body = json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": { "name": "nothing", "arguments": {} } });
    let reply: Value = reqwest::Client::new().post(&agent.url).header("authorization", &agent.token).json(&body).send().await.unwrap().json().await.unwrap();
    assert_eq!(reply["error"], json!({ "code": -32602, "message": "Tool 'nothing' not found" }));
}

#[tokio::test]
async fn an_agent_changes_a_project() {
    let Setup { mut ws, root, _server, _dir, .. } = setup().await;
    let agent = working(&mut ws, &root, "full-access").await;
    let mut shell = connect(&_server, "").await;
    call(&mut shell, 1, "orchestration.subscribeShell", json!({ "compactShell": true })).await;

    let icon = json!({ "kind": "lucide", "name": "folder-git-2", "color": "teal" });
    let model = json!({ "instanceId": "codex", "model": "m", "options": { "effort": "high" } });
    let script = json!({ "id": "t", "name": "Test", "command": "make test", "icon": "test", "runOnWorktreeCreate": true });
    let changed = agent.tool("zerux_project_update", json!({
        "projectId": "p1", "title": "Renamed", "projectIcon": icon, "faviconPath": "icon.svg", "defaultThreadEnvMode": "worktree", "autoPull": true, "pinned": true,
        "defaultModelSelection": model, "scripts": [script], "trackedFolders": [{ "path": root.join("ui"), "name": "UI" }],
    })).await.unwrap();
    assert_eq!((&changed["title"], &changed["projectIcon"], &changed["autoPull"]), (&json!("Renamed"), &icon, &json!(true)), "{changed}");
    assert_eq!(changed["defaultModelSelection"]["options"], json!([{ "id": "effort", "value": "high" }]));
    let own = settings_of(&mut ws, "p1").await;
    assert_eq!((&own["defaultThreadEnvMode"], &own["defaultAutoPull"], &own["defaultProjectScripts"]), (&json!("worktree"), &json!(true), &json!([script])), "{own}");
    loop {
        let message = next_json(&mut shell).await;
        assert_eq!(message["_tag"], "Chunk", "{message}");
        if message["values"].as_array().unwrap().iter().any(|item| item["kind"] == "project.updated" && item["project"]["title"] == "Renamed") {
            break;
        }
    }

    // What is left out stays; a null clears, where there is something to clear.
    let kept = agent.tool("zerux_project_update", json!({ "projectId": "p1", "faviconPath": null, "defaultModelSelection": null, "defaultThreadEnvMode": null, "title": null })).await.unwrap();
    assert_eq!((&kept["title"], &kept["projectIcon"], &kept["scripts"], &kept["autoPull"]), (&json!("Renamed"), &icon, &json!([script]), &json!(true)), "{kept}");
    assert!(kept["faviconPath"].is_null() && kept["defaultModelSelection"].is_null() && kept["defaultThreadEnvMode"].is_null() && kept["pinnedAt"].is_string(), "{kept}");
    let own = settings_of(&mut ws, "p1").await;
    assert!(own.get("defaultModelSelection").is_none() && own.get("defaultThreadEnvMode").is_none(), "{own}");

    for (bad, reason) in [
        (json!({ "projectIcon": { "kind": "lucide", "name": "star", "color": "mauve" } }), "projectIcon.color"),
        (json!({ "projectIcon": { "kind": "lucide", "name": "Star Icon", "color": "red" } }), "projectIcon.name"),
        (json!({ "projectIcon": { "kind": "monogram", "text": "ABC", "color": "red" } }), "at most two characters"),
        (json!({ "projectIcon": { "kind": "monogram", "text": "?", "color": "red" } }), "projectIcon.text"),
        (json!({ "projectIcon": { "kind": "picture" } }), "projectIcon.kind"),
        (json!({ "title": "  " }), "title"),
        (json!({ "defaultThreadEnvMode": "cloud" }), "defaultThreadEnvMode"),
        (json!({ "scripts": [{ "id": "a", "name": "A", "command": "", "icon": "play", "runOnWorktreeCreate": false }] }), "scripts[0].command"),
        (json!({ "autoPull": "yes" }), "autoPull"),
    ] {
        // Nothing of a call that is wrong in one part is done.
        let mut input = json!({ "projectId": "p1", "title": "Half" });
        input.as_object_mut().unwrap().extend(bad.as_object().unwrap().clone());
        let refused = agent.tool("zerux_project_update", input).await.unwrap_err();
        assert!(refused.contains(reason), "{bad}: {refused}");
    }
    assert_eq!(agent.tool("zerux_project_read", json!({ "projectId": "p1" })).await.unwrap(), kept);
    assert_eq!(settings_of(&mut ws, "p1").await, own);
}

#[tokio::test]
async fn an_agent_deletes_projects() {
    let Setup { mut ws, root, repo, _server, _dir, .. } = setup().await;
    let agent = working(&mut ws, &root, "full-access").await;
    let empty = agent.tool("zerux_project_create", json!({ "title": "Empty", "workspaceRoot": root.join("ui") })).await.unwrap();
    let deleted = agent.tool("zerux_project_delete", json!({ "projectId": empty["id"] })).await.unwrap();
    assert!(deleted["deletedAt"].is_string() && root.join("ui").is_dir(), "{deleted}");
    assert_eq!(agent.tool("zerux_project_delete", json!({ "projectId": empty["id"] })).await.unwrap_err(), "The project was not found.");

    let scratch = ok(&mut ws, 62, "projects.ensureScratch", json!({})).await;
    let refused = agent.tool("zerux_project_delete", json!({ "projectId": scratch["projectId"], "force": true })).await.unwrap_err();
    assert!(refused.contains("cannot be deleted"), "{refused}");

    // The project the agent itself works in goes with all its threads.
    ok(&mut ws, 63, "server.updateSettings", json!({ "patch": { "projectSettingsOverrides": { "p1": { "defaultAutoPull": true } } } })).await;
    let refused = agent.tool("zerux_project_delete", json!({ "projectId": "p1" })).await.unwrap_err();
    assert_eq!(refused, "The project is not empty; force=true is required to delete it.");
    agent.tool("zerux_project_delete", json!({ "projectId": "p1", "force": true })).await.unwrap();
    let gone = ok(&mut ws, 64, "orchestration.getThreadProjection", json!({ "threadId": "parent" })).await;
    assert!(gone["thread"]["deletedAt"].is_string() && run(&gone, 1) != "running", "{gone}");
    assert!(settings_of(&mut ws, "p1").await.is_null() && repo.join("a.txt").is_file());
}

#[tokio::test]
async fn an_agent_clones_a_repository() {
    let Setup { mut ws, root, repo, _server, _dir, .. } = setup().await;
    let agent = working(&mut ws, &root, "full-access").await;
    let copy = root.join("copy");
    let cloned = agent.tool("zerux_project_clone", json!({ "remoteUrl": repo, "destinationPath": copy })).await.unwrap();
    assert!(copy.join("a.txt").is_file() && cloned["cwd"].is_string(), "{cloned}");
    assert_eq!(agent.tool("zerux_project_list", json!({})).await.unwrap()["projects"].as_array().unwrap().len(), 1);
    let taken = agent.tool("zerux_project_clone", json!({ "remoteUrl": repo, "destinationPath": copy })).await.unwrap_err();
    assert!(taken.to_lowercase().contains("empty"), "{taken}");
    assert!(agent.tool("zerux_project_clone", json!({ "remoteUrl": repo })).await.unwrap_err().contains("destinationPath"));
}

/// Each write, with input that would be fine from a thread that may.
async fn all_refused(agent: &Agent, root: &std::path::Path) {
    let inputs = [json!({ "title": "New" }), json!({ "projectId": "p1", "title": "New" }), json!({ "projectId": "p1", "force": true }), json!({ "remoteUrl": root.join("repo"), "destinationPath": root.join("copy") })];
    for (tool, input) in WRITES.into_iter().zip(inputs) {
        let refused = agent.tool(tool, input).await.unwrap_err();
        assert!(refused.contains("full-access/default"), "{tool}: {refused}");
    }
    assert_eq!(agent.tool("zerux_project_read", json!({ "projectId": "p1" })).await.unwrap()["title"], "Demo");
    assert_eq!(agent.tool("zerux_project_list", json!({})).await.unwrap()["projects"].as_array().unwrap().len(), 1);
    assert!(!root.join("copy").exists());
}

#[tokio::test]
async fn a_thread_without_full_access_only_reads_projects() {
    let Setup { mut ws, root, _server, _dir, .. } = setup().await;
    let agent = working(&mut ws, &root, "auto-accept-edits").await;
    all_refused(&agent, &root).await;
}

#[tokio::test]
async fn a_thread_that_plans_or_rests_only_reads_projects() {
    let Setup { mut ws, root, _server, _dir, .. } = setup().await;
    let agent = working(&mut ws, &root, "full-access").await;
    ok(&mut ws, 65, "orchestration.dispatchCommand", json!({ "type": "thread.interaction-mode.set", "commandId": "plan", "threadId": "parent", "interactionMode": "plan" })).await;
    all_refused(&agent, &root).await;
    ok(&mut ws, 66, "orchestration.dispatchCommand", json!({ "type": "thread.interaction-mode.set", "commandId": "default", "threadId": "parent", "interactionMode": "default" })).await;
    ok(&mut ws, 67, "orchestration.dispatchCommand", json!({ "type": "run.interrupt", "commandId": "stop", "threadId": "parent" })).await;
    until(&mut ws, "parent", "stopped", |p| run(p, 1) == "interrupted").await;
    all_refused(&agent, &root).await;
}
