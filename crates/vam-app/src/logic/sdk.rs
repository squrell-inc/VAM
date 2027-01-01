//! `app`, the one name that logic has beside the language (full-apps FA-R283, FA-R284).

use std::cell::{Cell, RefCell};
use std::collections::HashSet;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use rquickjs::context::EvalOptions;
use rquickjs::function::Rest;
use rquickjs::{Ctx, Exception, Function, Result, Value};
use rusqlite::hooks::Action;
use rusqlite::types::Value as Bound;
use rusqlite::{Connection, ErrorCode, Statement};
use serde_json::{Map, Value as Json};
use vam_ask::Clock;
use vam_spec::app_core::{MAX_VALUE_BYTES, MAX_WRONG_CHARS};
use vam_spec::app_files::sql::{tokens, Kind};
use vam_spec::app_output::{clip_chars, MAX_MESSAGE_CHARS};

use super::convert::{self, throw};
use super::go::{self, Moves};
use super::limits::{MAX_JSON_BYTES, MAX_ROWS};
use super::{By, Ended, Press};
use crate::open;
use crate::rule::{self, List, Where};
use crate::steps::Held;
use crate::values::MAX_NAME_CHARS;

/// Puts `app` where the code can use it and can't change it.
const PRELUDE: &str = r#"(function (all, one, run, stop, go, by, today) {
  // Memory and waits of threads, which logic does not have.
  delete globalThis.SharedArrayBuffer;
  delete globalThis.Atomics;
  Object.defineProperty(globalThis, "app", { value: Object.freeze({
    all, one, run, stop, go,
    get by() { return by(); },
    get today() { return today(); },
  }) });
})"#;

/// The property of an error that points to what SQLite said.
const MARK: &str = "vamSql";

/// What the engine does now.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Stage {
    /// The files are loaded: code outside functions runs.
    Loading,
    /// The function of the entry runs.
    Running,
    /// VAM reads values of JavaScript, which may run code of the file.
    Reading,
}

/// What has ended the function, whatever it returns.
pub(super) enum End {
    Stopped(String),
    /// An error of SQL that ended the transaction.
    Sql(rule::Stopped),
    /// A step that is not allowed, with its sentence (FA-R263).
    Step(String),
    /// A row was saved and its call could not say so.
    Lost,
}

/// What the functions of `app` share.
pub(super) struct Host {
    pub(super) conn: RefCell<Connection>,
    list: RefCell<List>,
    clock: Arc<Clock>,
    /// Who presses; `None` for reading logic.
    by: Option<By>,
    /// The allowed steps that are on for the press (FA-R284).
    held: Held,
    /// Where `app.go` goes to; `None` for an app without screens.
    moves: Option<Rc<Moves>>,
    today: String,
    pub(super) stage: Cell<Stage>,
    pub(super) end: RefCell<Option<End>>,
    /// Set with `end`, and by the allocator: the engine looks at both while it runs.
    pub(super) ended: Rc<Cell<bool>>,
    pub(super) over_memory: Rc<Cell<bool>>,
    /// The last error of SQL that is answered as that of an action, with its mark.
    pub(super) last_sql: RefCell<Option<(i32, Ended)>>,
    marks: Cell<i32>,
}

/// Why a call did not work.
enum Fail {
    Words(String),
    Sql(rule::Stopped),
}

impl From<rule::Stopped> for Fail {
    fn from(stopped: rule::Stopped) -> Self {
        Fail::Sql(stopped)
    }
}

impl From<rusqlite::Error> for Fail {
    fn from(error: rusqlite::Error) -> Self {
        Fail::Sql(error.into())
    }
}

fn words_of(stopped: &rule::Stopped) -> String {
    if let Some(refused) = &stopped.refused {
        return clip_chars(&refused.words, MAX_WRONG_CHARS);
    }
    match &stopped.error {
        rusqlite::Error::MultipleStatement => "one call takes one statement".to_string(),
        rusqlite::Error::Empty => "there is no SQL".to_string(),
        error => open::stopped(error).1,
    }
}

impl Host {
    pub(super) fn new(
        conn: Connection,
        clock: Arc<Clock>,
        press: Press,
        today: String,
        over_memory: Rc<Cell<bool>>,
    ) -> Self {
        Host {
            conn: RefCell::new(conn),
            list: RefCell::default(),
            clock,
            by: press.by,
            held: press.held,
            moves: press.moves,
            today,
            stage: Cell::new(Stage::Loading),
            end: RefCell::new(None),
            ended: Rc::default(),
            over_memory,
            last_sql: RefCell::new(None),
            marks: Cell::new(0),
        }
    }

