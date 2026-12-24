//! Scheduled tasks: prompts sent at set times, by hand, or by a request to a webhook.

mod common;

use std::time::Duration;

use common::*;
use serde_json::{Value, json};

const SIGNED: &str = "sha256=295375c0ab17339be6f598f83ad5d3a909a52de77acfa3b733c9b7d6630789de";

fn task(id: &str, schedule: Value, thread_mode: &str, prompt: &str) -> Value {
    json!({
        "id": id, "commandId": format!("c-{id}"), "title": "Task", "prompt": prompt, "enabled": true, "schedule": schedule, "projectId": "p1", "threadMode": thread_mode,
        "workspaceStrategy": { "type": "root" }, "modelSelection": { "instanceId": "claudeAgent", "model": "default" }, "runtimeMode": "full-access", "interactionMode": "default",
    })
}

async fn find(server: &zerux_server::Server, cookie: &str) -> Vec<String> {
    let url = format!("http://127.0.0.1:{}/api/orchestration/shell", server.port);
    let shell: Value = reqwest::Client::new().get(url).header("cookie", cookie).send().await.unwrap().json().await.unwrap();
    shell["threads"].as_array().unwrap().iter().map(|t| t["id"].as_str().unwrap().to_owned()).collect()
}

async fn started(server: &zerux_server::Server, cookie: &str) -> Vec<String> {
    for _ in 0..200 {
        let threads = find(server, cookie).await;
        if !threads.is_empty() {
            return threads;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    panic!("no thread was started");
}

fn texts(projection: &Value) -> Vec<String> {
    projection["messages"].as_array().unwrap().iter().map(|m| m["text"].as_str().unwrap().to_owned()).collect()
}

#[tokio::test]
async fn a_task_runs_by_hand_in_a_thread_of_its_own() {
    let Setup { mut ws, _server, _dir, .. } = setup().await;
    let saved = ok(&mut ws, 3, "scheduledTasks.upsert", task("s1", json!({ "type": "interval", "everyMs": 3_600_000 }), "fresh_session", "check it")).await;
    assert!(saved["task"]["nextRunAt"].is_string() && saved["task"]["threadId"].is_null(), "{saved}");
    let ran = ok(&mut ws, 4, "scheduledTasks.runNow", json!({ "id": "s1" })).await;
    let thread = ran["task"]["threadId"].as_str().expect("the run binds its thread").to_owned();
    let first = until(&mut ws, &thread, "the first run ends", |p| run(p, 0) == "completed").await;
    // The agent is told who asks; the timeline shows the prompt as it was written.
    let said = texts(&first);
    assert_eq!(said[0], "check it");
    assert!(said[1].contains("scheduled task \"s1\" sent this prompt"), "{said:?}");
    assert_eq!(first["messages"][0]["scheduledTaskId"], "s1");

    ok(&mut ws, 5, "scheduledTasks.runNow", json!({ "id": "s1" })).await;
    let second = until(&mut ws, &thread, "the second run ends", |p| run(p, 1) == "completed").await;
    assert_eq!(second["runs"][1]["freshContext"], true);
    assert!(!texts(&second)[3].contains("Claude: "[..].repeat(2).as_str()), "a fresh session hears nothing of the first run");

    let off = ok(&mut ws, 6, "scheduledTasks.setEnabled", json!({ "id": "s1", "enabled": false })).await;
    assert!(off["task"]["nextRunAt"].is_null());
    ok(&mut ws, 7, "scheduledTasks.delete", json!({ "id": "s1" })).await;
    let gone = call(&mut ws, 8, "scheduledTasks.runNow", json!({ "id": "s1" })).await;
    assert_eq!(gone["exit"]["_tag"], "Failure");
}

#[tokio::test]
async fn a_one_time_task_runs_when_it_is_due() {
    let Setup { mut ws, _server, _dir, .. } = setup().await;
    let cookie = sign_in(&_server).await;
    let past = task("s0", json!({ "type": "once", "runAt": "2020-01-01T00:00:00.000Z" }), "new_thread", "late");
    assert_eq!(call(&mut ws, 3, "scheduledTasks.upsert", past).await["exit"]["_tag"], "Failure");
    let at = (chrono::Utc::now() + Duration::from_millis(1500)).to_rfc3339_opts(chrono::SecondsFormat::Millis, true);
    ok(&mut ws, 4, "scheduledTasks.upsert", task("s1", json!({ "type": "once", "runAt": at }), "new_thread", "now")).await;
    assert!(find(&_server, &cookie).await.is_empty());
    let threads = started(&_server, &cookie).await;
    assert_eq!(threads.len(), 1);
    until(&mut ws, &threads[0], "the run ends", |p| run(p, 0) == "completed").await;
}

#[tokio::test]
async fn a_webhook_runs_its_task_for_signed_requests() {
    let Setup { mut ws, _server, _dir, .. } = setup().await;
    let cookie = sign_in(&_server).await;
    let schedule = json!({
        "type": "webhook", "signature": { "header": "X-Hub-Signature-256", "encoding": "hex", "prefix": "sha256=", "secret": "s3cret" },
        "filters": [{ "path": "body.action", "op": "equals", "value": "opened" }],
    });
    let reply = call(&mut ws, 3, "scheduledTasks.upsert", task("h1", schedule, "new_thread", "Look at {{body.title}}")).await;
    assert_eq!(reply["exit"]["_tag"], "Success", "{reply}");
    let hook = &reply["exit"]["value"]["task"]["webhook"];
    assert_eq!(hook["hasSecret"], true);
    assert!(!reply.to_string().contains("s3cret"), "the secret is never sent back");
    let url = format!("http://127.0.0.1:{}{}", _server.port, hook["path"].as_str().unwrap());
    let http = reqwest::Client::new();
    let body = r#"{"action":"opened","title":"Bug 7"}"#;
    let post = |body: &'static str, signature: &str| http.post(&url).header("x-hub-signature-256", signature).body(body).send();

    assert_eq!(post(body, "sha256=00").await.unwrap().status(), 401);
    assert_eq!(http.post(format!("{url}x")).body(body).send().await.unwrap().status(), 404);
    assert!(find(&_server, &cookie).await.is_empty());
    // openssl dgst -sha256 -hmac s3cret
    assert_eq!(post(body, SIGNED).await.unwrap().status(), 202);
    let threads = started(&_server, &cookie).await;
    let done = until(&mut ws, &threads[0], "the run ends", |p| run(p, 0) == "completed").await;
    assert!(texts(&done)[0].contains("Bug 7"), "{:?}", texts(&done));
    let log = ok(&mut ws, 9, "scheduledTasks.listWebhookDeliveries", json!({ "id": "h1" })).await;
    let outcomes: Vec<&str> = log["deliveries"].as_array().unwrap().iter().map(|d| d["outcome"].as_str().unwrap()).collect();
    assert_eq!(outcomes, ["accepted", "rejected_signature"]);
}
