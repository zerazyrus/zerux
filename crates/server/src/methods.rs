//! The RPC methods. Each answers with what this server really has; methods of features not
//! built yet are unknown to it, as the UI expects from an older server.

use std::future::pending;
use std::path::Path;
use std::sync::Arc;

use chrono::Utc;
use serde_json::{Value, json};
use tokio::sync::broadcast;

use zerux_protocol::Exit;

use crate::projects::Mutation;
use crate::{State, assets, attachments, editors, files, force_stop, keybindings, orchestration, preview_themes, providers, scheduled, search, secret_requests, settings, text, thread_find, thread_lookup, thread_search, workspace};
use crate::auth::{PERMISSIONS, SCOPES, Session, iso};
use crate::rpc::Reply;

/// Runs one call to its end; streams send their elements through `reply` and run until the
/// client interrupts them.
pub async fn dispatch(state: Arc<State>, session: Session, tag: &str, payload: Value, reply: &Reply) -> Exit {
    match tag {
        "server.getConfig" => Exit::Success { value: config(&state, false, false).await },
        "subscribeServerConfig" => subscribe_config(&state, &payload, reply).await,
        "server.checkSecretSource" | "secrets.storePasted" | "secrets.answerRequest" | "agentFeedback.answerRequest" => secret_requests::command(&state, tag, &payload).await,
        "server.getHostResources" | "server.getProcessDiagnostics" | "server.getProcessResourceHistory" | "server.signalProcess" => crate::diagnostics::command(&state, tag, &payload).await,
        "agentSessions.scan" | "agentSessions.import" => crate::agent_sessions::command(&state, tag, &payload).await,
        "workspace.taskFolder" | "workspace.addTaskFolderRepository" | "workspace.layoutCommands" | "workspace.approveLayoutCommands" => crate::task_folders::command(&state, tag, &payload).await,
        "workspace.listFolders" | "workspace.scanFolders" => crate::workspace_folders::command(&state, tag, &payload).await,
        "tools.list" | "tools.agentMcpServers" | "mcpGateway.servers" | "mcpGateway.serverIcons" | "mcpGateway.signOut" => crate::tools::command(&state, tag, &payload).await,
        "mcpApps.callTool" | "mcpApps.toolInfo" | "mcpApps.readResource" | "mcpApps.updateModelContext" => crate::mcp_apps::command(&state, tag, &payload).await,
        tag if tag.contains("AcpRegistry") => crate::acp::command(&state, tag, &payload).await,
        "server.probe" => Exit::Success { value: json!({ "serverTime": crate::threads::now() }) },
        "server.getUsageSummary" | "server.refreshUsageRates" => crate::usage::command(&state, tag, &payload).await,
        "server.runStorageCleanup" => crate::storage::run(&state).await,
        "server.getStorageCleanupReport" => crate::storage::subscribe(&state, reply).await,
        tag if tag.starts_with("scheduledTasks.") => scheduled::command(&state, tag, &payload, reply).await,
        "server.getSettings" => Exit::Success { value: Value::Object(state.settings.full()) },
        "server.updateSettings" => {
            let patch = payload["patch"].as_object().cloned().unwrap_or_default();
            match state.settings.update(&patch, &payload["providerInstanceMutation"]) {
                Ok(settings) => Exit::Success { value: Value::Object(settings) },
                Err(error) => Exit::fail(error),
            }
        }
        "server.upsertKeybinding" | "server.removeKeybinding" => {
            let result = if tag == "server.upsertKeybinding" {
                state.keybindings.upsert(&payload).await
            } else {
                state.keybindings.remove(&payload).await
            };
            let overrides = payload.as_object().is_some_and(|p| p.get("overridesOnly") == Some(&Value::Bool(true)) && keybindings::digest_matches(p));
            match result {
                Ok(resolved) => Exit::Success { value: resolved.wire(overrides) },
                Err(error) => Exit::fail(error),
            }
        }
        "subscribeVcsStatus" => state.vcs.subscribe_status(&state, &payload, reply).await,
        "subscribeVcsBranch" => state.vcs.subscribe_branch(&state, &payload, reply).await,
        "vcs.refreshStatus" => state.vcs.refresh_status(&state, &payload).await,
        "vcs.refreshBranch" | "vcs.listRefs" | "vcs.switchRef" | "vcs.createRef" | "vcs.pull" | "vcs.init" | "vcs.createWorktree" | "vcs.removeWorktree" => {
            state.vcs.command(&state, tag, &payload).await
        }
        "git.runStackedAction" => crate::vcs::actions::run(&state, payload, reply).await,
        "git.resolvePullRequest" | "git.preparePullRequestThread" => crate::vcs::pulls::command(&state, tag, &payload).await,
        "server.discoverSourceControl" => Exit::Success { value: crate::vcs::host::discover(&state).await },
        "review.getDiffPreview" | "review.getBranchCommits" | "review.getDiffFileContents" => crate::vcs::review::command(tag, &payload).await,
        "orchestration.getTurnDiff" | "orchestration.getFullThreadDiff" => crate::vcs::checkpoints::turn_diff(&state, tag, &payload).await,
        "attachments.createUploadUrl" | "attachments.delete" | "assets.persistChatAttachments" => attachments::command(state, tag, payload).await,
        "assets.createUrl" => assets::create_url(state, payload).await,
        "terminal.open" => state.terminals.open(&payload).await,
        "terminal.attach" => state.terminals.attach(&payload, true, reply).await,
        "terminal.observe" => state.terminals.attach(&payload, false, reply).await,
        "terminal.write" => state.terminals.write(&payload).await,
        "terminal.resize" => state.terminals.resize(&payload),
        "terminal.clear" => state.terminals.clear(&payload),
        "terminal.close" => state.terminals.close(&payload),
        "subscribeTerminalMetadata" => state.terminals.subscribe_metadata(reply).await,
        "shell.openInEditor" => {
            let input = match serde_json::from_value::<editors::OpenInput>(payload) {
                Ok(input) => input,
                Err(error) => return Exit::die(format!("Invalid {tag} payload: {error}")),
            };
            match tokio::task::spawn_blocking(move || editors::open_in_editor(&input)).await {
                Ok(Ok(())) => Exit::Success { value: Value::Null },
                Ok(Err(error)) => Exit::fail(error),
                Err(error) => Exit::die(format!("{tag} failed: {error}")),
            }
        }
        "subscribeServerLifecycle" => {
            let welcome = json!({
                "environment": state.environment.descriptor(),
                "cwd": path_text(&state.options.cwd),
                "projectName": state.options.cwd.file_name().map(|n| n.to_string_lossy()).unwrap_or_default(),
            });
            reply.chunk(vec![json!({ "version": 1, "sequence": 1, "type": "welcome", "payload": welcome })]).await;
            pending().await
        }
        "orchestration.subscribeShell" => subscribe_shell(&state, &payload, reply).await,
        "orchestration.subscribeThread" => subscribe_thread(&state, &payload, reply).await,
        "orchestration.launchThread" => answer(orchestration::launch_thread(Arc::clone(&state), payload).await),
        "orchestration.dispatchCommand" => answer(orchestration::dispatch_command(Arc::clone(&state), payload).await),
        "orchestration.getThreadProjection" => {
            let thread_id = payload["threadId"].as_str().unwrap_or_default();
            match state.projects.store.thread(thread_id) {
                Ok(Some((projection, _))) => Exit::Success { value: projection },
                Ok(None) => Exit::fail(projection_error(thread_id, "Thread was not found.")),
                Err(error) => Exit::fail(projection_error(thread_id, &format!("Thread store failed: {error}"))),
            }
        }
        "orchestration.getThreadFamily" | "orchestration.getOlderSettledThreads" | "orchestration.getThreadTitles" | "orchestration.getThreadLinkMetadata"
        | "orchestration.getWorktreeThreadIds" | "orchestration.getArchivedShellSnapshot" | "orchestration.getTurnItem" => thread_lookup::command(state, tag, payload).await,
        "orchestration.searchThreads" => thread_search::command(state, payload).await,
        "orchestration.searchThread" | "orchestration.searchThreadStream" => thread_find::command(state, tag, payload, reply).await,
        "orchestration.forceStopThread" => answer(force_stop::run(&state, &payload).await),
        "subscribeHtmlPreviewTheme" => preview_themes::subscribe(&state, &payload, reply).await,
        "orchestration.subscribePromptSuggestion" => crate::suggestions::subscribe(&state, &payload, reply).await,
        "orchestration.subscribeCommandOutput" => crate::command_output::subscribe(&state, &payload, reply).await,
        "orchestration.getNativeChildWork" | "orchestration.getWorkflowScript" | "orchestration.stopWorkflow" => crate::child_work::command(&state, tag, &payload).await,
        "projects.mutate" => match serde_json::from_value::<Mutation>(payload.clone()) {
            Ok(mutation) => {
                if let Mutation::Delete { project_id, .. } = &mutation {
                    if let Err(error) = delete_project_threads(&state, project_id, &payload).await {
                        return Exit::fail(error);
                    }
                }
                let deleted = if let Mutation::Delete { project_id, .. } = &mutation { Some(project_id.clone()) } else { None };
                match state.projects.mutate(mutation, &state.options.cwd).await {
                    Ok(value) => {
                        if let Some(project_id) = deleted {
                            crate::clones::discard(&state, &project_id).await;
                        }
                        Exit::Success { value }
                    }
                    Err(error) => Exit::fail(error),
                }
            }
            Err(error) => Exit::die(format!("Invalid projects.mutate payload: {error}")),
        },
        "filesystem.browse" => match serde_json::from_value::<files::BrowseInput>(payload) {
            Ok(input) => match files::browse(&input, &state.options.cwd) {
                Ok(value) => Exit::Success { value },
                Err(error) => Exit::fail(error),
            },
            Err(error) => Exit::die(format!("Invalid filesystem.browse payload: {error}")),
        },
        "projects.listEntries" => blocking::<workspace::ListInput, _>(tag, payload, move |input| workspace::list_entries(&input, &state.options.cwd)).await,
        "projects.readFile" => {
            blocking::<workspace::ReadInput, _>(tag, payload, move |input| workspace::read_file(&input, &state.options.cwd, &state.options.data_dir)).await
        }
        "projects.writeFile" => {
            let known = match state.projects.folders() {
                Ok(folders) => workspace::real_roots(folders),
                Err(error) => return Exit::die(format!("Project store failed: {error}")),
            };
            blocking::<workspace::WriteInput, _>(tag, payload, move |input| workspace::write_file(&input, &state.options.cwd, &known)).await
        }
        "projects.listIgnoredFiles" => {
            blocking::<workspace::IgnoredInput, _>(tag, payload, move |input| workspace::list_ignored_files(&input, &state.options.cwd)).await
        }
        "projects.searchEntries" => blocking::<search::EntriesInput, _>(tag, payload, move |input| search::search_entries(&input, &state.options.cwd)).await,
        "projects.searchContents" => {
            blocking::<search::ContentsInput, _>(tag, payload, move |input| search::search_contents(&input, &state.options.cwd)).await
        }
        "filesystem.getMetadata" => {
            let paths: Vec<String> = serde_json::from_value(payload["paths"].clone()).unwrap_or_default();
            Exit::Success { value: files::metadata(&paths, &state.options.data_dir) }
        }
        "subscribeProjectClones" => crate::clones::subscribe(&state, reply).await,
        "projectClone.start" | "projectClone.cancel" | "projectClone.retry" => crate::clones::command(&state, tag, payload).await,
        "subscribeWorktreeSetup" => crate::worktree_setup::subscribe(&state, &payload, reply).await,
        "worktreeSetup.cancel" => crate::worktree_setup::cancel(&state, &payload),
        "projects.ensureScratch" | "projects.createNew" | "projects.createFromThread" | "threads.moveWorkspace" => answer(crate::thread_workspace::command(&state, tag, &payload).await),
        "subscribeAuthAccess" => {
            let current = json!({
                "sessionId": session.id,
                "subject": "one-time-token",
                "scopes": SCOPES,
                "permissions": PERMISSIONS,
                "method": "browser-session-cookie",
                "client": { "label": "Zerux", "deviceType": "desktop" },
                "issuedAt": iso(session.issued_at),
                "expiresAt": iso(session.expires_at),
                "lastConnectedAt": iso(Utc::now()),
                "connected": true,
                "current": true,
            });
            let access = json!({ "pairingLinks": [], "clientSessions": [current] });
            reply.chunk(vec![json!({ "version": 1, "revision": 1, "type": "snapshot", "payload": access })]).await;
            pending().await
        }
        "server.refreshProviders" | "server.getProviderRuntimeModeLimits" | "server.updateProvider" | "server.getNpmRelease" | "server.reportClientActivity" => {
            providers::command(&state, tag, &payload, reply).await
        }
        "server.listTextGeneratorModels" => text::generators::list_models(&state, &payload).await,
        _ if tag.starts_with("sourceControl.") => crate::vcs::repositories::command(&state, tag, &payload).await,
        _ if tag.starts_with("provider.") => providers::command(&state, tag, &payload, reply).await,
        "preview.open" | "preview.list" | "preview.close" | "preview.reportStatus" | "preview.resize" | "preview.adjust" => state.previews.command(tag, &payload),
        "subscribePreviewEvents" => state.previews.subscribe(reply).await,
        "subscribeDiscoveredLocalServers" => state.local_servers.subscribe(&state, &payload, reply).await,
        "preview.stopLocalServer" => state.local_servers.stop(&state, &payload).await,
        // A report from the UI that Zerux has no use for yet.
        "preview.reportProfiles" => Exit::Success { value: Value::Null },
        // Effect's own answer to a method the server lacks.
        _ => Exit::die(format!("Unknown request tag: {tag}")),
    }
}

