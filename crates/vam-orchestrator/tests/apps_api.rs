//! `/v1/apps` (Apps and Spaces Phase 2, AS-2.5): create, list, read and deactivate a shared App.

use std::sync::atomic::AtomicBool;
use std::sync::Arc;

use axum::body::Body;
use axum::http::{Request, StatusCode};
use tower::ServiceExt;
use vam_core::{CidAllocator, MockVmm};
use vam_orchestrator::agent_access::{AccessMode, Visibility};
use vam_orchestrator::api::auth::ControlPlanePdp;
use vam_orchestrator::api::{self, AppState};
use vam_orchestrator::keys::{
    mint_api_key_secret, ScopeMode, MEMBER_SCOPES, ORG_ADMIN_SCOPES, PUBLISHER_SCOPES,
};
use vam_orchestrator::manager::SessionManager;
use vam_orchestrator::secrets::SecretsVault;
use vam_orchestrator::users::UserRole;
use vam_orchestrator::workflow::SqliteWorkflowStore;
use vam_orchestrator::VmmFactory;
use vam_spec::v1::{AgentSpec, ResourceId, Version};

const URN: &str = "urn:vam:agent:local.vam.dev/acme/apps-agent";
const DRAFT_ONLY: &str = "urn:vam:agent:local.vam.dev/acme/apps-draft";

