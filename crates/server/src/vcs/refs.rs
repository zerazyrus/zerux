//! Branches and worktrees: `vcs.listRefs`, `switchRef`, `createRef`, `pull`, `init`,
//! `createWorktree`, `removeWorktree`.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use serde_json::{Value, json};
use zerux_protocol::Exit;

use super::git;
use super::status::{Remotes, default_branch};
use super::worktrees;
use crate::State;
use crate::text::setting;

const DEFAULT_LIMIT: usize = 100;
/// Byte length of the branch part of a worktree folder name.
const FOLDER_PREFIX_BYTES: usize = 23;

pub fn option_like(name: &str) -> bool {
    name.starts_with('-') && name != "-"
}

fn refuse_option_like(operation: &str, command: &str, cwd: &str, name: &str) -> Option<Exit> {
    option_like(name).then(|| Exit::fail(git::error(operation, command, cwd, "Ref names cannot start with '-'.")))
}

struct Ref {
    name: String,
    remote: Option<String>,
    upstream: Option<String>,
    date: i64,
    current: bool,
    default: bool,
    worktree: Option<String>,
}

/// `git worktree list --porcelain`: the folder each branch is checked out in.
pub async fn worktree_paths(cwd: &Path) -> HashMap<String, String> {
    let text = git::read(cwd, &["worktree", "list", "--porcelain"]).await.unwrap_or_default();
    let mut paths = HashMap::new();
    let mut folder: Option<&str> = None;
    for line in text.lines() {
        if let Some(path) = line.strip_prefix("worktree ") {
            folder = Some(path);
        } else if let (Some(branch), Some(path)) = (line.strip_prefix("branch refs/heads/"), folder) {
            paths.insert(branch.to_owned(), crate::paths::native(path));
        }
    }
    paths
}

fn fold(text: &str) -> String {
    text.to_lowercase()
}

