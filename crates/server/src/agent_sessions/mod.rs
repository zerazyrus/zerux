//! Conversations held in Claude Code and Codex outside Zerux: the projects they ran in, and bringing a project's recent ones in as
//! threads that go on where they stopped.

mod files;
mod transcript;

use std::collections::{HashMap, HashSet};
use std::io::Read as _;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use chrono::Utc;
use rusqlite::params;
use serde_json::{Value, json};
use zerux_protocol::Exit;

use crate::threads::{self, array, event, now};
use crate::{State, agent, claude, codex, instances, paths, vcs};
use files::{File, Home, Places};
pub use transcript::Message;
use transcript::{Conversation, Read, Reader};

/// Only conversations of the last days come in, and so many at a time.
const RECENT_MS: i64 = 30 * 24 * 60 * 60 * 1000;
const MAX_IMPORTED: usize = 100;

async fn homes(state: &State) -> Vec<Home> {
    let (mut homes, mut seen) = (Vec::new(), HashSet::new());
    let mut all: Vec<_> = instances::all(state).into_iter().filter(|(_, driver)| [codex::INSTANCE_ID, claude::INSTANCE_ID].contains(driver)).collect();
    // Of instances that share a home, the agent's own one has it.
    all.sort_by_key(|(id, driver)| id != driver);
    for (instance, driver) in all {
        if agent::enabled(state, &instance) {
            let folder = instances::home(state, &instance, driver).await;
            if seen.insert((driver, std::fs::canonicalize(&folder).unwrap_or_else(|_| folder.clone()))) {
                homes.push(Home { instance, driver, folder });
            }
        }
    }
    homes
}

fn places(state: &State) -> Places {
    Places::new(vec![vcs::worktrees_dir(state), state.options.data_dir.join("scratch")])
}

fn iso(ms: i64) -> String {
    chrono::DateTime::from_timestamp_millis(ms).map_or_else(now, |at| at.to_rfc3339_opts(chrono::SecondsFormat::Millis, true))
}

/// The projects of all conversations, the last used first.
fn scan(homes: &[Home], places: &Places, known: &[(String, String)]) -> Value {
    struct Found {
        project: files::Project,
        sources: Vec<&'static str>,
        threads: HashSet<String>,
        last: i64,
    }
    let (sessions, truncated) = files::sessions(homes, places);
    let mut folders: HashMap<PathBuf, Option<files::Project>> = HashMap::new();
    let mut found: HashMap<PathBuf, Found> = HashMap::new();
    for session in sessions {
        let Some(project) = folders.entry(session.cwd).or_insert_with_key(|cwd| files::project(cwd, places)).clone() else { continue };
        let driver = homes[session.home].driver;
        let entry = found.entry(project.key.clone()).or_insert_with(|| Found { project, sources: Vec::new(), threads: HashSet::new(), last: 0 });
        if !entry.sources.contains(&driver) {
            entry.sources.push(driver);
        }
        // A rewind leaves a conversation in several files.
        entry.threads.insert(files::rollout_ids(&session.file.path).map_or_else(|| paths::text(&session.file.path), |(thread, _)| thread));
        entry.last = entry.last.max(session.file.mtime_ms);
    }
    let known: HashMap<PathBuf, &(String, String)> = known.iter().map(|project| (std::fs::canonicalize(&project.1).unwrap_or_else(|_| project.1.clone().into()), project)).collect();
    let mut found: Vec<Found> = found.into_values().collect();
    found.sort_by(|a, b| b.last.cmp(&a.last).then_with(|| a.project.path.cmp(&b.project.path)));
    let candidates = found.iter().map(|found| {
        let own = known.get(&found.project.key);
        let path = own.map_or_else(|| paths::text(&found.project.path), |(_, root)| root.clone());
        let title = Path::new(&path).file_name().map_or_else(|| path.clone(), |name| name.to_string_lossy().into_owned());
        let mut candidate = json!({
            "path": path, "title": title, "sources": found.sources, "threadCount": found.threads.len(),
            "lastActiveAt": iso(found.last), "alreadyImported": own.is_some(), "git": found.project.git,
        });
        if let Some((id, _)) = own {
            candidate["projectId"] = json!(id);
        }
        candidate
    });
    let mut result = json!({ "candidates": candidates.collect::<Vec<_>>(), "scannedAt": now() });
    if truncated {
        result["truncated"] = json!(true);
    }
    result
}

