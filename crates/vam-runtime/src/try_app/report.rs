//! The answer of a test: one JSON object, kept small (UA-R53, UA-R54).

use std::collections::{BTreeMap, BTreeSet};

use serde::Serialize;
use serde_json::{Map, Value};
use vam_spec::app_output::{clip_chars, MAX_APP_MESSAGE_CHARS, MAX_MESSAGE_CHARS};
use vam_spec::app_place::At;

use super::{PageCheck, WantedPress};

/// Most of the data the answer holds, as JSON.
const MAX_STATE_BYTES: usize = 16 * 1024;
/// Most of the rest of the answer.
pub(super) const MAX_REST_BYTES: usize = 16 * 1024;
const MAX_PAGE_CHARS: usize = 1000;
/// Most of the logic's error output on one press.
const MAX_ERROR_OUTPUT_BYTES: usize = 1024;
/// As long as a name in `page.json` may be.
const MAX_NAME_CHARS: usize = vam_spec::app_manifest::MAX_NAME_CHARS;

const TEXTS_LEFT_OUT: &str =
    "some error output and messages are left out to keep this answer short; press fewer buttons to see them";
const STATE_CUT: &str = "the data is too long to show whole, and the copy it was in is deleted";
/// Most names of change files an answer keeps when it is too long.
const MAX_CHANGES_KEPT: usize = 5;
const CHANGES_CUT: &str = "only the first 5 change files are named, to keep this answer short";
const SEARCH_NOT_TRIED: &str = "a search was not tried; press from `at` with its words";
/// Most of a screen's text in an answer that is too long.
const SCREEN_CHARS: usize = 100;
const OUT_OF_TIME: &str = "the test's time ran out before the first press";

/// One press as the answer shows it.
#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Press {
    #[serde(skip_serializing_if = "String::is_empty")]
    button: String,
    result: &'static str,
    /// Where a press from a named place led (full-apps FA-R394).
    #[serde(skip_serializing_if = "Option::is_none")]
    at: Option<PressAt>,
    /// The record of the place is gone.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    gone: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    note: Option<&'static str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    error: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    field: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    message: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    error_output: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    page: Option<String>,
    /// Whether the app's logic ran, whatever came of it.
    #[serde(skip)]
    ran: bool,
}

const NOT_ON_SCREEN: &str = "the button is not on that screen";

/// A place as the answer names it.
#[derive(Debug, Clone, Serialize)]
struct PressAt {
    screen: String,
    values: Map<String, Value>,
}

/// Text for the answer: control characters would each take six bytes of JSON.
fn short(text: &str, max: usize) -> String {
    clip_chars(text, max).replace(|c: char| c.is_control() && c != '\n', " ")
}

impl Press {
    pub(super) fn new(button: &str) -> Self {
        Self {
            button: short(button, MAX_NAME_CHARS),
            ..Self::default()
        }
    }

    pub(super) fn result(mut self, result: &'static str) -> Self {
        self.result = result;
        self
    }

    pub(super) fn failed(self, code: &str, why: &str) -> Self {
        self.result("failed").error(code).message(why)
    }

    pub(super) fn error(mut self, code: &str) -> Self {
        self.error = Some(short(code, MAX_MESSAGE_CHARS));
        self
    }

    pub(super) fn field(mut self, field: &str) -> Self {
        self.field = Some(short(field, MAX_NAME_CHARS));
        self
    }

    /// An empty message is left out.
    pub(super) fn message(mut self, message: &str) -> Self {
        self.message = Some(short(message, MAX_MESSAGE_CHARS)).filter(|m| !m.is_empty());
        self
    }

    /// The words of the core about what went wrong: they name the fix, so more of them is kept
    /// (FA-R95).
    pub(super) fn core_message(mut self, message: &str) -> Self {
        self.message = Some(short(message, MAX_APP_MESSAGE_CHARS)).filter(|m| !m.is_empty());
        self
    }

    /// A text of VAM's own that must be whole to be of use.
    pub(super) fn long_message(mut self, message: &str) -> Self {
        self.message = Some(message.to_string());
        self
    }

