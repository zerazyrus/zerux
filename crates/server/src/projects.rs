//! Projects: `projects.mutate` and the shell stream that tells every UI about the change. Each
//! command is planned against the stored row, and its outcome (accepted or rejected) is kept under
//! its `commandId`, so a command the UI resends after a lost reply gets the first answer again.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use chrono::Utc;
use serde::Deserialize;
use serde_json::{Value, json};
use tokio::sync::broadcast;
use unicode_segmentation::UnicodeSegmentation;

use crate::auth::iso;
use crate::paths::{self, expand_home, resolve};
use crate::store::{Project, Store};
use crate::{State, clones, orchestration};

pub const TRACKED_FOLDERS_MAX: usize = 128;
const MAX_SCRIPT_ID_LENGTH: usize = 24;

#[derive(Deserialize)]
#[serde(tag = "type")]
pub enum Mutation {
    #[serde(rename = "project.create", rename_all = "camelCase")]
    Create {
        command_id: String,
        project_id: String,
        title: String,
        workspace_root: String,
        #[serde(default)]
        create_workspace_root_if_missing: bool,
        #[serde(default)]
        default_model_selection: Value,
        #[serde(default)]
        scripts: Option<Vec<Value>>,
        #[serde(default)]
        tracked_folders: Option<Vec<Folder>>,
    },
    #[serde(rename = "project.update", rename_all = "camelCase")]
    Update {
        command_id: String,
        project_id: String,
        title: Option<String>,
        workspace_root: Option<String>,
        /// Absent leaves it; null clears it.
        #[serde(default, deserialize_with = "present")]
        default_model_selection: Option<Value>,
        auto_pull: Option<bool>,
        #[serde(default, deserialize_with = "present")]
        project_icon: Option<Value>,
        #[serde(default, deserialize_with = "present")]
        favicon_path: Option<Value>,
        #[serde(default, deserialize_with = "present")]
        default_thread_env_mode: Option<Value>,
        scripts: Option<Vec<Value>>,
        tracked_folders: Option<Vec<Folder>>,
        track_folders: Option<Vec<Folder>>,
        untrack_folders: Option<Vec<String>>,
        pinned: Option<bool>,
        archived: Option<bool>,
    },
    #[serde(rename = "project.delete", rename_all = "camelCase")]
    Delete {
        command_id: String,
        project_id: String,
        /// Deletes the project's threads too; without it a project with threads stays.
        force: Option<bool>,
    },
}

/// Keeps an explicit `null` as `Some(Null)`, unlike plain `Option<Value>`.
fn present<'de, D: serde::Deserializer<'de>>(deserializer: D) -> Result<Option<Value>, D::Error> {
    Value::deserialize(deserializer).map(Some)
}

#[derive(Clone, Deserialize)]
pub struct Folder {
    pub path: String,
    pub name: String,
    #[serde(default)]
    pub discovered: bool,
}

impl Mutation {
    fn ids(&self) -> (&str, &str, &'static str) {
        match self {
            Mutation::Create { command_id, project_id, .. } => (command_id, project_id, "project.create"),
            Mutation::Update { command_id, project_id, .. } => (command_id, project_id, "project.meta.update"),
            Mutation::Delete { command_id, project_id, .. } => (command_id, project_id, "project.delete"),
        }
    }

    /// What the command changes of the project's own settings, null for back to everyone's. New
    /// threads read these, not the project's row.
    fn settings(&self) -> Vec<(&'static str, Value)> {
        let scripts = |scripts: &Option<Vec<Value>>| scripts.clone().map(|scripts| ("defaultProjectScripts", Value::Array(scripts)));
        match self {
            Mutation::Create { scripts: own, default_model_selection: model, .. } => {
                let model = Some(("defaultModelSelection", model.clone())).filter(|(_, model)| !model.is_null());
                scripts(own).into_iter().chain(model).collect()
            }
            Mutation::Update { scripts: own, default_model_selection, default_thread_env_mode, auto_pull, .. } => {
                let model = default_model_selection.clone().map(|model| ("defaultModelSelection", model));
                let mode = default_thread_env_mode.clone().map(|mode| ("defaultThreadEnvMode", mode));
                scripts(own).into_iter().chain(model).chain(mode).chain(auto_pull.map(|on| ("defaultAutoPull", json!(on)))).collect()
            }
            Mutation::Delete { .. } => Vec::new(),
        }
    }
}