fn answer(result: Result<Value, Value>) -> Exit {
    match result {
        Ok(value) => Exit::Success { value },
        Err(error) => Exit::fail(error),
    }
}

fn projection_error(thread_id: &str, message: &str) -> Value {
    json!({ "_tag": "OrchestrationV2GetThreadProjectionError", "threadId": thread_id, "message": message })
}

/// A project with threads is deleted only when the UI forces it, which deletes its threads first.
async fn delete_project_threads(state: &State, project_id: &str, payload: &Value) -> Result<(), Value> {
    let failed = |message: String| {
        json!({ "_tag": "ProjectMutationError", "commandId": payload["commandId"], "message": "Failed to mutate project.", "cause": { "_tag": "ProjectOperationError", "message": message } })
    };
    let ids = state.projects.store.project_threads(project_id).map_err(|e| failed(format!("Project store failed: {e}")))?;
    if ids.is_empty() {
        return Ok(());
    }
    if payload["force"] != true {
        let message = "The project still has threads.";
        return Err(json!({
            "_tag": "ProjectMutationError",
            "commandId": payload["commandId"],
            "message": message,
            "cause": { "_tag": "ProjectNotEmptyError", "projectId": project_id, "message": message },
        }));
    }
    for thread_id in ids {
        orchestration::stop_agents(state, &thread_id);
        state.threads.write(state, &thread_id, None, |current| orchestration::plan_delete(current, &thread_id, false)).await.map_err(failed)?;
    }
    Ok(())
}

