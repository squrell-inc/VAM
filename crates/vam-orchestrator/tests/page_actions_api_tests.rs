//! `POST /v1/pages/{pageId}/actions/{name}/start` (OA-R7 to OA-R15, OA-R30) and the `effects`
//! names on `GET /v1/pages/{id}` (OA-R6). No VM runs here and nothing is sent to a tool: start
//! only writes the `awaiting_confirm` record.

use std::sync::atomic::AtomicBool;
use std::sync::Arc;

use axum::body::Body;
use axum::http::{Request, StatusCode};
use serde_json::{json, Value};
use tower::ServiceExt;
use vam_core::{CidAllocator, MockVmm};
use vam_orchestrator::api::auth::ControlPlanePdp;
use vam_orchestrator::api::{self, AppState};
use vam_orchestrator::keys::{mint_api_key_secret, MEMBER_SCOPES};
use vam_orchestrator::manager::{ManagerCommand, SessionManager};
use vam_orchestrator::mcp_client::McpTool;
use vam_orchestrator::mcp_registry::McpAuthMode;
use vam_orchestrator::page_publish::store_files;
use vam_orchestrator::pages::NewVersion;
use vam_orchestrator::secrets::{SecretScope, SecretsVault};
use vam_orchestrator::users::UserRole;
use vam_orchestrator::workflow::SqliteWorkflowStore;
use vam_orchestrator::VmmFactory;
use vam_spec::v1::{AgentSpec, ResourceId, Version};

const AGENT: &str = "urn:vam:agent:local.vam.dev/acme/app-agent";

struct World {
    app: axum::Router,
    store: Arc<SqliteWorkflowStore>,
    _dir: tempfile::TempDir,
    _root_lock: std::sync::MutexGuard<'static, ()>,
}

static ROOT_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// A world whose session manager answers every boot with `boot` (an error: no VM here).
fn world() -> World {
    let root_lock = ROOT_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let dir = tempfile::tempdir().unwrap();
    std::env::set_var("VAM_DRIVE9_ROOT", dir.path());
    let store = Arc::new(SqliteWorkflowStore::in_memory().unwrap());
    let vault = SecretsVault::for_tests(store.clone());
    let vmm_factory: VmmFactory = Arc::new(|_vm_id, _guest_cid| Box::new(MockVmm::new()));
    let (manager, mut rx) = SessionManager::new(
        store.clone(),
        Arc::new(CidAllocator::default()),
        vmm_factory,
    );
    tokio::spawn(async move {
        while let Some(cmd) = rx.recv().await {
            match cmd {
                ManagerCommand::CreateSession { reply, .. } => {
                    let _ = reply.send(Err(vam_orchestrator::error::OrchestratorError::Core(
                        "no machine in this test".into(),
                    )));
                }
                ManagerCommand::TerminateSession { reply, .. } => {
                    let _ = reply.send(Ok(()));
                }
                _ => {}
            }
        }
    });
    let state = AppState {
        store: store.clone(),
        vault,
        manager,
        pdp: Arc::new(ControlPlanePdp::new().unwrap()),
        listen_addr: "127.0.0.1:8080".into(),
        draining: Arc::new(AtomicBool::new(false)),
        ready: Arc::new(AtomicBool::new(true)),
        e2e_mock_scripts: false,
    };
    World {
        app: api::router(state),
        store,
        _dir: dir,
        _root_lock: root_lock,
    }
}

fn key(w: &World, user: &str, role: UserRole, scopes: &[&str]) -> String {
    let _ = w.store.create_user_with_role(user, user, role);
    let secret = mint_api_key_secret();
    let scopes: Vec<String> = scopes.iter().map(|s| s.to_string()).collect();
    w.store
        .create_api_key_owned(
            &format!("key-{user}"),
            user,
            &secret,
            &format!("User::\"{user}\""),
            &scopes,
            user,
        )
        .unwrap();
    secret
}

