use std::sync::atomic::AtomicBool;
use std::sync::Mutex;

use axum::body::Body;
use axum::http::{Method, Request};
use http_body_util::BodyExt;
use prost_types::value::Kind;
use tower::ServiceExt;
use vam_spec::v1::{CapabilityManifest, ErrorStatus, IdentityRequirement, ToolExport, ToolResult};

use super::*;

pub(super) const PERSON: &str = "u1";
pub(super) const AGENT: &str = "urn:vam:agent:local.vam.dev/acme/assistant";
pub(super) const ID_A: &str = "f_01HZZZZZZZZZZZZZZZZZZZZZZA";
pub(super) const ID_B: &str = "f_01HZZZZZZZZZZZZZZZZZZZZZZB";
pub(super) const AT: &str = "2026-12-29T10:00:00.000Z";

pub(super) type Reply = Result<InvokeResponse, tonic::Status>;
pub(super) type Seen = Arc<Mutex<Vec<InvokeRequest>>>;

fn response(output: Option<Value>, error: Option<&str>) -> Reply {
    Ok(InvokeResponse {
        result: Some(ToolResult {
            output: output.and_then(|v| crate::playbook_activation::json_to_struct(&v)),
            error: error.map(|message| ErrorStatus {
                code: 1,
                message: message.to_string(),
                ..Default::default()
            }),
        }),
        ..Default::default()
    })
}

pub(super) fn done(output: Value) -> Reply {
    response(Some(output), None)
}

pub(super) fn said(message: &str) -> Reply {
    response(None, Some(message))
}

/// A fact as the service's `list` answers it.
pub(super) fn fact(id: &str, text: &str) -> Value {
    json!({
        "id": id, "kind": "fact", "scope": "agent", "text": text, "category": "preference",
        "agent_urn": AGENT, "pinned": false, "saved_at": AT,
    })
}

/// Approves a memory service that exports `tools`; `secrets` are asked for by `erase`, as the
/// manifest of a node with an embedding model does.
pub(super) fn approve(store: &SqliteWorkflowStore, tools: &[&str], secrets: &[&str]) {
    let manifest = CapabilityManifest {
        broker_id: MEMORY_BROKER.into(),
        trust_tier: 2,
        tools: tools
            .iter()
            .map(|name| ToolExport {
                tool_name: (*name).into(),
                side_effect: SideEffectClass::MutableLocal as i32,
                required_secrets: secrets.iter().map(|s| (*s).into()).collect(),
                ..Default::default()
            })
            .collect(),
        identity_requirement: Some(IdentityRequirement {
            tenant_id: true,
            user_id: true,
            agent: true,
            ..Default::default()
        }),
        // As the service's manifest does: every call but `remember` is vamd's alone.
        labels: [(
            crate::hsp_registry::HOST_ONLY_LABEL.to_string(),
            tools
                .iter()
                .filter(|name| **name != "remember")
                .copied()
                .collect::<Vec<_>>()
                .join(","),
        )]
        .into(),
        ..Default::default()
    };
    store.upsert_hsp_broker_approval(&manifest).unwrap();
}

pub(super) const TOOLS: [&str; 5] = ["remember", "recall", "erase", "list", "change"];

pub(super) fn new_store() -> Arc<SqliteWorkflowStore> {
    let store = SqliteWorkflowStore::in_memory().unwrap();
    store.initialize_catalog_schema().unwrap();
    store.create_user(PERSON, PERSON).unwrap();
    Arc::new(store)
}

/// Stands a memory service up for `store`: approved, listening, and `script` answers every call.
pub(super) fn serve(
    store: &SqliteWorkflowStore,
    script: impl Fn(&InvokeRequest) -> Reply + Send + Sync + 'static,
) -> (Seen, tempfile::TempDir) {
    approve(store, &TOOLS, &[]);
    let dir = tempfile::tempdir().unwrap();
    let seen: Seen = Arc::default();
    let log = seen.clone();
    let broker = crate::hsp_echo::ScriptedInvokeBroker::new(move |request| {
        log.lock().unwrap().push(request.clone());
        script(request)
    });
    let (socket, _task) =
        crate::hsp_echo::spawn_scripted_invoke_unix(dir.path().join("memory.sock"), broker)
            .unwrap();
    listen_at(store, socket);
    (seen, dir)
}

fn listen_at(store: &SqliteWorkflowStore, socket: std::path::PathBuf) {
    store
        .set_hsp_broker_endpoint(MEMORY_BROKER, &HspEndpoint::Unix(socket))
        .unwrap();
}

fn endpoint(store: &SqliteWorkflowStore) -> HspEndpoint {
    usable_service(store).unwrap().expect("a usable service")
}

pub(super) fn sql(store: &SqliteWorkflowStore, statement: &str) {
    store
        .connection
        .lock()
        .unwrap()
        .execute_batch(statement)
        .unwrap();
}

/// The removals that are written down and not finished.
pub(super) fn records(store: &SqliteWorkflowStore) -> i64 {
    store
        .connection
        .lock()
        .unwrap()
        .query_row("SELECT COUNT(*) FROM memory_note_removals", [], |r| {
            r.get(0)
        })
        .unwrap()
}

fn ask_all() -> ListAsk {
    ListAsk {
        page_size: 50,
        ..Default::default()
    }
}

async fn list(
    store: &SqliteWorkflowStore,
    ask: &ListAsk,
    limit: Duration,
) -> Result<Page, Refusal> {
    read_page(store, endpoint(store), PERSON, ask, limit).await
}

async fn write(
    store: &SqliteWorkflowStore,
    write: Write,
    limit: Duration,
) -> Result<Done, Refusal> {
    let digest = request_digest("k", "r", "t", b"");
    send_write(store, endpoint(store), PERSON, &write, digest, limit).await
}

const SOON: Duration = Duration::from_secs(5);

fn change() -> Write {
    Write::Change {
        id: ID_A.into(),
        text: Some("Reports go to the blue desk".into()),
        pinned: None,
        scope: None,
    }
}

fn delete() -> Write {
    Write::Delete { id: ID_A.into() }
}

/// What the service answers when all goes well.
pub(super) fn well(request: &InvokeRequest) -> Reply {
    let args = crate::playbook_activation::struct_to_json(request.args.as_ref().unwrap());
    match request.tool_name.as_str() {
        "list" => done(json!({ "memories": [fact(ID_A, "Reports go to the desk")] })),
        "change" => done(json!({
            "result": format!("Remembered {ID_B} (personal), replaced {ID_A} (personal)"),
            "memory": fact(ID_B, "Reports go to the blue desk"),
        })),
        _ if args.get("id").is_some() => done(json!({
            "deleted": 2, "result": format!("Forgot {ID_A} (personal)"),
        })),
        _ => done(json!({ "deleted": 3 })),
    }
}