/// A conversation to bring in.
struct Import {
    instance: String,
    driver: &'static str,
    file: File,
    /// The worktree it ran in and its branch, when not in the project's folder.
    worktree: Option<(String, Option<String>)>,
    conversation: Conversation,
}

/// Reads a transcript, for a rewound one of Codex after what it goes on from.
fn read(file: &File, driver: &str, rollouts: &HashMap<String, PathBuf>) -> Option<Read> {
    let session = file.path.file_stem().map(|name| name.to_string_lossy().into_owned());
    let mut own = Vec::new();
    let mut reader = Reader::new(driver, session.filter(|_| driver != codex::INSTANCE_ID));
    if driver == codex::INSTANCE_ID {
        // Its first record tells whether there is an earlier file.
        files::records(files::lines(&file.path).ok()?, |record| {
            own.push(record);
            false
        }).ok()?;
        own.iter().for_each(|record| reader.read(record));
        let (mut parts, mut seen) = (Vec::new(), HashSet::new());
        let mut base = reader.base.take();
        while let Some((id, end)) = base {
            let path = rollouts.get(&id).filter(|_| seen.insert(id))?;
            parts.push((path, end));
            let mut earlier = Reader::new(driver, None);
            files::records(files::lines(path).ok()?, |record| {
                earlier.read(&record);
                false
            }).ok()?;
            base = earlier.base.take();
        }
        for (path, end) in parts.into_iter().rev() {
            files::records(files::lines(path).ok()?.take(end), |record| {
                reader.read_inherited(&record);
                true
            }).ok()?;
        }
    }
    let mut skip = own.len();
    files::records(files::lines(&file.path).ok()?, |record| {
        if skip > 0 { skip -= 1 } else { reader.read(&record) }
        true
    }).ok()?;
    Some(reader.finish())
}

fn is_uuid(text: &str) -> bool {
    uuid::Uuid::try_parse(text).is_ok() && text.len() == 36
}

/// A transcript brought in before, with the thread it became.
struct Known {
    size: u64,
    mtime_ms: i64,
    inode: u64,
}

/// The conversations of the project at `root` to bring in, newest first, with how many could not be.
fn recent(homes: &[Home], places: &Places, root: &Path, known: &HashMap<(String, String), Known>) -> (Vec<Import>, usize) {
    let (sessions, _) = files::sessions(homes, places);
    let Ok(root) = std::fs::canonicalize(root) else { return (Vec::new(), 0) };
    let mut rollouts: HashMap<String, PathBuf> = HashMap::new();
    for home in homes.iter().filter(|home| home.driver == codex::INSTANCE_ID) {
        for entry in std::fs::read_dir(home.folder.join("archived_sessions")).into_iter().flatten().flatten() {
            if let Some((thread, rollout)) = files::rollout_ids(&entry.path()) {
                rollouts.insert(rollout.unwrap_or(thread), entry.path());
            }
        }
    }
    for session in &sessions {
        if let Some((thread, rollout)) = files::rollout_ids(&session.file.path) {
            rollouts.insert(rollout.unwrap_or(thread), session.file.path.clone());
        }
    }
    let names: Vec<HashMap<String, String>> = homes.iter().map(|home| if home.driver == codex::INSTANCE_ID { files::codex_names(&home.folder) } else { HashMap::new() }).collect();
    let mut folders: HashMap<PathBuf, Option<files::Project>> = HashMap::new();
    let mut recent: Vec<_> = sessions.into_iter().filter(|session| session.file.mtime_ms >= Utc::now().timestamp_millis() - RECENT_MS).collect();
    recent.sort_by_key(|session| std::cmp::Reverse(session.file.mtime_ms));
    let (mut found, mut skipped, mut seen): (Vec<Import>, usize, HashSet<(usize, String)>) = (Vec::new(), 0, HashSet::new());
    for session in recent {
        let Some(project) = folders.entry(session.cwd.clone()).or_insert_with_key(|cwd| files::project(cwd, places)) else { continue };
        if project.key != root {
            continue;
        }
        let (home, thread) = (&homes[session.home], files::rollout_ids(&session.file.path).map(|(thread, _)| thread));
        // The newest file of a rewound conversation is the conversation.
        if thread.is_some_and(|thread| !seen.insert((session.home, thread))) {
            continue;
        }
        let file = session.file;
        if known.get(&(home.instance.clone(), paths::text(&file.path))).is_some_and(|known| (known.size, known.mtime_ms, known.inode) == (file.size, file.mtime_ms, file.inode)) {
            continue;
        }
        if found.len() == MAX_IMPORTED {
            skipped += 1;
            continue;
        }
        let mut conversation = match read(&file, home.driver, &rollouts) {
            Some(Read::Found(conversation)) if home.driver == codex::INSTANCE_ID || is_uuid(&conversation.session) => conversation,
            Some(Read::Empty) => continue,
            _ => {
                skipped += 1;
                continue;
            }
        };
        if home.driver == claude::INSTANCE_ID && !seen.insert((session.home, conversation.session.clone())) {
            continue;
        }
        if let Some(name) = names[session.home].get(&conversation.session) {
            conversation.title = name.clone();
        }
        let worktree = project.worktree.as_ref().map(|git| {
            let head = std::fs::read_to_string(git.join("HEAD")).unwrap_or_default();
            (paths::text(&session.cwd), head.trim().strip_prefix("ref: refs/heads/").map(str::to_owned))
        });
        found.push(Import { instance: home.instance.clone(), driver: home.driver, file, worktree, conversation });
    }
    (found, skipped)
}

