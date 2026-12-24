//! A checkout's status: `local` (branch, working-tree changes, hosting provider) and `remote`
//! (upstream, ahead/behind). One read is a handful of `git` runs.

use std::collections::HashMap;
use std::path::Path;

use serde_json::{Value, json};

use super::git;

/// The tree of an empty commit, compared against on a branch with no commit yet.
const EMPTY_TREE: &str = "4b825dc642cb6eb9a060e54bf8d69288fbee4904";

#[derive(Clone, PartialEq)]
pub struct Status {
    pub local: Value,
    pub remote: Value,
}

impl Status {
    fn not_a_repo() -> Status {
        Status {
            local: json!({
                "isRepo": false, "hasPrimaryRemote": false, "isDefaultRef": false, "refName": null,
                "hasWorkingTreeChanges": false, "workingTree": { "files": [], "insertions": 0, "deletions": 0 },
            }),
            remote: json!({ "hasUpstream": false, "aheadCount": 0, "behindCount": 0, "pr": null }),
        }
    }

    pub fn is_repo(&self) -> bool {
        self.local["isRepo"] == true
    }

    pub fn ref_name(&self) -> Option<String> {
        self.local["refName"].as_str().map(str::to_owned)
    }

    /// `vcs.refreshStatus`'s answer: both halves in one object.
    pub fn merged(&self) -> Value {
        let mut merged = self.local.clone();
        if let (Some(merged), Some(remote)) = (merged.as_object_mut(), self.remote.as_object()) {
            merged.extend(remote.clone());
        }
        merged
    }
}

/// The remotes in config order; the primary one is `origin` when there is one, else the first.
pub struct Remotes {
    pub names: Vec<(String, String)>,
}

impl Remotes {
    pub async fn read(cwd: &Path) -> Remotes {
        let text = git::read(cwd, &["config", "--get-regexp", r"^remote\..*\.url$"]).await.unwrap_or_default();
        let mut names: Vec<(String, String)> = Vec::new();
        for line in text.lines() {
            let Some((key, url)) = line.split_once(' ') else { continue };
            let Some(name) = key.strip_prefix("remote.").and_then(|k| k.strip_suffix(".url")) else { continue };
            if !names.iter().any(|(n, _)| n == name) {
                names.push((name.to_owned(), url.trim().to_owned()));
            }
        }
        Remotes { names }
    }

    pub fn primary(&self) -> Option<&(String, String)> {
        self.names.iter().find(|(n, _)| n == "origin").or(self.names.first())
    }
}

/// The default branch: what `refs/remotes/<primary>/HEAD` points at.
pub async fn default_branch(cwd: &Path, remotes: &Remotes) -> Option<String> {
    default_branch_of(cwd, &remotes.primary()?.0).await
}

pub async fn default_branch_of(cwd: &Path, remote: &str) -> Option<String> {
    let head = git::read(cwd, &["symbolic-ref", "--quiet", &format!("refs/remotes/{remote}/HEAD")]).await?;
    head.trim().strip_prefix(&format!("refs/remotes/{remote}/")).map(str::to_owned)
}

pub fn is_default(branch: Option<&str>, default: Option<&str>) -> bool {
    match (branch, default) {
        (Some(branch), Some(default)) => branch == default,
        (Some(branch), None) => branch == "main" || branch == "master",
        _ => false,
    }
}

/// The host of a remote URL: `git@host:owner/repo`, `ssh://git@host:22/owner/repo`. None for a
/// folder on this machine.
pub fn host_of(url: &str) -> Option<String> {
    let rest = url.split_once("://").map_or(url, |(_, rest)| rest);
    let host = rest.split(['/', ':']).next()?.rsplit('@').next()?.to_ascii_lowercase();
    (!host.is_empty() && !host.starts_with('.')).then_some(host)
}

/// The hosting site of a remote URL. A self-hosted GitLab whose name does not say so is known by
/// the user's `glab` sign-in.
pub async fn hosting(url: &str) -> Option<Value> {
    if let Some(provider) = provider(url) {
        return Some(provider);
    }
    let host = host_of(url)?;
    super::host::gitlab_hosts().await.contains(&host).then(|| json!({ "kind": "gitlab", "name": "GitLab Self-Hosted", "baseUrl": format!("https://{host}") }))
}

/// The hosting site a remote URL names by itself.
fn provider(url: &str) -> Option<Value> {
    let host = host_of(url)?;
    let labels: Vec<&str> = host.split('.').collect();
    let named = |kind: &str, name: &str, site: &str| {
        let name = if host == site { name.to_owned() } else { format!("{name} Self-Hosted") };
        json!({ "kind": kind, "name": name, "baseUrl": format!("https://{host}") })
    };
    if host == "altssh.gitlab.com" {
        return Some(json!({ "kind": "gitlab", "name": "GitLab", "baseUrl": "https://gitlab.com" }));
    }
    if host == "bitbucket.org" {
        return Some(json!({ "kind": "bitbucket", "name": "Bitbucket", "baseUrl": "https://bitbucket.org" }));
    }
    if host == "github.com" || labels.contains(&"github") {
        return Some(named("github", "GitHub", "github.com"));
    }
    if host == "gitlab.com" || labels.contains(&"gitlab") {
        return Some(named("gitlab", "GitLab", "gitlab.com"));
    }
    None
}

