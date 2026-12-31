use serde_json::{json, Value};

use crate::page_share::{Audience, Level, Named};
use crate::pages::NewVersion;
use crate::users::UserRole;
use crate::workflow::SqliteWorkflowStore;

fn page(store: &SqliteWorkflowStore, kind: &str) -> String {
    store
        .publish_page_version(&NewVersion {
            owner_user_id: "ada",
            space_id: "sp_work",
            path: "apps/snacks/app.blocks",
            kind,
            title: "Snacks",
            size: None,
            refresh_note: None,
            agent_urn: "urn:vam:agent:x",
            agent_version: "1.0.0",
            thread_id: "th_1",
            manifest_hash: "h1",
            source_manifest: None,
            run_id: "run-1",
            call_id: "c1",
            bytes_total: 1,
            asset_count: 0,
            clean_report: "[]",
            published_by: Some("ada"),
            made_from: None,
        })
        .unwrap()
        .page_id
}

fn store() -> SqliteWorkflowStore {
    let store = SqliteWorkflowStore::in_memory().unwrap();
    for user in ["ada", "bob", "cy"] {
        store
            .create_user_with_role(user, user, UserRole::Member)
            .unwrap();
    }
    store
}

fn people(list: &[(&str, Level, bool)]) -> Audience {
    Audience {
        audience: "users".into(),
        org_level: None,
        people: list
            .iter()
            .map(|(user, level, approver)| Named {
                user_id: (*user).into(),
                level: Some(*level),
                approver: *approver,
            })
            .collect(),
    }
}

/// The events of a page, oldest first: kind, who and detail.
fn events(store: &SqliteWorkflowStore, page: &str) -> Vec<(String, String, Value)> {
    let conn = store.pages_conn().unwrap();
    let mut stmt = conn
        .prepare("SELECT kind, user_id, detail FROM app_events WHERE page_id = ?1 ORDER BY id")
        .unwrap();
    let rows = stmt
        .query_map([page], |r| {
            let detail: String = r.get(2)?;
            Ok((r.get(0)?, r.get(1)?, serde_json::from_str(&detail).unwrap()))
        })
        .unwrap();
    rows.map(Result::unwrap).collect()
}

#[test]
fn a_save_writes_what_it_changed() {
    let store = store();
    let app = page(&store, "app");
    let first = people(&[("bob", Level::Look, false)]);
    assert!(store.save_page_audience("ada", &app, &first).unwrap());
    let written = events(&store, &app);
    assert_eq!(written.len(), 2, "{written:?}");
    assert_eq!(written[0].0, "shared");
    assert_eq!(written[0].1, "ada");
    assert_eq!(written[0].2["from"]["audience"], "owner");
    assert_eq!(written[0].2["to"]["audience"], "users");
    assert_eq!(written[1].0, "level");
    assert_eq!(written[1].2["about"], "bob");
    assert_eq!(written[1].2["from"], Value::Null);
    assert_eq!(written[1].2["to"], "look");

    // The same again, and a save that isn't the owner's, write nothing.
    assert!(store.save_page_audience("ada", &app, &first).unwrap());
    assert!(!store
        .save_page_audience("cy", &app, &people(&[("cy", Level::Use, false)]))
        .unwrap());
    assert_eq!(events(&store, &app).len(), 2);

    // Only the pick changes, and a person goes.
    let next = people(&[("bob", Level::Use, true), ("cy", Level::Use, false)]);
    store.save_page_audience("ada", &app, &next).unwrap();
    let last = people(&[("bob", Level::Use, false)]);
    store.save_page_audience("ada", &app, &last).unwrap();
    let written = events(&store, &app);
    let pick = &written[written.len() - 2..];
    assert_eq!(
        pick[0].2,
        json!({ "about": "bob", "from": "use", "to": "use",
            "approverFrom": true, "approverTo": false })
    );
    assert_eq!(pick[1].2["about"], "cy");
    assert_eq!(pick[1].2["to"], Value::Null);
}

#[test]
fn a_document_has_none_and_a_deleted_app_keeps_none() {
    let store = store();
    let doc = page(&store, "document");
    let bob = Audience::without_levels("users", &["bob".to_string()]);
    store.save_page_audience("ada", &doc, &bob).unwrap();
    assert!(events(&store, &doc).is_empty());

    let store = self::store();
    let app = page(&store, "app");
    store
        .save_page_audience("ada", &app, &people(&[("bob", Level::Use, false)]))
        .unwrap();
    store.delete_page("ada", &app).unwrap();
    assert!(events(&store, &app).is_empty());
}
