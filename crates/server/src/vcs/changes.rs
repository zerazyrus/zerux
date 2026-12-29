//! The Source Control panel: what is staged and what is not, moving files between the two,
//! committing, and trading commits with the remote.

use std::path::{Component, Path, PathBuf};

use serde_json::{Map, Value, json};

use super::writer::Writer;
use super::git::{self, Extra, Output};
use crate::State;

/// The most of one file the panel shows.
const MAX_FILE: usize = 2 * 1024 * 1024;
const MAX_PATCH: usize = 50_000;

pub async fn command(state: &State, action: &str, request: &Map<String, Value>) -> Result<Value, String> {
    let folder = worktree(request)?;
    let root = git::read(&folder, &["rev-parse", "--show-toplevel"]).await.ok_or("This folder is not a Git repository.")?;
    let cwd = &PathBuf::from(root.trim_end_matches('\n'));
    let result = match action {
        "status" => return status(cwd).await,
        "versions" => return versions(cwd, request).await,
        "message" => return message(state, cwd, request).await,
        "stage" => stage(cwd, &files(request)?).await.map(|()| Value::Null),
        "unstage" => unstage(cwd, &files(request)?).await.map(|()| Value::Null),
        "discard" => discard(cwd, &files(request)?).await.map(|()| Value::Null),
        "commit" => commit(cwd, request).await,
        "continue" => remote(finish(cwd, "--continue").await),
        "abort" => remote(finish(cwd, "--abort").await),
        "fetch" => remote(told(cwd, &["fetch", "--prune"]).await),
        "pull" => remote(told(cwd, &["pull"]).await),
        "push" => remote(push(cwd).await),
        "sync" => remote(sync(cwd).await),
        _ => return Err(format!("Unknown source control action: {action}")),
    };
    // The branch, its counts and the changed files are shown elsewhere too.
    let folder = folder.to_string_lossy();
    if matches!(action, "commit" | "push" | "sync" | "continue" | "abort") { state.vcs.pull_changed(&folder).await } else { state.vcs.changed(&folder).await }
    result
}

fn remote(output: Result<String, String>) -> Result<Value, String> {
    output.map(|output| json!({ "output": output }))
}

fn worktree(request: &Map<String, Value>) -> Result<PathBuf, String> {
    match request.get("path") {
        Some(Value::String(path)) if Path::new(path).is_absolute() => {
            let path = PathBuf::from(path);
            if path.is_dir() { Ok(path) } else { Err(format!("Worktree not found: {}", path.display())) }
        }
        _ => Err("Invalid worktree path: expected an absolute `path`".into()),
    }
}

fn required_str<'a>(request: &'a Map<String, Value>, key: &str) -> Result<&'a str, String> {
    match request.get(key) {
        Some(Value::String(value)) if !value.is_empty() => Ok(value),
        _ => Err(format!("Missing `{key}`: expected a non-empty string")),
    }
}

fn optional_str<'a>(request: &'a Map<String, Value>, key: &str) -> Result<Option<&'a str>, String> {
    match request.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(value)) => Ok(Some(value)),
        _ => Err(format!("Invalid `{key}`: expected a string")),
    }
}

fn flag(request: &Map<String, Value>, key: &str) -> Result<bool, String> {
    match request.get(key) {
        None | Some(Value::Null) => Ok(false),
        Some(Value::Bool(value)) => Ok(*value),
        _ => Err(format!("Invalid `{key}`: expected a boolean")),
    }
}

fn files(request: &Map<String, Value>) -> Result<Vec<String>, String> {
    let list = match request.get("files") {
        None | Some(Value::Null) => return Ok(Vec::new()),
        Some(Value::Array(list)) => list,
        _ => return Err("Invalid `files`: expected an array of paths".into()),
    };
    list.iter()
        .map(|file| match file {
            Value::String(file) if !file.is_empty() => relative(file).map(str::to_owned),
            _ => Err("Invalid `files`: expected an array of paths".into()),
        })
        .collect()
}

/// A worktree-relative path with no `..` or root, so it cannot name anything outside `cwd`, nor
/// git's own files.
fn relative(file: &str) -> Result<&str, String> {
    let inside = Path::new(file).components().all(|c| match c {
        Component::Normal(name) => !name.eq_ignore_ascii_case(".git"),
        other => matches!(other, Component::CurDir),
    });
    if inside { Ok(file) } else { Err(format!("Path escapes the worktree: {file}")) }
}