/// The thread stream: the thread's snapshot, or with `afterSequence` the events the client
/// missed, then each new event.
async fn subscribe_thread(state: &State, payload: &Value, reply: &Reply) -> Exit {
    let thread_id = payload["threadId"].as_str().unwrap_or_default();
    // Subscribed before reading, so no event falls between the read and the stream.
    let mut changes = state.threads.changes.subscribe();
    let send_snapshot = || async {
        match state.projects.store.thread(thread_id) {
            Ok(Some((projection, sequence))) => {
                reply.chunk(vec![json!({ "kind": "snapshot", "snapshotSequence": sequence, "projection": projection })]).await;
                Ok(sequence)
            }
            Ok(None) => Err(Exit::fail(projection_error(thread_id, "Thread was not found."))),
            Err(error) => Err(Exit::die(format!("Thread store failed: {error}"))),
        }
    };
    let mut cursor = match payload["afterSequence"].as_u64() {
        Some(after) => match state.projects.store.thread_events(thread_id, after) {
            Ok((events, sequence)) => {
                let items: Vec<Value> = events.into_iter().map(|(sequence, event)| json!({ "kind": "event", "sequence": sequence, "event": event })).collect();
                if !items.is_empty() {
                    reply.chunk(items).await;
                }
                sequence
            }
            Err(error) => return Exit::die(format!("Thread store failed: {error}")),
        },
        None => match send_snapshot().await {
            Ok(sequence) => sequence,
            Err(exit) => return exit,
        },
    };
    if payload["requestCompletionMarker"] == true {
        reply.chunk(vec![json!({ "kind": "synchronized" })]).await;
    }
    loop {
        match changes.recv().await {
            Ok(change) if change.thread_id == thread_id && change.sequence > cursor => {
                cursor = change.sequence;
                reply.chunk(vec![json!({ "kind": "event", "sequence": change.sequence, "event": change.event })]).await;
            }
            Ok(_) => {}
            Err(broadcast::error::RecvError::Lagged(_)) => match send_snapshot().await {
                Ok(sequence) => cursor = sequence,
                Err(exit) => return exit,
            },
            Err(broadcast::error::RecvError::Closed) => return pending().await,
        }
    }
}

