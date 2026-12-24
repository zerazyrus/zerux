//! What Antigravity keeps of its conversations. It tells the client of an upstream error as a
//! message of the agent's and an ordinary end of turn; only its own log says that it was one.

use std::path::PathBuf;

use rusqlite::{Connection, OpenFlags, OptionalExtension};

use crate::agent::Failure;
use crate::limit_recovery::antigravity_limit;

/// `CORTEX_STEP_TYPE_ERROR_MESSAGE`.
const ERROR: i64 = 17;
/// The error leads its record; a stack trace follows.
const MAX_ERROR: i64 = 16_384;

fn open(session: &str) -> Option<Connection> {
    if session.is_empty() || !session.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_') {
        return None;
    }
    let path = PathBuf::from(std::env::var_os("HOME")?).join(".gemini/antigravity-cli/conversations").join(format!("{session}.db"));
    Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX).ok()
}

/// The last step of the conversation, to tell those of the next turn from.
pub fn last_step(session: &str) -> Option<i64> {
    open(session)?.query_row("SELECT max(idx) FROM steps", [], |row| row.get(0)).ok()?
}

/// The failure of a turn that began after step `since`, if the quota ended it. `refused` is the
/// stop reason Antigravity has for nothing else.
pub fn quota(session: &str, since: Option<i64>, refused: bool) -> Option<Failure> {
    let last = open(session).and_then(|log| {
        let row = |row: &rusqlite::Row| Ok((row.get::<_, i64>(0)?, row.get::<_, Option<Vec<u8>>>(1)?));
        log.query_row("SELECT step_type, substr(step_payload, 1, ?1) FROM steps WHERE idx > ?2 ORDER BY idx DESC LIMIT 1", [MAX_ERROR, since.unwrap_or(-1)], row).optional().ok()?
    });
    let limit = last.filter(|(kind, _)| *kind == ERROR).and_then(|(_, text)| antigravity_limit(&String::from_utf8_lossy(&text?)));
    (refused || limit.is_some()).then(|| Failure::limit("You have reached your Antigravity quota for this period.", limit.flatten()))
}
