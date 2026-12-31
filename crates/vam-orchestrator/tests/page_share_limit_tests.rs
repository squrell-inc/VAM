//! SL-R39: a viewer's page and asset reads are charged to the reader's key bucket like every
//! authenticated request, and refused with 429 once it is spent. No share-specific code: the key
//! layer already charges every authenticated read. The limits are installed small here (one
//! process-wide config, so this test has a binary of its own).

use std::sync::atomic::AtomicBool;
use std::sync::Arc;

use axum::body::Body;
use axum::http::{Request, StatusCode};
use tower::ServiceExt;
use vam_core::{CidAllocator, MockVmm};
use vam_orchestrator::api::auth::ControlPlanePdp;
use vam_orchestrator::api::rate_limit::{self, RateLimitConfig};
use vam_orchestrator::api::{self, AppState};
use vam_orchestrator::keys::{mint_api_key_secret, MEMBER_SCOPES};
use vam_orchestrator::manager::SessionManager;
use vam_orchestrator::page_publish::store_page;
use vam_orchestrator::pages::NewVersion;
use vam_orchestrator::secrets::SecretsVault;
use vam_orchestrator::users::UserRole;
use vam_orchestrator::workflow::SqliteWorkflowStore;
use vam_orchestrator::VmmFactory;

fn key(store: &SqliteWorkflowStore, user: &str) -> String {
    let _ = store.create_user_with_role(user, user, UserRole::Member);
    let secret = mint_api_key_secret();
    let scopes: Vec<String> = MEMBER_SCOPES.iter().map(|s| s.to_string()).collect();
    store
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

#[tokio::test]
async fn vam_orchestrator_shared_page_reads_count_toward_the_user_rate_limit() {
    rate_limit::install(RateLimitConfig {
        enabled: true,
        key_rps: 1,
        key_burst: 5,
        create_rps: 1,
        create_burst: 2,
        ip_rps: 1,
        ip_burst: 50,
    });
    let dir = tempfile::tempdir().unwrap();
    std::env::set_var("VAM_DRIVE9_ROOT", dir.path());
    let store = Arc::new(SqliteWorkflowStore::in_memory().unwrap());
    let (alice, bob) = (key(&store, "alice"), key(&store, "bob"));
    let page = vam_page::CleanPage {
        format: 1,
        title: "Report".into(),
        lang: None,
        css: String::new(),
        body: "<h1>R</h1>".into(),
        assets: vec![],
        fonts: vec![],
        actions: vec![],
        warnings: vec![],
    };
    let layout = vam_orchestrator::manager::drive9_layout();
    let stored = store_page(&layout, "sp_pages", &page, &[]).unwrap();
    let id = store
        .publish_page_version(&NewVersion {
            owner_user_id: "alice",
            space_id: "sp_pages",
            path: "report.html",
            kind: "document",
            title: "Report",
            size: None,
            refresh_note: None,
            agent_urn: "urn:vam:agent:x",
            agent_version: "1.0.0",
            thread_id: "th_1",
            manifest_hash: &stored.manifest_hash,
            source_manifest: None,
            run_id: "run-1",
            call_id: "call-1",
            bytes_total: stored.bytes_total,
            asset_count: 0,
            clean_report: "[]",
            published_by: None,
            made_from: None,
        })
        .unwrap()
        .page_id;
    store.set_page_audience("alice", &id, "org", &[]).unwrap();
    let vault = SecretsVault::for_tests(store.clone());
    let vmm_factory: VmmFactory = Arc::new(|_vm_id, _guest_cid| Box::new(MockVmm::new()));
    let (manager, _rx) = SessionManager::new(
        store.clone(),
        Arc::new(CidAllocator::default()),
        vmm_factory,
    );
    let app = api::router(AppState {
        store: store.clone(),
        vault,
        manager,
        pdp: Arc::new(ControlPlanePdp::new().unwrap()),
        listen_addr: "127.0.0.1:8080".into(),
        draining: Arc::new(AtomicBool::new(false)),
        ready: Arc::new(AtomicBool::new(true)),
        e2e_mock_scripts: false,
    });
    let get = |secret: &str| {
        let request = Request::builder()
            .uri(format!("/v1/pages/{id}"))
            .header("authorization", format!("Bearer {secret}"))
            .body(Body::empty())
            .unwrap();
        let app = app.clone();
        async move { app.oneshot(request).await.unwrap() }
    };
    for n in 0..5 {
        assert_eq!(get(&bob).await.status(), StatusCode::OK, "read {n}");
    }
    let refused = get(&bob).await;
    assert_eq!(refused.status(), StatusCode::TOO_MANY_REQUESTS);
    assert_eq!(refused.headers()["x-vam-rate-limited-reason"], "key-rate");
    // The owner has a bucket of their own.
    assert_eq!(get(&alice).await.status(), StatusCode::OK);
}
