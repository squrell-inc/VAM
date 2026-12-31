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
    // The sweeps send far more requests than one key bucket holds; the limiter's order is
    // proven in `api::rate_limit` with a stub router.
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
    world_on(Arc::new(SqliteWorkflowStore::in_memory().unwrap()))
}

fn world_on(store: Arc<SqliteWorkflowStore>) -> World {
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

// ---------------------------------------------------------------------------
// App keys (AS-2.7) and the bearer-path narrowing: hostile requests through the real router.
// ---------------------------------------------------------------------------

const REFUSAL: &str = "an App key reaches only its own App";

/// A request with any method, URI and extra headers; the body is empty unless given.
async fn send(
    w: &World,
    method: &str,
    uri: &str,
    secret: &str,
    headers: &[(&str, &str)],
    body: &str,
) -> (StatusCode, String) {
    let mut req = Request::builder()
        .method(method)
        .uri(uri)
        .header("authorization", format!("Bearer {secret}"))
        .header("content-type", "application/json");
    for (k, v) in headers {
        req = req.header(*k, *v);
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
    (status, text)
}

/// A file-backed world (so a second connection can age or edit rows) with a shared App of
/// `dev`, a second shared App of `dev`, and one live App key for the first.
struct Keyed {
    w: World,
    side: rusqlite::Connection,
    app_id: String,
    other_app: String,
    secret: String,
    key_id: String,
    _dir: tempfile::TempDir,
}

fn keyed() -> Keyed {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("vam.db");
    let w = world_on(Arc::new(SqliteWorkflowStore::open(&path).unwrap()));
    let app = w
        .store
        .create_shared_app_once("dev", "a1", "billing", URN, "1.0.0")
        .unwrap();
    let other = w
        .store
        .create_shared_app_once("dev", "a2", "other", URN, "1.0.0")
        .unwrap();
    let (record, secret) = w
        .store
        .create_app_key("dev", &app.app_id, "backend", None, None)
        .unwrap();
    let side = rusqlite::Connection::open(&path).unwrap();
    side.busy_timeout(std::time::Duration::from_secs(5))
        .unwrap();
    Keyed {
        w,
        side,
        app_id: app.app_id,
        other_app: other.app_id,
        secret,
        key_id: record.key_id,
        _dir: dir,
    }
}

impl Keyed {
    async fn app_key(&self, method: &str, uri: &str) -> (StatusCode, String) {
        send(&self.w, method, uri, &self.secret, &[], "").await
    }
    fn sql(&self, sql: &str) {
        self.side.execute(sql, []).unwrap();
    }
    fn own(&self) -> String {
        format!("/v1/apps/{}", self.app_id)
    }
}

fn now_secs() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs() as i64
}

#[tokio::test]
async fn an_app_key_reads_its_own_app_and_is_refused_everywhere_else() {
    let k = keyed();
    let (s, text) = k.app_key("GET", &k.own()).await;
    assert_eq!(s, StatusCode::OK, "{text}");
    let v: serde_json::Value = serde_json::from_str(&text).unwrap();
    assert_eq!(v["kind"], "shared");
    assert_eq!(v["appId"], k.app_id.as_str());

    let own = k.own();
    let other = format!("/v1/apps/{}", k.other_app);
    let key_uri = format!("/v1/keys/{}", k.key_id);
    let refused: Vec<(&str, String)> = vec![
        ("GET", other.clone()),
        ("POST", other.clone()),
        ("GET", format!("{own}/keys")),
        ("POST", format!("{own}/keys")),
        ("PUT", format!("{own}/owner")),
        ("POST", format!("{own}/deactivate")),
        ("PUT", own.clone()),
        ("DELETE", own.clone()),
        ("POST", own.clone()),
        ("GET", "/v1/me".into()),
        ("GET", "/v1/keys".into()),
        ("POST", "/v1/keys".into()),
        ("DELETE", key_uri.clone()),
        ("GET", "/v1/spaces".into()),
        // PG-R49: no allowlist row, so every page route is refused by default.
        ("GET", "/v1/pages".into()),
        ("GET", "/v1/pages/pg_x".into()),
        ("GET", "/v1/pages/pg_x/versions".into()),
        ("GET", "/v1/pages/pg_x/assets/a.png".into()),
        ("DELETE", "/v1/pages/pg_x".into()),
        // AP-R48 default deny: the call route has no allowlist row either.
        ("POST", "/v1/pages/pg_x/calls".into()),
        // FA-R150: nor has the route of an open.
        ("POST", "/v1/pages/pg_x/open".into()),
        // OA-R7: the outside-action start route has no allowlist row either.
        ("POST", "/v1/pages/pg_x/actions/mark_done/start".into()),
        // AP-R39 to AP-R44: the template routes have no allowlist row either.
        ("PUT", "/v1/pages/pg_x/template".into()),
        ("DELETE", "/v1/pages/pg_x/template".into()),
        ("GET", "/v1/page-templates".into()),
        ("POST", "/v1/page-templates/pg_x/copy".into()),
        ("GET", "/v1/pages/pg_x/audience".into()),
        ("PUT", "/v1/pages/pg_x/audience".into()),
        // SL-R26: nor are the node's sharing routes.
        ("GET", "/v1/node/sharing".into()),
        ("PUT", "/v1/node/sharing".into()),
        // VI-R8: nor are the voice routes.
        ("GET", "/v1/node/voice".into()),
        ("PUT", "/v1/node/voice".into()),
        ("POST", "/v1/voice/transcribe".into()),
        // DB-R2 to DB-R14: no allowlist row, so every pin route is refused by default.
        ("GET", "/v1/pins".into()),
        ("POST", "/v1/pins".into()),
        ("PUT", "/v1/pins/order".into()),
        ("PATCH", "/v1/pins/pn_x".into()),
        ("POST", "/v1/pins/pn_x/refresh".into()),
        ("DELETE", "/v1/pins/pn_x".into()),
        // AH-R409: nor have the dashboard routes.
        ("GET", "/v1/dashboards".into()),
        ("POST", "/v1/dashboards".into()),
        ("PUT", "/v1/dashboards/order".into()),
        ("PATCH", "/v1/dashboards/db_x".into()),
        ("DELETE", "/v1/dashboards/db_x".into()),
        ("GET", "/v1/agents".into()),
        ("GET", "/v1/apps".into()),
        ("POST", "/v1/apps".into()),
        ("GET", "/v1/users".into()),
        ("GET", "/v1/secrets".into()),
        ("GET", "/v1/no/such/route".into()),
    ];
    for (method, uri) in refused {
        let (s, text) = send(
            &k.w,
            method,
            &uri,
            &k.secret,
            &[("Idempotency-Key", "x")],
            "{}",
        )
        .await;
        assert_eq!(s, StatusCode::FORBIDDEN, "{method} {uri}: {text}");
        assert!(text.contains(REFUSAL), "{method} {uri}: {text}");
    }
    // The one run route an App key reaches is past the allowlist: an empty request is a 400
    // from the handler, not the App key refusal.
    let (s, text) = send(
        &k.w,
        "POST",
        "/v1/runs",
        &k.secret,
        &[("Idempotency-Key", "x")],
        "{}",
    )
    .await;
    assert_eq!(s, StatusCode::BAD_REQUEST, "POST /v1/runs: {text}");
    assert!(!text.contains(REFUSAL), "POST /v1/runs: {text}");
    // Nothing the refused requests tried happened: the key is live and the App is active.
    let key = k.w.store.get_api_key_for_owner(&k.key_id, "dev").unwrap();
    assert!(key.revoked_at.is_none());
    assert!(k
        .w
        .store
        .get_app("dev", &k.app_id, false)
        .unwrap()
        .deactivated_at
        .is_none());
    // The owner's own key still reads it, and a key that is not an App key is not narrowed.
    let (s, ..) = call(&k.w, "GET", &own, &k.w.dev, None, "").await;
    assert_eq!(s, StatusCode::OK);
    let (s, ..) = call(&k.w, "GET", "/v1/me", &k.w.dev, None, "").await;
    assert_eq!(s, StatusCode::OK);
    let (s, ..) = call(&k.w, "GET", "/v1/keys", &k.w.dev, None, "").await;
    assert_eq!(s, StatusCode::OK);
}

/// SL-R26: an App key is refused on all four share routes, by the allowlist before any handler,
/// so even a page that does not exist answers 403 and never the handler's 404 or 400.
#[tokio::test]
async fn vam_orchestrator_app_key_refused_on_share_routes() {
    let k = keyed();
    for (method, uri) in [
        ("GET", "/v1/pages/pg_x/audience"),
        ("PUT", "/v1/pages/pg_x/audience"),
        ("GET", "/v1/node/sharing"),
        ("PUT", "/v1/node/sharing"),
    ] {
        let (s, text) = send(
            &k.w,
            method,
            uri,
            &k.secret,
            &[("Idempotency-Key", "x")],
            r#"{"audience":"org","orgSharing":false}"#,
        )
        .await;
        assert_eq!(s, StatusCode::FORBIDDEN, "{method} {uri}: {text}");
        assert!(text.contains(REFUSAL), "{method} {uri}: {text}");
    }
    // Nothing was written: org sharing is still on.
    assert!(k.w.store.node_org_sharing().unwrap());
}

#[tokio::test]
async fn encoded_doubled_cased_and_method_variants_of_the_one_path_are_refused() {
    let k = keyed();
    let id = k.app_id.clone();
    let encoded_first = format!("/v1/apps/%61{}", &id[1..]);
    let upper = format!("/v1/apps/{}", id.to_uppercase());
    let bad: Vec<(&str, String)> = vec![
        ("GET", encoded_first),
        ("GET", format!("/v1/apps/%20{id}")),
        ("GET", format!("/v1/apps/{id}%20")),
        ("GET", format!("/v1/apps/{id}%2f")),
        ("GET", format!("/v1/apps/%2e%2e/apps/{id}")),
        ("GET", format!("/v1/%61pps/{id}")),
        ("GET", format!("/v1/apps/%25{}", &id[..])),
        ("GET", format!("//v1/apps/{id}")),
        ("GET", format!("/v1//apps/{id}")),
        ("GET", format!("/v1/apps//{id}")),
        ("GET", format!("/v1/apps/{id}/")),
        ("GET", format!("/v1/apps/{id}//")),
        ("GET", format!("/v1/apps/./{id}")),
        ("GET", format!("/v1/apps/{id}/.")),
        ("GET", format!("/v1/apps/{id}/..")),
        ("GET", format!("/v1/apps/x/../{id}")),
        ("GET", format!("/v1/apps/{id};x=1")),
        ("GET", upper),
        ("GET", format!("/V1/apps/{id}")),
        ("GET", format!("/v1/Apps/{id}")),
        ("GET", format!("/v1/apps/{id}x")),
        ("GET", format!("/v1/apps/x{id}")),
        ("HEAD", format!("/v1/apps/{id}")),
        ("OPTIONS", format!("/v1/apps/{id}")),
        ("POST", format!("/v1/apps/{id}")),
        ("PUT", format!("/v1/apps/{id}")),
        ("PATCH", format!("/v1/apps/{id}")),
        ("DELETE", format!("/v1/apps/{id}")),
    ];
    for (method, uri) in &bad {
        let (s, text) = k.app_key(method, uri).await;
        assert_eq!(s, StatusCode::FORBIDDEN, "{method} {uri}: {text}");
        // A HEAD response has no body to read.
        assert!(
            *method == "HEAD" || text.contains(REFUSAL),
            "{method} {uri}: {text}"
        );
    }
    // A method override header does not turn a POST into the allowed GET.
    let (s, text) = send(
        &k.w,
        "POST",
        &k.own(),
        &k.secret,
        &[
            ("X-HTTP-Method-Override", "GET"),
            ("X-Method-Override", "GET"),
        ],
        "",
    )
    .await;
    assert_eq!(s, StatusCode::FORBIDDEN, "{text}");
    // The query string is not part of the path: the good path with a query is still the good path.
    let (s, text) = k
        .app_key("GET", &format!("{}?kind=personal", k.own()))
        .await;
    assert_eq!(s, StatusCode::OK, "{text}");
    // The good path itself, last, so a refusal above did not leave it unusable.
    let (s, ..) = k.app_key("GET", &k.own()).await;
    assert_eq!(s, StatusCode::OK);
}

#[tokio::test]
async fn a_vam_rg_token_is_401_on_the_app_route() {
    let k = keyed();
    for token in ["vam_rg_rg_abc.def", "vam_rg_"] {
        let (s, text) = send(&k.w, "GET", &k.own(), token, &[], "").await;
        assert_eq!(s, StatusCode::UNAUTHORIZED, "{text}");
    }
}

/// Every route of the router, from the source and from OpenAPI, tried with every method and an
/// App key: 403 for all of them except the one allowlisted read.
mod sweep {
    use std::collections::BTreeSet;
    use std::path::Path;

    pub fn normalize(path: &str) -> String {
        let mut out = String::new();
        let mut rest = path;
        while let Some(i) = rest.find('{') {
            out.push_str(&rest[..i]);
            let j = rest[i..].find('}').map(|j| i + j).unwrap_or(rest.len() - 1);
            out.push_str(if rest[i + 1..].starts_with('*') {
                "x/y"
            } else {
                "x"
            });
            rest = &rest[j + 1..];
        }
        out.push_str(rest);
        out
    }

    /// True when the route template serves the concrete path: `{x}` is one segment, `{*x}` is
    /// one or more, everything else is equal.
    pub fn route_covers(route: &str, concrete: &str) -> bool {
        let r: Vec<&str> = route.split('/').collect();
        let c: Vec<&str> = concrete.split('/').collect();
        for (i, seg) in r.iter().enumerate() {
            if seg.starts_with("{*") {
                return c.len() > i;
            }
            match c.get(i) {
                Some(got) if seg.starts_with('{') || seg == got => {}
                _ => return false,
            }
        }
        r.len() == c.len()
    }

    fn walk(dir: &Path, out: &mut Vec<std::path::PathBuf>) {
        for entry in std::fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                walk(&path, out);
            } else if path.extension().is_some_and(|e| e == "rs") {
                out.push(path);
            }
        }
    }

    /// The first string literal after each `.route(` in `src/api/**`.
    pub fn source_routes() -> BTreeSet<String> {
        let mut files = Vec::new();
        walk(
            &Path::new(env!("CARGO_MANIFEST_DIR")).join("src/api"),
            &mut files,
        );
        let mut routes = BTreeSet::new();
        for file in files {
            let text = std::fs::read_to_string(&file).unwrap();
            let mut rest = text.as_str();
            while let Some(i) = rest.find(".route(") {
                rest = &rest[i + ".route(".len()..];
                let trimmed = rest.trim_start();
                if let Some(lit) = trimmed.strip_prefix('"') {
                    if let Some(end) = lit.find('"') {
                        if lit[..end].starts_with('/') {
                            routes.insert(lit[..end].to_string());
                        }
                    }
                }
            }
        }
        routes
    }

    /// The path keys of `docs/api/openapi.yaml` (two-space indented, starting with `/`).
    pub fn openapi_routes() -> BTreeSet<String> {
        let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../docs/api/openapi.yaml");
        std::fs::read_to_string(path)
            .unwrap()
            .lines()
            .filter_map(|l| {
                let l = l.strip_prefix("  /")?;
                let key = l.strip_suffix(':')?;
                Some(format!("/{key}"))
            })
            .collect()
    }
}

