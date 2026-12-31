//! The route that passes an app on, and the list an admin gets when closing an account, asked over
//! HTTP (team-apps TA-R200, TA-R207, TA-R208).

use serde_json::{json, Value};

use super::*;
use crate::api::tests::{Api, ADMIN, MEMBER};
use crate::app_move::tests::Rig;
use crate::users::UserRole;

const ALICE: &str = "key-of-alice";
const BOB: &str = "key-of-bob";

/// The app `bills` of alice in its own place, shared with bob, and the routes over its node. `olga`
/// is an org admin and `ada` a member, both without a level.
async fn shared() -> (Rig, Api) {
    let rig = Rig::new();
    assert_eq!(rig.share().await, Ok(()));
    rig.sql("UPDATE pages SET path = 'apps/bills/app.blocks', audience = 'users'");
    rig.sql("DELETE FROM page_audience_users");
    name(&rig, &rig.page, "bob", "use");
    let api = Api::on(rig.node.store.clone());
    for (who, key) in [("alice", ALICE), ("bob", BOB)] {
        let scopes = crate::keys::default_scopes_for_role(UserRole::Publisher);
        let principal = format!("User::\"{who}\"");
        api.store
            .create_api_key_owned(key, who, key, &principal, &scopes, who)
            .unwrap();
    }
    (rig, api)
}

fn name(rig: &Rig, page: &str, who: &str, level: &str) {
    rig.sql(&format!(
        "INSERT INTO page_audience_users (page_id, user_id, added_at, level)
         VALUES ('{page}', '{who}', 1, '{level}')"
    ));
}

async fn put_on(api: &Api, key: &str, page: &str, body: &Value) -> (u16, Value) {
    let uri = format!("/v1/pages/{page}/owner");
    api.call(key, "PUT", &uri, body).await
}

/// Status and `errorCode` of a request that names `to`.
async fn told(api: &Api, key: &str, page: &str, to: &str) -> (u16, String) {
    let (status, body) = put_on(api, key, page, &json!({ "userId": to })).await;
    let code = body["errorCode"].as_str().unwrap_or_default().to_string();
    (status, code)
}

fn no(status: u16, code: &str) -> (u16, String) {
    (status, code.to_string())
}

