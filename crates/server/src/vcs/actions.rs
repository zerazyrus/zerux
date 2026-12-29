//! `git.runStackedAction`: commit, push and open a pull request, in the steps and words the UI shows. The
//! action runs on its own task: a UI that goes away never leaves a commit half-made.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use serde_json::{Value, json};
use tokio::sync::mpsc::{self, UnboundedSender};
use zerux_protocol::Exit;

use super::checkpoints::{self, TempIndex};
use super::git::{self, Extra, Line};
use super::host::Host;
use super::status::{self, Remotes, default_branch};
use super::writer::Writer;
use crate::State;
use crate::rpc::Reply;

const MAX_PROGRESS_CHARS: usize = 500;
const TOAST_DESCRIPTION_CHARS: usize = 72;
const MAX_PATCH_BYTES: usize = 200_000;

pub fn manager_error(operation: &str, cwd: &Path, detail: impl Into<String>) -> Value {
    json!({ "_tag": "GitManagerError", "operation": operation, "cwd": cwd.to_string_lossy(), "detail": detail.into() })
}

struct Suggestion {
    subject: String,
    body: String,
    branch: Option<String>,
}

/// Where a branch is pushed to.
#[derive(Debug, PartialEq)]
pub struct Destination {
    pub remote: String,
    pub branch: String,
    /// The push makes this the branch's upstream.
    sets_upstream: bool,
    /// The upstream until now is another branch: the one this branch was cut from.
    base: Option<String>,
}

impl Destination {
    fn tracking_ref(&self) -> String {
        format!("refs/remotes/{}/{}", self.remote, self.branch)
    }
}

async fn config(cwd: &Path, key: &str) -> Option<String> {
    git::read(cwd, &["config", "--get", key]).await.map(|v| v.trim_end_matches('\n').to_owned()).filter(|v| !v.is_empty())
}

/// A branch goes to its upstream when that is its own branch on the remote. An upstream of
/// another name (`feature` cut from `origin/main`) is its base, so it is published under its
/// own name instead.
pub async fn destination(cwd: &Path, branch: &str) -> Option<Destination> {
    let remote = config(cwd, &format!("branch.{branch}.remote")).await;
    let merge = config(cwd, &format!("branch.{branch}.merge")).await.and_then(|m| m.strip_prefix("refs/heads/").map(str::to_owned));
    let push_remote = match config(cwd, &format!("branch.{branch}.pushRemote")).await {
        Some(name) => Some(name),
        None => config(cwd, "remote.pushDefault").await,
    };
    let remote = remote.filter(|r| r != ".");
    if let (Some(remote), Some(merge)) = (&remote, &merge)
        && (merge == branch || branch.strip_prefix(&format!("{remote}/")) == Some(merge))
    {
        let to = push_remote.unwrap_or_else(|| remote.clone());
        return Some(Destination { sets_upstream: to == *remote, remote: to, branch: merge.clone(), base: None });
    }
    let to = match push_remote.or(remote) {
        Some(name) => name,
        None => Remotes::read(cwd).await.primary()?.0.clone(),
    };
    let name = branch.strip_prefix(&format!("{to}/")).unwrap_or(branch).to_owned();
    Some(Destination { remote: to, branch: name, sets_upstream: true, base: merge })
}

pub fn base_key(branch: &str) -> String {
    format!("branch.{branch}.zerux-merge-base")
}

async fn exists(cwd: &Path, reference: &str) -> bool {
    git::read(cwd, &["rev-parse", "--verify", "--quiet", "--end-of-options", reference]).await.is_some()
}

/// The branch a pull request of `branch` goes into, and what to compare it with here.
async fn pull_base(cwd: &Path, branch: &str, to: &Destination) -> (String, String) {
    let recorded = match &to.base {
        Some(base) => Some(base.clone()),
        None => config(cwd, &base_key(branch)).await,
    };
    let local = |name: &str| format!("refs/remotes/{}/{name}", to.remote);
    let mut base = None;
    if let Some(recorded) = recorded
        && exists(cwd, &local(&recorded)).await
    {
        base = Some(recorded);
    }
    let base = match base {
        Some(base) => base,
        None => default_branch(cwd, &Remotes::read(cwd).await).await.unwrap_or_else(|| "main".to_owned()),
    };
    let compared = if exists(cwd, &local(&base)).await { local(&base) } else { base.clone() };
    (base, compared)
}