/// Decodes the payload and runs `work` off the async threads: file and search work blocks.
async fn blocking<I, F>(tag: &str, payload: Value, work: F) -> Exit
where
    I: serde::de::DeserializeOwned + Send + 'static,
    F: FnOnce(I) -> Result<Value, Value> + Send + 'static,
{
    let input = match serde_json::from_value::<I>(payload) {
        Ok(input) => input,
        Err(error) => return Exit::die(format!("Invalid {tag} payload: {error}")),
    };
    match tokio::task::spawn_blocking(move || work(input)).await {
        Ok(Ok(value)) => Exit::Success { value },
        Ok(Err(error)) => Exit::fail(error),
        Err(error) => Exit::die(format!("{tag} failed: {error}")),
    }
}

/// Projects and threads in the full shell form (Zerux never asks the UI's codec for the
/// compact one), and the sequence it is current through.
pub fn shell_snapshot(state: &State) -> rusqlite::Result<(Value, u64)> {
    let (projects, threads, archived, sequence) = state.projects.store.shell()?;
    let projects: Vec<Value> = projects.iter().map(crate::store::Project::shell).collect();
    let snapshot = json!({
        "schemaVersion": 2,
        "snapshotSequence": sequence,
        "projects": projects,
        "threads": threads,
        "archivedThreads": archived,
        "olderSettled": { "before": iso(Utc::now()), "asOfSequence": sequence, "counts": [] },
    });
    Ok((snapshot, sequence))
}

