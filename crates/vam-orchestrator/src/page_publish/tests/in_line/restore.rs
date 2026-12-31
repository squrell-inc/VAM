//! Going back a version of a shared app and its list of versions (team-apps TA-R146 to TA-R150).

use serde_json::json;
use vam_core::{CidAllocator, MockVmm};

use super::app_place::{move_out, moved_page};
use super::presses::pressing;
use super::*;
use crate::manager::SessionManager;
use crate::page_calls::Reply;
use crate::page_restore::{self, RestoreJob};
use crate::page_share::{Audience, Level};

/// The app with two versions, the second with another screen, in its own place; ann may change
/// it and bob may use it.
async fn shared() -> (World, String) {
    let mut world = pressing().await;
    let second = SCREEN.replace("\"None\"", "\"Nothing yet\"");
    world.write_small(SNACKS, TABLES);
    world
        .chat
        .write(&format!("apps/{SNACKS}/app.blocks"), second.as_bytes());
    world.publish(SNACKS).await.unwrap();
    let id = world.page(SNACKS).page_id;
    move_out(&world);
    let store = &world.chat.node.store;
    let role = crate::users::UserRole::Publisher;
    for who in ["ann", "bob"] {
        store.create_user_with_role(who, who, role).unwrap();
    }
    let audience = Audience {
        audience: "users".into(),
        org_level: None,
        people: vec![
            ("ann".into(), Some(Level::Change)),
            ("bob".into(), Some(Level::Use)),
        ],
    };
    let owner = moved_page(&world, &id).owner_user_id;
    assert!(store.save_page_audience(&owner, &id, &audience).unwrap());
    (world, id)
}

async fn back(
    world: &World,
    id: &str,
    who: &str,
    key: &str,
    version: i64,
    newest: Option<i64>,
) -> Reply {
    let factory: crate::VmmFactory = Arc::new(|_, _| Box::new(MockVmm::new()));
    let store = world.chat.node.store.clone();
    // The app's machine is there, so nothing asks for a new one.
    let manager = SessionManager::new(store.clone(), Arc::new(CidAllocator::default()), factory).0;
    page_restore::go_back(RestoreJob {
        store,
        manager,
        page_id: id.into(),
        caller: who.into(),
        key: Some(key.into()),
        version,
        newest,
    })
    .await
}

fn said(reply: &Reply) -> (u16, &str) {
    (reply.http_status, reply.error_code().unwrap_or_default())
}

#[tokio::test]
async fn an_editor_goes_back_once_for_each_key() {
    let (world, id) = shared().await;
    world.asked();
    let first = back(&world, &id, "ann", "r1", 1, Some(2)).await;
    assert_eq!(
        first.body,
        json!({"version": 3, "madeFrom": 1}),
        "{first:?}"
    );
    assert_eq!(world.asked(), ["check", "look", "prepare"]);
    let again = back(&world, &id, "ann", "r1", 1, Some(2)).await;
    assert_eq!(again.body, first.body);
    let other = back(&world, &id, "ann", "r1", 2, None).await;
    assert_eq!(said(&other), (409, "idempotency_conflict"));
    let store = &world.chat.node.store;
    let version = store.get_page_version(&id, 3).unwrap().unwrap();
    assert_eq!(version.published_by.as_deref(), Some("ann"));
    assert_eq!(version.made_from, Some(1));
    assert_eq!(
        (version.run_id.as_str(), version.call_id.as_str()),
        ("", "")
    );
    assert_eq!(moved_page(&world, &id).current_version, 3);
    assert_eq!(store.newest_call_state(&id, None).unwrap(), None);
}