    /// Whether this run is of reading logic.
    pub(super) fn by_screen(&self) -> bool {
        self.by.is_none()
    }

    /// Whether `app` may be used now.
    fn open(&self, ctx: &Ctx<'_>) -> Result<()> {
        let over = self.over_memory.get() || self.clock.late(Default::default()).is_some();
        if self.ended.get() || over {
            return throw(ctx, "the function has ended");
        }
        match self.stage.get() {
            Stage::Running => Ok(()),
            Stage::Loading => throw(ctx, "`app` can't be used outside a function"),
            Stage::Reading => throw(ctx, "`app` can't be used while a value is read"),
        }
    }

    fn end_with(&self, end: End) {
        self.end.borrow_mut().get_or_insert(end);
        self.ended.set(true);
    }

    /// Throws what did not work. An error that an action in SQL would answer by itself is marked,
    /// so that it is answered the same way when the code does not catch it (FA-R288).
    fn fail<T>(&self, ctx: &Ctx<'_>, fail: Fail) -> Result<T> {
        let stopped = match fail {
            Fail::Words(words) => return throw(ctx, &words),
            Fail::Sql(stopped) => stopped,
        };
        // A refused step is told by its own sentence, not by what the trigger aborts with.
        let step = self.held.refused(&stopped.error).map(str::to_string);
        let words = step.clone().unwrap_or_else(|| words_of(&stopped));
        let as_an_action = stopped.refused.is_some()
            || stopped.error.sqlite_error_code() == Some(ErrorCode::ConstraintViolation)
            || open::stopped(&stopped.error).0.is_some();
        if !as_an_action {
            return throw(ctx, &words);
        }
        // A refused step saves nothing of the press, also when the code catches it (FA-R263).
        if let Some(sentence) = step {
            self.end_with(End::Step(sentence));
            return throw(ctx, &words);
        }
        let ended = Ended::Sql(stopped);
        let error = Exception::from_message(ctx.clone(), &words)?;
        let mark = self.marks.get().wrapping_add(1);
        self.marks.set(mark);
        error.as_object().set(MARK, mark)?;
        *self.last_sql.borrow_mut() = Some((mark, ended));
        Err(error.throw())
    }

    /// The SQL and the values of a call, all read before anything runs.
    fn asked<'js>(
        &self,
        ctx: &Ctx<'js>,
        args: &[Value<'js>],
    ) -> Result<(String, Vec<(String, Bound)>)> {
        self.open(ctx)?;
        let sql = match args.first().and_then(|sql| sql.as_string()) {
            Some(sql) => sql.to_string_lossy()?,
            None => return throw(ctx, "the SQL of a call is a text"),
        };
        if sql.len() > MAX_VALUE_BYTES {
            return throw(ctx, "the SQL is too large");
        }
        self.stage.set(Stage::Reading);
        let params = convert::params(ctx, args.get(1));
        self.stage.set(Stage::Running);
        let params = params?;
        // A getter of the values may have met a limit.
        self.open(ctx)?;
        Ok((sql, params))
    }

