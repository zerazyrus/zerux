//! The accounts' computers, kept in SQLite. A token is kept only as its hash.

use std::path::Path;
use std::sync::{Mutex, MutexGuard};

use rusqlite::{Connection, OptionalExtension, Row, params};

#[derive(Clone, Debug)]
pub struct Computer {
    pub id: String,
    /// Google's number for the account; an address can move to someone else.
    pub account: String,
    pub email: String,
    pub environment_id: String,
    pub name: String,
    pub os: String,
    /// The first part of its host name.
    pub label: String,
    /// The number to compare while it waits; none once it was let in.
    pub waiting: Option<String>,
    pub allowed: bool,
}

pub struct Store(Mutex<Connection>);

const COLUMNS: &str = "id, account, email, environment_id, name, os, label, waiting, allowed";

fn read(row: &Row) -> rusqlite::Result<Computer> {
    Ok(Computer {
        id: row.get(0)?,
        account: row.get(1)?,
        email: row.get(2)?,
        environment_id: row.get(3)?,
        name: row.get(4)?,
        os: row.get(5)?,
        label: row.get(6)?,
        waiting: row.get(7)?,
        allowed: row.get(8)?,
    })
}

impl Store {
    pub fn open(path: &Path) -> rusqlite::Result<Store> {
        let conn = Connection::open(path)?;
        conn.pragma_update(None, "journal_mode", "WAL")?;
        conn.execute_batch(
            "CREATE TABLE IF NOT EXISTS computers (
                id TEXT PRIMARY KEY,
                token_hash TEXT NOT NULL UNIQUE,
                account TEXT NOT NULL,
                email TEXT NOT NULL,
                environment_id TEXT NOT NULL,
                name TEXT NOT NULL,
                os TEXT NOT NULL,
                label TEXT NOT NULL,
                waiting TEXT,
                allowed INTEGER NOT NULL DEFAULT 0,
                seen_at INTEGER NOT NULL
            )",
        )?;
        Ok(Store(Mutex::new(conn)))
    }

    fn conn(&self) -> MutexGuard<'_, Connection> {
        self.0.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    /// Adds a computer. The first of an account needs nobody to let it in: `waiting` is cleared.
    pub fn add(&self, computer: &mut Computer, token_hash: &str, now: i64) -> rusqlite::Result<()> {
        let mut conn = self.conn();
        let tx = conn.transaction()?;
        // Signing in again without an answer leaves no second request.
        tx.execute("DELETE FROM computers WHERE account = ?1 AND environment_id = ?2 AND waiting IS NOT NULL", params![computer.account, computer.environment_id])?;
        let others: i64 = tx.query_row("SELECT count(*) FROM computers WHERE account = ?1 AND waiting IS NULL", [&computer.account], |row| row.get(0))?;
        if others == 0 {
            computer.waiting = None;
        }
        tx.execute(
            "INSERT INTO computers (id, token_hash, account, email, environment_id, name, os, label, waiting, seen_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
            params![computer.id, token_hash, computer.account, computer.email, computer.environment_id, computer.name, computer.os, computer.label, computer.waiting, now],
        )?;
        tx.commit()
    }

    pub fn by_token(&self, token_hash: &str) -> rusqlite::Result<Option<Computer>> {
        self.conn().query_row(&format!("SELECT {COLUMNS} FROM computers WHERE token_hash = ?1"), [token_hash], read).optional()
    }

    pub fn of_account(&self, account: &str) -> rusqlite::Result<Vec<Computer>> {
        self.conn().prepare(&format!("SELECT {COLUMNS} FROM computers WHERE account = ?1 ORDER BY rowid"))?.query_map([account], read)?.collect()
    }

    /// The computer other devices reach by the name, if it was let in and lets them.
    pub fn by_label(&self, label: &str) -> rusqlite::Result<Option<Computer>> {
        self.conn().query_row(&format!("SELECT {COLUMNS} FROM computers WHERE label = ?1 AND waiting IS NULL AND allowed"), [label], read).optional()
    }

    pub fn labels(&self) -> rusqlite::Result<Vec<String>> {
        self.conn().prepare("SELECT DISTINCT label FROM computers WHERE waiting IS NULL AND allowed")?.query_map([], |row| row.get(0))?.collect()
    }

    /// Lets a waiting computer in. What the same Zerux had before under this account goes, and is returned.
    pub fn approve(&self, computer: &Computer) -> rusqlite::Result<Vec<String>> {
        let mut conn = self.conn();
        let tx = conn.transaction()?;
        let old = tx
            .prepare("SELECT id FROM computers WHERE account = ?1 AND environment_id = ?2 AND id <> ?3")?
            .query_map(params![computer.account, computer.environment_id, computer.id], |row| row.get(0))?
            .collect::<Result<Vec<String>, _>>()?;
        for id in &old {
            tx.execute("DELETE FROM computers WHERE id = ?1", [id])?;
        }
        tx.execute("UPDATE computers SET waiting = NULL WHERE id = ?1", [&computer.id])?;
        tx.commit()?;
        Ok(old)
    }

    pub fn set_allowed(&self, id: &str, allowed: bool) -> rusqlite::Result<()> {
        self.conn().execute("UPDATE computers SET allowed = ?2 WHERE id = ?1", params![id, allowed]).map(drop)
    }

    pub fn seen(&self, id: &str, now: i64) -> rusqlite::Result<()> {
        self.conn().execute("UPDATE computers SET seen_at = ?2 WHERE id = ?1", params![id, now]).map(drop)
    }

    pub fn remove(&self, id: &str) -> rusqlite::Result<()> {
        self.conn().execute("DELETE FROM computers WHERE id = ?1", [id]).map(drop)
    }

    /// Forgets computers not seen since then.
    pub fn expire(&self, before: i64) -> rusqlite::Result<usize> {
        self.conn().execute("DELETE FROM computers WHERE seen_at < ?1", [before])
    }

    pub fn forget(&self, email: &str) -> rusqlite::Result<usize> {
        self.conn().execute("DELETE FROM computers WHERE email = ?1 COLLATE NOCASE", [email])
    }
}
