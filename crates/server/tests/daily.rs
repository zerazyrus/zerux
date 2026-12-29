//! `daily.call`: source control on a real repository, and that each tool answers.

mod common;

use std::path::Path;

use common::*;
use serde_json::{Value, json};

struct Panel<'a> {
    ws: &'a mut Socket,
    cwd: &'a Path,
}

impl Panel<'_> {
    async fn try_ask(&mut self, action: &str, mut request: Value) -> Result<Value, String> {
        request["path"] = json!(self.cwd);
        let reply = call(self.ws, 5, "daily.call", json!({ "tool": "changes", "action": action, "args": [request] })).await;
        let exit = &reply["exit"];
        if exit["_tag"] == "Success" { Ok(exit["value"].clone()) } else { Err(exit["cause"].to_string()) }
    }

    async fn ask(&mut self, action: &str, request: Value) -> Value {
        self.try_ask(action, request).await.unwrap_or_else(|error| panic!("{action}: {error}"))
    }

    /// Each change as `area status path`.
    async fn changes(&mut self) -> Vec<String> {
        let read = self.ask("status", json!({})).await;
        let mut list: Vec<String> = read["entries"].as_array().unwrap().iter().map(|e| format!("{} {} {}", e["area"].as_str().unwrap(), e["status"].as_str().unwrap(), e["path"].as_str().unwrap())).collect();
        list.sort();
        list
    }
}

fn write(dir: &Path, file: &str, text: &str) {
    std::fs::create_dir_all(dir.join(file).parent().unwrap()).unwrap();
    std::fs::write(dir.join(file), text).unwrap();
}

/// A repository of its own with `a.txt` and `c.txt` committed.
fn repo() -> tempfile::TempDir {
    let dir = tempfile::TempDir::new().unwrap();
    git_in(dir.path(), &["init", "-q", "-b", "main"]);
    for (key, value) in [("user.name", "Test"), ("user.email", "test@example.com"), ("commit.gpgsign", "false"), ("core.autocrlf", "false")] {
        git_in(dir.path(), &["config", key, value]);
    }
    write(dir.path(), "a.txt", "1\n");
    write(dir.path(), "c.txt", "c\n");
    git_in(dir.path(), &["add", "."]);
    git_in(dir.path(), &["commit", "-qm", "init"]);
    dir
}