/// A typed message: its first line, and the rest with the first line's indentation kept.
fn typed_message(text: &str) -> Option<Suggestion> {
    let text = text.replace("\r\n", "\n");
    let (subject, rest) = text.trim().split_once('\n').unwrap_or((text.trim(), ""));
    let mut body = rest;
    while let Some((_, after)) = body.split_once('\n').filter(|(line, _)| line.trim().is_empty()) {
        body = after;
    }
    (!subject.trim().is_empty()).then(|| Suggestion { subject: subject.trim().to_owned(), body: body.trim_end().to_owned(), branch: None })
}

/// A written subject: one line, no full stop, at most 72 characters.
fn clean_subject(text: &str) -> String {
    let line = text.trim().lines().next().unwrap_or_default().trim().trim_end_matches('.').trim_end();
    let short: String = line.chars().take(72).collect();
    if short.trim().is_empty() { "Update project files".to_owned() } else { short.trim_end().to_owned() }
}

/// Vietnamese and other accented Latin letters without their marks.
fn unaccented(c: char) -> char {
    const GROUPS: [(char, &str); 9] = [
        ('a', "àáảãạăằắẳẵặâầấẩẫậäå"),
        ('c', "ç"),
        ('d', "đ"),
        ('e', "èéẻẽẹêềếểễệë"),
        ('i', "ìíỉĩịîï"),
        ('n', "ñ"),
        ('o', "òóỏõọôồốổỗộơờớởỡợö"),
        ('u', "ùúủũụưừứửữựûü"),
        ('y', "ỳýỷỹỵÿ"),
    ];
    if c.is_ascii() { c } else { GROUPS.iter().find(|(_, group)| group.contains(c)).map_or(c, |(plain, _)| *plain) }
}

/// A branch name from a phrase, under `feature/` unless it names a folder of its own.
/// A lowercase ASCII branch name for a phrase, or `update` when nothing is left of it.
pub fn branch_fragment(text: &str) -> String {
    let mut name = String::new();
    for c in text.to_lowercase().chars().filter(|c| !"'\"`".contains(*c)).map(unaccented) {
        let c = if c.is_ascii_alphanumeric() || c == '/' || c == '_' { c } else { '-' };
        if !((c == '-' || c == '/') && name.ends_with(c)) {
            name.push(c);
        }
    }
    let edge = ['.', '/', '_', '-'];
    let name: String = name.trim_matches(edge).chars().take(64).collect();
    let name = name.trim_end_matches(edge);
    if name.is_empty() { "update".to_owned() } else { name.to_owned() }
}

fn feature_branch(text: &str) -> String {
    let name = branch_fragment(text);
    if name.contains('/') { name } else { format!("feature/{name}") }
}

/// `wanted`, numbered when a branch of that name (or one git would store in the same place) is there.
fn free_branch(existing: &str, wanted: &str) -> String {
    let taken: Vec<String> = existing.lines().map(str::to_lowercase).collect();
    let clashes = |name: &str| taken.iter().any(|t| t == name || t.starts_with(&format!("{name}/")) || name.starts_with(&format!("{t}/")));
    // A branch called `feature` leaves no room for `feature/...`.
    let wanted = match wanted.split_once('/') {
        Some((folder, _)) if taken.iter().any(|t| t == folder) => wanted.replace('/', "-"),
        _ => wanted.to_owned(),
    };
    (1..).map(|n| if n == 1 { wanted.clone() } else { format!("{wanted}-{n}") }).find(|name| !clashes(name)).unwrap_or(wanted)
}

fn shorten(text: &str, max: usize) -> String {
    if text.chars().count() <= max { text.to_owned() } else { format!("{}...", text.chars().take(max - 3).collect::<String>().trim_end()) }
}

/// Text a terminal would show: without colour codes and control characters.
fn printable(text: &str) -> String {
    let mut out = String::new();
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\u{1b}' {
            if chars.next_if_eq(&'[').is_some() {
                while chars.next().is_some_and(|c| !('@'..='~').contains(&c)) {}
            }
        } else if !c.is_control() {
            out.push(c);
        }
    }
    shorten(out.trim(), MAX_PROGRESS_CHARS)
}

