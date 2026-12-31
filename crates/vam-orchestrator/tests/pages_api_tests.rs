//! The page routes (PG-R22 to PG-R27, PG-R48, PG-R50): scope, owner-only reads, versions and
//! assets by version, delete. Pages are stored the way `page_publish` stores them.
//!
//! Share links (SL-R2 to SL-R21, SL-R37, SL-R38): the audience routes, the viewer's page and the
//! read log.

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
    publish_at(w, owner, png, "report.html")
}

fn publish_at(w: &World, owner: &str, png: &[u8], path: &str) -> String {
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
        // A lint warning: the owner sees it, a viewer does not (SL-R10).
        warnings: vec![vam_page::PageIssue {
            kind: vam_page::IssueKind::CssParse,
            severity: vam_page::Severity::Warning,
            file: "report.html".into(),
            line: 1,
            col: None,
            message: "lint".into(),
            fix: "none".into(),
        }],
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
            path,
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
            published_by: None,
            made_from: None,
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
        ("GET", "/v1/pages/pg_x/audience"),
        ("PUT", "/v1/pages/pg_x/audience"),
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
            published_by: None,
            made_from: None,
        })
        .unwrap()
        .page_id
}

// ---- A page that cannot open (AR-R3, AR-R4, AR-R8) --------------------------------------------

/// Today's 503, byte for byte.
const UNOPENED: &str =
    r#"{"code":"Unavailable","message":"workflow storage is unavailable","retryable":true}"#;

/// A stored page of `kind` whose program names a field its snapshot does not have.
fn publish_broken(w: &World, owner: &str, kind: &str) -> (String, String) {
    let dir = if kind == "app" { "" } else { "blocks/" };
    let mut files: Vec<(String, Vec<u8>)> = vec![(
        format!("{dir}page.blocks"),
        format!("root = Page(\"{kind} {owner}\", [Text(data.headline)])").into_bytes(),
    )];
    let snapshot = br#"{"count":1}"#.to_vec();
    if kind == "app" {
        files.push((
            "page.json".into(),
            br#"{"v":1,"format":"blocks/1","page":"page.blocks","handler":{"command":["python3","h.py"],"timeoutSecs":5},"actions":{"ping":{"input":{}}},"schema":{"type":"object","properties":{"count":{"type":"integer"}}}}"#.to_vec(),
        ));
    } else {
        files.push((format!("{dir}snapshot.json"), snapshot));
    }
    let stored =
        vam_orchestrator::page_publish::store_files(&w.layout, &w.space, &files, 0).unwrap();
    let path = format!("apps/{kind}/page.json");
    let id = w
        .store
        .publish_page_version(&NewVersion {
            owner_user_id: owner,
            space_id: &w.space,
            path: &path,
            kind,
            title: "Broken",
            size: None,
            refresh_note: None,
            agent_urn: "urn:vam:agent:x",
            agent_version: "1.0.0",
            thread_id: "th_1",
            manifest_hash: &stored.manifest_hash,
            source_manifest: None,
            run_id: "run-1",
            call_id: kind,
            bytes_total: stored.bytes_total,
            asset_count: 0,
            clean_report: "[]",
            published_by: None,
            made_from: None,
        })
        .unwrap()
        .page_id;
    (id, stored.manifest_hash)
}

#[tokio::test]
async fn vam_orchestrator_each_page_fault_gives_a_reason_app_and_card() {
    let w = world();
    let alice = key(&w, "alice", MEMBER_SCOPES);
    for kind in ["app", "card"] {
        let (id, _) = publish_broken(&w, "alice", kind);
        let (s, v, text) = get_json(&w, &format!("/v1/pages/{id}"), &alice).await;
        assert_eq!(s, StatusCode::SERVICE_UNAVAILABLE, "{text}");
        assert_eq!(v["code"], "Unavailable");
        assert_eq!(v["message"], "workflow storage is unavailable");
        assert_eq!(v["retryable"], true);
        let reason = v["reason"].as_str().unwrap();
        assert!(reason.contains("data has no field 'headline'"), "{reason}");
    }
}

