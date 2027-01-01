//! The answers that the kinds of request share, and their words.

use rusqlite::Connection;
use vam_spec::app_core::{
    code, CoreAnswer, CoreError, CorePart, CoreResult, Fault, Needs, Place, MAX_WRONG_CHARS,
};
use vam_spec::app_files::{App, Question};
use vam_spec::app_output::clip_chars;

use crate::open::{self, Unusable};
use crate::place::Place as Shown;
use crate::rows::{self, NoData};
use crate::{rule, Run};

pub use vam_spec::app_core::LATE;

/// What the answer says when the time is over, however that was found. It claims nothing about
/// what was saved.
const TOO_SLOW_WORDS: &str = "it took longer than it may";
/// The fix for a question whose time ran out.
pub const LATE_FIX: &str = "Make the questions do less work.";

/// What a look and a prepare say when the record of the place is gone (FA-R252, FA-R257).
const GONE_WORDS: &str = "This is no longer here.";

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
        code::REFUSED | code::CHANGE_FAILED => then(&words, "Nothing was changed."),
        code::DAMAGED => then(&words, "Go back to older data."),
        _ => words,
    };
    error(code, message)
}

/// The answer of a press that would change a column by no allowed step (FA-R263): the sentence of
/// its line and no other words.
pub fn step_not_allowed(sentence: &str) -> CoreAnswer {
    error(code::STEP_NOT_ALLOWED, sentence.to_string())
}

pub fn too_slow() -> CoreAnswer {
    failed(code::TOO_SLOW, TOO_SLOW_WORDS.to_string())
}

/// The answer for an error of SQLite: `refused` when it has no code of its own.
pub fn sqlite(e: &rusqlite::Error) -> CoreAnswer {
    match open::stopped(e) {
        (Some(code::TOO_SLOW), _) => too_slow(),
        (code, words) => failed(code.unwrap_or(code::REFUSED), words),
    }
}

/// The answer for SQL that did not run under its list, or for the transaction around it.
pub fn stopped(stopped: rule::Stopped) -> CoreAnswer {
    let (code, words) = open::stopped(&stopped.error);
    if code == Some(code::TOO_SLOW) {
        return too_slow();
    }
    // The list says more than SQLite's "not authorized".
    let words = stopped
        .refused
        .map_or(words, |refused| clip_chars(&refused.words, MAX_WRONG_CHARS));
    failed(code.unwrap_or(code::REFUSED), words)
}

pub fn question_fault(question: &Question, wrong: &str, fix: &str) -> Fault {
    fault_of(
        &question.file,
        &question.name,
        question.sql.line,
        wrong,
        fix,
    )
}

/// [`question_fault`], where only the file, the name and the line of the question are kept.
pub fn fault_of(file: &str, name: &str, line: u32, wrong: &str, fix: &str) -> Fault {
    Fault {
        file: file.to_string(),
        line: Some(line),
        place: Some(Place::Question(name.to_string())),
        wrong: clip_chars(wrong, MAX_WRONG_CHARS),
        fix: fix.to_string(),
    }
}

/// The answer of a saved press without its data: `ok`, the message and why there is none
/// (FA-R15).
pub fn saved_without_data(message: String, fault: Option<Fault>) -> CoreAnswer {
    CoreAnswer {
        ok: true,
        result: Some(CoreResult { message }),
        core: fault.map(|fault| CorePart {
            faults: vec![fault],
            ..CorePart::default()
        }),
        ..CoreAnswer::default()
    }
}

/// `answer` of something saved, whose place is gone (FA-R259).
pub fn gone_after(mut answer: CoreAnswer) -> CoreAnswer {
    answer.core.get_or_insert_with(CorePart::default).gone = true;
    answer
}

/// The answer of a change that failed, after all of them are undone (FA-R68).
pub fn change_failed(fault: Fault) -> CoreAnswer {
    CoreAnswer {
        core: Some(CorePart {
            faults: vec![fault.clone()],
            ..CorePart::default()
        }),
        ..failed(code::CHANGE_FAILED, fault.to_string())
    }
}

/// The answer of saved changes without their data: `ok`, their files and why there is none
/// (FA-R67).
pub fn changed_without_data(files: Vec<String>, fault: Option<Fault>) -> CoreAnswer {
    CoreAnswer {
        ok: true,
        core: Some(CorePart {
            faults: fault.into_iter().collect(),
            changes: files,
            ..CorePart::default()
        }),
        ..CoreAnswer::default()
    }
}

/// `answer` with the change files that passed on the copy of a trial (FA-R70).
pub fn with_changes(mut answer: CoreAnswer, files: Vec<String>) -> CoreAnswer {
    if !files.is_empty() {
        answer.core.get_or_insert_with(CorePart::default).changes = files;
    }
    answer
}

/// The answer for data that says more changes were run than the app has, or less than none
/// (FA-R66). It is not a mistake at a place in the files, so it has no fault in the list.
pub fn wrong_number(number: i64, files: usize) -> CoreAnswer {
    let run = if number == 1 {
        "change was"
    } else {
        "changes were"
    };
    let has = if files == 1 {
        "change file"
    } else {
        "change files"
    };
    let words = format!(
        "data/app.db says that {number} {run} run, but the app has {files} {has}. Go back to \
         older data in the history"
    );
    failed(code::APP_FAULTS, words)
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
        Needs::Changes => "the data is older than the app: it needs a prepare",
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
pub fn seen(conn: &mut Connection, app: &App, place: Option<&Shown>, run: &Run) -> CoreAnswer {
    let empty = CoreAnswer {
        ok: true,
        ..CoreAnswer::default()
    };
    match rows::add(conn, app, run, empty, place) {
        Ok(answer) => answer,
        Err(NoData::Gone) => failed(code::NOT_THERE, GONE_WORDS.to_string()),
        Err(NoData::TooMuch(fault)) => failed(code::TOO_MUCH_DATA, fault.to_string()),
        Err(NoData::Late(_, words)) => failed(code::TOO_SLOW, words),
        Err(NoData::Failed(bad)) => match bad.error.as_ref() {
            // A damaged file, another writer and the time are not faults of the files.
            Some(e) if open::stopped(e).0.is_some() => sqlite(e),
            _ => with_faults(vec![bad.fault]),
        },
    }
}