    /// `app.all` and `app.one`: read as a question does, also in action logic.
    fn read<'js>(&self, ctx: &Ctx<'js>, args: &[Value<'js>], one: bool) -> Result<Value<'js>> {
        let (sql, params) = self.asked(ctx, args)?;
        let text = {
            let mut conn = self.conn.borrow_mut();
            self.action_is_open(&conn)
                .and_then(|()| self.rows(&mut conn, &sql, &params, one))
        };
        match text {
            Ok(text) => ctx.json_parse(text),
            Err(fail) => self.fail(ctx, fail),
        }
    }

    /// In a press, nothing runs outside its transaction: there it would be saved by itself.
    fn action_is_open(&self, conn: &Connection) -> std::result::Result<(), Fail> {
        if self.by.is_some() && conn.is_autocommit() {
            return Err(Fail::Words("the press has ended".to_string()));
        }
        Ok(())
    }

    /// The rows of one `select`, as the JSON text of a list, or of the first row or null.
    fn rows(
        &self,
        conn: &mut Connection,
        sql: &str,
        params: &[(String, Bound)],
        one: bool,
    ) -> std::result::Result<Vec<u8>, Fail> {
        asks(sql).map_err(Fail::Words)?;
        let mut list = self.list.borrow_mut();
        let done = list.under(conn, Where::Question, |conn| {
            let mut statement = conn.prepare(sql)?;
            if !statement.readonly() {
                return Ok(Err("app.all and app.one only read".to_string()));
            }
            if let Err(words) = bind(&mut statement, params)? {
                return Ok(Err(words));
            }
            let names: Vec<String> = statement.column_names().map(String::from).collect();
            let mut seen = HashSet::new();
            if let Some(twice) = names.iter().find(|name| !seen.insert(name.as_str())) {
                let twice = clip_chars(twice, MAX_NAME_CHARS);
                return Ok(Err(format!("two columns are named `{twice}`")));
            }
            let mut rows = statement.raw_query();
            let mut out = if one { Vec::new() } else { vec![b'['] };
            let mut count = 0_usize;
            while let Some(row) = rows.next()? {
                if count == MAX_ROWS {
                    return Ok(Err("more than 10,000 rows; ask for fewer".to_string()));
                }
                let mut cells = Map::new();
                // All that is held: a row of many large texts may be too much by itself.
                let mut held = out.len();
                for (i, name) in names.iter().enumerate() {
                    cells.insert(name.clone(), convert::cell(row.get_ref(i)?));
                    let size = cells.get(name).and_then(Json::as_str).map_or(0, str::len);
                    held = held.saturating_add(size);
                    if held > MAX_JSON_BYTES {
                        self.over_memory.set(true);
                        return Ok(Err("the rows are too large".to_string()));
                    }
                }
                if count > 0 {
                    out.push(b',');
                }
                // Writing JSON to memory does not fail.
                let _ = serde_json::to_writer(&mut out, &cells);
                if out.len() > MAX_JSON_BYTES {
                    self.over_memory.set(true);
                    return Ok(Err("the rows are too large".to_string()));
                }
                count += 1;
                if one {
                    break;
                }
            }
            if !one {
                out.push(b']');
            } else if count == 0 {
                out.extend_from_slice(b"null");
            }
            Ok(Ok(out))
        })?;
        done.map_err(Fail::Words)
    }

    /// `app.run`: one statement that writes, inside a savepoint of its own (FA-R288).
    fn write<'js>(&self, ctx: &Ctx<'js>, args: &[Value<'js>]) -> Result<Value<'js>> {
        self.open(ctx)?;
        if self.by.is_none() {
            return throw(ctx, "reading logic only reads: it can't use app.run");
        }
        let (sql, params) = self.asked(ctx, args)?;
        let done = self.in_savepoint(&sql, &params);
        match done {
            Ok(Some(id)) => self.new_id(ctx, id),
            Ok(None) => Ok(Value::new_null(ctx.clone())),
            Err(fail) => self.fail(ctx, fail),
        }
    }

    /// The id of the last new row. Its statement is released, so no code may now see an error
    /// (FA-R288). A number is made as it is, which can't fail; should the text of a very large id
    /// fail, the press ends.
    fn new_id<'js>(&self, ctx: &Ctx<'js>, id: i64) -> Result<Value<'js>> {
        if id.unsigned_abs() <= convert::EXACT {
            return Ok(match i32::try_from(id) {
                Ok(small) => Value::new_int(ctx.clone(), small),
                Err(_) => Value::new_float(ctx.clone(), id as f64),
            });
        }
        rquickjs::String::from_str(ctx.clone(), &id.to_string())
            .map(rquickjs::String::into_value)
            .inspect_err(|_| self.end_with(End::Lost))
    }

