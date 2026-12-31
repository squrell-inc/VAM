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
//! reads and makes, and the output is cut off while it is written. A page also has limits for
//! what its parts are given, how often they are filled, what is checked and what stands in the
//! page; once one that costs time is used up, nothing more is filled. A panic is caught. Fault texts
//! never quote the engine, whose messages can hold data, and in [`Mode::Open`], whose faults go to
//! the log, nothing else quotes data either.

use std::collections::{BTreeMap, HashMap};
use std::io;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::sync::{Arc, Mutex};

use minijinja::value::{Object, Rest};
use minijinja::{Environment, Error, ErrorKind, UndefinedBehavior, Value};
use sha2::{Digest, Sha256};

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
/// Fillings of one drawing of a page, and the bytes of HTML that the page check reads for them.
pub const MAX_PAGE_FILLS: usize = 1000;
pub const MAX_PAGE_CHECKED_BYTES: usize = 512 * 1024;
/// Bytes of data, written as JSON, that the parts of one drawing are given together.
pub const MAX_PAGE_ARG_BYTES: usize = 8 * 1024 * 1024;
/// Elements that the parts of one drawing may put in the page, which also holds VAM's pieces.
pub const MAX_PART_ELEMENTS: usize = vam_page::MAX_DRAWN_ELEMENTS * 2 / 3;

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

/// A SHA-256 digest of a value's JSON, or of a part and its values.
type Key = [u8; 32];

/// Hashes what is written to it, and stops past `left` bytes.
struct Hashed<'a> {
    hash: Sha256,
    left: &'a mut usize,
}