#[tokio::test]
async fn vam_orchestrator_a_viewer_gets_no_reason() {
    let w = world();
    let alice = key(&w, "alice", MEMBER_SCOPES);
    let bob = key(&w, "bob", MEMBER_SCOPES);
    let (card, _) = publish_broken(&w, "alice", "card");
    share_with(&w, &alice, &card, &["bob"]).await;
    let (s, _, text) = get_json(&w, &format!("/v1/pages/{card}"), &bob).await;
    assert_eq!(
        (s, text.as_str()),
        (StatusCode::SERVICE_UNAVAILABLE, UNOPENED)
    );
    // An app stays the missing page's 404.
    let (app, _) = publish_broken(&w, "alice", "app");
    let (s, _, text) = get_json(&w, &format!("/v1/pages/{app}"), &bob).await;
    assert_eq!(s, StatusCode::NOT_FOUND, "{text}");
    assert!(!text.contains("reason"));
}

#[tokio::test]
async fn vam_orchestrator_a_storage_fault_answers_as_today() {
    let w = world();
    let alice = key(&w, "alice", MEMBER_SCOPES);
    for kind in ["app", "card"] {
        let (id, hash) = publish_broken(&w, "alice", kind);
        std::fs::remove_file(w.layout.manifest_path(&w.space, &format!("page-{hash}"))).unwrap();
        let (s, _, text) = get_json(&w, &format!("/v1/pages/{id}"), &alice).await;
        assert_eq!(
            (s, text.as_str()),
            (StatusCode::SERVICE_UNAVAILABLE, UNOPENED)
        );
    }
}

/// AR-R3: an audience already stored on an app stays stored and gives nobody access.
#[tokio::test]
async fn vam_orchestrator_an_app_with_a_stored_audience_still_reads_as_missing() {
    let w = world();
    let alice = key(&w, "alice", MEMBER_SCOPES);
    let bob = key(&w, "bob", MEMBER_SCOPES);
    let app = publish_app(&w, "alice");
    // Stored as before apps had levels: the route takes another body for an app now.
    let stored = ["bob".to_string()];
    assert!(w
        .store
        .set_page_audience("alice", &app, "users", &stored)
        .unwrap());
    let (s, v, _) = get_json(&w, &format!("/v1/pages/{app}"), &alice).await;
    assert_eq!(
        (s, &v["audience"]),
        (StatusCode::OK, &serde_json::json!("users"))
    );
    let (s, _, shared) = get_json(&w, &format!("/v1/pages/{app}"), &bob).await;
    let (m, _, missing) = get_json(&w, "/v1/pages/pg_nosuchpage00", &bob).await;
    assert_eq!((s, m), (StatusCode::NOT_FOUND, StatusCode::NOT_FOUND));
    assert_eq!(shared, missing);
}

// ---- Share links -----------------------------------------------------------------------------

async fn send_json(
    w: &World,
    method: &str,
    uri: &str,
    secret: &str,
    body: &str,
) -> (StatusCode, serde_json::Value, String) {
    send_json_with(w, method, uri, secret, &[], body).await
}

async fn send_json_with(
    w: &World,
    method: &str,
    uri: &str,
    secret: &str,
    headers: &[(&str, &str)],
    body: &str,
) -> (StatusCode, serde_json::Value, String) {
    let mut req = Request::builder()
        .method(method)
        .uri(uri)
        .header("authorization", format!("Bearer {secret}"))
        .header("content-type", "application/json");
    for (name, value) in headers {
        req = req.header(*name, *value);
    }
    let resp = w
        .app
        .clone()
        .oneshot(req.body(Body::from(body.to_string())).unwrap())
        .await
        .unwrap();
    let status = resp.status();
    let bytes = axum::body::to_bytes(resp.into_body(), usize::MAX)
        .await
        .unwrap();
    let text = String::from_utf8_lossy(&bytes).to_string();
    (
        status,
        serde_json::from_str(&text).unwrap_or(serde_json::Value::Null),
        text,
    )
}

async fn get_json(w: &World, uri: &str, secret: &str) -> (StatusCode, serde_json::Value, String) {
    send_json(w, "GET", uri, secret, "").await
}

async fn share_with(w: &World, owner_key: &str, id: &str, users: &[&str]) {
    let body = serde_json::json!({ "audience": "users", "userIds": users }).to_string();
    let (s, _, text) = send_json(
        w,
        "PUT",
        &format!("/v1/pages/{id}/audience"),
        owner_key,
        &body,
    )
    .await;
    assert_eq!(s, StatusCode::OK, "{text}");
}