/// The shell stream: a snapshot (or nothing, when the client is already current), then each
/// change after it. Past changes are not kept, so a client that is behind gets a new snapshot,
/// or is told to load one over HTTP when it said it can.
async fn subscribe_shell(state: &State, payload: &Value, reply: &Reply) -> Exit {
    // Subscribed before reading, so no change falls between the snapshot and the stream.
    let mut changes = state.projects.changes.subscribe();
    let after = payload["afterSequence"].as_u64().unwrap_or(0);
    let mut cursor = match send_snapshot(state, reply, Some(after), payload["httpSnapshotFallback"] == true).await {
        Ok(Some(cursor)) => cursor,
        Ok(None) => return Exit::Success { value: Value::Null },
        Err(exit) => return exit,
    };
    loop {
        match changes.recv().await {
            Ok(change) if change.sequence > cursor => {
                cursor = change.sequence;
                reply.chunk(vec![change.item]).await;
            }
            Ok(_) => {}
            Err(broadcast::error::RecvError::Lagged(_)) => match send_snapshot(state, reply, None, false).await {
                Ok(Some(next)) => cursor = next,
                Ok(None) => unreachable!("a fresh snapshot always has a cursor"),
                Err(exit) => return exit,
            },
            Err(broadcast::error::RecvError::Closed) => return pending().await,
        }
    }
}

