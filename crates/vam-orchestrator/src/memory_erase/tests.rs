use std::sync::{Arc, Mutex};

use vam_spec::v1::{InvokeRequest, InvokeResponse, ToolResult};

use super::*;
use crate::app_retention::tests::World;
use crate::data_sets::removals::SpaceRemovalKind;
use crate::data_sets::tests::SPACE;

type Seen = Arc<Mutex<Vec<InvokeRequest>>>;

fn answer(text: &str) -> InvokeResponse {
    let value = prost_types::Value {
        kind: Some(Kind::StringValue(text.into())),
    };
    InvokeResponse {
        result: Some(ToolResult {
            output: Some(Struct {
                fields: [("result".to_string(), value)].into(),
            }),
            error: None,
        }),
        ..Default::default()
    }
}

fn refusal(message: &str) -> InvokeResponse {
    InvokeResponse {
        result: Some(ToolResult {
            output: None,
            error: Some(vam_spec::v1::ErrorStatus {
                message: message.into(),
                ..Default::default()
            }),
        }),
        ..Default::default()
    }
}

/// Register the service with these tools.
fn approve(store: &SqliteWorkflowStore, tools: &[&str]) {
    let export = |name: &&str| vam_spec::v1::ToolExport {
        tool_name: name.to_string(),
        side_effect: 2,
        ..Default::default()
    };
    let manifest = vam_spec::v1::CapabilityManifest {
        broker_id: MEMORY_BROKER.into(),
        trust_tier: 2,
        tools: tools.iter().map(export).collect(),
        identity_requirement: Some(vam_spec::v1::IdentityRequirement {
            tenant_id: true,
            user_id: true,
            agent: true,
            ..Default::default()
        }),
        ..Default::default()
    };
    store.upsert_hsp_broker_approval(&manifest).unwrap();
}

/// A running service that answers with `script`, and what it was asked.
fn serve(
    store: &SqliteWorkflowStore,
    dir: &std::path::Path,
    script: impl Fn(usize) -> InvokeResponse + Send + Sync + 'static,
) -> Seen {
    let seen: Seen = Arc::default();
    let log = seen.clone();
    let broker = crate::hsp_echo::ScriptedInvokeBroker::new(move |req| {
        let mut log = log.lock().unwrap();
        log.push(req.clone());
        Ok(script(log.len()))
    });
    let (sock, _task) =
        crate::hsp_echo::spawn_scripted_invoke_unix(dir.join("memory.sock"), broker).unwrap();
    let endpoint = crate::hsp::HspEndpoint::Unix(sock);
    store
        .set_hsp_broker_endpoint(MEMORY_BROKER, &endpoint)
        .unwrap();
    seen
}

fn store_with(rows: &[(&str, i64)]) -> SqliteWorkflowStore {
    let store = SqliteWorkflowStore::in_memory().unwrap();
    add(&store, rows);
    store
}

fn add(store: &SqliteWorkflowStore, rows: &[(&str, i64)]) {
    let conn = store.connection.lock().unwrap();
    for (space, at) in rows {
        let sql = "INSERT OR REPLACE INTO memory_erasures VALUES (?1, ?2)";
        conn.execute(sql, params![space, at]).unwrap();
    }
}

fn spaces(store: &SqliteWorkflowStore) -> Vec<String> {
    let rows = store.memory_erasures().unwrap();
    rows.into_iter().map(|r| r.space_id).collect()
}

#[test]
fn the_row_is_written_with_the_delete() {
    for kind in [SpaceRemovalKind::Workspace, SpaceRemovalKind::Emptied] {
        let world = World::new();
        let before = crate::data_sets::now_ms();
        world.remove(kind).unwrap();
        // One row: a hidden background copy has no memory of its own.
        let rows = world.store.memory_erasures().unwrap();
        let [row] = rows.as_slice() else {
            panic!("{kind:?}: {rows:?}")
        };
        assert_eq!(row.space_id, SPACE);
        assert_eq!(row.in_use, kind == SpaceRemovalKind::Emptied);
        assert!((before..=crate::data_sets::now_ms()).contains(&row.created_at));
    }
}

