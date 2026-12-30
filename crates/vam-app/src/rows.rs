//! Running the questions of an app (full-apps FA-R9, FA-R16): `:many` gives a list of at most 200
//! rows, `:one` its first row or null. All of them together stay under the size of an answer.

use std::collections::HashSet;
use std::io::Write;

use rusqlite::{Connection, Statement};
use serde_json::{Map, Value};
use vam_ask::lock::json_value;
use vam_spec::app_ask::Column;
use vam_spec::app_core::{
    code, CoreAnswer, CorePart, Fault, Place, MAX_ANSWER_BYTES, MAX_QUESTION_ROWS, MAX_WRONG_CHARS,
    TOO_MUCH,
};
use vam_spec::app_files::{App, Question, Reading};
use vam_spec::app_output::clip_chars;

use crate::fault::{self, At, Batch};
use crate::logic::Ended;
use crate::rule::{self, List, Where};
use crate::{answers, open, reading, Run};

/// A statement that did not run: the fault that it may be, and SQLite's error, if it was SQLite
/// that stopped it.
#[derive(Debug)]
pub struct Failed {
    pub fault: Fault,
    pub error: Option<rusqlite::Error>,
}

/// What is wrong with the names of the columns of a question, and the fix.
pub struct BadColumns {
    wrong: String,
    fix: &'static str,
}

/// The columns of a question, each with the declared type if SQLite knows it. A name is made of
/// ASCII letters, digits and `_`, the names that a page can use, and is there once.
pub fn columns(statement: &Statement<'_>) -> Result<Vec<Column>, BadColumns> {
    const FIX: &str = "Add `as total`, or another name of its own, after that column.";
    let mut seen = HashSet::new();
    let mut columns = Vec::new();
    for column in statement.columns() {
        let name = column.name();
        let plain =
            !name.is_empty() && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_');
        let wrong = if !plain {
            format!(
                "`{name}` is not a name for a column: it takes only a to z, A to Z, digits and _"
            )
        } else if !seen.insert(name.to_string()) {
            format!("two columns are named `{name}`")
        } else {
            columns.push(Column {
                name: name.to_string(),
                kind: column.decl_type().unwrap_or_default().to_string(),
                note: None,
            });
            continue;
        };
        return Err(BadColumns { wrong, fix: FIX });
    }
    Ok(columns)
}

/// The fault of a question whose columns have bad names.
pub fn column_fault(question: &Question, bad: BadColumns) -> Failed {
    Failed {
        fault: Fault {
            file: "queries.sql".to_string(),
            line: Some(question.sql.line),
            place: Some(Place::Question(question.name.clone())),
            // The name is from the files and may be as long as they are.
            wrong: clip_chars(&bad.wrong, MAX_WRONG_CHARS),
            fix: bad.fix.to_string(),
        },
        error: None,
    }
}

/// The fault of a question that SQLite or the list stopped.
pub fn question_fault<'a>(
    conn: &mut Connection,
    app: &'a App,
    question: &'a Question,
    stopped: rule::Stopped,
) -> Failed {
    let (name, line) = (&question.name, question.sql.line);
    // The words of a question that the clock ended are the same whoever ends it.
    if open::stopped(&stopped.error).0 == Some(code::TOO_SLOW) {
        return Failed {
            fault: answers::question_fault(name, line, answers::LATE, answers::LATE_FIX),
            error: Some(stopped.error),
        };
    }
    let at = At {
        file: "queries.sql",
        place: Some(Place::Question(question.name.clone())),
        sql: &question.sql,
        under: Where::Question,
    };
    let spot = fault::locate(conn, &mut Batch::new(app), &at, &stopped);
    Failed {
        fault: fault::explain(conn, at, spot, &stopped),
        error: Some(stopped.error),
    }
}

/// The size of `value` as JSON, counted without writing it anywhere.
pub fn json_size(value: &impl serde::Serialize) -> usize {
    struct Count(usize);
    impl Write for Count {
        fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
            self.0 += bytes.len();
            Ok(bytes.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }
    let mut count = Count(0);
    serde_json::to_writer(&mut count, value).map_or(usize::MAX, |()| count.0)
}

/// How large the answer gets, and what gives the most of it: a question or reading logic.
#[derive(Default)]
pub struct Sizes<'a> {
    total: usize,
    largest: Option<Largest<'a>>,
}

struct Largest<'a> {
    bytes: usize,
    file: &'a str,
    name: &'a str,
    line: u32,
}

impl<'a> Sizes<'a> {
    pub fn add_question(&mut self, question: &'a Question, bytes: usize) {
        self.add("queries.sql", &question.name, question.sql.line, bytes);
    }

    pub fn add(&mut self, file: &'a str, name: &'a str, line: u32, bytes: usize) {
        self.total = self.total.saturating_add(bytes);
        if self.largest.as_ref().is_none_or(|most| bytes > most.bytes) {
            self.largest = Some(Largest {
                bytes,
                file,
                name,
                line,
            });
        }
    }

    /// Whether what was added is more than an answer holds by itself.
    pub fn over(&self) -> bool {
        self.total > MAX_ANSWER_BYTES
    }