fn release_agent(w: &World) {
    let _ = w
        .store
        .create_user_with_role("alice", "alice", UserRole::Member);
    let spec = AgentSpec {
        resource_id: Some(ResourceId { urn: AGENT.into() }),
        display_name: "App agent".into(),
        description: "test".into(),
        role: "assistant".into(),
        instruction_source: Some(
            vam_spec::v1::agent_spec::InstructionSource::SystemInstructions("x".into()),
        ),
        ..Default::default()
    };
    w.store
        .publish_agent_draft_with_owner(&spec, "alice")
        .unwrap();
    w.store
        .release_agent(
            AGENT,
            &Version {
                major: 1,
                ..Default::default()
            },
        )
        .unwrap();
}

const MANIFEST: &str = r#"{
  "v": 1, "format": "blocks/1", "page": "page.blocks",
  "handler": { "command": ["python3", "handler.py"], "timeoutSecs": 5 },
  "actions": { "ping": { "input": {} } },
  "effects": {
    "mark_done": {
      "label": "Mark the ticket done",
      "tool": { "connection": "linear", "name": "save_issue" },
      "args": { "id": "{ticket}", "state": "Done" },
      "values": { "ticket": { "type": "string", "required": true, "maxLength": 200 } }
    },
    "no_id": {
      "label": "No id",
      "tool": { "connection": "linear", "name": "save_issue" },
      "args": { "state": "Done" }
    },
    "gone": {
      "label": "Gone",
      "tool": { "connection": "nowhere", "name": "save_issue" },
      "args": { "id": "x" }
    },
    "not_a_tool": {
      "label": "Not a tool",
      "tool": { "connection": "linear", "name": "delete_all" },
      "args": { "id": "x" }
    },
    "no_broker": {
      "label": "No broker",
      "tool": { "broker": "nobroker", "name": "send" },
      "args": { "id": "x" }
    }
  },
  "snapshot": "snapshot.json",
  "schema": { "type": "object" }
}"#;

fn connect_linear(w: &World) {
    w.store
        .upsert_mcp_connection(
            SecretScope::User,
            "alice",
            "linear",
            "https://mcp.linear.app/mcp",
            "",
            &[],
            &[McpTool {
                name: "save_issue".into(),
                description: None,
                input_schema: json!({
                    "type": "object",
                    "properties": { "id": { "type": "string" }, "state": { "type": "string" } },
                    "required": ["id"]
                }),
                ..Default::default()
            }],
            McpAuthMode::Static,
            None,
        )
        .unwrap();
}

/// Owner `alice`'s Space bound to the agent, and an app page in it with `effects`.
fn seed_app(w: &World) -> String {
    release_agent(w);
    connect_linear(w);
    let space = w
        .store
        .create_space_once("alice", "seed-space", AGENT, "Tickets")
        .unwrap();
    let layout = vam_orchestrator::manager::drive9_layout();
    let stored = store_files(
        &layout,
        &space.space_id,
        &[
            ("page.json".into(), MANIFEST.as_bytes().to_vec()),
            (
                "page.blocks".into(),
                b"root = Page(\"T\", [Text(\"Hello\")])".to_vec(),
            ),
            ("snapshot.json".into(), b"{}".to_vec()),
            ("handler.py".into(), b"print('{}')".to_vec()),
        ],
        4,
    )
    .unwrap();
    w.store
        .publish_page_version(&NewVersion {
            owner_user_id: "alice",
            space_id: &space.space_id,
            path: "apps/tickets/page.json",
            kind: "app",
            title: "Tickets",
            size: None,
            refresh_note: None,
            agent_urn: AGENT,
            agent_version: "1.0.0",
            thread_id: "th_1",
            manifest_hash: &stored.manifest_hash,
            source_manifest: None,
            run_id: "run-1",
            call_id: "call-1",
            bytes_total: 10,
            asset_count: 0,
            clean_report: "[]",
            published_by: None,
            made_from: None,
        })
        .unwrap()
        .page_id
}

