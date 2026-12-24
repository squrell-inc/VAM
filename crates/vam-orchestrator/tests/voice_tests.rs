//! Voice HTTP: `GET` and `PUT /v1/node/voice`, `POST /v1/voice/transcribe`
//! (`spec/features/voice-input/1-hear-a-recording.md`). The provider is a stand-in on this machine.

use std::io::Write;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::body::{Body, Bytes};
use axum::extract::State;
use axum::http::{HeaderMap, Request, StatusCode};
use serde_json::{json, Value};
use tower::ServiceExt;
use vam_core::{CidAllocator, MockVmm};
use vam_inference::voice::VoiceTarget;
use vam_orchestrator::api::auth::ControlPlanePdp;
use vam_orchestrator::api::{self, AppState};
use vam_orchestrator::credentials::GrantInsert;
use vam_orchestrator::keys::{mint_api_key_secret, MEMBER_SCOPES, ORG_ADMIN_SCOPES};
use vam_orchestrator::manager::SessionManager;
use vam_orchestrator::secrets::{SecretKind, SecretsVault};
use vam_orchestrator::users::UserRole;
use vam_orchestrator::workflow::SqliteWorkflowStore;
use vam_orchestrator::VmmFactory;

const WORDS: &str = "the harbour lights at seven";
const ORG_KEY: &str = "sk-organization-key-0001";
const OWN_KEY: &str = "sk-adas-own-key-0002";
/// Samples that stand out in a log or a table, as bytes and as base64.
const SOUND_MARK: &[u8] = b"SOUND-MARK-SOUND-MARK-";

/// What the stand-in provider was sent, and how it answers.
#[derive(Clone)]
struct Provider {
    calls: Arc<Mutex<Vec<String>>>,
    status: u16,
    body: String,
    wait: Duration,
}

impl Provider {
    fn says(status: u16, body: impl Into<String>) -> Self {
        Self {
            calls: Arc::default(),
            status,
            body: body.into(),
            wait: Duration::ZERO,
        }
    }

    fn keys(&self) -> Vec<String> {
        self.calls.lock().unwrap().clone()
    }

    async fn start(&self) -> String {
        async fn answer(
            State(p): State<Provider>,
            headers: HeaderMap,
            _body: Bytes,
        ) -> (StatusCode, String) {
            let key = headers["authorization"].to_str().unwrap().to_string();
            p.calls.lock().unwrap().push(key);
            tokio::time::sleep(p.wait).await;
            (StatusCode::from_u16(p.status).unwrap(), p.body.clone())
        }
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let origin = format!("http://{}", listener.local_addr().unwrap());
        let app = axum::Router::new()
            .fallback(answer)
            .with_state(self.clone());
        tokio::spawn(async move { axum::serve(listener, app).await });
        origin
    }
}

struct World {
    state: AppState,
    app: axum::Router,
    db: std::path::PathBuf,
    admin: String,
    ada: String,
    _dir: tempfile::TempDir,
}

/// A server with an `openai` voice model `ears` at 6,000 micro-USD a minute, voice on, and the
/// organization's key.
async fn world(provider: &Provider) -> World {
    let w = bare_world();
    w.state.store.set_voice_target_for_tests(VoiceTarget {
        origin: Some(provider.start().await),
        ..Default::default()
    });
    w.state
        .vault
        .put_secret(
            "openai/api-key",
            ORG_KEY,
            SecretKind::Inference,
            &["api.openai.com".into()],
            None,
        )
        .unwrap();
    w.put_ears(true).await;
    let (status, body) = w.put_voice(&w.admin, true).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["ready"], true, "{body}");
    w
}

