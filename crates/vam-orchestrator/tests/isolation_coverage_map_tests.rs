//! Phase 9 coverage-map: two members (A/B). A cannot list, get, or mutate B.
//!
//! Cross-user get is 404 (no existence oracle), matching the Phase 3 rule.
//! Catalog owner-only PUT stays 403 (Phase 7). Evidence export/verify across
//! two users is `crates/vam-orchestrator/tests/evidence_pack_test.rs`
//! (`two_user_evidence_export_verify_isolated`).

// SNAPSHOT_STATE_LOCK is held for a whole test (process env); no deadlock risk.
#![allow(clippy::await_holding_lock)]

use std::collections::BTreeSet;
use std::sync::atomic::AtomicBool;
use std::sync::Arc;

use axum::body::Body;
use axum::http::{Request, StatusCode};
use tokio::net::UnixStream;
use tower::ServiceExt;
use vam_core::{CidAllocator, MockVmm};
use vam_network::NetResourcePool;
use vam_orchestrator::api::auth::ControlPlanePdp;
use vam_orchestrator::api::{self, AppState};
use vam_orchestrator::keys::{mint_api_key_secret, MEMBER_SCOPES, PUBLISHER_SCOPES};
use vam_orchestrator::manager::{drive9_runtime, run_manager_loop, SessionManager};
use vam_orchestrator::secrets::SecretsVault;
use vam_orchestrator::users::UserRole;
use vam_orchestrator::workflow::SqliteWorkflowStore;
use vam_orchestrator::VmmFactory;

fn test_app(state: AppState) -> axum::Router {
    api::router(state)
}

fn app_state_http_only(store: Arc<SqliteWorkflowStore>) -> AppState {
    if std::env::var("VAM_DRIVE9_ROOT").is_err() {
        std::env::set_var("VAM_DRIVE9_ROOT", "/tmp/vam-test-drive9");
    }
    let vault = SecretsVault::for_tests(store.clone());
    let cid_allocator = Arc::new(CidAllocator::default());
    let vmm_factory: VmmFactory = Arc::new(|_vm_id, _guest_cid| Box::new(MockVmm::new()));
    let (manager, _cmd_rx) =
        SessionManager::new(store.clone(), cid_allocator.clone(), vmm_factory.clone());
    AppState {
        store,
        vault,
        manager,
        pdp: Arc::new(ControlPlanePdp::new().expect("pdp")),
        listen_addr: "127.0.0.1:8080".to_string(),
        draining: Arc::new(AtomicBool::new(false)),
        ready: Arc::new(AtomicBool::new(true)),
        e2e_mock_scripts: false,
    }
}

fn two_members(store: &SqliteWorkflowStore) -> (String, String) {
    // Publishers: the walk writes the catalog, and a key's scopes follow the owner's live role.
    // The walk's intent is owner isolation, not role.
    store
        .create_user_with_role("alice", "alice", UserRole::Publisher)
        .unwrap();
    store
        .create_user_with_role("bob", "bob", UserRole::Publisher)
        .unwrap();
    let scopes: Vec<String> = PUBLISHER_SCOPES.iter().map(|s| (*s).to_string()).collect();
    let alice_secret = mint_api_key_secret();
    let bob_secret = mint_api_key_secret();
    store
        .create_api_key_owned(
            "alice-key",
            "alice",
            &alice_secret,
            "User::\"alice\"",
            &scopes,
            "alice",
        )
        .unwrap();
    store
        .create_api_key_owned(
            "bob-key",
            "bob",
            &bob_secret,
            "User::\"bob\"",
            &scopes,
            "bob",
        )
        .unwrap();
    (alice_secret, bob_secret)
}

fn bearer_get(uri: &str, secret: &str) -> Request<Body> {
    Request::builder()
        .method("GET")
        .uri(uri)
        .header("authorization", format!("Bearer {secret}"))
        .body(Body::empty())
        .unwrap()
}

fn bearer_json(
    method: &str,
    uri: &str,
    secret: &str,
    idem: &str,
    body: serde_json::Value,
) -> Request<Body> {
    Request::builder()
        .method(method)
        .uri(uri)
        .header("authorization", format!("Bearer {secret}"))
        .header("Idempotency-Key", idem)
        .header("content-type", "application/json")
        .body(Body::from(body.to_string()))
        .unwrap()
}

fn bearer_empty(method: &str, uri: &str, secret: &str, idem: &str) -> Request<Body> {
    Request::builder()
        .method(method)
        .uri(uri)
        .header("authorization", format!("Bearer {secret}"))
        .header("Idempotency-Key", idem)
        .body(Body::empty())
        .unwrap()
}

fn encode_run_path(run_id: &str) -> String {
    run_id
        .chars()
        .map(|c| match c {
            'A'..='Z' | 'a'..='z' | '0'..='9' | '-' | '_' | '.' | '~' => c.to_string(),
            _ => format!("%{:02X}", c as u32),
        })
        .collect()
}

async fn response_body(response: axum::response::Response) -> String {
    String::from_utf8(
        axum::body::to_bytes(response.into_body(), usize::MAX)
            .await
            .unwrap()
            .to_vec(),
    )
    .unwrap()
}