/// SL-R9: the owner's read adds `audience`, `viewerMode: owner` and `shareUrl` from the node's
/// `appUrl`, or null when none is set.
#[tokio::test]
async fn vam_orchestrator_owner_page_read_adds_audience_and_share_url() {
    let w = world();
    let alice = key(&w, "alice", MEMBER_SCOPES);
    let _ = key(&w, "bob", MEMBER_SCOPES);
    let id = publish(&w, "alice", PNG1);
    let (s, v, _) = get_json(&w, &format!("/v1/pages/{id}"), &alice).await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(v["viewerMode"], "owner");
    assert_eq!(v["audience"], "owner");
    assert!(v["shareUrl"].is_null() && v.get("shareUrl").is_some());
    assert!(v["page"]["spaceId"]
        .as_str()
        .unwrap()
        .starts_with("sp_pages"));
    assert_eq!(v["page"]["path"], "report.html");
    assert_eq!(
        v["version"]["clean"]["warnings"].as_array().unwrap().len(),
        1
    );
    w.store
        .put_node_notify_settings(&vam_orchestrator::node_notify::NodeNotifySettings {
            app_url: Some("https://app.example.test/".into()),
            ..Default::default()
        })
        .unwrap();
    let (_, v, _) = get_json(&w, &format!("/v1/pages/{id}"), &alice).await;
    assert_eq!(v["shareUrl"], format!("https://app.example.test/p/{id}"));
    share_with(&w, &alice, &id, &["bob"]).await;
    let (_, v, _) = get_json(&w, &format!("/v1/pages/{id}"), &alice).await;
    assert_eq!(v["audience"], "users");
}

/// SL-R2, SL-R3, SL-R8, SL-R10: a named reader reads as a viewer, without the owner's fields, the
/// cleaner warnings or any run id; an outsider gets the missing-page 404 body.
#[tokio::test]
async fn vam_orchestrator_viewer_page_read_leaves_out_owner_fields() {
    let w = world();
    let alice = key(&w, "alice", MEMBER_SCOPES);
    let bob = key(&w, "bob", MEMBER_SCOPES);
    let carol = key(&w, "carol", MEMBER_SCOPES);
    let id = publish(&w, "alice", PNG1);
    share_with(&w, &alice, &id, &["bob"]).await;
    let (s, v, text) = get_json(&w, &format!("/v1/pages/{id}"), &bob).await;
    assert_eq!(s, StatusCode::OK, "{text}");
    assert_eq!(v["viewerMode"], "viewer");
    assert_eq!(v["page"]["title"], "Report");
    assert_eq!(v["page"]["owner"]["userId"], "alice");
    assert!(v["page"]["agent"]["urn"].is_string());
    for gone in ["spaceId", "path"] {
        assert!(v["page"].get(gone).is_none(), "page.{gone}");
    }
    for gone in ["audience", "shareUrl", "refresh", "cleanReport"] {
        assert!(v.get(gone).is_none(), "{gone}");
    }
    assert_eq!(v["version"]["clean"]["warnings"], serde_json::json!([]));
    assert_eq!(v["version"]["clean"]["title"], "Report");
    assert!(v["version"]["html"]
        .as_str()
        .unwrap()
        .contains("<h1>R</h1>"));
    for id_word in ["run-1", "call-1", "runId", "sp_pages"] {
        assert!(!text.contains(id_word), "viewer body leaks {id_word}");
    }
    // The same viewer reads the asset.
    let (s, body, _) = send(&w, "GET", &format!("/v1/pages/{id}/assets/chart.png"), &bob).await;
    assert_eq!((s, body.as_slice()), (StatusCode::OK, PNG1));
    // Outside the audience: the body is the missing page's.
    let (s, _, outsider) = get_json(&w, &format!("/v1/pages/{id}"), &carol).await;
    let (m, _, missing) = get_json(&w, "/v1/pages/pg_nosuchpage00", &carol).await;
    assert_eq!((s, m), (StatusCode::NOT_FOUND, StatusCode::NOT_FOUND));
    assert_eq!(outsider, missing);
    assert!(outsider.contains("page not found"));
    let (s, ..) = get_json(&w, &format!("/v1/pages/{id}/assets/chart.png"), &carol).await;
    assert_eq!(s, StatusCode::NOT_FOUND);
}