/// A change the shell stream sends, already in its wire form.
#[derive(Clone, Debug)]
pub struct ShellItem {
    pub sequence: u64,
    pub item: Value,
}

pub struct Projects {
    pub store: Store,
    pub changes: broadcast::Sender<ShellItem>,
    /// One command plans and commits at a time, so two cannot both take a free folder.
    lock: tokio::sync::Mutex<()>,
}

/// A command the stored state refuses, with the tag and message the UI knows.
fn rejection(tag: &str, message: String, extra: Value) -> Value {
    let mut value = json!({ "_tag": tag, "message": message });
    for (key, item) in extra.as_object().into_iter().flatten() {
        value[key] = item.clone();
    }
    value
}

fn invalid(detail: impl Into<String>) -> Value {
    rejection("ProjectInvalidError", detail.into(), json!({}))
}

/// The error `projects.mutate` fails with. Only the messages written for people pass through; the
/// cause keeps the rest.
fn mutation_error(command_id: &str, cause: Value) -> Value {
    let message = match cause["_tag"].as_str() {
        Some("ProjectInvalidError" | "ProjectNotEmptyError") => cause["message"].as_str().unwrap_or_default().to_owned(),
        _ => "Failed to mutate project.".to_owned(),
    };
    json!({ "_tag": "ProjectMutationError", "commandId": command_id, "message": message, "cause": cause })
}

fn store_error(error: rusqlite::Error) -> Value {
    rejection("ProjectOperationError", format!("Project store failed: {error}"), json!({}))
}

/// Trimmed, `~` expanded, absolute, and an existing folder (created first when asked).
fn normalize_root(root: &str, create: bool, server_cwd: &Path) -> Result<String, Value> {
    let path = resolve(server_cwd, &expand_home(root.trim()));
    let text = paths::text(&path);
    let operation = |detail: String| {
        rejection("ProjectOperationError", detail, json!({ "operation": "normalize-workspace", "workspaceRoot": root }))
    };
    let mut meta = fs::metadata(&path);
    if meta.as_ref().is_err_and(|e| e.kind() == std::io::ErrorKind::NotFound) && create {
        fs::create_dir_all(&path).map_err(|e| operation(format!("Could not create workspace root {text}: {e}")))?;
        meta = fs::metadata(&path);
    }
    match meta {
        Ok(meta) if meta.is_dir() => Ok(text),
        Ok(_) => Err(operation(format!("Workspace root is not a directory: {text}"))),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Err(operation(format!("Workspace root does not exist: {text}"))),
        Err(e) => Err(operation(format!("Could not read workspace root {text}: {e}"))),
    }
}

/// Carries out a project command of the UI or of an agent. Returns the project as stored after it.
pub async fn command(state: &Arc<State>, mutation: Mutation) -> Result<Value, Value> {
    match mutation {
        Mutation::Delete { command_id, project_id, force } => {
            let (state, failed) = (Arc::clone(state), command_id.clone());
            // An agent may delete the project it works in, which ends the call that asked for it.
            let work = tokio::spawn(async move { delete(&state, command_id, project_id, force).await });
            work.await.unwrap_or_else(|error| Err(mutation_error(&failed, rejection("ProjectOperationError", format!("Deleting the project failed: {error}"), json!({})))))
        }
        mutation => state.projects.mutate(state, mutation).await,
    }
}

/// Deletes a project with its threads, its own settings and a clone still going on. The folder on
/// disk stays.
async fn delete(state: &State, command_id: String, project_id: String, force: Option<bool>) -> Result<Value, Value> {
    let store = &state.projects.store;
    let failed = |cause: Value| mutation_error(&command_id, cause);
    let known = store.project(&project_id).map_err(|error| failed(store_error(error)))?;
    // Sent again after a lost reply, the command finds the project deleted and gets its first answer.
    let first = known.is_some_and(|project| project.deleted_at.is_none());
    if first {
        let threads = store.project_threads(&project_id).map_err(|error| failed(store_error(error)))?;
        if !threads.is_empty() && force != Some(true) {
            return Err(failed(rejection("ProjectNotEmptyError", "The project still has threads.".to_owned(), json!({ "projectId": project_id }))));
        }
        for id in threads {
            orchestration::stop_agents(state, &id);
            let deleted = state.threads.write(state, &id, None, |current| orchestration::plan_delete(current, &id, false)).await;
            deleted.map_err(|error| failed(rejection("ProjectOperationError", error, json!({}))))?;
        }
    }
    let project = state.projects.mutate(state, Mutation::Delete { command_id, project_id: project_id.clone(), force }).await?;
    if first {
        // How the worktrees of its deleted threads are cleaned up still counts.
        let left = state.settings.update_project(&project_id, |own| match own.get("worktreeCleanup") {
            Some(cleanup) => json!({ "worktreeCleanup": cleanup, "providerInstances": {} }),
            None => Value::Null,
        });
        if let Err(error) = left {
            eprintln!("[projects] settings of the deleted {project_id}: {error}");
        }
    }
    clones::discard(state, &project_id).await;
    Ok(project)
}

