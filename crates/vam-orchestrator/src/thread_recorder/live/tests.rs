use std::sync::{Arc, Mutex};

use tempfile::TempDir;
use vam_inference::{ExchangeLane, ExchangeObserver, ExchangeRequest, ExchangeResponse};
use vam_spec::compaction as cmp;
use vam_spec::v1::context_hint::Lane;
use vam_spec::v1::{ChatMessage, ContextHint, ToolSpec};
use vam_storage::prompt_store::PromptStore;
use vam_storage::Drive9Layout;

use super::super::{RecorderScope, ThreadRecorder};
use super::*;
use crate::live_reply::{ReplyState, Sent};
use crate::secrets::{SecretKind, SecretsVault};
use crate::stream::{Feed, Frame};
use crate::workflow::SqliteWorkflowStore;

const OWNER: &str = "alice";
const RUN: &str = "urn:vam:run:test";
const SESSION: &str = "sess-test";

struct World {
    dir: TempDir,
    store: Arc<SqliteWorkflowStore>,
    vault: Arc<SecretsVault>,
    recorder: Arc<ThreadRecorder>,
}

impl World {
    fn root(&self) -> std::path::PathBuf {
        self.dir.path().join("materialized")
    }

    fn sql(&self, statement: &str) {
        self.store
            .connection
            .lock()
            .unwrap()
            .execute(statement, [])
            .expect(statement);
    }

    /// The live text of every reply of `RUN` held in memory.
    fn live_text(&self) -> String {
        let mut text = String::new();
        for run in self.store.live.of_owner(OWNER) {
            for reply in [run.previous, run.current].into_iter().flatten() {
                let (pieces, _) = reply.pieces(&mut Sent::default());
                text.extend(pieces.into_iter().map(|p| p.text));
            }
        }
        text
    }

    fn is_live(&self, exchange_id: u64) -> bool {
        self.recorder
            .live
            .lock()
            .unwrap()
            .contains_key(&exchange_id)
    }

    /// The request is recorded and the model writes `text`.
    async fn writes(&self, id: u64, text: &str) {
        self.recorder
            .on_request(main(id, &[user("go")]))
            .await
            .unwrap();
        self.recorder.on_text(id, text);
    }
}

/// A recorder over a run that a person started.
fn world() -> World {
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(dir.path().join("materialized")).unwrap();
    let store = Arc::new(SqliteWorkflowStore::in_memory().unwrap());
    let vault = SecretsVault::for_tests(store.clone());
    store.set_host_vault(&vault);
    store.create_user(OWNER, OWNER).unwrap();
    store
        .persist_run_spec_with_origin(
            RUN,
            "{}",
            Some(SESSION),
            "urn:vam:agent:test",
            None,
            "User::\"alice\"",
            OWNER,
            None,
            None,
        )
        .unwrap();
    let layout = Drive9Layout::new(dir.path().join("drive9"));
    let scope = RecorderScope {
        workspace_id: "ws-1".into(),
        thread_ref: "main".into(),
        run_id: RUN.into(),
        agent_urn: "urn:vam:agent:test".into(),
        prompts: PromptStore::new(&layout, "ws-1").unwrap(),
    };
    let recorder = Arc::new(
        ThreadRecorder::with_resolver(
            SESSION.into(),
            dir.path().join("materialized"),
            Arc::new(move || Ok(scope.clone())),
        )
        .with_commit_store(store.clone()),
    );
    World {
        dir,
        store,
        vault,
        recorder,
    }
}

fn message(role: &str, content: &str) -> ChatMessage {
    ChatMessage {
        role: role.into(),
        content: content.into(),
        ..Default::default()
    }
}

fn user(content: &str) -> ChatMessage {
    message("user", content)
}