impl io::Write for Hashed<'_> {
    fn write(&mut self, more: &[u8]) -> io::Result<usize> {
        *self.left = self
            .left
            .checked_sub(more.len())
            .ok_or_else(|| io::Error::other("full"))?;
        self.hash.update(more);
        Ok(more.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

fn digest(value: &serde_json::Value, left: &mut usize) -> Option<Key> {
    let mut hashed = Hashed {
        hash: Sha256::new(),
        left,
    };
    serde_json::to_writer(&mut hashed, value).ok()?;
    Some(hashed.hash.finalize().into())
}

/// One filling as it is kept.
#[derive(Clone)]
struct Filled {
    result: Result<String, Issue>,
    steps: u64,
    /// Bytes of HTML it made, which the page check read.
    checked: usize,
}

type Why = (&'static str, &'static str);

const PAGE_TOO_LONG: Why = (
    "the HTML parts of this page make more than 256 KB together",
    "Show fewer rows, or make each part shorter.",
);
const TOO_MANY_FILLS: Why = (
    "this page fills its HTML parts more than 1,000 times",
    "Use a part once for a whole list, not once for each row.",
);
const TOO_MUCH_CHECKED: Why = (
    "the HTML parts of this page make too much HTML to check",
    "Show fewer rows, or make each part shorter.",
);
const TOO_MUCH_DATA: Why = (
    "the HTML parts of this page are given more than 8 MB of data together",
    "Give a part one row or one field, not the whole list in each row.",
);
const TOO_MANY_ELEMENTS: Why = (
    "the HTML parts of this page make more than 10,000 elements together",
    "Show fewer rows, or make each part simpler.",
);

/// The fillings of the drawings of one page. A page that is too big is drawn again with fewer
/// rows, so a filling is kept and used again; the limits count for one drawing.
pub struct Fills {
    theme: Theme,
    mode: Mode,
    kept: HashMap<Key, Filled>,
    /// Values as the engine reads them, so that data many fillings share is made once.
    shared: HashMap<Key, Value>,
    steps_left: u64,
    bytes_left: usize,
    fills_left: usize,
    checked_left: usize,
    args_left: usize,
    elements_left: usize,
    /// Why nothing more is filled in this drawing.
    spent: Option<Why>,
}

impl Fills {
    pub fn new(theme: Theme, mode: Mode) -> Self {
        Fills {
            theme,
            mode,
            kept: HashMap::new(),
            shared: HashMap::new(),
            steps_left: MAX_PAGE_STEPS,
            bytes_left: MAX_PAGE_BYTES,
            fills_left: MAX_PAGE_FILLS,
            checked_left: MAX_PAGE_CHECKED_BYTES,
            args_left: MAX_PAGE_ARG_BYTES,
            elements_left: MAX_PART_ELEMENTS,
            spent: None,
        }
    }

    /// Starts the next drawing of the page.
    pub fn draw_again(&mut self) {
        self.shared.clear();
        self.steps_left = MAX_PAGE_STEPS;
        self.bytes_left = MAX_PAGE_BYTES;
        self.fills_left = MAX_PAGE_FILLS;
        self.checked_left = MAX_PAGE_CHECKED_BYTES;
        self.args_left = MAX_PAGE_ARG_BYTES;
        self.elements_left = MAX_PART_ELEMENTS;
        self.spent = None;
    }

    /// The fault of every further use, once nothing more is filled: its values need not be read.
    pub fn spent(&self, filler: &Filler) -> Option<Issue> {
        self.spent.map(|why| over(filler, why))
    }

    fn spend(&mut self, filler: &Filler, why: Why) -> Issue {
        self.spent = Some(why);
        over(filler, why)
    }

    /// The HTML of one use of `filler`, its values in the order of its parameters. A fault is one
    /// place that stays empty (FA-R321); the caller decides whether that fails the publish.
    pub fn fill(&mut self, filler: &Filler, args: &[serde_json::Value]) -> Result<String, Issue> {
        if args.len() != filler.params.len() {
            return Err(over(
                filler,
                (
                    "the part is given another number of values than it names",
                    "Give one value for each parameter.",
                ),
            ));
        }
        if let Some(issue) = self.spent(filler) {
            return Err(issue);
        }
        let Some(fills_left) = self.fills_left.checked_sub(1) else {
            return Err(self.spend(filler, TOO_MANY_FILLS));
        };
        self.fills_left = fills_left;
        let mut digests = Vec::with_capacity(args.len());
        for arg in args {
            let Some(found) = digest(arg, &mut self.args_left) else {
                return Err(self.spend(filler, TOO_MUCH_DATA));
            };
            digests.push(found);
        }
        let mut hash = Sha256::new();
        hash.update(filler.file.len().to_le_bytes());
        hash.update(&filler.file);
        digests.iter().for_each(|d| hash.update(d));
        let key: Key = hash.finalize().into();
        let allowed = MAX_FILL_STEPS.min(self.steps_left);
        let filled = match self.kept.get(&key) {
            Some(kept) if kept.steps <= allowed => kept.clone(),
            _ if allowed == 0 => {
                return Err(over(
                    filler,
                    (
                        "the HTML parts of this page take too many steps together",
                        "Use fewer parts, or give each less data.",
                    ),
                ))
            }
            _ => {
                let mut values = BTreeMap::new();
                for ((name, arg), found) in filler.params.iter().zip(args).zip(digests) {
                    let value = self.shared.entry(found).or_insert_with(|| data::value(arg));
                    values.insert(name.as_str(), value.clone());
                }
                let mut filled = run(filler, values, &self.theme, self.mode, allowed);
                // Null reads as nothing (FA-R322): a name that was not found may be one of a
                // null, so the part is tried again with nulls that can be read through.
                let not_found =
                    matches!(&filled.result, Err(i) if i.message.starts_with(NOT_THERE));
                if self.mode == Mode::Strict && not_found && args.iter().any(data::has_null) {
                    let values = (filler.params.iter().zip(args))
                        .map(|(name, arg)| (name.as_str(), data::through_nulls(arg)))
                        .collect();
                    filled = run(filler, values, &self.theme, self.mode, allowed);
                }
                // A filling that the page's limit cut short says nothing about the next drawing.
                if filled.result.is_ok() || allowed == MAX_FILL_STEPS {
                    self.kept.insert(key, filled.clone());
                }
                filled
            }
        };
        self.steps_left = self.steps_left.saturating_sub(filled.steps);
        let Some(checked_left) = self.checked_left.checked_sub(filled.checked) else {
            return Err(self.spend(filler, TOO_MUCH_CHECKED));
        };
        self.checked_left = checked_left;
        let html = filled.result?;
        let Some(bytes_left) = self.bytes_left.checked_sub(html.len()) else {
            return Err(self.spend(filler, PAGE_TOO_LONG));
        };
        self.bytes_left = bytes_left;
        Ok(html)
    }

    /// Takes from the page's limits what stands in the place of one use: `drawn`, which is the
    /// `filled` bytes of [`Fills::fill`] with what VAM added. Over one, the place stays empty.
    pub fn place(&mut self, filler: &Filler, filled: usize, drawn: &str) -> Result<(), Issue> {
        // The cleaner writes every `<` of a text and of a value as `&lt;`.
        let elements = drawn
            .as_bytes()
            .windows(2)
            .filter(|w| w[0] == b'<' && w[1].is_ascii_alphabetic())
            .count();
        let Some(elements_left) = self.elements_left.checked_sub(elements) else {
            return Err(over(filler, TOO_MANY_ELEMENTS));
        };
        let added = drawn.len().saturating_sub(filled);
        let Some(bytes_left) = self.bytes_left.checked_sub(added) else {
            return Err(self.spend(filler, PAGE_TOO_LONG));
        };
        self.elements_left = elements_left;
        self.bytes_left = bytes_left;
        Ok(())
    }
}

/// The fault of a limit of the page.
fn over(filler: &Filler, (message, fix): Why) -> Issue {
    issue(&filler.file, Code::TooMany, 0, message, fix)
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
            NOT_THERE,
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

/// One filling with `steps` of the engine.
fn run(
    filler: &Filler,
    values: BTreeMap<&str, Value>,
    theme: &Theme,
    mode: Mode,
    steps: u64,
) -> Filled {
    let run = catch_unwind(AssertUnwindSafe(|| {
        engine_and_check(filler, values, theme, mode, steps)
    }));
    run.unwrap_or_else(|_| {
        let message = "this part could not be filled";
        let fault = issue(&filler.file, Code::HtmlInvalid, 0, message, "Simplify it.");
        Filled {
            result: Err(fault),
            steps,
            checked: MAX_FILL_BYTES,
        }
    })
}

/// How the fault of a name that is not there starts.
pub(crate) const NOT_THERE: &str = "a name of this part is not in its data";

/// The words of a name that is not there, with the paths that line `line` of the part writes: the
/// agent's own words, never the data's.
fn missing_words(source: &str, line: u32) -> String {
    let text = source
        .split('\n')
        .nth((line as usize).saturating_sub(1))
        .unwrap_or_default();
    let mut paths: Vec<&str> = Vec::new();
    for code in text.split('{').skip(1) {
        let code = code.split('}').next().unwrap_or_default();
        let inside = code.split(|c: char| !(c.is_ascii_alphanumeric() || c == '_' || c == '.'));
        for word in inside {
            let path = word.contains('.')
                && word.starts_with(|c: char| c.is_ascii_alphabetic() || c == '_');
            if path && !paths.contains(&word) && paths.len() < 4 {
                paths.push(word);
            }
        }
    }
    let mut words = NOT_THERE.to_string();
    if !paths.is_empty() {
        words.push_str(&format!(" (this line reads {})", paths.join(", ")));
    }
    words
}

fn engine_and_check(
    filler: &Filler,
    values: BTreeMap<&str, Value>,
    theme: &Theme,
    mode: Mode,
    steps: u64,
) -> Filled {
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
        hole(&ctx, &data::plain(value), at)
    });
    for name in holes::FILTERS {
        let ctx = context.clone();
        engine.add_filter(name, move |value: Value, args: Rest<Value>| {
            let args: Vec<Value> = args.iter().cloned().map(data::plain).collect();
            filters::apply(&ctx, name, data::plain(value), &args)
        });
    }

    let mut output = Output {
        bytes: Vec::new(),
        full: false,
    };
    let result = engine.template_from_str(&filler.source).and_then(|t| {
        t.render_captured_to(values, &mut output)
            .map(|done| done.state().fuel_levels().map_or(steps, |(used, _)| used))
    });

    let checked = output.bytes.len();
    let fault = |code, line, message: &str, fix: &str| Filled {
        result: Err(issue(&filler.file, code, line, message, fix)),
        steps,
        checked,
    };
    let used = match result {
        Ok(used) => used,
        Err(error) => {
            let line = error.line().map_or(0, |l| l as u32);
            let why = context.used.lock().ok().and_then(|used| used.why);
            return match (why, error.kind()) {
                _ if output.full => fault(Code::TooMany, line, TOO_LONG, TOO_LONG_FIX),
                (Some((NOT_THERE, fix)), _) => {
                    let words = missing_words(&filler.source, line);
                    fault(Code::HtmlInvalid, line, &words, fix)
                }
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
                    &missing_words(&filler.source, line),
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
        Ok(page) => Filled {
            result: Ok(page.body),
            steps: used,
            checked,
        },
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
