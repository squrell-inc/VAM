//! A check (full-apps FA-R7): the tables are made in memory, every question and action is
//! prepared, and the questions run with no rows and then with those of `sample.sql`. When the app
//! is published again, the new change files run on the old tables, and the result is compared with
//! the new ones (FA-R63). No file is opened.

use std::collections::{BTreeMap, HashSet};
use std::sync::Arc;

use rusqlite::config::DbConfig;
use rusqlite::types::Value as Bound;
use rusqlite::{ffi, Connection, Statement};
use serde_json::{Map, Value};
use vam_ask::Clock;
use vam_spec::app_ask::{Column, Stop};
use vam_spec::app_core::{
    code, Fault, OldTables, Place, MAX_FAULTS, MAX_QUESTION_ROWS, MAX_TRIED_ROWS, MAX_WRONG_CHARS,
    TRIED_NAMES_ONLY,
};
use vam_spec::app_files::sql::Sql;
use vam_spec::app_files::{
    self, App, Body, Question, Reading, Screen, ValueDef, ValueKind, LIB, PERSON_PARAM,
};
use vam_spec::app_output::clip_chars;

use crate::fault::{self, At, Batch};
use crate::rows::{self, Sizes};
use crate::rule::{self, List, Step, Where};
use crate::{changes, compare, logic, open, reading, steps, values, Run};

/// The columns of each question, by its name.
pub type Columns = BTreeMap<String, Vec<Column>>;

/// The shape of each reading logic, by its name; none without sample rows.
pub type Shapes = BTreeMap<String, Value>;

/// The data that a publish fills the HTML parts with (FA-R322): of the empty tables, of the
/// sample rows, and, when a question found no row in either, one more with a row made from its
/// columns ([`names_round`]). None for an app without HTML parts.
pub type Tried = Vec<Map<String, Value>>;

/// Most bytes of one round of [`Tried`].
const TRIED_BYTES: usize = 48 * 1024;

/// What a check of sound files gives.
pub enum Checked {
    Columns(Columns, Shapes, Tried),
    /// The columns would be over the size of an answer: the question with the most of them.
    TooMuch(Fault),
}

/// The first 20 faults by file and line, each once (FA-R4), kept as they are found, so that no
/// more than those are worked out.
#[derive(Default)]
struct Failures {
    first: Vec<Fault>,
    /// The error of a statement that the time ended.
    late: Option<rusqlite::Error>,
}

fn order(fault: &Fault) -> (&str, Option<u32>) {
    (&fault.file, fault.line)
}

impl Failures {
    /// Whether a fault of `file` at `line` or after it may still be one of the 20.
    fn takes(&self, file: &str, line: u32) -> bool {
        let last = self.first.last().map(order);
        self.first.len() < MAX_FAULTS || last.is_some_and(|last| (file, Some(line)) < last)
    }

    fn add(&mut self, fault: Fault) {
        if !self.first.contains(&fault) {
            let at = self
                .first
                .partition_point(|known| order(known) <= order(&fault));
            self.first.insert(at, fault);
            self.first.truncate(MAX_FAULTS);
        }
    }

    /// A statement that SQLite or the list of its place stopped.
    fn stopped<'a>(
        &mut self,
        conn: &mut Connection,
        batch: &mut Batch<'a>,
        at: At<'a>,
        stopped: rule::Stopped,
    ) {
        if open::stopped(&stopped.error).0 == Some(code::TOO_SLOW) {
            self.late = Some(stopped.error);
            return;
        }
        // Where it is, is found first: the near names of the fix take longer.
        if !self.takes(at.file, at.sql.line) {
            return;
        }
        let spot = fault::locate(conn, batch, &at, &stopped);
        if self.takes(spot.file, spot.line) {
            self.add(fault::explain(conn, at, spot, &stopped));
        }
    }
}

/// Makes the tables: each statement of `tables.sql` under its list.
fn make_tables<'a>(conn: &mut Connection, batch: &mut Batch<'a>, failed: &mut Failures) {
    for sql in &batch.app.tables {
        let at = At {
            file: "tables.sql",
            place: None,
            sql,
            under: Where::Tables,
        };
        step(conn, batch, at, failed);
    }
}

