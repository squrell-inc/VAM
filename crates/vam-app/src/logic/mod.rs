//! Logic (full-apps FA-R282 to FA-R286): a JavaScript function of a file of `logic/`, run by the
//! engine QuickJS inside the core and its locks. For each run an engine is started, `lib.js` and
//! the file of the entry are loaded, the function is called once, and the engine is thrown away.
//!
//! The text is an agent's, and the engine is C code. So it gets the language and `app` only: no
//! `std` or `os` module of the engine, no files, network, timers or `import`. It has a limit of
//! memory, of stack and of time (`limits.rs`).

mod convert;
mod go;
pub mod limits;
mod sdk;

use std::cell::Cell;
use std::rc::Rc;
use std::time::Instant;

use rquickjs::context::{intrinsic, EvalOptions};
use rquickjs::{Context, Ctx, Error, Function, Runtime, Type, Value};
use rusqlite::Connection;
use serde_json::{Map, Value as Json};
use vam_spec::app_core::{MAX_QUESTION_ROWS, MAX_WRONG_CHARS};
use vam_spec::app_output::{clip_chars, MAX_MESSAGE_CHARS};

use crate::steps::Held;
use crate::{rule, Run};
use limits::{Counted, FUNCTION_TIME, MAX_RETURN_BYTES, MAX_RETURN_DEPTH, STACK_BYTES};
use sdk::{End, Host, Stage};

/// The parts of the language that the engine gets.
type Language = (
    intrinsic::Date,
    intrinsic::Eval,
    intrinsic::RegExpCompiler,
    intrinsic::RegExp,
    intrinsic::Json,
    intrinsic::Proxy,
    intrinsic::MapSet,
    intrinsic::TypedArrays,
    intrinsic::Promise,
);

/// One file of logic.
#[derive(Debug, Clone, Copy)]
pub struct File<'a> {
    /// Its name inside the app folder, such as `logic/people.js`.
    pub name: &'a str,
    pub text: &'a str,
}

/// One entry: the function, its file and the helpers.
#[derive(Debug, Clone, Copy)]
pub struct Logic<'a> {
    /// `logic/lib.js`, when the app has it.
    pub lib: Option<File<'a>>,
    pub file: File<'a>,
    pub function: &'a str,
}

/// Who presses (`app.by`).
pub use vam_spec::app_core::By;

pub use go::Moves;

/// What a run of action logic may do; reading logic has none of it.
#[derive(Default)]
struct Press {
    /// Who presses; `None` for reading logic.
    by: Option<By>,
    /// The allowed steps that are on for the press (FA-R284).
    held: Held,
    /// Where `app.go` goes to; `None` for an app without screens.
    moves: Option<Rc<Moves>>,
}

/// Why logic gives no result. In action logic nothing of it may then be saved.
#[derive(Debug)]
pub enum Ended {
    /// `app.stop`, with its message.
    Stopped(String),
    /// An error of SQL that is answered as for an action in SQL: a rule of the tables, a busy
    /// or damaged file.
    Sql(rule::Stopped),
    /// A change of a column by no allowed step (FA-R263), with the sentence of its line.
    Step(String),
    /// Any other error, with the place where it is known.
    Failed {
        file: String,
        line: Option<u32>,
        words: String,
    },
    TooSlow {
        file: String,
        function: String,
    },
    Memory {
        file: String,
        function: String,
    },
}

impl Ended {
    /// The words for the person or agent.
    pub fn words(&self) -> String {
        match self {
            Ended::Stopped(message) | Ended::Step(message) => message.clone(),
            Ended::Sql(stopped) => stopped.refused.as_ref().map_or_else(
                || crate::open::stopped(&stopped.error).1,
                |refused| clip_chars(&refused.words, MAX_WRONG_CHARS),
            ),
            Ended::Failed {
                file,
                line: Some(line),
                words,
            } => format!("{file}, line {line}: {words}"),
            Ended::Failed { file, words, .. } => format!("{file}: {words}"),
            Ended::TooSlow { file, function } => late_words(file, function),
            Ended::Memory { file, function } => {
                format!("{file}, function {function}: it used more memory than it may")
            }
        }
    }
}

/// What is said of a function that took too long, also by the watchdog.
pub(crate) fn late_words(file: &str, function: &str) -> String {
    format!("{file}, function {function}: it took longer than it may")
}

