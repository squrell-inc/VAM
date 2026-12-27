//! `POST /v1/pages/{pageId}/calls` up to the machine: scope (AP-R48), key (AP-R9), the page and
//! action checks (AP-R14), owner only (AP-R12), agent runnable (AP-R13), the input check
//! (AP-R11), the call row (AP-R20), replay (AP-R18, AP-R19), the node cap and a boot failure
//! (AP-R23). The handler itself runs in the process scenarios; no VM runs here.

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
use vam_orchestrator::page_calls::{input_hash, Finish, Reply};
use vam_orchestrator::page_publish::store_files;
use vam_orchestrator::pages::NewVersion;
use vam_orchestrator::secrets::SecretsVault;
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
  "actions": {
    "add": { "input": { "by": { "type": "integer", "required": true, "min": 0, "max": 1000 } } },
    "ping": { "input": {} }
  },
  "snapshot": "snapshot.json",
  "schema": { "type": "object" }
}"#;

/// Owner `alice`'s Space bound to `agent`, and an app page in it.
fn seed_app(w: &World, agent: Option<&str>) -> String {
    let space = w
        .store
        .create_space_once("alice", "seed-space", agent.unwrap_or(""), "Counter")
        .unwrap();
    let layout = vam_orchestrator::manager::drive9_layout();
    let stored = store_files(
        &layout,
        &space.space_id,
        &[
            ("page.json".into(), MANIFEST.as_bytes().to_vec()),
            (
                "page.blocks".into(),
                b"root = Page(\"C\", [Text(\"Hello\")])".to_vec(),
            ),
            ("handler.py".into(), b"print('{}')".to_vec()),
        ],
        3,
    )
    .unwrap();
    publish(
        w,
        &space.space_id,
        "apps/counter/page.json",
        "app",
        &stored.manifest_hash,
    )
}

fn publish(w: &World, space: &str, path: &str, kind: &str, hash: &str) -> String {
    w.store
        .publish_page_version(&NewVersion {
            owner_user_id: "alice",
            space_id: space,
            path,
            kind,
            title: "Counter",
            size: None,
            refresh_note: None,
            agent_urn: AGENT,
            agent_version: "1.0.0",
            thread_id: "th_1",
            manifest_hash: hash,
            source_manifest: None,
            run_id: "run-1",
            call_id: "call-1",
            bytes_total: 10,
            asset_count: 0,
            clean_report: "[]",
        })
        .unwrap()
        .page_id
}