#[tokio::test]
async fn each_thing_that_stops_a_going_back_stores_nothing() {
    let (world, id) = shared().await;
    for (who, version, newest, want) in [
        ("bob", 1, None, (403, "level_too_low")),
        ("mallory", 1, None, (404, "page_not_found")),
        ("ann", 9, None, (404, "version_not_found")),
        ("ann", 2, None, (400, "input_invalid")),
        ("ann", 1, Some(1), (409, "version_changed")),
    ] {
        let reply = back(
            &world,
            &id,
            who,
            &format!("{who}{version}"),
            version,
            newest,
        )
        .await;
        assert_eq!(said(&reply), want, "{who} {version}");
    }
    assert_eq!(moved_page(&world, &id).current_version, 2);
}

#[tokio::test]
async fn a_version_that_does_not_fit_and_a_machine_that_gives_no_look_change_nothing() {
    let (world, id) = shared().await;
    let fault = json!({"file": "queries.sql", "line": 2, "wrong": "no such column: note",
        "fix": "x"});
    world.set(|machine| {
        machine.look = Some(says(code::APP_FAULTS, json!({"faults": [fault]})));
    });
    let reply = back(&world, &id, "ann", "r1", 1, None).await;
    assert_eq!(said(&reply), (409, "does_not_fit"), "{reply:?}");
    let message = reply.body["appMessage"].as_str().unwrap();
    assert!(
        message.contains("queries.sql") && message.contains("note"),
        "{message}"
    );

    world.set(|machine| (machine.look, machine.silent_look) = (None, true));
    let reply = back(&world, &id, "ann", "r2", 1, None).await;
    assert_eq!(said(&reply), (503, "machine_unavailable"), "{reply:?}");
    assert_eq!(moved_page(&world, &id).current_version, 2);
    // "Try later" frees the key.
    world.set(|machine| machine.silent_look = false);
    let reply = back(&world, &id, "ann", "r2", 1, None).await;
    assert_eq!(said(&reply), (200, ""), "{reply:?}");
}

/// The versions as `who` reads them over the route.
async fn versions(world: &World, id: &str, who: &str) -> (u16, Value) {
    use tower::ServiceExt;
    let state = crate::api::decide::tests::app(world.chat.node.store.clone());
    let record = crate::keys::ApiKeyRecord {
        key_id: "key".into(),
        owner_user_id: who.into(),
        scopes: crate::keys::default_scopes_for_role(crate::users::UserRole::Publisher),
        ..Default::default()
    };
    let auth = crate::api::auth::AuthContext {
        key: crate::keys::AuthenticatedKey {
            record,
            source: crate::keys::AuthSource::ApiKey,
            role: crate::users::UserRole::Publisher,
        },
    };
    let request = axum::http::Request::builder()
        .uri(format!("/v1/pages/{id}/versions"))
        .extension(auth)
        .body(axum::body::Body::empty())
        .unwrap();
    let routes = crate::api::pages::routes().with_state(state);
    let response = routes.oneshot(request).await.unwrap();
    let status = response.status().as_u16();
    let body = axum::body::to_bytes(response.into_body(), 1 << 20)
        .await
        .unwrap();
    (status, serde_json::from_slice(&body).unwrap_or_default())
}

#[tokio::test]
async fn who_may_change_reads_the_versions_without_the_runs() {
    let (world, id) = shared().await;
    back(&world, &id, "ann", "r1", 1, None).await;
    let owner = moved_page(&world, &id).owner_user_id;
    let (status, body) = versions(&world, &id, &owner).await;
    assert_eq!(status, 200);
    assert!(body["versions"][1]["runId"].is_string(), "{body}");
    let (status, body) = versions(&world, &id, "ann").await;
    assert_eq!(status, 200);
    let newest = &body["versions"][0];
    assert_eq!(newest["madeFrom"], 1, "{body}");
    assert_eq!(newest["publishedBy"]["userId"], "ann");
    assert_eq!(newest["publishedBy"]["displayName"], "ann");
    assert!(body["versions"][1].get("runId").is_none(), "{body}");
    assert_eq!(versions(&world, &id, "bob").await.0, 404);
    assert_eq!(versions(&world, &id, "mallory").await.0, 404);
}
