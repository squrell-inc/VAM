//! Ask-colleague AC1, route level: the per-user limit on `GET /v1/people` (AC-R21) and the
//! refusal of an `allow` on `builtin:ask_person` at release (AC-R28).
//!
//! Own test binary: the people limit is read from the environment once per process.

use std::sync::atomic::AtomicBool;
use std::sync::Arc;

use axum::body::Body;
use axum::http::{Request, StatusCode};
use tower::ServiceExt;
use vam_core::{CidAllocator, MockVmm};
use vam_orchestrator::api::auth::ControlPlanePdp;
use vam_orchestrator::api::{self, AppState};
use vam_orchestrator::keys::{mint_api_key_secret, PUBLISHER_SCOPES};
use vam_orchestrator::manager::SessionManager;
use vam_orchestrator::secrets::SecretsVault;
use vam_orchestrator::users::UserRole;
use vam_orchestrator::workflow::SqliteWorkflowStore;
use vam_orchestrator::VmmFactory;

fn app_for(store: Arc<SqliteWorkflowStore>) -> axum::Router {
    if std::env::var("VAM_DRIVE9_ROOT").is_err() {
        std::env::set_var("VAM_DRIVE9_ROOT", "/tmp/vam-test-drive9");
    }
    let vault = SecretsVault::for_tests(store.clone());
    let cid_allocator = Arc::new(CidAllocator::default());
    let vmm_factory: VmmFactory = Arc::new(|_vm_id, _guest_cid| Box::new(MockVmm::new()));
    let (manager, _cmd_rx) = SessionManager::new(store.clone(), cid_allocator, vmm_factory);
    api::router(AppState {
        store,
        vault,
        manager,
        pdp: Arc::new(ControlPlanePdp::new().expect("pdp")),
        listen_addr: "127.0.0.1:8080".to_string(),
        draining: Arc::new(AtomicBool::new(false)),
        ready: Arc::new(AtomicBool::new(true)),
        e2e_mock_scripts: false,
    })
}

fn mint_key(store: &SqliteWorkflowStore, user_id: &str, scopes: &[&str]) -> String {
    store.initialize_catalog_schema().unwrap();
    store
        .create_user_with_role(user_id, user_id, UserRole::Publisher)
        .unwrap();
    let secret = mint_api_key_secret();
    let scopes: Vec<String> = scopes.iter().map(|s| (*s).to_string()).collect();
    store
        .create_api_key_owned(
            &format!("key-{user_id}"),
            user_id,
            &secret,
            &format!("User::\"{user_id}\""),
            &scopes,
            user_id,
        )
        .expect("mint key");
    secret
}

async fn body_text(response: axum::response::Response) -> String {
    String::from_utf8(
        axum::body::to_bytes(response.into_body(), usize::MAX)
            .await
            .unwrap()
            .to_vec(),
    )
    .unwrap()
}

/// AC-R21: past the per-user limit `GET /v1/people` answers 429 with the reason and a wait. The
/// limit is the one `VAMD_PEOPLE_PER_MINUTE` gives, and each user has a bucket of their own.
#[tokio::test]
async fn get_people_answers_429_past_the_per_user_limit() {
    std::env::set_var("VAMD_PEOPLE_PER_MINUTE", "3");
    let store = Arc::new(SqliteWorkflowStore::in_memory().unwrap());
    let alice = mint_key(&store, "rlalice", PUBLISHER_SCOPES);
    let bob = mint_key(&store, "rlbob", PUBLISHER_SCOPES);
    let app = app_for(store);
    let get = |secret: &str| {
        let request = Request::builder()
            .method("GET")
            .uri("/v1/people?q=ad")
            .header("authorization", format!("Bearer {secret}"))
            .body(Body::empty())
            .unwrap();
        let app = app.clone();
        async move { app.oneshot(request).await.unwrap() }
    };
    for n in 0..3 {
        let response = get(&alice).await;
        assert_eq!(response.status(), StatusCode::OK, "call {n}");
    }
    let refused = get(&alice).await;
    assert_eq!(refused.status(), StatusCode::TOO_MANY_REQUESTS);
    assert_eq!(
        refused
            .headers()
            .get("X-VAM-Rate-Limited-Reason")
            .expect("reason header"),
        "people-rate"
    );
    assert!(refused.headers().contains_key("retry-after"));
    // Another user is not charged for alice's calls.
    assert_eq!(get(&bob).await.status(), StatusCode::OK);
}

/// AC-R28: releasing an agent whose draft allows `builtin:ask_person` is a 400 that names the
/// tool; with the rule set to `ask` the same release goes through.
#[tokio::test]
async fn release_with_allow_on_ask_person_answers_400() {
    let store = Arc::new(SqliteWorkflowStore::in_memory().unwrap());
    let secret = mint_key(&store, "relpub", PUBLISHER_SCOPES);
    let app = app_for(store);
    let send = |method: &'static str, uri: String, idem: String, body: serde_json::Value| {
        let request = Request::builder()
            .method(method)
            .uri(uri)
            .header("authorization", format!("Bearer {secret}"))
            .header("Idempotency-Key", idem)
            .header("content-type", "application/json")
            .body(Body::from(body.to_string()))
            .unwrap();
        let app = app.clone();
        async move {
            let response = app.oneshot(request).await.unwrap();
            let status = response.status();
            (status, body_text(response).await)
        }
    };
    let put = |urn: &str, decision: &str| {
        serde_json::json!({
            "spec": {
                "resourceId": {"urn": urn},
                "displayName": "Asker",
                "description": "ask_person release test",
                "role": "Tester",
                "systemInstructions": "x",
                "allowAnyPlaybook": true,
                "permissions": {"tools": {"default": "ask", "rules": [
                    {"target": "builtin:ask_person", "decision": decision}
                ]}}
            }
        })
    };
    let release = serde_json::json!({"version": {"major": 1, "minor": 0, "patch": 0}});

    let allow_urn = "urn:vam:agent:local.vam.dev/acme/asker-allow";
    let (status, text) = send(
        "PUT",
        "/v1/agents".into(),
        "put-allow".into(),
        put(allow_urn, "allow"),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{text}");
    let (status, text) = send(
        "POST",
        format!("/v1/agents/{allow_urn}/release"),
        "rel-allow".into(),
        release.clone(),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{text}");
    assert!(text.contains("builtin:ask_person"), "{text}");

    let ask_urn = "urn:vam:agent:local.vam.dev/acme/asker-ask";
    let (status, text) = send(
        "PUT",
        "/v1/agents".into(),
        "put-ask".into(),
        put(ask_urn, "ask"),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{text}");
    let (status, text) = send(
        "POST",
        format!("/v1/agents/{ask_urn}/release"),
        "rel-ask".into(),
        release,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{text}");
}
