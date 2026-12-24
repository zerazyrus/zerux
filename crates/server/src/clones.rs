//! Projects being cloned: the project exists at once on an empty
//! folder while git fills it, every UI follows the progress, and a failed or cancelled clone can
//! be tried again. Clones are only known while the server runs.

use std::path::Path;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use serde_json::{Value, json};
use tokio::sync::{Notify, watch};
use tokio::task::JoinHandle;
use zerux_protocol::Exit;

use crate::State;
use crate::paths;
use crate::projects::Mutation;
use crate::rpc::Reply;
use crate::threads::now;
use crate::vcs::repositories::{self, Prepared, Progress};

/// A finished clone stays listed this long, so every UI sees it end.
const DONE_RETENTION: Duration = Duration::from_secs(30);
const DETAIL_MAX: usize = 200;
const ERROR_MAX: usize = 1000;

struct Tracked {
    snapshot: Value,
    prepared: Prepared,
    /// The folder below the repository's own that the project opens at.
    subdirectory: Option<String>,
    work: Option<Work>,
}

struct Work {
    cancel: Arc<Notify>,
    task: JoinHandle<()>,
}

impl Tracked {
    fn is(&self, project_id: &str) -> bool {
        self.snapshot["projectId"] == project_id
    }

    fn phase(&self) -> &str {
        self.snapshot["phase"].as_str().unwrap_or_default()
    }
}

#[derive(Default)]
struct List {
    clones: Vec<Tracked>,
    sequence: u64,
}

pub struct Clones {
    list: Mutex<List>,
    /// What the UI is shown: every clone's snapshot.
    shown: watch::Sender<Vec<Value>>,
    /// One start, cancel or retry at a time, so none meets another's half-removed folder.
    lock: tokio::sync::Mutex<()>,
}

impl Default for Clones {
    fn default() -> Clones {
        Clones { list: Mutex::default(), shown: watch::Sender::new(Vec::new()), lock: tokio::sync::Mutex::default() }
    }
}

/// `text` cut to `max` UTF-16 units, as the contract counts them, ending in `…` when cut.
pub fn clamp(text: &str, max: usize) -> String {
    if text.encode_utf16().count() <= max {
        return text.to_owned();
    }
    let mut left = max - 1;
    let mut cut: String = text.chars().take_while(|c| left.checked_sub(c.len_utf16()).map(|rest| left = rest).is_some()).collect();
    cut.push('…');
    cut
}

impl Clones {
    fn list(&self) -> MutexGuard<'_, List> {
        self.list.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    fn publish(&self, list: &List) {
        self.shown.send_replace(list.clones.iter().map(|tracked| tracked.snapshot.clone()).collect());
    }

    /// Changes one clone's snapshot and shows it.
    fn update(&self, project_id: &str, fields: Value) {
        let mut list = self.list();
        list.sequence += 1;
        let sequence = list.sequence;
        let Some(tracked) = list.clones.iter_mut().find(|tracked| tracked.is(project_id)) else { return };
        for (key, value) in fields.as_object().into_iter().flatten() {
            tracked.snapshot[key] = value.clone();
        }
        tracked.snapshot["sequence"] = json!(sequence);
        self.publish(&list);
    }

    fn phase(&self, project_id: &str) -> Option<String> {
        self.list().clones.iter().find(|tracked| tracked.is(project_id)).map(|tracked| tracked.phase().to_owned())
    }

    fn remove(&self, project_id: &str) {
        let mut list = self.list();
        list.clones.retain(|tracked| !tracked.is(project_id));
        self.publish(&list);
    }

    /// Why a thread cannot start in the project yet: its folder is still empty.
    pub fn blocks(&self, project_id: &str) -> Option<&'static str> {
        match self.phase(project_id)?.as_str() {
            "done" => None,
            "running" => Some("The repository is still being cloned."),
            _ => Some("The repository was not cloned. Retry the clone first."),
        }
    }

    fn report(&self, project_id: &str, progress: Progress) {
        self.update(project_id, match progress {
            Progress::Stalled => json!({ "stalled": true }),
            Progress::At { stage, percent, detail } => {
                json!({ "stage": stage, "percent": percent, "detail": detail.map(|detail| clamp(&detail, DETAIL_MAX)), "stalled": false })
            }
        });
    }

    fn finish(&self, project_id: &str, phase: &str, error: Option<&str>) {
        let mut fields = json!({ "phase": phase, "endedAt": now(), "stalled": false, "error": error.map(|error| clamp(error, ERROR_MAX)) });
        if phase == "done" {
            fields["percent"] = json!(100);
        }
        self.update(project_id, fields);
    }
}

