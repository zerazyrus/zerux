//! Checkpoints: the thread's folder as each run found it and left it, kept as commits under
//! hidden refs (`refs/zerux/checkpoints/<thread>/<run>/start` and `/end`). They are made with an
//! index of their own, so the user's staging, branch and history are never touched. A run's
//! diff runs from its start to its end, so what the user edits between two runs is not counted
//! as the agent's.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use serde_json::{Value, json};
use tokio::sync::{mpsc, oneshot};
use tokio::task::JoinHandle;
use zerux_protocol::Exit;

use super::git::{self, Extra};
use super::status::numstat;
use crate::State;
use crate::threads::{event, new_id, now};

const PREFIX: &str = "refs/zerux/checkpoints";
/// A git command of a capture runs at most this long, so a huge folder cannot hold an agent up
/// for good; that run then has no diff.
const CAPTURE: Option<Duration> = Some(Duration::from_secs(60));
/// A diff is cut here, and says so with its marker.
const MAX_DIFF: usize = 10_000_000;
const TRUNCATED_MARKER: &str = "\n\n[truncated]";
/// A checkpoint lists this many files, with totals for the rest.
const MAX_FILES: usize = 200;
/// Folders holding a repository without commits, which `git add` refuses; each is left out.
const MAX_EXCLUDED: usize = 20;

/// What the queue does, per thread one after the other in the order asked.
pub enum Work {
    /// Snapshots the folder before the run's agent starts, then lets it start.
    Started { thread_id: String, run_id: String, ready: oneshot::Sender<()> },
    /// The run has ended: snapshots the folder and records the run's checkpoint.
    Ended { thread_id: String, run_id: String },
    /// Goes back to an earlier message.
    Rewind(crate::rewind::Request),
    /// The thread was deleted: its snapshots, files, terminals and conversation go.
    Deleted { thread_id: String },
    /// Tells when everything asked before it is done.
    Settled { thread_id: String, done: oneshot::Sender<()> },
}

impl Work {
    fn thread_id(&self) -> &str {
        match self {
            Work::Started { thread_id, .. } | Work::Ended { thread_id, .. } | Work::Deleted { thread_id } | Work::Settled { thread_id, .. } => thread_id,
            Work::Rewind(request) => &request.thread_id,
        }
    }
}

/// Runs the queue. A thread's jobs wait for each other, so a run never starts writing before
/// the run before it was snapshotted; threads do not wait for one another.
pub async fn serve(state: Arc<State>, mut work: mpsc::UnboundedReceiver<Work>) {
    let mut last: HashMap<String, JoinHandle<()>> = HashMap::new();
    while let Some(job) = work.recv().await {
        last.retain(|_, handle| !handle.is_finished());
        let thread_id = job.thread_id().to_owned();
        let before = last.remove(&thread_id);
        let state = Arc::clone(&state);
        let handle = tokio::spawn(async move {
            if let Some(before) = before {
                let _ = before.await;
            }
            match job {
                Work::Started { thread_id, run_id, ready } => {
                    if let Err(error) = started(&state, &thread_id, &run_id).await {
                        eprintln!("[checkpoint] {thread_id}: {error}");
                    }
                    let _ = ready.send(());
                }
                Work::Ended { thread_id, run_id } => {
                    if let Err(error) = ended(&state, &thread_id, &run_id).await {
                        eprintln!("[checkpoint] {thread_id}: {error}");
                    }
                }
                Work::Rewind(request) => crate::rewind::run(&state, &request).await,
                Work::Deleted { thread_id } => deleted(&state, &thread_id).await,
                Work::Settled { done, .. } => drop(done.send(())),
            }
        });
        last.insert(thread_id, handle);
    }
}

/// A copy of the checkout's index for one command sequence, removed when dropped.
pub struct TempIndex {
    path: PathBuf,
}

impl TempIndex {
    /// Copying the real index keeps its record of unchanged files, so only changed ones are read.
    pub async fn copy(cwd: &Path) -> Result<TempIndex, String> {
        let real = git::read(cwd, &["rev-parse", "--path-format=absolute", "--git-path", "index"]).await.ok_or("not a Git repository")?;
        let index = TempIndex { path: std::env::temp_dir().join(format!("zerux-index-{}", new_id())) };
        match tokio::fs::copy(real.trim_end_matches('\n'), &index.path).await {
            Ok(_) => {}
            // A new repository has no index yet.
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Err(format!("Could not copy the Git index: {error}")),
        }
        Ok(index)
    }