/// `vcs.listRefs`.
pub async fn list(cwd: &Path, payload: &Value) -> Exit {
    let not_repo = json!({ "refs": [], "isRepo": false, "hasPrimaryRemote": false, "nextCursor": null, "totalCount": 0 });
    let Some(top) = git::read(cwd, &["rev-parse", "--show-toplevel"]).await.filter(|_| cwd.is_dir()) else {
        return Exit::Success { value: not_repo };
    };
    let listing_args = ["for-each-ref", "--format=%(refname)%09%(committerdate:unix)%09%(symref)%09%(upstream:short)", "refs/heads", "refs/remotes"];
    let current_args = ["symbolic-ref", "--quiet", "--short", "HEAD"];
    let (listing, remotes, worktrees, current) = tokio::join!(git::read(cwd, &listing_args), Remotes::read(cwd), worktree_paths(cwd), git::read(cwd, &current_args));
    let current = current.map(|c| c.trim().to_owned());
    let default = default_branch(cwd, &remotes).await;
    let primary = remotes.primary().map(|(n, _)| n.clone());
    let remote_names: Vec<&str> = remotes.names.iter().map(|(n, _)| n.as_str()).collect();
    let mut refs: Vec<Ref> = Vec::new();
    for line in listing.unwrap_or_default().lines() {
        let mut fields = line.split('\t');
        let (Some(full), date, symref, upstream) = (fields.next(), fields.next(), fields.next(), fields.next()) else { continue };
        if symref.is_some_and(|s| !s.is_empty()) {
            continue;
        }
        let date = date.and_then(|d| d.parse().ok()).unwrap_or(0);
        if let Some(name) = full.strip_prefix("refs/heads/") {
            refs.push(Ref {
                name: name.to_owned(),
                remote: None,
                upstream: upstream.filter(|u| !u.is_empty()).map(str::to_owned),
                date,
                current: current.as_deref() == Some(name),
                default: default.as_deref() == Some(name),
                worktree: worktrees.get(name).cloned(),
            });
        } else if let Some(name) = full.strip_prefix("refs/remotes/") {
            // The longest configured remote name that prefixes the ref (remote names may hold `/`).
            let remote = remote_names.iter().filter(|r| name.starts_with(&format!("{r}/"))).max_by_key(|r| r.len()).map(|r| (*r).to_owned());
            let branch = remote.as_ref().map(|r| &name[r.len() + 1..]);
            refs.push(Ref {
                name: name.to_owned(),
                default: remote.is_some() && remote == primary && branch == default.as_deref(),
                remote,
                upstream: None,
                date,
                current: false,
                worktree: None,
            });
        }
    }
    // A branch with no commit yet is still the current one.
    if let Some(current) = &current
        && !refs.iter().any(|r| r.remote.is_none() && &r.name == current)
    {
        refs.push(Ref { name: current.clone(), remote: None, upstream: None, date: i64::MAX, current: true, default: default.as_deref() == Some(current), worktree: worktrees.get(current).cloned() });
    }
    let kind = payload["refKind"].as_str().unwrap_or("all");
    let matching_remotes = payload["includeMatchingRemoteRefs"].as_bool() == Some(true);
    let query = payload["query"].as_str().map(|q| fold(q.trim())).filter(|q| !q.is_empty());
    let locals: Vec<String> = refs.iter().filter(|r| r.remote.is_none()).map(|r| r.name.clone()).collect();
    let shown = |r: &Ref| -> bool {
        let remote_ok = match &r.remote {
            None => kind != "remote",
            Some(remote) => kind != "local" && (matching_remotes || !locals.iter().any(|l| r.name.len() == remote.len() + 1 + l.len() && r.name.ends_with(l.as_str()))),
        };
        remote_ok && query.as_ref().is_none_or(|q| fold(&r.name).contains(q))
    };
    let mut shown: Vec<&Ref> = refs.iter().filter(|r| shown(r)).collect();
    // Current, defaults, remote defaults, other locals, other remotes; newest commit first in each.
    let segment = |r: &Ref| match (r.remote.is_some(), r.current, r.default) {
        (false, true, _) => 0,
        (false, false, true) => 1,
        (true, _, true) => 2,
        (false, false, false) => 3,
        (true, _, false) => 4,
    };
    shown.sort_by(|a, b| segment(a).cmp(&segment(b)).then(b.date.cmp(&a.date)).then(a.name.cmp(&b.name)));
    let total = shown.len();
    let cursor = payload["cursor"].as_u64().map_or(0, |c| c as usize).min(total);
    let limit = payload["limit"].as_u64().map_or(DEFAULT_LIMIT, |l| l.max(1) as usize);
    let page: Vec<Value> = shown[cursor..(cursor + limit).min(total)]
        .iter()
        .map(|r| {
            let mut entry = json!({ "name": r.name, "current": r.current, "isDefault": r.default, "worktreePath": r.worktree });
            if let Some(remote) = &r.remote {
                entry["isRemote"] = json!(true);
                entry["remoteName"] = json!(remote);
            }
            if let Some(upstream) = &r.upstream {
                entry["upstreamRef"] = json!(upstream);
            }
            entry
        })
        .collect();
    let end = cursor + page.len();
    let at_root = dunce::canonicalize(cwd).ok().zip(dunce::canonicalize(top.trim()).ok()).map(|(a, b)| a == b);
    Exit::Success {
        value: json!({
            "isAtRepositoryRoot": at_root,
            "refs": page,
            "isRepo": true,
            "hasPrimaryRemote": !remotes.names.is_empty(),
            "nextCursor": if end < total { json!(end) } else { Value::Null },
            "totalCount": total,
        }),
    }
}

async fn exists(cwd: &Path, full: &str) -> bool {
    git::run(cwd, &["show-ref", "--verify", "--quiet", full], git::READ).await.is_ok_and(|o| o.ok())
}

