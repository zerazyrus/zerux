//! What the server does by itself and the pages that show it: worktrees cleaned up and made
//! again, threads settled, processes listed.

mod common;

use common::*;
use serde_json::json;

const STORAGE: &str = "storageCleanup";

#[tokio::test]
async fn a_settled_threads_worktree_goes_and_comes_back() {
    let Setup { mut ws, repo, _server, _dir, .. } = setup().await;
    // The stand-in for Claude keeps its sessions in the folder; the real one does not.
    std::fs::write(repo.join(".git/info/exclude"), ".fake-claude-sessions\n").unwrap();
    let launch = json!({ "commandId": "l", "projectId": "p1", "threadId": "w", "title": "W", "modelSelection": json!({ "instanceId": "claudeAgent", "model": "default" }), "runtimeMode": "full-access", "interactionMode": "default",
        "workspaceStrategy": { "type": "worktree", "baseRef": "main" }, "initialMessage": { "messageId": "w-m1", "text": "hello", "attachments": [] } });
    ok(&mut ws, 10, "orchestration.launchThread", launch).await;
    let projection = until(&mut ws, "w", "a finished run", |p| p["runs"][0]["status"] == "completed").await;
    let folder = std::path::PathBuf::from(projection["thread"]["worktreePath"].as_str().expect("a worktree"));
    let branch = git_in(&folder, &["branch", "--show-current"]);

    // Kept while no rule applies.
    let rules = |days: serde_json::Value| json!({ "patch": { STORAGE: { "worktreeAfterDays": 30, "worktreeSettledAfterDays": days, "worktreeOnMerge": false } } });
    ok(&mut ws, 11, "server.updateSettings", rules(json!(null))).await;
    let report = ok(&mut ws, 12, "server.runStorageCleanup", json!({})).await;
    assert_eq!((report["entries"][0]["outcome"].as_str(), folder.exists()), (Some("kept"), true), "{report}");

    // Settled, but with a file git does not know: kept.
    ok(&mut ws, 13, "orchestration.dispatchCommand", json!({ "type": "thread.settle", "commandId": "s", "threadId": "w" })).await;
    std::fs::write(folder.join("new.txt"), "mine").unwrap();
    ok(&mut ws, 14, "server.updateSettings", rules(json!(0))).await;
    let report = ok(&mut ws, 15, "server.runStorageCleanup", json!({})).await;
    assert_eq!((report["entries"][0]["reason"].as_str(), folder.exists()), (Some("Has local changes (new.txt)"), true), "{report}");

    std::fs::remove_file(folder.join("new.txt")).unwrap();
    let report = ok(&mut ws, 16, "server.runStorageCleanup", json!({})).await;
    assert_eq!((report["counts"]["removed"].as_u64(), folder.exists()), (Some(1), false), "{report}");

    // Used again, it works in the same place on the same branch.
    let again = json!({ "type": "message.dispatch", "commandId": "m2", "threadId": "w", "messageId": "w-m2", "text": "again", "attachments": [], "modelSelection": { "instanceId": "claudeAgent", "model": "default" }, "dispatchMode": { "type": "start_immediately" }, "createdBy": "user", "creationSource": "web" });
    ok(&mut ws, 17, "orchestration.dispatchCommand", again).await;
    until(&mut ws, "w", "the second run", |p| p["runs"][1]["status"] == "completed").await;
    assert_eq!(git_in(&folder, &["branch", "--show-current"]), branch);
}

