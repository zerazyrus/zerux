//! `checkpoint.rollback`: goes back to before a message. The agent's conversation loses the
//! turns from that message on, the folder goes back to how the first of them found it (when
//! asked to, and only in a worktree no other thread works in), and their runs are marked
//! `rolled_back`, which hides them.
//!
//! The command is checked and accepted at once; the work runs in the thread's snapshot queue,
//! so it never overlaps a snapshot of the same folder. Its outcome is in the thread's record.

use std::path::{Path, PathBuf};

use serde_json::{Map, Value, json};

use crate::threads::{event, is_active_run, now};
use crate::vcs::checkpoints::{self, end_ref, records, start_ref};
use crate::{State, acp, agent, claude, codex, instances};

const SHARED: &str = "File restore requires an isolated worktree. This workspace may contain changes from another thread. Rewind the conversation without restoring files instead.";

#[derive(Clone)]
pub struct Request {
    pub command_id: String,
    pub thread_id: String,
    scope_id: String,
    checkpoint_id: String,
    restore_files: bool,
}

impl Request {
    pub fn new(command: &Map<String, Value>) -> Request {
        let text = |key: &str| command.get(key).and_then(Value::as_str).unwrap_or_default().to_owned();
        Request {
            command_id: text("commandId"),
            thread_id: text("threadId"),
            scope_id: text("scopeId"),
            checkpoint_id: text("checkpointId"),
            restore_files: command.get("restoreFiles") != Some(&json!(false)),
        }
    }
}

/// Where a request goes back to, in the thread as it now is.
struct Target<'a> {
    provider_thread: &'a Value,
    /// The last run that stays; 0 goes back to the thread's start.
    ordinal: u64,
    /// The turn of that run, as the agent knows it.
    kept_turn: Option<&'a Value>,
    /// The runs that go, oldest first.
    discarded: Vec<&'a Value>,
    cwd: &'a str,
}

/// The agent's turn that answered `run`.
fn turn_of<'a>(projection: &'a Value, run: &Value) -> Option<&'a Value> {
    let attempt = run["activeAttemptId"].as_str()?;
    records(projection, "providerTurns").rev().find(|turn| turn["runAttemptId"] == attempt)
}

fn target<'a>(projection: &'a Value, request: &Request) -> Result<Target<'a>, String> {
    let thread = &projection["thread"];
    if !thread["archivedAt"].is_null() {
        return Err(format!("Thread {} is archived.", request.thread_id));
    }
    if records(projection, "runs").any(is_active_run) {
        return Err("Interrupt the current turn before reverting checkpoints.".to_owned());
    }
    let provider_thread = records(projection, "providerThreads")
        .find(|p| p["id"] == thread["activeProviderThreadId"])
        .ok_or("No active provider thread exists for rollback.")?;
    if provider_thread["providerInstanceId"] != thread["modelSelection"]["instanceId"] {
        return Err("The thread now uses another agent, which does not have this conversation.".to_owned());
    }
    let checkpoint = records(projection, "checkpoints").find(|c| c["id"] == request.checkpoint_id.as_str()).ok_or("The checkpoint was not found.")?;
    if checkpoint["status"] != "ready" {
        return Err(format!("Checkpoint {} is {} and cannot be restored.", request.checkpoint_id, checkpoint["status"].as_str().unwrap_or("unknown")));
    }
    if checkpoint["scopeId"] != request.scope_id.as_str() {
        return Err("The checkpoint belongs to another folder.".to_owned());
    }
    let scope = records(projection, "checkpointScopes").find(|s| s["id"] == request.scope_id.as_str()).ok_or("The checkpoint's folder is not known.")?;
    let ordinal = checkpoint["appRunOrdinal"].as_u64().unwrap_or(0);
    let kept_turn = if ordinal == 0 {
        None
    } else {
        let turn = records(projection, "runs")
            .find(|run| run["ordinal"] == ordinal && run["status"] != "rolled_back")
            .and_then(|run| turn_of(projection, run))
            .filter(|turn| turn["providerThreadId"] == provider_thread["id"]);
        Some(turn.ok_or("The agent's conversation no longer reaches this message.")?)
    };
    let discarded: Vec<&Value> = records(projection, "runs").filter(|run| run["ordinal"].as_u64() > Some(ordinal) && !matches!(run["status"].as_str(), Some("rolled_back" | "queued"))).collect();
    Ok(Target { provider_thread, ordinal, kept_turn, discarded, cwd: scope["cwd"].as_str().unwrap_or_default() })
}

