//! An agent that speaks the Agent Client Protocol, from its sign-in to threads that run on it.

mod common;

use common::*;
use serde_json::{Value, json};
use zerux_protocol::schema::{Part, check};

fn valid(tag: &str, value: &Value) {
    assert_eq!(check(tag, Part::Success, value), Vec::<String>::new(), "{tag}: {value}");
}

async fn send(ws: &mut Socket, thread: &str, at: usize, text: &str, mode: &str, plan: bool) {
    let selection = json!({ "instanceId": "fake", "model": "big", "options": [{ "id": "effort", "value": "high" }] });
    let id = format!("{thread}-{at}");
    let interaction = if plan { "plan" } else { "default" };
    if at == 0 {
        let launch = json!({
            "commandId": id, "projectId": "p1", "threadId": thread, "title": "T", "modelSelection": selection, "runtimeMode": mode, "interactionMode": interaction,
            "workspaceStrategy": { "type": "root" }, "initialMessage": { "messageId": id, "text": text, "attachments": [] },
        });
        ok(ws, 20, "orchestration.launchThread", launch).await;
    } else {
        let command = json!({
            "type": "message.dispatch", "commandId": id, "threadId": thread, "messageId": id, "text": text, "attachments": [], "dispatchMode": { "type": "start-immediately" },
            "modelSelection": selection, "createdBy": "user", "creationSource": "web",
        });
        ok(ws, 21, "orchestration.dispatchCommand", command).await;
    }
}

fn last(projection: &Value) -> &str {
    projection["messages"].as_array().unwrap().iter().rfind(|m| m["role"] == "assistant").and_then(|m| m["text"].as_str()).unwrap_or_default()
}

fn item<'a>(projection: &'a Value, kind: &str) -> &'a Value {
    projection["turnItems"].as_array().unwrap().iter().rfind(|item| item["type"] == kind).unwrap_or(&Value::Null)
}

fn asked(projection: &Value) -> Option<&Value> {
    projection["runtimeRequests"].as_array()?.iter().find(|request| request["status"] == "pending")
}

async fn provider(ws: &mut Socket) -> Value {
    let refreshed = ok(ws, 5, "server.refreshProviders", json!({ "instanceId": "fake" })).await;
    valid("server.refreshProviders", &refreshed);
    refreshed["providers"].as_array().unwrap().iter().find(|provider| provider["instanceId"] == "fake").unwrap().clone()
}

