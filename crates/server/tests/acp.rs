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
        "config": { "source": "local", "commandPath": common::fake("fake_acp.py") },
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
        let respond = json!({ "instanceId": "fake", "flowId": flow["flowId"], "interactionId": "terminal", "response": { "type": "terminal", "data": "" } });
        let answered = call(&mut ws, 7, "provider.auth.respond", respond).await;
        let shown = &answered["exit"]["value"]["interaction"];
        if let Some(output) = shown["output"].as_str().filter(|output| output.contains("code?")) {
            // The UI draws what lies before this offset.
            assert_eq!(shown["outputOffset"], json!(output.len()), "{shown}");
            break;
        }
        tries += 1;
        assert!(tries < 200, "{answered}");
        tokio::time::sleep(std::time::Duration::from_millis(25)).await;
    }
    let code = json!({ "instanceId": "fake", "flowId": flow["flowId"], "interactionId": "terminal", "response": { "type": "terminal", "data": "1234\r" } });
    ok(&mut ws, 7, "provider.auth.respond", code).await;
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

    // Not the sign-in of whoever runs the tests.
    let environment = json!([
        { "name": "FAKE_ACP_HOME", "value": home, "sensitive": false }, { "name": "AGY_CLI_FORCE_FILE_TOKEN_STORAGE", "value": "1", "sensitive": false },
        { "name": "HOME", "value": home, "sensitive": false }, { "name": "USERPROFILE", "value": home, "sensitive": false },
    ]);
    let own = json!({ "driver": "antigravity", "enabled": true, "environment": environment, "config": { "binaryPath": common::fake("fake_acp.py") } });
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

/// A Google sign-in as `agy` keeps it.
fn google(email: &str, refresh: &str) -> String {
    json!({ "token": { "access_token": "a", "refresh_token": refresh }, "auth_method": "consumer", "id_token_email": email }).to_string()
}

async fn antigravity(ws: &mut Socket) -> Value {
    let refreshed = ok(ws, 5, "server.refreshProviders", json!({ "instanceId": "antigravity" })).await;
    valid("server.refreshProviders", &refreshed);
    refreshed["providers"].as_array().unwrap().iter().find(|provider| provider["instanceId"] == "antigravity").unwrap().clone()
}

/// The saved accounts, the one in use with a star.
fn accounts(provider: &Value) -> Vec<String> {
    provider["accounts"]["saved"].as_array().unwrap().iter().map(|account| format!("{}{}", account["email"].as_str().unwrap(), if account["active"] == true { "*" } else { "" })).collect()
}

fn account(provider: &Value, email: &str) -> Value {
    let found = provider["accounts"]["saved"].as_array().unwrap().iter().find(|account| account["email"] == email).unwrap();
    json!({ "instanceId": "antigravity", "accountId": found["id"] })
}

async fn add_account(ws: &mut Socket) {
    ok(ws, 6, "provider.auth.start", json!({ "instanceId": "antigravity" })).await;
    let mut answer = json!(null);
    for _ in 0..400 {
        // Refused while the sign-in goes on.
        answer = call(ws, 7, "provider.auth.selectAccount", json!({ "instanceId": "antigravity", "accountId": "none" })).await;
        if !answer.to_string().contains("Finish or cancel") {
            return;
        }
        tokio::time::sleep(std::time::Duration::from_millis(25)).await;
    }
    panic!("{answer}");
}