#[test]
fn a_rolled_back_delete_writes_no_row() {
    let world = World::new();
    world.sql("CREATE TRIGGER stop BEFORE DELETE ON spaces BEGIN SELECT RAISE(ABORT, 'no'); END;");
    assert!(world.remove(SpaceRemovalKind::Workspace).is_err());
    assert_eq!(world.count("SELECT COUNT(*) FROM memory_erasures"), 0);
    // Nor do the rows go when the Space can't be written down.
    for kind in [SpaceRemovalKind::Emptied, SpaceRemovalKind::Workspace] {
        let world = World::new();
        world.sql(
            "CREATE TRIGGER stop BEFORE INSERT ON memory_erasures \
             BEGIN SELECT RAISE(ABORT, 'no'); END;",
        );
        let jobs = "SELECT COUNT(*) FROM background_jobs";
        assert_eq!(world.count(jobs), 1);
        assert!(world.remove(kind).is_err());
        assert_eq!(world.count(jobs), 1, "{kind:?}");
    }
    world.sql("DROP TRIGGER stop");
    world.remove(SpaceRemovalKind::Workspace).unwrap();
    assert_eq!(world.count("SELECT COUNT(*) FROM memory_erasures"), 1);
}

#[tokio::test]
async fn the_call_names_the_space_and_the_time_only() {
    let store = store_with(&[("sp_1", 4_000_000_000_123)]);
    approve(&store, &["remember", ERASE_TOOL]);
    let dir = tempfile::tempdir().unwrap();
    let seen = serve(&store, dir.path(), |_| answer("Erased 3"));
    assert_eq!(erase_all(&store).await, 0);
    assert!(spaces(&store).is_empty());
    let seen = seen.lock().unwrap();
    let [req] = seen.as_slice() else {
        panic!("{seen:?}")
    };
    assert_eq!(req.tool_name, "erase");
    assert!(req.run_id.is_empty() && req.resolved_secrets.is_empty());
    let args = &req.args.as_ref().unwrap().fields;
    assert_eq!(args.len(), 1);
    assert_eq!(
        args["before"].kind,
        Some(Kind::NumberValue(4_000_000_000_123.0))
    );
    let caller = req.caller_context.as_ref().unwrap();
    assert_eq!(caller.space_id, "sp_1");
    assert_eq!(
        caller.tenant_id,
        vam_telemetry::current_tenant_id().as_str()
    );
    assert_eq!(caller.user_id, HOST_IDENTITY);
    assert_eq!(caller.agent_urn, HOST_IDENTITY);
    assert!(caller.app_id.is_empty() && caller.run_source.is_empty());
}

#[test]
fn a_space_in_use_keeps_what_was_saved_later() {
    let row = |in_use| Erasure {
        space_id: "sp_1".into(),
        created_at: 8,
        in_use,
    };
    assert_eq!(row(true).before(), 8);
    // A gone Space: also what was saved until now.
    assert!(row(false).before() > 1_000_000_000_000);
}

#[tokio::test]
async fn a_failed_call_is_tried_again() {
    let store = store_with(&[("sp_1", 1), ("sp_2", 2)]);
    approve(&store, &[ERASE_TOOL]);
    let dir = tempfile::tempdir().unwrap();
    // Nobody listens yet: the first call fails and the second is not made.
    let endpoint = crate::hsp::HspEndpoint::Unix(dir.path().join("memory.sock"));
    store
        .set_hsp_broker_endpoint(MEMORY_BROKER, &endpoint)
        .unwrap();
    assert_eq!(erase_all(&store).await, 2);
    // Then it cannot finish the first, and says something else of the second.
    let seen = serve(&store, dir.path(), |n| match n {
        1 => refusal("memory_unavailable: try again"),
        2 => answer("Forgot f_1"),
        _ => answer("Erased 0"),
    });
    assert_eq!(erase_all(&store).await, 2);
    assert_eq!(spaces(&store), ["sp_1", "sp_2"]);
    assert_eq!(erase_all(&store).await, 0);
    assert!(spaces(&store).is_empty());
    assert_eq!(seen.lock().unwrap().len(), 4);
    // A Space that is emptied again while the answer is on its way keeps its new row.
    add(&store, &[("sp_1", 9)]);
    let old = Erasure {
        space_id: "sp_1".into(),
        created_at: 8,
        in_use: false,
    };
    store.finish_memory_erasure(&old).unwrap();
    assert_eq!(spaces(&store), ["sp_1"]);
}

