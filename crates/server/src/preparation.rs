//! Threads that work in a worktree of their own: the thread and its
//! first message are recorded at once, with the run `preparing`; the worktree is made and the
//! project's setup script run in the background; then the run starts. Stopping it midway removes
//! what was made, and a failed preparation can be tried again.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use serde_json::{Value, json};

use crate::settings::Object;
use crate::store::Project;
use crate::terminal::script::Script;
use crate::text::{branches, setting};
use crate::thread_changes::thread_event;
use crate::threads::{array, event, is_active_run, message_events, new_id, next_ordinal, now, settle_events};
use crate::threads::Message;
use crate::vcs::{self, status::Remotes, worktrees};
use crate::worktree_setup::{self, STAGES};
use crate::{State, orchestration, queue, task_folders};

/// Also how the UI knows the timeline item.
const INPUT: &str = "Preparing workspace";
const FAILURE_CODE: &str = "workspace_preparation_failed";
/// What the UI shows of an error.
const MESSAGE_MAX: usize = 4096;

/// A thread whose workspace is to be made.
pub struct Preparation {
    pub thread_id: String,
    pub project_id: String,
    /// None when the thread starts without a message.
    pub run_id: Option<String>,
    pub strategy: Value,
    /// The worktree an earlier try left, which only its setup is missing from.
    pub reused: Option<PathBuf>,
    /// The first message, which names the branch.
    pub text: String,
    pub attachments: Value,
}

/// What the making has left on disk so far, to be removed when it is given up.
#[derive(Default)]
struct Made {
    folder: Option<PathBuf>,
    branches: Vec<String>,
    /// The thread points at the worktree.
    recorded: bool,
}

/// The events of a first message whose run waits for its workspace.
pub fn message_events_waiting(projection: &Value, message: &Message, strategy: &Value, run_id: &str, at: &str) -> Vec<Value> {
    let mut events = message_events(projection, message, run_id, at);
    if let Some(run) = events.iter_mut().find(|event| event["type"] == "run.created") {
        run["payload"]["status"] = json!("preparing");
        run["payload"]["workspacePreparation"] = strategy.clone();
    }
    let thread_id = projection["thread"]["id"].as_str().unwrap_or_default();
    let item = json!({
        "id": new_id(), "threadId": thread_id, "runId": run_id, "nodeId": null, "providerThreadId": null, "providerTurnId": null,
        "nativeItemRef": null, "parentItemId": null, "ordinal": next_ordinal(projection) + 1, "status": "running", "title": INPUT,
        "startedAt": at, "completedAt": null, "updatedAt": at, "type": "command_execution", "input": INPUT,
    });
    events.push(event("turn-item.updated", thread_id, Some(run_id), item, at));
    events
}

fn item<'a>(projection: &'a Value, run_id: &str) -> Option<&'a Value> {
    array(projection, "turnItems").iter().find(|item| item["runId"] == run_id && item["type"] == "command_execution" && item["input"] == INPUT)
}

fn preparing<'a>(projection: &'a Value, run_id: &str) -> Option<&'a Value> {
    array(projection, "runs").iter().find(|run| run["id"] == run_id && run["status"] == "preparing")
}

/// Whether the thread's worktree was never made: a message would work in the project's folder.
pub fn is_missing(projection: &Value) -> bool {
    let last = crate::threads::latest_run(projection);
    projection["thread"]["worktreePath"].is_null()
        && last.is_some_and(|run| matches!(run["status"].as_str(), Some("failed" | "interrupted")) && run["startedAt"].is_null() && run["workspacePreparation"]["type"] == "worktree")
}

/// Records `plan`'s events while the run still waits for its workspace.
async fn on_run(state: &State, thread_id: &str, run_id: &str, plan: impl FnOnce(&Value, &Value, &str) -> Vec<Value>) -> Result<Option<crate::threads::Written>, String> {
    let mut found = false;
    let written = state.threads.write(state, thread_id, None, |current| {
        let Some((projection, run)) = current.and_then(|projection| Some((projection, preparing(projection, run_id)?))) else { return Ok(Vec::new()) };
        found = true;
        Ok(plan(projection, run, &now()))
    });
    written.await.map(|written| found.then_some(written))
}