/// The on-disk path of `file`, refusing ones whose parent resolves outside the worktree (a
/// symlinked directory) since untracked files are read or deleted directly, not through git.
fn contained(cwd: &Path, file: &str) -> Result<PathBuf, String> {
    let path = cwd.join(file);
    let root = cwd.canonicalize().map_err(|e| format!("{}: {e}", cwd.display()))?;
    let parent = path.parent().unwrap_or(cwd);
    match parent.canonicalize() {
        Ok(parent) if parent.starts_with(&root) => Ok(path),
        Ok(_) => Err(format!("Path escapes the worktree: {file}")),
        // A missing parent cannot hold the file; callers treat that as nothing to do.
        Err(_) => Ok(path),
    }
}

/// Runs git with the names of files taken as they are, never as patterns.
async fn exec(cwd: &Path, args: &[&str], max_stdout: Option<usize>) -> Result<Output, String> {
    let env = [("GIT_LITERAL_PATHSPECS", "1"), ("GIT_MERGE_AUTOEDIT", "no"), ("GIT_SSH_COMMAND", "ssh -o BatchMode=yes")];
    // An ssh of the user's own choosing stays.
    let own_ssh = std::env::var_os("GIT_SSH_COMMAND").is_some() || std::env::var_os("GIT_SSH").is_some();
    let env = if own_ssh { &env[..2] } else { &env[..] };
    git::run_with(cwd, args, None, Extra { env, max_stdout, ..Extra::default() }).await
}

fn failure(output: &Output, args: &[&str]) -> String {
    let said = [&output.stderr, &output.stdout].into_iter().map(|text| text.trim()).find(|text| !text.is_empty());
    said.map_or_else(|| format!("git {} failed.", args.join(" ")), str::to_owned)
}

async fn run(cwd: &Path, args: &[&str]) -> Result<Output, String> {
    let output = exec(cwd, args, None).await?;
    if output.ok() { Ok(output) } else { Err(failure(&output, args)) }
}

/// What git answered, when it succeeded.
async fn git(cwd: &Path, args: &[&str]) -> Result<String, String> {
    run(cwd, args).await.map(|output| output.stdout)
}

/// What git told the user: talking to a remote is reported on stderr.
async fn told(cwd: &Path, args: &[&str]) -> Result<String, String> {
    let output = run(cwd, args).await?;
    Ok([output.stdout.as_str(), output.stderr.trim()].into_iter().filter(|text| !text.trim().is_empty()).collect::<Vec<_>>().join("\n"))
}

fn kind(letter: u8) -> &'static str {
    match letter {
        b'A' => "added",
        b'D' => "deleted",
        b'R' => "renamed",
        b'C' => "copied",
        _ => "modified",
    }
}

/// Lines added and removed by file, from `git diff --numstat -z`. A rename has its names in the
/// two fields after an empty one; the new name counts.
fn line_counts(text: &str) -> std::collections::HashMap<&str, (u64, u64)> {
    let mut counts = std::collections::HashMap::new();
    let mut fields = text.split('\0');
    while let Some(row) = fields.next() {
        let mut parts = row.splitn(3, '\t');
        let (Some(added), Some(removed), Some(path)) = (parts.next(), parts.next(), parts.next()) else { continue };
        let path = if path.is_empty() { fields.nth(1).unwrap_or_default() } else { path };
        // Binary files have dashes.
        if let (Ok(added), Ok(removed)) = (added.parse(), removed.parse()) {
            counts.insert(path, (added, removed));
        }
    }
    counts
}

/// The merge, rebase, cherry-pick or revert git is waiting to finish.
async fn paused(cwd: &Path) -> Option<&'static str> {
    let dir = git::read(cwd, &["rev-parse", "--absolute-git-dir"]).await?;
    let dir = Path::new(dir.trim_end_matches('\n'));
    let marks = [("merge", "MERGE_HEAD"), ("rebase", "rebase-merge"), ("rebase", "rebase-apply"), ("cherry-pick", "CHERRY_PICK_HEAD"), ("revert", "REVERT_HEAD")];
    marks.iter().find(|(_, file)| dir.join(file).exists()).map(|(name, _)| *name)
}

/// Goes on with what git is waiting to finish, or takes it back.
async fn finish(cwd: &Path, how: &str) -> Result<String, String> {
    let operation = paused(cwd).await.ok_or("Nothing is waiting to be finished.")?;
    // The message git wrote stands: there is no editor to show it in.
    told(cwd, &["-c", "core.editor=true", operation, how]).await
}

