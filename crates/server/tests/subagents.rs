//! Work an agent leaves running past its turn: it is shown as going on, and its end is taken up
//! in a run of the agent's own.

mod common;

use std::time::Duration;

use common::*;
use serde_json::{Value, json};

#[tokio::test]
async fn a_subagent_outlives_its_turn_and_the_agent_takes_up_its_result() {
    let (server, dir) = start().await;
    let project = dir.path().canonicalize().unwrap().join("project");
    std::fs::create_dir_all(&project).unwrap();
    let mut ws = connect(&server, "").await;
    let fake = |driver: &str, file: &str| json!({ "driver": driver, "config": { "binaryPath": format!("{}/tests/{file}", env!("CARGO_MANIFEST_DIR")) } });
    let agents = json!({ "codex": fake("codex", "fake_codex.py"), "claudeAgent": fake("claudeAgent", "fake_claude.py") });
    ok(&mut ws, 1, "server.updateSettings", json!({ "patch": { "providerInstances": agents } })).await;
    ok(&mut ws, 2, "projects.mutate", json!({ "type": "project.create", "commandId": "p", "projectId": "p1", "title": "Demo", "workspaceRoot": project })).await;

    for (instance, reply) in [("claudeAgent", "Claude: the subagent ended"), ("codex", "Codex: Subagent completed: Look around")] {
        ok(&mut ws, 3, "orchestration.launchThread", json!({
            "commandId": format!("l-{instance}"), "projectId": "p1", "threadId": instance, "title": "T", "modelSelection": { "instanceId": instance, "model": "default" },
            "runtimeMode": "full-access", "interactionMode": "default", "workspaceStrategy": { "type": "root" },
            "initialMessage": { "messageId": format!("m-{instance}"), "text": "spawn it", "attachments": [] },
        })).await;
        let mut went_on = false;
        let mut projection = Value::Null;
        for _ in 0..200 {
            projection = ok(&mut ws, 4, "orchestration.getThreadProjection", json!({ "threadId": instance })).await;
            let runs = projection["runs"].as_array().unwrap();
            went_on |= runs.len() == 1 && runs[0]["status"] == "completed" && projection["subagents"][0]["status"] == "running";
            if runs.len() == 2 && runs[1]["status"] == "completed" {
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        assert!(went_on, "{instance} never showed work after its turn: {projection}");
        let task = &projection["subagents"][0];
        assert_eq!((task["status"].as_str(), task["result"].as_str().is_some_and(|text| text.contains("Found it"))), (Some("completed"), true), "{task}");
        let items = projection["turnItems"].as_array().unwrap();
        let notice = items.iter().find(|item| item["type"] == "notification").unwrap_or_else(|| panic!("no notice: {projection}"));
        assert_eq!((notice["outcome"].as_str(), notice["summary"].as_str()), (Some("completed"), Some("Subagent \"Look around\" finished")));
        assert!(items.iter().any(|item| item["text"].as_str().is_some_and(|text| text.starts_with(reply))), "{projection}");

        // The subagent has a thread of its own, listed with its parent's.
        let family = ok(&mut ws, 5, "orchestration.getThreadFamily", json!({ "threadId": instance })).await;
        let child = family["threads"].as_array().unwrap().iter().find(|row| row["id"] != instance).unwrap_or_else(|| panic!("{family}"))["id"].clone();
        let transcript = ok(&mut ws, 6, "orchestration.getThreadProjection", json!({ "threadId": child })).await;
        assert!(transcript["turnItems"].to_string().contains("Found it"), "{transcript}");
    }
}
