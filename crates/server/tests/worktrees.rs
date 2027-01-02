//! Threads that start in a worktree of their own, and projects made from nothing or cloned.

mod common;

use std::path::{Path, PathBuf};
use std::time::Duration;

use common::*;
use serde_json::{Value, json};
use zerux_protocol::schema::{Part, check};

fn script(command: &str, is_async: bool) -> Value {
    json!([{ "id": "setup", "name": "Setup", "command": command, "icon": "configure", "runOnWorktreeCreate": true, "async": is_async }])
}

fn launch(thread: &str, strategy: Value, text: Option<&str>) -> Value {
    let mut launch = json!({
        "commandId": format!("l-{thread}"), "projectId": "p1", "threadId": thread, "title": "T", "modelSelection": { "instanceId": "claudeAgent", "model": "default" },
        "runtimeMode": "full-access", "interactionMode": "default", "workspaceStrategy": strategy,
    });
    if let Some(text) = text {
        launch["initialMessage"] = json!({ "messageId": format!("m-{thread}"), "text": text, "attachments": [] });
    }
    launch
}

async fn dispatch(ws: &mut Socket, command: Value) -> Value {
    assert_eq!(check("orchestration.dispatchCommand", Part::Payload, &command), Vec::<String>::new(), "{command}");
    call(ws, 60, "orchestration.dispatchCommand", command).await
}

async fn set_script(ws: &mut Socket, id: &str, scripts: Value) {
    ok(ws, 40, "projects.mutate", json!({ "type": "project.update", "commandId": id, "projectId": "p1", "scripts": scripts })).await;
}

fn worktrees(repo: &Path) -> usize {
    git_in(repo, &["worktree", "list"]).lines().count()
}

#[tokio::test]
async fn a_thread_works_in_its_own_worktree_once_its_setup_ran() {
    let Setup { repo, mut ws, _server, _dir, .. } = setup().await;
    // Scripts are in the language of the system's shell.
    let command = if cfg!(windows) { "\"it's $env:ZERUX_PROJECT_ROOT\" | Out-File -Encoding ascii made.txt\necho second line" } else { "echo \"it's $ZERUX_PROJECT_ROOT\" > made.txt\necho second line" };
    set_script(&mut ws, "s1", script(command, false)).await;
    let launched = ok(&mut ws, 3, "orchestration.launchThread", launch("t1", json!({ "type": "worktree", "baseRef": "main" }), Some("hello"))).await;
    assert_eq!((run(&launched["projection"], 0), &launched["projection"]["runs"][0]["workspacePreparation"]["type"]), ("preparing", &json!("worktree")));
    let done = until(&mut ws, "t1", "the run ends", |p| run(p, 0) == "completed").await;
    let folder = PathBuf::from(done["thread"]["worktreePath"].as_str().unwrap());
    assert_eq!(std::fs::read_to_string(folder.join("made.txt")).unwrap().trim_end(), format!("it's {}", repo.display()));
    // Its files open and save, though the folder is among the server's own.
    ok(&mut ws, 8, "projects.writeFile", json!({ "cwd": folder, "relativePath": "saved.txt", "contents": "kept" })).await;
    assert_eq!(ok(&mut ws, 9, "projects.readFile", json!({ "cwd": folder, "relativePath": "saved.txt" })).await["contents"], "kept");
    // The stand-in branch got the name the model gave.
    let branch = git_in(&folder, &["branch", "--show-current"]);
    assert_eq!((done["thread"]["branch"].as_str(), branch.trim().contains("written")), (Some(branch.trim()), true), "{branch}: {}", done["turnItems"]);
    assert!(git_in(&repo, &["branch"]).lines().all(|line| line.contains("main") || line.contains("written")));
    let said = done["turnItems"].to_string();
    assert!(said.contains(&*folder.to_string_lossy()) || said.contains("Claude"), "{said}");
    let ready = done["turnItems"].as_array().unwrap().iter().find(|item| item["input"] == "Preparing workspace").unwrap();
    assert_eq!((ready["status"].as_str(), ready["title"].as_str()), (Some("completed"), Some("Workspace ready")));
    assert_eq!(check("subscribeWorktreeSetup", Part::Success, &Value::Null), Vec::<String>::new());

    // A folder without a repository is worked in as it is, and a named branch is kept.
    ok(&mut ws, 4, "orchestration.launchThread", launch("t2", json!({ "type": "worktree", "baseRef": "gone", "branch": "mine" }), Some("hello"))).await;
    let done = until(&mut ws, "t2", "the second run ends", |p| run(p, 0) == "completed").await;
    assert_eq!(done["thread"]["branch"], "mine");
}

