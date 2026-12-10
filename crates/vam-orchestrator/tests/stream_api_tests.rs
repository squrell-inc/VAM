//! `GET /v1/stream` over HTTP (task board TB4): auth, scope, App keys, headers, resume.

use std::sync::atomic::AtomicBool;
use std::sync::Arc;
use std::time::Duration;

use axum::body::Body;
use axum::http::{Request, StatusCode};
use http_body_util::BodyExt;
use tower::ServiceExt;
use vam_core::{CidAllocator, MockVmm};
use vam_orchestrator::api::auth::ControlPlanePdp;
use vam_orchestrator::api::{self, AppState};
use vam_orchestrator::keys::{mint_api_key_secret, MEMBER_SCOPES};
use vam_orchestrator::manager::SessionManager;
use vam_orchestrator::secrets::SecretsVault;
use vam_orchestrator::workflow::SqliteWorkflowStore;
use vam_orchestrator::VmmFactory;
use vam_spec::v1::ResourceId;

fn app_state(store: Arc<SqliteWorkflowStore>) -> AppState {
    if std::env::var("VAM_DRIVE9_ROOT").is_err() {
        std::env::set_var("VAM_DRIVE9_ROOT", "/tmp/vam-test-drive9");
    }
    let vault = SecretsVault::for_tests(store.clone());
    let vmm_factory: VmmFactory = Arc::new(|_vm_id, _guest_cid| Box::new(MockVmm::new()));
    let (manager, _cmd_rx) = SessionManager::new(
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

fn key(store: &SqliteWorkflowStore, id: &str, owner: &str, scopes: &[&str]) -> String {
    let secret = mint_api_key_secret();
    let scopes: Vec<String> = scopes.iter().map(|s| s.to_string()).collect();
    store
        .create_api_key_owned(id, id, &secret, &format!("User::\"{id}\""), &scopes, owner)
        .expect("key");
    secret
}

fn open(secret: Option<&str>, uri: &str, last: Option<&str>) -> Request<Body> {
    let mut req = Request::builder().method("GET").uri(uri);
    if let Some(s) = secret {
        req = req.header("authorization", format!("Bearer {s}"));
    }
    if let Some(l) = last {
        req = req.header("last-event-id", l);
    }
    req.body(Body::empty()).unwrap()
}

async fn text_of(resp: axum::response::Response) -> String {
    let bytes = axum::body::to_bytes(resp.into_body(), usize::MAX)
        .await
        .unwrap();
    String::from_utf8(bytes.to_vec()).unwrap()
}

/// Reads body chunks until `want` appears in what arrived, or fails after 3 s.
async fn read_until(body: &mut Body, want: &str) -> String {
    let mut got = String::new();
    let deadline = tokio::time::Instant::now() + Duration::from_secs(3);
    while !got.contains(want) {
        let left = deadline.saturating_duration_since(tokio::time::Instant::now());
        let frame = tokio::time::timeout(left, body.frame())
            .await
            .unwrap_or_else(|_| panic!("timed out waiting for {want:?}; got {got:?}"))
            .expect("stream ended")
            .expect("frame");
        if let Some(data) = frame.data_ref() {
            got.push_str(&String::from_utf8_lossy(data));
        }
    }
    got
}

struct World {
    store: Arc<SqliteWorkflowStore>,
    app: axum::Router,
    member: String,
}

fn world() -> World {
    let store = Arc::new(SqliteWorkflowStore::in_memory().unwrap());
    // The default user `local` is the owner of runs made with `create_run`.
    let member = key(&store, "member-key", "local", MEMBER_SCOPES);
    let app = api::router(app_state(store.clone()));
    World { store, app, member }
}

#[tokio::test]
async fn stream_needs_a_token_and_the_run_scope() {
    let w = world();
    let r = w
        .app
        .clone()
        .oneshot(open(None, "/v1/stream", None))
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::UNAUTHORIZED);
    let weak = key(&w.store, "weak-key", "local", &["notifications:read"]);
    let r = w
        .app
        .clone()
        .oneshot(open(Some(&weak), "/v1/stream", None))
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::FORBIDDEN);
    assert!(text_of(r).await.contains("runs:write"));
}

#[tokio::test]
async fn stream_refuses_app_keys() {
    let w = world();
    w.store.create_user("dev", "dev").unwrap();
    let app = w
        .store
        .create_shared_app_once(
            "dev",
            "a1",
            "billing",
            "urn:vam:agent:local.vam.dev/acme/a",
            "1.0.0",
        )
        .unwrap();
    let (_, secret) = w
        .store
        .create_app_key("dev", &app.app_id, "backend", None, None)
        .unwrap();
    let r = w
        .app
        .clone()
        .oneshot(open(Some(&secret), "/v1/stream", None))
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::FORBIDDEN);
    let body = text_of(r).await;
    assert!(body.contains("app_keys_not_supported"), "{body}");
}

#[tokio::test]
async fn stream_answers_event_stream_and_resumes_from_the_header() {
    let w = world();
    let run = "urn:vam:run:local.vam.dev/acme/stream-1";
    w.store.create_run(&ResourceId { urn: run.into() }).unwrap();
    w.store
        .append_outbox_event(run, "vam.v1.plan.snapshot", "{\"version\":1}")
        .unwrap();
    // `?after=` alone resumes; the header wins over it.
    let r = w
        .app
        .clone()
        .oneshot(open(Some(&w.member), "/v1/stream?after=0", None))
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::OK);
    assert_eq!(r.headers()["content-type"], "text/event-stream");
    assert_eq!(r.headers()["cache-control"], "no-cache");
    let mut body = r.into_body();
    let got = read_until(&mut body, "event: vam.v1.plan.snapshot").await;
    assert!(got.contains("event: vam.v1.run.created"), "{got}");
    assert!(got.contains(&format!("\"runId\":\"{run}\"")), "{got}");
    assert!(got.contains("\"payload\":{\"version\":1}"), "{got}");
    // A live event arrives on the open stream, with its sequence as the id.
    w.store
        .append_outbox_event(run, "vam.v1.plan.step", "{\"stepId\":\"1\"}")
        .unwrap();
    let live = read_until(&mut body, "event: vam.v1.plan.step").await;
    assert!(live.contains("id: "), "{live}");
    drop(body);

    // The header wins: `?after=` past the end would reset, the header 0 replays.
    let r = w
        .app
        .clone()
        .oneshot(open(
            Some(&w.member),
            "/v1/stream?after=99999999",
            Some("0"),
        ))
        .await
        .unwrap();
    let mut body = r.into_body();
    let got = read_until(&mut body, "event: vam.v1.plan.step").await;
    assert!(!got.contains("stream.reset"), "{got}");
    drop(body);

    // Without the header, a cursor past the end is one reset.
    let r = w
        .app
        .clone()
        .oneshot(open(Some(&w.member), "/v1/stream?after=99999999", None))
        .await
        .unwrap();
    let mut body = r.into_body();
    let got = read_until(&mut body, "event: stream.reset").await;
    assert!(got.contains("\"latest\":"), "{got}");
}

#[tokio::test]
async fn a_bad_cursor_is_a_400() {
    let w = world();
    for (uri, last) in [
        ("/v1/stream?after=abc", None),
        ("/v1/stream?after=-1", None),
        ("/v1/stream", Some("1 2")),
        ("/v1/stream", Some("")),
    ] {
        let r = w
            .app
            .clone()
            .oneshot(open(Some(&w.member), uri, last))
            .await
            .unwrap();
        assert_eq!(r.status(), StatusCode::BAD_REQUEST, "{uri} {last:?}");
    }
}
