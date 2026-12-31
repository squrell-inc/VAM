//! Running the questions of an app (full-apps FA-R9, FA-R16): `:many` gives a list of at most 200
//! rows, `:one` its first row or null. All of them together stay under the size of an answer.

use std::collections::{BTreeMap, HashSet};
use std::io::Write;

use rusqlite::types::Value as Bound;
use rusqlite::{Connection, Statement};
use serde_json::{Map, Value};
use vam_ask::lock::json_value;
use vam_spec::app_ask::Column;
use vam_spec::app_core::{
    code, CoreAnswer, CorePart, Fault, PageOf, Place, MAX_ANSWER_BYTES, MAX_QUESTION_ROWS,
    MAX_WRONG_CHARS, TOO_MUCH,
};
use vam_spec::app_files::{App, Question, Reading};
use vam_spec::app_output::clip_chars;

use crate::fault::{self, At, Batch};
use crate::logic::Ended;
use crate::place;
use crate::rule::{self, List, Where};
use crate::{answers, open, reading, values, Run};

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
            file: question.file.clone(),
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
    // The words of a question that the clock ended are the same whoever ends it.
    if open::stopped(&stopped.error).0 == Some(code::TOO_SLOW) {
        return Failed {
            fault: answers::question_fault(question, answers::LATE, answers::LATE_FIX),
            error: Some(stopped.error),
        };
    }
    let at = At {
        file: &question.file,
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
        self.add(&question.file, &question.name, question.sql.line, bytes);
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
        let fix = if file.ends_with(".sql") {
            "For this question choose fewer columns."
        } else {
            "Give less from this function."
        };
        answers::fault_of(file, name, line, TOO_MUCH, fix)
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
    /// The record of the place is gone (FA-R252).
    Gone,
}

impl NoData {
    pub fn into_fault(self) -> Option<Fault> {
        match self {
            NoData::Failed(bad) => Some(bad.fault),
            NoData::TooMuch(fault) => Some(fault),
            NoData::Late(fault, _) => Some(*fault),
            NoData::Gone => None,
        }
    }
}