#[tokio::test]
async fn the_route_answers_each_row_of_its_table_in_order() {
    let (rig, api) = shared().await;
    let page = rig.page.clone();
    // The body comes first: the same for a stranger and for no page.
    for body in [
        Value::Null,
        json!({}),
        json!([]),
        json!({ "userId": 1 }),
        json!({ "userId": "bob", "also": true }),
    ] {
        for (key, page) in [(ALICE, page.as_str()), (MEMBER, "pg_none")] {
            let (status, said) = put_on(&api, key, page, &body).await;
            assert_eq!((status, &said["errorCode"]), (400, &json!("input_invalid")));
        }
    }
    let not_active = no(400, "person_not_active");
    assert_eq!(told(&api, MEMBER, &page, "nobody").await, not_active);
    // Without access, also an admin while the owner's account is open, and whoever is named.
    for key in [MEMBER, ADMIN] {
        for to in ["alice", "bob"] {
            let said = told(&api, key, &page, to).await;
            assert_eq!(said, no(404, "page_not_found"), "{key} {to}");
        }
    }
    assert_eq!(told(&api, BOB, &page, "ada").await, no(403, "owner_only"));
    let already = no(400, "input_invalid");
    assert_eq!(told(&api, ALICE, &page, "alice").await, already);
    // An admin with a level is a person with a level while the owner is there.
    name(&rig, &page, "olga", "change");
    assert_eq!(
        told(&api, ADMIN, &page, "olga").await,
        no(403, "owner_only")
    );

    rig.sql("UPDATE pages SET path = 'apps/bills/page.json'");
    assert_eq!(told(&api, ALICE, &page, "bob").await, no(404, "not_an_app"));
    rig.sql("UPDATE pages SET path = 'apps/bills/app.blocks'");
    rig.sql("UPDATE spaces SET app_place_of = 'kept' WHERE app_place_of IS NOT NULL");
    assert_eq!(told(&api, ALICE, &page, "bob").await, no(409, "not_shared"));
    rig.sql(
        "UPDATE spaces SET app_place_of = (SELECT page_id FROM pages) WHERE app_place_of = 'kept'",
    );

    rig.sql(
        "INSERT INTO data_removals (space_id, page_id, owner_user_id, folder, older_folders, kind,
             state, who, as_admin, created_at)
         SELECT space_id, page_id, 'alice', 'apps/bills/data', '[]', 'data', 'started', 'alice',
             0, 1 FROM pages",
    );
    let (status, said) = put_on(&api, ALICE, &page, &json!({ "userId": "bob" })).await;
    assert_eq!(status, 503);
    assert_eq!(said["errorCode"], "app_data_unavailable");
    assert!(said["reason"].is_string(), "{said}");
    rig.sql("DELETE FROM data_removals");

    // An App key reaches no page route.
    let app = api
        .store
        .create_shared_app_once("alice", "one", "An app", "urn:vam:agent:a", "1.0.0")
        .unwrap();
    let principal = "User::\"alice\"";
    let scopes = ["runs:start".to_string()];
    api.store
        .create_api_key_owned(
            "key-of-an-app",
            "app",
            "key-of-an-app",
            principal,
            &scopes,
            "alice",
        )
        .unwrap();
    rig.sql(&format!(
        "UPDATE api_keys SET target_kind = 'app', target_id = '{}' WHERE key_id = 'key-of-an-app'",
        app.app_id
    ));
    let (status, said) = put_on(&api, "key-of-an-app", &page, &json!({ "userId": "bob" })).await;
    assert_eq!(status, 403, "{said}");
    assert_eq!(
        said["message"].as_str(),
        Some(crate::api::auth::APP_KEY_REFUSAL),
        "{said}"
    );

    // Passed on: three fields and no more, and the same again.
    for _ in 0..2 {
        let (status, said) = put_on(&api, ALICE, &page, &json!({ "userId": "bob" })).await;
        assert_eq!(status, 200, "{said}");
        let owner = json!({ "userId": "bob", "displayName": api.store.shown_name("bob") });
        assert_eq!(
            said,
            json!({ "pageId": page, "title": "bills", "owner": owner })
        );
    }
}

#[test]
fn a_busy_app_and_a_broken_store_are_told_to_try_again() {
    let busy = refused(NotPassed::Busy);
    assert_eq!(
        (busy.http_status, busy.error_code()),
        (429, Some("app_busy"))
    );
    assert_eq!(busy.retry_after, Some(BUSY_RETRY_SECS));
    assert_eq!(refused(NotPassed::Storage).http_status, 503);
}

async fn close(api: &Api, who: &str) -> Value {
    let uri = format!("/v1/users/{who}/deactivate");
    let (status, body) = api.call(ADMIN, "POST", &uri, &Value::Null).await;
    assert_eq!(status, 200, "{body}");
    assert_eq!(body["user"]["userId"], who);
    body["sharedApps"].clone()
}

fn listed(page: &str, title: &str, people: u64, whole_company: bool) -> Value {
    json!({ "pageId": page, "title": title, "people": people, "wholeCompany": whole_company })
}

/// A second app of alice, as the first is, in a place of its own.
fn second_app(rig: &Rig) {
    rig.sql(
        "CREATE TEMP TABLE s AS SELECT * FROM spaces WHERE app_place_of IS NOT NULL;
         UPDATE s SET space_id = 'spc_two', app_place_of = 'pg_two', label = 'two';
         INSERT INTO spaces SELECT * FROM s;
         CREATE TEMP TABLE p AS SELECT * FROM pages;
         UPDATE p SET page_id = 'pg_two', space_id = 'spc_two', title = 'attic';
         INSERT INTO pages SELECT * FROM p;",
    );
}