#[tokio::test]
async fn a_row_survives_a_restart() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("vam.db");
    add(&SqliteWorkflowStore::open(&path).unwrap(), &[("sp_1", 1)]);
    let store = Arc::new(SqliteWorkflowStore::open(&path).unwrap());
    assert_eq!(spaces(&store), ["sp_1"]);
    approve(&store, &[ERASE_TOOL]);
    let seen = serve(&store, dir.path(), |_| answer("Erased 1"));
    // The task looks at its start, and at once when it is woken.
    let task = tokio::spawn(run(store.clone()));
    let gone = |store: Arc<SqliteWorkflowStore>| async move {
        for _ in 0..500 {
            if spaces(&store).is_empty() {
                return true;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        false
    };
    assert!(gone(store.clone()).await);
    add(&store, &[("sp_2", 2)]);
    wake();
    assert!(gone(store.clone()).await);
    task.abort();
    assert_eq!(seen.lock().unwrap().len(), 2);
}

#[tokio::test]
async fn an_unknown_tool_keeps_the_row() {
    let store = store_with(&[("sp_1", 1)]);
    let dir = tempfile::tempdir().unwrap();
    // The approval is of a service without the tool: it is not called.
    approve(&store, &["remember", "recall", "ingest"]);
    let seen = serve(&store, dir.path(), |_| {
        refusal("memory_bad_request: unknown tool")
    });
    assert_eq!(erase_all(&store).await, 1);
    assert!(seen.lock().unwrap().is_empty());
    // The approval is newer than the service that runs.
    approve(&store, &["remember", "recall", "ingest", ERASE_TOOL]);
    assert_eq!(erase_all(&store).await, 1);
    assert_eq!(seen.lock().unwrap().len(), 1);
    assert_eq!(spaces(&store), ["sp_1"]);
}

#[tokio::test]
async fn no_service_means_no_call() {
    let store = store_with(&[("sp_1", 1)]);
    assert_eq!(erase_all(&store).await, 0);
    let dir = tempfile::tempdir().unwrap();
    approve(&store, &[ERASE_TOOL]);
    let seen = serve(&store, dir.path(), |_| answer("Erased 1"));
    // It runs, but it is not approved any more.
    store.disable_hsp_broker_approval(MEMORY_BROKER).unwrap();
    assert_eq!(erase_all(&store).await, 0);
    assert!(seen.lock().unwrap().is_empty());
    assert_eq!(spaces(&store), ["sp_1"]);
}

#[tokio::test]
async fn the_log_names_ids_only() {
    let store = store_with(&[("sp_1", 1), ("sp_2", 2)]);
    approve(&store, &[ERASE_TOOL]);
    let dir = tempfile::tempdir().unwrap();
    let _seen = serve(&store, dir.path(), |n| match n {
        1 => refusal("memory_refused: Otterriver"),
        _ => answer("Erased 4 Otterriver"),
    });
    let log = Log::default();
    let subscriber = tracing_subscriber::fmt()
        .with_writer(log.clone())
        .with_max_level(tracing::Level::TRACE)
        .finish();
    let guard = tracing::subscriber::set_default(subscriber);
    assert_eq!(erase_all(&store).await, 2);
    drop(guard);
    let log = String::from_utf8(log.0.lock().unwrap().clone()).unwrap();
    assert!(!log.contains("Otterriver"), "{log}");
}

#[derive(Clone, Default)]
struct Log(Arc<Mutex<Vec<u8>>>);

impl std::io::Write for Log {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(bytes);
        Ok(bytes.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

impl tracing_subscriber::fmt::MakeWriter<'_> for Log {
    type Writer = Log;
    fn make_writer(&self) -> Log {
        self.clone()
    }
}