async fn send(
    w: &World,
    secret: &str,
    method: &str,
    uri: &str,
    body: Value,
) -> (StatusCode, Value, axum::http::HeaderMap) {
    let resp = w
        .app
        .clone()
        .oneshot(
            Request::builder()
                .method(method)
                .uri(uri)
                .header("authorization", format!("Bearer {secret}"))
                .header("content-type", "application/json")
                .body(Body::from(body.to_string()))
                .unwrap(),
        )
        .await
        .unwrap();
    let (status, headers) = (resp.status(), resp.headers().clone());
    let bytes = axum::body::to_bytes(resp.into_body(), usize::MAX)
        .await
        .unwrap();
    (
        status,
        serde_json::from_slice(&bytes).unwrap_or(Value::Null),
        headers,
    )
}

async fn start(
    w: &World,
    secret: &str,
    page: &str,
    name: &str,
    values: Value,
    idem: &str,
) -> (StatusCode, Value, axum::http::HeaderMap) {
    send(
        w,
        secret,
        "POST",
        &format!("/v1/pages/{page}/actions/{name}/start"),
        json!({ "values": values, "idempotency_key": idem }),
    )
    .await
}

fn code(v: &Value) -> &str {
    v["errorCode"].as_str().unwrap_or("")
}

fn rows(w: &World, page: &str) -> Vec<vam_orchestrator::page_calls::CallRow> {
    w.store.app_calls_for_page(page).unwrap()
}

#[tokio::test]
async fn start_writes_an_awaiting_confirm_row_and_answers_with_vamds_wording() {
    let w = world();
    let page = seed_app(&w);
    let alice = key(&w, "alice", UserRole::Member, MEMBER_SCOPES);
    let (s, body, _) = start(
        &w,
        &alice,
        &page,
        "mark_done",
        json!({ "ticket": "ENG-12" }),
        "k1",
    )
    .await;
    assert_eq!(s, StatusCode::OK, "{body}");
    assert!(body["confirm_id"].as_str().unwrap().starts_with("oc_"));
    assert!(body["expires_at"].as_str().is_some());
    assert_eq!(body["confirm"]["action_label"], "Mark the ticket done");
    assert_eq!(body["confirm"]["tool_label"], "save_issue");
    assert_eq!(body["confirm"]["effect"], "write");
    // The args are the manifest's, with the one slot filled; nothing else.
    assert_eq!(
        body["confirm"]["args"],
        json!([{ "name": "id", "value": "ENG-12" }, { "name": "state", "value": "Done" }])
    );
    // OA-R7, OA-R30: the record, and nothing is sent.
    let r = rows(&w, &page);
    assert_eq!(r.len(), 1);
    assert_eq!(r[0].status, "awaiting_confirm");
    let conn = w.store.app_call(&r[0].call_id).unwrap().unwrap();
    assert_eq!(conn.action.as_deref(), Some("mark_done"));
    let by_confirm = w
        .store
        .outside_action_by_confirm(body["confirm_id"].as_str().unwrap())
        .unwrap()
        .unwrap();
    assert_eq!(by_confirm.call_id, r[0].call_id);
}

#[tokio::test]
async fn a_repeated_key_returns_the_first_confirm_and_writes_no_second_row() {
    let w = world();
    let page = seed_app(&w);
    let alice = key(&w, "alice", UserRole::Member, MEMBER_SCOPES);
    let values = json!({ "ticket": "ENG-12" });
    let (_, first, _) = start(&w, &alice, &page, "mark_done", values.clone(), "same").await;
    let (s, again, _) = start(&w, &alice, &page, "mark_done", values, "same").await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(first, again);
    assert_eq!(rows(&w, &page).len(), 1);
    // The same key with other values is not the same press.
    let (s, body, _) = start(
        &w,
        &alice,
        &page,
        "mark_done",
        json!({ "ticket": "ENG-13" }),
        "same",
    )
    .await;
    assert_eq!(s, StatusCode::CONFLICT);
    assert_eq!(code(&body), "idempotency_conflict");
    assert_eq!(rows(&w, &page).len(), 1);
}

