//! Model records HTTP: `GET /v1/models`, `PUT` and `DELETE /v1/node/models/{id}`.

use std::sync::atomic::AtomicBool;
use std::sync::Arc;

use axum::body::Body;
use axum::http::{Request, StatusCode};
use tower::ServiceExt;
use vam_core::{CidAllocator, MockVmm};
use vam_orchestrator::api::auth::ControlPlanePdp;
use vam_orchestrator::api::{self, AppState};
use vam_orchestrator::keys::{
    mint_api_key_secret, BROKERS_ADMIN_SCOPE, MEMBER_SCOPES, ORG_ADMIN_SCOPES,
};
use vam_orchestrator::manager::SessionManager;
use vam_orchestrator::secrets::SecretsVault;
use vam_orchestrator::users::UserRole;
use vam_orchestrator::workflow::SqliteWorkflowStore;
use vam_orchestrator::VmmFactory;

fn test_app(state: AppState) -> axum::Router {
    api::router(state)
}

fn app_state_http_only(store: Arc<SqliteWorkflowStore>) -> (AppState, tempfile::TempDir) {
    let dir = tempfile::tempdir().expect("drive9");
    std::env::set_var("VAM_DRIVE9_ROOT", dir.path());
    let vault = SecretsVault::for_tests(store.clone());
    let cid_allocator = Arc::new(CidAllocator::default());
    let vmm_factory: VmmFactory = Arc::new(|_vm_id, _guest_cid| Box::new(MockVmm::new()));
    let (manager, _cmd_rx) = SessionManager::new(store.clone(), cid_allocator, vmm_factory);
    (
        AppState {
            store,
            vault,
            manager,
            pdp: Arc::new(ControlPlanePdp::new().expect("pdp")),
            listen_addr: "127.0.0.1:8080".to_string(),
            draining: Arc::new(AtomicBool::new(false)),
            ready: Arc::new(AtomicBool::new(true)),
            e2e_mock_scripts: false,
        },
        dir,
    )
}