    fn in_savepoint(
        &self,
        sql: &str,
        params: &[(String, Bound)],
    ) -> std::result::Result<Option<i64>, Fail> {
        let into = verb(sql)
            .map_err(Fail::Words)?
            .then(|| target(sql))
            .flatten();
        // The check can't see this SQL, so what goes around the steps is refused here (FA-R284).
        if let Some(words) = self.held.around(sql) {
            return Err(Fail::Words(words));
        }
        let mut conn = self.conn.borrow_mut();
        self.action_is_open(&conn)?;
        // VAM's own statements run with no list on.
        conn.execute_batch("SAVEPOINT vam_logic")?;
        // SQLite keeps the id of an earlier row when a statement adds none, as an `insert` that
        // updates or one into a table without rowid. So the new row itself is looked for.
        let added = Arc::new(AtomicBool::new(false));
        if let Some(into) = into {
            let added = added.clone();
            conn.update_hook(Some(move |action, _: &str, table: &str, _| {
                if action == Action::SQLITE_INSERT && table.eq_ignore_ascii_case(&into) {
                    added.store(true, Ordering::Relaxed);
                }
            }))
            .map_err(|e| Fail::Words(words_of(&e.into())))?;
        }
        let mut list = self.list.borrow_mut();
        let done = list.under(&mut conn, Where::Action, |conn| {
            let mut statement = conn.prepare(sql)?;
            if statement.readonly() {
                return Ok(Err("app.run takes a statement that writes".to_string()));
            }
            if let Err(words) = bind(&mut statement, params)? {
                return Ok(Err(words));
            }
            let mut rows = statement.raw_query();
            while rows.next()?.is_some() {}
            Ok(Ok(()))
        });
        conn.update_hook(None::<fn(Action, &str, &str, i64)>)
            .map_err(|e| Fail::Words(words_of(&e.into())))?;
        let added = added.load(Ordering::Relaxed);
        let id = added.then(|| conn.last_insert_rowid());
        let worked = matches!(done, Ok(Ok(())));
        // `raise(rollback)` and the like end the transaction, and the savepoint with it.
        let closed = if conn.is_autocommit() {
            Err(None)
        } else if worked {
            conn.execute_batch("RELEASE vam_logic").map_err(Some)
        } else {
            conn.execute_batch("ROLLBACK TO vam_logic; RELEASE vam_logic")
                .map_err(Some)
        };
        if let Err(error) = closed {
            // What can't be closed or undone ends the press, so that nothing of it is saved.
            let stopped = match (done, error) {
                (Err(stopped), _) => stopped,
                (_, Some(error)) => error.into(),
                _ => rusqlite::Error::QueryReturnedNoRows.into(),
            };
            let words = words_of(&stopped);
            // Out of time is told by the clock, with the file and the function.
            if self.clock.late(Default::default()).is_none() {
                self.end_with(End::Sql(stopped));
            } else {
                self.ended.set(true);
            }
            return Err(Fail::Words(words));
        }
        done?.map_err(Fail::Words)?;
        Ok(id)
    }

    fn stop<'js>(&self, ctx: &Ctx<'js>, args: &[Value<'js>]) -> Result<Value<'js>> {
        self.open(ctx)?;
        let Some(message) = args.first().and_then(|message| message.as_string()) else {
            return throw(ctx, "app.stop takes a text");
        };
        // Noted before the message is read, which may fail on a full stack. `open` has seen that
        // nothing ended the function before.
        self.end_with(End::Stopped(String::new()));
        let message = clip_chars(&message.to_string_lossy()?, MAX_MESSAGE_CHARS);
        *self.end.borrow_mut() = Some(End::Stopped(message.clone()));
        throw(ctx, &message)
    }

    /// `app.go`: the place after the press (FA-R289).
    fn go<'js>(&self, ctx: &Ctx<'js>, args: &[Value<'js>]) -> Result<Value<'js>> {
        self.open(ctx)?;
        if self.by.is_none() {
            return throw(ctx, "reading logic only reads: it can't use app.go");
        }
        let Some(moves) = &self.moves else {
            return throw(ctx, "app.go is only for an app with screens");
        };
        let Some(screen) = args.first().and_then(|screen| screen.as_string()) else {
            return throw(ctx, "app.go takes the name of a screen, and its values");
        };
        let screen = screen.to_string_lossy()?;
        self.stage.set(Stage::Reading);
        let values = go::values(ctx, args.get(1));
        self.stage.set(Stage::Running);
        let values = values?;
        // A getter of the values may have met a limit.
        self.open(ctx)?;
        match moves.go(&screen, &values) {
            Ok(()) => Ok(Value::new_undefined(ctx.clone())),
            Err(words) => throw(ctx, &words),
        }
    }

    fn who<'js>(&self, ctx: &Ctx<'js>) -> Result<Value<'js>> {
        self.open(ctx)?;
        let who = match self.by {
            Some(By::Person) => "person",
            Some(By::Agent) => "agent",
            None => "screen",
        };
        Ok(rquickjs::String::from_str(ctx.clone(), who)?.into_value())
    }

    fn today<'js>(&self, ctx: &Ctx<'js>) -> Result<Value<'js>> {
        self.open(ctx)?;
        Ok(rquickjs::String::from_str(ctx.clone(), &self.today)?.into_value())
    }
}

/// Binds each `:name` of the statement. A missing or an unknown name is an error.
fn bind(
    statement: &mut Statement<'_>,
    params: &[(String, Bound)],
) -> rusqlite::Result<std::result::Result<(), String>> {
    let mut used = HashSet::new();
    for at in 1..=statement.parameter_count() {
        let written = statement.parameter_name(at).unwrap_or_default().to_string();
        let Some(name) = written.strip_prefix(':') else {
            return Ok(Err("a value in SQL is written as `:name`".to_string()));
        };
        let Some((_, value)) = params.iter().find(|(given, _)| given == name) else {
            let name = clip_chars(name, MAX_NAME_CHARS);
            return Ok(Err(format!("there is no value for `:{name}`")));
        };
        statement.raw_bind_parameter(at, value)?;
        used.insert(name.to_string());
    }
    if let Some((name, _)) = params.iter().find(|(name, _)| !used.contains(name)) {
        let name = clip_chars(name, MAX_NAME_CHARS);
        return Ok(Err(format!("the SQL has no `:{name}`")));
    }
    Ok(Ok(()))
}

