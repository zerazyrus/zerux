//! `/goal` and `/compact`, which the agents carry out in turns of their own.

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

fn message(id: &str, text: &str) -> Value {
    json!({
        "type": "message.dispatch", "commandId": id, "threadId": "t1", "messageId": format!("m-{id}"), "text": text, "attachments": [],
        "dispatchMode": { "type": "start_immediately" }, "createdBy": "user",
    })
}

async fn send(ws: &mut Socket, id: &str, text: &str) {
    ok(ws, 20, "orchestration.dispatchCommand", message(id, text)).await;
}

fn goal(thread: &Value) -> &Value {
    &thread["providerThreads"][0]["goal"]
}

fn said(thread: &Value) -> Vec<&str> {
    thread["turnItems"].as_array().unwrap().iter().filter(|item| item["type"] == "assistant_message").filter_map(|item| item["text"].as_str()).collect()
}

fn ended(thread: &Value, run_at: usize) -> bool {
    matches!(run(thread, run_at), "completed" | "failed" | "interrupted")
}

#[tokio::test]
async fn a_codex_goal_keeps_its_run_open_over_turns() {
    let Setup { mut ws, _server, _dir, .. } = ready("codex").await;
    send(&mut ws, "a", "/goal Make it green").await;
    let done = until(&mut ws, "t1", "the goal is met", |p| ended(p, 0)).await;
    assert_eq!((run(&done, 0), done["runs"].as_array().unwrap().len()), ("completed", 1));
    assert_eq!((&goal(&done)["status"], &goal(&done)["objective"]), (&json!("complete"), &json!("Make it green")));
    let said = said(&done);
    assert!(said.len() == 2 && said[0].contains("Start working on it now: Make it green") && said[1].contains("goal reached"), "{said:?}");
    let turns = done["providerTurns"].as_array().unwrap();
    assert!(turns.len() == 2 && turns.iter().all(|turn| turn["status"] == "completed"), "{turns:?}");
}

#[tokio::test]
async fn stopping_pauses_a_codex_goal_and_commands_change_it() {
    let Setup { mut ws, _server, _dir, .. } = ready("codex").await;
    send(&mut ws, "a", "/goal stay on it").await;
    until(&mut ws, "t1", "the second turn runs", |p| p["providerTurns"].as_array().unwrap().len() == 2).await;
    ok(&mut ws, 24, "orchestration.dispatchCommand", json!({ "type": "thread.stop", "commandId": "s", "threadId": "t1" })).await;
    until(&mut ws, "t1", "it is paused", |p| ended(p, 0) && goal(p)["status"] == "paused").await;

    send(&mut ws, "b", "/goal").await;
    let shown = until(&mut ws, "t1", "it is shown", |p| ended(p, 1)).await;
    assert_eq!(said(&shown).last(), Some(&"Goal paused: stay on it"));

    send(&mut ws, "c", "/goal resume").await;
    until(&mut ws, "t1", "it goes on", |p| run(p, 2) == "running" && goal(p)["status"] == "active" && p["providerTurns"].as_array().unwrap().iter().filter(|turn| turn["status"] == "running").count() > 0).await;
    let mut now = message("d", "/goal clear");
    now["dispatchMode"] = json!({ "type": "steer_active", "targetRunId": null });
    let running = until(&mut ws, "t1", "the run is there", |p| run(p, 2) == "running").await;
    now["dispatchMode"]["targetRunId"] = running["runs"][2]["id"].clone();
    ok(&mut ws, 25, "orchestration.dispatchCommand", now).await;
    let cleared = until(&mut ws, "t1", "it is cleared", |p| ended(p, 3)).await;
    assert_eq!((run(&cleared, 2), run(&cleared, 3), goal(&cleared)), ("interrupted", "completed", &Value::Null));

    send(&mut ws, "e", "hello").await;
    let after = until(&mut ws, "t1", "the thread still answers", |p| ended(p, 4)).await;
    assert!(said(&after).last().unwrap().contains("hello"));
}

#[tokio::test]
async fn codex_compacts_on_request() {
    let Setup { mut ws, _server, _dir, .. } = ready("codex").await;
    send(&mut ws, "a", "hello").await;
    until(&mut ws, "t1", "a turn", |p| ended(p, 0)).await;
    send(&mut ws, "b", "/compact").await;
    let done = until(&mut ws, "t1", "compacted", |p| ended(p, 1)).await;
    assert_eq!(run(&done, 1), "completed");
    assert!(done["turnItems"].as_array().unwrap().iter().any(|item| item["type"] == "compaction" && item["status"] == "completed"), "{done}");
}

#[tokio::test]
async fn claude_reports_its_goal_and_compaction() {
    let Setup { mut ws, _server, _dir, .. } = ready("claudeAgent").await;
    send(&mut ws, "a", "/goal Make it green").await;
    let done = until(&mut ws, "t1", "the goal is met", |p| ended(p, 0) && goal(p)["status"] == "complete").await;
    assert_eq!(goal(&done), &json!({ "objective": "Make it green", "status": "complete", "checks": 1 }));
    assert!(said(&done).iter().all(|text| !text.starts_with("Goal set")) && said(&done).iter().any(|text| text.contains("goal {}")), "{:?}", said(&done));
    send(&mut ws, "b", "/goal clear").await;
    until(&mut ws, "t1", "it is cleared", |p| ended(p, 1) && goal(p).is_null()).await;
    let refused = call(&mut ws, 26, "orchestration.dispatchCommand", message("c", "/goal pause")).await;
    assert!(refused.to_string().contains("cannot be paused"), "{refused}");
    send(&mut ws, "d", "/compact").await;
    let done = until(&mut ws, "t1", "compacted", |p| ended(p, 2)).await;
    let row = done["turnItems"].as_array().unwrap().iter().find(|item| item["type"] == "compaction").unwrap();
    assert_eq!((&row["status"], &row["beforeTokenCount"], &row["afterTokenCount"]), (&json!("completed"), &json!(900), &json!(90)));
}

#[tokio::test]
async fn a_thread_that_needs_the_user_cannot_be_snoozed() {
    let Setup { mut ws, _server, _dir, .. } = ready("codex").await;
    send(&mut ws, "a", "hold").await;
    until(&mut ws, "t1", "it runs", |p| run(p, 0) == "running").await;
    let mut next = message("b", "later");
    next["dispatchMode"] = json!({ "type": "queue_after_active" });
    ok(&mut ws, 21, "orchestration.dispatchCommand", next).await;
    let snooze = json!({ "type": "thread.snooze", "commandId": "z", "threadId": "t1", "snoozedUntil": "2099-01-01T00:00:00.000Z" });
    let refused = call(&mut ws, 27, "orchestration.dispatchCommand", snooze).await;
    assert!(refused.to_string().contains("queued message"), "{refused}");
}
