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

/// Whether the button for `action` has a `confirm` on the published page and had none in
/// `version`. A page of then that can't be read had none.
fn began_to_confirm(
    store: &SqliteWorkflowStore,
    ctx: &CallContext,
    version: i64,
    then: &Then,
    action: &str,
) -> Result<bool, Reply> {
    let confirms = |version: i64, page_json: &Value| -> Result<bool, Reply> {
        let row = store
            .get_page_version(&ctx.page.page_id, version)
            .map_err(|_| storage_unavailable())?
            .ok_or_else(storage_unavailable)?;
        let Some(file) = page_json.get("page").and_then(Value::as_str) else {
            return Ok(false);
        };
        super::off_the_runtime(|| {
            let layout = node_layout();
            let space = &ctx.page.space_id;
            let read = crate::page_publish::read_app_file(&layout, space, &row.manifest_hash, file);
            let bytes = read.map_err(|e| {
                tracing::warn!(page = %ctx.page.page_id, version, "a page was not read: {e}");
                storage_unavailable()
            })?;
            let program = String::from_utf8(bytes.unwrap_or_default()).unwrap_or_default();
            let asked = vam_spec::blocks::confirming_actions(&program, page_json);
            Ok(asked.iter().any(|name| name == action))
        })
    };
    if !confirms(ctx.page.current_version, &ctx.manifest.value)? {
        return Ok(false);
    }
    Ok(match then {
        Then::Pinned(page_json) => !confirms(version, page_json).unwrap_or(false),
        _ => true,
    })
}

/// The refusal of a press that names a version, looked at in the Space's turn, right before the
/// press runs.
pub(super) fn refused(job: &CallJob, ctx: &CallContext) -> Result<(), Reply> {
    match job.version {
        Some(version) if version != ctx.page.current_version => {
            let then = then(&job.store, &ctx.page, version)?;
            check(&then, &ctx.manifest, &job.action, &job.input)?;
            // An app made of files asks by its mark alone, which `check` has looked at.
            if !vam_spec::small_app::is_small_app(&ctx.page.path)
                && began_to_confirm(&job.store, ctx, version, &then, &job.action)?
            {
                return Err(core_press::now_asks());
            }
            Ok(())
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

    /// FA-R260: an old app's button that got a `confirm`, with the same marks in both versions.
    #[tokio::test]
    async fn a_button_that_got_a_confirm_is_refused() {
        use crate::data_sets::test_node::Node;

        let node = Node::new();
        super::super::test_layout::set(Some(node.wm.layout().clone()));
        let page_json = page(json!({ "add": { "input": {} } })).to_string();
        let publish = |button: &str| {
            let files = [
                ("page.json".to_string(), page_json.clone().into_bytes()),
                ("page.blocks".to_string(), button.as_bytes().to_vec()),
            ];
            let layout = node.wm.layout();
            let stored = crate::page_publish::store_files(layout, "sp", &files, 1).unwrap();
            let version = crate::pages::NewVersion {
                owner_user_id: "u",
                space_id: "sp",
                path: "apps/c/page.json",
                kind: "app",
                title: "c",
                size: None,
                refresh_note: None,
                agent_urn: "urn:vam:agent:test",
                agent_version: "1.0.0",
                thread_id: "",
                manifest_hash: &stored.manifest_hash,
                source_manifest: None,
                run_id: "run-1",
                call_id: "",
                bytes_total: stored.bytes_total,
                asset_count: stored.asset_count,
                clean_report: "[]",
                published_by: None,
                made_from: None,
            };
            node.store.publish_page_version(&version).unwrap().page_id
        };
        let plain = "root = Page([go])\ngo = Button(\"Add\", \"add\")";
        let asking = "root = Page([go])\ngo = Button(\"Add\", \"add\", confirm: \"Sure?\")";
        let id = publish(plain);
        publish(asking);
        publish(&format!("{asking}\n"));
        let (manager, _commands) = crate::manager::SessionManager::new(
            node.store.clone(),
            std::sync::Arc::new(vam_core::CidAllocator::default()),
            std::sync::Arc::new(|_, _| Box::new(vam_core::MockVmm::new())),
        );
        let row = node.store.get_page_any_owner(&id).unwrap().unwrap();
        let manifest = super::super::pinned_manifest(&node.store, &row)
            .await
            .unwrap();
        let ctx = CallContext {
            call_id: "pc_1".into(),
            page: row.clone(),
            space_id: "sp".into(),
            owner: "u".into(),
            caller: "u".into(),
            agent: Default::default(),
            manifest,
            action: "add".into(),
            input: Default::default(),
            at: None,
            by: vam_spec::app_press::PressedBy::Person { name: "u".into() },
            started: std::time::Instant::now(),
        };
        let pressed = |version| {
            let job = CallJob {
                store: node.store.clone(),
                manager: manager.clone(),
                page: row.clone(),
                caller: "u".into(),
                key: None,
                action: "add".into(),
                input: json!({}),
                at: None,
                version,
            };
            refused(&job, &ctx).map_err(|r| r.http_status)
        };
        assert_eq!(pressed(Some(1)), Err(400));
        // That version asked too, and a press that names none is as before.
        assert_eq!(pressed(Some(2)), Ok(()));
        assert_eq!(pressed(None), Ok(()));
    }
}