fn is_within(root: &Path, path: &Path) -> bool {
    path.starts_with(root)
}

/// Added folders are absolute, outside the project's own folder, listed once, at most 128, and
/// present on disk unless already tracked.
fn normalize_folders(root: &str, folders: &[Folder], known: &Value) -> Result<Value, Value> {
    let real = |path: &Path| dunce::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    let root_path = PathBuf::from(root);
    let real_root = real(&root_path);
    let mut seen = Vec::new();
    let mut out = Vec::new();
    for folder in folders.iter().filter(|folder| !folder.discovered) {
        let given = Path::new(&folder.path);
        if !given.is_absolute() {
            return Err(invalid(format!("Tracked folder '{}' must be an absolute path.", folder.path)));
        }
        let path = resolve(Path::new("/"), given);
        let real_path = real(&path);
        if is_within(&path, &root_path) || is_within(&real_path, &real_root) {
            return Err(invalid(if path == root_path || real_path == real_root {
                "The project's own folder is always part of it; track other folders.".to_owned()
            } else {
                format!("Tracked folder '{}' contains the project's own folder.", paths::text(&path))
            }));
        }
        if seen.contains(&real_path) {
            return Err(invalid(format!("Tracked folder '{}' is listed twice.", paths::text(&path))));
        }
        seen.push(real_path);
        out.push(json!({ "path": paths::text(&path), "name": folder.name }));
    }
    if out.len() > TRACKED_FOLDERS_MAX {
        return Err(invalid(format!("A project tracks at most {TRACKED_FOLDERS_MAX} added folders; {} were given.", out.len())));
    }
    let known: Vec<&str> = known.as_array().into_iter().flatten().filter_map(|f| f["path"].as_str()).collect();
    for folder in &out {
        let path = folder["path"].as_str().unwrap_or_default();
        if !known.contains(&path) && !fs::metadata(path).is_ok_and(|meta| meta.is_dir()) {
            return Err(invalid(format!("'{path}' is not a folder on this machine.")));
        }
    }
    Ok(Value::Array(out))
}

fn script_ids_valid(scripts: &[Value], existing: &Value) -> Result<(), Value> {
    let existing: Vec<&str> = existing.as_array().into_iter().flatten().filter_map(|s| s["id"].as_str()).collect();
    for script in scripts {
        let id = script["id"].as_str().unwrap_or_default();
        let valid = !id.is_empty()
            && id.len() <= MAX_SCRIPT_ID_LENGTH
            && id.bytes().next().is_some_and(|b| b.is_ascii_lowercase() || b.is_ascii_digit())
            && id.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-');
        if !valid && !existing.contains(&id) {
            return Err(invalid(format!(
                "Script IDs must be 1-{MAX_SCRIPT_ID_LENGTH} lowercase letters, digits or hyphens, starting with a letter or digit (got {} characters).",
                id.chars().count()
            )));
        }
    }
    Ok(())
}

impl Projects {
    pub fn new(store: Store) -> Projects {
        Projects { store, changes: broadcast::channel(256).0, lock: tokio::sync::Mutex::new(()) }
    }