fn request(id: u64, system: &str, rest: &[ChatMessage], tools: bool) -> ExchangeRequest {
    let mut messages = vec![message("system", system)];
    messages.extend_from_slice(rest);
    let tools = tools.then(|| ToolSpec {
        name: "read_file".into(),
        description: "Read a file".into(),
        ..Default::default()
    });
    ExchangeRequest {
        exchange_id: id,
        messages,
        tools: tools.into_iter().collect(),
        model: vam_inference::ModelCatalogEntry {
            provider: "mock".into(),
            model_name: "mock-model".into(),
            ..Default::default()
        },
        context_hint: None,
        sent_tools: vec![],
    }
}

fn main(id: u64, rest: &[ChatMessage]) -> ExchangeRequest {
    request(id, "SYS", rest, true)
}

fn hinted(mut req: ExchangeRequest, lane: i32, reason: &str) -> ExchangeRequest {
    req.context_hint = Some(ContextHint {
        lane,
        reason: reason.into(),
        ..Default::default()
    });
    req
}

fn response(id: u64, text: &str) -> ExchangeResponse {
    ExchangeResponse {
        exchange_id: id,
        text: text.into(),
        tool_calls: vec![],
        usage: None,
        reasoning: None,
        reasoning_bytes: 0,
        sent_tools: vec![],
    }
}

/// Whether the request's reply is live, in a world that `prepare` changed first.
async fn live_after(req: ExchangeRequest, prepare: impl FnOnce(&mut World)) -> bool {
    let mut w = world();
    prepare(&mut w);
    let id = req.exchange_id;
    let _ = w.recorder.on_request(req).await;
    let live = w.is_live(id);
    assert_eq!(live, !w.store.live.run_ids().is_empty());
    live
}

#[tokio::test]
async fn live_text_only_for_runs_the_person_started() {
    let go = || main(1, &[user("go")]);
    assert!(live_after(go(), |_| {}).await, "a person's own run");
    let changes = [
        ("a helper agent", "source = 'delegate:urn:parent'"),
        ("a report", "source = 'report:urn:child'"),
        ("a colleague request", "source = 'request:rq_1'"),
        ("a schedule", "source = 'broker:vam.schedule'"),
        ("a trigger", "source = 'broker:b1'"),
        ("a card refresh", "source = 'card:pin_1'"),
        ("a background job", "source = 'background:job_1'"),
        ("no owner", "owner_user_id = NULL"),
        ("an ended run", "state = 'SUCCEEDED'"),
        ("an App that cannot be read", "app_id = 'app_gone'"),
        ("an unreadable run", "state = x'00'"),
    ];
    for (name, change) in changes {
        let live = live_after(go(), |w| w.sql(&format!("UPDATE runs SET {change}"))).await;
        assert!(!live, "{name}");
    }
    let app = |w: &mut World, kind: &str| {
        w.sql(&format!(
            "INSERT INTO apps (app_id, owner_user_id, name, kind, agent_urn, created_at)
             VALUES ('app_x', 'alice', 'x', '{kind}', 'urn:agent:a', 1)"
        ));
        w.sql("UPDATE runs SET app_id = 'app_x'");
    };
    assert!(
        !live_after(go(), |w| app(w, "shared")).await,
        "a shared App"
    );
    assert!(
        live_after(go(), |w| app(w, "personal")).await,
        "their own App"
    );
    assert!(
        !live_after(go(), |w| w.sql(&format!(
            "UPDATE runs SET run_id = '{}x'",
            crate::outside_action_confirm::SYSTEM_RUN_PREFIX
        )))
        .await,
        "a run vamd made for itself"
    );
    assert!(
        !live_after(go(), |w| w.sql("DELETE FROM runs")).await,
        "no run"
    );
    // The newest run of the session decides, whatever an earlier one was.
    let later = "INSERT INTO runs (run_id, state, revision, owner_user_id, session_id, source)
                 VALUES ('run-later', 'RUNNING', 0, 'alice', 'sess-test', 'delegate:x')";
    assert!(!live_after(go(), |w| w.sql(later)).await);
}

