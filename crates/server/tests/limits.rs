//! Threads a usage limit stopped, and what becomes of them when it resets.

mod common;

use common::*;
use serde_json::{Value, json};

async fn thread(ws: &mut Socket, instance: &str) {
    let create = json!({
        "type": "thread.create", "commandId": "t", "threadId": "t1", "projectId": "p1", "title": "T", "modelSelection": { "instanceId": instance, "model": "default" },
        "runtimeMode": "full-access", "interactionMode": "default", "branch": null, "worktreePath": null,
    });
    ok(ws, 19, "orchestration.dispatchCommand", create).await;
}

fn message(id: &str, text: &str) -> Value {
    json!({
        "type": "message.dispatch", "commandId": id, "threadId": "t1", "messageId": format!("m-{id}"), "text": text, "attachments": [],
        "dispatchMode": { "type": "start_immediately" },
    })
}

#[tokio::test]
async fn a_limited_thread_sleeps_then_goes_on_by_itself() {
    let Setup { mut ws, _server, _dir, .. } = setup().await;
    thread(&mut ws, "claudeAgent").await;
    ok(&mut ws, 20, "server.updateSettings", json!({ "patch": { "autoResumeLimitedThreads": true, "snoozeLimitedThreads": true } })).await;
    ok(&mut ws, 21, "orchestration.dispatchCommand", message("a", "limit 3")).await;
    let limited = until(&mut ws, "t1", "recovery is armed", |p| p["thread"]["limitRecovery"]["autoResume"] == true).await;
    assert_eq!((run(&limited, 0), &limited["thread"]["snoozedUntil"]), ("failed", &limited["thread"]["limitRecovery"]["resetAt"]));
    let resumed = until(&mut ws, "t1", "the thread goes on", |p| run(p, 1) == "completed").await;
    assert_eq!(resumed["runs"][1]["usageLimitContinuationOfRunId"], resumed["runs"][0]["id"]);
    assert!(resumed["thread"]["snoozedUntil"].is_null());
}

#[tokio::test]
async fn the_user_chooses_for_one_thread_and_stop_calls_it_off() {
    let Setup { mut ws, _server, _dir, .. } = setup().await;
    thread(&mut ws, "claudeAgent").await;
    ok(&mut ws, 21, "orchestration.dispatchCommand", message("a", "limit 600")).await;
    let limited = until(&mut ws, "t1", "the run fails", |p| run(p, 0) == "failed").await;
    let failure = limited["turnItems"].as_array().unwrap().iter().find(|item| item["type"] == "error").unwrap()["failure"].clone();
    assert_eq!((failure["class"].as_str(), failure["message"].as_str()), (Some("usage_limit"), Some("You've hit your limit")));
    assert!(limited["thread"]["limitRecovery"].is_null(), "neither setting is on");
    let choose = |id: &str, reset: &Value| json!({ "type": "thread.metadata.update", "commandId": id, "threadId": "t1", "limitRecovery": { "runId": limited["runs"][0]["id"], "resetAt": reset, "autoResume": true } });
    let refused = call(&mut ws, 22, "orchestration.dispatchCommand", choose("b", &json!("2030-01-01T00:00:00.000Z"))).await;
    assert_ne!(refused["exit"]["_tag"], "Success", "{refused}");
    ok(&mut ws, 23, "orchestration.dispatchCommand", choose("c", &failure["resetAt"])).await;
    until(&mut ws, "t1", "it is armed", |p| p["thread"]["limitRecovery"]["autoResume"] == true).await;
    ok(&mut ws, 24, "orchestration.dispatchCommand", json!({ "type": "thread.stop", "commandId": "d", "threadId": "t1" })).await;
    until(&mut ws, "t1", "it is called off", |p| p["thread"]["limitRecovery"]["autoResume"] == false).await;
}

#[tokio::test]
async fn codex_says_when_its_limit_is_over_only_if_asked() {
    let Setup { mut ws, _server, _dir, .. } = setup().await;
    let codex = json!({ "driver": "codex", "config": { "binaryPath": concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fake_codex.py") } });
    ok(&mut ws, 18, "server.updateSettings", json!({ "patch": { "providerInstances": { "codex": codex }, "autoResumeLimitedThreads": true } })).await;
    thread(&mut ws, "codex").await;
    ok(&mut ws, 21, "orchestration.dispatchCommand", message("a", "limit 2")).await;
    until(&mut ws, "t1", "the thread goes on", |p| run(p, 1) == "completed").await;
}
