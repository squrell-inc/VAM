//! Presses, opens and stays of an app in its own place (team-apps TA-R11): with the agent that
//! built it gone, retired and not allowed. The same app in its workspace says
//! `agent_not_runnable`, and anybody else is told nothing more for a shared page. A press and an
//! open that waited in the old line while the app moved go on in the new place (TA-R9).

use std::sync::mpsc;
use std::time::{Duration, Instant};

use serde_json::json;
use vam_core::{CidAllocator, MockVmm};
use vam_spec::v1::{AgentSpec, ResourceId, Version};

use super::presses::{owner, pressing, AGENT};
use super::*;
use crate::app_call::{self, CallJob};
use crate::app_move::{MoveStep, Watch};
use crate::app_open::{self, OpenJob};
use crate::error::OrchestratorError;
use crate::manager::SessionManager;
use crate::page_data::turn::{Changes, EndAppSession};

const GONE: &str = "urn:vam:agent:local.vam.dev/acme/no-longer-here";
const OTHERS: &str = "urn:vam:agent:local.vam.dev/acme/mallorys-own";

pub(super) fn sql(world: &World, sql: &str) {
    let conn = world.chat.node.store.connection.lock().unwrap();
    conn.execute_batch(sql).unwrap();
}

fn files_of(from: &std::path::Path, to: &std::path::Path) {
    std::fs::create_dir_all(to).unwrap();
    for entry in std::fs::read_dir(from).unwrap() {
        let entry = entry.unwrap();
        let to = to.join(entry.file_name());
        if entry.file_type().unwrap().is_dir() {
            files_of(&entry.path(), &to);
        } else {
            std::fs::copy(entry.path(), to).unwrap();
        }
    }
}

/// Puts the app in a place of its own, as the move does: the page, its data set and the published
/// files. The machine of the tests goes along, as the app's own.
pub(super) fn move_out(world: &World) -> String {
    let store = &world.chat.node.store;
    let page = world.page(SNACKS);
    let place = {
        let conn = store.connection.lock().unwrap();
        let place = crate::app_place::new_place_id();
        crate::app_place::make_place_in(&conn, &place, &page.owner_user_id, &page.page_id).unwrap();
        place
    };
    let layout = world.chat.node.wm.layout();
    files_of(&layout.workspace_dir(SPACE), &layout.workspace_dir(&place));
    sql(
        world,
        &format!(
            "UPDATE pages SET space_id = '{place}' WHERE page_id = '{id}';
             UPDATE data_sets SET space_id = '{place}' WHERE page_id = '{id}';
             UPDATE sessions SET workspace_id = '{place}', origin = 'app' \
             WHERE session_id = '{SESSION}';",
            id = page.page_id
        ),
    );
    place
}

pub(super) fn moved_page(world: &World, id: &str) -> PageRow {
    let store = &world.chat.node.store;
    store.get_page_any_owner(id).unwrap().unwrap()
}

/// The status and code of a press, an open and a stay of the page by `caller`.
async fn all_three(world: &World, page: &PageRow, caller: &str, key: &str) -> [(u16, String); 3] {
    let manager = || {
        let factory: crate::VmmFactory = Arc::new(|_, _| Box::new(MockVmm::new()));
        let store = world.chat.node.store.clone();
        // The app's machine is there, so nothing asks for a new one.
        SessionManager::new(store, Arc::new(CidAllocator::default()), factory).0
    };
    let call = |key: &str| CallJob {
        store: world.chat.node.store.clone(),
        manager: manager(),
        page: page.clone(),
        caller: caller.to_string(),
        key: Some(key.into()),
        action: "add".into(),
        input: json!({"title": "tea"}),
        at: None,
        version: None,
    };
    let pressed = app_call::handle(call(key)).await;
    let opened = app_open::open(OpenJob {
        store: world.chat.node.store.clone(),
        manager: manager(),
        page: page.clone(),
        caller: caller.to_string(),
        at: None,
    })
    .await;
    let stayed = app_open::stay(&world.chat.node.store, page, caller, crate::spaces::now());
    let said = |status: u16, code: Option<&str>| (status, code.unwrap_or_default().to_string());
    [
        said(pressed.http_status, pressed.error_code()),
        said(opened.http_status, opened.error_code()),
        stayed.map_or(said(204, None), |s| said(s.http_status, s.error_code())),
    ]
}

fn works() -> [(u16, String); 3] {
    [200, 200, 204].map(|status| (status, String::new()))
}

