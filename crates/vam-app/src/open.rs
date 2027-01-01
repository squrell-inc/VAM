//! What is at `app.db` before it is opened, how a database is opened, the locks that hold for
//! every connection, how a transaction ends, and what an error of SQLite means to the answer.

use std::cell::Cell;
use std::io::ErrorKind;
use std::os::unix::fs::MetadataExt;
use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant};

use rusqlite::config::DbConfig;
use rusqlite::{ffi, Connection, ErrorCode, OpenFlags};
use vam_ask::{lock, Clock};
use vam_spec::app_core::{code, BUSY_WAIT, MAX_DATABASE_BYTES, MAX_WRONG_CHARS};

/// The app's database, inside the data folder.
pub const DATABASE: &str = "app.db";
/// The files beside it that SQLite reads before the database itself.
const HELPERS: [&str; 2] = ["app.db-journal", "app.db-wal"];

/// What the data folder holds, seen without SQLite.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Found {
    /// The data folder itself is not there.
    NoFolder,
    /// There is no `app.db`.
    Missing,
    /// `app.db` has 0 bytes.
    Empty,
    /// `app.db` is in WAL mode, or has a `-wal` file that SQLite would open with it.
    Wal,
    /// There is an `app.db` to open.
    Database,
}

/// Why `app.db` must not be opened.
#[derive(Debug)]
pub enum Unusable {
    /// A link, a folder or the like stands where a file belongs, or the file has a second name
    /// (a hard link): its name.
    NotAFile(&'static str),
    Unreadable(std::io::Error),
}

/// The size of the plain file at `path`, `None` when nothing is there. A file with more than one
/// name is not plain (FA-R12): another app that shares it could undo a saved press.
fn plain_size(path: &Path, name: &'static str) -> Result<Option<u64>, Unusable> {
    match path.symlink_metadata() {
        Ok(meta) if meta.is_file() && meta.nlink() == 1 => Ok(Some(meta.len())),
        Ok(_) => Err(Unusable::NotAFile(name)),
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(None),
        Err(e) => Err(Unusable::Unreadable(e)),
    }
}

/// Looks at the files of `folder` and changes nothing. It reads the header of `app.db`, so no
/// connection of this process may be open on it (see [`lock::head`]).
pub fn find(folder: &Path) -> Result<Found, Unusable> {
    match std::fs::metadata(folder) {
        Ok(meta) if meta.is_dir() => {}
        Ok(_) => return Ok(Found::NoFolder),
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(Found::NoFolder),
        Err(e) => return Err(Unusable::Unreadable(e)),
    }
    let file = folder.join(DATABASE);
    let size = plain_size(&file, DATABASE)?;
    let mut wal = false;
    for name in HELPERS {
        let bytes = plain_size(&folder.join(name), name)?;
        // SQLite goes by an empty one as by none.
        wal |= name.ends_with("-wal") && bytes.is_some_and(|bytes| bytes > 0);
    }
    match size {
        None => Ok(Found::Missing),
        Some(0) => Ok(Found::Empty),
        Some(_) if wal => Ok(Found::Wal),
        Some(_) => {
            let header = lock::head(&file).map_err(Unusable::Unreadable)?;
            // The version that a reader needs: 2 is WAL.
            if header.get(19) == Some(&2) {
                Ok(Found::Wal)
            } else {
                Ok(Found::Database)
            }
        }
    }
}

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

/// Opens `file` for writing, and makes it when it is not there. A link anywhere in the path is not
/// followed, also not to make the file.
fn for_writing(file: &Path, clock: &Arc<Clock>) -> rusqlite::Result<Connection> {
    let mut conn = Connection::open_with_flags(
        lock::uri(file, "?mode=rwc"),
        OpenFlags::SQLITE_OPEN_READ_WRITE
            | OpenFlags::SQLITE_OPEN_CREATE
            | OpenFlags::SQLITE_OPEN_URI
            | OpenFlags::SQLITE_OPEN_NO_MUTEX
            | OpenFlags::SQLITE_OPEN_NOFOLLOW,
    )?;
    settle(&mut conn, clock)?;
    Ok(conn)
}

/// Makes a change impossible from here on, and lets all that follows see the data at one moment.
pub fn to_read(conn: &Connection) -> rusqlite::Result<()> {
    conn.execute_batch("PRAGMA query_only = ON; BEGIN;")
}

/// Whether the file has a table that is not one of SQLite's own. This is the first read of a
/// connection: here SQLite says that a write was cut off, or undoes it when it may write.
pub fn has_tables(conn: &Connection) -> rusqlite::Result<bool> {
    conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM main.sqlite_schema
         WHERE type = 'table' AND name NOT LIKE 'sqlite\\_%' ESCAPE '\\')",
        [],
        |row| row.get(0),
    )
}