/// `vcs.switchRef`: checks out a local branch, or a remote one through a tracking branch.
pub async fn switch(cwd: &Path, cwd_text: &str, name: &str) -> Exit {
    const OPERATION: &str = "GitVcsDriver.switchRef";
    if let Some(exit) = refuse_option_like(OPERATION, "git checkout", cwd_text, name) {
        return exit;
    }
    let local = exists(cwd, &format!("refs/heads/{name}")).await;
    let args: Vec<String> = if !local && exists(cwd, &format!("refs/remotes/{name}")).await {
        let remotes = Remotes::read(cwd).await;
        let short = remotes.names.iter().filter_map(|(r, _)| name.strip_prefix(&format!("{r}/"))).next().unwrap_or(name).to_owned();
        if exists(cwd, &format!("refs/heads/{short}")).await {
            vec!["checkout".into(), short, "--".into()]
        } else {
            vec!["checkout".into(), "--track".into(), name.to_owned(), "--".into()]
        }
    } else {
        vec!["checkout".into(), name.to_owned(), "--".into()]
    };
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    let result = git::run(cwd, &args, None).await;
    match &result {
        Ok(output) if output.ok() => {
            let branch = git::read(cwd, &["symbolic-ref", "--quiet", "--short", "HEAD"]).await.map(|b| b.trim().to_owned());
            Exit::Success { value: json!({ "refName": branch }) }
        }
        Ok(output) if output.stderr.contains("Your local changes to the following files would be overwritten by checkout") => Exit::fail(git::error(
            OPERATION,
            "git checkout",
            cwd_text,
            "Your local changes would be overwritten by switching branches. Commit, stash, or discard them, then switch again.",
        )),
        _ => git::failed(OPERATION, "git checkout", cwd_text, &result, "git checkout failed"),
    }
}

/// `vcs.createRef`: a new branch at HEAD, switched to when asked.
pub async fn create(cwd: &Path, cwd_text: &str, name: &str, switch_to: bool) -> Exit {
    const OPERATION: &str = "GitVcsDriver.createRef";
    if let Some(exit) = refuse_option_like(OPERATION, "git branch", cwd_text, name) {
        return exit;
    }
    let result = git::run(cwd, &["branch", "--", name], git::READ).await;
    if !result.as_ref().is_ok_and(git::Output::ok) {
        return git::failed(OPERATION, "git branch", cwd_text, &result, "git branch create failed");
    }
    if switch_to {
        if let exit @ Exit::Failure { .. } = switch(cwd, cwd_text, name).await {
            return exit;
        }
    }
    Exit::Success { value: json!({ "refName": name }) }
}

/// `vcs.pull`: fast-forward only.
pub async fn pull(cwd: &Path, cwd_text: &str) -> Exit {
    const OPERATION: &str = "GitVcsDriver.pullCurrentBranch";
    let Some(branch) = git::read(cwd, &["symbolic-ref", "--quiet", "--short", "HEAD"]).await.map(|b| b.trim().to_owned()) else {
        return Exit::fail(git::error(OPERATION, "git pull --ff-only", cwd_text, "Cannot pull from detached HEAD."));
    };
    let Some(upstream) = git::read(cwd, &["rev-parse", "--abbrev-ref", "--symbolic-full-name", "@{upstream}"]).await.map(|u| u.trim().to_owned()) else {
        return Exit::fail(git::error(OPERATION, "git pull --ff-only", cwd_text, "Current branch has no upstream configured. Push with upstream first."));
    };
    let before = git::read(cwd, &["rev-parse", "HEAD"]).await;
    let result = git::run(cwd, &["pull", "--ff-only"], None).await;
    if !result.as_ref().is_ok_and(git::Output::ok) {
        return git::failed(OPERATION, "git pull --ff-only", cwd_text, &result, "git pull failed");
    }
    let after = git::read(cwd, &["rev-parse", "HEAD"]).await;
    let same = before.is_some() && before == after;
    Exit::Success { value: json!({ "status": if same { "skipped_up_to_date" } else { "pulled" }, "refName": branch, "upstreamRef": upstream }) }
}

/// `vcs.init`.
pub async fn init(cwd: &Path, cwd_text: &str) -> Exit {
    let result = git::run(cwd, &["init"], git::READ).await;
    if result.as_ref().is_ok_and(git::Output::ok) {
        Exit::Success { value: Value::Null }
    } else {
        git::failed("GitVcsDriver.init", "git init", cwd_text, &result, "git init failed")
    }
}

