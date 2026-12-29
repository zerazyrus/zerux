//! The server's SQLite database: projects, the receipts of the commands that changed them, and the
//! sequence number the shell stream counts changes with. Columns follow the UI's records.

use std::path::Path;
use std::sync::{Mutex, MutexGuard};

use rusqlite::{Connection, OptionalExtension, Row, params, params_from_iter};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::attachments::context::quotes_as_text;
use crate::thread_search::{self, Found};
use crate::threads::array;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Project {
    pub project_id: String,
    pub title: String,
    pub has_custom_title: bool,
    pub workspace_root: String,
    pub default_model_selection: Value,
    pub default_thread_env_mode: Option<String>,
    pub auto_pull: bool,
    pub favicon_path: Option<String>,
    pub project_icon: Value,
    pub scripts: Value,
    pub tracked_folders: Value,
    pub pinned_at: Option<String>,
    pub archived_at: Option<String>,
    pub created_at: String,
    pub updated_at: String,
    pub deleted_at: Option<String>,
}

impl Project {
    /// The row as the shell stream and snapshot carry it.
    pub fn shell(&self) -> Value {
        json!({
            "id": self.project_id,
            "title": self.title,
            "hasCustomTitle": self.has_custom_title,
            "workspaceRoot": self.workspace_root,
            "repositoryIdentity": null,
            "defaultModelSelection": self.default_model_selection,
            "defaultThreadEnvMode": self.default_thread_env_mode,
            "autoPull": self.auto_pull,
            "faviconPath": self.favicon_path,
            "projectIcon": self.project_icon,
            "scripts": self.scripts,
            "trackedFolders": self.tracked_folders,
            "pinnedAt": self.pinned_at,
            "archivedAt": self.archived_at,
            "createdAt": self.created_at,
            "updatedAt": self.updated_at,
        })
    }

    /// The row as `projects.mutate` answers with it.
    pub fn reply(&self) -> Value {
        let mut value = self.shell();
        value["deletedAt"] = json!(self.deleted_at);
        value
    }
}

/// What became of a thread command: the sequence it was current through when accepted, or the
/// rejection.
#[derive(Debug, PartialEq)]
pub struct ThreadReceipt {
    pub thread_id: String,
    pub command_type: String,
    pub outcome: Result<u64, Value>,
}

/// A thread as written after a command: the projection the UI reads, its sidebar row, and the
/// events that led there.
pub struct ThreadWrite<'a> {
    pub thread_id: &'a str,
    pub project_id: &'a str,
    pub archived: bool,
    pub deleted: bool,
    pub projection: &'a Value,
    pub shell: &'a Value,
    pub events: &'a [Value],
}

/// What became of a command, kept so a resent command gets the first outcome again.
#[derive(Debug, PartialEq)]
pub struct Receipt {
    pub project_id: String,
    pub command_type: String,
    /// The rejection, as `{ "_tag", "message", ... }`; None when the command was accepted.
    pub rejection: Option<Value>,
}

/// What the MCP app shown by a tool row wants the model to know.
pub struct AppNote {
    pub item_id: String,
    pub text: String,
    pub updated_at: String,
    /// The agent's conversation that was last told this text.
    pub told: Option<String>,
}

pub struct Store {
    conn: Mutex<Connection>,
}