fn bare_world() -> World {
    let dir = tempfile::tempdir().unwrap();
    std::env::set_var("VAM_DRIVE9_ROOT", dir.path());
    let db = dir.path().join("vamd.db");
    let store = Arc::new(SqliteWorkflowStore::open(&db).unwrap());
    let admin = user_key(&store, "orla", UserRole::OrgAdmin, ORG_ADMIN_SCOPES);
    let ada = user_key(&store, "ada", UserRole::Member, MEMBER_SCOPES);
    let vmm_factory: VmmFactory = Arc::new(|_vm_id, _guest_cid| Box::new(MockVmm::new()));
    let (manager, _commands) = SessionManager::new(
        store.clone(),
        Arc::new(CidAllocator::default()),
        vmm_factory,
    );
    let state = AppState {
        vault: SecretsVault::for_tests(store.clone()),
        store,
        manager,
        pdp: Arc::new(ControlPlanePdp::new().unwrap()),
        listen_addr: "127.0.0.1:8080".to_string(),
        draining: Arc::new(AtomicBool::new(false)),
        ready: Arc::new(AtomicBool::new(true)),
        e2e_mock_scripts: false,
    };
    World {
        app: api::router(state.clone()),
        state,
        db,
        admin,
        ada,
        _dir: dir,
    }
}

fn user_key(store: &SqliteWorkflowStore, user: &str, role: UserRole, scopes: &[&str]) -> String {
    let _ = store.create_user_with_role(user, user, role);
    let secret = mint_api_key_secret();
    let scopes: Vec<String> = scopes.iter().map(|s| s.to_string()).collect();
    store
        .create_api_key_owned(
            &format!("key-{user}-{}", scopes.len()),
            user,
            &secret,
            &format!("User::\"{user}\""),
            &scopes,
            user,
        )
        .unwrap();
    secret
}

struct Answer {
    status: StatusCode,
    retry_after: Option<u64>,
    body: Value,
}

impl World {
    async fn send(&self, method: &str, uri: &str, key: &str, body: impl Into<Body>) -> Answer {
        let request = Request::builder()
            .method(method)
            .uri(uri)
            .header("authorization", format!("Bearer {key}"))
            .header("Idempotency-Key", uuid())
            .body(body.into())
            .unwrap();
        let response = self.app.clone().oneshot(request).await.unwrap();
        let status = response.status();
        let retry_after = response
            .headers()
            .get("retry-after")
            .map(|v| v.to_str().unwrap().parse().unwrap());
        let bytes = axum::body::to_bytes(response.into_body(), usize::MAX)
            .await
            .unwrap();
        let body = serde_json::from_slice(&bytes)
            .unwrap_or_else(|_| Value::String(String::from_utf8_lossy(&bytes).into_owned()));
        Answer {
            status,
            retry_after,
            body,
        }
    }

    async fn hear(&self, key: &str, recording: Vec<u8>) -> Answer {
        self.send("POST", "/v1/voice/transcribe", key, recording)
            .await
    }

    async fn put_ears(&self, enabled: bool) {
        let record = json!({
            "provider": "openai", "modelName": "whisper-9", "displayName": "Ears",
            "inputModalities": ["audio"], "outputModalities": ["text"],
            "unitPrices": [{"unit": "audio_minute", "micro": 6000}], "enabled": enabled,
        });
        let put = self
            .send(
                "PUT",
                "/v1/node/models/ears",
                &self.admin,
                record.to_string(),
            )
            .await;
        assert!(put.status.is_success(), "{}: {}", put.status, put.body);
    }

    async fn put_voice(&self, key: &str, enabled: bool) -> (StatusCode, Value) {
        let setting = json!({"enabled": enabled, "hearModel": "ears", "hearAs": "recording"});
        let put = self
            .send("PUT", "/v1/node/voice", key, setting.to_string())
            .await;
        (put.status, put.body)
    }

    /// `(seconds, cost_micro, ok)` of each counted call, oldest first.
    fn rows(&self) -> Vec<(i64, i64, i64)> {
        let connection = rusqlite::Connection::open(&self.db).unwrap();
        let mut statement = connection
            .prepare("SELECT seconds, cost_micro, ok FROM voice_use ORDER BY id")
            .unwrap();
        let rows = statement
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
            .unwrap();
        rows.map(Result::unwrap).collect()
    }
}

fn uuid() -> String {
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    format!("voice-{}", NEXT.fetch_add(1, Ordering::Relaxed))
}

fn unix_now() -> i64 {
    let since = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH);
    since.unwrap().as_secs() as i64
}