fn refused(status: u16, code: &str) -> [(u16, String); 3] {
    [0; 3].map(|_| (status, code.to_string()))
}

/// Publishes an agent of another person that is not for the page's owner.
fn not_for_the_owner(world: &World) {
    let store = &world.chat.node.store;
    let role = crate::users::UserRole::Publisher;
    let _ = store.create_user_with_role("mallory", "mallory", role);
    let spec = AgentSpec {
        resource_id: Some(ResourceId { urn: OTHERS.into() }),
        display_name: "Hers".into(),
        description: "test".into(),
        role: "assistant".into(),
        instruction_source: Some(
            vam_spec::v1::agent_spec::InstructionSource::SystemInstructions("x".into()),
        ),
        ..Default::default()
    };
    store
        .publish_agent_draft_with_owner(&spec, "mallory")
        .unwrap();
    let version = Version {
        major: 1,
        ..Default::default()
    };
    store.release_agent(OTHERS, &version).unwrap();
    sql(
        world,
        &format!(
            "INSERT OR REPLACE INTO agent_access_policy \
             (urn, visibility, access_mode, updated_by, updated_at) \
             VALUES ('{OTHERS}', 'restricted', 'approval', 'mallory', 1)"
        ),
    );
}

/// The agent that built the app, in one of three ways it can be lost.
fn lose_the_agent(world: &World, how: &str) {
    let named = |urn: &str| {
        sql(
            world,
            &format!(
                "UPDATE pages SET agent_urn = '{urn}';
                 UPDATE spaces SET agent_urn = '{urn}' WHERE app_place_of IS NULL;"
            ),
        )
    };
    match how {
        "gone" => {
            named(GONE);
        }
        // A shared agent that was switched off 30 days ago and more (DS-R439).
        "retired" => {
            named(AGENT);
            let store = &world.chat.node.store;
            let app = store
                .create_shared_app_once(&owner(world), "k", "n", AGENT, "1.0.0")
                .unwrap()
                .app_id;
            sql(
                world,
                &format!(
                    "UPDATE spaces SET app_id = '{app}' WHERE space_id = '{SPACE}';
                     UPDATE apps SET deactivated_at = 1 WHERE app_id = '{app}';"
                ),
            );
        }
        _ => {
            not_for_the_owner(world);
            named(OTHERS);
        }
    }
}

#[tokio::test]
async fn a_moved_app_works_with_the_agent_gone_retired_and_not_allowed() {
    for how in ["gone", "retired", "not allowed"] {
        let world = pressing().await;
        let caller = owner(&world);
        let id = world.page(SNACKS).page_id;
        lose_the_agent(&world, how);
        // In the workspace, the app needs its agent.
        let page = moved_page(&world, &id);
        assert_eq!(
            all_three(&world, &page, &caller, "p1").await,
            refused(403, "agent_not_runnable"),
            "{how}, in the workspace"
        );
        move_out(&world);
        let page = moved_page(&world, &id);
        assert_eq!(
            all_three(&world, &page, &caller, "p2").await,
            works(),
            "{how}, in its own place"
        );
    }
}

/// Team-apps TA-R43, TA-R46: also for an audience stored without levels, as before them.
#[tokio::test]
async fn anybody_without_a_level_finds_no_page() {
    let world = pressing().await;
    let id = world.page(SNACKS).page_id;
    let owner = owner(&world);
    move_out(&world);
    let store = &world.chat.node.store;
    let role = crate::users::UserRole::Publisher;
    let _ = store.create_user_with_role("bob", "bob", role);
    for audience in ["owner", "users", "org"] {
        sql(&world, &format!("UPDATE pages SET audience = '{audience}'"));
        let page = moved_page(&world, &id);
        assert_eq!(page.audience, audience);
        assert_eq!(
            all_three(&world, &page, "bob", audience).await,
            refused(404, "page_not_found"),
            "{audience}"
        );
        assert_eq!(page_of(&world, "bob", &id).await, 404, "{audience}");
    }
    assert_eq!(page_of(&world, &owner, &id).await, 200);
}

/// The status of `GET /v1/pages/{id}` for this person.
async fn page_of(world: &World, who: &str, id: &str) -> u16 {
    read_page(world, who, id).await.0
}

