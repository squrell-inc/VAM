//! The read-only door to the SQLite file of a page app (agent-apps UA-R86 to UA-R91, UA-R94,
//! UA-R95). It finds the file, opens it so that nothing can change it, runs one query or lists the
//! tables, and throws the answer away when the file changed meanwhile.

mod door;
mod files;
pub mod lock;
mod tables;

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use vam_spec::app_ask::{AskAnswer, AskInput, Stop, Stopped, QUERY_LIMIT};

/// How often a question is asked while the data keeps changing (UA-R89).
const TRIES: u32 = 3;
/// The pause before the next try, times the tries made, so a short write is over by then.
const PAUSE: Duration = Duration::from_millis(50);

/// The time of one question, and of the query that runs now.
pub struct Clock {
    end: Instant,
    query_end: Mutex<Option<Instant>>,
}

impl Clock {
    pub fn new(limit: Duration) -> Self {
        Clock {
            end: Instant::now() + limit,
            query_end: Mutex::new(None),
        }
    }

    /// Sets when the query that runs now must be done; `None` when none runs.
    pub fn set_query_end(&self, end: Option<Instant>) {
        *self
            .query_end
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = end;
    }

    /// The nearer end that holds now, to put it back after a nearer one still.
    pub fn query_end(&self) -> Option<Instant> {
        *self
            .query_end
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }

    /// Which limit is over since `extra` ago.
    pub fn late(&self, extra: Duration) -> Option<Stop> {
        let now = Instant::now();
        let query_end = *self
            .query_end
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if now >= self.end + extra {
            Some(Stop::OutOfTime)
        } else if query_end.is_some_and(|end| now >= end + extra) {
            Some(Stop::TooSlow)
        } else {
            None
        }
    }
}

/// Answers one question, or one reading of the tables.
pub fn answer(input: &AskInput, clock: &Arc<Clock>) -> AskAnswer {
    find_and_ask(input, clock).unwrap_or_else(AskAnswer::Stopped)
}

fn find_and_ask(input: &AskInput, clock: &Arc<Clock>) -> Result<AskAnswer, Stopped> {
    let file = files::find(input)?;
    tries(clock, || try_once(input, &file, clock))
}

/// Runs `once` until the data stood still under it, [`TRIES`] times at most: `once` gives `None`
/// when the files changed meanwhile.
fn tries<T>(
    clock: &Clock,
    mut once: impl FnMut() -> Option<Result<T, Stopped>>,
) -> Result<T, Stopped> {
    for tried in 1..=TRIES {
        let result = once();
        if clock.late(Duration::ZERO) == Some(Stop::OutOfTime) {
            return Err(Stop::OutOfTime.into());
        }
        if let Some(result) = result {
            return result;
        }
        if tried < TRIES {
            std::thread::sleep(PAUSE * tried);
        }
    }
    Err(Stop::KeptChanging.into())
}

/// A copy of the database `file` and its helper files in the private `folder`, taken while nothing
/// changed them (UA-R90). Plain reading and writing: the file is not opened as a database.
pub fn private_copy(file: &Path, folder: Option<&str>, clock: &Clock) -> Result<PathBuf, Stopped> {
    tries(clock, || {
        files::copy_unchanged(file, &files::Stamp::of(file), folder, clock)
    })
}

/// One try; `None` when the data changed while it was read. An error is thrown away then too:
/// "malformed" may only mean that someone was writing.
fn try_once(
    input: &AskInput,
    file: &Path,
    clock: &Arc<Clock>,
) -> Option<Result<AskAnswer, Stopped>> {
    let before = files::Stamp::of(file);
    if before.needs_repair() {
        let folder = input.copy_folder.as_deref();
        // From here on the copy is asked, so later changes of the app's own file don't matter.
        return files::copy_unchanged(file, &before, folder, clock).map(|copy| {
            let copy = copy?;
            door::repair(&copy, clock)?;
            ask(input, &copy, clock)
        });
    }
    let result = ask(input, file, clock);
    (files::Stamp::of(file) == before).then_some(result)
}

fn ask(input: &AskInput, file: &Path, clock: &Arc<Clock>) -> Result<AskAnswer, Stopped> {
    let conn = door::open(file, clock)?;
    match &input.query {
        Some(query) => {
            clock.set_query_end(Some(Instant::now() + QUERY_LIMIT));
            let rows = door::ask(conn, query, clock);
            clock.set_query_end(None);
            rows.map(AskAnswer::Rows)
        }
        None => tables::list(&conn, &input.notes, clock).map(AskAnswer::Tables),
    }
}

#[cfg(test)]
mod tests;