/// The toast of a finished action, without its button.
fn summary(label: &str, commit: &Value, push: &Value, pr: &Value) -> Value {
    let describe = |text: &Value| text.as_str().map(|t| shorten(t, TOAST_DESCRIPTION_CHARS));
    let sha = commit["commitSha"].as_str().map(|sha| format!(" {}", &sha[..sha.len().min(7)])).unwrap_or_default();
    let (title, description) = if pr["status"] == "created" || pr["status"] == "opened_existing" {
        let verb = if pr["status"] == "created" { "Created" } else { "Opened" };
        (format!("{verb} {label}{}", pr["number"].as_u64().map(|n| format!(" #{n}")).unwrap_or_default()), describe(&pr["title"]))
    } else if push["status"] == "pushed" {
        let branch = push["upstreamBranch"].as_str().or(push["branch"].as_str()).map(|b| format!(" to {b}")).unwrap_or_default();
        (format!("Pushed{sha}{branch}"), describe(&commit["subject"]))
    } else if commit["status"] == "created" {
        (format!("Committed{sha}"), describe(&commit["subject"]))
    } else {
        ("Done".to_owned(), None)
    };
    let mut toast = json!({ "title": title });
    if let Some(description) = description {
        toast["description"] = json!(description);
    }
    toast
}

struct Action {
    state: Arc<State>,
    /// The checkout's root: git names changed files from there.
    root: PathBuf,
    input: Value,
    events: UnboundedSender<Value>,
    phase: Option<&'static str>,
    created_branch: Option<String>,
}

/// `git.runStackedAction`.
pub async fn run(state: &Arc<State>, payload: Value, reply: &Reply) -> Exit {
    let Some(cwd) = payload["cwd"].as_str().map(str::to_owned) else { return Exit::die("git.runStackedAction needs cwd") };
    let (events, mut progress) = mpsc::unbounded_channel();
    let state = Arc::clone(state);
    let task = tokio::spawn(async move {
        let root = git::read(Path::new(&cwd), &["rev-parse", "--show-toplevel"]).await;
        let Some(root) = root.map(|r| PathBuf::from(r.trim_end_matches('\n'))) else {
            return Err(manager_error("runStackedAction", Path::new(&cwd), "This folder is not in a Git repository."));
        };
        let mut action = Action { state, root, input: payload, events, phase: None, created_branch: None };
        let result = action.perform().await;
        action.state.vcs.pull_changed(&cwd).await;
        match result {
            Ok(result) => {
                action.emit(json!({ "kind": "action_finished", "result": result }));
                Ok(())
            }
            Err(error) => {
                let mut event = json!({ "kind": "action_failed", "phase": action.phase, "message": error["detail"] });
                if let Some(branch) = &action.created_branch {
                    event["createdBranch"] = json!(branch);
                }
                action.emit(event);
                Err(error)
            }
        }
    });
    while let Some(event) = progress.recv().await {
        reply.chunk(vec![event]).await;
    }
    match task.await {
        Ok(Ok(())) => Exit::Success { value: Value::Null },
        Ok(Err(error)) => Exit::fail(error),
        Err(error) => Exit::die(format!("git.runStackedAction stopped: {error}")),
    }
}

impl Action {
    fn emit(&self, mut event: Value) {
        for key in ["actionId", "cwd", "action"] {
            event[key] = self.input[key].clone();
        }
        let _ = self.events.send(event);
    }

    fn start_phase(&mut self, phase: &'static str, label: &str) {
        self.phase = Some(phase);
        self.emit(json!({ "kind": "phase_started", "phase": phase, "label": label }));
    }

    fn error(&self, detail: impl Into<String>) -> Value {
        manager_error("runStackedAction", &self.root, detail)
    }

    fn cwd_text(&self) -> &str {
        self.input["cwd"].as_str().unwrap_or_default()
    }

    async fn branch(&self) -> Option<String> {
        git::read(&self.root, &["symbolic-ref", "--quiet", "--short", "HEAD"]).await.map(|b| b.trim().to_owned())
    }

    /// Runs a commit or push, showing what it and its hooks print as it comes.
    async fn live(&self, args: &[&str], stdin: Option<&str>) -> Result<git::Output, String> {
        let (lines, mut printed) = mpsc::unbounded_channel::<Line>();
        let run = async {
            let result = git::run_live(&self.root, args, stdin, &lines).await;
            drop(lines);
            result
        };
        let show = async {
            while let Some((stream, text)) = printed.recv().await {
                let text = printable(&text);
                if !text.is_empty() {
                    self.emit(json!({ "kind": "hook_output", "hookName": null, "stream": stream, "text": text }));
                }
            }
        };
        tokio::join!(run, show).0
    }