#[tokio::test]
async fn the_route_sweep_finds_the_routes_and_an_app_key_reaches_none_but_its_own() {
    let k = keyed();
    let source = sweep::source_routes();
    let documented = sweep::openapi_routes();
    // Floors, so a rotted scan cannot pass by finding nothing: the literals in `src/api`
    // (some routes name a constant instead and are covered through OpenAPI) and the documented
    // paths, with at least 100 distinct routes between them.
    assert!(source.len() >= 90, "source routes found: {}", source.len());
    assert!(
        source.union(&documented).count() >= 100,
        "routes found: {}",
        source.union(&documented).count()
    );
    assert!(
        documented.len() >= 100,
        "openapi routes: {}",
        documented.len()
    );
    for path in &documented {
        let n = sweep::normalize(path);
        assert!(
            source.iter().any(|route| sweep::route_covers(route, &n)),
            "an OpenAPI path with no `.route(` literal in src/api that serves it: {path}"
        );
    }
    let public = [
        "/v1/health",
        "/openapi.yaml",
        "/docs",
        "/v1/login",
        "/v1/login/refresh",
    ];
    let allowed = k.own();
    let mut tried = 0usize;
    for template in source.iter().chain(documented.iter()) {
        // Once with placeholders, once with every placeholder set to the key's own App id.
        let plain = sweep::normalize(template);
        let own_id = {
            let mut out = String::new();
            let mut rest = template.as_str();
            while let Some(i) = rest.find('{') {
                out.push_str(&rest[..i]);
                let j = rest[i..].find('}').map(|j| i + j).unwrap();
                out.push_str(&if rest[i + 1..].starts_with('*') {
                    format!("{}/y", k.app_id)
                } else {
                    k.app_id.clone()
                });
                rest = &rest[j + 1..];
            }
            out.push_str(rest);
            out
        };
        for path in [plain, own_id] {
            if public.contains(&path.as_str()) {
                continue;
            }
            for method in ["GET", "POST", "PUT", "PATCH", "DELETE"] {
                let (s, text) = send(
                    &k.w,
                    method,
                    &path,
                    &k.secret,
                    &[("Idempotency-Key", "sweep")],
                    "{}",
                )
                .await;
                tried += 1;
                if method == "GET" && path == "/v1/runs" {
                    // The App key lists its own App's runs (none here).
                    assert_eq!(s, StatusCode::OK, "{method} {path}: {text}");
                } else if method == "GET" && is_run_read(&path) {
                    // A run status or events read of a run that is not this App's: a plain 404.
                    assert_eq!(s, StatusCode::NOT_FOUND, "{method} {path}: {text}");
                    assert!(!text.contains(REFUSAL), "{method} {path}: {text}");
                } else if method == "GET"
                    && (path == allowed
                        || path == format!("{allowed}/spaces")
                        || path == format!("{allowed}/usage")
                        || path == format!("{allowed}/surface"))
                {
                    assert_eq!(s, StatusCode::OK, "{method} {path}: {text}");
                } else if method == "POST"
                    && (path == format!("{allowed}/spaces") || path == "/v1/runs")
                {
                    // Past the allowlist; the handler wants a ref.
                    assert_eq!(s, StatusCode::BAD_REQUEST, "{method} {path}: {text}");
                } else {
                    assert_eq!(s, StatusCode::FORBIDDEN, "{method} {path}: {text}");
                    assert!(text.contains(REFUSAL), "{method} {path}: {text}");
                }
            }
        }
    }
    assert!(tried >= 1000, "requests sent: {tried}");
    // The sweep changed nothing of the owner's.
    assert!(k
        .w
        .store
        .get_api_key_for_owner(&k.key_id, "dev")
        .unwrap()
        .revoked_at
        .is_none());
    assert_eq!(
        k.w.store.list_apps("dev", None, None, 100).unwrap().len(),
        2
    );
}