#[tokio::test]
async fn only_the_owner_may_start_and_the_page_and_name_must_exist() {
    let w = world();
    let page = seed_app(&w);
    let admin = key(
        &w,
        "boss",
        UserRole::OrgAdmin,
        vam_orchestrator::keys::ORG_ADMIN_SCOPES,
    );
    let alice = key(&w, "alice", UserRole::Member, MEMBER_SCOPES);
    let (s, body, _) = start(
        &w,
        &admin,
        &page,
        "mark_done",
        json!({ "ticket": "x" }),
        "a",
    )
    .await;
    assert_eq!((s, code(&body)), (StatusCode::NOT_FOUND, "page_not_found"));
    let (s, _, _) = start(&w, &alice, &page, "not_declared", json!({}), "b").await;
    assert_eq!(s, StatusCode::NOT_FOUND);
    // An own-data action name is not an outside action.
    let (s, _, _) = start(&w, &alice, &page, "ping", json!({}), "c").await;
    assert_eq!(s, StatusCode::NOT_FOUND);
    let (s, _, _) = start(
        &w,
        &alice,
        "pg_missing",
        "mark_done",
        json!({ "ticket": "x" }),
        "d",
    )
    .await;
    assert_eq!(s, StatusCode::NOT_FOUND);
    assert!(rows(&w, &page).is_empty());
}

#[tokio::test]
async fn values_that_break_the_shape_the_schema_or_the_cap_are_input_invalid() {
    let w = world();
    let page = seed_app(&w);
    let alice = key(&w, "alice", UserRole::Member, MEMBER_SCOPES);
    for (n, (name, values)) in [
        ("mark_done", json!({ "ticket": 12 })),
        ("mark_done", json!({})),
        ("mark_done", json!({ "ticket": "x", "extra": "y" })),
        ("mark_done", json!({ "ticket": "x".repeat(201) })),
        // Over 16 KiB.
        ("mark_done", json!({ "ticket": "x".repeat(17 * 1024) })),
        // The built args miss the tool's required `id`.
        ("no_id", json!({})),
    ]
    .into_iter()
    .enumerate()
    {
        let (s, body, _) = start(&w, &alice, &page, name, values, &format!("k{n}")).await;
        assert_eq!(s, StatusCode::BAD_REQUEST, "case {n}: {body}");
        assert_eq!(code(&body), "input_invalid", "case {n}");
    }
    assert!(rows(&w, &page).is_empty());
}

#[tokio::test]
async fn a_missing_connection_or_tool_is_409_and_writes_nothing() {
    let w = world();
    let page = seed_app(&w);
    let alice = key(&w, "alice", UserRole::Member, MEMBER_SCOPES);
    for (name, reason) in [
        ("gone", "connection_gone"),
        ("not_a_tool", "not_host_tool"),
        ("no_broker", "connection_gone"),
    ] {
        let (s, body, _) = start(&w, &alice, &page, name, json!({}), name).await;
        assert_eq!(s, StatusCode::CONFLICT, "{name}: {body}");
        assert_eq!(code(&body), reason, "{name}");
        assert_eq!(body["code"], "FailedPrecondition");
    }
    assert!(rows(&w, &page).is_empty());
}

#[tokio::test]
async fn a_key_without_sessions_write_is_refused_and_a_bad_body_is_400() {
    let w = world();
    let page = seed_app(&w);
    let reader = key(&w, "alice", UserRole::Member, &["runs:write"]);
    let (s, _, _) = start(
        &w,
        &reader,
        &page,
        "mark_done",
        json!({ "ticket": "x" }),
        "k",
    )
    .await;
    assert_eq!(s, StatusCode::FORBIDDEN);
    let alice = key(&w, "carol", UserRole::Member, MEMBER_SCOPES);
    let uri = format!("/v1/pages/{page}/actions/mark_done/start");
    let (s, body, _) = send(&w, &alice, "POST", &uri, json!({ "values": {} })).await;
    assert_eq!(
        (s, code(&body)),
        (StatusCode::BAD_REQUEST, "idempotency_key_missing")
    );
    let (s, body, _) = send(&w, &alice, "POST", &uri, json!([])).await;
    assert_eq!((s, code(&body)), (StatusCode::BAD_REQUEST, "input_invalid"));
}