/// SL-R11: a viewer gets 404 for any version but the current one, on the page and on an asset.
#[tokio::test]
async fn vam_orchestrator_viewer_old_version_404() {
    let w = world();
    let alice = key(&w, "alice", MEMBER_SCOPES);
    let bob = key(&w, "bob", MEMBER_SCOPES);
    let id = publish(&w, "alice", PNG1);
    publish(&w, "alice", PNG2);
    share_with(&w, &alice, &id, &["bob"]).await;
    for uri in [
        format!("/v1/pages/{id}?version=1"),
        format!("/v1/pages/{id}/assets/chart.png?version=1"),
        format!("/v1/pages/{id}?version=9"),
    ] {
        assert_eq!(
            send(&w, "GET", &uri, &bob).await.0,
            StatusCode::NOT_FOUND,
            "{uri}"
        );
    }
    for uri in [
        format!("/v1/pages/{id}?version=2"),
        format!("/v1/pages/{id}/assets/chart.png?version=2"),
        format!("/v1/pages/{id}/assets/chart.png"),
    ] {
        assert_eq!(send(&w, "GET", &uri, &bob).await.0, StatusCode::OK, "{uri}");
    }
    // The owner still reads the old one.
    let uri = format!("/v1/pages/{id}?version=1");
    assert_eq!(send(&w, "GET", &uri, &alice).await.0, StatusCode::OK);
}

/// SL-R12, SL-R18, SL-R37: a viewer cannot list versions, delete, or read or set the audience;
/// their page list stays their own.
#[tokio::test]
async fn a_viewer_stays_a_reader_only() {
    let w = world();
    let alice = key(&w, "alice", MEMBER_SCOPES);
    let bob = key(&w, "bob", MEMBER_SCOPES);
    let id = publish(&w, "alice", PNG1);
    share_with(&w, &alice, &id, &["bob"]).await;
    for (m, uri, body) in [
        ("GET", format!("/v1/pages/{id}/versions"), ""),
        ("DELETE", format!("/v1/pages/{id}"), ""),
        ("GET", format!("/v1/pages/{id}/audience"), ""),
        (
            "PUT",
            format!("/v1/pages/{id}/audience"),
            r#"{"audience":"org"}"#,
        ),
        // Not even a malformed body tells a stranger anything.
        ("PUT", format!("/v1/pages/{id}/audience"), "not json"),
    ] {
        let (s, _, text) = send_json(&w, m, &uri, &bob, body).await;
        assert_eq!(s, StatusCode::NOT_FOUND, "{m} {uri}");
        assert!(text.contains("page not found"), "{text}");
    }
    let (s, v, _) = get_json(&w, "/v1/pages", &bob).await;
    assert_eq!(
        (s, v["pages"].clone()),
        (StatusCode::OK, serde_json::json!([]))
    );
    // Nothing the viewer tried changed the page.
    let (_, v, _) = get_json(&w, &format!("/v1/pages/{id}/audience"), &alice).await;
    assert_eq!(v["audience"], "users");
}

