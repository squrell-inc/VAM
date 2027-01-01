//! Who may press a button for approvers only (team-apps TA-R171), through the routes that a
//! client calls: the server decides by the app's current version, whatever the request leaves out.

use std::sync::Arc;
use std::time::Duration;

use serde_json::{json, Value};
use tower::ServiceExt;

use super::app_place::moved_page;
use super::approvers::{guarded, named, publish_back_to, row_of, share};
use super::levels::{owner, until};
use super::presses::pressing;
use super::*;
use crate::page_share::Level;

/// One request of `who`: the status and the answer.
async fn send(
    world: &World,
    routes: axum::Router<crate::api::AppState>,
    who: &str,
    method: &str,
    uri: String,
    body: Value,
    key: Option<&str>,
) -> (u16, Value) {
    let record = crate::keys::ApiKeyRecord {
        key_id: format!("key-of-{who}"),
        owner_user_id: who.to_string(),
        scopes: vec!["sessions:write".into(), "runs:write".into()],
        ..Default::default()
    };
    let auth = crate::api::auth::AuthContext {
        key: crate::keys::AuthenticatedKey {
            record,
            source: crate::keys::AuthSource::ApiKey,
            role: crate::users::UserRole::Publisher,
        },
    };
    let mut request = axum::http::Request::builder().method(method).uri(uri);
    if let Some(key) = key {
        request = request.header("Idempotency-Key", key);
    }
    let request = request
        .extension(auth)
        .body(axum::body::Body::from(body.to_string()))
        .unwrap();
    let state = crate::api::decide::tests::app(world.chat.node.store.clone());
    let response = routes.with_state(state).oneshot(request).await.unwrap();
    let status = response.status().as_u16();
    let bytes = axum::body::to_bytes(response.into_body(), usize::MAX)
        .await
        .unwrap();
    let body = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
    (status, body)
}

/// `POST /v1/pages/{id}/calls` with this body.
async fn call(world: &World, who: &str, id: &str, body: Value, key: Option<&str>) -> (u16, String) {
    let routes = crate::api::page_calls::routes();
    let uri = format!("/v1/pages/{id}/calls");
    let (status, answer) = send(world, routes, who, "POST", uri, body, key).await;
    let code = answer["errorCode"].as_str().unwrap_or_default();
    (status, code.to_string())
}

fn refused() -> (u16, String) {
    (403, "approvers_only".to_string())
}

fn worked() -> (u16, String) {
    (200, String::new())
}

/// The bodies a client could send: with no version, an old one, one that was never made, empty
/// optional fields and fields that no one reads.
fn bodies() -> Vec<Value> {
    let input = json!({"title": "tea"});
    vec![
        json!({"action": "add"}),
        json!({"action": "add", "input": input}),
        json!({"action": "add", "input": input, "version": null, "at": null}),
        json!({"action": "add", "input": input, "version": 1}),
        json!({"action": "add", "input": input, "version": 2}),
        json!({"action": "add", "input": input, "version": 99}),
        json!({"action": "add", "input": {"nope": 1}, "version": 1}),
        json!({"action": "add", "input": input, "at": {"screen": "nothing"}, "version": 1}),
        json!({"action": "add", "input": input, "approved": true, "askFirst": false,
            "approversOnly": false, "approver": true}),
    ]
}

#[tokio::test]
async fn the_press_route_refuses_a_non_approver_whatever_the_body_leaves_out() {
    let (world, id, _) = guarded(&["use", "cha", "ann", "out"]).await;
    share(
        &world,
        &id,
        Some(Level::Use),
        vec![
            named("use", Level::Use, false),
            named("cha", Level::Change, false),
            named("ann", Level::Use, true),
        ],
    );
    // By name with "use" and "change", and by the company's level alone.
    for who in ["use", "cha", "out"] {
        for (n, body) in bodies().into_iter().enumerate() {
            let key = format!("k{n}");
            let got = call(&world, who, &id, body.clone(), Some(&key)).await;
            assert_eq!(got, refused(), "{who} {body}");
            assert!(row_of(&world, &id, who, &key).is_none(), "{who} {body}");
        }
        // No key, and a key that can't be used.
        for key in [None, Some(" ")] {
            let got = call(&world, who, &id, json!({"action": "add"}), key).await;
            assert_eq!(got, refused(), "{who} {key:?}");
        }
        // The route that starts an action on a connected tool is the owner's alone.
        let routes = crate::api::page_actions::routes();
        let uri = format!("/v1/pages/{id}/actions/add/start");
        let body = json!({"values": {}, "idempotency_key": "s1"});
        let (status, answer) = send(&world, routes, who, "POST", uri, body, None).await;
        assert!(status >= 400, "{who}: {status} {answer}");
    }
    assert!(world.asked().is_empty(), "the machine was asked");
    let waiting: i64 = world
        .chat
        .node
        .store
        .connection
        .lock()
        .unwrap()
        .query_row("SELECT COUNT(*) FROM hitl_pending", [], |r| r.get(0))
        .unwrap();
    assert_eq!(waiting, 0, "nothing waits for an approval");
    // The same request of an approver and of the owner runs.
    for who in ["ann", &owner(&world, &id)] {
        let got = call(&world, who, &id, bodies()[1].clone(), Some("ok")).await;
        assert_eq!(got, worked(), "{who}");
    }
}