#[tokio::test]
async fn only_recorded_main_replies_are_live() {
    let turns = [user("go")];
    let go = || main(1, &turns);
    assert!(live_after(go(), |_| {}).await);
    assert!(live_after(hinted(go(), Lane::Main as i32, ""), |_| {}).await);

    // A repeated request with nothing new to write is still the main conversation.
    let w = world();
    w.recorder.on_request(main(1, &turns)).await.unwrap();
    w.recorder.on_request(main(2, &turns)).await.unwrap();
    assert!(w.is_live(2));

    // The recitation note: live when it passes its check, not when it is refused.
    let note = [user("go"), vam_spec::compaction::recitation_note("- [ ] a")];
    let noted = || hinted(main(1, &note), Lane::Note as i32, "");
    let recites = |w: &mut World| {
        let recorder = Arc::try_unwrap(w.recorder.clone());
        drop(recorder);
        let layout = Drive9Layout::new(w.dir.path().join("drive9"));
        let scope = RecorderScope {
            workspace_id: "ws-1".into(),
            thread_ref: "main".into(),
            run_id: RUN.into(),
            agent_urn: "urn:vam:agent:test".into(),
            prompts: PromptStore::new(&layout, "ws-1").unwrap(),
        };
        w.recorder = Arc::new(
            ThreadRecorder::with_resolver(
                SESSION.into(),
                w.root(),
                Arc::new(move || Ok(scope.clone())),
            )
            .with_commit_store(w.store.clone())
            .with_note_policy(Arc::new(|| true))
            .with_resample_policy(Arc::new(|| true)),
        );
    };
    assert!(live_after(noted(), recites).await, "an accepted note");
    assert!(!live_after(noted(), |_| {}).await, "a refused note");

    // Advisor, judge and job steps have their own lanes.
    use vam_spec::judge_advisor::{ADVISOR_PROMPT, JUDGE_PROMPT};
    for (lane, prompt) in [(Lane::Advisor, ADVISOR_PROMPT), (Lane::Judge, JUDGE_PROMPT)] {
        let side = request(1, prompt, &turns, false);
        assert!(!live_after(hinted(side, lane as i32, ""), |_| {}).await);
    }
    assert!(!live_after(hinted(go(), Lane::Job as i32, "s1"), |_| {}).await);
    // A job label the host does not recognise is answered `Main`, and is still not live.
    assert!(!live_after(hinted(go(), Lane::Job as i32, ""), |_| {}).await);
    // Labels nobody knows.
    assert!(!live_after(hinted(go(), Lane::Unspecified as i32, ""), |_| {}).await);
    assert!(!live_after(hinted(go(), 99, ""), |_| {}).await);
    assert!(!live_after(hinted(go(), Lane::Main as i32, "other"), |_| {}).await);
    // A resample that is refused.
    assert!(!live_after(hinted(go(), Lane::Main as i32, "resample"), |_| {}).await);

    // A summary, accepted or refused.
    let w = world();
    let (u1, a1) = (user("use bravo.txt"), message("assistant", "ok"));
    let (u2, a2) = (user("and be brief"), message("assistant", "sure"));
    let all = [u1.clone(), a1.clone(), u2.clone(), a2, user("write it")];
    for (id, upto, answer) in [(1, 1, "ok"), (2, 3, "sure")] {
        w.recorder.on_request(main(id, &all[..upto])).await.unwrap();
        w.recorder.on_response(response(id, answer)).await;
    }
    w.recorder.on_request(main(3, &all)).await.unwrap();
    let mut rest = all.to_vec();
    rest.push(cmp::instruction_message(Some("- [ ] a")));
    let mut summary = main(4, &rest);
    summary.context_hint = Some(ContextHint {
        lane: Lane::Summary as i32,
        keep_from_index: 4,
        keep_from_msg_sha256: cmp::message_digest(&all[4]),
        reason: "tokens".into(),
    });
    let lane = w.recorder.on_request(summary).await.unwrap();
    assert_eq!(lane, ExchangeLane::Summary);
    assert!(!w.is_live(4), "a verified summary");
    assert!(!live_after(hinted(go(), Lane::Summary as i32, "tokens"), |_| {}).await);

    // A request the log could not take.
    let w = world();
    w.recorder.on_request(main(1, &turns)).await.unwrap();
    w.recorder.on_response(response(1, "ok")).await;
    std::fs::remove_dir_all(w.root()).unwrap();
    std::fs::write(w.root(), "no folder").unwrap();
    let next = [user("go"), message("assistant", "ok"), user("more")];
    assert_eq!(
        w.recorder.on_request(main(2, &next)).await.unwrap(),
        ExchangeLane::Main,
        "the model is still served"
    );
    assert!(w.recorder.stats().failures > 0);
    assert!(!w.is_live(2), "but nothing of its reply is shown");

    // After the task's end, and in a session with no run yet.
    let w = world();
    w.recorder
        .sealed
        .store(true, std::sync::atomic::Ordering::SeqCst);
    w.recorder.on_request(main(1, &turns)).await.unwrap();
    assert!(!w.is_live(1));
}