/// Starts git for the clone the list holds.
fn launch(state: &Arc<State>, project_id: &str) {
    let mut list = state.clones.list();
    let Some(tracked) = list.clones.iter_mut().find(|tracked| tracked.is(project_id)) else { return };
    let cancel = Arc::new(Notify::new());
    let task = run(Arc::clone(state), project_id.to_owned(), tracked.prepared.clone(), tracked.subdirectory.clone(), Arc::clone(&cancel));
    tracked.work = Some(Work { cancel, task: tokio::spawn(task) });
}

async fn run(state: Arc<State>, project_id: String, prepared: Prepared, subdirectory: Option<String>, cancel: Arc<Notify>) {
    let clones = &state.clones;
    let report = |progress| clones.report(&project_id, progress);
    let result = tokio::select! {
        result = repositories::clone(&prepared, &report) => result,
        () = cancel.notified() => return clones.finish(&project_id, "cancelled", None),
    };
    match result {
        Err(failure) => clones.finish(&project_id, "failed", Some(&failure.detail)),
        Ok(remote_url) => {
            // The project's folder is settled before "done" is shown; a Cancel now comes too late.
            settle_project(&state, &project_id, &prepared.destination, subdirectory.as_deref()).await;
            clones.update(&project_id, json!({ "remoteUrl": remote_url }));
            clones.finish(&project_id, "done", None);
            let state = Arc::clone(&state);
            tokio::spawn(async move {
                tokio::time::sleep(DONE_RETENTION).await;
                if state.clones.phase(&project_id).as_deref() == Some("done") {
                    state.clones.remove(&project_id);
                }
            });
        }
    }
}

/// Opens the project at the subfolder asked for, when the repository has it, and tells the UI
/// that the folder is a repository now.
async fn settle_project(state: &State, project_id: &str, root: &Path, subdirectory: Option<&str>) {
    let nested = subdirectory.map(|below| paths::resolve(root, Path::new(below))).filter(|nested| nested.starts_with(root) && nested.is_dir());
    let folder = paths::text(&nested.unwrap_or_else(|| root.to_owned()));
    let update = json!({ "type": "project.update", "commandId": format!("project-clone-done:{project_id}:{}", now()), "projectId": project_id, "workspaceRoot": folder });
    let updated = match serde_json::from_value::<Mutation>(update) {
        Ok(update) => state.projects.mutate(update, &state.options.cwd).await,
        Err(error) => return eprintln!("[clone] {project_id}: {error}"),
    };
    if let Err(error) = updated {
        eprintln!("[clone] {project_id}: {error}");
    }
    state.vcs.changed(&folder).await;
}

fn dispatch_error(message: &str, cause: Value) -> Value {
    json!({ "_tag": "OrchestrationDispatchCommandError", "message": message, "cause": cause })
}

async fn start(state: &Arc<State>, input: &Value) -> Result<Value, Value> {
    let clones = &state.clones;
    let _guard = clones.lock.lock().await;
    let prepared = repositories::prepare_clone(state, input).await.map_err(|failure| failure.wire())?;
    let project_id = input["projectId"].as_str().unwrap_or_default().to_owned();
    let destination = paths::text(&prepared.destination);
    let repository = prepared.repository.as_ref().map(repositories::Repository::wire);
    let snapshot = |project_id: &str, sequence: u64| {
        json!({
            "projectId": project_id, "remoteUrl": prepared.remote_url(), "destinationPath": destination, "repository": repository, "phase": "running",
            "stage": "connecting", "percent": null, "detail": null, "stalled": false, "error": null, "startedAt": now(), "endedAt": null, "sequence": sequence,
        })
    };
    let busy = || prepared.failure("A clone into this destination is already in progress.").wire();
    let claim = |project_id: &str| {
        let mut list = clones.list();
        let overlaps = |tracked: &Tracked| tracked.is(project_id) || tracked.snapshot["destinationPath"] == destination.as_str();
        if list.clones.iter().any(|tracked| overlaps(tracked) && tracked.phase() == "running") {
            return Err(busy());
        }
        // Only a running clone owns its folder; a failed one left nothing behind.
        list.clones.retain(|tracked| !overlaps(tracked));
        list.sequence += 1;
        let snapshot = snapshot(project_id, list.sequence);
        let subdirectory = input["subdirectory"].as_str().map(str::to_owned);
        list.clones.push(Tracked { snapshot, prepared: prepared.clone(), subdirectory, work: None });
        Ok(())
    };
    // Listed before the project exists, so no thread starts in the empty folder.
    claim(&project_id)?;
    let created = state.projects.mutate(
        Mutation::Create {
            command_id: format!("project-clone-create:{project_id}"),
            project_id: project_id.clone(),
            title: input["title"].as_str().unwrap_or_default().to_owned(),
            workspace_root: destination.clone(),
            create_workspace_root_if_missing: true,
            default_model_selection: Value::Null,
            scripts: None,
            tracked_folders: None,
        },
        &state.options.cwd,
    );
    let project_id = match created.await {
        Ok(_) => project_id,
        Err(error) => {
            clones.list().clones.retain(|tracked| !tracked.is(&project_id));
            // A failed clone's project still owns its empty folder after a restart forgot the clone.
            let Some(owner) = error["cause"]["conflictingProjectId"].as_str() else {
                return Err(dispatch_error("Failed to create clone project.", error));
            };
            claim(owner)?;
            owner.to_owned()
        }
    };
    clones.publish(&clones.list());
    launch(state, &project_id);
    Ok(json!({ "projectId": project_id, "cwd": destination, "remoteUrl": prepared.remote_url(), "repository": repository }))
}