fn changed_item(projection: &Value, run_id: &str, at: &str, fields: Value) -> Option<Value> {
    let mut item = item(projection, run_id)?.clone();
    item["updatedAt"] = json!(at);
    for (key, value) in fields.as_object().into_iter().flatten() {
        item[key] = value.clone();
    }
    Some(event("turn-item.updated", projection["thread"]["id"].as_str().unwrap_or_default(), Some(run_id), item, at))
}

async fn progress(state: &State, work: &Preparation, title: &str) {
    let Some(run_id) = &work.run_id else { return };
    let written = on_run(state, &work.thread_id, run_id, |projection, _, at| changed_item(projection, run_id, at, json!({ "title": title })).into_iter().collect());
    if let Err(error) = written.await {
        eprintln!("[launch] {}: {error}", work.thread_id);
    }
}

/// Plans another try of a preparation that failed or was stopped.
pub fn plan_retry(projection: &Value, run_id: &str) -> Result<(Preparation, Vec<Value>), String> {
    let nothing = || format!("Run {run_id} has no workspace preparation to retry.");
    let thread = &projection["thread"];
    let run = array(projection, "runs").iter().find(|run| run["id"] == run_id).ok_or_else(nothing)?;
    let waited = item(projection, run_id).ok_or_else(nothing)?;
    let failure = array(projection, "turnItems").iter().find(|item| item["runId"] == run_id && item["type"] == "error" && item["status"] == "failed" && item["failure"]["code"] == FAILURE_CODE);
    let again = match run["status"].as_str() {
        Some("interrupted") => run["startedAt"].is_null() && waited["status"] == "interrupted",
        Some("failed") => failure.is_some(),
        _ => false,
    };
    if !again || run["workspacePreparation"].is_null() || !thread["archivedAt"].is_null() {
        return Err(nothing());
    }
    if array(projection, "runs").iter().any(is_active_run) {
        return Err("Another run is active on this thread.".to_owned());
    }
    let (thread_id, at) = (thread["id"].as_str().unwrap_or_default(), now());
    let mut events = Vec::new();
    if let Some(failure) = failure {
        let mut failure = failure.clone();
        (failure["status"], failure["updatedAt"]) = (json!("cancelled"), json!(at));
        events.push(event("turn-item.updated", thread_id, Some(run_id), failure, &at));
    }
    let mut waited = waited.clone();
    if let Some(fields) = waited.as_object_mut() {
        fields.remove("output");
        fields.remove("exitCode");
    }
    (waited["status"], waited["title"], waited["completedAt"], waited["updatedAt"]) = (json!("running"), json!(INPUT), Value::Null, json!(at));
    events.push(event("turn-item.updated", thread_id, Some(run_id), waited, &at));
    let mut retried = run.clone();
    (retried["status"], retried["completedAt"]) = (json!("preparing"), Value::Null);
    events.push(event("run.updated", thread_id, Some(run_id), retried, &at));
    // Messages this preparation held back follow the run again.
    if crate::threads::latest_run(projection).is_some_and(|last| last["id"] == run_id) {
        for held in array(projection, "runs").iter().filter(|other| other["status"] == "queued" && other["queueHeld"] == true) {
            let mut held = held.clone();
            held["queueHeld"] = json!(false);
            events.push(event("run.updated", thread_id, held["id"].as_str().map(str::to_owned).as_deref(), held, &at));
        }
    }
    let message = array(projection, "messages").iter().find(|message| message["id"] == run["userMessageId"]).cloned().unwrap_or_default();
    let work = Preparation {
        thread_id: thread_id.to_owned(),
        project_id: thread["projectId"].as_str().unwrap_or_default().to_owned(),
        run_id: Some(run_id.to_owned()),
        strategy: run["workspacePreparation"].clone(),
        reused: thread["worktreePath"].as_str().map(PathBuf::from).filter(|folder| folder.is_dir()),
        text: message["text"].as_str().unwrap_or_default().to_owned(),
        attachments: message["attachments"].clone(),
    };
    Ok((work, events))
}

