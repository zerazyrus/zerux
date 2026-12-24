//! The folders a project works in besides its own: the repositories
//! inside it, found on disk each time, and those the user added.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use serde_json::{Value, json};
use zerux_protocol::Exit;

use crate::project_file::ProjectFile;
use crate::projects::Folder;
use crate::store::Project;
use crate::vcs::git;
use crate::{State, paths};

const MAX_FOLDERS: usize = 64;
const MAX_NAME: usize = 128;

fn name_of(name: &str, path: &Path) -> String {
    let name = if name.trim().is_empty() { path.file_name().unwrap_or(path.as_os_str()).to_string_lossy() } else { name.trim().into() };
    name.chars().take(MAX_NAME).collect::<String>().trim_end().to_owned()
}

fn real(path: &Path) -> PathBuf {
    std::fs::canonicalize(path).unwrap_or_else(|_| path.to_owned())
}

/// A regular file's text: reading a pipe would never end.
fn read(path: &Path) -> Option<String> {
    std::fs::metadata(path).ok().filter(|meta| meta.is_file() && meta.len() <= 1024 * 1024)?;
    std::fs::read_to_string(path).ok()
}

/// Whether the folder is a repository of its own, not a worktree or submodule of another.
fn owns_history(folder: &Path) -> bool {
    let entry = folder.join(".git");
    if entry.is_dir() {
        return true;
    }
    let Some(target) = read(&entry).and_then(|text| Some(text.trim().strip_prefix("gitdir:")?.trim().to_owned())) else { return false };
    let git = paths::resolve(&real(folder), Path::new(&target));
    let is_submodule = git.components().any(|part| part.as_os_str() == "modules");
    !git.join("commondir").exists() && !is_submodule && git.join("HEAD").is_file() && git.join("objects").is_dir()
}

fn children(folder: &Path) -> Vec<PathBuf> {
    let mut found: Vec<PathBuf> = std::fs::read_dir(folder).into_iter().flatten().flatten().map(|entry| entry.path()).filter(|path| path.is_dir() && !path.ends_with(".git") && !path.ends_with("node_modules")).collect();
    found.sort();
    found
}

fn is_hidden(path: &Path) -> bool {
    path.file_name().is_some_and(|name| name.to_string_lossy().starts_with('.'))
}

/// Comments and trailing commas out, as VS Code writes its workspace files.
fn plain_json(text: &str) -> String {
    let (mut out, mut chars, mut in_text) = (String::with_capacity(text.len()), text.chars().peekable(), false);
    while let Some(c) = chars.next() {
        match c {
            '\\' if in_text => {
                out.push(c);
                out.extend(chars.next());
                continue;
            }
            '"' => in_text = !in_text,
            '/' if !in_text && chars.peek() == Some(&'/') => {
                while chars.next_if(|c| *c != '\n').is_some() {}
                continue;
            }
            '/' if !in_text && chars.peek() == Some(&'*') => {
                chars.next();
                let mut last = ' ';
                for c in chars.by_ref() {
                    if last == '*' && c == '/' {
                        break;
                    }
                    last = c;
                }
                continue;
            }
            ']' | '}' if !in_text => {
                let end = out.trim_end().len();
                if out[..end].ends_with(',') {
                    out.truncate(end - 1);
                }
            }
            _ => {}
        }
        out.push(c);
    }
    out
}

struct Found {
    path: PathBuf,
    name: String,
    source: &'static str,
}