/// Reasoning and native calls never reach the live text: a real broker writes them.
#[tokio::test]
async fn reasoning_and_native_calls_are_not_live() {
    use prost::Message;
    use tokio::net::{UnixListener, UnixStream};
    use vam_spec::v1::{InferenceRequest, InferenceResponseChunk, ModelPreference};
    use vam_vsock::{split_payload, Frame, FrameType, StreamChunk};

    let w = world();
    let script = r#"{"id":"live","rules":[{"reply":{
        "reasoning":"REASONING-MARKER",
        "pieces":["Let me ","check."],
        "toolCall":{"name":"echo","args":{"text":"ARGUMENT-MARKER"}}}}]}"#;
    let server = Arc::new(server(&w, script));
    let dir = tempfile::tempdir().unwrap();
    let sock = dir.path().join("b.sock");
    let listener = UnixListener::bind(&sock).unwrap();
    tokio::spawn(async move {
        if let Ok((stream, _)) = listener.accept().await {
            server.handle_connection(stream).await;
        }
    });
    let client = UnixStream::connect(&sock).await.unwrap();
    let (mut reader, mut writer) = tokio::io::split(client);
    let request = InferenceRequest {
        model_preference: Some(ModelPreference {
            provider: "mock".into(),
            model_name: "mock-model".into(),
            ..Default::default()
        }),
        messages: vec![message("system", "SYS"), user("mock-script:live go")],
        tools: vec![ToolSpec {
            name: "echo".into(),
            ..Default::default()
        }],
        context_hint: None,
    };
    let mut payload = Vec::new();
    request.encode(&mut payload).unwrap();
    for frame in split_payload(&payload, 5, FrameType::StreamInference) {
        frame.write_to(&mut writer).await.unwrap();
    }
    let mut called = String::new();
    loop {
        let frame = Frame::read_from(&mut reader).await.unwrap();
        let chunk = StreamChunk::decode(&frame.payload).unwrap();
        if chunk.end_of_message {
            break;
        }
        let resp = InferenceResponseChunk::decode(chunk.payload.as_ref()).unwrap();
        if let Some(c) = resp.tool_calls.first() {
            called = c.name.clone();
        }
    }
    assert_eq!(called, "echo");
    // At the stream end the reply is complete: its text and nothing else.
    let run = w.store.live.of_owner(OWNER).remove(0);
    assert_eq!(run.current.unwrap().state(), ReplyState::Done);
    assert_eq!(w.live_text(), "Let me check.");
}

fn server(w: &World, script: &str) -> vam_inference::InferenceBrokerServer {
    use vam_inference::{
        InferenceBrokerServer, MockScripts, ModelCatalog, SessionBudget, SimpleSecretLookup,
    };
    let script = serde_json::from_str(script).expect("script");
    InferenceBrokerServer::new(
        Arc::new(ModelCatalog::new()),
        Arc::new(SessionBudget::new(None)),
        Arc::new(SimpleSecretLookup::new()),
    )
    .with_mock_scripts(Arc::new(MockScripts::from_scripts(vec![script]).unwrap()))
    .with_exchange_observer(w.recorder.clone())
}