#[tokio::test]
async fn an_unused_thread_settles_when_the_rule_says_so() {
    let Setup { mut ws, _server, _dir, .. } = setup().await;
    ok(&mut ws, 10, "server.updateSettings", json!({ "patch": { "sidebarAutoSettleAfterDays": null } })).await;
    let create = json!({ "type": "thread.create", "commandId": "c", "threadId": "t", "projectId": "p1", "title": "T", "modelSelection": json!({ "instanceId": "claudeAgent", "model": "default" }), "runtimeMode": "full-access",
        "interactionMode": "default", "branch": null, "worktreePath": null, "createdBy": "user", "creationSource": "web" });
    ok(&mut ws, 11, "orchestration.dispatchCommand", create).await;
    tokio::time::sleep(std::time::Duration::from_millis(300)).await;
    let read = ok(&mut ws, 12, "orchestration.getThreadProjection", json!({ "threadId": "t" })).await;
    assert!(read["thread"]["settledAt"].is_null());

    // Its last use is moved back in the store, since a day is the shortest rule.
    let store = rusqlite::Connection::open(_dir.path().join("data/zerux.sqlite")).unwrap();
    store.execute("UPDATE threads SET shell_json = json_set(shell_json, '$.createdAt', '2026-01-01T00:00:00.000Z') WHERE thread_id = 't'", []).unwrap();
    ok(&mut ws, 13, "server.updateSettings", json!({ "patch": { "sidebarAutoSettleAfterDays": 1 } })).await;
    until(&mut ws, "t", "settled", |p| p["thread"]["settledAt"] == "2026-01-01T00:00:00.000Z").await;
}

#[tokio::test]
async fn processes_and_their_history_are_listed() {
    let Setup { mut ws, _server, _dir, .. } = setup().await;
    let now = ok(&mut ws, 10, "server.getProcessDiagnostics", json!({})).await;
    assert_eq!(now["serverPid"], std::process::id());
    let history = ok(&mut ws, 11, "server.getProcessResourceHistory", json!({ "windowMs": 60_000, "bucketMs": 10_000 })).await;
    assert_eq!(history["topProcesses"][0]["isServerRoot"], true, "{history}");
    let refused = ok(&mut ws, 12, "server.signalProcess", json!({ "pid": std::process::id(), "startTimeMs": 0, "signal": "SIGKILL" })).await;
    assert_eq!(refused["signaled"], false);
}

#[tokio::test]
async fn usage_is_read_only_once_allowed() {
    let Setup { mut ws, root, _server, _dir, .. } = setup().await;
    let home = root.join("claude");
    std::fs::create_dir_all(home.join("projects/a")).unwrap();
    let line = json!({ "type": "assistant", "timestamp": "2026-01-02T10:00:00Z", "sessionId": "s", "requestId": "r",
        "message": { "id": "m", "model": "claude-x", "usage": { "input_tokens": 10, "output_tokens": 5 } }, "costUSD": 0.25 });
    std::fs::write(home.join("projects/a/s.jsonl"), format!("{line}\n")).unwrap();
    let instance = |access: Option<&str>| {
        let mut instance = json!({ "driver": "claudeAgent", "config": { "homePath": home } });
        if let Some(access) = access {
            instance["usageAccess"] = json!(access);
        }
        json!({ "patch": { "providerInstances": { "claudeAgent": instance, "codex": { "driver": "codex", "usageAccess": "denied" } } } })
    };
    let ask = json!({ "sinceDay": "2026-01-01", "untilDay": "2026-01-03", "timeZone": "Asia/Ho_Chi_Minh" });
    ok(&mut ws, 10, "server.updateSettings", instance(None)).await;
    let summary = ok(&mut ws, 11, "server.getUsageSummary", ask.clone()).await;
    assert_eq!((summary["buckets"].as_array().unwrap().len(), summary["accessRequests"].as_array().unwrap().len()), (0, 1), "{summary}");
    assert_eq!(summary["accessRequests"][0]["paths"][0], json!(home.join("projects")));

    ok(&mut ws, 12, "server.updateSettings", instance(Some("allowed"))).await;
    let summary = ok(&mut ws, 13, "server.getUsageSummary", ask.clone()).await;
    assert_eq!((summary["buckets"][0]["costUsd"].as_f64(), summary["buckets"][0]["costSource"].as_str()), (Some(0.25), Some("providerReported")), "{summary}");
    let mut again = ask;
    again["ifRevision"] = summary["revision"].clone();
    let same = ok(&mut ws, 14, "server.getUsageSummary", again).await;
    assert_eq!((same["notModified"].as_bool(), same["buckets"].as_array().unwrap().len()), (Some(true), 0));
}
