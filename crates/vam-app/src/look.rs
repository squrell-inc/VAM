//! A look (full-apps FA-R11, FA-R12): it runs the questions on a file that it can't change. When it
//! would have to write first, it says so and touches nothing.

use std::path::Path;
use std::sync::Arc;

use rusqlite::Connection;
use vam_ask::Clock;
use vam_spec::app_core::{CoreAnswer, Needs};
use vam_spec::app_files::App;

use crate::open::{self, Found};
use crate::place::Place;
use crate::{answers, changes, Run};

/// The file as it is opened for a look, and whether it has tables.
fn open_to_look(file: &Path, clock: &Arc<Clock>) -> rusqlite::Result<(Connection, bool)> {
    let conn = open::read_only(file, clock)?;
    open::to_read(&conn)?;
    let tables = open::has_tables(&conn)?;
    Ok((conn, tables))
}

pub fn look(app: &App, data_folder: &Path, place: Option<&Place>, run: &Arc<Run>) -> CoreAnswer {
    match open::find(data_folder) {
        Err(unusable) => return answers::unusable(&unusable),
        Ok(Found::NoFolder | Found::Missing | Found::Empty) => {
            return answers::needs(Needs::Tables)
        }
        Ok(Found::Wal) => return answers::needs(Needs::Repair),
        Ok(Found::Database) => {}
    }
    match open_to_look(&data_folder.join(open::DATABASE), &run.clock) {
        Ok((mut conn, true)) => match changes::missing(&conn, app) {
            Err(answer) => *answer,
            Ok([]) => answers::seen(&mut conn, app, place, run),
            Ok(_) => answers::needs(Needs::Changes),
        },
        Ok((_, false)) => answers::needs(Needs::Tables),
        Err(e) if open::cut_off(&e) => answers::needs(Needs::Repair),
        Err(e) => answers::sqlite(&e),
    }
}
