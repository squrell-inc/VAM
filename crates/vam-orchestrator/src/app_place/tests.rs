//! An app's own place is reached by nothing but its app: one test for each line of the spec's
//! tables A (left out of lists and names) and B (as for an id that doesn't exist). The presses,
//! opens and stays of an app that moved are in `page_publish/tests/in_line/app_place.rs`.

use std::sync::atomic::AtomicBool;
use std::sync::Arc;

use axum::body::Body;
use axum::http::Request;
use http_body_util::BodyExt as _;
use serde_json::{json, Value};
use tokio::sync::mpsc::Receiver;
use tower::ServiceExt;
use vam_spec::v1::{AgentSpec, ResourceId};

use super::*;
use crate::api::auth::ControlPlanePdp;
use crate::api::{router, AppState};
use crate::keys::default_scopes_for_role;
use crate::manager::{ManagerCommand, SessionManager};
use crate::page_share::{Audience, Level};
use crate::pages::NewVersion;
use crate::secrets::SecretsVault;
use crate::spaces::{self, PlaceRequest, SubAgentOrigin};
use crate::users::UserRole;

const OWNER: &str = "alice";
const AGENT: &str = "urn:vam:agent:local.vam.dev/acme/helper";
const KEY: &str = "key-of-alice";
const OPERATOR: &str = "key-of-the-operator";

fn sql(store: &SqliteWorkflowStore, statements: &str) {
    let conn = store.connection.lock().unwrap();
    conn.execute_batch(statements).unwrap();
}

fn publish(store: &SqliteWorkflowStore, space: &str, name: &str) -> String {
    let path = format!("apps/{name}/page.json");
    let made = store.publish_page_version(&NewVersion {
        owner_user_id: OWNER,
        space_id: space,
        path: &path,
        kind: "app",
        title: name,
        size: None,
        refresh_note: None,
        agent_urn: AGENT,
        agent_version: "1.0.0",
        thread_id: "th_1",
        manifest_hash: "mh",
        source_manifest: None,
        run_id: "run-1",
        call_id: "call-1",
        bytes_total: 1,
        asset_count: 0,
        clean_report: "[]",
        published_by: None,
        made_from: None,
    });
    made.unwrap().page_id
}

/// A person with a released agent and a key.
fn person() -> Arc<SqliteWorkflowStore> {
    let store = Arc::new(SqliteWorkflowStore::in_memory().unwrap());
    store.initialize_catalog_schema().unwrap();
    for (user, role, secret) in [
        (OWNER, UserRole::Publisher, KEY),
        ("opal", UserRole::Operator, OPERATOR),
    ] {
        store.create_user_with_role(user, user, role).unwrap();
        let principal = format!("User::\"{user}\"");
        let scopes = default_scopes_for_role(role);
        store
            .create_api_key_owned(secret, user, secret, &principal, &scopes, user)
            .unwrap();
    }
    let spec = AgentSpec {
        resource_id: Some(ResourceId { urn: AGENT.into() }),
        display_name: "Helper".into(),
        description: "t".into(),
        role: "t".into(),
        instruction_source: Some(
            vam_spec::v1::agent_spec::InstructionSource::SystemInstructions("t".into()),
        ),
        ..Default::default()
    };
    store.put_agent_released_with_owner(&spec, OWNER).unwrap();
    store
}

/// An ordinary workspace with all that a person can name in one, which [`Old::turn`] then makes
/// an app's place under the same ids. A request that is answered before the turn and "not found"
/// after it is refused for no other reason.
struct Old {
    store: Arc<SqliteWorkflowStore>,
    space: String,
    thread: String,
    page: String,
    session: String,
}

impl Old {
    fn new() -> Self {
        let store = person();
        let space = store
            .create_space(OWNER, Some(AGENT), "Work", "run", None)
            .unwrap()
            .space_id;
        let thread = store
            .create_thread(OWNER, &space, "t", "run")
            .unwrap()
            .thread_id;
        let page = publish(&store, &space, "snacks");
        let session = "sess-app-1".to_string();
        store
            .create_app_session(&session, "app-call-1", "vm-1", &space, OWNER, 64)
            .unwrap();
        Self {
            store,
            space,
            thread,
            page,
            session,
        }
    }

    fn turn(&self) {
        let conn = self.store.connection.lock().unwrap();
        conn.execute(
            "UPDATE spaces SET app_place_of = ?2, agent_urn = NULL, is_default = 0 \
             WHERE space_id = ?1",
            params![self.space, self.page],
        )
        .unwrap();
    }
}

struct Api {
    app: axum::Router,
    /// What the routes asked the manager to do.
    asked: Receiver<ManagerCommand>,
    sent: u32,
}

impl Api {
    fn new(store: Arc<SqliteWorkflowStore>) -> Self {
        let (manager, asked) = SessionManager::new(
            store.clone(),
            Arc::new(vam_core::CidAllocator::default()),
            Arc::new(|_, _| Box::new(vam_core::MockVmm::new())),
        );
        let app = router(AppState {
            store: store.clone(),
            vault: SecretsVault::for_tests(store),
            manager,
            pdp: Arc::new(ControlPlanePdp::new().unwrap()),
            listen_addr: "127.0.0.1:0".into(),
            draining: Arc::new(AtomicBool::new(false)),
            ready: Arc::new(AtomicBool::new(true)),
            e2e_mock_scripts: false,
        });
        Self {
            app,
            asked,
            sent: 0,
        }
    }

    async fn call(&mut self, key: &str, method: &str, uri: &str, body: &Value) -> (u16, String) {
        self.sent += 1;
        let request = Request::builder()
            .method(method)
            .uri(uri)
            .header("authorization", format!("Bearer {key}"))
            .header("content-type", "application/json")
            .header("idempotency-key", format!("place-{}", self.sent));
        let body = match body {
            Value::Null => Body::empty(),
            body => Body::from(body.to_string()),
        };
        let request = request.body(body).unwrap();
        // A request that got through would wait for the manager, which answers nothing here.
        let answered = tokio::time::timeout(
            std::time::Duration::from_secs(20),
            self.app.clone().oneshot(request),
        )
        .await
        .unwrap_or_else(|_| panic!("{method} {uri} was not refused"))
        .unwrap();
        let status = answered.status().as_u16();
        let bytes = answered.into_body().collect().await.unwrap().to_bytes();
        (status, String::from_utf8_lossy(&bytes).into_owned())
    }

    async fn get(&mut self, uri: &str) -> (u16, Value) {
        let (status, body) = self.call(KEY, "GET", uri, &Value::Null).await;
        (status, serde_json::from_str(&body).unwrap_or(Value::Null))
    }
}

/// One request of table B: with the id of a workspace or of a session put in.
struct Row {
    method: &'static str,
    uri: &'static str,
    body: fn(&str) -> Value,
    key: &'static str,
    /// Answered for the workspace before it is a place.
    answered_before: bool,
}

fn row(method: &'static str, uri: &'static str, answered_before: bool) -> Row {
    Row {
        method,
        uri,
        body: |_| Value::Null,
        key: KEY,
        answered_before,
    }
}

impl Row {
    fn with(mut self, body: fn(&str) -> Value) -> Self {
        self.body = body;
        self
    }