    /// Puts this copy back as the checkout's index.
    pub async fn restore(&self, cwd: &Path) -> std::io::Result<()> {
        let Some(real) = git::read(cwd, &["rev-parse", "--path-format=absolute", "--git-path", "index"]).await else { return Ok(()) };
        let real = PathBuf::from(real.trim_end_matches('\n'));
        if !self.path.exists() {
            return tokio::fs::remove_file(real).await;
        }
        // Beside the index first, so the last step is a rename.
        let beside = real.with_extension(format!("zerux-{}", new_id()));
        tokio::fs::copy(&self.path, &beside).await?;
        tokio::fs::rename(beside, real).await
    }

    pub fn path(&self) -> &str {
        self.path.to_str().unwrap_or_default()
    }
}

impl Drop for TempIndex {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.path);
        let _ = std::fs::remove_file(self.path.with_extension("lock"));
    }
}

/// Stages the folder `cwd` into the index `env` names, leaving out nested repositories that
/// have no commit yet, which git cannot stage.
pub async fn stage(cwd: &Path, mode: &str, env: &[(&str, &str)]) -> Result<(), String> {
    let mut excluded: Vec<String> = Vec::new();
    loop {
        let mut args = vec!["add", mode, "--", "."];
        args.extend(excluded.iter().map(String::as_str));
        let output = git::run_with(cwd, &args, CAPTURE, Extra { env, ..Extra::default() }).await?;
        if output.ok() {
            return Ok(());
        }
        let nested = output.stderr.lines().find_map(|line| line.strip_prefix("error: '")?.strip_suffix("' does not have a commit checked out"));
        let Some(nested) = nested.filter(|_| excluded.len() < MAX_EXCLUDED) else {
            return Err(git::detail(&output, "git add failed"));
        };
        let exclusion = format!(":(top,exclude,literal){}", nested.trim_end_matches('/'));
        if excluded.contains(&exclusion) {
            return Err(git::detail(&output, "git add failed"));
        }
        excluded.push(exclusion);
    }
}

/// Runs `git args` and returns its trimmed output, or what went wrong.
async fn output(cwd: &Path, args: &[&str], env: &[(&str, &str)]) -> Result<String, String> {
    let output = git::run_with(cwd, args, CAPTURE, Extra { env, ..Extra::default() }).await?;
    if output.ok() { Ok(output.stdout.trim().to_owned()) } else { Err(git::detail(&output, "git failed")) }
}

/// Snapshots the folder, tracked and untracked files but not ignored ones, as `reference`.
async fn capture(cwd: &Path, reference: &str) -> Result<(), String> {
    let index = TempIndex::copy(cwd).await?;
    let env = [
        ("GIT_INDEX_FILE", index.path()),
        ("GIT_AUTHOR_NAME", "Zerux"),
        ("GIT_AUTHOR_EMAIL", "zerux@localhost"),
        ("GIT_COMMITTER_NAME", "Zerux"),
        ("GIT_COMMITTER_EMAIL", "zerux@localhost"),
    ];
    stage(cwd, "-A", &env).await?;
    let tree = output(cwd, &["write-tree"], &env).await?;
    let head = git::read(cwd, &["rev-parse", "--verify", "--quiet", "HEAD^{commit}"]).await;
    let mut args = vec!["commit-tree", &tree, "-m", "zerux checkpoint"];
    if let Some(head) = &head {
        args.extend(["-p", head.trim()]);
    }
    let commit = output(cwd, &args, &env).await?;
    output(cwd, &["update-ref", reference, &commit], &[]).await.map(drop)
}

pub fn start_ref(thread_id: &str, ordinal: u64) -> String {
    format!("{PREFIX}/{thread_id}/{ordinal}/start")
}

pub fn end_ref(thread_id: &str, ordinal: u64) -> String {
    format!("{PREFIX}/{thread_id}/{ordinal}/end")
}

pub async fn has_ref(cwd: &Path, reference: &str) -> bool {
    git::read(cwd, &["rev-parse", "--verify", "--quiet", &format!("{reference}^{{commit}}")]).await.is_some()
}