fn item(thread_id: &str, id: String, ordinal: usize, at: &str, own: Value) -> Value {
    let mut item = json!({
        "id": id, "threadId": thread_id, "runId": null, "nodeId": null, "providerThreadId": null, "providerTurnId": null,
        "nativeItemRef": null, "parentItemId": null, "ordinal": ordinal, "status": "completed", "title": null,
        "startedAt": at, "completedAt": at, "updatedAt": at,
    });
    if let (Some(item), Value::Object(own)) = (item.as_object_mut(), own) {
        item.extend(own);
    }
    item
}

fn message_events(thread_id: &str, index: usize, message: &transcript::Message, at: &str) -> [Value; 2] {
    let id = format!("{thread_id}-{index:06}");
    let record = json!({
        "createdBy": if message.is_user { "user" } else { "agent" }, "creationSource": "server", "id": id, "threadId": thread_id,
        "runId": null, "nodeId": null, "role": if message.is_user { "user" } else { "assistant" }, "text": message.text,
        "attachments": [], "streaming": false, "createdAt": at, "updatedAt": at,
    });
    let own = if message.is_user {
        json!({ "type": "user_message", "createdBy": "user", "creationSource": "server", "messageId": id, "inputIntent": "turn_start", "text": message.text, "attachments": [] })
    } else {
        json!({ "type": "assistant_message", "messageId": id, "text": message.text, "streaming": false })
    };
    [event("message.updated", thread_id, None, record, at), event("turn-item.updated", thread_id, None, item(thread_id, format!("{id}-item"), index + 1, at, own), at)]
}

/// What was said, from message `differs` on where the thread holds something else.
fn history(import: &Import, thread_id: &str, began: &str, stored: &[Value]) -> Vec<Value> {
    let mut events = Vec::new();
    let Conversation { messages, omitted, .. } = &import.conversation;
    if *omitted > 0 {
        let were = if *omitted == 1 { "message was" } else { "messages were" };
        let text = format!("{omitted} earlier {were} not imported. This thread keeps the first user message and the most recent history. The original session transcript is unchanged.");
        events.push(event("turn-item.updated", thread_id, None, item(thread_id, format!("{thread_id}-truncated"), 0, began, json!({ "type": "system_notice", "message": text })), began));
    }
    for (index, message) in messages.iter().enumerate() {
        if !stored.get(index).is_some_and(|stored| is_same(stored, message)) {
            events.extend(message_events(thread_id, index, message, &time(message, import)));
        }
    }
    events
}

fn is_same(stored: &Value, message: &transcript::Message) -> bool {
    stored["text"] == message.text && (stored["role"] == "user") == message.is_user
}