/// Makes the old tables in a database of their own, runs the new change files on them, and notes
/// where the result is not `want`, or the change that failed.
fn compare_old<'a>(
    want: &Connection,
    batch: &mut Batch<'a>,
    old: &OldTables,
    clock: &Arc<Clock>,
    failed: &mut Failures,
) -> rusqlite::Result<()> {
    let mut conn = open::memory(clock)?;
    let mut list = List::default();
    for sql in app_files::cut_tables(&old.tables) {
        // It was published, so a failure says nothing about the new files.
        list.under(&mut conn, Where::Tables, |conn| {
            conn.prepare(&sql.text)?.raw_execute().map(drop)
        })
        .map_err(|stopped| stopped.error)?;
    }
    // The switch does nothing inside a transaction.
    conn.set_db_config(DbConfig::SQLITE_DBCONFIG_ENABLE_FKEY, false)?;
    conn.execute_batch("BEGIN")?;
    let app = batch.app;
    for change in app.changes.iter().skip(old.changes as usize) {
        for sql in &change.statements {
            if let Err(stopped) = changes::apply(&mut conn, &mut list, sql) {
                let at = At {
                    file: &change.file,
                    place: None,
                    sql,
                    under: Where::Change(Step::of(sql)),
                };
                // What comes after would only fail because of it.
                failed.stopped(&mut conn, batch, at, stopped);
                return Ok(());
            }
        }
    }
    for fault in compare::differences(want, &conn)? {
        failed.add(fault);
    }
    Ok(())
}

/// Checks `app` with SQLite: the columns of its questions, or the faults of what failed. `old` is
/// what is published, if something is. An error is one that says nothing about the files, such as
/// that the time is over.
pub fn check(
    app: &App,
    old: Option<&OldTables>,
    run: &Run,
) -> rusqlite::Result<Result<Checked, Vec<Fault>>> {
    let clock = &run.clock;
    let mut conn = open::memory(clock)?;
    let mut batch = Batch::new(app);
    let mut failed = Failures::default();
    make_tables(&mut conn, &mut batch, &mut failed);
    // What was made may still be no table: a view of the same name takes the place of
    // `create table if not exists`.
    if failed.first.is_empty() && failed.late.is_none() && !open::has_tables(&conn)? {
        failed.add(app_files::no_table());
    }
    // Without its tables the rest would only say that they are missing.
    if let Some(late) = failed.late.take() {
        return Err(late);
    }
    if !failed.first.is_empty() {
        return Ok(Err(failed.first));
    }
    for fault in steps::faults(&conn, app)? {
        failed.add(fault);
    }
    if let Some(old) = old {
        compare_old(&conn, &mut batch, old, clock, &mut failed)?;
    }

    let today: String = conn.query_row("SELECT date('now')", [], |row| row.get(0))?;
    let mut columns = Columns::new();
    let mut sizes = Sizes::default();
    let mut sound = Vec::new();
    for question in &app.questions {
        let uses = uses(app, question, &today);
        let found = prepare_question(&mut conn, &mut batch, question, &uses.defs, &mut failed);
        if let Some(found) = found {
            sizes.add_question(question, rows::json_size(&found));
            if sizes.over() {
                columns.clear();
            } else {
                columns.insert(question.name.clone(), found);
            }
            sound.push((question, uses.runs));
        }
    }
    for action in &app.actions {
        for sql in &action.statements {
            let at = At {
                file: &action.file,
                place: Some(Place::Action(action.name.clone())),
                sql,
                under: Where::Action,
            };
            let prepared = batch.list.under(&mut conn, at.under, |conn| {
                Ok(unknown_param(
                    &conn.prepare(&sql.text)?,
                    &action.values,
                    true,
                ))
            });
            match prepared {
                Ok(None) => {}
                Ok(Some(name)) => failed.add(param_fault(at, &name)),
                Err(stopped) => failed.stopped(&mut conn, &mut batch, at, stopped),
            }
        }
    }

    let broken = load_logic(&mut conn, app, run, &mut failed);
    let readings: Vec<&Reading> = app
        .readings
        .iter()
        .filter(|r| !broken.contains(r.file.as_str()) && !broken.contains(LIB))
        .collect();
    let places = places(app, &readings, &today);
    let mut shapes = Shapes::new();

    let html = app.blocks.iter().any(|b| matches!(b.body, Body::Html(_)));
    let mut tried = Tried::new();
    run_questions(&mut conn, &mut batch, &sound, &mut failed);
    let mut round = Map::new();
    if html {
        tried_questions(&conn, &sound, &mut round);
    }
    run_readings(
        &mut conn,
        app,
        run,
        &places,
        &mut failed,
        html.then_some(&mut round),
    );
    if html {
        tried.push(round);
    }
    if !app.sample.is_empty() {
        for sql in &app.sample {
            step(&mut conn, &mut batch, sample(sql), &mut failed);
        }
        run_questions(&mut conn, &mut batch, &sound, &mut failed);
        let mut round = Map::new();
        if html {
            tried_questions(&conn, &sound, &mut round);
        }
        shapes = run_readings(
            &mut conn,
            app,
            run,
            &places,
            &mut failed,
            html.then_some(&mut round),
        );
        if html {
            tried.push(round);
        }
    }

    if let Some(late) = failed.late {
        return Err(late);
    }
    if let Some(round) = names_round(&tried, &sound, &columns) {
        tried.push(round);
    }
    Ok(if !failed.first.is_empty() {
        Err(failed.first)
    } else if sizes.over() {
        Ok(Checked::TooMuch(sizes.too_much()))
    } else {
        Ok(Checked::Columns(columns, shapes, tried))
    })
}