async fn status(cwd: &Path) -> Result<Value, String> {
    let list = ["status", "--porcelain=v2", "--branch", "-z", "--untracked-files=all"];
    let (output, staged, unstaged) = tokio::join!(
        exec(cwd, &list, None),
        exec(cwd, &["diff", "--cached", "--numstat", "-M", "-z"], None),
        exec(cwd, &["diff", "--numstat", "-z"], None),
    );
    let output = output?;
    if !output.ok() {
        return Err(failure(&output, &list));
    }
    let (staged, unstaged) = (staged.map(|o| o.stdout).unwrap_or_default(), unstaged.map(|o| o.stdout).unwrap_or_default());
    let mut read = parse(&output.stdout, &line_counts(&staged), &line_counts(&unstaged));
    read["root"] = json!(cwd);
    read["operation"] = json!(paused(cwd).await);
    Ok(read)
}

fn parse(text: &str, staged: &std::collections::HashMap<&str, (u64, u64)>, unstaged: &std::collections::HashMap<&str, (u64, u64)>) -> Value {
    let mut read = json!({ "branch": null, "head": null, "upstream": null, "ahead": 0, "behind": 0 });
    let mut entries = Vec::new();
    let mut fields = text.split('\0');
    while let Some(line) = fields.next() {
        if let Some(header) = line.strip_prefix("# branch.") {
            match header.split_once(' ') {
                Some(("oid", oid)) if oid != "(initial)" => read["head"] = json!(oid),
                Some(("head", name)) if name != "(detached)" => read["branch"] = json!(name),
                Some(("upstream", name)) => read["upstream"] = json!(name),
                Some(("ab", counts)) => {
                    let mut counts = counts.split(' ').map(|count| count.trim_start_matches(['+', '-']).parse::<u64>().unwrap_or(0));
                    read["ahead"] = json!(counts.next());
                    read["behind"] = json!(counts.next());
                }
                _ => {}
            }
            continue;
        }
        let mut entry = |area: &str, path: &str, status: &str, old: Option<&str>| {
            let mut entry = json!({ "path": path, "area": area, "status": status });
            if let Some(old) = old {
                entry["oldPath"] = json!(old);
            }
            let counts = match area {
                "staged" => staged.get(path),
                _ => unstaged.get(path),
            };
            if let Some((added, removed)) = counts {
                entry["added"] = json!(added);
                entry["removed"] = json!(removed);
            }
            entries.push(entry);
        };
        let (mark, letters) = (line.as_bytes().first(), line.as_bytes().get(2..4));
        match (mark, letters) {
            (Some(b'?'), _) => entry("untracked", &line[2..], "untracked", None),
            (Some(b'u'), _) => entry("conflicted", line.splitn(11, ' ').nth(10).unwrap_or_default(), "conflicted", None),
            (Some(b'1' | b'2'), Some(&[index, tree])) => {
                let moved = mark == Some(&b'2');
                let path = line.splitn(if moved { 10 } else { 9 }, ' ').last().unwrap_or_default();
                let old = if moved { fields.next() } else { None };
                if index != b'.' {
                    entry("staged", path, kind(index), old.filter(|_| matches!(index, b'R' | b'C')));
                }
                if tree != b'.' {
                    entry("unstaged", path, kind(tree), old.filter(|_| matches!(tree, b'R' | b'C')));
                }
            }
            _ => {}
        }
    }
    read["entries"] = json!(entries);
    read
}

/// A file as text. None when it is not there; Err names why it is not shown.
fn text(bytes: Vec<u8>, truncated: bool) -> Result<String, String> {
    if truncated || bytes.len() > MAX_FILE {
        return Err("This file is too large to show.".to_owned());
    }
    if bytes.contains(&0) {
        return Err("This is a binary file.".to_owned());
    }
    Ok(String::from_utf8_lossy(&bytes).into_owned())
}

/// The file at a revision (`""`: as staged).
async fn stored(cwd: &Path, revision: &str, file: &str) -> Result<Option<String>, String> {
    let output = exec(cwd, &["cat-file", "blob", &format!("{revision}:{file}")], Some(MAX_FILE)).await?;
    if output.ok() { text(output.stdout.into_bytes(), output.truncated).map(Some) } else { Ok(None) }
}

