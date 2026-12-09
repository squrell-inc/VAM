//! The page routes (PG-R22 to PG-R27, PG-R48, PG-R50): scope, owner-only reads, versions and
//! assets by version, delete. Pages are stored the way `page_publish` stores them.

use std::sync::atomic::AtomicBool;
use std::sync::Arc;

use axum::body::Body;
use axum::http::{Request, StatusCode};
use tower::ServiceExt;
use vam_core::{CidAllocator, MockVmm};
use vam_orchestrator::api::auth::ControlPlanePdp;
use vam_orchestrator::api::{self, AppState};
use vam_orchestrator::keys::{mint_api_key_secret, MEMBER_SCOPES};
use vam_orchestrator::manager::SessionManager;
use vam_orchestrator::page_publish::store_page;
use vam_orchestrator::pages::NewVersion;
use vam_orchestrator::secrets::SecretsVault;
use vam_orchestrator::users::UserRole;
use vam_orchestrator::workflow::SqliteWorkflowStore;
use vam_orchestrator::VmmFactory;

const PNG1: &[u8] = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR-one";
const PNG2: &[u8] = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR-two";

struct World {
    /// The tests share one root and the same picture bytes (chunks are named by content), so one
    /// world runs at a time.
    _serial: std::sync::MutexGuard<'static, ()>,
    /// This world's own Space: manifests are named by content, and the root is shared.
    space: String,
    app: axum::Router,
    store: Arc<SqliteWorkflowStore>,
    layout: vam_storage::Drive9Layout,
}

fn world() -> World {
    static SERIAL: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let serial = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    // The routes read the node's Drive9 root; one test binary, one root, set once (tests run in
    // parallel, and a second `set_var` would move the root under a running one).
    static ROOT: std::sync::OnceLock<tempfile::TempDir> = std::sync::OnceLock::new();
    ROOT.get_or_init(|| {
        let dir = tempfile::tempdir().unwrap();
        std::env::set_var("VAM_DRIVE9_ROOT", dir.path());
        dir
    });
    let store = Arc::new(SqliteWorkflowStore::in_memory().unwrap());
    let vault = SecretsVault::for_tests(store.clone());
    let vmm_factory: VmmFactory = Arc::new(|_vm_id, _guest_cid| Box::new(MockVmm::new()));
    let (manager, _rx) = SessionManager::new(
        store.clone(),
        Arc::new(CidAllocator::default()),
        vmm_factory,
    );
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
    static NEXT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    let space = format!(
        "sp_pages_{}",
        NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
    );
    World {
        _serial: serial,
        space,
        app: api::router(state),
        store,
        layout: vam_orchestrator::manager::drive9_layout(),
    }
}