/// Whether a connection that only reads met a write that was cut off.
pub fn cut_off(e: &rusqlite::Error) -> bool {
    e.sqlite_extended_error_code() == Some(ffi::SQLITE_READONLY_ROLLBACK)
}

/// Keeps the file from growing past `bytes` (FA-R16): SQLite then says that the database is full.
/// A file that is larger already is opened all the same: it can be read and rows can be deleted,
/// and it does not grow. A limit that is lower already stays.
fn limit_size(conn: &Connection, bytes: u64) -> rusqlite::Result<()> {
    let number = |sql: &str| conn.query_row(sql, [], |row| row.get::<_, i64>(0));
    let page = number("PRAGMA page_size")?;
    let most = i64::try_from(bytes).unwrap_or(i64::MAX) / page.max(1);
    let most = most.min(number("PRAGMA max_page_count")?);
    number(&format!("PRAGMA max_page_count = {most}"))?;
    Ok(())
}

/// Opens `file` for writing, lets SQLite repair it, leaves WAL mode and limits its size. Says
/// whether it has tables.
///
/// SQLite leaves WAL mode only when no other connection is open, and does not wait for that. Those
/// that want the same must let go of the file to get there, so this closes it between two tries.
/// The tries end when the time of `clock` is over.
pub fn repaired(file: &Path, clock: &Arc<Clock>) -> rusqlite::Result<(Connection, bool)> {
    let once = || {
        let conn = for_writing(file, clock)?;
        // SQLite undoes a cut-off write at the first read.
        let tables = has_tables(&conn)?;
        leave_wal(&conn)?;
        limit_size(&conn, MAX_DATABASE_BYTES)?;
        Ok((conn, tables))
    };
    let end = Instant::now() + BUSY_WAIT;
    let mut tries = 0;
    loop {
        match once() {
            Err(e) if busy(&e) && clock.late(Duration::ZERO).is_some() => {
                let late = ffi::Error::new(ffi::SQLITE_INTERRUPT);
                return Err(rusqlite::Error::SqliteFailure(late, None));
            }
            Err(e) if busy(&e) && Instant::now() < end => {}
            done => return done,
        }
        tries += 1;
        std::thread::sleep(pause(std::process::id(), tries));
    }
}

/// A pause of its own for each process and try, so that they don't all come back at once.
fn pause(process: u32, tries: u32) -> Duration {
    let millis = process.wrapping_mul(7).wrapping_add(tries.wrapping_mul(13)) % 29 + 1;
    Duration::from_millis(millis.into())
}

fn busy(e: &rusqlite::Error) -> bool {
    e.sqlite_error_code() == Some(ErrorCode::DatabaseBusy)
}

/// Leaves WAL mode, which moves the rows of the `-wal` file into the database.
fn leave_wal(conn: &Connection) -> rusqlite::Result<()> {
    let mode = |sql| conn.query_row(sql, [], |row| row.get::<_, String>(0));
    if mode("PRAGMA journal_mode")? != "wal" || mode("PRAGMA journal_mode = DELETE")? != "wal" {
        return Ok(());
    }
    let busy = ffi::Error::new(ffi::SQLITE_BUSY);
    let words = Some("database is locked".to_string());
    Err(rusqlite::Error::SqliteFailure(busy, words))
}

/// Commits. The clock must not cut a commit off, so SQLite does not look at it meanwhile.
pub fn commit(conn: &mut Connection, clock: &Arc<Clock>) -> rusqlite::Result<()> {
    conn.progress_handler(0, None::<fn() -> bool>)?;
    let done = conn.execute_batch("COMMIT");
    // It can't fail: the same call has worked before. And a saved press must not be told as failed.
    let _ = lock::watch(conn, clock);
    done
}

