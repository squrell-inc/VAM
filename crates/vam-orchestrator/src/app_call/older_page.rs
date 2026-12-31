//! The version that a press names (full-apps FA-R260): the button as the person saw it against
//! the button that would run now, so that one that became stricter is not run.

use serde_json::Value;
use vam_spec::app_manifest::asks_first;

use super::{action_in, core_press, input_for, node_layout, storage_unavailable, CallContext};
use crate::app_call::CallJob;
use crate::app_manifest::{AppManifest, MANIFEST_FILE};
use crate::page_calls::Reply;
use crate::pages::PageRow;
use crate::workflow::SqliteWorkflowStore;

/// What is left of the version that a press names.
pub(super) enum Then {
    /// The page has no version of that number.
    NotAVersion,
    /// The version's file can't be read.
    Unread,
    /// The `page.json` that the version pins; null when it pins none.
    Pinned(Value),
}

/// The named `version` of `page`.
pub(super) fn then(
    store: &SqliteWorkflowStore,
    page: &PageRow,
    version: i64,
) -> Result<Then, Reply> {
    let row = store
        .get_page_version(&page.page_id, version)
        .map_err(|_| storage_unavailable())?;
    let Some(row) = row else {
        return Ok(Then::NotAVersion);
    };
    let read = super::off_the_runtime(|| {
        crate::page_publish::read_app_file(
            &node_layout(),
            &page.space_id,
            &row.manifest_hash,
            MANIFEST_FILE,
        )
    });
    Ok(match read {
        Ok(Some(bytes)) => serde_json::from_slice(&bytes).map_or(Then::Unread, Then::Pinned),
        Ok(None) => Then::Pinned(Value::Null),
        Err(e) => {
            tracing::warn!(page = %page.page_id, version, "an older page.json was not read: {e}");
            Then::Unread
        }
    })
}

/// The rows of FA-R260: whether `action` with `sent` may run as `now` has it, for a person who
/// saw it as `then` had it. `Err` is the refusal.
pub(super) fn check(
    then: &Then,
    now: &AppManifest,
    action: &str,
    sent: &Value,
) -> Result<(), Reply> {
    if matches!(then, Then::NotAVersion) {
        let words = "version is not one of this page";
        return Err(Reply::error(400, "InvalidArgument", "input_invalid", words)
            .with("field", Value::String("version".to_string())));
    }
    action_in(now, action)?;
    let asked = match then {
        Then::Pinned(page_json) => {
            let was = page_json.get("actions").and_then(|all| all.get(action));
            // It was not in that version.
            let Some(was) = was else {
                return Err(Reply::error(
                    404,
                    "NotFound",
                    "action_not_found",
                    format!("the app had no action `{action}` in that version"),
                ));
            };
            asks_first(was)
        }
        // What it did then is not known, so it counts as not asking.
        _ => false,
    };
    if !asked && now.asks_first(action) {
        return Err(core_press::now_asks());
    }
    input_for(now, action, sent).map(drop)
}

/// The refusal of a press that names a version, looked at in the Space's turn, right before the
/// press runs.
pub(super) fn refused(job: &CallJob, ctx: &CallContext) -> Result<(), Reply> {
    match job.version {
        Some(version) if version != ctx.page.current_version => {
            let then = then(&job.store, &ctx.page, version)?;
            check(&then, &ctx.manifest, &job.action, &job.input)
        }
        _ => Ok(()),
    }
}

/// An old app is published without the Space's turn, so a press that names a version is looked
/// at once more after the machine started.
pub(super) async fn published_while_starting(
    job: &CallJob,
    ctx: &mut CallContext,
) -> Result<(), Reply> {
    if job.version.is_none() || vam_spec::small_app::is_small_app(&ctx.page.path) {
        return Ok(());
    }
    let now = job
        .store
        .get_page_any_owner(&ctx.page.page_id)
        .map_err(|_| storage_unavailable())?
        .ok_or_else(crate::page_data::page_not_found)?;
    core_press::published_since(job, ctx, now).await?;
    refused(job, ctx)
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn page(actions: Value) -> Value {
        json!({
            "v": 1, "format": "blocks/1", "page": "page.blocks",
            "handler": { "command": ["python3", "handler.py"], "timeoutSecs": 3 },
            "actions": actions,
            "snapshot": "snapshot.json",
            "schema": { "type": "object" }
        })
    }

    /// FA-R260: each row. Both kinds of app have the same `actions` in `page.json`.
    #[test]
    fn a_button_that_became_stricter_is_refused() {
        let free = json!({"askFirst": false, "input": {}});
        let ask = json!({"askFirst": true, "input": {}});
        let cost =
            json!({"askFirst": false, "input": {"cost": {"type": "integer", "required": true}}});
        let now = |button: &Value| {
            crate::app_manifest::validate(&page(json!({ "add": button }))).unwrap()
        };
        let was = |button: &Value| Then::Pinned(page(json!({ "add": button })));
        let got = |then: Then, now: AppManifest| {
            check(&then, &now, "add", &json!({})).map_err(|r| {
                let field = r.body["field"].as_str().unwrap_or_default().to_string();
                (r.http_status, r.error_code().unwrap().to_string(), field)
            })
        };
        let refusal =
            |status, code: &str, field: &str| Err((status, code.to_string(), field.to_string()));
        let now_asks = refusal(400, "input_invalid", "");
        let gone = refusal(404, "action_not_found", "");

        assert_eq!(got(was(&free), now(&ask)), now_asks);
        // A mark that is not there asks.
        assert_eq!(got(was(&free), now(&json!({"input": {}}))), now_asks);
        assert_eq!(got(was(&ask), now(&ask)), Ok(()));
        assert_eq!(got(was(&ask), now(&free)), Ok(()));
        assert_eq!(got(was(&free), now(&free)), Ok(()));
        assert_eq!(
            got(Then::Pinned(page(json!({ "other": free }))), now(&free)),
            gone
        );
        assert_eq!(got(Then::Pinned(Value::Null), now(&free)), gone);
        let other = crate::app_manifest::validate(&page(json!({ "other": free }))).unwrap();
        assert_eq!(got(was(&free), other), gone);
        assert_eq!(
            got(was(&free), now(&cost)),
            refusal(400, "input_invalid", "cost")
        );
        assert_eq!(
            got(Then::NotAVersion, now(&free)),
            refusal(400, "input_invalid", "version")
        );
        assert_eq!(got(Then::Unread, now(&ask)), now_asks);
        assert_eq!(got(Then::Unread, now(&free)), Ok(()));
    }
}
