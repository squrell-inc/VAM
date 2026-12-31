//! The move of an app into its own place (team-apps TA-R4 to TA-R9 and TA-R13): on a node with a
//! real data history, real file lists and the line of the workspace.

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Mutex};
use std::time::Duration;

use super::*;
use crate::app_queue::SpaceQueues;
use crate::app_retention::removing::Remover;
use crate::data_sets::removals::{Asker, RemovalKind};
use crate::data_sets::test_node::Node;
use crate::data_sets::tests::{files, page_json, SPACE};
use crate::page_data::Step;
use crate::page_publish::{store_files, sweep_orphan_manifests};
use crate::page_share::{Level, Named};
use crate::pages::NewVersion;
use crate::session_end::Disposition;

mod after;

pub(crate) const RUN: &str = "urn:vam:run:local.vam.dev/acme/run-mv";

/// Ends app sessions as the idle sweep does, and can fail to save what the machine had.
#[derive(Clone)]
pub(crate) struct Machines {
    pub(crate) node: Arc<Node>,
    pub(crate) unsaved: Arc<AtomicBool>,
}

impl EndAppSession for Machines {
    async fn end(&self, session: String, _space: String) -> Result<(), OrchestratorError> {
        self.node.end(&session, Disposition::Live);
        if self.unsaved.load(Ordering::SeqCst) {
            let conn = self.node.store.connection.lock().unwrap();
            let sql = "UPDATE data_sets SET state = 'not_saved', state_reason = 'disk_full'";
            conn.execute(sql, []).unwrap();
        }
        Ok(())
    }
}

pub(crate) struct Rig {
    pub(crate) node: Arc<Node>,
    pub(crate) page: String,
    pub(crate) changes: Changes<Machines>,
}

pub(crate) fn alice() -> Asker {
    Asker {
        user_id: "alice".into(),
        as_admin: false,
    }
}

/// The data with `a` = these bytes, as [`Node::newest`] tells it.
pub(crate) fn a(bytes: &[u8]) -> Vec<(String, Vec<u8>)> {
    vec![("a".to_string(), bytes.to_vec())]
}

pub(crate) fn yes() -> Watch {
    Arc::new(|_| true)
}

/// Stops the move at the first time it reaches `at`.
fn stop_at(at: MoveStep) -> Watch {
    Arc::new(move |step| step != at)
}

/// Holds the move at `at` until the answered sender says go on. The receiver hears that it is
/// there.
pub(crate) fn held_at(at: MoveStep) -> (Watch, mpsc::Receiver<()>, mpsc::Sender<()>) {
    let (there, reached) = mpsc::channel();
    let (go, wait) = mpsc::channel::<()>();
    let wait = Mutex::new(wait);
    let there = Mutex::new(there);
    let watch: Watch = Arc::new(move |step| {
        if step == at {
            there.lock().unwrap().send(()).unwrap();
            let _ = wait.lock().unwrap().recv_timeout(Duration::from_secs(30));
        }
        true
    });
    (watch, reached, go)
}

pub(crate) async fn arrives(reached: mpsc::Receiver<()>) {
    tokio::task::spawn_blocking(move || reached.recv_timeout(Duration::from_secs(30)).unwrap())
        .await
        .unwrap();
}