    /// Commits one command: the project as stored after it, or the error. [`command`] also does
    /// what goes with a delete.
    pub async fn mutate(&self, state: &State, mutation: Mutation) -> Result<Value, Value> {
        let server_cwd = &state.options.cwd;
        let _guard = self.lock.lock().await;
        let (command_id, project_id, command_type) = mutation.ids();
        let fail = |cause: Value| mutation_error(command_id, cause);
        if let Some(receipt) = self.store.receipt(command_id).map_err(|e| fail(store_error(e)))? {
            if receipt.project_id != project_id || receipt.command_type != command_type {
                return Err(fail(rejection(
                    "ProjectOperationError",
                    format!("Command {command_id} was already used by {} for {}.", receipt.command_type, receipt.project_id),
                    json!({}),
                )));
            }
            if let Some(rejected) = receipt.rejection {
                return Err(fail(rejected));
            }
            let project = self.store.project(project_id).map_err(|e| fail(store_error(e)))?;
            return project.map(|p| p.reply()).ok_or_else(|| fail(not_found(project_id)));
        }
        let current = self.store.project(project_id).map_err(|e| fail(store_error(e)))?;
        // Path and folder checks fail before anything is recorded, so a retry may pass.
        let planned = match self.plan(&mutation, current.as_ref(), server_cwd)? {
            Ok(project) => project,
            Err(rejected) => {
                self.store.commit(command_id, command_type, project_id, Err(&rejected)).map_err(|e| fail(store_error(e)))?;
                return Err(fail(rejected));
            }
        };
        // Before the commit, so that a command whose settings were not saved can be sent again.
        let own = mutation.settings();
        if !own.is_empty() {
            let saved = state.settings.update_project(project_id, |mut entry| {
                for (key, value) in own {
                    if value.is_null() {
                        entry.remove(key);
                    } else {
                        entry.insert(key.to_owned(), value);
                    }
                }
                Value::Object(entry)
            });
            saved.map_err(|error| fail(rejection("ProjectOperationError", format!("The project's settings were not saved: {}", error["cause"]), json!({}))))?;
        }
        let sequence = self.store.commit(command_id, command_type, project_id, Ok(&planned)).map_err(|e| fail(store_error(e)))?;
        if let Some(sequence) = sequence {
            let item = if planned.deleted_at.is_some() {
                json!({ "kind": "project.removed", "sequence": sequence, "projectId": project_id })
            } else {
                json!({ "kind": "project.updated", "sequence": sequence, "project": planned.shell() })
            };
            // No subscriber is fine.
            let _ = self.changes.send(ShellItem { sequence, item });
        }
        Ok(planned.reply())
    }

