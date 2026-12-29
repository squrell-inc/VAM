//! The rules and words of an app made of files that both ends need (full-apps FA-R30, FA-R44):
//! which page is one, the command that starts its core, and what a saved press says when its
//! screen could not be updated.

use serde_json::{Map, Value};

use crate::app_core::{CorePart, Place, LATE, TOO_MUCH};

/// The `handler.command` of such an app. No file on the path has this name, so an old runtime
/// can't start it by chance (FA-R33).
pub const COMMAND: &str = "vam:app";

/// The name of the app whose page is at `page_path`: `Some("todo")` for `apps/todo/app.blocks`,
/// and nothing for any other path (FA-R30).
pub fn app_name(page_path: &str) -> Option<&str> {
    let name = page_path
        .strip_prefix("apps/")?
        .strip_suffix("/app.blocks")?;
    let plain = |b: u8| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-' || b == b'_';
    ((1..=64).contains(&name.len()) && name.bytes().all(plain)).then_some(name)
}

/// Whether the page at `page_path` is an app made of files. Every reader asks this and nothing
/// compares the text of a path itself.
pub fn is_small_app(page_path: &str) -> bool {
    app_name(page_path).is_some()
}

/// The data of a page as it is kept and drawn: `state` by question. `more` names the questions
/// that have more rows; they are not kept yet.
pub fn page_data(state: Map<String, Value>, _more: &[String]) -> Value {
    Value::Object(state)
}

/// Why a saved press has no data (FA-R44).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Unseen {
    Failed,
    TookTooLong,
    TooMuchData,
}

/// The question that a saved press without data names, and why it has none. `None` when the
/// answer names no question.
pub fn unseen(core: &CorePart) -> Option<(String, Unseen)> {
    core.faults.iter().find_map(|fault| {
        let Some(Place::Question(name)) = &fault.place else {
            return None;
        };
        let why = match fault.wrong.as_str() {
            LATE => Unseen::TookTooLong,
            TOO_MUCH => Unseen::TooMuchData,
            _ => Unseen::Failed,
        };
        Some((name.clone(), why))
    })
}

/// The message of a press that is saved but can't show its screen. It begins with "Saved", so
/// that nobody presses twice.
pub fn saved_but(question: &str, why: Unseen) -> String {
    let why = match why {
        Unseen::Failed => "failed",
        Unseen::TookTooLong => "took too long",
        Unseen::TooMuchData => "gives too much data",
    };
    format!("Saved, but the screen could not be updated: {question} {why}")
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::app_core::Fault;

    #[test]
    fn only_apps_name_app_blocks_is_an_app_made_of_files() {
        let longest = "a".repeat(64);
        for name in ["todo", "a", "my-list_2", longest.as_str()] {
            let path = format!("apps/{name}/app.blocks");
            assert_eq!(app_name(&path), Some(name));
            assert!(is_small_app(&path));
        }
        let too_long = format!("apps/{}/app.blocks", "a".repeat(65));
        for path in [
            too_long.as_str(),
            "apps//app.blocks",
            "apps/Todo/app.blocks",
            "apps/to do/app.blocks",
            "apps/é/app.blocks",
            "apps/../app.blocks",
            "apps/a/b/app.blocks",
            "apps/todo/page.json",
            "apps/todo/page.blocks",
            "apps/todo/app.blocks/",
            "apps/todo/App.blocks",
            "./apps/todo/app.blocks",
            "/apps/todo/app.blocks",
            "x/apps/todo/app.blocks",
            "todo/app.blocks",
            "app.blocks",
        ] {
            assert!(!is_small_app(path), "{path}");
        }
    }

    #[test]
    fn page_data_is_the_state_as_it_is() {
        let state = json!({"todos": [{"id": 1}], "total": null});
        let Value::Object(map) = state.clone() else {
            unreachable!()
        };
        assert_eq!(page_data(map, &["todos".into()]), state);
    }

    fn core(place: Option<Place>, wrong: &str) -> CorePart {
        CorePart {
            faults: vec![Fault {
                file: "queries.sql".into(),
                line: Some(1),
                place,
                wrong: wrong.into(),
                fix: String::new(),
            }],
            ..CorePart::default()
        }
    }

    #[test]
    fn why_a_saved_press_has_no_data_is_read_from_the_fault() {
        let question = || Some(Place::Question("items".into()));
        for (wrong, why) in [
            (LATE, Unseen::TookTooLong),
            (TOO_MUCH, Unseen::TooMuchData),
            ("no such table: todo", Unseen::Failed),
            ("database is locked", Unseen::Failed),
            ("database disk image is malformed", Unseen::Failed),
        ] {
            assert_eq!(
                unseen(&core(question(), wrong)),
                Some(("items".into(), why)),
                "{wrong}"
            );
        }
        assert_eq!(unseen(&CorePart::default()), None);
        assert_eq!(unseen(&core(None, LATE)), None);
        assert_eq!(unseen(&core(Some(Place::Action("add".into())), LATE)), None);
    }

    #[test]
    fn each_message_of_a_saved_press_says_that_it_is_saved() {
        for (why, words) in [
            (Unseen::Failed, "failed"),
            (Unseen::TookTooLong, "took too long"),
            (Unseen::TooMuchData, "gives too much data"),
        ] {
            assert_eq!(
                saved_but("items", why),
                format!("Saved, but the screen could not be updated: items {words}")
            );
        }
    }
}
