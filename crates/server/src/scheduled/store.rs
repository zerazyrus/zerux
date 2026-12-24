//! The scheduled tasks as stored: one row per task, plus what webhook tasks keep about their
//! requests. Each function is one transaction, so an edit never lands between a read and the
//! write that follows from it.

use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::schedule::parse_iso;

/// Made on the first use; the tables belong to this module alone.
pub const TABLES: &str = "
    CREATE TABLE IF NOT EXISTS scheduled_tasks (
        task_id TEXT PRIMARY KEY,
        created_at TEXT NOT NULL,
        thread_id TEXT,
        next_run_ms INTEGER,
        task_json TEXT NOT NULL
    );
    CREATE TABLE IF NOT EXISTS scheduled_webhook_deliveries (
        delivery_id TEXT PRIMARY KEY,
        task_id TEXT NOT NULL,
        bucket TEXT NOT NULL,
        delivery_json TEXT NOT NULL
    );
    CREATE INDEX IF NOT EXISTS scheduled_webhook_deliveries_task ON scheduled_webhook_deliveries (task_id, bucket);
    CREATE TABLE IF NOT EXISTS scheduled_webhook_replay_keys (
        task_id TEXT NOT NULL,
        replay_key TEXT NOT NULL,
        delivery_id TEXT NOT NULL,
        expires_ms INTEGER NOT NULL,
        PRIMARY KEY (task_id, replay_key)
    );
    CREATE TABLE IF NOT EXISTS scheduled_webhook_pending (
        delivery_id TEXT PRIMARY KEY,
        task_id TEXT NOT NULL,
        task_created_at TEXT NOT NULL,
        coalesce_key TEXT NOT NULL,
        due_ms INTEGER NOT NULL,
        request_json TEXT NOT NULL
    );