#[tokio::test]
async fn closing_an_account_lists_the_apps_that_are_shared_now() {
    let (rig, api) = shared().await;
    let page = rig.page.clone();
    second_app(&rig);
    // The second is shared with the company at a level, and names nobody.
    rig.sql("UPDATE pages SET audience = 'org', org_level = 'look' WHERE page_id = 'pg_two'");
    let both = json!([
        listed("pg_two", "attic", 0, true),
        listed(&page, "bills", 1, false)
    ]);
    assert_eq!(close(&api, "alice").await, both);
    // The same for an account that is closed already.
    assert_eq!(close(&api, "alice").await, both);

    // With the switch off the company has nothing.
    rig.node.store.put_node_org_sharing(false).unwrap();
    assert_eq!(
        close(&api, "alice").await,
        json!([listed(&page, "bills", 1, false)])
    );
    // Named at the company's app, they count there, and the company doesn't.
    name(&rig, "pg_two", "bob", "look");
    name(&rig, "pg_two", "olga", "use");
    assert_eq!(
        close(&api, "alice").await[0],
        listed("pg_two", "attic", 2, false)
    );

    // Stopped, and a person who is closed: neither counts.
    rig.sql("UPDATE pages SET audience = 'owner' WHERE page_id = 'pg_two'");
    assert_eq!(
        close(&api, "alice").await,
        json!([listed(&page, "bills", 1, false)])
    );
    rig.node.store.deactivate_user("bob").unwrap();
    assert_eq!(close(&api, "alice").await, json!([]));
    // Somebody with no app at all.
    assert_eq!(close(&api, "ada").await, json!([]));
}

#[tokio::test]
async fn an_admin_passes_on_what_the_list_names_and_it_is_empty_then() {
    let (rig, api) = shared().await;
    let page = rig.page.clone();
    assert_eq!(
        close(&api, "alice").await,
        json!([listed(&page, "bills", 1, false)])
    );
    let (status, said) = put_on(&api, ADMIN, &page, &json!({ "userId": "ada" })).await;
    assert_eq!(status, 200, "{said}");
    assert_eq!(said.as_object().map(|o| o.len()), Some(3), "{said}");
    assert_eq!(close(&api, "alice").await, json!([]));
    // The admin has nothing of it (TA-R209).
    let (status, _) = api
        .call(ADMIN, "GET", &format!("/v1/pages/{page}"), &Value::Null)
        .await;
    assert_eq!(status, 404);
}

/// TA-R203: after a change of owner the page, the list, the pins and the versions name no chat
/// and no run of the earlier owner. Before it they name both.
#[tokio::test]
async fn an_earlier_owners_chat_and_run_are_not_named() {
    let (rig, api) = shared().await;
    let page = rig.page.clone();
    let space = crate::data_sets::tests::SPACE;
    rig.sql(&format!(
        "INSERT INTO threads (space_id, thread_id, label, created_via, created_at)
         VALUES ('{space}', 'thr_old', 't', 'api', 1);
         INSERT INTO runs (run_id, state, revision, owner_user_id)
         VALUES ('run_old', 'SUCCEEDED', 1, 'alice');
         UPDATE pages SET origin_thread_id = 'thr_old';
         UPDATE page_versions SET run_id = 'run_old';"
    ));
    // The one page is read by the scenario: the node here has no published files to draw.
    let versions = format!("/v1/pages/{page}/versions");
    let read = |key: &'static str, uri: String| {
        let api = &api;
        async move { api.call(key, "GET", &uri, &Value::Null).await }
    };

    let (_, said) = read(ALICE, "/v1/pages".to_string()).await;
    assert_eq!(said["pages"][0]["originThreadId"], "thr_old", "{said}");
    let (_, said) = read(ALICE, versions.clone()).await;
    assert_eq!(said["versions"][0]["runId"], "run_old", "{said}");

    assert_eq!(told(&api, ALICE, &page, "bob").await.0, 200);

    let (_, said) = read(BOB, "/v1/pages".to_string()).await;
    assert_eq!(said["pages"][0]["pageId"], page.as_str(), "{said}");
    assert!(said["pages"][0].get("originThreadId").is_none(), "{said}");
    let (status, said) = read(BOB, versions).await;
    assert_eq!(status, 200, "{said}");
    assert!(said["versions"][0].get("runId").is_none(), "{said}");
}
