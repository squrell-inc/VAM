//! `app.go` (full-apps FA-R289): the screen that action logic names for after the press. Its
//! values are checked as those of a place that a request sends.

use std::cell::RefCell;
use std::rc::Rc;

use rquickjs::{Ctx, Result, Type, Value};
use serde_json::{Map, Value as Json};
use vam_spec::app_files::Screen;
use vam_spec::app_place::{At, MAX_AT_BYTES};

use super::convert::throw;
use crate::place;

/// The screens of an app, and the place that the last call of `app.go` named.
pub struct Moves {
    screens: Vec<Screen>,
    to: RefCell<Option<At>>,
}

impl Moves {
    /// `None` for an app without screens.
    pub fn new(screens: &[Screen]) -> Option<Rc<Self>> {
        (!screens.is_empty()).then(|| {
            Rc::new(Moves {
                screens: screens.to_vec(),
                to: RefCell::new(None),
            })
        })
    }

    /// The place that was named last.
    pub fn taken(&self) -> Option<At> {
        self.to.borrow_mut().take()
    }

    /// Notes the place; a call that is wrong changes nothing.
    pub(super) fn go(
        &self,
        screen: &str,
        values: &Map<String, Json>,
    ) -> std::result::Result<(), String> {
        let at = place::wanted(&self.screens, screen, values)?;
        *self.to.borrow_mut() = Some(at);
        Ok(())
    }
}

/// The values beside the screen of a call: none, or an object. Reading it may run code of the
/// file.
pub(super) fn values<'js>(ctx: &Ctx<'js>, given: Option<&Value<'js>>) -> Result<Map<String, Json>> {
    const WHAT: &str = "the values of a screen are an object, such as { id: 1 }";
    let Some(given) = given.filter(|v| !v.is_null() && !v.is_undefined()) else {
        return Ok(Map::new());
    };
    if given.type_of() != Type::Object {
        return throw(ctx, WHAT);
    }
    let Some(text) = ctx.json_stringify(given.clone())? else {
        return throw(ctx, WHAT);
    };
    let text = text.to_string()?;
    if text.len() > MAX_AT_BYTES {
        return throw(ctx, "the values of the screen are more than 16 KB");
    }
    match serde_json::from_str(&text) {
        Ok(Json::Object(values)) => Ok(values),
        _ => throw(ctx, WHAT),
    }
}
