use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use std::time::Duration;

use rusqlite::types::Value;
use vam_storage::{ChunkStore, ManifestFile, ManifestManager, MerkleManifest};

use super::asking::Request;
use super::reaping::{finish_removals, reap, Reaped};
use super::removing::{Removed, Remover, Step, Stopped, Why};
use super::*;
use crate::app_queue::SpaceQueues;
use crate::data_sets::removals::{Asker, RemovalKind, SpaceMark, SpaceRemovalKind};
use crate::data_sets::test_node::Node;
use crate::data_sets::tests::{files, Files, Root, SPACE};
use crate::data_sets::State;
use crate::page_calls::Reply;
use crate::page_data::turn::{finish_where_free, Changes, EndAppSession};
use crate::page_data::{Changer, Refusal};
use crate::pages::NewVersion;
use crate::users::UserRole;

#[test]
fn idle_ttl_is_capped_at_thirty_days_and_keep_never_expires() {
    assert!(Retention::parse("idle_ttl", Some(MAX_IDLE_TTL_SECS + 1)).is_err());
    assert!(Retention::parse("idle_ttl", Some(-1)).is_err());
    assert!(Retention::parse("forever", None).is_err());
    assert_eq!(
        Retention::parse("idle_ttl", None).unwrap(),
        Retention::IdleTtl(MAX_IDLE_TTL_SECS)
    );
    assert_eq!(Retention::IdleTtl(60).expires_at(100, false), Some(160));
    assert_eq!(Retention::IdleTtl(60).expires_at(100, true), None);
    assert_eq!(Retention::Keep.expires_at(100, false), None);
}

#[test]
fn a_shared_app_defaults_to_thirty_days_and_a_personal_app_keeps() {
    assert_eq!(
        Retention::from_stored(None, true),
        Retention::IdleTtl(MAX_IDLE_TTL_SECS)
    );
    assert_eq!(Retention::from_stored(None, false), Retention::Keep);
    assert_eq!(
        Retention::from_stored(Some("{\"mode\":\"keep\"}"), true),
        Retention::Keep
    );
    assert_eq!(
        Retention::from_stored(Some("not json"), true),
        Retention::IdleTtl(MAX_IDLE_TTL_SECS)
    );
}

/// SL-R16 (erase half): erasing a Space deletes the audience and read rows of its pages
/// and leaves another Space's pages alone.
#[test]
fn vam_orchestrator_space_erase_removes_audience_and_reads() {
    use crate::pages::NewVersion;
    use crate::workflow::SqliteWorkflowStore;
    let store = SqliteWorkflowStore::in_memory().unwrap();
    let mut ids = Vec::new();
    for space in ["sp_gone", "sp_kept"] {
        let page = store
            .publish_page_version(&NewVersion {
                owner_user_id: "local",
                space_id: space,
                path: "a.html",
                kind: "document",
                title: "A",
                size: None,
                refresh_note: None,
                agent_urn: "urn:vam:agent:x",
                agent_version: "1.0.0",
                thread_id: "th_1",
                manifest_hash: "h",
                source_manifest: None,
                run_id: "run-1",
                call_id: "call-1",
                bytes_total: 1,
                asset_count: 0,
                clean_report: "[]",
                published_by: None,
                made_from: None,
            })
            .unwrap();
        ids.push(page.page_id);
    }
    let conn = store.connection.lock().unwrap();
    for id in &ids {
        conn.execute(
            "INSERT INTO page_audience_users (page_id, user_id, added_at) VALUES (?1, 'u1', 1)",
            params![id],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO page_reads (page_id, reader_user_id, day, version, count, first_at, last_at)
             VALUES (?1, 'u1', '2026-12-08', 1, 1, 1, 1)",
            params![id],
        )
        .unwrap();
    }
    erase_space_rows(&conn, "sp_gone").unwrap();
    let count = |table: &str, id: &str| -> i64 {
        conn.query_row(
            &format!("SELECT COUNT(*) FROM {table} WHERE page_id = ?1"),
            params![id],
            |r| r.get(0),
        )
        .unwrap()
    };
    assert_eq!(count("page_audience_users", &ids[0]), 0);
    assert_eq!(count("page_reads", &ids[0]), 0);
    assert_eq!(count("page_audience_users", &ids[1]), 1);
    assert_eq!(count("page_reads", &ids[1]), 1);
}

// ---- workspaces with app data ------------------------------------------------------------------

const S: &str = "sess-rm";
const RUN: &str = "urn:vam:run:local.vam.dev/acme/run-rm";
const COPY: &str = "alice--copy";
/// Bytes of `bills`' data, of the workspace's other files, and of the background copy.
const DATA: &[u8] = b"data of bills";
const NOTES: &[u8] = b"notes of alice";
const COPIED: &[u8] = b"file of the copy";

fn alice() -> Asker {
    Asker {
        user_id: "alice".into(),
        as_admin: false,
    }
}

#[derive(Clone)]
struct NoMachines;

impl EndAppSession for NoMachines {
    async fn end(&self, _session: String, _space: String) -> Result<(), OrchestratorError> {
        Err(OrchestratorError::Core("there is no machine".into()))
    }
}

/// A shared agent's workspace with a chat, a background copy and three apps: `bills` has data,
/// `empty` has a data folder without files, and `plain` has none.
pub(crate) struct World {
    node: Node,
    app: String,
    bills: String,
    empty: String,
    plain: String,
    queues: &'static SpaceQueues,
}

impl std::ops::Deref for World {
    type Target = Node;
    fn deref(&self) -> &Node {
        &self.node
    }
}

fn head_files() -> Files {
    files(&[
        ("apps/bills/page.json", b"{\"draft\":1}"),
        ("apps/bills/data/a", DATA),
        ("apps/bills/draft", b"never published"),
        ("apps/empty/page.json", b"{}"),
        ("apps/plain/page.json", b"{}"),
        ("notes.md", NOTES),
    ])
}

impl World {
    pub(crate) fn new() -> Self {
        let world = Self::unmoved();
        world.move_all();
        world.add_version(&world.bills, &files(&[("a", b"newer data")]));
        world
    }