/// A recording of `seconds`, filled with [`SOUND_MARK`].
fn recording(seconds: usize) -> Vec<u8> {
    let sound: Vec<u8> = SOUND_MARK
        .iter()
        .copied()
        .cycle()
        .take(seconds * 32_000)
        .collect();
    vam_inference::voice::wav::file(&sound)
}

fn heard(words: &str) -> Provider {
    Provider::says(200, json!({ "text": words }).to_string())
}

#[tokio::test]
async fn a_voice_change_is_audited() {
    use sha2::{Digest, Sha256};
    let w = bare_world();
    let ledger = Arc::new(vam_telemetry::PartitionedAuditLedger::new());
    w.state.store.set_audit_ledger(ledger.clone());
    w.put_ears(true).await;
    let (status, body) = w.put_voice(&w.ada, true).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    let (status, body) = w.put_voice(&w.admin, true).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let (status, body) = w.put_voice(&w.admin, false).await;
    assert_eq!(status, StatusCode::OK, "{body}");

    let key = vam_telemetry::tenant::TenantContext::partition_key(
        vam_telemetry::current_tenant_id().as_str(),
        "vam_audit_identity",
    );
    let events: Vec<_> = ledger
        .read_partition(&key)
        .into_iter()
        .filter(|r| r.event_type == "vam.v1.voice.put")
        .map(|r| (r.user_id.clone(), r.payload_digest.clone()))
        .collect();
    let expected = [json!(["enabled", "hearModel"]), json!(["enabled"])].map(|changed| {
        let payload = json!({ "action": "put", "changedFields": changed }).to_string();
        (
            Some("orla".to_string()),
            format!("{:x}", Sha256::digest(payload.as_bytes())),
        )
    });
    assert_eq!(events, expected);
}

#[tokio::test]
async fn a_run_grant_cannot_use_voice() {
    let provider = heard(WORDS);
    let w = world(&provider).await;
    let (_, token) = w
        .state
        .store
        .insert_grant_credential(&GrantInsert {
            name: "grant".into(),
            owner_user_id: "ada".into(),
            holder: "broker:vam.test".into(),
            target_kind: "space".into(),
            target_id: "sp_none".into(),
            constraints_json: "{}".into(),
            issued_via: "invoke".into(),
            source_run_id: None,
            tool_name: Some("echo.arm".into()),
            scopes: vec![
                "runs:write".into(),
                "node:read".into(),
                "users:admin".into(),
            ],
            expires_at: 4_000_000_000,
        })
        .unwrap();
    for (method, uri) in [
        ("GET", "/v1/node/voice"),
        ("PUT", "/v1/node/voice"),
        ("POST", "/v1/voice/transcribe"),
    ] {
        let answer = w.send(method, uri, &token, recording(1)).await;
        assert_eq!(answer.status, StatusCode::UNAUTHORIZED, "{method} {uri}");
    }
    assert!(provider.keys().is_empty());
}