/// `git diff --numstat -z` output: lines added and removed per path (binary files count 0).
pub fn numstat(text: &str) -> HashMap<String, (u64, u64)> {
    let mut stats = HashMap::new();
    let mut fields = text.split('\0');
    while let Some(record) = fields.next() {
        let mut parts = record.splitn(3, '\t');
        let (Some(added), Some(removed), Some(path)) = (parts.next(), parts.next(), parts.next()) else { continue };
        // A rename: the old and new paths follow as two more fields.
        let path = if path.is_empty() {
            let _old = fields.next();
            fields.next().unwrap_or_default()
        } else {
            path
        };
        stats.insert(path.to_owned(), (added.parse().unwrap_or(0), removed.parse().unwrap_or(0)));
    }
    stats
}

/// What `git status --porcelain=2 --branch -z` says.
#[derive(Default)]
struct Porcelain {
    oid: Option<String>,
    head: Option<String>,
    upstream: Option<String>,
    ahead: u64,
    behind: u64,
    paths: Vec<String>,
}

fn porcelain(text: &str) -> Porcelain {
    let mut status = Porcelain::default();
    let mut records = text.split('\0');
    while let Some(record) = records.next() {
        if let Some(header) = record.strip_prefix("# ") {
            let (key, value) = header.split_once(' ').unwrap_or((header, ""));
            match key {
                "branch.oid" if value != "(initial)" => status.oid = Some(value.to_owned()),
                "branch.head" if value != "(detached)" && value != "(unknown)" => status.head = Some(value.to_owned()),
                "branch.upstream" => status.upstream = Some(value.to_owned()),
                "branch.ab" => {
                    for part in value.split(' ') {
                        if let Some(n) = part.strip_prefix('+') {
                            status.ahead = n.parse().unwrap_or(0);
                        } else if let Some(n) = part.strip_prefix('-') {
                            status.behind = n.parse().unwrap_or(0);
                        }
                    }
                }
                _ => {}
            }
            continue;
        }
        let path = match record.as_bytes().first() {
            Some(b'1') => record.splitn(9, ' ').nth(8),
            Some(b'2') => {
                let path = record.splitn(10, ' ').nth(9);
                let _original = records.next();
                path
            }
            Some(b'u') => record.splitn(11, ' ').nth(10),
            Some(b'?') => record.get(2..),
            _ => None,
        };
        if let Some(path) = path.filter(|p| !p.is_empty()) {
            status.paths.push(path.to_owned());
        }
    }
    status
}

/// Reads the whole status of the checkout at `cwd`. A folder that is not in a repository (or does
/// not exist) reads as `isRepo: false`.
pub async fn read(cwd: &Path) -> Status {
    if !cwd.is_dir() || git::read(cwd, &["rev-parse", "--show-toplevel"]).await.is_none() {
        return Status::not_a_repo();
    }
    let (porcelain_text, remotes) = tokio::join!(git::read(cwd, &["status", "--porcelain=2", "--branch", "-z"]), Remotes::read(cwd));
    let Some(porcelain_text) = porcelain_text else { return Status::not_a_repo() };
    let status = porcelain(&porcelain_text);
    let base = status.oid.as_deref().unwrap_or(EMPTY_TREE).to_owned();
    let numstat_args = ["diff-index", "-M", "--numstat", "-z", &base, "--"];
    let (stats, default) = tokio::join!(git::read(cwd, &numstat_args), default_branch(cwd, &remotes));
    let stats = numstat(&stats.unwrap_or_default());
    let mut files = Vec::with_capacity(status.paths.len());
    let (mut insertions, mut deletions) = (0, 0);
    for path in &status.paths {
        let (added, removed) = stats.get(path).copied().unwrap_or((0, 0));
        insertions += added;
        deletions += removed;
        files.push(json!({ "path": path, "insertions": added, "deletions": removed }));
    }
    let branch = status.head.as_deref();
    let is_default = is_default(branch, default.as_deref());
    let primary = remotes.primary().map(|(name, _)| name.clone());
    let compare_with = match (&default, &primary) {
        (Some(default), _) if !is_default && status.oid.is_some() => {
            let remote = primary.as_ref().map(|r| format!("{r}/{default}"));
            match remote {
                Some(remote) if git::read(cwd, &["rev-parse", "--verify", "--quiet", &format!("refs/remotes/{remote}")]).await.is_some() => Some(remote),
                _ => Some(default.clone()),
            }
        }
        _ => None,
    };
    let (branch_changes, ahead_of_default) = match &compare_with {
        Some(target) => branch_changes(cwd, target).await,
        None => (Value::Null, 0),
    };
    let mut local = json!({
        "isRepo": true,
        "hasPrimaryRemote": !remotes.names.is_empty(),
        "isDefaultRef": is_default,
        "refName": branch,
        "headSha": status.oid,
        "hasWorkingTreeChanges": !status.paths.is_empty(),
        "workingTree": { "files": files, "insertions": insertions, "deletions": deletions },
        "branchChanges": branch_changes,
    });
    if let Some((_, url)) = remotes.primary()
        && let Some(provider) = hosting(url).await
    {
        local["sourceControlProvider"] = provider;
    }
    let has_upstream = status.upstream.is_some();
    let remote = json!({
        "hasUpstream": has_upstream,
        // Never pushed: every commit past the base is waiting to be pushed.
        "aheadCount": if has_upstream { status.ahead } else { ahead_of_default },
        "behindCount": status.behind,
        "aheadOfDefaultCount": ahead_of_default,
        "pr": null,
    });
    Status { local, remote }
}

