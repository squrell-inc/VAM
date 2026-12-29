//! The dashboard routes and the places of a pin through the real router (AH-R403, AH-R409). What a
//! person sees is proven by the process scenarios.

use std::sync::atomic::AtomicBool;
use std::sync::Arc;

use axum::body::Body;
use axum::http::{Request, StatusCode};
use serde_json::Value;
use tower::ServiceExt;
use vam_core::{CidAllocator, MockVmm};
use vam_orchestrator::api::auth::ControlPlanePdp;
use vam_orchestrator::api::{self, AppState};
use vam_orchestrator::keys::{mint_api_key_secret, ScopeMode};
use vam_orchestrator::manager::SessionManager;
use vam_orchestrator::secrets::SecretsVault;
use vam_orchestrator::users::UserRole;
use vam_orchestrator::workflow::SqliteWorkflowStore;
use vam_orchestrator::VmmFactory;

struct World {
    store: Arc<SqliteWorkflowStore>,
    app: axum::Router,
}

fn world() -> World {
    let store = Arc::new(SqliteWorkflowStore::in_memory().unwrap());
    store.initialize_catalog_schema().unwrap();
    let vmm_factory: VmmFactory = Arc::new(|_vm_id, _guest_cid| Box::new(MockVmm::new()));
    let (manager, _rx) = SessionManager::new(
        store.clone(),
        Arc::new(CidAllocator::default()),
        vmm_factory,
    );
    let app = api::router(AppState {
        store: store.clone(),
        vault: SecretsVault::for_tests(store.clone()),
        manager,
        pdp: Arc::new(ControlPlanePdp::new().expect("pdp")),
        listen_addr: "127.0.0.1:8080".to_string(),
        draining: Arc::new(AtomicBool::new(false)),
        ready: Arc::new(AtomicBool::new(true)),
        e2e_mock_scripts: false,
    });
    World { store, app }
}

impl World {
    /// The operator `ops`, whose keys carry exactly the scopes named here.
    fn key(&self, name: &str, scopes: &[&str]) -> String {
        let _ = self
            .store
            .create_user_with_role("ops", "ops", UserRole::Operator);
        let secret = mint_api_key_secret();
        let scopes: Vec<String> = scopes.iter().map(|s| (*s).to_string()).collect();
        self.store
            .create_api_key_owned_with_mode(
                name,
                name,
                &secret,
                "User::\"ops\"",
                &scopes,
                "ops",
                ScopeMode::Explicit,
            )
            .expect("mint key");
        secret
    }

    async fn send(&self, key: &str, method: &str, uri: &str, body: &str) -> (StatusCode, Value) {
        let request = Request::builder()
            .method(method)
            .uri(uri)
            .header("authorization", format!("Bearer {key}"))
            .header("content-type", "application/json")
            .body(Body::from(body.to_string()))
            .unwrap();
        let response = self.app.clone().oneshot(request).await.unwrap();
        let status = response.status();
        let bytes = axum::body::to_bytes(response.into_body(), usize::MAX)
            .await
            .unwrap();
        (
            status,
            serde_json::from_slice(&bytes).unwrap_or(Value::Null),
        )
    }
}

/// AH-R409.
#[tokio::test]
async fn dashboards_need_runs_write() {
    let w = world();
    let (reads, writes) = (
        w.key("reads", &["runs:read"]),
        w.key("writes", &["runs:write"]),
    );
    let (status, made) = w
        .send(&writes, "POST", "/v1/dashboards", r#"{"name":"Finance"}"#)
        .await;
    assert_eq!(status, StatusCode::CREATED, "{made}");
    let id = made["dashboardId"].as_str().unwrap();
    let one = format!("/v1/dashboards/{id}");
    let order = format!(r#"{{"dashboardIds":["{id}"]}}"#);
    for (method, uri, body, allowed) in [
        ("GET", "/v1/dashboards", "", StatusCode::OK),
        (
            "POST",
            "/v1/dashboards",
            r#"{"name":"Sales"}"#,
            StatusCode::CREATED,
        ),
        ("PATCH", one.as_str(), r#"{"name":"Money"}"#, StatusCode::OK),
        (
            "PUT",
            "/v1/dashboards/order",
            order.as_str(),
            StatusCode::BAD_REQUEST,
        ),
        ("DELETE", one.as_str(), "", StatusCode::NO_CONTENT),
    ] {
        let (status, answer) = w.send(&reads, method, uri, body).await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{method} {uri}: {answer}");
        let (status, answer) = w.send(&writes, method, uri, body).await;
        assert_eq!(status, allowed, "{method} {uri}: {answer}");
    }
}

/// AH-R403: a size and places in one body are saved together, or not at all.
#[tokio::test]
async fn a_bad_size_leaves_the_place_too() {
    let w = world();
    let key = w.key("writes", &["runs:write"]);
    let (_, made) = w
        .send(&key, "POST", "/v1/dashboards", r#"{"name":"Finance"}"#)
        .await;
    let id = made["dashboardId"].as_str().unwrap();
    let (status, pin) = w
        .send(&key, "POST", "/v1/pins", r#"{"kind":"inbox"}"#)
        .await;
    assert_eq!(status, StatusCode::CREATED, "{pin}");
    let uri = format!("/v1/pins/{}", pin["pinId"].as_str().unwrap());
    for (body, refused) in [
        (
            format!(r#"{{"cols":9,"rows":1,"dashboardId":"{id}"}}"#),
            StatusCode::BAD_REQUEST,
        ),
        (
            r#"{"cols":4,"rows":3,"dashboardId":"db_none"}"#.into(),
            StatusCode::NOT_FOUND,
        ),
        (
            r#"{"cols":4,"rows":3,"sidebar":true}"#.into(),
            StatusCode::BAD_REQUEST,
        ),
        (
            r#"{"cols":4,"rows":3,"dashboardId":null}"#.into(),
            StatusCode::BAD_REQUEST,
        ),
    ] {
        let (status, answer) = w.send(&key, "PATCH", &uri, &body).await;
        assert_eq!(status, refused, "{body}: {answer}");
        let (_, now) = w.send(&key, "GET", "/v1/pins", "").await;
        assert_eq!(now["pins"][0], pin, "{body}");
    }
    let body = format!(r#"{{"cols":4,"rows":3,"dashboardId":"{id}"}}"#);
    let (status, moved) = w.send(&key, "PATCH", &uri, &body).await;
    assert_eq!(status, StatusCode::OK, "{moved}");
    assert_eq!((&moved["cols"], &moved["rows"]), (&4.into(), &3.into()));
    assert_eq!(moved["dashboardId"], id);
}