";

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Task {
    pub id: String,
    pub title: String,
    pub prompt: String,
    pub enabled: bool,
    pub schedule: Value,
    pub project_id: String,
    pub thread_id: Option<String>,
    pub thread_mode: String,
    pub send_mode: String,
    pub workspace_strategy: Value,
    pub model_selection: Value,
    pub runtime_mode: String,
    pub interaction_mode: String,
    pub created_by: String,
    pub creation_source: String,
    pub created_at: String,
    pub updated_at: String,
    pub next_run_at: Option<String>,
    pub last_run_at: Option<String>,
    pub last_run_status: String,
    pub last_run_error: Option<String>,
    pub last_run_queued: bool,
    pub run_count: u64,
    pub gate_script: Option<String>,
    /// The last part of a webhook task's address.
    pub token: Option<String>,
    /// Signs a webhook task's requests.
    pub secret: Option<String>,
    /// The last run's message, while its turn has not ended.
    pub pending: Option<Pending>,
    /// The webhook request the last run answers.
    pub delivery: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Pending {
    pub thread_id: String,
    pub message_id: String,
}

impl Task {
    /// The task as the UI reads it.
    pub fn wire(&self) -> Value {
        let mut value = json!(self);
        let Some(fields) = value.as_object_mut() else { return value };
        for private in ["token", "secret", "pending", "delivery"] {
            fields.remove(private);
        }
        if self.gate_script.is_none() {
            fields.remove("gateScript");
        }
        if !self.last_run_queued {
            fields.remove("lastRunQueued");
        }
        if self.pending.is_some() {
            fields.insert("lastRunInProgress".into(), json!(true));
        }
        if let Some(token) = &self.token {
            let id: String = self.id.bytes().map(|b| if b.is_ascii_alphanumeric() || b"-_.!~*'()".contains(&b) { char::from(b).to_string() } else { format!("%{b:02X}") }).collect();
            fields.insert("webhook".into(), json!({ "path": format!("/api/hooks/{id}/{token}"), "url": null, "hasSecret": self.secret.is_some() }));
        }
        value
    }

    pub fn is_webhook(&self) -> bool {
        self.schedule["type"] == "webhook"
    }

    pub fn running(&self) -> bool {
        self.last_run_status == "running"
    }

    fn due_ms(&self) -> Option<i64> {
        self.next_run_at.as_deref().filter(|_| self.enabled && !self.running()).and_then(parse_iso)
    }
}

type Result<T> = rusqlite::Result<T>;

fn decode(text: &str) -> Option<Task> {
    serde_json::from_str(text).map_err(|error| eprintln!("[scheduled] unreadable task: {error}")).ok()
}

/// Every task, newest first; an edit or run does not move it in the list.
pub fn all(conn: &Connection) -> Result<Vec<Task>> {
    let mut statement = conn.prepare_cached("SELECT task_json FROM scheduled_tasks ORDER BY created_at DESC, task_id")?;
    let texts = statement.query_map([], |row| row.get::<_, String>(0))?.collect::<Result<Vec<_>>>()?;
    Ok(texts.iter().filter_map(|text| decode(text)).collect())
}

pub fn find(conn: &Connection, id: &str) -> Result<Option<Task>> {
    let text: Option<String> = conn.query_row("SELECT task_json FROM scheduled_tasks WHERE task_id = ?1", [id], |row| row.get(0)).optional()?;
    Ok(text.and_then(|text| decode(&text)))
}

pub fn save(conn: &Connection, task: &Task) -> Result<()> {
    conn.execute(
        "INSERT OR REPLACE INTO scheduled_tasks (task_id, created_at, thread_id, next_run_ms, task_json) VALUES (?1, ?2, ?3, ?4, ?5)",
        params![task.id, task.created_at, task.thread_id, task.due_ms(), json!(task).to_string()],
    )
    .map(drop)
}

/// Changes the task when it is there and `change` agrees; returns it as it then is.
pub fn update(conn: &mut Connection, id: &str, change: impl FnOnce(&mut Task) -> bool) -> Result<Option<Task>> {
    let tx = conn.transaction()?;
    let Some(mut task) = find(&tx, id)? else { return Ok(None) };
    if !change(&mut task) {
        return Ok(None);
    }
    save(&tx, &task)?;
    tx.commit()?;
    Ok(Some(task))
}

pub fn delete(conn: &mut Connection, id: &str) -> Result<()> {
    let tx = conn.transaction()?;
    for table in ["scheduled_tasks", "scheduled_webhook_deliveries", "scheduled_webhook_replay_keys", "scheduled_webhook_pending"] {
        tx.execute(&format!("DELETE FROM {table} WHERE task_id = ?1"), [id])?;
    }
    tx.commit()
}

pub fn bound_to(conn: &Connection, thread_id: &str) -> Result<Vec<String>> {
    conn.prepare_cached("SELECT task_id FROM scheduled_tasks WHERE thread_id = ?1")?.query_map([thread_id], |row| row.get(0))?.collect()
}

/// Tasks with a run ahead and when, and webhook tasks with a coalescing window and its end.
pub type Due = Vec<(String, i64)>;

pub fn due(conn: &Connection) -> Result<(Due, Due)> {
    let read = |sql: &str| conn.prepare_cached(sql)?.query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?.collect::<Result<Due>>();
    Ok((
        read("SELECT task_id, next_run_ms FROM scheduled_tasks WHERE next_run_ms IS NOT NULL")?,
        read("SELECT task_id, MIN(due_ms) FROM scheduled_webhook_pending GROUP BY task_id")?,
    ))
}

/// Requests held for a run beside the ordinary ones, so that floods of them never push those out.
fn bucket(outcome: &str, too_long: bool) -> (&'static str, u32) {
    match outcome {
        "filtered" => ("filtered", 20),
        "duplicate" | "coalesced" | "rate_limited" => ("dedupe", 20),
        _ if too_long => ("dedupe", 20),
        _ => ("main", 50),
    }
}

/// Logs a request, and drops the oldest past what is kept.
pub fn record_delivery(conn: &Connection, delivery: &Value) -> Result<()> {
    let text = |key: &str| delivery[key].as_str().unwrap_or_default().to_owned();
    let (bucket, keep) = bucket(&text("outcome"), delivery["error"] == super::hooks::PROMPT_TOO_LONG);
    conn.execute(
        "INSERT OR REPLACE INTO scheduled_webhook_deliveries (delivery_id, task_id, bucket, delivery_json) VALUES (?1, ?2, ?3, ?4)",
        params![text("id"), text("taskId"), bucket, delivery.to_string()],
    )?;
    conn.execute(
        "DELETE FROM scheduled_webhook_deliveries WHERE task_id = ?1 AND bucket = ?2 AND delivery_id NOT IN (
            SELECT delivery_id FROM scheduled_webhook_deliveries WHERE task_id = ?1 AND bucket = ?2
            ORDER BY delivery_json ->> '$.receivedAt' DESC, rowid DESC LIMIT ?3)",
        params![text("taskId"), bucket, keep],
    )
    .map(drop)
}

pub fn change_delivery(conn: &Connection, delivery_id: &str, change: impl FnOnce(&mut Value)) -> Result<()> {
    let text: Option<String> = conn.query_row("SELECT delivery_json FROM scheduled_webhook_deliveries WHERE delivery_id = ?1", [delivery_id], |row| row.get(0)).optional()?;
    let Some(mut delivery) = text.and_then(|text| serde_json::from_str::<Value>(&text).ok()) else { return Ok(()) };
    change(&mut delivery);
    record_delivery(conn, &delivery)
}