/// Where a worktree for `branch` goes: `<base>/<repo>/<branch>-<hash>`.
pub fn worktree_folder(base: &Path, repo: &Path, common_dir: &str, branch: &str) -> PathBuf {
    let repo_name = repo.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "repo".to_owned());
    let flat = branch.replace('/', "-");
    let mut end = flat.len().min(FOLDER_PREFIX_BYTES);
    while !flat.is_char_boundary(end) {
        end -= 1;
    }
    let name = format!("{}-{}", &flat[..end], git::digest(&format!("{common_dir}\0{branch}")));
    let parent = base.join(repo_name);
    let mut folder = parent.join(&name);
    let mut n = 2;
    while folder.exists() {
        folder = parent.join(format!("{name}-{n}"));
        n += 1;
    }
    folder
}

/// `vcs.createWorktree`: a new folder checking out `refName`, or a new branch `newRefName`
/// started there and compared with `baseRefName`.
pub async fn create_worktree(state: &State, cwd: &Path, payload: &Value) -> Exit {
    let Some(start) = payload["refName"].as_str() else { return Exit::die("vcs.createWorktree needs refName") };
    let branch = payload["newRefName"].as_str().filter(|name| !name.is_empty());
    let root = cwd.to_string_lossy();
    let project = state.projects.store.active_by_root(&root).ok().flatten().map(|project| project.project_id);
    let submodules = setting(&state.settings.full(), project.as_deref(), "worktreeSubmodules");
    let request = worktrees::Request {
        cwd,
        start,
        branch,
        base: payload["baseRefName"].as_str().or(Some(start)).filter(|_| branch.is_some()),
        path: payload["path"].as_str().map(Path::new),
        submodules: submodules.as_str(),
    };
    match worktrees::create(&request, &super::worktrees_dir(state), &|_| {}).await {
        Ok(folder) => Exit::Success { value: json!({ "worktree": { "path": folder, "refName": branch.unwrap_or(start) } }) },
        Err(error) => Exit::fail(error),
    }
}

/// `vcs.removeWorktree`: the folder and its registration go; the branch stays.
pub async fn remove_worktree(cwd: &Path, cwd_text: &str, path: &str, force: bool) -> Exit {
    const OPERATION: &str = "GitVcsDriver.removeWorktree";
    const COMMAND: &str = "git worktree remove";
    let target = cwd.join(path);
    let target_text = target.to_string_lossy().into_owned();
    let mut args = vec!["worktree", "remove"];
    if force {
        args.push("--force");
    }
    args.extend(["--", &target_text]);
    let result = git::run(cwd, &args, None).await;
    match &result {
        Ok(output) if output.ok() => Exit::Success { value: Value::Null },
        // Already gone: forget it.
        Ok(output) if !target.exists() && (output.stderr.contains("is not a working tree") || output.stderr.contains("cannot remove working tree")) => {
            let _ = git::run(cwd, &["worktree", "prune"], git::READ).await;
            Exit::Success { value: Value::Null }
        }
        _ => git::failed(OPERATION, COMMAND, cwd_text, &result, "git worktree remove failed"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn worktree_folders_are_named_after_the_branch() {
        let base = tempfile::tempdir().unwrap();
        let first = worktree_folder(base.path(), Path::new("/src/zerux"), "/src/zerux/.git", "feature/a-very-long-branch-name-here");
        let name = first.file_name().unwrap().to_string_lossy().into_owned();
        assert!(first.starts_with(base.path().join("zerux")));
        assert!(name.starts_with("feature-a-very-long-bra-") && name.len() == 23 + 1 + 16, "{name}");
        std::fs::create_dir_all(&first).unwrap();
        let second = worktree_folder(base.path(), Path::new("/src/zerux"), "/src/zerux/.git", "feature/a-very-long-branch-name-here");
        assert_eq!(second.file_name().unwrap().to_string_lossy(), format!("{name}-2"));
        assert!(option_like("-x") && !option_like("-") && !option_like("main"));
    }
}
