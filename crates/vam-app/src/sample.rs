//! The kind `sample` (full-apps FA-R94): a new `app.db` with the tables and the rows of
//! `sample.sql`, in one transaction, for a test of an app. It never touches data that is there.

use std::path::Path;
use std::sync::Arc;

use vam_spec::app_core::{code, CoreAnswer};
use vam_spec::app_files::App;

use crate::place::Place;
use crate::{answers, open, prepare, Run};

/// `app.db` and the helper files that SQLite may keep beside it.
const DATA_FILES: [&str; 4] = ["app.db", "app.db-journal", "app.db-wal", "app.db-shm"];

pub fn sample(app: &App, data_folder: &Path, place: Option<&Place>, run: &Arc<Run>) -> CoreAnswer {
    // Made-up rows never mix with real ones: whatever has one of the names counts, also an empty
    // file or a link.
    for name in DATA_FILES {
        match std::fs::symlink_metadata(data_folder.join(name)) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => {
                let words = format!("the data can't be read ({e})");
                return answers::failed(code::REFUSED, words);
            }
            Ok(_) => {
                let words = format!("{name} is there already, so no sample data was made");
                return answers::failed(code::REFUSED, words);
            }
        }
    }
    let file = data_folder.join(open::DATABASE);
    let (mut conn, _) = match open::repaired(&file, &run.clock) {
        Ok(opened) => opened,
        Err(e) => return answers::sqlite(&e),
    };
    if let Err(answer) = prepare::make_once(&mut conn, app, &app.sample, run) {
        return *answer;
    }
    match open::to_read(&conn) {
        Ok(()) => answers::seen(&mut conn, app, place, run),
        Err(e) => answers::sqlite(&e),
    }
}
