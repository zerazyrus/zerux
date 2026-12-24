//! Pages of MCP tools in a thread: kept with the tool row, served to the frame, and answered.

mod common;

use common::*;
use serde_json::{Value, json};

async fn ready(instance: &str) -> Setup {
    let mut setup = setup().await;
    let codex = json!({ "driver": "codex", "config": { "binaryPath": concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fake_codex.py") } });
    let claude = json!({ "driver": "claudeAgent", "config": { "binaryPath": concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fake_claude.py") } });
    ok(&mut setup.ws, 18, "server.updateSettings", json!({ "patch": { "providerInstances": { "codex": codex, "claudeAgent": claude } } })).await;
    let create = json!({
        "type": "thread.create", "commandId": "t", "threadId": "t1", "projectId": "p1", "title": "T", "modelSelection": { "instanceId": instance, "model": "default" },
        "runtimeMode": "full-access", "interactionMode": "default", "branch": null, "worktreePath": null,
    });
    ok(&mut setup.ws, 19, "orchestration.dispatchCommand", create).await;
    setup
}

/// Sends `text`; the thread once run `at` ended, and its last answer.
async fn say(ws: &mut Socket, at: usize, text: &str) -> (Value, String) {
    let message = json!({
        "type": "message.dispatch", "commandId": format!("c{at}"), "threadId": "t1", "messageId": format!("m{at}"), "text": text, "attachments": [],
        "dispatchMode": { "type": "start_immediately" }, "createdBy": "user",
    });
    ok(ws, 20, "orchestration.dispatchCommand", message).await;
    let done = until(ws, "t1", text, |p| run(p, at) == "completed").await;
    let answer = done["turnItems"].as_array().unwrap().iter().rfind(|item| item["type"] == "assistant_message").unwrap()["text"].as_str().unwrap().to_owned();
    (done, answer)
}

fn with(base: &Value, more: Value) -> Value {
    let mut all = base.clone();
    all.as_object_mut().unwrap().extend(more.as_object().unwrap().clone());
    all
}

/// The app of a thread whose agent showed one, asked what a page asks.
async fn shows_and_answers(setup: &mut Setup) -> Value {
    let ws = &mut setup.ws;
    let (done, _) = say(ws, 0, "app").await;
    let row = done["turnItems"].as_array().unwrap().iter().find(|item| item["type"] == "dynamic_tool").unwrap();
    let app = &row["output"]["zeruxMcpApp"];
    assert_eq!((&app["server"], &app["tool"], &app["csp"]), (&json!("shop"), &json!("cart"), &json!({ "connectDomains": ["https://api.shop.com"] })), "{row}");
    assert_eq!(row["output"]["result"]["structuredContent"], json!({ "items": 2 }));

    // The frame gets the page with its proof, a script the page alone.
    let resource = json!({ "_tag": "attachment", "attachmentId": app["attachmentId"], "mimeType": "text/html", "disposition": "inline", "renderIntent": "mcp-app", "mcpAppDocumentId": "0b0f7a52-52a5-4a5b-9d6c-6a2f7a4a3b11" });
    let url = ok(ws, 30, "assets.createUrl", json!({ "resource": resource })).await;
    let proof = url["mcpAppDocumentProof"].as_str().unwrap();
    let get = reqwest::Client::new().get(format!("http://127.0.0.1:{}{}", setup._server.port, url["relativeUrl"].as_str().unwrap()));
    let framed = get.try_clone().unwrap().header("sec-fetch-mode", "navigate").header("sec-fetch-dest", "iframe").send().await.unwrap();
    assert_eq!((framed.status().as_u16(), framed.headers()["cache-control"].to_str().unwrap()), (200, "private, no-store"));
    let framed = framed.text().await.unwrap();
    assert!(framed.contains(proof) && framed.contains("connect-src https://api.shop.com;") && framed.ends_with("<h1>Cart</h1>"), "{framed}");
    let read = get.header("sec-fetch-mode", "cors").header("sec-fetch-dest", "empty").send().await.unwrap().text().await.unwrap();
    assert!(!read.contains(proof) && read.ends_with("<h1>Cart</h1>"), "{read}");

    let target = json!({ "threadId": "t1", "itemId": row["id"] });
    let info = ok(ws, 31, "mcpApps.toolInfo", with(&target, json!({ "name": "cart" }))).await;
    assert_eq!((&info["callable"], &info["readOnly"]), (&json!(true), &json!(true)), "{info}");
    let called = ok(ws, 32, "mcpApps.callTool", with(&target, json!({ "name": "cart", "arguments": { "n": 1 } }))).await;
    assert_eq!(called["content"], json!([{ "type": "text", "text": "cart {\"n\": 1}" }]));
    let read = ok(ws, 33, "mcpApps.readResource", with(&target, json!({ "uri": "ui://cart" }))).await;
    assert_eq!(read["contents"][0]["text"], "<h1>Cart</h1>");

    let answer = row["id"].as_str().unwrap().to_owned() + "x";
    for (request, reason) in [(with(&target, json!({ "name": "secret", "arguments": {} })), "tool-not-callable"), (json!({ "threadId": "t1", "itemId": answer, "name": "cart", "arguments": {} }), "not-an-app")] {
        let refused = call(ws, 34, "mcpApps.callTool", request).await;
        assert!(refused.to_string().contains(reason), "{refused}");
    }
    with(&target, json!({ "conversationThreadId": "t1" }))
}

fn note(text: &str) -> Value {
    json!({ "content": [{ "type": "text", "text": text }] })
}

#[tokio::test]
async fn a_codex_tool_shows_its_page() {
    let mut setup = ready("codex").await;
    let target = shows_and_answers(&mut setup).await;
    let ws = &mut setup.ws;
    ok(ws, 40, "mcpApps.updateModelContext", with(&target, note("3 left"))).await;
    // Codex keeps the set it was given, so each turn has all of it.
    for at in 1..3 {
        let (_, told) = say(ws, at, "notes").await;
        assert!(told.contains(r#""kind": "untrusted", "value": "3 left""#), "{told}");
    }
    ok(ws, 41, "mcpApps.updateModelContext", target.clone()).await;
    let (_, told) = say(ws, 3, "notes").await;
    assert!(told.contains("Codex: {} @"), "{told}");
    let image = call(ws, 42, "mcpApps.updateModelContext", with(&target, json!({ "content": [{ "type": "image" }] }))).await;
    assert!(image.to_string().contains("unsupported-content"), "{image}");
    let large = call(ws, 43, "mcpApps.updateModelContext", with(&target, note(&"x".repeat(17_000)))).await;
    assert!(large.to_string().contains("request-failed"), "{large}");
}

#[tokio::test]
async fn a_claude_tool_shows_its_page() {
    let mut setup = ready("claudeAgent").await;
    let target = shows_and_answers(&mut setup).await;
    let ws = &mut setup.ws;
    ok(ws, 40, "mcpApps.updateModelContext", with(&target, note("3 left"))).await;
    let (_, told) = say(ws, 1, "one").await;
    assert!(told.contains(">3 left</external_mcp_app_") && told.contains(">one @"), "{told}");
    // Told once, until the app changes it.
    let (_, quiet) = say(ws, 2, "two").await;
    assert!(quiet.starts_with("Claude: two @"), "{quiet}");
    ok(ws, 41, "mcpApps.updateModelContext", with(&target, note("2 left"))).await;
    let (_, told) = say(ws, 3, "three").await;
    assert!(told.contains(">2 left<"), "{told}");
}