#[tokio::test]
async fn checks_run_in_order_and_before_any_provider_call() {
    let provider = heard(WORDS);
    let w = world(&provider).await;
    let reader = user_key(
        &w.state.store,
        "ada",
        UserRole::Member,
        &["node:read", "runs:read"],
    );
    let too_big = vec![0; 10_000_001];
    let error = |a: &Answer| {
        (
            a.status.as_u16(),
            a.body["code"].as_str().unwrap_or_default().to_string(),
            a.body["errorCode"].as_str().unwrap_or_default().to_string(),
        )
    };
    let refused =
        |status: u16, code: &str, name: &str| (status, code.to_string(), name.to_string());

    // Everything is wrong at once; each step repairs the first thing and shows the next.
    w.put_ears(false).await;
    w.state.draining.store(true, Ordering::SeqCst);
    let a = w.hear(&reader, too_big.clone()).await;
    assert_eq!(a.status, StatusCode::SERVICE_UNAVAILABLE, "{}", a.body);
    w.state.draining.store(false, Ordering::SeqCst);
    let a = w.hear(&reader, too_big.clone()).await;
    assert_eq!(a.status, StatusCode::FORBIDDEN, "{}", a.body);
    let a = w.hear(&w.ada, too_big.clone()).await;
    assert_eq!(
        error(&a),
        refused(412, "FailedPrecondition", "voice_not_ready")
    );
    assert_eq!(a.body["message"], "The voice model 'ears' is turned off.");
    w.put_ears(true).await;

    // Rows that fill the minute, so the limits would refuse what follows.
    let record = w.state.store.effective_model("ears").unwrap().unwrap();
    let now = unix_now();
    for _ in 0..10 {
        w.state
            .store
            .begin_hearing("ada", &record, 1, now, [None; 2])
            .unwrap();
    }
    let too_long = refused(413, "ResourceExhausted", "recording_too_long");
    let a = w.hear(&w.ada, too_big).await;
    assert_eq!(error(&a), too_long);
    let a = w.hear(&w.ada, b"not a recording".to_vec()).await;
    assert_eq!(error(&a), refused(400, "InvalidArgument", "bad_recording"));
    let a = w.hear(&w.ada, recording(0)).await;
    assert_eq!(
        error(&a),
        refused(400, "InvalidArgument", "empty_recording")
    );
    let a = w.hear(&w.ada, recording(301)).await;
    assert_eq!(error(&a), too_long);
    assert_eq!(a.body["retryable"], false);
    let a = w.hear(&w.ada, recording(300)).await;
    assert_eq!(
        error(&a),
        refused(429, "ResourceExhausted", "voice_minute_limit")
    );
    assert_eq!(a.body["retryable"], true);
    assert!((1..=60).contains(&a.retry_after.unwrap()));

    assert!(provider.keys().is_empty());
    assert_eq!(w.rows().len(), 10);
}

#[tokio::test]
async fn the_day_limit_is_a_429_even_with_the_rate_limit_off() {
    // What `vamd` does with `VAMD_RATE_LIMIT=off`. It holds for every test of this file.
    api::rate_limit::install(api::rate_limit::RateLimitConfig {
        enabled: false,
        ..Default::default()
    });
    assert!(!api::rate_limit::current().enabled);
    let provider = heard(WORDS);
    let w = world(&provider).await;
    let record = w.state.store.effective_model("ears").unwrap().unwrap();
    // Earlier today, or a minute ago in the first minute of a day, when the day has just begun.
    let now = unix_now();
    let start_of_day = now - now % 86_400;
    let earlier = (now - 61).max(start_of_day);
    w.state
        .store
        .begin_hearing("ada", &record, 3_598, earlier, [None; 2])
        .unwrap();
    let a = w.hear(&w.ada, recording(3)).await;
    assert_eq!(a.status, StatusCode::TOO_MANY_REQUESTS, "{}", a.body);
    assert_eq!(a.body["errorCode"], "voice_day_limit");
    assert_eq!(
        a.body["message"],
        "This recording is longer than the 2 seconds you have left today."
    );
    let left = (start_of_day + 86_400 - now) as u64;
    assert!(a.retry_after.unwrap().abs_diff(left) <= 5);
    let a = w.hear(&w.ada, recording(2)).await;
    assert_eq!(a.status, StatusCode::OK, "{}", a.body);
    let a = w.hear(&w.ada, recording(1)).await;
    assert_eq!(
        a.body["message"],
        "You have used your 60 minutes of voice for today."
    );
    assert_eq!(provider.keys().len(), 1);
}

#[tokio::test]
async fn the_callers_key_comes_before_the_organizations() {
    let provider = heard(WORDS);
    let w = world(&provider).await;
    let a = w.hear(&w.ada, recording(1)).await;
    assert_eq!(a.status, StatusCode::OK, "{}", a.body);
    assert_eq!(a.body, json!({ "text": WORDS, "seconds": 1 }));
    w.state
        .vault
        .put_secret_with_owner(
            "openai/api-key",
            OWN_KEY,
            SecretKind::Inference,
            &["api.openai.com".into()],
            None,
            "ada",
        )
        .unwrap();
    let a = w.hear(&w.ada, recording(1)).await;
    assert_eq!(a.status, StatusCode::OK, "{}", a.body);
    let a = w.hear(&w.admin, recording(1)).await;
    assert_eq!(a.status, StatusCode::OK, "{}", a.body);
    assert_eq!(
        provider.keys(),
        [ORG_KEY, OWN_KEY, ORG_KEY].map(|k| format!("Bearer {k}"))
    );
}