/// Sends what brings the client to the current sequence and returns it; None when the client
/// must load the HTTP snapshot and subscribe again.
async fn send_snapshot(state: &State, reply: &Reply, after: Option<u64>, http_fallback: bool) -> Result<Option<u64>, Exit> {
    let (snapshot, sequence) = shell_snapshot(state).map_err(|error| Exit::die(format!("Shell snapshot failed: {error}")))?;
    match after {
        Some(after) if after > 0 && after == sequence => {}
        Some(after) if after > 0 && http_fallback => {
            reply.chunk(vec![json!({ "kind": "snapshot-required" })]).await;
            return Ok(None);
        }
        _ => reply.chunk(vec![json!({ "kind": "snapshot", "snapshot": snapshot })]).await,
    }
    reply.chunk(vec![json!({ "kind": "synchronized", "throughSequence": sequence })]).await;
    Ok(Some(sequence))
}

fn path_text(path: &Path) -> String {
    path.to_string_lossy().into_owned()
}

/// The editors found on this machine; the first search may run editors' `--version`, so a slow one
/// leaves the list empty rather than hold up the UI.
async fn available_editors() -> Vec<&'static str> {
    let search = tokio::task::spawn_blocking(editors::available_editors);
    match tokio::time::timeout(std::time::Duration::from_secs(5), search).await {
        Ok(Ok(found)) => found,
        _ => Vec::new(),
    }
}

/// What the UI offers only when the config names it.
const FEATURES: &[&str] = &[
    "shellThreadFamilies",
    "threadLinkMetadata",
    "threadFind",
    "threadFindProgressive",
    "pastedSecretFiles",
];

/// The config snapshot. `sparse` sends settings as changes from the defaults and
/// `overrides_only` sends only the saved shortcuts, for a client that compiled the same defaults.
async fn config(state: &State, sparse: bool, overrides_only: bool) -> Value {
    let data = &state.options.data_dir;
    let home = std::env::var("HOME").unwrap_or_default();
    let editors = available_editors().await;
    let shortcuts = state.keybindings.load().wire(overrides_only);
    let mut config = json!({
        "environment": state.environment.descriptor(),
        "auth": state.auth.descriptor(),
        "cwd": path_text(&state.options.cwd),
        "hostname": state.environment.label,
        "homeDirectory": home,
        "keybindingsConfigPath": path_text(state.keybindings.path()),
        "keybindings": shortcuts["keybindings"],
        "issues": shortcuts["issues"],
        "providers": providers::list(state),
        "availableEditors": editors,
        "remoteOpenTargets": [],
        "directEndpoints": [],
        "observability": {
            "logsDirectoryPath": path_text(&data.join("logs")),
            "localTracingEnabled": false,
            "otlpTracesEnabled": false,
            "otlpMetricsEnabled": false,
            "otlpLogsEnabled": false,
        },
        "scratchWorkspaceRoot": path_text(&data.join("scratch")),
        "newProjectsRoot": path_text(&data.join("projects")),
        "serverTime": iso(Utc::now()),
    });
    for feature in FEATURES {
        config[*feature] = json!(true);
    }
    if editors.contains(&"file-manager") {
        config["shellRevealInFileManager"] = json!(true);
        config["shellRevealInFileManagerKind"] = json!("finder");
    }
    if sparse {
        config["sparseSettings"] = Value::Object((*state.settings.sparse()).clone());
    } else {
        config["settings"] = Value::Object(state.settings.full());
    }
    if overrides_only {
        config["keybindingsOverridesOnly"] = json!(true);
    }
    config
}

