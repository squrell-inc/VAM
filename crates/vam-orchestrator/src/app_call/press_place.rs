//! The place of a press in an app with screens (full-apps FA-R258, FA-R259, FA-R266): the one
//! that the press asks for, and the one that its answer may name.

use serde_json::{json, Value};
use vam_spec::app_core::CorePart;
use vam_spec::app_place::{self, At};

use super::older_page::{self, Then};
use crate::app_call::CallJob;
use crate::app_manifest::AppManifest;
use crate::app_open::{believed, told_of};
use crate::page_calls::Reply;
use crate::workflow::SqliteWorkflowStore;

/// The place that `job` asks for, among the screens of the published `manifest`. `None`: the first
/// screen. A place that only the version that the press names still has runs the press, which is
/// then answered with the first screen (FA-R258). `Err` is the 400.
pub(super) fn asked(job: &CallJob, manifest: &AppManifest) -> Result<Option<At>, Reply> {
    let Some(sent) = &job.at else {
        return Ok(None);
    };
    let wrong = match app_place::check(&manifest.value, sent) {
        Ok(at) => return Ok(Some(at)),
        Err(wrong) => wrong,
    };
    let fitted = job.version.is_some_and(|version| {
        matches!(
            older_page::then(&job.store, &job.page, version),
            Ok(Then::Pinned(then)) if app_place::check(&then, sent).is_ok()
        )
    });
    if fitted {
        return Ok(None);
    }
    let words = format!("{} {}", wrong.field, wrong.words);
    Err(Reply::error(400, "InvalidArgument", "input_invalid", words)
        .with("field", Value::String(wrong.field)))
}

/// The place for a press that already passed the gate, now that another version is published:
/// none, and so the first screen, when it does not fit that one.
pub(super) fn fitting(manifest: &AppManifest, sent: Option<&Value>) -> Option<At> {
    app_place::check(&manifest.value, sent?).ok()
}

/// What a saved press says of its place: whether it is gone, and else the `at` of the answer,
/// when its screen is `shown`. `may_move`: the published files say that the action is in
/// JavaScript, so it can call `app.go`. `Err`: the machine names another place than the one asked
/// for and may not, one that the routes don't have, or one for an app without screens (FA-R266).
pub(super) fn answered(
    routes: &Value,
    asked: Option<&At>,
    core: &CorePart,
    shown: bool,
    may_move: bool,
) -> Result<(bool, Option<Value>), ()> {
    let first = app_place::first(routes);
    if core.gone && first.is_some() {
        return Ok((true, None));
    }
    if !shown {
        return Ok((false, None));
    }
    if may_move && core.went {
        return Ok((false, Some(moved(routes, asked, core.at.as_ref())?)));
    }
    let asked = asked.or(first.as_ref());
    let place = believed(routes, asked, core.at.as_ref())?;
    Ok((false, place.map(|place| place.told)))
}

/// The place that `app.go` went to, as the machine names it (FA-R289): any that passes FA-R255
/// for the version that ran. Its `menu` and `back` are worked out here, never taken from the
/// machine: from the place `asked` for, or as in FA-R255 without one.
fn moved(routes: &Value, asked: Option<&At>, told: Option<&At>) -> Result<Value, ()> {
    let told = told.ok_or(())?;
    let sent = json!({"screen": &told.screen, "values": &told.values});
    let mut at = app_place::check(routes, &sent).map_err(|_| ())?;
    if let Some(asked) = asked {
        at.menu.clone_from(&asked.menu);
        at.back = at.screen != asked.screen;
    }
    Ok(told_of(routes, &at))
}