    async fn ask(&self, api: &mut Api, space: &str, session: &str, thread: &str) -> (u16, String) {
        let uri = self
            .uri
            .replace("{space}", space)
            .replace("{session}", session)
            .replace("{thread}", thread);
        let named = if self.uri.contains("{session}") {
            session
        } else {
            space
        };
        let (status, body) = api
            .call(self.key, self.method, &uri, &(self.body)(space))
            .await;
        (status, body.replace(named, "the-id"))
    }
}

/// Table B, the routes: each answers for an app's place as for an id that doesn't exist, and
/// starts nothing.
#[tokio::test]
async fn every_route_answers_for_a_place_as_for_no_workspace() {
    let old = Old::new();
    let mut api = Api::new(old.store.clone());
    let rows = [
        row("GET", "/v1/spaces/{space}", true),
        row("PATCH", "/v1/spaces/{space}", false).with(|_| json!({"label": "x"})),
        row("POST", "/v1/spaces/{space}/agent-version", false)
            .with(|_| json!({"version": "latest"})),
        row("PATCH", "/v1/spaces/{space}/threads/{thread}", false).with(|_| json!({"label": "x"})),
        row("GET", "/v1/workspaces/{space}/threads", true),
        row("GET", "/v1/workspaces/{space}/threads/{thread}", false),
        row(
            "GET",
            "/v1/workspaces/{space}/threads/{thread}/messages",
            false,
        ),
        row("GET", "/v1/workspaces/{space}/files", false),
        row("GET", "/v1/workspaces/{space}/files/a.txt", false),
        row("PUT", "/v1/workspaces/{space}/files/a.txt", false).with(|_| json!({"base64": "aGk="})),
        row("PUT", "/v1/me/primary-agent", false)
            .with(|space| json!({"agentUrn": AGENT, "spaceId": space})),
        row("POST", "/v1/runs", false).with(
            |space| json!({"spec": {"agentRef": {"resourceId": {"urn": AGENT}}, "spaceId": space}}),
        ),
        row("POST", "/v1/sessions", false).with(|space| json!({"workspaceId": space})),
        row("GET", "/v1/sessions/{session}", true),
        row("GET", "/v1/sessions/{session}/egress-ca", false),
        Row {
            key: OPERATOR,
            ..row("GET", "/v1/sessions/{session}/egress-ca", false)
        },
        row("POST", "/v1/sessions/{session}/pause", false),
        row("POST", "/v1/sessions/{session}/resume", false),
        row("POST", "/v1/sessions/{session}/terminate", false),
        row("POST", "/v1/sessions/{session}/snapshots", false),
    ];
    for row in rows.iter().filter(|r| r.answered_before) {
        let (status, body) = row
            .ask(&mut api, &old.space, &old.session, &old.thread)
            .await;
        assert_eq!(status, 200, "{} {}: {body}", row.method, row.uri);
    }
    old.turn();
    for row in &rows {
        let no_space = spaces::mint_id(spaces::SPACE_PREFIX);
        let no_session = spaces::mint_id("sess-");
        let unknown = row.ask(&mut api, &no_space, &no_session, &old.thread).await;
        let place = row
            .ask(&mut api, &old.space, &old.session, &old.thread)
            .await;
        let what = format!("{} {}", row.method, row.uri);
        assert_eq!(place, unknown, "{what}");
        assert_eq!(place.0, 404, "{what}: {}", place.1);
    }
    assert!(api.asked.try_recv().is_err(), "something was started");
    let conn = old.store.connection.lock().unwrap();
    let count = |table: &str| -> i64 {
        conn.query_row(&format!("SELECT count(*) FROM {table}"), [], |r| r.get(0))
            .unwrap()
    };
    assert_eq!(
        (count("threads"), count("runs"), count("sessions")),
        (1, 0, 1)
    );
}

/// Table B and TA-R22: a snapshot of a machine in a place restores as one that doesn't exist,
/// for the app's owner too, and leaves no session row.
#[tokio::test]
async fn a_snapshot_of_a_place_is_not_found() {
    let old = Old::new();
    let mut api = Api::new(old.store.clone());
    let meta = crate::manager::SnapshotMetadata {
        snapshot_id: "snap-place".into(),
        session_id: old.session.clone(),
        workspace_id: old.space.clone(),
        parent_snapshot_id: None,
        kind: crate::manager::SnapshotKind::Cold,
        drive9_manifest_hash: "mh".into(),
        guest_cid: None,
        tap_name: None,
        netns: None,
        fc_version: None,
        created_at: 1,
    };
    old.store.record_snapshot(&meta).unwrap();
    let load = |id: &str| {
        let loaded = old.store.load_snapshot_for_owner(id, OWNER);
        loaded
            .map(|m| m.snapshot_id)
            .map_err(|e| format!("{e:?}").replace(id, "the-id"))
    };
    // Before the turn the owner has it, so it is refused for no other reason.
    assert_eq!(load("snap-place"), Ok("snap-place".into()));
    old.turn();
    assert!(load("snap-none").is_err());
    assert_eq!(load("snap-place"), load("snap-none"));

    for key in [KEY, OPERATOR] {
        let mut answers = Vec::new();
        for id in ["snap-place", "snap-none"] {
            let body = json!({"snapshotId": {"urn": id}, "newSessionId": {"urn": "sess-restored"}});
            let (status, body) = api.call(key, "POST", "/v1/sessions/restore", &body).await;
            answers.push((status, body.replace(id, "the-id")));
        }
        assert_eq!(answers[0], answers[1]);
        assert_eq!(answers[0].0, 404, "{}", answers[0].1);
    }
    assert!(old.store.load_session("sess-restored").is_err());
    assert!(api.asked.try_recv().is_err(), "something was started");
}

/// Table B, the list of a workspace's pages: empty, as for an id that doesn't exist. The page
/// itself has no `spaceId` (TA-R14).
#[tokio::test]
async fn a_place_has_no_list_of_pages_and_its_page_names_no_workspace() {
    let old = Old::new();
    let mut api = Api::new(old.store.clone());
    let listed = format!("/v1/pages?spaceId={}", old.space);
    let (_, before) = api.get(&listed).await;
    assert_eq!(
        before["pages"].as_array().map(Vec::len),
        Some(1),
        "{before}"
    );
    let (_, before) = api.get("/v1/pages").await;
    assert!(before.to_string().contains(&old.space), "{before}");
    old.turn();

    let unknown = spaces::mint_id(spaces::SPACE_PREFIX);
    let unknown = api.get(&format!("/v1/pages?spaceId={unknown}")).await;
    assert_eq!(api.get(&listed).await, unknown);
    let (status, body) = api.get("/v1/pages").await;
    assert_eq!(status, 200, "{body}");
    let body = body.to_string();
    assert!(body.contains(&old.page), "{body}");
    assert!(!body.contains(&old.space), "{body}");
    assert!(!body.contains("spaceId"), "{body}");
}