#[tokio::test]
async fn a_mark_added_since_the_page_was_opened_counts_without_a_version() {
    let (world, id, _) = guarded(&["use"]).await;
    share(&world, &id, None, vec![named("use", Level::Use, false)]);
    // Version 1, with the button free, is what the person has open.
    publish_back_to(&world, &id, 1);
    let got = call(&world, "use", &id, bodies()[1].clone(), Some("before")).await;
    assert_eq!(got, worked());
    publish_back_to(&world, &id, 2);
    world.asked();
    for (n, body) in bodies().into_iter().enumerate() {
        let key = format!("after{n}");
        let got = call(&world, "use", &id, body.clone(), Some(&key)).await;
        assert_eq!(got, refused(), "{body}");
    }
    // The key of the press that ran gives no answer any more.
    let got = call(&world, "use", &id, bodies()[1].clone(), Some("before")).await;
    assert_eq!(got, refused());
    assert!(world.asked().is_empty(), "the machine was asked");
}

#[tokio::test]
async fn a_queued_press_goes_by_the_version_that_runs_with_or_without_a_version() {
    let (world, id, place) = guarded(&["use"]).await;
    share(&world, &id, None, vec![named("use", Level::Use, false)]);
    for (key, body) in [("none", bodies()[1].clone()), ("old", bodies()[3].clone())] {
        publish_back_to(&world, &id, 1);
        let turn = queues().call_turn(&place).await.unwrap();
        let meanwhile = async {
            until(|| row_of(&world, &id, "use", key).is_some()).await;
            tokio::time::sleep(Duration::from_millis(100)).await;
            publish_back_to(&world, &id, 2);
            drop(turn);
        };
        let press = call(&world, "use", &id, body, Some(key));
        let got = tokio::join!(press, meanwhile).0;
        assert_eq!(got, refused(), "{key}");
        assert!(row_of(&world, &id, "use", key).is_none(), "{key}: key kept");
    }
    assert!(world.asked().is_empty(), "the machine was asked");
}

/// A new version waits for the press that the machine has, so the button cannot gain the mark
/// between the last look at it and its run.
#[tokio::test]
async fn a_version_with_the_mark_waits_while_the_machine_has_a_press() {
    let (world, id, _) = guarded(&["use"]).await;
    share(&world, &id, None, vec![named("use", Level::Use, false)]);
    let owner = moved_page(&world, &id).owner_user_id;
    publish_back_to(&world, &id, 1);
    let go = Arc::new(tokio::sync::Notify::new());
    world.needs_changes(
        Presses::NeedsChanges,
        Prepares::Waits(go.clone()),
        Presses::Saves,
    );
    let restored = Arc::new(tokio::sync::Mutex::new(false));
    let meanwhile = async {
        world.until_prepared().await;
        world.set(|m| m.prepares = Prepares::Saves);
        let routes = crate::api::page_calls::routes();
        let uri = format!("/v1/pages/{id}/versions/restore");
        let body = json!({"version": 2});
        let restore = async {
            let answer = send(&world, routes, &owner, "POST", uri, body, Some("r")).await;
            *restored.lock().await = true;
            answer
        };
        let release = async {
            tokio::time::sleep(Duration::from_millis(300)).await;
            assert!(!*restored.lock().await, "the new version did not wait");
            assert_eq!(moved_page(&world, &id).current_version, 1);
            go.notify_one();
        };
        tokio::join!(restore, release).0
    };
    let press = call(&world, "use", &id, bodies()[1].clone(), Some("k"));
    let (pressed, (status, answer)) = tokio::join!(press, meanwhile);
    assert_eq!(pressed, worked());
    assert_eq!(status, 200, "{answer}");
    assert_eq!(moved_page(&world, &id).current_version, 3);
    let got = call(&world, "use", &id, bodies()[1].clone(), Some("next")).await;
    assert_eq!(got, refused());
}

/// TA-R3: an app of the old format (`page.json`) is its owner's alone.
#[tokio::test]
async fn an_old_app_cannot_be_shared_and_a_colleague_cannot_press_it() {
    let mut world = pressing().await;
    world.chat.write_app("old", "data");
    let id = world.chat.turn_and_publish("old").await;
    let owner = moved_page(&world, &id).owner_user_id;
    let store = &world.chat.node.store;
    let role = crate::users::UserRole::Publisher;
    store.create_user_with_role("use", "use", role).unwrap();

    let body = json!({"audience": "users", "people": [{"userId": "use", "level": "use"}]});
    let routes = crate::api::pages::routes();
    let uri = format!("/v1/pages/{id}/audience");
    let (status, answer) = send(&world, routes, &owner, "PUT", uri, body, None).await;
    assert_eq!(
        (status, answer["errorCode"].as_str()),
        (400, Some("old_format")),
        "{answer}"
    );
    // Also with a stored audience, as no route writes one: the app is in no place of its own.
    let stored = vec![named("use", Level::Use, false)];
    for company in [None, Some(Level::Use)] {
        share(&world, &id, company, stored.clone());
        for body in [
            json!({"action": "add"}),
            json!({"action": "add", "input": {}, "version": 1}),
        ] {
            let got = call(&world, "use", &id, body, Some("k")).await;
            assert_eq!(got, (404, "page_not_found".to_string()));
        }
    }
}
