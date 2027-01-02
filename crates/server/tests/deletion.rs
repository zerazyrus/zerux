//! What deleting a thread removes, and what a fork still keeps.

mod common;

use std::path::Path;
use std::time::Duration;

use common::*;
use futures_util::SinkExt;
use serde_json::{Value, json};
use tokio_tungstenite::tungstenite::Message;

async fn launch(ws: &mut Socket, thread: &str, attachments: Value) {
    ok(ws, 10, "orchestration.launchThread", json!({
        "commandId": format!("l-{thread}"), "projectId": "p1", "threadId": thread, "title": format!("{thread} secret title"), "modelSelection": { "instanceId": "claudeAgent", "model": "default" },
        "runtimeMode": "full-access", "interactionMode": "default", "workspaceStrategy": { "type": "root" },
        "initialMessage": { "messageId": format!("{thread}-m1"), "text": format!("{thread} secret"), "attachments": attachments },
    })).await;
    until(ws, thread, "a finished run", |p| run(p, 0) == "completed").await;
}

async fn fork(ws: &mut Socket, source: &str, target: &str, side_chat: bool) {
    let p = until(ws, source, "the source", |_| true).await;
    let mut command = json!({
        "type": "thread.fork", "commandId": format!("f-{target}"), "sourceThreadId": source, "targetThreadId": target,
        "sourcePoint": { "type": "run", "runId": p["runs"][0]["id"] }, "createdBy": "user", "creationSource": "web",
    });
    if side_chat {
        command["sideChat"] = json!(true);
    }
    ok(ws, 11, "orchestration.dispatchCommand", command).await;
}

async fn delete(ws: &mut Socket, thread: &str) {
    ok(ws, 12, "orchestration.dispatchCommand", json!({ "type": "thread.delete", "commandId": format!("d-{thread}"), "threadId": thread })).await;
}

fn db(data: &Path) -> rusqlite::Connection {
    let conn = rusqlite::Connection::open(data.join("zerux.sqlite")).unwrap();
    conn.busy_timeout(Duration::from_secs(5)).unwrap();
    conn
}

fn is_purged(data: &Path, thread: &str) -> bool {
    db(data).query_row("SELECT purged FROM threads WHERE thread_id = ?1", [thread], |row| row.get(0)).unwrap()
}

/// Everything the database says about the thread.
fn stored(data: &Path, thread: &str) -> String {
    let conn = db(data);
    let all = |sql: &str| -> Vec<String> { conn.prepare(sql).unwrap().query_map([thread], |row| row.get(0)).unwrap().map(Result::unwrap).collect() };
    let mut rows = all("SELECT projection_json || shell_json FROM threads WHERE thread_id = ?1");
    rows.extend(all("SELECT event_json FROM thread_events WHERE thread_id = ?1"));
    rows.extend(all("SELECT text FROM message_texts WHERE thread_id = ?1"));
    rows.join("\n")
}