#[tokio::test]
async fn staging_unstaging_and_committing() {
    let Setup { mut ws, _server, _dir, .. } = setup().await;
    let dir = repo();
    let cwd = dir.path();
    let mut panel = Panel { ws: &mut ws, cwd };
    write(cwd, "a.txt", "1\n2\n");
    write(cwd, "tên [1].txt", "b\n");
    std::fs::remove_file(cwd.join("c.txt")).unwrap();
    assert_eq!(panel.changes().await, ["unstaged deleted c.txt", "unstaged modified a.txt", "untracked untracked tên [1].txt"]);

    panel.ask("stage", json!({ "files": ["a.txt", "c.txt", "tên [1].txt"] })).await;
    assert_eq!(panel.changes().await, ["staged added tên [1].txt", "staged deleted c.txt", "staged modified a.txt"]);
    panel.ask("unstage", json!({ "files": ["tên [1].txt", "c.txt"] })).await;
    write(cwd, "a.txt", "1\n2\n3\n");
    let read = panel.ask("status", json!({})).await;
    assert_eq!((&read["branch"], &read["upstream"], &read["operation"]), (&json!("main"), &Value::Null, &Value::Null));
    let a: Vec<_> = read["entries"].as_array().unwrap().iter().filter(|e| e["path"] == "a.txt").map(|e| (e["area"].clone(), e["added"].clone(), e["removed"].clone())).collect();
    assert_eq!(a, [(json!("staged"), json!(1), json!(0)), (json!("unstaged"), json!(1), json!(0))]);

    assert_eq!(panel.ask("versions", json!({ "file": "a.txt", "staged": true })).await, json!({ "before": "1\n", "after": "1\n2\n" }));
    assert_eq!(panel.ask("versions", json!({ "file": "a.txt" })).await, json!({ "before": "1\n2\n", "after": "1\n2\n3\n" }));
    assert_eq!(panel.ask("versions", json!({ "file": "tên [1].txt" })).await, json!({ "before": null, "after": "b\n" }));

    assert!(panel.try_ask("commit", json!({ "message": "  \n" })).await.unwrap_err().contains("Commit message is empty"));
    let made = panel.ask("commit", json!({ "message": "second" })).await;
    assert_eq!(made["head"].as_str(), Some(git_in(cwd, &["rev-parse", "HEAD"]).trim()));
    // What was not staged is still there.
    assert_eq!(panel.changes().await, ["unstaged deleted c.txt", "unstaged modified a.txt", "untracked untracked tên [1].txt"]);
    panel.ask("commit", json!({ "message": "all of it", "all": true, "amend": true })).await;
    assert_eq!((panel.changes().await.len(), git_in(cwd, &["log", "--format=%s"]).trim().to_owned()), (0, "all of it\ninit".to_owned()));

    git_in(cwd, &["mv", "a.txt", "moved.txt"]);
    let read = panel.ask("status", json!({})).await;
    assert_eq!((&read["entries"][0]["status"], &read["entries"][0]["oldPath"], &read["entries"][0]["path"]), (&json!("renamed"), &json!("a.txt"), &json!("moved.txt")));

    let first = git_in(cwd, &["rev-list", "--max-parents=0", "HEAD"]).trim().to_owned();
    panel.ask("commit", json!({ "message": "move" })).await;
    let moved = git_in(cwd, &["rev-parse", "HEAD"]).trim().to_owned();
    assert_eq!(panel.ask("versions", json!({ "file": "moved.txt", "oldFile": "a.txt", "commit": moved })).await, json!({ "before": "1\n2\n3\n", "after": "1\n2\n3\n" }));
    assert_eq!(panel.ask("versions", json!({ "file": "a.txt", "commit": moved })).await, json!({ "before": "1\n2\n3\n", "after": null }));
    assert_eq!(panel.ask("versions", json!({ "file": "a.txt", "commit": first })).await, json!({ "before": null, "after": "1\n" }));
    assert!(panel.try_ask("versions", json!({ "file": "a.txt", "commit": "--output=x" })).await.is_err());
}

#[tokio::test]
async fn discarding_keeps_what_is_staged_and_stays_in_the_repository() {
    let Setup { mut ws, _server, _dir, .. } = setup().await;
    let dir = repo();
    let cwd = dir.path();
    let mut panel = Panel { ws: &mut ws, cwd };
    write(cwd, "a.txt", "2\n");
    git_in(cwd, &["add", "a.txt"]);
    write(cwd, "a.txt", "3\n");
    write(cwd, "new/x.txt", "x\n");
    panel.ask("discard", json!({ "files": ["a.txt", "new/x.txt"] })).await;
    assert_eq!((std::fs::read_to_string(cwd.join("a.txt")).unwrap().as_str(), cwd.join("new/x.txt").exists()), ("2\n", false));
    assert_eq!(panel.changes().await, ["staged modified a.txt"]);
    for file in ["../x", "/etc/hosts", ".git/config", ""] {
        assert!(panel.try_ask("discard", json!({ "files": [file] })).await.is_err(), "{file}");
        assert!(panel.try_ask("versions", json!({ "file": file })).await.is_err(), "{file}");
    }
    assert!(panel.try_ask("discard", json!({ "files": [] })).await.is_err());
    assert!(cwd.join(".git/config").exists());
}

#[tokio::test]
async fn a_conflict_is_compared_with_the_current_branch_and_resolved_by_staging() {
    let Setup { mut ws, _server, _dir, .. } = setup().await;
    let dir = repo();
    let cwd = dir.path();
    git_in(cwd, &["checkout", "-qb", "other"]);
    write(cwd, "a.txt", "theirs\n");
    git_in(cwd, &["commit", "-qam", "theirs"]);
    git_in(cwd, &["checkout", "-q", "main"]);
    write(cwd, "a.txt", "ours\n");
    git_in(cwd, &["commit", "-qam", "ours"]);
    let merge = std::process::Command::new("git").args(["merge", "-q", "other"]).current_dir(cwd).output().unwrap();
    assert!(!merge.status.success());

    let mut panel = Panel { ws: &mut ws, cwd };
    assert_eq!(panel.changes().await, ["conflicted conflicted a.txt"]);
    assert_eq!(panel.ask("status", json!({})).await["operation"], "merge");
    assert_eq!(panel.ask("versions", json!({ "file": "a.txt" })).await["before"], "ours\n");
    write(cwd, "a.txt", "both\n");
    panel.ask("stage", json!({ "files": ["a.txt"] })).await;
    assert_eq!(panel.changes().await, ["staged modified a.txt"]);
    assert_eq!(panel.ask("status", json!({})).await["operation"], "merge");
    panel.ask("continue", json!({})).await;
    assert_eq!(panel.ask("status", json!({})).await["operation"], Value::Null);
    assert_eq!(git_in(cwd, &["rev-list", "--count", "--merges", "HEAD"]).trim(), "1");
}

