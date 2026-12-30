//! A trial (full-apps FA-R70): all that a prepare does, on a private copy of the data. The app's
//! own files are only read, as bytes: SQLite never opens them.

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use rusqlite::{Connection, ErrorCode};
use vam_ask::lock;
use vam_spec::app_ask::{Stop, Stopped};
use vam_spec::app_core::{code, no_room, CoreAnswer, CoreError, Needs, MAX_DATABASE_BYTES};
use vam_spec::app_files::App;

use crate::open::{self, Found};
use crate::place::{self, Place};
use crate::{answers, changes, Run};

/// The files of the data that are copied.
const COPIED: [&str; 3] = [open::DATABASE, "app.db-wal", "app.db-journal"];
/// SQLite's words for a disk that is full, and for a database at its size limit.
const FULL: &str = "database or disk is full";
/// More than the changes can write beside the copy: the database up to its limit, the journal of
/// what it had, and what goes around both.
const MOST_WRITTEN: u64 = MAX_DATABASE_BYTES + (16 << 20);

pub fn trial(
    app: &App,
    data_folder: &Path,
    copy_folder: &str,
    place: Option<&Place>,
    run: &Arc<Run>,
) -> CoreAnswer {
    let (mut conn, files) = match changed_copy(app, data_folder, copy_folder, run) {
        Ok(done) => done,
        Err(answer) => return *answer,
    };
    // The questions, with the rest of the trial's time.
    let mut answer = match open::to_read(&conn) {
        Ok(()) => answers::seen(&mut conn, app, place, run),
        Err(e) => answers::sqlite(&e),
    };
    // They were run to see that they work: the data is that of a copy, and none of it is given.
    answer.state = None;
    if let Some(core) = &mut answer.core {
        core.more.clear();
        core.pages.clear();
    }
    let answer = answers::with_changes(answer, files);
    // The first screen is tried too; the guest writes nothing of a trial.
    place::with_picture(&mut conn, app, run, place, answer)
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
        Ok(Found::NoFolder) => return Err(Box::new(answers::needs(Needs::Tables))),
        Ok(_) if through_link(data_folder) => return Err(Box::new(linked(data_folder))),
        Ok(Found::Missing | Found::Empty) => return Err(Box::new(answers::needs(Needs::Tables))),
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
    let files = changes::run(&mut conn, app, run, false).map_err(|answer| {
        if disk_full(&answer, &copy) {
            Box::new(too_large(data_folder))
        } else {
            answer
        }
    })?;
    // SQLite does not look at the clock in a commit, nor after a short statement.
    if run.clock.late(Duration::ZERO).is_some() {
        return Err(Box::new(answers::too_slow()));
    }
    run.end_with_the_request();
    run.passed(&files);
    Ok((conn, files))
}

/// Whether any part of `folder` is a link. A prepare's SQLite follows none, and the copy, which is
/// made of bytes, would.
fn through_link(folder: &Path) -> bool {
    let is_link = |part: &Path| part.symlink_metadata().is_ok_and(|meta| meta.is_symlink());
    folder.ancestors().any(is_link)
}

/// What a prepare answers for such a folder, in SQLite's words.
fn linked(data_folder: &Path) -> CoreAnswer {
    let file = lock::uri(&data_folder.join(open::DATABASE), "?mode=rwc");
    answers::failed(
        code::REFUSED,
        format!("unable to open database file: {file}"),
    )
}

/// SQLite says the same for a full disk and for a database at its size limit (FA-R16). It was the
/// disk when that of the copy has no room for all that the changes may write. What they wrote is
/// undone by now, so its room counts.
fn disk_full(answer: &CoreAnswer, copy: &Path) -> bool {
    let full = |error: &CoreError| error.message.contains(FULL);
    answer.error.as_ref().is_some_and(full)
        && rustix::fs::statvfs(copy)
            .is_ok_and(|disk| disk.f_bavail.saturating_mul(disk.f_frsize) < MOST_WRITTEN)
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
