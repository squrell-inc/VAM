//! Opening a SQLite file so that nothing can change it, and running one query on it (UA-R87,
//! UA-R88, UA-R91).

use std::collections::HashSet;
use std::os::unix::ffi::OsStrExt;
use std::path::Path;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use rusqlite::config::DbConfig;
use rusqlite::hooks::{AuthAction, AuthContext, Authorization};
use rusqlite::limits::Limit;
use rusqlite::types::ValueRef;
use rusqlite::{Connection, ErrorCode, OpenFlags};
use serde_json::Value;
use vam_spec::app_ask::{
    Rows, Stop, Stopped, MAX_DETAIL_CHARS, MAX_QUERY_BYTES, MAX_ROWS, MAX_ROWS_BYTES,
};

use crate::Clock;

/// Memory for SQLite, under the 256 MiB of the whole process.
const HEAP_BYTES: i64 = 64 * 1024 * 1024;
/// Longest text, blob or row, in bytes.
const MAX_VALUE_BYTES: i32 = 1_000_000;
/// SQLite looks at the clock once per this many steps of a query.
const STEPS_PER_LOOK: i32 = 1000;

/// A URI for `path`. Every byte that could mean something in a URI is written as `%xx`.
fn uri(path: &Path, options: &str) -> String {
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

/// What the error means to the agent: SQLite's own message, or that the time is over.
pub(crate) fn failed(e: &rusqlite::Error, clock: &Clock) -> Stopped {
    let message = match e {
        rusqlite::Error::SqliteFailure(code, _) if code.code == ErrorCode::OperationInterrupted => {
            return clock.late(Duration::ZERO).unwrap_or(Stop::OutOfTime).into()
        }
        rusqlite::Error::SqliteFailure(_, Some(message)) => message.clone(),
        rusqlite::Error::SqlInputError { msg, .. } => msg.clone(),
        other => other.to_string(),
    };
    Stopped {
        why: Stop::Sqlite,
        detail: message.chars().take(MAX_DETAIL_CHARS).collect(),
    }
}

/// The settings that hold for every connection, the one that repairs a copy too.
fn settle(conn: &mut Connection, clock: &Arc<Clock>) -> rusqlite::Result<()> {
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

/// Lets SQLite finish or undo what a cut-off write left, on the private copy only.
pub(crate) fn repair(copy: &Path, clock: &Arc<Clock>) -> Result<(), Stopped> {
    let run = || -> rusqlite::Result<()> {
        let mut conn = Connection::open_with_flags(
            uri(copy, "?mode=rw"),
            OpenFlags::SQLITE_OPEN_READ_WRITE
                | OpenFlags::SQLITE_OPEN_URI
                | OpenFlags::SQLITE_OPEN_NO_MUTEX
                | OpenFlags::SQLITE_OPEN_NOFOLLOW,
        )?;
        settle(&mut conn, clock)?;
        // The first read undoes a cut-off write. Leaving WAL mode moves the rows of the `-wal`
        // file into the database.
        conn.execute_batch(
            "PRAGMA locking_mode = EXCLUSIVE;
             SELECT count(*) FROM sqlite_schema;
             PRAGMA journal_mode = DELETE;",
        )
    };
    run().map_err(|e| failed(&e, clock))
}

/// Opens `file` read-only. `immutable` keeps SQLite from locks and helper files, so it is used
/// only for a file that needs no repair.
pub(crate) fn open(file: &Path, clock: &Arc<Clock>) -> Result<Connection, Stopped> {
    let run = || -> rusqlite::Result<Connection> {
        let mut conn = Connection::open_with_flags(
            uri(file, "?mode=ro&immutable=1"),
            OpenFlags::SQLITE_OPEN_READ_ONLY
                | OpenFlags::SQLITE_OPEN_URI
                | OpenFlags::SQLITE_OPEN_NO_MUTEX
                | OpenFlags::SQLITE_OPEN_NOFOLLOW,
        )?;
        settle(&mut conn, clock)?;
        conn.execute_batch("PRAGMA query_only = ON;")?;
        Ok(conn)
    };
    run().map_err(|e| failed(&e, clock))
}

/// The names of the virtual tables, in small letters.
fn virtual_tables(conn: &Connection) -> rusqlite::Result<HashSet<String>> {
    conn.prepare("SELECT name FROM pragma_table_list WHERE type = 'virtual'")?
        .query_map([], |row| Ok(row.get::<_, String>(0)?.to_lowercase()))?
        .collect()
}

/// Why the list of allowed actions stopped a query.
fn denial(action: &AuthAction<'_>, searches: &HashSet<String>, query: &str) -> Stop {
    let is_search = |name: &str| searches.contains(&name.to_lowercase());
    let search = match action {
        AuthAction::Read { table_name, .. } => is_search(table_name),
        // Opening an FTS5 table runs a pragma of its own.
        AuthAction::Pragma { .. } => {
            if searches.is_empty() || query.to_lowercase().contains("pragma") {
                return Stop::Pragma;
            }
            true
        }
        // Opening an R-Tree table prepares writes to its helper table.
        AuthAction::Insert { table_name } => {
            table_name.strip_suffix("_node").is_some_and(is_search)
        }
        _ => false,
    };
    if search {
        Stop::SearchTable
    } else {
        Stop::NotReading
    }
}

/// Runs the agent's query. Only reading is allowed from here on.
pub(crate) fn ask(mut conn: Connection, query: &str, clock: &Arc<Clock>) -> Result<Rows, Stopped> {
    if query.contains('\0') {
        return Err(Stop::ZeroCharacter.into());
    }
    let searches = virtual_tables(&conn).map_err(|e| failed(&e, clock))?;
    let denied: Arc<Mutex<Option<Stop>>> = Arc::default();
    let note = denied.clone();
    let text = query.to_string();
    let rule = move |context: AuthContext<'_>| {
        let allowed = match context.action {
            AuthAction::Select | AuthAction::Recursive => true,
            AuthAction::Read { table_name, .. } => !searches.contains(&table_name.to_lowercase()),
            AuthAction::Function { function_name } => {
                !function_name.eq_ignore_ascii_case("load_extension")
            }
            _ => false,
        };
        if allowed {
            return Authorization::Allow;
        }
        note.lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get_or_insert_with(|| denial(&context.action, &searches, &text));
        Authorization::Deny
    };
    conn.set_limit(Limit::SQLITE_LIMIT_SQL_LENGTH, MAX_QUERY_BYTES as i32)
        .and_then(|_| conn.authorizer(Some(rule)))
        .map_err(|e| failed(&e, clock))?;
    let rows = run(&conn, query);
    // Some statements go on after a denied step, so the denial counts and not the error.
    let denied = *denied.lock().unwrap_or_else(PoisonError::into_inner);
    match (rows, denied) {
        (Err(Refusal::Query(stop)), _) | (_, Some(stop)) => Err(stop.into()),
        (Err(Refusal::Sqlite(e)), None) => Err(failed(&e, clock)),
        (Ok(rows), None) => Ok(rows),
    }
}

enum Refusal {
    Query(Stop),
    Sqlite(rusqlite::Error),
}

impl From<rusqlite::Error> for Refusal {
    fn from(e: rusqlite::Error) -> Self {
        match e {
            rusqlite::Error::MultipleStatement => Refusal::Query(Stop::SeveralStatements),
            rusqlite::Error::Empty => Refusal::Query(Stop::NoStatement),
            other => Refusal::Sqlite(other),
        }
    }
}

fn run(conn: &Connection, query: &str) -> Result<Rows, Refusal> {
    let mut statement = conn.prepare(query)?;
    let width = statement.column_count();
    if width == 0 {
        return Err(Refusal::Query(Stop::NotReading));
    }
    if statement.parameter_count() > 0 {
        return Err(Refusal::Query(Stop::Parameter));
    }
    let mut answer = Rows {
        columns: statement.column_names().map(String::from).collect(),
        ..Rows::default()
    };
    if json_bytes(&answer.columns) > MAX_ROWS_BYTES {
        answer.columns.clear();
        answer.cut = true;
        return Ok(answer);
    }
    let mut room = MAX_ROWS_BYTES - "[]".len();
    let mut rows = statement.raw_query();
    while let Some(row) = rows.next()? {
        let mut cells = Vec::with_capacity(width);
        let mut raw = 0;
        for i in 0..width {
            let cell = row.get_ref(i)?;
            // Before the text is copied: one row can hold many long ones.
            if let ValueRef::Text(text) = cell {
                raw += text.len();
            }
            if raw > room {
                break;
            }
            cells.push(json_value(cell));
        }
        let size = json_bytes(&cells) + usize::from(!answer.rows.is_empty());
        if raw > room || size > room || answer.rows.len() == MAX_ROWS {
            answer.cut = true;
            break;
        }
        room -= size;
        answer.rows.push(cells);
    }
    Ok(answer)
}

/// The size of `value` as JSON.
pub(crate) fn json_bytes(value: &impl serde::Serialize) -> usize {
    serde_json::to_string(value).map_or(usize::MAX, |json| json.len())
}

fn json_value(cell: ValueRef<'_>) -> Value {
    match cell {
        ValueRef::Null => Value::Null,
        ValueRef::Integer(n) => Value::from(n),
        // JSON has no infinite number; `from` gives null for one.
        ValueRef::Real(n) => Value::from(n),
        ValueRef::Text(text) => Value::from(String::from_utf8_lossy(text)),
        ValueRef::Blob(bytes) => Value::from(format!("<{} bytes>", bytes.len())),
    }
}
