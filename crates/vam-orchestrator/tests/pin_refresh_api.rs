//! `POST /v1/pins/{id}/refresh` through the real router (DB-R18 to DB-R23, DB-R27). The refusals
//! here start no run; the starts are proven by the process scenarios.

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
use vam_orchestrator::pins::{NewPin, PinRow};
use vam_orchestrator::secrets::SecretsVault;
use vam_orchestrator::users::UserRole;
use vam_orchestrator::workflow::SqliteWorkflowStore;
use vam_orchestrator::VmmFactory;
use vam_spec::v1::{AgentSpec, ResourceId, Version};
use vam_spec::widget_size::WidgetSize;

const URN: &str = "urn:vam:agent:local.vam.dev/acme/refresh-agent";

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

struct World {
    store: Arc<SqliteWorkflowStore>,
    app: axum::Router,
    member: String,
    admin: String,
    page_pin: PinRow,
}

fn world() -> World {
    let store = Arc::new(SqliteWorkflowStore::in_memory().unwrap());
    store.initialize_catalog_schema().unwrap();
    let dev = mint_key(&store, "dev", UserRole::Publisher, PUBLISHER_SCOPES);
    let _ = dev;
    let member = mint_key(&store, "member", UserRole::Member, MEMBER_SCOPES);
    let admin = mint_key(&store, "boss", UserRole::OrgAdmin, ORG_ADMIN_SCOPES);
    let spec = AgentSpec {
        resource_id: Some(ResourceId { urn: URN.into() }),
        display_name: "Refresh agent".into(),
        description: "pin refresh test".into(),
        role: "assistant".into(),
        instruction_source: Some(
            vam_spec::v1::agent_spec::InstructionSource::SystemInstructions("x".into()),
        ),
        ..Default::default()
    };
    store.publish_agent_draft_with_owner(&spec, "dev").unwrap();
    store
        .release_agent(
            URN,
            &Version {
                major: 1,
                ..Default::default()
            },
        )
        .unwrap();
    let space = store
        .default_space(
            "member",
            Some(URN),
            vam_orchestrator::spaces::DefaultKind::Released,
            "Space",
        )
        .unwrap();
    let page = store
        .publish_page_version(&vam_orchestrator::pages::NewVersion {
            owner_user_id: "member",
            space_id: &space.space_id,
            path: "report.html",
            kind: "document",
            title: "Report",
            size: None,
            refresh_note: Some("update the totals"),
            agent_urn: URN,
            agent_version: "1.0.0",
            thread_id: "th_1",
            manifest_hash: "h1",
            source_manifest: None,
            run_id: "run-1",
            call_id: "call-1",
            bytes_total: 1,
            asset_count: 0,
            clean_report: "[]",
            published_by: None,
            made_from: None,
        })
        .unwrap();
    let page_pin = store
        .insert_pin(&NewPin {
            user_id: "member",
            kind: "page",
            size: WidgetSize::MEDIUM,
            page_id: Some(&page.page_id),
            ..Default::default()
        })
        .unwrap();
    let app = api::router(app_state(store.clone()));
    World {
        store,
        app,
        member,
        admin,
        page_pin,
    }
}

async fn refresh(
    w: &World,
    secret: &str,
    pin: &str,
    key: Option<&str>,
) -> (StatusCode, axum::http::HeaderMap, serde_json::Value) {
    let mut req = Request::builder()
        .method("POST")
        .uri(format!("/v1/pins/{pin}/refresh"))
        .header("authorization", format!("Bearer {secret}"));
    if let Some(k) = key {
        req = req.header("Idempotency-Key", k);
    }
    let resp = w
        .app
        .clone()
        .oneshot(req.body(Body::empty()).unwrap())
        .await
        .unwrap();
    let (status, headers) = (resp.status(), resp.headers().clone());
    let bytes = axum::body::to_bytes(resp.into_body(), usize::MAX)
        .await
        .unwrap();
    let json = serde_json::from_slice(&bytes).unwrap_or(serde_json::Value::Null);
    (status, headers, json)
}

fn add_run(w: &World, run: &str, source: &str, key: &str) {
    w.store
        .persist_run_spec_with_origin(
            run,
            "{}",
            Some("sess-x"),
            URN,
            Some(key),
            "member",
            "member",
            Some(source),
            None,
        )
        .unwrap();
}

fn card_runs(w: &World) -> usize {
    w.store
        .refresh_run_times_since(&w.page_pin.pin_id, 0)
        .unwrap()
        .len()
}

fn pin(w: &World) -> PinRow {
    w.store
        .get_pin("member", &w.page_pin.pin_id)
        .unwrap()
        .unwrap()
}

#[tokio::test]
async fn a_pin_that_is_not_the_callers_is_404_and_starts_nothing() {
    // DB-R19
    let w = world();
    let (s, _, _) = refresh(&w, &w.admin, &w.page_pin.pin_id, Some("k")).await;
    assert_eq!(s, StatusCode::NOT_FOUND);
    let (s, _, _) = refresh(&w, &w.member, "pn_nope", Some("k")).await;
    assert_eq!(s, StatusCode::NOT_FOUND);
    assert_eq!(card_runs(&w), 0);
    assert_eq!(pin(&w).refresh_state, "idle");
}