/// Puts the folder back as snapshot `source` has it: tracked and untracked files, not ignored
/// ones. The branch stays where it is, and nothing is left staged.
pub async fn restore(cwd: &Path, source: &str) -> Result<(), String> {
    // With nothing in either, `git restore` has no file to match and fails.
    let tracked = output(cwd, &["ls-files", "--cached", &format!("--with-tree={source}"), "--", "."], &[]).await?;
    if !tracked.is_empty() {
        let restore = ["restore", "--source", source, "--worktree", "--staged", "--", "."];
        output(cwd, &restore, &[]).await?;
        // Where case does not matter, removing `a/x` can take the `A/x` just written with it;
        // the index is right by now, so a second pass writes back what is missing.
        if !output(cwd, &["ls-files", "--deleted", "--", "."], &[]).await?.is_empty() {
            output(cwd, &restore, &[]).await?;
        }
    }
    // With the index as the snapshot, untracked files are the ones made since.
    output(cwd, &["clean", "-fdq", "--", "."], &[]).await?;
    output(cwd, &["reset", "--quiet", "--", "."], &[]).await.map(drop)
}

/// The thread as stored, its run `run_id`'s ordinal, and the folder the thread works in.
fn target(state: &State, thread_id: &str, run_id: &str) -> Result<Option<(Value, u64, String)>, String> {
    let Some((projection, _)) = state.projects.store.thread(thread_id).map_err(|e| format!("Thread store failed: {e}"))? else { return Ok(None) };
    if !projection["thread"]["deletedAt"].is_null() {
        return Ok(None);
    }
    let ordinal = records(&projection, "runs").find(|run| run["id"] == run_id).and_then(|run| run["ordinal"].as_u64());
    let Some(ordinal) = ordinal else { return Ok(None) };
    let cwd = crate::agent::thread_cwd(state, &projection)?;
    Ok(Some((projection, ordinal, cwd)))
}

pub fn records<'a>(projection: &'a Value, key: &str) -> impl DoubleEndedIterator<Item = &'a Value> {
    projection[key].as_array().map(Vec::as_slice).unwrap_or_default().iter()
}

pub async fn is_repository(cwd: &Path) -> bool {
    cwd.is_dir() && git::read(cwd, &["rev-parse", "--show-toplevel"]).await.is_some()
}

async fn started(state: &State, thread_id: &str, run_id: &str) -> Result<(), String> {
    let Some((_, ordinal, cwd)) = target(state, thread_id, run_id)? else { return Ok(()) };
    let cwd = Path::new(&cwd);
    if !is_repository(cwd).await {
        return Ok(());
    }
    capture(cwd, &start_ref(thread_id, ordinal)).await
}

/// The files of a checkpoint, in path order; and their totals when only the first are listed.
fn file_list(text: &str) -> (Vec<Value>, Option<Value>) {
    let mut files: Vec<(String, (u64, u64))> = numstat(text).into_iter().collect();
    files.sort();
    let totals = (files.len() > MAX_FILES).then(|| {
        let (additions, deletions) = files.iter().fold((0, 0), |(a, d), (_, (x, y))| (a + x, d + y));
        json!({ "count": files.len(), "additions": additions, "deletions": deletions })
    });
    let listed = files
        .into_iter()
        .take(MAX_FILES)
        .map(|(path, (additions, deletions))| json!({ "path": path, "kind": "modified", "additions": additions, "deletions": deletions }))
        .collect();
    (listed, totals)
}

