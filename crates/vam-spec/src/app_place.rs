//! A place in an app with screens (full-apps FA-R254, FA-R255): a screen with its values. It is
//! checked against the screens that `page.json` pins, never against what a machine says.

use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};

use crate::app_input::check_input;

/// Most bytes of an `at`.
pub(crate) const MAX_AT_BYTES: usize = 16 * 1024;
const FIELDS: [&str; 4] = ["screen", "values", "menu", "back"];

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct At {
    pub screen: String,
    pub values: Map<String, Value>,
    #[serde(default)]
    pub menu: Option<String>,
    #[serde(default)]
    pub back: bool,
}

/// Why a place is refused: the field of the request, such as `at.values.id`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WrongPlace {
    pub field: String,
    pub words: String,
}

fn wrong(field: impl Into<String>, words: impl Into<String>) -> WrongPlace {
    WrongPlace {
        field: field.into(),
        words: words.into(),
    }
}

/// The place that `sent` names among the screens of `page_json`, with every value filled in.
pub fn check(page_json: &Value, sent: &Value) -> Result<At, WrongPlace> {
    // Measured before any value is read.
    if serde_json::to_vec(sent).map_or(true, |bytes| bytes.len() > MAX_AT_BYTES) {
        return Err(wrong("at", "is more than 16 KB"));
    }
    let screens = page_json
        .get("screens")
        .and_then(Value::as_object)
        .ok_or_else(|| wrong("at", "this app has no screens"))?;
    let sent = sent
        .as_object()
        .ok_or_else(|| wrong("at", "must be a map with a screen"))?;
    if sent.keys().any(|key| !FIELDS.contains(&key.as_str())) {
        return Err(wrong("at", "has only screen, values, menu and back"));
    }
    let given = |key: &str| sent.get(key).filter(|value| !value.is_null());
    let (screen, route) = given("screen")
        .and_then(Value::as_str)
        .and_then(|name| screens.get_key_value(name))
        .ok_or_else(|| wrong("at.screen", "is not a screen of this app"))?;

    let empty = Map::new();
    let values = match given("values") {
        None => &empty,
        Some(Value::Object(values)) => values,
        Some(_) => return Err(wrong("at.values", "must be a map of values")),
    };
    let defs = route.get("values");
    let mut values = check_input(defs, values)
        .map_err(|e| wrong(format!("at.values.{}", e.field), e.message))?;
    for (name, def) in defs.and_then(Value::as_object).into_iter().flatten() {
        if let Some(default) = def.get("default") {
            values
                .entry(name.clone())
                .or_insert_with(|| default.clone());
        }
    }

    let in_menu = |name: &str| {
        let entry = screens.get(name).and_then(|screen| screen.get("menu"));
        entry.and_then(Value::as_bool) == Some(true)
    };
    let menu = match given("menu") {
        None => in_menu(screen).then(|| screen.clone()),
        Some(Value::String(menu)) if in_menu(menu) => Some(menu.clone()),
        Some(_) => return Err(wrong("at.menu", "is not a screen in the menu")),
    };
    let back = match given("back") {
        None => false,
        Some(Value::Bool(back)) => *back,
        Some(_) => return Err(wrong("at.back", "must be true or false")),
    };
    Ok(At {
        screen: screen.clone(),
        values,
        menu,
        back,
    })
}

/// The first screen with its defaults. `None`: an app without screens.
pub fn first(page_json: &Value) -> Option<At> {
    let screen = page_json.get("first")?.as_str()?;
    check(page_json, &json!({ "screen": screen })).ok()
}

/// The title of a screen, from the pinned `page.json`.
pub fn title<'a>(page_json: &'a Value, screen: &str) -> Option<&'a str> {
    page_json
        .get("screens")?
        .get(screen)?
        .get("title")?
        .as_str()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn page() -> Value {
        json!({
            "screens": {
                "people": {"title": "People", "menu": true, "values": {
                    "q": {"type": "string", "default": ""},
                    "page": {"type": "integer", "default": 1},
                }},
                "person": {"title": "Person", "menu": false, "values": {
                    "id": {"type": "integer", "required": true},
                }},
            },
            "first": "people",
        })
    }

    fn field(sent: Value) -> String {
        check(&page(), &sent).unwrap_err().field
    }

    #[test]
    fn a_place_gets_its_defaults_and_its_menu_entry() {
        let got = check(&page(), &json!({"screen": "people"})).unwrap();
        assert_eq!(Value::Object(got.values), json!({"q": "", "page": 1}));
        assert_eq!((got.menu.as_deref(), got.back), (Some("people"), false));
        let got = check(
            &page(),
            &json!({"screen": "person", "values": {"id": "2"}, "menu": "people", "back": true}),
        )
        .unwrap();
        assert_eq!(Value::Object(got.values), json!({"id": 2}));
        assert_eq!((got.menu.as_deref(), got.back), (Some("people"), true));
        let got = check(&page(), &json!({"screen": "person", "values": {"id": 2}})).unwrap();
        assert_eq!(got.menu, None);
    }

    #[test]
    fn each_wrong_place_names_its_field() {
        let cases = [
            (json!("people"), "at"),
            (json!({"screen": "people", "extra": 1}), "at"),
            (
                json!({"screen": "people", "values": {"q": "a".repeat(17000)}}),
                "at",
            ),
            (json!({}), "at.screen"),
            (json!({"screen": "nobody"}), "at.screen"),
            (json!({"screen": "people", "values": 1}), "at.values"),
            (json!({"screen": "person"}), "at.values.id"),
            (
                json!({"screen": "person", "values": {"id": "two"}}),
                "at.values.id",
            ),
            (
                json!({"screen": "people", "values": {"x": 1}}),
                "at.values.x",
            ),
            (json!({"screen": "people", "menu": "person"}), "at.menu"),
            (json!({"screen": "people", "back": "yes"}), "at.back"),
        ];
        for (sent, expected) in cases {
            assert_eq!(field(sent.clone()), expected, "{sent}");
        }
        assert_eq!(
            check(&json!({}), &json!({"screen": "people"}))
                .unwrap_err()
                .field,
            "at"
        );
    }

    #[test]
    fn the_first_screen_and_the_titles_come_from_page_json() {
        assert_eq!(first(&page()).unwrap().screen, "people");
        assert_eq!(first(&json!({})), None);
        assert_eq!(title(&page(), "person"), Some("Person"));
        assert_eq!(title(&page(), "nobody"), None);
    }
}