    /// The apps' data is still in the workspace's saved files.
    fn unmoved() -> Self {
        let world = Self::without_apps();
        let world = World {
            bills: world.publish("bills", Some("data")),
            empty: world.publish("empty", Some("data")),
            plain: world.publish("plain", None),
            ..world
        };
        world.set_head(&head_files());
        world.set_list(COPY, COPIED);
        world.sql(&format!(
            "INSERT INTO background_jobs (job_id, owner_user_id, agent_urn, main_space_id,
                main_thread_id, parent_run_id, copy_space_id, copy_thread_id, run_id, title,
                state, created_at)
             VALUES ('j', 'alice', '', '{SPACE}', '', '', '{COPY}', '', 'run-j', '', 'done', 1)"
        ));
        let image = world.layout.workspace_templates_dir(SPACE).join("tpl");
        std::fs::create_dir_all(&image).unwrap();
        std::fs::write(image.join("disk.ext4"), NOTES).unwrap();
        world
    }

    fn without_apps() -> Self {
        let node = Node::new();
        let store = &node.lab.store;
        for (id, role) in [
            ("alice", UserRole::Publisher),
            ("olga", UserRole::OrgAdmin),
            ("oscar", UserRole::Operator),
            ("mia", UserRole::Member),
        ] {
            store.create_user_with_role(id, id, role).unwrap();
        }
        let app = store
            .create_shared_app_once("alice", "k", "n", "urn:vam:agent:helper", "1.0.0")
            .unwrap()
            .app_id;
        let (space, _) = store
            .get_or_create_app_space("alice", &app, "customer-1", "untitled", true)
            .unwrap();
        let world = World {
            app,
            bills: String::new(),
            empty: String::new(),
            plain: String::new(),
            queues: Box::leak(Box::new(SpaceQueues::new(4, Duration::from_millis(500)))),
            node,
        };
        world.sql("PRAGMA foreign_keys = OFF");
        for table in ["spaces", "space_create_keys", "threads"] {
            world.sql(&format!(
                "UPDATE {table} SET space_id = '{SPACE}' WHERE space_id = '{}'",
                space.space_id
            ));
        }
        world.sql("PRAGMA foreign_keys = ON");
        world
    }

    /// The same node in a copy of its folder.
    fn copy(&self) -> Self {
        let conn = self.store.connection.lock().unwrap();
        conn.query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |_| Ok(()))
            .unwrap();
        drop(conn);
        let to = tempfile::tempdir().unwrap();
        copy_tree(self.root.path(), to.path());
        World {
            node: Node::of_root(Root::Fresh(to)),
            app: self.app.clone(),
            bills: self.bills.clone(),
            empty: self.empty.clone(),
            plain: self.plain.clone(),
            queues: Box::leak(Box::new(SpaceQueues::new(4, Duration::from_millis(500)))),
        }
    }

    fn manifests(&self) -> ManifestManager {
        ManifestManager::new(self.layout.clone(), ChunkStore::new(self.layout.clone()))
    }

    /// A workspace with one file.
    fn set_list(&self, space: &str, bytes: &[u8]) {
        let chunks = ChunkStore::new(self.layout.clone());
        let mut list = MerkleManifest::new(space.to_string(), None);
        list.files.push(ManifestFile {
            path: "workspace/x".into(),
            size_bytes: bytes.len() as u64,
            mode_permissions: 0o100_644,
            chunks: vec![chunks.put_chunk(bytes).unwrap()],
        });
        let name = self.manifests().commit_manifest(&list).unwrap();
        self.manifests().write_head(space, &name).unwrap();
    }

    pub(crate) fn sql(&self, sql: &str) {
        let conn = self.store.connection.lock().unwrap();
        conn.execute_batch(sql).unwrap();
    }

    pub(crate) fn count(&self, sql: &str) -> i64 {
        let conn = self.store.connection.lock().unwrap();
        conn.query_row(sql, [], |r| r.get(0)).unwrap()
    }

    fn remover(&self) -> Remover<'_> {
        Remover::new(&self.node.lab.store, &self.node.lab.layout)
    }

    pub(crate) fn remove(&self, kind: SpaceRemovalKind) -> Result<Removed, Stopped> {
        self.remove_watched(kind, &|_| {})
    }

    fn remove_watched(
        &self,
        kind: SpaceRemovalKind,
        watch: &dyn Fn(Step),
    ) -> Result<Removed, Stopped> {
        let remover = Remover::watched(&self.node.lab.store, &self.node.lab.layout, watch);
        match kind {
            SpaceRemovalKind::Workspace => remover.delete(SPACE, "alice", &alice(), ""),
            SpaceRemovalKind::Emptied => remover.empty(SPACE, "alice", &alice(), ""),
        }
    }

    /// Stops a removal like a killed vamd, after its step number `at`. Answers that step.
    fn cut(&self, kind: SpaceRemovalKind, at: usize) -> Step {
        let done = RefCell::new(Vec::new());
        let watch = |step| {
            done.borrow_mut().push(step);
            assert!(done.borrow().len() <= at, "cut off");
        };
        let cut = std::panic::AssertUnwindSafe(|| self.remove_watched(kind, &watch));
        assert!(std::panic::catch_unwind(cut).is_err());
        let done = done.into_inner();
        *done.last().unwrap()
    }

    /// Stops a removal right after its first `step`.
    fn cut_after(&self, kind: SpaceRemovalKind, step: Step) {
        let at = self.copy().steps(kind).iter().position(|s| *s == step);
        assert_eq!(self.cut(kind, at.unwrap()), step);
    }

    fn steps(&self, kind: SpaceRemovalKind) -> Vec<Step> {
        let steps = RefCell::new(Vec::new());
        self.remove_watched(kind, &|step| steps.borrow_mut().push(step))
            .unwrap();
        steps.into_inner()
    }

    /// What vamd does at its start.
    fn finish(&self) -> Reaped {
        self.finish_at(0)
    }

    fn finish_at(&self, now: i64) -> Reaped {
        let (store, layout) = (&self.node.lab.store, &self.node.lab.layout);
        finish_removals(store, layout, self.queues, now, true).unwrap()
    }

    fn reap(&self, now: i64) -> Reaped {
        let (store, layout) = (&self.node.lab.store, &self.node.lab.layout);
        reap(store, layout, self.queues, now, false).unwrap()
    }

    fn changes(&self) -> Changes<NoMachines> {
        Changes {
            store: self.store.clone(),
            layout: self.layout.clone(),
            queues: self.queues,
            machines: NoMachines,
        }
    }

    /// Shares the app with the organisation, which moves it into its own place.
    async fn share(&self, page: &str) {
        let page = self.store.get_page_any_owner(page).unwrap().unwrap();
        let changes = self.changes();
        changes
            .share(
                page,
                crate::page_share::Audience::without_levels("org", &[]),
            )
            .await
            .unwrap();
    }

    /// `DELETE /v1/apps/{id}/spaces/{space}`.
    async fn ask(&self, app_data: Option<&str>) -> Result<Removed, Reply> {
        let ask = Request {
            owner: "alice".into(),
            app_id: self.app.clone(),
            space_id: SPACE.into(),
            app_data: app_data.map(str::to_string),
        };
        let done = self.changes().remove_space(ask).await;
        done.map_err(|e| match e.reply(&self.store, "alice") {
            Ok(reply) => reply,
            Err(e) => Reply::error(500, "", "", e.to_string()),
        })
    }

    fn mark(&self) -> Option<SpaceMark> {
        self.store.space_marks_of(SPACE).unwrap().pop()
    }

    fn started(&self) -> bool {
        self.store.started_space_mark(SPACE).unwrap().is_some()
    }

    fn has_space(&self) -> bool {
        self.store.get_space("alice", SPACE).is_ok()
    }

    /// The open notices of a stuck removal: who got them, and their text.
    fn told(&self) -> Vec<(String, String)> {
        let conn = self.store.connection.lock().unwrap();
        let mut stmt = conn
            .prepare(
                "SELECT user_id, body FROM notifications
                 WHERE kind = 'workspace.removal_stuck' AND resolved_at IS NULL ORDER BY 1",
            )
            .unwrap();
        let rows = stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?))).unwrap();
        rows.map(Result::unwrap).collect()
    }

    /// Puts a folder in the place of a history: that app can't be read or deleted.
    fn block(&self, page: &str) {
        let path = self.history_path(page);
        std::fs::rename(&path, path.with_extension("kept")).unwrap();
        std::fs::create_dir(&path).unwrap();
    }

    fn unblock(&self, page: &str) {
        let path = self.history_path(page);
        std::fs::remove_dir(&path).unwrap();
        std::fs::rename(path.with_extension("kept"), &path).unwrap();
    }

    /// All below the store, and all rows without their times: the same for two runs of the same
    /// work.
    fn everything(&self) -> BTreeMap<String, String> {
        let mut all = BTreeMap::new();
        let root = self.layout.manifests_dir("x");
        let root = root.ancestors().find(|p| p.ends_with("drive9")).unwrap();
        list_tree(root, root, &mut all);
        for (table, rows) in self.rows() {
            let rows: BTreeSet<String> = rows.iter().map(|row| format!("{row:?}")).collect();
            all.insert(format!("table {table}"), format!("{rows:#?}"));
        }
        // A list's name depends on the second it was written in.
        let Some(head) = self.manifests().read_head(SPACE).unwrap() else {
            return all;
        };
        let named = |text: String| text.replace(&head, "(HEAD)");
        all.into_iter()
            .map(|(name, what)| (named(name), named(what)))
            .collect()
    }

    /// The rows of every table, without the columns that hold a time or the number of a mark.
    fn rows(&self) -> BTreeMap<String, Vec<BTreeMap<String, Value>>> {
        let conn = self.store.connection.lock().unwrap();
        tables(&conn)
            .into_iter()
            .map(|table| {
                let mut stmt = conn.prepare(&format!("SELECT * FROM {table}")).unwrap();
                let names: Vec<String> = stmt.column_names().map(|n| n.to_string()).collect();
                let rows = stmt
                    .query_map([], |r| {
                        let mut row = BTreeMap::new();
                        for (i, name) in names.iter().enumerate() {
                            let timed = name.ends_with("_at") || name.ends_with("_ms");
                            if !timed
                                && !["seq", "metadata_json", "file_time"].contains(&name.as_str())
                            {
                                row.insert(name.clone(), r.get::<_, Value>(i)?);
                            }
                        }
                        Ok(row)
                    })
                    .unwrap();
                (table, rows.map(Result::unwrap).collect())
            })
            .collect()
    }

    /// The saved files hold these bytes, or some history or list does.
    fn disk_has(&self, bytes: &[u8]) -> bool {
        let chunk = self.layout.chunk_path(&vam_storage::sha256_hex(bytes));
        chunk.exists()
    }
}