    async fn perform(&mut self) -> Result<Value, Value> {
        let action = self.input["action"].as_str().unwrap_or_default().to_owned();
        let wants_commit = action.starts_with("commit");
        let wants_pr = action.ends_with("pr");
        let feature = self.input["featureBranch"] == true;
        let expected = self.input["expectedBranch"].as_str().map(str::to_owned);
        let mut branch = self.branch().await;
        let mut wants_push = action.contains("push");
        if action == "create_pr"
            && let Some(branch) = &branch
        {
            wants_push = !self.is_pushed(branch).await;
        }
        if feature && !wants_commit {
            return Err(self.error("Feature-branch checkout is only supported for commit actions."));
        }
        let phases: Vec<&str> = [(feature, "branch"), (wants_commit, "commit"), (wants_push, "push"), (wants_pr, "pr")].iter().filter(|(on, _)| *on).map(|(_, p)| *p).collect();
        self.emit(json!({ "kind": "action_started", "phases": phases }));
        if !feature && branch.is_none() {
            if wants_push {
                return Err(self.error("Cannot push from detached HEAD."));
            }
            if wants_pr {
                return Err(self.error("Cannot create a pull request from detached HEAD."));
            }
        }
        if let Some(expected) = &expected
            && branch.as_ref() != Some(expected)
        {
            return Err(self.error(format!("{expected} is no longer checked out at {}. Nothing was changed.", self.cwd_text())));
        }
        // Whatever would stop the pull request is said before anything is committed or pushed.
        if wants_pr {
            let to = match &branch {
                Some(branch) => destination(&self.root, branch).await,
                None => None,
            };
            let host = Host::of(&self.state, &self.root, to.as_ref().map(|to| to.remote.as_str())).await.map_err(|e| self.error(e))?;
            if let (false, Some(branch), Some(to)) = (feature, &branch, &to) {
                let (base, _) = pull_base(&self.root, branch, to).await;
                if base == to.branch && host.open_pull(&to.branch).await.map_err(|e| self.error(e))?.is_none() {
                    let mut error = self.error(format!("{base} is the base branch. Check out a feature branch to create {}.", host.kind.label_with_article()));
                    error["reason"] = json!("head-is-base");
                    return Err(error);
                }
            }
        }

        let mut suggestion = None;
        let mut branch_step = json!({ "status": "skipped_not_requested" });
        if feature {
            self.start_phase("branch", "Preparing feature branch...");
            let written = self.suggest(branch.as_deref(), true).await?.ok_or_else(|| self.error("Cannot create a feature branch because there are no changes to commit."))?;
            let name = self.create_branch(branch.as_deref(), &written).await?;
            branch_step = json!({ "status": "created", "name": name });
            branch = Some(name);
            suggestion = Some(written);
        }
        let mut commit = json!({ "status": "skipped_not_requested" });
        if wants_commit {
            self.phase = Some("commit");
            commit = self.commit(branch.as_deref(), suggestion).await?;
        }
        let mut push = json!({ "status": "skipped_not_requested" });
        if let (true, Some(branch)) = (wants_push, &branch) {
            self.start_phase("push", "Pushing...");
            push = self.push(branch).await?;
        }
        let mut pr = json!({ "status": "skipped_not_requested" });
        if let (true, Some(branch)) = (wants_pr, &branch) {
            pr = self.open_pull(branch).await?;
        }
        let toast = self.toast(&action, branch.as_deref(), &branch_step, &commit, &push, &pr).await;
        Ok(json!({ "action": action, "branch": branch_step, "commit": commit, "push": push, "pr": pr, "toast": toast }))
    }

    fn selected(&self) -> Option<Vec<&str>> {
        self.input["filePaths"].as_array().map(|paths| paths.iter().filter_map(Value::as_str).collect())
    }

    /// The message of the commit to make; None when there is nothing to commit.
    async fn suggest(&self, branch: Option<&str>, with_branch: bool) -> Result<Option<Suggestion>, Value> {
        let index = self.preview_index().await.map_err(|e| self.error(e))?;
        let env = [("GIT_INDEX_FILE", index.path())];
        let extra = |max_stdout| Extra { env: &env, max_stdout, ..Extra::default() };
        let read = async |args: &[&str], max| git::run_with(&self.root, args, git::READ, extra(max)).await.map(|o| o.stdout).map_err(|e| self.error(e));
        let merging = git::read(&self.root, &["rev-parse", "--verify", "--quiet", "MERGE_HEAD"]).await.is_some();
        let files = read(&["diff", "--cached", "--name-status", "-M"], None).await?;
        if files.trim().is_empty() && !merging {
            return Ok(None);
        }
        if let Some(typed) = typed_message(self.input["commitMessage"].as_str().unwrap_or_default()) {
            return Ok(Some(typed));
        }
        let patch = read(&["diff", "--cached", "--no-color", "--no-ext-diff", "-M"], Some(MAX_PATCH_BYTES)).await?;
        let writer = Writer::new(&self.state, &self.root, self.input["projectId"].as_str())
            .ok_or_else(|| self.error("No signed-in agent can write the commit message. Type one, or sign in to Codex, Claude or OMP in Settings → Providers."))?;
        let written = writer.commit_message(branch, &files, &patch, with_branch).await.map_err(|detail| json!({ "_tag": "TextGenerationError", "operation": "generateCommitMessage", "detail": detail }))?;
        Ok(Some(Suggestion {
            subject: clean_subject(written["subject"].as_str().unwrap_or_default()),
            body: written["body"].as_str().unwrap_or_default().trim().to_owned(),
            branch: written["branch"].as_str().map(str::to_owned),
        }))
    }

