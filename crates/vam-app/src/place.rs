//! The place of a request in an app with screens (full-apps FA-R249 to FA-R261): the screen with
//! its values, the questions that it asks, and the picture of the first screen that is saved.

use std::collections::{BTreeMap, HashSet};
use std::time::Duration;

use rusqlite::types::Value as Bound;
use rusqlite::Connection;
use serde_json::{Map, Value};
use vam_spec::app_core::{code, CoreAnswer, CorePart, MAX_ANSWER_BYTES};
use vam_spec::app_files::{App, Screen};
use vam_spec::app_output::clip_chars;
use vam_spec::app_place::{At, MAX_AT_BYTES};
use vam_spec::small_app::page_data;

use crate::values::{self, MAX_NAME_CHARS};
use crate::{rows, Run};

/// Bytes of a place kept free for the name of its menu entry.
const MENU_ROOM: usize = 64;

/// The one log line of a picture that could not be made. It holds no value and no row.
pub const NO_PICTURE: &str = "vam-app could not make the saved picture; the old one stays";

/// A screen of the app with every value filled in.
pub struct Place<'a> {
    screen: &'a Screen,
    /// What is told of it in the answer.
    pub at: At,
    /// What SQLite is given for its values, by name.
    pub bound: BTreeMap<String, Bound>,
    /// The request named it: it is not the first screen for want of `at`.
    sent: bool,
    /// Action logic named it with `app.go`.
    pub went: bool,
}

impl Place<'_> {
    /// Whether this screen or the frame names the question or reading logic.
    pub fn asks(&self, app: &App, question: &str) -> bool {
        let named = |names: &[String]| names.iter().any(|name| name == question);
        named(&self.screen.questions) || named(&app.frame)
    }

    /// The values that have no default: they say which record is shown.
    pub fn required(&self) -> HashSet<&str> {
        let values = self.screen.values.iter();
        values
            .filter(|value| value.default.is_none())
            .map(|value| value.name.as_str())
            .collect()
    }
}

/// The place that `sent` names, the first screen without it, or none for an app without screens.
/// What the files don't know is refused in the words that are given back.
pub fn resolve<'a>(app: &'a App, sent: Option<&At>) -> Result<Option<Place<'a>>, String> {
    if app.screens.is_empty() {
        return match sent {
            Some(_) => Err("this app has no screens".to_string()),
            None => Ok(None),
        };
    }
    let name = sent
        .map(|at| at.screen.as_str())
        .or(app.first.as_deref())
        .ok_or("this app has no first screen")?;
    let find = |name: &str| app.screens.iter().find(|screen| screen.name == name);
    let shown = |name: &str| clip_chars(name, MAX_NAME_CHARS);
    let screen = find(name).ok_or_else(|| format!("there is no screen `{}`", shown(name)))?;

    let empty = Map::new();
    let given = sent.map_or(&empty, |at| &at.values);
    let taken = values::take(&screen.values, given)
        .map_err(|e| format!("value `{}`: {}", shown(&e.field), e.message))?;
    let (mut bound, mut used) = (taken.bound, taken.used);
    // A page below the first is the first, also for what else reads the value.
    let paged = |name: &String| {
        let found = app.questions.iter().find(|q| q.name == *name);
        found.is_some_and(|q| q.page.is_some())
    };
    let below = matches!(bound.get("page"), Some(Bound::Integer(page)) if *page < 1);
    if below && screen.questions.iter().any(paged) {
        bound.insert("page".to_string(), Bound::Integer(1));
        used.insert("page".to_string(), Value::from(1));
    }

    let menu = match sent.and_then(|at| at.menu.as_deref()) {
        None => screen.in_menu.then(|| screen.name.clone()),
        Some(menu) if find(menu).is_some_and(|screen| screen.in_menu) => Some(menu.to_string()),
        Some(menu) => return Err(format!("`{}` is not a screen in the menu", shown(menu))),
    };
    let at = At {
        screen: screen.name.clone(),
        values: used,
        menu,
        back: sent.is_some_and(|at| at.back),
    };
    Ok(Some(Place {
        screen,
        at,
        bound,
        sent: sent.is_some(),
        went: false,
    }))
}