const PENDING_WINDOW: &str = "EXISTS (SELECT 1 FROM scheduled_webhook_pending p WHERE p.delivery_id = d.delivery_id)";

fn delivery_from(row: &rusqlite::Row) -> Result<Value> {
    let mut delivery: Value = serde_json::from_str(&row.get::<_, String>(0)?).unwrap_or(Value::Null);
    if delivery["outcome"] == "accepted" {
        delivery["pendingWindow"] = json!(row.get::<_, bool>(1)?);
    }
    Ok(delivery)
}

/// The logged requests without their contents, newest first.
pub fn deliveries(conn: &Connection, task_id: &str) -> Result<Vec<Value>> {
    conn.prepare_cached(&format!(
        "SELECT json_remove(delivery_json, '$.body', '$.headers', '$.query', '$.renderedPrompt', '$.bodyTruncated'), {PENDING_WINDOW}
         FROM scheduled_webhook_deliveries d WHERE task_id = ?1 ORDER BY delivery_json ->> '$.receivedAt' DESC, rowid DESC"
    ))?
    .query_map([task_id], delivery_from)?
    .collect()
}

pub fn delivery(conn: &Connection, task_id: &str, delivery_id: &str) -> Result<Option<Value>> {
    let sql = format!("SELECT delivery_json, {PENDING_WINDOW} FROM scheduled_webhook_deliveries d WHERE task_id = ?1 AND delivery_id = ?2");
    conn.query_row(&sql, [task_id, delivery_id], delivery_from).optional()
}

/// A request with this key ran within the last week.
pub fn replayed(conn: &Connection, task_id: &str, key: &str, now: i64) -> Result<bool> {
    conn.query_row("SELECT EXISTS (SELECT 1 FROM scheduled_webhook_replay_keys WHERE task_id = ?1 AND replay_key = ?2 AND expires_ms > ?3)", params![task_id, key, now], |row| row.get(0))
}

pub fn claim_replay(conn: &Connection, task_id: &str, key: &str, delivery_id: &str, now: i64) -> Result<()> {
    const WEEK_MS: i64 = 7 * 24 * 60 * 60 * 1000;
    conn.execute("DELETE FROM scheduled_webhook_replay_keys WHERE expires_ms <= ?1", [now])?;
    conn.execute(
        "INSERT OR REPLACE INTO scheduled_webhook_replay_keys (task_id, replay_key, delivery_id, expires_ms) VALUES (?1, ?2, ?3, ?4)",
        params![task_id, key, delivery_id, now + WEEK_MS],
    )
    .map(drop)
}

/// The request never ran, so its sender may send it again.
pub fn fail_delivery(conn: &mut Connection, delivery_id: &str, error: &str) -> Result<()> {
    let tx = conn.transaction()?;
    change_delivery(&tx, delivery_id, |delivery| {
        delivery["outcome"] = json!("dispatch_failed");
        delivery["error"] = json!(error);
    })?;
    tx.execute("DELETE FROM scheduled_webhook_replay_keys WHERE delivery_id = ?1", [delivery_id])?;
    tx.commit()
}

/// The open window of requests with this key.
pub fn open_window(conn: &Connection, task_id: &str, key: &str, now: i64) -> Result<Option<String>> {
    conn.query_row("SELECT delivery_id FROM scheduled_webhook_pending WHERE task_id = ?1 AND coalesce_key = ?2 AND due_ms > ?3", params![task_id, key, now], |row| row.get(0)).optional()
}

pub struct Window {
    pub delivery_id: String,
    pub task_created_at: String,
    pub request: String,
}

/// The first window of the task that has ended.
pub fn ended_window(conn: &Connection, task_id: &str, now: i64) -> Result<Option<Window>> {
    conn.query_row(
        "SELECT delivery_id, task_created_at, request_json FROM scheduled_webhook_pending WHERE task_id = ?1 AND due_ms <= ?2 ORDER BY due_ms, rowid LIMIT 1",
        params![task_id, now],
        |row| Ok(Window { delivery_id: row.get(0)?, task_created_at: row.get(1)?, request: row.get(2)? }),
    )
    .optional()
}

pub fn has_window(conn: &Connection, delivery_id: &str) -> Result<bool> {
    conn.query_row("SELECT EXISTS (SELECT 1 FROM scheduled_webhook_pending WHERE delivery_id = ?1)", [delivery_id], |row| row.get(0))
}