/// Runs the questions of `place`, or all of them for an app without screens, and gives `answer`
/// with their data in `state`, in `more` those that have more rows, and the place that was worked
/// out (FA-R249). No part of it when one fails, when the whole answer is too large or when the
/// place is gone.
pub fn add(
    conn: &mut Connection,
    app: &App,
    run: &Run,
    mut answer: CoreAnswer,
    place: Option<&place::Place>,
) -> Result<CoreAnswer, NoData> {
    let mut state = Map::new();
    let mut more = Vec::new();
    let mut pages = BTreeMap::new();
    let mut sizes = Sizes::default();
    let mut list = List::default();
    let mut values = place.map(|place| place.bound.clone()).unwrap_or_default();
    let required = place.map(|place| place.required()).unwrap_or_default();
    let mut at = place.map(|place| place.at.clone());
    let mut questions: Vec<&Question> = app
        .questions
        .iter()
        .filter(|question| place.is_none_or(|place| place.asks(app, &question.name)))
        .collect();
    // The one with pages goes first: it says which page the others are asked for.
    questions.sort_by_key(|question| question.page.is_none());
    for question in questions {
        run.running(&question.name);
        // What may still be kept. Past it the rows are only measured, to name the largest.
        let room = MAX_ANSWER_BYTES.saturating_sub(sizes.total);
        let asked = list.under(conn, Where::Question, |conn| {
            ask(conn, question, &values, &required, room)
        });
        match asked {
            Ok(Ok(asked)) => {
                if asked.gone {
                    return Err(NoData::Gone);
                }
                sizes.add_question(question, asked.bytes);
                if asked.more {
                    more.push(question.name.clone());
                }
                if let Some(page) = asked.page {
                    values.insert("page".to_string(), Bound::Integer(page.page.into()));
                    if let Some(at) = &mut at {
                        at.values.insert("page".to_string(), page.page.into());
                    }
                    pages.insert(question.name.clone(), page);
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
    // Only what the place names runs at it (FA-R290), so that one failing function leaves the
    // other screens working (FA-R292).
    let readings = app
        .readings
        .iter()
        .filter(|logic| place.is_none_or(|place| place.asks(app, &logic.name)));
    reading::within_place_time(run, || {
        for logic in readings {
            run.running(&logic.name);
            // The route's values that it takes (FA-R291), with the page that was given.
            let given = reading::values(logic, at.as_ref());
            let worked = match reading::work_out(conn, app, run, logic, &given) {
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
        if !more.is_empty() || at.is_some() {
            let core = answer.core.get_or_insert_with(CorePart::default);
            core.more = more;
            core.pages = pages;
            // Until there is a picture of the first screen, this data must not be saved as one.
            core.old_picture = at.as_ref().is_some_and(|at| !place::is_first(app, at));
            core.at = at;
            core.went = place.is_some_and(|place| place.went);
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
pub(crate) struct Asked {
    /// Not all of it when `bytes` is over the room that there was.
    pub(crate) data: Value,
    more: bool,
    /// The page that was given, of a question with `:page`.
    page: Option<PageOf>,
    /// It is the record of the place, and there is none.
    gone: bool,
    /// At most the size of all of it as JSON.
    bytes: usize,
}

/// The rows that were taken of one run of a question.
#[derive(Default)]
struct Taken {
    list: Vec<Value>,
    more: bool,
    /// Rows stepped through.
    seen: u64,
    bytes: usize,
}

/// Steps through the question: skips `skip` rows and keeps at most `take`. With `count` it goes
/// on to the end, else one row past what it takes tells that there are more.
fn step(
    statement: &mut Statement<'_>,
    columns: &[Column],
    (skip, take, count): (u64, u64, bool),
    room: usize,
    keep_fitting: bool,
) -> rusqlite::Result<Taken> {
    let names: Vec<usize> = columns.iter().map(|c| json_size(&c.name)).collect();
    let mut rows = statement.raw_query();
    let mut taken = Taken::default();
    let end = skip.saturating_add(take);
    while let Some(row) = rows.next()? {
        // The one row too many is not read any further.
        if !count && taken.seen == end {
            taken.more = true;
            break;
        }
        taken.seen = taken.seen.saturating_add(1);
        if taken.seen <= skip || taken.seen > end {
            continue;
        }
        let mut cells = Map::new();
        for (i, column) in columns.iter().enumerate() {
            let value = json_value(row.get_ref(i)?);
            // A colon and a comma, or a brace, go with each cell.
            let size = names.get(i).copied().unwrap_or_default() + json_size(&value) + 2;
            taken.bytes = taken.bytes.saturating_add(size);
            if taken.bytes <= room {
                cells.insert(column.name.clone(), value);
            }
        }
        if taken.bytes <= room {
            taken.list.push(Value::Object(cells));
        } else if !keep_fitting {
            taken.list.clear();
        }
        // A question of one row is not stepped on: a later row could fail it.
        if !count && end == 1 {
            break;
        }
    }
    Ok(taken)
}

/// The first `most` rows of a question, as many of them as `room` bytes hold: a list, or for a
/// question of one row that row or null.
pub(crate) fn first_rows(
    conn: &Connection,
    question: &Question,
    values: &BTreeMap<String, Bound>,
    most: u64,
    room: usize,
) -> rusqlite::Result<Option<Value>> {
    let mut statement = conn.prepare(&question.sql.text)?;
    let Ok(columns) = columns(&statement) else {
        return Ok(None);
    };
    values::bind(&mut statement, values)?;
    let most = match question.page {
        Some(size) => most.min(size.into()),
        None if question.many => most,
        None => 1,
    };
    let mut list = step(&mut statement, &columns, (0, most, false), room, true)?.list;
    Ok(Some(if question.many {
        Value::Array(list)
    } else {
        list.pop().unwrap_or(Value::Null)
    }))
}

pub(crate) fn ask(
    conn: &Connection,
    question: &Question,
    values: &BTreeMap<String, Bound>,
    required: &HashSet<&str>,
    room: usize,
) -> rusqlite::Result<Result<Asked, BadColumns>> {
    let mut statement = conn.prepare(&question.sql.text)?;
    let columns = match columns(&statement) {
        Ok(columns) => columns,
        Err(bad) => return Ok(Err(bad)),
    };
    values::bind(&mut statement, values)?;
    let names_record = (1..=statement.parameter_count()).any(|at| {
        let name = statement.parameter_name(at);
        let name = name.and_then(|name| name.strip_prefix(':'));
        name.is_some_and(|name| required.contains(name))
    });
    let mut page = None;
    let taken = match question.page {
        // It is stepped through as it is written: another `select` around it could lose its order.
        Some(size) => {
            let size = u64::from(size);
            let asked = match values.get("page") {
                Some(Bound::Integer(page)) => u64::try_from(*page).unwrap_or(1).max(1),
                _ => 1,
            };
            let skip = |page: u64| (page - 1).saturating_mul(size);
            let mut taken = step(
                &mut statement,
                &columns,
                (skip(asked), size, true),
                room,
                false,
            )?;
            let last = taken.seen.div_ceil(size).clamp(1, u32::MAX.into());
            let given = asked.min(last);
            if given != asked {
                let mut values = values.clone();
                values.insert("page".to_string(), Bound::Integer(given as i64));
                values::bind(&mut statement, &values)?;
                taken = step(
                    &mut statement,
                    &columns,
                    (skip(given), size, true),
                    room,
                    false,
                )?;
            }
            page = Some(PageOf {
                page: given as u32,
                last: last as u32,
                total: taken.seen,
            });
            taken
        }
        None => {
            let most = if question.many {
                MAX_QUESTION_ROWS as u64
            } else {
                1
            };
            step(&mut statement, &columns, (0, most, false), room, false)?
        }
    };
    let Taken {
        mut list,
        more,
        seen,
        bytes,
    } = taken;
    let data = if question.many {
        Value::Array(list)
    } else {
        list.pop().unwrap_or(Value::Null)
    };
    Ok(Ok(Asked {
        data,
        more: more && question.many,
        page,
        gone: !question.many && seen == 0 && names_record,
        bytes,
    }))
}