/// The status and body of `GET /v1/pages/{id}` for this person.
pub(super) async fn read_page(world: &World, who: &str, id: &str) -> (u16, serde_json::Value) {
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
        .uri(format!("/v1/pages/{id}"))
        .extension(auth)
        .body(axum::body::Body::empty())
        .unwrap();
    let routes = crate::api::pages::routes().with_state(state);
    let answer = routes.oneshot(request).await.unwrap();
    let status = answer.status().as_u16();
    let body = axum::body::to_bytes(answer.into_body(), usize::MAX)
        .await
        .unwrap();
    (status, serde_json::from_slice(&body).unwrap_or_default())
}

/// No machine of the old workspace is left to end in these tests.
#[derive(Clone)]
struct NoMachines;

impl EndAppSession for NoMachines {
    async fn end(&self, session: String, _space: String) -> Result<(), OrchestratorError> {
        panic!("no machine to end: {session}");
    }
}

/// A move of the app that waits where it holds the old workspace, until the sender says go on.
/// Right after its step the machine of the tests becomes the machine of the app's own place, and
/// `then` runs while the move still holds the old workspace.
struct Move {
    share: tokio::task::JoinHandle<Result<(), crate::page_data::Refusal>>,
    go: mpsc::Sender<()>,
}

async fn held_move(world: &World, then: impl Fn(&str) + Send + Sync + 'static) -> Move {
    // The run is over and its machine is gone.
    sql(
        world,
        "UPDATE sessions SET observed_state = 'TERMINATED';
         UPDATE runs SET state = 'SUCCEEDED';",
    );
    let (there, reached) = mpsc::channel();
    let (go, wait) = mpsc::channel::<()>();
    let (there, wait) = (Mutex::new(there), Mutex::new(wait));
    let store = world.chat.node.store.clone();
    let id = world.page(SNACKS).page_id;
    let watch: Watch = Arc::new(move |step| {
        if step == MoveStep::Held {
            there.lock().unwrap().send(()).unwrap();
            let _ = wait.lock().unwrap().recv_timeout(Duration::from_secs(30));
        }
        if step == MoveStep::Moved {
            let place = store.get_page_any_owner(&id).unwrap().unwrap().space_id;
            let conn = store.connection.lock().unwrap();
            let sql = "UPDATE sessions SET workspace_id = ?1, origin = 'app',
                           observed_state = 'RUNNING' WHERE session_id = ?2";
            conn.execute(sql, [place.as_str(), SESSION]).unwrap();
            drop(conn);
            then(&place);
        }
        true
    });
    let changes = Changes {
        store: world.chat.node.store.clone(),
        layout: world.chat.node.wm.layout().clone(),
        queues: queues(),
        machines: NoMachines,
    };
    let page = world.page(SNACKS);
    let share = tokio::spawn(async move {
        changes
            .share_watched(
                page,
                crate::page_share::Audience::without_levels("org", &[]),
                watch,
            )
            .await
    });
    tokio::task::spawn_blocking(move || reached.recv_timeout(Duration::from_secs(30)).unwrap())
        .await
        .unwrap();
    Move { share, go }
}

/// The workspaces that have a machine.
fn machines_in(world: &World) -> Vec<String> {
    let conn = world.chat.node.store.connection.lock().unwrap();
    let sql = "SELECT workspace_id FROM sessions
               WHERE observed_state NOT IN ('TERMINATED', 'FAILED')";
    let mut stmt = conn.prepare(sql).unwrap();
    let rows = stmt.query_map([], |r| r.get(0)).unwrap();
    rows.map(Result::unwrap).collect()
}