/// Runs action logic with the checked `values`, inside the transaction that is open on `conn`.
/// It commits nothing. `held` are the allowed steps that are on for this press, and `moves` takes
/// the place of `app.go`. Gives the text that the function returns, `None` for nothing (FA-R287).
///
/// On an error the caller rolls back.
pub fn act(
    conn: &mut Connection,
    run: &Run,
    logic: &Logic<'_>,
    values: &Map<String, Json>,
    by: By,
    held: Held,
    moves: Option<Rc<Moves>>,
) -> Result<Option<String>, Ended> {
    let by = Some(by);
    let press = Press { by, held, moves };
    let got = timed(conn, run, logic, Some(values), press)?;
    Ok(got.as_str().map(String::from))
}

/// Runs reading logic: the data is read only. Gives what the function returns, null for nothing
/// (FA-R290). A list at the top comes with at most one entry more than an answer keeps, so that
/// the caller knows that it was cut.
pub fn read(
    conn: &mut Connection,
    run: &Run,
    logic: &Logic<'_>,
    values: &Map<String, Json>,
) -> Result<Json, Ended> {
    timed(conn, run, logic, Some(values), Press::default())
}

/// Loads the files as a run does and calls nothing, for the check. It fails when the function is
/// not there; with no name it looks for none.
pub fn load(conn: &mut Connection, run: &Run, logic: &Logic<'_>) -> Result<(), Ended> {
    timed(conn, run, logic, None, Press::default()).map(drop)
}

fn failed(logic: &Logic<'_>, words: &str) -> Ended {
    Ended::Failed {
        file: logic.file.name.to_string(),
        line: None,
        words: clip_chars(words, MAX_MESSAGE_CHARS),
    }
}

fn too_slow(logic: &Logic<'_>) -> Ended {
    Ended::TooSlow {
        file: logic.file.name.to_string(),
        function: logic.function.to_string(),
    }
}

fn no_memory(logic: &Logic<'_>) -> Ended {
    Ended::Memory {
        file: logic.file.name.to_string(),
        function: logic.function.to_string(),
    }
}

/// Holds the time of one function around the run, and has reading logic only read.
fn timed(
    conn: &mut Connection,
    run: &Run,
    logic: &Logic<'_>,
    values: Option<&Map<String, Json>>,
    press: Press,
) -> Result<Json, Ended> {
    if run.clock.late(Default::default()).is_some() {
        return Err(too_slow(logic));
    }
    // A nearer end that holds already stays, and is put back after.
    let before = run.clock.query_end();
    let own = Instant::now() + FUNCTION_TIME;
    run.clock
        .set_query_end(Some(before.map_or(own, |end| end.min(own))));
    run.running_logic(Some((logic.file.name, logic.function)));
    let done = locked(conn, run, logic, values, press);
    run.running_logic(None);
    run.clock.set_query_end(before);
    done
}

fn locked(
    conn: &mut Connection,
    run: &Run,
    logic: &Logic<'_>,
    values: Option<&Map<String, Json>>,
    press: Press,
) -> Result<Json, Ended> {
    let by = press.by;
    let sql = |e: rusqlite::Error| Ended::Sql(e.into());
    // Action logic writes inside the press; without one, each write would be saved by itself.
    let action = by.is_some() && values.is_some();
    if action && conn.is_autocommit() {
        return Err(failed(logic, "there is no press to run in"));
    }
    let today: String = conn
        .query_row("SELECT date('now')", [], |row| row.get(0))
        .map_err(sql)?;
    let only: bool = conn
        .query_row("PRAGMA query_only", [], |row| row.get(0))
        .map_err(sql)?;
    if by.is_none() {
        conn.execute_batch("PRAGMA query_only = ON").map_err(sql)?;
    }
    let done = hosted(conn, run, logic, values, today, press);
    if by.is_none() && !only {
        conn.execute_batch("PRAGMA query_only = OFF").map_err(sql)?;
    }
    if action && done.is_ok() && conn.is_autocommit() {
        return Err(failed(logic, "the press has ended"));
    }
    done
}

/// Gives the connection to the functions of `app` for the run, and takes it back.
fn hosted(
    conn: &mut Connection,
    run: &Run,
    logic: &Logic<'_>,
    values: Option<&Map<String, Json>>,
    today: String,
    press: Press,
) -> Result<Json, Ended> {
    let stand_in = Connection::open_in_memory().map_err(|e| Ended::Sql(e.into()))?;
    let over_memory: Rc<Cell<bool>> = Rc::default();
    let host = Rc::new(Host::new(
        std::mem::replace(conn, stand_in),
        run.clock.clone(),
        press,
        today,
        over_memory.clone(),
    ));
    let done = engine(run, logic, &host, values).and_then(|got| match got {
        Got::Value(value) => Ok(value),
        Got::Text(text) => serde_json::from_str(&text)
            .map_err(|_| failed(logic, "what it returns is nested too deeply")),
    });
    std::mem::swap(conn, &mut host.conn.borrow_mut());
    // What has ended the function counts, whatever it returned or caught.
    let end = host.end.borrow_mut().take();
    match end {
        Some(End::Stopped(message)) => return Err(Ended::Stopped(message)),
        Some(End::Sql(stopped)) => return Err(Ended::Sql(stopped)),
        Some(End::Step(sentence)) => return Err(Ended::Step(sentence)),
        Some(End::Lost) => return Err(failed(logic, "the press has ended")),
        None => {}
    }
    if over_memory.get() {
        return Err(no_memory(logic));
    }
    if run.clock.late(Default::default()).is_some() {
        return Err(too_slow(logic));
    }
    done
}