fn feed(w: &World) -> Feed {
    Feed::open(w.store.clone(), OWNER, None, Box::new(|| true)).expect("feed")
}

/// The live text that arrives on `feed` until nothing more does.
async fn drain(feed: &mut Feed) -> String {
    let mut text = String::new();
    let wait = std::time::Duration::from_millis(600);
    while let Ok(Some(frame)) = tokio::time::timeout(wait, feed.next()).await {
        if let Frame::Reply { .. } = frame {
            let bytes = frame.encode();
            let data = std::str::from_utf8(&bytes).unwrap();
            let data = data.split_once("data: ").unwrap().1.trim();
            let data: serde_json::Value = serde_json::from_str(data).unwrap();
            text.push_str(data["payload"]["text"].as_str().unwrap());
        }
    }
    text
}

#[tokio::test]
async fn a_failed_reply_is_dropped() {
    let w = world();
    let mut open = feed(&w);
    w.writes(1, "Half of an ans").await;
    assert_eq!(drain(&mut open).await, "Half of an ans");
    w.recorder.on_text(1, "wer");
    w.recorder.on_abort(1);
    assert_eq!(drain(&mut open).await, "", "no more of it");
    assert_eq!(drain(&mut feed(&w)).await, "", "a new stream gets none");
    assert_eq!(w.live_text(), "");
    assert!(!w.is_live(1));
}

#[tokio::test]
async fn unreadable_secret_means_no_live_text() {
    let w = world();
    w.vault
        .put_secret("crm/api-key", "value-one", SecretKind::Egress, &[], None)
        .unwrap();
    w.sql("UPDATE host_secrets SET ciphertext = x'00'");
    w.writes(1, "Hello").await;
    w.recorder.on_response(response(1, "Hello")).await;
    assert_eq!(w.live_text(), "");
    assert!(w.store.live.of_owner(OWNER).is_empty(), "off for the run");
    // The next reply of the run has none either, and the answer is on the log as ever.
    w.writes(2, "Again").await;
    assert!(!w.is_live(2));
    assert_eq!(w.recorder.stats().failures, 0);
}

#[tokio::test]
async fn the_end_of_an_answer_waits_at_most_two_seconds_for_masking() {
    let w = world();
    w.writes(1, "Hello").await;
    // Masking that never ends.
    let slow = w.recorder.take_live(1).unwrap();
    let reply = slow.reply.clone();
    let slow = Exchange {
        reply: slow.reply,
        masking: tokio::spawn(std::future::pending()),
    };
    tokio::time::pause();
    let before = tokio::time::Instant::now();
    slow.finish(false).await;
    assert!(before.elapsed() >= LIVE_WAIT && before.elapsed() < LIVE_WAIT * 2);
    assert_eq!(reply.state(), ReplyState::Dropped);
}

#[derive(Clone, Default)]
struct Capture(Arc<Mutex<Vec<u8>>>);

impl std::io::Write for Capture {
    fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(b);
        Ok(b.len())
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

/// Every value of every table, as text.
fn stored(store: &SqliteWorkflowStore) -> String {
    use rusqlite::types::ValueRef;
    let connection = store.connection.lock().unwrap();
    let tables: Vec<String> = connection
        .prepare("SELECT name FROM sqlite_master WHERE type = 'table'")
        .unwrap()
        .query_map([], |r| r.get(0))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();
    let mut all = String::new();
    for table in tables {
        let mut statement = connection
            .prepare(&format!("SELECT * FROM \"{table}\""))
            .unwrap();
        let columns = statement.column_count();
        let mut rows = statement.query([]).unwrap();
        while let Some(row) = rows.next().unwrap() {
            for i in 0..columns {
                if let ValueRef::Text(b) | ValueRef::Blob(b) = row.get_ref(i).unwrap() {
                    all.push_str(&String::from_utf8_lossy(b));
                    all.push('\n');
                }
            }
        }
    }
    all
}

/// Every file below `dir`, as text.
fn on_disk(dir: &std::path::Path) -> String {
    let mut all = String::new();
    for entry in std::fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            all.push_str(&on_disk(&path));
        } else {
            all.push_str(&String::from_utf8_lossy(&std::fs::read(path).unwrap()));
        }
    }
    all
}