fn tables(conn: &rusqlite::Connection) -> Vec<String> {
    let mut stmt = conn
        .prepare("SELECT name FROM sqlite_master WHERE type = 'table' AND name NOT LIKE 'sqlite_%'")
        .unwrap();
    let names = stmt.query_map([], |r| r.get(0)).unwrap();
    names.map(Result::unwrap).collect()
}

fn copy_tree(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).unwrap();
    for entry in std::fs::read_dir(from).unwrap() {
        let entry = entry.unwrap();
        let target = to.join(entry.file_name());
        match entry.file_type().unwrap().is_dir() {
            true => copy_tree(&entry.path(), &target),
            false => drop(std::fs::copy(entry.path(), &target).unwrap()),
        }
    }
}

/// The files, and what is in the small ones that name others.
fn list_tree(root: &Path, dir: &Path, all: &mut BTreeMap<String, String>) {
    for entry in std::fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            list_tree(root, &path, all);
            continue;
        }
        let name = path.strip_prefix(root).unwrap().display().to_string();
        let text = match path.ends_with("HEAD") {
            true => std::fs::read_to_string(&path).unwrap(),
            false => String::new(),
        };
        if !name.ends_with(".lock") && !name.ends_with(".gate") {
            all.insert(name, text);
        }
    }
}

const BOTH: [SpaceRemovalKind; 2] = [SpaceRemovalKind::Workspace, SpaceRemovalKind::Emptied];

/// Cut off after any step, by a delete or an emptying: nothing starts there, the next start of
/// vamd finishes it, and then all is as if it was never cut off.
#[test]
fn emptying_or_deleting_cut_at_every_step_is_finished_before_a_machine_starts() {
    let world = World::new();
    for kind in BOTH {
        let whole = world.copy();
        let steps = whole.steps(kind);
        let all = match kind {
            SpaceRemovalKind::Workspace => &Step::DELETING[..],
            SpaceRemovalKind::Emptied => &Step::EMPTYING[..],
        };
        assert!(all.iter().all(|step| steps.contains(step)), "{steps:?}");
        let whole = whole.everything();
        for (at, planned) in steps.iter().enumerate() {
            let cut = world.copy();
            let step = cut.cut(kind, at);
            assert_eq!(step, *planned);
            assert_eq!(cut.started(), step != Step::Finished, "{kind:?} {step:?}");
            if cut.started() {
                let start = cut.data_session(S).move_before_start();
                assert!(start.is_err(), "{kind:?} {step:?}");
            }
            // Twice: once more must change nothing.
            cut.finish();
            cut.finish();
            assert!(!cut.started());
            let now = cut.everything();
            for (name, what) in &whole {
                assert_eq!(now.get(name), Some(what), "{kind:?} {at} {step:?} {name}");
            }
            let more: Vec<_> = now.keys().filter(|n| !whole.contains_key(*n)).collect();
            assert!(more.is_empty(), "{kind:?} {at} {step:?} {more:?}");
            assert_eq!(cut.wm.lock_holder(SPACE).unwrap(), None);
        }
    }
}

/// After emptying, the kept app works, and no other file can be found.
#[test]
fn an_emptied_workspace_has_the_apps_with_data_and_nothing_else() {
    let world = World::new();
    let removed = world.remove(SpaceRemovalKind::Emptied).unwrap();
    assert_eq!(removed, Removed::Emptied { apps_kept: 1 });
    assert_eq!(world.head(), ["apps/bills/page.json"]);
    let page = world.store.get_page_any_owner(&world.bills).unwrap();
    assert!(page.is_some());
    for gone in [&world.empty, &world.plain] {
        assert!(world.store.get_page_any_owner(gone).unwrap().is_none());
    }
    assert_eq!(
        world.newest(&world.bills),
        [("a".into(), b"newer data".to_vec())]
    );
    // The next start of a machine gets the app with its data.
    world.start(S, None);
    let read = world.read(S, "apps/bills/data/a");
    assert_eq!(read.as_deref(), Some(&b"newer data"[..]));
    assert_eq!(world.read(S, "notes.md"), None);
}

/// The `page.json` that VAM made for an app made of files is not written back (FA-R39).
#[test]
fn an_emptied_workspace_gets_no_page_json_of_an_app_made_of_files() {
    let world = World::new();
    let made = [
        (
            "app.blocks".to_string(),
            b"root = Page(\"Todo\", [])".to_vec(),
        ),
        (
            "page.json".to_string(),
            br#"{"dataFolder":"data"}"#.to_vec(),
        ),
    ];
    let stored = crate::page_publish::store_files(&world.layout, SPACE, &made, 2).unwrap();
    let todo = world
        .store
        .publish_page_version(&NewVersion {
            owner_user_id: "alice",
            space_id: SPACE,
            path: "apps/todo/app.blocks",
            kind: "app",
            title: "todo",
            size: None,
            refresh_note: None,
            agent_urn: "urn:vam:agent:test",
            agent_version: "1.0.0",
            thread_id: "",
            manifest_hash: &stored.manifest_hash,
            source_manifest: None,
            run_id: "run-1",
            call_id: "",
            bytes_total: stored.bytes_total,
            asset_count: stored.asset_count,
            clean_report: "[]",
            published_by: None,
            made_from: None,
        })
        .unwrap()
        .page_id;
    world.move_all();
    world.add_version(&todo, &files(&[("app.db", b"rows")]));
    let removed = world.remove(SpaceRemovalKind::Emptied).unwrap();
    assert_eq!(removed, Removed::Emptied { apps_kept: 2 });
    assert_eq!(
        world.head(),
        ["apps/bills/page.json", "apps/todo/app.blocks"]
    );
}

