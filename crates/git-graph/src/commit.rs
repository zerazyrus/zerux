//! A commit's changed files and diff for the details panel, and the repository id for settings.

use serde::Serialize;
use serde_json::Value;

use crate::actions::require_commit_arg;
use crate::git::{argv, git};
use crate::js;

/// Diffs above this many bytes are cut, like Source Control's diff.
const DIFF_CAP: usize = 2 * 1024 * 1024;

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FileEntry {
    pub path: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub old_path: Option<String>,
    pub status: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub added: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub removed: Option<u64>,
}

/// `<parent> <commit>` for a commit with parents (merges and stashes compare with the first
/// parent), `--root <commit>` for a root commit.
async fn diff_range(cwd: &str, commit: &str) -> Result<Vec<String>, String> {
    let out = git(&argv(["rev-list", "--parents", "-n1", commit]), cwd).await?;
    let mut ids = out.stdout.split_whitespace();
    let commit = ids.next().ok_or_else(|| format!("Invalid commit: {commit}"))?.to_string();
    Ok(match ids.next() {
        Some(parent) => vec![parent.to_string(), commit],
        None => vec!["--root".into(), commit],
    })
}

fn status_name(code: &str) -> &'static str {
    match code.as_bytes().first() {
        Some(b'A' | b'C') => "added",
        Some(b'D') => "deleted",
        Some(b'R') => "renamed",
        _ => "modified",
    }
}

/// `git diff-tree -z --name-status` → entries in output order.
pub fn parse_name_status(stdout: &str) -> Vec<FileEntry> {
    let mut parts = stdout.split('\0').filter(|p| !p.is_empty());
    let mut entries = Vec::new();
    while let Some(code) = parts.next() {
        let status = status_name(code);
        let two_paths = matches!(code.as_bytes().first(), Some(b'R' | b'C'));
        let first = parts.next().unwrap_or_default().to_string();
        let (path, old_path) = if two_paths {
            (parts.next().unwrap_or_default().to_string(), Some(first))
        } else {
            (first, None)
        };
        entries.push(FileEntry { path, old_path, status, added: None, removed: None });
    }
    entries
}

/// Fills line counts from `git diff-tree -z --numstat`; binary files keep none.
pub fn apply_numstat(entries: &mut [FileEntry], stdout: &str) {
    let mut parts = stdout.split('\0');
    while let Some(head) = parts.next() {
        let mut fields = head.splitn(3, '\t');
        let (Some(added), Some(removed), Some(path)) = (fields.next(), fields.next(), fields.next())
        else {
            continue;
        };
        // A rename leaves the path empty and sends old and new path as the next two fields.
        let path = if path.is_empty() {
            parts.next();
            parts.next().unwrap_or_default()
        } else {
            path
        };
        if let Some(entry) = entries.iter_mut().find(|e| e.path == path) {
            entry.added = added.parse().ok();
            entry.removed = removed.parse().ok();
        }
    }
}

pub async fn commit_files(cwd: &str, commit: Option<&Value>) -> Result<Value, String> {
    let commit = require_commit_arg(commit)?;
    let range = diff_range(cwd, &commit).await?;
    let base = |mode: &str| {
        let mut args = argv(["diff-tree", "-r", "-M", "-z", "--no-commit-id", mode]);
        args.extend(range.iter().cloned());
        args
    };
    let (name_args, stat_args) = (base("--name-status"), base("--numstat"));
    let (names, stats) = tokio::join!(git(&name_args, cwd), git(&stat_args, cwd));
    let mut entries = parse_name_status(&names?.stdout);
    apply_numstat(&mut entries, &stats?.stdout);
    serde_json::to_value(entries).map_err(|e| e.to_string())
}

fn optional_path(value: Option<&Value>) -> Result<Option<String>, String> {
    match value {
        Some(Value::String(path)) if !path.is_empty() => Ok(Some(path.clone())),
        None | Some(Value::Null) | Some(Value::String(_)) => Ok(None),
        Some(other) => Err(format!("Invalid file: {}", js::to_string(Some(other)))),
    }
}

/// The commit's patch, limited to `file` (and its pre-rename `old_file`, so the rename is kept).
pub async fn commit_diff(
    cwd: &str,
    commit: Option<&Value>,
    file: Option<&Value>,
    old_file: Option<&Value>,
) -> Result<Value, String> {
    let commit = require_commit_arg(commit)?;
    let mut args = argv(["diff-tree", "-p", "-M", "--no-color", "--no-ext-diff", "--no-commit-id"]);
    args.extend(diff_range(cwd, &commit).await?);
    if let Some(file) = optional_path(file)? {
        args.push("--".into());
        args.push(file);
        args.extend(optional_path(old_file)?);
    }
    let mut text = git(&args, cwd).await?.stdout;
    let truncated = text.len() > DIFF_CAP;
    if truncated {
        let mut cut = DIFF_CAP;
        while !text.is_char_boundary(cut) {
            cut -= 1;
        }
        text.truncate(text[..cut].rfind('\n').map_or(cut, |i| i + 1));
    }
    Ok(serde_json::json!({ "text": text, "truncated": truncated }))
}

/// The main worktree's root: the same id for every linked worktree of a repository.
pub async fn repo_root(cwd: &str) -> Result<Value, String> {
    let common = git(&argv(["rev-parse", "--path-format=absolute", "--git-common-dir"]), cwd).await?;
    let common = js::trim(&common.stdout);
    if let Some(root) = common.strip_suffix("/.git") {
        return Ok(Value::String(root.to_string()));
    }
    let top = git(&argv(["rev-parse", "--show-toplevel"]), cwd).await?;
    Ok(Value::String(js::trim(&top.stdout).to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_renames_and_counts() {
        let mut entries = parse_name_status("M\0a.txt\0R087\0old/b.txt\0new/b.txt\0A\0img.png\0D\0gone\0");
        apply_numstat(&mut entries, "1\t2\ta.txt\03\t0\t\0old/b.txt\0new/b.txt\0-\t-\timg.png\00\t5\tgone\0");
        let json = serde_json::to_value(&entries).unwrap();
        assert_eq!(
            json,
            serde_json::json!([
                { "path": "a.txt", "status": "modified", "added": 1, "removed": 2 },
                { "path": "new/b.txt", "oldPath": "old/b.txt", "status": "renamed", "added": 3, "removed": 0 },
                { "path": "img.png", "status": "added" },
                { "path": "gone", "status": "deleted", "added": 0, "removed": 5 },
            ])
        );
    }
}
