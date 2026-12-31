//! `look.json` (full-apps FA-R346): the one thing an app says of its colour. For example
//! `{"colour": "teal"}`.

use serde_json::Value;

use super::fault::{Bad, Faults};
use crate::accents::{accent_fix, accent_names, is_accent};

/// The name of the file.
pub(super) const LOOK: &str = "look.json";
const COLOUR: &str = "colour";

/// The colour that the file names, or none with a fault.
pub(super) fn read(source: &str, faults: &mut Faults) -> Option<String> {
    match colour(source) {
        Ok(name) => Some(name),
        Err((line, bad)) => {
            faults.push(bad.at(LOOK, line, None));
            None
        }
    }
}

fn colour(source: &str) -> Result<String, (Option<u32>, Bad)> {
    let example = || format!("Write {{\"{COLOUR}\": \"teal\"}}.");
    let value: Value = serde_json::from_str(source).map_err(|e| {
        let line = u32::try_from(e.line()).ok();
        (line, Bad::new("the file is not JSON", example()))
    })?;
    let fields = value
        .as_object()
        .ok_or_else(|| (None, Bad::new("the file is no JSON object", example())))?;
    if let Some(key) = fields.keys().find(|key| *key != COLOUR) {
        let bad = Bad::new(
            format!("`{key}` is not a key of this file"),
            format!("Only `{COLOUR}` is read. Remove `{key}`."),
        );
        return Err((None, bad));
    }
    let Some(name) = fields.get(COLOUR).and_then(Value::as_str) else {
        let fix = format!("Name one of {}.", accent_names().join(", "));
        return Err((None, Bad::new("no colour is named", fix)));
    };
    if !is_accent(name) {
        let bad = Bad::new(format!("`{name}` is no colour of apps"), accent_fix(name));
        return Err((None, bad));
    }
    Ok(name.to_string())
}

#[cfg(test)]
mod tests {
    use super::super::{is_app_file, read, Files};

    fn files(look: &str) -> Files {
        [
            ("app.blocks", "root = Page(\"T\", [])"),
            ("queries.sql", "-- name: items :many\nselect id from t;"),
            (
                "actions.sql",
                "-- name: add :free\ninsert into t default values;",
            ),
            ("tables.sql", "create table t (id integer primary key);"),
            ("look.json", look),
        ]
        .into_iter()
        .map(|(name, text)| (name.to_string(), text.to_string()))
        .collect()
    }

    #[test]
    fn look_json_names_one_colour() {
        assert!(is_app_file("look.json"));
        let app = read(&files(r#"{"colour": "teal"}"#)).unwrap();
        assert_eq!(app.colour.as_deref(), Some("teal"));
    }

    #[test]
    fn a_wrong_look_json_is_one_fault() {
        for (look, wrong, fix) in [
            (
                r#"{"colour": "Teal"}"#,
                "`Teal` is no colour",
                "Did you mean teal?",
            ),
            (
                r#"{"colour": "turquoise"}"#,
                "`turquoise` is no colour",
                "Use one of",
            ),
            ("{}", "no colour is named", "Name one of"),
            (r#"{"colour": 3}"#, "no colour is named", "Name one of"),
            (
                r#"{"colour": "teal", "font": "x"}"#,
                "`font` is not a key",
                "Remove `font`",
            ),
            (r#"["teal"]"#, "no JSON object", "Write"),
            ("colour: teal", "not JSON", "Write"),
        ] {
            let faults = read(&files(look)).unwrap_err();
            assert_eq!(faults.len(), 1, "{look}: {faults:?}");
            assert_eq!(faults[0].file, "look.json");
            assert!(faults[0].wrong.contains(wrong), "{look}: {faults:?}");
            assert!(faults[0].fix.contains(fix), "{look}: {faults:?}");
        }
    }
}