/// Compiles every file of `logic/`, and looks for each function (FA-R293). Nothing is called.
/// Gives the files that are wrong.
fn load_logic<'a>(
    conn: &mut Connection,
    app: &'a App,
    run: &Run,
    failed: &mut Failures,
) -> HashSet<&'a str> {
    let actions = app
        .actions
        .iter()
        .filter_map(|a| Some((a.logic.as_deref()?, a.name.as_str())));
    let readings = app
        .readings
        .iter()
        .map(|r| (r.file.as_str(), r.name.as_str()));
    let mut entries: Vec<(&str, &str)> = actions.chain(readings).collect();
    // A file with no entry, as `lib.js` alone, is compiled too.
    for file in app.scripts.keys() {
        let named = entries.iter().any(|(named, _)| named == file);
        if !named && (file != LIB || entries.is_empty()) {
            entries.push((file, ""));
        }
    }
    let mut broken = HashSet::new();
    for (file, function) in entries {
        if broken.contains(file) || broken.contains(LIB) {
            continue;
        }
        let logic = reading::entry(app, file, function);
        if let Err(ended) = logic::load(conn, run, &logic) {
            if time_is_over(run, failed) {
                break;
            }
            let fault = reading::load_fault(&logic, &ended);
            // A missing function says nothing about the others of its file.
            if !fault.wrong.starts_with("there is no function") {
                broken.insert(if fault.file == LIB { LIB } else { file });
            }
            failed.add(fault);
        }
    }
    broken
}

/// Whether the time of the check is over, which says nothing about the files.
fn time_is_over(run: &Run, failed: &mut Failures) -> bool {
    let late = run.clock.late(Default::default()).is_some();
    if late {
        let error = ffi::Error::new(ffi::SQLITE_INTERRUPT);
        failed.late = Some(rusqlite::Error::SqliteFailure(error, None));
    }
    late
}

/// Reading logic with the values that it is run with.
type Called<'a> = (&'a Reading, Map<String, Value>);