async fn purged(data: &Path, thread: &str) {
    for _ in 0..200 {
        if is_purged(data, thread) {
            let left = stored(data, thread);
            assert!(!left.contains("secret") && left.contains("Deleted thread"), "{left}");
            return;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    panic!("{thread} still holds its conversation");
}

fn files(dir: &Path) -> Vec<String> {
    std::fs::read_dir(dir).map(|entries| entries.map(|e| e.unwrap().file_name().into_string().unwrap()).collect()).unwrap_or_default()
}

#[tokio::test]
async fn a_deleted_threads_conversation_files_and_side_chats_are_removed() {
    let Setup { mut ws, repo, root, _server, _dir } = setup().await;
    let data = root.join("data");
    let body = b"\x89PNG\r\n\x1a\nsecret";
    let upload = ok(&mut ws, 3, "attachments.createUploadUrl", json!({ "name": "dot.png", "mimeType": "image/png", "sizeBytes": body.len() })).await;
    let url = format!("http://127.0.0.1:{}{}", _server.port, upload["relativeUrl"].as_str().unwrap());
    assert_eq!(reqwest::Client::new().post(&url).body(&body[..]).send().await.unwrap().status(), 204);
    let file = json!({ "type": "image", "id": upload["attachmentId"], "name": "dot.png", "mimeType": "image/png", "sizeBytes": body.len() });
    launch(&mut ws, "t", json!([file])).await;
    fork(&mut ws, "t", "side", true).await;
    assert!(stored(&data, "side").contains("secret"));
    // The upload itself stays for a retry until the sweep takes it.
    let attached = || files(&data.join("attachments")).iter().filter(|name| !name.starts_with("pending")).count();
    assert!(attached() > 0);

    // One terminal still open, one closed with its history kept.
    for id in ["open", "closed"] {
        ok(&mut ws, 4, "terminal.open", json!({ "threadId": "t", "terminalId": id, "cwd": repo, "cols": 80, "rows": 24 })).await;
        ok(&mut ws, 5, "terminal.write", json!({ "threadId": "t", "terminalId": id, "data": "echo secret\r" })).await;
    }
    tokio::time::sleep(Duration::from_millis(500)).await;
    ok(&mut ws, 6, "terminal.close", json!({ "threadId": "t", "terminalId": "closed" })).await;
    let logs = || files(&data.join("terminals")).into_iter().filter(|name| name.starts_with("t%00")).count();
    assert!(logs() > 0, "{:?}", files(&data));

    delete(&mut ws, "t").await;
    purged(&data, "t").await;
    purged(&data, "side").await;
    for _ in 0..80 {
        if logs() == 0 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    assert_eq!((logs(), attached()), (0, 0));
    let left = ok(&mut ws, 13, "orchestration.getThreadProjection", json!({ "threadId": "t" })).await;
    assert_eq!((&left["thread"]["title"], &left["messages"]), (&json!("Deleted thread"), &json!([])));

    // A client that was away still learns of it.
    let mut watcher = connect(&_server, "").await;
    let request = json!({ "_tag": "Request", "id": 1, "tag": "orchestration.subscribeThread", "payload": { "threadId": "t", "afterSequence": 0 }, "headers": [] });
    watcher.send(Message::Text(request.to_string().into())).await.unwrap();
    read_thread(&mut watcher, |item| item["event"]["type"] == "thread.deleted").await;
}

#[tokio::test]
async fn a_source_keeps_its_conversation_until_its_last_fork_is_deleted() {
    let Setup { mut ws, root, _server, _dir, .. } = setup().await;
    let data = root.join("data");
    launch(&mut ws, "a", json!([])).await;
    fork(&mut ws, "a", "b", false).await;
    ok(&mut ws, 14, "orchestration.dispatchCommand", json!({
        "type": "message.dispatch", "commandId": "b-m", "threadId": "b", "messageId": "b-m1", "text": "b secret", "attachments": [], "dispatchMode": { "type": "start_immediately" },
        "modelSelection": { "instanceId": "claudeAgent", "model": "default" }, "createdBy": "user", "creationSource": "web",
    })).await;
    until(&mut ws, "b", "the fork's answer", |p| run(p, 0) == "completed").await;
    fork(&mut ws, "b", "c", false).await;

    delete(&mut ws, "a").await;
    delete(&mut ws, "b").await;
    // Another thread's deletion shows the work above had time to run.
    launch(&mut ws, "other", json!([])).await;
    delete(&mut ws, "other").await;
    purged(&data, "other").await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(!is_purged(&data, "a") && !is_purged(&data, "b"));
    assert!(stored(&data, "a").contains("a secret"));

    delete(&mut ws, "c").await;
    for thread in ["a", "b", "c"] {
        purged(&data, thread).await;
    }
}

#[tokio::test]
async fn a_start_finishes_earlier_deletions() {
    let Setup { mut ws, root, _server, _dir, .. } = setup().await;
    let data = root.join("data");
    launch(&mut ws, "old", json!([])).await;
    launch(&mut ws, "kept", json!([])).await;
    fork(&mut ws, "old", "side", true).await;
    drop(ws);
    drop(_server);
    // As a version that only hid the thread left it.
    let at = "2026-01-01T00:00:00.000Z";
    db(&data)
        .execute(
            "UPDATE threads SET deleted = 1, projection_json = json_set(projection_json, '$.thread.deletedAt', ?1), shell_json = json_set(shell_json, '$.deletedAt', ?1) WHERE thread_id = 'old'",
            [at],
        )
        .unwrap();

    let _server = zerux_server::start(zerux_server::Options {
        ui_dir: root.join("ui"),
        data_dir: data.clone(),
        cwd: root.clone(),
        tools_dir: None,
        downloads_url: Some("http://127.0.0.1:9".into()),
        echo: true,
        tailscale: None, ssh: None, speech_worker: None,
    })
    .await
    .unwrap();
    purged(&data, "old").await;
    purged(&data, "side").await;
    assert!(!is_purged(&data, "kept") && stored(&data, "kept").contains("kept secret"));
}
