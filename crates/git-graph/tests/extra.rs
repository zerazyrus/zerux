//! Actions, commit files/diff and repo root of the graph.

mod common;

use std::path::Path;
use std::process::Command;

use common::*;
use serde_json::{Value, json};
use zerux_git_graph::Service;

fn service(tmp: &Path) -> Service {
    Service::new(tmp.join("data"))
}

fn out(cwd: &Path, args: &[&str]) -> String {
    let o = Command::new("git").args(args).current_dir(cwd).output().unwrap();
    String::from_utf8_lossy(&o.stdout).trim().to_string()
}

async fn act(svc: &Service, repo: &Path, action: Value) -> Result<Value, String> {
    svc.invoke("action", vec![json!({ "worktreePath": repo, "action": action })]).await
}

/// main: a → b → merge(c on side); side branch `side`, file renamed in b.
fn small_repo(root: &Path) -> std::path::PathBuf {
    let repo = root.join("repo");
    std::fs::create_dir_all(&repo).unwrap();
    init(&repo);
    let t = 1_700_000_000;
    commit(&repo, "a.txt", "one\ntwo\n", "A", t);
    git(&repo, &["mv", "a.txt", "renamed.txt"], t);
    commit(&repo, "renamed.txt", "one\ntwo\nthree\n", "B", t + 10);
    git(&repo, &["checkout", "-q", "-b", "side", "HEAD~1"], t);
    commit(&repo, "s.txt", "s\n", "C", t + 20);
    git(&repo, &["checkout", "-q", "main"], t);
    git(&repo, &["merge", "-q", "--no-ff", "-m", "Merge side", "side"], t + 30);
    repo
}

#[tokio::test]
async fn branch_tag_rebase_actions() {
    let tmp = tempfile::tempdir().unwrap();
    let repo = small_repo(tmp.path());
    let svc = service(tmp.path());

    act(&svc, &repo, json!({ "kind": "renameBranch", "name": "side", "newName": "side2" })).await.unwrap();
    assert_eq!(out(&repo, &["branch", "--list", "side*", "--format=%(refname:short)"]), "side2");
    let err = act(&svc, &repo, json!({ "kind": "renameBranch", "name": "side2", "newName": "-x" })).await;
    assert_eq!(err, Err("Invalid branch name: -x".into()));

    let head = out(&repo, &["rev-parse", "HEAD"]);
    act(&svc, &repo, json!({ "kind": "createTag", "name": "v1", "commit": head, "message": "  " })).await.unwrap();
    act(&svc, &repo, json!({ "kind": "createTag", "name": "v2", "commit": head, "message": "Release 2" })).await.unwrap();
    assert_eq!(out(&repo, &["cat-file", "-t", "v1"]), "commit");
    assert_eq!(out(&repo, &["cat-file", "-t", "v2"]), "tag");
    assert_eq!(out(&repo, &["tag", "-l", "--format=%(contents:subject)", "v2"]), "Release 2");
    act(&svc, &repo, json!({ "kind": "deleteTag", "name": "v1" })).await.unwrap();
    assert_eq!(out(&repo, &["tag", "-l"]), "v2");
    let err = act(&svc, &repo, json!({ "kind": "createTag", "name": "v3", "commit": "HEAD" })).await;
    assert_eq!(err, Err("Invalid commit: HEAD".into()));

    // Rebase a new commit on side2 onto main.
    git(&repo, &["checkout", "-q", "side2"], 0);
    commit(&repo, "t.txt", "t\n", "D", 1_700_000_100);
    act(&svc, &repo, json!({ "kind": "rebase", "ref": "main" })).await.unwrap();
    assert_eq!(out(&repo, &["rev-parse", "HEAD~1"]), head);
    assert!(act(&svc, &repo, json!({ "kind": "rebase", "ref": "nope" })).await.is_err());
}