#[tokio::test]
async fn an_older_approval_is_no_service() {
    let store = new_store();
    assert_eq!(usable_service(&store), Ok(None), "none at all");
    let socket = std::path::PathBuf::from("/nowhere/memory.sock");
    for tools in [
        &["remember", "recall", "erase", "suggest"][..],
        &["remember", "erase", "list"],
        &["remember", "erase", "change"],
    ] {
        approve(&store, tools, &[]);
        listen_at(&store, socket.clone());
        assert_eq!(usable_service(&store), Ok(None), "{tools:?}");
    }
    approve(&store, &TOOLS, &[]);
    assert!(usable_service(&store).unwrap().is_some());
    // Disabled, or never registered: not usable.
    store.disable_hsp_broker_approval(MEMORY_BROKER).unwrap();
    assert_eq!(usable_service(&store), Ok(None));
    let other = new_store();
    approve(&other, &TOOLS, &[]);
    assert_eq!(usable_service(&other), Ok(None), "no address");
}

#[tokio::test]
async fn an_unreadable_approval_is_not_no_service() {
    let store = new_store();
    approve(&store, &TOOLS, &[]);
    listen_at(&store, "/nowhere/memory.sock".into());
    sql(
        &store,
        "UPDATE hsp_broker_approvals SET manifest_json = 'not a manifest'",
    );
    assert_eq!(usable_service(&store), Err(Refusal::Storage));
    sql(&store, "DROP TABLE hsp_broker_approvals");
    assert_eq!(usable_service(&store), Err(Refusal::Storage));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_wrong_answer_is_unavailable() {
    let reply: Arc<Mutex<Option<Reply>>> = Arc::default();
    let next = reply.clone();
    let store = new_store();
    let _service = serve(&store, move |_| next.lock().unwrap().clone().unwrap());
    let answers = |answer: Reply| *reply.lock().unwrap() = Some(answer);

    answers(done(json!({ "memories": [fact(ID_A, "a")] })));
    assert_eq!(
        list(&store, &ask_all(), SOON).await.unwrap().memories.len(),
        1
    );

    // Each field of a row, wrong or missing.
    let mut rows = Vec::new();
    for name in [
        "id",
        "kind",
        "scope",
        "text",
        "category",
        "agent_urn",
        "pinned",
        "saved_at",
    ] {
        let mut row = fact(ID_A, "a");
        row.as_object_mut().unwrap().remove(name);
        rows.push(row);
    }
    for (name, value) in [
        ("id", json!("f_short")),
        ("id", json!(1)),
        ("kind", json!("episode")),
        ("kind", json!("message")),
        ("scope", json!("space")),
        ("text", json!(7)),
        ("category", json!("")),
        ("agent_urn", json!("")),
        ("pinned", json!("no")),
        ("saved_at", json!("yesterday")),
        ("saved_at", json!("2026-12-29T10:00:00+02:00")),
        ("last_used_at", json!("soon")),
        ("last_used_at", Value::Null),
    ] {
        let mut row = fact(ID_A, "a");
        row[name] = value;
        rows.push(row);
    }
    // A message is never pinned and never in About you.
    for (name, value) in [("pinned", json!(true)), ("scope", json!("about_you"))] {
        let mut row = fact(ID_A, "a");
        row["kind"] = json!("message");
        row.as_object_mut().unwrap().remove("category");
        row[name] = value;
        rows.push(row);
    }
    let mut shapes: Vec<Value> = rows
        .into_iter()
        .map(|row| json!({ "memories": [fact(ID_B, "b"), row] }))
        .collect();
    shapes.extend([
        json!({}),
        json!({ "memories": {} }),
        json!({ "memories": ["f"] }),
        json!({ "memories": [], "next": {} }),
        json!({ "memories": [], "next": { "at": "then", "id": ID_A } }),
        json!({ "memories": [], "next": { "at": AT, "id": "x" } }),
    ]);
    for shape in shapes {
        answers(done(shape.clone()));
        let got = list(&store, &ask_all(), SOON).await;
        assert_eq!(got, Err(Refusal::Unavailable), "{shape}");
    }
    // More rows than were asked for.
    let one = ListAsk {
        page_size: 1,
        ..Default::default()
    };
    answers(done(
        json!({ "memories": [fact(ID_A, "a"), fact(ID_B, "b")] }),
    ));
    assert_eq!(list(&store, &one, SOON).await, Err(Refusal::Unavailable));
    for answer in [
        said("memory_bad_request: `list` takes no such argument"),
        said("memory_scope_refused: no"),
        response(None, None),
        Ok(InvokeResponse::default()),
        Err(tonic::Status::internal("broken")),
    ] {
        answers(answer);
        let got = list(&store, &ask_all(), SOON).await;
        assert_eq!(got, Err(Refusal::Unavailable));
    }

    // A write with such an answer may have been made.
    for (asked, answer) in [
        (change(), done(json!({ "result": "Pinned x" }))),
        (change(), done(json!({ "memory": fact(ID_A, "a") }))),
        (
            change(),
            done(json!({ "result": "Saved", "memory": fact(ID_A, "a") })),
        ),
        (change(), response(None, None)),
        (
            delete(),
            done(json!({ "result": format!("Forgot {ID_A} (personal)") })),
        ),
        (delete(), done(json!({ "deleted": 1 }))),
        (
            delete(),
            done(json!({ "deleted": 1.5, "result": format!("Forgot {ID_A} (personal)") })),
        ),
        (
            Write::DeleteList { agent: None },
            done(json!({ "deleted": -1 })),
        ),
        (
            Write::DeleteList { agent: None },
            done(json!({ "deleted": "1" })),
        ),
    ] {
        answers(answer);
        let got = write(&store, asked.clone(), SOON).await;
        assert_eq!(got, Err(Refusal::MayHaveChanged), "{asked:?}");
    }
    // A refusal that is a fault of the call removed nothing and is no 400 of the person's.
    for message in [
        "memory_bad_request: `change` takes no such argument",
        "memory_scope_refused: the caller has no valid tenant",
    ] {
        answers(said(message));
        assert_eq!(
            write(&store, change(), SOON).await,
            Err(Refusal::Unavailable)
        );
    }
    answers(said(MESSAGE_NOT_CHANGED));
    assert_eq!(
        write(&store, change(), SOON).await,
        Err(Refusal::BadRequest("a message can't be changed"))
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn the_stamp_holds_the_person_and_one_agent() {
    let store = new_store();
    let (seen, _dir) = serve(&store, well);
    let one = ListAsk {
        agent: Some(AGENT.into()),
        ..ask_all()
    };
    list(&store, &ask_all(), SOON).await.unwrap();
    list(&store, &one, SOON).await.unwrap();
    for asked in [
        change(),
        delete(),
        Write::DeleteList {
            agent: Some(AGENT.into()),
        },
        Write::DeleteList { agent: None },
    ] {
        write(&store, asked, SOON).await.unwrap();
    }
    let seen = seen.lock().unwrap();
    let calls: Vec<(&str, &str)> = seen
        .iter()
        .map(|r| {
            let caller = r.caller_context.as_ref().unwrap();
            (r.tool_name.as_str(), caller.agent_urn.as_str())
        })
        .collect();
    assert_eq!(
        calls,
        [
            ("list", ALL_AGENTS),
            ("list", AGENT),
            ("change", ALL_AGENTS),
            ("erase", ALL_AGENTS),
            ("erase", AGENT),
            ("erase", ALL_AGENTS),
        ]
    );
    for request in seen.iter() {
        let mut caller = request.caller_context.clone().unwrap();
        assert_eq!(
            std::mem::take(&mut caller.tenant_id),
            vam_telemetry::current_tenant_id().as_str()
        );
        assert_eq!(std::mem::take(&mut caller.user_id), PERSON);
        caller.agent_urn.clear();
        assert_eq!(caller, CallerContext::default(), "all else is empty");
        assert!(request.run_id.is_empty() && request.session_id.is_empty());
        assert!(request.run_grant.is_none());
        // The person is in the stamp alone, never in the arguments.
        let args = request.args.as_ref().unwrap();
        for value in args.fields.values() {
            assert_ne!(value.kind, Some(Kind::StringValue(PERSON.into())));
        }
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn no_key_goes_with_a_route() {
    let store = new_store();
    let (seen, _dir) = serve(&store, well);
    // A node with an embedding model: its manifest asks for the key on `erase`.
    let socket = endpoint(&store);
    approve(&store, &TOOLS, &["embedding-api-key"]);
    store
        .set_hsp_broker_endpoint(MEMORY_BROKER, &socket)
        .unwrap();
    list(&store, &ask_all(), SOON).await.unwrap();
    write(&store, change(), SOON).await.unwrap();
    write(&store, delete(), SOON).await.unwrap();
    let seen = seen.lock().unwrap();
    assert_eq!(seen.len(), 3);
    assert!(seen.iter().all(|r| r.resolved_secrets.is_empty()));
}

#[test]
fn another_request_is_another_key() {
    let same = request_digest("k", "PATCH", ID_A, br#"{"pinned":true}"#);
    assert_eq!(
        same,
        request_digest("k", "PATCH", ID_A, br#"{"pinned":true}"#)
    );
    assert_eq!(same.len(), 64);
    let others = [
        request_digest("j", "PATCH", ID_A, br#"{"pinned":true}"#),
        request_digest("k", "DELETE", ID_A, br#"{"pinned":true}"#),
        request_digest("k", "PATCH", ID_B, br#"{"pinned":true}"#),
        request_digest("k", "PATCH", ID_A, br#"{"pinned":false}"#),
        // Where one part ends and the next begins is part of the request.
        request_digest("kP", "ATCH", ID_A, br#"{"pinned":true}"#),
        request_digest("k", "PATCH", &format!("{ID_A}{{"), br#""pinned":true}"#),
    ];
    for other in others {
        assert_ne!(same, other);
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn an_unfinished_removal_is_unavailable() {
    let reply: Arc<Mutex<Option<Reply>>> = Arc::default();
    let next = reply.clone();
    let store = new_store();
    let _service = serve(&store, move |_| next.lock().unwrap().clone().unwrap());
    let answers = |answer: Reply| *reply.lock().unwrap() = Some(answer);

    // The service could not take the words off the disk: the removal stays written down.
    answers(said("memory_unavailable: the memory store failed"));
    for asked in [change(), delete(), Write::DeleteList { agent: None }] {
        let before = records(&store);
        let got = write(&store, asked, SOON).await;
        assert_eq!(got, Err(Refusal::MayHaveChanged));
        assert_eq!(records(&store), before + 1);
    }
    sql(&store, "DELETE FROM memory_note_removals");
    // A refusal removed nothing.
    answers(said("memory_not_found: no such fact"));
    assert_eq!(write(&store, delete(), SOON).await, Err(Refusal::NotFound));
    assert_eq!(records(&store), 0);
    // vamd can't drop the saved machines: the answer is not given as done.
    answers(done(
        json!({ "deleted": 2, "result": format!("Forgot {ID_A} (personal)") }),
    ));
    sql(&store, "DROP TABLE run_suspend");
    let got = write(&store, delete(), SOON).await;
    assert_eq!(got, Err(Refusal::MayHaveChanged));
    assert_eq!(records(&store), 1);
    // And with nowhere to write the removal down, nothing is sent.
    sql(&store, "DROP TABLE memory_note_removals");
    assert_eq!(write(&store, delete(), SOON).await, Err(Refusal::Storage));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_slow_service_is_unavailable() {
    assert_eq!(LIST_LIMIT, Duration::from_secs(10));
    assert_eq!(WRITE_LIMIT, Duration::from_secs(30));
    let store = new_store();
    approve(&store, &TOOLS, &[]);
    let dir = tempfile::tempdir().unwrap();
    let (socket, _task) =
        crate::hsp_echo::spawn_hanging_echo_unix(dir.path().join("hang.sock")).unwrap();
    listen_at(&store, socket);
    let limit = Duration::from_millis(300);
    let started = Instant::now();
    assert_eq!(
        list(&store, &ask_all(), limit).await,
        Err(Refusal::Unavailable)
    );
    assert_eq!(
        write(&store, delete(), limit).await,
        Err(Refusal::MayHaveChanged)
    );
    assert!(started.elapsed() < Duration::from_secs(5));
    assert_eq!(records(&store), 1, "it may still be at it");

    // Stopped: nothing leaves, so nothing is written down.
    sql(&store, "DELETE FROM memory_note_removals");
    listen_at(&store, dir.path().join("gone.sock"));
    assert_eq!(
        write(&store, delete(), SOON).await,
        Err(Refusal::Unavailable)
    );
    assert_eq!(
        list(&store, &ask_all(), SOON).await,
        Err(Refusal::Unavailable)
    );
    assert_eq!(records(&store), 0);
}

#[tokio::test(flavor = "multi_thread")]
async fn only_a_refusal_says_that_nothing_changed() {
    let reply: Arc<Mutex<Option<Reply>>> = Arc::default();
    let next = reply.clone();
    let store = new_store();
    let _service = serve(&store, move |_| next.lock().unwrap().clone().unwrap());
    for (words, refusal, kept) in [
        (
            "memory_unavailable: the memory store failed",
            Refusal::MayHaveChanged,
            1,
        ),
        ("memory_internal: no", Refusal::MayHaveChanged, 1),
        ("words of no kind", Refusal::MayHaveChanged, 1),
        (
            "memory_bad_request: `id` is missing",
            Refusal::Unavailable,
            0,
        ),
        ("memory_scope_refused: no person", Refusal::Unavailable, 0),
        // It ran nothing.
        (BEING_PREPARED, Refusal::Unavailable, 0),
    ] {
        sql(&store, "DELETE FROM memory_note_removals");
        *reply.lock().unwrap() = Some(said(words));
        let got = write(&store, delete(), SOON).await;
        assert_eq!(got, Err(refusal), "{words}");
        assert_eq!(records(&store), kept, "{words}");
    }
    // The words the service has for it.
    let service = include_str!("../../../../../brokers/vam-memory/src/error.rs");
    assert!(service.contains(BEING_PREPARED));
}

#[tokio::test(flavor = "multi_thread")]
async fn being_prepared_after_a_second_try_may_have_changed() {
    let calls = Arc::new(Mutex::new(0));
    let count = calls.clone();
    let store = new_store();
    // The first try ends like a lost connection, so the call is sent again.
    let _service = serve(&store, move |_| {
        let mut calls = count.lock().unwrap();
        *calls += 1;
        match *calls {
            1 => Err(tonic::Status::unknown("Unknown")),
            _ => said(BEING_PREPARED),
        }
    });
    let got = write(&store, delete(), SOON).await;
    assert_eq!(*calls.lock().unwrap(), 2);
    assert_eq!(got, Err(Refusal::MayHaveChanged));
    assert_eq!(records(&store), 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_list_delete_that_took_none_changes_nothing() {
    let root = tempfile::tempdir().unwrap();
    let (store, dirs) = crate::suspend::tests::waiting_runs(root.path());
    sql(
        &store,
        "INSERT OR REPLACE INTO run_hook_context (run_id, text, created_at, suggested) \
         VALUES ('run-a', '', 0, 'a line')",
    );
    let noted = || -> String {
        let connection = store.connection.lock().unwrap();
        let row = "SELECT suggested FROM run_hook_context WHERE run_id = 'run-a'";
        connection.query_row(row, [], |r| r.get(0)).unwrap()
    };
    let deleted = Arc::new(Mutex::new(0));
    let count = deleted.clone();
    let _service = serve(&store, move |_| {
        done(json!({ "deleted": *count.lock().unwrap() }))
    });
    let list = || async {
        let write = Write::DeleteList { agent: None };
        let digest = request_digest("k", "r", "t", b"");
        send_write(&store, endpoint(&store), "alice", &write, digest, SOON).await
    };
    assert_eq!(list().await, Ok(Done::Deleted(0)));
    assert_eq!(noted(), "a line");
    assert!(dirs[0].exists());
    assert_eq!(records(&store), 0);
    // A repeat of a delete that took some gives the first count, so it still cleans.
    *deleted.lock().unwrap() = 2;
    assert_eq!(list().await, Ok(Done::Deleted(2)));
    assert_eq!(noted(), "");
    assert!(!dirs[0].exists() && dirs[1].exists());
}

/// A listener whose queue is full gives a new connection no answer at all, so the dial hangs.
#[cfg(target_os = "linux")]
#[tokio::test(start_paused = true)]
async fn a_dial_that_hangs_is_within_the_limit() {
    let store = new_store();
    approve(&store, &TOOLS, &[]);
    let socket = tokio::net::TcpSocket::new_v4().unwrap();
    socket.bind("127.0.0.1:0".parse().unwrap()).unwrap();
    let listener = socket.listen(0).unwrap();
    let address = listener.local_addr().unwrap();
    let _fills_the_queue = std::net::TcpStream::connect(address).unwrap();
    store
        .set_hsp_broker_endpoint(MEMORY_BROKER, &HspEndpoint::Tcp(address))
        .unwrap();
    let app = app(&store);
    for (method, uri, body) in four() {
        let limit = Duration::from_secs(if method == "GET" { 10 } else { 30 });
        let started = Instant::now();
        let answer = send(&app, MINE, method, &uri, Some("k"), body).await;
        let waited = started.elapsed();
        assert!(
            waited >= limit && waited < limit + Duration::from_secs(1),
            "{method}: {waited:?}"
        );
        assert_refused(&answer, 503, "memory_unavailable", true, method);
        // Nothing left the host, so nothing may have been made.
        let message = answer.body["message"].as_str().unwrap();
        assert!(!message.contains("may have been made"), "{message}");
    }
    assert_eq!(records(&store), 0);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_client_that_goes_away_cuts_off_nothing() {
    let (reached, at_service) = std::sync::mpsc::channel();
    let (open, gate) = std::sync::mpsc::channel::<()>();
    let gate = Mutex::new(gate);
    let store = new_store();
    let _service = serve(&store, move |request| {
        reached.send(()).unwrap();
        gate.lock().unwrap().recv_timeout(SOON).unwrap();
        well(request)
    });
    let call = tokio::spawn(write_apart(
        store.clone(),
        endpoint(&store),
        PERSON.into(),
        delete(),
        "digest".into(),
        WRITE_LIMIT,
    ));
    at_service.recv_timeout(SOON).unwrap();
    assert_eq!(records(&store), 1);
    call.abort();
    assert!(call.await.unwrap_err().is_cancelled());
    open.send(()).unwrap();
    // The answer is still read, and the record goes.
    let started = Instant::now();
    while records(&store) > 0 {
        assert!(started.elapsed() < SOON, "the removal was cut off");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

// ---- the routes ----

const MINE: &str = "vam_sk_mine";
const OTHERS: &str = "vam_sk_others";
const NARROW: &str = "vam_sk_narrow";
const OTHER: &str = "u2";

/// The node's router over `store`, with two people who may write runs and a key of the first one that
/// may not.
pub(super) fn app(store: &Arc<SqliteWorkflowStore>) -> Router {
    store.create_user(OTHER, OTHER).unwrap();
    for (secret, user, scopes) in [
        (MINE, PERSON, &["runs:write"][..]),
        (OTHERS, OTHER, &["runs:write", "users:admin"]),
        (NARROW, PERSON, &["sessions:write"]),
    ] {
        let scopes: Vec<String> = scopes.iter().map(|s| (*s).to_string()).collect();
        let principal = format!("User::\"{user}\"");
        store
            .create_api_key_owned(secret, secret, secret, &principal, &scopes, user)
            .unwrap();
    }
    let (manager, _rx) = crate::manager::SessionManager::new(
        store.clone(),
        Arc::new(vam_core::CidAllocator::default()),
        Arc::new(|_vm_id, _cid| -> Box<dyn vam_core::Vmm> { unreachable!("no VM here") }),
    );
    let state = AppState {
        store: store.clone(),
        vault: crate::secrets::SecretsVault::for_tests(store.clone()),
        manager,
        pdp: Arc::new(crate::api::ControlPlanePdp::new().unwrap()),
        listen_addr: "127.0.0.1:0".into(),
        draining: Arc::new(AtomicBool::new(false)),
        ready: Arc::new(AtomicBool::new(true)),
        e2e_mock_scripts: false,
    };
    crate::api::router(state)
}

pub(super) struct Answer {
    pub status: u16,
    pub headers: HeaderMap,
    pub body: Value,
}

pub(super) async fn send(
    app: &Router,
    secret: &str,
    method: &str,
    uri: &str,
    key: Option<&str>,
    body: &str,
) -> Answer {
    let mut request = Request::builder()
        .method(Method::from_bytes(method.as_bytes()).unwrap())
        .uri(uri)
        .header("authorization", format!("Bearer {secret}"));
    if let Some(key) = key {
        request = request.header("idempotency-key", key);
    }
    let request = request.body(Body::from(body.to_string())).unwrap();
    let answer = app.clone().oneshot(request).await.unwrap();
    let status = answer.status().as_u16();
    let headers = answer.headers().clone();
    let bytes = answer.into_body().collect().await.unwrap().to_bytes();
    Answer {
        status,
        headers,
        body: serde_json::from_slice(&bytes).unwrap_or(Value::Null),
    }
}

const LIST: &str = "/v1/me/memories";

fn one(id: &str) -> String {
    format!("/v1/me/memories/{id}")
}

/// The four routes, each asked rightly.
fn four() -> [(&'static str, String, &'static str); 4] {
    [
        ("GET", LIST.to_string(), ""),
        ("PATCH", one(ID_A), r#"{"pinned":true}"#),
        ("DELETE", one(ID_A), ""),
        ("DELETE", format!("{LIST}?scope=about_you"), ""),
    ]
}

fn assert_refused(answer: &Answer, status: u16, code: &str, retryable: bool, asked: &str) {
    assert_eq!(answer.status, status, "{asked}: {}", answer.body);
    assert_eq!(answer.body["code"], code, "{asked}");
    assert_eq!(answer.body["retryable"], retryable, "{asked}");
    let message = answer.body["message"].as_str().unwrap();
    assert!(
        message.starts_with(&format!("{code}: ")),
        "{asked}: {message}"
    );
}

/// A store with a service that answers `well`, its routes, and what it was sent.
fn node() -> (Arc<SqliteWorkflowStore>, Router, Seen, tempfile::TempDir) {
    let store = new_store();
    let (seen, dir) = serve(&store, well);
    let app = app(&store);
    (store, app, seen, dir)
}

fn args(request: &InvokeRequest) -> Value {
    crate::playbook_activation::struct_to_json(request.args.as_ref().unwrap())
}

#[tokio::test(flavor = "multi_thread")]
async fn the_scope_is_needed() {
    let (_store, app, seen, _dir) = node();
    for (method, uri, body) in four() {
        let answer = send(&app, NARROW, method, &uri, Some("k"), body).await;
        assert_eq!(answer.status, 403, "{method} {uri}: {}", answer.body);
        assert_eq!(answer.body["code"], "PermissionDenied");
    }
    assert!(seen.lock().unwrap().is_empty());
    for (method, uri, body) in four() {
        let answer = send(&app, MINE, method, &uri, Some("k"), body).await;
        assert_eq!(answer.status, 200, "{method} {uri}: {}", answer.body);
    }
    assert_eq!(seen.lock().unwrap().len(), 4);
}

#[tokio::test(flavor = "multi_thread")]
async fn the_key_is_needed() {
    let (_store, app, seen, _dir) = node();
    for (method, uri, body) in four().into_iter().skip(1) {
        for key in [None, Some("  ")] {
            // Before the request is read: a wrong one gets the same.
            for (uri, body) in [(uri.clone(), body), (format!("{uri}&x=1"), "{")] {
                let answer = send(&app, MINE, method, &uri, key, body).await;
                assert_eq!(answer.status, 400, "{method} {uri}: {}", answer.body);
                let message = answer.body["message"].as_str().unwrap();
                assert!(message.contains("Idempotency-Key"), "{message}");
                assert_eq!(answer.body["code"], "InvalidArgument");
            }
        }
    }
    // Reading needs none.
    assert_eq!(send(&app, MINE, "GET", LIST, None, "").await.status, 200);
    assert_eq!(seen.lock().unwrap().len(), 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn wrong_filters_are_refused() {
    let (_store, app, seen, _dir) = node();
    let long = "a".repeat(501);
    let reads = [
        "colour=red".to_string(),
        "kind=nothing".into(),
        "kind=".into(),
        "scope=space".into(),
        "scope=".into(),
        "agentUrn=urn:vam:host:me".into(),
        "agentUrn=".into(),
        "agentUrn=urn:vam:run:x".into(),
        format!("scope=about_you&agentUrn={AGENT}"),
        "scope=agent&scope=agent".into(),
        "q=a&q=b".into(),
        "pageSize=-1".into(),
        "pageSize=many".into(),
        format!("q={long}"),
        "userId=u2".into(),
    ];
    for query in reads {
        let answer = send(&app, MINE, "GET", &format!("{LIST}?{query}"), None, "").await;
        assert_refused(&answer, 400, "memory_bad_request", false, &query);
        let message = answer.body["message"].as_str().unwrap();
        for value in ["red", "nothing", "urn:vam:host:me", "u2", "about_you&"] {
            assert!(!message.contains(value), "{query}: {message}");
        }
    }
    for query in [
        "".to_string(),
        "scope=agent".into(),
        "scope=all".into(),
        format!("agentUrn={AGENT}&scope=about_you"),
        format!("agentUrn={AGENT}&kind=message"),
        format!("agentUrn={AGENT}&q=desk"),
        "scope=about_you&q=".into(),
        "scope=about_you&scope=about_you".into(),
        "agentUrn=urn:vam:host:me".into(),
        format!("agentUrn={AGENT}&agentUrn={AGENT}"),
    ] {
        let uri = format!("{LIST}?{query}");
        let answer = send(&app, MINE, "DELETE", &uri, Some("k"), "").await;
        assert_refused(&answer, 400, "memory_bad_request", false, &query);
    }
    // The routes of one memory take no query at all.
    for (method, body) in [("PATCH", r#"{"pinned":true}"#), ("DELETE", "")] {
        let uri = format!("{}?force=true", one(ID_A));
        let answer = send(&app, MINE, method, &uri, Some("k"), body).await;
        assert_refused(&answer, 400, "memory_bad_request", false, method);
    }
    assert!(seen.lock().unwrap().is_empty(), "nothing was sent");

    // What is taken, and how it reaches the service.
    let longest = "a".repeat(500);
    for query in [
        "".to_string(),
        "scope=agent&kind=fact&q=%20&pageToken=".into(),
        format!("scope=about_you&q=+{longest}+"),
        format!("agentUrn={AGENT}&scope=agent&kind=message"),
    ] {
        let answer = send(&app, MINE, "GET", &format!("{LIST}?{query}"), None, "").await;
        assert_eq!(answer.status, 200, "{query}: {}", answer.body);
    }
    let seen = seen.lock().unwrap();
    let asked: Vec<Value> = seen.iter().map(args).collect();
    assert_eq!(
        asked,
        [
            json!({ "page_size": 50.0 }),
            json!({ "page_size": 50.0, "scope": "agent", "kind": "fact" }),
            json!({ "page_size": 50.0, "scope": "about_you", "q": longest }),
            json!({ "page_size": 50.0, "scope": "agent", "kind": "message" }),
        ]
    );
    assert_eq!(seen[3].caller_context.as_ref().unwrap().agent_urn, AGENT);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_page_is_at_most_100() {
    let (_store, app, seen, _dir) = node();
    for (query, size) in [
        ("", 50),
        ("?pageSize=0", 50),
        ("?pageSize=1", 1),
        ("?pageSize=100", 100),
        ("?pageSize=101", 100),
        ("?pageSize=1000000", 100),
    ] {
        let uri = format!("{LIST}{query}");
        assert_eq!(send(&app, MINE, "GET", &uri, None, "").await.status, 200);
        let asked = args(seen.lock().unwrap().last().unwrap());
        assert_eq!(asked["page_size"], f64::from(size), "{query}");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_foreign_token_shows_own_rows_only() {
    let store = new_store();
    let (seen, _dir) = serve(&store, |request| {
        done(json!({
            "memories": [fact(ID_A, "mine")],
            "next": { "at": AT, "id": ID_A },
        }))
        .map(|mut answer| {
            // Another person's list is theirs: the service reads the stamp.
            if request.caller_context.as_ref().unwrap().user_id == OTHER {
                answer = done(json!({ "memories": [] })).unwrap();
            }
            answer
        })
    });
    let app = app(&store);
    let first = send(&app, MINE, "GET", &format!("{LIST}?pageSize=1"), None, "").await;
    let token = first.body["nextPageToken"].as_str().unwrap().to_string();
    // The token holds a time and an id, no words and no person.
    assert_eq!(token, paging::token(TOKEN_KIND, &[AT.into(), ID_A.into()]));
    let uri = format!("{LIST}?pageSize=1&pageToken={token}");
    let theirs = send(&app, OTHERS, "GET", &uri, None, "").await;
    assert_eq!(theirs.status, 200);
    assert_eq!(theirs.body["memories"], json!([]));
    assert_eq!(theirs.body["nextPageToken"], "");
    {
        let seen = seen.lock().unwrap();
        let caller = seen[1].caller_context.as_ref().unwrap();
        assert_eq!(caller.user_id, OTHER);
        assert_eq!(args(&seen[1])["before"], json!({ "at": AT, "id": ID_A }));
    }
    // A token of another list, or a changed one, is refused and reaches no service.
    let parts = |parts: &[&str]| {
        let parts: Vec<String> = parts.iter().map(|p| (*p).to_string()).collect();
        paging::token(TOKEN_KIND, &parts)
    };
    for token in [
        paging::token("runs", &[AT.into(), ID_A.into()]),
        "not-a-token".into(),
        token[..token.len() - 3].to_string(),
        parts(&[AT]),
        parts(&[AT, ID_A, "x"]),
        parts(&["then", ID_A]),
        parts(&[AT, "f_x"]),
        parts(&["'; --", ID_A]),
    ] {
        let uri = format!("{LIST}?pageToken={token}");
        let answer = send(&app, MINE, "GET", &uri, None, "").await;
        assert_refused(&answer, 400, "memory_bad_request", false, &token);
    }
    assert_eq!(seen.lock().unwrap().len(), 2);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_change_names_something_to_change() {
    let (_store, app, seen, _dir) = node();
    for body in [
        "",
        "{",
        "[]",
        "null",
        "{}",
        r#"{"category":"preference"}"#,
        r#"{"pinned":true,"userId":"u2"}"#,
        r#"{"text":"  "}"#,
        r#"{"text":7}"#,
        r#"{"text":null}"#,
        r#"{"pinned":"yes"}"#,
        r#"{"pinned":null}"#,
        r#"{"scope":"space"}"#,
        r#"{"scope":1}"#,
    ] {
        let answer = send(&app, MINE, "PATCH", &one(ID_A), Some("k"), body).await;
        assert_refused(&answer, 400, "memory_bad_request", false, body);
    }
    assert!(seen.lock().unwrap().is_empty());
    for (body, sent) in [
        (r#"{"text":"New words"}"#, json!({ "text": "New words" })),
        (r#"{"pinned":false}"#, json!({ "pinned": false })),
        (
            r#"{"scope":"about_you","pinned":true}"#,
            json!({ "scope": "about_you", "pinned": true }),
        ),
    ] {
        let answer = send(&app, MINE, "PATCH", &one(ID_A), Some("k"), body).await;
        assert_eq!(answer.status, 200, "{body}: {}", answer.body);
        assert_eq!(answer.body["id"], ID_B);
        let mut asked = args(seen.lock().unwrap().last().unwrap());
        assert_eq!(
            asked.as_object_mut().unwrap().remove("id"),
            Some(json!(ID_A))
        );
        assert_eq!(asked, sent, "{body}");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn an_address_in_a_text_or_a_search_is_only_text() {
    // The service of `node` names no egress domain.
    let (_store, app, seen, _dir) = node();
    let text = "Reports go to https://reports.example.com/weekly, not http://10.0.0.7/in";
    let body = json!({ "text": text }).to_string();
    let answer = send(&app, MINE, "PATCH", &one(ID_A), Some("k"), &body).await;
    assert_eq!(answer.status, 200, "{}", answer.body);
    assert_eq!(answer.body["id"], ID_B);
    assert_eq!(answer.body["text"], "Reports go to the blue desk");

    let uri = format!("{LIST}?q=http%3A%2F%2F10.0.0.7%2Fin");
    let answer = send(&app, MINE, "GET", &uri, None, "").await;
    assert_eq!(answer.status, 200, "{}", answer.body);
    assert_eq!(answer.body["available"], true);
    assert_eq!(answer.body["memories"][0]["id"], ID_A);

    let seen = seen.lock().unwrap();
    assert_eq!(args(&seen[0])["text"], text);
    assert_eq!(args(&seen[1])["q"], "http://10.0.0.7/in");
}

#[tokio::test(flavor = "multi_thread")]
async fn every_missing_id_answers_the_same() {
    let store = new_store();
    let (seen, _dir) = serve(&store, |_| said("memory_not_found: no such fact"));
    let app = app(&store);
    let mut bodies = Vec::new();
    // Unknown, gone, another person's, and ids of another shape.
    for id in [
        ID_A,
        ID_B,
        "f_short",
        "x",
        "f_01hzzzzzzzzzzzzzzzzzzzzzza",
        "%27%20OR%201%3D1",
        "f_01HZZZZZZZZZZZZZZZZZZZZZZA%2Fx",
        "%FF",
    ] {
        for (method, body) in [("PATCH", r#"{"pinned":true}"#), ("DELETE", "")] {
            let answer = send(&app, MINE, method, &one(id), Some("k"), body).await;
            assert_refused(&answer, 404, "memory_not_found", false, id);
            bodies.push(answer.body.to_string());
        }
    }
    bodies.dedup();
    assert_eq!(bodies.len(), 1, "{bodies:?}");
    // Only an id that has the shape of one reaches the service.
    assert_eq!(seen.lock().unwrap().len(), 4);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_space_fact_is_not_found() {
    // The stamp has no Space, so the service finds no Space fact by its id.
    let store = new_store();
    let (seen, _dir) = serve(&store, |request| {
        if request.tool_name == "list" {
            let mut row = fact(ID_A, "The Space's own");
            row["scope"] = json!("space");
            done(json!({ "memories": [row] }))
        } else {
            said("memory_not_found: no such fact")
        }
    });
    let app = app(&store);
    for (method, body) in [("PATCH", r#"{"scope":"agent"}"#), ("DELETE", "")] {
        let answer = send(&app, MINE, method, &one(ID_A), Some("k"), body).await;
        assert_refused(&answer, 404, "memory_not_found", false, method);
    }
    for request in seen.lock().unwrap().iter() {
        assert_eq!(request.caller_context.as_ref().unwrap().space_id, "");
    }
    // And no row of a Space is ever handed on.
    let answer = send(&app, MINE, "GET", LIST, None, "").await;
    assert_refused(&answer, 503, "memory_unavailable", true, "GET");
}

#[tokio::test(flavor = "multi_thread")]
async fn each_refusal_has_its_code() {
    let reply: Arc<Mutex<Option<Reply>>> = Arc::default();
    let next = reply.clone();
    let store = new_store();
    let (seen, _dir) = serve(&store, move |_| next.lock().unwrap().clone().unwrap());
    let app = app(&store);
    let patch = r#"{"text":"New words"}"#;
    for (said_by_service, status, code, retryable) in [
        (
            "memory_bad_request: a message cannot be changed",
            400,
            "memory_bad_request",
            false,
        ),
        (
            "memory_refused: no secrets (locked rule)",
            400,
            "memory_refused",
            false,
        ),
        (
            "memory_not_found: no such fact",
            404,
            "memory_not_found",
            false,
        ),
        (
            "memory_full: max_facts.pinned is 10 and all are used",
            409,
            "memory_full",
            false,
        ),
        (
            "memory_unavailable: the memory store failed",
            503,
            "memory_unavailable",
            true,
        ),
        (
            "memory_bad_request: `id` is missing",
            503,
            "memory_unavailable",
            true,
        ),
        (
            "memory_scope_refused: no person",
            503,
            "memory_unavailable",
            true,
        ),
    ] {
        *reply.lock().unwrap() = Some(said(said_by_service));
        let answer = send(&app, MINE, "PATCH", &one(ID_A), Some("k"), patch).await;
        assert_refused(&answer, status, code, retryable, said_by_service);
        let message = answer.body["message"].as_str().unwrap();
        assert!(!message.contains("New words"), "{message}");
        if code == "memory_refused" || code == "memory_full" {
            assert_eq!(
                message, said_by_service,
                "the rule, as the service names it"
            );
        }
    }
    // No answer to a write says that it may have been made.
    *reply.lock().unwrap() = Some(Err(tonic::Status::internal("broken")));
    let answer = send(&app, MINE, "DELETE", &one(ID_A), Some("k"), "").await;
    assert_refused(&answer, 503, "memory_unavailable", true, "lost");
    assert!(answer.body["message"]
        .as_str()
        .unwrap()
        .contains("may have been made"));

    // The order: a wrong request, then the id's shape, then the service.
    store.disable_hsp_broker_approval(MEMORY_BROKER).unwrap();
    let calls = seen.lock().unwrap().len();
    for (method, uri, body, status, code) in [
        ("PATCH", one("x"), "{}", 400, "memory_bad_request"),
        ("PATCH", one("x"), patch, 404, "memory_not_found"),
        ("PATCH", one(ID_A), patch, 503, "memory_unavailable"),
        ("DELETE", one("x"), "", 404, "memory_not_found"),
        ("DELETE", one(ID_A), "", 503, "memory_unavailable"),
        ("DELETE", LIST.to_string(), "", 400, "memory_bad_request"),
        (
            "DELETE",
            format!("{LIST}?agentUrn={AGENT}"),
            "",
            503,
            "memory_unavailable",
        ),
        (
            "GET",
            format!("{LIST}?kind=x"),
            "",
            400,
            "memory_bad_request",
        ),
    ] {
        let answer = send(&app, MINE, method, &uri, Some("k"), body).await;
        assert_refused(&answer, status, code, false, &uri);
    }
    let answer = send(&app, MINE, "GET", LIST, None, "").await;
    assert_eq!(answer.status, 200);
    assert_eq!(
        answer.body,
        json!({ "available": false, "memories": [], "nextPageToken": "" })
    );
    assert_eq!(seen.lock().unwrap().len(), calls);
    // Storage that can't say whether there is a service keeps today's body.
    sql(&store, "DROP TABLE hsp_broker_approvals");
    for (method, uri, body) in four() {
        let answer = send(&app, MINE, method, &uri, Some("k"), body).await;
        assert_eq!(answer.status, 503, "{uri}");
        assert_eq!(answer.body["code"], "Unavailable", "{}", answer.body);
    }
}

// ---- the answers (ME-R504, ME-R521) ----

fn helper(urn: &str, name: &str) -> vam_spec::v1::AgentSpec {
    use vam_spec::v1::agent_spec::InstructionSource;
    vam_spec::v1::AgentSpec {
        resource_id: Some(vam_spec::v1::ResourceId { urn: urn.into() }),
        display_name: name.into(),
        description: "a test agent".into(),
        role: "assistant".into(),
        instruction_source: Some(InstructionSource::SystemInstructions("x".into())),
        ..Default::default()
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn the_shape_of_a_fact_and_a_message() {
    let store = new_store();
    let _service = serve(&store, |request| {
        let mut used = fact(ID_A, "Reports go to the desk");
        used["last_used_at"] = json!("2026-12-29T11:00:00.000Z");
        used["pinned"] = json!(true);
        used["scope"] = json!("about_you");
        let message = json!({
            "id": ID_B, "kind": "message", "scope": "agent", "text": "Where do reports go?",
            "agent_urn": AGENT, "pinned": false, "saved_at": AT, "secret": "no such field",
        });
        match request.tool_name.as_str() {
            "list" => done(json!({ "memories": [used, message] })),
            _ => done(json!({ "result": format!("Pinned {ID_A} (about_you)"), "memory": used })),
        }
    });
    store
        .put_agent_with_owner(&helper(AGENT, "Assistant"), PERSON)
        .unwrap();
    let app = app(&store);
    let answer = send(&app, MINE, "GET", LIST, None, "").await;
    let about_you = json!({
        "id": ID_A, "kind": "fact", "text": "Reports go to the desk", "category": "preference",
        "scope": "about_you", "agentUrn": AGENT, "agentName": "Assistant", "pinned": true,
        "savedAt": AT, "lastUsedAt": "2026-12-29T11:00:00.000Z",
    });
    assert_eq!(
        answer.body,
        json!({
            "available": true,
            "nextPageToken": "",
            "memories": [about_you, {
                "id": ID_B, "kind": "message", "text": "Where do reports go?", "scope": "agent",
                "agentUrn": AGENT, "agentName": "Assistant", "pinned": false, "savedAt": AT,
            }],
        })
    );
    // A change answers the memory alone, and a delete a count.
    let answer = send(
        &app,
        MINE,
        "PATCH",
        &one(ID_A),
        Some("k"),
        r#"{"pinned":true}"#,
    )
    .await;
    assert_eq!(answer.body, about_you);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_hidden_or_missing_agent_has_the_end_of_its_urn() {
    use crate::agent_access::{AccessMode, Visibility};
    const HIDDEN: &str = "urn:vam:agent:local.vam.dev/other/hidden-helper";
    const GONE: &str = "urn:vam:agent:local.vam.dev/other/gone-helper";
    const ENDLESS: &str = "urn:vam:agent:local.vam.dev/other/";
    let store = new_store();
    store.create_user("someone", "someone").unwrap();
    store
        .put_agent_with_owner(&helper(AGENT, "  Assistant  "), PERSON)
        .unwrap();
    store
        .put_agent_with_owner(&helper(HIDDEN, "Payroll"), "someone")
        .unwrap();
    store
        .put_agent_access_policy(HIDDEN, Visibility::Restricted, AccessMode::Approval, "adm")
        .unwrap();
    let name = |urn| agent_name(&store, urn, PERSON, false);
    assert_eq!(name(AGENT), "Assistant");
    assert_eq!(name(HIDDEN), "hidden-helper");
    assert_eq!(name(GONE), "gone-helper");
    assert_eq!(name(ENDLESS), ENDLESS);
    assert_eq!(name("urn:vam:agent:plain"), "plain");
}

#[derive(Clone, Default)]
struct Capture(Arc<Mutex<Vec<u8>>>);

impl std::io::Write for Capture {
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

/// One thread, so that the tasks of the writes are read by the same subscriber.
#[tokio::test]
async fn neither_text_nor_q_is_logged() {
    let cap = Capture::default();
    let subscriber = tracing_subscriber::fmt()
        .with_max_level(tracing::Level::TRACE)
        .with_ansi(false)
        .with_writer(cap.clone())
        .finish();
    // With a second one alive, another test's thread can't cache a call site as unwatched.
    let _other = tracing::Dispatch::new(tracing::subscriber::NoSubscriber::default());
    let _guard = tracing::subscriber::set_default(subscriber);
    tracing::callsite::rebuild_interest_cache();
    let reply: Arc<Mutex<Option<Reply>>> = Arc::default();
    let next = reply.clone();
    let store = new_store();
    let _service = serve(&store, move |request| {
        let kept = next.lock().unwrap().clone();
        kept.unwrap_or_else(|| well(request))
    });
    let app = app(&store);
    let replies: [Option<Reply>; 6] = [
        None,
        Some(said("memory_unavailable: Plovermarker")),
        Some(said("memory_refused: Plovermarker")),
        Some(done(
            json!({ "memories": [{ "text": "Plovermarker" }], "result": "Plovermarker" }),
        )),
        Some(response(None, None)),
        Some(Err(tonic::Status::internal("Plovermarker"))),
    ];
    for answer in replies {
        *reply.lock().unwrap() = answer;
        let uri = format!("{LIST}?q=Kestrelmarker&agentUrn={AGENT}");
        send(&app, MINE, "GET", &uri, None, "").await;
        let body = r#"{"text":"Plovermarker"}"#;
        send(&app, MINE, "PATCH", &one(ID_A), Some("k"), body).await;
        send(&app, MINE, "DELETE", &one(ID_A), Some("k"), "").await;
    }
    // Refused requests too: what they hold is in no log either.
    for uri in [
        format!("{LIST}?word=Kestrelmarker"),
        format!("{LIST}?pageSize=Kestrelmarker"),
    ] {
        send(&app, MINE, "GET", &uri, None, "").await;
        send(&app, "no-such-key", "GET", &uri, None, "").await;
    }
    send(&app, MINE, "PATCH", &one(ID_A), Some("k"), "Plovermarker").await;

    // Each of the other causes. An error of the database can hold words too.
    *reply.lock().unwrap() = None;
    let (body, one_of) = (r#"{"text":"Plovermarker"}"#, one(ID_A));
    let patched = || send(&app, MINE, "PATCH", &one_of, Some("k"), body);
    let listed = || send(&app, MINE, "GET", LIST, None, "");
    let deleted = || send(&app, MINE, "DELETE", &one_of, Some("k"), "");
    sql(
        &store,
        "CREATE TRIGGER full BEFORE INSERT ON memory_note_removals \
         BEGIN SELECT RAISE(ABORT, 'Plovermarker'); END",
    );
    patched().await;
    sql(&store, "DROP TRIGGER full");
    approve(&store, &["list", "change"], &[]);
    deleted().await;
    approve(&store, &TOOLS, &[]);
    let dir = tempfile::tempdir().unwrap();
    let (hang, _task) =
        crate::hsp_echo::spawn_hanging_echo_unix(dir.path().join("hang.sock")).unwrap();
    listen_at(&store, hang);
    let limit = Duration::from_millis(200);
    let _ = list(&store, &ask_all(), limit).await;
    let _ = write(&store, delete(), limit).await;
    listen_at(&store, dir.path().join("gone.sock"));
    listed().await;
    deleted().await;
    let (_seen, _dir) = serve(&store, well);
    sql(&store, "DROP TABLE run_suspend");
    deleted().await;

    let log = String::from_utf8_lossy(&cap.0.lock().unwrap()).into_owned();
    // The request's span has the path and not the query.
    assert!(log.contains("uri=/v1/me/memories version="), "{log}");
    let causes: Vec<&str> = log
        .lines()
        .filter_map(|line| line.split_once("a memory route failed"))
        .map(|(_, fields)| fields.trim())
        .collect();
    for (tool, cause) in [
        ("list", "wrong shape"),
        ("change", "wrong shape"),
        ("erase", "wrong shape"),
        ("list", "lost"),
        ("change", "lost"),
        ("erase", "lost"),
        ("change", "record not written"),
        ("erase", "not admitted"),
        ("list", "timeout"),
        ("erase", "timeout"),
        ("list", "dial"),
        ("erase", "dial"),
        ("erase", "machines not dropped"),
    ] {
        let line = format!("tool={tool:?} cause={cause:?}");
        assert!(causes.contains(&line.as_str()), "{line} not in {log}");
    }
    // The two words and no more: no error's text and no id.
    for fields in &causes {
        let rest = fields.split_once(" cause=").expect(fields).1;
        assert!(
            rest.ends_with('"') && rest.matches('"').count() == 2,
            "{fields}"
        );
    }
    for needle in [
        "Plovermarker",
        "Kestrelmarker",
        "reports go",
        "Reports go",
        "?q=",
        "agentUrn=",
    ] {
        assert!(!log.contains(needle), "{needle} in the log: {log}");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn answers_are_not_cached() {
    let (store, app, _seen, _dir) = node();
    let check = |answer: Answer, status: u16| {
        assert_eq!(answer.status, status, "{}", answer.body);
        assert_eq!(
            answer.headers.get("cache-control").map(|v| v.as_bytes()),
            Some(&b"private, no-store"[..]),
            "{status}: {}",
            answer.body
        );
    };
    for (method, uri, body) in four() {
        check(send(&app, MINE, method, &uri, Some("k"), body).await, 200);
        check(send(&app, NARROW, method, &uri, Some("k"), body).await, 403);
        check(
            send(&app, "no-such-key", method, &uri, Some("k"), body).await,
            401,
        );
    }
    check(send(&app, MINE, "PATCH", &one(ID_A), None, "{}").await, 400);
    check(
        send(&app, MINE, "PATCH", &one(ID_A), Some("k"), "{}").await,
        400,
    );
    check(
        send(&app, MINE, "DELETE", &one("x"), Some("k"), "").await,
        404,
    );
    check(
        send(&app, MINE, "PUT", &one(ID_A), Some("k"), "").await,
        405,
    );
    store.disable_hsp_broker_approval(MEMORY_BROKER).unwrap();
    check(send(&app, MINE, "GET", LIST, None, "").await, 200);
    check(
        send(&app, MINE, "DELETE", &one(ID_A), Some("k"), "").await,
        503,
    );
}