/// The project's scripts as its settings have them.
pub fn scripts(settings: &Object, project: &Project) -> Value {
    let null = Value::Null;
    let at = |key: &str| settings.get(key).unwrap_or(&null);
    let id = project.project_id.as_str();
    if let Some(own) = at("projectSettingsOverrides")[id].get("defaultProjectScripts") {
        return own.clone();
    }
    if at("projectSettingsFolded") == &json!(true) {
        return at("defaultProjectScripts").clone();
    }
    match at("projectScriptOverrides").get(id) {
        Some(Value::Null) => at("defaultProjectScripts").clone(),
        Some(own) => own.clone(),
        None if project.scripts.as_array().is_some_and(|scripts| !scripts.is_empty()) => project.scripts.clone(),
        None => at("defaultProjectScripts").clone(),
    }
}

fn script_with(state: &State, project: &Project, flag: &str) -> Option<Value> {
    let scripts = scripts(&state.settings.full(), project);
    scripts.as_array()?.iter().find(|script| script[flag] == true).cloned()
}

async fn run_script(state: &State, project: &Project, thread_id: &str, terminal_id: &str, folder: &Path, command: &str, line: &(dyn Fn(&str) + Send + Sync)) -> Result<Option<i64>, String> {
    let folder = folder.to_string_lossy();
    let env = [("ZERUX_PROJECT_ROOT", project.workspace_root.as_str()), ("ZERUX_WORKTREE_PATH", &folder), ("COLORTERM", ""), ("NO_COLOR", "1"), ("FORCE_COLOR", "0")];
    let env = env.into_iter().map(|(key, value)| (key.to_owned(), value.to_owned())).collect();
    state.terminals.run_script(&Script { thread_id, terminal_id, cwd: &folder, env, command }, line).await
}

/// The script the project runs when a thread in a worktree is settled.
pub fn settled(state: &Arc<State>, projection: &Value) {
    let thread = &projection["thread"];
    let (Some(folder), Some(thread_id)) = (thread["worktreePath"].as_str().map(PathBuf::from), thread["id"].as_str().map(str::to_owned)) else { return };
    let Ok(Some(project)) = state.projects.store.project(thread["projectId"].as_str().unwrap_or_default()) else { return };
    let Some(script) = script_with(state, &project, "runOnSettle") else { return };
    let state = Arc::clone(state);
    tokio::spawn(async move {
        let terminal_id = format!("settle-{}-{}", script["id"].as_str().unwrap_or_default(), &new_id()[..8]);
        let ended = run_script(&state, &project, &thread_id, &terminal_id, &folder, script["command"].as_str().unwrap_or_default(), &|_| {}).await;
        // A failed one keeps its terminal, which says why.
        if ended == Ok(Some(0)) {
            state.terminals.close(&json!({ "threadId": thread_id, "terminalId": terminal_id }));
        }
    });
}

fn detail(error: &Value) -> String {
    error["detail"].as_str().or(error["message"].as_str()).unwrap_or("Git could not make the worktree.").to_owned()
}

fn lock(made: &Mutex<Made>) -> std::sync::MutexGuard<'_, Made> {
    made.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// Where the worktree starts and the ref it is compared with.
async fn base(state: &State, work: &Preparation, root: &Path) -> Result<(String, String), String> {
    let (setups, thread_id) = (&state.setups, work.thread_id.as_str());
    let asked = work.strategy["baseRef"].as_str().unwrap_or("HEAD");
    let remote = if work.strategy["startFromOrigin"] == true { worktrees::base_remote(root, asked).await } else { None };
    setups.stage(thread_id, "fetch", if remote.is_some() { "running" } else { "skipped" }, None);
    if let Some((remote, branch)) = &remote {
        let fetched = worktrees::fetch_base(root, remote, branch).await?;
        setups.stage(thread_id, "fetch", "done", None);
        if let Some(found) = fetched {
            return Ok(found);
        }
    }
    // `:/text` searches the commits, which cannot be asked for a commit's type.
    if asked.starts_with(':') || worktrees::has_commit(root, asked).await {
        return Ok((asked.to_owned(), asked.to_owned()));
    }
    // The branch may have been deleted since the UI or a schedule remembered it.
    let remote = match remote {
        Some((remote, _)) => Some(remote),
        None => Remotes::read(root).await.primary().map(|(name, _)| name.clone()),
    };
    let Some(found) = worktrees::fallback_base(root, remote.as_deref()).await else {
        return Err(format!("Base ref \"{asked}\" does not resolve to a commit in {}.", root.display()));
    };
    setups.update(thread_id, |snapshot| snapshot["baseRef"] = json!(found.1));
    Ok(found)
}