/// The reading logic of each place, with the values of FA-R253: for each screen what it and the
/// frame name, and then what none names. A function is run once with the same values.
fn places<'a>(app: &'a App, readings: &[&'a Reading], today: &str) -> Vec<Vec<Called<'a>>> {
    let mut seen = HashSet::new();
    let mut named = HashSet::new();
    let mut places: Vec<Vec<Called<'a>>> = Vec::new();
    for screen in &app.screens {
        let (_, values) = screen_values(screen, today);
        let mut place = Vec::new();
        for &logic in readings {
            let name = &logic.name;
            if !screen.questions.contains(name) && !app.frame.contains(name) {
                continue;
            }
            named.insert(name.as_str());
            let given: Map<String, Value> = logic
                .values
                .iter()
                .filter_map(|v| Some((v.name.clone(), values.get(&v.name)?.clone())))
                .collect();
            if seen.insert((name.as_str(), Value::Object(given.clone()).to_string())) {
                place.push((logic, given));
            }
        }
        places.push(place);
    }
    let rest = readings.iter().copied();
    let rest = rest.filter(|logic| !named.contains(logic.name.as_str()));
    places.push(rest.map(|logic| (logic, Map::new())).collect());
    places
}

/// Runs the reading logic of each place as a look would, and gives the shape of what each
/// returned.
fn run_readings(
    conn: &mut Connection,
    app: &App,
    run: &Run,
    places: &[Vec<Called<'_>>],
    failed: &mut Failures,
    mut data: Option<&mut Map<String, Value>>,
) -> Shapes {
    let mut shapes = Shapes::new();
    let mut wrong = HashSet::new();
    for place in places {
        // All reading logic of one place shares a time, as in a look (FA-R286).
        reading::within_place_time(run, || {
            for (logic, values) in place {
                // Without screens there is no route that could give values.
                if app.screens.is_empty() && !logic.values.is_empty() {
                    failed.add(Fault {
                        file: logic.file.clone(),
                        line: Some(logic.line),
                        place: Some(Place::Question(logic.name.clone())),
                        wrong: "an app without screens gives reading logic no values".to_string(),
                        fix: "Remove the values from the header.".to_string(),
                    });
                    continue;
                }
                // One fault of a function is enough: the next screen would say it again.
                if wrong.contains(&logic.name) {
                    continue;
                }
                match reading::work_out(conn, app, run, logic, values) {
                    Ok(worked) => {
                        let shape = reading::shape(&worked.data);
                        let shape = match shapes.remove(&logic.name) {
                            Some(known) => reading::merged(known, shape),
                            None => shape,
                        };
                        shapes.insert(logic.name.clone(), shape);
                        if let Some(data) = data.as_deref_mut() {
                            keep(data, &logic.name, worked.data);
                        }
                    }
                    Err(ended) => {
                        // Only the time of the check says nothing about the files.
                        if run.clock.late(Default::default()) == Some(Stop::OutOfTime) {
                            time_is_over(run, failed);
                            break;
                        }
                        failed.add(reading::fault(logic, &ended));
                        wrong.insert(logic.name.clone());
                        // The time of the place is over: the rest of it has none.
                        if run.clock.late(Default::default()).is_some() {
                            break;
                        }
                    }
                }
            }
        });
        if failed.late.is_some() {
            break;
        }
    }
    shapes
}

/// The first rows of each question, as a look gives them. What fails here failed
/// [`run_questions`] too, which tells it.
fn tried_questions(
    conn: &Connection,
    questions: &[(&Question, Vec<BTreeMap<String, Bound>>)],
    data: &mut Map<String, Value>,
) {
    for (question, runs) in questions {
        // The values of the first screen that find a row: another screen's may find none.
        let mut kept = None;
        for values in runs {
            // Cut to the rows first, so that long rows beyond them take no room.
            let most = MAX_TRIED_ROWS as u64;
            let found = rows::first_rows(conn, question, values, most, TRIED_BYTES);
            let Ok(Some(found)) = found else {
                continue;
            };
            let row = has_row(&found);
            if row || kept.is_none() {
                kept = Some(found);
            }
            if row {
                break;
            }
        }
        if let Some(found) = kept {
            keep(data, &question.name, found);
        }
    }
}

fn has_row(found: &Value) -> bool {
    match found {
        Value::Null => false,
        Value::Array(list) => !list.is_empty(),
        _ => true,
    }
}

/// A question that found no row, as with a stand-in for a record's `id`, shows none of its
/// columns, so a misspelled hole would read as nothing (FA-R322). The last round again, with one
/// row made from the columns of each such question, marked [`TRIED_NAMES_ONLY`]: only a name that
/// is not there counts in it, since the values are made up.
fn names_round(
    tried: &[Map<String, Value>],
    questions: &[(&Question, Vec<BTreeMap<String, Bound>>)],
    columns: &Columns,
) -> Option<Map<String, Value>> {
    let mut round = tried.last()?.clone();
    let mut stood_in = false;
    for (question, _) in questions {
        let name = &question.name;
        if tried
            .iter()
            .any(|round| round.get(name).is_some_and(has_row))
        {
            continue;
        }
        let Some(columns) = columns.get(name) else {
            continue;
        };
        let row: Map<String, Value> = columns
            .iter()
            .map(|column| (column.name.clone(), made_up(&column.kind)))
            .collect();
        let row = Value::Object(row);
        let found = if question.many {
            Value::Array(vec![row])
        } else {
            row
        };
        round.insert(name.clone(), found);
        stood_in = true;
    }
    round.insert(TRIED_NAMES_ONLY.to_string(), Value::Bool(true));
    stood_in.then_some(round)
}

/// A value of a column of the declared type `kind`: a date for text and dates, and else a number.
fn made_up(kind: &str) -> Value {
    let kind = kind.to_ascii_uppercase();
    let text = ["CHAR", "TEXT", "CLOB", "DATE", "TIME"];
    if text.iter().any(|word| kind.contains(word)) {
        Value::from("2026-01-01")
    } else {
        Value::from(1)
    }
}

/// Puts `found` into a round, a list cut to the rows that still fit.
fn keep(data: &mut Map<String, Value>, name: &str, mut found: Value) {
    if let Value::Array(list) = &mut found {
        list.truncate(MAX_TRIED_ROWS);
    }
    let room = TRIED_BYTES.saturating_sub(rows::json_size(data));
    while rows::json_size(&found) > room {
        match &mut found {
            Value::Array(list) if !list.is_empty() => {
                list.pop();
            }
            _ => return,
        }
    }
    data.insert(name.to_string(), found);
}

fn sample(sql: &Sql) -> At<'_> {
    At {
        file: "sample.sql",
        place: None,
        sql,
        under: Where::Sample,
    }
}

/// The second lock of the parameters, after the reader's (FA-R3): the first one that SQLite found
/// in `statement` and that is not `:name` of one of the `values`, by its name in SQLite. A
/// parameter without a name is `?`. An action, and nothing else, may also use `:person` (TA-R180).
fn unknown_param(statement: &Statement<'_>, values: &[ValueDef], action: bool) -> Option<String> {
    (1..=statement.parameter_count()).find_map(|at| {
        let name = statement.parameter_name(at).unwrap_or("?");
        let known = name
            .strip_prefix(':')
            .is_some_and(|name| values.iter().any(|value| value.name == name))
            || (action && name == PERSON_PARAM);
        (!known).then(|| name.to_string())
    })
}

fn param_fault(at: At<'_>, name: &str) -> Fault {
    let wrong = format!("`{name}` is read as a value, and none of this name is given here");
    Fault {
        file: at.file.to_string(),
        line: Some(at.sql.line),
        place: at.place,
        wrong: clip_chars(&wrong, MAX_WRONG_CHARS),
        fix: "Write the text or number itself, or in an action `:name` of a value of its header."
            .to_string(),
    }
}

/// Prepares and runs one statement that takes no values, and drops the rows that it gives.
fn step<'a>(conn: &mut Connection, batch: &mut Batch<'a>, at: At<'a>, failed: &mut Failures) {
    let done = batch.list.under(conn, at.under, |conn| {
        let mut statement = conn.prepare(&at.sql.text)?;
        if let Some(name) = unknown_param(&statement, &[], false) {
            return Ok(Some(name));
        }
        let mut rows = statement.raw_query();
        while rows.next()?.is_some() {}
        Ok(None)
    });
    match done {
        Ok(None) => {}
        Ok(Some(name)) => failed.add(param_fault(at, &name)),
        Err(stopped) => failed.stopped(conn, batch, at, stopped),
    }
}

