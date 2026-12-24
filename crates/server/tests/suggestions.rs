//! After a turn the composer offers what the user may say next, as the agent guesses it.

mod common;

use common::{Setup, Socket, ok, setup, until};
use futures_util::SinkExt;
use serde_json::{Value, json};
use tokio_tungstenite::tungstenite::Message;

async fn launch(ws: &mut Socket, thread: &str, instance: &str, model: &str) {
    let launch = json!({
        "commandId": format!("l-{thread}"), "projectId": "p1", "threadId": thread, "title": "Hi", "modelSelection": { "instanceId": instance, "model": model },
        "runtimeMode": "full-access", "interactionMode": "default", "workspaceStrategy": { "type": "root" },
        "initialMessage": { "messageId": format!("m-{thread}"), "text": "hello", "attachments": [] },
    });
    ok(ws, 10, "orchestration.launchThread", launch).await;
}

/// The first offer for the thread, over a connection of its own.
async fn offered(server: &zerux_server::Server, thread: &str) -> Value {
    use zerux_protocol::schema::{Part, check};
    const TAG: &str = "orchestration.subscribePromptSuggestion";
    let mut ws = common::connect(server, "").await;
    let mut reply = common::call(&mut ws, 1, TAG, json!({ "threadId": thread })).await;
    loop {
        for value in reply["values"].as_array().unwrap_or_else(|| panic!("{reply}")) {
            assert_eq!(check(TAG, Part::Success, value), Vec::<String>::new(), "{value}");
            if !value.is_null() {
                return value.clone();
            }
        }
        ws.send(Message::Text(json!({ "_tag": "Ack", "requestId": reply["requestId"] }).to_string().into())).await.unwrap();
        reply = common::next_json(&mut ws).await;
    }
}

async fn with_codex() -> Setup {
    let mut s = setup().await;
    let of = |driver: &str, file: &str| json!({ "driver": driver, "config": { "binaryPath": format!("{}/tests/{file}", env!("CARGO_MANIFEST_DIR")) } });
    let patch = json!({ "providerInstances": { "claudeAgent": of("claudeAgent", "fake_claude.py"), "codex": of("codex", "fake_codex.py") } });
    ok(&mut s.ws, 3, "server.updateSettings", json!({ "patch": patch })).await;
    s
}

#[tokio::test]
async fn claude_and_codex_guess_the_next_message() {
    let mut s = with_codex().await;
    for (thread, instance, model, text) in [("t1", "claudeAgent", "haiku", "Now the tests"), ("t2", "codex", "fake-1", "And after hello?")] {
        launch(&mut s.ws, thread, instance, model).await;
        let offer = offered(&s._server, thread).await;
        let done = until(&mut s.ws, thread, "the run is done", |t| t["runs"][0]["status"] == "completed").await;
        assert_eq!(offer, json!({ "runId": done["runs"][0]["id"], "text": text }), "{instance}");
    }
}

#[tokio::test]
async fn nothing_is_guessed_when_switched_off() {
    let mut s = with_codex().await;
    ok(&mut s.ws, 4, "server.updateSettings", json!({ "patch": { "promptSuggestionsEnabled": false } })).await;
    for (thread, instance, model) in [("t1", "claudeAgent", "haiku"), ("t2", "codex", "fake-1")] {
        launch(&mut s.ws, thread, instance, model).await;
        until(&mut s.ws, thread, "the run is done", |t| t["runs"][0]["status"] == "completed").await;
        let waited = tokio::time::timeout(std::time::Duration::from_millis(900), offered(&s._server, thread)).await;
        assert!(waited.is_err(), "{instance}: {waited:?}");
    }
}
