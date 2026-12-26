//! `GET /v1/voice/live` (`spec/features/voice-input/4-hear-live.md`) on a real connection. The
//! provider is a stand-in on this machine.

use std::cell::RefCell;
use std::io::Write;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use bytes::Bytes;
use futures_util::{FutureExt, SinkExt, StreamExt};
use serde_json::{json, Value};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::mpsc;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::error::{ProtocolError, SubProtocolError};
use tokio_tungstenite::tungstenite::{Error as WsError, Message};
use tokio_tungstenite::WebSocketStream;
use tracing_subscriber::layer::SubscriberExt as _;
use tracing_subscriber::util::SubscriberInitExt as _;
use vam_core::{CidAllocator, MockVmm};
use vam_inference::voice::VoiceTarget;
use vam_orchestrator::api::auth::ControlPlanePdp;
use vam_orchestrator::api::{self, AppState};
use vam_orchestrator::credentials::GrantInsert;
use vam_orchestrator::keys::{mint_api_key_secret, MEMBER_SCOPES, ORG_ADMIN_SCOPES};
use vam_orchestrator::manager::SessionManager;
use vam_orchestrator::secrets::{SecretKind, SecretsVault};
use vam_orchestrator::users::UserRole;
use vam_orchestrator::voice_live::Clock;
use vam_orchestrator::workflow::SqliteWorkflowStore;
use vam_orchestrator::VmmFactory;

const KEY: &str = "vck-organization-key-0001";
const SOUND_MARK: &[u8] = b"SOUND-MARK-SOUND-MARK-";
/// How long a test waits for something that must happen.
const LONG: Duration = Duration::from_secs(10);

// ---- The stand-in for Vercel -------------------------------------------------------------------

#[derive(Clone)]
struct Provider {
    /// What it got on all connections, without the start message.
    got: Arc<Mutex<Vec<Message>>>,
    /// Connections that were opened, and that ended.
    opened: Arc<Mutex<u32>>,
    ended: Arc<Mutex<u32>>,
    /// Parts to send on the open connection; `close` closes it.
    parts: mpsc::UnboundedSender<String>,
    origin: String,
}

/// Opens after `opens_after`. With `refuses`, answers the opening with that status.
async fn provider(opens_after: Duration, refuses: Option<&'static str>) -> Provider {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let (parts, script) = mpsc::unbounded_channel::<String>();
    let provider = Provider {
        got: Arc::default(),
        opened: Arc::default(),
        ended: Arc::default(),
        parts,
        origin: format!("http://{}", listener.local_addr().unwrap()),
    };
    let me = provider.clone();
    tokio::spawn(async move {
        let script = Arc::new(tokio::sync::Mutex::new(script));
        while let Ok((socket, _)) = listener.accept().await {
            tokio::spawn(
                me.clone()
                    .serve(socket, opens_after, refuses, script.clone()),
            );
        }
    });
    provider
}

impl Provider {
    async fn serve(
        self,
        mut socket: TcpStream,
        opens_after: Duration,
        refuses: Option<&'static str>,
        script: Arc<tokio::sync::Mutex<mpsc::UnboundedReceiver<String>>>,
    ) {
        tokio::time::sleep(opens_after).await;
        let mut first = [0; 4];
        let _ = socket.peek(&mut first).await;
        // A recording is refused at once; live is on `GET`.
        let refuses = refuses.or((&first == b"POST").then_some("500 Oops"));
        if let Some(status) = refuses {
            let mut head = [0; 4096];
            let _ = socket.read(&mut head).await;
            let answer = format!("HTTP/1.1 {status}\r\ncontent-length: 13\r\n\r\nPROVIDER-MARK");
            let _ = socket.write_all(answer.as_bytes()).await;
            // Closing with unread sound would reset the connection before the answer is read.
            let _ = socket.shutdown().await;
            let _ = tokio::io::copy(&mut socket, &mut tokio::io::sink()).await;
            return;
        }
        *self.opened.lock().unwrap() += 1;
        let Ok(mut socket) = tokio_tungstenite::accept_async(socket).await else {
            *self.ended.lock().unwrap() += 1;
            return;
        };
        let mut script = script.lock().await;
        loop {
            tokio::select! {
                message = socket.next() => match message {
                    Some(Ok(Message::Text(text))) if text.contains(".start") => {}
                    Some(Ok(message)) if !message.is_close() => {
                        self.got.lock().unwrap().push(message);
                    }
                    _ => break,
                },
                part = script.recv() => match part.as_deref() {
                    Some("close") => { let _ = socket.close(None).await; }
                    Some(part) => { let _ = socket.send(Message::text(part)).await; }
                    None => break,
                },
            }
        }
        *self.ended.lock().unwrap() += 1;
    }

    fn says(&self, part: Value) {
        self.parts.send(part.to_string()).unwrap();
    }

    fn finishes(&self, text: &str) {
        self.says(json!({ "type": "finish", "text": text }));
    }

    fn sound(&self) -> Vec<Bytes> {
        let got = self.got.lock().unwrap();
        let sound = got.iter().filter(|m| m.is_binary());
        sound.map(|m| m.clone().into_data()).collect()
    }

    fn heard_the_end(&self) -> bool {
        let got = self.got.lock().unwrap();
        got.iter()
            .any(|m| m.to_text().is_ok_and(|t| t.contains("audio-done")))
    }

    fn ended(&self) -> u32 {
        *self.ended.lock().unwrap()
    }
}