/// A failure before the first row, file or HEAD goes takes the mark back, and no later round does
/// anything.
#[tokio::test]
async fn a_failed_delete_is_never_finished_later() {
    let world = World::new();
    let other = world.publish("other", Some("data"));
    world.move_all();
    world.add_version(&other, &files(&[("o", b"other")]));
    world.block(&world.bills);
    let stopped = world.remove(SpaceRemovalKind::Workspace).unwrap_err();
    assert!(!stopped.late);
    // The newest goes first, so the later apps are gone, and they are named.
    assert_eq!(stopped.deleted, [other.clone(), world.empty.clone()]);
    let failed = matches!(&stopped.why, Why::App { page_id, .. } if *page_id == world.bills);
    assert!(failed, "{stopped:?}");
    assert_eq!(world.mark(), None);
    world.unblock(&world.bills);
    let before = world.everything();
    assert_eq!(world.finish(), Reaped::default());
    assert_eq!(world.everything(), before);
    assert_eq!(world.newest(&world.bills)[0].1, b"newer data");
    assert!(world.disk_has(NOTES) && world.has_space());

    // The same when the rows can't be deleted, for a delete and for an emptying before its HEAD.
    for (kind, trigger) in [
        (SpaceRemovalKind::Workspace, "DELETE ON spaces"),
        (
            SpaceRemovalKind::Emptied,
            "UPDATE OF facts ON data_removals",
        ),
    ] {
        let world = World::new();
        world.sql(&format!(
            "CREATE TRIGGER no BEFORE {trigger} BEGIN SELECT RAISE(ABORT, 'no'); END"
        ));
        let head = world.head_hash();
        let stopped = world.remove(kind).unwrap_err();
        assert!(!stopped.late, "{kind:?} {stopped:?}");
        assert_eq!(world.mark(), None);
        assert_eq!(world.head_hash(), head);
        world.sql("DROP TRIGGER no");
        assert_eq!(world.finish(), Reaped::default());
        assert!(world.has_space() && world.disk_has(NOTES));
    }

    // A round that waits for the turn reads the mark again when it has it.
    let world = World::new();
    world.block(&world.bills);
    let held = world.changes().hold(SPACE, None).await.unwrap();
    let watch = |step: Step| {
        if step == Step::Marked {
            assert!(world.started());
            assert_eq!(world.finish(), Reaped::default());
        }
    };
    world
        .remove_watched(SpaceRemovalKind::Workspace, &watch)
        .unwrap_err();
    drop(held);
    assert_eq!(world.remover().finish(SPACE), Ok(None));
    assert!(world.has_space() && world.disk_has(NOTES));
}

/// A failure after the point of no return leaves the mark, and the next round finishes it.
#[test]
fn a_late_failure_is_finished_later() {
    for kind in BOTH {
        let world = World::new();
        world.sql(
            "CREATE TRIGGER no BEFORE INSERT ON cleanup_items
             BEGIN SELECT RAISE(ABORT, 'no'); END",
        );
        let stopped = world.remove(kind).unwrap_err();
        assert!(stopped.late, "{kind:?} {stopped:?}");
        assert!(world.started());
        world.sql("DROP TRIGGER no");
        world.finish();
        assert!(!world.started());
        assert_eq!(world.has_space(), kind == SpaceRemovalKind::Emptied);
    }
}

#[test]
fn an_app_without_data_leaves_no_history_behind() {
    for kind in BOTH {
        let world = World::new();
        assert!(world.history_path(&world.empty).exists());
        world.remove(kind).unwrap();
        assert!(!world.history_path(&world.empty).exists());
        assert!(world.row(&world.empty).is_none());
        let kept = world.history_path(&world.bills).exists();
        assert_eq!(kept, kind == SpaceRemovalKind::Emptied);
    }
}

#[test]
fn a_history_without_a_row_counts_as_data() {
    let world = World::new();
    world.sql("DELETE FROM data_sets");
    // Both have a history that may hold data: nobody can say what it is.
    assert_eq!(world.remover().apps_with_data(SPACE).unwrap(), 2);
    // Emptying takes it back first.
    world.remove(SpaceRemovalKind::Emptied).unwrap();
    assert_eq!(world.newest(&world.bills)[0].1, b"newer data");
    assert!(world.row(&world.bills).is_some());

    let world = World::new();
    world.sql("DELETE FROM data_sets");
    world.remove(SpaceRemovalKind::Workspace).unwrap();
    for page in [&world.bills, &world.empty] {
        assert!(!world.history_path(page).exists());
    }
}

#[test]
fn which_apps_count_as_apps_with_data() {
    let counts = |world: &World| {
        let apps = world.remover().apps(SPACE).unwrap();
        let mut counts: Vec<&str> = Vec::new();
        for app in apps.iter().filter(|app| app.with_data) {
            let names = [(&world.bills, "bills"), (&world.empty, "empty")];
            let name = names.iter().find(|(id, _)| **id == app.page.page_id);
            counts.push(name.map_or("another", |(_, name)| name));
        }
        counts.join(" ")
    };
    // Moved, and empty.
    assert_eq!(counts(&World::new()), "bills");
    // Not moved.
    assert_eq!(counts(&World::unmoved()), "bills");
    // The move failed: the files are still in HEAD.
    let world = World::unmoved();
    std::fs::write(world.layout.data_sets_dir(), b"in the way").unwrap();
    world.move_all();
    std::fs::remove_file(world.layout.data_sets_dir()).unwrap();
    assert_eq!(counts(&world), "bills");
    // Two apps' folders overlap.
    let world = World::without_apps();
    world.publish("bills", Some("data"));
    world.publish("bills/data/sub", Some("in"));
    world.set_head(&files(&[("apps/bills/data/sub/in/x", b"x")]));
    world.move_all();
    // The older one's history has the files of both.
    assert_eq!(counts(&world), "another another");
    let stopped = world.remove(SpaceRemovalKind::Emptied).unwrap_err();
    assert_eq!(stopped.why.word(), "overlap");
    // Unreadable.
    let world = World::new();
    world.damage(&world.empty);
    assert_eq!(counts(&world), "bills empty");
    // The first save failed.
    let world = World::new();
    world
        .store
        .set_data_set_state(&world.empty, State::NotSaved, None)
        .unwrap();
    assert_eq!(counts(&world), "bills empty");
    // Its data was deleted: one empty version is left after the numbers of the old ones.
    let world = World::new();
    let changer = Changer::new(&world.node.lab.store, &world.layout);
    changer
        .delete(&world.bills, RemovalKind::Data, &alice())
        .unwrap();
    assert_eq!(counts(&world), "");
}

#[test]
fn overlapping_apps_go_newest_first() {
    for moved in [true, false] {
        let world = World::without_apps();
        let older = world.publish("bills", Some("data"));
        let newer = world.publish("bills/data/sub", Some("in"));
        world.set_head(&files(&[
            ("apps/bills/data/a", b"older"),
            ("apps/bills/data/sub/in/x", b"newer"),
        ]));
        if moved {
            world.move_all();
        }
        assert_eq!(
            world.remove(SpaceRemovalKind::Workspace),
            Ok(Removed::Deleted)
        );
        for page in [&older, &newer] {
            assert!(!world.history_path(page).exists());
            assert!(world.store.get_page_any_owner(page).unwrap().is_none());
        }
        assert!(!world.has_space());
    }
}

#[test]
fn an_app_that_was_never_moved_is_moved_before_emptying() {
    let world = World::unmoved();
    assert!(world.row(&world.bills).is_none());
    world.remove(SpaceRemovalKind::Emptied).unwrap();
    assert_eq!(world.newest(&world.bills), [("a".into(), DATA.to_vec())]);
    assert_eq!(world.head(), ["apps/bills/page.json"]);
}