#[tokio::test]
async fn the_inbox_pin_is_not_refreshable() {
    // DB-R20
    let w = world();
    let inbox = w
        .store
        .insert_pin(&NewPin {
            user_id: "member",
            kind: "inbox",
            size: WidgetSize::SMALL,
            ..Default::default()
        })
        .unwrap();
    let (s, _, body) = refresh(&w, &w.member, &inbox.pin_id, Some("k")).await;
    assert_eq!(s, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(body.to_string().contains("not_refreshable"), "{body}");
}

#[tokio::test]
async fn a_repeated_idempotency_key_returns_the_first_run_and_starts_no_second() {
    // DB-R18: the run's key is `card_refresh:<pinId>:<key>`.
    let w = world();
    let source = format!("card_refresh:{}", w.page_pin.pin_id);
    add_run(
        &w,
        "urn:run:first",
        &source,
        &format!("card_refresh:{}:k1", w.page_pin.pin_id),
    );
    let (s, _, body) = refresh(&w, &w.member, &w.page_pin.pin_id, Some("k1")).await;
    assert_eq!(s, StatusCode::ACCEPTED);
    assert_eq!(body["runId"], "urn:run:first");
    assert_eq!(card_runs(&w), 1);
    // The replay touches nothing: the pin did not move to running.
    assert_eq!(pin(&w).refresh_state, "idle");
}

#[tokio::test]
async fn a_pin_that_is_refreshing_is_409_refresh_running() {
    // DB-R21
    let w = world();
    w.store
        .claim_refresh("member", &w.page_pin.pin_id, "urn:run:held")
        .unwrap()
        .unwrap();
    let (s, _, body) = refresh(&w, &w.member, &w.page_pin.pin_id, Some("k2")).await;
    assert_eq!(s, StatusCode::CONFLICT);
    assert_eq!(body["code"], "refresh_running");
    assert_eq!(card_runs(&w), 0);
    assert_eq!(pin(&w).refresh_run_id.as_deref(), Some("urn:run:held"));
}

#[tokio::test]
async fn the_hourly_cap_is_429_with_retry_after_and_counts_card_refresh_runs_only() {
    // DB-R23 and DB-R33: four `card_refresh` runs hold the cap; `broker:` runs added on top change
    // nothing.
    let w = world();
    let source = format!("card_refresh:{}", w.page_pin.pin_id);
    for i in 0..3 {
        add_run(&w, &format!("urn:run:c{i}"), &source, &format!("c{i}"));
    }
    for i in 0..5 {
        add_run(
            &w,
            &format!("urn:run:b{i}"),
            "broker:sched",
            &format!("b{i}"),
        );
    }
    // Three counted runs and five broker runs are under the cap; the fourth counted run fills it.
    add_run(&w, "urn:run:c3", &source, "c3");
    let before = card_runs(&w);
    let (s, headers, body) = refresh(&w, &w.member, &w.page_pin.pin_id, Some("k4")).await;
    assert_eq!(s, StatusCode::TOO_MANY_REQUESTS);
    assert_eq!(body["code"], "refresh_cap");
    let wait: i64 = headers["retry-after"].to_str().unwrap().parse().unwrap();
    assert!((1..=3600).contains(&wait), "{wait}");
    assert_eq!(card_runs(&w), before);
}

#[tokio::test]
async fn an_agent_the_owner_may_no_longer_use_fails_the_pin_and_answers_the_start_refusal() {
    // DB-R27 with design question 10: the route returns start_run's refusal (403 for a visible
    // agent, 404 for a hidden one), and the pin is `failed` with the host reason; no run exists.
    let w = world();
    w.store
        .put_agent_access_policy(URN, Visibility::Org, AccessMode::Approval, "boss")
        .unwrap();
    let (s, _, body) = refresh(&w, &w.member, &w.page_pin.pin_id, Some("a1")).await;
    assert_eq!(s, StatusCode::FORBIDDEN, "{body}");
    assert!(body.to_string().contains("agent_access_required"), "{body}");
    let got = pin(&w);
    assert_eq!(got.refresh_state, "failed");
    assert_eq!(
        got.refresh_error.as_deref(),
        Some("agent no longer available")
    );
    assert_eq!(got.refresh_run_id, None);
    assert_eq!(card_runs(&w), 0);

    // A hidden agent answers 404, and a failed pin is refused again the same way.
    w.store
        .put_agent_access_policy(URN, Visibility::Restricted, AccessMode::Approval, "boss")
        .unwrap();
    let (s, _, _) = refresh(&w, &w.member, &w.page_pin.pin_id, Some("a2")).await;
    assert_eq!(s, StatusCode::NOT_FOUND);
    assert_eq!(pin(&w).refresh_state, "failed");
    assert_eq!(card_runs(&w), 0);
}