fn seed_control_plane(store: &SqliteWorkflowStore) {
    store
        .create_session_with_owner(
            "sess-alice",
            None,
            "vm-alice",
            "alice--ws",
            "default",
            "alice",
        )
        .unwrap();
    store
        .create_session_with_owner("sess-bob", None, "vm-bob", "bob--ws", "default", "bob")
        .unwrap();
    let alice_run = "urn:vam:run:local.vam.dev/acme/run-alice";
    let bob_run = "urn:vam:run:local.vam.dev/acme/run-bob";
    store
        .persist_run_spec_with_owner(
            alice_run,
            "{}",
            Some("sess-alice"),
            "urn:vam:agent:alice",
            Some("iso-alice"),
            "User::\"alice\"",
            "alice",
        )
        .unwrap();
    store
        .persist_run_spec_with_owner(
            bob_run,
            "{}",
            Some("sess-bob"),
            "urn:vam:agent:bob",
            Some("iso-bob"),
            "User::\"bob\"",
            "bob",
        )
        .unwrap();
    store
        .append_outbox_event(bob_run, "prompt", r#"{"text":"bob-secret-prompt"}"#)
        .unwrap();
    store
        .record_published_approval(
            "appr-alice",
            alice_run,
            "alice",
            r#"{"title":"alice-hitl"}"#,
        )
        .unwrap();
    store
        .record_published_approval("appr-bob", bob_run, "bob", r#"{"title":"bob-hitl"}"#)
        .unwrap();
}

async fn put_agent_as(
    app: &axum::Router,
    secret: &str,
    urn: &str,
    instructions: &str,
) -> StatusCode {
    let body = serde_json::json!({
        "spec": {
            "resourceId": {"urn": urn},
            "displayName": "Owned agent",
            "description": "coverage map",
            "role": "Tester",
            "systemInstructions": instructions,
            "allowAnyPlaybook": true
        }
    });
    let resp = app
        .clone()
        .oneshot(bearer_json(
            "PUT",
            "/v1/agents",
            secret,
            &format!("put-{urn}-{instructions}"),
            body,
        ))
        .await
        .unwrap();
    let status = resp.status();
    let _ = response_body(resp).await;
    status
}

/// Walks control plane, catalog, secrets, workspaces, approvals, and events.
#[tokio::test]
async fn isolation_two_user_coverage_map_a_cannot_see_or_mutate_b() {
    let store = Arc::new(SqliteWorkflowStore::in_memory().unwrap());
    store.initialize_catalog_schema().unwrap();
    let (alice, bob) = two_members(&store);
    seed_control_plane(&store);
    let app = test_app(app_state_http_only(store.clone()));
    let bob_run = "urn:vam:run:local.vam.dev/acme/run-bob";
    let bob_run_path = encode_run_path(bob_run);

    // --- Control plane: sessions ---
    let list_sessions = app
        .clone()
        .oneshot(bearer_get("/v1/sessions", &alice))
        .await
        .unwrap();
    let list_sessions_body = response_body(list_sessions).await;
    assert!(
        list_sessions_body.contains("sess-alice"),
        "{list_sessions_body}"
    );
    assert!(
        !list_sessions_body.contains("sess-bob"),
        "{list_sessions_body}"
    );

    let get_bob_session = app
        .clone()
        .oneshot(bearer_get("/v1/sessions/sess-bob", &alice))
        .await
        .unwrap();
    assert_eq!(get_bob_session.status(), StatusCode::NOT_FOUND);

    for (method, uri, idem) in [
        ("POST", "/v1/sessions/sess-bob/pause", "alice-pause-bob"),
        ("POST", "/v1/sessions/sess-bob/resume", "alice-resume-bob"),
        ("POST", "/v1/sessions/sess-bob/terminate", "alice-term-bob"),
    ] {
        let resp = app
            .clone()
            .oneshot(bearer_empty(method, uri, &alice, idem))
            .await
            .unwrap();
        assert_eq!(
            resp.status(),
            StatusCode::NOT_FOUND,
            "{method} {uri} must be 404"
        );
        let _ = response_body(resp).await;
    }

    let snap = app
        .clone()
        .oneshot(bearer_json(
            "POST",
            "/v1/sessions/sess-bob/snapshots",
            &alice,
            "alice-snap-bob",
            serde_json::json!({"kind": 1}),
        ))
        .await
        .unwrap();
    assert_eq!(snap.status(), StatusCode::NOT_FOUND);
    let _ = response_body(snap).await;

    // --- Control plane: runs ---
    let list_runs = app
        .clone()
        .oneshot(bearer_get("/v1/runs", &alice))
        .await
        .unwrap();
    let list_runs_body = response_body(list_runs).await;
    assert!(list_runs_body.contains("run-alice"), "{list_runs_body}");
    assert!(!list_runs_body.contains("run-bob"), "{list_runs_body}");

    let get_bob_run = app
        .clone()
        .oneshot(bearer_get(&format!("/v1/runs/{bob_run_path}"), &alice))
        .await
        .unwrap();
    assert_eq!(get_bob_run.status(), StatusCode::NOT_FOUND);

    let cancel_bob = app
        .clone()
        .oneshot(bearer_empty(
            "POST",
            &format!("/v1/runs/{bob_run_path}/cancel"),
            &alice,
            "alice-cancel-bob",
        ))
        .await
        .unwrap();
    assert_eq!(cancel_bob.status(), StatusCode::NOT_FOUND);
    let _ = response_body(cancel_bob).await;
    assert_eq!(store.get_run_state(bob_run).unwrap(), "RUNNING");

    // --- Events ---
    let alice_events = app
        .clone()
        .oneshot(bearer_get(
            &format!("/v1/runs/{bob_run_path}/events"),
            &alice,
        ))
        .await
        .unwrap();
    let alice_events_status = alice_events.status();
    let alice_events_body = response_body(alice_events).await;
    assert_eq!(
        alice_events_status,
        StatusCode::NOT_FOUND,
        "{alice_events_body}"
    );
    assert!(
        !alice_events_body.contains("bob-secret-prompt"),
        "{alice_events_body}"
    );

    let bob_events = app
        .clone()
        .oneshot(bearer_get(&format!("/v1/runs/{bob_run_path}/events"), &bob))
        .await
        .unwrap();
    let bob_events_status = bob_events.status();
    let bob_events_body = response_body(bob_events).await;
    assert_eq!(bob_events_status, StatusCode::OK, "{bob_events_body}");
    assert!(
        bob_events_body.contains("bob-secret-prompt"),
        "{bob_events_body}"
    );

    // --- Approvals ---
    let list_appr = app
        .clone()
        .oneshot(bearer_get("/v1/approvals", &alice))
        .await
        .unwrap();
    let list_appr_body = response_body(list_appr).await;
    assert!(list_appr_body.contains("appr-alice"), "{list_appr_body}");
    assert!(!list_appr_body.contains("appr-bob"), "{list_appr_body}");
    assert!(!list_appr_body.contains("bob-hitl"), "{list_appr_body}");

    let get_bob_appr = app
        .clone()
        .oneshot(bearer_get("/v1/approvals/appr-bob", &alice))
        .await
        .unwrap();
    let get_bob_appr_status = get_bob_appr.status();
    let get_bob_appr_body = response_body(get_bob_appr).await;
    assert_eq!(
        get_bob_appr_status,
        StatusCode::NOT_FOUND,
        "{get_bob_appr_body}"
    );
    assert!(
        !get_bob_appr_body.contains("bob-hitl"),
        "{get_bob_appr_body}"
    );

    let decide_bob = app
        .clone()
        .oneshot(bearer_json(
            "POST",
            "/v1/approvals/appr-bob/decide",
            &alice,
            "alice-decide-bob-map",
            serde_json::json!({"decision": 1}),
        ))
        .await
        .unwrap();
    let decide_status = decide_bob.status();
    let decide_body = response_body(decide_bob).await;
    assert_eq!(decide_status, StatusCode::NOT_FOUND, "{decide_body}");
    assert!(!decide_body.contains("bob-hitl"), "{decide_body}");

    // --- Secrets ---
    let put = |token: &str, value: &str, idem: &str| {
        bearer_json(
            "PUT",
            "/v1/secrets",
            token,
            idem,
            serde_json::json!({
                "bindingId": "jira/auth-header",
                "value": value,
                "kind": 2,
                "scope": 2,
                "idempotencyKey": idem
            }),
        )
    };
    assert_eq!(
        app.clone()
            .oneshot(put(&alice, "alice-header", "alice-secret-map"))
            .await
            .unwrap()
            .status(),
        StatusCode::OK
    );
    assert_eq!(
        app.clone()
            .oneshot(put(&bob, "bob-header", "bob-secret-map"))
            .await
            .unwrap()
            .status(),
        StatusCode::OK
    );

    let alice_fp = vam_orchestrator::SecretsVault::fingerprint("alice-header");
    let bob_fp = vam_orchestrator::SecretsVault::fingerprint("bob-header");

    let alice_list = app
        .clone()
        .oneshot(bearer_get("/v1/secrets", &alice))
        .await
        .unwrap();
    let alice_list_body = response_body(alice_list).await;
    assert!(alice_list_body.contains(&alice_fp), "{alice_list_body}");
    assert!(!alice_list_body.contains(&bob_fp), "{alice_list_body}");
    assert!(!alice_list_body.contains("bob-header"), "{alice_list_body}");

    let alice_get_bob = app
        .clone()
        .oneshot(bearer_get(
            "/v1/secrets/jira%2Fauth-header?scope=user",
            &alice,
        ))
        .await
        .unwrap();
    let alice_get_bob_status = alice_get_bob.status();
    let alice_get_bob_body = response_body(alice_get_bob).await;
    assert_eq!(alice_get_bob_status, StatusCode::OK, "{alice_get_bob_body}");
    assert!(
        alice_get_bob_body.contains(&alice_fp),
        "{alice_get_bob_body}"
    );
    assert!(
        !alice_get_bob_body.contains(&bob_fp),
        "{alice_get_bob_body}"
    );

    let alice_del_bob = app
        .clone()
        .oneshot(bearer_empty(
            "DELETE",
            "/v1/secrets/jira%2Fauth-header?scope=user",
            &alice,
            "alice-del-bob-secret",
        ))
        .await
        .unwrap();
    assert_eq!(alice_del_bob.status(), StatusCode::OK);
    let _ = response_body(alice_del_bob).await;

    let bob_still = app
        .clone()
        .oneshot(bearer_get(
            "/v1/secrets/jira%2Fauth-header?scope=user",
            &bob,
        ))
        .await
        .unwrap();
    let bob_still_status = bob_still.status();
    let bob_still_body = response_body(bob_still).await;
    assert_eq!(bob_still_status, StatusCode::OK, "{bob_still_body}");
    assert!(bob_still_body.contains(&bob_fp), "{bob_still_body}");

    // --- Catalog ---
    let alice_urn = "urn:vam:agent:local.vam.dev/acme/alice-map";
    let bob_urn = "urn:vam:agent:local.vam.dev/acme/bob-map";
    assert_eq!(
        put_agent_as(&app, &alice, alice_urn, "alice-draft").await,
        StatusCode::OK
    );
    assert_eq!(
        put_agent_as(&app, &bob, bob_urn, "bob-draft").await,
        StatusCode::OK
    );

    let alice_list_agents = app
        .clone()
        .oneshot(bearer_get("/v1/agents", &alice))
        .await
        .unwrap();
    let alice_list_agents_body = response_body(alice_list_agents).await;
    assert!(
        alice_list_agents_body.contains(alice_urn),
        "{alice_list_agents_body}"
    );
    assert!(
        !alice_list_agents_body.contains(bob_urn),
        "{alice_list_agents_body}"
    );

    let alice_get_bob_agent = app
        .clone()
        .oneshot(bearer_get(&format!("/v1/agents/{bob_urn}"), &alice))
        .await
        .unwrap();
    assert_eq!(alice_get_bob_agent.status(), StatusCode::NOT_FOUND);

    assert_eq!(
        put_agent_as(&app, &alice, bob_urn, "alice-steal").await,
        StatusCode::FORBIDDEN
    );

    // --- Workspaces: host prefix; guest cannot steal another user's volume ---
    assert_eq!(
        vam_orchestrator::run_context::resolve_session_workspace_id("alice", "assistant").unwrap(),
        "alice--assistant"
    );

    let alice_sessions = store.load_sessions_for_owner("alice").unwrap();
    let bob_sessions = store.load_sessions_for_owner("bob").unwrap();
    assert!(
        alice_sessions.iter().any(|s| s.workspace_id == "alice--ws"),
        "{alice_sessions:?}"
    );
    assert!(
        bob_sessions.iter().any(|s| s.workspace_id == "bob--ws"),
        "{bob_sessions:?}"
    );
    assert!(
        !alice_sessions.iter().any(|s| s.workspace_id == "bob--ws"),
        "alice must not see bob's workspace row"
    );
}

/// Single-user `local` stays on the same owner-filter path (Phase 9 parity).
#[tokio::test]
async fn isolation_two_user_coverage_map_single_user_parity() {
    let store = Arc::new(SqliteWorkflowStore::in_memory().unwrap());
    store.initialize_catalog_schema().unwrap();
    let secret = mint_api_key_secret();
    // `local` is a member: its key carries the member set (the walk never writes the catalog).
    let scopes: Vec<String> = MEMBER_SCOPES.iter().map(|s| (*s).to_string()).collect();
    store
        .create_api_key_owned(
            "local-key",
            "local",
            &secret,
            "User::\"local\"",
            &scopes,
            "local",
        )
        .unwrap();
    store
        .create_session_with_owner(
            "sess-local-map",
            None,
            "vm-local-map",
            "local--ws",
            "default",
            "local",
        )
        .unwrap();
    store
        .persist_run_spec_with_owner(
            "urn:vam:run:local.vam.dev/acme/run-local-map",
            "{}",
            Some("sess-local-map"),
            "urn:vam:agent:local",
            Some("iso-local-map"),
            "User::\"local\"",
            "local",
        )
        .unwrap();
    let app = test_app(app_state_http_only(store));

    let sessions = app
        .clone()
        .oneshot(bearer_get("/v1/sessions", &secret))
        .await
        .unwrap();
    let sessions_body = response_body(sessions).await;
    assert!(sessions_body.contains("sess-local-map"), "{sessions_body}");

    let runs = app.oneshot(bearer_get("/v1/runs", &secret)).await.unwrap();
    let runs_body = response_body(runs).await;
    assert!(runs_body.contains("run-local-map"), "{runs_body}");
}

// --- Snapshot restore: restore answers only the snapshot's owner ---

/// The tests below point the drive9 and snapshot roots (process env) at their own folder.
static SNAPSHOT_STATE_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// A two-member node with a running manager on `MockVmm`.
struct RestoreRig {
    _lock: std::sync::MutexGuard<'static, ()>,
    dir: tempfile::TempDir,
    store: Arc<SqliteWorkflowStore>,
    manager: SessionManager,
    app: axum::Router,
    alice: String,
    bob: String,
}

fn restore_rig() -> RestoreRig {
    let lock = SNAPSHOT_STATE_LOCK
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    let dir = tempfile::tempdir().expect("state tempdir");
    let _ = vam_orchestrator::signing::install(vam_orchestrator::signing::NodeKeys::ephemeral());
    for (name, key) in [
        ("drive9", "VAM_DRIVE9_ROOT"),
        ("snapshots", "VAM_SNAPSHOT_ROOT"),
    ] {
        let root = dir.path().join(name);
        std::fs::create_dir_all(&root).expect("state root");
        std::env::set_var(key, &root);
    }
    let store = Arc::new(SqliteWorkflowStore::in_memory().unwrap());
    store.initialize_catalog_schema().unwrap();
    let (alice, bob) = two_members(&store);

    let vault = SecretsVault::for_tests(store.clone());
    let cid_allocator = Arc::new(CidAllocator::default());
    let vmm_factory: VmmFactory = Arc::new(|_vm_id, _guest_cid| Box::new(MockVmm::new()));
    let (manager, cmd_rx) =
        SessionManager::new(store.clone(), cid_allocator.clone(), vmm_factory.clone());
    let (workspace_manager, catalog_cache) = drive9_runtime().expect("drive9 runtime");
    tokio::spawn(run_manager_loop(
        store.clone(),
        vault.clone(),
        cid_allocator,
        vmm_factory,
        workspace_manager,
        catalog_cache,
        Arc::new(NetResourcePool::for_tests()),
        cmd_rx,
        vam_telemetry::TelemetryCapture::default(),
    ));
    let app = test_app(AppState {
        store: store.clone(),
        vault,
        manager: manager.clone(),
        pdp: Arc::new(ControlPlanePdp::new().expect("pdp")),
        listen_addr: "127.0.0.1:8080".to_string(),
        draining: Arc::new(AtomicBool::new(false)),
        ready: Arc::new(AtomicBool::new(true)),
        e2e_mock_scripts: false,
    });
    RestoreRig {
        _lock: lock,
        dir,
        store,
        manager,
        app,
        alice,
        bob,
    }
}

/// An id no other test process uses: VM sockets are named after it.
fn unique_id(name: &str) -> String {
    format!("{name}-{}", std::process::id())
}

/// Registers the guest of one VM when its host listener appears.
fn spawn_guest(vm_id: String) -> tokio::task::JoinHandle<()> {
    tokio::spawn(async move {
        let socket = format!(
            "{}_52",
            vam_core::jail::vsock_uds_path(&vm_id).to_string_lossy()
        );
        for _ in 0..500 {
            if let Ok(stream) = UnixStream::connect(&socket).await {
                let _ = vam_vsock::run_guest_registration(stream, &vm_id, 3).await;
                return;
            }
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
    })
}

/// `owner` gets a running session on `workspace_id`.
async fn member_session(rig: &RestoreRig, owner: &str, workspace_id: &str, name: &str) -> String {
    let session_id = unique_id(&format!("src-{name}"));
    let vm_id = format!("vm-{session_id}");
    rig.store
        .create_session_with_owner(&session_id, None, &vm_id, workspace_id, "default", owner)
        .unwrap();
    let guest = spawn_guest(vm_id.clone());
    rig.manager
        .create_session(
            session_id.clone(),
            None,
            vm_id,
            workspace_id.to_string(),
            "default".to_string(),
            None,
        )
        .await
        .unwrap();
    guest.abort();
    session_id
}

/// The snapshot route, as the holder of `secret`.
async fn take_snapshot(
    rig: &RestoreRig,
    secret: &str,
    session_id: &str,
    snapshot_id: &str,
    kind: u8,
    idem: &str,
) -> (StatusCode, String) {
    let request = bearer_json(
        "POST",
        &format!("/v1/sessions/{session_id}/snapshots"),
        secret,
        idem,
        serde_json::json!({"snapshotId": {"urn": snapshot_id}, "kind": kind}),
    );
    status_of(rig, request).await
}

/// Bob boots a session on `workspace_id`, snapshots it through the route and ends it.
async fn bob_snapshot(rig: &RestoreRig, workspace_id: &str, name: &str) -> String {
    let session_id = member_session(rig, "bob", workspace_id, name).await;
    let snapshot_id = format!("snap-{name}");
    let idem = format!("snapshot-{name}");
    let (status, body) = take_snapshot(rig, &rig.bob, &session_id, &snapshot_id, 1, &idem).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    rig.manager.terminate_session(session_id).await.unwrap();
    snapshot_id
}

async fn restore(
    rig: &RestoreRig,
    secret: &str,
    snapshot_id: &str,
    new_session_id: &str,
) -> (StatusCode, String) {
    let guest = spawn_guest(format!("vm-{new_session_id}"));
    let resp = rig
        .app
        .clone()
        .oneshot(bearer_json(
            "POST",
            "/v1/sessions/restore",
            secret,
            &format!("restore-{}", new_session_id.escape_default()),
            serde_json::json!({
                "snapshotId": {"urn": snapshot_id},
                "newSessionId": {"urn": new_session_id}
            }),
        ))
        .await
        .unwrap();
    let status = resp.status();
    let body = response_body(resp).await;
    guest.abort();
    (status, body)
}

/// The answer is the one for a snapshot id that was never used, and no session was made.
async fn assert_not_found(rig: &RestoreRig, secret: &str, snapshot_id: &str, name: &str) {
    let new_session_id = unique_id(name);
    let (status, body) = restore(rig, secret, snapshot_id, &new_session_id).await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{snapshot_id}: {body}");
    let unknown = "snap-never-taken";
    let (unknown_status, unknown_body) =
        restore(rig, secret, unknown, &unique_id(&format!("{name}-unknown"))).await;
    assert_eq!(unknown_status, StatusCode::NOT_FOUND, "{unknown_body}");
    assert_eq!(
        body.replace(snapshot_id, "ID"),
        unknown_body.replace(unknown, "ID")
    );
    assert!(
        rig.store.load_session(&new_session_id).is_err(),
        "no session row for {new_session_id}"
    );
}

#[tokio::test]
async fn restore_of_another_members_snapshot_is_not_found() {
    let rig = restore_rig();
    let snapshot_id = bob_snapshot(&rig, "bob--ws", "other").await;
    assert_not_found(&rig, &rig.alice, &snapshot_id, "new-other").await;
}

#[tokio::test]
async fn restore_of_an_own_snapshot_succeeds() {
    let rig = restore_rig();
    let space = rig
        .store
        .create_space("bob", None, "Bob's Space", "api", None)
        .unwrap();
    for (workspace_id, name) in [("bob--ws", "own"), (space.space_id.as_str(), "own-space")] {
        let snapshot_id = bob_snapshot(&rig, workspace_id, name).await;
        let new_session_id = unique_id(&format!("new-{name}"));
        let (status, body) = restore(&rig, &rig.bob, &snapshot_id, &new_session_id).await;
        assert_eq!(status, StatusCode::OK, "{workspace_id}: {body}");
        assert!(body.contains(&new_session_id), "{body}");
        rig.manager.terminate_session(new_session_id).await.unwrap();
    }
}

#[tokio::test]
async fn restore_on_a_workspace_the_caller_does_not_own_is_not_found() {
    let rig = restore_rig();
    let space = rig
        .store
        .create_space("alice", None, "Alice's Space", "api", None)
        .unwrap();
    let snapshot_id = bob_snapshot(&rig, &space.space_id, "space").await;
    assert_not_found(&rig, &rig.bob, &snapshot_id, "new-space").await;
}

#[tokio::test]
async fn restore_of_a_snapshot_the_store_does_not_record_is_not_found() {
    let rig = restore_rig();
    let recorded = bob_snapshot(&rig, "bob--ws", "recorded").await;
    let root = rig.dir.path().join("snapshots");
    let meta: serde_json::Value = serde_json::from_str(
        &std::fs::read_to_string(root.join(&recorded).join("meta.json")).unwrap(),
    )
    .unwrap();
    for (snapshot_id, name) in [("snap-file-only", "file"), ("../outside-root", "outside")] {
        let mut meta = meta.clone();
        meta["snapshot_id"] = snapshot_id.into();
        std::fs::create_dir_all(root.join(snapshot_id)).unwrap();
        std::fs::write(root.join(snapshot_id).join("meta.json"), meta.to_string()).unwrap();
        for (secret, who) in [(&rig.alice, "alice"), (&rig.bob, "bob")] {
            assert_not_found(&rig, secret, snapshot_id, &format!("new-{name}-{who}")).await;
        }
    }
}

// --- Snapshot restore: the restored session is the caller's, under an unused id ---

async fn status_of(rig: &RestoreRig, request: Request<Body>) -> (StatusCode, String) {
    let resp = rig.app.clone().oneshot(request).await.unwrap();
    let status = resp.status();
    (status, response_body(resp).await)
}

#[tokio::test]
async fn restored_session_belongs_to_the_caller() {
    let rig = restore_rig();
    let snapshot_id = bob_snapshot(&rig, "bob--ws", "owner").await;
    let id = unique_id("new-owner");
    let (status, body) = restore(&rig, &rig.bob, &snapshot_id, &id).await;
    assert_eq!(status, StatusCode::OK, "{body}");

    let uri = format!("/v1/sessions/{id}");
    let (status, body) = status_of(&rig, bearer_get(&uri, &rig.bob)).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let (status, body) = status_of(&rig, bearer_get(&uri, &rig.alice)).await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{body}");

    let snapshot = bearer_json(
        "POST",
        &format!("{uri}/snapshots"),
        &rig.bob,
        "snapshot-restored",
        serde_json::json!({"snapshotId": {"urn": "snap-of-restored"}, "kind": 1}),
    );
    let (status, body) = status_of(&rig, snapshot).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let terminate = bearer_empty(
        "POST",
        &format!("{uri}/terminate"),
        &rig.bob,
        "terminate-restored",
    );
    let (status, body) = status_of(&rig, terminate).await;
    assert_eq!(status, StatusCode::OK, "{body}");
}

#[tokio::test]
async fn restore_into_a_session_id_in_use_is_a_conflict() {
    use vam_orchestrator::session::ObservedState;

    let rig = restore_rig();
    let snapshot_id = bob_snapshot(&rig, "bob--ws", "taken").await;
    let mut conflicts = Vec::new();
    for (owner, state, name) in [
        ("alice", ObservedState::Creating, "alice-creating"),
        ("alice", ObservedState::Running, "alice-running"),
        ("alice", ObservedState::Terminated, "alice-ended"),
        ("bob", ObservedState::Creating, "bob-creating"),
        ("bob", ObservedState::Failed, "bob-failed"),
    ] {
        let id = unique_id(name);
        let workspace_id = format!("{owner}--held-{name}");
        rig.store
            .create_session_with_owner(
                &id,
                None,
                &format!("vm-{id}"),
                &workspace_id,
                "default",
                owner,
            )
            .unwrap();
        if state == ObservedState::Running {
            rig.store
                .update_observed_state(&id, ObservedState::Booting)
                .unwrap();
        }
        rig.store.update_observed_state(&id, state).unwrap();
        let before = format!("{:?}", rig.store.load_session(&id).unwrap());

        let (status, body) = restore(&rig, &rig.bob, &snapshot_id, &id).await;
        assert_eq!(status, StatusCode::CONFLICT, "{name}: {body}");
        for detail in [workspace_id.as_str(), state.as_str(), "alice"] {
            assert!(!body.replace(&id, "ID").contains(detail), "{name}: {body}");
        }
        conflicts.push(body.replace(&id, "ID"));
        assert_eq!(
            format!("{:?}", rig.store.load_session(&id).unwrap()),
            before,
            "{name}"
        );
        assert_eq!(rig.store.session_owner_user_id(&id).unwrap(), owner);

        // Without the snapshot, a used id answers as an unused one does.
        let (status, body) = restore(&rig, &rig.alice, &snapshot_id, &id).await;
        assert_eq!(status, StatusCode::NOT_FOUND, "{name}: {body}");
    }
    conflicts.dedup();
    assert_eq!(conflicts.len(), 1, "{conflicts:?}");

    // Only the VM id is taken: the insert itself is refused, with the same answer.
    let id = unique_id("vm-held");
    rig.store
        .create_session_with_owner(
            &unique_id("holder"),
            None,
            &format!("vm-{id}"),
            "alice--held-vm",
            "default",
            "alice",
        )
        .unwrap();
    let (status, body) = restore(&rig, &rig.bob, &snapshot_id, &id).await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(body.replace(&id, "ID"), conflicts[0]);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn parallel_restores_under_one_id_make_one_session() {
    let rig = restore_rig();
    let snapshot_id = bob_snapshot(&rig, "bob--ws", "parallel").await;
    let id = unique_id("new-parallel");
    let (first, second) = tokio::join!(
        restore(&rig, &rig.bob, &snapshot_id, &id),
        restore(&rig, &rig.bob, &snapshot_id, &id)
    );
    let mut statuses = [first.0, second.0];
    statuses.sort();
    assert_eq!(
        statuses,
        [StatusCode::OK, StatusCode::CONFLICT],
        "{} / {}",
        first.1,
        second.1
    );
    rig.manager.terminate_session(id).await.unwrap();
}

#[tokio::test]
async fn failed_restore_leaves_no_session_creating() {
    let rig = restore_rig();
    let snapshot_id = bob_snapshot(&rig, "bob--ws", "boot-fail").await;
    let id = unique_id("new-boot-fail");
    // A file where the session's folder goes: the boot fails.
    let sessions = rig.dir.path().join("drive9").join("sessions");
    std::fs::create_dir_all(&sessions).unwrap();
    std::fs::write(sessions.join(&id), b"").unwrap();

    let (status, body) = restore(&rig, &rig.bob, &snapshot_id, &id).await;
    assert!(status.is_server_error(), "{status}: {body}");
    let record = rig.store.load_session(&id).unwrap();
    assert_eq!(record.observed_state.as_str(), "FAILED");
}

// --- Ids that name folders: a fixed set of characters, and one snapshot per id ---

/// Every path under `dir`, relative to the rig's folder.
fn paths_under(root: &std::path::Path, dir: &std::path::Path, found: &mut BTreeSet<String>) {
    for entry in std::fs::read_dir(dir).unwrap().flatten() {
        let path = entry.path();
        found.insert(path.strip_prefix(root).unwrap().display().to_string());
        if entry.file_type().is_ok_and(|t| t.is_dir()) {
            paths_under(root, &path, found);
        }
    }
}

fn rig_paths(rig: &RestoreRig) -> BTreeSet<String> {
    let mut found = BTreeSet::new();
    paths_under(rig.dir.path(), rig.dir.path(), &mut found);
    found
}

/// Ids the two routes refuse. The separator ones stay inside the rig's folder.
fn refused_ids(rig: &RestoreRig, levels_up: &str) -> Vec<String> {
    vec![
        format!("{levels_up}outside-{}", std::process::id()),
        rig.dir.path().join("absolute").display().to_string(),
        "nested/inner".to_string(),
        "..".to_string(),
        ".".to_string(),
        "back\\slash".to_string(),
        "with space".to_string(),
        "caf\u{e9}".to_string(),
        "a".repeat(129),
    ]
}

/// A file in each folder the two escaping ids name under `base`, and in `base` and above it.
fn files_to_keep(rig: &RestoreRig, base: &str, ids: &[String]) -> Vec<std::path::PathBuf> {
    let base = rig.dir.path().join(base);
    let folders = [
        base.join(&ids[0]),
        base.join(&ids[1]),
        base.join(".."),
        base.clone(),
    ];
    std::fs::create_dir_all(&base).unwrap();
    folders
        .map(|folder| {
            std::fs::create_dir_all(&folder).unwrap();
            let file = folder.join("meta.json");
            std::fs::write(&file, "kept").unwrap();
            file
        })
        .to_vec()
}

/// The files of `files` that are gone or changed.
fn not_kept(files: &[std::path::PathBuf]) -> Vec<&std::path::PathBuf> {
    files
        .iter()
        .filter(|f| std::fs::read_to_string(f).ok().as_deref() != Some("kept"))
        .collect()
}

#[tokio::test]
async fn restore_refuses_a_new_session_id_outside_the_allowed_characters() {
    let rig = restore_rig();
    let mut wrong = Vec::new();
    let ids = refused_ids(&rig, "../../");
    let kept = files_to_keep(&rig, "drive9/sessions", &ids);
    for (n, id) in ids.iter().enumerate() {
        let name = format!("ids-{n}");
        let snapshot_id = bob_snapshot(&rig, &format!("bob--{name}"), &name).await;
        let before = rig_paths(&rig);
        let (status, body) = restore(&rig, &rig.bob, &snapshot_id, id).await;
        let made: Vec<_> = rig_paths(&rig).difference(&before).cloned().collect();
        let row = rig.store.load_session(id).is_ok();
        if status == StatusCode::OK {
            let _ = rig.manager.terminate_session(id.clone()).await;
        }
        let lost = not_kept(&kept);
        if status != StatusCode::BAD_REQUEST
            || !body.contains("newSessionId")
            || !made.is_empty()
            || !lost.is_empty()
            || row
        {
            wrong.push(format!(
                "{id:?}: {status} row={row} {body}\n  made {made:?}\n  lost {lost:?}"
            ));
        }
        for file in &kept {
            std::fs::create_dir_all(file.parent().unwrap()).unwrap();
            std::fs::write(file, "kept").unwrap();
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

#[tokio::test]
async fn create_snapshot_refuses_an_id_outside_the_allowed_characters() {
    let rig = restore_rig();
    let session_id = member_session(&rig, "bob", "bob--ws", "snap-ids").await;
    let mut wrong = Vec::new();
    let ids = refused_ids(&rig, "../");
    let kept = files_to_keep(&rig, "snapshots", &ids);
    for (n, id) in ids.iter().enumerate() {
        let before = rig_paths(&rig);
        let idem = format!("ids-{n}");
        let (status, body) = take_snapshot(&rig, &rig.bob, &session_id, id, 1, &idem).await;
        let made: Vec<_> = rig_paths(&rig).difference(&before).cloned().collect();
        let row = rig.store.load_snapshot_meta(id).is_ok();
        let lost = not_kept(&kept);
        if status != StatusCode::BAD_REQUEST
            || !body.contains("snapshotId")
            || !made.is_empty()
            || !lost.is_empty()
            || row
        {
            wrong.push(format!(
                "{id:?}: {status} row={row} {body}\n  made {made:?}\n  lost {lost:?}"
            ));
        }
        for file in &kept {
            std::fs::write(file, "kept").unwrap();
        }
    }
    // Every allowed character, at the longest length.
    let longest = format!("Az09-_.:{}", "a".repeat(120));
    let (status, body) = take_snapshot(&rig, &rig.bob, &session_id, &longest, 1, "longest").await;
    assert_eq!(status, StatusCode::OK, "{body}");
    rig.manager.terminate_session(session_id).await.unwrap();
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

/// Appends `mark` to a session's disk image, after the file system in it.
fn mark_disk(rig: &RestoreRig, session_id: &str, mark: &str) {
    let image = rig
        .dir
        .path()
        .join("drive9/sessions")
        .join(session_id)
        .join("drive9.ext4");
    let mut image = std::fs::OpenOptions::new()
        .append(true)
        .open(image)
        .expect("session disk image");
    std::io::Write::write_all(&mut image, mark.as_bytes()).unwrap();
}

#[tokio::test]
async fn create_snapshot_under_an_id_in_use_changes_nothing() {
    let rig = restore_rig();
    let id = "snap-held";
    let folder = rig.dir.path().join("snapshots").join(id);
    let files = || ["meta.json", "disk.ext4"].map(|f| std::fs::read(folder.join(f)).unwrap());

    // Bob takes the id. One running session at a time: the mock VMM has one pid.
    let bob = member_session(&rig, "bob", "bob--held", "held-bob").await;
    mark_disk(&rig, &bob, "bob");
    let (status, body) = take_snapshot(&rig, &rig.bob, &bob, id, 2, "held-bob").await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let before = files();
    let row = format!("{:?}", rig.store.load_snapshot_meta(id).unwrap());

    let mut wrong = Vec::new();
    for (owner, secret) in [("bob", &rig.bob), ("alice", &rig.alice)] {
        let session_id = if owner == "bob" {
            bob.clone()
        } else {
            rig.manager.terminate_session(bob.clone()).await.unwrap();
            member_session(&rig, "alice", "alice--held", "held-alice").await
        };
        mark_disk(&rig, &session_id, "later");
        let idem = format!("held-again-{owner}");
        let (status, body) = take_snapshot(&rig, secret, &session_id, id, 2, &idem).await;
        let after = files();
        let kept = [after[0] == before[0], after[1] == before[1]];
        if status != StatusCode::CONFLICT
            || !body.contains("snapshotId is already in use")
            || kept != [true, true]
        {
            wrong.push(format!(
                "{owner}: {status} [meta.json, disk.ext4] kept={kept:?} {body}"
            ));
        }
        std::fs::write(folder.join("meta.json"), &before[0]).unwrap();
        std::fs::write(folder.join("disk.ext4"), &before[1]).unwrap();
        assert_eq!(
            format!("{:?}", rig.store.load_snapshot_meta(id).unwrap()),
            row
        );
        if owner == "alice" {
            rig.manager.terminate_session(session_id).await.unwrap();
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

#[tokio::test]
async fn restore_needs_access_to_the_workspaces_agent() {
    use vam_orchestrator::agent_access::{AccessMode, Visibility};

    let rig = restore_rig();
    let urn = "urn:vam:agent:restore-access";
    let spec: vam_spec::v1::AgentSpec = vam_spec::encoding::json_to_proto(
        "vam.v1.AgentSpec",
        &serde_json::json!({"resourceId": {"urn": urn}, "displayName": "Restore access",
            "description": "d", "role": "r", "systemInstructions": "i", "allowAnyPlaybook": true})
        .to_string(),
    )
    .unwrap();
    rig.store
        .put_agent_released_with_owner(&spec, "alice")
        .unwrap();
    let policy = |visibility, mode| {
        rig.store
            .put_agent_access_policy(urn, visibility, mode, "alice")
            .unwrap();
    };
    // Bob adds the agent, and keeps that access when it becomes restricted.
    policy(Visibility::Org, AccessMode::Open);
    let add = bearer_json(
        "POST",
        &format!("/v1/agents/{urn}/access"),
        &rig.bob,
        "add",
        serde_json::json!({}),
    );
    let (status, body) = status_of(&rig, add).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    policy(Visibility::Restricted, AccessMode::Approval);

    let space = rig
        .store
        .create_space("bob", Some(urn), "agent-space", "api", None)
        .unwrap()
        .space_id;
    let bound = bob_snapshot(&rig, &space, "bound").await;
    let unbound = bob_snapshot(&rig, "bob--ws", "unbound").await;

    let id = unique_id("with-access");
    let (status, body) = restore(&rig, &rig.bob, &bound, &id).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    rig.manager.terminate_session(id).await.unwrap();

    rig.store
        .revoke_access(urn, "bob", "alice", Some("ended"))
        .unwrap();
    let create = bearer_json(
        "POST",
        "/v1/sessions",
        &rig.bob,
        "create-without-access",
        serde_json::json!({"workspaceId": space}),
    );
    let refused = status_of(&rig, create).await;
    assert_ne!(refused.0, StatusCode::OK, "{}", refused.1);

    let id = unique_id("without-access");
    assert_eq!(restore(&rig, &rig.bob, &bound, &id).await, refused);
    assert!(
        rig.store.load_session(&id).is_err(),
        "no session row for {id}"
    );

    let id = unique_id("no-agent");
    let (status, body) = restore(&rig, &rig.bob, &unbound, &id).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    rig.manager.terminate_session(id).await.unwrap();
}