/// Both sides of a change: the last commit and what is staged, what is staged and the file, or a
/// commit's first parent and the commit.
async fn versions(cwd: &Path, request: &Map<String, Value>) -> Result<Value, String> {
    let file = relative(required_str(request, "file")?)?;
    let old = optional_str(request, "oldFile")?.map(relative).transpose()?.unwrap_or(file);
    let (before, after) = if let Some(commit) = optional_str(request, "commit")? {
        if !(7..=64).contains(&commit.len()) || !commit.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err("This is not a commit.".to_owned());
        }
        let parent = format!("{commit}^");
        tokio::try_join!(stored(cwd, &parent, old), stored(cwd, commit, file))?
    } else if flag(request, "staged")? {
        tokio::try_join!(stored(cwd, "HEAD", old), stored(cwd, "", file))?
    } else {
        let path = contained(cwd, file)?;
        let now = match tokio::fs::metadata(&path).await {
            Ok(meta) if meta.is_file() => text(if meta.len() > MAX_FILE as u64 { return Err("This file is too large to show.".into()) } else { tokio::fs::read(&path).await.map_err(|e| e.to_string())? }, false).map(Some)?,
            _ => None,
        };
        let before = match stored(cwd, "", old).await? {
            // A file in conflict has no staged version; the current branch's side stands in for it.
            None => stored(cwd, ":2", old).await?,
            staged => staged,
        };
        (before, now)
    };
    Ok(json!({ "before": before, "after": after }))
}

/// A message for what is staged, or for every change when nothing is.
async fn message(state: &State, cwd: &Path, request: &Map<String, Value>) -> Result<Value, String> {
    let any_staged = exec(cwd, &["diff", "--cached", "--quiet"], None).await?.code == Some(1);
    let base = if any_staged || !has_head(cwd).await? { "--cached" } else { "HEAD" };
    let files = git(cwd, &["diff", base, "--name-status", "-M"]).await?;
    if files.trim().is_empty() {
        return Err("There are no changes to describe. Stage new files first.".to_owned());
    }
    let patch = exec(cwd, &["diff", base, "--no-color", "--no-ext-diff", "-M"], Some(MAX_PATCH)).await?.stdout;
    let writer = Writer::new(state, cwd, optional_str(request, "projectId")?).ok_or("No signed-in agent can write the commit message. Sign in to Codex, Claude or OMP in Settings → Providers.")?;
    let branch = current_branch(cwd).await?;
    let written = writer.commit_message(branch.as_deref(), &files, &patch, false).await?;
    let part = |key: &str| written[key].as_str().unwrap_or_default().trim().to_owned();
    let (subject, body) = (part("subject"), part("body"));
    Ok(json!({ "message": if body.is_empty() { subject } else { format!("{subject}\n\n{body}") } }))
}

fn with_paths<'a>(head: &[&'a str], files: &'a [String], all: &'a str) -> Vec<&'a str> {
    let mut args = head.to_vec();
    args.push("--");
    if files.is_empty() {
        args.push(all);
    } else {
        args.extend(files.iter().map(String::as_str));
    }
    args
}

async fn stage(cwd: &Path, files: &[String]) -> Result<(), String> {
    let args = if files.is_empty() { vec!["add", "-A"] } else { with_paths(&["add", "-A"], files, ".") };
    git(cwd, &args).await.map(drop)
}

async fn has_head(cwd: &Path) -> Result<bool, String> {
    let output = exec(cwd, &["rev-parse", "--verify", "-q", "HEAD"], None).await?;
    Ok(output.ok())
}

async fn unstage(cwd: &Path, files: &[String]) -> Result<(), String> {
    let args = if has_head(cwd).await? {
        with_paths(&["restore", "--staged"], files, ".")
    } else {
        // `restore --staged` needs a HEAD to restore from; before the first commit unstaging
        // means dropping the entries from the index. Unmatched paths are already unstaged.
        with_paths(&["rm", "-r", "--cached", "-q", "--ignore-unmatch"], files, ".")
    };
    git(cwd, &args).await.map(drop)
}

/// Whether the index holds `file` or anything under it.
fn tracked_in(index: &str, file: &str) -> bool {
    let file = file.trim_end_matches('/');
    let file = file.strip_prefix("./").unwrap_or(file);
    index.split('\0').any(|path| {
        file == "." || path == file || path.strip_prefix(file).is_some_and(|rest| rest.starts_with('/'))
    })
}

async fn index_entries(cwd: &Path, files: &[String]) -> Result<String, String> {
    git(cwd, &with_paths(&["ls-files", "-z"], files, ".")).await
}