/// The place that `app.go` names, with its values checked and filled in as those of a sent place
/// (FA-R289, FA-R255), or what is wrong with it.
pub(crate) fn wanted(
    screens: &[Screen],
    name: &str,
    given: &Map<String, Value>,
) -> Result<At, String> {
    let shown = |name: &str| clip_chars(name, MAX_NAME_CHARS);
    let screen = screens.iter().find(|screen| screen.name == name);
    let screen = screen.ok_or_else(|| format!("there is no screen `{}`", shown(name)))?;
    let taken = values::take(&screen.values, given)
        .map_err(|e| format!("value `{}`: {}", shown(&e.field), e.message))?;
    let at = At {
        screen: screen.name.clone(),
        values: taken.used,
        menu: None,
        back: false,
    };
    // Who reads the answer takes no larger place; its menu entry has a name of its own.
    let most = MAX_AT_BYTES - MENU_ROOM;
    if serde_json::to_vec(&at).map_or(true, |bytes| bytes.len() > most) {
        return Err("the values of the screen are more than 16 KB".to_string());
    }
    Ok(at)
}

/// The place after a press whose logic called `app.go` for `to`, sent from `from`: a press with
/// `at` keeps its `menu`, and goes `back` when the screen is another one (FA-R289).
pub(crate) fn moved<'a>(app: &'a App, from: &Place, mut to: At) -> Option<Place<'a>> {
    // `to` names no menu entry, so without `at` it gets the one of FA-R255.
    to.back = from.sent && to.screen != from.at.screen;
    let mut place = resolve(app, Some(&to)).ok()??;
    if from.sent {
        place.at.menu.clone_from(&from.at.menu);
    }
    place.went = true;
    Some(place)
}

/// Whether `at` shows what the first screen with its defaults shows.
pub fn is_first(app: &App, at: &At) -> bool {
    let first = resolve(app, None).ok().flatten();
    first.is_some_and(|first| first.at.screen == at.screen && first.at.values == at.values)
}

/// `answer` of a press, a prepare or a trial with the picture to save (FA-R261): the first screen
/// on the same state of the data, when another place was worked out or the place is gone. The
/// answer is kept first, so that a picture that is late costs only the picture.
pub(crate) fn with_picture(
    conn: &mut Connection,
    app: &App,
    run: &Run,
    place: Option<&Place>,
    mut answer: CoreAnswer,
) -> CoreAnswer {
    let Some(place) = place else {
        return answer;
    };
    let gone = answer.core.as_ref().is_some_and(|core| core.gone)
        || answer
            .error
            .as_ref()
            .is_some_and(|e| e.code == code::NOT_THERE);
    let worked_out = answer.core.as_ref().and_then(|core| core.at.as_ref());
    if !(gone || answer.ok && !is_first(app, worked_out.unwrap_or(&place.at))) {
        return answer;
    }
    answer
        .core
        .get_or_insert_with(CorePart::default)
        .old_picture = true;
    run.keep(&answer);
    match (picture(conn, app, run), &mut answer.core) {
        (Some(picture), Some(core)) => {
            core.picture = Some(picture);
            core.old_picture = false;
        }
        _ => eprintln!("{NO_PICTURE}"),
    }
    answer
}

/// The data of the first screen as a page keeps it, unless it fails, is late or is over the size
/// of an answer.
fn picture(conn: &mut Connection, app: &App, run: &Run) -> Option<Map<String, Value>> {
    let first = resolve(app, None).ok()??;
    let empty = CoreAnswer {
        ok: true,
        ..CoreAnswer::default()
    };
    let answer = rows::add(conn, app, run, empty, Some(&first)).ok()?;
    let core = answer.core.unwrap_or_default();
    let Value::Object(data) = page_data(answer.state?, &core.more, &core.pages) else {
        return None;
    };
    let late = run.clock.late(Duration::ZERO).is_some();
    (!late && rows::json_size(&data) <= MAX_ANSWER_BYTES).then_some(data)
}