    /// The fault of an answer that is too large (FA-R16).
    pub fn too_much(&self) -> Fault {
        let (file, name, line) = self
            .largest
            .as_ref()
            .map_or(("queries.sql", "", 1), |l| (l.file, l.name, l.line));
        let fix = if file == "queries.sql" {
            "For this question choose fewer columns."
        } else {
            "Give less from this function."
        };
        let mut fault = answers::question_fault(name, line, TOO_MUCH, fix);
        fault.file = file.to_string();
        fault
    }
}

/// Why the questions give no data.
#[derive(Debug)]
pub enum NoData {
    Failed(Box<Failed>),
    /// All of it would be over the size of an answer.
    TooMuch(Fault),
    /// Reading logic was not done in time, with the words that name it.
    Late(Box<Fault>, String),
}

impl NoData {
    pub fn into_fault(self) -> Fault {
        match self {
            NoData::Failed(bad) => bad.fault,
            NoData::TooMuch(fault) => fault,
            NoData::Late(fault, _) => *fault,
        }
    }
}

/// Runs the questions and gives `answer` with their data in `state`, and in `more` those that
/// have more rows. No part of it when one fails or when the whole answer is too large.
pub fn add(
    conn: &mut Connection,
    app: &App,
    run: &Run,
    mut answer: CoreAnswer,
) -> Result<CoreAnswer, NoData> {
    let mut state = Map::new();
    let mut more = Vec::new();
    let mut sizes = Sizes::default();
    let mut list = List::default();
    for question in &app.questions {
        run.running(&question.name);
        // What may still be kept. Past it the rows are only measured, to name the largest.
        let room = MAX_ANSWER_BYTES.saturating_sub(sizes.total);
        let asked = list.under(conn, Where::Question, |conn| ask(conn, question, room));
        match asked {
            Ok(Ok(asked)) => {
                sizes.add_question(question, asked.bytes);
                if asked.more {
                    more.push(question.name.clone());
                }
                if sizes.over() {
                    state.clear();
                } else {
                    state.insert(question.name.clone(), asked.data);
                }
            }
            Ok(Err(bad)) => {
                return Err(NoData::Failed(Box::new(column_fault(question, bad))));
            }
            Err(stopped) => {
                let failed = question_fault(conn, app, question, stopped);
                return Err(NoData::Failed(Box::new(failed)));
            }
        };
    }
    reading::within_place_time(run, || {
        for logic in &app.readings {
            run.running(&logic.name);
            let worked = match reading::work_out(conn, app, run, logic) {
                Ok(worked) => worked,
                Err(ended) => return Err(no_reading(logic, ended)),
            };
            sizes.add(
                &logic.file,
                &logic.name,
                logic.line,
                json_size(&worked.data),
            );
            if worked.more {
                more.push(logic.name.clone());
            }
            if sizes.over() {
                state.clear();
            } else {
                state.insert(logic.name.clone(), worked.data);
            }
        }
        Ok(())
    })?;
    if !sizes.over() {
        answer.state = Some(state);
        if !more.is_empty() {
            answer.core.get_or_insert_with(CorePart::default).more = more;
        }
        // The exact size, of all that is printed.
        if json_size(&answer) <= MAX_ANSWER_BYTES {
            return Ok(answer);
        }
    }
    Err(NoData::TooMuch(sizes.too_much()))
}

/// Why reading logic gives no data, as for a question that failed (FA-R292).
fn no_reading(logic: &Reading, ended: Ended) -> NoData {
    let fault = reading::fault(logic, &ended);
    match ended {
        Ended::TooSlow { .. } => NoData::Late(Box::new(fault), ended.words()),
        Ended::Sql(stopped) => NoData::Failed(Box::new(Failed {
            fault,
            error: Some(stopped.error),
        })),
        _ => NoData::Failed(Box::new(Failed { fault, error: None })),
    }
}

/// What one question gave.
struct Asked {
    /// Not all of it when `bytes` is over the room that there was.
    data: Value,
    more: bool,
    /// At most the size of all of it as JSON.
    bytes: usize,
}

fn ask(
    conn: &Connection,
    question: &Question,
    room: usize,
) -> rusqlite::Result<Result<Asked, BadColumns>> {
    let mut statement = conn.prepare(&question.sql.text)?;
    let columns = match columns(&statement) {
        Ok(columns) => columns,
        Err(bad) => return Ok(Err(bad)),
    };
    let names: Vec<usize> = columns.iter().map(|c| json_size(&c.name)).collect();
    let mut rows = statement.raw_query();
    let mut list = Vec::new();
    let (mut seen, mut bytes, mut more) = (0, 0_usize, false);
    while let Some(row) = rows.next()? {
        // The one row too many is not read any further.
        if seen == MAX_QUESTION_ROWS {
            more = true;
            break;
        }
        seen += 1;
        let mut cells = Map::new();
        for (i, column) in columns.iter().enumerate() {
            let value = json_value(row.get_ref(i)?);
            // A colon and a comma, or a brace, go with each cell.
            let size = names.get(i).copied().unwrap_or_default() + json_size(&value) + 2;
            bytes = bytes.saturating_add(size);
            if bytes <= room {
                cells.insert(column.name.clone(), value);
            }
        }
        if bytes <= room {
            list.push(Value::Object(cells));
        } else {
            list.clear();
        }
        if !question.many {
            break;
        }
    }
    let data = if question.many {
        Value::Array(list)
    } else {
        list.pop().unwrap_or(Value::Null)
    };
    Ok(Ok(Asked { data, more, bytes }))
}
