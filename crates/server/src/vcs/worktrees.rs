//! Making a worktree: from a branch of the remote as it is now, on a new branch that remembers its
//! base, with only the files `zerux.json` asks for, and with its submodules. Says how far it is; a
//! caller that goes away stops git.

use std::path::{Path, PathBuf};
use std::process::Stdio;

use serde_json::Value;
use tokio::io::{AsyncReadExt, AsyncWriteExt};

use super::actions::base_key;
use super::git::{self, Extra};
use super::status::{Remotes, default_branch_of};
use crate::project_file::ProjectFile;

const OPERATION: &str = "GitVcsDriver.createWorktree";
const COMMAND: &str = "git worktree add";
/// The end of what a failed git printed that is kept.
const SAID_LINES: usize = 5;

pub enum Step<'a> {
    BranchMade,
    /// The folder is about to be filled; giving up now has to remove it.
    Claimed(&'a Path),
    Checkout(u8),
    SubmodulesStarted,
    SubmodulesOff,
    Submodule(&'a str),
    /// With what went wrong, which leaves the worktree usable.
    SubmodulesDone(Option<&'a str>),
}

pub type Report<'a> = &'a (dyn Fn(Step) + Send + Sync);

pub struct Request<'a> {
    pub cwd: &'a Path,
    /// What is checked out, or where the new branch starts.
    pub start: &'a str,
    pub branch: Option<&'a str>,
    /// The ref the new branch is compared with later.
    pub base: Option<&'a str>,
    pub path: Option<&'a Path>,
    /// How submodules are filled when the project's own file does not say.
    pub submodules: Option<&'a str>,
}

fn refuse(cwd: &Path, detail: impl Into<String>) -> Value {
    git::error(OPERATION, COMMAND, &cwd.to_string_lossy(), detail)
}

/// `git worktree add` reads `-` as the previous checkout; other commands do not.
fn spelled(reference: &str) -> &str {
    if reference == "-" { "@{-1}" } else { reference }
}

pub async fn has_commit(cwd: &Path, reference: &str) -> bool {
    git::read(cwd, &["rev-parse", "--verify", "--quiet", "--end-of-options", &format!("{}^{{commit}}", spelled(reference))]).await.is_some()
}

pub async fn local_branches(cwd: &Path) -> Vec<String> {
    let text = git::read(cwd, &["for-each-ref", "--format=%(refname:lstrip=2)", "refs/heads"]).await.unwrap_or_default();
    text.lines().map(str::to_owned).collect()
}

pub async fn current_branch(cwd: &Path) -> Option<String> {
    git::read(cwd, &["symbolic-ref", "--quiet", "--short", "HEAD"]).await.map(|branch| branch.trim().to_owned())
}

/// The remote and its branch a ref such as `origin/main` names. Remote names may hold slashes.
fn split_remote<'a>(reference: &'a str, remotes: &Remotes) -> Option<(String, &'a str)> {
    let mut names: Vec<&String> = remotes.names.iter().map(|(name, _)| name).collect();
    names.sort_by_key(|name| std::cmp::Reverse(name.len()));
    names.into_iter().find_map(|name| Some((name.clone(), reference.strip_prefix(name.as_str())?.strip_prefix('/').filter(|branch| !branch.is_empty())?)))
}

/// Whether a remote could have a branch of this name, unlike `HEAD~1` or `:/text`.
fn is_branch_name(name: &str) -> bool {
    let odd = |c: char| c <= ' ' || matches!(c, '\u{7f}' | '~' | '^' | ':' | '?' | '*' | '[' | '\\');
    name != "HEAD" && !name.starts_with('-') && !name.contains(odd) && !name.contains("..") && !name.contains("@{")
}