#[tokio::test]
async fn a_failed_setup_is_tried_again_and_a_stopped_one_leaves_nothing() {
    let Setup { root, repo, mut ws, _server, _dir } = setup().await;
    let flag = root.join("go");
    let command = if cfg!(windows) {
        format!("if (!(Test-Path '{}')) {{ echo 'no flag'; exit 3 }}", flag.display())
    } else {
        format!("test -f '{}' || {{ echo no flag; exit 3; }}", flag.display())
    };
    set_script(&mut ws, "s1", script(&command, false)).await;
    let own = |branch: &str| json!({ "type": "worktree", "baseRef": "main", "branch": branch });
    ok(&mut ws, 3, "orchestration.launchThread", launch("t1", own("first"), Some("hello"))).await;
    let failed = until(&mut ws, "t1", "the setup fails", |p| run(p, 0) == "failed").await;
    let error = failed["turnItems"].as_array().unwrap().iter().find(|item| item["type"] == "error").unwrap();
    assert_eq!((error["failure"]["code"].as_str(), error["failure"]["message"].as_str()), (Some("workspace_preparation_failed"), Some("Workspace preparation failed: Setup script exited with 3.")));
    let folder = failed["thread"]["worktreePath"].clone();
    assert!(folder.is_string());

    std::fs::write(&flag, "").unwrap();
    let retry = |n: u32, thread: &str, run: &Value| json!({ "type": "prepared-run.retry", "commandId": format!("r{n}"), "threadId": thread, "runId": run });
    let reply = dispatch(&mut ws, retry(1, "t1", &failed["runs"][0]["id"])).await;
    assert_eq!(reply["exit"]["_tag"], "Success", "{reply}");
    let done = until(&mut ws, "t1", "the retry goes through", |p| run(p, 0) == "completed").await;
    assert_eq!((&done["thread"]["worktreePath"], worktrees(&repo)), (&folder, 2));
    assert_eq!(dispatch(&mut ws, retry(2, "t1", &failed["runs"][0]["id"])).await["exit"]["_tag"], "Failure");

    // Stopped in its setup script: the worktree and its branch go, and what follows waits.
    set_script(&mut ws, "s2", script("sleep 60", false)).await;
    ok(&mut ws, 4, "orchestration.launchThread", launch("t2", own("second"), Some("hello"))).await;
    until(&mut ws, "t2", "the worktree is there", |p| p["thread"]["worktreePath"].is_string()).await;
    assert_eq!(ok(&mut ws, 5, "worktreeSetup.cancel", json!({ "threadId": "t2" })).await["cancelled"], true);
    let stopped = until(&mut ws, "t2", "the worktree is gone", |p| run(p, 0) == "interrupted" && p["thread"]["worktreePath"].is_null()).await;
    assert_eq!((worktrees(&repo), git_in(&repo, &["branch", "--list", "second"]).as_str()), (2, ""));
    let next = json!({
        "type": "message.dispatch", "commandId": "n1", "threadId": "t2", "messageId": "n1", "text": "context", "attachments": [], "createdBy": "user", "creationSource": "web",
        "modelSelection": { "instanceId": "claudeAgent", "model": "default" }, "dispatchMode": { "type": "start_immediately" },
    });
    let reply = dispatch(&mut ws, next).await;
    assert_eq!(reply["exit"]["_tag"], "Success", "{reply}");
    let waiting = ok(&mut ws, 6, "orchestration.getThreadProjection", json!({ "threadId": "t2" })).await;
    assert_eq!((run(&waiting, 1), &waiting["runs"][1]["queueHeld"]), ("queued", &json!(true)));
    set_script(&mut ws, "s3", json!([])).await;
    let reply = dispatch(&mut ws, retry(3, "t2", &stopped["runs"][0]["id"])).await;
    assert_eq!(reply["exit"]["_tag"], "Success", "{reply}");
    let done = until(&mut ws, "t2", "both runs end", |p| run(p, 0) == "completed" && run(p, 1) == "completed").await;
    assert_eq!((done["thread"]["branch"].as_str(), worktrees(&repo)), (Some("second"), 3));

    // An existing branch cannot be made again; the worktree of the other thread stays.
    ok(&mut ws, 7, "orchestration.launchThread", launch("t3", own("second"), Some("hello"))).await;
    let failed = until(&mut ws, "t3", "the branch is refused", |p| run(p, 0) == "failed").await;
    assert_eq!((failed["thread"]["worktreePath"].is_null(), worktrees(&repo)), (true, 3));
    assert!(!git_in(&repo, &["branch", "--list", "second"]).is_empty());
}