#[tokio::test]
async fn a_press_and_an_open_that_waited_for_the_move_go_on_in_the_new_place() {
    let world = pressing().await;
    let caller = owner(&world);
    let before = world.page(SNACKS);
    let id = before.page_id.clone();
    let versions = |world: &World| world.chat.node.history(&id).newest().unwrap().number;
    let data = versions(&world);
    let press = super::presses::job(&world, "held", "add", json!({"title": "tea"}));
    let manager = press.manager.clone();
    let moving = held_move(&world, |_| {}).await;
    let pressed = tokio::spawn(app_call::handle(press));
    while queues().waiting(SPACE) == 0 {
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    let opened = tokio::spawn(app_open::open(OpenJob {
        store: world.chat.node.store.clone(),
        manager,
        page: before.clone(),
        caller: caller.clone(),
        at: None,
    }));
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert!(!pressed.is_finished() && !opened.is_finished());
    moving.go.send(()).unwrap();
    assert_eq!(moving.share.await.unwrap(), Ok(()));
    let pressed = pressed.await.unwrap();
    assert_eq!(pressed.http_status, 200, "{}", pressed.body);
    let opened = opened.await.unwrap();
    assert_eq!(opened.http_status, 200, "{}", opened.body);
    // Once, in the place, and no machine came up in the old workspace.
    assert_eq!(versions(&world), data + 1);
    let page = moved_page(&world, &before.page_id);
    assert_ne!(page.space_id, SPACE);
    assert_eq!(machines_in(&world), std::slice::from_ref(&page.space_id));
    let store = &world.chat.node.store;
    let row = store
        .app_call_by_key(&page.page_id, &page.owner_user_id, "held")
        .unwrap()
        .unwrap();
    assert_eq!((row.status.as_str(), &row.space_id), ("ok", &page.space_id));
}

/// The line of the new place does not give a press a new 15 seconds.
#[tokio::test]
async fn a_press_that_waited_has_only_the_time_it_has_left() {
    let world = pressing().await;
    let kept = Arc::new(Mutex::new(None));
    let busy = kept.clone();
    let press = super::presses::job(&world, "late", "add", json!({"title": "tea"}));
    let moving = held_move(&world, move |place| {
        *busy.lock().unwrap() = queues().try_idle_turn(place);
    })
    .await;
    let began = Instant::now();
    let pressed = tokio::spawn(app_call::handle(press));
    tokio::time::sleep(Duration::from_secs(4)).await;
    moving.go.send(()).unwrap();
    assert_eq!(moving.share.await.unwrap(), Ok(()));
    let pressed = pressed.await.unwrap();
    assert_eq!(pressed.error_code(), Some("app_busy"), "{}", pressed.body);
    let waited = began.elapsed();
    let limit = crate::app_queue::HEAD_WAIT;
    assert!(waited < limit + Duration::from_secs(2), "{waited:?}");
    assert!(kept.lock().unwrap().is_some());
}

/// TA-R16: the folder that the app moved out of makes no second app, also from a background job's
/// copy of its workspace, until the app is deleted.
#[tokio::test]
async fn the_old_folder_of_a_moved_app_publishes_no_app() {
    let mut world = pressing().await;
    let before = world.page(SNACKS);
    let owner = owner(&world);
    move_out(&world);
    // The run that publishes is one of the old workspace.
    sql(
        &world,
        &format!("UPDATE sessions SET workspace_id = '{SPACE}' WHERE session_id = '{SESSION}'"),
    );
    let link = |space: &str| crate::app_place::Link {
        space_id: space.into(),
        path: format!("apps/{SNACKS}"),
        page_id: before.page_id.clone(),
        base_version: 1,
        made_at: 1,
    };
    let add = |world: &World, space: &str| {
        let conn = world.chat.node.store.connection.lock().unwrap();
        crate::app_place::add_link_in(&conn, &link(space)).unwrap();
    };
    let pages = |world: &World| {
        let conn = world.chat.node.store.connection.lock().unwrap();
        let sql = "SELECT COUNT(*) FROM pages";
        conn.query_row(sql, [], |r| r.get::<_, i64>(0)).unwrap()
    };
    // These publishes have no card with a yes, which is all that reaches the app (TA-R137).
    let words = "page_refused: this publish of a shared app was not approved, publish again";

    add(&world, SPACE);
    assert_eq!(world.publish(SNACKS).await.unwrap_err(), words);
    assert_eq!(pages(&world), 1);
    assert_eq!(moved_page(&world, &before.page_id).current_version, 1);
    // A page of another kind, and an app in another folder, publish as before.
    let card = world.publish_as(SNACKS, "card").await;
    assert_ne!(card.err().as_deref(), Some(words));
    world.write_small("bills", TABLES);
    world.publish("bills").await.unwrap();

    // The run's workspace is a job's copy of the old one.
    sql(
        &world,
        &format!(
            "DELETE FROM app_copies;
             INSERT INTO background_jobs (job_id, owner_user_id, agent_urn, main_space_id, \
             main_thread_id, parent_run_id, copy_space_id, copy_thread_id, run_id, title, \
             state, created_at) \
             VALUES ('j', '{owner}', 'a', 'main', 't', 'p', '{SPACE}', 't', 'r', 't', \
             'running', 0);"
        ),
    );
    add(&world, "main");
    assert_eq!(world.publish(SNACKS).await.unwrap_err(), words);

    // The app is deleted: the link may still be there, and the folder is free.
    let id = &before.page_id;
    sql(
        &world,
        &format!(
            "DELETE FROM pages WHERE page_id = '{id}';
             DELETE FROM data_sets WHERE page_id = '{id}';"
        ),
    );
    world.publish(SNACKS).await.unwrap();
}
