//! Removes worktrees nothing needs any more, by the rules of the Storage settings: once an hour,
//! when the rules change, and when the user asks. The branch always stays, so no commit is lost,
//! and a thread that is used again gets its worktree back (`worktrees::restore`).

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use chrono::Utc;
use serde_json::{Value, json};
use tokio::sync::watch;
use zerux_protocol::Exit;

use crate::rpc::Reply;
use crate::text::setting;
use crate::threads::{array, now};
use crate::vcs::{self, git, host::Host};
use crate::{State, paths};

const EVERY: Duration = Duration::from_secs(60 * 60);
pub const DAY_MS: i64 = 24 * 60 * 60 * 1000;
const MAX_ENTRIES: usize = 200;

pub struct Storage {
    /// What the last sweep did.
    report: watch::Sender<Value>,
    /// One sweep at a time.
    sweeping: tokio::sync::Mutex<()>,
}

/// What became of a worktree: `removed`, `kept` or `failed`, and why.
type Outcome = (&'static str, String);

fn kept(why: impl Into<String>) -> Outcome {
    ("kept", why.into())
}

impl Storage {
    pub fn new() -> Storage {
        Storage { report: watch::channel(Value::Null).0, sweeping: Default::default() }
    }
}

/// The rules for a project's worktrees; None when cleaning up is off.
fn rules(state: &State, project_id: &str) -> Option<Value> {
    let settings = state.settings.full();
    let own = setting(&settings, Some(project_id), "worktreeCleanup");
    let rules = match own["mode"].as_str() {
        Some("off") => return None,
        Some("custom") => own["rules"].clone(),
        _ => settings.get("storageCleanup").cloned().unwrap_or_default(),
    };
    let on = !rules["worktreeAfterDays"].is_null()
        || !rules["worktreeSettledAfterDays"].is_null()
        || ["worktreeOnMerge", "worktreeOnDelete", "worktreeUnchanged"].iter().any(|key| rules[key] == true);
    on.then_some(rules)
}

pub fn ms(time: &Value) -> Option<i64> {
    chrono::DateTime::parse_from_rfc3339(time.as_str()?).ok().map(|time| time.timestamp_millis())
}

pub fn is_idle(thread: &Value) -> bool {
    thread["activeRunId"].is_null()
        && thread["activityRunStatus"].is_null()
        && thread["pendingRuntimeRequest"].is_null()
        && array(thread, "pendingBackgroundTasks").is_empty()
        && matches!(thread["status"].as_str(), Some("idle" | "completed" | "interrupted" | "failed" | "cancelled" | "rolled_back"))
}

/// Changed titles and the like are not activity.
pub fn last_activity(thread: &Value) -> i64 {
    ["createdAt", "latestUserMessageAt", "latestRunRequestedAt", "latestRunStartedAt", "latestRunCompletedAt"].iter().filter_map(|key| ms(&thread[*key])).max().unwrap_or(i64::MAX)
}

fn days(count: i64) -> String {
    if count == 1 { "1 day".to_owned() } else { format!("{count} days") }
}

/// The rule the threads of a worktree meet by their age alone.
fn aged(rules: &Value, threads: &[&Value], at: i64) -> Option<String> {
    if let Some(limit) = rules["worktreeAfterDays"].as_i64()
        && threads.iter().map(|thread| last_activity(thread)).max().is_some_and(|last| at.saturating_sub(last) >= limit * DAY_MS)
    {
        return Some(format!("Inactive for {}", days(limit)));
    }
    if let Some(limit) = rules["worktreeSettledAfterDays"].as_i64() {
        let settled: Option<Vec<i64>> = threads.iter().map(|thread| ms(&thread["settledAt"])).collect();
        if settled?.into_iter().max().is_some_and(|last| at - last >= limit * DAY_MS) {
            return Some(if limit == 0 { "Thread settled".to_owned() } else { format!("Settled for {}", days(limit)) });
        }
    }
    None
}

/// Bytes on disk of a folder's files, not following links.
fn size(folder: &Path) -> u64 {
    let (mut total, mut next) = (0, vec![folder.to_owned()]);
    while let Some(folder) = next.pop() {
        for entry in std::fs::read_dir(folder).into_iter().flatten().flatten() {
            let Ok(meta) = entry.metadata() else { continue };
            if meta.is_dir() {
                next.push(entry.path());
            } else {
                // A file linked elsewhere, as pnpm's are, stays on disk.
                total += crate::os::own_bytes(&meta);
            }
        }
    }
    total
}

/// Local files that keep the worktree under `keep`, the setting of that name.
async fn local_files(folder: &Path, keep: &str) -> Result<Option<String>, String> {
    let mut args = vec!["status", "--porcelain", "-z", "--ignore-submodules=none"];
    match keep {
        "any-local-files" => args.extend(["--untracked-files=normal", "--ignored"]),
        "tracked-changes" => args.push("--untracked-files=no"),
        _ => args.push("--untracked-files=normal"),
    }
    let output = git::run(folder, &args, git::READ).await?;
    if !output.ok() {
        return Err(git::detail(&output, "git status failed"));
    }
    Ok(output.stdout.split('\0').next().filter(|line| line.len() > 3).map(|line| format!("Has local changes ({})", &line[3..])))
}

/// Whether the branch has a commit no other branch has, here or on a remote.
async fn has_own_commits(folder: &Path, branch: &str) -> Result<bool, String> {
    let own = format!("--exclude={branch}");
    let output = git::run(folder, &["rev-list", "--max-count=1", "HEAD", "--not", &own, "--branches", "--remotes"], git::READ).await?;
    if output.ok() { Ok(!output.stdout.is_empty()) } else { Err(git::detail(&output, "git rev-list failed")) }
}

async fn is_merged(state: &State, folder: &Path, branch: &str) -> bool {
    let Ok(host) = Host::of(state, folder, None).await else { return false };
    host.pulls(branch).await.ok().and_then(|pulls| pulls.into_iter().next()).is_some_and(|pull| pull.state == "merged")
}

/// Removes the worktree when a rule says so and nothing would be lost.
async fn clean(state: &State, folder: &Path, repo: &Path, threads: &[&Value], rules: &Value) -> Result<Outcome, String> {
    if !folder.join(".git").is_file() {
        return Ok(kept("Not a linked worktree"));
    }
    if crate::task_folders::find(state, folder)?.is_some() {
        return Ok(kept("Holds several repositories"));
    }
    let live: Vec<&Value> = threads.iter().copied().filter(|thread| thread["deletedAt"].is_null()).collect();
    if live.iter().any(|thread| !is_idle(thread)) {
        return Ok(kept("Thread is working"));
    }
    if live.iter().any(|thread| !thread["pinnedAt"].is_null()) {
        return Ok(kept("Thread is pinned"));
    }
    let ids: Vec<&str> = threads.iter().filter_map(|thread| thread["id"].as_str()).collect();
    if state.terminals.shells().values().any(|(thread, _)| ids.contains(&thread.as_str())) {
        return Ok(kept("A terminal is open in it"));
    }
    let branch = vcs::worktrees::current_branch(folder).await;
    let why = if live.is_empty() {
        if rules["worktreeOnDelete"] != true {
            return Ok(kept("Its thread was deleted"));
        }
        "Thread deleted".to_owned()
    } else if let Some(why) = aged(rules, &live, Utc::now().timestamp_millis()) {
        why
    } else if let Some(branch) = &branch
        && rules["worktreeOnMerge"] == true
        && is_merged(state, folder, branch).await
    {
        "Pull request merged".to_owned()
    } else if let Some(branch) = &branch
        && rules["worktreeUnchanged"] == true
        && !has_own_commits(folder, branch).await?
        && local_files(folder, "uncommitted-changes").await?.is_none()
    {
        "No changes".to_owned()
    } else {
        return Ok(kept("No cleanup rule applies yet"));
    };
    let Some(_) = branch else { return Ok(kept("Not on a branch, so its commits could be lost")) };
    let keep = rules["worktreeKeepWhen"].as_str().unwrap_or("uncommitted-changes");
    if let Some(files) = local_files(folder, keep).await? {
        return Ok(kept(files));
    }
    state.claude.leave(folder).await;
    let text = paths::text(folder);
    let mut args = vec!["worktree", "remove"];
    if keep == "tracked-changes" {
        args.push("--force");
    }
    args.extend(["--", &text]);
    // From the project: git cannot remove the folder it runs in.
    let output = git::run(repo, &args, None).await?;
    if output.ok() { Ok(("removed", why)) } else { Err(git::detail(&output, "git worktree remove failed")) }
}

/// Deletes the files in `folder` last written before `limit`: how many, their bytes, and what
/// went wrong last.
fn delete_before(folder: &Path, limit: std::time::SystemTime) -> (u64, u64, Option<String>) {
    let (mut files, mut bytes, mut failure) = (0, 0, None);
    for entry in std::fs::read_dir(folder).into_iter().flatten().flatten() {
        let Ok(meta) = entry.metadata() else { continue };
        if !meta.is_file() || meta.modified().is_ok_and(|at| at >= limit) {
            continue;
        }
        match std::fs::remove_file(entry.path()) {
            Ok(()) => (files, bytes) = (files + 1, bytes + meta.len()),
            Err(error) => failure = Some(format!("{}: {error}", entry.path().display())),
        }
    }
    (files, bytes, failure)
}

async fn sweep(state: &Arc<State>, trigger: &str) -> Value {
    let _one = state.storage.sweeping.lock().await;
    let started = now();
    let root = dunce::canonicalize(vcs::worktrees_dir(state)).ok();
    let mut entries: Vec<Value> = Vec::new();
    let threads = state.projects.store.worktree_threads().unwrap_or_else(|error| {
        entries.push(json!({ "kind": "worktree", "outcome": "failed", "reason": error.to_string(), "path": null, "projectPath": null, "threadId": null, "threadTitle": null, "bytes": null, "files": null }));
        Vec::new()
    });
    let mut folders: BTreeMap<PathBuf, Vec<&Value>> = BTreeMap::new();
    for thread in &threads {
        // Only folders Zerux made, and that are there.
        let folder = thread["worktreePath"].as_str().and_then(|path| dunce::canonicalize(path).ok());
        if let Some(folder) = folder.filter(|folder| root.as_ref().is_some_and(|root| folder.starts_with(root) && folder != root)) {
            folders.entry(folder).or_default().push(thread);
        }
    }
    let mut freed = 0;
    for (folder, threads) in folders {
        let thread = threads.iter().find(|thread| thread["deletedAt"].is_null()).unwrap_or(&threads[0]);
        let project_id = thread["projectId"].as_str().unwrap_or_default();
        let Some(rules) = rules(state, project_id) else { continue };
        let Ok(Some(project)) = state.projects.store.project(project_id) else { continue };
        let measured = folder.clone();
        let bytes = tokio::task::spawn_blocking(move || size(&measured)).await.unwrap_or(0);
        let (outcome, reason) = clean(state, &folder, Path::new(&project.workspace_root), &threads, &rules).await.unwrap_or_else(|error| ("failed", error));
        if outcome == "removed" {
            freed += bytes;
        }
        entries.push(json!({
            "kind": "worktree", "outcome": outcome, "reason": reason, "path": paths::text(&folder), "projectPath": project.workspace_root,
            "threadId": thread["id"], "threadTitle": thread["title"], "bytes": bytes, "files": null,
        }));
    }
    let captures = state.options.data_dir.join("browser-captures");
    if let Some(days) = state.settings.full().get("storageCleanup").and_then(|rules| rules["browserArtifactsAfterDays"].as_i64()) {
        let before = std::time::SystemTime::now() - Duration::from_secs(days.max(0).unsigned_abs() * 24 * 60 * 60);
        let (files, bytes, failure) = delete_before(&captures, before);
        freed += bytes;
        if files > 0 || failure.is_some() {
            let outcome = if failure.is_some() { "failed" } else { "removed" };
            let reason = failure.unwrap_or_else(|| format!("Older than {}", self::days(days)));
            entries.push(json!({ "kind": "browser-artifacts", "outcome": outcome, "reason": reason, "path": paths::text(&captures), "projectPath": null, "threadId": null, "threadTitle": null, "bytes": bytes, "files": files }));
        }
    }
    let count = |outcome: &str| entries.iter().filter(|entry| entry["outcome"] == outcome).count();
    let counts = json!({ "removed": count("removed"), "kept": count("kept"), "failed": count("failed") });
    entries.sort_by_key(|entry| ["failed", "removed", "kept"].iter().position(|outcome| entry["outcome"] == *outcome));
    let omitted = entries.len().saturating_sub(MAX_ENTRIES);
    entries.truncate(MAX_ENTRIES);
    let report = json!({ "trigger": trigger, "startedAt": started, "finishedAt": now(), "entries": entries, "counts": counts, "omittedCount": omitted, "bytesFreed": freed });
    state.storage.report.send_replace(report.clone());
    report
}

pub async fn serve(state: Arc<State>) {
    let mut changes = state.settings.changes.subscribe();
    let wanted = |state: &State| {
        let settings = state.settings.full();
        let own: Vec<Value> = settings.get("projectSettingsOverrides").and_then(Value::as_object).into_iter().flatten().map(|(id, own)| json!([id, own["worktreeCleanup"]])).collect();
        json!([settings.get("storageCleanup"), settings.get("worktreeCleanup"), own])
    };
    let mut known = wanted(&state);
    loop {
        sweep(&state, "automatic").await;
        let next = tokio::time::Instant::now() + EVERY;
        loop {
            tokio::select! {
                () = tokio::time::sleep_until(next) => break,
                change = changes.recv() => {
                    if matches!(change, Err(tokio::sync::broadcast::error::RecvError::Closed)) {
                        return;
                    }
                    let rules = wanted(&state);
                    if rules != known {
                        known = rules;
                        break;
                    }
                }
            }
        }
    }
}

pub async fn run(state: &Arc<State>) -> Exit {
    // On a task of its own: a window that closes does not stop a removal half way.
    let state = Arc::clone(state);
    match tokio::spawn(async move { sweep(&state, "manual").await }).await {
        Ok(value) => Exit::Success { value },
        Err(error) => Exit::die(format!("Cleanup failed: {error}")),
    }
}

pub async fn subscribe(state: &State, reply: &Reply) -> Exit {
    let mut reports = state.storage.report.subscribe();
    loop {
        let report = reports.borrow_and_update().clone();
        reply.chunk(vec![report]).await;
        if reports.changed().await.is_err() {
            return std::future::pending().await;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_old_captures_go() {
        let dir = tempfile::tempdir().unwrap();
        let old = dir.path().join("old.png");
        std::fs::write(&old, "1234").unwrap();
        let day = std::time::SystemTime::now() - Duration::from_secs(24 * 60 * 60);
        std::fs::File::options().write(true).open(&old).unwrap().set_modified(day - Duration::from_secs(60)).unwrap();
        std::fs::write(dir.path().join("new.png"), "1").unwrap();
        assert_eq!(delete_before(dir.path(), day), (1, 4, None));
        assert!(!old.exists() && dir.path().join("new.png").exists());
        assert_eq!(delete_before(&dir.path().join("none"), day), (0, 0, None));
    }

    #[test]
    fn age_counts_from_the_threads_last_use() {
        let at = ms(&json!("2026-01-10T00:00:00.000Z")).unwrap();
        let old = json!({ "createdAt": "2026-01-01T00:00:00.000Z", "settledAt": "2026-01-08T00:00:00.000Z" });
        let used = json!({ "createdAt": "2026-01-01T00:00:00.000Z", "latestUserMessageAt": "2026-01-09T00:00:00.000Z", "settledAt": null });
        let after = |days: i64| json!({ "worktreeAfterDays": days, "worktreeSettledAfterDays": null });
        assert!(aged(&after(7), &[&old], at).is_some());
        assert!(aged(&after(10), &[&old], at).is_none());
        assert!(aged(&after(7), &[&old, &used], at).is_none(), "both threads work in it");
        let settled = json!({ "worktreeAfterDays": null, "worktreeSettledAfterDays": 2 });
        assert!(aged(&settled, &[&old], at).is_some());
        assert!(aged(&settled, &[&old, &used], at).is_none());
    }
}