#[tokio::test]
async fn silence_is_an_empty_text_and_still_counted() {
    let w = world(&heard("  \n")).await;
    let a = w.hear(&w.ada, recording(2)).await;
    assert_eq!(a.status, StatusCode::OK, "{}", a.body);
    assert_eq!(a.body, json!({ "text": "", "seconds": 2 }));
    assert_eq!(w.rows(), [(2, 200, 1)]);
}

#[tokio::test]
async fn a_slow_provider_is_a_504_that_no_client_repeats() {
    let mut provider = heard(WORDS);
    provider.wait = Duration::from_secs(5);
    let w = world(&provider).await;
    let mut target = w.state.store.voice_target();
    target.time_limit = Duration::from_millis(300);
    w.state.store.set_voice_target_for_tests(target);
    let a = w.hear(&w.ada, recording(1)).await;
    assert_eq!(a.status, StatusCode::GATEWAY_TIMEOUT, "{}", a.body);
    assert_eq!(
        a.body,
        json!({
            "code": "DeadlineExceeded", "errorCode": "voice_too_slow", "retryable": false,
            "message": "openai took too long.",
        })
    );
    assert_eq!(provider.keys().len(), 1);
    // It may have been paid for, so the second stays counted.
    assert_eq!(w.rows(), [(1, 0, 0)]);
}

#[tokio::test]
async fn a_call_that_can_not_be_counted_is_not_made() {
    let provider = heard(WORDS);
    let w = world(&provider).await;
    let connection = rusqlite::Connection::open(&w.db).unwrap();
    connection
        .execute_batch(
            "CREATE TRIGGER no_room BEFORE INSERT ON voice_use
             BEGIN SELECT RAISE(FAIL, 'full'); END;",
        )
        .unwrap();
    let a = w.hear(&w.ada, recording(1)).await;
    assert_eq!(a.status, StatusCode::SERVICE_UNAVAILABLE, "{}", a.body);
    assert!(provider.keys().is_empty());

    // The count of an answered call that can't be saved does not cost the caller the words.
    connection
        .execute_batch(
            "DROP TRIGGER no_room;
             CREATE TRIGGER no_end BEFORE UPDATE ON voice_use
             BEGIN SELECT RAISE(FAIL, 'full'); END;",
        )
        .unwrap();
    let a = w.hear(&w.ada, recording(1)).await;
    assert_eq!(a.status, StatusCode::OK, "{}", a.body);
    assert_eq!(a.body["text"], WORDS);
}