fn question_at(question: &Question) -> At<'_> {
    At {
        file: &question.file,
        place: Some(Place::Question(question.name.clone())),
        sql: &question.sql,
        under: Where::Question,
    }
}

/// The values that a question is run with in a check (FA-R253).
struct Uses {
    /// All that it may name.
    defs: Vec<ValueDef>,
    /// Once for each screen that uses it, with that screen's values; alike ones once.
    runs: Vec<BTreeMap<String, Bound>>,
}

/// What a check gives for a value without a default: zero, nothing or today.
fn stand_in(kind: ValueKind, today: &str) -> (Bound, Value) {
    match kind {
        ValueKind::Text => (Bound::Text(String::new()), Value::from("")),
        ValueKind::Date => (Bound::Text(today.to_string()), Value::from(today)),
        ValueKind::Integer => (Bound::Integer(0), Value::from(0)),
        ValueKind::Boolean => (Bound::Integer(0), Value::from(false)),
        ValueKind::Number => (Bound::Real(0.0), Value::from(0.0)),
        // A route takes no list.
        ValueKind::List => (Bound::Null, Value::Null),
    }
}

/// The values of a screen in a check (FA-R253): its defaults, and a stand-in where it has none;
/// what SQLite is given, and the same as JSON.
fn screen_values(screen: &Screen, today: &str) -> (BTreeMap<String, Bound>, Map<String, Value>) {
    // With nothing sent, the values are the defaults; each without one gets its stand-in.
    let given: Vec<ValueDef> = screen
        .values
        .iter()
        .filter(|value| value.default.is_some())
        .cloned()
        .collect();
    let (mut bound, mut used) = values::take(&given, &Default::default())
        .map(|taken| (taken.bound, taken.used))
        .unwrap_or_default();
    for value in &screen.values {
        if !bound.contains_key(&value.name) {
            let (sql, json) = stand_in(value.kind, today);
            bound.insert(value.name.clone(), sql);
            used.insert(value.name.clone(), json);
        }
    }
    (bound, used)
}