/// The folders a `.code-workspace` file lists, from the first such file that reads.
fn listed(root: &Path) -> Option<(PathBuf, Vec<Found>)> {
    let mut files: Vec<PathBuf> = std::fs::read_dir(root).ok()?.flatten().map(|entry| entry.path()).filter(|path| path.extension().is_some_and(|end| end == "code-workspace")).collect();
    files.sort();
    files.into_iter().find_map(|file| {
        let document: Value = serde_json::from_str(&plain_json(&read(&file)?)).ok()?;
        let folders = document["folders"].as_array()?.iter().filter_map(|folder| {
            let path = paths::resolve(root, Path::new(folder["path"].as_str().filter(|path| !path.is_empty())?));
            Some(Found { name: name_of(folder["name"].as_str().unwrap_or_default(), &path), path, source: "code-workspace" })
        });
        let folders = folders.collect();
        Some((file, folders))
    })
}

fn scan(root: &Path) -> Option<(Option<PathBuf>, Vec<Found>)> {
    std::fs::read_dir(root).ok()?;
    let (file, mut found) = listed(root).map_or((None, Vec::new()), |(file, folders)| (Some(file), folders));
    // Mix clones what a project depends on into `deps`.
    let is_mix = root.join("mix.exs").exists();
    for child in children(root).into_iter().filter(|child| !(is_mix && child.ends_with("deps"))) {
        // A plain folder is looked into once: repositories are often kept under `src` or `packages`.
        let inside = if owns_history(&child) {
            vec![child]
        } else if child.join(".git").exists() || is_hidden(&child) {
            Vec::new()
        } else {
            children(&child).into_iter().filter(|path| !is_hidden(path) && owns_history(path)).collect()
        };
        found.extend(inside.into_iter().map(|path| Found { name: name_of("", &path), path, source: "child" }));
    }
    let real_root = real(root);
    let mut seen = HashSet::new();
    found.retain(|folder| {
        let real = real(&folder.path);
        // The folder itself and those around it are never its own parts.
        folder.path.is_dir() && !real_root.starts_with(&real) && seen.insert(real)
    });
    Some((file, found))
}

/// The repositories inside `root`, without those its `zerux.json` leaves out.
fn discover(root: &Path) -> Vec<PathBuf> {
    let ignored: Vec<PathBuf> = ProjectFile::read(root).map(|file| file.ignored()).unwrap_or_default().iter().map(|path| paths::resolve(root, Path::new(path))).collect();
    let real_root = real(root);
    let found = scan(root).map(|(_, found)| found).unwrap_or_default();
    // A link to a repository elsewhere is not inside, whatever its name says.
    found.into_iter().map(|folder| folder.path).filter(|path| owns_history(path) && real(path).starts_with(&real_root) && !ignored.iter().any(|entry| path.starts_with(entry))).collect()
}

fn state_of(folder: &Path) -> &'static str {
    if folder.join(".git").exists() { "git" } else if folder.exists() { "plain" } else { "missing" }
}

/// The folders the user added to the project.
pub fn added(project: &Project) -> Vec<PathBuf> {
    let tracked: Vec<Folder> = serde_json::from_value(project.tracked_folders.clone()).unwrap_or_default();
    tracked.into_iter().filter(|folder| !folder.discovered).map(|folder| folder.path.into()).collect()
}

/// A repository of a project beside the project's own, which a worktree can be made of.
pub struct Repository {
    pub path: PathBuf,
    pub name: String,
    /// Found on disk, not added by the user.
    pub optional: bool,
}

pub async fn repositories(project: &Project) -> Vec<Repository> {
    let folders = folders_of(project).await.unwrap_or_default();
    let usable = folders.iter().filter(|folder| folder["state"] == "git" && folder["hasCommits"] != false);
    let text = |value: &Value| value.as_str().unwrap_or_default().to_owned();
    usable.map(|folder| Repository { path: text(&folder["path"]).into(), name: text(&folder["name"]), optional: folder["discovered"] == true }).collect()
}

async fn list(state: &State, payload: &Value) -> Result<Value, String> {
    let id = payload["projectId"].as_str().unwrap_or_default();
    let project = state.projects.store.project(id).map_err(|error| error.to_string())?.filter(|project| project.deleted_at.is_none()).ok_or_else(|| format!("Project {id} was not found."))?;
    Ok(json!({ "folders": folders_of(&project).await? }))
}