/// The words of a statement, in small letters, and its brackets.
fn words(sql: &str) -> std::result::Result<Vec<String>, String> {
    let tokens = tokens(sql).map_err(|cut| cut.to_string())?;
    Ok(tokens
        .into_iter()
        .filter(|t| !matches!(t.kind, Kind::LineComment | Kind::BlockComment))
        .map(|t| match t.kind {
            Kind::Word | Kind::Punct => t.text.to_ascii_lowercase(),
            _ => String::new(),
        })
        .collect())
}

/// Checks the words of `app.all` and `app.one`.
fn asks(sql: &str) -> std::result::Result<(), String> {
    match words(sql)?.first().map(String::as_str) {
        Some("select" | "with" | "values") => Ok(()),
        _ => Err("app.all and app.one take one `select`".to_string()),
    }
}

/// The table that an `insert` or `replace` writes into.
fn target(sql: &str) -> Option<String> {
    let mut tokens = tokens(sql)
        .ok()?
        .into_iter()
        .filter(|t| !matches!(t.kind, Kind::LineComment | Kind::BlockComment));
    tokens.find(|t| t.kind == Kind::Word && t.text.eq_ignore_ascii_case("into"))?;
    let mut name = tokens.next()?;
    if tokens.next().is_some_and(|t| t.text == ".") {
        name = tokens.next()?;
    }
    match name.kind {
        Kind::Name | Kind::Text => name.text.get(1..name.text.len() - 1).map(String::from),
        _ => Some(name.text.to_string()),
    }
}

/// Checks the words of `app.run` and says whether the statement inserts rows.
fn verb(sql: &str) -> std::result::Result<bool, String> {
    const ONE: &str = "app.run takes one `insert`, `update`, `delete` or `replace`";
    let words = words(sql)?;
    let first = words.first().map(String::as_str);
    if !matches!(
        first,
        Some("insert" | "update" | "delete" | "replace" | "with")
    ) {
        return Err(ONE.to_string());
    }
    for three in words.windows(3) {
        if let [verb, or, how] = three {
            let both = matches!(verb.as_str(), "insert" | "update") && or == "or";
            if both && matches!(how.as_str(), "rollback" | "fail") {
                return Err(format!("`or {how}` is not allowed in app.run"));
            }
        }
    }
    let mut depth = 0_i32;
    let own = words.iter().find(|word| {
        match word.as_str() {
            "(" => depth += 1,
            ")" => depth -= 1,
            "insert" | "update" | "delete" | "replace" => return depth == 0,
            _ => {}
        }
        false
    });
    Ok(matches!(
        own.map(String::as_str),
        Some("insert" | "replace")
    ))
}

/// A function of `app`, with the lifetimes that the binding asks for.
fn native<F>(f: F) -> F
where
    F: for<'js> Fn(Ctx<'js>, Rest<Value<'js>>) -> Result<Value<'js>>,
{
    f
}

/// Makes `app`.
pub(super) fn install<'js>(ctx: &Ctx<'js>, host: &Rc<Host>) -> Result<()> {
    let mut options = EvalOptions::default();
    options.filename = Some("vam/app.js".to_string());
    let prelude: Function<'js> = ctx.eval_with_options(PRELUDE, options)?;
    let h = host.clone();
    let all = Function::new(
        ctx.clone(),
        native(move |ctx, args| h.read(&ctx, &args.0, false)),
    )?;
    let h = host.clone();
    let one = Function::new(
        ctx.clone(),
        native(move |ctx, args| h.read(&ctx, &args.0, true)),
    )?;
    let h = host.clone();
    let run = Function::new(ctx.clone(), native(move |ctx, args| h.write(&ctx, &args.0)))?;
    let h = host.clone();
    let stop = Function::new(ctx.clone(), native(move |ctx, args| h.stop(&ctx, &args.0)))?;
    let h = host.clone();
    let go = Function::new(ctx.clone(), native(move |ctx, args| h.go(&ctx, &args.0)))?;
    let h = host.clone();
    let by = Function::new(ctx.clone(), native(move |ctx, _| h.who(&ctx)))?;
    let h = host.clone();
    let today = Function::new(ctx.clone(), native(move |ctx, _| h.today(&ctx)))?;
    prelude.call::<_, ()>((all, one, run, stop, go, by, today))
}
