//! The Diff panel's git side: the working tree, the branch since it left its
//! base, or one commit. The list of files comes first; the panel then asks for each file's
//! patch as it is shown. Untracked files are included through an index of our own.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use serde_json::{Value, json};
use zerux_protocol::Exit;

use super::checkpoints::{TempIndex, stage};
use super::git::{self, Extra, Output};
use super::status::{Remotes, default_branch};
use crate::threads::now;

/// How the UI's patch reader expects a patch.
pub const PATCH_ARGS: [&str; 7] = ["--find-renames", "--no-color", "--no-ext-diff", "--no-textconv", "--submodule=short", "--src-prefix=a/", "--dst-prefix=b/"];
/// Limits: a whole patch, one file, a list of files.
const MAX_PATCH: usize = 120_000;
const MAX_FILE: usize = 1024 * 1024;
const MAX_LIST: usize = 16 * 1024 * 1024;
const MAX_COMMITS: usize = 100;
const TRUNCATED_MARKER: &str = "\n\n[truncated]";
const EMPTY_TREE: &str = "4b825dc642cb6eb9a060e54bf8d69288fbee4904";

type Failed = Value;

fn failure(cwd: &Path, detail: impl Into<String>) -> Failed {
    git::error("review", "git diff", &cwd.to_string_lossy(), detail)
}

pub async fn command(tag: &str, payload: &Value) -> Exit {
    let Some(cwd) = payload["cwd"].as_str() else { return Exit::die(format!("{tag} needs cwd")) };
    let folder = Path::new(cwd);
    let root = if folder.is_dir() { git::read(folder, &["rev-parse", "--show-toplevel"]).await } else { None };
    let root = root.map(|r| PathBuf::from(r.trim_end_matches('\n')));
    let result = match (tag, root) {
        ("review.getDiffPreview", None) => Ok(json!({ "cwd": cwd, "generatedAt": now(), "sources": [] })),
        ("review.getDiffPreview", Some(root)) => preview(&root, payload).await.map(|sources| json!({ "cwd": cwd, "generatedAt": now(), "sources": sources })),
        ("review.getBranchCommits", None) => Ok(json!({ "commits": [], "truncated": false })),
        ("review.getBranchCommits", Some(root)) => branch_commits(&root, payload).await,
        (_, None) => Err(failure(folder, "This folder is not a Git repository.")),
        (_, Some(root)) => file_contents(&root, payload).await,
    };
    match result {
        Ok(value) => Exit::Success { value },
        Err(error) => Exit::fail(error),
    }
}

/// Runs a git read that has to succeed.
async fn must(cwd: &Path, args: &[&str], extra: Extra<'_>) -> Result<Output, Failed> {
    let output = git::run_with(cwd, args, git::READ, extra).await.map_err(|e| failure(cwd, e))?;
    if output.ok() { Ok(output) } else { Err(failure(cwd, git::detail(&output, "Could not read the diff."))) }
}

async fn resolve(cwd: &Path, revision: &str) -> Option<String> {
    git::read(cwd, &["rev-parse", "--verify", "--quiet", "--end-of-options", &format!("{revision}^{{commit}}")]).await.map(|s| s.trim().to_owned())
}

/// What the branch is compared with, and the commit where they part. Without a base (no
/// remote, on the default branch) it is the last commit.
async fn merge_base(cwd: &Path, explicit: Option<&str>) -> Result<(Option<String>, String), Failed> {
    let head = resolve(cwd, "HEAD").await;
    let base = match explicit {
        Some(base) => Some(base.to_owned()),
        None => {
            let remotes = Remotes::read(cwd).await;
            let branch = git::read(cwd, &["symbolic-ref", "--quiet", "--short", "HEAD"]).await;
            let branch = branch.as_deref().map(str::trim);
            let mut names = Vec::new();
            if let (Some((remote, _)), Some(default)) = (remotes.primary(), default_branch(cwd, &remotes).await) {
                names.push(format!("{remote}/{default}"));
                names.push(default);
            }
            names.extend(["main".to_owned(), "master".to_owned()]);
            let mut found = None;
            for name in names {
                if Some(name.as_str()) != branch && resolve(cwd, &name).await.is_some() {
                    found = Some(name);
                    break;
                }
            }
            found
        }
    };
    let Some(base) = base else { return Ok((None, "HEAD".to_owned())) };
    let found = git::read(cwd, &["merge-base", "--end-of-options", &base, "HEAD"]).await.map(|s| s.trim().to_owned()).filter(|s| !s.is_empty());
    match found {
        Some(commit) => Ok((Some(base), commit)),
        None if explicit.is_none() && head.is_none() => Ok((None, "HEAD".to_owned())),
        None => Err(failure(cwd, format!("Could not find a common commit between '{base}' and HEAD."))),
    }
}