fn uses(app: &App, question: &Question, today: &str) -> Uses {
    let mut uses = Uses {
        defs: Vec::new(),
        runs: Vec::new(),
    };
    let screens = app.screens.iter();
    for screen in screens.filter(|screen| screen.questions.contains(&question.name)) {
        let (bound, _) = screen_values(screen, today);
        uses.defs.extend(screen.values.iter().cloned());
        if !uses.runs.contains(&bound) {
            uses.runs.push(bound);
        }
    }
    if uses.runs.is_empty() {
        uses.runs.push(BTreeMap::new());
    }
    uses
}

/// The columns of a question, or `None` with its fault noted.
fn prepare_question<'a>(
    conn: &mut Connection,
    batch: &mut Batch<'a>,
    question: &'a Question,
    values: &[ValueDef],
    failed: &mut Failures,
) -> Option<Vec<Column>> {
    let prepared = batch.list.under(conn, Where::Question, |conn| {
        let statement = conn.prepare(&question.sql.text)?;
        Ok((
            unknown_param(&statement, values, false),
            rows::columns(&statement),
        ))
    });
    match prepared {
        Ok((Some(name), _)) => failed.add(param_fault(question_at(question), &name)),
        Ok((None, Ok(columns))) => return Some(columns),
        Ok((None, Err(bad))) => failed.add(rows::column_fault(question, bad).fault),
        Err(stopped) => failed.stopped(conn, batch, question_at(question), stopped),
    }
    None
}

/// Runs each question as a look would: of `:many` up to one row more than it may give, the first
/// of `:one`, and all of one with `:page`, whose rows a look counts.
fn run_questions<'a>(
    conn: &mut Connection,
    batch: &mut Batch<'a>,
    questions: &[(&'a Question, Vec<BTreeMap<String, Bound>>)],
    failed: &mut Failures,
) {
    for (question, runs) in questions {
        for bound in runs {
            let done = batch.list.under(conn, Where::Question, |conn| {
                let mut statement = conn.prepare(&question.sql.text)?;
                values::bind(&mut statement, bound)?;
                let mut rows = statement.raw_query();
                let most = match (question.page, question.many) {
                    (Some(_), _) => usize::MAX,
                    (None, true) => MAX_QUESTION_ROWS + 1,
                    (None, false) => 1,
                };
                for _ in 0..most {
                    if rows.next()?.is_none() {
                        break;
                    }
                }
                Ok(())
            });
            if let Err(stopped) = done {
                failed.stopped(conn, batch, question_at(question), stopped);
                // One fault of a question is enough: the next screen would say it again.
                break;
            }
        }
    }
}