    /// The outer error is a check that records nothing; the inner one a rejection kept on the
    /// command's receipt.
    fn plan(&self, mutation: &Mutation, current: Option<&Project>, server_cwd: &Path) -> Result<Result<Project, Value>, Value> {
        let (command_id, project_id, _) = mutation.ids();
        let fail = |cause: Value| mutation_error(command_id, cause);
        let now = iso(Utc::now());
        let active = current.filter(|p| p.deleted_at.is_none());
        let owner_conflict = |root: &str| -> Result<Option<Value>, Value> {
            let owner = self.store.active_by_root(root).map_err(|e| fail(store_error(e)))?;
            Ok(owner.filter(|owner| owner.project_id != project_id).map(|owner| {
                rejection(
                    "ProjectWorkspaceConflictError",
                    format!("Workspace {root} already belongs to project {}.", owner.project_id),
                    json!({ "workspaceRoot": root, "conflictingProjectId": owner.project_id }),
                )
            }))
        };
        match mutation {
            Mutation::Create { title, workspace_root, create_workspace_root_if_missing, default_model_selection, scripts, tracked_folders, .. } => {
                let root = normalize_root(workspace_root, *create_workspace_root_if_missing, server_cwd).map_err(fail)?;
                let folders = normalize_folders(&root, tracked_folders.as_deref().unwrap_or_default(), &json!([])).map_err(fail)?;
                if current.is_some() {
                    return Ok(Err(invalid(format!("Project '{project_id}' already exists and cannot be created twice."))));
                }
                let scripts = scripts.clone().unwrap_or_default();
                if let Err(rejected) = script_ids_valid(&scripts, &json!([])) {
                    return Ok(Err(rejected));
                }
                if let Some(conflict) = owner_conflict(&root)? {
                    return Ok(Err(conflict));
                }
                Ok(Ok(Project {
                    project_id: project_id.to_owned(),
                    title: title.trim().to_owned(),
                    has_custom_title: false,
                    workspace_root: root,
                    default_model_selection: default_model_selection.clone(),
                    default_thread_env_mode: None,
                    auto_pull: false,
                    favicon_path: None,
                    project_icon: Value::Null,
                    scripts: Value::Array(scripts),
                    tracked_folders: folders,
                    pinned_at: None,
                    archived_at: None,
                    created_at: now.clone(),
                    updated_at: now,
                    deleted_at: None,
                }))
            }
            Mutation::Update {
                title,
                workspace_root,
                default_model_selection,
                auto_pull,
                project_icon,
                favicon_path,
                default_thread_env_mode,
                scripts,
                tracked_folders,
                track_folders,
                untrack_folders,
                pinned,
                archived,
                ..
            } => {
                let Some(project) = active else { return Err(fail(not_found(project_id))) };
                let root = match workspace_root {
                    Some(root) => normalize_root(root, false, server_cwd).map_err(fail)?,
                    None => project.workspace_root.clone(),
                };
                let mut next = project.clone();
                // Moving the folder, or changing what it tracks, checks the folders again.
                let untracked: Vec<PathBuf> = untrack_folders.iter().flatten().map(|p| resolve(Path::new("/"), Path::new(p))).collect();
                let tracking = track_folders.clone().unwrap_or_default();
                if tracked_folders.is_some() || !untracked.is_empty() || !tracking.is_empty() || root != project.workspace_root {
                    let listed: Vec<Folder> = match tracked_folders {
                        Some(list) => list.clone(),
                        None => serde_json::from_value(project.tracked_folders.clone()).unwrap_or_default(),
                    };
                    let same = |a: &str, b: &str| resolve(Path::new("/"), Path::new(a)) == resolve(Path::new("/"), Path::new(b));
                    let mut kept: Vec<Folder> = listed
                        .into_iter()
                        .filter(|f| !f.discovered && !untracked.contains(&resolve(Path::new("/"), Path::new(&f.path))))
                        .collect();
                    let added: Vec<Folder> = tracking.into_iter().filter(|f| !kept.iter().any(|k| same(&k.path, &f.path))).collect();
                    kept.extend(added);
                    next.tracked_folders = normalize_folders(&root, &kept, &project.tracked_folders).map_err(fail)?;
                }
                if let Some(Value::Object(icon)) = project_icon {
                    if icon.get("kind").and_then(Value::as_str) == Some("monogram")
                        && icon.get("text").and_then(Value::as_str).is_some_and(|text| text.graphemes(true).count() > 2)
                    {
                        return Ok(Err(invalid("Project monograms must contain at most two characters.")));
                    }
                }
                if let Some(scripts) = scripts {
                    if let Err(rejected) = script_ids_valid(scripts, &project.scripts) {
                        return Ok(Err(rejected));
                    }
                    next.scripts = Value::Array(scripts.clone());
                }
                if root != project.workspace_root {
                    if let Some(conflict) = owner_conflict(&root)? {
                        return Ok(Err(conflict));
                    }
                    next.workspace_root = root;
                }
                if let Some(title) = title {
                    next.title = title.trim().to_owned();
                    next.has_custom_title = true;
                }
                if let Some(value) = default_model_selection {
                    next.default_model_selection = value.clone();
                }
                if let Some(value) = default_thread_env_mode {
                    next.default_thread_env_mode = value.as_str().map(str::to_owned);
                }
                if let Some(value) = auto_pull {
                    next.auto_pull = *value;
                }
                if let Some(value) = favicon_path {
                    next.favicon_path = value.as_str().map(str::to_owned);
                }
                if let Some(value) = project_icon {
                    next.project_icon = value.clone();
                }
                // Repeating a pin or archive keeps the original time.
                if let Some(pinned) = pinned {
                    next.pinned_at = pinned.then(|| project.pinned_at.clone().unwrap_or_else(|| now.clone()));
                }
                if let Some(archived) = archived {
                    next.archived_at = archived.then(|| project.archived_at.clone().unwrap_or_else(|| now.clone()));
                }
                next.updated_at = now;
                Ok(Ok(next))
            }
            Mutation::Delete { .. } => {
                let Some(project) = active else { return Err(fail(not_found(project_id))) };
                Ok(Ok(Project { deleted_at: Some(now.clone()), updated_at: now, ..project.clone() }))
            }
        }
    }

    /// The folders work goes on in: each active project's own, the ones it tracks and its threads'
    /// worktrees.
    pub fn folders(&self) -> rusqlite::Result<Vec<String>> {
        let mut folders = Vec::new();
        for project in self.store.projects()? {
            let tracked: Vec<Folder> = serde_json::from_value(project.tracked_folders).unwrap_or_default();
            folders.extend(tracked.into_iter().map(|folder| folder.path));
            folders.push(project.workspace_root);
        }
        let threads = self.store.worktree_threads()?;
        folders.extend(threads.iter().filter(|thread| thread["deletedAt"].is_null()).filter_map(|thread| Some(thread["worktreePath"].as_str()?.to_owned())));
        Ok(folders)
    }
}

fn not_found(project_id: &str) -> Value {
    rejection("ProjectNotFoundError", format!("Project {project_id} was not found."), json!({ "projectId": project_id }))
}