#[tokio::test]
async fn antigravity_goes_from_one_account_to_another() {
    let (Setup { mut ws, _server, _dir, root, .. }, home) = agent().await;
    let token = home.join(".gemini/antigravity-cli/antigravity-oauth-token");
    let next = root.join("next-login");
    std::fs::create_dir_all(token.parent().unwrap()).unwrap();
    std::fs::write(&token, google("a@x.test", "a1")).unwrap();
    std::fs::write(&next, google("b@x.test", "b1")).unwrap();
    let environment: Vec<Value> = [("FAKE_ACP_HOME", json!(home)), ("HOME", json!(home)), ("USERPROFILE", json!(home)), ("FAKE_ACP_NEXT", json!(next)), ("AGY_CLI_FORCE_FILE_TOKEN_STORAGE", json!("1"))]
        .into_iter().map(|(name, value)| json!({ "name": name, "value": value, "sensitive": false })).collect();
    let own = json!({ "driver": "antigravity", "enabled": true, "environment": environment, "config": { "binaryPath": common::fake("fake_acp.py") } });
    ok(&mut ws, 4, "server.updateSettings", json!({ "patch": { "providerInstances": { "antigravity": own } } })).await;
    let launch = |thread: &str, text: &str| json!({
        "commandId": thread, "projectId": "p1", "threadId": thread, "title": "T", "modelSelection": { "instanceId": "antigravity", "model": "antigravity-default" }, "runtimeMode": "full-access", "interactionMode": "default",
        "workspaceStrategy": { "type": "root" }, "initialMessage": { "messageId": format!("{thread}-m"), "text": text, "attachments": [] },
    });
    let stored = || std::fs::read_to_string(&token).unwrap();

    let found = antigravity(&mut ws).await;
    assert_eq!((&found["auth"]["email"], &found["accounts"]), (&json!("a@x.test"), &json!({ "saved": [], "canSave": true })));
    let this = json!({ "instanceId": "antigravity" });
    valid("provider.auth.saveAccount", &ok(&mut ws, 8, "provider.auth.saveAccount", this.clone()).await);
    let found = antigravity(&mut ws).await;
    assert_eq!((accounts(&found), &found["accounts"]["canSave"]), (vec!["a@x.test*".to_owned()], &json!(false)));

    // A turn that began on the first account saves its sign-in again after the second was added.
    ok(&mut ws, 20, "orchestration.launchThread", launch("old", "renew")).await;
    let held = until(&mut ws, "old", "holding", |p| last(p) == "holding").await;
    add_account(&mut ws).await;
    assert_eq!(accounts(&antigravity(&mut ws).await), ["a@x.test", "b@x.test*"]);
    assert_eq!(stored(), google("b@x.test", "b1"));
    ok(&mut ws, 25, "orchestration.dispatchCommand", json!({ "type": "run.interrupt", "commandId": "i", "threadId": "old", "runId": held["runs"][0]["id"] })).await;
    until(&mut ws, "old", "stopped", |p| run(p, 0) == "interrupted").await;
    // The next turn waits for the one before in its thread, and so for the account put back.
    ok(&mut ws, 20, "orchestration.launchThread", launch("new", "whoami")).await;
    assert_eq!(last(&until(&mut ws, "new", "answered", |p| run(p, 0) == "completed").await), "b@x.test");
    for _ in 0..200 {
        if stored() == google("b@x.test", "b1") {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(25)).await;
    }
    assert_eq!(stored(), google("b@x.test", "b1"));

    // Back to the first, which signed in anew outside Zerux meanwhile, then away from an unsaved one.
    let found = antigravity(&mut ws).await;
    valid("provider.auth.selectAccount", &ok(&mut ws, 9, "provider.auth.selectAccount", account(&found, "a@x.test")).await);
    std::fs::write(&token, google("a@x.test", "a2")).unwrap();
    assert_eq!(accounts(&antigravity(&mut ws).await), ["a@x.test*", "b@x.test"]);
    std::fs::write(&token, google("c@x.test", "c1")).unwrap();
    ok(&mut ws, 9, "provider.auth.selectAccount", account(&found, "a@x.test")).await;
    assert_eq!(stored(), google("a@x.test", "a2"));
    let found = antigravity(&mut ws).await;
    assert_eq!(accounts(&found), ["a@x.test*", "b@x.test", "c@x.test"]);

    // One that Google no longer takes leaves everything as it was.
    std::fs::write(&token, google("dead@x.test", "d1")).unwrap();
    ok(&mut ws, 8, "provider.auth.saveAccount", this.clone()).await;
    ok(&mut ws, 9, "provider.auth.selectAccount", account(&found, "b@x.test")).await;
    let found = antigravity(&mut ws).await;
    let refused = call(&mut ws, 9, "provider.auth.selectAccount", account(&found, "dead@x.test")).await;
    assert!(refused.to_string().contains("no longer accepts"), "{refused}");
    assert_eq!(stored(), google("b@x.test", "b1"));

    // Signing out keeps the saved account; removing the one in use does not sign out.
    ok(&mut ws, 10, "provider.auth.logout", this).await;
    let found = antigravity(&mut ws).await;
    assert_eq!((token.exists(), &found["auth"]["status"]), (false, &json!("unauthenticated")));
    ok(&mut ws, 9, "provider.auth.selectAccount", account(&found, "b@x.test")).await;
    ok(&mut ws, 11, "provider.auth.removeAccount", account(&found, "b@x.test")).await;
    let found = antigravity(&mut ws).await;
    assert_eq!((accounts(&found), &found["accounts"]["canSave"], &found["auth"]["email"]), (vec!["a@x.test".to_owned(), "c@x.test".into(), "dead@x.test".into()], &json!(true), &json!("b@x.test")));
    let kept = std::fs::read_dir(root.join("data/providers/antigravity")).unwrap().filter(|entry| entry.as_ref().unwrap().path().extension().is_some_and(|kind| kind == "login")).count();
    assert_eq!(kept, 3);
}