async fn call(
    w: &World,
    secret: &str,
    page: &str,
    idem: Option<&str>,
    body: Value,
) -> (StatusCode, Value, axum::http::HeaderMap) {
    let mut req = Request::builder()
        .method("POST")
        .uri(format!("/v1/pages/{page}/calls"))
        .header("authorization", format!("Bearer {secret}"))
        .header("content-type", "application/json");
    if let Some(k) = idem {
        req = req.header("Idempotency-Key", k);
    }
    let resp = w
        .app
        .clone()
        .oneshot(req.body(Body::from(body.to_string())).unwrap())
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

fn code(v: &Value) -> &str {
    v["errorCode"].as_str().unwrap_or("")
}

#[tokio::test]
async fn a_key_without_sessions_write_is_refused_with_403() {
    let w = world();
    let page = seed_app(&w, Some(AGENT));
    let secret = key(&w, "alice", UserRole::Member, &["runs:write"]);
    let (s, body, _) = call(&w, &secret, &page, Some("k"), json!({"action": "ping"})).await;
    assert_eq!(s, StatusCode::FORBIDDEN, "{body}");
    assert!(body["message"].as_str().unwrap().contains("sessions:write"));
    // Refused by the scope check: no call row.
    assert!(w.store.app_calls_for_page(&page).unwrap().is_empty());
}

#[tokio::test]
async fn the_gate_answers_each_refusal_and_records_it() {
    let w = world();
    release_agent(&w);
    let page = seed_app(&w, Some(AGENT));
    let alice = key(&w, "alice", UserRole::Member, MEMBER_SCOPES);

    // No key: 400, and the row has a NULL key.
    let (s, body, _) = call(
        &w,
        &alice,
        &page,
        None,
        json!({"action": "add", "input": {"by": "2"}}),
    )
    .await;
    assert_eq!(
        (s, code(&body)),
        (StatusCode::BAD_REQUEST, "idempotency_key_missing")
    );
    let rows = w.store.app_calls_for_page(&page).unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].idempotency_key, None);
    assert_eq!(rows[0].status, "refused");
    assert_eq!(
        rows[0].error_code.as_deref(),
        Some("idempotency_key_missing")
    );
    assert_eq!(rows[0].page_id.as_deref(), Some(page.as_str()));
    assert_eq!(rows[0].version, Some(1));

    // Bad input names the field.
    for (k, input, field) in [
        ("k-x", json!({"by": "x"}), "by"),
        ("k-missing", json!({}), "by"),
        ("k-extra", json!({"by": "1", "extra": "1"}), "extra"),
        ("k-big", json!({"by": 5000}), "by"),
    ] {
        let (s, body, _) = call(
            &w,
            &alice,
            &page,
            Some(k),
            json!({"action": "add", "input": input}),
        )
        .await;
        assert_eq!(s, StatusCode::BAD_REQUEST, "{k}: {body}");
        assert_eq!(code(&body), "input_invalid", "{k}");
        assert_eq!(body["field"], field, "{k}");
    }
    let (s, body, _) = call(&w, &alice, &page, Some("k-nope"), json!({"action": "nope"})).await;
    assert_eq!(
        (s, code(&body)),
        (StatusCode::NOT_FOUND, "action_not_found")
    );
    let (s, body, _) = call(
        &w,
        &alice,
        "pg_missing",
        Some("k-nopage"),
        json!({"action": "add"}),
    )
    .await;
    assert_eq!((s, code(&body)), (StatusCode::NOT_FOUND, "page_not_found"));
    let doc = publish(&w, "sp_doc", "note.html", "document", "h");
    let (s, body, _) = call(&w, &alice, &doc, Some("k-doc"), json!({"action": "add"})).await;
    assert_eq!((s, code(&body)), (StatusCode::NOT_FOUND, "not_an_app"));

    // A body that is not an action is a 400 before any row.
    let (s, body, _) = call(&w, &alice, &page, Some("k-body"), json!({"input": {}})).await;
    assert_eq!(
        (s, body["field"].as_str()),
        (StatusCode::BAD_REQUEST, Some("action"))
    );

    // Repeating a refused call with its key returns the same answer; no second row.
    let before = w.store.app_calls_for_page(&page).unwrap().len();
    let (s, again, _) = call(
        &w,
        &alice,
        &page,
        Some("k-x"),
        json!({"action": "add", "input": {"by": "x"}}),
    )
    .await;
    assert_eq!(
        (s, code(&again), again["field"].as_str()),
        (StatusCode::BAD_REQUEST, "input_invalid", Some("by"))
    );
    assert_eq!(w.store.app_calls_for_page(&page).unwrap().len(), before);
    // The same key with other input is a conflict, and writes no row either.
    let (s, body, _) = call(
        &w,
        &alice,
        &page,
        Some("k-x"),
        json!({"action": "add", "input": {"by": "y"}}),
    )
    .await;
    assert_eq!(
        (s, code(&body)),
        (StatusCode::CONFLICT, "idempotency_conflict")
    );
    assert_eq!(w.store.app_calls_for_page(&page).unwrap().len(), before);

    // The rows keep the hash and size of the input, never the input.
    let row = w
        .store
        .app_calls_for_page(&page)
        .unwrap()
        .into_iter()
        .find(|r| r.idempotency_key.as_deref() == Some("k-x"))
        .unwrap();
    let (hash, bytes) = input_hash("add", &json!({"by": "x"}));
    assert_eq!(row.input_sha256.as_deref(), Some(hash.as_str()));
    assert_eq!(row.input_bytes, Some(bytes));
    assert_eq!(row.status, "refused");
    assert_eq!(row.user_id, "alice");
    assert_eq!(row.action.as_deref(), Some("add"));
}

#[tokio::test]
async fn only_the_space_owner_may_call_an_org_admin_included() {
    let w = world();
    release_agent(&w);
    let page = seed_app(&w, Some(AGENT));
    key(&w, "alice", UserRole::Member, MEMBER_SCOPES);
    let bob = key(&w, "bob", UserRole::Member, MEMBER_SCOPES);
    let admin = key(
        &w,
        "dana",
        UserRole::OrgAdmin,
        &["sessions:write", "runs:write", "users:admin"],
    );
    for (who, secret) in [("bob", &bob), ("dana", &admin)] {
        let (s, body, _) = call(&w, secret, &page, Some("m1"), json!({"action": "ping"})).await;
        assert_eq!(
            (s, code(&body)),
            (StatusCode::FORBIDDEN, "owner_only"),
            "{who}"
        );
    }
    let rows = w.store.app_calls_for_page(&page).unwrap();
    assert_eq!(rows.len(), 2);
    assert!(rows.iter().all(|r| r.status == "refused"));
    assert!(rows.iter().any(|r| r.user_id == "bob"));
    assert!(rows.iter().any(|r| r.user_id == "dana"));
}

