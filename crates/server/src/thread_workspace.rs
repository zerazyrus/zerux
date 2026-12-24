//! Changing where a thread works: to another project, to "No
//! project" or to a folder; repairing a project whose folder went missing; and making a project
//! of a "No project" thread's own folder.

use std::path::Path;

use serde_json::{Map, Value, json};

use crate::State;
use crate::managed_folders::{self, dispatch_error};
use crate::paths::{self, expand_home};
use crate::thread_changes::thread_event;
use crate::threads::{array, new_id};

/// Unfinished runs, queued ones too, or an open question hold a thread where it is.
fn has_unfinished_work(projection: &Value) -> bool {
    let ended = |run: &Value| matches!(run["status"].as_str(), Some("completed" | "failed" | "cancelled" | "interrupted" | "rolled_back"));
    !array(projection, "runs").iter().all(ended) || array(projection, "runtimeRequests").iter().any(|request| request["status"] == "pending")
}

/// The command `thread.workspace.move`.
pub fn plan_move(state: &State, command: &Map<String, Value>, projection: &Value) -> Result<Vec<Value>, String> {
    let thread = &projection["thread"];
    let null = Value::Null;
    let field = |key: &str| command.get(key).unwrap_or(&null);
    if thread["projectId"] != *field("expectedProjectId") || thread["worktreePath"] != *field("expectedWorktreePath") {
        return Err("The thread's workspace changed. Try again.".to_owned());
    }
    if thread["lineage"]["sideChat"] == true && thread["projectId"] != *field("projectId") {
        return Err("Side chats cannot change projects.".to_owned());
    }
    if !thread["archivedAt"].is_null() || thread["lineage"]["relationshipToParent"] == "subagent" {
        return Err("Only active threads outside a subagent session can change workspace.".to_owned());
    }
    if has_unfinished_work(projection) {
        return Err("Finish or stop the thread's current work before moving it.".to_owned());
    }
    let project_id = field("projectId").as_str().unwrap_or_default();
    let project = state.projects.store.project(project_id).map_err(|error| format!("Project store failed: {error}"))?;
    let project = project.filter(|project| project.deleted_at.is_none() && project.archived_at.is_none()).ok_or("The destination project is unavailable.")?;
    let cwd = field("worktreePath").as_str().unwrap_or(&project.workspace_root);
    if !Path::new(cwd).is_dir() {
        return Err(format!("The destination directory is unavailable: {cwd}"));
    }
    let (worktree, moved) = (field("worktreePath").clone(), thread["projectId"] != project_id || thread["worktreePath"] != *field("worktreePath"));
    Ok(vec![thread_event(projection, "thread.metadata-updated", |thread, _| {
        thread["projectId"] = json!(project_id);
        thread["worktreePath"] = worktree;
        if moved {
            // The branch was that of the folder it left.
            thread["branch"] = Value::Null;
        }
    })])
}

fn read(state: &State, thread_id: &str) -> Result<Value, String> {
    let stored = state.projects.store.thread(thread_id).map_err(|error| format!("Thread store failed: {error}"))?;
    stored.map(|(projection, _)| projection).filter(|projection| projection["thread"]["deletedAt"].is_null()).ok_or_else(|| "Thread is unavailable.".to_owned())
}

async fn move_one(state: &State, thread: &Value, project_id: &str, worktree: Option<&str>) -> Result<(), String> {
    let thread_id = thread["id"].as_str().unwrap_or_default();
    let command = json!({ "projectId": project_id, "worktreePath": worktree, "expectedProjectId": thread["projectId"], "expectedWorktreePath": thread["worktreePath"] });
    let command = command.as_object().cloned().unwrap_or_default();
    // The last turn's changes are still being recorded from the folder the thread leaves.
    state.threads.snapshots_done(thread_id).await;
    let written = state.threads.write(state, thread_id, None, |current| plan_move(state, &command, current.ok_or("Thread is unavailable.")?));
    written.await.map(drop)
}

