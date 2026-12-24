//! The MCP servers and skill switches of the settings, as the agents get them.

mod common;

use common::*;
use serde_json::{Value, json};

async fn say(ws: &mut Socket, thread: &str, agent: &str, at: usize) -> Value {
    let selection = json!({ "instanceId": agent, "model": "default" });
    let message = format!("{thread}-{at}");
    if at == 0 {
        let launch = json!({
            "commandId": message, "projectId": "p1", "threadId": thread, "title": "T", "modelSelection": selection, "runtimeMode": "full-access", "interactionMode": "default",
            "workspaceStrategy": { "type": "root" }, "initialMessage": { "messageId": message, "text": "tools", "attachments": [] },
        });
        ok(ws, 20, "orchestration.launchThread", launch).await;
    } else {
        let command = json!({
            "type": "message.dispatch", "commandId": message, "threadId": thread, "messageId": message, "text": "tools", "attachments": [], "dispatchMode": { "type": "start-immediately" },
            "modelSelection": selection, "createdBy": "user", "creationSource": "web",
        });
        ok(ws, 21, "orchestration.dispatchCommand", command).await;
    }
    let projection = until(ws, thread, "answered", |p| run(p, at) == "completed").await;
    let texts = projection["messages"].as_array().unwrap().iter().filter(|m| m["role"] == "assistant").filter_map(|m| m["text"].as_str());
    let text = texts.last().unwrap().to_owned();
    let (_, text) = text.split_once(": ").unwrap();
    serde_json::from_str(text.rsplit_once(" @ ").unwrap().0).unwrap()
}

#[tokio::test]
async fn sessions_get_the_servers_and_switches_of_the_settings() {
    let Setup { mut ws, repo, root, _server, _dir } = setup().await;
    let skill = repo.join(".claude/skills/deploy");
    std::fs::create_dir_all(&skill).unwrap();
    std::fs::write(skill.join("SKILL.md"), "---\ndescription: Ships\n---").unwrap();
    let codex = json!({ "driver": "codex", "config": { "binaryPath": concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fake_codex.py"), "homePath": root.join("codex") } });
    let claude = json!({ "driver": "claudeAgent", "config": { "binaryPath": concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fake_claude.py"), "homePath": root.join("claude") } });
    let docs = json!({ "enabled": true, "transport": { "type": "http", "url": "https://docs.test", "headers": [{ "name": "Key", "value": "hush", "sensitive": true }] } });
    let patch = json!({ "providerInstances": { "codex": codex, "claudeAgent": claude }, "mcpServers": { "docs": docs }, "disabledSkills": ["lint"], "disabledAgentMcpServers": ["mine"] });
    let saved = ok(&mut ws, 10, "server.updateSettings", json!({ "patch": patch })).await;
    assert!(!saved.to_string().contains("hush"), "{saved}");

    let headers = json!({ "Key": "hush" });
    let mut got = say(&mut ws, "c", "claudeAgent", 0).await;
    assert!(got[0].as_object_mut().unwrap().remove("zerux").is_some());
    assert_eq!(got, json!([{ "docs": { "type": "http", "url": "https://docs.test", "headers": headers } }, { "skillOverrides": { "lint": "off" }, "deniedMcpServers": [{ "serverName": "mine" }] }]));
    let got = say(&mut ws, "x", "codex", 0).await;
    assert_eq!(got["mcp_servers.docs"], json!({ "url": "https://docs.test", "http_headers": headers }));
    assert_eq!((&got["mcp_servers.mine.enabled"], &got["skills"]["config"][0]["name"]), (&json!(false), &json!("lint")));

    // A thread's own switches hold from its next run.
    for thread in ["c", "x"] {
        let set = json!({ "type": "thread.tool-overrides.set", "commandId": format!("o-{thread}"), "threadId": thread, "toolOverrides": { "mcpServers": { "docs": false }, "skills": { "Deploy": false } } });
        ok(&mut ws, 11, "orchestration.dispatchCommand", set).await;
    }
    let mut got = say(&mut ws, "c", "claudeAgent", 1).await;
    assert!(got[0].as_object_mut().unwrap().remove("zerux").is_some());
    assert_eq!(got, json!([{}, { "skillOverrides": { "Deploy": "off", "lint": "off" }, "deniedMcpServers": [{ "serverName": "mine" }] }]));
    let got = say(&mut ws, "x", "codex", 1).await;
    assert!(got["mcp_servers.docs"].is_null() && got["skills"]["config"].as_array().unwrap().len() == 2, "{got}");

    let list = ok(&mut ws, 12, "tools.list", json!({ "threadId": "c" })).await;
    assert_eq!(list["mcpServers"], json!([{ "name": "docs", "summary": "https://docs.test", "definedBy": "settings", "settingsEnabled": true, "enabled": false }]));
    assert_eq!(list["skills"], json!([{ "name": "deploy", "description": "Ships", "providers": ["claudeAgent"], "settingsEnabled": true, "enabled": false }]));

    std::fs::create_dir_all(root.join("claude")).unwrap();
    std::fs::write(root.join("claude/.claude.json"), r#"{ "mcpServers": { "mine": { "command": "x", "env": { "A": "b" } } } }"#).unwrap();
    let found = ok(&mut ws, 13, "tools.agentMcpServers", json!({})).await;
    let mine = found["servers"].as_array().unwrap().iter().find(|server| server["name"] == "mine").unwrap();
    assert_eq!(mine["valuesToEnter"], json!(["A"]));
    let shown = ok(&mut ws, 14, "mcpGateway.servers", json!({})).await;
    assert_eq!((&shown["servers"][0]["name"], &shown["enabled"]), (&json!("docs"), &json!(false)));
    ok(&mut ws, 15, "mcpGateway.signOut", json!({ "server": "docs" })).await;
    ok(&mut ws, 16, "mcpGateway.serverIcons", json!({})).await;
}