/// Undoes the open transaction, if SQLite has not ended it by itself.
pub fn roll_back(conn: &Connection) {
    if !conn.is_autocommit() {
        // When it fails, closing the connection undoes it.
        let _ = conn.execute_batch("ROLLBACK");
    }
}

thread_local! {
    /// Set while an answer may hold no value of the app's data (team-apps TA-R139).
    static NO_VALUES: Cell<bool> = const { Cell::new(false) };
}

/// Runs `f`, and when `on` has [`stopped`] give no words of SQLite that could hold a value.
pub fn without_values<T>(on: bool, f: impl FnOnce() -> T) -> T {
    let before = NO_VALUES.replace(on);
    let done = f();
    NO_VALUES.set(before);
    done
}

/// What stands in place of words that could hold a value.
const HIDDEN: &str = "SQLite stopped this statement; what it said is not shown, because it can \
    hold a value of the app's data";

/// SQLite's messages that are the same for any data.
const FIXED: [&str; 17] = [
    "database or disk is full",
    "database is locked",
    "database table is locked",
    "database disk image is malformed",
    "file is not a database",
    "disk I/O error",
    "out of memory",
    "interrupted",
    "string or blob too big",
    "integer overflow",
    "datatype mismatch",
    "malformed JSON",
    "LIKE or GLOB pattern too complex",
    "ESCAPE expression must be a single character",
    "attempt to write a readonly database",
    "too many levels of trigger recursion",
    "not authorized",
];

/// How the messages of a statement that does not fit the schema begin: they go on with names.
const NAMES: [&str; 5] = [
    "no such table: ",
    "no such column: ",
    "no such function: ",
    "wrong number of arguments to function ",
    "error in ",
];

/// Whether `message` can name only what the files name: no value of a row.
fn names_only(e: &rusqlite::Error, message: &str) -> bool {
    match e {
        // Found while the statement was prepared, which reads no row.
        rusqlite::Error::SqlInputError { .. } | rusqlite::Error::SqliteFailure(_, None) => true,
        rusqlite::Error::SqliteFailure(failure, _) => match failure.extended_code {
            // A rule of the tables: it says its own name, or table and column.
            ffi::SQLITE_CONSTRAINT_CHECK
            | ffi::SQLITE_CONSTRAINT_DATATYPE
            | ffi::SQLITE_CONSTRAINT_FOREIGNKEY
            | ffi::SQLITE_CONSTRAINT_NOTNULL
            | ffi::SQLITE_CONSTRAINT_PRIMARYKEY
            | ffi::SQLITE_CONSTRAINT_ROWID
            | ffi::SQLITE_CONSTRAINT_UNIQUE => true,
            // `raise` says what it is given, so no other words of a trigger pass.
            ffi::SQLITE_CONSTRAINT_TRIGGER => false,
            ffi::SQLITE_ERROR => {
                FIXED.contains(&message) || NAMES.iter().any(|start| message.starts_with(start))
            }
            _ => FIXED.contains(&message),
        },
        _ => false,
    }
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
    let message = if NO_VALUES.get() && !names_only(e, &message) {
        HIDDEN.to_string()
    } else {
        message
    };
    (code, message.chars().take(MAX_WRONG_CHARS).collect())
}

#[cfg(test)]
mod tests {
    use vam_spec::app_core::{MAX_HEAP_BYTES, MAX_VALUE_BYTES};

    use super::*;

    #[test]
    fn a_connection_keeps_the_limits_of_memory_and_of_a_value() {
        let clock = Arc::new(Clock::new(Duration::from_secs(1)));
        let conn = memory(&clock).unwrap();
        let number = |sql| conn.query_row(sql, [], |row| row.get::<_, i64>(0)).unwrap();
        assert_eq!(number("PRAGMA hard_heap_limit"), MAX_HEAP_BYTES as i64);
        // Temporary data stays in memory.
        assert_eq!(number("PRAGMA temp_store"), 2);
        let length = conn.limit(rusqlite::limits::Limit::SQLITE_LIMIT_LENGTH);
        assert_eq!(length.unwrap(), MAX_VALUE_BYTES as i32);
    }
}
