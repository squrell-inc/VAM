//! How `app.db` is opened, and what an error of SQLite means to the answer.

use std::path::Path;
use std::sync::Arc;

use rusqlite::{Connection, ErrorCode, OpenFlags};
use vam_ask::{lock, Clock};
use vam_spec::app_core::{code, BUSY_WAIT, MAX_WRONG_CHARS};

/// Opens `file` so that nothing can change it: read-only and set to query only. A link anywhere in
/// the path is not followed. Unlike `vam-ask` it takes locks, so it sees another writer.
pub fn read_only(file: &Path, clock: &Arc<Clock>) -> rusqlite::Result<Connection> {
    let mut conn = Connection::open_with_flags(
        lock::uri(file, "?mode=ro"),
        OpenFlags::SQLITE_OPEN_READ_ONLY
            | OpenFlags::SQLITE_OPEN_URI
            | OpenFlags::SQLITE_OPEN_NO_MUTEX
            | OpenFlags::SQLITE_OPEN_NOFOLLOW,
    )?;
    conn.busy_timeout(BUSY_WAIT)?;
    lock::settle(&mut conn, clock)?;
    conn.execute_batch("PRAGMA query_only = ON;")?;
    Ok(conn)
}

/// The code that an error has by its own nature, if it has one, and SQLite's words.
pub fn stopped(e: &rusqlite::Error) -> (Option<&'static str>, String) {
    let code = match e.sqlite_error_code() {
        Some(ErrorCode::OperationInterrupted) => Some(code::TOO_SLOW),
        Some(ErrorCode::DatabaseBusy | ErrorCode::DatabaseLocked) => Some(code::BUSY),
        Some(ErrorCode::NotADatabase | ErrorCode::DatabaseCorrupt) => Some(code::DAMAGED),
        _ => None,
    };
    let message = match e {
        rusqlite::Error::SqliteFailure(_, Some(message)) => message.clone(),
        rusqlite::Error::SqlInputError { msg, .. } => msg.clone(),
        other => other.to_string(),
    };
    (code, message.chars().take(MAX_WRONG_CHARS).collect())
}
