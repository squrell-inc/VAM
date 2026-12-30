//! Fills an HTML part with data (full-apps FA-R317, FA-R321, FA-R322), on the node and in
//! `try_app` alike.
//!
//! The engine runs on the host, with a text that an agent wrote and data that may come from a
//! stranger. So it starts with nothing: no builtin filters, functions, tests, loader or escaping
//! of its own. It can write only through the hole filter, which writes the value as its
//! [`Place`] wants it, and its output goes through the page check for parts before anyone sees it.
//!
//! Limits: the engine counts steps and `for` nesting is checked by [`holes`]; memory is bounded
//! because no expression makes a longer text or list ([`holes`]), every filter counts what it
//! reads and makes, and the output is cut off while it is written. A panic is caught. Fault texts
//! never quote the engine, whose messages can hold data, and in [`Mode::Open`], whose faults go to
//! the log, nothing else quotes data either.

use std::collections::{BTreeMap, HashMap};
use std::io;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::sync::{Arc, Mutex};

use minijinja::value::{Object, Rest};
use minijinja::{Environment, Error, ErrorKind, UndefinedBehavior, Value};

use super::format::{self, Locale};
use super::holes::{self, Place, WRITE_FILTER};
use super::issue::{Code, Issue, Severity};
use super::Theme;

mod data;
mod filters;

/// Steps of the engine for one filling and for one drawing of a page.
pub const MAX_FILL_STEPS: u64 = 50_000;
pub const MAX_PAGE_STEPS: u64 = 500_000;
/// Bytes of HTML that one filling and one drawing of a page may make.
pub const MAX_FILL_BYTES: usize = 64 * 1024;
pub const MAX_PAGE_BYTES: usize = 256 * 1024;

/// What a missing name does.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Mode {
    /// At publish and in `try_app`: a fault.
    #[default]
    Strict,
    /// At every later open: it reads as nothing.
    Open,
}

/// An HTML part that passed [`holes::check`] and that the engine can read.
#[derive(Debug, Clone, PartialEq)]
pub struct Filler {
    file: String,
    params: Vec<String>,
    source: String,
    places: Arc<[Place]>,
    /// The part's HTML without its template words ([`holes::Part::html`]).
    pub(super) html: String,
    pub warnings: Vec<Issue>,
}

fn issue(file: &str, code: Code, line: u32, message: &str, fix: &str) -> Issue {
    let mut issue = Issue::new(Severity::Error, code, "/", line, 0, message, fix);
    issue.file = Some(file.to_string());
    issue
}

impl Filler {
    /// Reads the text of a part whose first line names it and its `params`.
    pub fn new(file: &str, params: &[String], text: &str) -> Result<Filler, Vec<Issue>> {
        let part = holes::check(file, text)?;
        let filler = Filler {
            file: file.to_string(),
            params: params.to_vec(),
            source: part.source,
            places: part.holes.iter().map(|h| h.place).collect(),
            html: part.html,
            warnings: part.warnings,
        };
        let engine = Environment::empty();
        if let Err(error) = engine.template_from_str(&filler.source) {
            let line = error.line().map_or(0, |l| l as u32);
            return Err(vec![issue(
                file,
                Code::Syntax,
                line,
                "the template words of the part can't be read",
                "Check the `{{ … }}` and `{% … %}` on this line.",
            )]);
        }
        Ok(filler)
    }
}

/// The fillings of the drawings of one page. A page that is too big is drawn again with fewer
/// rows, so a filling is kept and used again; the limits count for one drawing.
pub struct Fills {
    theme: Theme,
    mode: Mode,
    kept: HashMap<(String, String), (Result<String, Issue>, u64)>,
    steps_left: u64,
    bytes_left: usize,
}

impl Fills {
    pub fn new(theme: Theme, mode: Mode) -> Self {
        Fills {
            theme,
            mode,
            kept: HashMap::new(),
            steps_left: MAX_PAGE_STEPS,
            bytes_left: MAX_PAGE_BYTES,
        }
    }

    /// Starts the next drawing of the page.
    pub fn draw_again(&mut self) {
        self.steps_left = MAX_PAGE_STEPS;
        self.bytes_left = MAX_PAGE_BYTES;
    }