/// Table B, what has no route of its own: the reads of a run's start, the thread makers of a
/// hand-off, a request, a prepared chat and a background job, a schedule's or trigger's saved
/// place, an upgrade's binding and "Always allow".
/// TA-R23: the pin of a moved app stays, and a refresh starts no run and takes nothing.
#[tokio::test]
async fn a_pin_of_a_moved_app_is_not_refreshed_by_an_agent() {
    let old = Old::new();
    let mut api = Api::new(old.store.clone());
    let pin = json!({"kind": "page", "pageId": old.page});
    let (status, made) = api.call(KEY, "POST", "/v1/pins", &pin).await;
    assert_eq!(status, 201, "{made}");
    let made: Value = serde_json::from_str(&made).unwrap();
    let id = made["pinId"].as_str().unwrap().to_string();
    old.turn();

    let uri = format!("/v1/pins/{id}/refresh");
    let (status, body) = api.call(KEY, "POST", &uri, &Value::Null).await;
    assert_eq!(status, 422, "{body}");
    assert!(body.contains("not_refreshable"), "{body}");
    assert!(api.asked.try_recv().is_err());
    let pin = old.store.get_pin(OWNER, &id).unwrap().unwrap();
    assert_eq!(pin.refresh_state, "idle");
    let times = old.store.refresh_run_times_since(&id, 0).unwrap();
    assert!(times.is_empty(), "{times:?}");
}

/// Team-apps TA-R74: a colleague's refresh of a pin of a shared app answers 422 with a level and
/// 404 without one, and starts no run and takes nothing.
#[tokio::test]
async fn a_colleagues_pin_of_a_shared_app_is_not_refreshed_by_an_agent() {
    let old = Old::new();
    old.turn();
    let secret = "key-of-bob";
    old.store
        .create_user_with_role("bob", "bob", UserRole::Member)
        .unwrap();
    let scopes = default_scopes_for_role(UserRole::Member);
    old.store
        .create_api_key_owned(secret, "bob", secret, "User::\"bob\"", &scopes, "bob")
        .unwrap();
    let share = |audience: &str, people: &[String]| {
        let mut to = Audience::without_levels(audience, people);
        for person in &mut to.people {
            person.level = Some(Level::Use);
        }
        assert!(old.store.save_page_audience(OWNER, &old.page, &to).unwrap());
    };
    share("users", &["bob".to_string()]);
    let mut api = Api::new(old.store.clone());
    let pin = json!({"kind": "page", "pageId": old.page});
    let (status, made) = api.call(secret, "POST", "/v1/pins", &pin).await;
    assert_eq!(status, 201, "{made}");
    let made: Value = serde_json::from_str(&made).unwrap();
    let id = made["pinId"].as_str().unwrap().to_string();

    let uri = format!("/v1/pins/{id}/refresh");
    let (status, body) = api.call(secret, "POST", &uri, &Value::Null).await;
    assert_eq!(status, 422, "{body}");
    assert!(body.contains("not_refreshable"), "{body}");
    share("owner", &[]);
    let (status, body) = api.call(secret, "POST", &uri, &Value::Null).await;
    assert_eq!(status, 404, "{body}");
    assert!(body.contains("pin not found"), "{body}");

    assert!(api.asked.try_recv().is_err());
    let pin = old.store.get_pin("bob", &id).unwrap().unwrap();
    assert_eq!(pin.refresh_state, "idle");
    let times = old.store.refresh_run_times_since(&id, 0).unwrap();
    assert!(times.is_empty(), "{times:?}");
}

const SCHEDULER: &str = "scheduler";

/// A broker that may fire stored schedules and triggers.
fn approve_scheduler(store: &SqliteWorkflowStore) {
    let manifest = vam_spec::v1::CapabilityManifest {
        broker_id: SCHEDULER.into(),
        trust_tier: vam_spec::v1::TrustTier::FirstParty as i32,
        tools: vec![vam_spec::v1::ToolExport {
            tool_name: "schedule_create".into(),
            ..Default::default()
        }],
        run_request_permission: Some(vam_spec::v1::RunRequestPermission {
            grant_tools: vec!["schedule_create".into()],
            loop_guarded_tools: vec!["schedule_create".into()],
            surface: "schedule".into(),
            ..Default::default()
        }),
        ..Default::default()
    };
    store.upsert_hsp_broker_approval(&manifest).unwrap();
}

/// Fires a schedule that was stored with this place to run in. `Err` when the place is gone.
fn fire_stored(store: &Arc<SqliteWorkflowStore>, space: &str, thread: &str) -> Result<(), String> {
    use vam_spec::v1::DenyReason;
    let constraints = crate::grants::GrantConstraints {
        agent_urn: AGENT.into(),
        space_id: space.into(),
        thread_id: thread.into(),
        message: "water".into(),
        playbook_ref: None,
        inputs: json!({}),
        on_busy: "QUEUE".into(),
    };
    let (_, token) = store
        .insert_grant_credential(&crate::credentials::GrantInsert {
            name: "schedule".into(),
            owner_user_id: OWNER.into(),
            holder: format!("broker:{SCHEDULER}"),
            target_kind: "space".into(),
            target_id: space.into(),
            constraints_json: serde_json::to_string(&constraints).unwrap(),
            issued_via: "invoke".into(),
            source_run_id: None,
            tool_name: Some("schedule_create".into()),
            scopes: vec!["runs:start".into()],
            expires_at: 4_102_444_800,
        })
        .unwrap();
    let state = crate::api::decide::tests::app(store.clone());
    let request = vam_spec::v1::RequestRunTriggerRequest {
        run_grant: token,
        idempotency_key: spaces::mint_id("fire-"),
        kind: 1,
        ..Default::default()
    };
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let answer = runtime.block_on(crate::gateway::fire(&state, SCHEDULER, None, request));
    match DenyReason::try_from(answer.deny_reason) {
        Ok(DenyReason::TargetGone) => Err(format!("{:?}", answer.error)),
        _ => Ok(()),
    }
}