#[tokio::test]
async fn a_revoked_key_is_403_revoked_everywhere_and_401_on_me() {
    let k = keyed();
    let (s, ..) = call(
        &k.w,
        "DELETE",
        &format!("/v1/keys/{}", k.key_id),
        &k.w.dev,
        Some("r"),
        "",
    )
    .await;
    assert_eq!(s, StatusCode::OK);
    for (method, uri) in [
        ("GET", k.own()),
        ("POST", "/v1/runs".to_string()),
        ("GET", "/v1/keys".to_string()),
        ("GET", "/no/such".to_string()),
    ] {
        let (s, text) = k.app_key(method, &uri).await;
        assert_eq!(s, StatusCode::FORBIDDEN, "{method} {uri}: {text}");
        assert!(text.contains("API key has been revoked"), "{text}");
        assert!(!text.contains(REFUSAL), "{text}");
    }
    let (s, ..) = k.app_key("GET", "/v1/me").await;
    assert_eq!(s, StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn an_app_key_reads_a_run_status_and_events_but_not_a_receipt_through_an_encoded_slash() {
    let k = keyed();
    let run = "urn%3Avam%3Arun%3Alocal.vam.dev%2Facme%2Frun-1";
    // A run that does not exist (or is not this App's) is a plain 404, not the App key refusal.
    for suffix in ["", "/events", "/status"] {
        let (s, text) = k.app_key("GET", &format!("/v1/runs/{run}{suffix}")).await;
        assert_eq!(s, StatusCode::NOT_FOUND, "{suffix}: {text}");
        assert!(!text.contains(REFUSAL), "{suffix}: {text}");
    }
    // The encoded slash decodes into a longer path in the handler; the handler refuses it.
    for suffix in [
        "receipt",
        "evidence",
        "trajectory",
        "cancel",
        "stop",
        "messages",
    ] {
        let (s, text) = k
            .app_key("GET", &format!("/v1/runs/{run}%2F{suffix}"))
            .await;
        assert_eq!(s, StatusCode::FORBIDDEN, "{suffix}: {text}");
        assert!(text.contains(REFUSAL), "{suffix}: {text}");
    }
}

/// `/v1/runs/{id}`, `/v1/runs/{id}/events` or `/v1/runs/{id}/status` with a plain id segment: the
/// three run reads an App key may make.
fn is_run_read(path: &str) -> bool {
    let Some(rest) = path.strip_prefix("/v1/runs/") else {
        return false;
    };
    let id = rest
        .strip_suffix("/events")
        .or_else(|| rest.strip_suffix("/status"))
        .unwrap_or(rest);
    !id.is_empty()
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
}

#[tokio::test]
async fn an_expired_key_is_403_expired_and_a_future_expiry_works() {
    let k = keyed();
    k.sql(&format!(
        "UPDATE api_keys SET expires_at = {} WHERE key_id = '{}'",
        now_secs() + 3600,
        k.key_id
    ));
    assert_eq!(k.app_key("GET", &k.own()).await.0, StatusCode::OK);
    for at in [now_secs(), now_secs() - 1] {
        k.sql(&format!(
            "UPDATE api_keys SET expires_at = {at} WHERE key_id = '{}'",
            k.key_id
        ));
        for (method, uri) in [("GET", k.own()), ("POST", "/v1/runs".to_string())] {
            let (s, text) = k.app_key(method, &uri).await;
            assert_eq!(s, StatusCode::FORBIDDEN, "{text}");
            assert!(text.contains("API key has expired"), "{text}");
        }
        assert_eq!(k.app_key("GET", "/v1/me").await.0, StatusCode::UNAUTHORIZED);
    }
    // A refused key does not look used.
    let key = k.w.store.get_api_key_for_owner(&k.key_id, "dev").unwrap();
    assert!(
        key.last_used_at.is_some(),
        "the earlier good read stamped it"
    );
}

#[tokio::test]
async fn a_deactivated_app_a_wrong_owner_and_an_unknown_target_refuse_the_key() {
    // Deactivating by the route revokes the keys in the same transaction.
    let k = keyed();
    let (s, ..) = call(
        &k.w,
        "POST",
        &format!("{}/deactivate", k.own()),
        &k.w.dev,
        None,
        "",
    )
    .await;
    assert_eq!(s, StatusCode::OK);
    let key = k.w.store.get_api_key_for_owner(&k.key_id, "dev").unwrap();
    assert!(
        key.revoked_at.is_some(),
        "deactivate revokes the App's keys"
    );
    let (s, text) = k.app_key("GET", &k.own()).await;
    assert_eq!(s, StatusCode::FORBIDDEN, "{text}");
    // Second layer: with the key un-revoked by hand, the deactivated App still refuses it.
    k.sql(&format!(
        "UPDATE api_keys SET revoked_at = NULL WHERE key_id = '{}'",
        k.key_id
    ));
    let (s, text) = k.app_key("GET", &k.own()).await;
    assert_eq!(s, StatusCode::FORBIDDEN, "{text}");
    assert!(text.contains("deactivated"), "{text}");

    // Wrong owner: the key's owner is not the App's.
    let k = keyed();
    k.sql(&format!(
        "UPDATE api_keys SET owner_user_id = 'member' WHERE key_id = '{}'",
        k.key_id
    ));
    for uri in [k.own(), "/v1/me".to_string(), "/v1/keys".to_string()] {
        let (s, text) = k.app_key("GET", &uri).await;
        assert!(
            s == StatusCode::FORBIDDEN || s == StatusCode::UNAUTHORIZED,
            "{uri}: {s} {text}"
        );
    }
    assert_eq!(k.app_key("GET", &k.own()).await.0, StatusCode::FORBIDDEN);

    // Unknown target kinds fail closed with 401, never as an ordinary key.
    for kind in ["space", "App", " app", "APP", "apps"] {
        let k = keyed();
        k.sql(&format!(
            "UPDATE api_keys SET target_kind = '{kind}' WHERE key_id = '{}'",
            k.key_id
        ));
        for uri in [k.own(), "/v1/me".to_string(), "/v1/keys".to_string()] {
            let (s, text) = k.app_key("GET", &uri).await;
            assert_eq!(s, StatusCode::UNAUTHORIZED, "{kind} {uri}: {text}");
        }
    }

    // A missing App row, and a personal App, refuse the key.
    let k = keyed();
    k.sql(&format!(
        "UPDATE api_keys SET target_id = 'app_aaaaaaaaaaaaaaaaaaaaaaaaaa' WHERE key_id = '{}'",
        k.key_id
    ));
    assert_eq!(k.app_key("GET", &k.own()).await.0, StatusCode::FORBIDDEN);
    assert_eq!(
        k.app_key("GET", "/v1/apps/app_aaaaaaaaaaaaaaaaaaaaaaaaaa")
            .await
            .0,
        StatusCode::FORBIDDEN
    );
    let k = keyed();
    k.sql(&format!(
        "UPDATE apps SET kind = 'personal', agent_version = NULL WHERE app_id = '{}'",
        k.app_id
    ));
    assert_eq!(k.app_key("GET", &k.own()).await.0, StatusCode::FORBIDDEN);
}

#[tokio::test]
async fn a_key_whose_owner_is_deactivated_is_refused() {
    let k = keyed();
    k.sql(&format!(
        "UPDATE users SET deactivated_at = {} WHERE user_id = 'dev'",
        now_secs()
    ));
    let (s, text) = k.app_key("GET", &k.own()).await;
    assert_eq!(s, StatusCode::FORBIDDEN, "{text}");
    assert!(text.contains("deactivated"), "{text}");
}

#[tokio::test]
async fn an_ordinary_key_is_not_narrowed_and_keeps_its_scopes() {
    let w = world();
    for (uri, want) in [
        ("/v1/me", StatusCode::OK),
        ("/v1/keys", StatusCode::OK),
        ("/v1/apps", StatusCode::OK),
        ("/v1/agents", StatusCode::OK),
        ("/v1/spaces", StatusCode::OK),
    ] {
        let (s, _, text) = call(&w, "GET", uri, &w.dev, None, "").await;
        assert_eq!(s, want, "{uri}: {text}");
    }
    // A member key still has no users:admin.
    let (s, ..) = call(&w, "GET", "/v1/users", &w.member, None, "").await;
    assert_eq!(s, StatusCode::FORBIDDEN);
}

// ---------------------------------------------------------------------------
// Mint, list and reassign over HTTP.
// ---------------------------------------------------------------------------

fn shared_app(w: &World, owner: &str, key: &str) -> String {
    w.store
        .create_shared_app_once(owner, key, "billing", URN, "1.0.0")
        .unwrap()
        .app_id
}

#[tokio::test]
async fn the_owner_mints_a_key_that_shows_its_secret_once_and_reaches_only_its_app() {
    let w = world();
    let app = shared_app(&w, "dev", "k");
    let uri = format!("/v1/apps/{app}/keys");
    let (s, v, text) = call(&w, "POST", &uri, &w.dev, None, r#"{"name":"backend"}"#).await;
    assert_eq!(s, StatusCode::CREATED, "{text}");
    let secret = v["secret"].as_str().unwrap().to_string();
    assert!(secret.starts_with("vam_sk_dev_"), "{secret}");
    assert_eq!(v["key"]["holder"], "http");
    assert_eq!(v["key"]["targetKind"], "app");
    assert_eq!(v["key"]["targetId"], app.as_str());
    assert_eq!(v["key"]["issuedVia"], "app");
    assert_eq!(v["key"]["userId"], "dev");
    assert_eq!(
        v["key"]["scopes"],
        serde_json::json!(["runs:start", "spaces:create", "spaces:read"])
    );
    assert!(v["key"].get("expiresAt").is_none(), "no default expiry");
    // The secret works on its own App only.
    let (s, _) = send(&w, "GET", &format!("/v1/apps/{app}"), &secret, &[], "").await;
    assert_eq!(s, StatusCode::OK);
    let (s, text) = send(&w, "GET", "/v1/me", &secret, &[], "").await;
    assert_eq!(s, StatusCode::FORBIDDEN, "{text}");
    // The list never shows a secret or a hash, to the owner only.
    let (s, list, text) = call(&w, "GET", &uri, &w.dev, None, "").await;
    assert_eq!(s, StatusCode::OK, "{text}");
    assert_eq!(list["keys"].as_array().unwrap().len(), 1);
    assert!(!text.contains(&secret) && !text.contains("secret") && !text.contains("sha256"));
    // It also shows in the owner's own key list, where `DELETE /v1/keys/{id}` revokes it.
    let key_id = list["keys"][0]["keyId"]["urn"]
        .as_str()
        .unwrap()
        .to_string();
    let (_, mine, _) = call(&w, "GET", "/v1/keys", &w.dev, None, "").await;
    assert!(mine["keys"]
        .as_array()
        .unwrap()
        .iter()
        .any(|k| k["keyId"]["urn"] == key_id.as_str() && k["targetKind"] == "app"));
    let (s, ..) = call(
        &w,
        "DELETE",
        &format!("/v1/keys/{key_id}"),
        &w.dev,
        Some("d"),
        "",
    )
    .await;
    assert_eq!(s, StatusCode::OK);
    let (s, text) = send(&w, "GET", &format!("/v1/apps/{app}"), &secret, &[], "").await;
    assert_eq!(s, StatusCode::FORBIDDEN);
    assert!(text.contains("revoked"), "{text}");
}

#[tokio::test]
async fn a_foreign_user_and_an_org_admin_who_is_not_the_owner_can_neither_mint_nor_list() {
    let w = world();
    let app = shared_app(&w, "dev", "k");
    let uri = format!("/v1/apps/{app}/keys");
    for secret in [&w.member, &w.admin] {
        let (s, ..) = call(&w, "POST", &uri, secret, None, r#"{"name":"x"}"#).await;
        assert_eq!(s, StatusCode::NOT_FOUND);
        let (s, ..) = call(&w, "GET", &uri, secret, None, "").await;
        assert_eq!(s, StatusCode::NOT_FOUND);
    }
    let (s, ..) = call(
        &w,
        "POST",
        "/v1/apps/app_aaaaaaaaaaaaaaaaaaaaaaaaaa/keys",
        &w.dev,
        None,
        r#"{"name":"x"}"#,
    )
    .await;
    assert_eq!(s, StatusCode::NOT_FOUND);
    assert!(w.store.list_app_keys("dev", &app).unwrap().is_empty());
}

#[tokio::test]
async fn mint_checks_expiry_name_kind_state_cap_and_ignores_the_idempotency_key() {
    let w = world();
    let app = shared_app(&w, "dev", "k");
    let uri = format!("/v1/apps/{app}/keys");
    let past = r#"{"name":"x","expiresAt":"2001-01-01T00:00:00Z"}"#;
    let (s, ..) = call(&w, "POST", &uri, &w.dev, None, past).await;
    assert_eq!(s, StatusCode::BAD_REQUEST);
    let future = r#"{"name":"x","expiresAt":"2999-01-01T00:00:00Z"}"#;
    let (s, v, text) = call(&w, "POST", &uri, &w.dev, None, future).await;
    assert_eq!(s, StatusCode::CREATED, "{text}");
    assert!(v["key"]["expiresAt"].is_string());
    let long = format!(r#"{{"name":"{}"}}"#, "n".repeat(81));
    for bad in [
        r#"{"name":""}"#,
        r#"{}"#,
        r#"{"name":"bootstrap"}"#,
        r#"{"name":"a\u0007b"}"#,
        "not json",
        long.as_str(),
    ] {
        let (s, ..) = call(&w, "POST", &uri, &w.dev, None, bad).await;
        assert_eq!(s, StatusCode::BAD_REQUEST, "{bad}");
    }
    // The header is accepted and ignored: the same value mints a second key.
    let (_, a, _) = call(&w, "POST", &uri, &w.dev, Some("same"), r#"{"name":"a"}"#).await;
    let (_, b, _) = call(&w, "POST", &uri, &w.dev, Some("same"), r#"{"name":"a"}"#).await;
    assert_ne!(a["key"]["keyId"], b["key"]["keyId"]);
    assert_ne!(a["secret"], b["secret"]);
    // 3 live keys now; the cap is 25 live keys.
    for i in 3..25 {
        let (s, ..) = call(
            &w,
            "POST",
            &uri,
            &w.dev,
            None,
            &format!(r#"{{"name":"k{i}"}}"#),
        )
        .await;
        assert_eq!(s, StatusCode::CREATED, "key {i}");
    }
    let (s, ..) = call(&w, "POST", &uri, &w.dev, None, r#"{"name":"over"}"#).await;
    assert_eq!(s, StatusCode::CONFLICT);
    let id = a["key"]["keyId"]["urn"].as_str().unwrap();
    call(
        &w,
        "DELETE",
        &format!("/v1/keys/{id}"),
        &w.dev,
        Some("r"),
        "",
    )
    .await;
    let (s, ..) = call(&w, "POST", &uri, &w.dev, None, r#"{"name":"again"}"#).await;
    assert_eq!(s, StatusCode::CREATED, "a revoked key frees a slot");
    // A personal App has no keys; a deactivated App takes no new ones.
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
        .unwrap()
        .remove(0);
    let (s, ..) = call(
        &w,
        "POST",
        &format!("/v1/apps/{}/keys", personal.app_id),
        &w.dev,
        None,
        r#"{"name":"p"}"#,
    )
    .await;
    assert_eq!(s, StatusCode::BAD_REQUEST);
    let other = shared_app(&w, "dev", "k2");
    call(
        &w,
        "POST",
        &format!("/v1/apps/{other}/deactivate"),
        &w.dev,
        None,
        "",
    )
    .await;
    let (s, ..) = call(
        &w,
        "POST",
        &format!("/v1/apps/{other}/keys"),
        &w.dev,
        None,
        r#"{"name":"d"}"#,
    )
    .await;
    assert_eq!(s, StatusCode::CONFLICT);
}

fn reassign_body(user: &str, revoke: bool) -> String {
    serde_json::json!({"userId": user, "revokeKeys": revoke}).to_string()
}

#[tokio::test]
async fn an_org_admin_reassigns_an_app_and_its_key_follows_the_app() {
    let k = keyed();
    let uri = format!("{}/owner", k.own());
    // Only users:admin: a publisher and an App key are refused.
    let (s, _, text) = call(
        &k.w,
        "PUT",
        &uri,
        &k.w.dev,
        None,
        &reassign_body("member", false),
    )
    .await;
    assert_eq!(s, StatusCode::FORBIDDEN);
    assert!(text.contains("users:admin"), "{text}");
    let (s, text) = send(
        &k.w,
        "PUT",
        &uri,
        &k.secret,
        &[],
        &reassign_body("member", false),
    )
    .await;
    assert_eq!(s, StatusCode::FORBIDDEN);
    assert!(text.contains(REFUSAL), "{text}");
    assert_eq!(
        k.w.store
            .get_app("dev", &k.app_id, false)
            .unwrap()
            .owner_user_id,
        "dev"
    );

    let (s, v, text) = call(
        &k.w,
        "PUT",
        &uri,
        &k.w.admin,
        None,
        &reassign_body("member", false),
    )
    .await;
    assert_eq!(s, StatusCode::OK, "{text}");
    assert_eq!(v["app"]["ownerUserId"], "member");
    assert_eq!(v["keys"].as_array().unwrap().len(), 1);
    assert_eq!(v["keys"][0]["userId"], "member");
    assert!(v["keys"][0].get("revokedAt").is_none());
    // The key follows: it still reads its App, and is still refused everywhere else.
    assert_eq!(k.app_key("GET", &k.own()).await.0, StatusCode::OK);
    assert_eq!(k.app_key("GET", "/v1/me").await.0, StatusCode::FORBIDDEN);
    // The new owner sees the App and its keys; the old owner no longer does.
    let (s, ..) = call(&k.w, "GET", &k.own(), &k.w.member, None, "").await;
    assert_eq!(s, StatusCode::OK);
    let (s, list, _) = call(
        &k.w,
        "GET",
        &format!("{}/keys", k.own()),
        &k.w.member,
        None,
        "",
    )
    .await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(list["keys"].as_array().unwrap().len(), 1);
    let (s, ..) = call(&k.w, "GET", &k.own(), &k.w.dev, None, "").await;
    assert_eq!(s, StatusCode::NOT_FOUND);
    let (s, ..) = call(
        &k.w,
        "GET",
        &format!("{}/keys", k.own()),
        &k.w.dev,
        None,
        "",
    )
    .await;
    assert_eq!(s, StatusCode::NOT_FOUND);
    // The same owner again is a no-op.
    let (s, again, _) = call(
        &k.w,
        "PUT",
        &uri,
        &k.w.admin,
        None,
        &reassign_body("member", false),
    )
    .await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(again["app"]["ownerUserId"], "member");
}

#[tokio::test]
async fn reassign_with_revoke_keys_leaves_the_key_dead() {
    let k = keyed();
    let uri = format!("{}/owner", k.own());
    let (s, v, text) = call(
        &k.w,
        "PUT",
        &uri,
        &k.w.admin,
        None,
        &reassign_body("member", true),
    )
    .await;
    assert_eq!(s, StatusCode::OK, "{text}");
    assert!(v["keys"][0]["revokedAt"].is_string(), "{v}");
    let (s, text) = k.app_key("GET", &k.own()).await;
    assert_eq!(s, StatusCode::FORBIDDEN);
    assert!(text.contains("API key has been revoked"), "{text}");
}

#[tokio::test]
async fn reassign_refuses_a_bad_target_and_writes_nothing() {
    let k = keyed();
    let uri = format!("{}/owner", k.own());
    let owner_is_dev = |k: &Keyed| {
        k.w.store.get_app("dev", &k.app_id, false).is_ok()
            && k.w.store.list_app_keys("dev", &k.app_id).unwrap().len() == 1
    };
    // Unknown user, missing userId, the operator row.
    let (s, ..) = call(
        &k.w,
        "PUT",
        &uri,
        &k.w.admin,
        None,
        &reassign_body("nobody", false),
    )
    .await;
    assert_eq!(s, StatusCode::NOT_FOUND);
    let (s, ..) = call(&k.w, "PUT", &uri, &k.w.admin, None, "{}").await;
    assert_eq!(s, StatusCode::BAD_REQUEST);
    let (s, ..) = call(
        &k.w,
        "PUT",
        &uri,
        &k.w.admin,
        None,
        &reassign_body("operator", false),
    )
    .await;
    assert_eq!(s, StatusCode::FORBIDDEN);
    // Hidden is the missing-version 404, Visible is the 403 with the access text.
    k.w.store
        .put_agent_access_policy(URN, Visibility::Restricted, AccessMode::Approval, "boss")
        .unwrap();
    let (s, _, text) = call(
        &k.w,
        "PUT",
        &uri,
        &k.w.admin,
        None,
        &reassign_body("member", false),
    )
    .await;
    assert_eq!(s, StatusCode::NOT_FOUND);
    assert!(text.contains("not found in catalog"), "{text}");
    k.w.store
        .put_agent_access_policy(URN, Visibility::Org, AccessMode::Approval, "boss")
        .unwrap();
    let (s, _, text) = call(
        &k.w,
        "PUT",
        &uri,
        &k.w.admin,
        None,
        &reassign_body("member", false),
    )
    .await;
    assert_eq!(s, StatusCode::FORBIDDEN);
    assert!(text.contains("agent_access_required"), "{text}");
    assert!(owner_is_dev(&k));
    // A deactivated target.
    k.w.store
        .put_agent_access_policy(URN, Visibility::Org, AccessMode::Everyone, "boss")
        .unwrap();
    k.sql(&format!(
        "UPDATE users SET deactivated_at = {} WHERE user_id = 'member'",
        now_secs()
    ));
    let (s, _, text) = call(
        &k.w,
        "PUT",
        &uri,
        &k.w.admin,
        None,
        &reassign_body("member", false),
    )
    .await;
    assert_eq!(s, StatusCode::FORBIDDEN);
    assert!(text.contains("deactivated"), "{text}");
    assert!(owner_is_dev(&k));
    assert_eq!(k.app_key("GET", &k.own()).await.0, StatusCode::OK);
    // A personal App cannot be reassigned.
    k.w.store
        .default_space(
            "dev",
            Some(URN),
            vam_orchestrator::spaces::DefaultKind::Released,
            "a",
        )
        .unwrap();
    let personal =
        k.w.store
            .list_apps("dev", Some("personal"), None, 10)
            .unwrap()
            .remove(0);
    let (s, ..) = call(
        &k.w,
        "PUT",
        &format!("/v1/apps/{}/owner", personal.app_id),
        &k.w.admin,
        None,
        &reassign_body("boss", false),
    )
    .await;
    assert_eq!(s, StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn an_app_key_cannot_tag_people_or_list_them() {
    let k = keyed();
    // No allowlist row: the narrowing layer refuses the people list.
    let (s, text) = k.app_key("GET", "/v1/people?q=ad").await;
    assert_eq!(s, StatusCode::FORBIDDEN, "{text}");
    assert!(text.contains(REFUSAL), "{text}");
    // `POST /v1/runs` is on the allowlist, but a mention is refused 403 before anything starts
    // (the same answer for any entry, valid or not).
    let body = r#"{"spec":{"inputs":{"prompt":"hi"}},"mentions":[{"userId":"usr_aaaaaaaaaaaaaaaaaaaaaaaaaa"}]}"#;
    let (s, text) = send(
        &k.w,
        "POST",
        "/v1/runs",
        &k.secret,
        &[("Idempotency-Key", "tag-1")],
        body,
    )
    .await;
    assert_eq!(s, StatusCode::FORBIDDEN, "{text}");
    assert!(text.contains("cannot tag people"), "{text}");
}

/// `GET /v1/runs/{id}/status` for an App key (TB-R33): its own App's run answers 200, a run
/// stamped with another App or with none is a plain 404, and the other read-only run views stay
/// refused.
#[tokio::test]
async fn an_app_key_reads_the_status_of_its_own_apps_runs_only() {
    let k = keyed();
    let mut paths = Vec::new();
    for (name, app) in [
        ("own", Some(k.app_id.clone())),
        ("other", Some(k.other_app.clone())),
        ("none", None),
    ] {
        let run = format!("urn:vam:run:local.vam.dev/acme/run-{name}");
        k.w.store
            .persist_run_spec_with_owner(
                &run,
                "{}",
                None,
                "urn:vam:agent:x",
                None,
                "User::\"dev\"",
                "dev",
            )
            .unwrap();
        if let Some(app) = app {
            k.sql(&format!(
                "UPDATE runs SET app_id = '{app}' WHERE run_id = '{run}'"
            ));
        }
        paths.push(format!(
            "/v1/runs/{}/status",
            run.replace(':', "%3A").replace('/', "%2F")
        ));
    }
    let (s, text) = k.app_key("GET", &paths[0]).await;
    assert_eq!(s, StatusCode::OK, "{text}");
    let v: serde_json::Value = serde_json::from_str(&text).unwrap();
    assert_eq!(v["runId"], "urn:vam:run:local.vam.dev/acme/run-own");
    for path in &paths[1..] {
        let (s, text) = k.app_key("GET", path).await;
        assert_eq!(s, StatusCode::NOT_FOUND, "{path}: {text}");
        assert!(!text.contains(REFUSAL), "{path}: {text}");
    }
    let (s, text) = k.app_key("POST", &paths[0]).await;
    assert_eq!(s, StatusCode::FORBIDDEN, "{text}");
    assert!(text.contains(REFUSAL), "{text}");
}

// ---- deleting a Space with app data (DS-R432, DS-R433, DS-R446) ----

/// A Space of `app` with an app `name` for each of `names` that has data in its folder.
fn space_with_apps(w: &World, app: &str, names: &[&str]) -> (String, Vec<String>) {
    use vam_storage::{ChunkStore, ManifestFile, ManifestManager, MerkleManifest};
    let layout = vam_storage::Drive9Layout::new(std::env::var("VAM_DRIVE9_ROOT").unwrap());
    let (space, _) = w
        .store
        .get_or_create_app_space("dev", app, &names.join("-"), "x", true)
        .unwrap();
    let space = space.space_id;
    let page = r#"{"v":1,"format":"blocks/1","page":"page.blocks","dataFolder":"data"}"#;
    let pinned = [("page.json".to_string(), page.as_bytes().to_vec())];
    let chunks = ChunkStore::new(layout.clone());
    let mut head = MerkleManifest::new(space.clone(), None);
    let mut pages = Vec::new();
    for name in names {
        let stored =
            vam_orchestrator::page_publish::store_files(&layout, &space, &pinned, 1).unwrap();
        let row = w
            .store
            .publish_page_version(&vam_orchestrator::pages::NewVersion {
                owner_user_id: "dev",
                space_id: &space,
                path: &format!("apps/{name}/page.json"),
                kind: "app",
                title: name,
                size: None,
                refresh_note: None,
                agent_urn: "",
                agent_version: "",
                thread_id: "",
                manifest_hash: &stored.manifest_hash,
                source_manifest: None,
                run_id: "",
                call_id: "",
                bytes_total: stored.bytes_total,
                asset_count: stored.asset_count,
                clean_report: "[]",
                published_by: None,
                made_from: None,
            })
            .unwrap();
        pages.push(row.page_id);
        head.files.push(ManifestFile {
            path: format!("workspace/apps/{name}/data/a"),
            size_bytes: name.len() as u64,
            mode_permissions: 0o100_644,
            chunks: vec![chunks.put_chunk(name.as_bytes()).unwrap()],
        });
    }
    let manifests = ManifestManager::new(layout.clone(), chunks);
    let hash = manifests.commit_manifest(&head).unwrap();
    manifests.write_head(&space, &hash).unwrap();
    vam_orchestrator::data_sets::moving::Mover::new(&w.store, &layout)
        .move_space(&space)
        .unwrap();
    (space, pages)
}

/// Allowed, found, a good `appData`, not in use, and only then the choice.
#[tokio::test]
async fn the_order_of_refusals() {
    let k = keyed();
    let w = &k.w;
    let (space, _) = space_with_apps(w, &k.app_id, &["bills", "plans"]);
    let uri =
        |app: &str, space: &str, choice: &str| format!("/v1/apps/{app}/spaces/{space}{choice}");
    let code = async |uri: String| {
        let (status, body, _) = call(w, "DELETE", &uri, &w.dev, None, "").await;
        let code = body["errorCode"].as_str().unwrap_or_default().to_string();
        (status.as_u16(), code, body)
    };
    let other = k.other_app.clone();
    let bad = "?appData=maybe";
    let (status, _) = k.app_key("DELETE", &uri(&other, &space, bad)).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    let (theirs, ..) = call(
        w,
        "DELETE",
        &uri(&k.app_id, &space, bad),
        &w.member,
        None,
        "",
    )
    .await;
    assert_eq!(theirs, StatusCode::NOT_FOUND);
    assert_eq!(code(uri(&k.app_id, "sp_none", bad)).await.0, 404);
    assert_eq!(code(uri(&other, &space, bad)).await.0, 404);

    // A run works there from here on.
    let run = "urn:vam:run:local.vam.dev/acme/run-order";
    w.store
        .persist_run_spec_with_owner(run, "{}", None, URN, None, "User::\"dev\"", "dev")
        .unwrap();
    let state = |state: &str| {
        k.sql(&format!(
            "UPDATE runs SET space_id = '{space}', state = '{state}' WHERE run_id = '{run}'"
        ));
    };
    state("PAUSED");
    assert_eq!(code(uri(&k.app_id, &space, bad)).await.0, 400);
    for choice in ["", "?appData=keep", "?appData=delete"] {
        let (status, code, _) = code(uri(&k.app_id, &space, choice)).await;
        assert_eq!(status, 409, "{choice}");
        assert_ne!(code, "app_data_choice_needed");
    }
    state("COMPLETED");
    let (status, needed, body) = code(uri(&k.app_id, &space, "")).await;
    assert_eq!((status, needed.as_str()), (409, "app_data_choice_needed"));
    assert_eq!(body["apps"], 2);
    let text = body["message"].as_str().unwrap();
    assert!(
        text.contains("appData=keep") && text.contains("appData=delete"),
        "{text}"
    );
    assert_eq!(w.store.count_pages_in_space(&space).unwrap(), 2);
}

/// One app can't be deleted: the workspace stays, the others that went are named, and the same
/// call goes on when the fault is gone.
#[tokio::test]
async fn a_failed_delete_names_what_went_and_what_failed() {
    let k = keyed();
    let w = &k.w;
    let (space, pages) = space_with_apps(w, &k.app_id, &["bills", "plans"]);
    let uri = format!("/v1/apps/{}/spaces/{space}?appData=delete", k.app_id);
    let layout = vam_storage::Drive9Layout::new(std::env::var("VAM_DRIVE9_ROOT").unwrap());
    let history = layout.data_set_path(&pages[0]);
    let aside = history.with_extension("kept");
    std::fs::rename(&history, &aside).unwrap();
    std::fs::create_dir(&history).unwrap();
    let (status, body, _) = call(w, "DELETE", &uri, &w.dev, None, "").await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE, "{body}");
    assert_eq!(body["errorCode"], "app_data_not_saved");
    assert!(body["reason"].is_string(), "{body}");
    assert_eq!(body["deletedPageIds"], serde_json::json!([pages[1]]));
    assert_eq!(body["failedPageId"], pages[0].as_str());
    assert_eq!(w.store.count_pages_in_space(&space).unwrap(), 1);
    std::fs::remove_dir(&history).unwrap();
    std::fs::rename(&aside, &history).unwrap();
    let (status, body, _) = call(w, "DELETE", &uri, &w.dev, None, "").await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        body,
        serde_json::json!({ "spaceId": space, "deleted": true })
    );
    let (status, ..) = call(w, "DELETE", &uri, &w.dev, None, "").await;
    assert_eq!(status, StatusCode::NOT_FOUND);

    // With `keep`, the workspace and its app stay.
    let (space, _) = space_with_apps(w, &k.app_id, &["kept"]);
    let uri = format!("/v1/apps/{}/spaces/{space}?appData=keep", k.app_id);
    let (status, body, _) = call(w, "DELETE", &uri, &w.dev, None, "").await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let kept = serde_json::json!({
        "spaceId": space, "deleted": false, "emptied": true, "appsKept": 1
    });
    assert_eq!(body, kept);
    assert_eq!(w.store.count_pages_in_space(&space).unwrap(), 1);
}