#[tokio::test]
async fn projects_are_made_cloned_and_moved_between() {
    let Setup { root, repo, mut ws, _server, _dir } = setup().await;
    // Without a repository there is no worktree to make.
    let plain = root.join("plain");
    std::fs::create_dir_all(&plain).unwrap();
    ok(&mut ws, 3, "projects.mutate", json!({ "type": "project.create", "commandId": "p2", "projectId": "p2", "title": "Plain", "workspaceRoot": plain })).await;
    let mut input = launch("plain", json!({ "type": "worktree", "baseRef": "main" }), Some("hello"));
    input["projectId"] = json!("p2");
    ok(&mut ws, 4, "orchestration.launchThread", input).await;
    let done = until(&mut ws, "plain", "it runs in the folder", |p| run(p, 0) == "completed").await;
    assert!(done["thread"]["worktreePath"].is_null());

    // A thread without a project has a folder of its own, which can become a project.
    let scratch = ok(&mut ws, 5, "projects.ensureScratch", json!({})).await["projectId"].clone();
    assert_eq!(ok(&mut ws, 6, "projects.ensureScratch", json!({})).await["projectId"], scratch);
    let mut input = launch("loose", json!({ "type": "root" }), Some("Try a thing"));
    input["projectId"] = scratch.clone();
    ok(&mut ws, 7, "orchestration.launchThread", input).await;
    let done = until(&mut ws, "loose", "it ends", |p| run(p, 0) == "completed").await;
    let folder = done["thread"]["worktreePath"].as_str().unwrap().to_owned();
    assert!(folder.contains("try-a-thing") && Path::new(&folder).is_dir(), "{folder}");
    let promoted = ok(&mut ws, 8, "projects.createFromThread", json!({ "threadId": "loose" })).await["projectId"].clone();
    let moved = ok(&mut ws, 9, "orchestration.getThreadProjection", json!({ "threadId": "loose" })).await;
    assert_eq!((&moved["thread"]["projectId"], moved["thread"]["worktreePath"].is_null()), (&promoted, true));

    // A clone is a project at once; threads wait until it is there.
    let url = format!("file://{}", repo.display());
    let target = root.join("copy");
    ok(&mut ws, 10, "projectClone.start", json!({ "projectId": "p3", "title": "Copy", "remoteUrl": url, "destinationPath": target })).await;
    for _ in 0..200 {
        if target.join("a.txt").exists() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    let clones = call(&mut ws, 11, "subscribeProjectClones", json!({})).await;
    // Git for Windows ends the lines of a clone its own way.
    assert_eq!(std::fs::read_to_string(target.join("a.txt")).unwrap_or_default().trim_end(), "one", "{clones}");
}

fn repository(folder: &Path) {
    std::fs::create_dir_all(folder).unwrap();
    git_in(folder, &["init", "-q", "-b", "main"]);
    std::fs::write(folder.join("a.txt"), "a\n").unwrap();
    git_in(folder, &["add", "."]);
    git_in(folder, &["-c", "user.name=T", "-c", "user.email=t@t", "commit", "-qm", "one"]);
}

#[tokio::test]
async fn each_repository_of_a_project_gets_a_worktree_on_the_threads_branch() {
    let Setup { root, repo, mut ws, _server, _dir } = setup().await;
    // One inside the project, one beside it, and one the thread goes without at first.
    let (inside, beside, later) = (repo.join("packages/ui"), root.join("api"), root.join("later"));
    for folder in [&inside, &beside, &later] {
        repository(folder);
    }
    let tracked = json!([{ "path": beside, "name": "api" }, { "path": later, "name": "later" }]);
    ok(&mut ws, 3, "projects.mutate", json!({ "type": "project.update", "commandId": "u", "projectId": "p1", "trackedFolders": tracked })).await;
    git_in(&beside, &["branch", "mine"]);
    let strategy = json!({ "type": "worktree", "baseRef": "main", "branch": "mine", "repositories": [{ "path": inside }, { "path": beside }] });
    ok(&mut ws, 4, "orchestration.launchThread", launch("t1", strategy.clone(), Some("hello"))).await;
    let done = until(&mut ws, "t1", "the run ends", |p| run(p, 0) == "completed").await;
    let worktree = PathBuf::from(done["thread"]["worktreePath"].as_str().unwrap());
    assert_eq!(done["thread"]["branch"], "mine-2");
    let found = ok(&mut ws, 5, "workspace.taskFolder", json!({ "worktreePath": worktree })).await;
    assert_eq!(check("workspace.taskFolder", Part::Success, &found), Vec::<String>::new(), "{found}");
    let folder = PathBuf::from(found["taskFolder"]["root"].as_str().unwrap());
    assert_eq!(worktree, folder.join("repo"));
    for path in [&worktree, &worktree.join("packages/ui"), &folder.join("api")] {
        assert_eq!(git_in(path, &["branch", "--show-current"]).trim(), "mine-2");
    }

    let added = ok(&mut ws, 6, "workspace.addTaskFolderRepository", json!({ "threadId": "t1", "repositoryPath": later })).await;
    assert_eq!(check("workspace.addTaskFolderRepository", Part::Success, &added), Vec::<String>::new(), "{added}");
    assert!(folder.join("later/a.txt").exists() && added["repositories"].as_array().unwrap().len() == 3);

    // One that went missing comes back; local changes hold the whole folder.
    git_in(&beside, &["worktree", "remove", folder.join("api").to_str().unwrap()]);
    let again = json!({
        "type": "message.dispatch", "commandId": "m2", "threadId": "t1", "messageId": "m2", "text": "more", "attachments": [], "dispatchMode": { "type": "start-immediately" },
        "modelSelection": { "instanceId": "claudeAgent", "model": "default" }, "createdBy": "user", "creationSource": "web",
    });
    ok(&mut ws, 7, "orchestration.dispatchCommand", again).await;
    until(&mut ws, "t1", "the next run ends", |p| run(p, 1) == "completed").await;
    assert!(folder.join("api/a.txt").exists());
    std::fs::write(folder.join("api/new.txt"), "").unwrap();
    let remove = |force: bool| json!({ "cwd": repo, "path": worktree, "force": force });
    let refused = call(&mut ws, 8, "vcs.removeWorktree", remove(false)).await;
    assert_eq!(refused["exit"]["_tag"], "Failure", "{refused}");
    assert!(folder.join("later/a.txt").exists() && worktree.join("packages/ui").exists());
    std::fs::remove_file(folder.join("api/new.txt")).unwrap();
    // Left by the stand-in Claude.
    std::fs::remove_file(worktree.join(".fake-claude-sessions")).unwrap();
    ok(&mut ws, 9, "vcs.removeWorktree", remove(false)).await;
    assert!(!folder.exists());
    assert_eq!([&repo, &inside, &beside, &later].map(|repo| worktrees(repo)), [1; 4]);

    // A failure leaves nothing behind in any of them.
    set_script(&mut ws, "s1", script("sleep 30", false)).await;
    let mut other = strategy;
    other["branch"] = json!("other");
    ok(&mut ws, 10, "orchestration.launchThread", launch("t2", other, Some("hello"))).await;
    let begun = until(&mut ws, "t2", "the folder is there", |p| p["thread"]["worktreePath"].is_string()).await;
    let run_id = begun["runs"][0]["id"].clone();
    assert_eq!(dispatch(&mut ws, json!({ "type": "run.interrupt", "commandId": "i", "threadId": "t2", "runId": run_id })).await["exit"]["_tag"], "Success");
    until(&mut ws, "t2", "it stops", |p| run(p, 0) == "interrupted").await;
    for _ in 0..100 {
        if [&repo, &inside, &beside].iter().all(|repo| worktrees(repo) == 1 && !git_in(repo, &["branch"]).contains("other")) {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert_eq!([&repo, &inside, &beside].map(|repo| worktrees(repo)), [1; 3]);
    assert!(![&repo, &inside, &beside].iter().any(|repo| git_in(repo, &["branch"]).contains("other")));
}

#[tokio::test]
async fn a_folder_of_repositories_gets_a_worktree_of_links() {
    let Setup { root, mut ws, _server, _dir, .. } = setup().await;
    let work = root.join("work");
    repository(&work.join("api"));
    std::fs::write(work.join("notes.md"), "n").unwrap();
    ok(&mut ws, 3, "projects.mutate", json!({ "type": "project.create", "commandId": "c2", "projectId": "p2", "title": "Work", "workspaceRoot": work })).await;
    let mut request = launch("t1", json!({ "type": "worktree", "baseRef": "main", "branch": "mine" }), Some("hello"));
    request["projectId"] = json!("p2");
    ok(&mut ws, 4, "orchestration.launchThread", request).await;
    let done = until(&mut ws, "t1", "the run ends", |p| run(p, 0) == "completed").await;
    let worktree = PathBuf::from(done["thread"]["worktreePath"].as_str().unwrap());
    assert!(worktree.join("notes.md").is_symlink());
    assert_eq!(git_in(&worktree.join("api"), &["branch", "--show-current"]).trim(), "mine");
    std::fs::write(worktree.join("own.txt"), "").unwrap();
    let remove = |force: bool| json!({ "cwd": work, "path": worktree, "force": force });
    assert_eq!(call(&mut ws, 5, "vcs.removeWorktree", remove(false)).await["exit"]["_tag"], "Failure");
    ok(&mut ws, 6, "vcs.removeWorktree", remove(true)).await;
    assert!(!worktree.exists() && work.join("notes.md").exists() && work.join("api/a.txt").exists());
}