/// The config stream: a snapshot, then each change of settings or shortcuts, in the form the
/// client asked for and can read.
async fn subscribe_config(state: &State, payload: &Value, reply: &Reply) -> Exit {
    let sparse = settings::sparse_wanted(payload, "sparseSettings");
    let overrides_only = payload.as_object().is_some_and(keybindings::overrides_only);
    // Subscribed before reading, so no change falls between the snapshot and the stream.
    let mut settings_changes = state.settings.changes.subscribe();
    let mut shortcut_changes = state.keybindings.changes.subscribe();
    let mut provider_changes = state.providers.changes.subscribe();
    let mut source_changes = state.providers.sources.current.subscribe();
    let _window = state.providers.activity.open();
    let mut sent = state.settings.sparse();
    let mut config = config(state, sparse, overrides_only).await;
    config["providers"] = json!(providers::list_for(state, payload));
    let kind = if sparse || overrides_only { "compactSnapshot" } else { "snapshot" };
    reply.chunk(vec![json!({ "version": 1, "type": kind, "config": config })]).await;
    let sources = |sources: &[Value]| json!({ "version": 1, "type": "usageLimitSourcesUpdated", "payload": { "sources": sources } });
    let wants_sources = payload["usageLimitSources"] == true;
    if wants_sources {
        let now = Arc::clone(&source_changes.borrow_and_update());
        reply.chunk(vec![sources(&now)]).await;
    }
    loop {
        tokio::select! {
            change = settings_changes.recv() => match change {
                Ok(next) => {
                    let item = if sparse {
                        json!({ "version": 1, "type": "settingsPatched", "payload": settings::diff(&sent, &next) })
                    } else {
                        json!({ "version": 1, "type": "settingsUpdated", "payload": { "settings": settings::hydrate(&next) } })
                    };
                    sent = next;
                    reply.chunk(vec![item]).await;
                }
                // A missed change: the latest settings say it all.
                Err(broadcast::error::RecvError::Lagged(_)) => {
                    let next = state.settings.sparse();
                    reply.chunk(vec![json!({ "version": 1, "type": "settingsUpdated", "payload": { "settings": settings::hydrate(&next) } })]).await;
                    sent = next;
                }
                Err(broadcast::error::RecvError::Closed) => return pending().await,
            },
            change = provider_changes.recv() => match change {
                Ok(()) | Err(broadcast::error::RecvError::Lagged(_)) => {
                    reply.chunk(vec![json!({ "version": 1, "type": "providerStatuses", "payload": { "providers": providers::list_for(state, payload) } })]).await;
                }
                Err(broadcast::error::RecvError::Closed) => return pending().await,
            },
            Ok(()) = source_changes.changed() => {
                let now = Arc::clone(&source_changes.borrow_and_update());
                if wants_sources {
                    reply.chunk(vec![sources(&now)]).await;
                }
                // A new source can put `/usage-limits` among an agent's commands.
                reply.chunk(vec![json!({ "version": 1, "type": "providerStatuses", "payload": { "providers": providers::list_for(state, payload) } })]).await;
            }
            change = shortcut_changes.recv() => match change {
                Ok(resolved) => {
                    reply.chunk(vec![json!({ "version": 1, "type": "keybindingsUpdated", "payload": resolved.wire(overrides_only) })]).await;
                }
                Err(broadcast::error::RecvError::Lagged(_)) => {
                    let resolved = state.keybindings.load();
                    reply.chunk(vec![json!({ "version": 1, "type": "keybindingsUpdated", "payload": resolved.wire(overrides_only) })]).await;
                }
                Err(broadcast::error::RecvError::Closed) => return pending().await,
            },
        }
    }
}
