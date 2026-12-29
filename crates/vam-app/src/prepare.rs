//! A prepare (full-apps FA-R12, FA-R13): it lets SQLite repair the file, leaves WAL mode, makes the
//! tables if there are none, and answers like a look. A press does the same first.

use std::path::Path;
use std::sync::Arc;

use rusqlite::Connection;
use vam_spec::app_core::{code, CoreAnswer};
use vam_spec::app_files::{self, App};

use crate::open::{self, Found};
use crate::rule::{self, List, Where};
use crate::{answers, Run};

/// The change files that an app has in this part: none (FA-R13).
const CHANGE_FILES: u32 = 0;

/// Opens `app.db` for writing, repaired, out of WAL mode and with its tables.
pub fn ready(app: &App, data_folder: &Path, run: &Run) -> Result<Connection, Box<CoreAnswer>> {
    match open::find(data_folder) {
        Err(unusable) => return Err(Box::new(answers::unusable(&unusable))),
        Ok(Found::NoFolder) => {
            let words = "the data folder is missing".to_string();
            return Err(Box::new(answers::failed(code::REFUSED, words)));
        }
        Ok(_) => {}
    }
    let file = data_folder.join(open::DATABASE);
    let (mut conn, tables) =
        open::repaired(&file, &run.clock).map_err(|e| Box::new(answers::sqlite(&e)))?;
    if !tables {
        make_once(&mut conn, app, run)?;
    }
    Ok(conn)
}

/// Why the tables were not made.
enum NotMade {
    Stopped(rule::Stopped),
    /// All of `tables.sql` ran, and there is no table.
    NoTable,
}

impl<E: Into<rule::Stopped>> From<E> for NotMade {
    fn from(error: E) -> Self {
        NotMade::Stopped(error.into())
    }
}

/// Makes the tables in one transaction, all or none of them.
fn make_once(conn: &mut Connection, app: &App, run: &Run) -> Result<(), Box<CoreAnswer>> {
    let done = conn
        .execute_batch("BEGIN IMMEDIATE")
        .map_err(NotMade::from)
        .and_then(|()| make(conn, app, run));
    open::roll_back(conn);
    done.map_err(|not_made| {
        Box::new(match not_made {
            NotMade::Stopped(stopped) => answers::stopped(stopped),
            NotMade::NoTable => answers::with_faults(vec![app_files::no_table()]),
        })
    })
}

/// Inside the transaction. Leaves it open when there is nothing to make, or nothing was made.
fn make(conn: &mut Connection, app: &App, run: &Run) -> Result<(), NotMade> {
    // Another prepare or press may have made them while this one waited for the lock.
    if open::has_tables(conn)? {
        return Ok(());
    }
    let mut list = List::default();
    for sql in &app.tables {
        // The first failure ends it: after it SQLite may have left the transaction, and then a
        // later statement would be kept.
        list.under(conn, Where::Tables, |conn| {
            let mut statement = conn.prepare(&sql.text)?;
            let mut rows = statement.raw_query();
            while rows.next()?.is_some() {}
            Ok(())
        })?;
    }
    if !open::has_tables(conn)? {
        return Err(NotMade::NoTable);
    }
    conn.execute_batch(&format!("PRAGMA user_version = {CHANGE_FILES}"))?;
    run.commit_tables(conn)?;
    Ok(())
}

pub fn prepare(app: &App, data_folder: &Path, run: &Arc<Run>) -> CoreAnswer {
    let mut conn = match ready(app, data_folder, run) {
        Ok(conn) => conn,
        Err(answer) => return *answer,
    };
    match open::to_read(&conn) {
        Ok(()) => answers::seen(&mut conn, app, run),
        Err(e) => answers::sqlite(&e),
    }
}