/// The thread's folder with a worktree of each repository, for a project that has several.
async fn make_folder(state: &State, work: &Preparation, project: &Project, plan: task_folders::Plan, branch: &str, made: &Mutex<Made>) -> Result<PathBuf, String> {
    let (setups, thread_id) = (&state.setups, work.thread_id.as_str());
    let mut folder = task_folders::claim(state, project, &plan, branch, work.strategy["baseRef"].as_str())?;
    {
        let mut made = lock(made);
        made.folder = Some(folder.project_path.clone());
        made.branches.push(branch.to_owned());
    }
    if plan.is_repository {
        make_worktree(state, work, project, branch, Some(&folder.project_path), made).await?;
    } else {
        progress(state, work, "Preparing worktree").await;
        setups.stage(thread_id, "fetch", "skipped", None);
        setups.update(thread_id, |snapshot| (snapshot["worktreePath"], snapshot["branch"]) = (json!(folder.project_path), json!(branch)));
    }
    setups.stage(thread_id, "checkout", "running", None);
    let from_origin = work.strategy["startFromOrigin"] == true;
    let left_out = task_folders::fill(state, &mut folder, plan, branch, from_origin, &|name| setups.detail(thread_id, "checkout", name)).await?;
    setups.skip_pending(thread_id, "submodules", "none");
    if left_out.is_empty() {
        setups.stage(thread_id, "checkout", "done", None);
    } else {
        setups.stage(thread_id, "checkout", "warning", Some(&format!("{}. Continued without {}.", left_out.join("; "), if left_out.len() == 1 { "it" } else { "them" })));
    }
    Ok(folder.project_path)
}

/// Makes the project's own worktree, at `path` when it is part of a larger folder.
async fn make_worktree(state: &State, work: &Preparation, project: &Project, branch: &str, path: Option<&Path>, made: &Mutex<Made>) -> Result<PathBuf, String> {
    let (setups, thread_id) = (&state.setups, work.thread_id.as_str());
    let root = Path::new(&project.workspace_root);
    progress(state, work, "Preparing worktree").await;
    let (start, compared) = base(state, work, root).await?;
    setups.stage(thread_id, "checkout", "running", None);
    let report = |step: worktrees::Step| match step {
        worktrees::Step::BranchMade => lock(made).branches.push(branch.to_owned()),
        worktrees::Step::Claimed(folder) => lock(made).folder = Some(folder.to_owned()),
        worktrees::Step::Checkout(percent) => setups.percent(thread_id, "checkout", percent),
        worktrees::Step::SubmodulesStarted => {
            setups.stage(thread_id, "checkout", "done", None);
            setups.stage(thread_id, "submodules", "running", None);
        }
        worktrees::Step::SubmodulesOff => setups.stage(thread_id, "submodules", "skipped", Some("disabled in zerux.json")),
        worktrees::Step::Submodule(line) => {
            let path = line.trim().strip_prefix("Submodule path '").and_then(|rest| rest.split_once("': "));
            setups.detail(thread_id, "submodules", path.map_or(line.trim(), |(path, _)| path));
        }
        worktrees::Step::SubmodulesDone(None) => setups.stage(thread_id, "submodules", "done", None),
        worktrees::Step::SubmodulesDone(Some(error)) => setups.stage(thread_id, "submodules", "warning", Some(error)),
    };
    let submodules = setting(&state.settings.full(), Some(&project.project_id), "worktreeSubmodules");
    let request = worktrees::Request { cwd: root, start: &start, branch: Some(branch), base: Some(&compared), path, submodules: submodules.as_str() };
    let folder = worktrees::create(&request, &vcs::worktrees_dir(state), &report).await.map_err(|error| detail(&error))?;
    setups.update(thread_id, |snapshot| (snapshot["worktreePath"], snapshot["branch"]) = (json!(folder), json!(branch)));
    setups.skip_pending(thread_id, "submodules", "none");
    setups.stage(thread_id, "checkout", "done", None);
    Ok(folder)
}