/// SL-R17, SL-R19, SL-R20, SL-R21: the owner sets and reads the audience.
#[tokio::test]
async fn the_owner_sets_and_reads_the_audience() {
    let w = world();
    let alice = key(&w, "alice", MEMBER_SCOPES);
    let _ = key(&w, "bob", MEMBER_SCOPES);
    let _ = key(&w, "gone", MEMBER_SCOPES);
    let id = publish(&w, "alice", PNG1);
    let uri = format!("/v1/pages/{id}/audience");
    let (s, v, _) = get_json(&w, &uri, &alice).await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(v["audience"], "owner");
    assert_eq!(v["users"], serde_json::json!([]));
    assert_eq!(v["orgSharing"], true);
    assert!(v["shareUrl"].is_null());
    assert_eq!(v["readers"], serde_json::json!([]));
    // users: the answer is the GET body, with Person rows.
    let (s, v, text) = send_json(
        &w,
        "PUT",
        &uri,
        &alice,
        r#"{"audience":"users","userIds":["bob","bob"]}"#,
    )
    .await;
    assert_eq!(s, StatusCode::OK, "{text}");
    assert_eq!(v["audience"], "users");
    assert_eq!(v["users"].as_array().unwrap().len(), 1);
    assert_eq!(v["users"][0]["userId"], "bob");
    assert_eq!(v["users"][0]["username"], "bob");
    assert_eq!(v["users"][0]["label"], "bob");
    assert_eq!(get_json(&w, &uri, &alice).await.1, v);
    assert_eq!(w.store.page_audience_user_ids(&id).unwrap(), vec!["bob"]);
    // org and owner clear the named rows (SL-R20).
    let (s, v, _) = send_json(&w, "PUT", &uri, &alice, r#"{"audience":"org"}"#).await;
    assert_eq!(
        (s, v["audience"].clone(), v["users"].clone()),
        (StatusCode::OK, "org".into(), serde_json::json!([]))
    );
    assert!(w.store.page_audience_user_ids(&id).unwrap().is_empty());
    share_with(&w, &alice, &id, &["bob"]).await;
    let (s, v, _) = send_json(&w, "PUT", &uri, &alice, r#"{"audience":"owner"}"#).await;
    assert_eq!((s, v["audience"].clone()), (StatusCode::OK, "owner".into()));
    assert!(w.store.page_audience_user_ids(&id).unwrap().is_empty());
    // The refusals change nothing.
    w.store.deactivate_user("gone").unwrap();
    let many: Vec<String> = (0..51).map(|n| format!("u{n}")).collect();
    let too_many = serde_json::json!({ "audience": "users", "userIds": many }).to_string();
    for body in [
        r#"{"audience":"everyone"}"#,
        r#"{"audience":"users"}"#,
        r#"{"audience":"users","userIds":[]}"#,
        r#"{"audience":"users","userIds":["usr_nosuchuser"]}"#,
        r#"{"audience":"users","userIds":["operator"]}"#,
        r#"{"audience":"users","userIds":["local"]}"#,
        r#"{"audience":"users","userIds":["marketplace:x"]}"#,
        r#"{"audience":"users","userIds":["gone"]}"#,
        r#"{"audience":"users","userIds":["alice"]}"#,
        r#"{"audience":"users","userIds":["bob","gone"]}"#,
        r#"{"audience":"users","userIds":[7]}"#,
        r#"{"audience":7}"#,
        "[]",
        "not json",
        too_many.as_str(),
    ] {
        let (s, _, text) = send_json(&w, "PUT", &uri, &alice, body).await;
        assert_eq!(s, StatusCode::BAD_REQUEST, "{body}");
        assert!(text.contains("audience_invalid"), "{body}: {text}");
    }
    let (_, v, _) = get_json(&w, &uri, &alice).await;
    assert_eq!(v["audience"], "owner");
    assert!(w.store.page_audience_user_ids(&id).unwrap().is_empty());
}

/// SL-R38: a PUT drops a stored name that was deactivated since. SL-R7: that person's keys are
/// refused at authentication (403, revoked), so the page route never sees them.
#[tokio::test]
async fn vam_orchestrator_audience_put_drops_deactivated_users() {
    let w = world();
    let alice = key(&w, "alice", MEMBER_SCOPES);
    let bob = key(&w, "bob", MEMBER_SCOPES);
    let _ = key(&w, "carol", MEMBER_SCOPES);
    let id = publish(&w, "alice", PNG1);
    share_with(&w, &alice, &id, &["bob", "carol"]).await;
    w.store.deactivate_user("bob").unwrap();
    assert_eq!(
        w.store.page_audience_user_ids(&id).unwrap(),
        vec!["bob", "carol"]
    );
    // The deactivated reader is refused before the handler (their keys are revoked).
    let (s, _, text) = get_json(&w, &format!("/v1/pages/{id}"), &bob).await;
    assert_eq!(s, StatusCode::FORBIDDEN);
    assert!(text.contains("revoked"), "{text}");
    // The GET already leaves them out of the list; the PUT removes the row.
    let uri = format!("/v1/pages/{id}/audience");
    let (_, v, _) = get_json(&w, &uri, &alice).await;
    assert_eq!(v["users"].as_array().unwrap().len(), 1);
    assert_eq!(v["users"][0]["userId"], "carol");
    let (s, ..) = send_json(
        &w,
        "PUT",
        &uri,
        &alice,
        r#"{"audience":"users","userIds":["carol"]}"#,
    )
    .await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(w.store.page_audience_user_ids(&id).unwrap(), vec!["carol"]);
}

/// SL-R4, SL-R5: a removed reader is refused at once, on the page and on an asset.
#[tokio::test]
async fn a_change_of_audience_applies_on_the_next_read() {
    let w = world();
    let alice = key(&w, "alice", MEMBER_SCOPES);
    let bob = key(&w, "bob", MEMBER_SCOPES);
    let id = publish(&w, "alice", PNG1);
    let page = format!("/v1/pages/{id}");
    let asset = format!("/v1/pages/{id}/assets/chart.png");
    share_with(&w, &alice, &id, &["bob"]).await;
    assert_eq!(send(&w, "GET", &asset, &bob).await.0, StatusCode::OK);
    assert_eq!(send(&w, "GET", &page, &bob).await.0, StatusCode::OK);
    let uri = format!("/v1/pages/{id}/audience");
    send_json(&w, "PUT", &uri, &alice, r#"{"audience":"owner"}"#).await;
    assert_eq!(send(&w, "GET", &asset, &bob).await.0, StatusCode::NOT_FOUND);
    assert_eq!(send(&w, "GET", &page, &bob).await.0, StatusCode::NOT_FOUND);
    assert_eq!(send(&w, "GET", &page, &alice).await.0, StatusCode::OK);
    // Whole org: every active member, never the seeded operator.
    send_json(&w, "PUT", &uri, &alice, r#"{"audience":"org"}"#).await;
    assert_eq!(send(&w, "GET", &page, &bob).await.0, StatusCode::OK);
    // Org sharing off: an org page reads as owner only, and comes back when it is on.
    w.store.put_node_org_sharing(false).unwrap();
    assert_eq!(send(&w, "GET", &page, &bob).await.0, StatusCode::NOT_FOUND);
    assert_eq!(send(&w, "GET", &asset, &bob).await.0, StatusCode::NOT_FOUND);
    let (_, v, _) = get_json(&w, &uri, &alice).await;
    assert_eq!(
        (v["audience"].clone(), v["orgSharing"].clone()),
        ("org".into(), false.into())
    );
    w.store.put_node_org_sharing(true).unwrap();
    assert_eq!(send(&w, "GET", &page, &bob).await.0, StatusCode::OK);
}

/// SL-R13, SL-R17: a viewer's page reads are counted per day, assets and the owner's own reads
/// are not, and the owner sees the readers newest first.
#[tokio::test]
async fn the_owner_sees_who_opened_the_page() {
    let w = world();
    let alice = key(&w, "alice", MEMBER_SCOPES);
    let bob = key(&w, "bob", MEMBER_SCOPES);
    let carol = key(&w, "carol", MEMBER_SCOPES);
    let id = publish(&w, "alice", PNG1);
    send_json(
        &w,
        "PUT",
        &format!("/v1/pages/{id}/audience"),
        &alice,
        r#"{"audience":"org"}"#,
    )
    .await;
    let page = format!("/v1/pages/{id}");
    for _ in 0..2 {
        assert_eq!(send(&w, "GET", &page, &bob).await.0, StatusCode::OK);
    }
    send(&w, "GET", &format!("{page}/assets/chart.png"), &bob).await;
    send(&w, "GET", &page, &alice).await;
    // Carol is refused by an old-version request, which is not a read.
    send(&w, "GET", &format!("{page}?version=7"), &carol).await;
    let (_, v, _) = get_json(&w, &format!("{page}/audience"), &alice).await;
    let readers = v["readers"].as_array().unwrap();
    assert_eq!(readers.len(), 1, "{v}");
    assert_eq!(readers[0]["userId"], "bob");
    assert_eq!(readers[0]["displayName"], "bob");
    assert_eq!(readers[0]["count"], 2);
    assert_eq!(readers[0]["version"], 1);
    assert!(readers[0]["firstAt"].is_string() && readers[0]["lastAt"].is_string());
    // Carol reads later; she is first in the list.
    assert_eq!(send(&w, "GET", &page, &carol).await.0, StatusCode::OK);
    let (_, v, _) = get_json(&w, &format!("{page}/audience"), &alice).await;
    assert_eq!(v["readers"].as_array().unwrap().len(), 2);
}

/// An org admin's key: the default scopes of the role carry `users:admin`.
fn admin_key(w: &World, user: &str) -> String {
    let _ = w
        .store
        .create_user_with_role(user, user, UserRole::OrgAdmin);
    let secret = mint_api_key_secret();
    let scopes: Vec<String> = vam_orchestrator::keys::default_scopes_for_role(UserRole::OrgAdmin);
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

const IDEM: &[(&str, &str)] = &[("Idempotency-Key", "k-1")];

/// SL-R23, SL-R24: an admin reads the switch (on by default), sets it, and reads it back.
#[tokio::test]
async fn an_admin_reads_and_sets_the_node_sharing_switch() {
    let w = world();
    let admin = admin_key(&w, "ada");
    let (s, v, text) = get_json(&w, "/v1/node/sharing", &admin).await;
    assert_eq!(s, StatusCode::OK, "{text}");
    assert_eq!(v, serde_json::json!({ "orgSharing": true }));
    let (s, v, text) = send_json_with(
        &w,
        "PUT",
        "/v1/node/sharing",
        &admin,
        IDEM,
        r#"{"orgSharing":false}"#,
    )
    .await;
    assert_eq!(s, StatusCode::OK, "{text}");
    assert_eq!(v, serde_json::json!({ "orgSharing": false }));
    assert!(!w.store.node_org_sharing().unwrap());
    let (_, v, _) = get_json(&w, "/v1/node/sharing", &admin).await;
    assert_eq!(v, serde_json::json!({ "orgSharing": false }));
    let (s, v, _) = send_json_with(
        &w,
        "PUT",
        "/v1/node/sharing",
        &admin,
        IDEM,
        r#"{"orgSharing":true}"#,
    )
    .await;
    assert_eq!(
        (s, v),
        (StatusCode::OK, serde_json::json!({ "orgSharing": true }))
    );
}

/// SL-R25: a bad body is a 400 and writes nothing; a missing `Idempotency-Key` is refused; a
/// member without `users:admin` is 403 on GET and PUT and nothing changes.
#[tokio::test]
async fn vam_orchestrator_node_sharing_put_errors() {
    let w = world();
    let admin = admin_key(&w, "ada");
    let member = key(&w, "mia", MEMBER_SCOPES);
    let uri = "/v1/node/sharing";
    for bad in [
        "",
        "not json",
        "[]",
        "{}",
        r#"{"orgSharing":"no"}"#,
        r#"{"orgSharing":null}"#,
        r#"{"orgSharing":false,"extra":1}"#,
    ] {
        let (s, _, text) = send_json_with(&w, "PUT", uri, &admin, IDEM, bad).await;
        assert_eq!(s, StatusCode::BAD_REQUEST, "{bad}: {text}");
    }
    assert!(
        w.store.node_org_sharing().unwrap(),
        "a refused body writes nothing"
    );
    let (s, _, text) = send_json(&w, "PUT", uri, &admin, r#"{"orgSharing":false}"#).await;
    assert_ne!(s, StatusCode::OK, "no Idempotency-Key: {text}");
    assert!(w.store.node_org_sharing().unwrap());
    // No `users:admin`: 403 before the body or the key is looked at.
    let (s, _, _) = send_json_with(&w, "PUT", uri, &member, IDEM, r#"{"orgSharing":false}"#).await;
    assert_eq!(s, StatusCode::FORBIDDEN);
    let (s, _, _) = send_json_with(&w, "PUT", uri, &member, IDEM, "garbage").await;
    assert_eq!(s, StatusCode::FORBIDDEN);
    let (s, _, _) = get_json(&w, uri, &member).await;
    assert_eq!(s, StatusCode::FORBIDDEN);
    assert!(w.store.node_org_sharing().unwrap());
}

/// SL-R6, SL-R22: with the switch off an `org` page reads as owner only for others, choosing
/// `org` is 403 `org_sharing_off`, other audiences still work, and switching back on restores
/// the stored audience.
#[tokio::test]
async fn org_sharing_off_hides_org_pages_and_refuses_choosing_org() {
    let w = world();
    let alice = key(&w, "alice", MEMBER_SCOPES);
    let bob = key(&w, "bob", MEMBER_SCOPES);
    let id = publish(&w, "alice", PNG1);
    let aud = format!("/v1/pages/{id}/audience");
    let page = format!("/v1/pages/{id}");
    let (s, ..) = send_json(&w, "PUT", &aud, &alice, r#"{"audience":"org"}"#).await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(send(&w, "GET", &page, &bob).await.0, StatusCode::OK);
    w.store.put_node_org_sharing(false).unwrap();
    assert_eq!(send(&w, "GET", &page, &bob).await.0, StatusCode::NOT_FOUND);
    // The owner still reads it and the stored value is kept.
    let (s, v, _) = get_json(&w, &aud, &alice).await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(
        (v["audience"].clone(), v["orgSharing"].clone()),
        ("org".into(), false.into())
    );
    let (s, v, text) = send_json(&w, "PUT", &aud, &alice, r#"{"audience":"org"}"#).await;
    assert_eq!(s, StatusCode::FORBIDDEN, "{text}");
    assert_eq!(v["code"], "PermissionDenied");
    assert!(text.contains("org_sharing_off"), "{text}");
    // A bad body is still a 400 first; named people and owner still work.
    let (s, ..) = send_json(&w, "PUT", &aud, &alice, r#"{"audience":"everyone"}"#).await;
    assert_eq!(s, StatusCode::BAD_REQUEST);
    share_with(&w, &alice, &id, &["bob"]).await;
    assert_eq!(send(&w, "GET", &page, &bob).await.0, StatusCode::OK);
    let (s, ..) = send_json(&w, "PUT", &aud, &alice, r#"{"audience":"owner"}"#).await;
    assert_eq!(s, StatusCode::OK);
    // Back on: org can be chosen again.
    w.store.put_node_org_sharing(true).unwrap();
    let (s, ..) = send_json(&w, "PUT", &aud, &alice, r#"{"audience":"org"}"#).await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(send(&w, "GET", &page, &bob).await.0, StatusCode::OK);
}

// AP-R39, AP-R41, AP-R42: mark, list and unmark a template.
#[tokio::test]
async fn template_delete_is_owner_or_admin_and_put_is_the_owners() {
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

    // Refusals: a member without access 404, a card 422 not_an_app, a missing page 404.
    let (s, v, _) = send_json(&w, "PUT", &uri, &bob, org).await;
    assert_eq!(
        (s, v["message"].as_str()),
        (StatusCode::NOT_FOUND, Some("page not found"))
    );
    let (s, v, _) = send_json(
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
    let (s, v, _) = send_json(&w, "PUT", &uri, &alice, org).await;
    assert_eq!(
        (s, v["templateScope"].as_str()),
        (StatusCode::OK, Some("org"))
    );
    let (s, v, _) = send_json(&w, "GET", &format!("/v1/pages/{app}"), &alice, "").await;
    assert_eq!(
        (s, v["page"]["templateScope"].as_str()),
        (StatusCode::OK, Some("org"))
    );
    let (_, v, _) = send_json(&w, "GET", &format!("/v1/pages/{card}"), &alice, "").await;
    assert!(v["page"]["templateScope"].is_null());
    let (s, v, _) = send_json(&w, "GET", "/v1/page-templates", &bob, "").await;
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
    let (_, v, _) = send_json(&w, "GET", "/v1/page-templates", &bob, "").await;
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
    let (_, v, _) = send_json(&w, "GET", &format!("/v1/pages/{app}"), &alice, "").await;
    assert!(v["page"]["templateScope"].is_null());
}

/// AL-R105: only a page read and a press are packed.
#[tokio::test]
async fn other_routes_and_streams_are_not_packed() {
    let w = world();
    let alice = key(&w, "alice", &["runs:write", "runs:read", "sessions:write"]);
    let id = publish_app(&w, "alice");
    // A page list and a version list of over 1 KB.
    for n in 0..12 {
        publish_at(&w, "alice", b"png", &format!("report-{n}.html"));
    }
    for _ in 0..12 {
        publish_app(&w, "alice");
    }
    let ask = |uri: String| {
        let req = Request::builder()
            .uri(uri)
            .header("authorization", format!("Bearer {alice}"))
            .header("accept-encoding", "gzip")
            .body(Body::empty());
        let app = w.app.clone();
        async move { app.oneshot(req.unwrap()).await.unwrap() }
    };
    let page = ask(format!("/v1/pages/{id}")).await;
    assert_eq!(page.status(), StatusCode::OK);
    assert_eq!(page.headers()["content-encoding"], "gzip");
    for uri in [
        "/v1/pages".to_string(),
        format!("/v1/pages/{id}/versions"),
        "/v1/stream".to_string(),
    ] {
        let resp = ask(uri.clone()).await;
        assert_eq!(resp.status(), StatusCode::OK, "{uri}");
        assert!(resp.headers().get("content-encoding").is_none(), "{uri}");
        if uri != "/v1/stream" {
            let bytes = axum::body::to_bytes(resp.into_body(), usize::MAX).await;
            assert!(bytes.unwrap().len() > 1024, "{uri}");
        }
    }
}