#[tokio::test]
async fn the_rate_is_shared_with_calls_and_answers_429_with_retry_after() {
    let w = world();
    let page = seed_app(&w);
    let alice = key(&w, "alice", UserRole::Member, MEMBER_SCOPES);
    let mut last = None;
    for i in 0..12 {
        last = Some(
            start(
                &w,
                &alice,
                &page,
                "mark_done",
                json!({ "ticket": "ENG-1" }),
                &format!("r{i}"),
            )
            .await,
        );
    }
    let (s, body, headers) = last.unwrap();
    assert_eq!(s, StatusCode::TOO_MANY_REQUESTS);
    assert_eq!(code(&body), "rate_limited");
    assert!(headers.contains_key("retry-after"));
    assert_eq!(rows(&w, &page).len(), 10);
}

#[tokio::test]
async fn get_page_lists_the_effect_names_of_an_app_version() {
    let w = world();
    let page = seed_app(&w);
    let alice = key(&w, "alice", UserRole::Member, MEMBER_SCOPES);
    let (s, body, _) = send(&w, &alice, "GET", &format!("/v1/pages/{page}"), json!({})).await;
    assert_eq!(s, StatusCode::OK, "{body}");
    let mut names: Vec<String> =
        serde_json::from_value(body["version"]["effects"].clone()).unwrap();
    names.sort();
    assert_eq!(
        names,
        ["gone", "mark_done", "no_broker", "no_id", "not_a_tool"]
    );
}

async fn decide(
    w: &World,
    secret: &str,
    page: &str,
    confirm_id: &str,
    body: Value,
) -> (StatusCode, Value) {
    let (s, v, _) = send(
        w,
        secret,
        "POST",
        &format!("/v1/pages/{page}/actions/confirm/{confirm_id}"),
        body,
    )
    .await;
    (s, v)
}

/// OA-R18, OA-R25, OA-R26, OA-R33 over HTTP: a non-owner and an unknown id get one 404, a
/// cancel is 200 `cancelled`, a second decision is 409, a bad decision is 400.
#[tokio::test]
async fn the_confirm_route_cancels_once_and_hides_the_confirm_from_others() {
    let w = world();
    let page = seed_app(&w);
    let alice = key(&w, "alice", UserRole::Member, MEMBER_SCOPES);
    let admin = key(
        &w,
        "boss",
        UserRole::OrgAdmin,
        vam_orchestrator::keys::ORG_ADMIN_SCOPES,
    );
    let (_, body, _) = start(
        &w,
        &alice,
        &page,
        "mark_done",
        json!({ "ticket": "ENG-12" }),
        "k1",
    )
    .await;
    let cid = body["confirm_id"].as_str().unwrap().to_string();
    let (s, unknown) = decide(
        &w,
        &alice,
        &page,
        "oc_unknown",
        json!({ "decision": "cancel" }),
    )
    .await;
    assert_eq!(s, StatusCode::NOT_FOUND);
    for d in ["confirm", "cancel"] {
        let (s, other) = decide(&w, &admin, &page, &cid, json!({ "decision": d })).await;
        assert_eq!(s, StatusCode::NOT_FOUND);
        assert_eq!(other, unknown);
    }
    assert_eq!(rows(&w, &page)[0].status, "awaiting_confirm");
    let (s, bad) = decide(&w, &alice, &page, &cid, json!({ "decision": "maybe" })).await;
    assert_eq!((s, code(&bad)), (StatusCode::BAD_REQUEST, "input_invalid"));
    let (s, done) = decide(&w, &alice, &page, &cid, json!({ "decision": "cancel" })).await;
    assert_eq!(s, StatusCode::OK, "{done}");
    assert_eq!(done["status"], "cancelled");
    assert_eq!(done["record_id"], rows(&w, &page)[0].call_id.as_str());
    let (s, again) = decide(&w, &alice, &page, &cid, json!({ "decision": "confirm" })).await;
    assert_eq!((s, code(&again)), (StatusCode::CONFLICT, "already_decided"));
    assert_eq!(rows(&w, &page)[0].status, "cancelled");
}