async fn set_workspace(state: &State, thread_id: &str, folder: Option<&Path>, branch: Option<&str>) -> Result<(), String> {
    let written = state.threads.write(state, thread_id, None, |current| {
        let projection = current.filter(|p| p["thread"]["deletedAt"].is_null()).ok_or("The thread was deleted.")?;
        Ok(vec![thread_event(projection, "thread.metadata-updated", |thread, _| (thread["worktreePath"], thread["branch"]) = (json!(folder), json!(branch)))])
    });
    written.await.map(drop)
}

/// Gives the stand-in branch the name the model found.
async fn rename(state: &State, work: &Preparation, folder: &Path, old: &str, named: Result<String, String>, made: &Mutex<Made>) {
    let renamed = match named {
        Ok(name) => match task_folders::find(state, folder) {
            Ok(Some(all)) => task_folders::rename_branch(&all, old, &name).await,
            _ => worktrees::rename_branch(folder, old, &name).await,
        },
        Err(error) => Err(error),
    };
    let result = match renamed {
        Ok(name) => {
            lock(made).branches.push(name.clone());
            state.setups.update(&work.thread_id, |snapshot| snapshot["branch"] = json!(name));
            set_workspace(state, &work.thread_id, Some(folder), Some(&name)).await
        }
        Err(error) => Err(error),
    };
    let (Err(error), Some(run_id)) = (result, &work.run_id) else { return };
    let noted = on_run(state, &work.thread_id, run_id, |projection, _, at| {
        let notice = json!({
            "id": new_id(), "threadId": work.thread_id, "runId": run_id, "nodeId": null, "providerThreadId": null, "providerTurnId": null,
            "nativeItemRef": null, "parentItemId": null, "ordinal": next_ordinal(projection), "status": "completed", "title": "Branch not renamed",
            "startedAt": at, "completedAt": at, "updatedAt": at, "type": "system_notice",
            "message": format!("Could not rename the worktree branch, so it stays {old}. {error}"),
        });
        vec![event("turn-item.updated", &work.thread_id, Some(run_id), notice, at)]
    });
    let _ = noted.await;
}

/// How the setup script went, once it ended.
fn script_ended(state: &State, thread_id: &str, terminal_id: &str, ended: Result<Option<i64>, String>) -> Result<(), String> {
    let said = match &ended {
        Ok(Some(code)) => format!("exited with {code}"),
        Ok(None) => "exited with no exit code".to_owned(),
        Err(error) => error.clone(),
    };
    let ok = ended == Ok(Some(0));
    state.setups.stage(thread_id, "setup-script", if ok { "done" } else { "failed" }, Some(&said));
    if ok {
        state.terminals.close(&json!({ "threadId": thread_id, "terminalId": terminal_id }));
        return Ok(());
    }
    Err(if ended.is_ok() { format!("Setup script {said}.") } else { said })
}

