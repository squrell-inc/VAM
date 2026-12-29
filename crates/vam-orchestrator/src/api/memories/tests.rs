use std::sync::Mutex;

use prost_types::value::Kind;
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
    // And any other refusal of the service removed nothing and is no 400 of the person's.
    for message in [
        "memory_bad_request: `change` takes no such argument",
        "memory_scope_refused: the caller has no valid tenant",
        "something else",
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