#[tokio::test]
async fn omp_signs_in_by_its_own_command_and_shows_its_plan() {
    let (Setup { mut ws, _server, _dir, .. }, home) = agent().await;
    let own = json!({
        "driver": "omp", "enabled": true, "environment": [{ "name": "FAKE_ACP_HOME", "value": home, "sensitive": false }],
        "config": { "binaryPath": common::fake("fake_acp.py") },
    });
    ok(&mut ws, 4, "server.updateSettings", json!({ "patch": { "providerInstances": { "omp": own } } })).await;
    let flow = ok(&mut ws, 6, "provider.auth.start", json!({ "instanceId": "omp" })).await;
    let mut tries = 0;
    loop {
        let respond = json!({ "instanceId": "omp", "flowId": flow["flowId"], "interactionId": "terminal", "response": { "type": "terminal", "data": "1234\r" } });
        if call(&mut ws, 7, "provider.auth.respond", respond).await["exit"]["_tag"] == "Success" {
            break;
        }
        tries += 1;
        assert!(tries < 100, "the terminal never opened");
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    }
    while !home.join("signed-in").exists() {
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    let refreshed = ok(&mut ws, 5, "server.refreshProviders", json!({ "instanceId": "omp" })).await;
    valid("server.refreshProviders", &refreshed);
    let omp = refreshed["providers"].as_array().unwrap().iter().find(|provider| provider["instanceId"] == "omp").unwrap();
    assert_eq!((&omp["status"], &omp["auth"]["status"]), (&json!("ready"), &json!("authenticated")), "{omp}");
    for model in omp["models"].as_array().unwrap() {
        assert_eq!(model["capabilities"]["optionDescriptors"][0]["id"], "effort", "each model has its own levels: {model}");
    }

    let launch = |thread: &str, text: &str, mode: &str, interaction: &str| json!({
        "commandId": thread, "projectId": "p1", "threadId": thread, "title": "T", "modelSelection": { "instanceId": "omp", "model": "big" }, "runtimeMode": mode, "interactionMode": interaction,
        "workspaceStrategy": { "type": "root" }, "initialMessage": { "messageId": format!("{thread}-m"), "text": text, "attachments": [] },
    });
    for (thread, mode, approval) in [("free", "full-access", "yolo"), ("asks", "approval-required", "always-ask")] {
        ok(&mut ws, 20, "orchestration.launchThread", launch(thread, "arguments", mode, "default")).await;
        let done = until(&mut ws, thread, "answered", |p| run(p, 0) == "completed").await;
        assert_eq!(last(&done), format!("acp --approval-mode {approval} default"));
    }

    ok(&mut ws, 20, "orchestration.launchThread", launch("plan", "propose", "full-access", "plan")).await;
    let done = until(&mut ws, "plan", "planned", |p| run(p, 0) == "completed").await;
    valid("orchestration.getThreadProjection", &done);
    assert_eq!((&item(&done, "proposed_plan")["markdown"], &item(&done, "command_execution")["status"]), (&json!("1. Do it"), &json!("completed")));
    assert!(asked(&done).is_none(), "the plan is not a question too");

    // With no other agent on, OMP writes the titles.
    let off = |driver: &str| json!({ "driver": driver, "enabled": false });
    ok(&mut ws, 4, "server.updateSettings", json!({ "patch": { "providerInstances": { "omp": own, "codex": off("codex"), "claudeAgent": off("claudeAgent") } } })).await;
    let mut titled = launch("titled", "hello", "full-access", "default");
    titled["generateTitle"] = json!(true);
    ok(&mut ws, 20, "orchestration.launchThread", titled).await;
    until(&mut ws, "titled", "titled", |p| p["thread"]["title"] == "title by @smol").await;
}

/// A gateway that takes the key "good" only: its address.
#[cfg(unix)]
async fn gateway() -> String {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = format!("http://{}/llm", listener.local_addr().unwrap());
    tokio::spawn(async move {
        while let Ok((mut stream, _)) = listener.accept().await {
            let mut asked = vec![0; 8192];
            let read = stream.read(&mut asked).await.unwrap_or(0);
            let asked = String::from_utf8_lossy(&asked[..read]).to_lowercase();
            let quota = r#"{"budget_source":"team_policy","used_percent":40,"window_seconds":14400,"daily_budget_source":"none","daily_used_percent":null}"#;
            let (status, body) = match asked.split(' ').nth(1) {
                _ if !asked.contains("bearer good") => ("401 Unauthorized", "{}"),
                Some("/llm/claude/v1/models") => ("200 OK", "{}"),
                Some("/llm/claude/v1/quota") => ("200 OK", quota),
                _ => ("404 Not Found", "{}"),
            };
            let _ = stream.write_all(format!("HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).as_bytes()).await;
        }
    });
    address
}

/// Signs OMP in to the gateway with `values`: the fields it asked for, and how the flow ended.
#[cfg(unix)]
async fn gateway_sign_in(ws: &mut Socket, values: Value) -> (Vec<String>, Value) {
    let flow = ok(ws, 6, "provider.auth.start", json!({ "instanceId": "omp", "methodId": "cloudgo" })).await;
    let mut asked = Vec::new();
    for _ in 0..400 {
        // An empty answer to a terminal changes nothing and tells how the flow stands.
        let (id, response) = if asked.is_empty() { ("gateway", json!({ "type": "browser", "action": "accept" })) } else { ("terminal", json!({ "type": "terminal", "data": "" })) };
        let now = call(ws, 7, "provider.auth.respond", json!({ "instanceId": "omp", "flowId": flow["flowId"], "interactionId": id, "response": response })).await;
        let now = &now["exit"]["value"];
        if now["interaction"]["type"] == "credentials" && asked.is_empty() {
            asked = now["interaction"]["fields"].as_array().unwrap().iter().map(|field| field["name"].as_str().unwrap().to_owned()).collect();
            ok(ws, 7, "provider.auth.respond", json!({ "instanceId": "omp", "flowId": flow["flowId"], "interactionId": "gateway", "response": { "type": "credentials", "values": values } })).await;
        }
        let ended = call(ws, 8, "provider.auth.cancel", json!({ "instanceId": "omp", "flowId": "none" })).await["exit"]["value"].clone();
        if matches!(ended["phase"].as_str(), Some("succeeded" | "failed")) {
            return (asked, ended);
        }
        tokio::time::sleep(std::time::Duration::from_millis(25)).await;
    }
    panic!("the sign-in never ended");
}

// The `ckit` it plays is a shell script.
#[cfg(unix)]
#[tokio::test]
async fn omp_signs_in_to_the_gateway_that_ckit_sets_up() {
    use std::os::unix::fs::PermissionsExt;
    let (Setup { mut ws, _server, _dir, root, .. }, home) = agent().await;
    let user = root.join("user");
    std::fs::create_dir_all(user.join(".local/bin")).unwrap();
    let ckit = user.join(".local/bin/ckit");
    let script = r#"#!/bin/sh
if [ -f "$HOME/broken" ]; then
  printf 'Updating\n\033[31mNo space left.\033[0m\r\n\n'
  exit 1
fi
echo "$*" >> "$HOME/ckit.log"
mkdir -p "$HOME/.omp/agent/extensions" "$HOME/.omp/agent/hooks/pre"
case "$*" in
  "harness global") touch "$HOME/.omp/agent/hooks/pre/ckit-recall.ts" ;;
  "harness gateway url "*) echo "const GATEWAY = \"$4\";" > "$HOME/.omp/agent/extensions/cloudgo-gateway.ts" ;;
esac
"#;
    std::fs::write(&ckit, script).unwrap();
    std::fs::set_permissions(&ckit, std::fs::Permissions::from_mode(0o755)).unwrap();
    let variable = |name: &str, value: &std::path::Path| json!({ "name": name, "value": value, "sensitive": false });
    let own = json!({
        "driver": "omp", "enabled": true, "environment": [variable("FAKE_ACP_HOME", &home), variable("HOME", &user)],
        "config": { "binaryPath": common::fake("fake_acp.py") },
    });
    ok(&mut ws, 4, "server.updateSettings", json!({ "patch": { "providerInstances": { "omp": own } } })).await;
    let address = gateway().await;

    let (asked, refused) = gateway_sign_in(&mut ws, json!({ "address": address, "key": "bad" })).await;
    assert_eq!(asked, ["address", "key", "vpn"]);
    assert_eq!((&refused["phase"], &refused["message"]), (&json!("failed"), &json!("The gateway rejected this key. Check it and try again.")));
    assert!(!user.join("ckit.log").exists(), "nothing is set up with a key that does not work");

    std::fs::write(user.join("broken"), "").unwrap();
    let (_, stopped) = gateway_sign_in(&mut ws, json!({ "address": address, "key": "good" })).await;
    assert_eq!((&stopped["phase"], &stopped["message"]), (&json!("failed"), &json!("The agent's sign-in command did not finish: No space left.")));
    std::fs::remove_file(user.join("broken")).unwrap();

    let (_, done) = gateway_sign_in(&mut ws, json!({ "address": format!("{address}/"), "key": "good" })).await;
    assert_eq!(done["phase"], "succeeded", "{done}");
    assert_eq!(std::fs::read_to_string(user.join("ckit.log")).unwrap(), format!("up\nsetup --no-profile\nharness global\nharness gateway url {address}\n"));
    let keys: Value = serde_json::from_slice(&std::fs::read(home.join("signed-in")).unwrap()).unwrap();
    assert_eq!(keys, json!({ "cloudgo-cc": "good", "cloudgo-cx": "good" }));
    let refreshed = ok(&mut ws, 5, "server.refreshProviders", json!({ "instanceId": "omp" })).await;
    valid("server.refreshProviders", &refreshed);
    let omp = refreshed["providers"].as_array().unwrap().iter().find(|provider| provider["instanceId"] == "omp").unwrap();
    assert_eq!(omp["subProviders"], json!([{ "name": "CloudGO (Claude)" }, { "name": "CloudGO (Codex)" }]));
    assert_eq!(omp["usageLimits"]["windows"], json!([{ "id": "cloudgo_window", "kind": "session", "label": "CloudGO 4h", "usedPercent": 40.0, "providerIds": ["cloudgo-cc", "cloudgo-cx"] }]));

    // The address is known now, and OMP is set up: only ckit is brought up to date.
    let (asked, done) = gateway_sign_in(&mut ws, json!({ "key": "good" })).await;
    assert_eq!((asked, &done["phase"]), (vec!["key".to_owned(), "vpn".to_owned()], &json!("succeeded")));
    assert!(std::fs::read_to_string(user.join("ckit.log")).unwrap().ends_with("up\n"));

    // A VPN key that is none is refused before anything is kept.
    let (_, refused) = gateway_sign_in(&mut ws, json!({ "key": "good", "vpn": "ss://nope" })).await;
    let key = root.join("data/providers/cloudgo-vpn-key");
    assert_eq!((&refused["phase"], key.exists()), (&json!("failed"), false), "{refused}");

    // With one, OMP is sent to the gateway through Zerux.
    std::fs::write(user.join(".omp/agent/extensions/cloudgo-gateway.ts"), "const GATEWAY = \"https://gateway.test/llm\";\n").unwrap();
    std::fs::write(&key, "ss://Y2hhY2hhMjAtaWV0Zi1wb2x5MTMwNTp4@127.0.0.1:9").unwrap();
    ok(&mut ws, 20, "orchestration.launchThread", json!({
        "commandId": "routed", "projectId": "p1", "threadId": "routed", "title": "T", "modelSelection": { "instanceId": "omp", "model": "big" }, "runtimeMode": "full-access", "interactionMode": "default",
        "workspaceStrategy": { "type": "root" }, "initialMessage": { "messageId": "routed-m", "text": "arguments", "attachments": [] },
    })).await;
    let done = until(&mut ws, "routed", "answered", |p| run(p, 0) == "completed").await;
    let extension = root.join("data/providers/cloudgo-vpn.ts");
    let given = last(&done).strip_prefix("acp --extension ").and_then(|given| given.strip_suffix(" --approval-mode yolo default")).map(std::path::PathBuf::from);
    assert_eq!(given.and_then(|given| given.canonicalize().ok()), Some(extension), "{done}");
}
