//! BB-R10: a bench node connects to `https://bench-bridge.invalid/mcp` through the existing
//! connection routes, reaching the runner's loopback bridge, and a refresh with `approveDrift`
//! adopts the bridge's new tool list. Route shapes are used as they are.
#![cfg(feature = "bench-bridge")]

use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpListener;
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex};

use axum::body::Body;
use axum::http::{Request, StatusCode};
use serde_json::{json, Value};
use tower::ServiceExt;
use vam_core::{CidAllocator, MockVmm};
use vam_orchestrator::api::auth::ControlPlanePdp;
use vam_orchestrator::api::{self, AppState};
use vam_orchestrator::bench_bridge::{self, BENCH_URL};
use vam_orchestrator::keys::{mint_api_key_secret, MEMBER_SCOPES};
use vam_orchestrator::manager::SessionManager;
use vam_orchestrator::mcp_client::allowlist_from_connection_url;
use vam_orchestrator::secrets::{SecretScope, SecretsVault};
use vam_orchestrator::workflow::SqliteWorkflowStore;
use vam_orchestrator::{VmmFactory, LOCAL_USER_ID};

/// A loopback MCP server whose `tools/list` answer the test can change. Records each method.
fn spawn_bridge(tools: Arc<Mutex<Value>>) -> (String, Arc<Mutex<Vec<String>>>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}/mcp", listener.local_addr().unwrap());
    let seen = Arc::new(Mutex::new(Vec::new()));
    let seen_thread = seen.clone();
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else { return };
            let mut reader = BufReader::new(stream.try_clone().unwrap());
            let mut line = String::new();
            reader.read_line(&mut line).unwrap();
            let mut len = 0usize;
            loop {
                line.clear();
                reader.read_line(&mut line).unwrap();
                let l = line.trim_end();
                if l.is_empty() {
                    break;
                }
                if let Some((k, v)) = l.split_once(':') {
                    if k.eq_ignore_ascii_case("content-length") {
                        len = v.trim().parse().unwrap();
                    }
                }
            }
            let mut body = vec![0u8; len];
            reader.read_exact(&mut body).unwrap();
            let req: Value = serde_json::from_slice(&body).unwrap();
            let method = req["method"].as_str().unwrap_or_default().to_string();
            seen_thread.lock().unwrap().push(method.clone());
            let id = &req["id"];
            let result = match method.as_str() {
                "initialize" => Some(json!({
                    "protocolVersion": "2025-06-18",
                    "capabilities": {},
                    "serverInfo": { "name": "bench-bridge" }
                })),
                "tools/list" => Some(json!({ "tools": tools.lock().unwrap().clone() })),
                _ => None,
            };
            let out = match result {
                None => "HTTP/1.1 202 Accepted\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                    .to_string(),
                Some(result) => {
                    let body = json!({ "jsonrpc": "2.0", "id": id, "result": result }).to_string();
                    format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nMcp-Session-Id: bench-1\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    )
                }
            };
            let _ = stream.write_all(out.as_bytes());
        }
    });
    (url, seen)
}

fn tool(name: &str) -> Value {
    json!({ "name": name, "description": name, "inputSchema": { "type": "object" } })
}

fn app_state(store: Arc<SqliteWorkflowStore>, vault: Arc<SecretsVault>) -> AppState {
    if std::env::var("VAM_DRIVE9_ROOT").is_err() {
        std::env::set_var("VAM_DRIVE9_ROOT", "/tmp/vam-test-drive9");
    }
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

fn mint_member_key(store: &SqliteWorkflowStore) -> String {
    let secret = mint_api_key_secret();
    let scopes: Vec<String> = MEMBER_SCOPES.iter().map(|s| (*s).to_string()).collect();
    store
        .create_api_key_owned(
            "bench-member-key",
            LOCAL_USER_ID,
            &secret,
            &format!("User::\"{LOCAL_USER_ID}\""),
            &scopes,
            LOCAL_USER_ID,
        )
        .expect("mint member key");
    secret
}

async fn call(
    app: &axum::Router,
    method: &str,
    uri: &str,
    key: &str,
    idem: &str,
    body: Value,
) -> (StatusCode, Value) {
    let request = Request::builder()
        .method(method)
        .uri(uri)
        .header("authorization", format!("Bearer {key}"))
        .header("idempotency-key", idem)
        .header("content-type", "application/json")
        .body(Body::from(body.to_string()))
        .unwrap();
    let response = app.clone().oneshot(request).await.expect("response");
    let status = response.status();
    let bytes = axum::body::to_bytes(response.into_body(), usize::MAX)
        .await
        .unwrap();
    let text = String::from_utf8(bytes.to_vec()).unwrap();
    (
        status,
        serde_json::from_str(&text).unwrap_or_else(|_| json!({ "raw": text })),
    )
}

fn tool_names(store: &SqliteWorkflowStore) -> Vec<String> {
    let conn = store
        .get_mcp_connection(SecretScope::User, LOCAL_USER_ID, "bench")
        .expect("stored connection");
    assert_eq!(conn.url, BENCH_URL);
    assert_eq!(
        allowlist_from_connection_url(&conn.url).unwrap(),
        vec!["bench-bridge.invalid".to_string()]
    );
    conn.tools.into_iter().map(|t| t.name).collect()
}

#[tokio::test(flavor = "multi_thread")]
async fn a_bench_connection_lists_and_refreshes_loopback_tools() {
    let tools = Arc::new(Mutex::new(json!([tool("get_weather"), tool("get_time")])));
    let (loopback, seen) = spawn_bridge(tools.clone());
    bench_bridge::install(bench_bridge::parse(&loopback).expect("loopback url"));

    let store = Arc::new(SqliteWorkflowStore::in_memory().unwrap());
    let vault = SecretsVault::for_tests(store.clone());
    let key = mint_member_key(&store);
    let app = api::router(app_state(store.clone(), vault));

    // Connect with no auth, through the existing collection route.
    let (s, b) = call(
        &app,
        "PUT",
        "/v1/mcp/connections",
        &key,
        "bench-connect-1",
        json!({ "connectionId": "bench", "url": BENCH_URL }),
    )
    .await;
    assert_eq!(s, StatusCode::OK, "{b}");
    assert_eq!(tool_names(&store), ["get_weather", "get_time"]);
    assert!(seen.lock().unwrap().iter().any(|m| m == "tools/list"));

    // The bridge moves to the next test case: a refresh with approveDrift adopts the new list.
    *tools.lock().unwrap() = json!([tool("book_flight")]);
    let (s, b) = call(
        &app,
        "POST",
        "/v1/mcp/connections/bench/refresh",
        &key,
        "bench-refresh-1",
        json!({ "approveDrift": true }),
    )
    .await;
    assert_eq!(s, StatusCode::OK, "{b}");
    assert_eq!(tool_names(&store), ["book_flight"]);
}