/// The project's folder is gone and its threads go on in another one.
async fn repair_project(state: &State, thread: &Value, folder: &Path) -> Result<Value, String> {
    let project_id = thread["projectId"].as_str().unwrap_or_default();
    if managed_folders::is_scratch(state, project_id) || !thread["worktreePath"].is_null() {
        return Err("This thread does not use the project directory.".to_owned());
    }
    let store = &state.projects.store;
    let project = store.project(project_id).map_err(|error| format!("Project store failed: {error}"))?.ok_or("The destination project is unavailable.")?;
    if Path::new(&project.workspace_root).exists() {
        return Err("The project folder is available again. Refresh and try again.".to_owned());
    }
    for id in store.project_threads(project_id).map_err(|error| format!("Thread store failed: {error}"))? {
        let other = read(state, &id)?;
        if other["thread"]["worktreePath"].is_null() && other["thread"]["archivedAt"].is_null() && has_unfinished_work(&other) {
            return Err(format!("\"{}\" is still working in this project. Finish or stop it first.", other["thread"]["title"].as_str().unwrap_or_default()));
        }
        state.threads.snapshots_done(&id).await;
    }
    let update = json!({ "type": "project.update", "commandId": format!("repair-project-directory:{}", new_id()), "projectId": project_id, "workspaceRoot": paths::text(folder) });
    let update = serde_json::from_value(update).map_err(|error| error.to_string())?;
    let repaired = state.projects.mutate(update, &state.options.cwd).await.map_err(|error| {
        let cause = &error["cause"];
        let detail = cause["message"].as_str().filter(|_| cause["_tag"] != "ProjectOperationError" || !folder.is_dir());
        detail.unwrap_or("Could not change the project folder.").to_owned()
    })?;
    Ok(json!({ "projectId": project_id, "cwd": repaired["workspaceRoot"] }))
}

/// `threads.moveWorkspace`.
async fn move_workspace(state: &State, thread_id: &str, target: &Value) -> Result<Value, String> {
    let projection = read(state, thread_id)?;
    let thread = &projection["thread"];
    if !thread["archivedAt"].is_null() {
        return Err("Thread is unavailable.".to_owned());
    }
    if thread["lineage"]["relationshipToParent"] == "subagent" {
        return Err("This thread cannot change workspace.".to_owned());
    }
    let kind = target["type"].as_str().unwrap_or_default();
    if thread["lineage"]["sideChat"] == true && matches!(kind, "project" | "scratch") {
        return Err("Side chats cannot change projects.".to_owned());
    }
    if has_unfinished_work(&projection) {
        return Err("Finish or stop the thread's current work before moving it.".to_owned());
    }
    let folder = expand_home(target["path"].as_str().unwrap_or_default());
    if matches!(kind, "directory" | "project-directory") && !folder.is_absolute() {
        return Err("Enter an absolute path on the thread's machine.".to_owned());
    }
    let own = thread["projectId"].as_str().unwrap_or_default();
    let (project_id, worktree) = match kind {
        "project-directory" => return repair_project(state, thread, &folder).await,
        "directory" => {
            let real = dunce::canonicalize(&folder).map_err(|_| format!("The destination directory is unavailable: {}", folder.display()))?;
            (own.to_owned(), Some(paths::text(&real)))
        }
        "project" => (target["projectId"].as_str().unwrap_or_default().to_owned(), None),
        _ => (managed_folders::ensure_scratch(state).await.map_err(|error| error["message"].as_str().unwrap_or("Could not open No project.").to_owned())?, None),
    };
    // Each thread without a project has its own folder; one it already has is kept.
    let worktree = match worktree {
        None if managed_folders::is_scratch(state, &project_id) => match thread["worktreePath"].as_str().filter(|path| own == project_id && Path::new(path).is_dir()) {
            Some(path) => Some(path.to_owned()),
            None => managed_folders::folder_for_thread(state, &project_id, thread_id, thread["title"].as_str().unwrap_or_default())?,
        },
        worktree => worktree,
    };
    let project = state.projects.store.project(&project_id).map_err(|error| format!("Project store failed: {error}"))?;
    let root = project.map(|project| project.workspace_root).ok_or("The destination project is unavailable.")?;
    move_one(state, thread, &project_id, worktree.as_deref()).await?;
    Ok(json!({ "projectId": project_id, "cwd": worktree.unwrap_or(root) }))
}

