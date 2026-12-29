//! The answers that the kinds of request share, and their words.

use rusqlite::Connection;
use vam_spec::app_core::{code, CoreAnswer, CoreError, CorePart, Fault, Needs};
use vam_spec::app_files::App;

use crate::open::{self, Unusable};
use crate::{rows, rule, Run};

/// An answer with an `error`, and no data.
fn error(code: &str, message: String) -> CoreAnswer {
    CoreAnswer {
        error: Some(CoreError {
            code: code.to_string(),
            message,
        }),
        ..CoreAnswer::default()
    }
}

/// `words` and then `more`, as two sentences.
fn then(words: &str, more: &str) -> String {
    let end = if words.ends_with(['.', '?', '!']) {
        ""
    } else {
        "."
    };
    format!("{words}{end} {more}")
}

/// The error `code` for `words`, with what that code tells the person.
pub fn failed(code: &str, words: String) -> CoreAnswer {
    let message = match code {
        code::REFUSED => then(&words, "Nothing was changed."),
        code::DAMAGED => then(&words, "Go back to older data."),
        _ => words,
    };
    error(code, message)
}

/// The answer for an error of SQLite: `refused` when it has no code of its own.
pub fn sqlite(e: &rusqlite::Error) -> CoreAnswer {
    let (code, words) = open::stopped(e);
    failed(code.unwrap_or(code::REFUSED), words)
}

/// The answer for SQL that did not run under its list, or for the transaction around it.
pub fn stopped(stopped: rule::Stopped) -> CoreAnswer {
    let (code, words) = open::stopped(&stopped.error);
    // The list says more than SQLite's "not authorized".
    let words = stopped.refused.map_or(words, |refused| refused.words);
    failed(code.unwrap_or(code::REFUSED), words)
}

pub fn unusable(unusable: &Unusable) -> CoreAnswer {
    match unusable {
        Unusable::NotAFile(name) => failed(
            code::DAMAGED,
            format!("{name} is a link or a folder, not a file"),
        ),
        Unusable::Unreadable(e) => failed(code::REFUSED, format!("the data can't be read ({e})")),
    }
}

/// The answer of a look that would have to write first (FA-R12).
pub fn needs(needs: Needs) -> CoreAnswer {
    let words = match needs {
        Needs::Tables => "the data has no tables yet: it needs a prepare",
        Needs::Repair => "the data must be repaired first: it needs a prepare",
    };
    CoreAnswer {
        core: Some(CorePart {
            needs: Some(needs),
            ..CorePart::default()
        }),
        ..error(code::NEEDS_PREPARE, words.to_string())
    }
}

pub fn with_faults(faults: Vec<Fault>) -> CoreAnswer {
    let message = faults.first().map(Fault::to_string).unwrap_or_default();
    CoreAnswer {
        core: Some(CorePart {
            faults,
            ..CorePart::default()
        }),
        ..error(code::APP_FAULTS, message)
    }
}

/// The answer of a look or a prepare from its questions: the data, or why there is none.
pub fn seen(conn: &mut Connection, app: &App, run: &Run) -> CoreAnswer {
    match rows::run(conn, app, run) {
        Ok(state) => CoreAnswer {
            ok: true,
            state: Some(state),
            ..CoreAnswer::default()
        },
        Err(bad) => match bad.error.as_ref() {
            // A damaged file, another writer and the time are not faults of the files.
            Some(e) if open::stopped(e).0.is_some() => sqlite(e),
            _ => with_faults(vec![bad.fault]),
        },
    }
}