    /// The end of what the logic wrote as errors.
    pub(super) fn error_output(mut self, output: &[u8]) -> Self {
        let from = output.len().saturating_sub(MAX_ERROR_OUTPUT_BYTES);
        let text = String::from_utf8_lossy(&output[from..]);
        let text = short(text.trim(), MAX_ERROR_OUTPUT_BYTES);
        self.error_output = Some(text).filter(|t| !t.is_empty());
        self
    }

    pub(super) fn at(&mut self, place: &At) {
        self.at = Some(PressAt {
            screen: short(&place.screen, MAX_NAME_CHARS),
            values: place.values.clone(),
        });
    }

    pub(super) fn gone(mut self) -> Self {
        self.gone = true;
        self
    }

    pub(super) fn is_gone(&self) -> bool {
        self.gone
    }

    pub(super) fn worked(&self) -> bool {
        self.result == "worked"
    }

    pub(super) fn not_on_screen(&mut self) {
        self.note = Some(NOT_ON_SCREEN);
    }

    /// Its error and message, for a screen of the walk.
    pub(super) fn why(&self) -> String {
        let parts = [self.error.as_deref(), self.message.as_deref()];
        let parts: Vec<&str> = parts.into_iter().flatten().collect();
        parts.join(": ")
    }

    pub(super) fn ran(mut self) -> Self {
        self.ran = true;
        self
    }
}

pub(super) struct Report {
    actions: Vec<String>,
    page: String,
    presses: Vec<Press>,
    /// The data after the last press that worked, else what the test started with.
    pub(super) state: Option<Value>,
    pub(super) left_out: Vec<String>,
    /// The change files that ran on the copy (FA-R100).
    pub(super) changes: Vec<String>,
    notes: Vec<&'static str>,
    /// What the walk says of each screen (full-apps FA-R393).
    screens: BTreeMap<String, String>,
    /// The screens that an entry with `at` worked from.
    tried: BTreeSet<String>,
    warnings: Vec<String>,
    /// The last `page` the answer gives, so that a press repeats none.
    last_page: String,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Answer<'a> {
    page: &'a str,
    presses: &'a [Press],
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    screens: &'a BTreeMap<String, String>,
    not_pressed: Vec<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    state: Option<&'a Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    state_start: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    state_bytes: Option<usize>,
    #[serde(skip_serializing_if = "<[_]>::is_empty")]
    changes: &'a [String],
    #[serde(skip_serializing_if = "<[_]>::is_empty")]
    left_out: &'a [String],
    #[serde(skip_serializing_if = "<[_]>::is_empty")]
    notes: &'a [&'static str],
    #[serde(skip_serializing_if = "<[_]>::is_empty")]
    warnings: &'a [String],
}

fn page_text(page: PageCheck) -> String {
    match page {
        PageCheck::Opens | PageCheck::Warned(_) => "ok".to_string(),
        PageCheck::NotChecked => "not_checked".to_string(),
        PageCheck::Fault(text) => short(&text, MAX_PAGE_CHARS),
    }
}

impl Report {
    /// `actions` are the app's buttons.
    pub(super) fn new(actions: Vec<String>) -> Self {
        let mut report = Self {
            actions,
            page: String::new(),
            presses: Vec::new(),
            state: None,
            left_out: Vec::new(),
            changes: Vec::new(),
            notes: Vec::new(),
            screens: BTreeMap::new(),
            tried: BTreeSet::new(),
            warnings: Vec::new(),
            last_page: String::new(),
        };
        report.first_page(PageCheck::NotChecked);
        report
    }

    pub(super) fn first_page(&mut self, page: PageCheck) {
        if let PageCheck::Warned(text) = &page {
            self.warnings = vec![short(text, MAX_PAGE_CHARS)];
        }
        self.page = page_text(page);
        self.last_page = self.page.clone();
    }

    pub(super) fn ran_any(&self) -> bool {
        self.presses.iter().any(|p| p.ran)
    }

    pub(super) fn tried(&mut self, screen: &str) {
        self.tried.insert(screen.to_string());
    }

