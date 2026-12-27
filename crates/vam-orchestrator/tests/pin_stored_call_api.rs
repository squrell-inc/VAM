//! `GET`, `PUT` and `DELETE /v1/pins/{id}/stored-call` through the real router (SR-R2 to SR-R11,
//! SR-R38, SR-R41, SR-R42). The refresh itself is the next wave's.

use std::sync::atomic::AtomicBool;
use std::sync::Arc;

use axum::body::Body;
use axum::http::{Request, StatusCode};
use tower::ServiceExt;
use vam_core::{CidAllocator, MockVmm};
use vam_orchestrator::api::auth::ControlPlanePdp;
use vam_orchestrator::api::{self, AppState};
use vam_orchestrator::keys::{mint_api_key_secret, ScopeMode, MEMBER_SCOPES};
use vam_orchestrator::manager::SessionManager;
use vam_orchestrator::pins::{NewPin, PinRow};
use vam_orchestrator::secrets::SecretsVault;
use vam_orchestrator::users::UserRole;
use vam_orchestrator::workflow::SqliteWorkflowStore;
use vam_orchestrator::VmmFactory;
use vam_spec::widget_size::WidgetSize;

fn app_state(store: Arc<SqliteWorkflowStore>) -> AppState {
    static LIMITS_OFF: std::sync::Once = std::sync::Once::new();
    LIMITS_OFF.call_once(|| {
        vam_orchestrator::api::rate_limit::install(
            vam_orchestrator::api::rate_limit::RateLimitConfig {
                enabled: false,
                ..Default::default()
            },
        )
    });
    if std::env::var("VAM_DRIVE9_ROOT").is_err() {
        std::env::set_var("VAM_DRIVE9_ROOT", "/tmp/vam-test-drive9");
    }
    let vault = SecretsVault::for_tests(store.clone());
    let vmm_factory: VmmFactory = Arc::new(|_vm_id, _guest_cid| Box::new(MockVmm::new()));
    let (manager, _rx) = SessionManager::new(
        store.clone(),
        Arc::new(CidAllocator::default()),
        vmm_factory,
    );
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

fn mint_key(store: &SqliteWorkflowStore, user: &str, role: UserRole, scopes: &[&str]) -> String {
    let _ = store.create_user_with_role(user, user, role);
    let secret = mint_api_key_secret();
    let scopes: Vec<String> = scopes.iter().map(|s| (*s).to_string()).collect();
    store
        .create_api_key_owned_with_mode(
            &format!("key-{user}"),
            user,
            &secret,
            &format!("User::\"{user}\""),
            &scopes,
            user,
            ScopeMode::Role,
        )
        .expect("mint key");
    secret
}

use vam_orchestrator::mcp_client::McpTool;
use vam_orchestrator::mcp_registry::McpAuthMode;
use vam_orchestrator::secrets::SecretScope;

struct World {
    store: Arc<SqliteWorkflowStore>,
    app: axum::Router,
    ana: String,
    bob: String,
}

fn world() -> World {
    let store = Arc::new(SqliteWorkflowStore::in_memory().unwrap());
    store.initialize_catalog_schema().unwrap();
    let ana = mint_key(&store, "ana", UserRole::Member, MEMBER_SCOPES);
    let bob = mint_key(&store, "bob", UserRole::Member, MEMBER_SCOPES);
    let app = api::router(app_state(store.clone()));
    World {
        store,
        app,
        ana,
        bob,
    }
}

fn connect(w: &World, scope: SecretScope, owner: &str, class: Option<i32>) {
    let tool = McpTool {
        name: "list_issues".into(),
        input_schema: serde_json::json!({ "type": "object" }),
        ..Default::default()
    };
    w.store
        .upsert_mcp_connection(
            scope,
            owner,
            "linear",
            "https://mcp.example/mcp",
            "",
            &[],
            &[tool],
            McpAuthMode::Static,
            None,
        )
        .unwrap();
    if let Some(class) = class {
        let m = std::collections::BTreeMap::from([("list_issues".to_string(), class)]);
        w.store
            .set_mcp_side_effects(scope, owner, "linear", &m)
            .unwrap();
    }
}

fn card(w: &World, user: &str, tool: &str, args: Option<&str>) -> PinRow {
    w.store
        .insert_pin(&NewPin {
            user_id: user,
            kind: "tool_card",
            size: WidgetSize::MEDIUM,
            run_id: Some("run-1"),
            call_id: Some("call-1"),
            tool: Some(tool),
            skill: Some(""),
            args_json: args,
            space_id: Some("sp_a"),
            ..Default::default()
        })
        .unwrap()
}

async fn call(
    w: &World,
    secret: &str,
    method: &str,
    pin: &str,
    body: Option<serde_json::Value>,
) -> (StatusCode, serde_json::Value) {
    let mut req = Request::builder()
        .method(method)
        .uri(format!("/v1/pins/{pin}/stored-call"))
        .header("authorization", format!("Bearer {secret}"));
    let payload = match body {
        Some(b) => {
            req = req.header("content-type", "application/json");
            Body::from(b.to_string())
        }
        None => Body::empty(),
    };
    let resp = w
        .app
        .clone()
        .oneshot(req.body(payload).unwrap())
        .await
        .unwrap();
    let status = resp.status();
    let bytes = axum::body::to_bytes(resp.into_body(), usize::MAX)
        .await
        .unwrap();
    (
        status,
        serde_json::from_slice(&bytes).unwrap_or(serde_json::Value::Null),
    )
}

async fn put_ana(w: &World, pin: &str) -> (StatusCode, serde_json::Value) {
    call(w, &w.ana, "PUT", pin, consent(serde_json::Value::Null)).await
}

fn consent(timer: serde_json::Value) -> Option<serde_json::Value> {
    Some(serde_json::json!({ "consent": true, "timer_minutes": timer }))
}

#[tokio::test]
async fn the_owner_sees_eligible_agrees_and_withdraws() {
    let w = world();
    connect(&w, SecretScope::User, "ana", Some(1));
    let pin = card(&w, "ana", "linear__list_issues", Some("{}"));
    let (s, b) = call(&w, &w.ana, "GET", &pin.pin_id, None).await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(b["state"], "eligible");
    assert_eq!(b["tool_label"], "list_issues");
    assert_eq!(b["connection_label"], "linear");
    assert_eq!(b["floor_minutes"], 5);
    let (s, b) = call(&w, &w.ana, "PUT", &pin.pin_id, consent(10.into())).await;
    assert_eq!(
        (s, b["state"].as_str(), b["timer_minutes"].as_i64()),
        (StatusCode::OK, Some("active"), Some(10))
    );
    let row = w.store.get_stored_call(&pin.pin_id).unwrap().unwrap();
    assert_eq!(
        (row.source.as_str(), row.tool.as_str()),
        ("mcp", "list_issues")
    );
    assert_eq!(row.connection_id.as_deref(), Some("linear"));
    let (s, _) = call(&w, &w.ana, "DELETE", &pin.pin_id, None).await;
    assert_eq!(s, StatusCode::NO_CONTENT);
    let (_, b) = call(&w, &w.ana, "GET", &pin.pin_id, None).await;
    assert_eq!(b["state"], "eligible");
}

#[tokio::test]
async fn anyone_but_the_pinning_person_gets_404_on_all_three_routes() {
    let w = world();
    connect(&w, SecretScope::User, "ana", Some(1));
    let pin = card(&w, "ana", "linear__list_issues", Some("{}"));
    call(
        &w,
        &w.ana,
        "PUT",
        &pin.pin_id,
        consent(serde_json::Value::Null),
    )
    .await;
    for method in ["GET", "PUT", "DELETE"] {
        let (s, b) = call(
            &w,
            &w.bob,
            method,
            &pin.pin_id,
            consent(serde_json::Value::Null),
        )
        .await;
        assert_eq!(s, StatusCode::NOT_FOUND, "{method}");
        assert_eq!(b["code"], "NotFound");
    }
    // Bob's DELETE left Ana's row.
    assert!(w.store.get_stored_call(&pin.pin_id).unwrap().is_some());
}

#[tokio::test]
async fn put_refuses_with_a_409_reason_in_the_documented_order() {
    let w = world();
    // No tool call: an Inbox pin.
    let inbox = w
        .store
        .insert_pin(&NewPin {
            user_id: "ana",
            kind: "inbox",
            size: WidgetSize::SMALL,
            ..Default::default()
        })
        .unwrap();
    let (s, b) = put_ana(&w, &inbox.pin_id).await;
    assert_eq!(
        (s, b["reason"].as_str(), b["code"].as_str()),
        (
            StatusCode::CONFLICT,
            Some("no_tool_call"),
            Some("FailedPrecondition")
        )
    );
    // Not a host tool: a skill tool.
    let skill = card(&w, "ana", "mail_list", Some("{}"));
    assert_eq!(
        put_ana(&w, &skill.pin_id).await.1["reason"],
        "not_host_tool"
    );
    // Someone else's connection: an org row.
    connect(&w, SecretScope::Org, "", Some(1));
    let pin = card(&w, "ana", "linear__list_issues", Some("{}"));
    let (s, b) = put_ana(&w, &pin.pin_id).await;
    assert_eq!(
        (s, b["reason"].as_str()),
        (StatusCode::CONFLICT, Some("connection_not_yours"))
    );
    let (_, g) = call(&w, &w.ana, "GET", &pin.pin_id, None).await;
    assert_eq!(
        (g["state"].as_str(), g["reason"].as_str()),
        (Some("not_eligible"), Some("connection_not_yours"))
    );
    // Own connection, not confirmed read.
    connect(&w, SecretScope::User, "ana", None);
    assert_eq!(put_ana(&w, &pin.pin_id).await.1["reason"], "not_read_only");
    let (_, g) = call(&w, &w.ana, "GET", &pin.pin_id, None).await;
    assert_eq!(g["reason"], "not_read_only");
    assert!(w.store.get_stored_call(&pin.pin_id).unwrap().is_none());
}

#[tokio::test]
async fn a_timer_below_the_floor_or_no_consent_is_a_400_and_stores_nothing() {
    let w = world();
    connect(&w, SecretScope::User, "ana", Some(1));
    let pin = card(&w, "ana", "linear__list_issues", Some("{}"));
    let (s, b) = call(&w, &w.ana, "PUT", &pin.pin_id, consent(4.into())).await;
    assert_eq!(
        (s, b["code"].as_str()),
        (StatusCode::BAD_REQUEST, Some("InvalidArgument"))
    );
    let (s, _) = call(
        &w,
        &w.ana,
        "PUT",
        &pin.pin_id,
        Some(serde_json::json!({ "consent": false })),
    )
    .await;
    assert_eq!(s, StatusCode::BAD_REQUEST);
    assert!(w.store.get_stored_call(&pin.pin_id).unwrap().is_none());
    let (s, _) = call(&w, &w.ana, "PUT", &pin.pin_id, consent(5.into())).await;
    assert_eq!(s, StatusCode::OK);
}

#[tokio::test]
async fn a_stopped_call_shows_its_reason_and_agreeing_again_makes_it_active() {
    let w = world();
    connect(&w, SecretScope::User, "ana", Some(1));
    let pin = card(&w, "ana", "linear__list_issues", Some("{}"));
    call(
        &w,
        &w.ana,
        "PUT",
        &pin.pin_id,
        consent(serde_json::Value::Null),
    )
    .await;
    w.store
        .stop_stored_call(&pin.pin_id, "tool_not_read")
        .unwrap();
    let (_, g) = call(&w, &w.ana, "GET", &pin.pin_id, None).await;
    assert_eq!(
        (g["state"].as_str(), g["reason"].as_str()),
        (Some("stopped"), Some("tool_not_read"))
    );
    let (s, b) = call(
        &w,
        &w.ana,
        "PUT",
        &pin.pin_id,
        consent(serde_json::Value::Null),
    )
    .await;
    assert_eq!(
        (s, b["state"].as_str(), b["reason"].is_null()),
        (StatusCode::OK, Some("active"), true)
    );
}