/// The folder with links resolved, whether or not it still exists.
fn resolved(path: &str) -> PathBuf {
    let path = Path::new(path);
    dunce::canonicalize(path).unwrap_or_else(|_| match (path.parent().and_then(|p| dunce::canonicalize(p).ok()), path.file_name()) {
        (Some(parent), Some(name)) => parent.join(name),
        _ => path.to_path_buf(),
    })
}

/// Restoring files resets the whole checkout, so it must be a worktree that is this thread's
/// alone: no other thread works, or has worked, in it, above it or below it.
fn ensure_isolated(state: &State, projection: &Value, cwd: &str) -> Result<(), String> {
    let failed = |e: rusqlite::Error| format!("Thread store failed: {e}");
    let folder = resolved(cwd);
    if projection["thread"]["worktreePath"].as_str().map(resolved) != Some(folder.clone()) {
        return Err(SHARED.to_owned());
    }
    let store = &state.projects.store;
    let (_, active, archived, _) = store.shell().map_err(failed)?;
    for row in active.iter().chain(&archived).filter(|row| row["id"] != projection["thread"]["id"]) {
        let Some((other, _)) = store.thread(row["id"].as_str().unwrap_or_default()).map_err(failed)? else { continue };
        let scopes = records(&other, "checkpointScopes").filter_map(|scope| scope["cwd"].as_str().map(str::to_owned));
        for path in scopes.chain([agent::thread_cwd(state, &other)?]) {
            let path = resolved(&path);
            if path.starts_with(&folder) || folder.starts_with(&path) {
                return Err(SHARED.to_owned());
            }
        }
    }
    Ok(())
}

/// Checks the request and records it as the thread's current one.
pub fn plan(state: &State, projection: &Value, request: &Request) -> Result<Vec<Value>, String> {
    let target = target(projection, request)?;
    if request.restore_files {
        ensure_isolated(state, projection, target.cwd)?;
    }
    let at = now();
    let mut thread = projection["thread"].clone();
    thread["rollbackRequestId"] = json!(request.command_id);
    thread["rollbackFailure"] = Value::Null;
    thread["rollbackUnrestored"] = Value::Null;
    thread["updatedAt"] = json!(at);
    let asked = json!({ "scopeId": request.scope_id, "checkpointId": request.checkpoint_id, "requestedAt": at });
    Ok(vec![
        event("thread.metadata-updated", &request.thread_id, None, thread, &at),
        event("checkpoint.rollback-requested", &request.thread_id, None, asked, &at),
    ])
}

/// Does what [`plan`] accepted; a failure is told to the UI through the thread.
pub async fn run(state: &State, request: &Request) {
    if let Err(message) = rewind(state, request).await {
        eprintln!("[rewind] {}: {message}", request.thread_id);
        let told = state
            .threads
            .write(state, &request.thread_id, None, |projection| {
                let Some(projection) = projection.filter(|p| p["thread"]["deletedAt"].is_null()) else { return Ok(Vec::new()) };
                let at = now();
                let mut thread = projection["thread"].clone();
                thread["rollbackFailure"] = json!({ "requestId": request.command_id, "message": message });
                thread["updatedAt"] = json!(at);
                Ok(vec![event("thread.metadata-updated", &request.thread_id, None, thread, &at)])
            })
            .await;
        if let Err(error) = told {
            eprintln!("[rewind] {}: {error}", request.thread_id);
        }
    }
    state.threads.rewind_ended(&request.thread_id);
}