    /// The HTML of one use of `filler`, its values in the order of its parameters. A fault is one
    /// place that stays empty (FA-R321); the caller decides whether that fails the publish.
    pub fn fill(&mut self, filler: &Filler, args: &[serde_json::Value]) -> Result<String, Issue> {
        let fault = |message: &str, fix: &str| issue(&filler.file, Code::TooMany, 0, message, fix);
        if args.len() != filler.params.len() {
            return Err(fault(
                "the part is given another number of values than it names",
                "Give one value for each parameter.",
            ));
        }
        let key = serde_json::to_string(args)
            .map_or_else(|_| None, |args| Some((filler.file.clone(), args)));
        let allowed = MAX_FILL_STEPS.min(self.steps_left);
        let kept = key.as_ref().and_then(|k| self.kept.get(k));
        let (result, steps) = match kept {
            Some((result, steps)) if *steps <= allowed => (result.clone(), *steps),
            _ if allowed == 0 => {
                return Err(fault(
                    "the HTML parts of this page take too many steps together",
                    "Use fewer parts, or give each less data.",
                ))
            }
            _ => {
                let (result, steps) = run(filler, args, &self.theme, self.mode, allowed);
                // A filling that the page's limit cut short says nothing about the next drawing.
                if let Some(key) = key {
                    if result.is_ok() || allowed == MAX_FILL_STEPS {
                        self.kept.insert(key, (result.clone(), steps));
                    }
                }
                (result, steps)
            }
        };
        self.steps_left = self.steps_left.saturating_sub(steps);
        let html = result?;
        if html.len() > self.bytes_left {
            return Err(fault(
                "the HTML parts of this page make more than 256 KB together",
                "Show fewer rows, or make each part shorter.",
            ));
        }
        self.bytes_left -= html.len();
        Ok(html)
    }
}

/// What one filling has used, shared with its filters.
#[derive(Default)]
struct Used {
    /// Bytes that the filters have read and made.
    filtered: usize,
    /// Why a filter or a hole stopped the filling: a text of ours, never of the engine.
    why: Option<(&'static str, &'static str)>,
}

struct Context {
    locale: &'static Locale,
    currency: String,
    now: i64,
    strict: bool,
    places: Arc<[Place]>,
    used: Mutex<Used>,
}

impl Context {
    fn stop(&self, message: &'static str, fix: &'static str) -> Error {
        if let Ok(mut used) = self.used.lock() {
            used.why.get_or_insert((message, fix));
        }
        Error::from(ErrorKind::InvalidOperation)
    }

    fn missing(&self) -> Error {
        self.stop(
            "a name of this part is not in its data",
            "Check the spelling; a part sees only its parameters and their fields.",
        )
    }
}

/// The text of one hole, escaped for its place. Only the hole filter makes it, and the engine
/// writes nothing else.
#[derive(Debug)]
struct Written(String);

impl Object for Written {}

/// A value as words; `None` for a list, a map and whatever else has none. Nothing is no words.
fn words(value: &Value) -> Option<String> {
    use minijinja::value::ValueKind;
    match value.kind() {
        ValueKind::Undefined | ValueKind::None => Some(String::new()),
        ValueKind::String => value.as_str().map(str::to_string),
        ValueKind::Bool => Some(value.is_true().to_string()),
        ValueKind::Number => Some(match i64::try_from(value.clone()) {
            Ok(n) => n.to_string(),
            Err(_) => {
                let n = f64::try_from(value.clone()).unwrap_or(f64::NAN);
                format::plain(&serde_json::json!(n))
            }
        }),
        _ => None,
    }
}

fn hole(context: &Context, value: &Value, at: usize) -> Result<Value, Error> {
    if value.is_undefined() && context.strict {
        return Err(context.missing());
    }
    let place = context.places.get(at).copied().ok_or_else(|| {
        context.stop(
            "a hole can't be placed",
            "Write the part again, more simply.",
        )
    })?;
    let text = match words(value) {
        Some(text) => text,
        None if context.strict => {
            return Err(context.stop(
                "a hole is given a list or a set of fields",
                "Name one field, or loop over the list.",
            ))
        }
        None => String::new(),
    };
    // In `style` and `class` what does not fit is nothing (FA-R318).
    let written = place.write(&text).unwrap_or_default();
    if written.len() > MAX_FILL_BYTES {
        return Err(context.stop(TOO_LONG, TOO_LONG_FIX));
    }
    Ok(Value::from_object(Written(written)))
}

const TOO_LONG: &str = "one filling of this part makes more than 64 KB";
const TOO_LONG_FIX: &str = "Show fewer rows, or make the part shorter.";

/// The output of a filling, which stops at its limit while it is written.
struct Output {
    bytes: Vec<u8>,
    full: bool,
}