fn time(message: &transcript::Message, import: &Import) -> String {
    let at = message.at.as_deref().and_then(|at| chrono::DateTime::parse_from_rfc3339(at).ok());
    iso(at.map_or(import.file.mtime_ms, |at| at.timestamp_millis()))
}

/// What became of a conversation.
#[derive(Clone, Copy, PartialEq)]
enum Outcome {
    Imported,
    /// Its thread holds it already.
    Held,
    /// Its thread went its own way since.
    Differs,
}

/// Makes the conversation a thread, or gives the thread it became what was said since.
fn plan(import: &Import, thread_id: &str, project_id: &str, current: Option<&Value>, outcome: &mut Outcome) -> Vec<Value> {
    let Conversation { session, title, model, messages, .. } = &import.conversation;
    let began = messages.first().map_or_else(|| iso(import.file.mtime_ms), |message| time(message, import));
    if let Some(current) = current.filter(|current| current["thread"]["deletedAt"].is_null()) {
        let stored = array(current, "messages");
        let is_held = messages.iter().all(|message| stored.iter().any(|stored| is_same(stored, message)));
        let is_other = current["thread"]["projectId"] != project_id || !array(current, "runs").is_empty() || stored.len() > messages.len();
        *outcome = if is_other && !is_held { Outcome::Differs } else { Outcome::Held };
        return if is_other || is_held { Vec::new() } else { history(import, thread_id, &began, stored) };
    }
    let ended = iso(import.file.mtime_ms);
    let model = model.clone().unwrap_or_else(|| if import.driver == codex::INSTANCE_ID { "gpt-6.3-astra" } else { "default" }.to_owned());
    let command = json!({
        "threadId": thread_id, "projectId": project_id, "title": title, "modelSelection": { "instanceId": import.instance, "model": model },
        "runtimeMode": "full-access", "interactionMode": "default", "createdBy": "system", "creationSource": "server",
        "worktreePath": import.worktree.as_ref().map(|(path, _)| path), "branch": import.worktree.as_ref().and_then(|(_, branch)| branch.as_ref()),
    });
    let mut thread = threads::new_thread(command.as_object().expect("a command is an object"), &began);
    let provider_thread = threads::new_id();
    for (key, value) in [("historyOrigin", json!("v1_import")), ("activeProviderThreadId", json!(provider_thread)), ("updatedAt", json!(ended)), ("settledOverride", json!("settled")), ("settledAt", json!(ended))] {
        thread[key] = value;
    }
    let mut events = vec![event("thread.created", thread_id, None, thread, &began)];
    events.extend(history(import, thread_id, &began, &[]));
    let record = json!({
        "id": provider_thread, "driver": import.driver, "providerInstanceId": import.instance, "providerSessionId": null, "appThreadId": thread_id,
        "ownerNodeId": null, "nativeThreadRef": { "driver": import.driver, "nativeId": session, "strength": "strong" }, "nativeConversationHeadRef": null,
        "status": "idle", "firstRunOrdinal": null, "lastRunOrdinal": null, "handoffIds": [], "forkedFrom": null, "createdAt": began, "updatedAt": ended,
    });
    events.push(event("provider-thread.updated", thread_id, None, record, &ended));
    *outcome = Outcome::Imported;
    events
}

/// A conversation another agent kept, to become a thread that goes on with it.
pub struct Brought<'a> {
    pub instance: &'a str,
    pub driver: &'static str,
    pub session: &'a str,
    pub title: String,
    pub messages: Vec<Message>,
    pub ended_ms: i64,
}

pub async fn bring_in(state: &State, brought: Brought<'_>, thread_id: &str, project_id: &str) -> Result<(), String> {
    let mut messages = brought.messages;
    let omitted = messages.len().saturating_sub(transcript::MAX_MESSAGES);
    // The first request stays, as in the other imports.
    if omitted > 0 {
        messages.drain(1..=omitted);
    }
    let import = Import {
        instance: brought.instance.to_owned(),
        driver: brought.driver,
        file: File { path: PathBuf::new(), size: 0, mtime_ms: brought.ended_ms, inode: 0 },
        worktree: None,
        conversation: Conversation { session: brought.session.to_owned(), title: brought.title, model: None, messages, omitted },
    };
    let mut outcome = Outcome::Differs;
    state.threads.write(state, thread_id, None, |current| Ok(plan(&import, thread_id, project_id, current, &mut outcome))).await.map(drop)
}