async fn ended(state: &State, thread_id: &str, run_id: &str) -> Result<(), String> {
    let Some((_, ordinal, cwd_text)) = target(state, thread_id, run_id)? else { return Ok(()) };
    let cwd = Path::new(&cwd_text);
    let (start, end) = (start_ref(thread_id, ordinal), end_ref(thread_id, ordinal));
    // No snapshot from before the run: nothing to compare with.
    if !is_repository(cwd).await || !has_ref(cwd, &start).await {
        return Ok(());
    }
    capture(cwd, &end).await?;
    let stats = output(cwd, &["-c", "diff.relative=false", "diff", "--numstat", "-z", "-M", "--no-ext-diff", "--no-textconv", &start, &end, "--"], &[]).await?;
    let (files, totals) = file_list(&stats);
    let at = now();
    state
        .threads
        .write(state, thread_id, None, |projection| {
            let Some(projection) = projection.filter(|p| p["thread"]["deletedAt"].is_null()) else { return Ok(Vec::new()) };
            let Some(run) = records(projection, "runs").find(|run| run["id"] == run_id && run["checkpointId"].is_null()) else { return Ok(Vec::new()) };
            let node_id = format!("checkpoint-node:{run_id}");
            let mut events = Vec::new();
            let known = records(projection, "checkpointScopes").rev().find(|scope| scope["cwd"] == cwd_text.as_str());
            let scope_id = match known {
                Some(scope) => scope["id"].clone(),
                None => {
                    let id = new_id();
                    let scope = json!({
                        "id": id, "threadId": thread_id, "runId": run_id, "nodeId": node_id, "parentScopeId": null, "providerThreadId": null,
                        "kind": "root_run", "ordinalWithinParent": 0, "advancesAppRunCount": true, "cwd": cwd_text, "createdAt": at,
                    });
                    events.push(event("checkpoint-scope.created", thread_id, Some(run_id), scope, &at));
                    json!(id)
                }
            };
            // The thread's start, which "all changes" and a rewind to the beginning refer to.
            if ordinal == 1 {
                let baseline = json!({
                    "id": new_id(), "threadId": thread_id, "scopeId": scope_id, "runId": null, "nodeId": node_id, "parentCheckpointId": null,
                    "ordinalWithinScope": 0, "appRunOrdinal": null, "ref": start, "status": "ready", "files": [], "capturedAt": run["requestedAt"],
                });
                events.push(event("checkpoint.captured", thread_id, None, baseline, &at));
            }
            let checkpoint_id = new_id();
            let mut checkpoint = json!({
                "id": checkpoint_id, "threadId": thread_id, "scopeId": scope_id, "runId": run_id, "nodeId": node_id, "parentCheckpointId": null,
                "ordinalWithinScope": ordinal, "appRunOrdinal": ordinal, "ref": end, "status": "ready", "files": files, "capturedAt": at,
            });
            if let Some(totals) = totals {
                checkpoint["filesTotal"] = totals;
            }
            events.push(event("checkpoint.captured", thread_id, Some(run_id), checkpoint, &at));
            let mut run = run.clone();
            run["checkpointId"] = json!(checkpoint_id);
            events.push(event("run.updated", thread_id, Some(run_id), run, &at));
            Ok(events)
        })
        .await
        .map(drop)
}

/// Removes what a deleted thread leaves behind.
async fn deleted(state: &State, thread_id: &str) {
    // An import may have made the thread anew since.
    if !matches!(state.projects.store.thread(thread_id), Ok(Some((projection, _))) if !projection["thread"]["deletedAt"].is_null()) {
        return;
    }
    state.terminals.close(&json!({ "threadId": thread_id, "deleteHistory": true }));
    state.previews.command("preview.close", &json!({ "threadId": thread_id }));
    drop_refs(state, thread_id).await;
    if let Err(error) = state.threads.purge(state, thread_id).await {
        eprintln!("[threads] {thread_id}: {error}");
    }
}

/// Drops the refs of a deleted thread; git frees what only they kept on its next cleanup.
async fn drop_refs(state: &State, thread_id: &str) {
    let Ok(Some((projection, _))) = state.projects.store.thread(thread_id) else { return };
    crate::attachments::store::release(state, crate::attachments::store::of_thread(&projection));
    let mut folders: Vec<String> = records(&projection, "checkpointScopes").filter_map(|scope| scope["cwd"].as_str().map(str::to_owned)).collect();
    // A run that never got to its checkpoint has its start; a removed worktree's refs are
    // reached through the project folder, which shares them.
    folders.extend(crate::agent::thread_cwd(state, &projection).ok());
    folders.extend(crate::agent::project_root(state, &projection).ok());
    folders.sort();
    folders.dedup();
    for folder in folders {
        let cwd = Path::new(&folder);
        if !cwd.is_dir() {
            continue;
        }
        let Some(refs) = git::read(cwd, &["for-each-ref", "--format=delete %(refname)", &format!("{PREFIX}/{thread_id}")]).await else { continue };
        if !refs.is_empty() {
            let _ = git::run_with(cwd, &["update-ref", "--stdin"], git::READ, Extra { stdin: Some(&refs), ..Extra::default() }).await;
        }
    }
}

/// `orchestration.getTurnDiff` and `getFullThreadDiff` (which starts at 0, the thread's start).
pub async fn turn_diff(state: &State, tag: &str, payload: &Value) -> Exit {
    let full = tag == "orchestration.getFullThreadDiff";
    let error = if full { "OrchestrationGetFullThreadDiffError" } else { "OrchestrationGetTurnDiffError" };
    match diff_between(state, payload).await {
        Ok(value) => Exit::Success { value },
        Err(message) => Exit::fail(json!({ "_tag": error, "message": message })),
    }
}