/// Lines changed on this branch since it left `target`, and its commits not in `target`.
async fn branch_changes(cwd: &Path, target: &str) -> (Value, u64) {
    let (range, ahead_range) = (format!("{target}...HEAD"), format!("{target}..HEAD"));
    let (diff_args, count_args) = (["diff", "--numstat", "-z", &range, "--"], ["rev-list", "--count", &ahead_range]);
    let (diff, count) = tokio::join!(git::read(cwd, &diff_args), git::read(cwd, &count_args));
    let Some(diff) = diff else { return (Value::Null, 0) };
    let (insertions, deletions) = numstat(&diff).values().fold((0, 0), |(a, d), (x, y)| (a + x, d + y));
    let ahead = count.and_then(|c| c.trim().parse().ok()).unwrap_or(0);
    (json!({ "baseRef": target, "insertions": insertions, "deletions": deletions }), ahead)
}

/// `subscribeVcsStatus` with `omitWorkingTreeFiles`: the file list replaced by its count and a digest.
pub fn without_files(local: &Value) -> Value {
    let mut local = local.clone();
    let files = local["workingTree"]["files"].as_array().cloned().unwrap_or_default();
    let tree = &mut local["workingTree"];
    tree["files"] = json!([]);
    tree["filesOmitted"] = json!(true);
    tree["fileCount"] = json!(files.len());
    if !files.is_empty() {
        let list: Vec<Value> = files.iter().map(|f| json!([f["path"], f["insertions"], f["deletions"]])).collect();
        tree["filesDigest"] = json!(git::digest(&Value::Array(list).to_string()));
    }
    local
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn porcelain_records_are_read() {
        let text = "# branch.oid abc\0# branch.head main\0# branch.upstream origin/main\0# branch.ab +2 -1\0\
1 .M N... 100644 100644 100644 h1 h2 src/a b.rs\0\
2 R. N... 100644 100644 100644 h1 h2 R100 new.rs\0old.rs\0\
? notes/\0";
        let status = porcelain(text);
        assert_eq!((status.oid.as_deref(), status.head.as_deref(), status.upstream.as_deref()), (Some("abc"), Some("main"), Some("origin/main")));
        assert_eq!((status.ahead, status.behind), (2, 1));
        assert_eq!(status.paths, ["src/a b.rs", "new.rs", "notes/"]);
        let unborn = porcelain("# branch.oid (initial)\0# branch.head (detached)\0");
        assert_eq!((unborn.oid, unborn.head), (None, None));
    }

    #[test]
    fn numstat_counts_renames_under_the_new_name() {
        let stats = numstat("3\t1\tsrc/a.rs\0-\t-\timg.png\0\x30\t2\t\0old.rs\0new.rs\0");
        assert_eq!(stats["src/a.rs"], (3, 1));
        assert_eq!(stats["img.png"], (0, 0));
        assert_eq!(stats["new.rs"], (0, 2));
    }

    #[test]
    fn hosting_sites_are_named_as_zerux_does() {
        assert_eq!(provider("git@github.com:acme/web.git").unwrap()["name"], "GitHub");
        assert_eq!(provider("https://gitlab.example.com/a/b.git").unwrap(), json!({ "kind": "gitlab", "name": "GitLab Self-Hosted", "baseUrl": "https://gitlab.example.com" }));
        assert_eq!(provider("ssh://git@bitbucket.org:22/a/b").unwrap()["kind"], "bitbucket");
        assert_eq!(provider("/srv/repos/x.git"), None);
        assert!(is_default(Some("master"), None) && !is_default(Some("main"), Some("develop")));
    }
}