/// The commit `sha` and its first parent (the empty tree for a root commit).
async fn commit_of(cwd: &Path, sha: &str) -> Result<(String, String), Failed> {
    let gone = || failure(cwd, "Selected commit is invalid or no longer available.");
    if !matches!(sha.len(), 40 | 64) || !sha.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(gone());
    }
    let line = git::read(cwd, &["rev-list", "--parents", "--max-count=1", sha]).await.ok_or_else(gone)?;
    let mut ids = line.split_whitespace().map(str::to_owned);
    let commit = ids.next().ok_or_else(gone)?;
    Ok((commit, ids.next().unwrap_or_else(|| EMPTY_TREE.to_owned())))
}

/// `git diff --raw --numstat -z`: each file with its kind of change and lines added and removed.
fn file_stats(text: &str) -> Vec<Value> {
    let mut kinds: HashMap<&str, &str> = HashMap::new();
    let mut files = Vec::new();
    let mut fields = text.split('\0');
    while let Some(field) = fields.next() {
        if let Some(raw) = field.strip_prefix(':') {
            let status = raw.rsplit(' ').next().unwrap_or_default();
            if status.starts_with(['R', 'C']) {
                fields.next();
            }
            let kind = match status {
                "A" | "C100" => "new",
                "D" => "deleted",
                "R100" => "rename-pure",
                s if s.starts_with('R') => "rename-changed",
                s if s.starts_with('C') => "new",
                _ => "change",
            };
            kinds.insert(fields.next().unwrap_or_default(), kind);
            continue;
        }
        let mut parts = field.splitn(3, '\t');
        let (Some(added), Some(removed), Some(path)) = (parts.next(), parts.next(), parts.next()) else { continue };
        let (previous, path) = if path.is_empty() { (fields.next(), fields.next().unwrap_or_default()) } else { (None, path) };
        files.push(json!({
            "path": path, "previousPath": previous, "changeType": kinds.get(path).copied().unwrap_or("change"),
            "additions": added.parse::<u64>().unwrap_or(0), "deletions": removed.parse::<u64>().unwrap_or(0),
        }));
    }
    files
}

/// What one comparison holds: its files, and its patch unless only the list was asked for.
struct Comparison {
    files: Vec<Value>,
    patch: String,
    truncated: bool,
}

/// What of a comparison was asked for.
struct Wanted {
    paths: Vec<String>,
    ignore_whitespace: bool,
    list_only: bool,
}

/// Compares `revisions`: two commits, or one with the files on disk.
async fn compare(cwd: &Path, revisions: &[&str], env: &[(&str, &str)], wanted: &Wanted) -> Result<Comparison, Failed> {
    let mut base = vec!["-c", "diff.suppressBlankEmpty=false", "-c", "diff.relative=false", "diff"];
    base.extend(PATCH_ARGS);
    if wanted.ignore_whitespace {
        base.push("--ignore-all-space");
    }
    let tail: Vec<&str> = revisions.iter().copied().chain(["--"]).chain(wanted.paths.iter().map(String::as_str)).collect();
    let list_args: Vec<&str> = base.iter().copied().chain(["--raw", "--no-abbrev", "--numstat", "-z"]).chain(tail.iter().copied()).collect();
    let list = must(cwd, &list_args, Extra { env, max_stdout: Some(MAX_LIST), ..Extra::default() }).await?;
    let files = file_stats(&list.stdout);
    if wanted.list_only || files.is_empty() {
        return Ok(Comparison { files, patch: String::new(), truncated: list.truncated });
    }
    let patch_args: Vec<&str> = base.iter().copied().chain(["--patch"]).chain(tail.iter().copied()).collect();
    let limit = if wanted.paths.is_empty() { MAX_PATCH } else { MAX_FILE };
    let output = must(cwd, &patch_args, Extra { env, max_stdout: Some(limit), ..Extra::default() }).await?;
    let mut patch = output.stdout;
    if output.truncated {
        patch.push_str(TRUNCATED_MARKER);
    }
    Ok(Comparison { files, patch, truncated: output.truncated })
}