#[test]
fn every_way_in_by_function_is_not_found() {
    let old = Old::new();
    let store = &old.store;
    let other = store
        .create_space(OWNER, Some(AGENT), "o", "run", None)
        .unwrap()
        .space_id;
    let child = {
        let conn = store.connection.lock().unwrap();
        let origin = SubAgentOrigin {
            from_space_id: other,
            from_thread_id: "th_a".into(),
            from_run_id: "run-a".into(),
            started_by_agent_urn: AGENT.into(),
        };
        spaces::create_sub_agent_thread_in(&conn, OWNER, &old.space, "c", &origin)
            .unwrap()
            .thread_id
    };

    approve_scheduler(store);
    type Way<'a> = (&'a str, Box<dyn Fn(&str) -> Result<(), String> + 'a>);
    fn done<T, E: std::fmt::Debug>(got: Result<T, E>) -> Result<(), String> {
        got.map(drop).map_err(|e| format!("{e:?}"))
    }
    let thread = old.thread.as_str();
    let origin = || SubAgentOrigin {
        from_space_id: "sp_x".into(),
        from_thread_id: "th_x".into(),
        from_run_id: "run-x".into(),
        started_by_agent_urn: AGENT.into(),
    };
    let conn = || store.connection.lock().unwrap();
    let grant = |space: &str| {
        let manifest = vam_spec::v1::CapabilityManifest {
            broker_id: "vam.schedule".into(),
            run_request_permission: Some(vam_spec::v1::RunRequestPermission {
                grant_tools: vec!["schedule_create".into()],
                surface: "schedule".into(),
                ..Default::default()
            }),
            ..Default::default()
        };
        let facts = crate::grants::CallFacts {
            broker_id: "vam.schedule",
            tool: "schedule_create",
            run_id: "run-x",
            owner: OWNER,
            calling_agent: AGENT,
            calling_space_fallback: "",
            session_id: "sess-x",
        };
        let arg = json!({"message": "water", "workspace": {"mode": "ID", "id": space}});
        done(crate::grants::check_call(
            store,
            &manifest,
            &facts,
            Some(arg),
        ))
    };
    let place = |space: &str, thread_id: &str| {
        done(spaces::resolve_place(
            store,
            &PlaceRequest {
                owner: OWNER,
                space_id: space,
                thread_id,
                thread_label: "t",
                space_label: "",
                agent_urn: Some(AGENT),
                kind: spaces::DefaultKind::Released,
                job_id: None,
            },
        ))
    };
    let ways: Vec<Way> = vec![
        ("get_space", Box::new(|s| done(store.get_space(OWNER, s)))),
        (
            "get_thread",
            Box::new(|s| done(store.get_thread(OWNER, s, thread))),
        ),
        (
            "space_for_route",
            Box::new(|s| done(spaces::space_for_route(store, OWNER, s))),
        ),
        (
            "space_for_thread_read",
            Box::new(|s| done(spaces::space_for_thread_read(store, OWNER, s))),
        ),
        (
            "readable_thread, for voice",
            Box::new(|s| done(crate::voice_fix::readable_thread(store, OWNER, s, thread))),
        ),
        ("resolve_place, a new thread", Box::new(|s| place(s, ""))),
        ("resolve_place, a thread", Box::new(|s| place(s, thread))),
        (
            "create_thread",
            Box::new(|s| done(store.create_thread(OWNER, s, "n", "run"))),
        ),
        (
            "list_thread_rows",
            Box::new(|s| done(store.list_thread_rows(OWNER, s))),
        ),
        (
            "rename_space",
            Box::new(|s| done(store.rename_space(OWNER, s, "n"))),
        ),
        (
            "rename_thread",
            Box::new(|s| done(store.rename_thread(OWNER, s, thread, "n"))),
        ),
        (
            "a hand-off's thread",
            Box::new(|s| {
                done(spaces::create_sub_agent_thread_in(
                    &conn(),
                    OWNER,
                    s,
                    "n",
                    &origin(),
                ))
            }),
        ),
        (
            "a background job's thread",
            Box::new(|s| {
                done(spaces::create_background_thread_in(
                    &conn(),
                    OWNER,
                    s,
                    "n",
                    &origin(),
                ))
            }),
        ),
        (
            "a prepared chat",
            Box::new(|s| {
                done(spaces::create_prepared_thread_in(
                    &conn(),
                    OWNER,
                    s,
                    "n",
                    "th_x",
                    "run-x",
                ))
            }),
        ),
        (
            "a request's thread",
            Box::new(|s| {
                done(spaces::create_request_thread_in(
                    &conn(),
                    OWNER,
                    s,
                    "n",
                    &spaces::mint_id("rq_"),
                ))
            }),
        ),
        ("a schedule's or trigger's place", Box::new(grant)),
        (
            "a stored schedule or trigger that fires",
            Box::new(|s| fire_stored(store, s, thread)),
        ),
        (
            "bind_space_agent",
            Box::new(|s| done(store.bind_space_agent(OWNER, s, AGENT))),
        ),
        (
            "Always allow",
            Box::new(|s| {
                done(crate::saved_choices::save_choice_tx(
                    &conn(),
                    OWNER,
                    s,
                    "tool:x",
                    crate::saved_choices::Decision::Allow,
                    "ap_1",
                ))
            }),
        ),
    ];
    for (what, way) in &ways {
        assert_eq!(way(&old.space), Ok(()), "before the turn: {what}");
    }
    assert!(store
        .find_child_thread(OWNER, AGENT, &child)
        .unwrap()
        .is_some());
    old.turn();
    let runs = || -> i64 {
        let sql = "SELECT COUNT(*) FROM runs";
        conn().query_row(sql, [], |r| r.get(0)).unwrap()
    };
    let started = runs();
    for (what, way) in &ways {
        let unknown = spaces::mint_id(spaces::SPACE_PREFIX);
        let refused = way(&unknown).map_err(|e| e.replace(&unknown, "the-id"));
        let place = way(&old.space).map_err(|e| e.replace(&old.space, "the-id"));
        assert_eq!(place, refused, "{what}");
    }
    assert!(fire_stored(store, &old.space, thread).is_err());
    assert_eq!(runs(), started);
    // What says nothing for an unknown id says nothing for a place either, and changes nothing.
    assert!(store
        .find_child_thread(OWNER, AGENT, &child)
        .unwrap()
        .is_none());
    let touched = || -> i64 {
        conn()
            .query_row(
                "SELECT last_active_at FROM spaces WHERE space_id = ?1",
                params![old.space],
                |r| r.get(0),
            )
            .unwrap()
    };
    sql(store, "UPDATE spaces SET last_active_at = 7");
    store.touch_space(OWNER, &old.space).unwrap();
    assert_eq!(touched(), 7);
}

/// A workspace, and the place that one of its apps moved to.
struct Moved {
    store: Arc<SqliteWorkflowStore>,
    space: String,
    place: String,
    page: String,
}

impl Moved {
    fn new() -> Self {
        let store = person();
        let space = store
            .default_space(OWNER, Some(AGENT), spaces::DefaultKind::Released, "Work")
            .unwrap()
            .space_id;
        let page = publish(&store, &space, "snacks");
        let place = new_place_id();
        make_place_in(&store.connection.lock().unwrap(), &place, OWNER, &page).unwrap();
        sql(
            &store,
            &format!("UPDATE pages SET space_id = '{place}' WHERE page_id = '{page}'"),
        );
        Self {
            store,
            space,
            place,
            page,
        }
    }
}

fn ids(spaces: &[crate::spaces::SpaceRow]) -> Vec<&str> {
    spaces.iter().map(|s| s.space_id.as_str()).collect()
}

