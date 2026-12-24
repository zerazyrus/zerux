//! Worktree threads of a project with several repositories: one folder
//! that holds the project's worktree and one of each chosen repository, at the places they have
//! next to each other and on one branch. A project folder that is no repository is a folder of
//! links to its files there.
//!
//! A project's own `worktreeLayout` command is not run such commands and lists none.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use rusqlite::{OptionalExtension, params};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use zerux_protocol::Exit;

use crate::store::Project;
use crate::text::setting;
use crate::vcs::{self, git, refs, status::Remotes, worktrees};
use crate::workspace_folders::{self, Repository};
use crate::{State, paths};

/// A thread gets every repository unasked only up to this many.
const DEFAULT_MAX: usize = 8;

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Checkout {
    pub repository_path: PathBuf,
    pub worktree_path: PathBuf,
    pub name: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TaskFolder {
    pub root: PathBuf,
    pub project_id: String,
    pub project_root: PathBuf,
    /// The folder `root` stands in for.
    pub anchor: PathBuf,
    /// The thread's worktree path.
    pub project_path: PathBuf,
    pub project_is_worktree: bool,
    pub repositories: Vec<Checkout>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub base_branch: Option<String>,
}

impl TaskFolder {
    /// Every checkout as repository and worktree, those inside others last.
    fn checkouts(&self) -> Vec<(&Path, &Path)> {
        let own = self.project_is_worktree.then_some((self.project_root.as_path(), self.project_path.as_path()));
        let mut all: Vec<_> = own.into_iter().chain(self.repositories.iter().map(|one| (one.repository_path.as_path(), one.worktree_path.as_path()))).collect();
        all.sort_by_key(|(_, path)| path.components().count());
        all
    }

    fn place(&self, source: &Path) -> PathBuf {
        source.strip_prefix(&self.anchor).map_or_else(|_| self.root.clone(), |inside| if inside.as_os_str().is_empty() { self.root.clone() } else { self.root.join(inside) })
    }
}

fn stored(error: rusqlite::Error) -> String {
    format!("Could not read the thread's folder: {error}")
}

fn save(state: &State, folder: &TaskFolder) -> Result<(), String> {
    let text = json!(folder).to_string();
    let write = |conn: &mut rusqlite::Connection| conn.execute("INSERT OR REPLACE INTO task_folders VALUES (?1, ?2)", params![paths::text(&folder.root), text]);
    state.projects.store.with(write).map(drop).map_err(stored)
}

fn forget(state: &State, folder: &TaskFolder) -> Result<(), String> {
    state.projects.store.with(|conn| conn.execute("DELETE FROM task_folders WHERE root = ?1", params![paths::text(&folder.root)])).map(drop).map_err(stored)
}

/// The task folder that is, or contains, `target`.
pub fn find(state: &State, target: &Path) -> Result<Option<TaskFolder>, String> {
    let found = state.projects.store.with(|conn| {
        let mut query = conn.prepare_cached("SELECT folder_json FROM task_folders WHERE root = ?1")?;
        for path in target.ancestors() {
            if let Some(text) = query.query_row(params![paths::text(path)], |row| row.get::<_, String>(0)).optional()? {
                return Ok(Some(text));
            }
        }
        Ok(None)
    });
    Ok(found.map_err(stored)?.and_then(|text| serde_json::from_str(&text).ok()))
}

/// What a new task folder will hold.
pub struct Plan {
    pub is_repository: bool,
    anchor: PathBuf,
    repositories: Vec<Repository>,
    /// Every repository of the project: none is linked into the folder, a link is the original.
    all: Vec<PathBuf>,
}

/// None for a project without repositories beside its own. `chosen` are those the user picked.
pub async fn plan(state: &State, project: &Project, chosen: &Value) -> Result<Option<Plan>, String> {
    let root = Path::new(&project.workspace_root);
    let mut repositories = workspace_folders::repositories(project).await;
    if repositories.is_empty() || crate::managed_folders::is_scratch(state, &project.project_id) {
        return Ok(None);
    }
    let is_repository = root.join(".git").exists();
    if !is_repository && git::read(root, &["rev-parse", "--verify", "--quiet", "HEAD:./"]).await.is_some() {
        // A folder of a larger repository: its worktree is one of that.
        return Ok(None);
    }
    let all: Vec<PathBuf> = repositories.iter().map(|one| one.path.clone()).collect();
    match chosen.as_array() {
        Some(chosen) => {
            let asked = |path: &Path| chosen.iter().any(|one| one["path"].as_str().is_some_and(|other| Path::new(other) == path));
            if let Some(unknown) = chosen.iter().filter_map(|one| one["path"].as_str()).find(|path| !all.iter().any(|known| known == Path::new(path))) {
                return Err(format!("{unknown} is not a repository of this project with a commit."));
            }
            repositories.retain(|one| asked(&one.path));
            repositories.iter_mut().for_each(|one| one.optional = false);
        }
        None if repositories.len() > DEFAULT_MAX => repositories.clear(),
        None => {}
    }
    if !is_repository && repositories.is_empty() {
        return Err(if chosen.is_array() {
            "The project folder is not a repository. Choose at least one of its repositories for the worktree.".to_owned()
        } else {
            format!("The project has {} repositories, more than the {DEFAULT_MAX} a worktree gets by default. Choose which ones it needs.", all.len())
        });
    }
    let mut anchor = root;
    while !all.iter().all(|path| path.starts_with(anchor)) {
        anchor = anchor.parent().ok_or("The repositories of this project share no folder.")?;
    }
    Ok(Some(Plan { is_repository, anchor: anchor.to_owned(), repositories, all }))
}

/// `name`, or the first like it that no checkout of the folder has as a branch.
pub async fn free_branch(plan: Option<&Plan>, root: &Path, name: &str) -> String {
    let mut taken = worktrees::local_branches(root).await;
    for one in plan.into_iter().flat_map(|plan| &plan.repositories) {
        taken.extend(worktrees::local_branches(&one.path).await);
    }
    worktrees::free_name(name, &taken)
}

/// Records the folder before anything is made, so that whoever gives up knows what to remove.
pub fn claim(state: &State, project: &Project, plan: &Plan, branch: &str, base: Option<&str>) -> Result<TaskFolder, String> {
    let project_root = PathBuf::from(&project.workspace_root);
    let root = refs::worktree_folder(&vcs::worktrees_dir(state), &project_root, &project.workspace_root, branch);
    let base_branch = base.filter(|base| !base.is_empty() && *base != "HEAD").map(str::to_owned);
    let mut folder = TaskFolder { root, project_id: project.project_id.clone(), project_path: PathBuf::new(), project_root, anchor: plan.anchor.clone(), project_is_worktree: plan.is_repository, repositories: Vec::new(), base_branch };
    folder.project_path = folder.place(&folder.project_root);
    folder.repositories = plan.repositories.iter().map(|one| Checkout { worktree_path: folder.place(&one.path), repository_path: one.path.clone(), name: one.name.clone() }).collect();
    save(state, &folder)?;
    Ok(folder)
}

/// Links to what is in `source`, without the repositories of the project. A folder with one of
/// them inside is a folder of links again.
fn link(source: &Path, target: &Path, repositories: &[PathBuf]) -> std::io::Result<()> {
    std::fs::create_dir_all(target)?;
    for entry in std::fs::read_dir(source)?.flatten() {
        let (from, to) = (entry.path(), target.join(entry.file_name()));
        if repositories.contains(&from) || to.symlink_metadata().is_ok_and(|found| !found.is_dir()) {
            continue;
        }
        if repositories.iter().any(|path| path.starts_with(&from)) {
            link(&from, &to, repositories)?;
        } else if to.symlink_metadata().is_err() {
            std::os::unix::fs::symlink(&from, &to)?;
        }
    }
    Ok(())
}

async fn link_files(folder: &TaskFolder, repositories: Vec<PathBuf>) -> Result<(), String> {
    let (source, target) = (folder.project_root.clone(), folder.project_path.clone());
    let linked = tokio::task::spawn_blocking(move || link(&source, &target, &repositories)).await;
    linked.map_err(|error| error.to_string())?.map_err(|error| format!("Could not link the project's files: {error}"))
}

/// Where a repository's branch starts: at the thread's base branch if it has that, else at its
/// own default branch.
async fn start_of(repository: &Path, base: Option<&str>, from_origin: bool) -> Result<(String, String), String> {
    let mut base = base.map(str::to_owned);
    let primary = Remotes::read(repository).await.primary().map(|(name, _)| name.clone());
    let has = |base: String| async move { worktrees::has_commit(repository, &base).await.then_some(base) };
    base = match base {
        Some(base) => has(base).await,
        None => None,
    };
    let (start, compared) = match base {
        Some(base) => (base.clone(), base),
        None => worktrees::fallback_base(repository, primary.as_deref()).await.ok_or_else(|| format!("{} has no commit to start from.", repository.display()))?,
    };
    if from_origin
        && let Some((remote, branch)) = worktrees::base_remote(repository, &compared).await
        && let Some(found) = worktrees::fetch_base(repository, &remote, &branch).await?
    {
        return Ok(found);
    }
    Ok((start, compared))
}

fn said(error: &Value) -> String {
    error["detail"].as_str().or(error["message"].as_str()).unwrap_or("Git could not make the worktree.").to_owned()
}

/// Gives the claimed folder its repositories, once the project's own worktree is there.
/// `on_repository` is told each one's name. Returns why it goes without some of them.
pub async fn fill(state: &State, folder: &mut TaskFolder, plan: Plan, branch: &str, from_origin: bool, on_repository: &(dyn Fn(&str) + Send + Sync)) -> Result<Vec<String>, String> {
    if !folder.project_is_worktree {
        link_files(folder, plan.all).await?;
    }
    let mut left_out = Vec::new();
    let mut repositories = plan.repositories;
    repositories.sort_by_key(|one| one.path.components().count());
    let submodules = setting(&state.settings.full(), Some(&folder.project_id), "worktreeSubmodules");
    for one in repositories {
        on_repository(&one.name);
        let path = folder.place(&one.path);
        let made = async {
            let (start, base) = start_of(&one.path, folder.base_branch.as_deref(), from_origin).await?;
            let request = worktrees::Request { cwd: &one.path, start: &start, branch: Some(branch), base: Some(&base), path: Some(&path), submodules: submodules.as_str() };
            worktrees::create(&request, &vcs::worktrees_dir(state), &|_| {}).await.map_err(|error| said(&error))
        };
        if let Err(error) = made.await {
            if !one.optional {
                return Err(format!("{}: {error}", one.name));
            }
            left_out.push(format!("{}: {}", one.name, error.trim_end_matches('.')));
            folder.repositories.retain(|checkout| checkout.repository_path != one.path);
        }
    }
    save(state, folder)?;
    Ok(left_out)
}

/// Renames the branch in every checkout, to one name free in all of them.
pub async fn rename_branch(folder: &TaskFolder, old: &str, new: &str) -> Result<String, String> {
    let checkouts = folder.checkouts();
    let mut taken = Vec::new();
    for (repository, _) in &checkouts {
        taken.extend(worktrees::local_branches(repository).await.into_iter().filter(|name| name != old));
    }
    let name = worktrees::free_name(new, &taken);
    for (at, (_, path)) in checkouts.iter().enumerate() {
        if let Err(error) = worktrees::rename_branch(path, old, &name).await {
            for (_, path) in &checkouts[..at] {
                let _ = worktrees::rename_branch(path, &name, old).await;
            }
            return Err(error);
        }
    }
    Ok(name)
}

/// What is left once the checkouts are gone: links, and folders made for them.
async fn clear(state: &State, folder: &TaskFolder) -> Result<(), String> {
    let root = folder.root.clone();
    let removed = tokio::task::spawn_blocking(move || std::fs::remove_dir_all(root)).await.map_err(|error| error.to_string())?;
    if let Err(error) = removed.or_else(|error| if error.kind() == std::io::ErrorKind::NotFound { Ok(()) } else { Err(error) }) {
        return Err(format!("Could not remove {}: {error}", folder.root.display()));
    }
    forget(state, folder)
}

/// Removes a folder that was given up, with its branches.
pub async fn discard(state: &State, folder: &TaskFolder, branches: &[String]) -> Result<(), String> {
    for (repository, path) in folder.checkouts().into_iter().rev() {
        worktrees::discard(repository, path).await?;
        for branch in branches {
            worktrees::delete_branch(repository, branch).await;
        }
    }
    clear(state, folder).await
}

/// Files the thread made among the links, which are nowhere else.
fn own_files(source: &Path, target: &Path) -> bool {
    std::fs::read_dir(target).into_iter().flatten().flatten().any(|entry| {
        let from = source.join(entry.file_name());
        match entry.file_type() {
            Ok(kind) if kind.is_dir() && from.is_dir() => own_files(&from, &entry.path()),
            Ok(kind) => !kind.is_symlink(),
            Err(_) => true,
        }
    })
}

/// `vcs.removeWorktree` of a thread's folder: every checkout goes, the branches stay. One with
/// local changes stops it unless forced; what is still there stays known.
pub async fn remove(state: &State, mut folder: TaskFolder, force: bool) -> Exit {
    let checkouts: Vec<(PathBuf, PathBuf)> = folder.checkouts().into_iter().rev().map(|(repository, path)| (repository.to_owned(), path.to_owned())).collect();
    if !force {
        // Nothing goes when something would have to stay.
        for (_, path) in checkouts.iter().filter(|(_, path)| path.exists()) {
            // The other checkouts inside it are not changes of its own.
            let is_other = |entry: &str| checkouts.iter().any(|(_, other)| other.strip_prefix(path).is_ok_and(|inside| inside == Path::new(entry)));
            let changes = git::read(path, &["status", "--porcelain", "-z", "--untracked-files=all"]).await;
            let Some(changes) = changes else { return Exit::fail(error("remove", format!("Could not read the changes of {}.", path.display()))) };
            if let Some(changed) = changes.split('\0').filter_map(|line| line.get(3..)).find(|entry| !is_other(entry)) {
                return Exit::fail(error("remove", format!("{} has local changes ({changed}).", path.display())));
            }
        }
    }
    for (repository, path) in checkouts {
        let removed = refs::remove_worktree(&repository, &repository.to_string_lossy(), &path.to_string_lossy(), force).await;
        if !matches!(removed, Exit::Success { .. }) {
            return removed;
        }
        folder.repositories.retain(|one| one.worktree_path != path);
        folder.project_is_worktree &= folder.project_path != path;
        if let Err(detail) = save(state, &folder) {
            return Exit::fail(error("remove", detail));
        }
    }
    if !force && !folder.project_path.join(".git").exists() && own_files(&folder.project_root, &folder.project_path) {
        return Exit::fail(error("remove", format!("{} has files of its own.", folder.project_path.display())));
    }
    match clear(state, &folder).await {
        Ok(()) => Exit::Success { value: Value::Null },
        Err(detail) => Exit::fail(error("remove", detail)),
    }
}

/// Whether the thread's worktree, or one of its repositories, is not there.
pub fn is_missing(state: &State, worktree: &Path) -> bool {
    !worktree.exists() || matches!(find(state, worktree), Ok(Some(folder)) if folder.repositories.iter().any(|one| !one.worktree_path.exists()))
}

/// Puts back the checkouts that went missing.
pub async fn restore(folder: &TaskFolder, branch: &str) {
    if !folder.project_is_worktree && !folder.project_path.exists() {
        let repositories = folder.repositories.iter().map(|one| one.repository_path.clone()).collect();
        if let Err(error) = link_files(folder, repositories).await {
            eprintln!("[worktrees] {error}");
        }
    }
    for (repository, path) in folder.checkouts() {
        if !path.exists() {
            worktrees::check_out(repository, path, branch).await;
        }
    }
}

/// The folders beside `cwd` that an agent of the thread works in too.
pub fn beside(state: &State, projection: &Value, cwd: &str) -> Vec<String> {
    let thread = &projection["thread"];
    let folders: Vec<PathBuf> = match thread["worktreePath"].as_str() {
        Some(path) => match find(state, Path::new(path)) {
            Ok(Some(folder)) => folder.repositories.into_iter().map(|one| one.worktree_path).collect(),
            _ => Vec::new(),
        },
        None => {
            let project = state.projects.store.project(thread["projectId"].as_str().unwrap_or_default()).ok().flatten();
            project.map(|project| workspace_folders::added(&project)).unwrap_or_default()
        }
    };
    folders.into_iter().filter(|folder| !folder.starts_with(cwd) && folder.is_dir()).map(|folder| paths::text(&folder)).collect()
}

/// `vcs.createWorktree` in the folder of a project with several repositories. None leaves it to
/// be a single worktree.
pub async fn create_for(state: &State, cwd: &Path, payload: &Value) -> Option<Exit> {
    let branch = payload["newRefName"].as_str().filter(|name| !name.is_empty() && payload["path"].is_null())?;
    let project = state.projects.store.active_by_root(&cwd.to_string_lossy()).ok().flatten()?;
    let plan = match plan(state, &project, &Value::Null).await {
        Ok(plan) => plan?,
        Err(detail) => return Some(Exit::fail(error("plan", detail))),
    };
    let start = payload["refName"].as_str()?;
    let base = payload["baseRefName"].as_str().unwrap_or(start);
    let branch = free_branch(Some(&plan), cwd, branch).await;
    let made = async {
        let mut folder = claim(state, &project, &plan, &branch, Some(base))?;
        let filled = async {
            if folder.project_is_worktree {
                let submodules = setting(&state.settings.full(), Some(&project.project_id), "worktreeSubmodules");
                let request = worktrees::Request { cwd, start, branch: Some(&branch), base: Some(base), path: Some(&folder.project_path.clone()), submodules: submodules.as_str() };
                worktrees::create(&request, &vcs::worktrees_dir(state), &|_| {}).await.map_err(|error| said(&error))?;
            }
            fill(state, &mut folder, plan, &branch, false, &|_| {}).await
        };
        if let Err(error) = filled.await {
            let _ = discard(state, &folder, std::slice::from_ref(&branch)).await;
            return Err(error);
        }
        Ok(folder.project_path)
    };
    Some(match made.await {
        Ok(path) => Exit::Success { value: json!({ "worktree": { "path": path, "refName": branch } }) },
        Err(detail) => Exit::fail(error("create", detail)),
    })
}

/// Gives one more repository its worktree in the thread's folder, on the thread's branch.
async fn add(state: &State, payload: &Value) -> Result<Value, String> {
    let _one = state.moves.lock().await;
    let (projection, _) = state.projects.store.thread(payload["threadId"].as_str().unwrap_or_default()).map_err(stored)?.ok_or("The thread was deleted.")?;
    let thread = &projection["thread"];
    let folder = thread["worktreePath"].as_str().map(|path| find(state, Path::new(path))).transpose()?.flatten();
    let mut folder = folder.ok_or("This thread does not work in a folder with several repositories.")?;
    let branch = thread["branch"].as_str().ok_or("The thread has no branch.")?;
    let project = state.projects.store.project(&folder.project_id).map_err(stored)?.ok_or("The thread's project was not found.")?;
    let path = Path::new(payload["repositoryPath"].as_str().unwrap_or_default());
    if folder.repositories.iter().any(|one| one.repository_path == path) {
        return Ok(json!(folder));
    }
    let one = workspace_folders::repositories(&project).await.into_iter().find(|one| one.path == path).ok_or("This is not a repository of the project with a commit.")?;
    if !path.starts_with(&folder.anchor) {
        return Err(format!("{} is outside {}, which the thread's folder stands in for. Start a new thread to use it.", path.display(), folder.anchor.display()));
    }
    let target = folder.place(path);
    let settings = state.settings.full();
    let from_origin = setting(&settings, Some(&folder.project_id), "newWorktreesStartFromOrigin") == true;
    let submodules = setting(&settings, Some(&folder.project_id), "worktreeSubmodules");
    // The branch may be there from before.
    let exists = worktrees::local_branches(path).await.iter().any(|name| name == branch);
    let (start, base) = if exists { (branch.to_owned(), branch.to_owned()) } else { start_of(path, folder.base_branch.as_deref(), from_origin).await? };
    let request = worktrees::Request { cwd: path, start: &start, branch: (!exists).then_some(branch), base: (!exists).then_some(&base), path: Some(&target), submodules: submodules.as_str() };
    worktrees::create(&request, &vcs::worktrees_dir(state), &|_| {}).await.map_err(|error| said(&error))?;
    folder.repositories.push(Checkout { repository_path: path.to_owned(), worktree_path: target, name: one.name });
    save(state, &folder)?;
    Ok(json!(folder))
}

fn error(operation: &str, detail: String) -> Value {
    json!({ "_tag": "TaskFolderError", "operation": operation, "detail": detail })
}

pub async fn command(state: &Arc<State>, tag: &str, payload: &Value) -> Exit {
    let result = match tag {
        "workspace.taskFolder" => {
            let found = find(state, Path::new(payload["worktreePath"].as_str().unwrap_or_default()));
            found.map(|folder| json!({ "taskFolder": folder })).map_err(|detail| error("read", detail))
        }
        "workspace.addTaskFolderRepository" => add(state, payload).await.map_err(|detail| error("add-repository", detail)),
        "workspace.layoutCommands" => Ok(json!({ "commands": [] })),
        _ => Err(error("approve", "Zerux does not run worktree layout commands.".to_owned())),
    };
    match result {
        Ok(value) => Exit::Success { value },
        Err(error) => Exit::fail(error),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_plain_project_is_linked_without_its_repositories() {
        let dir = tempfile::tempdir().unwrap();
        let (source, target) = (dir.path().join("work"), dir.path().join("task"));
        for path in ["api/.git", "packages/ui/.git", "packages/docs", "notes"] {
            std::fs::create_dir_all(source.join(path)).unwrap();
        }
        link(&source, &target, &[source.join("api"), source.join("packages/ui")]).unwrap();
        assert!(target.join("notes").is_symlink() && target.join("packages/docs").is_symlink());
        assert!(!target.join("packages").is_symlink() && !target.join("api").exists() && !target.join("packages/ui").exists());
        assert!(!own_files(&source, &target));
        std::fs::write(target.join("packages/new.txt"), "").unwrap();
        assert!(own_files(&source, &target));
    }
}
