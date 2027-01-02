//! Work a restart cuts short goes on by itself, unless the setting is off.

mod common;

use common::{call, connect, until};
use serde_json::{Value, json};

async fn restarted(goes_on: bool) -> Value {
    let dir = tempfile::tempdir().unwrap();
    let (ui, data) = (dir.path().join("ui"), dir.path().join("data"));
    std::fs::create_dir_all(&ui).unwrap();
    std::fs::create_dir_all(&data).unwrap();
    std::fs::write(ui.join("index.html"), "<!doctype html>").unwrap();
    let fake = common::fake("fake_codex.py");
    let settings = json!({ "providerInstances": { "codex": { "driver": "codex", "config": { "binaryPath": fake } } }, "continueThreadsAfterServerUpdate": goes_on });
    std::fs::write(data.join("settings.json"), settings.to_string()).unwrap();
    let options = || zerux_server::Options { ui_dir: ui.clone(), data_dir: data.clone(), cwd: dir.path().to_path_buf(), tools_dir: None, downloads_url: Some("http://127.0.0.1:9".into()), echo: true, tailscale: None, ssh: None, speech_worker: None };

    let server = zerux_server::start(options()).await.unwrap();
    let mut ws = connect(&server, "").await;
    call(&mut ws, 1, "projects.mutate", json!({ "type": "project.create", "commandId": "p", "projectId": "p1", "title": "Demo", "workspaceRoot": dir.path() })).await;
    let launch = json!({
        "commandId": "l1", "projectId": "p1", "threadId": "t1", "title": "Hi", "modelSelection": { "instanceId": "codex", "model": "fake-1" },
        "runtimeMode": "full-access", "interactionMode": "default", "workspaceStrategy": { "type": "root" },
        "initialMessage": { "messageId": "m1", "text": "hold on", "attachments": [] },
    });
    let launched = call(&mut ws, 2, "orchestration.launchThread", launch).await;
    assert_eq!(launched["exit"]["_tag"], "Success", "{launched}");
    until(&mut ws, "t1", "the first run works", |t| t["runs"][0]["status"] == "running" && t["providerThreads"][0]["nativeThreadRef"]["nativeId"].is_string()).await;
    drop(ws);
    drop(server);

    let server = zerux_server::start(options()).await.unwrap();
    let mut ws = connect(&server, "").await;
    if goes_on {
        return until(&mut ws, "t1", "the thread went on", |t| t["runs"][1]["status"] == "completed").await;
    }
    tokio::time::sleep(std::time::Duration::from_millis(1500)).await;
    until(&mut ws, "t1", "the run was ended", |t| t["runs"][0]["status"] == "interrupted").await
}

#[tokio::test]
async fn a_turn_cut_short_goes_on_after_a_restart() {
    use zerux_protocol::schema::{Part, check};
    let thread = restarted(true).await;
    assert_eq!(check("orchestration.getThreadProjection", Part::Success, &thread), Vec::<String>::new());
    assert_eq!((&thread["runs"][0]["status"], thread["runs"].as_array().unwrap().len()), (&json!("interrupted"), 2));
    assert_eq!(thread["runs"][1]["restartContinuationOfRunId"], thread["runs"][0]["id"]);
    let items = thread["turnItems"].as_array().unwrap();
    assert!(items.iter().any(|item| item["type"] == "notification" && item["summary"] == "Zerux restarted and resumed this turn"), "{items:?}");
    assert!(items.iter().any(|item| item["type"] == "assistant_message" && item["text"].as_str().unwrap().contains("Continue where you left off")));
    assert_eq!(thread["providerThreads"].as_array().unwrap().len(), 1, "the agent's own conversation goes on");
}

#[tokio::test]
async fn it_stays_ended_when_the_setting_is_off() {
    assert_eq!(restarted(false).await["runs"].as_array().unwrap().len(), 1);
}
