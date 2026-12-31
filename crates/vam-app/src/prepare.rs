//! A prepare (full-apps FA-R12, FA-R13, FA-R67): it lets SQLite repair the file, leaves WAL mode,
//! makes the tables if there are none, runs the missing changes, and answers like a look. A press
//! does the first three first.

use std::path::Path;
use std::sync::Arc;

use rusqlite::Connection;
use vam_spec::app_core::{code, CoreAnswer, CorePart};
use vam_spec::app_files::{self, App, Sql};

use crate::open::{self, Found};
use crate::place::{self, Place};
use crate::rows::NoData;
use crate::rule::{self, List, Where};
use crate::{answers, changes, rows, Run, Saved};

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
    ready_file(app, &data_folder.join(open::DATABASE), run)
}

/// The second half of [`ready`], which works on any file of the app's, such as a copy.
pub fn ready_file(app: &App, file: &Path, run: &Run) -> Result<Connection, Box<CoreAnswer>> {
    let (mut conn, tables) =
        open::repaired(file, &run.clock).map_err(|e| Box::new(answers::sqlite(&e)))?;
    if !tables {
        make_once(&mut conn, app, &[], run)?;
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

/// Makes the tables in one transaction, all or none of them, and in it the rows of `sample`.
pub(crate) fn make_once(
    conn: &mut Connection,
    app: &App,
    sample: &[Sql],
    run: &Run,
) -> Result<(), Box<CoreAnswer>> {
    let done = conn
        .execute_batch("BEGIN IMMEDIATE")
        .map_err(NotMade::from)
        .and_then(|()| make(conn, app, sample, run));
    open::roll_back(conn);
    done.map_err(|not_made| {
        Box::new(match not_made {
            NotMade::Stopped(stopped) => answers::stopped(stopped),
            NotMade::NoTable => answers::with_faults(vec![app_files::no_table()]),
        })
    })
}

/// Inside the transaction. Leaves it open when there is nothing to make, or nothing was made.
fn make(conn: &mut Connection, app: &App, sample: &[Sql], run: &Run) -> Result<(), NotMade> {
    // Another prepare or press may have made them while this one waited for the lock.
    if open::has_tables(conn)? {
        return Ok(());
    }
    let mut list = List::default();
    for sql in &app.tables {
        // The first failure ends it: after it SQLite may have left the transaction, and then a
        // later statement would be kept.
        step(conn, &mut list, Where::Tables, sql)?;
    }
    if !open::has_tables(conn)? {
        return Err(NotMade::NoTable);
    }
    for sql in sample {
        step(conn, &mut list, Where::Sample, sql)?;
    }
    // `tables.sql` gives the tables as they are after all change files, so none of them runs
    // (FA-R66, FA-R77).
    let number = app.changes.len();
    conn.execute_batch(&format!("PRAGMA user_version = {number}"))?;
    run.commit_tables(conn)?;
    Ok(())
}

/// Runs one statement under the list of `place`, and drops the rows that it gives.
fn step(conn: &mut Connection, list: &mut List, place: Where, sql: &Sql) -> Result<(), NotMade> {
    list.under(conn, place, |conn| {
        let mut statement = conn.prepare(&sql.text)?;
        let mut rows = statement.raw_query();
        while rows.next()?.is_some() {}
        Ok(())
    })?;
    Ok(())
}

pub fn prepare(app: &App, data_folder: &Path, place: Option<&Place>, run: &Arc<Run>) -> CoreAnswer {
    let mut conn = match ready(app, data_folder, run) {
        Ok(conn) => conn,
        Err(answer) => return *answer,
    };
    // The right to write is taken only when something is missing.
    let ran = match changes::missing(&conn, app) {
        Ok([]) => Ok(Vec::new()),
        Ok(_) => changes::run(&mut conn, app, run, true),
        Err(answer) => Err(answer),
    };
    match ran {
        Err(answer) => *answer,
        // Also when another prepare ran them meanwhile.
        Ok(files) if files.is_empty() => match open::to_read(&conn) {
            Ok(()) => {
                let answer = answers::seen(&mut conn, app, place, run);
                place::with_picture(&mut conn, app, run, place, answer)
            }
            Err(e) => answers::sqlite(&e),
        },
        Ok(files) => changed(&mut conn, app, files, place, run),
    }
}

/// The answer after the changes of `files` are saved: the data, or why there is none. Whatever
/// happens now, it is `ok` (FA-R67).
fn changed(
    conn: &mut Connection,
    app: &App,
    files: Vec<String>,
    place: Option<&Place>,
    run: &Run,
) -> CoreAnswer {
    // Without the lock against changes no question runs.
    if let Err(e) = open::to_read(conn) {
        let (_, words) = open::stopped(&e);
        let saved = Saved::Changes(files);
        return run.saved(&saved, None, &words, "Open the app again.");
    }
    let saved = CoreAnswer {
        ok: true,
        core: Some(CorePart {
            changes: files.clone(),
            ..CorePart::default()
        }),
        ..CoreAnswer::default()
    };
    let answer = match rows::add(conn, app, run, saved, place) {
        Ok(answer) => answer,
        Err(NoData::Gone) => answers::gone_after(answers::changed_without_data(files, None)),
        Err(no_data) => answers::changed_without_data(files, no_data.into_fault()),
    };
    place::with_picture(conn, app, run, place, answer)
}