/// The remote branch a worktree based on `base` starts from; None when no remote serves it.
pub async fn base_remote(cwd: &Path, base: &str) -> Option<(String, String)> {
    let remotes = Remotes::read(cwd).await;
    let heads = git::read(cwd, &["for-each-ref", "--format=%(refname)%09%(upstream:remotename)%09%(upstream:remoteref)", &format!("refs/heads/{base}")]).await.unwrap_or_default();
    let local = heads.lines().map(|line| line.split('\t').collect::<Vec<_>>()).find(|fields| fields[0].strip_prefix("refs/heads/") == Some(base));
    let tracked = match &local {
        // A remote of "." tracks another local branch.
        Some(fields) => fields.get(1).filter(|name| remotes.names.iter().any(|(known, _)| known == *name)).and_then(|name| {
            Some(((*name).to_owned(), fields.get(2)?.strip_prefix("refs/heads/")?.to_owned()))
        }),
        None => split_remote(base, &remotes).map(|(remote, branch)| (remote, branch.to_owned())),
    };
    let (remote, branch) = tracked.unwrap_or_else(|| ("origin".to_owned(), base.to_owned()));
    (remotes.names.iter().any(|(known, _)| *known == remote) && is_branch_name(&branch)).then_some((remote, branch))
}

/// Fetches one branch. Ok(None) when the remote no longer has it, whatever its old tracking ref says.
pub async fn fetch_base(cwd: &Path, remote: &str, branch: &str) -> Result<Option<(String, String)>, String> {
    let tracking = format!("refs/remotes/{remote}/{branch}");
    let output = git::run(cwd, &["fetch", "--quiet", "--no-tags", "--", remote, &format!("+refs/heads/{branch}:{tracking}")], None).await?;
    if !output.ok() {
        let missing = output.stderr.contains(&format!("couldn't find remote ref refs/heads/{branch}"));
        return if missing { Ok(None) } else { Err(git::detail(&output, "git fetch failed")) };
    }
    let commit = git::read(cwd, &["rev-parse", "--verify", "--quiet", &format!("{tracking}^{{commit}}")]).await;
    Ok(commit.map(|commit| (commit.trim().to_owned(), tracking)))
}

/// Where a worktree starts when its base is gone: the default branch of the remote, else what
/// the folder has checked out. The start, and the ref it is compared with.
pub async fn fallback_base(cwd: &Path, remote: Option<&str>) -> Option<(String, String)> {
    if let Some(remote) = remote
        && let Some(branch) = default_branch_of(cwd, remote).await
    {
        match fetch_base(cwd, remote, &branch).await {
            Ok(Some(found)) => return Some(found),
            Ok(None) => {}
            Err(_) => {
                let tracking = format!("refs/remotes/{remote}/{branch}");
                if has_commit(cwd, &tracking).await {
                    return Some((tracking.clone(), tracking));
                }
            }
        }
    }
    if let Some(branch) = current_branch(cwd).await {
        return Some((branch.clone(), branch));
    }
    has_commit(cwd, "HEAD").await.then(|| ("HEAD".to_owned(), "HEAD".to_owned()))
}

/// The first of `name`, `name-2`, ... no branch has. A name below or above an existing branch
/// (`a/b` with `a`) cannot be a branch either, so it is flattened.
pub fn free_name(name: &str, taken: &[String]) -> String {
    let lower: Vec<String> = taken.iter().map(|name| name.to_lowercase()).collect();
    let nests = |name: &str| lower.iter().any(|other| other.starts_with(&format!("{name}/")) || name.starts_with(&format!("{other}/")));
    let name = if nests(&name.to_lowercase()) { name.replace('/', "-") } else { name.to_owned() };
    let free = |candidate: &String| !lower.contains(&candidate.to_lowercase()) && !nests(&candidate.to_lowercase());
    std::iter::once(name.clone()).chain((2..).map(|n| format!("{name}-{n}"))).find(free).unwrap_or(name)
}

/// Renames the branch, to a free name like the one asked for. Returns the name it got.
pub async fn rename_branch(cwd: &Path, old: &str, new: &str) -> Result<String, String> {
    if old == new {
        return Ok(new.to_owned());
    }
    let taken: Vec<String> = local_branches(cwd).await.into_iter().filter(|name| name != old).collect();
    let name = free_name(new, &taken);
    let output = git::run(cwd, &["branch", "-m", "--", old, &name], git::READ).await?;
    if output.ok() { Ok(name) } else { Err(git::detail(&output, "git branch rename failed")) }
}