    /// A copy of the index holding exactly what the commit will.
    async fn preview_index(&self) -> Result<TempIndex, String> {
        let index = TempIndex::copy(&self.root).await?;
        let env = [("GIT_INDEX_FILE", index.path())];
        let Some(selected) = self.selected() else {
            checkpoints::stage(&self.root, "-A", &env).await?;
            return Ok(index);
        };
        let tree = if exists(&self.root, "HEAD^{commit}").await { &["read-tree", "HEAD"][..] } else { &["read-tree", "--empty"][..] };
        let (present, gone) = self.split_selection(&self.with_rename_sources(selected).await);
        for (args, paths) in [(tree, None), (&ADD[..], Some(literal(&present))), (&["update-index", "--force-remove", "-z", "--stdin"][..], Some(gone.join("\0")))] {
            if paths.as_ref().is_some_and(String::is_empty) {
                continue;
            }
            let output = git::run_with(&self.root, args, None, Extra { env: &env, stdin: paths.as_deref(), ..Extra::default() }).await?;
            if !output.ok() {
                return Err(git::detail(&output, "Could not read the selected files."));
            }
        }
        Ok(index)
    }

    /// Committing a staged rename takes the old name along with the new one.
    async fn with_rename_sources(&self, selected: Vec<&str>) -> Vec<String> {
        let staged = git::read(&self.root, &["diff", "--cached", "--name-status", "-M", "-z", "--diff-filter=R"]).await.unwrap_or_default();
        let fields: Vec<&str> = staged.split('\0').collect();
        let sources = fields.chunks_exact(3).filter(|f| selected.contains(&f[2])).map(|f| f[1].to_owned());
        selected.iter().map(|p| (*p).to_owned()).chain(sources).collect()
    }

    /// The paths that are on disk, and those that were deleted.
    fn split_selection(&self, paths: &[String]) -> (Vec<String>, Vec<String>) {
        paths.iter().cloned().partition(|path| self.root.join(path).symlink_metadata().is_ok())
    }

    async fn create_branch(&mut self, from: Option<&str>, suggestion: &Suggestion) -> Result<String, Value> {
        let existing = git::read(&self.root, &["for-each-ref", "--format=%(refname:lstrip=2)", "refs/heads"]).await.unwrap_or_default();
        let name = free_branch(&existing, &feature_branch(suggestion.branch.as_deref().filter(|b| !b.trim().is_empty()).unwrap_or(&suggestion.subject)));
        // Another checkout can switch HEAD while the name is written.
        if self.branch().await.as_deref() != from {
            return Err(self.error(format!("{} is no longer checked out at {}. Nothing was changed.", from.unwrap_or("The starting commit"), self.cwd_text())));
        }
        let result = git::run(&self.root, &["switch", "--no-track", "-c", &name], None).await;
        if self.branch().await.as_ref() == Some(&name) {
            self.created_branch = Some(name.clone());
        }
        if !result.as_ref().is_ok_and(git::Output::ok) {
            return Err(git::failure("GitVcsDriver.switchRef", "git switch", self.cwd_text(), &result, "git switch failed"));
        }
        Ok(name)
    }