const MIGRATIONS: &[&str] = &[r#"
    CREATE TABLE projects (
        project_id TEXT PRIMARY KEY,
        title TEXT NOT NULL,
        has_custom_title INTEGER NOT NULL,
        workspace_root TEXT NOT NULL,
        default_model_selection_json TEXT,
        default_thread_env_mode TEXT,
        auto_pull INTEGER NOT NULL,
        favicon_path TEXT,
        project_icon_json TEXT,
        scripts_json TEXT NOT NULL,
        tracked_folders_json TEXT NOT NULL,
        pinned_at TEXT,
        archived_at TEXT,
        created_at TEXT NOT NULL,
        updated_at TEXT NOT NULL,
        deleted_at TEXT
    );
    CREATE INDEX projects_workspace_root ON projects (workspace_root) WHERE deleted_at IS NULL;
    CREATE TABLE command_receipts (
        command_id TEXT PRIMARY KEY,
        project_id TEXT NOT NULL,
        command_type TEXT NOT NULL,
        rejection_json TEXT
    );
    CREATE TABLE counters (name TEXT PRIMARY KEY, value INTEGER NOT NULL);
    INSERT INTO counters VALUES ('sequence', 0);
"#, r#"
    CREATE TABLE threads (
        thread_id TEXT PRIMARY KEY,
        project_id TEXT NOT NULL,
        archived INTEGER NOT NULL,
        deleted INTEGER NOT NULL,
        projection_json TEXT NOT NULL,
        shell_json TEXT NOT NULL
    );
    CREATE INDEX threads_project ON threads (project_id) WHERE deleted = 0;
    CREATE TABLE thread_events (
        sequence INTEGER PRIMARY KEY,
        thread_id TEXT NOT NULL,
        event_json TEXT NOT NULL
    );
    CREATE INDEX thread_events_thread ON thread_events (thread_id, sequence);
    CREATE TABLE thread_receipts (
        command_id TEXT PRIMARY KEY,
        thread_id TEXT NOT NULL,
        command_type TEXT NOT NULL,
        sequence INTEGER,
        rejection_json TEXT
    );
"#, r#"
    CREATE TABLE message_texts (
        message_id TEXT PRIMARY KEY,
        thread_id TEXT NOT NULL,
        run_id TEXT,
        role TEXT NOT NULL,
        created_at TEXT,
        text TEXT NOT NULL,
        plain TEXT NOT NULL
    );
    CREATE INDEX message_texts_run ON message_texts (run_id);
"#, r#"
    CREATE TABLE imported_transcripts (
        instance_id TEXT NOT NULL,
        path TEXT NOT NULL,
        size INTEGER NOT NULL,
        mtime_ms INTEGER NOT NULL,
        inode INTEGER NOT NULL,
        thread_id TEXT NOT NULL,
        PRIMARY KEY (instance_id, path)
    );
"#, r#"
    CREATE TABLE task_folders (
        root TEXT PRIMARY KEY,
        folder_json TEXT NOT NULL
    );
"#, r#"
    CREATE TABLE app_notes (
        thread_id TEXT NOT NULL,
        item_id TEXT NOT NULL,
        text TEXT NOT NULL,
        updated_at TEXT NOT NULL,
        told TEXT,
        PRIMARY KEY (thread_id, item_id)
    );
"#, r#"
    ALTER TABLE threads ADD COLUMN purged INTEGER NOT NULL DEFAULT 0;
"#, r#"
    CREATE TABLE device_sessions (
        secret_hash TEXT PRIMARY KEY,
        session_id TEXT NOT NULL UNIQUE,
        client_json TEXT NOT NULL,
        issued_at TEXT NOT NULL,
        expires_at TEXT NOT NULL,
        last_connected_at TEXT
    );
"#, r#"
    ALTER TABLE device_sessions ADD COLUMN method TEXT NOT NULL DEFAULT 'browser-session-cookie';
"#, r#"
    ALTER TABLE device_sessions ADD COLUMN account_device TEXT;
"#, r#"
    CREATE TABLE account_devices (
        device TEXT PRIMARY KEY,
        verification_code TEXT NOT NULL,
        client_json TEXT NOT NULL,
        approved_at TEXT NOT NULL
    );
"#];

/// The migration that added `message_texts`, filled from the threads stored before it.
const SEARCH_VERSION: usize = 3;
const MAX_FOUND: usize = 2000;

const PROJECT_COLUMNS: &str = "project_id, title, has_custom_title, workspace_root, default_model_selection_json, \
     default_thread_env_mode, auto_pull, favicon_path, project_icon_json, scripts_json, tracked_folders_json, \
     pinned_at, archived_at, created_at, updated_at, deleted_at";

fn json_column(row: &Row, index: usize) -> rusqlite::Result<Value> {
    let text: Option<String> = row.get(index)?;
    Ok(text.and_then(|text| serde_json::from_str(&text).ok()).unwrap_or(Value::Null))
}

fn project_from(row: &Row) -> rusqlite::Result<Project> {
    Ok(Project {
        project_id: row.get(0)?,
        title: row.get(1)?,
        has_custom_title: row.get(2)?,
        workspace_root: row.get(3)?,
        default_model_selection: json_column(row, 4)?,
        default_thread_env_mode: row.get(5)?,
        auto_pull: row.get(6)?,
        favicon_path: row.get(7)?,
        project_icon: json_column(row, 8)?,
        scripts: json_column(row, 9)?,
        tracked_folders: json_column(row, 10)?,
        pinned_at: row.get(11)?,
        archived_at: row.get(12)?,
        created_at: row.get(13)?,
        updated_at: row.get(14)?,
        deleted_at: row.get(15)?,
    })
}

fn json_text(value: &Value) -> Option<String> {
    (!value.is_null()).then(|| value.to_string())
}

fn index_message(conn: &Connection, thread_id: &str, message: &Value) -> rusqlite::Result<()> {
    let text = message["text"].as_str().unwrap_or_default();
    let text = &quotes_as_text(text);
    let is_said = matches!(message["role"].as_str(), Some("user" | "assistant"));
    if !is_said || text.is_empty() || message["streaming"] == true {
        return Ok(());
    }
    conn.prepare_cached("INSERT OR REPLACE INTO message_texts (message_id, thread_id, run_id, role, created_at, text, plain) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)")?.execute(params![
        message["id"].as_str(),
        thread_id,
        message["runId"].as_str(),
        message["role"].as_str(),
        message["createdAt"].as_str(),
        text,
        thread_search::plain(text)
    ])?;
    Ok(())
}

/// Keeps `message_texts` to what the thread shows: a rewind takes its runs' messages back.
fn index_event(conn: &Connection, thread_id: &str, event: &Value) -> rusqlite::Result<()> {
    let payload = &event["payload"];
    match event["type"].as_str() {
        Some("message.updated") => index_message(conn, thread_id, payload),
        Some("run.updated") if payload["status"] == "rolled_back" => {
            conn.execute("DELETE FROM message_texts WHERE run_id = ?1", [payload["id"].as_str()]).map(drop)
        }
        _ => Ok(()),
    }
}

fn index_stored_messages(conn: &Connection) -> rusqlite::Result<()> {
    let mut statement = conn.prepare("SELECT thread_id, projection_json FROM threads WHERE deleted = 0")?;
    let mut rows = statement.query([])?;
    while let Some(row) = rows.next()? {
        let (thread_id, projection): (String, Value) = (row.get(0)?, json_column(row, 1)?);
        let is_undone = |id: &Value| array(&projection, "runs").iter().any(|run| run["id"] == *id && run["status"] == "rolled_back");
        for message in array(&projection, "messages").iter().filter(|message| !is_undone(&message["runId"])) {
            index_message(conn, &thread_id, message)?;
        }
    }
    Ok(())
}

impl Store {
    /// Messages of active threads that hold every word, newest first.
    pub fn search_messages(&self, words: &[String]) -> rusqlite::Result<Vec<Found>> {
        if words.is_empty() {
            return Ok(Vec::new());
        }
        let holds: String = (1..=words.len()).map(|index| format!(" AND instr(m.plain, ?{index}) > 0")).collect();
        let conn = self.conn();
        let mut statement = conn.prepare_cached(&format!(
            "SELECT m.thread_id, t.project_id, m.message_id, m.role, m.created_at, m.text, m.plain FROM message_texts m \
             JOIN threads t ON t.thread_id = m.thread_id WHERE t.deleted = 0 AND t.archived = 0{holds} ORDER BY m.created_at DESC LIMIT {MAX_FOUND}"
        ))?;
        statement
            .query_map(params_from_iter(words), |row| {
                Ok(Found { thread_id: row.get(0)?, project_id: row.get(1)?, message_id: row.get(2)?, role: row.get(3)?, created_at: row.get(4)?, text: row.get(5)?, plain: row.get(6)? })
            })?
            .collect()
    }

    pub fn open(path: &Path) -> rusqlite::Result<Store> {
        let mut conn = Connection::open(path)?;
        conn.pragma_update(None, "journal_mode", "WAL")?;
        conn.pragma_update(None, "synchronous", "NORMAL")?;
        let version: usize = conn.pragma_query_value(None, "user_version", |row| row.get(0))?;
        for (index, migration) in MIGRATIONS.iter().enumerate().skip(version) {
            let tx = conn.transaction()?;
            tx.execute_batch(migration)?;
            if index + 1 == SEARCH_VERSION {
                index_stored_messages(&tx)?;
            }
            tx.pragma_update(None, "user_version", index + 1)?;
            tx.commit()?;
        }
        Ok(Store { conn: Mutex::new(conn) })
    }

    fn conn(&self) -> MutexGuard<'_, Connection> {
        self.conn.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    /// Runs `work` on the database, for the modules that keep tables of their own in it.
    pub fn with<T>(&self, work: impl FnOnce(&mut Connection) -> rusqlite::Result<T>) -> rusqlite::Result<T> {
        work(&mut self.conn())
    }

    /// Active projects, oldest first.
    pub fn projects(&self) -> rusqlite::Result<Vec<Project>> {
        let conn = self.conn();
        let mut statement = conn.prepare_cached(&format!(
            "SELECT {PROJECT_COLUMNS} FROM projects WHERE deleted_at IS NULL ORDER BY created_at, project_id"
        ))?;
        statement.query_map([], project_from)?.collect()
    }

    /// A project, deleted or not.
    pub fn project(&self, project_id: &str) -> rusqlite::Result<Option<Project>> {
        let conn = self.conn();
        let sql = format!("SELECT {PROJECT_COLUMNS} FROM projects WHERE project_id = ?1");
        conn.query_row(&sql, [project_id], project_from).optional()
    }

    pub fn active_by_root(&self, workspace_root: &str) -> rusqlite::Result<Option<Project>> {
        let conn = self.conn();
        let sql = format!("SELECT {PROJECT_COLUMNS} FROM projects WHERE workspace_root = ?1 AND deleted_at IS NULL LIMIT 1");
        conn.query_row(&sql, [workspace_root], project_from).optional()
    }

    pub fn receipt(&self, command_id: &str) -> rusqlite::Result<Option<Receipt>> {
        self.conn()
            .query_row("SELECT project_id, command_type, rejection_json FROM command_receipts WHERE command_id = ?1", [command_id], |row| {
                Ok(Receipt {
                    project_id: row.get(0)?,
                    command_type: row.get(1)?,
                    rejection: row.get::<_, Option<String>>(2)?.and_then(|text| serde_json::from_str(&text).ok()),
                })
            })
            .optional()
    }

    pub fn sequence(&self) -> rusqlite::Result<u64> {
        Self::current(&self.conn())
    }

    fn current(conn: &Connection) -> rusqlite::Result<u64> {
        conn.query_row("SELECT value FROM counters WHERE name = 'sequence'", [], |row| row.get(0))
    }

    /// Everything the shell shows, read together with the sequence it is current through:
    /// active projects, and the sidebar rows of active and archived threads.
    pub fn shell(&self) -> rusqlite::Result<(Vec<Project>, Vec<Value>, Vec<Value>, u64)> {
        let conn = self.conn();
        let mut statement = conn.prepare_cached(&format!(
            "SELECT {PROJECT_COLUMNS} FROM projects WHERE deleted_at IS NULL ORDER BY created_at, project_id"
        ))?;
        let projects = statement.query_map([], project_from)?.collect::<rusqlite::Result<Vec<_>>>()?;
        let mut statement = conn.prepare_cached("SELECT archived, shell_json FROM threads WHERE deleted = 0")?;
        let (mut active, mut archived) = (Vec::new(), Vec::new());
        for row in statement.query_map([], |row| Ok((row.get::<_, bool>(0)?, json_column(row, 1)?)))? {
            let (is_archived, shell) = row?;
            if is_archived { archived.push(shell) } else { active.push(shell) }
        }
        Ok((projects, active, archived, Self::current(&conn)?))
    }

    /// The shell rows of the threads, deleted or not, that have a worktree.
    pub fn worktree_threads(&self) -> rusqlite::Result<Vec<Value>> {
        let conn = self.conn();
        let mut statement = conn.prepare_cached("SELECT shell_json FROM threads WHERE json_extract(shell_json, '$.worktreePath') IS NOT NULL")?;
        statement.query_map([], |row| json_column(row, 0))?.collect()
    }

    /// A thread's projection, deleted or not, with the sequence it is current through.
    pub fn thread(&self, thread_id: &str) -> rusqlite::Result<Option<(Value, u64)>> {
        let conn = self.conn();
        let projection = conn
            .query_row("SELECT projection_json FROM threads WHERE thread_id = ?1", [thread_id], |row| json_column(row, 0))
            .optional()?;
        projection.map(|projection| Ok((projection, Self::current(&conn)?))).transpose()
    }

    /// Whether a thread that is not deleted names `id` anywhere.
    pub fn is_mentioned(&self, id: &str) -> rusqlite::Result<bool> {
        self.conn().query_row("SELECT EXISTS (SELECT 1 FROM threads WHERE deleted = 0 AND instr(projection_json, ?1) > 0)", [id], |row| row.get(0))
    }

    pub fn app_notes(&self, thread_id: &str) -> rusqlite::Result<Vec<AppNote>> {
        let conn = self.conn();
        let mut statement = conn.prepare_cached("SELECT item_id, text, updated_at, told FROM app_notes WHERE thread_id = ?1 ORDER BY updated_at, item_id")?;
        statement.query_map([thread_id], |row| Ok(AppNote { item_id: row.get(0)?, text: row.get(1)?, updated_at: row.get(2)?, told: row.get(3)? }))?.collect()
    }

    /// Replaces the note of the app; an empty text removes it.
    pub fn set_app_note(&self, thread_id: &str, item_id: &str, text: &str, at: &str) -> rusqlite::Result<()> {
        let conn = self.conn();
        if text.trim().is_empty() {
            return conn.execute("DELETE FROM app_notes WHERE thread_id = ?1 AND item_id = ?2", [thread_id, item_id]).map(drop);
        }
        let set = "INSERT INTO app_notes (thread_id, item_id, text, updated_at) VALUES (?1, ?2, ?3, ?4) \
             ON CONFLICT DO UPDATE SET told = CASE WHEN text = excluded.text THEN told END, text = excluded.text, updated_at = excluded.updated_at";
        conn.execute(set, [thread_id, item_id, text, at]).map(drop)
    }

    /// The agent's conversation `native` was told `note`, unless the app has changed it since.
    pub fn told_app_note(&self, thread_id: &str, note: &AppNote, native: &str) -> rusqlite::Result<()> {
        self.conn().execute("UPDATE app_notes SET told = ?1 WHERE thread_id = ?2 AND item_id = ?3 AND text = ?4", [native, thread_id, &note.item_id, &note.text]).map(drop)
    }

    pub fn forget_app_notes(&self, thread_id: &str) -> rusqlite::Result<()> {
        self.conn().execute("DELETE FROM app_notes WHERE thread_id = ?1", [thread_id]).map(drop)
    }

    /// The thread's events after `after`, and the sequence the read is current through.
    pub fn thread_events(&self, thread_id: &str, after: u64) -> rusqlite::Result<(Vec<(u64, Value)>, u64)> {
        let conn = self.conn();
        let mut statement =
            conn.prepare_cached("SELECT sequence, event_json FROM thread_events WHERE thread_id = ?1 AND sequence > ?2 ORDER BY sequence")?;
        let events = statement
            .query_map(params![thread_id, after], |row| Ok((row.get(0)?, json_column(row, 1)?)))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok((events, Self::current(&conn)?))
    }

    /// Ids of the threads a project still has, archived ones included.
    pub fn project_threads(&self, project_id: &str) -> rusqlite::Result<Vec<String>> {
        let conn = self.conn();
        // Newest first: a fork goes before the thread it shows the start of.
        let mut statement = conn.prepare_cached("SELECT thread_id FROM threads WHERE project_id = ?1 AND deleted = 0 ORDER BY json_extract(shell_json, '$.createdAt') DESC")?;
        statement.query_map([project_id], |row| row.get(0))?.collect()
    }

    /// Projections of threads whose sidebar row shows a run still going.
    pub fn threads_with_active_run(&self) -> rusqlite::Result<Vec<Value>> {
        let conn = self.conn();
        let mut statement = conn.prepare_cached(
            "SELECT projection_json FROM threads WHERE deleted = 0 AND json_extract(shell_json, '$.activeRunId') IS NOT NULL",
        )?;
        statement.query_map([], |row| json_column(row, 0))?.collect()
    }

    /// Whether an agent works on some thread, or past the end of a run. `waiting`: an agent that
    /// waits for the user counts too.
    pub fn agents_work(&self, waiting: bool) -> rusqlite::Result<bool> {
        let conn = self.conn();
        let mut statement = conn.prepare_cached(
            "SELECT EXISTS (SELECT 1 FROM threads WHERE deleted = 0 AND (json_array_length(shell_json, '$.pendingBackgroundTasks') > 0 \
             OR json_extract(shell_json, '$.activityRunStatus') IN ('preparing', 'starting', 'running') OR (?1 AND json_extract(shell_json, '$.activeRunId') IS NOT NULL)))",
        )?;
        statement.query_row([waiting], |row| row.get(0))
    }

    /// Threads whose last run a usage limit stopped.
    pub fn limited_threads(&self) -> rusqlite::Result<Vec<String>> {
        let conn = self.conn();
        let mut statement = conn.prepare_cached(
            "SELECT thread_id FROM threads WHERE deleted = 0 AND archived = 0 AND json_extract(shell_json, '$.lastErrorClass') = 'usage_limit'",
        )?;
        statement.query_map([], |row| row.get(0))?.collect()
    }

    /// Threads that show background work: tasks past a run's end, or a subagent's own work.
    pub fn threads_with_background_work(&self) -> rusqlite::Result<Vec<String>> {
        let conn = self.conn();
        let mut statement = conn.prepare_cached(
            "SELECT thread_id FROM threads WHERE deleted = 0 AND (json_array_length(shell_json, '$.pendingBackgroundTasks') > 0 \
             OR json_extract(shell_json, '$.activityRunStatus') IS NOT NULL)",
        )?;
        statement.query_map([], |row| row.get(0))?.collect()
    }

    /// The threads that live inside `parent`, archived ones included: its subagents and side chats.
    pub fn nested_threads(&self, parent: &str) -> rusqlite::Result<Vec<String>> {
        let conn = self.conn();
        let mut statement = conn.prepare_cached(
            "SELECT thread_id FROM threads WHERE deleted = 0 AND json_extract(shell_json, '$.lineage.parentThreadId') = ?1 \
             AND (json_extract(shell_json, '$.lineage.relationshipToParent') = 'subagent' OR json_extract(shell_json, '$.lineage.sideChat') = 1)",
        )?;
        statement.query_map([parent], |row| row.get(0))?.collect()
    }

    /// Deleted threads that still hold their conversation.
    pub fn unpurged_threads(&self) -> rusqlite::Result<Vec<String>> {
        let conn = self.conn();
        let mut statement = conn.prepare_cached("SELECT thread_id FROM threads WHERE deleted = 1 AND purged = 0")?;
        statement.query_map([], |row| row.get(0))?.collect()
    }

    /// The deleted threads whose conversation can go now that `thread_id` is deleted: itself, and
    /// the deleted sources only it still needed. A live fork needs its source, through any chain
    /// of forks, and so does a merge its target's agent has not been told of.
    pub fn purgeable_threads(&self, thread_id: &str) -> rusqlite::Result<Vec<String>> {
        let conn = self.conn();
        let mut statement = conn.prepare_cached(
            "WITH RECURSIVE forks(id, source) AS (
                 SELECT thread_id, json_extract(shell_json, '$.forkedFrom.threadId') FROM threads WHERE json_extract(shell_json, '$.forkedFrom.type') = 'run'
             ), needed(id) AS (
                 SELECT source FROM forks JOIN threads ON thread_id = id WHERE deleted = 0
                 UNION SELECT source FROM needed JOIN forks USING (id)
             ), candidate(id) AS (
                 SELECT ?1 UNION SELECT source FROM candidate JOIN forks USING (id)
             )
             SELECT t.thread_id FROM candidate JOIN threads t ON t.thread_id = candidate.id
             WHERE t.deleted = 1 AND t.purged = 0 AND t.thread_id NOT IN (SELECT id FROM needed WHERE id IS NOT NULL) AND NOT EXISTS (
                 SELECT 1 FROM threads target, json_each(target.projection_json, '$.contextTransfers') transfer
                 WHERE target.thread_id = json_extract(t.shell_json, '$.lineage.parentThreadId') AND target.deleted = 0
                   AND json_extract(transfer.value, '$.type') = 'merge_back' AND json_extract(transfer.value, '$.status') = 'pending'
                   AND json_extract(transfer.value, '$.sourceThreadId') = t.thread_id)",
        )?;
        statement.query_map([thread_id], |row| row.get(0))?.collect()
    }

    /// Leaves of a deleted thread only the record that it was, titled `title`: `projection` and
    /// `shell` replace what it held, and a client that comes back still reads the deletion.
    pub fn purge_thread(&self, thread_id: &str, title: &str, projection: &Value, shell: &Value) -> rusqlite::Result<()> {
        let mut conn = self.conn();
        let tx = conn.transaction()?;
        tx.execute("DELETE FROM message_texts WHERE thread_id = ?1", [thread_id])?;
        tx.execute("DELETE FROM app_notes WHERE thread_id = ?1", [thread_id])?;
        tx.execute("DELETE FROM thread_events WHERE thread_id = ?1 AND json_extract(event_json, '$.type') NOT IN ('thread.created', 'thread.deleted')", [thread_id])?;
        tx.execute(
            "UPDATE thread_events SET event_json = json_remove(json_set(event_json, '$.payload.title', ?2, '$.payload.titleRegeneration', NULL), '$.inherited') WHERE thread_id = ?1",
            [thread_id, title],
        )?;
        tx.execute(
            "UPDATE threads SET purged = 1, projection_json = ?2, shell_json = ?3 WHERE thread_id = ?1",
            params![thread_id, projection.to_string(), shell.to_string()],
        )?;
        tx.commit()
    }

    /// The open tasks agents handed to others through Zerux: parent thread, task, child thread.
    pub fn delegated_tasks(&self) -> rusqlite::Result<Vec<(String, String, String)>> {
        let conn = self.conn();
        let mut statement = conn.prepare_cached(
            "SELECT thread_id, json_extract(task.value, '$.id'), json_extract(task.value, '$.childThreadId') \
             FROM threads, json_each(projection_json, '$.subagents') AS task \
             WHERE deleted = 0 AND json_extract(task.value, '$.origin') = 'app_owned' AND json_extract(task.value, '$.status') = 'running'",
        )?;
        statement.query_map([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))?.collect()
    }

    /// Threads whose title was being written, with the command that asked for it.
    pub fn pending_titles(&self) -> rusqlite::Result<Vec<(String, String)>> {
        let conn = self.conn();
        let mut statement = conn.prepare_cached(
            "SELECT thread_id, json_extract(shell_json, '$.titleRegeneration.requestId') AS request FROM threads WHERE deleted = 0 AND request IS NOT NULL",
        )?;
        statement.query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?.collect()
    }

    pub fn thread_receipt(&self, command_id: &str) -> rusqlite::Result<Option<ThreadReceipt>> {
        self.conn()
            .query_row(
                "SELECT thread_id, command_type, sequence, rejection_json FROM thread_receipts WHERE command_id = ?1",
                [command_id],
                |row| {
                    let rejection: Option<String> = row.get(3)?;
                    Ok(ThreadReceipt {
                        thread_id: row.get(0)?,
                        command_type: row.get(1)?,
                        outcome: match rejection {
                            Some(text) => Err(serde_json::from_str(&text).unwrap_or(Value::Null)),
                            None => Ok(row.get(2)?),
                        },
                    })
                },
            )
            .optional()
    }

    /// Records a thread command's outcome in one transaction: the receipt (when the command has
    /// an id) and, for an accepted one, its events under the next sequence numbers and the
    /// thread as it now is. Returns the events' sequence numbers.
    pub fn commit_thread(&self, receipt: Option<(&str, &str)>, write: Result<&ThreadWrite, (&str, &Value)>) -> rusqlite::Result<Vec<u64>> {
        let mut conn = self.conn();
        let tx = conn.transaction()?;
        let mut sequences = Vec::new();
        match write {
            Ok(write) => {
                for event in write.events {
                    let sequence: u64 =
                        tx.query_row("UPDATE counters SET value = value + 1 WHERE name = 'sequence' RETURNING value", [], |row| row.get(0))?;
                    tx.execute(
                        "INSERT INTO thread_events (sequence, thread_id, event_json) VALUES (?1, ?2, ?3)",
                        params![sequence, write.thread_id, event.to_string()],
                    )?;
                    sequences.push(sequence);
                    index_event(&tx, write.thread_id, event)?;
                }
                tx.execute(
                    "INSERT OR REPLACE INTO threads (thread_id, project_id, archived, deleted, projection_json, shell_json) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                    params![write.thread_id, write.project_id, write.archived, write.deleted, write.projection.to_string(), write.shell.to_string()],
                )?;
                if let Some((command_id, command_type)) = receipt {
                    tx.execute(
                        "INSERT INTO thread_receipts (command_id, thread_id, command_type, sequence) VALUES (?1, ?2, ?3, ?4)",
                        params![command_id, write.thread_id, command_type, Self::current(&tx)?],
                    )?;
                }
            }
            Err((thread_id, rejection)) => {
                if let Some((command_id, command_type)) = receipt {
                    tx.execute(
                        "INSERT INTO thread_receipts (command_id, thread_id, command_type, rejection_json) VALUES (?1, ?2, ?3, ?4)",
                        params![command_id, thread_id, command_type, rejection.to_string()],
                    )?;
                }
            }
        }
        tx.commit()?;
        Ok(sequences)
    }

    /// Saves the outcome of a command in one transaction: the receipt, and for an accepted one the
    /// new row and the next sequence number, which it returns.
    pub fn commit(&self, command_id: &str, command_type: &str, project_id: &str, outcome: Result<&Project, &Value>) -> rusqlite::Result<Option<u64>> {
        let mut conn = self.conn();
        let tx = conn.transaction()?;
        let rejection = outcome.err().map(Value::to_string);
        tx.execute(
            "INSERT INTO command_receipts (command_id, project_id, command_type, rejection_json) VALUES (?1, ?2, ?3, ?4)",
            params![command_id, project_id, command_type, rejection],
        )?;
        let sequence = match outcome {
            Err(_) => None,
            Ok(project) => {
                tx.execute(
                    &format!(
                        "INSERT OR REPLACE INTO projects ({PROJECT_COLUMNS}) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16)"
                    ),
                    params![
                        project.project_id,
                        project.title,
                        project.has_custom_title,
                        project.workspace_root,
                        json_text(&project.default_model_selection),
                        project.default_thread_env_mode,
                        project.auto_pull,
                        project.favicon_path,
                        json_text(&project.project_icon),
                        project.scripts.to_string(),
                        project.tracked_folders.to_string(),
                        project.pinned_at,
                        project.archived_at,
                        project.created_at,
                        project.updated_at,
                        project.deleted_at,
                    ],
                )?;
                Some(tx.query_row("UPDATE counters SET value = value + 1 WHERE name = 'sequence' RETURNING value", [], |row| row.get(0))?)
            }
        };
        tx.commit()?;
        Ok(sequence)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn project(id: &str, root: &str) -> Project {
        Project {
            project_id: id.into(),
            title: "Demo".into(),
            has_custom_title: false,
            workspace_root: root.into(),
            default_model_selection: Value::Null,
            default_thread_env_mode: None,
            auto_pull: false,
            favicon_path: None,
            project_icon: json!({ "kind": "emoji", "emoji": "🦀" }),
            scripts: json!([]),
            tracked_folders: json!([]),
            pinned_at: None,
            archived_at: None,
            created_at: "2026-12-22T00:00:00.000Z".into(),
            updated_at: "2026-12-22T00:00:00.000Z".into(),
            deleted_at: None,
        }
    }

    #[test]
    fn commits_survive_reopening_and_count_the_sequence() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("zerux.sqlite");
        let store = Store::open(&path).unwrap();
        let first = project("p1", "/a");
        assert_eq!(store.commit("c1", "project.create", "p1", Ok(&first)).unwrap(), Some(1));
        let rejection = json!({ "_tag": "ProjectWorkspaceConflictError", "message": "taken" });
        assert_eq!(store.commit("c2", "project.create", "p2", Err(&rejection)).unwrap(), None);
        drop(store);

        let store = Store::open(&path).unwrap();
        assert_eq!(store.sequence().unwrap(), 1);
        assert_eq!(store.projects().unwrap(), vec![first.clone()]);
        assert_eq!(store.active_by_root("/a").unwrap(), Some(first.clone()));
        assert_eq!(store.receipt("c2").unwrap().unwrap().rejection, Some(rejection));
        assert!(store.receipt("c1").unwrap().unwrap().rejection.is_none());
        // A command id is used once.
        assert!(store.commit("c1", "project.create", "p1", Ok(&first)).is_err());

        let deleted = Project { deleted_at: Some("2026-12-22T00:00:01.000Z".into()), ..first };
        assert_eq!(store.commit("c3", "project.delete", "p1", Ok(&deleted)).unwrap(), Some(2));
        assert!(store.projects().unwrap().is_empty());
        assert_eq!(store.active_by_root("/a").unwrap(), None);
        assert_eq!(store.project("p1").unwrap(), Some(deleted));
    }
}
