//! How a database is opened, the locks that hold for every connection, and what an error of SQLite
//! means to the answer.

use std::path::Path;
use std::sync::Arc;

use rusqlite::config::DbConfig;
use rusqlite::{Connection, ErrorCode, OpenFlags};
use vam_ask::{lock, Clock};
use vam_spec::app_core::{code, BUSY_WAIT, MAX_WRONG_CHARS};

/// The locks of `vam-ask`, and those of full-apps FA-R10. Every connection gets them.
pub fn settle(conn: &mut Connection, clock: &Arc<Clock>) -> rusqlite::Result<()> {
    conn.busy_timeout(BUSY_WAIT)?;
    lock::settle(conn, clock)?;
    for (setting, on) in [
        (DbConfig::SQLITE_DBCONFIG_ENABLE_FKEY, true),
        // `"text"` is a name and never a text. SQLite still reads `default "abc"` as a text.
        (DbConfig::SQLITE_DBCONFIG_DQS_DML, false),
        (DbConfig::SQLITE_DBCONFIG_DQS_DDL, false),
        (DbConfig::SQLITE_DBCONFIG_WRITABLE_SCHEMA, false),
        (DbConfig::SQLITE_DBCONFIG_ENABLE_ATTACH_CREATE, false),
        (DbConfig::SQLITE_DBCONFIG_ENABLE_ATTACH_WRITE, false),
    ] {
        conn.set_db_config(setting, on)?;
    }
    Ok(())
}

/// A database that is in memory only, for a check.
pub fn memory(clock: &Arc<Clock>) -> rusqlite::Result<Connection> {
    let mut conn = Connection::open_in_memory()?;
    settle(&mut conn, clock)?;
    Ok(conn)
}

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
    settle(&mut conn, clock)?;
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