#[tokio::test]
async fn an_unreadable_app_stops_the_emptying() {
    let page = crate::data_sets::tests::page_json(Some("data"));
    // Published files, the history, and a move that fails.
    type Break<'a> = &'a dyn Fn(&World);
    let cases: [(&str, Break<'_>); 3] = [
        ("unreadable", &|w| {
            let piece = w
                .layout
                .chunk_path(&vam_storage::sha256_hex(page.as_bytes()));
            std::fs::remove_file(piece).unwrap();
        }),
        ("unreadable", &|w| w.damage(&w.bills)),
        ("overlap", &|w| {
            w.publish("bills/data/sub", Some("in"));
            w.add_version(
                &w.bills,
                &files(&[("a", DATA), ("sub/in/x", b"of the other")]),
            );
        }),
    ];
    for (reason, breaks) in cases {
        let world = World::new();
        breaks(&world);
        let before = world.everything();
        let reply = world.ask(Some("keep")).await.unwrap_err();
        assert_eq!(reply.http_status, 409, "{reason}");
        assert_eq!(reply.body["errorCode"], "app_data_unavailable");
        assert_eq!(reply.body["reason"], reason);
        assert!(reply.body["failedPageId"].is_string());
        assert_eq!(world.mark(), None);
        let after = world.everything();
        for (name, what) in &before {
            assert_eq!(after.get(name), Some(what), "{reason} {name}");
        }
        // The reaper leaves it alone for a day.
        world
            .sql("UPDATE apps SET retention_json = '{\"mode\":\"idle_ttl\",\"idleTtlSeconds\":0}'");
        let now = crate::spaces::now() + 10;
        assert_eq!(world.reap(now), Reaped::default());
        assert!(world.store.is_left_alone(SPACE, now + 24 * 3600 - 1));
        assert!(!world.store.is_left_alone(SPACE, now + 24 * 3600));
    }
}

#[test]
fn an_emptied_workspace_is_not_emptied_every_minute() {
    let world = World::new();
    let ledger = std::sync::Arc::new(vam_telemetry::PartitionedAuditLedger::new());
    world.store.set_audit_ledger(ledger.clone());
    world.sql("UPDATE apps SET retention_json = '{\"mode\":\"idle_ttl\",\"idleTtlSeconds\":60}'");
    let now = crate::spaces::now();
    let emptied = Reaped {
        deleted: vec![],
        emptied: vec![SPACE.to_string()],
    };
    assert_eq!(world.reap(now + 100), emptied);
    assert_eq!(world.reap(now + 160), Reaped::default());
    assert_eq!(world.reap(now + 1_000_000), Reaped::default());
    let partition = vam_telemetry::tenant::TenantContext::partition_key(
        vam_telemetry::current_tenant_id().as_str(),
        "space-retention",
    );
    let audited = ledger.read_partition(&partition);
    let audited: Vec<&str> = audited.iter().map(|r| r.event_type.as_str()).collect();
    assert_eq!(audited, ["space.emptied"]);
    // Used, and idle again.
    world.sql("UPDATE spaces SET last_active_at = last_active_at + 1000");
    assert_eq!(world.reap(now + 1010), Reaped::default());
    assert_eq!(world.reap(now + 1100), emptied);
    // Without its last app, the workspace itself goes.
    let changer = Changer::new(&world.node.lab.store, &world.layout);
    changer
        .delete(&world.bills, RemovalKind::App, &alice())
        .unwrap();
    assert_eq!(world.reap(now + 1200).deleted, [SPACE]);
    assert!(!world.has_space());
}

#[tokio::test]
async fn an_idle_workspace_stays_while_a_moved_apps_history_is_unsound() {
    // Without another app with data it would be deleted, with one it would be emptied.
    for another in [false, true] {
        let world = World::new();
        if another {
            world.add_version(&world.empty, &files(&[("a", b"of empty")]));
        }
        world.share(&world.bills).await;
        let history = world.history_path(&world.bills);
        let good = std::fs::read(&history).unwrap();
        world.damage(&world.bills);
        world.sql(
            "UPDATE apps SET retention_json = '{\"mode\":\"idle_ttl\",\"idleTtlSeconds\":60}'",
        );
        let now = crate::spaces::now() + 100;
        assert_eq!(world.reap(now), Reaped::default(), "{another}");
        assert!(world.has_space() && !world.started(), "{another}");
        assert!(world.store.is_left_alone(SPACE, now + 24 * 3600 - 1));
        // Readable again, it goes like any idle one.
        std::fs::write(&history, good).unwrap();
        let reaped = world.reap(now + 24 * 3600);
        let gone = if another {
            reaped.emptied
        } else {
            reaped.deleted
        };
        assert_eq!(gone, [SPACE], "{another}");
    }
}

#[tokio::test]
async fn a_damaged_moved_app_stops_no_delete_by_a_person() {
    let world = World::new();
    world.share(&world.bills).await;
    world.damage(&world.bills);
    assert_eq!(
        world.remove(SpaceRemovalKind::Workspace),
        Ok(Removed::Deleted)
    );
}

#[tokio::test]
async fn a_switched_off_agent_keeps_its_apps_for_looking() {
    let world = World::new();
    world
        .store
        .deactivate_app("alice", &world.app, false)
        .unwrap();
    let now = crate::spaces::now();
    let later = now + DEACTIVATION_GRACE_SECS + 10;
    assert_eq!(world.reap(now + 10), Reaped::default());
    assert!(!world.store.space_is_retired(SPACE, now + 10).unwrap());
    assert_eq!(world.reap(later).emptied, [SPACE]);
    assert!(world.store.space_is_retired(SPACE, later).unwrap());
    let page = world
        .store
        .get_page_any_owner(&world.bills)
        .unwrap()
        .unwrap();
    let changer = Changer::new(&world.node.lab.store, &world.layout);
    assert_eq!(changer.check_readable(&page), Ok(()));
    let changes = world.changes();
    let gone = changes.delete(world.bills.clone(), SPACE.into(), RemovalKind::App, alice());
    gone.await.unwrap();
    assert_eq!(world.reap(later + 60).deleted, [SPACE]);
}

#[tokio::test]
async fn a_run_that_starts_during_emptying_waits() {
    let world = World::new();
    let held = world.changes().hold(SPACE, None).await.unwrap();
    let seen = RefCell::new(0);
    let watch = |step: Step| {
        // Neither a turn nor the lock can be had, up to the last step.
        assert!(world.queues.try_idle_turn(SPACE).is_none(), "{step:?}");
        assert!(world.wm.acquire_lock(SPACE, S).is_err(), "{step:?}");
        *seen.borrow_mut() += 1;
    };
    world
        .remove_watched(SpaceRemovalKind::Emptied, &watch)
        .unwrap();
    assert!(seen.into_inner() >= Step::EMPTYING.len());
    // A run start that waits gets the workspace when the emptying lets go.
    let queues = world.queues;
    let start = tokio::spawn(queues.run_start(SPACE, Duration::from_secs(20)));
    tokio::time::sleep(Duration::from_millis(50)).await;
    assert!(!start.is_finished());
    drop(held);
    assert!(start.await.unwrap().is_ok());
    world.start(S, None);
    assert!(world.read(S, "apps/bills/data/a").is_some());
}

#[test]
fn a_lost_head_after_emptying_gives_the_emptied_files() {
    let world = World::new();
    let old = world.head_hash().unwrap();
    crate::manager::record_workspace_snapshot(&world.store, S, SPACE, "snap-1", &old, None, None)
        .unwrap();
    world.remove(SpaceRemovalKind::Emptied).unwrap();
    std::fs::remove_file(world.layout.head_path(SPACE)).unwrap();
    let newest = world.store.find_latest_snapshot_for_workspace(SPACE);
    let newest = newest.unwrap().unwrap().drive9_manifest_hash;
    world.manifests().write_head(SPACE, &newest).unwrap();
    assert_eq!(world.head(), ["apps/bills/page.json"]);
}

#[test]
fn a_background_apply_never_writes_into_an_emptied_workspace() {
    let world = World::new();
    world.cut_after(SpaceRemovalKind::Emptied, Step::HeadReplaced);
    // An apply reserves the workspace before it writes.
    let reserve = || world.store.reserve_workspace(SPACE, "run-j", i64::MAX);
    assert!(reserve().is_err());
    world.finish();
    assert_eq!(world.count("SELECT count(*) FROM background_jobs"), 0);
    let copy = world.layout.manifests_dir(COPY);
    assert!(!copy.exists());
    // And an apply that has it already keeps the emptying away.
    let world = World::new();
    world.add_run(S, "run-j");
    world
        .store
        .reserve_workspace(SPACE, "run-j", i64::MAX)
        .unwrap();
    assert_eq!(world.reap(i64::MAX / 2), Reaped::default());
    assert!(world.disk_has(NOTES) && !world.started());
}

#[test]
fn a_started_app_delete_is_finished_first() {
    for kind in BOTH {
        let world = World::new();
        cut_app_delete(&world, &world.bills);
        world.remove(kind).unwrap();
        // The app was deleted by its own delete, so emptying keeps none.
        assert!(!world.history_path(&world.bills).exists());
        assert_eq!(world.has_space(), kind == SpaceRemovalKind::Emptied);

        // One that can't be finished stops it, and nothing changes.
        let world = World::new();
        cut_app_delete(&world, &world.bills);
        world.block(&world.bills);
        let stopped = world.remove(kind).unwrap_err();
        assert!(!stopped.late && stopped.deleted.is_empty(), "{stopped:?}");
        assert_eq!(world.mark(), None);
        assert!(world.disk_has(NOTES) && world.has_space());
        assert!(world.history_path(&world.empty).exists());
    }
}

fn cut_app_delete(world: &World, page: &str) {
    let watch = |step| assert!(step != crate::page_data::Step::Marked, "cut off");
    let changer = Changer::watched(&world.node.lab.store, &world.layout, &watch);
    let cut = std::panic::AssertUnwindSafe(|| changer.delete(page, RemovalKind::App, &alice()));
    assert!(std::panic::catch_unwind(cut).is_err());
}

#[tokio::test]
async fn nothing_is_accepted_in_a_half_deleted_workspace() {
    for (kind, step) in [
        (SpaceRemovalKind::Workspace, Step::AppDeleted),
        (SpaceRemovalKind::Emptied, Step::HeadReplaced),
    ] {
        let world = World::new();
        let page = world
            .store
            .get_page_any_owner(&world.bills)
            .unwrap()
            .unwrap();
        world.cut_after(kind, step);
        let conflict = |e: OrchestratorError| matches!(e, OrchestratorError::Conflict(_));
        // Runs, uploads, and messages for later.
        assert!(conflict(
            world.store.refuse_if_space_is_going(SPACE).unwrap_err()
        ));
        assert!(conflict(
            world
                .store
                .reserve_workspace(SPACE, RUN, i64::MAX)
                .unwrap_err()
        ));
        assert!(conflict(
            world.data_session(S).move_before_start().unwrap_err()
        ));
        // The data routes.
        let closed = Refusal::Unavailable("deleting");
        let changer = Changer::new(&world.node.lab.store, &world.layout);
        assert_eq!(changer.check_readable(&page), Err(closed.clone()));
        let restored = world.changes().go_back(page, 1, "alice".into()).await;
        assert_eq!(restored.unwrap_err(), closed);
        let changes = world.changes();
        let deleted = changes.delete(
            world.bills.clone(),
            SPACE.into(),
            RemovalKind::Data,
            alice(),
        );
        assert_eq!(deleted.await, Err(closed));
        assert!(world.started());
    }
}

#[tokio::test]
async fn a_stuck_removal_tells_the_owner_and_the_admins_once_a_day() {
    let world = World::new();
    world.cut_after(SpaceRemovalKind::Workspace, Step::Marked);
    world.block(&world.bills);
    for _ in 0..2 {
        world.finish();
        assert!(world.told().is_empty());
    }
    world.finish();
    let told = world.told();
    let people: Vec<&str> = told.iter().map(|(user, _)| user.as_str()).collect();
    assert_eq!(people, ["alice", "olga", "operator", "oscar"]);
    let text = &told[0].1;
    assert!(
        text.contains(SPACE) && text.contains(&world.bills),
        "{text}"
    );
    assert!(!text.contains("bills "), "no title: {text}");
    let sent = "SELECT count(*) FROM notifications WHERE kind = 'workspace.removal_stuck'";
    world.finish();
    assert_eq!(world.count(sent), 4);
    // The next day, once more, and only one of them is open.
    world.sql("UPDATE data_removals SET last_notice_at = last_notice_at - 86400001");
    world.finish();
    assert_eq!(world.count(sent), 8);
    assert_eq!(world.told().len(), 4);
    // Finished: the workspace is gone, and what people were told is cleared, not removed.
    world.unblock(&world.bills);
    world.finish();
    assert!(!world.has_space());
    assert!(world.told().is_empty());
    assert_eq!(world.count(sent), 8);
}

#[tokio::test]
async fn a_stuck_app_delete_gives_the_notice_too() {
    let world = World::new();
    cut_app_delete(&world, &world.bills);
    world.block(&world.bills);
    let finish = || finish_where_free(&world.store, &world.layout, world.queues).unwrap();
    for _ in 0..3 {
        assert!(world.told().is_empty());
        finish();
    }
    assert_eq!(world.told().len(), 4);
    assert!(world.told()[0].1.contains(&world.bills));
    world.unblock(&world.bills);
    finish();
    assert!(world.told().is_empty());
}

#[tokio::test]
async fn keep_never_carries_out_a_delete() {
    for step in [Step::Marked, Step::AppDeleted, Step::RowsGone] {
        let world = World::new();
        world.cut_after(SpaceRemovalKind::Workspace, step);
        let gone = match step {
            Step::Marked => vec![],
            Step::AppDeleted => vec![world.empty.clone()],
            _ => vec![world.empty.clone(), world.bills.clone()],
        };
        for choice in [Some("keep"), None] {
            let reply = world.ask(choice).await.unwrap_err();
            assert_eq!(reply.http_status, 409, "{step:?}");
            assert_eq!(reply.body["errorCode"], "app_data_delete_begun");
            assert_eq!(reply.body["deletedPageIds"], serde_json::json!(gone));
        }
        assert!(world.started());
        let bills = world.history_path(&world.bills).exists();
        assert_eq!(bills, step != Step::RowsGone);
    }
}

#[tokio::test]
async fn a_stuck_removal_can_be_tried_again_by_hand() {
    // A delete that has begun, with the workspace's row there or gone.
    for step in [Step::Marked, Step::AppDeleted, Step::RowsGone] {
        let world = World::new();
        world.cut_after(SpaceRemovalKind::Workspace, step);
        assert_eq!(world.ask(Some("delete")).await.unwrap(), Removed::Deleted);
        assert!(!world.started() && !world.has_space());
        assert_eq!(
            world.ask(Some("delete")).await.unwrap_err().http_status,
            500
        );
    }
    // An emptying that has begun.
    let cut = |step| {
        let world = World::new();
        world.cut_after(SpaceRemovalKind::Emptied, step);
        world
    };
    for step in [Step::Marked, Step::HeadReplaced, Step::RowsGone] {
        let world = cut(step);
        let reply = world.ask(None).await.unwrap_err();
        assert_eq!(reply.body["errorCode"], "app_data_choice_needed");
        assert!(world.started());
        let kept = Removed::Emptied { apps_kept: 1 };
        assert_eq!(world.ask(Some("keep")).await.unwrap(), kept);
        assert!(!world.started() && world.has_space());

        let world = cut(step);
        assert_eq!(world.ask(Some("delete")).await.unwrap(), Removed::Deleted);
        assert!(!world.started() && !world.has_space());
        assert!(!world.history_path(&world.bills).exists());
    }
    // Someone else's, or by another App's name: not found, whatever has begun.
    let world = World::new();
    world.cut_after(SpaceRemovalKind::Workspace, Step::RowsGone);
    for (owner, app) in [("mia", world.app.as_str()), ("alice", "app_other")] {
        let ask = Request {
            owner: owner.into(),
            app_id: app.into(),
            space_id: SPACE.into(),
            app_data: Some("delete".into()),
        };
        let refused = world.changes().remove_space(ask).await.unwrap_err();
        let refused = refused.reply(&world.store, owner).unwrap_err();
        assert!(matches!(refused, OrchestratorError::NotFound(_)));
    }
    assert!(world.started());
}

/// What an emptying does with the rows of a table. A new table fails the test below until someone
/// decides.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Fate {
    /// Exactly what a delete does with them.
    Same,
    /// Those of a kept app stay, all others go as a delete does it.
    App,
    /// They are the workspace itself, which stays.
    Space,
}