async fn discard(cwd: &Path, files: &[String]) -> Result<(), String> {
    if files.is_empty() {
        return Err("Missing `files`: expected a non-empty array of paths".into());
    }
    let index = index_entries(cwd, files).await?;
    let (tracked, untracked): (Vec<String>, Vec<String>) = files.iter().cloned().partition(|file| tracked_in(&index, file));
    let untracked = untracked.iter().map(|file| contained(cwd, file)).collect::<Result<Vec<_>, _>>()?;
    if !tracked.is_empty() {
        git(cwd, &with_paths(&["restore", "--worktree"], &tracked, ".")).await?;
    }
    for path in untracked {
        // symlink_metadata: a symlink is removed itself, never followed.
        let removed = match std::fs::symlink_metadata(&path) {
            Ok(meta) if meta.is_dir() => std::fs::remove_dir_all(&path),
            Ok(_) => std::fs::remove_file(&path),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(e) => Err(e),
        };
        removed.map_err(|e| format!("{}: {e}", path.display()))?;
    }
    Ok(())
}

async fn commit(cwd: &Path, request: &Map<String, Value>) -> Result<Value, String> {
    let message = optional_str(request, "message")?.unwrap_or("");
    let amend = flag(request, "amend")?;
    let all = flag(request, "all")?;
    let blank = message.trim().is_empty();
    if blank && !amend {
        return Err("Commit message is empty".into());
    }
    if all {
        git(cwd, &["add", "-A"]).await?;
    }
    let mut args = vec!["commit"];
    if amend {
        args.push("--amend");
    }
    if blank {
        args.push("--no-edit");
    } else {
        args.extend(["-m", message]);
    }
    git(cwd, &args).await?;
    let head = git(cwd, &["rev-parse", "HEAD"]).await?;
    Ok(json!({ "head": head.trim() }))
}

async fn current_branch(cwd: &Path) -> Result<Option<String>, String> {
    let output = exec(cwd, &["symbolic-ref", "--short", "-q", "HEAD"], None).await?;
    let name = &output.stdout;
    // Exit 1 with no output is a detached HEAD.
    match (output.ok(), output.code) {
        (true, _) => Ok(Some(name.trim().to_owned())),
        (false, Some(1)) if output.stderr.trim().is_empty() => Ok(None),
        _ => Err(failure(&output, &["symbolic-ref", "--short", "-q", "HEAD"])),
    }
}

/// Branch arguments are not behind `--`, so one starting with `-` would be read as an option.
fn ref_arg<'a>(name: &'a str, key: &str) -> Result<&'a str, String> {
    if name.starts_with('-') { Err(format!("Invalid `{key}`: {name}")) } else { Ok(name) }
}

async fn config(cwd: &Path, key: &str) -> Result<Option<String>, String> {
    let output = exec(cwd, &["config", "--get", key], None).await?;
    match (output.ok(), output.code) {
        (true, _) => Ok(Some(output.stdout.trim().to_owned())),
        (false, Some(1)) => Ok(None),
        _ => Err(failure(&output, &["config", "--get", key])),
    }
}

async fn has_upstream(cwd: &Path, branch: &str) -> Result<bool, String> {
    Ok(config(cwd, &format!("branch.{branch}.merge")).await?.is_some())
}

async fn push_remote(cwd: &Path, branch: &str) -> Result<String, String> {
    if let Some(remote) = config(cwd, &format!("branch.{branch}.pushRemote")).await? {
        return Ok(remote);
    }
    if let Some(remote) = config(cwd, "remote.pushDefault").await? {
        return Ok(remote);
    }
    let remotes = git(cwd, &["remote"]).await?;
    let mut remotes = remotes.lines();
    Ok(match (remotes.next(), remotes.next()) {
        (Some(only), None) => only.to_owned(),
        _ => "origin".to_owned(),
    })
}

async fn push(cwd: &Path) -> Result<String, String> {
    match current_branch(cwd).await? {
        Some(branch) if !has_upstream(cwd, &branch).await? => {
            let remote = push_remote(cwd, &branch).await?;
            told(cwd, &["push", "-u", ref_arg(&remote, "remote")?, "HEAD"]).await
        }
        _ => told(cwd, &["push"]).await,
    }
}

async fn sync(cwd: &Path) -> Result<String, String> {
    let upstream = match current_branch(cwd).await? {
        Some(branch) => has_upstream(cwd, &branch).await?,
        None => false,
    };
    let pulled = if upstream { told(cwd, &["pull"]).await? } else { String::new() };
    let pushed = push(cwd).await?;
    Ok([pulled.as_str(), pushed.as_str()].into_iter().filter(|s| !s.is_empty()).collect::<Vec<_>>().join("\n"))
}
