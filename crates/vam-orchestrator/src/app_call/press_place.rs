//! The place of a press in an app with screens (full-apps FA-R258, FA-R259, FA-R266): the one
//! that the press asks for, and the one that its answer may name.

use serde_json::Value;
use vam_spec::app_core::CorePart;
use vam_spec::app_place::{self, At};

use super::older_page::{self, Then};
use crate::app_call::CallJob;
use crate::app_manifest::AppManifest;
use crate::app_open::believed;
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
/// when its screen is `shown`. `Err`: the machine names another place than the one asked for, or
/// one for an app without screens (FA-R266).
pub(super) fn answered(
    routes: &Value,
    asked: Option<&At>,
    core: &CorePart,
    shown: bool,
) -> Result<(bool, Option<Value>), ()> {
    let first = app_place::first(routes);
    if core.gone && first.is_some() {
        return Ok((true, None));
    }
    if !shown {
        return Ok((false, None));
    }
    let asked = asked.or(first.as_ref());
    let place = believed(routes, asked, core.at.as_ref())?;
    Ok((false, place.map(|place| place.told)))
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
    use serde_json::json;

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
        let told = answered(&routes, Some(&person), &core(Some(person.clone())), true);
        assert_eq!(told.unwrap().1.unwrap()["title"], "Person");
        // Without `at`, the first screen.
        let first = at(json!({"screen": "people"}));
        let told = answered(&routes, None, &core(Some(first.clone())), true);
        assert_eq!(told.unwrap().1.unwrap()["screen"], "people");
        assert!(answered(&routes, Some(&person), &core(Some(first.clone())), true).is_err());
        assert!(answered(&routes, Some(&person), &core(None), true).is_err());
        assert!(answered(&json!({}), None, &core(Some(first)), true).is_err());
        assert_eq!(
            answered(&json!({}), None, &core(None), true),
            Ok((false, None))
        );
        let gone = CorePart {
            gone: true,
            ..CorePart::default()
        };
        assert_eq!(
            answered(&routes, Some(&person), &gone, false),
            Ok((true, None))
        );
        assert_eq!(answered(&json!({}), None, &gone, false), Ok((false, None)));
    }
}