fn source(fields: Value, comparison: Comparison, list_only: bool) -> Value {
    let mut source = fields;
    let files = Value::Array(comparison.files);
    source["diffHash"] = json!(git::digest(&json!([comparison.patch, files]).to_string()));
    source["files"] = files;
    source["diff"] = json!(comparison.patch);
    source["truncated"] = json!(comparison.truncated);
    if list_only {
        source["patchesDeferred"] = json!(true);
    }
    source
}

async fn preview(cwd: &Path, input: &Value) -> Result<Vec<Value>, Failed> {
    let file = &input["file"];
    let kind = file["sourceKind"].as_str().or(input["sourceKind"].as_str());
    let paths: Vec<String> = [&file["path"], &file["previousPath"]].into_iter().filter_map(Value::as_str).map(|p| format!(":(top,literal){p}")).collect();
    let list_only = input["metadataOnly"] == true && paths.is_empty();
    let wanted = Wanted { paths, ignore_whitespace: input["ignoreWhitespace"] == true, list_only };

    if input["commitSha"].is_string() || kind == Some("commit") {
        let (commit, parent) = commit_of(cwd, input["commitSha"].as_str().unwrap_or_default()).await?;
        let comparison = compare(cwd, &[&parent, &commit], &[], &wanted).await?;
        let subject = git::read(cwd, &["show", "-s", "--no-notes", "--no-show-signature", "--encoding=UTF-8", "--format=%s", &commit]).await.unwrap_or_default();
        let mut fields = json!({ "id": commit, "kind": "commit", "title": format!("Commit {}", &commit[..7]), "baseRef": parent, "headRef": commit });
        let subject: String = subject.trim().chars().take(300).collect();
        if !subject.is_empty() {
            fields["commitSubject"] = json!(subject);
        }
        return Ok(vec![source(fields, comparison, list_only)]);
    }

    // Untracked files show as new ones.
    let index = TempIndex::copy(cwd).await.map_err(|e| failure(cwd, e))?;
    let env = [("GIT_INDEX_FILE", index.path())];
    stage(cwd, "-N", &env).await.map_err(|e| failure(cwd, e))?;
    let has_head = resolve(cwd, "HEAD").await.is_some();
    let head = if has_head { "HEAD" } else { EMPTY_TREE };
    let mut sources = Vec::new();
    if kind != Some("branch-range") {
        let comparison = compare(cwd, &[head], &env, &wanted).await?;
        let fields = json!({ "id": "working-tree", "kind": "working-tree", "title": "Uncommitted", "baseRef": "HEAD", "headRef": null });
        sources.push(source(fields, comparison, list_only));
    }
    if kind != Some("working-tree") {
        let base_ref = input["baseRef"].as_str();
        let (base, commit) = match input["mergeBase"].as_str() {
            Some(known) if known == "HEAD" || (matches!(known.len(), 40 | 64) && known.bytes().all(|b| b.is_ascii_hexdigit())) => (base_ref.map(str::to_owned), known.to_owned()),
            _ => merge_base(cwd, base_ref).await?,
        };
        let revision = if commit == "HEAD" { head } else { &commit };
        let comparison = compare(cwd, &[revision], &env, &wanted).await?;
        let branch = git::read(cwd, &["symbolic-ref", "--quiet", "--short", "HEAD"]).await;
        let title = base.as_ref().map_or("Changes".to_owned(), |base| format!("Changes vs {base}"));
        let fields = json!({
            "id": "branch-range", "kind": "branch-range", "title": title, "baseRef": base,
            "headRef": branch.as_deref().map_or("HEAD", str::trim), "mergeBase": commit,
        });
        sources.push(source(fields, comparison, list_only));
    }
    Ok(sources)
}