    /// What the walk found, and the screens that a search leads to.
    pub(super) fn walked<'a>(
        &mut self,
        screens: BTreeMap<String, String>,
        mut searched: impl Iterator<Item = &'a str>,
    ) {
        for (name, said) in screens {
            self.screens.insert(name, short(&said, MAX_PAGE_CHARS));
        }
        if searched.any(|screen| !self.tried.contains(screen)) {
            self.notes.push(SEARCH_NOT_TRIED);
        }
    }

    pub(super) fn push(&mut self, press: Press) {
        self.presses.push(press);
    }

    /// The page as it opens with the data the last press left.
    pub(super) fn page_after_press(&mut self, page: PageCheck) {
        let page = page_text(page);
        if page == self.last_page {
            return;
        }
        if let Some(press) = self.presses.last_mut() {
            press.page = Some(page.clone());
        }
        self.last_page = page;
    }

    /// The time ran out before the copy was made.
    pub(super) fn out_of_time(&mut self, presses: &[WantedPress]) {
        self.notes.push(OUT_OF_TIME);
        for press in presses {
            self.push(Press::new(&press.button).result("not_run"));
        }
    }

    pub(super) fn text(mut self) -> String {
        for name in self.left_out.iter_mut().chain(&mut self.changes) {
            *name = short(name, MAX_MESSAGE_CHARS);
        }
        let state = self.state.take().unwrap_or(Value::Null);
        let whole = state.to_string();
        let mut state_start = None;
        if whole.len() > MAX_STATE_BYTES {
            let mut end = MAX_STATE_BYTES;
            while !whole.is_char_boundary(end) {
                end -= 1;
            }
            state_start = Some(&whole[..end]);
            self.notes.push(STATE_CUT);
        }
        self.fit();
        let ran = |button: &str| self.presses.iter().any(|p| p.ran && p.button == button);
        let answer = Answer {
            state: state_start.is_none().then_some(&state),
            state_start,
            state_bytes: state_start.map(|_| whole.len()),
            ..self.rest(ran)
        };
        serde_json::to_string(&answer).unwrap_or_default()
    }

    /// The answer without the data.
    fn rest(&self, ran: impl Fn(&str) -> bool) -> Answer<'_> {
        let not_pressed = self.actions.iter().map(String::as_str);
        Answer {
            page: &self.page,
            presses: &self.presses,
            screens: &self.screens,
            not_pressed: not_pressed.filter(|a| !ran(a)).collect(),
            state: None,
            state_start: None,
            state_bytes: None,
            changes: &self.changes,
            left_out: &self.left_out,
            notes: &self.notes,
            warnings: &self.warnings,
        }
    }

    /// Drops error output, then texts, from the last press back, until the rest fits; at the end
    /// the names of change files.
    fn fit(&mut self) {
        // Every button counts as not pressed here: the longest that the list can be.
        let fits = |report: &Self| {
            serde_json::to_string(&report.rest(|_| false)).map_or(0, |t| t.len()) <= MAX_REST_BYTES
        };
        if fits(self) {
            return;
        }
        self.notes.push(TEXTS_LEFT_OUT);
        // A screen keeps its name: its long fault is cut first.
        for said in self.screens.values_mut() {
            *said = clip_chars(said, SCREEN_CHARS);
        }
        if fits(self) {
            return;
        }
        type Drop = fn(&mut Press);
        let drops: [Drop; 4] = [
            |press| press.error_output = None,
            |press| press.message = None,
            |press| {
                press.field = None;
                press.error = press.error.take().map(|e| clip_chars(&e, 40));
                if press.page.as_deref().is_some_and(|p| p.len() > 40) {
                    press.page = Some("a fault; its text is left out".to_string());
                }
            },
            // The values of a place can be long.
            |press| {
                press.at = None;
                press.note = None;
            },
        ];
        for drop in drops {
            for i in (0..self.presses.len()).rev() {
                drop(&mut self.presses[i]);
                if fits(self) {
                    return;
                }
            }
        }
        for said in self.screens.values_mut() {
            said.truncate(said.find(':').unwrap_or(said.len()));
        }
        if fits(self) {
            return;
        }
        if self.changes.len() > MAX_CHANGES_KEPT {
            self.changes.truncate(MAX_CHANGES_KEPT);
            self.notes.push(CHANGES_CUT);
        }
    }
}
