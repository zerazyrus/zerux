//! Files attached to messages, from the upload to the agent, and finding text in threads.

mod common;

use common::*;
use serde_json::{Value, json};
use std::time::Duration;
use zerux_protocol::schema::{Part, check};

const PNG: &[u8] = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR\0\0\0\x01\0\0\0\x01\x08\x06\0\0\0\x1f\x15\xc4\x89\0\0\0\rIDATx\x9cc\xf8\xcf\xc0\xf0\x1f\0\x05\0\x01\xff\x89\x99=\x1d\0\0\0\0IEND\xaeB`\x82";

#[tokio::test]
async fn an_attached_image_reaches_the_agent_and_its_text_is_found() {
    let (server, dir) = start().await;
    let project = dir.path().canonicalize().unwrap().join("project");
    std::fs::create_dir_all(&project).unwrap();
    let mut ws = connect(&server, "").await;
    let agents = json!({ "claudeAgent": { "driver": "claudeAgent", "config": { "binaryPath": format!("{}/tests/fake_claude.py", env!("CARGO_MANIFEST_DIR")) } } });
    ok(&mut ws, 1, "server.updateSettings", json!({ "patch": { "providerInstances": agents } })).await;
    ok(&mut ws, 2, "projects.mutate", json!({ "type": "project.create", "commandId": "p", "projectId": "p1", "title": "Demo", "workspaceRoot": project })).await;

    let base = format!("http://127.0.0.1:{}", server.port);
    let http = reqwest::Client::new();
    let upload = ok(&mut ws, 3, "attachments.createUploadUrl", json!({ "name": "dot.png", "mimeType": "image/png", "sizeBytes": PNG.len() })).await;
    let url = format!("{base}{}", upload["relativeUrl"].as_str().unwrap());
    assert_eq!(http.post(&url).body(&PNG[1..]).send().await.unwrap().status(), 400);
    assert_eq!(http.post(&url).body(PNG).send().await.unwrap().status(), 204);
    assert_eq!(http.post(format!("{url}x")).body(PNG).send().await.unwrap().status(), 404);

    let image = json!({ "type": "image", "id": upload["attachmentId"], "name": "dot.png", "mimeType": "image/png", "sizeBytes": PNG.len() });
    let launch = json!({
        "commandId": "l", "projectId": "p1", "threadId": "t", "title": "T", "modelSelection": { "instanceId": "claudeAgent", "model": "default" }, "runtimeMode": "full-access",
        "interactionMode": "default", "workspaceStrategy": { "type": "root" }, "initialMessage": { "messageId": "m1", "text": "Sửa **lỗi** ở đây, lỗi nặng", "attachments": [image] },
    });
    assert_eq!(check("orchestration.launchThread", Part::Payload, &launch), Vec::<String>::new());
    ok(&mut ws, 4, "orchestration.launchThread", launch).await;
    let mut projection = Value::Null;
    for _ in 0..200 {
        projection = ok(&mut ws, 5, "orchestration.getThreadProjection", json!({ "threadId": "t" })).await;
        if projection["runs"][0]["status"] == "completed" {
            break;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    let texts: Vec<&str> = projection["messages"].as_array().unwrap().iter().filter_map(|m| m["text"].as_str()).collect();
    assert!(texts.iter().any(|text| text.starts_with("Claude: 1 image: Sửa **lỗi**")), "{texts:?}");

    // The sent copy is served, and only under a signed URL.
    let sent = projection["messages"].as_array().unwrap().iter().find(|m| m["id"] == "m1").unwrap()["attachments"][0]["id"].clone();
    let asset = ok(&mut ws, 6, "assets.createUrl", json!({ "resource": { "_tag": "attachment", "attachmentId": sent } })).await;
    let path = asset["relativeUrl"].as_str().unwrap();
    assert_eq!(http.get(format!("{base}{path}")).send().await.unwrap().bytes().await.unwrap(), PNG);
    let forged = path.replacen("/api/assets/", "/api/assets/x", 1);
    assert_eq!(http.get(format!("{base}{forged}")).send().await.unwrap().status(), 404);

    // Search ignores accents; find counts what is shown.
    let found = ok(&mut ws, 7, "orchestration.searchThreads", json!({ "query": "loi nang" })).await;
    let found = found["matches"].as_array().unwrap();
    assert_eq!((found.len(), &found[0]["threadId"], &found[0]["hits"]), (1, &json!("t"), &json!(2)), "{found:?}");
    assert!(ok(&mut ws, 8, "orchestration.searchThreads", json!({ "query": "zebra" })).await["matches"].as_array().unwrap().is_empty());
    let hit = ok(&mut ws, 9, "orchestration.searchThread", json!({ "threadId": "t", "query": "lỗi ở" })).await;
    assert_eq!((&hit["totalMatches"], &hit["match"]["entryId"]), (&json!(2), &json!("m1")), "{hit}");
}