/// What a run of the engine gives.
enum Got {
    Value(Json),
    /// What reading logic returned, as JSON text.
    Text(String),
}

/// Starts an engine, loads the files, calls the function and throws the engine away.
fn engine(
    run: &Run,
    logic: &Logic<'_>,
    host: &Rc<Host>,
    values: Option<&Map<String, Json>>,
) -> Result<Got, Ended> {
    let started = || -> rquickjs::Result<(Runtime, Context)> {
        let runtime = Runtime::new_with_alloc(Counted::new(host.over_memory.clone()))?;
        runtime.set_max_stack_size(STACK_BYTES);
        let context = Context::custom::<Language>(&runtime)?;
        Ok((runtime, context))
    };
    let (runtime, context) = started().map_err(|_| no_memory(logic))?;
    let clock = run.clock.clone();
    let ended = host.ended.clone();
    let over_memory = host.over_memory.clone();
    // The engine asks this while it runs; a yes is an error that no code can catch.
    runtime.set_interrupt_handler(Some(Box::new(move || {
        ended.get() || over_memory.get() || clock.late(Default::default()).is_some()
    })));
    context.with(|ctx| {
        let done = call(&ctx, logic, host, values);
        done.map_err(|wrong| match wrong {
            Wrong::Words(words) => failed(logic, &words),
            Wrong::Raised(error) => raised(&ctx, logic, host, &error),
        })
    })
}

enum Wrong {
    Words(String),
    Raised(Error),
}

impl From<Error> for Wrong {
    fn from(error: Error) -> Self {
        Wrong::Raised(error)
    }
}

fn call<'js>(
    ctx: &Ctx<'js>,
    logic: &Logic<'_>,
    host: &Rc<Host>,
    values: Option<&Map<String, Json>>,
) -> Result<Got, Wrong> {
    sdk::install(ctx, host)?;
    let evaluate = |file: &File<'_>| {
        // Strict mode is the default.
        let mut options = EvalOptions::default();
        options.filename = Some(file.name.to_string());
        ctx.eval_with_options::<Value<'js>, _>(file.text, options)
    };
    if let Some(lib) = &logic.lib {
        evaluate(lib)?;
    }
    // What has the name already, as a built-in or a helper of `lib.js`, is not the entry.
    let before: Value<'js> = ctx.globals().get(logic.function)?;
    evaluate(&logic.file)?;
    if values.is_none() && logic.function.is_empty() {
        return Ok(Got::Value(Json::Null));
    }
    host.stage.set(Stage::Reading);
    let found: Value<'js> = ctx.globals().get(logic.function)?;
    let new = found != before;
    let Some(function) = found.into_function().filter(|_| new) else {
        let words = format!("there is no function `{}`", logic.function);
        return Err(Wrong::Words(words));
    };
    let Some(values) = values else {
        return Ok(Got::Value(Json::Null));
    };
    let arguments = convert::arguments(values).map_err(|e| Wrong::Words(e.to_string()))?;
    let arguments = ctx.json_parse(arguments)?;
    host.stage.set(Stage::Running);
    let returned = Function::call::<_, Value<'js>>(&function, (arguments,));
    host.stage.set(Stage::Reading);
    let returned = returned?;
    if returned.is_undefined() || returned.is_null() {
        return Ok(Got::Value(Json::Null));
    }
    let kind = returned.type_of();
    if kind == Type::Promise {
        let words = "it returns a promise: logic can't be `async`";
        return Err(Wrong::Words(words.to_string()));
    }
    if host.by_screen() {
        read_back(ctx, host, returned).map(Got::Text)
    } else if let Some(text) = returned.as_string() {
        let text = clip_chars(&text.to_string_lossy()?, MAX_MESSAGE_CHARS);
        Ok(Got::Value(Json::from(text)))
    } else {
        let words = format!("it returns a {kind}: action logic returns nothing or a text");
        Err(Wrong::Words(words))
    }
}