/// `projects.createFromThread`: the folder of a "No project" thread becomes a project, in
/// place, and the other threads in that folder go with it. Run again, it finishes a partial move.
async fn promote(state: &State, thread_id: &str) -> Result<Value, String> {
    let projection = read(state, thread_id)?;
    let thread = &projection["thread"];
    if thread["lineage"]["sideChat"] == true {
        return Err("Side chats cannot change projects.".to_owned());
    }
    let store = &state.projects.store;
    let project_of = |thread: &Value| store.project(thread["projectId"].as_str().unwrap_or_default()).map_err(|error| format!("Project store failed: {error}"));
    let in_scratch = |thread: &Value| managed_folders::is_scratch(state, thread["projectId"].as_str().unwrap_or_default());
    let project = project_of(thread)?;
    if !in_scratch(thread) {
        // An earlier call moved this thread already.
        let root = project.as_ref().map(|project| Path::new(&project.workspace_root));
        if thread["worktreePath"].is_null() && root.is_some_and(|root| managed_folders::is_thread_folder(state, root)) {
            return Ok(json!({ "projectId": thread["projectId"] }));
        }
    }
    let folder = thread["worktreePath"].as_str().filter(|folder| in_scratch(thread) && managed_folders::is_thread_folder(state, Path::new(folder)));
    let folder = folder.ok_or("Only a No project thread with its own folder can become a project.")?;
    let mut moving = Vec::new();
    let (_, active, archived, _) = store.shell().map_err(|error| format!("Thread store failed: {error}"))?;
    for row in active.iter().chain(&archived).filter(|row| row["worktreePath"] == folder && row["lineage"]["sideChat"] != true && in_scratch(row)) {
        let other = read(state, row["id"].as_str().unwrap_or_default())?;
        if has_unfinished_work(&other) {
            return Err(format!("\"{}\" is still working. Finish or stop it first.", row["title"].as_str().unwrap_or_default()));
        }
        moving.push(other);
    }
    let title = thread["title"].as_str().unwrap_or_default();
    let created = managed_folders::bootstrap(state, format!("scratch-promotion-project:{}", new_id()), title, folder, None).await;
    let (project_id, _) = created.map_err(|_| "Could not create the project.".to_owned())?;
    for other in moving {
        let id = other["thread"]["id"].as_str().unwrap_or_default();
        state.threads.snapshots_done(id).await;
        let adopted = state.threads.write(state, id, None, |current| {
            let current = current.filter(|current| current["thread"]["worktreePath"] == folder && !has_unfinished_work(current)).ok_or("The thread's workspace changed. Try again.")?;
            // The project's folder is the thread's, so it works on in the same place.
            Ok(vec![thread_event(current, "thread.metadata-updated", |thread, _| {
                thread["projectId"] = json!(project_id);
                thread["worktreePath"] = Value::Null;
            })])
        });
        adopted.await.map_err(|error| format!("Could not move \"{}\". {error}", other["thread"]["title"].as_str().unwrap_or_default()))?;
    }
    Ok(json!({ "projectId": project_id }))
}

pub async fn command(state: &State, tag: &str, payload: &Value) -> Result<Value, Value> {
    let thread_id = payload["threadId"].as_str().unwrap_or_default();
    match tag {
        "projects.ensureScratch" => managed_folders::ensure_scratch(state).await.map(|project_id| json!({ "projectId": project_id })),
        "projects.createNew" => {
            let scripts = payload["scripts"].as_array().cloned();
            managed_folders::create_named(state, payload["name"].as_str().unwrap_or_default().trim(), scripts).await
        }
        "projects.createFromThread" => promote(state, thread_id).await.map_err(|reason| dispatch_error(reason, None)),
        _ => {
            // Two moves of one thread would each make it a folder.
            let _guard = state.moves.lock().await;
            move_workspace(state, thread_id, &payload["target"]).await.map_err(|reason| dispatch_error(reason, None))
        }
    }
}
