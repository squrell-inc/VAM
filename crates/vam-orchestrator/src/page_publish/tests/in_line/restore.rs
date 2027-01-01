//! Going back a version of a shared app and its list of versions (team-apps TA-R146 to TA-R150).

use serde_json::json;
use vam_core::{CidAllocator, MockVmm};

use super::app_place::{move_out, moved_page, sql};
use super::presses::pressing;
use super::*;
use crate::app_events::Happened;
use crate::app_queue::{queues, Turn};
use crate::manager::SessionManager;
use crate::page_calls::{input_hash, NewCall, Reply, KIND_VERSION_RESTORE};
use crate::page_restore::{self, RestoreJob};
use crate::page_share::{Audience, Level, Named};
use crate::pages::NewVersion;

/// The app with two versions, the second with another screen, in its own place; ann may change
/// it and bob may use it.
async fn shared() -> (World, String) {
    shared_with(&[ACTIONS]).await
}

/// [`shared`], with a version for each of these buttons after the first one.
async fn shared_with(versions: &[&str]) -> (World, String) {
    let mut world = pressing().await;
    let screen = SCREEN.replace("\"None\"", "\"Nothing yet\"");
    for actions in versions {
        world.write_small(SNACKS, TABLES);
        let files = [("actions.sql", *actions), ("app.blocks", screen.as_str())];
        for (file, text) in files {
            let path = format!("apps/{SNACKS}/{file}");
            world.chat.write(&path, text.as_bytes());
        }
        world.publish(SNACKS).await.unwrap();
    }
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
            ("ann".to_string(), Some(Level::Change)).into(),
            ("bob".to_string(), Some(Level::Use)).into(),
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
    // The owner's activity list tells it as a going back, once (TA-R187).
    let activity = store.app_activity(&id, None, 50).unwrap();
    let back: Vec<_> = activity
        .iter()
        .filter_map(|(_, happened)| match happened {
            Happened::Published {
                user_id,
                made_from,
                went_back: true,
                ..
            } => Some((user_id.as_str(), *made_from)),
            Happened::Press { .. } => panic!("a going back is no press"),
            _ => None,
        })
        .collect();
    assert_eq!(back, [("ann", Some(1))]);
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

#[tokio::test]
async fn only_the_owner_goes_back_past_a_button_for_approvers() {
    let marked = |mark: &str| {
        format!(
            "{ACTIONS}\n-- name: approve (id: integer) {mark} \"Approved\"\n\
             update snack set title = title where id = :id;\n"
        )
    };
    let (free, only) = (marked(":free"), marked(":approvers"));
    // Version 3 marked a button that version 2 had free, and that version 1 had not at all.
    let (world, id) = shared_with(&[&free, &only]).await;
    let owner = moved_page(&world, &id).owner_user_id;
    for version in [1, 2] {
        let key = format!("r{version}");
        let reply = back(&world, &id, "ann", &key, version, Some(3)).await;
        assert_eq!(said(&reply), (403, "owner_only"), "{reply:?}");
        let words = "only the owner can change who may press this: approve";
        assert_eq!(reply.body["message"], words);
    }
    assert_eq!(moved_page(&world, &id).current_version, 3);
    let reply = back(&world, &id, &owner, "o1", 2, Some(3)).await;
    assert_eq!(said(&reply), (200, ""), "{reply:?}");
    // Back to the mark: nothing is opened, so an editor may.
    let reply = back(&world, &id, "ann", "r3", 3, Some(4)).await;
    assert_eq!(said(&reply), (200, ""), "{reply:?}");

    // The commit asks who the owner is too.
    let page = moved_page(&world, &id);
    let store = &world.chat.node.store;
    let newest = store.get_page_version(&id, 5).unwrap().unwrap();
    let version = NewVersion {
        owner_user_id: &owner,
        space_id: &page.space_id,
        path: &page.path,
        kind: "app",
        title: &page.title,
        size: None,
        refresh_note: None,
        agent_urn: "",
        agent_version: "",
        thread_id: "",
        manifest_hash: &newest.manifest_hash,
        source_manifest: None,
        run_id: "",
        call_id: "",
        bytes_total: 0,
        asset_count: 0,
        clean_report: "[]",
        published_by: Some("ann"),
        made_from: Some(1),
    };
    let commit = |opens_buttons| {
        let answer = |new| Reply::ok(json!({ "version": new }));
        store
            .publish_restored_version(&version, &id, 5, opens_buttons, "none", answer)
            .unwrap()
    };
    assert!(commit(true).is_none());
    assert_eq!(moved_page(&world, &id).current_version, 5);
    assert!(commit(false).is_some());
}

/// Gives `who` this level, or no access.
fn give(world: &World, id: &str, who: &str, level: Option<Level>) {
    let people = [("ann", Some(Level::Change)), ("bob", Some(Level::Use))]
        .into_iter()
        .map(|(name, had)| (name.to_string(), if name == who { level } else { had }))
        .filter(|(_, level)| level.is_some())
        .map(Named::from)
        .collect();
    let audience = Audience {
        audience: "users".into(),
        org_level: None,
        people,
    };
    let owner = moved_page(world, id).owner_user_id;
    let store = &world.chat.node.store;
    assert!(store.save_page_audience(&owner, id, &audience).unwrap());
}

/// The app's line, held by somebody else.
async fn first_in_line(place: &str) -> Turn {
    let now = tokio::time::Instant::now();
    queues()
        .place_turn(place, Some("first"), now)
        .await
        .unwrap()
}

async fn until_waiting(place: &str, count: usize) {
    while queues().waiting(place) < count {
        tokio::time::sleep(std::time::Duration::from_millis(5)).await;
    }
}

/// What a publish that is first in the line stores: one more version.
fn published_meanwhile(world: &World, id: &str) {
    sql(
        world,
        &format!(
            "CREATE TEMP TABLE next AS SELECT * FROM page_versions \
             WHERE page_id = '{id}' AND version = 2;
             UPDATE next SET version = 3;
             INSERT INTO page_versions SELECT * FROM next;
             DROP TABLE next;
             UPDATE pages SET current_version = 3 WHERE page_id = '{id}';"
        ),
    );
}

#[tokio::test]
async fn another_persons_key_is_not_theirs() {
    let (world, id) = shared().await;
    back(&world, &id, "ann", "r1", 1, Some(2)).await;
    let owner = moved_page(&world, &id).owner_user_id;
    // The same key and input of another person is a request of its own, not ann's answer.
    let reply = back(&world, &id, &owner, "r1", 1, Some(2)).await;
    assert_eq!(said(&reply), (409, "version_changed"), "{reply:?}");
}

#[tokio::test]
async fn a_level_that_ended_gets_no_answer_and_frees_the_key() {
    let (world, id) = shared().await;
    let place = moved_page(&world, &id).space_id;
    for (key, level, want) in [
        ("r1", Some(Level::Use), (403, "level_too_low")),
        ("r2", None, (404, "page_not_found")),
    ] {
        let turn = first_in_line(&place).await;
        let ends = async {
            until_waiting(&place, 1).await;
            give(&world, &id, "ann", level);
            drop(turn);
        };
        let (reply, ()) = tokio::join!(back(&world, &id, "ann", key, 1, None), ends);
        assert_eq!(said(&reply), want, "{reply:?}");
        give(&world, &id, "ann", Some(Level::Change));
        let reply = back(&world, &id, "ann", key, 1, None).await;
        assert_eq!(said(&reply), (200, ""), "{reply:?}");
        // The first answer is not given to who may no longer change the app.
        give(&world, &id, "ann", level);
        let reply = back(&world, &id, "ann", key, 1, None).await;
        assert_eq!(said(&reply), want, "{reply:?}");
        give(&world, &id, "ann", Some(Level::Change));
    }
}

#[tokio::test]
async fn a_request_that_a_stop_cut_off_runs_again() {
    let (world, id) = shared().await;
    let store = &world.chat.node.store;
    let page = moved_page(&world, &id);
    let (hash, bytes) = input_hash(KIND_VERSION_RESTORE, &json!({"version": 1, "newest": 2}));
    let row = NewCall {
        page_id: &id,
        version: 1,
        space_id: &page.space_id,
        user_id: "ann",
        action: KIND_VERSION_RESTORE,
        key: Some("r1"),
        input_sha256: &hash,
        input_bytes: bytes,
        agent_run: None,
    };
    store
        .begin_call_of_kind(KIND_VERSION_RESTORE, &row, None)
        .unwrap();
    assert_eq!(store.fail_running_app_calls(9).unwrap(), 1);
    let reply = back(&world, &id, "ann", "r1", 1, Some(2)).await;
    assert_eq!(
        reply.body,
        json!({"version": 3, "madeFrom": 1}),
        "{reply:?}"
    );
}

#[tokio::test]
async fn a_going_back_behind_a_publish_obeys_newest() {
    for (newest, want) in [(Some(2), (409, "version_changed")), (None, (200, ""))] {
        let (world, id) = shared().await;
        let place = moved_page(&world, &id).space_id;
        let turn = first_in_line(&place).await;
        let publish = async {
            until_waiting(&place, 1).await;
            published_meanwhile(&world, &id);
            drop(turn);
        };
        let (reply, ()) = tokio::join!(back(&world, &id, "ann", "r1", 1, newest), publish);
        assert_eq!(said(&reply), want, "{reply:?}");
        let now = moved_page(&world, &id).current_version;
        assert_eq!(now, if newest.is_some() { 3 } else { 4 });
    }
}

/// The publish that comes second asks for the newest version at its turn and finds another than
/// its copy's. Its refusal is in `use_app/tests/publish_there.rs`.
#[tokio::test]
async fn a_publish_behind_a_going_back_finds_a_newer_version() {
    for newest in [Some(2), None] {
        let (world, id) = shared().await;
        let place = moved_page(&world, &id).space_id;
        let turn = first_in_line(&place).await;
        let publish = async {
            until_waiting(&place, 1).await;
            let now = tokio::time::Instant::now();
            let second = queues().place_turn(&place, Some("second"), now);
            let release = async {
                until_waiting(&place, 2).await;
                drop(turn);
            };
            let (turn, ()) = tokio::join!(second, release);
            let _turn = turn.unwrap();
            moved_page(&world, &id).current_version
        };
        let (reply, found) = tokio::join!(back(&world, &id, "ann", "r1", 1, newest), publish);
        assert_eq!(said(&reply), (200, ""), "{reply:?}");
        assert_eq!(found, 3);
    }
}