const FATES: [(Fate, &str); 3] = [
    (Fate::Space, "snapshots space_create_keys spaces"),
    (
        Fate::App,
        "app_events app_told app_values data_copies data_sets page_app_calls page_audience_users page_reads \
         page_versions pages pin_stored_calls pins restored_agents",
    ),
    (Fate::Same, SAME),
];
const SAME: &str = "\
    agent_access agent_access_policy agent_access_replays agent_admins agents api_keys app_copies \
    app_create_keys app_limits app_space_creates app_surfaces approvals apps attempts \
    background_jobs catalog_origins change_proposals connector_code_exchanges \
    connector_connections connector_releases contact_link_failures contacts dashboards data_copy_sets data_set_daily_job \
    delegations denials effect_journal gap_notes hitl_grants hitl_pending host_secrets \
    hsp_broker_approvals hsp_broker_tools image_releases mcp_connections mcp_session_fence_keys \
    memory_erasures memory_note_removals models node_connector_client_revisions node_connector_clients node_copies_settings node_enabled_connectors \
    node_marketplace_installs node_marketplace_keys node_marketplace_tags node_marketplaces node_notify_settings \
    node_operator_settings node_restores node_sharing_settings node_theme node_theme_fonts node_voice \
    notification_deliveries notification_migrations notification_prefs notifications paused_marks \
    playbooks policies prepared_threads receipt_effects_marker requests run_checkpoint_grants run_checkpoints \
    run_context_urls run_decisions run_hook_context run_images run_inbox run_isolation \
    run_metering run_models run_plans run_playbook run_playbook_steps run_receipts run_requests \
    run_reservations run_resume run_routes run_sources run_stop_marks run_suspend \
    run_suspend_note run_workspace_heads runs session_egress_allows session_images \
    session_resource_usage session_tokens session_tool_catalog session_tool_egress \
    session_tool_targets sessions skill_packages skills space_version_keys thread_tool_use \
    thread_tool_use_since threads tool_choices turn_commits users voice_use workflow_evaluations workflow_outbox \
    workspace_kept";