#[tokio::test]
async fn unstaging_before_the_first_commit() {
    let Setup { mut ws, _server, _dir, .. } = setup().await;
    let dir = tempfile::TempDir::new().unwrap();
    git_in(dir.path(), &["init", "-q", "-b", "main"]);
    write(dir.path(), "a.txt", "a\n");
    let mut panel = Panel { ws: &mut ws, cwd: dir.path() };
    panel.ask("stage", json!({})).await;
    assert_eq!(panel.changes().await, ["staged added a.txt"]);
    panel.ask("unstage", json!({})).await;
    assert_eq!(panel.changes().await, ["untracked untracked a.txt"]);
}

#[tokio::test]
async fn syncing_with_the_remote() {
    let Setup { mut ws, _server, _dir, .. } = setup().await;
    let (dir, folder) = (repo(), tempfile::TempDir::new().unwrap());
    let (cwd, bare, other) = (dir.path(), folder.path().join("remote.git"), folder.path().join("other"));
    git_in(folder.path(), &["init", "-q", "--bare", "-b", "main", "remote.git"]);
    git_in(cwd, &["remote", "add", "origin", bare.to_str().unwrap()]);
    git_in(cwd, &["config", "pull.rebase", "false"]);
    let mut panel = Panel { ws: &mut ws, cwd };
    // A branch without an upstream gets one.
    panel.ask("push", json!({})).await;
    git_in(folder.path(), &["clone", "-q", "remote.git", "other"]);
    write(&other, "o.txt", "o\n");
    git_in(&other, &["add", "."]);
    git_in(&other, &["commit", "-qm", "theirs"]);
    git_in(&other, &["push", "-q"]);
    write(cwd, "w.txt", "w\n");
    git_in(cwd, &["add", "."]);
    git_in(cwd, &["commit", "-qm", "ours"]);
    panel.ask("fetch", json!({})).await;
    let read = panel.ask("status", json!({})).await;
    assert_eq!((&read["upstream"], &read["ahead"], &read["behind"]), (&json!("origin/main"), &json!(1), &json!(1)));
    panel.ask("sync", json!({})).await;
    assert!(cwd.join("o.txt").exists());
    assert_eq!(git_in(&bare, &["rev-parse", "main"]), git_in(cwd, &["rev-parse", "HEAD"]));
}

#[tokio::test]
async fn every_tool_answers() {
    let Setup { mut ws, _server, _dir, .. } = setup().await;
    let dir = repo();
    let cwd = dir.path();
    let options = json!({ "showStashes": true, "showTags": true, "includeReflogs": false, "firstParentOnly": false, "hiddenRemotes": [] });
    let request = json!({ "worktreePath": cwd, "refs": null, "showRemoteBranches": true, "limit": 300, "options": options });
    let log = ok(&mut ws, 6, "daily.call", json!({ "tool": "gitGraph", "action": "log", "args": [request] })).await;
    assert!(log.to_string().contains("init"), "{log}");
    let sftp = ok(&mut ws, 7, "daily.call", json!({ "tool": "sftp", "action": "getState", "args": [{ "workspacePath": cwd }] })).await;
    assert!(sftp.is_object(), "{sftp}");
    let bad = call(&mut ws, 8, "daily.call", json!({ "tool": "pms", "action": "nope", "args": [] })).await;
    assert_eq!(zerux_protocol::schema::check("daily.call", zerux_protocol::schema::Part::Error, &bad["exit"]["cause"][0]["error"]), Vec::<String>::new(), "{bad}");
}
