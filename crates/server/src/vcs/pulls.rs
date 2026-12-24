//! Pull requests opened by the user: `git.resolvePullRequest` and `git.preparePullRequestThread`,
//! which checks one out here or in a worktree of its own.

use std::path::{Path, PathBuf};

use serde_json::{Value, json};
use zerux_protocol::Exit;

use super::actions::manager_error;
use super::git;
use super::host::{Host, Pull};
use super::refs;
use super::status::Remotes;
use crate::State;

pub async fn command(state: &State, tag: &str, payload: &Value) -> Exit {
    let (Some(cwd), Some(reference)) = (payload["cwd"].as_str(), payload["reference"].as_str()) else { return Exit::die(format!("{tag} needs cwd and reference")) };
    let cwd = PathBuf::from(cwd);
    let operation = tag.strip_prefix("git.").unwrap_or(tag);
    let found = async {
        let host = Host::of(state, &cwd, None).await?;
        let pull = host.view(reference).await?;
        Ok::<_, String>((host, pull))
    };
    let (host, pull) = match found.await {
        Ok(found) => found,
        Err(detail) => return Exit::fail(manager_error(operation, &cwd, detail)),
    };
    let result = match (tag, payload["mode"].as_str()) {
        ("git.resolvePullRequest", _) => Ok(json!({ "pullRequest": pull.resolved() })),
        (_, Some("local")) => local(&cwd, &host, &pull).await,
        _ => worktree(state, &cwd, &host, &pull).await,
    };
    match result {
        Ok(value) => Exit::Success { value },
        Err(detail) => Exit::fail(manager_error(operation, &cwd, detail)),
    }
}

async fn git_ok(cwd: &Path, args: &[&str]) -> Result<String, String> {
    let output = git::run(cwd, args, None).await?;
    if output.ok() { Ok(output.stdout.trim().to_owned()) } else { Err(git::detail(&output, "git failed")) }
}

async fn local(cwd: &Path, host: &Host, pull: &Pull) -> Result<Value, String> {
    let changed = git_ok(cwd, &["status", "--porcelain", "--untracked-files=no"]).await?;
    if !changed.is_empty() {
        return Err(format!("Commit or stash your changes before checking out #{} here, or open it in a worktree.", pull.number));
    }
    host.checkout(pull.number).await?;
    let branch = git_ok(cwd, &["symbolic-ref", "--quiet", "--short", "HEAD"]).await.unwrap_or_else(|_| pull.head.clone());
    Ok(json!({ "pullRequest": pull.resolved(), "branch": branch, "worktreePath": null }))
}

async fn worktree(state: &State, cwd: &Path, host: &Host, pull: &Pull) -> Result<Value, String> {
    let remote = Remotes::read(cwd).await.primary().map(|(name, _)| name.clone()).ok_or("This repository has no remote.")?;
    // The pull request's own ref names its head for forks and deleted branches too.
    let fetched = format!("refs/zerux/pulls/{}", pull.number);
    git_ok(cwd, &["fetch", "--quiet", "--no-tags", "--", &remote, &format!("+{}:{fetched}", host.kind.head_ref(pull.number))]).await?;
    let target = git_ok(cwd, &["rev-parse", "--verify", &fetched]).await?;
    let _ = git::run(cwd, &["update-ref", "-d", &fetched], git::READ).await;
    // A fork's branch may share its name with one of ours.
    let branch = if pull.cross_repository { format!("pull/{}/{}", pull.number, pull.head) } else { pull.head.clone() };
    let full = format!("refs/heads/{branch}");

    let checked_out = refs::worktree_paths(cwd).await.remove(&branch);
    let path = match checked_out {
        Some(path) => {
            let main = git_ok(cwd, &["rev-parse", "--show-toplevel"]).await?;
            if Path::new(&path) == Path::new(&main) {
                return Err(format!("{branch} is already checked out in this project's folder. Open the {} there, or switch that folder to another branch first.", host.kind.short_label()));
            }
            // Local commits stay: the folder only moves forward.
            let _ = git::run(Path::new(&path), &["merge", "--quiet", "--ff-only", &target], None).await;
            path
        }
        None => {
            if git::read(cwd, &["rev-parse", "--verify", "--quiet", &full]).await.is_none() {
                git_ok(cwd, &["branch", "--no-track", "--", &branch, &target]).await?;
            } else if git::read(cwd, &["merge-base", "--is-ancestor", &full, &target]).await.is_some() {
                git_ok(cwd, &["update-ref", &full, &target]).await?;
            }
            if !pull.cross_repository && git::run(cwd, &["fetch", "--quiet", "--", &remote, &pull.head], Some(super::FETCH_TIMEOUT)).await.is_ok_and(|o| o.ok()) {
                let _ = git::run(cwd, &["branch", &format!("--set-upstream-to={remote}/{}", pull.head), &branch], git::READ).await;
            }
            let request = json!({ "refName": branch, "path": null });
            match refs::create_worktree(state, cwd, &request).await {
                Exit::Success { value } => value["worktree"]["path"].as_str().unwrap_or_default().to_owned(),
                Exit::Failure { cause } => return Err(serde_json::to_value(&cause).ok().and_then(|c| c[0]["error"]["detail"].as_str().map(str::to_owned)).unwrap_or_else(|| "git worktree add failed".to_owned())),
            }
        }
    };
    let head = git_ok(Path::new(&path), &["rev-parse", "HEAD"]).await?;
    Ok(json!({ "pullRequest": pull.resolved(), "branch": branch, "worktreePath": path, "isOnPullRequestHead": head == target }))
}