#[test]
fn emptying_removes_all_a_delete_removes_except_the_apps() {
    let world = World::new();
    let old = world.head_hash().unwrap();
    crate::manager::record_workspace_snapshot(&world.store, S, SPACE, "snap-1", &old, None, None)
        .unwrap();
    fill_every_table(&world);
    let (emptied, deleted) = (world.copy(), world.copy());
    emptied.remove(SpaceRemovalKind::Emptied).unwrap();
    deleted.remove(SpaceRemovalKind::Workspace).unwrap();
    let (emptied_rows, deleted_rows) = (emptied.rows(), deleted.rows());
    let mut seen = Vec::new();
    for (table, before) in world.rows() {
        assert!(!before.is_empty(), "{table} has no row to look at");
        let after = (&emptied_rows[&table], &deleted_rows[&table]);
        let fate = match after {
            _ if ["spaces", "space_create_keys"].contains(&table.as_str()) => {
                assert_eq!((after.0.len(), after.1.len()), (1, 0), "{table}");
                Fate::Space
            }
            // Its newest row names the new HEAD.
            _ if table == "snapshots" => Fate::Space,
            (emptied, deleted) if emptied == deleted => Fate::Same,
            _ => Fate::App,
        };
        // The marks say which of the two was done.
        if table == "data_removals" || table.starts_with("cleanup_") {
            continue;
        }
        if fate == Fate::App {
            for row in after.0.iter().filter(|row| !after.1.contains(row)) {
                // The stored calls of a pin belong to the page that is pinned, by its first pin.
                let id = match table.as_str() {
                    "pin_stored_calls" => emptied_rows["pins"][0]["pin_id"].clone(),
                    _ => Value::Text(emptied.bills.clone()),
                };
                assert!(row.values().any(|v| *v == id), "{table}: {row:?}");
            }
        }
        seen.push((table, fate));
    }
    let known: Vec<(String, Fate)> = FATES
        .iter()
        .flat_map(|(fate, tables)| tables.split_whitespace().map(|t| (t.to_string(), *fate)))
        .collect();
    let new: Vec<_> = seen.iter().filter(|s| !known.contains(s)).collect();
    assert!(new.is_empty(), "decide about these: {new:#?}");
    assert_eq!(seen.len(), known.len());

    // The files: what stays longer than after a delete belongs to the kept app.
    let mut files = (BTreeMap::new(), BTreeMap::new());
    for (world, files) in [(&emptied, &mut files.0), (&deleted, &mut files.1)] {
        let sets = world.layout.data_sets_dir();
        let root = sets.parent().unwrap();
        list_tree(root, root, files);
    }
    let head = emptied.head_hash().unwrap();
    for name in files.0.keys().filter(|name| !files.1.contains_key(*name)) {
        let of_app = name.contains(&emptied.bills);
        let of_space = name.ends_with("HEAD") || name.contains(&head) || name.contains("/page-");
        assert!(of_app || of_space, "{name}");
    }
}

/// Puts a row into every table: of the workspace, its run, its chat and its session, and for the
/// tables of pages one for each app.
fn fill_every_table(world: &World) {
    let conn = world.store.connection.lock().unwrap();
    conn.execute_batch("PRAGMA ignore_check_constraints = ON; PRAGMA foreign_keys = OFF")
        .unwrap();
    for table in tables(&conn) {
        let columns: Vec<(String, String)> = {
            let mut stmt = conn
                .prepare(&format!("PRAGMA table_info({table})"))
                .unwrap();
            let columns = stmt.query_map([], |r| Ok((r.get(1)?, r.get(2)?))).unwrap();
            columns.map(Result::unwrap).collect()
        };
        let sql = format!("SELECT count(*) FROM {table}");
        let rows: i64 = conn.query_row(&sql, [], |r| r.get(0)).unwrap();
        let has_page = columns.iter().any(|(name, _)| name == "page_id");
        let named = has_page && table != "data_removals";
        if rows > 0 && (!named || ["pages", "page_versions", "data_sets"].contains(&&*table)) {
            continue;
        }
        let pages = match has_page {
            true => vec![&world.bills, &world.plain],
            false => vec![&world.bills],
        };
        for (n, page) in pages.into_iter().enumerate() {
            let values: Vec<Value> = columns
                .iter()
                .map(|(name, kind)| match name.as_str() {
                    "page_id" => Value::Text(page.clone()),
                    // One of the workspace itself would keep the removal away.
                    "workspace_id" if table == "run_reservations" => Value::Text("ws".into()),
                    "space_id" | "workspace_id" | "primary_space_id" => Value::Text(SPACE.into()),
                    "run_id" => Value::Text(RUN.into()),
                    "session_id" => Value::Text(S.into()),
                    "thread_id" | "thread_ref" => Value::Text("th-1".into()),
                    "facts" | "resolved_at" => Value::Null,
                    "state" if table == "data_removals" => Value::Text("done".into()),
                    "observed_state" => Value::Text("TERMINATED".into()),
                    // A copy whose files are gone hears of no delete.
                    "files_gone" => Value::Integer(0),
                    "state" if table == "runs" => Value::Text("COMPLETED".into()),
                    _ if kind.starts_with("INT") => Value::Integer(n as i64 + 1),
                    _ => Value::Text(format!("{{\"x\":{n}}}")),
                })
                .collect();
            let marks = vec!["?"; values.len()].join(", ");
            conn.execute(
                &format!("INSERT INTO {table} VALUES ({marks})"),
                rusqlite::params_from_iter(values),
            )
            .unwrap_or_else(|e| panic!("{table}: {e}"));
        }
    }
}

