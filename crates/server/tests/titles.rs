//! Texts a model writes for the UI: thread titles from an agent, and from a model API the user
//! added.

mod common;

use common::*;
use futures_util::SinkExt;
use serde_json::{Value, json};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio_tungstenite::tungstenite::Message;

/// An API like OpenAI's that takes only the key `k1`, on a port of its own.
async fn fake_api() -> String {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}/v1", listener.local_addr().unwrap());
    tokio::spawn(async move {
        while let Ok((mut socket, _)) = listener.accept().await {
            tokio::spawn(async move {
                let mut request = Vec::new();
                let mut buffer = [0; 4096];
                // The body is not needed beyond having arrived.
                loop {
                    let read = socket.read(&mut buffer).await.unwrap_or(0);
                    request.extend_from_slice(&buffer[..read]);
                    let text = String::from_utf8_lossy(&request).to_lowercase();
                    let length = text.split("content-length: ").nth(1).and_then(|rest| rest.split("\r\n").next()?.parse::<usize>().ok()).unwrap_or(0);
                    if read == 0 || text.split_once("\r\n\r\n").is_some_and(|(_, body)| body.len() >= length) {
                        break;
                    }
                }
                let text = String::from_utf8_lossy(&request).into_owned();
                let (status, body) = if !text.to_lowercase().contains("authorization: bearer k1") {
                    ("401 Unauthorized", json!({ "error": { "message": "bad key" } }))
                } else if text.starts_with("GET /v1/models ") {
                    ("200 OK", json!({ "data": [{ "id": "big" }, { "id": "small-mini", "name": "Small" }] }))
                } else {
                    ("200 OK", json!({ "choices": [{ "message": { "content": "```json\n{\"title\": \"From the API\"}\n```" }, "finish_reason": "stop" }] }))
                };
                let body = body.to_string();
                let _ = socket.write_all(format!("HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).as_bytes()).await;
            });
        }
    });
    base
}

fn titled(title: &str) -> impl Fn(&Value) -> bool {
    move |item| item["event"]["type"] == "thread.metadata-updated" && item["event"]["payload"]["title"] == title && item["event"]["payload"]["titleRegeneration"].is_null()
}

#[tokio::test]
async fn a_thread_is_titled_by_an_agent_then_by_a_model_api() {
    let dir = tempfile::tempdir().unwrap();
    let root = dunce::canonicalize(dir.path()).unwrap();
    let (ui, data, project) = (root.join("ui"), root.join("data"), root.join("project"));
    for folder in [&ui, &data, &project] {
        std::fs::create_dir_all(folder).unwrap();
    }
    std::fs::write(ui.join("index.html"), "<!doctype html>").unwrap();
    let fake = common::fake("fake_claude.py");
    let settings = json!({
        "providerInstances": { "claudeAgent": { "driver": "claudeAgent", "config": { "binaryPath": fake } } },
        "textGenerationModelSelection": { "instanceId": "claudeAgent", "model": "haiku" },
    });
    std::fs::write(data.join("settings.json"), settings.to_string()).unwrap();
    let server = zerux_server::start(zerux_server::Options { ui_dir: ui, data_dir: data.clone(), cwd: root.clone(), tools_dir: None, downloads_url: Some("http://127.0.0.1:9".into()), echo: true, tailscale: None, ssh: None, speech_worker: None }).await.unwrap();
    let mut ws = connect(&server, "").await;
    ok(&mut ws, 1, "projects.mutate", json!({ "type": "project.create", "commandId": "p", "projectId": "p1", "title": "Demo", "workspaceRoot": project })).await;

    let mut watcher = connect(&server, "").await;
    watcher.send(Message::text(json!({ "_tag": "Request", "id": 1, "tag": "orchestration.subscribeThread", "payload": { "threadId": "t1", "afterSequence": 0 }, "headers": [] }).to_string())).await.unwrap();
    ok(&mut ws, 2, "orchestration.launchThread", json!({
        "commandId": "l1", "projectId": "p1", "threadId": "t1", "title": "Sửa lỗi", "generateTitle": true, "modelSelection": { "instanceId": "echo", "model": "echo" },
        "runtimeMode": "full-access", "interactionMode": "default", "workspaceStrategy": { "type": "root" },
        "initialMessage": { "messageId": "m1", "text": "Sửa lỗi đăng nhập", "attachments": [] },
    })).await;
    let seen = read_thread(&mut watcher, titled("written title.")).await;
    assert!(seen.iter().any(|item| item["event"]["payload"]["title"] == "Sửa lỗi" && item["event"]["payload"]["titleRegeneration"]["requestId"] == "l1"), "{seen:?}");
    let prompt = std::fs::read_to_string(root.join("writer-prompt.txt")).unwrap();
    assert!(prompt.contains("User message:\nSửa lỗi đăng nhập") && prompt.contains("(\"Demo\")") && !prompt.contains("{AVOID}"), "{prompt}");

    // A model API: its key never comes back to the UI, and is not in the settings file.
    let base = fake_api().await;
    let config = |key: &str| json!({ "kind": "openaiCompatible", "label": "Cheap", "baseUrl": base, "apiKey": key });
    let refused = call(&mut ws, 3, "server.listTextGeneratorModels", json!({ "id": "cheap", "config": config("no") })).await;
    assert!(refused.to_string().contains("Cheap rejected the API key: bad key"), "{refused}");
    let tested = ok(&mut ws, 4, "server.listTextGeneratorModels", json!({ "id": "cheap", "config": config("k1"), "test": true })).await;
    assert_eq!(tested["testedModel"], "small-mini");
    let saved = ok(&mut ws, 5, "server.updateSettings", json!({ "patch": { "textGenerators": { "cheap": config("k1") }, "textGenerationModelSelection": { "instanceId": "cheap", "model": "big" } } })).await;
    assert!(!saved.to_string().contains("k1\"") && !std::fs::read_to_string(data.join("settings.json")).unwrap().contains("k1\""), "{saved}");

    // The user asks again; the outcome is kept for them to see.
    ok(&mut ws, 6, "orchestration.dispatchCommand", json!({ "type": "thread.metadata.update", "commandId": "again", "threadId": "t1", "regenerateTitle": true })).await;
    let seen = read_thread(&mut watcher, titled("From the API")).await;
    let last = &seen.last().unwrap()["event"]["payload"]["lastTitleRegeneration"];
    assert_eq!((last["status"].as_str(), last["requestId"].as_str()), (Some("renamed"), Some("again")));

    // A name the user chose stays.
    ok(&mut ws, 7, "orchestration.dispatchCommand", json!({ "type": "thread.metadata.update", "commandId": "mine", "threadId": "t1", "title": "Mine" })).await;
    let seen = read_thread(&mut watcher, titled("Mine")).await;
    assert_eq!(seen.last().unwrap()["event"]["payload"]["titleRenamed"], true);
}