fn mint_user_key(
    store: &SqliteWorkflowStore,
    user_id: &str,
    role: UserRole,
    scopes: &[&str],
) -> String {
    let _ = store.create_user_with_role(user_id, user_id, role);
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
        .expect("mint user key");
    secret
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

async fn call(
    app: &axum::Router,
    method: &str,
    uri: &str,
    secret: Option<&str>,
    idem: Option<&str>,
    body: Option<serde_json::Value>,
) -> (StatusCode, String) {
    let mut request = Request::builder().method(method).uri(uri);
    if let Some(secret) = secret {
        request = request.header("authorization", format!("Bearer {secret}"));
    }
    if let Some(idem) = idem {
        request = request.header("Idempotency-Key", idem);
    }
    let body = match body {
        Some(b) => {
            request = request.header("content-type", "application/json");
            Body::from(b.to_string())
        }
        None => Body::empty(),
    };
    let resp = app
        .clone()
        .oneshot(request.body(body).unwrap())
        .await
        .unwrap();
    let status = resp.status();
    (status, response_body(resp).await)
}

fn record(name: &str, input_micro: i64) -> serde_json::Value {
    serde_json::json!({
        "provider": "anthropic", "modelName": name, "displayName": "Team Haiku",
        "inputModalities": ["text"], "outputModalities": ["text"], "contextWindow": 200000,
        "supportsTools": true, "supportsStructuredOutput": true,
        "prices": {"inputMicro": input_micro, "outputMicro": 4000000, "cacheReadMicro": 80000, "cacheWriteMicro": 1000000},
        "enabled": true
    })
}

#[tokio::test]
async fn list_models_requires_node_read() {
    let store = Arc::new(SqliteWorkflowStore::in_memory().unwrap());
    let no_scope = mint_user_key(&store, "nobody", UserRole::Member, &["runs:write"]);
    let member = mint_user_key(&store, "member", UserRole::Member, MEMBER_SCOPES);
    let (state, _dir) = app_state_http_only(store);
    let app = test_app(state);

    let (status, _) = call(&app, "GET", "/v1/models", None, None, None).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    let (status, _) = call(&app, "GET", "/v1/models", Some(&no_scope), None, None).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    let (status, body) = call(&app, "GET", "/v1/models", Some(&member), None, None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert!(body.contains("gpt-4o"), "{body}");
    assert!(
        !body.contains("endpoint") && !body.contains("secret"),
        "{body}"
    );
}

#[tokio::test]
async fn models_are_written_listed_filtered_and_removed() {
    let store = Arc::new(SqliteWorkflowStore::in_memory().unwrap());
    let operator = mint_user_key(
        &store,
        "operator",
        UserRole::Operator,
        &[BROKERS_ADMIN_SCOPE],
    );
    let member = mint_user_key(&store, "member", UserRole::Member, MEMBER_SCOPES);
    let (state, _dir) = app_state_http_only(store);
    let app = test_app(state);

    // A member and a missing key are refused; so is a PUT without an idempotency key.
    let (status, _) = call(
        &app,
        "PUT",
        "/v1/node/models/team-haiku",
        Some(&member),
        Some("a"),
        Some(record("team-haiku", 1)),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    let (status, _) = call(
        &app,
        "PUT",
        "/v1/node/models/team-haiku",
        Some(&operator),
        None,
        Some(record("team-haiku", 1)),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);

    let (status, body) = call(
        &app,
        "PUT",
        "/v1/node/models/team-haiku",
        Some(&operator),
        Some("b"),
        Some(record("team-haiku", 800000)),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert!(
        body.contains(r#""allowed":true,"source":"operator""#),
        "{body}"
    );
    let (_, list) = call(&app, "GET", "/v1/models", Some(&member), None, None).await;
    assert!(
        list.contains("team-haiku") && !list.contains("endpoint"),
        "{list}"
    );

    let (status, body) = call(
        &app,
        "GET",
        "/v1/models?output=smell",
        Some(&member),
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    let (status, body) = call(
        &app,
        "GET",
        "/v1/models?output=embedding",
        Some(&member),
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert!(!body.contains("team-haiku"), "{body}");

    let (status, _) = call(
        &app,
        "DELETE",
        "/v1/node/models/team-haiku",
        Some(&operator),
        Some("c"),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    let (status, body) = call(
        &app,
        "DELETE",
        "/v1/node/models/gpt-4o",
        Some(&operator),
        Some("d"),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert!(body.contains("disable"), "{body}");
    let (status, _) = call(
        &app,
        "DELETE",
        "/v1/node/models/nope",
        Some(&operator),
        Some("e"),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn an_org_admin_changes_model_records_but_not_reads_node_usage() {
    let store = Arc::new(SqliteWorkflowStore::in_memory().unwrap());
    let admin = mint_user_key(&store, "admin", UserRole::OrgAdmin, ORG_ADMIN_SCOPES);
    let narrow = mint_user_key(&store, "narrow", UserRole::OrgAdmin, MEMBER_SCOPES);
    let (state, _dir) = app_state_http_only(store);
    let app = test_app(state);
    let uri = "/v1/node/models/team-haiku";
    let body = || Some(record("team-haiku", 800000));

    let (status, text) = call(&app, "PUT", uri, Some(&admin), Some("a"), body()).await;
    assert_eq!(status, StatusCode::OK, "{text}");
    // An admin's key without the admin scope can't.
    let (status, text) = call(&app, "PUT", uri, Some(&narrow), Some("b"), body()).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{text}");
    assert!(text.contains("users:admin"), "{text}");
    let (status, _) = call(&app, "DELETE", uri, Some(&narrow), Some("c"), None).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    let (status, _) = call(&app, "DELETE", uri, Some(&admin), Some("d"), None).await;
    assert_eq!(status, StatusCode::NO_CONTENT);

    let usage = "/v1/node/model-usage";
    let (status, _) = call(&app, "GET", usage, Some(&admin), None, None).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
}