    async fn commit(&mut self, branch: Option<&str>, suggestion: Option<Suggestion>) -> Result<Value, Value> {
        let on_new_branch = suggestion.is_some();
        let suggestion = match suggestion {
            Some(suggestion) => Some(suggestion),
            None => {
                if self.input["commitMessage"].as_str().is_none_or(|m| m.trim().is_empty()) {
                    self.start_phase("commit", "Generating commit message...");
                }
                self.suggest(branch, false).await?
            }
        };
        let Some(suggestion) = suggestion else { return Ok(json!({ "status": "skipped_no_changes" })) };
        let mut event = json!({ "kind": "phase_started", "phase": "commit", "label": "Committing..." });
        if let (true, Some(branch)) = (on_new_branch, branch) {
            event["createdBranch"] = json!(branch);
        }
        self.emit(event);
        if self.branch().await.as_deref() != branch {
            return Err(self.error(format!("{} is no longer checked out at {}. Nothing was committed.", branch.unwrap_or("The starting commit"), self.cwd_text())));
        }
        let head = git::read(&self.root, &["rev-parse", "--verify", "--quiet", "HEAD"]).await;
        let backup = TempIndex::copy(&self.root).await.map_err(|e| self.error(e))?;
        let result = self.stage_and_commit(&suggestion).await;
        let now = git::read(&self.root, &["rev-parse", "--verify", "--quiet", "HEAD"]).await;
        if let Err(error) = result {
            // A refused commit leaves the staging as the user had it.
            if now == head {
                let _ = backup.restore(&self.root).await;
            }
            return Err(error);
        }
        Ok(json!({ "status": "created", "commitSha": now.unwrap_or_default().trim(), "subject": suggestion.subject }))
    }

    async fn stage_and_commit(&self, suggestion: &Suggestion) -> Result<(), Value> {
        const OPERATION: &str = "GitVcsDriver.commit";
        const COMMAND: &str = "git commit";
        let refuse = |detail: String| git::error(OPERATION, COMMAND, self.cwd_text(), detail);
        let mut args = vec!["commit", "--quiet", "-m", &suggestion.subject];
        if !suggestion.body.is_empty() {
            args.extend(["-m", &suggestion.body]);
        }
        let mut paths = None;
        if let Some(selected) = self.selected() {
            for (reference, name) in [("MERGE_HEAD", "merge"), ("CHERRY_PICK_HEAD", "cherry-pick"), ("REVERT_HEAD", "revert")] {
                if exists(&self.root, reference).await {
                    return Err(refuse(format!("Cannot commit selected files during a {name}. Commit all files to finish the {name}.")));
                }
            }
            let all = self.with_rename_sources(selected).await;
            let (present, _) = self.split_selection(&all);
            if !present.is_empty() {
                // `--only` commits files git knows, so new ones are added first.
                let result = git::run_with(&self.root, &ADD, None, Extra { stdin: Some(&literal(&present)), ..Extra::default() }).await;
                if !result.as_ref().is_ok_and(git::Output::ok) {
                    return Err(git::failure(OPERATION, "git add", self.cwd_text(), &result, "git add failed"));
                }
            }
            args.extend(["--only", "--pathspec-from-file=-", "--pathspec-file-nul"]);
            paths = Some(literal(&all));
        } else {
            let unmerged = git::read(&self.root, &["diff", "--name-only", "--diff-filter=U", "-z"]).await.unwrap_or_default();
            let conflicted: Vec<&str> = unmerged.split('\0').filter(|f| !f.is_empty() && has_conflict_markers(&self.root.join(f))).collect();
            if !conflicted.is_empty() {
                return Err(refuse(format!("Cannot commit with unresolved merge conflicts in {}. Resolve them, then commit.", conflicted.join(", "))));
            }
            checkpoints::stage(&self.root, "-A", &[]).await.map_err(refuse)?;
        }
        let result = self.live(&args, paths.as_deref()).await;
        if result.as_ref().is_ok_and(git::Output::ok) { Ok(()) } else { Err(git::live_failure(OPERATION, COMMAND, self.cwd_text(), &result)) }
    }

    /// Whether the branch's own remote branch already has its commits.
    async fn is_pushed(&self, branch: &str) -> bool {
        let Some(to) = destination(&self.root, branch).await.filter(|to| to.base.is_none()) else { return false };
        git::read(&self.root, &["merge-base", "--is-ancestor", &format!("refs/heads/{branch}"), &to.tracking_ref()]).await.is_some()
    }