/// Table A: the list of workspaces, an App's workspaces, and an agent's default.
#[test]
fn a_place_is_in_no_list_of_workspaces_and_is_no_default() {
    let moved = Moved::new();
    let store = &moved.store;
    let listed = store.list_spaces(OWNER, None, None, 100).unwrap();
    assert_eq!(ids(&listed), [moved.space.as_str()]);

    // A place has no agent and no App, so nothing that goes by either reaches it.
    let home = |id: &str| -> (Option<String>, Option<String>) {
        store
            .connection
            .lock()
            .unwrap()
            .query_row(
                "SELECT agent_urn, app_id FROM spaces WHERE space_id = ?1",
                params![id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap()
    };
    assert_eq!(home(&moved.place), (None, None));

    // The queries leave a place out by what it is, whatever its row holds.
    let app = store
        .create_shared_app_once(OWNER, "k", "n", AGENT, "1.0.0")
        .unwrap()
        .app_id;
    let (of_app, _) = store
        .get_or_create_app_space(OWNER, &app, "c", "l", true)
        .unwrap();
    let other = "urn:vam:agent:local.vam.dev/acme/other";
    sql(
        store,
        &format!(
            "UPDATE spaces SET agent_urn = '{other}', is_default = 1 WHERE space_id = '{}'",
            moved.place
        ),
    );
    let found = |kind| store.find_default_space(OWNER, other, kind).unwrap();
    assert!(found(spaces::DefaultKind::Released).is_none());
    assert!(found(spaces::DefaultKind::Draft).is_none());
    assert!(store.default_space_ids(OWNER, other).unwrap().is_empty());
    let of_the_app = || store.list_app_spaces(OWNER, &app, None, 100).unwrap();
    assert_eq!(ids(&of_the_app()), [of_app.space_id.as_str()]);
    sql(
        store,
        &format!(
            "UPDATE spaces SET app_place_of = 'pg_x' WHERE space_id = '{}'",
            of_app.space_id
        ),
    );
    assert!(of_the_app().is_empty());

    // "me": a picked workspace that became a place is a stale pick.
    let primary = || crate::primary_agent::resolve_primary(store, OWNER, false).unwrap();
    store
        .set_user_primary(OWNER, Some((AGENT, Some(&moved.space))))
        .unwrap();
    assert_eq!(primary().unwrap().space_id.as_ref(), Some(&moved.space));
    store
        .set_user_primary(OWNER, Some((AGENT, Some(&moved.place))))
        .unwrap();
    assert!(primary().is_none());
}

/// Table A, the saved choices and the notices about an app's data: neither names a place.
#[test]
fn notices_and_saved_choices_name_no_place() {
    let moved = Moved::new();
    let store = &moved.store;
    sql(
        store,
        &format!(
            "INSERT INTO tool_choices (choice_id, space_id, run_id, target, decision, created_at, approval_id) \
             VALUES ('c1', '{}', '', 'tool:x', 'allow', 1, 'ap_1');
             UPDATE spaces SET agent_urn = '{AGENT}' WHERE space_id = '{}';",
            moved.place, moved.place
        ),
    );
    assert!(store.list_saved_choices(OWNER, AGENT).unwrap().is_empty());
    sql(
        store,
        &format!(
            "UPDATE spaces SET agent_urn = NULL WHERE space_id = '{}'",
            moved.place
        ),
    );

    let told = |who: &str| {
        store
            .list_notifications(who, &Default::default(), None, 10)
            .unwrap()
    };
    store.tell_about_app_data(&moved.page, crate::data_sets::State::Unreadable);
    let notices = told(OWNER);
    assert_eq!(notices.len(), 1);
    assert_eq!(notices[0].space_id, None);
    let words = format!("{:?}", notices[0]);
    assert!(notices[0].title.contains("snacks"), "{words}");
    assert!(!words.contains(&moved.place), "{words}");

    sql(
        store,
        &format!(
            "INSERT INTO data_removals (space_id, page_id, owner_user_id, kind, state, who, \
             created_at, failed_tries) \
             VALUES ('{}', '{}', '{OWNER}', 'app', 'started', '{OWNER}', 1, 99)",
            moved.place, moved.page
        ),
    );
    store.tell_of_stuck_removal(&moved.place, Some(&moved.page), "disk_full");
    for who in [OWNER, "opal"] {
        let notices = told(who);
        let stuck = notices.iter().find(|n| n.kind.contains("removal"));
        let stuck = stuck.unwrap_or_else(|| panic!("{who} was not told: {notices:?}"));
        let words = format!("{stuck:?}");
        assert_eq!(stuck.space_id, None, "{words}");
        assert!(stuck.body.contains(&moved.page), "{words}");
        assert!(!words.contains(&moved.place), "{words}");
    }
}

/// Table A, the list of sessions, and table B, a session by id: a full page of 50 stays full
/// with sessions of places between.
#[tokio::test]
async fn a_full_page_of_sessions_has_no_session_of_a_place() {
    let moved = Moved::new();
    let store = &moved.store;
    let start = |id: String, space: &str| {
        store
            .create_app_session(&id, &id, &id, space, OWNER, usize::MAX >> 1)
            .unwrap();
    };
    for i in 0..60 {
        start(format!("sess-ws-{i:02}"), &format!("ws-{i}"));
        // One place holds one live session, so each gets an ended one before the next.
        start(format!("sess-place-{i:02}"), &moved.place);
        sql(
            store,
            &format!(
                "UPDATE sessions SET observed_state = 'TERMINATED' \
                 WHERE session_id = 'sess-place-{i:02}'"
            ),
        );
    }
    let page = store.load_sessions_page_for_owner(OWNER, 50, None).unwrap();
    assert_eq!(page.len(), 50);
    assert!(page.iter().all(|s| s.workspace_id != moved.place));
    assert!(store
        .load_session_for_owner("sess-place-00", OWNER)
        .is_err());

    let mut api = Api::new(store.clone());
    let (status, listed) = api.get("/v1/sessions?limit=50").await;
    assert_eq!(status, 200, "{listed}");
    assert_eq!(listed["sessions"].as_array().map(Vec::len), Some(50));
    assert!(!listed.to_string().contains("sess-place-"), "{listed}");
    assert!(!listed.to_string().contains(&moved.place), "{listed}");
}

/// TA-1.3: a node from before gets the column and the table, on this start and the next; one app
/// has one place; and a restart gives a place no agent and no App.
#[test]
fn an_old_database_opens_twice_and_an_app_has_one_place() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("vam.db");
    let open = || SqliteWorkflowStore::open(&path).unwrap();
    sql(
        &open(),
        "DROP INDEX idx_spaces_app_place;
         DROP TABLE app_copies;
         ALTER TABLE spaces DROP COLUMN app_place_of;",
    );
    drop(open());
    let store = open();
    let (place, link) = {
        let conn = store.connection.lock().unwrap();
        let place = new_place_id();
        make_place_in(&conn, &place, OWNER, "pg_1").unwrap();
        assert!(make_place_in(&conn, &new_place_id(), OWNER, "pg_1").is_err());
        assert!(make_place_in(&conn, &new_place_id(), OWNER, "pg_2").is_ok());
        let link = Link {
            space_id: "sp_old".into(),
            path: "apps/snacks".into(),
            page_id: "pg_1".into(),
            base_version: 3,
            made_at: 7,
        };
        add_link_in(&conn, &link).unwrap();
        // The same folder, for an app that came after the first was deleted.
        add_link_in(
            &conn,
            &Link {
                page_id: "pg_2".into(),
                made_at: 8,
                ..link.clone()
            },
        )
        .unwrap();
        assert!(add_link_in(&conn, &link).is_err());
        (place, link)
    };
    drop(store);
    drop(open());
    let store = open();
    // The start's step that gives a workspace its App finds no agent here.
    let filled = crate::apps::fill_personal_apps(&store.connection.lock().unwrap());
    assert_eq!(filled.unwrap(), 0);
    assert!(store.is_app_place(&place).unwrap());
    assert_eq!(store.link_of_page("pg_1").unwrap(), Some(link));
    assert_eq!(store.link_of_page("pg_3").unwrap(), None);
    assert_eq!(store.links_of_space("sp_old").unwrap().len(), 2);
    let row: (Option<String>, Option<String>, String) = store
        .connection
        .lock()
        .unwrap()
        .query_row(
            "SELECT agent_urn, app_id, owner_user_id FROM spaces WHERE space_id = ?1",
            params![place],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .unwrap();
    assert_eq!(row, (None, None, OWNER.to_string()));
}

/// TA-R11: only the app's own place is given for its page.
#[test]
fn a_page_reaches_its_own_place_and_no_other() {
    let moved = Moved::new();
    let store = &moved.store;
    let mut page = store.get_page_any_owner(&moved.page).unwrap().unwrap();
    let home = store.home_of_page(&page).unwrap();
    assert!(home.is_place);
    assert_eq!(home.space.space_id, moved.place);
    page.page_id = "pg_other".into();
    assert!(store.home_of_page(&page).is_err());
    page.page_id = moved.page.clone();
    // A page read before it was passed on still finds its place (TA-R201): the callers check
    // the person.
    page.owner_user_id = "opal".into();
    assert!(store.home_of_page(&page).unwrap().is_place);
    page.owner_user_id = OWNER.into();
    page.space_id = moved.space.clone();
    assert!(!store.home_of_page(&page).unwrap().is_place);
    // A workspace is its owner's alone.
    page.owner_user_id = "opal".into();
    assert!(store.home_of_page(&page).is_err());
}

/// TA-R12 and table B's restore, on a node whose manager runs, with a stand-in for the VM.
mod machine {
    use std::sync::{Arc, MutexGuard};

    use vam_core::{CidAllocator, MockVmm};
    use vam_network::NetResourcePool;

    use super::*;
    use crate::app_call::{
        self, machine_for_open, may_press, NotNow, SessionNeed, OPEN_CAP, SESSION_CAP,
    };
    use crate::data_sets::test_node::Node;
    use crate::data_sets::tests::{publish_app, SPACE};
    use crate::page_share::Level;

    /// The owner of what `publish_app` publishes.
    const APP_OWNER: &str = "alice";

    /// An app without data, published in a workspace and then in its place.
    struct Rig {
        node: Node,
        manager: SessionManager,
        place: String,
        page: String,
        _loop: tokio::task::JoinHandle<()>,
        _guests: tokio::task::JoinHandle<()>,
        _env: MutexGuard<'static, ()>,
    }

    fn rig() -> Rig {
        let env = crate::skill_packages::DRIVE9_ENV_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let _ = crate::signing::install(crate::signing::NodeKeys::ephemeral());
        let node = Node::new();
        let root = node.wm.layout().workspaces_dir();
        std::env::set_var("VAM_DRIVE9_ROOT", root.parent().unwrap());
        app_call::test_layout::set(Some(node.wm.layout().clone()));
        crate::node_base::hold_for_test("vam/base:2");
        let store = node.store.clone();
        store.initialize_catalog_schema().unwrap();
        let _ = store.create_user_with_role(APP_OWNER, APP_OWNER, UserRole::Publisher);
        let page = publish_app(&store, node.wm.layout(), SPACE, "bills", None);
        let place = new_place_id();
        make_place_in(&store.connection.lock().unwrap(), &place, APP_OWNER, &page).unwrap();
        sql(
            &store,
            &format!("UPDATE pages SET space_id = '{place}' WHERE page_id = '{page}'"),
        );
        let cids = Arc::new(CidAllocator::default());
        let factory: crate::VmmFactory = Arc::new(|_, _| Box::new(MockVmm::new()));
        let (manager, commands) = SessionManager::new(store.clone(), cids.clone(), factory.clone());
        let running = tokio::spawn(crate::manager::run_manager_loop(
            store.clone(),
            SecretsVault::for_tests(store),
            cids,
            factory,
            node.wm.clone(),
            Arc::new(crate::session::ToolCatalogCache::new()),
            Arc::new(NetResourcePool::for_tests()),
            commands,
            vam_telemetry::TelemetryCapture::default(),
        ));
        let guests = guests_of(node.store.clone(), place.clone());
        Rig {
            node,
            manager,
            place,
            page,
            _loop: running,
            _guests: guests,
            _env: env,
        }
    }

    /// The guests of the machines that start in `place`: each registers once, as a booted one.
    fn guests_of(store: Arc<SqliteWorkflowStore>, place: String) -> tokio::task::JoinHandle<()> {
        tokio::spawn(async move {
            let mut registered = std::collections::HashSet::new();
            loop {
                let starting: Vec<(String, u32)> = {
                    let conn = store.connection.lock().unwrap();
                    let mut stmt = conn
                        .prepare(
                            "SELECT vm_id, guest_cid FROM sessions \
                             WHERE workspace_id = ?1 AND guest_cid IS NOT NULL",
                        )
                        .unwrap();
                    let rows = stmt.query_map(params![place], |r| Ok((r.get(0)?, r.get(1)?)));
                    rows.unwrap().map(Result::unwrap).collect()
                };
                for (vm_id, cid) in starting {
                    if registered.contains(&vm_id) {
                        continue;
                    }
                    let socket = format!("/tmp/vam-vsock-{vm_id}.socket_52");
                    if let Ok(stream) = tokio::net::UnixStream::connect(socket).await {
                        let _ = vam_vsock::run_guest_registration(stream, &vm_id, cid).await;
                        registered.insert(vm_id);
                    }
                }
                tokio::time::sleep(std::time::Duration::from_millis(20)).await;
            }
        })
    }

    /// The names of the skill folders of a machine that are those of connectors, as staged and
    /// as the guest gets them.
    fn connector_skills(rig: &Rig, session: &str) -> Vec<String> {
        let dir = rig.node.wm.layout().session_dir(session);
        let mut found = Vec::new();
        for folder in ["catalog-skills", "materialized/skills"] {
            let Ok(entries) = std::fs::read_dir(dir.join(folder)) else {
                continue;
            };
            let names = entries.map(|e| e.unwrap().file_name().into_string().unwrap());
            found.extend(
                names
                    .filter(|name| name.starts_with("mcp-"))
                    .map(|name| format!("{folder}/{name}")),
            );
        }
        found.sort();
        found
    }

    /// TA-R12, "Safety": a machine in a place gets no file of the owner's connectors. A machine
    /// of the owner anywhere else gets them as before.
    #[tokio::test]
    async fn a_machine_in_a_place_has_no_files_of_the_owners_connectors() {
        let rig = rig();
        let store = rig.node.store.clone();
        let tool = crate::mcp_client::McpTool {
            name: "create_ticket".into(),
            input_schema: json!({ "type": "object" }),
            ..Default::default()
        };
        store
            .upsert_mcp_connection(
                crate::secrets::SecretScope::User,
                APP_OWNER,
                "tickets",
                "https://mcp.example.com/v1",
                "tickets/auth-header",
                &[],
                &[tool],
                crate::mcp_registry::McpAuthMode::Static,
                None,
            )
            .unwrap();
        let session = rig.open("app-open-1", OPEN_CAP).await.expect("a machine");
        assert_eq!(connector_skills(&rig, &session), Vec::<String>::new());
        rig.end(&session);

        let _guests = guests_of(store, SPACE.to_string());
        let agent = {
            let page = rig.node.store.get_page_any_owner(&rig.page).unwrap();
            let app = |p: &crate::pages::PageRow| p.kind == "app";
            let page = page.unwrap();
            may_press(&rig.node.store, &page, APP_OWNER, Level::Use, app)
                .unwrap()
                .agent
        };
        let need = SessionNeed {
            store: &rig.node.store,
            manager: &rig.manager,
            space_id: SPACE,
            owner: APP_OWNER,
            agent: &agent,
            label: "app-open-2".to_string(),
            cap: OPEN_CAP,
        };
        let other = match machine_for_open(&need).await {
            Ok(target) => target.session_id,
            Err(_) => panic!("a machine outside the place"),
        };
        assert_eq!(
            connector_skills(&rig, &other),
            [
                "catalog-skills/mcp-tickets",
                "materialized/skills/mcp-tickets"
            ]
        );
    }

    impl Rig {
        /// The machine an open gets, by the gate that a press and an open pass.
        async fn open(&self, label: &str, cap: usize) -> Result<String, (u16, String)> {
            let store = &self.node.store;
            let page = store.get_page_any_owner(&self.page).unwrap().unwrap();
            let app = |p: &crate::pages::PageRow| p.kind == "app";
            let may = may_press(store, &page, APP_OWNER, Level::Use, app)
                .map_err(|r| (r.http_status, r.body.to_string()))?;
            let need = SessionNeed {
                store,
                manager: &self.manager,
                space_id: &self.place,
                owner: &may.owner,
                agent: &may.agent,
                label: label.to_string(),
                cap,
            };
            match machine_for_open(&need).await {
                Ok(target) => Ok(target.session_id),
                Err(NotNow::No(reply)) => Err((
                    reply.http_status,
                    reply.error_code().unwrap_or_default().to_string(),
                )),
                Err(NotNow::Later) => Err((0, "later".into())),
            }
        }

        fn end(&self, session: &str) {
            self.node.close(session);
            self.node.wm.release_lock(&self.place, session).unwrap();
        }
    }

    #[tokio::test]
    async fn a_machine_in_a_place_has_the_nodes_image_and_size_the_apps_folder_and_no_agent() {
        let rig = rig();
        let store = rig.node.store.clone();
        // What `vamd` recorded once on a node that has been upgraded since: an agent version from
        // before images boots it, and a place doesn't.
        store.record_legacy_default_image("vam/node:1").unwrap();
        let session = rig.open("app-open-1", OPEN_CAP).await.expect("a machine");
        let row = store.load_session(&session).unwrap();
        assert_eq!(row.workspace_id, rig.place);
        assert_eq!(row.observed_state, crate::session::ObservedState::Running);
        assert_eq!(store.session_origin(&session).unwrap(), "app");
        // The label a caller could be told does not replay this session.
        assert!(store
            .find_session_by_idempotency_key(APP_OWNER, "app-open-1")
            .unwrap()
            .is_none());
        // The node's own image in the default size.
        let image = store
            .session_image(&session)
            .unwrap()
            .expect("an image row");
        let size = crate::vm_size::SizeClasses::from_env()
            .resolve_floor(None, crate::node_base::image_floor("vam/base:2"));
        assert_eq!(image.image, "vam/base:2");
        assert_eq!(
            (image.vcpu, image.mem_mib),
            (size.size.vcpu, size.size.mem_mib)
        );
        // No agent: so no agent's skills, tools, secrets or connections. An app session's egress
        // is closed by its origin (`brokers.rs`).
        assert_eq!(store.find_agent_urn_for_session(&session).unwrap(), None);
        let identity =
            crate::manager::resolve_session_identity(&store, &session, &rig.place).unwrap();
        assert!(
            matches!(identity, crate::manager::AgentIdentity::Unresolved),
            "{identity:?}"
        );
        // The app's folder is there, and nothing else: no example files.
        let files = rig.node.wm.layout().session_dir(&session);
        let files = files.join("materialized").join("workspace");
        let names = |dir: &std::path::Path| -> Vec<String> {
            let entries = std::fs::read_dir(dir).unwrap();
            let mut names: Vec<String> = entries
                .map(|e| e.unwrap().file_name().into_string().unwrap())
                .filter(|name| !name.starts_with('.') && name != "PLAN.md")
                .collect();
            names.sort();
            names
        };
        assert_eq!(names(&files), ["apps"]);
        assert_eq!(names(&files.join("apps")), ["bills"]);
        assert!(names(&files.join("apps/bills")).is_empty());

        // Asleep after 5 minutes, as any app's machine.
        let idle = |later: i64| {
            let now = crate::spaces::now() + later;
            let secs = crate::app_idle::DEFAULT_APP_IDLE_SECS;
            let idle = store.idle_app_sessions(now, secs, Some(&session)).unwrap();
            idle.len()
        };
        assert_eq!((idle(200), idle(301)), (0, 1));
    }

    /// 56 places of the node for an open and 64 for a press, and a line of its own.
    #[tokio::test]
    async fn a_place_has_the_limits_of_any_apps_machine_and_a_line_of_its_own() {
        let rig = rig();
        let store = rig.node.store.clone();
        let take = |from: usize, to: usize| {
            for i in from..to {
                let id = format!("other-{i}");
                store
                    .create_app_session(&id, &id, &id, &id, APP_OWNER, usize::MAX >> 1)
                    .unwrap();
            }
        };
        let full = (503, "node_full".to_string());
        take(0, OPEN_CAP);
        assert_eq!(rig.open("app-open-1", OPEN_CAP).await, Err(full.clone()));
        let pressed = rig.open("app-call-1", SESSION_CAP).await.expect("the 57th");
        rig.end(&pressed);
        take(OPEN_CAP, SESSION_CAP);
        assert_eq!(rig.open("app-call-2", SESSION_CAP).await, Err(full));

        // A full line in the old workspace doesn't matter to the place.
        let queues = crate::app_queue::queues();
        let line = async |space: String| {
            let turn = queues.call_turn(&space).await.unwrap();
            let waiting: Vec<_> = (0..crate::app_queue::MAX_WAITING)
                .map(|_| {
                    let space = space.clone();
                    tokio::spawn(async move { queues.call_turn(&space).await.map(drop) })
                })
                .collect();
            while queues.waiting(&space) < crate::app_queue::MAX_WAITING {
                tokio::task::yield_now().await;
            }
            assert!(queues.call_turn(&space).await.is_err(), "{space}");
            (turn, waiting)
        };
        let old = line(SPACE.to_string()).await;
        let until = tokio::time::Instant::now();
        drop(
            queues
                .open_turn(&rig.place, until)
                .await
                .expect("its own line"),
        );
        // Its own line is free of the old one's. (A place's own rules are `place_turn`'s.)
        let own = line(rig.place.clone()).await;
        for (turn, waiting) in [old, own] {
            drop(turn);
            for call in waiting {
                call.await.unwrap().unwrap();
            }
        }
    }

    /// TA-R12: the rate of a person's presses on one app is the same in a place.
    #[tokio::test]
    async fn presses_in_a_place_are_held_to_the_rate_of_any_app() {
        let rig = rig();
        let store = rig.node.store.clone();
        let manifest = json!({
            "v": 1, "format": "blocks/1", "page": "page.blocks",
            "handler": { "command": ["python3", "handler.py"], "timeoutSecs": 10 },
            "actions": { "add": {
                "askFirst": false,
                "input": { "by": { "type": "integer", "required": true } }
            } }
        });
        let files = [("page.json".to_string(), manifest.to_string().into_bytes())];
        let stored =
            crate::page_publish::store_files(rig.node.wm.layout(), &rig.place, &files, 1).unwrap();
        store
            .publish_page_version(&NewVersion {
                owner_user_id: APP_OWNER,
                space_id: &rig.place,
                path: "apps/bills/page.json",
                kind: "app",
                title: "bills",
                size: None,
                refresh_note: None,
                agent_urn: AGENT,
                agent_version: "1.0.0",
                thread_id: "",
                manifest_hash: &stored.manifest_hash,
                source_manifest: None,
                run_id: "run-2",
                call_id: "",
                bytes_total: stored.bytes_total,
                asset_count: stored.asset_count,
                clean_report: "[]",
                published_by: None,
                made_from: None,
            })
            .unwrap();
        let press = async |key: String| {
            let reply = app_call::handle(app_call::CallJob {
                store: store.clone(),
                manager: rig.manager.clone(),
                page: store.get_page_any_owner(&rig.page).unwrap().unwrap(),
                caller: APP_OWNER.into(),
                key: Some(key),
                action: "add".into(),
                // Refused for its input after it is counted, so no machine is needed.
                input: json!({}),
                at: None,
                version: None,
            })
            .await;
            let code = reply.error_code().unwrap_or_default().to_string();
            (reply.http_status, code)
        };
        for i in 0..10 {
            let pressed = press(format!("press-{i}")).await;
            assert_eq!(pressed, (400, "input_invalid".to_string()), "press {i}");
        }
        // One comes back every 2 s, so a slow machine may let a few more through.
        let limited = (429, "rate_limited".to_string());
        let mut refused = false;
        for i in 10..20 {
            refused = refused || press(format!("press-{i}")).await == limited;
        }
        assert!(refused);
    }
}

/// A row of either kind, as a copy would store it.
fn link_row(store: &SqliteWorkflowStore, row: (&str, &str, &str, i64), kind: &str, state: &str) {
    let (space, path, page, made_at) = row;
    let conn = store.connection.lock().unwrap();
    conn.execute(
        "INSERT INTO app_copies (space_id, path, page_id, base_version, made_at, kind, state) \
         VALUES (?1, ?2, ?3, 1, ?4, ?5, ?6)",
        rusqlite::params![space, path, page, made_at, kind, state],
    )
    .unwrap();
}

fn count(store: &SqliteWorkflowStore, query: &str) -> i64 {
    let conn = store.connection.lock().unwrap();
    conn.query_row(query, [], |r| r.get(0)).unwrap()
}

/// TA-R152: every rule about an app that left a workspace reads `moved` only, and only
/// `linked_app` sees a copy.
#[test]
fn only_linked_app_reads_the_link_of_a_copy() {
    let store = SqliteWorkflowStore::in_memory().unwrap();
    let page = publish(&store, "sp_place", "snacks");
    link_row(&store, ("sp_old", "apps/snacks", &page, 7), "moved", "made");
    // Later than the move, so a reader of the last link would take it.
    link_row(
        &store,
        ("sp_mate", "apps/snacks-2", &page, 9),
        "copy",
        "being_made",
    );

    assert_eq!(store.moved_from().unwrap(), ["sp_old"]);
    assert!(store.links_of_space("sp_mate").unwrap().is_empty());
    assert!(store.moved_data_folders("sp_mate").unwrap().is_empty());
    assert!(store.marked_folders("sp_mate").unwrap().is_empty());
    assert_eq!(
        store.link_of_page(&page).unwrap().unwrap().space_id,
        "sp_old"
    );

    let linked = |space, folder| store.linked_app(space, folder).unwrap();
    let copy = linked("sp_mate", "apps/snacks-2").unwrap();
    assert!(copy.copy && copy.being_made && copy.link.page_id == page);
    let moved = linked("sp_old", "apps/snacks").unwrap();
    assert!(!moved.copy && !moved.being_made);
    assert!(linked("sp_mate", "apps/snacks").is_none());
    sql(
        &store,
        "INSERT INTO background_jobs (job_id, owner_user_id, agent_urn, main_space_id,
             main_thread_id, parent_run_id, copy_space_id, copy_thread_id, run_id, title, state,
             created_at)
         VALUES ('job', 'alice', 'a', 'sp_mate', 'th', 'r', 'sp_job', 'th2', 'r2', 't', 'running',
             1)",
    );
    assert!(linked("sp_job", "apps/snacks-2").is_some());

    // TA-R144: a folder with a link to a dead app and one to a living one is the living one's.
    link_row(
        &store,
        ("sp_mate", "apps/snacks-2", "pg_dead", 11),
        "copy",
        "made",
    );
    assert_eq!(
        linked("sp_mate", "apps/snacks-2").unwrap().link.page_id,
        page
    );
}

/// TA-R144: the links of copies go with the app and with the workspace; the `moved` ones stay.
/// A colleague's workspace takes nothing of the app along.
#[test]
fn a_copys_link_goes_with_the_app_and_with_its_workspace() {
    let store = SqliteWorkflowStore::in_memory().unwrap();
    let page = publish(&store, "sp_place", "snacks");
    link_row(&store, ("sp_old", "apps/snacks", &page, 7), "moved", "made");
    link_row(&store, ("sp_mate", "apps/snacks", &page, 8), "copy", "made");
    link_row(
        &store,
        ("sp_other", "apps/snacks", &page, 9),
        "copy",
        "made",
    );
    let copies = "SELECT COUNT(*) FROM app_copies WHERE kind = 'copy'";
    let chats = "SELECT COUNT(*) FROM pages WHERE origin_thread_id = 'th_1'";

    let conn = store.connection.lock().unwrap();
    crate::app_retention::erase_space_rows(&conn, "sp_mate").unwrap();
    drop(conn);
    assert_eq!(count(&store, copies), 1);
    assert_eq!(count(&store, chats), 1, "the app's chat is the owner's");
    assert!(store.get_page_any_owner(&page).unwrap().is_some());

    crate::pages::delete_page_rows(&store.connection.lock().unwrap(), &page).unwrap();
    assert_eq!(count(&store, copies), 0);
    assert_eq!(count(&store, "SELECT COUNT(*) FROM app_copies"), 1);
    assert!(store.linked_app("sp_old", "apps/snacks").unwrap().is_none());
}

/// TA-5.3: a link from before the kinds is a moved app's.
#[test]
fn a_link_from_before_is_a_moved_one() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("vam.db");
    let open = || SqliteWorkflowStore::open(&path).unwrap();
    sql(
        &open(),
        "DROP TABLE app_copies;
         CREATE TABLE app_copies (space_id TEXT NOT NULL, path TEXT NOT NULL,
             page_id TEXT NOT NULL, base_version INTEGER NOT NULL, made_at INTEGER NOT NULL,
             PRIMARY KEY (space_id, path, page_id));
         INSERT INTO app_copies VALUES ('sp_old', 'apps/snacks', 'pg_1', 3, 7);",
    );
    let store = open();
    assert_eq!(store.links_of_space("sp_old").unwrap().len(), 1);
    assert_eq!(store.moved_from().unwrap(), ["sp_old"]);
}