/// Stops a running clone and waits until git is gone. False when the clone finished first.
async fn stop(clones: &Clones, project_id: &str) -> bool {
    let work = clones.list().clones.iter_mut().find(|tracked| tracked.is(project_id)).and_then(|tracked| tracked.work.take());
    if let Some(Work { cancel, task }) = work {
        cancel.notify_one();
        let _ = task.await;
    }
    clones.phase(project_id).as_deref() != Some("done")
}

fn destination(clones: &Clones, project_id: &str) -> Option<std::path::PathBuf> {
    clones.list().clones.iter().find(|tracked| tracked.is(project_id)).map(|tracked| tracked.prepared.destination.clone())
}

async fn cancel(state: &State, project_id: &str) -> bool {
    let clones = &state.clones;
    let _guard = clones.lock.lock().await;
    if clones.phase(project_id).as_deref() != Some("running") {
        return false;
    }
    if stop(clones, project_id).await
        && let Some(folder) = destination(clones, project_id)
        && let Err(failure) = repositories::discard_clone(&folder).await
    {
        eprintln!("[clone] {project_id}: {}", failure.detail);
    }
    true
}

async fn retry(state: &Arc<State>, project_id: &str) -> Result<bool, Value> {
    let clones = &state.clones;
    let _guard = clones.lock.lock().await;
    if !matches!(clones.phase(project_id).as_deref(), Some("failed" | "cancelled")) {
        return Ok(false);
    }
    let Some(folder) = destination(clones, project_id) else { return Ok(false) };
    repositories::discard_clone(&folder).await.map_err(|failure| failure.wire())?;
    clones.update(project_id, json!({
        "phase": "running", "stage": "connecting", "percent": null, "detail": null, "stalled": false, "error": null, "startedAt": now(), "endedAt": null,
    }));
    launch(state, project_id);
    Ok(true)
}

/// The project was deleted: its unfinished clone goes with it.
pub async fn discard(state: &State, project_id: &str) {
    let clones = &state.clones;
    if clones.phase(project_id).is_none() {
        return;
    }
    let _guard = clones.lock.lock().await;
    if stop(clones, project_id).await
        && let Some(folder) = destination(clones, project_id)
        && let Err(failure) = repositories::discard_clone(&folder).await
    {
        eprintln!("[clone] {project_id}: {}", failure.detail);
    }
    clones.remove(project_id);
}

pub async fn subscribe(state: &State, reply: &Reply) -> Exit {
    let mut shown = state.clones.shown.subscribe();
    loop {
        let list = shown.borrow_and_update().clone();
        reply.chunk(vec![Value::Array(list)]).await;
        if shown.changed().await.is_err() {
            return std::future::pending().await;
        }
    }
}

pub async fn command(state: &Arc<State>, tag: &str, payload: Value) -> Exit {
    let (state, tag) = (Arc::clone(state), tag.to_owned());
    // A UI that goes away must not leave a clone half started or half removed.
    let work = tokio::spawn(async move {
        let project_id = payload["projectId"].as_str().unwrap_or_default();
        match tag.as_str() {
            "projectClone.start" => start(&state, &payload).await,
            "projectClone.cancel" => Ok(json!({ "applied": cancel(&state, project_id).await })),
            _ => retry(&state, project_id).await.map(|applied| json!({ "applied": applied })),
        }
    });
    match work.await {
        Ok(Ok(value)) => Exit::Success { value },
        Ok(Err(error)) => Exit::fail(error),
        Err(error) => Exit::die(format!("Cloning failed: {error}")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn long_text_is_cut_to_the_contract() {
        assert_eq!(clamp("abc", 3), "abc");
        assert_eq!(clamp("abcd", 3), "ab…");
        // An emoji takes two units and is not cut in half.
        assert_eq!(clamp("a😀bc", 3), "a…");
    }
}