fn app_state(store: Arc<SqliteWorkflowStore>) -> AppState {
    if std::env::var("VAM_DRIVE9_ROOT").is_err() {
        std::env::set_var("VAM_DRIVE9_ROOT", "/tmp/vam-test-drive9");
    }
    let vault = SecretsVault::for_tests(store.clone());
    let cid_allocator = Arc::new(CidAllocator::default());
    let vmm_factory: VmmFactory = Arc::new(|_vm_id, _guest_cid| Box::new(MockVmm::new()));
    let (manager, _cmd_rx) = SessionManager::new(store.clone(), cid_allocator, vmm_factory);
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

fn spec(urn: &str) -> AgentSpec {
    AgentSpec {
        resource_id: Some(ResourceId {
            urn: urn.to_string(),
        }),
        display_name: "Apps agent".to_string(),
        description: "apps api test".to_string(),
        role: "assistant".to_string(),
        instruction_source: Some(
            vam_spec::v1::agent_spec::InstructionSource::SystemInstructions("x".to_string()),
        ),
        ..Default::default()
    }
}

struct World {
    store: Arc<SqliteWorkflowStore>,
    app: axum::Router,
    dev: String,
    member: String,
    admin: String,
}

fn world() -> World {
    let store = Arc::new(SqliteWorkflowStore::in_memory().unwrap());
    store.initialize_catalog_schema().unwrap();
    let dev = mint_key(&store, "dev", UserRole::Publisher, PUBLISHER_SCOPES);
    let member = mint_key(&store, "member", UserRole::Member, MEMBER_SCOPES);
    let admin = mint_key(&store, "boss", UserRole::OrgAdmin, ORG_ADMIN_SCOPES);
    store
        .publish_agent_draft_with_owner(&spec(URN), "dev")
        .unwrap();
    let v = |minor| Version {
        major: 1,
        minor,
        ..Default::default()
    };
    store.release_agent(URN, &v(0)).unwrap();
    let mut changed = spec(URN);
    changed.description = "second release".to_string();
    store
        .publish_agent_draft_with_owner(&changed, "dev")
        .unwrap();
    store.release_agent(URN, &v(1)).unwrap();
    store
        .publish_agent_draft_with_owner(&spec(DRAFT_ONLY), "dev")
        .unwrap();
    let app = api::router(app_state(store.clone()));
    World {
        store,
        app,
        dev,
        member,
        admin,
    }
}

async fn call(
    w: &World,
    method: &str,
    uri: &str,
    secret: &str,
    key: Option<&str>,
    body: &str,
) -> (StatusCode, serde_json::Value, String) {
    let mut req = Request::builder()
        .method(method)
        .uri(uri)
        .header("authorization", format!("Bearer {secret}"))
        .header("content-type", "application/json");
    if let Some(k) = key {
        req = req.header("Idempotency-Key", k);
    }
    let resp = w
        .app
        .clone()
        .oneshot(req.body(Body::from(body.to_string())).unwrap())
        .await
        .unwrap();
    let status = resp.status();
    let text = String::from_utf8(
        axum::body::to_bytes(resp.into_body(), usize::MAX)
            .await
            .unwrap()
            .to_vec(),
    )
    .unwrap();
    let json = serde_json::from_str(&text).unwrap_or(serde_json::Value::Null);
    (status, json, text)
}

fn create_body(version: Option<&str>) -> String {
    let mut v = serde_json::json!({"name": "billing", "agentUrn": URN});
    if let Some(version) = version {
        v["agentVersion"] = version.into();
    }
    v.to_string()
}

fn app_rows(w: &World) -> usize {
    w.store.list_apps("dev", None, None, 100).unwrap().len()
        + w.store.list_apps("member", None, None, 100).unwrap().len()
}

#[tokio::test]
async fn create_pins_the_exact_version_and_omitted_takes_the_latest_released() {
    let w = world();
    let (s, v, _) = call(
        &w,
        "POST",
        "/v1/apps",
        &w.dev,
        Some("k1"),
        &create_body(Some("1.0.0")),
    )
    .await;
    assert_eq!(s, StatusCode::CREATED);
    assert_eq!(v["kind"], "shared");
    assert_eq!(v["agentVersion"], "1.0.0");
    assert_eq!(v["ownerUserId"], "dev");
    assert!(v["appId"].as_str().unwrap().starts_with("app_"));
    assert!(v.get("deactivatedAt").is_none());
    let (s, v, _) = call(
        &w,
        "POST",
        "/v1/apps",
        &w.dev,
        Some("k2"),
        &create_body(None),
    )
    .await;
    assert_eq!(s, StatusCode::CREATED);
    assert_eq!(v["agentVersion"], "1.1.0");
}

#[tokio::test]
async fn idempotency_key_is_required_and_a_retry_returns_the_first_app() {
    let w = world();
    let (s, ..) = call(&w, "POST", "/v1/apps", &w.dev, None, &create_body(None)).await;
    assert_eq!(s, StatusCode::BAD_REQUEST);
    let (_, a, _) = call(
        &w,
        "POST",
        "/v1/apps",
        &w.dev,
        Some("same"),
        &create_body(Some("1.0.0")),
    )
    .await;
    let (s, b, _) = call(
        &w,
        "POST",
        "/v1/apps",
        &w.dev,
        Some("same"),
        &create_body(Some("1.0.0")),
    )
    .await;
    assert_eq!(s, StatusCode::CREATED);
    assert_eq!(a["appId"], b["appId"]);
    assert_eq!(app_rows(&w), 1);
}

#[tokio::test]
async fn a_draft_pin_a_prerelease_a_kind_and_bad_fields_are_400_and_write_nothing() {
    let w = world();
    for (i, body) in [
        create_body(Some("1.0.1-draft")),
        create_body(Some("1.0.0-rc.1")),
        create_body(Some("1.0")),
        serde_json::json!({"name": "x", "agentUrn": URN, "kind": "personal"}).to_string(),
        serde_json::json!({"agentUrn": URN}).to_string(),
        serde_json::json!({"name": "x"}).to_string(),
        "not json".to_string(),
    ]
    .iter()
    .enumerate()
    {
        let (s, ..) = call(&w, "POST", "/v1/apps", &w.dev, Some(&format!("b{i}")), body).await;
        assert_eq!(s, StatusCode::BAD_REQUEST, "{body}");
    }
    assert_eq!(app_rows(&w), 0);
}

#[tokio::test]
async fn a_version_that_does_not_exist_or_an_unknown_agent_is_404() {
    let w = world();
    let (s, ..) = call(
        &w,
        "POST",
        "/v1/apps",
        &w.dev,
        Some("a"),
        &create_body(Some("9.9.9")),
    )
    .await;
    assert_eq!(s, StatusCode::NOT_FOUND);
    let body =
        serde_json::json!({"name": "x", "agentUrn": "urn:vam:agent:local.vam.dev/acme/none"});
    let (s, ..) = call(&w, "POST", "/v1/apps", &w.dev, Some("b"), &body.to_string()).await;
    assert_eq!(s, StatusCode::NOT_FOUND);
    // An agent that has only a draft has no released version to pin.
    let body = serde_json::json!({"name": "x", "agentUrn": DRAFT_ONLY});
    let (s, ..) = call(&w, "POST", "/v1/apps", &w.dev, Some("c"), &body.to_string()).await;
    assert_eq!(s, StatusCode::NOT_FOUND);
    assert_eq!(app_rows(&w), 0);
}

#[tokio::test]
async fn hidden_is_404_and_visible_is_403_and_no_row_is_written() {
    let w = world();
    w.store
        .put_agent_access_policy(URN, Visibility::Restricted, AccessMode::Approval, "boss")
        .unwrap();
    let (s, _, text) = call(
        &w,
        "POST",
        "/v1/apps",
        &w.member,
        Some("h"),
        &create_body(Some("1.0.0")),
    )
    .await;
    assert_eq!(s, StatusCode::NOT_FOUND);
    assert!(text.contains("not found in catalog"), "{text}");
    w.store
        .put_agent_access_policy(URN, Visibility::Org, AccessMode::Approval, "boss")
        .unwrap();
    let (s, _, text) = call(
        &w,
        "POST",
        "/v1/apps",
        &w.member,
        Some("v"),
        &create_body(Some("1.0.0")),
    )
    .await;
    assert_eq!(s, StatusCode::FORBIDDEN);
    assert!(text.contains("agent_access_required"), "{text}");
    let (s, ..) = call(
        &w,
        "POST",
        "/v1/apps",
        &w.member,
        Some("v2"),
        &create_body(None),
    )
    .await;
    assert_eq!(s, StatusCode::FORBIDDEN);
    assert_eq!(app_rows(&w), 0);
    let (_, list, _) = call(&w, "GET", "/v1/apps", &w.member, None, "").await;
    assert!(list.get("apps").is_none(), "{list}");
}

#[tokio::test]
async fn read_is_owner_or_admin_and_a_foreign_id_is_404() {
    let w = world();
    let (_, a, _) = call(
        &w,
        "POST",
        "/v1/apps",
        &w.dev,
        Some("k"),
        &create_body(Some("1.0.0")),
    )
    .await;
    let uri = format!("/v1/apps/{}", a["appId"].as_str().unwrap());
    let (s, v, _) = call(&w, "GET", &uri, &w.dev, None, "").await;
    assert_eq!((s, v["name"].as_str()), (StatusCode::OK, Some("billing")));
    let (foreign, _, foreign_text) = call(&w, "GET", &uri, &w.member, None, "").await;
    let (missing, _, missing_text) = call(
        &w,
        "GET",
        "/v1/apps/app_00000000000000000000000000",
        &w.member,
        None,
        "",
    )
    .await;
    assert_eq!(
        (foreign, missing),
        (StatusCode::NOT_FOUND, StatusCode::NOT_FOUND)
    );
    assert_eq!(foreign_text, missing_text);
    let (s, ..) = call(&w, "GET", &uri, &w.admin, None, "").await;
    assert_eq!(s, StatusCode::OK);
}

#[tokio::test]
async fn deactivate_is_idempotent_owner_or_admin_and_refused_for_personal() {
    let w = world();
    let (_, a, _) = call(
        &w,
        "POST",
        "/v1/apps",
        &w.dev,
        Some("k"),
        &create_body(Some("1.0.0")),
    )
    .await;
    let uri = format!("/v1/apps/{}/deactivate", a["appId"].as_str().unwrap());
    let (s, _, _) = call(&w, "POST", &uri, &w.member, None, "").await;
    assert_eq!(s, StatusCode::NOT_FOUND);
    let (s, first, _) = call(&w, "POST", &uri, &w.dev, None, "").await;
    assert_eq!(s, StatusCode::OK);
    assert!(first["deactivatedAt"].is_string());
    let (s, again, _) = call(&w, "POST", &uri, &w.admin, None, "").await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(first["deactivatedAt"], again["deactivatedAt"]);

    let personal = w
        .store
        .list_apps("dev", Some("personal"), None, 10)
        .unwrap();
    assert!(personal.is_empty());
    w.store
        .default_space(
            "dev",
            Some(URN),
            vam_orchestrator::spaces::DefaultKind::Released,
            "a",
        )
        .unwrap();
    let personal = w
        .store
        .list_apps("dev", Some("personal"), None, 10)
        .unwrap();
    assert_eq!(personal.len(), 1);
    let uri = format!("/v1/apps/{}/deactivate", personal[0].app_id);
    let (s, ..) = call(&w, "POST", &uri, &w.dev, None, "").await;
    assert_eq!(s, StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn list_pages_filters_by_kind_and_scopes_by_owner() {
    let w = world();
    for i in 0..3 {
        let (s, ..) = call(
            &w,
            "POST",
            "/v1/apps",
            &w.dev,
            Some(&format!("k{i}")),
            &create_body(Some("1.0.0")),
        )
        .await;
        assert_eq!(s, StatusCode::CREATED);
    }
    let (_, p1, _) = call(&w, "GET", "/v1/apps?pageSize=2", &w.dev, None, "").await;
    assert_eq!(p1["apps"].as_array().unwrap().len(), 2);
    let token = p1["pagination"]["nextPageToken"]
        .as_str()
        .unwrap()
        .to_string();
    let (_, p2, _) = call(
        &w,
        "GET",
        &format!("/v1/apps?pageSize=2&pageToken={token}"),
        &w.dev,
        None,
        "",
    )
    .await;
    assert_eq!(p2["apps"].as_array().unwrap().len(), 1);
    assert!(p2
        .get("pagination")
        .is_none_or(|p| p.get("nextPageToken").is_none()));
    let ids: Vec<_> = p1["apps"]
        .as_array()
        .unwrap()
        .iter()
        .chain(p2["apps"].as_array().unwrap())
        .map(|a| a["appId"].clone())
        .collect();
    assert_eq!(
        ids.iter().collect::<std::collections::HashSet<_>>().len(),
        3
    );

    let (_, shared, _) = call(&w, "GET", "/v1/apps?kind=shared", &w.dev, None, "").await;
    assert_eq!(shared["apps"].as_array().unwrap().len(), 3);
    let (s, ..) = call(&w, "GET", "/v1/apps?kind=other", &w.dev, None, "").await;
    assert_eq!(s, StatusCode::BAD_REQUEST);
    let (s, ..) = call(&w, "GET", "/v1/apps?pageToken=garbage", &w.dev, None, "").await;
    assert_eq!(s, StatusCode::BAD_REQUEST);

    let (_, mine, _) = call(&w, "GET", "/v1/apps", &w.member, None, "").await;
    assert!(mine.get("apps").is_none());
    let (s, ..) = call(&w, "GET", "/v1/apps?ownerUserId=dev", &w.member, None, "").await;
    assert_eq!(s, StatusCode::FORBIDDEN);
    let (s, theirs, _) = call(&w, "GET", "/v1/apps?ownerUserId=dev", &w.admin, None, "").await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(theirs["apps"].as_array().unwrap().len(), 3);
}