/// What reading logic returned, as JSON text. `NaN` and endless numbers are null.
fn read_back<'js>(ctx: &Ctx<'js>, host: &Host, returned: Value<'js>) -> Result<String, Wrong> {
    let kind = returned.type_of();
    let not = || Wrong::Words(format!("it returns a {kind}, which is not a value"));
    if matches!(kind, Type::Function | Type::Constructor | Type::Symbol) {
        return Err(not());
    }
    let text = ctx.json_stringify(returned)?.ok_or_else(not)?.to_string()?;
    let text = first_entries(text, MAX_QUESTION_ROWS + 1);
    if text.len() > MAX_RETURN_BYTES {
        host.over_memory.set(true);
        return Err(Wrong::Words("what it returns is too large".to_string()));
    }
    if deeper_than(&text, MAX_RETURN_DEPTH) {
        let words = "what it returns is nested too deeply";
        return Err(Wrong::Words(words.to_string()));
    }
    Ok(text)
}

/// The JSON text of a list with its first `keep` entries only; other values stay. `text` is the
/// engine's, so it is well formed and has no spaces.
fn first_entries(mut text: String, keep: usize) -> String {
    if !text.starts_with('[') {
        return text;
    }
    let mut entries = 0;
    let cut = marks(&text).find(|&(_, byte, depth)| {
        entries += usize::from(byte == b',' && depth == 1);
        entries == keep
    });
    if let Some((at, ..)) = cut {
        text.truncate(at);
        text.push(']');
    }
    text
}

/// Whether lists and objects stand more than `most` deep inside one another.
fn deeper_than(text: &str, most: usize) -> bool {
    marks(text).any(|(_, _, depth)| depth > most)
}

/// Each byte of well formed JSON text that is not in a string: its place, the byte and how deep
/// it stands.
fn marks(text: &str) -> impl Iterator<Item = (usize, u8, usize)> + '_ {
    let (mut depth, mut quoted, mut escaped) = (0_usize, false, false);
    text.bytes().enumerate().filter_map(move |(at, byte)| {
        if quoted {
            quoted = escaped || byte != b'"';
            escaped = !escaped && byte == b'\\';
            return None;
        }
        match byte {
            b'"' => quoted = true,
            b'[' | b'{' => depth += 1,
            b']' | b'}' => depth = depth.saturating_sub(1),
            _ => {}
        }
        Some((at, byte, depth))
    })
}

/// What an error of the engine says, and where.
fn raised<'js>(ctx: &Ctx<'js>, logic: &Logic<'_>, host: &Host, error: &Error) -> Ended {
    // What has ended the function is told by itself, and nothing more of it is read.
    if host.ended.get() || host.over_memory.get() {
        let _ = ctx.catch();
        return failed(logic, "the function has ended");
    }
    if !matches!(error, Error::Exception) {
        return failed(logic, &error.to_string());
    }
    // Reading the error may run code of the file.
    host.stage.set(Stage::Reading);
    let thrown = ctx.catch();
    let property = |name: &str| -> Option<Value<'js>> {
        let got = thrown.as_object()?.get::<_, Value<'js>>(name);
        if got.is_err() {
            let _ = ctx.catch();
        }
        got.ok()
    };
    let text = |value: Option<Value<'js>>| -> Option<String> {
        value?.as_string()?.to_string_lossy().ok()
    };
    let mark = property("vamSql").and_then(|mark| mark.as_int());
    if let Some(mark) = mark {
        let last = host.last_sql.borrow_mut().take();
        if let Some((_, ended)) = last.filter(|(own, _)| *own == mark) {
            return ended;
        }
    }
    let words = text(property("message"))
        .or_else(|| text(Some(thrown.clone())))
        .unwrap_or_else(|| "it threw a value that is not an error".to_string());
    let stack = text(property("stack")).unwrap_or_default();
    let names: Vec<&str> = logic
        .lib
        .iter()
        .chain([&logic.file])
        .map(|file| file.name)
        .collect();
    let (file, line) = match place(&stack, &names) {
        Some((file, line)) => (file, Some(line)),
        None => (logic.file.name, None),
    };
    Ended::Failed {
        file: file.to_string(),
        line,
        words: clip_chars(&words, MAX_MESSAGE_CHARS),
    }
}

/// The first line of a stack that is in one of the files, as in `at f (logic/a.js:3:15)`.
fn place<'a>(stack: &str, names: &[&'a str]) -> Option<(&'a str, u32)> {
    stack.lines().find_map(|line| {
        names.iter().find_map(|name| {
            let (_, rest) = line.split_once(name)?;
            let digits: String = rest
                .strip_prefix(':')?
                .chars()
                .take_while(char::is_ascii_digit)
                .collect();
            Some((*name, digits.parse().ok()?))
        })
    })
}