impl Rig {
    /// The app `bills` in the workspace of alice, with `a` = one in version 1 of its data and
    /// two in version 2.
    pub(crate) fn new() -> Self {
        let (node, page) = Node::with_bills(&[("a", b"one")]);
        node.add_version(&page, &files(&[("a", b"two")]));
        let node = Arc::new(node);
        let queues = SpaceQueues::new(1, Duration::from_secs(10));
        let changes = Changes {
            store: node.store.clone(),
            layout: node.layout.clone(),
            queues: Box::leak(Box::new(queues)),
            machines: Machines {
                node: node.clone(),
                unsaved: Arc::default(),
            },
        };
        let rig = Self {
            node,
            page,
            changes,
        };
        rig.sql(&format!(
            "INSERT INTO spaces (space_id, owner_user_id, label, is_default, created_via,
                created_at, last_active_at, agent_urn)
             VALUES ('{SPACE}', 'alice', 'Money', 0, 'api', 1, 1, 'urn:vam:agent:test')"
        ));
        let role = crate::users::UserRole::Publisher;
        for user in ["alice", "bob"] {
            let _ = rig.node.store.create_user_with_role(user, user, role);
        }
        rig
    }

    pub(crate) fn sql(&self, sql: &str) {
        let conn = self.node.store.connection.lock().unwrap();
        conn.execute_batch(sql).unwrap();
    }

    pub(crate) fn text(&self, sql: &str) -> Vec<String> {
        let conn = self.node.store.connection.lock().unwrap();
        let mut stmt = conn.prepare(sql).unwrap();
        let columns = stmt.column_count();
        let rows = stmt.query_map([], |r| {
            let values = (0..columns).map(|i| r.get::<_, rusqlite::types::Value>(i));
            let values = values.collect::<rusqlite::Result<Vec<_>>>()?;
            Ok(format!("{values:?}"))
        });
        rows.unwrap().map(Result::unwrap).collect()
    }

    /// Every row of every table.
    pub(crate) fn tables(&self) -> BTreeMap<String, Vec<String>> {
        let names = {
            let conn = self.node.store.connection.lock().unwrap();
            let sql = "SELECT name FROM sqlite_master WHERE type = 'table'";
            let mut stmt = conn.prepare(sql).unwrap();
            let names = stmt.query_map([], |r| r.get::<_, String>(0)).unwrap();
            names.map(Result::unwrap).collect::<Vec<_>>()
        };
        let rows = |name: &String| {
            let mut rows = self.text(&format!("SELECT * FROM \"{name}\""));
            rows.sort();
            rows
        };
        names.iter().map(|n| (n.clone(), rows(n))).collect()
    }

    pub(crate) fn row(&self) -> PageRow {
        let store = &self.node.store;
        store.get_page_any_owner(&self.page).unwrap().unwrap()
    }

    /// Publishes a version of the app whose list holds `note`.
    pub(crate) fn publish(&self, note: &str) {
        let list = [
            (
                "page.json".to_string(),
                page_json(Some("data")).into_bytes(),
            ),
            ("note.txt".to_string(), note.as_bytes().to_vec()),
        ];
        let stored = store_files(&self.node.layout, SPACE, &list, 1).unwrap();
        self.node
            .store
            .publish_page_version(&NewVersion {
                owner_user_id: "alice",
                space_id: SPACE,
                path: "apps/bills/page.json",
                kind: "app",
                title: "bills",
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
            .unwrap();
    }

    pub(crate) fn kept(&self) -> Vec<String> {
        let versions = self.node.store.list_page_versions(&self.page).unwrap();
        versions.into_iter().map(|v| v.manifest_hash).collect()
    }

    pub(crate) fn list(&self, space: &str, hash: &str) -> std::path::PathBuf {
        let name = manifest_file_name(hash);
        self.node.layout.manifest_path(space, &name)
    }

    /// Every kept version and the newest data can be read where the app is.
    pub(crate) fn whole(&self) {
        let space = self.row().space_id;
        for hash in self.kept() {
            read_list(&self.list(&space, &hash), &hash).unwrap();
        }
        let mut history = self.node.history(&self.page);
        let mut read = Vec::new();
        for version in history.versions().unwrap() {
            let bytes = history.read_file(version.number, "a", u64::MAX).unwrap();
            let bytes = bytes.expect("the file of the version");
            read.push(bytes);
        }
        assert_eq!(read, [b"two".to_vec(), b"one".to_vec()]);
    }

    /// The folders under `workspaces/` that are not the old workspace.
    pub(crate) fn folders(&self) -> Vec<String> {
        let dir = std::fs::read_dir(self.node.layout.workspaces_dir()).unwrap();
        let names = dir.map(|e| e.unwrap().file_name().into_string().unwrap());
        names.filter(|name| name != SPACE).collect()
    }

    /// Nothing moved and nothing changed.
    pub(crate) fn stayed(&self) {
        let page = self.row();
        assert_eq!(page.space_id, SPACE);
        assert_eq!(page.audience, "owner");
        let places = "SELECT space_id FROM spaces WHERE app_place_of IS NOT NULL";
        assert!(self.text(places).is_empty());
        assert!(self.text("SELECT * FROM app_copies").is_empty());
        assert_eq!(self.node.wm.lock_holder(SPACE).unwrap(), None);
    }

    /// The app is in a place of its own, shared as asked, and its old folder is linked.
    pub(crate) fn moved(&self) -> String {
        let page = self.row();
        assert_ne!(page.space_id, SPACE);
        assert!(self.node.store.is_app_place(&page.space_id).unwrap());
        let places = "SELECT space_id FROM spaces WHERE app_place_of IS NOT NULL";
        assert_eq!(self.text(places).len(), 1);
        let link = self.node.store.link_of_page(&self.page).unwrap().unwrap();
        assert_eq!(
            (link.space_id.as_str(), link.path.as_str()),
            (SPACE, "apps/bills")
        );
        assert_eq!(link.base_version, page.current_version);
        let sets = self.node.store.data_set_of_page(&self.page).unwrap();
        assert_eq!(sets.unwrap().space_id, page.space_id);
        assert_eq!(self.node.wm.lock_holder(SPACE).unwrap(), None);
        page.space_id
    }

    pub(crate) async fn share_watched(&self, page: PageRow, watch: Watch) -> Result<(), Refusal> {
        let users = vec!["bob".to_string()];
        self.changes
            .share_watched(
                page,
                crate::page_share::Audience::without_levels("users", &users),
                watch,
            )
            .await
    }

    pub(crate) async fn share(&self) -> Result<(), Refusal> {
        self.share_watched(self.row(), yes()).await
    }

    pub(crate) fn start_of_vamd(&self) {
        sweep_orphan_manifests(&self.node.store, &self.node.layout);
    }
}

/// Team-apps TA-R40: the move and a later change of the audience store the same levels.
#[tokio::test]
async fn the_move_and_a_later_change_store_the_same_levels() {
    let rig = Rig::new();
    let company = Audience {
        audience: "org".into(),
        org_level: Some(Level::Look),
        people: vec![Named {
            user_id: "bob".into(),
            level: Some(Level::Change),
            approver: true,
        }],
    };
    let people = Audience {
        audience: "users".into(),
        org_level: None,
        people: vec![("bob".to_string(), Some(Level::Use)).into()],
    };
    let stored = || {
        (
            rig.text("SELECT audience, org_level FROM pages"),
            rig.text("SELECT user_id, level, approver FROM page_audience_users"),
        )
    };
    let share = |to: &Audience| rig.changes.share(rig.row(), to.clone());
    assert_eq!(share(&company).await, Ok(()));
    assert!(rig.node.store.is_app_place(&rig.row().space_id).unwrap());
    let moved = stored();
    assert_eq!(moved.0, [r#"[Text("org"), Text("look")]"#]);
    assert_eq!(moved.1, [r#"[Text("bob"), Text("change"), Integer(1)]"#]);
    assert_eq!(share(&people).await, Ok(()));
    assert_eq!(stored().0, [r#"[Text("users"), Null]"#]);
    assert_eq!(stored().1, [r#"[Text("bob"), Text("use"), Integer(0)]"#]);
    assert_eq!(share(&company).await, Ok(()));
    assert_eq!(stored(), moved);
}

#[tokio::test]
async fn every_kept_version_moves_and_no_other_table_changes() {
    let rig = Rig::new();
    for n in 0..20 {
        rig.publish(&format!("note {n}"));
    }
    // Two versions with one list.
    rig.publish("twice");
    rig.publish("other");
    rig.publish("twice");
    let kept = rig.kept();
    assert_eq!(kept.len(), 20);
    assert!(kept.iter().collect::<BTreeSet<_>>().len() < kept.len());
    // Another app of the workspace has a version with the same pieces.
    let other = rig.node.publish("notes", None);
    // A machine that sleeps between two runs.
    let slept = rig.node.root.path().join("suspend/slept");
    fs::create_dir_all(&slept).unwrap();
    fs::write(slept.join("memory"), b"bytes").unwrap();
    rig.sql(&format!(
        "INSERT INTO run_suspend (run_id, state, golden_key, workspace_head, vm_size, dir,
            bytes, expires_at, created_at, kind, workspace_id)
         VALUES ('run-slept', 'SUSPENDED', '', '', '', '{}', 0, 0, 0, 'between_runs', '{SPACE}')",
        slept.display()
    ));
    let before = rig.tables();
    assert_eq!(rig.share().await, Ok(()));
    let after = rig.tables();
    let changed: BTreeSet<&str> = after
        .iter()
        .filter(|(name, rows)| before.get(*name) != Some(rows))
        .map(|(name, _)| name.as_str())
        .collect();
    let expected = [
        "app_copies",
        // What the share changed, for the activity list (TA-R186).
        "app_events",
        "data_sets",
        "page_audience_users",
        "pages",
        "run_suspend",
        "spaces",
        // The counter of the events' ids.
        "sqlite_sequence",
    ];
    assert_eq!(changed, BTreeSet::from(expected));
    let place = rig.moved();
    assert_eq!(rig.kept(), kept);
    assert_eq!(rig.row().audience, "users");
    for hash in &kept {
        let old = fs::read(rig.list(SPACE, hash)).unwrap();
        assert_eq!(fs::read(rig.list(&place, hash)).unwrap(), old);
    }
    assert!(!slept.exists());
    assert!(!rig.node.layout.workspace_dir(&place).join(MARKER).exists());
    // The place has no agent and no App, also after a restart.
    let again = SqliteWorkflowStore::open(rig.node.root.path().join("vam.db")).unwrap();
    drop(again);
    let sql = format!("SELECT agent_urn, app_id FROM spaces WHERE space_id = '{place}'");
    assert_eq!(rig.text(&sql), ["[Null, Null]"]);
    // At the next start the old lists go, and only those of the app.
    rig.start_of_vamd();
    for hash in &kept {
        assert!(!rig.list(SPACE, hash).exists());
    }
    rig.whole();
    let theirs = rig.node.store.list_page_versions(&other).unwrap();
    let theirs = &theirs[0].manifest_hash;
    read_list(&rig.list(SPACE, theirs), theirs).unwrap();
}

#[tokio::test]
async fn a_refused_move_leaves_the_app_as_it_was() {
    // The workspace isn't free.
    let rig = Rig::new();
    let taken = rig.node.store.space_moves.begin_move(SPACE).unwrap();
    assert_eq!(rig.share().await, Err(Refusal::Busy));
    let reply = refused(&rig.node.store, "alice", &Refusal::Busy);
    assert_eq!(
        (reply.http_status, reply.error_code()),
        (409, Some("app_busy"))
    );
    assert!(reply.retry_after.is_some());
    drop(taken);
    rig.stayed();
    rig.whole();

    // An older published version can't be read.
    let rig = Rig::new();
    let first = rig.kept()[0].clone();
    rig.publish("second list");
    let list = rig.list(SPACE, &first);
    let bytes = fs::read(&list).unwrap();
    fs::write(&list, b"not the list").unwrap();
    assert_eq!(rig.share().await, Err(Refusal::Storage));
    rig.stayed();
    fs::write(&list, bytes).unwrap();
    assert_eq!(rig.folders().len(), 1);
    rig.start_of_vamd();
    assert!(rig.folders().is_empty());
    rig.whole();

    // The history can't be read.
    let rig = Rig::new();
    rig.node.damage(&rig.page);
    assert_eq!(rig.share().await, Err(Refusal::Unavailable("unreadable")));
    rig.stayed();
    assert!(rig.folders().is_empty());

    // A delete of the data was cut off.
    let rig = Rig::new();
    let watch = |step| assert!(step != Step::Marked, "cut off");
    let changer = Changer::watched(&rig.node.store, &rig.node.layout, &watch);
    let cut =
        std::panic::AssertUnwindSafe(|| changer.delete(&rig.page, RemovalKind::Data, &alice()));
    assert!(std::panic::catch_unwind(cut).is_err());
    assert_eq!(rig.share().await, Err(Refusal::Unavailable(DELETING)));
    rig.stayed();

    // The machine's last changes can't be saved.
    let rig = Rig::new();
    rig.node.start("machine", None);
    rig.changes.machines.unsaved.store(true, Ordering::SeqCst);
    assert_eq!(rig.share().await, Err(Refusal::NotSaved("disk_full")));
    rig.stayed();

    // VAM's own store fails. A share that is refused tells nobody (team-apps TA-R59).
    let rig = Rig::new();
    let to = Audience {
        audience: "users".into(),
        org_level: None,
        people: vec![("bob".to_string(), Some(Level::Use)).into()],
    };
    let shared = rig
        .changes
        .share_watched(rig.row(), to, stop_at(MoveStep::Commit))
        .await;
    assert_eq!(shared, Err(Refusal::Storage));
    assert!(rig.text("SELECT * FROM notifications").is_empty());
    rig.stayed();
    rig.whole();
    assert_eq!(rig.share().await, Ok(()));
    rig.moved();
}

#[tokio::test]
async fn an_app_whose_last_changes_were_not_saved_moves_after_the_next_good_save() {
    let rig = Rig::new();
    // No machine is left that this share could end.
    rig.sql("UPDATE data_sets SET state = 'not_saved', state_reason = 'disk_full'");
    assert_eq!(rig.share().await, Err(Refusal::NotSaved("disk_full")));
    rig.stayed();
    rig.whole();

    // The owner's way out: the next save that works, here that of a run's end.
    rig.node.start("sess-mv", None);
    rig.node.end("sess-mv", Disposition::Live);
    assert_eq!(rig.share().await, Ok(()));
    rig.moved();
}

#[tokio::test]
async fn an_old_copy_that_cant_be_taken_out_refuses_the_move() {
    let mut rig = Rig::new();
    // An app whose data the move takes out of the saved files itself.
    rig.page = rig.node.publish("todo", Some("data"));
    let page_json = page_json(Some("data"));
    rig.node.set_head(&files(&[
        ("apps/todo/page.json", page_json.as_bytes()),
        ("apps/todo/data/a", b"one"),
    ]));
    // HEAD can't be written.
    let in_the_way = rig.node.layout.head_path(SPACE).with_extension("tmp");
    fs::create_dir(&in_the_way).unwrap();
    assert_eq!(rig.share().await, Err(Refusal::Storage));
    rig.stayed();

    fs::remove_dir(&in_the_way).unwrap();
    assert_eq!(rig.share().await, Ok(()));
    assert_ne!(rig.row().space_id, SPACE);
    let data = Mover::new(&rig.node.store, &rig.node.layout);
    assert!(!data.in_head(SPACE, "apps/todo/data").unwrap().files);
}

#[tokio::test]
async fn an_unsure_commit_is_answered_by_where_the_app_is() {
    let rig = Rig::new();
    let watch = stop_at(MoveStep::Committed);
    assert_eq!(rig.share_watched(rig.row(), watch).await, Ok(()));
    rig.moved();
    assert_eq!(rig.row().audience, "users");
    rig.whole();
}

fn in_use_reply(rig: &Rig, refusal: &Refusal, run: Option<&str>) {
    assert!(matches!(refusal, Refusal::InUse(_)), "{refusal:?}");
    let reply = refused(&rig.node.store, "alice", refusal);
    assert_eq!(
        (reply.http_status, reply.error_code()),
        (409, Some("app_in_use"))
    );
    let message = reply.body["message"].as_str().unwrap();
    assert!(
        message.contains("Share it when the agent is done"),
        "{message}"
    );
    assert_eq!(reply.body["runId"].as_str(), run);
}

#[tokio::test]
async fn a_run_in_the_workspace_refuses_the_move() {
    for state in ["PENDING", "RUNNING", "SUSPENDING", "PAUSED"] {
        let rig = Rig::new();
        rig.node.add_run("sess-mv", RUN);
        rig.sql(&format!(
            "UPDATE runs SET state = '{state}', space_id = '{SPACE}', owner_user_id = 'alice'"
        ));
        in_use_reply(&rig, &rig.share().await.unwrap_err(), Some(RUN));
        rig.stayed();
    }
    // A run that is just ending: it has its end, and its machine is still there.
    let rig = Rig::new();
    rig.node.add_session("sess-mv", Some(RUN));
    rig.sql(&format!(
        "UPDATE runs SET state = 'SUCCEEDED', space_id = '{SPACE}', owner_user_id = 'alice'"
    ));
    in_use_reply(&rig, &rig.share().await.unwrap_err(), Some(RUN));
    rig.stayed();
}

#[tokio::test]
async fn a_run_that_begins_before_the_step_refuses_it() {
    let rig = Rig::new();
    let node = rig.node.clone();
    let watch: Watch = Arc::new(move |step| {
        if step == MoveStep::Listed {
            node.add_run("sess-mv", RUN);
            let conn = node.store.connection.lock().unwrap();
            let sql = "UPDATE runs SET state = 'PENDING', space_id = ?1, owner_user_id = 'alice'";
            conn.execute(sql, [SPACE]).unwrap();
        }
        true
    });
    let refusal = rig.share_watched(rig.row(), watch).await.unwrap_err();
    in_use_reply(&rig, &refusal, Some(RUN));
    rig.stayed();
    rig.whole();
}

#[tokio::test]
async fn a_stop_at_any_moment_leaves_the_app_whole_in_one_place() {
    // Before the lists, between two lists, after the last one.
    for at in [MoveStep::Held, MoveStep::Copied, MoveStep::Listed] {
        let rig = Rig::new();
        rig.publish("second list");
        let shared = rig.share_watched(rig.row(), stop_at(at)).await;
        assert_eq!(shared, Err(Refusal::Storage), "{at:?}");
        rig.stayed();
        rig.whole();
        rig.start_of_vamd();
        assert!(rig.folders().is_empty(), "{at:?}");
        rig.whole();
        assert_eq!(rig.share().await, Ok(()));
        rig.moved();
        rig.start_of_vamd();
        rig.whole();
    }
    // Right after the step.
    let rig = Rig::new();
    rig.publish("second list");
    let old = rig.kept();
    let shared = rig.share_watched(rig.row(), stop_at(MoveStep::Moved)).await;
    assert_eq!(shared, Ok(()));
    let place = rig.moved();
    rig.whole();
    rig.start_of_vamd();
    assert!(old.iter().all(|hash| !rig.list(SPACE, hash).exists()));
    assert!(!rig.node.layout.workspace_dir(&place).join(MARKER).exists());
    rig.whole();
    // Halfway through the removal of the old lists.
    let rig = Rig::new();
    rig.publish("second list");
    let old = rig.kept();
    assert_eq!(rig.share().await, Ok(()));
    fs::remove_file(rig.list(SPACE, &old[0])).unwrap();
    rig.whole();
    rig.start_of_vamd();
    assert!(old.iter().all(|hash| !rig.list(SPACE, hash).exists()));
    rig.whole();
    // And a second share changes the audience only.
    assert_eq!(rig.share().await, Ok(()));
    rig.moved();
}

#[tokio::test]
async fn a_delete_comes_before_or_after_the_move() {
    // Before: there is nothing left to share.
    let rig = Rig::new();
    let stale = rig.row();
    let (page, space) = (rig.page.clone(), SPACE.to_string());
    let deleted = rig.changes.delete(page, space, RemovalKind::App, alice());
    assert_eq!(deleted.await, Ok(()));
    assert_eq!(
        rig.share_watched(stale, yes()).await,
        Err(Refusal::NotFound)
    );
    assert!(rig.folders().is_empty());

    // After, by a caller that read the workspace before the move.
    let rig = Rig::new();
    assert_eq!(rig.share().await, Ok(()));
    let (page, space) = (rig.page.clone(), SPACE.to_string());
    let deleted = rig
        .changes
        .delete(page.clone(), space.clone(), RemovalKind::Data, alice());
    assert_eq!(deleted.await, Ok(()));
    assert!(rig.node.newest(&rig.page).is_empty());
    let deleted = rig.changes.delete(page, space, RemovalKind::App, alice());
    assert_eq!(deleted.await, Ok(()));
    let store = &rig.node.store;
    assert!(store.get_page_any_owner(&rig.page).unwrap().is_none());
}

#[tokio::test]
async fn a_delete_that_waits_for_the_move_works_in_the_new_place() {
    let rig = Rig::new();
    let (watch, reached, go) = held_at(MoveStep::Listed);
    let share = rig.share_watched(rig.row(), watch);
    let (page, space) = (rig.page.clone(), SPACE.to_string());
    let delete = async {
        arrives(reached).await;
        let changes = rig.changes.clone();
        let delete = tokio::spawn(async move {
            changes
                .delete(page, space, RemovalKind::Data, alice())
                .await
        });
        while rig.changes.queues.waiting(SPACE) == 0 {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        go.send(()).unwrap();
        delete.await.unwrap()
    };
    let (shared, deleted) = tokio::join!(share, delete);
    assert_eq!((shared, deleted), (Ok(()), Ok(())));
    rig.moved();
    assert!(rig.node.newest(&rig.page).is_empty());
}

#[tokio::test]
async fn going_back_comes_before_or_after_the_move() {
    let rig = Rig::new();
    let restored = rig.changes.go_back(rig.row(), 1, "alice".into()).await;
    assert!(restored.unwrap().changed);
    assert_eq!(rig.share().await, Ok(()));
    rig.moved();
    assert_eq!(rig.node.newest(&rig.page), a(b"one"));

    let rig = Rig::new();
    let stale = rig.row();
    assert_eq!(rig.share().await, Ok(()));
    let restored = rig.changes.go_back(stale, 1, "alice".into()).await;
    assert!(restored.unwrap().changed);
    rig.moved();
    assert_eq!(rig.node.newest(&rig.page), a(b"one"));
}

#[tokio::test]
async fn a_second_share_changes_the_audience_of_the_moved_app() {
    let rig = Rig::new();
    let (watch, reached, go) = held_at(MoveStep::Listed);
    let stale = rig.row();
    let first = rig.share_watched(rig.row(), watch);
    let second = async {
        arrives(reached).await;
        let changes = rig.changes.clone();
        let second = tokio::spawn(async move {
            changes
                .share(
                    stale,
                    crate::page_share::Audience::without_levels("org", &[]),
                )
                .await
        });
        // It waits for the workspace now: a share alone is in no count of the line.
        tokio::time::sleep(Duration::from_millis(300)).await;
        assert!(!second.is_finished());
        go.send(()).unwrap();
        second.await.unwrap()
    };
    let (first, second) = tokio::join!(first, second);
    assert_eq!((first, second), (Ok(()), Ok(())));
    rig.moved();
    assert_eq!(rig.row().audience, "org");
}

#[tokio::test]
async fn the_move_goes_on_when_its_caller_hangs_up() {
    let rig = Rig::new();
    let (watch, reached, go) = held_at(MoveStep::Listed);
    let (changes, page) = (rig.changes.clone(), rig.row());
    let asked = tokio::spawn(async move {
        changes
            .share_watched(
                page,
                crate::page_share::Audience::without_levels("org", &[]),
                watch,
            )
            .await
    });
    arrives(reached).await;
    asked.abort();
    assert!(asked.await.unwrap_err().is_cancelled());
    go.send(()).unwrap();
    let done = AtomicBool::new(false);
    for _ in 0..1000 {
        if rig.row().space_id != SPACE && rig.node.wm.lock_holder(SPACE).unwrap().is_none() {
            done.store(true, Ordering::SeqCst);
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert!(done.load(Ordering::SeqCst));
    rig.moved();
    rig.whole();
}

#[tokio::test]
async fn the_clean_up_leaves_the_folder_of_a_move_that_runs() {
    let rig = Rig::new();
    let (node, seen) = (rig.node.clone(), Arc::new(AtomicBool::new(false)));
    let looked = seen.clone();
    let watch: Watch = Arc::new(move |step| {
        if step == MoveStep::Listed {
            for at_start in [false, true] {
                remove_left_places(&node.store, &node.layout, at_start);
            }
            looked.store(true, Ordering::SeqCst);
        }
        true
    });
    assert_eq!(rig.share_watched(rig.row(), watch).await, Ok(()));
    assert!(seen.load(Ordering::SeqCst));
    rig.moved();
    rig.whole();
}

#[tokio::test]
async fn the_old_workspace_is_deleted_before_or_after_the_move() {
    let delete = |rig: &Rig| {
        let remover = Remover::new(&rig.node.store, &rig.node.layout);
        remover
            .delete(SPACE, "alice", &alice(), "asked")
            .map(|_| ())
    };
    // After: the moved app is not the workspace's any more.
    let rig = Rig::new();
    assert_eq!(rig.share().await, Ok(()));
    delete(&rig).unwrap();
    rig.whole();
    assert!(rig.node.store.is_app_place(&rig.row().space_id).unwrap());

    // While it is being deleted.
    let rig = Rig::new();
    let watch = |_| panic!("cut off");
    let remover = Remover::watched(&rig.node.store, &rig.node.layout, &watch);
    let cut = std::panic::AssertUnwindSafe(|| remover.delete(SPACE, "alice", &alice(), "asked"));
    assert!(std::panic::catch_unwind(cut).is_err());
    assert_eq!(rig.share().await, Err(Refusal::Unavailable(DELETING)));

    // Before: the app went with it.
    let rig = Rig::new();
    let stale = rig.row();
    delete(&rig).unwrap();
    assert_eq!(
        rig.share_watched(stale, yes()).await,
        Err(Refusal::NotFound)
    );
}

/// One call of a page, pin or template route as alice.
async fn call(rig: &Rig, method: &str, path: &str, body: &str) -> (u16, serde_json::Value) {
    use tower::ServiceExt;
    let state = crate::api::decide::tests::app(rig.node.store.clone());
    let record = crate::keys::ApiKeyRecord {
        key_id: "key".into(),
        owner_user_id: "alice".into(),
        scopes: crate::keys::default_scopes_for_role(crate::users::UserRole::Publisher),
        ..Default::default()
    };
    let auth = crate::api::auth::AuthContext {
        key: crate::keys::AuthenticatedKey {
            record,
            source: crate::keys::AuthSource::ApiKey,
            role: crate::users::UserRole::Publisher,
        },
    };
    let request = axum::http::Request::builder()
        .method(method)
        .uri(path)
        .header("idempotency-key", "one-call")
        .extension(auth)
        .body(axum::body::Body::from(body.to_string()))
        .unwrap();
    let routes = crate::api::pages::routes()
        .merge(crate::api::pins::routes())
        .merge(crate::api::page_templates::routes())
        .with_state(state);
    let response = routes.oneshot(request).await.unwrap();
    let status = response.status().as_u16();
    let bytes = axum::body::to_bytes(response.into_body(), 1 << 20)
        .await
        .unwrap();
    let body = serde_json::from_slice(&bytes).unwrap_or_default();
    (status, body)
}

/// Without what a share changes: the workspace, the audience and the time of that.
fn but_the_share(mut body: serde_json::Value) -> serde_json::Value {
    match &mut body {
        serde_json::Value::Object(map) => {
            for key in ["spaceId", "audience", "updatedAt"] {
                map.remove(key);
            }
            for value in map.values_mut() {
                *value = but_the_share(value.take());
            }
        }
        serde_json::Value::Array(all) => {
            for value in all {
                *value = but_the_share(value.take());
            }
        }
        _ => {}
    }
    body
}

#[tokio::test]
async fn pins_the_template_and_the_versions_read_as_before() {
    let rig = Rig::new();
    let page = rig.page.clone();
    // The run of the versions is alice's, so their answer keeps naming it.
    rig.sql(
        "INSERT INTO runs (run_id, state, revision, owner_user_id)
         VALUES ('run-1', 'SUCCEEDED', 1, 'alice')",
    );
    rig.node
        .store
        .set_template_scope(&page, Some("org"))
        .unwrap();
    let pin = format!(r#"{{"kind":"page","pageId":"{page}"}}"#);
    let (status, pinned) = call(&rig, "POST", "/v1/pins", &pin).await;
    assert_eq!(status, 201, "{pinned}");
    let paths = [
        "/v1/pages".to_string(),
        format!("/v1/pages/{page}/versions"),
        "/v1/pins".to_string(),
        "/v1/page-templates".to_string(),
    ];
    let mut before = Vec::new();
    for path in &paths {
        let (status, body) = call(&rig, "GET", path, "").await;
        assert_eq!(status, 200, "{path}: {body}");
        before.push(body);
    }
    assert_eq!(before[0]["pages"][0]["spaceId"], SPACE);
    assert_eq!(rig.share().await, Ok(()));
    for (path, before) in paths.iter().zip(before) {
        let (status, after) = call(&rig, "GET", path, "").await;
        assert_eq!(status, 200, "{path}: {after}");
        assert!(!after.to_string().contains("spaceId"), "{path}: {after}");
        assert_eq!(but_the_share(after), but_the_share(before), "{path}");
    }
    // A copy of the template runs the agent that the page names: the place has none.
    rig.moved();
    let state = crate::api::decide::tests::app(rig.node.store.clone());
    let agent = crate::api::page_templates::template_agent(&state, &rig.row());
    assert_eq!(agent, "urn:vam:agent:test");
    // Unpinned and pinned again.
    let one = format!("/v1/pins/{}", pinned["pinId"].as_str().unwrap());
    assert_eq!(call(&rig, "DELETE", &one, "").await.0, 204);
    let (status, again) = call(&rig, "POST", "/v1/pins", &pin).await;
    assert_eq!(status, 201, "{again}");
}

/// A copy of the template reads the node's own file store, so that names this test's.
#[tokio::test]
#[allow(clippy::await_holding_lock)]
async fn a_copy_of_a_moved_apps_template_runs_the_agent_that_the_page_names() {
    let _env = crate::skill_packages::DRIVE9_ENV_LOCK
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    let rig = Rig::new();
    let store = &rig.node.store;
    let root = rig.node.layout.workspaces_dir();
    let before = std::env::var_os("VAM_DRIVE9_ROOT");
    std::env::set_var("VAM_DRIVE9_ROOT", root.parent().unwrap());
    store.initialize_catalog_schema().unwrap();
    let agent = "urn:vam:agent:test";
    let spec = vam_spec::v1::AgentSpec {
        resource_id: Some(vam_spec::v1::ResourceId { urn: agent.into() }),
        display_name: "Helper".into(),
        description: "t".into(),
        role: "t".into(),
        instruction_source: Some(
            vam_spec::v1::agent_spec::InstructionSource::SystemInstructions("t".into()),
        ),
        ..Default::default()
    };
    store.put_agent_released_with_owner(&spec, "alice").unwrap();
    store.set_template_scope(&rig.page, Some("org")).unwrap();
    assert_eq!(rig.share().await, Ok(()));
    let copy = format!("/v1/page-templates/{}/copy", rig.page);
    let (status, made) = call(&rig, "POST", &copy, "").await;
    match before {
        Some(root) => std::env::set_var("VAM_DRIVE9_ROOT", root),
        None => std::env::remove_var("VAM_DRIVE9_ROOT"),
    }
    assert_eq!(status, 200, "{made}");
    let space = made["spaceId"].as_str().unwrap();
    assert_ne!(space, rig.row().space_id);
    let runs = store.get_space("alice", space).unwrap().agent_urn;
    assert_eq!(runs.as_deref(), Some(agent));
    let page = made["pageId"].as_str().unwrap();
    assert_ne!(page, rig.page);
    assert!(store.get_page_any_owner(page).unwrap().is_some());
}

#[tokio::test]
async fn an_app_without_data_moves_and_can_be_deleted() {
    let rig = Rig::new();
    let plain = rig.node.publish("plain", None);
    let store = &rig.node.store;
    let stale = store.get_page_any_owner(&plain).unwrap().unwrap();
    assert_eq!(rig.share_watched(stale, yes()).await, Ok(()));
    let page = store.get_page_any_owner(&plain).unwrap().unwrap();
    assert!(store.is_app_place(&page.space_id).unwrap());
    // By a caller that read the workspace before the move.
    let deleted = rig
        .changes
        .delete(plain.clone(), SPACE.into(), RemovalKind::App, alice());
    assert_eq!(deleted.await, Ok(()));
    assert!(store.get_page_any_owner(&plain).unwrap().is_none());
    // Its place went with it (TA-R15).
    let places = "SELECT space_id FROM spaces WHERE app_place_of IS NOT NULL";
    assert!(rig.text(places).is_empty());
    assert!(!rig.node.layout.workspace_dir(&page.space_id).exists());
}