async fn rewind(state: &State, request: &Request) -> Result<(), String> {
    let stored = state.projects.store.thread(&request.thread_id).map_err(|e| format!("Thread store failed: {e}"))?;
    let Some((projection, _)) = stored.filter(|(p, _)| p["thread"]["deletedAt"].is_null()) else { return Ok(()) };
    let target = target(&projection, request)?;
    let cwd = Path::new(target.cwd);
    // How the first discarded run found the folder, which keeps what the user changed between
    // the two runs; the kept run's own end when that snapshot is missing.
    let mut source = None;
    if request.restore_files {
        ensure_isolated(state, &projection, target.cwd)?;
        if !cwd.is_dir() {
            return Err("The thread's worktree no longer exists, so its files cannot be restored.".to_owned());
        }
        let found = target.discarded.first().and_then(|run| run["ordinal"].as_u64()).map(|ordinal| start_ref(&request.thread_id, ordinal));
        for reference in found.into_iter().chain((target.ordinal > 0).then(|| end_ref(&request.thread_id, target.ordinal))) {
            if checkpoints::has_ref(cwd, &reference).await {
                source = Some(reference);
                break;
            }
        }
        if source.is_none() {
            return Err("The snapshot of the thread's files is gone.".to_owned());
        }
    }

    // The agent first: when it refuses, the files are left as they are.
    let head = rewind_agent(state, request, &projection, &target).await?;
    if let Some(source) = &source {
        checkpoints::restore(cwd, source).await?;
    }

    let mut provider_thread = target.provider_thread.clone();
    match head {
        Head::Start => {
            provider_thread["nativeThreadRef"] = Value::Null;
            provider_thread["nativeConversationHeadRef"] = Value::Null;
        }
        Head::Trimmed => {}
        Head::At(head) => provider_thread["nativeConversationHeadRef"] = head,
    }
    provider_thread["lastRunOrdinal"] = if target.ordinal == 0 { Value::Null } else { json!(target.ordinal) };
    let discarded: Vec<&Value> = target.discarded.iter().map(|run| &run["id"]).collect();
    state
        .threads
        .write(state, &request.thread_id, None, |current| {
            let Some(current) = current.filter(|p| p["thread"]["deletedAt"].is_null()) else { return Ok(Vec::new()) };
            let at = now();
            provider_thread["updatedAt"] = json!(at);
            let mut events = vec![event("provider-thread.updated", &request.thread_id, None, provider_thread, &at)];
            for checkpoint in records(current, "checkpoints").filter(|c| !c["runId"].is_null() && discarded.contains(&&c["runId"])) {
                let mut checkpoint = checkpoint.clone();
                checkpoint["status"] = json!("stale");
                events.push(event("checkpoint.captured", &request.thread_id, checkpoint["runId"].as_str().map(str::to_owned).as_deref(), checkpoint, &at));
            }
            for run in records(current, "runs").filter(|run| discarded.contains(&&run["id"])) {
                let mut run = run.clone();
                run["status"] = json!("rolled_back");
                run["completedAt"] = json!(at);
                events.push(event("run.updated", &request.thread_id, run["id"].as_str().map(str::to_owned).as_deref(), run, &at));
            }
            Ok(events)
        })
        .await
        .map(drop)
}

/// Where the agent's next turn continues from.
enum Head {
    /// A new conversation.
    Start,
    /// The same conversation, already without the discarded turns.
    Trimmed,
    /// This point of the same conversation (`nativeConversationHeadRef`).
    At(Value),
}

async fn rewind_agent(state: &State, request: &Request, projection: &Value, target: &Target<'_>) -> Result<Head, String> {
    let Some(kept) = target.kept_turn else { return Ok(Head::Start) };
    // Turns the agent never began have nothing to remove.
    let turns: Vec<&Value> = target.discarded.iter().filter_map(|run| turn_of(projection, run)).filter(|turn| turn["providerThreadId"] == kept["providerThreadId"]).collect();
    if turns.is_empty() {
        return Ok(Head::Trimmed);
    }
    let instance = target.provider_thread["providerInstanceId"].as_str().unwrap_or_default();
    match instances::driver(state, instance) {
        Some(codex::INSTANCE_ID) => {
            let native = target.provider_thread["nativeThreadRef"]["nativeId"].as_str().ok_or("Codex has no conversation for this thread.")?;
            // A run that worked on a goal has several turns, and a `/goal pause` has none.
            let attempts: Vec<&Value> = target.discarded.iter().map(|run| &run["activeAttemptId"]).filter(|id| !id.is_null()).collect();
            let mut taken = records(projection, "providerTurns").filter(|turn| attempts.contains(&&turn["runAttemptId"]) && turn["providerThreadId"] == kept["providerThreadId"]);
            let Some(turn) = taken.find_map(|turn| turn["nativeTurnRef"]["nativeId"].as_str()) else { return Ok(Head::Trimmed) };
            state.codex.revert(state, instance, &request.thread_id, native, turn).await?;
            Ok(Head::Trimmed)
        }
        Some(claude::INSTANCE_ID) => {
            // A stopped turn may still be ending in Claude's session file, or background work go on.
            state.claude.interrupt(&request.thread_id);
            let lane = state.claude.lane(&request.thread_id);
            let _lane = lane.lock().await;
            if kept["nativeTurnRef"].is_null() {
                return Err("Claude recorded no answer to go back to for this message.".to_owned());
            }
            Ok(Head::At(kept["nativeTurnRef"].clone()))
        }
        // ACP has no way back in a session: the kept messages are told to a new one.
        Some(acp::DRIVER | acp::ANTIGRAVITY | acp::OMP) => {
            state.acp.interrupt(&request.thread_id);
            let lane = state.acp.lane(&request.thread_id);
            let _lane = lane.lock().await;
            Ok(Head::Start)
        }
        _ => Ok(Head::Trimmed),
    }
}