async fn folders_of(project: &Project) -> Result<Vec<Value>, String> {
    let root = PathBuf::from(&project.workspace_root);
    let found = tokio::task::spawn_blocking(move || discover(&root)).await.map_err(|error| error.to_string())?;
    let tracked: Vec<Folder> = serde_json::from_value(project.tracked_folders.clone()).unwrap_or_default();
    let added: Vec<Folder> = tracked.into_iter().filter(|folder| !folder.discovered && !found.iter().any(|path| paths::text(path) == folder.path)).take(MAX_FOLDERS).collect();
    let room = MAX_FOLDERS - added.len();
    let found = found.iter().take(room).map(|path| json!({ "path": paths::text(path), "name": name_of("", path), "discovered": true }));
    let mut folders: Vec<Value> = found.chain(added.iter().map(|folder| json!({ "path": folder.path, "name": folder.name }))).collect();
    for folder in &mut folders {
        let path = PathBuf::from(folder["path"].as_str().unwrap_or_default());
        folder["state"] = json!(state_of(&path));
        if folder["state"] == "git" && git::run(&path, &["rev-parse", "--verify", "--quiet", "HEAD^{commit}"], None).await.is_ok_and(|output| output.code == Some(1)) {
            folder["hasCommits"] = json!(false);
        }
    }
    Ok(folders)
}

async fn scanned(payload: &Value) -> Result<Value, String> {
    let root = paths::expand_home(payload["workspaceRoot"].as_str().unwrap_or_default().trim());
    let unread = format!("Could not read {}.", root.display());
    let read = move || {
        let (file, found) = scan(&root)?;
        let folders: Vec<Value> = found.iter().take(MAX_FOLDERS).map(|folder| json!({ "path": paths::text(&folder.path), "name": folder.name, "isGitRepository": folder.path.join(".git").exists(), "source": folder.source })).collect();
        Some(json!({ "workspaceRoot": paths::text(&root), "isGitRepository": root.join(".git").exists(), "codeWorkspaceFile": file.map(|file| paths::text(&file)), "folders": folders }))
    };
    tokio::task::spawn_blocking(read).await.ok().flatten().ok_or(unread)
}

/// `workspace.listFolders` and `workspace.scanFolders`.
pub async fn command(state: &Arc<State>, tag: &str, payload: &Value) -> Exit {
    let (operation, result) = if tag == "workspace.scanFolders" { ("scan", scanned(payload).await) } else { ("list", list(state, payload).await) };
    match result {
        Ok(value) => Exit::Success { value },
        Err(detail) => Exit::fail(json!({ "_tag": "WorkspaceFoldersError", "operation": operation, "detail": detail })),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn repositories_inside_are_found_and_others_are_not() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap().join("work");
        for path in ["api/.git", "packages/ui/.git", "packages/plain", "old/.git", ".cache/x/.git", "node_modules/m/.git", "../else/.git"] {
            std::fs::create_dir_all(root.join(path)).unwrap();
        }
        std::os::unix::fs::symlink(root.join("../else"), root.join("link")).unwrap();
        std::fs::write(root.join(crate::project_file::NAME), r#"{ "ignoreRepositories": ["old"] }"#).unwrap();
        std::fs::write(root.join("w.code-workspace"), "{ // all\n \"folders\": [{ \"path\": \"../else\", \"name\": \"Else, \\\"//\\\"\" }, { \"path\": \".\" }, { \"path\": \"gone\" },], }").unwrap();
        assert_eq!(discover(&root), [root.join("api"), root.join("packages/ui")]);
        let (file, found) = scan(&root).unwrap();
        assert_eq!((file, found[0].name.as_str(), found[0].source), (Some(root.join("w.code-workspace")), "Else, \"//\"", "code-workspace"));
        assert_eq!(found.len(), 4);
    }
}