/// Whether `version` of the page of `job` is an app with screens.
pub(crate) fn has_screens(store: &SqliteWorkflowStore, job: &CallJob, version: i64) -> bool {
    let Ok(Some(row)) = store.get_page_version(&job.page.page_id, version) else {
        return false;
    };
    super::read_pinned_manifest(&super::node_layout(), &job.page, &row.manifest_hash)
        .is_ok_and(|manifest| app_place::first(&manifest.value).is_some())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// FA-R266 for a press: another record, a place for an app without screens, a place that is
    /// gone.
    #[test]
    fn a_presses_place_is_believed_only_for_the_one_asked_for() {
        let routes = json!({
            "screens": {
                "people": {"title": "People", "menu": true, "values": {}},
                "person": {"title": "Person", "menu": false, "values": {
                    "id": {"type": "integer", "required": true},
                }},
            },
            "first": "people",
        });
        let at = |sent: Value| app_place::check(&routes, &sent).unwrap();
        let person = at(json!({"screen": "person", "values": {"id": 2}}));
        let core = |at: Option<At>| CorePart {
            at,
            ..CorePart::default()
        };
        let told = answered(
            &routes,
            Some(&person),
            &core(Some(person.clone())),
            true,
            false,
        );
        assert_eq!(told.unwrap().1.unwrap()["title"], "Person");
        // Without `at`, the first screen.
        let first = at(json!({"screen": "people"}));
        let told = answered(&routes, None, &core(Some(first.clone())), true, false);
        assert_eq!(told.unwrap().1.unwrap()["screen"], "people");
        assert!(answered(
            &routes,
            Some(&person),
            &core(Some(first.clone())),
            true,
            false
        )
        .is_err());
        assert!(answered(&routes, Some(&person), &core(None), true, false).is_err());
        assert!(answered(&json!({}), None, &core(Some(first)), true, false).is_err());
        assert_eq!(
            answered(&json!({}), None, &core(None), true, false),
            Ok((false, None))
        );
        let gone = CorePart {
            gone: true,
            ..CorePart::default()
        };
        assert_eq!(
            answered(&routes, Some(&person), &gone, false, false),
            Ok((true, None))
        );
        assert_eq!(
            answered(&json!({}), None, &gone, false, false),
            Ok((false, None))
        );
    }

    /// FA-R289: after `app.go` any place of the routes is believed, only for an action that can
    /// call it and only when the core says that it did.
    #[test]
    fn a_place_of_app_go_is_believed_only_when_it_passes_the_routes() {
        let routes = json!({
            "screens": {
                "people": {"title": "People", "menu": true, "values": {}},
                "person": {"title": "Person", "menu": false, "values": {
                    "id": {"type": "integer", "required": true},
                }},
            },
            "first": "people",
        });
        let at = |screen: &str, values: Value, menu: Option<&str>| At {
            screen: screen.to_string(),
            values: values.as_object().cloned().unwrap(),
            menu: menu.map(String::from),
            back: true,
        };
        let core = |at: Option<At>, went: bool| CorePart {
            at,
            went,
            ..CorePart::default()
        };
        let asked = app_place::check(&routes, &json!({"screen": "people"})).unwrap();
        let person = at("person", json!({"id": 7}), Some("people"));
        let got = |core: &CorePart, may_move| answered(&routes, Some(&asked), core, true, may_move);
        let told = got(&core(Some(person.clone()), true), true).unwrap().1;
        assert_eq!(
            told.unwrap(),
            json!({"screen": "person", "title": "Person", "values": {"id": 7},
                   "menu": "people", "back": true})
        );
        // An action in SQL, or a core that says of no `app.go`.
        assert!(got(&core(Some(person.clone()), true), false).is_err());
        assert!(got(&core(Some(person.clone()), false), true).is_err());
        for wrong in [
            at("nobody", json!({}), None),
            at("person", json!({}), None),
            at("person", json!({"id": "seven"}), None),
            at("person", json!({"id": 7, "extra": 1}), None),
        ] {
            assert!(
                got(&core(Some(wrong.clone()), true), true).is_err(),
                "{wrong:?}"
            );
        }
        assert!(got(&core(None, true), true).is_err());
        // The machine's `menu` and `back` count for nothing.
        let told = |asked: Option<&At>, to: At| {
            let got = answered(&routes, asked, &core(Some(to), true), true, true);
            let told = got.unwrap().1.unwrap();
            (told["menu"].clone(), told["back"].clone())
        };
        let lying = || at("person", json!({"id": 7}), Some("person"));
        assert_eq!(told(Some(&asked), lying()), (json!("people"), json!(true)));
        assert_eq!(told(None, lying()), (Value::Null, json!(false)));
        let people = || at("people", json!({}), None);
        assert_eq!(
            told(Some(&asked), people()),
            (json!("people"), json!(false))
        );
        assert_eq!(told(None, people()), (json!("people"), json!(false)));
        assert!(answered(&json!({}), None, &core(Some(person), true), true, true).is_err());
    }
}