fn key(w: &World, user: &str, scopes: &[&str]) -> String {
    let _ = w.store.create_user_with_role(user, user, UserRole::Member);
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

async fn send(
    w: &World,
    method: &str,
    uri: &str,
    secret: &str,
) -> (StatusCode, Vec<u8>, axum::http::HeaderMap) {
    let resp = w
        .app
        .clone()
        .oneshot(
            Request::builder()
                .method(method)
                .uri(uri)
                .header("authorization", format!("Bearer {secret}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    let (status, headers) = (resp.status(), resp.headers().clone());
    let bytes = axum::body::to_bytes(resp.into_body(), usize::MAX)
        .await
        .unwrap();
    (status, bytes.to_vec(), headers)
}

fn publish(w: &World, owner: &str, png: &[u8]) -> String {
    let page = vam_page::CleanPage {
        format: 1,
        title: "Report".into(),
        lang: None,
        css: String::new(),
        body: "<h1>R</h1>".into(),
        assets: vec![vam_page::Asset {
            path: "chart.png".into(),
            digest: vam_storage::sha256_hex(png),
            mime: "image/png".into(),
            bytes: png.len() as u64,
        }],
        fonts: vec![],
        actions: vec![],
        warnings: vec![],
    };
    let stored = store_page(
        &w.layout,
        &w.space,
        &page,
        &[("chart.png".into(), png.to_vec())],
    )
    .unwrap();
    w.store
        .publish_page_version(&NewVersion {
            owner_user_id: owner,
            space_id: &w.space,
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
            asset_count: 1,
            clean_report: "[]",
        })
        .unwrap()
        .page_id
}

#[tokio::test]
async fn a_key_without_runs_write_is_refused_on_every_page_route() {
    let w = world();
    let secret = key(&w, "alice", &["sessions:write"]);
    for (m, uri) in [
        ("GET", "/v1/pages"),
        ("GET", "/v1/pages/pg_x"),
        ("GET", "/v1/pages/pg_x/versions"),
        ("GET", "/v1/pages/pg_x/assets/a.png"),
        ("DELETE", "/v1/pages/pg_x"),
    ] {
        let (status, _, _) = send(&w, m, uri, &secret).await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{m} {uri}");
    }
}

#[tokio::test]
async fn assets_read_by_version_and_the_current_one_by_default() {
    let w = world();
    let alice = key(&w, "alice", MEMBER_SCOPES);
    let id = publish(&w, "alice", PNG1);
    // Version 2 of the same path, with a different picture.
    publish(&w, "alice", PNG2);
    let get = |uri: String| {
        let (w, alice) = (&w, alice.clone());
        async move { send(w, "GET", &uri, &alice).await }
    };
    let (s, body, h) = get(format!("/v1/pages/{id}/assets/chart.png")).await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(body, PNG2);
    assert_eq!(h["content-type"], "image/png");
    assert_eq!(h["cache-control"], "private, immutable");
    let (s, body, _) = get(format!("/v1/pages/{id}/assets/chart.png?version=1")).await;
    assert_eq!((s, body.as_slice()), (StatusCode::OK, PNG1));
    for uri in [
        format!("/v1/pages/{id}/assets/chart.png?version=9"),
        format!("/v1/pages/{id}/assets/other.png"),
    ] {
        assert_eq!(get(uri).await.0, StatusCode::NOT_FOUND);
    }
    assert_eq!(
        get(format!("/v1/pages/{id}?version=zero")).await.0,
        StatusCode::BAD_REQUEST
    );
    let (s, body, _) = get(format!("/v1/pages/{id}?version=1")).await;
    assert_eq!(s, StatusCode::OK);
    let v: serde_json::Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(v["version"]["version"], 1);
    assert_eq!(v["version"]["clean"]["title"], "Report");
    assert!(v["version"]["html"]
        .as_str()
        .unwrap()
        .contains("<h1>R</h1>"));
    assert_eq!(v["page"]["currentVersion"], 2);
}

#[tokio::test]
async fn another_member_reads_every_page_route_as_missing_and_delete_removes_it() {
    let w = world();
    let alice = key(&w, "alice", MEMBER_SCOPES);
    let bob = key(&w, "bob", MEMBER_SCOPES);
    let id = publish(&w, "alice", PNG1);
    for (m, uri) in [
        ("GET", format!("/v1/pages/{id}")),
        ("GET", format!("/v1/pages/{id}/versions")),
        ("GET", format!("/v1/pages/{id}/assets/chart.png")),
        ("DELETE", format!("/v1/pages/{id}")),
    ] {
        assert_eq!(
            send(&w, m, &uri, &bob).await.0,
            StatusCode::NOT_FOUND,
            "{m} {uri}"
        );
    }
    let (s, body, _) = send(&w, "GET", "/v1/pages", &bob).await;
    assert_eq!(s, StatusCode::OK);
    let v: serde_json::Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(v["pages"], serde_json::json!([]));
    assert_eq!(
        send(&w, "GET", "/v1/pages?kind=nope", &alice).await.0,
        StatusCode::BAD_REQUEST
    );
    assert_eq!(
        send(&w, "DELETE", &format!("/v1/pages/{id}"), &alice)
            .await
            .0,
        StatusCode::NO_CONTENT
    );
    assert_eq!(
        send(&w, "GET", &format!("/v1/pages/{id}"), &alice).await.0,
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        send(&w, "DELETE", &format!("/v1/pages/{id}"), &alice)
            .await
            .0,
        StatusCode::NOT_FOUND
    );
}

/// An app page row (the template routes read the row only).
fn publish_app(w: &World, owner: &str) -> String {
    let stored = vam_orchestrator::page_publish::store_files(
        &w.layout,
        &w.space,
        &[
            (
                "page.json".into(),
                br#"{"v":1,"format":"blocks/1","page":"page.blocks","handler":{"command":["python3","h.py"],"timeoutSecs":5},"actions":{"ping":{"input":{}}},"schema":{"type":"object"}}"#.to_vec(),
            ),
            (
                "page.blocks".into(),
                b"root = Page(\"Counter\", [Text(\"Hello\")])".to_vec(),
            ),
        ],
        2,
    )
    .unwrap();
    w.store
        .publish_page_version(&NewVersion {
            owner_user_id: owner,
            space_id: &w.space,
            path: "apps/a/page.json",
            kind: "app",
            title: "Counter",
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
            asset_count: 1,
            clean_report: "[]",
        })
        .unwrap()
        .page_id
}

async fn send_json(
    w: &World,
    method: &str,
    uri: &str,
    secret: &str,
    body: &str,
) -> (StatusCode, serde_json::Value) {
    let resp = w
        .app
        .clone()
        .oneshot(
            Request::builder()
                .method(method)
                .uri(uri)
                .header("authorization", format!("Bearer {secret}"))
                .header("content-type", "application/json")
                .body(Body::from(body.to_string()))
                .unwrap(),
        )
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

// AP-R39, AP-R41, AP-R42: mark, list and unmark a template.
#[tokio::test]
async fn template_delete_is_owner_or_admin_and_put_is_owner_only() {
    let w = world();
    let alice = key(&w, "alice", MEMBER_SCOPES);
    let bob = key(&w, "bob", MEMBER_SCOPES);
    let _ = w
        .store
        .create_user_with_role("root", "root", UserRole::OrgAdmin);
    let admin = key(&w, "root", vam_orchestrator::keys::ORG_ADMIN_SCOPES);
    let app = publish_app(&w, "alice");
    let card = publish(&w, "alice", PNG1);
    let uri = format!("/v1/pages/{app}/template");
    let org = r#"{"scope":"org"}"#;

    // Refusals: another member 403 owner_only, a card 422 not_an_app, a missing page 404.
    let (s, v) = send_json(&w, "PUT", &uri, &bob, org).await;
    assert_eq!(
        (s, v["errorCode"].as_str()),
        (StatusCode::FORBIDDEN, Some("owner_only"))
    );
    let (s, v) = send_json(
        &w,
        "PUT",
        &format!("/v1/pages/{card}/template"),
        &alice,
        org,
    )
    .await;
    assert_eq!(
        (s, v["errorCode"].as_str()),
        (StatusCode::UNPROCESSABLE_ENTITY, Some("not_an_app"))
    );
    assert_eq!(
        send_json(&w, "PUT", "/v1/pages/pg_none/template", &alice, org)
            .await
            .0,
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        send_json(&w, "PUT", &uri, &alice, r#"{"scope":"world"}"#)
            .await
            .0,
        StatusCode::BAD_REQUEST
    );

    // The owner marks it; the page and the list say so.
    let (s, v) = send_json(&w, "PUT", &uri, &alice, org).await;
    assert_eq!(
        (s, v["templateScope"].as_str()),
        (StatusCode::OK, Some("org"))
    );
    let (s, v) = send_json(&w, "GET", &format!("/v1/pages/{app}"), &alice, "").await;
    assert_eq!(
        (s, v["page"]["templateScope"].as_str()),
        (StatusCode::OK, Some("org"))
    );
    let (_, v) = send_json(&w, "GET", &format!("/v1/pages/{card}"), &alice, "").await;
    assert!(v["page"]["templateScope"].is_null());
    let (s, v) = send_json(&w, "GET", "/v1/page-templates", &bob, "").await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(v["templates"][0]["pageId"], app.as_str());
    assert_eq!(v["templates"][0]["title"], "Counter");
    assert_eq!(v["templates"].as_array().unwrap().len(), 1);

    // DELETE: a member who is not the owner reads a missing page; the owner and an admin clear it.
    assert_eq!(
        send_json(&w, "DELETE", &uri, &bob, "").await.0,
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        send_json(&w, "DELETE", &uri, &admin, "").await.0,
        StatusCode::NO_CONTENT
    );
    let (_, v) = send_json(&w, "GET", "/v1/page-templates", &bob, "").await;
    assert_eq!(v["templates"], serde_json::json!([]));
    send_json(&w, "PUT", &uri, &alice, org).await;
    assert_eq!(
        send_json(&w, "DELETE", &uri, &alice, "").await.0,
        StatusCode::NO_CONTENT
    );
    assert_eq!(
        send_json(&w, "DELETE", "/v1/pages/pg_none/template", &alice, "")
            .await
            .0,
        StatusCode::NOT_FOUND
    );
    let (_, v) = send_json(&w, "GET", &format!("/v1/pages/{app}"), &alice, "").await;
    assert!(v["page"]["templateScope"].is_null());
}
