//! Conversations the user had in the agents' own programs, brought in as threads.

mod common;

use common::*;
use serde_json::{Value, json};

const CLAUDE_SESSION: &str = "0199aaaa-0000-4000-8000-000000000001";
const CODEX_SESSION: &str = "0199aaaa-0000-7000-8000-000000000002";

fn lines(records: &[Value]) -> String {
    records.iter().map(|record| format!("{record}\n")).collect()
}

fn said(kind: &str, text: &str, cwd: &std::path::Path) -> Value {
    json!({ "type": kind, "cwd": cwd, "sessionId": CLAUDE_SESSION, "timestamp": "2026-01-02T10:00:00Z", "message": { "role": kind, "content": text } })
}

#[tokio::test]
async fn conversations_come_in_once_and_go_on() {
    let Setup { mut ws, repo, root, _server, _dir, .. } = setup().await;
    let worktree = root.join("linked");
    git_in(&repo, &["remote", "add", "origin", "git@github.com:Owner/Repo.git"]);
    git_in(&repo, &["worktree", "add", "-q", "-b", "side", worktree.to_str().unwrap()]);
    let (claude, codex) = (root.join("claude"), root.join("codex"));
    let (projects, day) = (claude.join("projects/a"), codex.join("sessions/2026/01/02"));
    std::fs::create_dir_all(&projects).unwrap();
    std::fs::create_dir_all(&day).unwrap();
    let transcript = projects.join(format!("{CLAUDE_SESSION}.jsonl"));
    let mut records = vec![said("user", "fix the bug", &worktree), said("assistant", "done", &worktree)];
    std::fs::write(&transcript, lines(&records)).unwrap();
    let rollout = |id: &str, source: Value| lines(&[
        json!({ "type": "session_meta", "payload": { "id": id, "cwd": repo, "source": source } }),
        json!({ "type": "event_msg", "timestamp": "2026-01-02T10:00:00Z", "payload": { "type": "user_message", "message": "hello" } }),
    ]);
    std::fs::write(day.join(format!("rollout-2026-01-02T00-00-00-{CODEX_SESSION}.jsonl")), rollout(CODEX_SESSION, json!("cli"))).unwrap();
    let child = "0199aaaa-0000-7000-8000-000000000003";
    std::fs::write(day.join(format!("rollout-2026-01-02T00-00-01-{child}.jsonl")), rollout(child, json!({ "subagent": "review" }))).unwrap();
    let fake = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fake_claude.py");
    let instances = json!({ "claudeAgent": { "driver": "claudeAgent", "config": { "homePath": claude, "binaryPath": fake } }, "codex": { "driver": "codex", "config": { "homePath": codex } } });
    ok(&mut ws, 10, "server.updateSettings", json!({ "patch": { "providerInstances": instances } })).await;

    let scan = ok(&mut ws, 11, "agentSessions.scan", json!({})).await;
    let candidate = &scan["candidates"][0];
    assert_eq!((scan["candidates"].as_array().unwrap().len(), candidate["threadCount"].as_u64(), candidate["projectId"].as_str()), (1, Some(2), Some("p1")), "{scan}");
    assert_eq!((candidate["path"].as_str(), candidate["git"]["remoteKey"].as_str()), (repo.to_str(), Some("github.com/owner/repo")));

    let ask = json!({ "projectId": "p1", "expectedWorkspaceRoot": repo });
    assert_eq!(ok(&mut ws, 12, "agentSessions.import", ask.clone()).await, json!({ "importedCount": 2, "skippedCount": 0 }));
    let thread = format!("import-claudeAgent-{CLAUDE_SESSION}");
    let read = until(&mut ws, &thread, "history", |thread| !thread["visibleTurnItems"].as_array().unwrap().is_empty()).await;
    let texts: Vec<_> = read["visibleTurnItems"].as_array().unwrap().iter().map(|row| row["item"]["text"].as_str().unwrap()).collect();
    assert_eq!(texts, ["fix the bug", "done"]);
    assert_eq!((read["thread"]["title"].as_str(), read["thread"]["branch"].as_str(), read["thread"]["worktreePath"].as_str()), (Some("fix the bug"), Some("side"), worktree.to_str()));

    // Nothing twice, but what was said since.
    assert_eq!(ok(&mut ws, 13, "agentSessions.import", ask.clone()).await, json!({ "importedCount": 0, "skippedCount": 0 }));
    records.push(said("user", "and test it", &worktree));
    std::fs::write(&transcript, lines(&records)).unwrap();
    assert_eq!(ok(&mut ws, 14, "agentSessions.import", ask).await, json!({ "importedCount": 0, "skippedCount": 0 }));
    let read = until(&mut ws, &thread, "the new message", |thread| thread["messages"].as_array().unwrap().len() == 3).await;
    let native = read["providerThreads"][0]["nativeThreadRef"]["nativeId"].clone();

    std::fs::write(worktree.join(".fake-claude-sessions"), CLAUDE_SESSION).unwrap();
    // A message goes on in the same conversation of Claude.
    ok(&mut ws, 15, "orchestration.dispatchCommand", json!({
        "type": "message.dispatch", "commandId": "go", "threadId": thread, "messageId": "m", "text": "go on", "attachments": [],
        "modelSelection": { "instanceId": "claudeAgent", "model": "default" }, "createdBy": "user", "creationSource": "web", "dispatchMode": { "type": "start_immediately" },
    })).await;
    let read = until(&mut ws, &thread, "the run", |thread| thread["runs"].as_array().unwrap().iter().any(|run| ["completed", "failed"].contains(&run["status"].as_str().unwrap()))).await;
    assert_eq!(read["runs"][0]["status"], "completed", "{}", read["runs"]);
    assert_eq!((read["providerThreads"].as_array().unwrap().len(), &read["providerThreads"][0]["nativeThreadRef"]["nativeId"]), (1, &native));
}