pub async fn delete_branch(cwd: &Path, branch: &str) {
    let _ = git::run(cwd, &["branch", "-D", "--", branch], git::READ).await;
}

/// Checks the thread's branch out again when its worktree was removed. A folder that is there is
/// left alone.
pub async fn restore(state: &crate::State, projection: &Value) {
    let thread = &projection["thread"];
    let (Some(path), Some(branch)) = (thread["worktreePath"].as_str().map(Path::new), thread["branch"].as_str()) else { return };
    if let Ok(Some(folder)) = crate::task_folders::find(state, path) {
        return crate::task_folders::restore(&folder, branch).await;
    }
    if path.exists() {
        return;
    }
    let Ok(root) = crate::agent::project_root(state, projection) else { return };
    check_out(Path::new(&root), path, branch).await;
}

/// A worktree of `root` at `path` for a branch that exists.
pub async fn check_out(root: &Path, path: &Path, branch: &str) {
    let text = path.to_string_lossy();
    let _ = git::run(root, &["worktree", "prune"], git::READ).await;
    let output = git::run(root, &["worktree", "add", "--", &text, branch], None).await;
    if let Some(error) = output.map_or_else(Some, |output| (!output.ok()).then(|| git::detail(&output, "git worktree add failed"))) {
        eprintln!("[worktrees] {text}: {error}");
    }
}

/// Removes a worktree and its registration, also one git was stopped in the middle of making.
pub async fn discard(cwd: &Path, path: &Path) -> Result<(), String> {
    let text = path.to_string_lossy();
    // Twice forced: a worktree being made is locked.
    let output = git::run(cwd, &["worktree", "remove", "--force", "--force", "--", &text], None).await?;
    if !output.ok() && path.exists() {
        let folder = path.to_owned();
        let removed = tokio::task::spawn_blocking(move || std::fs::remove_dir_all(folder)).await;
        removed.map_err(|error| error.to_string())?.map_err(|error| format!("Could not remove {text}: {error}"))?;
    }
    if !output.ok() {
        let _ = git::run(cwd, &["worktree", "prune"], git::READ).await;
    }
    Ok(())
}

/// Runs git and hands `line` each line and each redraw of its progress. The error is the end of
/// what it printed.
async fn watched(cwd: &Path, args: &[&str], stdin: Option<&str>, line: &(dyn Fn(&str) -> bool + Send + Sync)) -> Result<(), String> {
    let mut command = tokio::process::Command::new("git");
    command
        .args(args)
        .current_dir(cwd)
        .env("GIT_PROGRESS_DELAY", "0")
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("LANGUAGE", "C")
        .stdin(if stdin.is_some() { Stdio::piped() } else { Stdio::null() })
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    if let Some(path) = crate::agent::login_path().await {
        command.env("PATH", path);
    }
    let mut child = command.spawn().map_err(|error| format!("Could not run git: {error}"))?;
    if let (Some(mut input), Some(text)) = (child.stdin.take(), stdin) {
        let _ = input.write_all(text.as_bytes()).await;
    }
    let mut stderr = child.stderr.take().expect("stderr is piped");
    let (mut buffer, mut pending, mut said) = ([0u8; 4096], Vec::new(), Vec::new());
    loop {
        let count = stderr.read(&mut buffer).await.unwrap_or(0);
        for byte in buffer[..count].iter().copied().chain((count == 0).then_some(b'\n')) {
            if byte != b'\r' && byte != b'\n' {
                pending.push(byte);
                continue;
            }
            let text = String::from_utf8_lossy(&pending).trim().to_owned();
            pending.clear();
            if !text.is_empty() && !line(&text) {
                said.push(text);
                if said.len() > SAID_LINES {
                    said.remove(0);
                }
            }
        }
        if count == 0 {
            break;
        }
    }
    let status = child.wait().await.map_err(|error| format!("Could not run git: {error}"))?;
    if status.success() {
        return Ok(());
    }
    said.retain(|line| !line.starts_with("Preparing worktree"));
    Err(if said.is_empty() { format!("git {} failed", args.iter().find(|arg| !arg.starts_with('-') && !arg.contains('=')).unwrap_or(&"")) } else { said.join("\n") })
}