    async fn push(&self, branch: &str) -> Result<Value, Value> {
        const OPERATION: &str = "GitVcsDriver.pushCurrentBranch";
        const COMMAND: &str = "git push";
        let Some(to) = destination(&self.root, branch).await else {
            return Err(git::error(OPERATION, COMMAND, self.cwd_text(), "Cannot push because no git remote is configured for this repository."));
        };
        let upstream = format!("{}/{}", to.remote, to.branch);
        // Only a remote that just answered can say there is nothing to push.
        let fetched = git::run(&self.root, &["fetch", "--quiet", "--prune", "--", &to.remote], Some(super::FETCH_TIMEOUT)).await.is_ok_and(|o| o.ok());
        if fetched && self.is_pushed(branch).await {
            return Ok(json!({ "status": "skipped_up_to_date", "branch": branch, "upstreamBranch": upstream }));
        }
        // Publishing moves the upstream, so what the branch was cut from is kept first.
        if let Some(base) = &to.base {
            let _ = git::run(&self.root, &["config", &base_key(branch), base], git::READ).await;
        }
        let refspec = format!("refs/heads/{branch}:refs/heads/{}", to.branch);
        let mut args = vec!["push"];
        if to.sets_upstream {
            args.push("--set-upstream");
        }
        args.extend(["--", &to.remote, &refspec]);
        let result = self.live(&args, None).await;
        if !result.as_ref().is_ok_and(git::Output::ok) {
            return Err(git::live_failure(OPERATION, COMMAND, self.cwd_text(), &result));
        }
        Ok(json!({ "status": "pushed", "branch": branch, "upstreamBranch": upstream, "setUpstream": to.sets_upstream }))
    }

    async fn open_pull(&mut self, branch: &str) -> Result<Value, Value> {
        let to = destination(&self.root, branch).await.ok_or_else(|| self.error("Cannot create a pull request without a git remote."))?;
        let host = Host::of(&self.state, &self.root, Some(&to.remote)).await.map_err(|e| self.error(e))?;
        let label = host.kind.short_label();
        self.start_phase("pr", &format!("Preparing {label}..."));
        if let Some(open) = host.open_pull(&to.branch).await.map_err(|e| self.error(e))? {
            return Ok(json!({ "status": "opened_existing", "url": open.url, "number": open.number, "baseBranch": open.base, "headBranch": open.head, "title": open.title }));
        }
        let (base, compared) = pull_base(&self.root, branch, &to).await;
        let head = format!("refs/heads/{branch}");
        let (commit_range, diff_range) = (format!("{compared}..{head}"), format!("{compared}...{head}"));
        let commits = git::read(&self.root, &["log", "--no-merges", "--format=%s%n%w(0,2,2)%b", &commit_range, "--"]).await.unwrap_or_default();
        let subjects = git::read(&self.root, &["log", "--reverse", "--format=%s", &commit_range, "--"]).await.unwrap_or_default();
        if subjects.trim().is_empty() {
            return Err(self.error(format!("{branch} has no commits that are not on {base} yet.")));
        }
        self.start_phase("pr", &format!("Generating {label} content..."));
        let (title, body) = match Writer::new(&self.state, &self.root, self.input["projectId"].as_str()) {
            Some(writer) => {
                let stat = git::read(&self.root, &["diff", "--stat", &diff_range, "--"]).await.unwrap_or_default();
                let patch_args = ["diff", "--no-color", "--no-ext-diff", "-M", &diff_range, "--"];
                let patch = git::run_with(&self.root, &patch_args, git::READ, Extra { max_stdout: Some(MAX_PATCH_BYTES), ..Extra::default() });
                let patch = patch.await.map(|o| o.stdout).unwrap_or_default();
                let written = writer.pull_request(&base, &to.branch, &commits, &stat, &patch, self.template().await.as_deref()).await;
                let written = written.map_err(|detail| json!({ "_tag": "TextGenerationError", "operation": "generatePrContent", "detail": detail }))?;
                let title = written["title"].as_str().unwrap_or_default().trim().lines().next().unwrap_or_default().trim().to_owned();
                (title, written["body"].as_str().unwrap_or_default().trim().to_owned())
            }
            // As `gh pr create --fill`: the first commit names it, the commits describe it.
            None => (subjects.lines().next().unwrap_or_default().to_owned(), subjects.lines().map(|s| format!("- {s}\n")).collect()),
        };
        let title = if title.is_empty() { "Update project changes".to_owned() } else { title };
        self.start_phase("pr", &format!("Creating {label}..."));
        let (number, url) = host.create(&base, &to.branch, &title, &body).await.map_err(|e| self.error(e))?;
        Ok(json!({ "status": "created", "url": url, "number": number, "baseBranch": base, "headBranch": to.branch, "title": title }))
    }