#[tokio::test]
async fn push_pull_and_delete_remote_branch() {
    let tmp = tempfile::tempdir().unwrap();
    let repo = small_repo(tmp.path());
    let bare = tmp.path().join("bare.git");
    git(tmp.path(), &["init", "-q", "--bare", bare.to_str().unwrap()], 0);
    git(&repo, &["remote", "add", "origin", bare.to_str().unwrap()], 0);
    let svc = service(tmp.path());

    act(&svc, &repo, json!({ "kind": "push", "remote": "origin", "ref": "main", "setUpstream": true })).await.unwrap();
    assert_eq!(out(&repo, &["rev-parse", "--abbrev-ref", "main@{upstream}"]), "origin/main");
    act(&svc, &repo, json!({ "kind": "push", "remote": "origin", "ref": "side" })).await.unwrap();
    assert_eq!(out(&bare, &["branch", "--format=%(refname:short)"]), "main\nside");
    act(&svc, &repo, json!({ "kind": "deleteRemoteBranch", "remote": "origin", "branch": "side" })).await.unwrap();
    assert_eq!(out(&bare, &["branch", "--format=%(refname:short)"]), "main");

    // Someone else pushes; pull brings it in.
    let other = tmp.path().join("other");
    git(tmp.path(), &["clone", "-q", "-b", "main", bare.to_str().unwrap(), "other"], 0);
    git(&other, &["config", "user.name", "O"], 0);
    git(&other, &["config", "user.email", "o@example.com"], 0);
    commit(&other, "o.txt", "o\n", "Other", 1_700_000_200);
    git(&other, &["push", "-q", "origin", "main"], 0);
    act(&svc, &repo, json!({ "kind": "pull" })).await.unwrap();
    assert_eq!(out(&repo, &["log", "-1", "--format=%s"]), "Other");
    let err = act(&svc, &repo, json!({ "kind": "pull", "remote": "origin", "branch": "a b" })).await;
    assert_eq!(err, Err("Invalid branch name: a b".into()));
}

#[tokio::test]
async fn commit_files_diff_and_repo_root() {
    let tmp = tempfile::tempdir().unwrap();
    let repo = small_repo(tmp.path());
    let svc = service(tmp.path());
    let files = |commit: String| {
        svc.invoke("commitFiles", vec![json!({ "worktreePath": repo, "commit": commit })])
    };

    let root = files(out(&repo, &["rev-parse", "main~1~1"])).await.unwrap();
    assert_eq!(root, json!([{ "path": "a.txt", "status": "added", "added": 2, "removed": 0 }]));
    let renamed = files(out(&repo, &["rev-parse", "main~1"])).await.unwrap();
    assert_eq!(
        renamed,
        json!([{ "path": "renamed.txt", "oldPath": "a.txt", "status": "renamed", "added": 1, "removed": 0 }])
    );
    // A merge lists what it brought in over its first parent.
    let merge = files(out(&repo, &["rev-parse", "main"])).await.unwrap();
    assert_eq!(merge, json!([{ "path": "s.txt", "status": "added", "added": 1, "removed": 0 }]));
    assert_eq!(files("zz".into()).await, Err("Invalid commit: zz".into()));

    let diff = svc
        .invoke(
            "commitDiff",
            vec![json!({ "worktreePath": repo, "commit": out(&repo, &["rev-parse", "main~1"]), "file": "renamed.txt", "oldFile": "a.txt" })],
        )
        .await
        .unwrap();
    let text = diff["text"].as_str().unwrap();
    assert!(text.contains("rename from a.txt") && text.contains("+three"), "{text}");
    assert_eq!(diff["truncated"], false);

    let linked = tmp.path().join("linked");
    git(&repo, &["worktree", "add", "-q", linked.to_str().unwrap(), "side"], 0);
    let expected = std::fs::canonicalize(&repo).unwrap();
    for cwd in [&repo, &linked] {
        let root = svc.invoke("repoRoot", vec![json!({ "worktreePath": cwd })]).await.unwrap();
        assert_eq!(std::fs::canonicalize(root.as_str().unwrap()).unwrap(), expected);
    }
}