async fn diff_between(state: &State, payload: &Value) -> Result<Value, String> {
    let thread_id = payload["threadId"].as_str().unwrap_or_default();
    let from = payload["fromTurnCount"].as_u64().unwrap_or(0);
    let to = payload["toTurnCount"].as_u64().unwrap_or(0);
    let result = |diff: String| json!({ "threadId": thread_id, "fromTurnCount": from, "toTurnCount": to, "diff": diff });
    if from == to {
        return Ok(result(String::new()));
    }
    let (projection, _) = state.projects.store.thread(thread_id).map_err(|e| format!("Thread store failed: {e}"))?.ok_or("The thread was not found.")?;
    let mut taken: Vec<(u64, &Value)> =
        records(&projection, "checkpoints").filter(|c| c["status"] == "ready").filter_map(|c| Some((c["appRunOrdinal"].as_u64()?, c))).collect();
    taken.sort_by_key(|(ordinal, _)| *ordinal);
    let (_, last) = taken.iter().find(|(ordinal, _)| *ordinal == to).ok_or_else(|| format!("Turn {to} has no snapshot to compare."))?;
    // The first turn after `from` that has a snapshot: its start is the state the range begins at.
    let (first, _) = taken.iter().find(|(ordinal, _)| *ordinal > from).ok_or_else(|| format!("Turn {from} has no snapshot to compare."))?;
    let scope = records(&projection, "checkpointScopes").find(|scope| scope["id"] == last["scopeId"]).ok_or("The checkpoint's folder is not known.")?;
    // A removed worktree's snapshots are still in its repository.
    let worktree = PathBuf::from(scope["cwd"].as_str().unwrap_or_default());
    let cwd = if worktree.is_dir() { worktree } else { PathBuf::from(crate::agent::project_root(state, &projection)?) };
    let (start, end) = (start_ref(thread_id, *first), end_ref(thread_id, to));
    let mut args = vec!["-c", "diff.relative=false", "-c", "diff.suppressBlankEmpty=false", "diff", "--patch"];
    args.extend(super::review::PATCH_ARGS);
    if payload["ignoreWhitespace"].as_bool().unwrap_or(true) {
        args.push("--ignore-all-space");
    }
    args.extend([start.as_str(), end.as_str(), "--"]);
    let output = git::run_with(&cwd, &args, git::READ, Extra { max_stdout: Some(MAX_DIFF), ..Extra::default() }).await?;
    if !output.ok() {
        return Err(git::detail(&output, "The snapshots of this turn are no longer available."));
    }
    let mut diff = output.stdout;
    if output.truncated {
        diff.push_str(TRUNCATED_MARKER);
    }
    Ok(result(diff))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_long_file_list_keeps_its_totals() {
        let text: String = (0..250).map(|i| format!("2\t1\tf{i:03}\0")).collect();
        let (files, totals) = file_list(&text);
        assert_eq!((files.len(), files[0]["path"].as_str()), (200, Some("f000")));
        assert_eq!(totals, Some(json!({ "count": 250, "additions": 500, "deletions": 250 })));
        assert_eq!(file_list("-\t-\tlogo.png\0").0[0]["additions"], 0);
    }

    /// The snapshot has untracked files, leaves out ignored ones and nested repositories without
    /// a commit, and leaves the user's staging alone.
    #[tokio::test]
    async fn a_capture_leaves_the_checkout_as_it_was() {
        let dir = tempfile::tempdir().unwrap();
        let cwd = dir.path();
        let run = |args: &[&str]| assert!(std::process::Command::new("git").args(args).current_dir(cwd).status().unwrap().success());
        run(&["init", "-q"]);
        std::fs::write(cwd.join(".gitignore"), "ignored\n").unwrap();
        for name in ["staged", "new file", "ignored"] {
            std::fs::write(cwd.join(name), name).unwrap();
        }
        run(&["add", "staged"]);
        run(&["init", "-q", "nested"]);
        std::fs::write(cwd.join("nested/x"), "x").unwrap();
        let before = git::read(cwd, &["status", "--porcelain"]).await;
        capture(cwd, "refs/zerux/checkpoints/t/1/start").await.unwrap();
        assert_eq!(git::read(cwd, &["status", "--porcelain"]).await, before);
        let files = git::read(cwd, &["ls-tree", "-r", "--name-only", "refs/zerux/checkpoints/t/1/start"]).await.unwrap();
        assert_eq!(files.lines().collect::<Vec<_>>(), [".gitignore", "new file", "staged"]);
    }
}