/// A server with the stand-in agent, not signed in yet.
async fn agent() -> (Setup, std::path::PathBuf) {
    let mut setup = setup().await;
    let home = setup.root.join("acp");
    std::fs::create_dir_all(&home).unwrap();
    let fake = json!({
        "driver": "acpRegistry", "environment": [{ "name": "FAKE_ACP_HOME", "value": home, "sensitive": false }],
        "config": { "source": "local", "commandPath": concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fake_acp.py") },
    });
    ok(&mut setup.ws, 3, "server.updateSettings", json!({ "patch": { "providerInstances": { "fake": fake } } })).await;
    (setup, home)
}

#[tokio::test]
async fn an_agent_signs_in_in_its_terminal_and_out() {
    let (Setup { mut ws, _server, _dir, .. }, home) = agent().await;
    let before = provider(&mut ws).await;
    assert_eq!((&before["auth"]["status"], &before["version"], &before["setup"]["canAuthenticate"]), (&json!("unauthenticated"), &json!("1.2.3"), &json!(true)), "{before}");

    let flow = ok(&mut ws, 6, "provider.auth.start", json!({ "instanceId": "fake", "methodId": "terminal" })).await;
    let mut tries = 0;
    loop {
        // Fails until the terminal is open.
        let respond = json!({ "instanceId": "fake", "flowId": flow["flowId"], "interactionId": "terminal", "response": { "type": "terminal", "data": "1234\r" } });
        let answered = call(&mut ws, 7, "provider.auth.respond", respond).await;
        if answered["exit"]["_tag"] == "Success" {
            break;
        }
        tries += 1;
        assert!(tries < 200, "{answered}");
        tokio::time::sleep(std::time::Duration::from_millis(25)).await;
    }
    for _ in 0..200 {
        if home.join("signed-in").exists() {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(25)).await;
    }
    let after = provider(&mut ws).await;
    assert_eq!((&after["auth"]["status"], &after["status"], &after["slashCommands"][0]["name"]), (&json!("authenticated"), &json!("ready"), &json!("review")), "{after}");
    let models: Vec<&str> = after["models"].as_array().unwrap().iter().map(|model| model["slug"].as_str().unwrap()).collect();
    assert_eq!(models, ["small", "big"]);

    let out = ok(&mut ws, 8, "server.logoutAcpRegistry", json!({ "instanceId": "fake" })).await;
    valid("server.logoutAcpRegistry", &out);
    assert!(!home.join("signed-in").exists());
    send(&mut ws, "t", 0, "hi", "full-access", false).await;
    let failed = until(&mut ws, "t", "failed", |p| run(p, 0) == "failed").await;
    assert!(failed.to_string().contains("The agent is not signed in."), "{failed}");
}

#[tokio::test]
async fn a_thread_runs_on_an_agent() {
    let (Setup { mut ws, _server, _dir, .. }, home) = agent().await;
    std::fs::write(home.join("signed-in"), "").unwrap();

    send(&mut ws, "t", 0, "first", "full-access", false).await;
    let done = until(&mut ws, "t", "answered", |p| run(p, 0) == "completed").await;
    valid("orchestration.getThreadProjection", &done);
    assert_eq!(last(&done), "big high code 0: first");
    assert_eq!((&item(&done, "file_change")["additions"], &item(&done, "file_change")["diffStr"]), (&json!(1), &json!("-b\n+c\n")));
    assert_eq!((&item(&done, "reasoning")["text"], &done["plans"][0]["steps"][1]["status"]), (&json!("Hmm"), &json!("running")));

    // The next runs go on in the same session; a plan leaves the mode as it was before.
    ok(&mut ws, 22, "orchestration.dispatchCommand", json!({ "type": "thread.interaction-mode.set", "commandId": "m1", "threadId": "t", "interactionMode": "plan" })).await;
    send(&mut ws, "t", 1, "second", "full-access", true).await;
    let done = until(&mut ws, "t", "planned", |p| run(p, 1) == "completed").await;
    assert_eq!(last(&done), "big high plan 1: second");
    ok(&mut ws, 23, "orchestration.dispatchCommand", json!({ "type": "thread.interaction-mode.set", "commandId": "m2", "threadId": "t", "interactionMode": "default" })).await;
    send(&mut ws, "t", 2, "third", "full-access", false).await;
    let done = until(&mut ws, "t", "answered", |p| run(p, 2) == "completed").await;
    assert_eq!(last(&done), "big high code 2: third");

    send(&mut ws, "t", 3, "form", "full-access", false).await;
    let waiting = until(&mut ws, "t", "asked", |p| asked(p).is_some()).await;
    valid("orchestration.getThreadProjection", &waiting);
    let question = item(&waiting, "user_input_request")["questions"][0]["id"].as_str().unwrap().to_owned();
    let respond = json!({ "type": "runtime-request.respond", "commandId": "r0", "threadId": "t", "requestId": asked(&waiting).unwrap()["id"], "answers": { question: "blue" } });
    ok(&mut ws, 24, "orchestration.dispatchCommand", respond).await;
    let done = until(&mut ws, "t", "answered", |p| run(p, 3) == "completed").await;
    assert_eq!(last(&done), r#"{"action": "accept", "content": {"color": "blue"}}"#);

    send(&mut ws, "t", 4, "hold", "full-access", false).await;
    let held = until(&mut ws, "t", "holding", |p| last(p) == "holding").await;
    ok(&mut ws, 25, "orchestration.dispatchCommand", json!({ "type": "run.interrupt", "commandId": "i", "threadId": "t", "runId": held["runs"][4]["id"] })).await;
    until(&mut ws, "t", "stopped", |p| run(p, 4) == "interrupted").await;
}

#[tokio::test]
async fn a_command_waits_for_the_user() {
    let (Setup { mut ws, _server, _dir, .. }, home) = agent().await;
    std::fs::write(home.join("signed-in"), "").unwrap();
    for (thread, decision, says) in [("yes", "accept", "exit 0"), ("no", "decline", "no")] {
        send(&mut ws, thread, 0, "approve", "approval-required", false).await;
        let waiting = until(&mut ws, thread, "asked", |p| asked(p).is_some()).await;
        valid("orchestration.getThreadProjection", &waiting);
        let respond = json!({ "type": "runtime-request.respond", "commandId": format!("r-{thread}"), "threadId": thread, "requestId": asked(&waiting).unwrap()["id"], "decision": decision });
        ok(&mut ws, 24, "orchestration.dispatchCommand", respond).await;
        let done = until(&mut ws, thread, "answered", |p| run(p, 0) == "completed").await;
        assert_eq!(last(&done), says);
        let command = item(&done, "command_execution");
        let expected = if decision == "accept" { (json!("completed"), json!("hi\n"), json!(0)) } else { (json!("failed"), Value::Null, Value::Null) };
        assert_eq!((command["status"].clone(), command["output"].clone(), command["exitCode"].clone()), expected, "{command}");
    }
}

#[tokio::test]
async fn auto_is_the_agents_own_and_ends_with_it() {
    let (Setup { mut ws, _server, _dir, .. }, home) = agent().await;
    std::fs::write(home.join("signed-in"), "").unwrap();
    let mode = |id: &str, mode: &str| json!({ "type": "thread.runtime-mode.set", "commandId": id, "threadId": "t", "runtimeMode": mode });

    send(&mut ws, "t", 0, "approve", "auto", false).await;
    let waiting = until(&mut ws, "t", "asked", |p| asked(p).is_some()).await;
    let respond = json!({ "type": "runtime-request.respond", "commandId": "r", "threadId": "t", "requestId": asked(&waiting).unwrap()["id"], "decision": "decline" });
    ok(&mut ws, 24, "orchestration.dispatchCommand", respond).await;
    until(&mut ws, "t", "answered", |p| run(p, 0) == "completed").await;
    send(&mut ws, "t", 1, "second", "auto", false).await;
    let done = until(&mut ws, "t", "answered", |p| run(p, 1) == "completed").await;
    assert_eq!(last(&done), "big high auto 1: second");

    ok(&mut ws, 25, "orchestration.dispatchCommand", mode("m", "approval-required")).await;
    send(&mut ws, "t", 2, "third", "approval-required", false).await;
    let done = until(&mut ws, "t", "answered", |p| run(p, 2) == "completed").await;
    assert_eq!(last(&done), "big high default 2: third");
}

#[tokio::test]
async fn sessions_of_the_agent_become_threads() {
    let (Setup { mut ws, _server, _dir, .. }, home) = agent().await;
    std::fs::write(home.join("signed-in"), "").unwrap();
    let own = json!({ "model": "big", "effort": "low", "mode": "code", "said": [["hello", "hi there"]] });
    std::fs::write(home.join("old.json"), own.to_string()).unwrap();
    let of = |more: Value| {
        let mut payload = json!({ "instanceId": "fake", "projectId": "p1" });
        payload.as_object_mut().unwrap().extend(more.as_object().unwrap().clone());
        payload
    };
    let listed = ok(&mut ws, 6, "server.listAcpRegistrySessions", of(json!({}))).await;
    valid("server.listAcpRegistrySessions", &listed);
    assert_eq!((&listed["sessions"][0]["sessionId"], &listed["canLoad"], &listed["canResume"]), (&json!("old"), &json!(true), &json!(false)));

    let first = ok(&mut ws, 7, "server.importAcpRegistrySession", of(json!({ "sessionId": "old" }))).await;
    let again = ok(&mut ws, 8, "server.importAcpRegistrySession", of(json!({ "sessionId": "old" }))).await;
    assert_eq!((&first["imported"], &again["imported"], &again["threadId"]), (&json!(true), &json!(false), &first["threadId"]));
    let thread = first["threadId"].as_str().unwrap();
    let brought = ok(&mut ws, 9, "orchestration.getThreadProjection", json!({ "threadId": thread })).await;
    valid("orchestration.getThreadProjection", &brought);
    assert_eq!((last(&brought), &brought["thread"]["title"]), ("hi there", &json!("hello")));
    let runs = brought["runs"].as_array().unwrap().len();
    send(&mut ws, thread, runs.max(1), "more", "full-access", false).await;
    let done = until(&mut ws, thread, "answered", |p| last(p).ends_with("more")).await;
    assert!(last(&done).starts_with("big high code 1"), "{}", last(&done));

    let providers = ok(&mut ws, 10, "server.listAcpRegistryProviders", of(json!({}))).await;
    valid("server.listAcpRegistryProviders", &providers);
    assert_eq!(providers["providers"][0]["current"]["baseUrl"], "https://api.test");
    ok(&mut ws, 11, "server.deleteAcpRegistrySession", of(json!({ "sessionId": "old" }))).await;
    assert!(!home.join("old.json").exists());
}

#[tokio::test]
async fn antigravity_needs_no_command_from_the_user() {
    let (Setup { mut ws, _server, _dir, .. }, home) = agent().await;
    std::fs::write(home.join("signed-in"), "").unwrap();
    let listed = ok(&mut ws, 40, "server.refreshProviders", json!({})).await;
    let unset = listed["providers"].as_array().unwrap().iter().find(|provider| provider["instanceId"] == "antigravity").unwrap();
    assert_eq!((&unset["status"], &unset["enabled"]), (&json!("disabled"), &json!(false)));

    let environment = json!([{ "name": "FAKE_ACP_HOME", "value": home, "sensitive": false }]);
    let own = json!({ "driver": "antigravity", "enabled": true, "environment": environment, "config": { "binaryPath": concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fake_acp.py") } });
    let missing = json!({ "driver": "antigravity", "enabled": true, "environment": [{ "name": "PATH", "value": "/nowhere", "sensitive": false }, { "name": "HOME", "value": "/nowhere", "sensitive": false }] });
    ok(&mut ws, 4, "server.updateSettings", json!({ "patch": { "providerInstances": { "antigravity": own, "missing": missing } } })).await;
    let refreshed = ok(&mut ws, 5, "server.refreshProviders", json!({})).await;
    valid("server.refreshProviders", &refreshed);
    let of = |id: &str| refreshed["providers"].as_array().unwrap().iter().find(|provider| provider["instanceId"] == id).unwrap();
    assert_eq!((&of("antigravity")["status"], &of("antigravity")["driver"]), (&json!("ready"), &json!("antigravity")));
    let missing = of("missing");
    assert_eq!((&missing["status"], &missing["installed"], &missing["setup"]["canInstall"]), (&json!("error"), &json!(false), &json!(true)), "{missing}");

    let selection = json!({ "instanceId": "antigravity", "model": "antigravity-default" });
    let launch = json!({
        "commandId": "l", "projectId": "p1", "threadId": "t", "title": "T", "modelSelection": selection, "runtimeMode": "full-access", "interactionMode": "default",
        "workspaceStrategy": { "type": "root" }, "initialMessage": { "messageId": "m", "text": "first", "attachments": [] },
    });
    ok(&mut ws, 20, "orchestration.launchThread", launch).await;
    let done = until(&mut ws, "t", "answered", |p| run(p, 0) == "completed").await;
    valid("orchestration.getThreadProjection", &done);
    assert_eq!((last(&done), &done["providerThreads"][0]["driver"]), ("small low code 0: first", &json!("antigravity")));
}