async fn branch_commits(cwd: &Path, input: &Value) -> Result<Value, Failed> {
    if resolve(cwd, "HEAD").await.is_none() {
        return Ok(json!({ "commits": [], "truncated": false }));
    }
    let (_, base) = merge_base(cwd, input["baseRef"].as_str()).await?;
    let (limit, range) = (format!("--max-count={}", MAX_COMMITS + 1), format!("{base}..HEAD"));
    let log = must(cwd, &["log", "-z", "--no-notes", "--no-show-signature", "--encoding=UTF-8", "--format=%H%x00%s%x00%cI", &limit, &range], Extra::default()).await?;
    let fields: Vec<&str> = log.stdout.split('\0').collect();
    let mut commits: Vec<Value> = fields
        .chunks_exact(3)
        .map(|c| json!({ "sha": c[0], "subject": c[1].chars().take(300).collect::<String>(), "committedAt": c[2] }))
        .collect();
    let truncated = commits.len() > MAX_COMMITS;
    commits.truncate(MAX_COMMITS);
    Ok(json!({ "commits": commits, "truncated": truncated }))
}

async fn at_revision(cwd: &Path, revision: &str, path: &str) -> Result<String, Failed> {
    let output = must(cwd, &["show", "--end-of-options", &format!("{revision}:{path}")], Extra { max_stdout: Some(MAX_FILE), ..Extra::default() }).await?;
    if output.truncated {
        return Err(failure(cwd, format!("Diff file '{path}' exceeds the 1 MB expansion limit.")));
    }
    if output.stdout.contains('\0') {
        return Err(failure(cwd, format!("Cannot expand binary file '{path}'.")));
    }
    Ok(output.stdout)
}

async fn on_disk(root: &Path, path: &str) -> Result<String, Failed> {
    let unreadable = |_| failure(root, format!("Could not read diff file '{path}'."));
    let (real_root, target) = (tokio::fs::canonicalize(root).await.map_err(unreadable)?, tokio::fs::canonicalize(root.join(path)).await.map_err(unreadable)?);
    if !target.starts_with(&real_root) {
        return Err(failure(root, format!("Diff file '{path}' resolves outside the review workspace.")));
    }
    let info = tokio::fs::metadata(&target).await.map_err(unreadable)?;
    if !info.is_file() {
        return Err(failure(root, format!("Diff path '{path}' is not a file.")));
    }
    if info.len() > MAX_FILE as u64 {
        return Err(failure(root, format!("Diff file '{path}' exceeds the 1 MB expansion limit.")));
    }
    let bytes = tokio::fs::read(&target).await.map_err(unreadable)?;
    if bytes.contains(&0) {
        return Err(failure(root, format!("Cannot expand binary file '{path}'.")));
    }
    Ok(String::from_utf8_lossy(&bytes).into_owned())
}

/// Both sides of one file whole, for showing the unchanged lines around a change.
async fn file_contents(cwd: &Path, input: &Value) -> Result<Value, Failed> {
    let text = |key: &str| input[key].as_str().unwrap_or_default();
    let (old_path, new_path) = (text("oldPath"), text("newPath"));
    let commit = match text("sourceKind") {
        "commit" => Some(commit_of(cwd, text("headRef")).await?),
        _ => None,
    };
    let old_revision = match (&commit, text("sourceKind")) {
        (Some((_, parent)), _) => parent.clone(),
        (None, "working-tree") => input["baseRef"].as_str().unwrap_or("HEAD").to_owned(),
        _ => merge_base(cwd, input["baseRef"].as_str()).await?.1,
    };
    let old = if text("changeType") == "new" { String::new() } else { at_revision(cwd, &old_revision, old_path).await? };
    let new = match (&commit, text("changeType")) {
        (_, "deleted") => String::new(),
        (Some((commit, _)), _) => at_revision(cwd, commit, new_path).await?,
        (None, _) => on_disk(cwd, new_path).await?,
    };
    Ok(json!({ "oldContents": old, "newContents": new }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn files_carry_their_kind_of_change() {
        let raw = ":100644 100644 a b M\0a.rs\0:100644 100644 a a R100\0old\0new\0:000000 100644 0 0 A\0n\n1\t2\ta.rs\0";
        let text = format!("{}{}", raw.replace("n\n", "n\0"), "0\t0\t\0old\0new\0-\t-\tn\0");
        let files = file_stats(&text);
        assert_eq!(files[0], json!({ "path": "a.rs", "previousPath": null, "changeType": "change", "additions": 1, "deletions": 2 }));
        assert_eq!((files[1]["path"].as_str(), files[1]["previousPath"].as_str(), files[1]["changeType"].as_str()), (Some("new"), Some("old"), Some("rename-pure")));
        assert_eq!((files[2]["changeType"].as_str(), files[2]["additions"].as_u64()), (Some("new"), Some(0)));
    }
}