impl io::Write for Output {
    fn write(&mut self, more: &[u8]) -> io::Result<usize> {
        if self.bytes.len() + more.len() > MAX_FILL_BYTES {
            self.full = true;
            return Err(io::Error::other("full"));
        }
        self.bytes.extend_from_slice(more);
        Ok(more.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

/// One filling with `steps` of the engine: its HTML or its fault, and the steps it took.
fn run(
    filler: &Filler,
    args: &[serde_json::Value],
    theme: &Theme,
    mode: Mode,
    steps: u64,
) -> (Result<String, Issue>, u64) {
    let run = catch_unwind(AssertUnwindSafe(|| {
        engine_and_check(filler, args, theme, mode, steps)
    }));
    run.unwrap_or_else(|_| {
        let message = "this part could not be filled";
        let fault = issue(&filler.file, Code::HtmlInvalid, 0, message, "Simplify it.");
        (Err(fault), steps)
    })
}

fn engine_and_check(
    filler: &Filler,
    args: &[serde_json::Value],
    theme: &Theme,
    mode: Mode,
    steps: u64,
) -> (Result<String, Issue>, u64) {
    let code = theme.currency.to_ascii_uppercase();
    let context = Arc::new(Context {
        locale: format::locale(&theme.locale),
        currency: if code.len() == 3 && code.bytes().all(|b| b.is_ascii_alphabetic()) {
            code
        } else {
            "EUR".to_string()
        },
        now: theme.now,
        strict: mode == Mode::Strict,
        places: filler.places.clone(),
        used: Mutex::default(),
    });

    let mut engine = Environment::empty();
    engine.set_fuel(Some(steps));
    engine.set_undefined_behavior(match mode {
        Mode::Strict => UndefinedBehavior::Strict,
        Mode::Open => UndefinedBehavior::Chainable,
    });
    engine.set_formatter(
        |out, _state, value| match value.downcast_object_ref::<Written>() {
            Some(written) => out.write_str(&written.0).map_err(Error::from),
            None => Err(Error::from(ErrorKind::InvalidOperation)),
        },
    );
    let ctx = context.clone();
    engine.add_filter(WRITE_FILTER, move |value: Value, at: usize| {
        hole(&ctx, &value, at)
    });
    for name in holes::FILTERS {
        let ctx = context.clone();
        engine.add_filter(name, move |value: Value, args: Rest<Value>| {
            filters::apply(&ctx, name, value, &args)
        });
    }

    let values: BTreeMap<&str, Value> = filler
        .params
        .iter()
        .zip(args)
        .map(|(name, value)| (name.as_str(), data::value(value)))
        .collect();
    let mut output = Output {
        bytes: Vec::new(),
        full: false,
    };
    let result = engine.template_from_str(&filler.source).and_then(|t| {
        t.render_captured_to(values, &mut output)
            .map(|done| done.state().fuel_levels().map_or(steps, |(used, _)| used))
    });

    let fault = |code, line, message: &str, fix: &str| {
        (Err(issue(&filler.file, code, line, message, fix)), steps)
    };
    let used = match result {
        Ok(used) => used,
        Err(error) => {
            let line = error.line().map_or(0, |l| l as u32);
            let why = context.used.lock().ok().and_then(|used| used.why);
            return match (why, error.kind()) {
                _ if output.full => fault(Code::TooMany, line, TOO_LONG, TOO_LONG_FIX),
                (Some((message, fix)), _) => fault(Code::HtmlInvalid, line, message, fix),
                (None, ErrorKind::OutOfFuel) => fault(
                    Code::TooMany,
                    line,
                    "one filling of this part takes more than 50,000 steps",
                    "Loop over less data.",
                ),
                (None, ErrorKind::UndefinedError) => fault(
                    Code::BadPath,
                    line,
                    "a name of this part is not in its data",
                    "Check the spelling; a part sees only its parameters and their fields.",
                ),
                _ => fault(
                    Code::WrongType,
                    line,
                    "a value of this line can't be used so",
                    "`+` and `*` and the other signs take numbers; `{{ a }}{{ b }}` joins texts.",
                ),
            };
        }
    };
    let Ok(html) = String::from_utf8(output.bytes) else {
        return fault(
            Code::HtmlInvalid,
            0,
            "this part could not be filled",
            "Simplify it.",
        );
    };
    match vam_page::clean_part(&html) {
        Ok(page) => (Ok(page.body), used),
        Err(issues) => {
            // The lines of these are those of the filled HTML, not of the file. Their words can
            // quote it, so only the publisher, whose own rows these are, gets them.
            let (message, fix) = issues.first().filter(|_| mode == Mode::Strict).map_or_else(
                || {
                    let message = "the page check refuses what this part made";
                    (message.to_string(), String::new())
                },
                |i| (i.message.clone(), i.fix.clone()),
            );
            fault(Code::HtmlInvalid, 0, &message, &fix)
        }
    }
}

#[cfg(test)]
mod tests;