/// The percentage of a line such as `Updating files:  45% (45/100)`.
fn checkout_percent(line: &str) -> Option<u8> {
    let rest = ["Updating files:", "Checking out files:", "Filtering content:"].iter().find_map(|prefix| line.strip_prefix(prefix))?;
    rest.trim_start().split_once('%')?.0.parse::<u8>().ok().map(|percent| percent.min(100))
}

/// The branch name to remember as the base of a new branch.
async fn base_name(cwd: &Path, base: &str) -> Option<String> {
    let full = git::read(cwd, &["rev-parse", "--symbolic-full-name", "--verify", "--quiet", "--end-of-options", spelled(base)]).await?;
    let full = full.trim();
    match full.strip_prefix("refs/remotes/") {
        Some(short) => split_remote(short, &Remotes::read(cwd).await).map(|(_, branch)| branch.to_owned()),
        None => full.strip_prefix("refs/heads/").map(str::to_owned),
    }
}

/// The sparse-checkout patterns the project's file names, both read from `start` itself.
async fn sparse_patterns(cwd: &Path, start: &str) -> Result<Option<String>, Value> {
    let Some(path) = ProjectFile::at(cwd, spelled(start)).await.and_then(|file| file.text("worktreeSparsePatternsPath")) else { return Ok(None) };
    let clean = path.trim_start_matches("./");
    let patterns = if clean.split('/').any(|part| part == "..") { None } else { git::read(cwd, &["cat-file", "blob", &format!("{}:{clean}", spelled(start))]).await };
    match patterns {
        Some(patterns) => Ok(Some(patterns)),
        None => Err(refuse(cwd, format!("zerux.json names the sparse-checkout pattern file \"{path}\", which is not a file in {start}."))),
    }
}

async fn fill_submodules(worktree: &Path, asked: Option<&str>, report: Report<'_>) {
    // HEAD is asked, as sparse patterns can leave the file out.
    let declared = git::read(worktree, &["ls-tree", "-z", "HEAD", "--", ":/.gitmodules"]).await.is_some_and(|entry| !entry.is_empty());
    if !declared {
        return;
    }
    let own = match asked {
        Some(_) => None,
        None => ProjectFile::at(worktree, "HEAD").await.and_then(|file| file.text("worktreeSubmodules")),
    };
    let mode = asked.or(own.as_deref()).unwrap_or("recursive");
    if mode == "none" {
        return report(Step::SubmodulesOff);
    }
    report(Step::SubmodulesStarted);
    let mut args = vec!["submodule", "update", "--init", "--progress"];
    if mode != "top-level" {
        args.push("--recursive");
    }
    let line = |line: &str| {
        let moves = ["Cloning into", "Submodule ", "remote: ", "Receiving objects", "Resolving deltas", "Updating files"].iter().any(|prefix| line.starts_with(prefix));
        if moves {
            report(Step::Submodule(line));
        }
        moves
    };
    let result = watched(worktree, &args, None, &line).await;
    report(Step::SubmodulesDone(result.as_ref().err().map(String::as_str)));
}