    /// The repository's pull request template.
    async fn template(&self) -> Option<String> {
        const NAMES: [&str; 7] = [
            ".github/pull_request_template.md",
            ".github/PULL_REQUEST_TEMPLATE.md",
            "pull_request_template.md",
            "PULL_REQUEST_TEMPLATE.md",
            "docs/pull_request_template.md",
            ".gitlab/merge_request_templates/Default.md",
            ".gitlab/merge_request_templates/default.md",
        ];
        for name in NAMES {
            if let Ok(text) = tokio::fs::read_to_string(self.root.join(name)).await
                && !text.trim().is_empty()
            {
                return Some(text);
            }
        }
        None
    }

    async fn toast(&self, action: &str, branch: Option<&str>, branch_step: &Value, commit: &Value, push: &Value, pr: &Value) -> Value {
        let site = if action == "commit" { None } else { Host::of(&self.state, &self.root, None).await.ok() };
        let label = site.as_ref().map_or("PR", |host| host.kind.short_label());
        let mut toast = summary(label, commit, push, pr);
        let on_default = match branch {
            Some(branch) => status::is_default(Some(branch), default_branch(&self.root, &Remotes::read(&self.root).await).await.as_deref()),
            None => true,
        };
        let pushed = push["status"] == "pushed";
        let mut link = pr["url"].as_str().map(str::to_owned);
        if let (None, true, false, false, Some(host), Some(name)) = (&link, pushed, on_default, branch_step["status"] == "created", &site, push["upstreamBranch"].as_str()) {
            let name = name.split_once('/').map_or(name, |(_, name)| name);
            link = host.open_pull(name).await.ok().flatten().map(|open| open.url);
        }
        toast["cta"] = if action == "commit" && commit["status"] == "created" {
            json!({ "kind": "run_action", "label": "Push", "action": { "kind": "push" } })
        } else if let Some(url) = link {
            json!({ "kind": "open_pr", "label": format!("View {label}"), "url": url })
        } else if pushed && !on_default && site.is_some() {
            json!({ "kind": "run_action", "label": format!("Create {label}"), "action": { "kind": "create_pr" } })
        } else {
            json!({ "kind": "none" })
        };
        toast
    }
}

const ADD: [&str; 4] = ["add", "-A", "--pathspec-from-file=-", "--pathspec-file-nul"];

/// Paths as pathspecs git takes letter by letter, for `--pathspec-file-nul`.
fn literal(paths: &[String]) -> String {
    paths.iter().map(|path| format!(":(literal){path}")).collect::<Vec<_>>().join("\0")
}

fn has_conflict_markers(file: &Path) -> bool {
    let Ok(bytes) = std::fs::read(file) else { return false };
    let marked = |marker: &[u8]| bytes.split(|b| *b == b'\n').any(|line| line.starts_with(marker));
    marked(b"<<<<<<< ") && marked(b">>>>>>> ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_typed_message_splits_into_subject_and_body() {
        let message = typed_message("  Fix login\r\n\r\n  - keep the indent\n- second\n\n").unwrap();
        assert_eq!((message.subject.as_str(), message.body.as_str()), ("Fix login", "  - keep the indent\n- second"));
        assert!(typed_message(" \n ").is_none());
    }

    #[test]
    fn branch_names_come_from_phrases_and_never_clash() {
        assert_eq!(feature_branch("Sửa lỗi đăng nhập!"), "feature/sua-loi-dang-nhap");
        assert_eq!(feature_branch("fix/Login  form."), "fix/login-form");
        assert_eq!(feature_branch("..."), "feature/update");
        assert_eq!(free_branch("main\nfeature/a\nfeature/a-2/x\n", "feature/a"), "feature/a-3");
        assert_eq!(free_branch("feature\n", "feature/a"), "feature-a");
    }

    #[test]
    fn progress_text_loses_colours_and_the_toast_names_the_last_step() {
        assert_eq!(printable("\u{1b}[31mlint failed\u{1b}[0m\t"), "lint failed");
        let commit = json!({ "status": "created", "commitSha": "0123456789", "subject": "Add x" });
        let push = json!({ "status": "pushed", "branch": "f", "upstreamBranch": "origin/f" });
        let none = json!({ "status": "skipped_not_requested" });
        assert_eq!(summary("PR", &commit, &none, &none), json!({ "title": "Committed 0123456", "description": "Add x" }));
        assert_eq!(summary("PR", &commit, &push, &none)["title"], "Pushed 0123456 to origin/f");
        assert_eq!(summary("MR", &none, &none, &json!({ "status": "created", "number": 4, "title": "T" })), json!({ "title": "Created MR #4", "description": "T" }));
    }
}