/// A reply that the output limit cuts off halfway, shown live and then gone.
#[tokio::test]
async fn live_text_is_never_stored() {
    use prost::Message;
    use tokio::net::{UnixListener, UnixStream};
    use vam_spec::v1::{InferenceRequest, ModelPreference};
    use vam_vsock::{split_payload, Frame, FrameType, StreamChunk};

    let logs = Capture::default();
    let subscriber = tracing_subscriber::fmt()
        .with_max_level(tracing::Level::TRACE)
        .with_ansi(false)
        .with_writer(logs.clone())
        .finish();
    let _guard = tracing::subscriber::set_default(subscriber);

    let w = world();
    let script = r#"{"id":"live","rules":[{"reply":{
        "pieces":["NEVER-STORED-","MARKER and more"],"delayMs":2400,
        "toolCall":{"name":"echo"},"stop":"length"}}]}"#;
    let server = Arc::new(server(&w, script));
    let dir = tempfile::tempdir().unwrap();
    let sock = dir.path().join("b.sock");
    let listener = UnixListener::bind(&sock).unwrap();
    tokio::spawn(async move {
        if let Ok((stream, _)) = listener.accept().await {
            server.handle_connection(stream).await;
        }
    });
    let client = UnixStream::connect(&sock).await.unwrap();
    let (mut reader, mut writer) = tokio::io::split(client);
    let request = InferenceRequest {
        model_preference: Some(ModelPreference {
            provider: "mock".into(),
            model_name: "mock-model".into(),
            ..Default::default()
        }),
        messages: vec![message("system", "SYS"), user("mock-script:live go")],
        tools: vec![ToolSpec {
            name: "echo".into(),
            ..Default::default()
        }],
        context_hint: None,
    };
    let mut payload = Vec::new();
    request.encode(&mut payload).unwrap();
    let mut live = feed(&w);
    for frame in split_payload(&payload, 5, FrameType::StreamInference) {
        frame.write_to(&mut writer).await.unwrap();
    }
    let shown = drain_until(&mut live, "NEVER-STORED-").await;
    assert!(shown, "it was live");
    loop {
        let frame = Frame::read_from(&mut reader).await.unwrap();
        if StreamChunk::decode(&frame.payload).unwrap().end_of_message {
            break;
        }
    }
    assert_eq!(w.live_text(), "", "dropped with the failure");
    assert!(!stored(&w.store).contains("NEVER-STORED"), "database");
    assert!(!on_disk(w.dir.path()).contains("NEVER-STORED"), "files");
    let logs = String::from_utf8_lossy(&logs.0.lock().unwrap()).into_owned();
    assert!(!logs.contains("NEVER-STORED"), "logs: {logs}");
    assert!(!format!("{:?}", w.store.live).contains("NEVER-STORED"));
}

/// Reads `feed` until a live piece holds `text`.
async fn drain_until(feed: &mut Feed, text: &str) -> bool {
    let wait = std::time::Duration::from_secs(2);
    while let Ok(Some(frame)) = tokio::time::timeout(wait, feed.next()).await {
        if let Frame::Reply { .. } = frame {
            assert!(
                !format!("{frame:?}").contains(text),
                "Debug hides the words"
            );
            if String::from_utf8_lossy(&frame.encode()).contains(text) {
                return true;
            }
        }
    }
    false
}