/// Makes the worktree and returns its folder. The error is a `GitCommandError`; what this call
/// made is gone again then, but a caller that drops it halfway cleans up itself.
pub async fn create(request: &Request<'_>, worktrees_dir: &Path, report: Report<'_>) -> Result<PathBuf, Value> {
    let cwd = request.cwd;
    let target = request.branch.unwrap_or(request.start);
    if [Some(request.start), request.branch, request.base].into_iter().flatten().any(super::refs::option_like) {
        return Err(refuse(cwd, "Ref names cannot start with '-'."));
    }
    if !worktrees_dir.is_absolute() || worktrees_dir.parent().is_none() {
        let detail = format!("The worktree location {} must be an absolute folder on this machine, not a drive root. Change it in Settings → Worktrees.", worktrees_dir.display());
        return Err(refuse(cwd, detail));
    }
    let Some(common_dir) = git::read(cwd, &["rev-parse", "--path-format=absolute", "--git-common-dir"]).await else {
        return Err(refuse(cwd, "This folder is not in a Git repository."));
    };
    let prefix = git::read(cwd, &["rev-parse", "--show-prefix"]).await.unwrap_or_default();
    if !prefix.trim().is_empty() && git::read(cwd, &["rev-parse", "--verify", "--quiet", "HEAD:./"]).await.is_none() {
        let root = git::read(cwd, &["rev-parse", "--show-toplevel"]).await.unwrap_or_default();
        return Err(refuse(cwd, format!(
            "Cannot create a worktree from \"{}\" because it is not tracked by the Git repository at \"{}\" that contains it. Add the repository root as a project to create a worktree of that repository, or run git init in the project folder to give it its own repository.",
            cwd.display(),
            root.trim(),
        )));
    }
    let sparse = sparse_patterns(cwd, request.start).await?;
    let folder = match request.path {
        Some(path) => cwd.join(path),
        None => super::refs::worktree_folder(worktrees_dir, &std::fs::canonicalize(cwd).unwrap_or_else(|_| cwd.to_owned()), common_dir.trim(), target),
    };
    if let Some(parent) = folder.parent() {
        std::fs::create_dir_all(parent).map_err(|error| refuse(cwd, format!("Could not create {}: {error}", parent.display())))?;
    }
    let cwd_text = cwd.to_string_lossy().into_owned();
    if let Some(branch) = request.branch {
        let base = match request.base {
            Some(base) => base_name(cwd, base).await,
            None => None,
        };
        let made = git::run(cwd, &["branch", "--no-track", "--", branch, spelled(request.start)], None).await;
        if !made.as_ref().is_ok_and(git::Output::ok) {
            return Err(git::failure(OPERATION, "git branch", &cwd_text, &made, "git branch failed"));
        }
        report(Step::BranchMade);
        if let Some(base) = base {
            let _ = git::run(cwd, &["config", &base_key(branch), &base], git::READ).await;
        }
    }
    report(Step::Claimed(&folder));
    let folder_text = folder.to_string_lossy().into_owned();
    let checkout = |line: &str| checkout_percent(line).map(|percent| report(Step::Checkout(percent))).is_some();
    let mut args = vec!["worktree", "add"];
    if sparse.is_some() {
        args.push("--no-checkout");
    }
    args.extend(["--", &folder_text, target]);
    let mut made = watched(cwd, &args, None, &checkout).await;
    if let (Ok(()), Some(patterns)) = (&made, &sparse) {
        let set = git::run_with(&folder, &["sparse-checkout", "set", "--no-cone", "--stdin"], git::READ, Extra { stdin: Some(patterns), ..Extra::default() }).await;
        made = match set {
            Ok(output) if output.ok() => watched(&folder, &["checkout"], None, &checkout).await,
            Ok(output) => Err(git::detail(&output, "git sparse-checkout failed")),
            Err(error) => Err(error),
        };
    }
    if let Err(detail) = made {
        let _ = discard(cwd, &folder).await;
        if let Some(branch) = request.branch {
            delete_branch(cwd, branch).await;
        }
        return Err(refuse(cwd, detail));
    }
    fill_submodules(&folder, request.submodules, report).await;
    Ok(folder)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn branch_names_are_free_and_do_not_nest() {
        let taken = ["feat/a".to_owned(), "Fix".into(), "fix-2".into()];
        assert_eq!(free_name("docs", &taken), "docs");
        assert_eq!(free_name("fix", &taken), "fix-3");
        assert_eq!(free_name("feat", &taken), "feat-2");
        assert_eq!(free_name("fix/b", &taken), "fix-b");
    }

    #[test]
    fn reads_checkout_progress() {
        assert_eq!(checkout_percent("Updating files:  45% (45/100)"), Some(45));
        assert_eq!(checkout_percent("HEAD is now at 45% done"), None);
        assert!(is_branch_name("feat/x") && !is_branch_name("HEAD~1") && !is_branch_name("@{-1}") && !is_branch_name(":/fix"));
    }
}