#[tokio::test]
async fn an_agent_the_owner_can_no_longer_run_is_403_and_the_page_still_opens() {
    let w = world();
    // The Space's agent is not in the catalog (or not visible to the owner any more).
    let page = seed_app(&w, Some("urn:vam:agent:local.vam.dev/acme/gone"));
    let alice = key(&w, "alice", UserRole::Member, MEMBER_SCOPES);
    let (s, body, _) = call(&w, &alice, &page, Some("a1"), json!({"action": "ping"})).await;
    assert_eq!(
        (s, code(&body)),
        (StatusCode::FORBIDDEN, "agent_not_runnable")
    );
    let resp = w
        .app
        .clone()
        .oneshot(
            Request::builder()
                .uri(format!("/v1/pages/{page}"))
                .header("authorization", format!("Bearer {alice}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
}

#[tokio::test]
async fn a_node_at_its_cap_answers_503_node_full_and_starts_nothing() {
    let w = world();
    release_agent(&w);
    let page = seed_app(&w, Some(AGENT));
    let alice = key(&w, "alice", UserRole::Member, MEMBER_SCOPES);
    for i in 0..vam_orchestrator::golden_queue::SESSION_CAP {
        w.store
            .create_session(
                &format!("sess-{i}"),
                None,
                &format!("vm-{i}"),
                &format!("ws-{i}"),
                "default",
            )
            .unwrap();
    }
    let (s, body, h) = call(&w, &alice, &page, Some("n1"), json!({"action": "ping"})).await;
    assert_eq!(
        (s, code(&body)),
        (StatusCode::SERVICE_UNAVAILABLE, "node_full")
    );
    assert_eq!(h["retry-after"], "10");
    assert_eq!(
        w.store.load_all_sessions().unwrap().len(),
        vam_orchestrator::golden_queue::SESSION_CAP
    );
    let rows = w.store.app_calls_for_page(&page).unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].status, "failed");
    assert_eq!(rows[0].error_code.as_deref(), Some("node_full"));
    // Errors after the gate replay (AP-R18): the same key gets the stored answer, no new row.
    let (s, _, _) = call(&w, &alice, &page, Some("n1"), json!({"action": "ping"})).await;
    assert_eq!(s, StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(w.store.app_calls_for_page(&page).unwrap().len(), 1);
}

#[tokio::test]
async fn a_machine_that_fails_to_boot_is_503_and_the_session_is_marked_failed() {
    let w = world();
    release_agent(&w);
    let page = seed_app(&w, Some(AGENT));
    let alice = key(&w, "alice", UserRole::Member, MEMBER_SCOPES);
    let (s, body, h) = call(
        &w,
        &alice,
        &page,
        Some("b1"),
        json!({"action": "add", "input": {"by": 1}}),
    )
    .await;
    assert_eq!(
        (s, code(&body)),
        (StatusCode::SERVICE_UNAVAILABLE, "machine_unavailable")
    );
    assert_eq!(h["retry-after"], "10");
    let sessions = w.store.load_all_sessions().unwrap();
    assert_eq!(sessions.len(), 1);
    assert_eq!(sessions[0].observed_state.as_str(), "FAILED");
    assert_eq!(
        w.store.session_origin(&sessions[0].session_id).unwrap(),
        "app"
    );
    assert_eq!(
        sessions[0].workspace_id,
        w.store.app_calls_for_page(&page).unwrap()[0].space_id
    );
    let rows = w.store.app_calls_for_page(&page).unwrap();
    assert_eq!(rows[0].status, "failed");
    assert_eq!(rows[0].error_code.as_deref(), Some("machine_unavailable"));
    // The next call tries again with a new session.
    let (s, _, _) = call(&w, &alice, &page, Some("b2"), json!({"action": "ping"})).await;
    assert_eq!(s, StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(w.store.load_all_sessions().unwrap().len(), 2);
}

#[tokio::test]
async fn a_retry_while_the_first_call_runs_waits_and_gets_its_answer() {
    let w = world();
    release_agent(&w);
    let page = seed_app(&w, Some(AGENT));
    let alice = key(&w, "alice", UserRole::Member, MEMBER_SCOPES);
    // The first call, still running.
    let (hash, bytes) = input_hash("add", &json!({"by": "2"}));
    let begun = w
        .store
        .begin_app_call(&vam_orchestrator::page_calls::NewCall {
            page_id: &page,
            version: 1,
            space_id: &w.store.get_page_any_owner(&page).unwrap().unwrap().space_id,
            user_id: "alice",
            action: "add",
            key: Some("same"),
            input_sha256: &hash,
            input_bytes: bytes,
            agent_run: None,
        })
        .unwrap();
    let vam_orchestrator::page_calls::Begun::New { call_id } = begun else {
        panic!("a fresh row");
    };
    let store = w.store.clone();
    let id = call_id.clone();
    tokio::spawn(async move {
        tokio::time::sleep(std::time::Duration::from_millis(400)).await;
        let reply = Reply::ok(json!({"callId": id, "status": "ok", "state": {"count": 2}}));
        store
            .finish_app_call(
                &id,
                &Finish {
                    status: "ok",
                    error_code: None,
                    exit_code: Some(0),
                    stderr_tail: None,
                    session_id: None,
                    cold_start: true,
                    release_key: false,
                },
                &reply,
            )
            .unwrap();
    });
    let started = std::time::Instant::now();
    let (s, body, _) = call(
        &w,
        &alice,
        &page,
        Some("same"),
        json!({"action": "add", "input": {"by": "2"}}),
    )
    .await;
    assert_eq!(s, StatusCode::OK, "{body}");
    assert!(started.elapsed() >= std::time::Duration::from_millis(300));
    assert_eq!(body["callId"], call_id);
    assert_eq!(body["state"]["count"], 2);
    // Another input under the same key is a conflict even while it was running.
    let (s, body, _) = call(
        &w,
        &alice,
        &page,
        Some("same"),
        json!({"action": "add", "input": {"by": "9"}}),
    )
    .await;
    assert_eq!(
        (s, code(&body)),
        (StatusCode::CONFLICT, "idempotency_conflict")
    );
    assert_eq!(w.store.app_calls_for_page(&page).unwrap().len(), 1);
}

#[tokio::test]
async fn input_over_64_kib_is_413_and_recorded_as_refused() {
    let w = world();
    release_agent(&w);
    let page = seed_app(&w, Some(AGENT));
    let alice = key(&w, "alice", UserRole::Member, MEMBER_SCOPES);
    let big = "x".repeat(64 * 1024 + 1);
    let (s, body, _) = call(
        &w,
        &alice,
        &page,
        Some("k-big"),
        json!({"action": "add", "input": {"by": 1, "note": big}}),
    )
    .await;
    assert_eq!(
        (s, code(&body)),
        (StatusCode::PAYLOAD_TOO_LARGE, "input_too_large")
    );
    let rows = w.store.app_calls_for_page(&page).unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].status, "refused");
    assert_eq!(rows[0].error_code.as_deref(), Some("input_too_large"));
    // The size is kept, never the input; a retry with the key replays the 413.
    assert!(rows[0].input_bytes.unwrap() > 64 * 1024);
    let (s, again, _) = call(
        &w,
        &alice,
        &page,
        Some("k-big"),
        json!({"action": "add", "input": {"by": 1, "note": "x".repeat(64 * 1024 + 1)}}),
    )
    .await;
    assert_eq!(
        (s, code(&again)),
        (StatusCode::PAYLOAD_TOO_LARGE, "input_too_large")
    );
    assert_eq!(w.store.app_calls_for_page(&page).unwrap().len(), 1);
}

#[tokio::test]
async fn the_eleventh_quick_call_on_a_page_is_429_rate_limited_with_retry_after() {
    let w = world();
    release_agent(&w);
    let page = seed_app(&w, Some(AGENT));
    let alice = key(&w, "alice", UserRole::Member, MEMBER_SCOPES);
    for i in 0..10 {
        let (s, body, _) = call(
            &w,
            &alice,
            &page,
            Some(&format!("k-{i}")),
            json!({"action": "add", "input": {"by": "x"}}),
        )
        .await;
        assert_eq!(
            (s, code(&body)),
            (StatusCode::BAD_REQUEST, "input_invalid"),
            "{i}"
        );
    }
    let (s, body, headers) = call(
        &w,
        &alice,
        &page,
        Some("k-10"),
        json!({"action": "add", "input": {"by": "x"}}),
    )
    .await;
    assert_eq!(
        (s, code(&body)),
        (StatusCode::TOO_MANY_REQUESTS, "rate_limited")
    );
    let wait: u64 = headers["retry-after"].to_str().unwrap().parse().unwrap();
    assert!((1..=2).contains(&wait), "{wait}");
    let rows = w.store.app_calls_for_page(&page).unwrap();
    assert_eq!(rows.last().unwrap().status, "refused");
    assert_eq!(
        rows.last().unwrap().error_code.as_deref(),
        Some("rate_limited")
    );
    // The refusal is stored under its key: the same key replays it and takes no token.
    let (s, again, _) = call(
        &w,
        &alice,
        &page,
        Some("k-10"),
        json!({"action": "add", "input": {"by": "x"}}),
    )
    .await;
    assert_eq!(
        (s, code(&again)),
        (StatusCode::TOO_MANY_REQUESTS, "rate_limited")
    );
}

/// AL-R105: the answer to a press, packed for a caller that accepts gzip and plain for any other.
#[tokio::test]
async fn a_call_answer_is_packed_when_asked() {
    use std::io::Read;
    let w = world();
    release_agent(&w);
    let page = seed_app(&w, Some(AGENT));
    let alice = key(&w, "alice", UserRole::Member, MEMBER_SCOPES);
    // Two answered calls: one of over 1 KB, one small.
    let space = w.store.get_page_any_owner(&page).unwrap().unwrap().space_id;
    for (idem, note) in [("big", "row ".repeat(2000)), ("small", "ok".into())] {
        let (hash, bytes) = input_hash("add", &json!({"by": "2"}));
        let begun = w
            .store
            .begin_app_call(&vam_orchestrator::page_calls::NewCall {
                page_id: &page,
                version: 1,
                space_id: &space,
                user_id: "alice",
                action: "add",
                key: Some(idem),
                input_sha256: &hash,
                input_bytes: bytes,
                agent_run: None,
            });
        let vam_orchestrator::page_calls::Begun::New { call_id } = begun.unwrap() else {
            panic!("a fresh row");
        };
        let reply = Reply::ok(json!({"callId": call_id, "status": "ok", "state": {"note": note}}));
        let finish = Finish {
            status: "ok",
            error_code: None,
            exit_code: Some(0),
            stderr_tail: None,
            session_id: None,
            cold_start: true,
            release_key: false,
        };
        w.store.finish_app_call(&call_id, &finish, &reply).unwrap();
    }
    let ask = |idem: &'static str, accept: Option<&'static str>| {
        let mut req = Request::builder()
            .method("POST")
            .uri(format!("/v1/pages/{page}/calls"))
            .header("authorization", format!("Bearer {alice}"))
            .header("content-type", "application/json")
            .header("Idempotency-Key", idem);
        if let Some(accept) = accept {
            req = req.header("accept-encoding", accept);
        }
        let body = json!({"action": "add", "input": {"by": "2"}}).to_string();
        let app = w.app.clone();
        async move {
            let resp = app.oneshot(req.body(Body::from(body)).unwrap()).await;
            let resp = resp.unwrap();
            assert_eq!(resp.status(), StatusCode::OK);
            let headers = resp.headers().clone();
            let bytes = axum::body::to_bytes(resp.into_body(), usize::MAX).await;
            (headers, bytes.unwrap())
        }
    };
    let (headers, plain) = ask("big", None).await;
    assert!(headers.get("content-encoding").is_none());
    assert!(plain.len() > 8000);
    let (headers, packed) = ask("big", Some("gzip, deflate, br")).await;
    assert_eq!(headers["content-encoding"], "gzip");
    let vary = headers["vary"].to_str().unwrap().to_lowercase();
    assert!(vary.contains("accept-encoding"), "{vary}");
    assert_eq!(headers["content-type"], "application/json");
    assert!(packed.len() < 1000, "{} bytes", packed.len());
    let mut unpacked = Vec::new();
    flate2::read::GzDecoder::new(&packed[..])
        .read_to_end(&mut unpacked)
        .unwrap();
    assert_eq!(unpacked, plain);
    // Under 1 KB, or for a caller that takes only another packing: plain.
    for (idem, accept) in [("small", "gzip"), ("big", "br"), ("big", "gzip;q=0")] {
        let (headers, _) = ask(idem, Some(accept)).await;
        assert!(headers.get("content-encoding").is_none(), "{idem} {accept}");
    }
}