#[tokio::test]
async fn a_call_is_counted_when_the_caller_leaves() {
    let mut provider = heard(WORDS);
    provider.wait = Duration::from_millis(500);
    let w = world(&provider).await;
    {
        let call = w.hear(&w.ada, recording(1));
        tokio::pin!(call);
        // Leaves as soon as the provider has the recording.
        while provider.keys().is_empty() {
            tokio::select! {
                _ = &mut call => panic!("answered before the caller left"),
                _ = tokio::time::sleep(Duration::from_millis(5)) => {}
            }
        }
    }
    assert_eq!(w.rows(), [(1, 0, 0)]);
    for _ in 0..200 {
        if w.rows() == [(1, 100, 1)] {
            return;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!("not counted: {:?}", w.rows());
}

#[derive(Clone, Default)]
struct Capture(Arc<Mutex<Vec<u8>>>);

impl Write for Capture {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(bytes);
        Ok(bytes.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

impl<'a> tracing_subscriber::fmt::MakeWriter<'a> for Capture {
    type Writer = Capture;
    fn make_writer(&'a self) -> Capture {
        self.clone()
    }
}

/// Every value of every table, as bytes.
fn all_tables(db: &std::path::Path) -> Vec<u8> {
    let connection = rusqlite::Connection::open(db).unwrap();
    let mut names = connection
        .prepare("SELECT name FROM sqlite_master WHERE type = 'table'")
        .unwrap();
    let names: Vec<String> = names
        .query_map([], |r| r.get(0))
        .unwrap()
        .map(Result::unwrap)
        .collect();
    assert!(names.contains(&"voice_use".to_string()), "{names:?}");
    let mut all = Vec::new();
    for name in names {
        let mut statement = connection
            .prepare(&format!("SELECT * FROM \"{name}\""))
            .unwrap();
        let columns = statement.column_count();
        let mut rows = statement.query([]).unwrap();
        while let Some(row) = rows.next().unwrap() {
            for column in 0..columns {
                use rusqlite::types::ValueRef;
                match row.get_ref(column).unwrap() {
                    ValueRef::Text(bytes) | ValueRef::Blob(bytes) => all.extend_from_slice(bytes),
                    other => all.extend_from_slice(format!("{other:?}").as_bytes()),
                }
                all.push(b'\n');
            }
        }
    }
    all
}

#[tokio::test]
async fn the_sound_words_and_key_are_in_no_log_and_no_table() {
    use base64::Engine as _;
    let log = Capture::default();
    let subscriber = tracing_subscriber::fmt()
        .with_max_level(tracing::Level::TRACE)
        .with_ansi(false)
        .with_writer(log.clone())
        .finish();
    // This test runs on one thread, so the spawned call is captured too.
    let _guard = tracing::subscriber::set_default(subscriber);

    let w = world(&heard(WORDS)).await;
    let a = w.hear(&w.ada, recording(1)).await;
    assert_eq!(a.body["text"], WORDS, "{}", a.body);
    let failing = Provider::says(500, format!("PROVIDER-MARK {WORDS}"));
    w.state.store.set_voice_target_for_tests(VoiceTarget {
        origin: Some(failing.start().await),
        ..Default::default()
    });
    let a = w.hear(&w.ada, recording(1)).await;
    assert_eq!(a.status, StatusCode::BAD_GATEWAY, "{}", a.body);
    assert_eq!(
        a.body,
        json!({
            "code": "Unavailable", "errorCode": "voice_provider_failed", "retryable": false,
            "message": "openai could not turn the recording into text.",
        })
    );

    let log = log.0.lock().unwrap().clone();
    let text = String::from_utf8_lossy(&log);
    let failure = text
        .lines()
        .find(|l| l.contains("a voice call failed"))
        .unwrap_or_else(|| panic!("the failure is not logged: {text}"));
    for part in ["ears", "openai", "status=500"] {
        assert!(failure.contains(part), "{failure}");
    }
    let tables = all_tables(&w.db);
    // Three starts, because base64 of the mark depends on where it begins.
    let base64 = |skip: usize| {
        let encoded = base64::engine::general_purpose::STANDARD
            .encode(&[SOUND_MARK, SOUND_MARK].concat()[skip..]);
        encoded.as_bytes()[..24].to_vec()
    };
    let secrets = [
        SOUND_MARK.to_vec(),
        base64(0),
        base64(1),
        base64(2),
        WORDS.as_bytes().to_vec(),
        ORG_KEY.as_bytes().to_vec(),
        b"PROVIDER-MARK".to_vec(),
    ];
    for secret in &secrets {
        let shown = String::from_utf8_lossy(secret);
        for (place, bytes) in [("log", &log), ("tables", &tables)] {
            assert!(
                !bytes.windows(secret.len()).any(|w| w == &secret[..]),
                "{shown} is in the {place}"
            );
        }
    }

    // Both calls count; only the answered one is in the numbers.
    assert_eq!(w.rows(), [(1, 100, 1), (0, 0, 0)]);
    let voice = w.send("GET", "/v1/node/voice", &w.admin, "").await.body;
    assert_eq!(
        voice,
        json!({
            "enabled": true, "hearModel": "ears", "hearAs": "recording", "fixModel": "",
            "recordModel": "", "ready": true, "problem": "", "maxSeconds": 300,
            "last30Days": { "seconds": "1", "costMicro": "100" },
        })
    );
    let voice = w.send("GET", "/v1/node/voice", &w.ada, "").await.body;
    assert_eq!(voice.get("last30Days"), None, "{voice}");
}
