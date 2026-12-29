//! A trial (full-apps FA-R70): all that a prepare does, on a private copy of the data. The app's
//! own files are only read, as bytes: SQLite never opens them.

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use rusqlite::{Connection, ErrorCode};
use vam_spec::app_ask::{Stop, Stopped};
use vam_spec::app_core::{code, no_room, CoreAnswer, Needs};
use vam_spec::app_files::App;

use crate::open::{self, Found};
use crate::{answers, changes, Run};

/// The files of the data that are copied.
const COPIED: [&str; 3] = [open::DATABASE, "app.db-wal", "app.db-journal"];

pub fn trial(app: &App, data_folder: &Path, copy_folder: &str, run: &Arc<Run>) -> CoreAnswer {
    let (mut conn, files) = match changed_copy(app, data_folder, copy_folder, run) {
        Ok(done) => done,
        Err(answer) => return *answer,
    };
    // The questions, with the rest of the trial's time.
    let mut answer = match open::to_read(&conn) {
        Ok(()) => answers::seen(&mut conn, app, run),
        Err(e) => answers::sqlite(&e),
    };
    // They were run to see that they work: the data is that of a copy, and none of it is given.
    answer.state = None;
    if let Some(core) = &mut answer.core {
        core.more.clear();
    }
    answers::with_changes(answer, files)
}

/// Copies the data, repairs the copy and runs the missing changes on it. Gives the copy and the
/// files that ran.
fn changed_copy(
    app: &App,
    data_folder: &Path,
    copy_folder: &str,
    run: &Run,
) -> Result<(Connection, Vec<String>), Box<CoreAnswer>> {
    match open::find(data_folder) {
        Err(unusable) => return Err(Box::new(answers::unusable(&unusable))),
        Ok(Found::NoFolder | Found::Missing | Found::Empty) => {
            return Err(Box::new(answers::needs(Needs::Tables)))
        }
        Ok(Found::Wal | Found::Database) => {}
    }
    let file = data_folder.join(open::DATABASE);
    let folder = Some(copy_folder).filter(|folder| !folder.is_empty());
    let copy = vam_ask::private_copy(&file, folder, &run.clock)
        .map_err(|stopped| Box::new(not_copied(stopped, data_folder)))?;
    let (mut conn, tables) = open::repaired(&copy, &run.clock).map_err(|e| {
        // The repair writes to the disk that has the copy.
        Box::new(if e.sqlite_error_code() == Some(ErrorCode::DiskFull) {
            too_large(data_folder)
        } else {
            answers::sqlite(&e)
        })
    })?;
    // A trial makes no tables: without them there is nothing to try a change on.
    if !tables {
        return Err(Box::new(answers::needs(Needs::Tables)));
    }
    if changes::missing(&conn, app)?.is_empty() {
        return Ok((conn, Vec::new()));
    }
    // The changes and their checks may take half of the time (FA-R69).
    run.end_at_half_time();
    let files = changes::run(&mut conn, app, run, false)?;
    // SQLite does not look at the clock in a commit, nor after a short statement.
    if run.clock.late(Duration::ZERO).is_some() {
        return Err(Box::new(answers::too_slow()));
    }
    run.end_with_the_request();
    run.passed(&files);
    Ok((conn, files))
}

/// The answer when there is no copy.
fn not_copied(stopped: Stopped, data_folder: &Path) -> CoreAnswer {
    match stopped.why {
        Stop::CopyNoRoom | Stop::CopyTooLarge => too_large(data_folder),
        Stop::KeptChanging => answers::failed(
            code::BUSY,
            "the data kept changing while it was copied".to_string(),
        ),
        Stop::OutOfTime | Stop::TooSlow => answers::too_slow(),
        // What is left is a file that could not be read or written.
        _ => answers::failed(code::REFUSED, stopped.detail),
    }
}

/// There is no room for a copy of the data (FA-R72).
fn too_large(data_folder: &Path) -> CoreAnswer {
    let bytes = COPIED
        .iter()
        .filter_map(|name| data_folder.join(name).symlink_metadata().ok())
        .map(|meta| meta.len())
        .sum();
    answers::failed(code::CHANGE_FAILED, no_room(bytes))
}