/// The files that became threads the project still has.
fn known(state: &State, project_id: &str) -> rusqlite::Result<HashMap<(String, String), Known>> {
    state.projects.store.with(|conn| {
        let mut rows = conn.prepare("SELECT instance_id, path, size, mtime_ms, inode FROM imported_transcripts JOIN threads USING (thread_id) WHERE project_id = ?1 AND deleted = 0")?;
        rows.query_map([project_id], |row| Ok(((row.get(0)?, row.get(1)?), Known { size: row.get(2)?, mtime_ms: row.get(3)?, inode: row.get::<_, i64>(4)? as u64 })))?.collect()
    })
}

fn remember(state: &State, import: &Import, thread_id: &str) -> rusqlite::Result<()> {
    let File { path, size, mtime_ms, inode } = &import.file;
    state.projects.store.with(|conn| {
        conn.execute("INSERT OR REPLACE INTO imported_transcripts VALUES (?1, ?2, ?3, ?4, ?5, ?6)", params![import.instance, paths::text(path), size, mtime_ms, *inode as i64, thread_id]).map(drop)
    })
}

fn failed(cause: impl std::fmt::Display) -> Value {
    json!({ "_tag": "AgentSessionScanError", "operation": "read-projects", "cause": cause.to_string() })
}

async fn import(state: &State, payload: &Value) -> Result<Value, Value> {
    let project_id = payload["projectId"].as_str().unwrap_or_default().to_owned();
    let project = state.projects.store.project(&project_id).map_err(failed)?.filter(|project| project.deleted_at.is_none());
    let Some(project) = project else { return Err(json!({ "_tag": "AgentSessionImportProjectNotFoundError", "projectId": project_id })) };
    if payload["expectedWorkspaceRoot"].as_str().is_some_and(|root| paths::expand_home(root) != Path::new(&project.workspace_root)) {
        return Err(json!({ "_tag": "AgentSessionImportProjectChangedError", "projectId": project_id }));
    }
    let (homes, places, known) = (homes(state).await, places(state), known(state, &project_id).map_err(failed)?);
    let root = PathBuf::from(&project.workspace_root);
    let (found, mut skipped) = tokio::task::spawn_blocking(move || recent(&homes, &places, &root, &known)).await.map_err(failed)?;
    let mut imported = 0;
    for import in &found {
        // Names Git refs too, which take no colon.
        let thread_id = format!("import-{}-{}", import.instance, import.conversation.session);
        let is_new = state.projects.store.thread(&thread_id).map_err(failed)?.is_none_or(|(thread, _)| !thread["thread"]["deletedAt"].is_null());
        // A conversation a thread of Zerux holds is that thread.
        if is_new && state.projects.store.is_mentioned(&import.conversation.session).map_err(failed)? {
            continue;
        }
        let mut outcome = Outcome::Differs;
        state.threads.write(state, &thread_id, None, |current| Ok(plan(import, &thread_id, &project_id, current, &mut outcome))).await.map_err(failed)?;
        match outcome {
            Outcome::Imported => imported += 1,
            Outcome::Held => {}
            Outcome::Differs => {
                skipped += 1;
                continue;
            }
        }
        remember(state, import, &thread_id).map_err(failed)?;
    }
    Ok(json!({ "importedCount": imported, "skippedCount": skipped }))
}

/// `agentSessions.scan` and `agentSessions.import`.
pub async fn command(state: &Arc<State>, tag: &str, payload: &Value) -> Exit {
    let result = if tag == "agentSessions.import" {
        import(state, payload).await
    } else {
        let (homes, places) = (homes(state).await, places(state));
        match state.projects.store.projects() {
            Ok(projects) => {
                let known: Vec<_> = projects.into_iter().map(|project| (project.project_id, project.workspace_root)).collect();
                tokio::task::spawn_blocking(move || scan(&homes, &places, &known)).await.map_err(failed)
            }
            Err(error) => Err(failed(error)),
        }
    };
    match result {
        Ok(value) => Exit::Success { value },
        Err(error) => Exit::fail(error),
    }
}
