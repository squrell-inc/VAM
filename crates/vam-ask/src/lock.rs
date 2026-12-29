//! What `vam-ask` and `vam-app` share about a connection to an app's data: how its URI is written,
//! the settings that hold for it, and how its values become JSON.

use std::os::unix::ffi::OsStrExt;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use rusqlite::config::DbConfig;
use rusqlite::limits::Limit;
use rusqlite::types::ValueRef;
use rusqlite::Connection;
use serde_json::Value;

use crate::Clock;

/// Memory for SQLite, under the 256 MiB of the whole process.
const HEAP_BYTES: i64 = 64 * 1024 * 1024;
/// Longest text, blob or row, in bytes.
const MAX_VALUE_BYTES: i32 = 1_000_000;
/// SQLite looks at the clock once per this many steps of a query.
const STEPS_PER_LOOK: i32 = 1000;

/// A URI for `path`. Every byte that could mean something in a URI is written as `%xx`.
pub fn uri(path: &Path, options: &str) -> String {
    let mut uri = String::from("file:");
    for &byte in path.as_os_str().as_bytes() {
        if byte.is_ascii_alphanumeric() || b"/._-".contains(&byte) {
            uri.push(char::from(byte));
        } else {
            uri.push_str(&format!("%{byte:02X}"));
        }
    }
    uri + options
}

/// The settings that hold for every connection, the one that repairs a copy too.
pub fn settle(conn: &mut Connection, clock: &Arc<Clock>) -> rusqlite::Result<()> {
    let watched = clock.clone();
    conn.progress_handler(
        STEPS_PER_LOOK,
        Some(move || watched.late(Duration::ZERO).is_some()),
    )?;
    // Nothing in the file may use a function that has an effect or switch a guard off.
    conn.set_db_config(DbConfig::SQLITE_DBCONFIG_DEFENSIVE, true)?;
    conn.set_limit(Limit::SQLITE_LIMIT_ATTACHED, 0)?;
    conn.set_limit(Limit::SQLITE_LIMIT_LENGTH, MAX_VALUE_BYTES)?;
    conn.execute_batch(&format!(
        "PRAGMA hard_heap_limit = {HEAP_BYTES};
         PRAGMA trusted_schema = OFF;
         PRAGMA temp_store = MEMORY;"
    ))
}

/// The size of `value` as JSON.
pub fn json_bytes(value: &impl serde::Serialize) -> usize {
    serde_json::to_string(value).map_or(usize::MAX, |json| json.len())
}

/// A cell as JSON: a blob is given by its size only.
pub fn json_value(cell: ValueRef<'_>) -> Value {
    match cell {
        ValueRef::Null => Value::Null,
        ValueRef::Integer(n) => Value::from(n),
        // JSON has no infinite number; `from` gives null for one.
        ValueRef::Real(n) => Value::from(n),
        ValueRef::Text(text) => Value::from(String::from_utf8_lossy(text)),
        ValueRef::Blob(bytes) => Value::from(format!("<{} bytes>", bytes.len())),
    }
}