/// Whether a clean-up will look at the piece with these bytes.
fn is_noted(world: &World, bytes: &[u8]) -> bool {
    world.count(&format!(
        "SELECT COUNT(*) FROM cleanup_items WHERE kind = 'piece' AND name = '{}'",
        vam_storage::sha256_hex(bytes)
    )) > 0
}

#[test]
fn every_way_a_workspace_goes_notes_its_pieces() {
    for kind in BOTH {
        let world = World::new();
        world.remove(kind).unwrap();
        assert!(is_noted(&world, NOTES), "{kind:?}");
        assert!(is_noted(&world, COPIED), "{kind:?}: the background copy");
    }
    // How a job's end removes its copy, and how a workspace without apps goes.
    let world = World::new();
    remove_space_tree_in(&world.store, &world.layout, COPY);
    assert!(is_noted(&world, COPIED) && !is_noted(&world, NOTES));
}

#[test]
fn disk_images_go_with_the_workspace_and_with_a_copy() {
    let world = World::new();
    let images = |space: &str| world.layout.workspace_templates_dir(space);
    std::fs::create_dir_all(images(COPY).join("tpl")).unwrap();
    remove_space_tree_in(&world.store, &world.layout, COPY);
    assert!(!images(COPY).exists() && images(SPACE).exists());
    for kind in BOTH {
        let world = World::new();
        world.remove(kind).unwrap();
        assert!(!world.layout.workspace_templates_dir(SPACE).exists());
    }
}

#[test]
fn an_app_without_data_never_stops_the_emptying() {
    let world = World::without_apps();
    let bills = world.publish("bills", Some("data"));
    world.set_head(&files(&[("apps/bills/data/a", DATA)]));
    world.move_all();
    // Its folder overlaps the one of `bills`, so it can't be moved.
    let other = world.publish("bills/data/sub", Some("in"));
    let emptied = world.remove(SpaceRemovalKind::Emptied);
    assert_eq!(emptied, Ok(Removed::Emptied { apps_kept: 1 }));
    assert_eq!(world.newest(&bills), [("a".into(), DATA.to_vec())]);
    assert!(world.store.get_page_any_owner(&other).unwrap().is_none());
}

#[test]
fn a_list_that_cant_be_read_now_keeps_the_folder() {
    let world = World::new();
    // A folder in its place: the read fails, and not because the list is damaged.
    let list = world.layout.manifests_dir(COPY).join("ab");
    std::fs::create_dir(&list).unwrap();
    remove_space_tree_in(&world.store, &world.layout, COPY);
    assert!(world.layout.workspace_dir(COPY).exists());
    std::fs::remove_dir(&list).unwrap();
    remove_space_tree_in(&world.store, &world.layout, COPY);
    assert!(!world.layout.workspace_dir(COPY).exists());
    assert!(is_noted(&world, COPIED));
}

#[test]
fn pieces_of_deleted_data_belong_to_its_mark_too() {
    let world = World::unmoved();
    world.move_all();
    let changer = Changer::new(&world.node.lab.store, &world.layout);
    changer
        .delete(&world.bills, RemovalKind::Data, &alice())
        .unwrap();
    world.remove(SpaceRemovalKind::Emptied).unwrap();
    let marks = world.count(&format!(
        "SELECT COUNT(*) FROM cleanup_items i JOIN data_removals m ON m.id = i.mark_id
         WHERE i.kind = 'piece' AND i.name = '{}' AND m.kind = 'data'",
        vam_storage::sha256_hex(DATA)
    ));
    assert_eq!(marks, 1);
}

#[test]
fn erasing_a_space_deletes_this_run_choices() {
    use crate::whose_words::testing::Chat;

    let gone = Chat::new();
    let kept = gone.elsewhere();
    for (chat, run, session) in [(&gone, "run-1", "sess-1"), (&kept, "run-2", "sess-2")] {
        chat.clear_run(run, session);
        chat.sql(
            "INSERT INTO tool_choices \
             (choice_id, space_id, run_id, target, decision, created_at, approval_id) \
             VALUES (?1, ?1, ?2, 'builtin:write_file', 'allow', 0, 'a')",
            [chat.space.as_str(), run],
        );
    }
    let conn = gone.store.connection.lock().unwrap();
    erase_space_rows(&conn, &gone.space).unwrap();
    let count = |space: &str| -> i64 {
        conn.query_row(
            "SELECT COUNT(*) FROM tool_choices WHERE space_id = ?1 AND run_id <> ''",
            [space],
            |row| row.get(0),
        )
        .unwrap()
    };
    assert_eq!(count(&gone.space), 0);
    assert_eq!(count(&kept.space), 1);
}

#[test]
fn erasing_a_space_deletes_its_choices() {
    use crate::whose_words::testing::Chat;
    use crate::whose_words::{check_session, note_flagged};

    let gone = Chat::new();
    let kept = gone.elsewhere();
    for (chat, run, session) in [(&gone, "run-1", "sess-1"), (&kept, "run-2", "sess-2")] {
        chat.clear_run(run, session);
        note_flagged(&chat.store, session, run);
        chat.sql(
            "INSERT INTO tool_choices \
             (choice_id, space_id, target, decision, created_at, approval_id) \
             VALUES (?1, ?1, 'builtin:write_file', 'allow', 0, 'a')",
            [&chat.space],
        );
    }
    let conn = gone.store.connection.lock().unwrap();
    erase_space_rows(&conn, &gone.space).unwrap();
    let count =
        |sql: &str, key: &str| -> i64 { conn.query_row(sql, [key], |row| row.get(0)).unwrap() };
    let choices = "SELECT COUNT(*) FROM tool_choices WHERE space_id = ?1";
    let chats = "SELECT COUNT(*) FROM paused_marks WHERE kind = 'chat' AND key1 = ?1";
    let runs = "SELECT COUNT(*) FROM paused_marks WHERE kind = 'run' AND key1 = ?1";
    assert_eq!(count(choices, &gone.space), 0);
    assert_eq!(count(chats, &gone.space), 0);
    assert_eq!(count(choices, &kept.space), 1);
    assert_eq!(count(chats, &kept.space), 1);
    // Other runs may lead back to a run's mark.
    assert_eq!(count(runs, "run-1"), 1);
    drop(conn);
    assert!(!matches!(
        check_session(&gone.store, "sess-1"),
        crate::whose_words::Verdict::Clear(_)
    ));
}