/// Makes the workspace. Returns the setup script that runs on while the agent starts.
async fn prepare(state: &Arc<State>, work: &Preparation, project: &Project, made: &Mutex<Made>) -> Result<Option<tokio::task::JoinHandle<()>>, String> {
    let thread_id = work.thread_id.as_str();
    let folder = match &work.reused {
        Some(folder) => folder.clone(),
        None => {
            let asked = work.strategy["branch"].as_str();
            let stand_in = asked.is_none().then(|| branches::temporary(state, &work.project_id));
            let root = Path::new(&project.workspace_root);
            // Named while the worktree is made, since the agent waits for both.
            let naming = async {
                match stand_in.as_ref().filter(|_| !work.text.trim().is_empty()) {
                    Some(_) => Some(branches::name(state, &work.project_id, root, &work.text, &work.attachments).await),
                    None => None,
                }
            };
            let making = async {
                let plan = task_folders::plan(state, project, &work.strategy["repositories"]).await?;
                let wanted = asked.or(stand_in.as_deref()).unwrap_or_default();
                let branch = if asked.is_some() && plan.is_none() { wanted.to_owned() } else { task_folders::free_branch(plan.as_ref(), root, wanted).await };
                let folder = match plan {
                    Some(plan) => make_folder(state, work, project, plan, &branch, made).await?,
                    None => make_worktree(state, work, project, &branch, None, made).await?,
                };
                set_workspace(state, thread_id, Some(&folder), Some(&branch)).await?;
                lock(made).recorded = true;
                Ok::<_, String>((folder, branch))
            };
            let mut naming = std::pin::pin!(naming);
            let mut making = std::pin::pin!(making);
            let (mut named, mut there) = (None, None);
            // A failed worktree does not wait for its name.
            while named.is_none() || there.is_none() {
                tokio::select! {
                    name = &mut naming, if named.is_none() => named = Some(name),
                    result = &mut making, if there.is_none() => there = Some(result?),
                }
            }
            let (folder, branch) = there.expect("the loop ends with it");
            if let Some(name) = named.flatten() {
                rename(state, work, &folder, &branch, name, made).await;
            }
            folder
        }
    };
    let Some(script) = script_with(state, project, "runOnWorktreeCreate") else {
        state.setups.stage(thread_id, "setup-script", "skipped", None);
        return Ok(None);
    };
    progress(state, work, "Starting setup script").await;
    let terminal_id = format!("setup-{}", script["id"].as_str().unwrap_or_default());
    let command = script["command"].as_str().unwrap_or_default().to_owned();
    state.setups.stage(thread_id, "setup-script", "running", None);
    state.setups.update(thread_id, |snapshot| snapshot["setupScript"] = json!({ "name": script["name"], "command": command, "terminalId": terminal_id }));
    let run = {
        let (state, project, thread_id) = (Arc::clone(state), project.clone(), work.thread_id.clone());
        async move {
            let line = |line: &str| state.setups.line(&thread_id, "setup-script", line);
            let ended = run_script(&state, &project, &thread_id, &terminal_id, &folder, &command, &line).await;
            script_ended(&state, &thread_id, &terminal_id, ended)
        }
    };
    if script["async"] == true {
        return Ok(Some(tokio::spawn(async move { drop(run.await) })));
    }
    run.await.map(|()| None)
}

/// Removes the worktree and its branches, unless another thread works there by now.
async fn discard(state: &State, work: &Preparation, root: &Path, made: Made) {
    let Some(folder) = made.folder else {
        for branch in &made.branches {
            worktrees::delete_branch(root, branch).await;
        }
        return;
    };
    let shell = state.projects.store.shell();
    let is_shared = shell.is_ok_and(|(_, active, archived, _)| {
        active.iter().chain(&archived).any(|row| row["id"] != work.thread_id && row["worktreePath"].as_str().is_some_and(|other| Path::new(other).starts_with(&folder)))
    });
    if is_shared {
        return;
    }
    // Kept on the thread when it cannot be removed, so another try finds it.
    let removed = match task_folders::find(state, &folder) {
        Ok(Some(all)) => task_folders::discard(state, &all, &made.branches).await,
        _ => worktrees::discard(root, &folder).await,
    };
    if let Err(error) = removed {
        return eprintln!("[launch] {}: {error}", work.thread_id);
    }
    for branch in &made.branches {
        worktrees::delete_branch(root, branch).await;
    }
    if made.recorded {
        let _ = set_workspace(state, &work.thread_id, None, None).await;
    }
}

async fn end_run(state: &State, work: &Preparation, failure: Option<&str>) {
    let Some(run_id) = &work.run_id else { return };
    let written = on_run(state, &work.thread_id, run_id, |projection, _, at| {
        let mut events = settle_events(projection, if failure.is_some() { "failed" } else { "interrupted" }, at);
        if let Some(failure) = failure {
            let message: String = failure.chars().take(MESSAGE_MAX).collect();
            for event in events.iter_mut().filter(|event| event["payload"]["input"] == INPUT) {
                let item = &mut event["payload"];
                (item["title"], item["output"], item["exitCode"]) = (json!("Workspace preparation failed"), json!(message), json!(1));
            }
            let error = json!({
                "id": new_id(), "threadId": work.thread_id, "runId": run_id, "nodeId": null, "providerThreadId": null, "providerTurnId": null,
                "nativeItemRef": null, "parentItemId": null, "ordinal": next_ordinal(projection), "status": "failed", "title": "Workspace preparation failed",
                "startedAt": at, "completedAt": at, "updatedAt": at, "type": "error",
                "failure": { "class": "validation_error", "message": message, "code": FAILURE_CODE, "retryable": false },
            });
            // Before the run ends, so it is part of it.
            let last = events.iter().position(|event| event["type"] == "run.updated").unwrap_or(events.len());
            events.insert(last, event("turn-item.updated", &work.thread_id, Some(run_id), error, at));
        }
        // What was queued behind it would work in the project's folder.
        events.extend(queue::hold(projection, at));
        events
    });
    if let Err(error) = written.await {
        eprintln!("[launch] {}: {error}", work.thread_id);
    }
}