async fn until(what: &str, holds: impl Fn() -> bool) {
    let start = Instant::now();
    while !holds() {
        assert!(start.elapsed() < LONG, "never: {what}");
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
}

// ---- The server --------------------------------------------------------------------------------

struct World {
    state: AppState,
    addr: std::net::SocketAddr,
    db: std::path::PathBuf,
    admin: String,
    ada: String,
    provider: Provider,
    _dir: tempfile::TempDir,
}

fn user_key(store: &SqliteWorkflowStore, user: &str, role: UserRole, scopes: &[&str]) -> String {
    let _ = store.create_user_with_role(user, user, role);
    let secret = mint_api_key_secret();
    let scopes: Vec<String> = scopes.iter().map(|s| s.to_string()).collect();
    let id = format!("key-{user}-{}", scopes.len());
    let principal = format!("User::\"{user}\"");
    store
        .create_api_key_owned(&id, user, &secret, &principal, &scopes, user)
        .unwrap();
    secret
}

async fn world() -> World {
    world_with(provider(Duration::ZERO, None).await, Clock::default()).await
}

/// Live is set: `ears` at Vercel hears, `tape` at OpenAI takes the recordings, and both cost 6,000
/// micro-USD a minute.
async fn world_with(provider: Provider, clock: Clock) -> World {
    let dir = tempfile::tempdir().unwrap();
    std::env::set_var("VAM_DRIVE9_ROOT", dir.path());
    let db = dir.path().join("vamd.db");
    let store = Arc::new(SqliteWorkflowStore::open(&db).unwrap());
    let admin = user_key(&store, "orla", UserRole::OrgAdmin, ORG_ADMIN_SCOPES);
    let ada = user_key(&store, "ada", UserRole::Member, MEMBER_SCOPES);
    store.set_voice_target_for_tests(VoiceTarget {
        origin: Some(provider.origin.clone()),
        ..Default::default()
    });
    store.live_calls.set_clock_for_tests(clock);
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
    for (name, host) in [
        ("vercel", "ai-gateway.vercel.sh"),
        ("openai", "api.openai.com"),
    ] {
        let hosts = [host.to_string()];
        state
            .vault
            .put_secret(
                &format!("{name}/api-key"),
                KEY,
                SecretKind::Inference,
                &hosts,
                None,
            )
            .unwrap();
    }
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(api::serve(state.clone(), listener));
    let w = World {
        state,
        addr,
        db,
        admin,
        ada,
        provider,
        _dir: dir,
    };
    for (id, provider) in [("ears", "vercel"), ("tape", "openai")] {
        let record = json!({
            "provider": provider, "modelName": format!("acme/{id}"), "displayName": id,
            "inputModalities": ["audio"], "outputModalities": ["text"],
            "unitPrices": [{"unit": "audio_minute", "micro": 6000}], "enabled": true,
        });
        let put = w
            .send("PUT", &format!("/v1/node/models/{id}"), &w.admin, &record)
            .await;
        assert!(put.0 < 300, "{put:?}");
    }
    w.set("live").await;
    w
}

type App = WebSocketStream<TcpStream>;

impl World {
    async fn send(&self, method: &str, path: &str, key: &str, body: &Value) -> (u16, String) {
        self.send_bytes(method, path, key, body.to_string().into_bytes())
            .await
    }

    async fn send_bytes(
        &self,
        method: &str,
        path: &str,
        key: &str,
        body: Vec<u8>,
    ) -> (u16, String) {
        static N: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let response = reqwest::Client::builder()
            .no_proxy()
            .build()
            .unwrap()
            .request(
                method.parse().unwrap(),
                format!("http://{}{path}", self.addr),
            )
            .bearer_auth(key)
            .header(
                "Idempotency-Key",
                format!("key-{}", N.fetch_add(1, Ordering::SeqCst)),
            )
            .body(body)
            .send()
            .await
            .unwrap();
        (response.status().as_u16(), response.text().await.unwrap())
    }

    async fn set(&self, hear_as: &str) {
        let setting = json!({
            "enabled": true, "hearModel": "ears", "hearAs": hear_as, "recordModel": "tape",
        });
        let put = self
            .send("PUT", "/v1/node/voice", &self.admin, &setting)
            .await;
        assert_eq!(put.0, 200, "{put:?}");
    }

    async fn open_with(
        &self,
        path: &str,
        headers: &[(&'static str, &str)],
    ) -> Result<(App, Vec<String>), (u16, String)> {
        let mut request = format!("ws://{}{path}", self.addr)
            .into_client_request()
            .unwrap();
        for (name, value) in headers {
            request.headers_mut().append(*name, value.parse().unwrap());
        }
        let socket = TcpStream::connect(self.addr).await.unwrap();
        match tokio_tungstenite::client_async(request, socket).await {
            Ok((app, response)) => {
                let head = response.headers().iter();
                let head = head.map(|(k, v)| format!("{k}: {}", v.to_str().unwrap()));
                Ok((app, head.collect()))
            }
            Err(WsError::Http(response)) => {
                let head = format!("{:?}", response.headers());
                let body = response.body().clone().unwrap_or_default();
                let body = String::from_utf8_lossy(&body).into_owned();
                Err((response.status().as_u16(), head + &body))
            }
            // The client's own complaint when it offered protocols and the answer names none.
            Err(WsError::Protocol(ProtocolError::SecWebSocketSubProtocolError(
                SubProtocolError::NoSubProtocol,
            ))) => Err((101, String::new())),
            Err(other) => panic!("{other}"),
        }
    }

    async fn open(&self, key: &str) -> App {
        let bearer = format!("Bearer {key}");
        let opened = self.open_with(LIVE, &[("authorization", &bearer)]).await;
        opened.unwrap().0
    }

    /// An open connection of Ada that got `ready`.
    async fn ready(&self) -> App {
        let mut app = self.open(&self.ada).await;
        let ready = json!({ "type": "ready", "maxSeconds": 300 });
        assert_eq!(told(&mut app).await, ready);
        app
    }

    /// `(seconds, cost, ok)` of every call.
    fn rows(&self) -> Vec<(i64, i64, i64)> {
        rusqlite::Connection::open(&self.db)
            .unwrap()
            .prepare("SELECT seconds, cost_micro, ok FROM voice_use ORDER BY id")
            .unwrap()
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
            .unwrap()
            .map(Result::unwrap)
            .collect()
    }
}

const LIVE: &str = "/v1/voice/live";

/// `seconds` of sound as one second a piece would be too large: pieces of half a second.
async fn speak(app: &mut App, half_seconds: usize) {
    for _ in 0..half_seconds {
        app.send(Message::binary(vec![1; 16_000])).await.unwrap();
    }
}

async fn stop(app: &mut App) {
    app.send(Message::text(r#"{"type":"stop"}"#)).await.unwrap();
}

/// The next message.
async fn told(app: &mut App) -> Value {
    loop {
        let message = tokio::time::timeout(LONG, app.next())
            .await
            .expect("no message");
        match message.expect("closed").expect("lost") {
            Message::Text(text) => return serde_json::from_str(&text).unwrap(),
            Message::Ping(_) | Message::Pong(_) => {}
            other => panic!("{other:?}"),
        }
    }
}

/// The next message that is not `text`, and then the close with its code.
async fn last(app: &mut App) -> (Value, u16) {
    let message = loop {
        let message = told(app).await;
        if message["type"] != "text" {
            break message;
        }
    };
    let closed = tokio::time::timeout(LONG, app.next())
        .await
        .expect("no close");
    match closed {
        Some(Ok(Message::Close(Some(frame)))) => (message, frame.code.into()),
        other => panic!("{other:?} after {message}"),
    }
}

fn error(code: &str, message: &str) -> (Value, u16) {
    let error = json!({ "type": "error", "code": code, "message": message });
    (error, 1011)
}

fn done(text: &str, seconds: i64) -> (Value, u16) {
    (
        json!({ "type": "done", "text": text, "seconds": seconds }),
        1000,
    )
}

// ---- Opening -----------------------------------------------------------------------------------

#[tokio::test]
async fn the_protocol_sign_in_works_on_the_live_path_only() {
    let w = world().await;
    let name = "sec-websocket-protocol";
    let ada = format!("vam-auth.{}", w.ada);
    let both = format!("vam-voice.v1, {ada}");
    let bearer = format!("Bearer {}", w.ada);
    let answer = |head: &[String]| -> Vec<String> {
        let named = head.iter().filter(|h| h.starts_with(name));
        named.cloned().collect()
    };
    let ours = vec![format!("{name}: vam-voice.v1")];

    // Signed in: by protocol, in any order, in two headers, in any case; or by the usual header.
    let upper = both.replace("vam-auth.", "Vam-Auth.");
    for headers in [
        vec![(name, both.as_str())],
        vec![(name, "vam-voice.v1"), (name, ada.as_str())],
        vec![(name, upper.as_str())],
        vec![("authorization", bearer.as_str()), (name, "vam-voice.v1")],
        // The header wins over any number of tokens, whatever they are.
        vec![
            ("authorization", bearer.as_str()),
            (name, "vam-auth.wrong, vam-voice.v1, vam-auth.other"),
        ],
    ] {
        let (mut app, head) = w.open_with(LIVE, &headers).await.unwrap();
        assert_eq!(answer(&head), ours, "{headers:?}");
        assert_eq!(told(&mut app).await["type"], "ready");
        stop(&mut app).await;
        assert_eq!(last(&mut app).await, done("", 0));
    }
    // With the header, protocols are optional and VAM names only its own.
    let usual = ("authorization", bearer.as_str());
    let (_app, head) = w.open_with(LIVE, &[usual]).await.unwrap();
    assert_eq!(answer(&head), Vec::<String>::new());
    let others = w
        .open_with(LIVE, &[usual, (name, "chat, vam-auth.x")])
        .await;
    assert_eq!(others.err().unwrap().0, 101);

    let twice = format!("{both}, {ada}");
    let wrong = "vam-voice.v1, vam-auth.wrong".to_string();
    let wrong_header = "Bearer wrong";
    let in_address = format!("{LIVE}?token={0}&access_token={0}", w.ada);
    for (path, headers, status) in [
        (LIVE, vec![], 401),
        (LIVE, vec![(name, "vam-voice.v1")], 401),
        (LIVE, vec![(name, twice.as_str())], 401),
        (LIVE, vec![(name, wrong.as_str())], 401),
        (LIVE, vec![(name, "vam-voice.v1, vam-auth.")], 401),
        (
            LIVE,
            vec![("authorization", wrong_header), (name, &both)],
            401,
        ),
        (LIVE, vec![(name, ada.as_str())], 400),
        // An unknown token without the protocol stays a 401, the first answer that holds.
        (LIVE, vec![(name, "vam-auth.wrong")], 401),
        (in_address.as_str(), vec![(name, "vam-voice.v1")], 401),
        ("/v1/me", vec![(name, both.as_str())], 401),
        ("/v1/stream", vec![(name, both.as_str())], 401),
        ("/v1/voice/live/", vec![(name, both.as_str())], 401),
    ] {
        let Err((got, answer)) = w.open_with(path, &headers).await else {
            panic!("opened: {path} {headers:?}");
        };
        assert_eq!(got, status, "{path} {headers:?} {answer}");
        assert!(!answer.contains(&w.ada), "{answer}");
    }
}

#[tokio::test]
async fn a_run_grant_and_a_plain_get_are_refused_before_the_connection() {
    let w = world().await;
    let (_, grant) = w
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
            scopes: vec!["runs:write".into()],
            expires_at: 4_000_000_000,
        })
        .unwrap();
    let app = (w.state.store)
        .create_shared_app_once(
            "ada",
            "a1",
            "billing",
            "urn:vam:agent:local.vam.dev/acme/a",
            "1.0.0",
        )
        .unwrap();
    let app_key = (w.state.store).create_app_key("ada", &app.app_id, "backend", None, None);
    let app_key = app_key.unwrap().1;
    let reader = user_key(&w.state.store, "rhea", UserRole::Member, &["node:read"]);
    let w = &w;
    let refused = |key: String| async move {
        let bearer = format!("Bearer {key}");
        let opened = w.open_with(LIVE, &[("authorization", &bearer)]).await;
        opened.err().map(|(status, _)| status)
    };
    let plain = |key: String| async move { w.send("GET", LIVE, &key, &json!(null)).await.0 };

    assert_eq!(refused(grant.clone()).await, Some(401));
    assert_eq!(plain(grant).await, 401);
    assert_eq!(refused(app_key.clone()).await, Some(403));
    assert_eq!(plain(app_key).await, 403);
    assert_eq!(plain(w.ada.clone()).await, 400);
    // Not a WebSocket comes before the scope, and before draining.
    assert_eq!(plain(reader.clone()).await, 400);
    assert_eq!(refused(reader.clone()).await, Some(403));
    w.state.draining.store(true, Ordering::SeqCst);
    assert_eq!(refused(w.ada.clone()).await, Some(503));
    assert_eq!(refused(reader).await, Some(503));
    assert_eq!(plain(w.ada.clone()).await, 400);
    assert_eq!(*w.provider.opened.lock().unwrap(), 0);
    assert!(w.rows().is_empty());
}

#[tokio::test]
async fn limits_are_messages_and_no_provider_is_called() {
    let w = world().await;
    // The day.
    let record = w.state.store.effective_model("tape").unwrap().unwrap();
    let start = (w.state.store).begin_hearing("ada", &record, 3_600, now(), [None; 2]);
    start.unwrap();
    let mut app = w.open(&w.ada).await;
    let (mut refused, code) = last(&mut app).await;
    let wait = refused["retryAfterSeconds"].take().as_i64().unwrap();
    assert!((1..=86_400).contains(&wait), "{wait}");
    let used_up = json!({
        "type": "error", "code": "voice_day_limit", "retryAfterSeconds": null,
        "message": "You have used your 60 minutes of voice for today.",
    });
    assert_eq!((refused, code), (used_up, 1011));
    assert_eq!(*w.provider.opened.lock().unwrap(), 0);
    forget_calls(&w);

    // 20 people speak; the 21st is told so, and may when one has left.
    let mut speaking = Vec::new();
    for n in 0..20 {
        let key = user_key(
            &w.state.store,
            &format!("p{n}"),
            UserRole::Member,
            MEMBER_SCOPES,
        );
        let mut app = w.open(&key).await;
        assert_eq!(told(&mut app).await["type"], "ready");
        speaking.push(app);
    }
    let full = "Too many people are speaking right now. Try again in a moment.";
    assert_eq!(
        last(&mut w.open(&w.ada).await).await,
        error("live_server_full", full)
    );
    let mut first = speaking.remove(0);
    stop(&mut first).await;
    last(&mut first).await;
    w.ready().await;
    drop(speaking);
    until("all have left", || *w.provider.ended.lock().unwrap() == 21).await;

    // A call that can't be counted is not made.
    let connection = rusqlite::Connection::open(&w.db).unwrap();
    connection.execute("DROP TABLE voice_use", []).unwrap();
    let unavailable = error("voice_unavailable", "Voice is not available right now.");
    assert_eq!(last(&mut w.open(&w.ada).await).await, unavailable);
    assert_eq!(*w.provider.opened.lock().unwrap(), 21);
}

#[tokio::test]
async fn a_wrong_protocol_sign_in_is_charged_to_the_address() {
    let w = world().await;
    let name = "sec-websocket-protocol";
    let mut answers = Vec::new();
    for _ in 0..40 {
        let refused = w
            .open_with(LIVE, &[(name, "vam-voice.v1, vam-auth.wrong")])
            .await;
        answers.push(refused.err().unwrap().0);
    }
    assert_eq!(answers[0], 401);
    assert_eq!(answers[39], 429, "{answers:?}");
    // A working one is not in that count.
    let ada = format!("vam-voice.v1, vam-auth.{}", w.ada);
    w.open_with(LIVE, &[(name, &ada)]).await.unwrap();
}

#[tokio::test]
async fn early_sound_is_kept() {
    let slow = provider(Duration::from_millis(400), None).await;
    let w = world_with(slow, Clock::default()).await;
    let mut app = w.open(&w.ada).await;
    let pieces: Vec<Bytes> = (0..20u8).map(|n| Bytes::from(vec![n; 3_200])).collect();
    for piece in &pieces {
        app.send(Message::Binary(piece.clone())).await.unwrap();
    }
    stop(&mut app).await;
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert_eq!(*w.provider.opened.lock().unwrap(), 0);
    assert_eq!(told(&mut app).await["type"], "ready");
    until("the end", || w.provider.heard_the_end()).await;
    assert_eq!(w.provider.sound(), pieces);
    w.provider.finishes("All of it.");
    assert_eq!(last(&mut app).await, done("All of it.", 2));

    // More than is kept: it waits in the network and arrives all the same.
    w.provider.got.lock().unwrap().clear();
    let mut app = w.open(&w.ada).await;
    let (mut writer, mut reader) = app.split();
    let sending = tokio::spawn(async move {
        for n in 0..60u8 {
            writer.send(Message::binary(vec![n; 65_536])).await.unwrap();
        }
        writer
            .send(Message::text(r#"{"type":"stop"}"#))
            .await
            .unwrap();
        writer
    });
    assert!(reader
        .next()
        .await
        .unwrap()
        .unwrap()
        .to_text()
        .unwrap()
        .contains("ready"));
    until("the end", || w.provider.heard_the_end()).await;
    let sizes: Vec<(u8, usize)> = w.provider.sound().iter().map(|p| (p[0], p.len())).collect();
    assert_eq!(sizes, (0..60).map(|n| (n, 65_536)).collect::<Vec<_>>());
    w.provider.finishes("Much.");
    app = sending.await.unwrap().reunite(reader).unwrap();
    assert_eq!(last(&mut app).await, done("Much.", 123));

    // An app that goes away meanwhile, also after its stop, is noticed at once.
    for stops in [false, true] {
        let before = w.rows().len();
        let mut app = w.open(&w.ada).await;
        speak(&mut app, 1).await;
        if stops {
            stop(&mut app).await;
        }
        let start = Instant::now();
        drop(app);
        until("counted", || w.rows().get(before) == Some(&(0, 0, 0))).await;
        assert!(start.elapsed() < Duration::from_millis(300));
    }
    // A provider that does not open.
    let clock = Clock {
        connect: Duration::from_millis(100),
        ..Clock::default()
    };
    w.state.store.live_calls.set_clock_for_tests(clock);
    let mut app = w.open(&w.ada).await;
    speak(&mut app, 1).await;
    let slow = error("voice_too_slow", "vercel took too long.");
    assert_eq!(last(&mut app).await, slow);
}

// ---- While speaking ----------------------------------------------------------------------------

#[tokio::test]
async fn pieces_arrive_whole_and_in_order() {
    let w = world().await;
    let mut app = w.ready().await;
    // Between pieces of every size, a ping, which is answered.
    let sizes = [2usize, 65_536, 3_200, 4, 6_400, 65_534];
    let pieces: Vec<Bytes> = (0..120usize)
        .map(|n| Bytes::from(vec![n as u8; sizes[n % sizes.len()]]))
        .collect();
    for piece in &pieces {
        app.send(Message::Binary(piece.clone())).await.unwrap();
    }
    app.send(Message::Ping("are you there".into()))
        .await
        .unwrap();
    let pong = tokio::time::timeout(LONG, app.next()).await.unwrap();
    assert_eq!(
        pong.unwrap().unwrap(),
        Message::Pong("are you there".into())
    );
    stop(&mut app).await;
    // Ignored after the stop, whatever it is.
    speak(&mut app, 1).await;
    app.send(Message::text("what")).await.unwrap();
    app.send(Message::binary(vec![1])).await.unwrap();
    until("the end", || w.provider.heard_the_end()).await;
    assert_eq!(w.provider.sound(), pieces);
    w.provider.finishes("Fine.");
    let seconds = pieces
        .iter()
        .map(Bytes::len)
        .sum::<usize>()
        .div_ceil(32_000);
    assert_eq!(last(&mut app).await, done("Fine.", seconds as i64));

    let bad = error("bad_message", "VAM could not read what the app sent.");
    for message in [
        Message::binary(vec![]),
        Message::binary(vec![1]),
        Message::binary(vec![1; 3_201]),
        Message::binary(vec![1; 65_538]),
        Message::text(""),
        Message::text("stop"),
        Message::text(r#"{"type":"Stop"}"#),
        Message::text(r#"{"type":"start"}"#),
        Message::text(r#"["stop"]"#),
    ] {
        // A fresh minute, so that only the message is refused.
        forget_calls(&w);
        let what = format!("{:.60}", format!("{message:?}"));
        let mut app = w.ready().await;
        speak(&mut app, 1).await;
        app.send(message).await.unwrap();
        assert_eq!(last(&mut app).await, bad, "{what}");
        assert_eq!(w.rows(), [(1, 100, 1)], "{what}");
    }
    // More than VAM reads at all. The network may drop the answer then, so only the end counts.
    forget_calls(&w);
    let mut app = w.ready().await;
    speak(&mut app, 1).await;
    let _ = app.send(Message::binary(vec![1; 1024 * 1024 + 2])).await;
    until("counted", || w.rows() == [(1, 100, 1)]).await;
}

fn forget_calls(w: &World) {
    let connection = rusqlite::Connection::open(&w.db).unwrap();
    connection.execute("DELETE FROM voice_use", []).unwrap();
}

#[tokio::test]
async fn the_words_come_whole_and_at_most_ten_times_a_second() {
    let w = world().await;
    let mut app = w.ready().await;
    speak(&mut app, 1).await;
    let start = Instant::now();
    for n in 0..200 {
        w.provider
            .says(json!({ "type": "transcript-delta", "id": "a", "delta": format!("{n} ") }));
        tokio::time::sleep(Duration::from_millis(3)).await;
    }
    w.provider
        .says(json!({ "type": "transcript-partial", "id": "a", "text": "end" }));
    let all: String = (0..200).map(|n| format!("{n} ")).collect();
    let mut messages = 0;
    loop {
        let text = told(&mut app).await;
        messages += 1;
        assert!(all.starts_with(text["text"].as_str().unwrap()), "{text}");
        if text["tail"] == "end" {
            assert_eq!(text, json!({ "type": "text", "text": all, "tail": "end" }));
            break;
        }
    }
    let most = start.elapsed().as_millis() / 100 + 1;
    assert!((2..=most).contains(&messages), "{messages} of {most}");
    // The same words again are no news.
    w.provider
        .says(json!({ "type": "transcript-partial", "id": "a", "text": "end" }));
    w.provider.says(json!({ "type": "raw", "rawValue": "?" }));
    tokio::time::sleep(Duration::from_millis(250)).await;
    assert!(app.next().now_or_never().is_none());
}

#[tokio::test]
async fn the_longest_recording_ends_with_done() {
    let clock = Clock {
        total: Duration::from_millis(300),
        ..Clock::default()
    };
    let w = world_with(provider(Duration::ZERO, None).await, clock).await;
    // By the sound: 40 seconds are left today, and the app sends 41.
    let record = w.state.store.effective_model("tape").unwrap().unwrap();
    let now = now();
    (w.state.store)
        .begin_hearing("ada", &record, 3_560, now, [None; 2])
        .unwrap();
    w.state
        .store
        .live_calls
        .set_clock_for_tests(Clock::default());
    let mut app = w.open(&w.ada).await;
    assert_eq!(
        told(&mut app).await,
        json!({ "type": "ready", "maxSeconds": 40 })
    );
    app.send(Message::binary(vec![1; 20_000])).await.unwrap();
    speak(&mut app, 81).await;
    until("the end", || w.provider.heard_the_end()).await;
    let bytes: usize = w.provider.sound().iter().map(Bytes::len).sum();
    assert_eq!(bytes, 40 * 32_000);
    w.provider.finishes("Forty.");
    assert_eq!(last(&mut app).await, done("Forty.", 40));

    // By the time since `ready`.
    forget_calls(&w);
    w.state.store.live_calls.set_clock_for_tests(clock);
    w.provider.got.lock().unwrap().clear();
    let mut app = w.ready().await;
    for _ in 0..8 {
        app.send(Message::binary(vec![1; 3_200])).await.unwrap();
        tokio::time::sleep(Duration::from_millis(60)).await;
    }
    until("the end", || w.provider.heard_the_end()).await;
    assert!((3..8).contains(&w.provider.sound().len()));
    w.provider.finishes("Long.");
    assert_eq!(last(&mut app).await, done("Long.", 1));
}

fn now() -> i64 {
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH);
    now.unwrap().as_secs() as i64
}

#[tokio::test]
async fn silence_from_the_app_ends_the_connection() {
    let clock = Clock {
        no_sound: Duration::from_millis(300),
        ..Clock::default()
    };
    let w = world_with(provider(Duration::ZERO, None).await, clock).await;
    let no_sound = error("no_sound", "No sound arrived for 10 seconds.");
    // From `ready` on. A ping is no sound.
    let start = Instant::now();
    let mut app = w.ready().await;
    tokio::time::sleep(Duration::from_millis(200)).await;
    app.send(Message::Ping("".into())).await.unwrap();
    assert_eq!(last(&mut app).await, no_sound);
    assert!(
        start.elapsed() < Duration::from_millis(480),
        "{:?}",
        start.elapsed()
    );
    // From the last piece on.
    let mut app = w.ready().await;
    for _ in 0..3 {
        tokio::time::sleep(Duration::from_millis(200)).await;
        speak(&mut app, 1).await;
    }
    assert_eq!(last(&mut app).await, no_sound);
    // Not after the stop.
    let mut app = w.ready().await;
    speak(&mut app, 1).await;
    stop(&mut app).await;
    tokio::time::sleep(Duration::from_millis(500)).await;
    w.provider.finishes("Late.");
    assert_eq!(last(&mut app).await, done("Late.", 1));
    assert_eq!(w.rows(), [(0, 0, 0), (2, 200, 1), (1, 100, 1)]);
}

#[tokio::test]
async fn an_app_that_stops_reading_is_dropped() {
    let clock = Clock {
        send: Duration::from_millis(400),
        text: Duration::from_millis(1),
        ..Clock::default()
    };
    let w = world_with(provider(Duration::ZERO, None).await, clock).await;
    let mut app = w.ready().await;
    speak(&mut app, 1).await;
    // Every `text` holds all words, so the network is full soon.
    for _ in 0..30 {
        let words = "w".repeat(900_000);
        w.provider
            .says(json!({ "type": "transcript-delta", "id": "a", "delta": words }));
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    until("counted", || w.rows() == [(1, 100, 1)]).await;
    until("the provider's end", || w.provider.ended() == 1).await;
    assert!(!w.provider.heard_the_end());
    drop(app);

    // An app that does not answer the close holds nothing but its socket, and not for long.
    let mut app = w.ready().await;
    app.send(Message::text("what")).await.unwrap();
    until("counted", || w.rows().len() == 2).await;
    let mut other = w.ready().await;
    stop(&mut other).await;
    assert_eq!(last(&mut other).await, done("", 0));
    tokio::time::sleep(Duration::from_millis(600)).await;
    // The socket is closed on VAM's side: what is left is the message and the close, then the end.
    let mut raw = app.into_inner();
    let mut rest = Vec::new();
    let read = tokio::time::timeout(LONG, raw.read_to_end(&mut rest)).await;
    read.expect("still open").unwrap();
}

#[tokio::test]
async fn a_removed_sign_in_ends_the_connection() {
    let clock = Clock {
        sign_in: Duration::from_millis(100),
        ..Clock::default()
    };
    let w = world_with(provider(Duration::ZERO, None).await, clock).await;
    let store = &w.state.store;
    let signed_out = error("signed_out", "You are no longer signed in.");

    let mut app = w.ready().await;
    speak(&mut app, 1).await;
    // Several looks, and all is well.
    tokio::time::sleep(Duration::from_millis(350)).await;
    assert!(app.next().now_or_never().is_none());
    let key = format!("key-ada-{}", MEMBER_SCOPES.len());
    store.revoke_api_key(&key).unwrap();
    assert_eq!(last(&mut app).await, signed_out);
    assert_eq!(w.rows(), [(1, 100, 1)]);

    // A renewed login: the old token ends with it.
    let ada = store.get_user("ada").unwrap();
    let login = store.issue_session(&ada, 900, 9_000).unwrap();
    let mut app = w.open(&login.token).await;
    assert_eq!(told(&mut app).await["type"], "ready");
    store.refresh_session(&login.refresh_token).unwrap();
    assert_eq!(last(&mut app).await, signed_out);

    // A deactivated person, also after the stop.
    let bob = user_key(store, "bob", UserRole::Member, MEMBER_SCOPES);
    let mut app = w.open(&bob).await;
    assert_eq!(told(&mut app).await["type"], "ready");
    speak(&mut app, 1).await;
    stop(&mut app).await;
    store.deactivate_user("bob").unwrap();
    assert_eq!(last(&mut app).await, signed_out);
}

#[tokio::test]
async fn a_shutdown_ends_and_counts_open_connections() {
    let slow = provider(Duration::from_secs(5), None).await;
    let w = world().await;
    let mut speaking = w.ready().await;
    speak(&mut speaking, 3).await;
    until("the sound", || w.provider.sound().len() == 3).await;
    let bob = user_key(&w.state.store, "bob", UserRole::Member, MEMBER_SCOPES);
    // Bob's provider is still opening.
    w.state.store.set_voice_target_for_tests(VoiceTarget {
        origin: Some(slow.origin.clone()),
        ..Default::default()
    });
    let mut opening = w.open(&bob).await;
    until("a second row", || w.rows().len() == 2).await;

    let calls = w.state.store.clone();
    let start = Instant::now();
    let ending = tokio::spawn(async move { calls.live_calls.end_all().await });
    let unavailable = error("voice_unavailable", "Voice is not available right now.");
    assert_eq!(last(&mut speaking).await, unavailable);
    assert_eq!(last(&mut opening).await, unavailable);
    assert_eq!(w.rows(), [(2, 200, 1), (0, 0, 0)]);
    // The apps answer the close with their next read.
    let _ = tokio::join!(speaking.next(), opening.next());
    ending.await.unwrap();
    assert!(
        start.elapsed() < Duration::from_secs(1),
        "{:?}",
        start.elapsed()
    );

    // An app that does not answer holds the shutdown for a second at most.
    let w = world().await;
    let silent = w.ready().await;
    let start = Instant::now();
    w.state.store.live_calls.end_all().await;
    assert!(
        start.elapsed() < Duration::from_millis(1_300),
        "{:?}",
        start.elapsed()
    );
    assert_eq!(w.rows(), [(0, 0, 0)]);
    drop(silent);
}

// ---- The end -----------------------------------------------------------------------------------

#[tokio::test]
async fn an_empty_finish_uses_the_words_so_far() {
    let w = world().await;
    let delta = json!({ "type": "transcript-delta", "id": "a", "delta": " Please check" });
    let partial = json!({ "type": "transcript-partial", "id": "a", "text": " the dep " });
    for (finish, want) in [
        (
            json!({ "type": "finish", "text": "  " }),
            "Please check the dep",
        ),
        (json!({ "type": "finish" }), "Please check the dep"),
        (json!({ "type": "finish", "text": " Other. " }), "Other."),
    ] {
        let mut app = w.ready().await;
        w.provider.got.lock().unwrap().clear();
        speak(&mut app, 1).await;
        until("the sound", || w.provider.sound().len() == 1).await;
        w.provider.says(delta.clone());
        w.provider.says(partial.clone());
        // Also without a stop: the provider decides that it is done.
        w.provider.says(finish);
        assert_eq!(last(&mut app).await, done(want, 1));
    }
    assert!(!w.provider.heard_the_end());
    // Silence.
    let mut app = w.ready().await;
    speak(&mut app, 1).await;
    stop(&mut app).await;
    until("the end", || w.provider.heard_the_end()).await;
    w.provider.finishes("");
    assert_eq!(last(&mut app).await, done("", 1));
}

#[tokio::test]
async fn stop_without_sound_is_done() {
    let w = world().await;
    let mut app = w.ready().await;
    stop(&mut app).await;
    assert_eq!(last(&mut app).await, done("", 0));
    // Also before `ready`, which then never comes.
    let slow = provider(Duration::from_secs(5), None).await;
    w.state.store.set_voice_target_for_tests(VoiceTarget {
        origin: Some(slow.origin.clone()),
        ..Default::default()
    });
    let mut app = w.open(&w.ada).await;
    stop(&mut app).await;
    assert_eq!(told(&mut app).await, done("", 0).0);
    assert_eq!(w.rows(), [(0, 0, 0), (0, 0, 0)]);
}

#[tokio::test]
async fn an_app_that_leaves_ends_the_provider_at_once() {
    let w = world().await;
    for (n, stops) in [false, true].into_iter().enumerate() {
        w.provider.got.lock().unwrap().clear();
        let mut app = w.ready().await;
        speak(&mut app, 1).await;
        until("the sound", || w.provider.sound().len() == 1).await;
        if stops {
            stop(&mut app).await;
            until("the end", || w.provider.heard_the_end()).await;
        }
        let start = Instant::now();
        app.close(None).await.unwrap();
        until("the provider's end", || w.provider.ended() == n as u32 + 1).await;
        assert!(start.elapsed() < Duration::from_millis(500));
        assert_eq!(w.provider.heard_the_end(), stops);
        until("counted", || {
            w.rows().len() == n + 1 && w.rows()[n] == (1, 100, 1)
        })
        .await;
    }
}

#[tokio::test]
async fn a_failing_provider_gives_a_fixed_sentence_and_no_cost() {
    let clock = Clock {
        finish: Duration::from_millis(200),
        ..Clock::default()
    };
    let w = world_with(provider(Duration::ZERO, None).await, clock).await;
    let general = error(
        "voice_provider_failed",
        "vercel could not turn the recording into text.",
    );
    let mut app = w.ready().await;
    speak(&mut app, 1).await;
    until("the sound", || w.provider.sound().len() == 1).await;
    w.provider
        .says(json!({ "type": "error", "error": { "type": "x", "message": KEY } }));
    assert_eq!(last(&mut app).await, general);
    let mut app = w.ready().await;
    speak(&mut app, 1).await;
    until("the sound", || w.provider.sound().len() == 2).await;
    w.provider.parts.send("close".into()).unwrap();
    assert_eq!(last(&mut app).await, general);
    // No `finish` after the stop.
    let mut app = w.ready().await;
    speak(&mut app, 1).await;
    stop(&mut app).await;
    let slow = error("voice_too_slow", "vercel took too long.");
    assert_eq!(last(&mut app).await, slow);
    // Their seconds count for the day, and they are not in the report.
    assert_eq!(w.rows(), [(1, 0, 0); 3]);
}

// ---- Counting and privacy ----------------------------------------------------------------------

/// A WAV recording of `seconds`.
fn recording(seconds: u32) -> Vec<u8> {
    let sound = seconds * 32_000;
    let mut wav = Vec::new();
    wav.extend_from_slice(b"RIFF");
    wav.extend_from_slice(&(36 + sound).to_le_bytes());
    wav.extend_from_slice(b"WAVEfmt \x10\0\0\0\x01\0\x01\0");
    wav.extend_from_slice(&16_000u32.to_le_bytes());
    wav.extend_from_slice(&32_000u32.to_le_bytes());
    wav.extend_from_slice(b"\x02\0\x10\0data");
    wav.extend_from_slice(&sound.to_le_bytes());
    wav.resize(44 + sound as usize, 7);
    wav
}

#[tokio::test]
async fn a_dropped_live_call_never_blocks_its_recording() {
    let w = world().await;
    let store = &w.state.store;
    let record = store.effective_model("tape").unwrap().unwrap();
    // The day limit is what is asked about; the recording's own provider is not there, so a
    // recording that passes the limits is a 502.
    let hear = |seconds| w.send_bytes("POST", "/v1/voice/transcribe", &w.ada, recording(seconds));
    let use_up = |seconds: i64| {
        forget_calls(&w);
        let start = store.begin_hearing("ada", &record, seconds, now(), [None; 2]);
        start.unwrap();
    };
    async fn drop_after(app: &mut App, w: &World, half_seconds: usize) {
        speak(app, half_seconds).await;
        let sent = half_seconds as i64 / 2;
        app.close(None).await.unwrap();
        until("counted", || w.rows().last().unwrap().0 == sent).await;
    }

    // 20 seconds are left. A live call takes 16 and is lost: the 16 are said again.
    use_up(3_580);
    let mut app = w.open(&w.ada).await;
    assert_eq!(told(&mut app).await["maxSeconds"], 20);
    drop_after(&mut app, &w, 32).await;
    assert_eq!(
        hear(21).await.0,
        429,
        "a refused recording does not use it up"
    );
    assert_eq!(hear(16).await.0, 502);
    // For one recording only.
    assert_eq!(hear(5).await.0, 429);

    // A second try that hears nothing does not take the place of the lost one.
    use_up(3_580);
    let mut app = w.open(&w.ada).await;
    assert_eq!(told(&mut app).await["maxSeconds"], 20);
    drop_after(&mut app, &w, 32).await;
    let mut app = w.open(&w.ada).await;
    assert_eq!(told(&mut app).await["maxSeconds"], 4);
    drop(app);
    until("counted", || w.rows().last() == Some(&(0, 0, 0))).await;
    assert_eq!(hear(16).await.0, 502);

    // The last words are ready, and the app is not there to take them.
    use_up(3_580);
    let mut app = w.open(&w.ada).await;
    assert_eq!(told(&mut app).await["maxSeconds"], 20);
    w.provider.got.lock().unwrap().clear();
    speak(&mut app, 32).await;
    stop(&mut app).await;
    until("the end", || w.provider.heard_the_end()).await;
    w.provider.finishes("Unheard.");
    until("counted", || w.rows().last().unwrap().0 == 16).await;
    drop(app);
    // Long enough for VAM to see that it is gone.
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert_eq!(hear(16).await.0, 502);

    // While the live connection is open: its held seconds don't count either.
    use_up(3_580);
    let mut app = w.open(&w.ada).await;
    assert_eq!(told(&mut app).await["maxSeconds"], 20);
    assert_eq!(hear(16).await.0, 502);
    stop(&mut app).await;
    assert_eq!(last(&mut app).await, done("", 0));

    // Ended with `done`: nothing is lost, so nothing is forgiven.
    use_up(3_580);
    w.provider.got.lock().unwrap().clear();
    let mut app = w.open(&w.ada).await;
    assert_eq!(told(&mut app).await["maxSeconds"], 20);
    speak(&mut app, 32).await;
    stop(&mut app).await;
    until("the end", || w.provider.heard_the_end()).await;
    w.provider.finishes("Kept.");
    assert_eq!(last(&mut app).await, done("Kept.", 16));
    // Until both sides have closed.
    assert!(app.next().await.is_none());
    assert_eq!(hear(16).await.0, 429);

    // Not while recordings are set.
    use_up(3_580);
    let mut app = w.open(&w.ada).await;
    assert_eq!(told(&mut app).await["type"], "ready");
    drop_after(&mut app, &w, 32).await;
    w.set("recording").await;
    assert_eq!(hear(16).await.0, 429);
    w.set("live").await;
    assert_eq!(hear(16).await.0, 502);
}

thread_local! {
    /// What this test logged, once it asks for it. Test and server run on one thread.
    static LOG: RefCell<Option<Vec<u8>>> = const { RefCell::new(None) };
}

struct Capture;

impl Write for Capture {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        LOG.with_borrow_mut(|log| {
            if let Some(log) = log {
                log.extend_from_slice(bytes);
            }
        });
        Ok(bytes.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

impl Capture {
    /// Everything that the server's own filter lets through at the loudest setting. One
    /// subscriber for all tests: with one per thread, `tracing` may remember a line as unwanted
    /// because another thread, which has none, came by first.
    fn start() -> Self {
        static ONCE: std::sync::Once = std::sync::Once::new();
        ONCE.call_once(|| {
            let loudest = "trace,tungstenite=trace,tokio_tungstenite=trace";
            let loudest = tracing_subscriber::EnvFilter::new(loudest);
            let layer = tracing_subscriber::fmt::layer().with_ansi(false);
            tracing_subscriber::registry()
                .with(vam_telemetry::log_filter(loudest))
                .with(layer.with_writer(|| Capture))
                .init();
        });
        Self::clear();
        Self
    }

    fn clear() {
        LOG.set(Some(Vec::new()));
    }

    fn text(&self) -> String {
        LOG.with_borrow(|log| String::from_utf8_lossy(log.as_ref().unwrap()).into_owned())
    }

    fn lacks(&self, secrets: &[&[u8]]) {
        let text = self.text();
        assert!(text.contains("TRACE"), "nothing was captured");
        for secret in secrets {
            let shown = String::from_utf8_lossy(secret);
            let line = text.lines().find(|l| l.contains(shown.as_ref()));
            assert_eq!(line, None, "{shown}");
        }
    }
}

#[tokio::test]
async fn the_token_is_in_no_log_and_no_reply_at_trace_level() {
    let log = Capture::start();
    let w = world().await;
    let gone = user_key(&w.state.store, "gone", UserRole::Member, MEMBER_SCOPES);
    let key = format!("key-gone-{}", MEMBER_SCOPES.len());
    w.state.store.revoke_api_key(&key).unwrap();
    let unknown = "vam_never-seen-by-anyone";
    Capture::clear();

    let offer = |token: &str| format!("vam-voice.v1, vam-auth.{token}");
    let name = "sec-websocket-protocol";
    let (mut app, head) = w.open_with(LIVE, &[(name, &offer(&w.ada))]).await.unwrap();
    assert!(!head.iter().any(|h| h.contains(&w.ada)), "{head:?}");
    assert_eq!(told(&mut app).await["type"], "ready");
    stop(&mut app).await;
    assert_eq!(last(&mut app).await, done("", 0));
    for (token, offered, status) in [
        // As on every other path.
        (gone.as_str(), offer(&gone), 403),
        (unknown, offer(unknown), 401),
        (w.ada.as_str(), format!("vam-auth.{}", w.ada), 400),
    ] {
        let refused = w.open_with(LIVE, &[(name, &offered)]).await;
        let (got, answer) = refused.err().unwrap();
        assert_eq!(got, status);
        assert!(
            !answer.contains(token) && !answer.contains("vam-auth"),
            "{answer}"
        );
    }
    log.lacks(&[
        w.ada.as_bytes(),
        gone.as_bytes(),
        unknown.as_bytes(),
        b"vam-auth",
    ]);
}

#[tokio::test]
async fn sound_words_and_keys_are_in_no_log_and_no_table_at_trace_level() {
    let log = Capture::start();
    let w = world().await;
    Capture::clear();
    let words = "the harbour lights at seven";
    let settled = "the harbour lights";
    let sound = [SOUND_MARK, SOUND_MARK].concat();
    let mut app = w.ready().await;
    app.send(Message::binary(sound.clone())).await.unwrap();
    until("the sound", || w.provider.sound().len() == 1).await;
    w.provider
        .says(json!({ "type": "transcript-delta", "id": "a", "delta": settled }));
    assert_eq!(told(&mut app).await["text"], settled);
    stop(&mut app).await;
    w.provider.finishes(words);
    assert_eq!(last(&mut app).await, done(words, 1));

    let mut app = w.ready().await;
    app.send(Message::binary(sound)).await.unwrap();
    until("the sound", || w.provider.sound().len() == 2).await;
    let message = format!("PROVIDER-MARK {KEY} {words}");
    w.provider
        .says(json!({ "type": "error", "error": { "type": "x", "message": message } }));
    assert_eq!(last(&mut app).await.0["code"], "voice_provider_failed");

    let refusing = provider(Duration::ZERO, Some("401 Unauthorized")).await;
    w.state.store.set_voice_target_for_tests(VoiceTarget {
        origin: Some(refusing.origin.clone()),
        ..Default::default()
    });
    let mut app = w.open(&w.ada).await;
    let refused = error("voice_provider_failed", "vercel refused the key.");
    assert_eq!(last(&mut app).await, refused);

    // The library's own form of bytes too.
    let bytes = format!("{:?}", SOUND_MARK);
    let hex: String = SOUND_MARK.iter().map(|b| format!("{b:02x}")).collect();
    let secrets: [&[u8]; 6] = [
        SOUND_MARK,
        bytes.trim_matches(['[', ']']).as_bytes(),
        hex.as_bytes(),
        settled.as_bytes(),
        KEY.as_bytes(),
        b"PROVIDER-MARK",
    ];
    log.lacks(&secrets);
    let text = log.text();
    let failures: Vec<&str> = text
        .lines()
        .filter(|l| l.contains("a voice call failed"))
        .collect();
    assert_eq!(failures.len(), 2, "{failures:?}");
    assert!(failures[1].contains("status=401"), "{failures:?}");
    // The database and its log on disk.
    for file in ["vamd.db", "vamd.db-wal"] {
        let Ok(bytes) = std::fs::read(w.db.with_file_name(file)) else {
            continue;
        };
        for secret in secrets {
            assert!(
                !bytes.windows(secret.len()).any(|at| at == secret),
                "{} is in {file}",
                String::from_utf8_lossy(secret)
            );
        }
    }
    assert_eq!(w.rows(), [(1, 100, 1), (1, 0, 0), (0, 0, 0)]);
}