/// The workspace is ready: the run goes to its agent.
async fn release_run(state: &Arc<State>, work: &Preparation) -> Result<(), String> {
    let Some(run_id) = &work.run_id else { return Ok(()) };
    let written = on_run(state, &work.thread_id, run_id, |projection, run, at| {
        let ready = json!({ "status": "completed", "title": "Workspace ready", "output": "Workspace preparation completed.", "exitCode": 0, "completedAt": at });
        let mut run = run.clone();
        run["status"] = json!("starting");
        let mut events: Vec<Value> = changed_item(projection, run_id, at, ready).into_iter().collect();
        events.push(event("run.updated", &work.thread_id, Some(run_id), run, at));
        events
    });
    if let Some(written) = written.await? {
        orchestration::start_run(state, &written, &work.thread_id, run_id);
    }
    Ok(())
}

/// Makes the thread's workspace in the background and starts its run there.
pub fn start(state: &Arc<State>, work: Preparation) {
    let Some(cancel) = state.setups.hold(&work.thread_id) else { return };
    let stages = if work.reused.is_some() { &STAGES[3..] } else { &STAGES[..] };
    state.setups.begin(&work.thread_id, work.strategy["branch"].as_str(), work.strategy["baseRef"].as_str(), stages, None);
    let state = Arc::clone(state);
    tokio::spawn(async move {
        let thread_id = work.thread_id.as_str();
        let made = Mutex::new(Made { recorded: work.reused.is_some(), ..Made::default() });
        let project = state.projects.store.project(&work.project_id).ok().flatten().filter(|project| project.deleted_at.is_none());
        let outcome = match &project {
            None => Some(Err("Project no longer exists.".to_owned())),
            Some(project) => tokio::select! {
                biased;
                () = cancel.notified() => None,
                result = prepare(&state, &work, project, &made) => Some(result),
            },
        };
        let outcome = outcome.filter(|result| result.is_err() || state.setups.commit(thread_id));
        let made = made.into_inner().unwrap_or_else(|poisoned| poisoned.into_inner());
        let root = project.map(|project| PathBuf::from(project.workspace_root)).unwrap_or_default();
        match outcome {
            Some(Ok(script)) => {
                state.setups.stage(thread_id, "agent", "running", None);
                let released = release_run(&state, &work).await;
                state.setups.release(thread_id, None);
                if let Err(error) = released {
                    end_run(&state, &work, Some(&error)).await;
                    return worktree_setup::finish(&state, thread_id, "failed", Some(&error));
                }
                state.setups.stage(thread_id, "agent", "done", None);
                if let Some(script) = script {
                    let _ = script.await;
                }
                worktree_setup::finish(&state, thread_id, "done", None);
            }
            Some(Err(error)) => {
                let error = format!("Workspace preparation failed: {error}");
                worktree_setup::finish(&state, thread_id, "failed", Some(&error));
                if !made.recorded {
                    discard(&state, &work, &root, made).await;
                }
                end_run(&state, &work, Some(&error)).await;
                state.setups.release(thread_id, work.run_id.is_none().then_some(error));
            }
            None => {
                worktree_setup::finish(&state, thread_id, "cancelled", None);
                end_run(&state, &work, None).await;
                if let Some(script) = script_with_id(&state, &work) {
                    state.terminals.close(&json!({ "threadId": thread_id, "terminalId": script, "deleteHistory": true }));
                }
                discard(&state, &work, &root, made).await;
                state.setups.release(thread_id, work.run_id.is_none().then(|| "The worktree of this thread was cancelled.".to_owned()));
            }
        }
    });
}

/// The terminal the setup script of the thread runs in.
fn script_with_id(state: &State, work: &Preparation) -> Option<String> {
    let project = state.projects.store.project(&work.project_id).ok().flatten()?;
    let script = script_with(state, &project, "runOnWorktreeCreate")?;
    Some(format!("setup-{}", script["id"].as_str().unwrap_or_default()))
}
