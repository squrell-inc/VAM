use std::cell::RefCell;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

use rusqlite::ToSql;
use serde_json::Value;
use vam_storage::app_data_state::{HeldData, HeldSet};

use super::turn::{Changes, Doing, EndAppSession, InUse};
use super::*;
use crate::app_queue::SpaceQueues;
use crate::data_sets::daily::CHANGE_LOCK_HOLDER;
use crate::data_sets::starting::NOTE_FILE;
use crate::data_sets::test_node::Node;
use crate::data_sets::tests::{files, Files, SPACE};
use crate::page_calls::status;
use crate::session_end::Disposition;

const S: &str = "sess-pd";
const RUN: &str = "urn:vam:run:local.vam.dev/acme/run-pd";
const A: &str = "apps/bills/data/a";
const FOLDER: &str = "apps/bills/data";

fn a(bytes: &[u8]) -> Vec<(String, Vec<u8>)> {
    vec![("a".to_string(), bytes.to_vec())]
}

fn a_file(bytes: &[u8]) -> Files {
    files(&[("a", bytes)])
}

fn alice() -> Asker {
    Asker {
        user_id: "alice".into(),
        as_admin: false,
    }
}

/// Ends app sessions as the idle sweep does, or can't.
#[derive(Clone)]
struct Machines {
    node: Arc<Node>,
    stuck: Arc<AtomicBool>,
}

impl EndAppSession for Machines {
    async fn end(&self, session: String, _space: String) -> Result<(), OrchestratorError> {
        if self.stuck.load(Ordering::SeqCst) {
            return Err(OrchestratorError::Core("stuck".into()));
        }
        self.node.end(&session, Disposition::Live);
        Ok(())
    }
}

struct Rig {
    node: Arc<Node>,
    page: String,
    changes: Changes<Machines>,
}

impl std::ops::Deref for Rig {
    type Target = Node;
    fn deref(&self) -> &Node {
        &self.node
    }
}

impl Rig {
    fn of(node: Node, page: String) -> Self {
        let node = Arc::new(node);
        let queues = SpaceQueues::new(1, Duration::from_millis(300));
        let changes = Changes {
            store: node.store.clone(),
            layout: node.layout.clone(),
            queues: Box::leak(Box::new(queues)),
            machines: Machines {
                node: node.clone(),
                stuck: Arc::default(),
            },
        };
        Self {
            node,
            page,
            changes,
        }
    }

    /// An app with version 1 (`a` = one) and version 2 (`a` = two).
    fn new() -> Self {
        let (node, page) = Node::with_bills(&[("a", b"one")]);
        node.add_version(&page, &a_file(b"two"));
        Self::of(node, page)
    }

    fn page_row(&self) -> PageRow {
        self.row_of(&self.page)
    }

    fn row_of(&self, page: &str) -> PageRow {
        self.store.get_page_any_owner(page).unwrap().unwrap()
    }

    fn changer(&self) -> Changer<'_> {
        Changer::new(&self.lab.store, &self.lab.layout)
    }

    async fn go_back(&self, number: u64) -> Result<Restored, Refusal> {
        let page = self.page_row();
        self.changes.go_back(page, number, "alice".into()).await
    }

    async fn delete(&self, kind: RemovalKind) -> Result<(), Refusal> {
        self.delete_as(&self.page, kind, alice()).await
    }

    async fn delete_as(&self, page: &str, kind: RemovalKind, who: Asker) -> Result<(), Refusal> {
        let (page, space) = (page.to_string(), SPACE.to_string());
        self.changes.delete(page, space, kind, who).await
    }

    fn sql(&self, sql: &str, values: &[&dyn ToSql]) -> usize {
        let conn = self.store.connection.lock().unwrap();
        conn.execute(sql, values).unwrap()
    }

    fn count(&self, sql: &str) -> i64 {
        let conn = self.store.connection.lock().unwrap();
        conn.query_row(sql, [], |r| r.get(0)).unwrap()
    }

    /// A picture, and a press with a stored answer and an error text.
    fn show(&self, picture: &str, answer: &str, error: &str) {
        self.store
            .set_page_snapshot(&self.page, picture, 5)
            .unwrap();
        self.sql(
            "INSERT INTO page_app_calls (call_id, kind, page_id, space_id, user_id, action, status,
                response_json, stderr_tail, created_at)
             VALUES ('call-' || hex(randomblob(4)), 'app_call', ?1, ?2, 'alice', 'add', 'ok', ?3, ?4, 1)",
            &[&self.page, &SPACE, &answer, &error],
        );
    }

    /// The picture and the stored answers of the page.
    fn shown(&self) -> (Option<String>, Vec<String>) {
        let conn = self.store.connection.lock().unwrap();
        let picture = conn
            .query_row(
                "SELECT snapshot_manifest FROM pages WHERE page_id = ?1",
                [&self.page],
                |r| r.get(0),
            )
            .unwrap();
        let mut stmt = conn
            .prepare(
                "SELECT response_json FROM page_app_calls
                 WHERE page_id = ?1 AND kind = 'app_call' AND response_json IS NOT NULL",
            )
            .unwrap();
        let rows = stmt.query_map([&self.page], |r| r.get(0)).unwrap();
        (picture, rows.map(Result::unwrap).collect())
    }

    /// A machine that sleeps between runs and holds `version` of the app's data.
    fn sleep(&self, version: u64) -> String {
        let held = HeldData {
            sets: vec![HeldSet {
                id: self.page.clone(),
                folder: FOLDER.into(),
                version: Some(version),
                last_save: None,
                saving: None,
            }],
        };
        let held = serde_json::to_string(&held).unwrap();
        self.sql(
            "INSERT INTO run_suspend (run_id, state, golden_key, workspace_head, vm_size, dir,
                bytes, expires_at, created_at, kind, workspace_id, app_data)
             VALUES ('run-slept', 'SUSPENDED', '', '', '', '', 0, 0, 0, 'between_runs', ?1, ?2)",
            &[&SPACE, &held],
        );
        held
    }

    /// Changes the stored bytes of blocks: those of version 1 only, or all.
    fn damage_blocks(&self, only_first: bool) {
        let conn = rusqlite::Connection::open(self.history_path(&self.page)).unwrap();
        let which = match only_first {
            true => "(SELECT block_id FROM place WHERE from_n = 1)",
            false => "(SELECT id FROM block)",
        };
        let sql = format!("UPDATE block SET bytes = zeroblob(length(bytes)) WHERE id IN {which}");
        assert!(conn.execute(&sql, []).unwrap() > 0);
    }

    fn numbers(&self) -> Vec<u64> {
        let versions = self.versions(&self.page).into_iter();
        versions.map(|(number, _)| number).collect()
    }

    fn mark(&self) -> Option<Removal> {
        let mut marks = self.store.removals_in_space(SPACE).unwrap();
        marks.pop()
    }

    /// A delete that a kill after `last` cut off.
    fn cut_off(&self, kind: RemovalKind, last: Step) {
        let watch = |step| assert!(step != last, "cut off");
        let changer = Changer::watched(&self.lab.store, &self.lab.layout, &watch);
        let cut = std::panic::AssertUnwindSafe(|| changer.delete(&self.page, kind, &alice()));
        assert!(std::panic::catch_unwind(cut).is_err());
    }
}

fn unavailable<T>(word: &'static str) -> Result<T, Refusal> {
    Err(Refusal::Unavailable(word))
}

// ---- Going back ----

#[tokio::test]
async fn a_refused_restore_changes_no_data() {
    let rig = Rig::new();
    rig.show("picture", "answer", "");
    let shown = rig.shown();
    let before = std::fs::read(rig.history_path(&rig.page)).unwrap();
    let same = |rig: &Rig| {
        assert_eq!(rig.shown(), shown);
        assert_eq!(rig.wm.lock_holder(SPACE).unwrap(), None);
    };
    assert_eq!(rig.go_back(3).await, Err(Refusal::VersionGone));
    assert_eq!(rig.go_back(0).await, Err(Refusal::VersionGone));
    // The data is that version's already.
    let as_it_is = Restored {
        version: 2,
        changed: false,
    };
    assert_eq!(rig.go_back(2).await, Ok(as_it_is));
    same(&rig);
    assert_eq!(std::fs::read(rig.history_path(&rig.page)).unwrap(), before);
    // The version asked for is damaged, the app's own data is not.
    rig.damage_blocks(true);
    assert_eq!(rig.go_back(1).await, unavailable("unreadable"));
    same(&rig);
    assert_eq!(rig.newest(&rig.page), a(b"two"));
    assert_eq!(rig.row(&rig.page).unwrap().state, State::Safe);
    assert_eq!(rig.numbers(), [2, 1]);
    // The newest one is damaged too.
    rig.damage_blocks(false);
    assert_eq!(rig.go_back(1).await, unavailable("unreadable"));
    same(&rig);
    assert_eq!(rig.numbers(), [2, 1]);
}

/// Runs a test of this module again as a child that may mount a small disk of its own. Without
/// that right nothing is checked, and the output says so.
fn on_a_small_disk(test: &str) -> bool {
    const CHILD: &str = "VAM_SMALL_DISK";
    if std::env::var(CHILD).is_ok() {
        return true;
    }
    let asked = std::process::Command::new("unshare")
        .args(["-rm", "true"])
        .status();
    if !asked.is_ok_and(|s| s.success()) {
        println!("NOT CHECKED: this machine lets no test mount a disk");
        return false;
    }
    let done = std::process::Command::new("unshare")
        .arg("-rm")
        .arg(std::env::current_exe().unwrap())
        .args([&format!("page_data::tests::{test}"), "--exact"])
        .args(["--nocapture", "--test-threads=1"])
        .env(CHILD, "1")
        .status();
    assert!(done.unwrap().success());
    false
}

/// Bytes that no two blocks share.
fn noise(seed: u64, len: usize) -> Vec<u8> {
    let mut x = seed;
    let next = || {
        x = x.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1);
        (x >> 40) as u8
    };
    std::iter::repeat_with(next).take(len).collect()
}

/// An app with 2 MB of data in each of two versions whose histories are on a disk with `free`
/// bytes left.
fn with_little_space(free: usize) -> Rig {
    let (node, page) = Node::with_bills(&[]);
    let dir = node.layout.data_sets_dir();
    let mounted = std::process::Command::new("mount")
        .args(["-t", "tmpfs", "-o", "size=12m", "none"])
        .arg(&dir)
        .status();
    assert!(mounted.unwrap().success());
    // The disk is empty, so the app gets its history anew.
    node.forget_data_sets();
    node.move_all();
    node.add_version(&page, &files(&[("a", &noise(1, 2 << 20))]));
    node.add_version(&page, &files(&[("a", &noise(2, 2 << 20))]));
    let stat = free_bytes(&dir);
    std::fs::write(dir.join("filler"), vec![1; stat - free]).unwrap();
    Rig::of(node, page)
}

fn free_bytes(dir: &std::path::Path) -> usize {
    let out = std::process::Command::new("df")
        .args(["--output=avail", "-B1"])
        .arg(dir)
        .output()
        .unwrap();
    let text = String::from_utf8(out.stdout).unwrap();
    text.lines().last().unwrap().trim().parse().unwrap()
}

impl Node {
    fn forget_data_sets(&self) {
        let conn = self.store.connection.lock().unwrap();
        conn.execute("DELETE FROM data_sets", []).unwrap();
    }
}

#[tokio::test]
async fn a_full_disk_leaves_the_newest_version() {
    if !on_a_small_disk("a_full_disk_leaves_the_newest_version") {
        return;
    }
    let rig = with_little_space(0);
    let refused = rig.go_back(2).await;
    assert_eq!(refused, Err(Refusal::NotSaved("disk_full")));
    assert_eq!(rig.numbers(), [3, 2, 1]);
    assert_eq!(rig.newest(&rig.page), a(&noise(2, 2 << 20)));
    std::fs::remove_file(rig.layout.data_sets_dir().join("filler")).unwrap();
    assert_eq!(rig.go_back(2).await.unwrap().version, 4);
    assert_eq!(rig.newest(&rig.page), a(&noise(1, 2 << 20)));
}

#[tokio::test]
async fn unsaved_changes_become_a_version_before_going_back() {
    let rig = Rig::new();
    rig.start(S, None);
    rig.write(S, A, b"three");
    let done = rig.go_back(1).await.unwrap();
    assert_eq!((done.version, done.changed), (4, true));
    assert_eq!(rig.newest(&rig.page), a(b"one"));
    let mut history = rig.history(&rig.page);
    assert_eq!(history.read_file(3, "a", 100).unwrap().unwrap(), b"three");
    let causes: Vec<_> = rig.versions(&rig.page);
    assert_eq!(causes[0], (4, Cause::WentBack));
    assert_eq!(history.versions().unwrap()[0].facts.who, "alice");
    assert_eq!(rig.row(&rig.page).unwrap().state, State::Safe);
    // The next machine gets it, and no lock stays.
    rig.start("sess-next", None);
    assert_eq!(rig.read("sess-next", A).unwrap(), b"one");
}

/// Team-apps TA-R54: each row of table C that a save, going back, deleting and a start reach.
#[tokio::test]
async fn each_change_to_the_data_raises_its_number_once() {
    let rig = Rig::new();
    let number = |rig: &Rig| rig.store.change_no(&rig.page).unwrap();
    assert_eq!(rig.store.change_no("pg_none").unwrap(), 0);
    // The rig's version 2 went into the history beside VAM: the number is the new row's.
    assert_eq!(number(&rig), 1);
    rig.start(S, None);
    rig.write(S, A, b"three");
    rig.press(S, None, &rig.page, "c1").await;
    assert_eq!(number(&rig), 2);
    // A press that changed nothing.
    rig.press(S, None, &rig.page, "c2").await;
    assert_eq!(number(&rig), 2);
    // A change that no press saved is saved at the end of the machine.
    rig.write(S, A, b"four");
    rig.node.end(S, Disposition::Live);
    assert_eq!(number(&rig), 3);

    assert!(!rig.go_back(4).await.unwrap().changed);
    assert_eq!(number(&rig), 3);
    assert!(rig.go_back(1).await.unwrap().changed);
    assert_eq!(number(&rig), 4);
    rig.delete(RemovalKind::Data).await.unwrap();
    assert_eq!(number(&rig), 5);
    rig.delete(RemovalKind::Data).await.unwrap();
    assert_eq!(number(&rig), 5);

    rig.store.raise_every_change_no().unwrap();
    assert_eq!(number(&rig), 6);
}

/// Team-apps TA-R54: VAM stopped between a change and its number. The start counts it.
#[tokio::test]
async fn a_stop_between_a_save_and_its_number_hides_nothing() {
    let rig = Rig::new();
    // As a stop leaves it: the history has a change and the number is the old one.
    rig.node.add_version(&rig.page, &a_file(b"three"));
    assert_eq!(rig.store.change_no(&rig.page).unwrap(), 1);
    let cids = vam_core::CidAllocator::default();
    crate::reconcile::run_startup_reconciliation(&rig.store, &cids, Some(vec![]), None).unwrap();
    assert_eq!(rig.store.change_no(&rig.page).unwrap(), 2);
}

/// Team-apps TA-R54: a delete that was cut off raises the number in one of its two halves.
#[tokio::test]
async fn a_cut_off_delete_raises_the_number() {
    for step in [Step::Marked, Step::Emptied] {
        let rig = Rig::new();
        let before = rig.store.change_no(&rig.page).unwrap();
        rig.cut_off(RemovalKind::Data, step);
        turn::finish_where_free(&rig.store, &rig.layout, &SpaceQueues::default()).unwrap();
        assert_eq!(
            rig.store.change_no(&rig.page).unwrap(),
            before + 1,
            "{step:?}"
        );
    }
}

#[tokio::test]
async fn a_failed_last_save_stops_the_first_try_only() {
    let rig = Rig::new();
    rig.start(S, None);
    std::fs::remove_dir_all(rig.tree(S).join(FOLDER)).unwrap();
    std::fs::write(rig.tree(S).join(FOLDER), b"no folder").unwrap();
    let refused = rig.go_back(1).await;
    assert!(matches!(refused, Err(Refusal::NotSaved(_))), "{refused:?}");
    assert_eq!(rig.numbers(), [2, 1]);
    assert_eq!(rig.go_back(1).await.unwrap().version, 3);
    assert_eq!(rig.newest(&rig.page), a(b"one"));
    assert_eq!(rig.row(&rig.page).unwrap().state, State::Safe);
}

#[tokio::test]
async fn nothing_shows_data_from_before_going_back() {
    let rig = Rig::new();
    rig.show("picture of two", "answer of two", "error of two");
    let held = rig.sleep(2);
    let wakes =
        || crate::data_sets::sleeping::may_wake(&rig.store, &rig.layout, SPACE, Some(&held));
    assert!(wakes());
    rig.go_back(1).await.unwrap();
    assert_eq!(rig.shown(), (None, vec![]));
    assert!(!wakes());
    rig.start(S, Some(RUN));
    assert_eq!(rig.read(S, A).unwrap(), b"one");
    assert_eq!(rig.held_set(S, &rig.page).version, Some(3));
}

// ---- In use, busy, cut off ----

#[tokio::test]
async fn a_refusal_says_why_and_what_to_do() {
    let rig = Rig::new();
    let text = |doing, run: Option<&str>, caller: &str| {
        let in_use = InUse {
            run_id: run.map(str::to_string),
            doing,
        };
        let reply = Refusal::InUse(in_use).reply(&rig.store, caller);
        assert_eq!(reply.http_status, 409);
        assert_eq!(reply.error_code(), Some("app_in_use"));
        assert_eq!(reply.body["retryable"], false);
        (
            reply.body["message"].as_str().unwrap().to_string(),
            reply.body.get("runId").cloned(),
        )
    };
    rig.add_run("elsewhere", RUN);
    // Its owner is the node's own user.
    for (doing, words) in [
        (Doing::Running, "an agent is working in this workspace"),
        (Doing::Paused, "is paused"),
        (Doing::Ending, "is just ending"),
    ] {
        let (message, run) = text(doing, Some(RUN), "local");
        assert!(message.contains(words), "{message}");
        assert!(message.contains("try again"), "{message}");
        assert_eq!(message.contains("stop"), doing != Doing::Ending);
        assert_eq!(run, Some(Value::from(RUN)));
        // An admin who doesn't own the run.
        assert_eq!(text(doing, Some(RUN), "root"), (message.clone(), None));
        assert_eq!(text(doing, None, "local"), (message, None));
    }
    let busy = Refusal::Busy.reply(&rig.store, "alice");
    assert_eq!((busy.http_status, busy.retry_after), (409, Some(10)));
    assert_eq!(busy.body["retryable"], true);
    assert_eq!(busy.error_code(), Some("app_busy"));
}

#[tokio::test(start_paused = true)]
async fn every_kind_of_live_run_refuses() {
    let rig = Rig::new();
    let refuses = async |what: &str, doing: Doing| {
        let before = std::fs::read(rig.history_path(&rig.page)).unwrap();
        for tried in [
            rig.go_back(1).await.map(|_| ()),
            rig.delete(RemovalKind::Data).await,
            rig.delete(RemovalKind::App).await,
        ] {
            let Err(Refusal::InUse(in_use)) = &tried else {
                panic!("{what}: {tried:?}");
            };
            assert_eq!(in_use.doing, doing, "{what}");
            assert_eq!(in_use.run_id.as_deref(), Some(RUN), "{what}");
        }
        assert_eq!(rig.mark(), None, "{what}");
        let after = std::fs::read(rig.history_path(&rig.page)).unwrap();
        assert!(before == after, "{what}");
    };
    // Without a machine: queued, started, or parked.
    rig.add_run("elsewhere", RUN);
    let blocked = || {
        let conn = rig.store.connection.lock().unwrap();
        crate::app_retention::space_blocked_in(&conn, SPACE).unwrap()
    };
    for (state, doing) in [
        ("PENDING", Doing::Running),
        ("RUNNING", Doing::Running),
        ("SUSPENDING", Doing::Paused),
        ("PAUSED", Doing::Paused),
    ] {
        rig.sql(
            "UPDATE runs SET state = ?1, space_id = ?2 WHERE run_id = ?3",
            &[&state, &SPACE, &RUN],
        );
        assert!(blocked());
        refuses(state, doing).await;
    }
    rig.sql("UPDATE runs SET space_id = 'elsewhere'", &[]);
    // A reservation, also one whose time is over.
    rig.store.reserve_workspace(SPACE, RUN, 1).unwrap();
    assert!(blocked());
    refuses("reserved", Doing::Paused).await;
    rig.sql("DELETE FROM run_reservations", &[]);
    // Waiting to be resumed.
    for state in ["pending", "resuming"] {
        rig.sql(
            "INSERT OR REPLACE INTO run_resume (run_id, state, reason, workspace_id,
                prior_session_id, created_at, updated_at)
             VALUES (?1, ?2, '', ?3, '', 0, 0)",
            &[&RUN, &state, &SPACE],
        );
        refuses(state, Doing::Paused).await;
    }
    rig.sql("DELETE FROM run_resume", &[]);
    // Its machine is there, or its run has its end and the machine is still there.
    rig.sql("DELETE FROM runs", &[]);
    rig.add_session(S, Some(RUN));
    assert!(crate::api::inbox::holding_run_on(&rig.store, SPACE)
        .unwrap()
        .is_some());
    refuses("a session", Doing::Running).await;
    rig.sql("UPDATE runs SET state = 'SUCCEEDED'", &[]);
    refuses("a session that ends", Doing::Ending).await;
    // The session is over, its files are not settled.
    rig.close(S);
    rig.wm.acquire_lock(SPACE, S).unwrap();
    rig.store.session_ends.track(S);
    rig.store.session_ends.begin_finalize(S);
    refuses("not settled", Doing::Ending).await;
    assert_eq!(rig.wm.lock_holder(SPACE).unwrap().as_deref(), Some(S));
    rig.store.session_ends.forget(S);
    rig.wm.release_lock(SPACE, S).unwrap();
    // A machine that sleeps, an outside action's own run and an agent on its own copy don't count.
    rig.sleep(2);
    rig.sql("DELETE FROM runs", &[]);
    let system = format!("{}x", crate::outside_action_confirm::SYSTEM_RUN_PREFIX);
    for (run, space) in [(system.as_str(), SPACE), (RUN, "alice--ws-copy")] {
        rig.add_run("elsewhere", run);
        rig.sql(
            "UPDATE runs SET state = 'RUNNING', space_id = ?1 WHERE run_id = ?2",
            &[&space, &run],
        );
    }
    assert!(rig.go_back(1).await.is_ok());
    assert_eq!(rig.wm.lock_holder(SPACE).unwrap(), None);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_run_that_is_just_ending_gets_its_time() {
    let rig = Rig::new();
    rig.start(S, Some(RUN));
    rig.write(S, A, b"three");
    rig.sql("UPDATE runs SET state = 'SUCCEEDED'", &[]);
    let node = rig.node.clone();
    let ending = tokio::task::spawn_blocking(move || {
        std::thread::sleep(Duration::from_millis(400));
        node.end(S, Disposition::Live);
    });
    assert_eq!(rig.go_back(1).await.unwrap().version, 4);
    ending.await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_press_and_a_restore_go_one_after_the_other() {
    let rig = Rig::new();
    let queues = rig.changes.queues;
    // A press that takes too long, and a full line.
    let press = queues.call_turn(SPACE).await.unwrap();
    let (first, second) = tokio::join!(rig.go_back(1), async {
        tokio::time::sleep(Duration::from_millis(50)).await;
        let began = std::time::Instant::now();
        let refused = rig.delete(RemovalKind::Data).await;
        (refused, began.elapsed())
    });
    assert_eq!(first, Err(Refusal::Busy));
    assert_eq!(second.0, Err(Refusal::Busy));
    assert!(second.1 < Duration::from_millis(200), "{second:?}");
    // One that ends in time, and saves what it did.
    let (restored, ()) = tokio::join!(rig.go_back(1), async {
        tokio::time::sleep(Duration::from_millis(50)).await;
        rig.add_version(&rig.page, &a_file(b"three"));
        drop(press);
    });
    assert_eq!(restored.unwrap().version, 4);
    // A press that comes meanwhile waits, and starts with the new data.
    let held = rig.changes.hold(SPACE, None).await.unwrap();
    let turn = queues.call_turn(SPACE);
    let ((), turn) = tokio::join!(
        async {
            tokio::time::sleep(Duration::from_millis(50)).await;
            rig.changer().go_back(&rig.page_row(), 2, "alice").unwrap();
            drop(held);
        },
        turn
    );
    let _turn = turn.unwrap();
    rig.start(S, None);
    assert_eq!(rig.read(S, A).unwrap(), b"two");
}

#[tokio::test]
async fn a_machine_that_cannot_be_stopped_is_busy() {
    let rig = Rig::new();
    rig.start(S, None);
    rig.changes.machines.stuck.store(true, Ordering::SeqCst);
    assert_eq!(rig.go_back(1).await, Err(Refusal::Busy));
    assert_eq!(rig.delete(RemovalKind::Data).await, Err(Refusal::Busy));
    assert_eq!(rig.numbers(), [2, 1]);
    assert_eq!(rig.mark(), None);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_run_that_starts_meanwhile_gets_the_new_data() {
    let rig = Rig::new();
    let held = rig.changes.hold(SPACE, None).await.unwrap();
    let start = {
        let (node, queues) = (rig.node.clone(), rig.changes.queues);
        tokio::spawn(async move {
            let wait = Duration::from_secs(20);
            let _turn = queues.run_start(SPACE, wait).await.unwrap();
            let _start = node.store.space_moves.begin_start(SPACE).await;
            node.start(S, Some(RUN));
        })
    };
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert!(!start.is_finished());
    rig.changer().go_back(&rig.page_row(), 1, "alice").unwrap();
    drop(held);
    start.await.unwrap();
    assert_eq!(rig.read(S, A).unwrap(), b"one");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_caller_that_hangs_up_leaves_a_whole_result() {
    let rig = Rig::new();
    let press = rig.changes.queues.call_turn(SPACE).await.unwrap();
    let going = rig.go_back(1);
    let gave_up = tokio::time::timeout(Duration::from_millis(50), going).await;
    assert!(gave_up.is_err());
    drop(press);
    let deadline = std::time::Instant::now() + Duration::from_secs(20);
    while rig.numbers().len() < 3 || rig.wm.lock_holder(SPACE).unwrap().is_some() {
        assert!(std::time::Instant::now() < deadline);
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert_eq!(rig.newest(&rig.page), a(b"one"));
    assert_eq!(rig.row(&rig.page).unwrap().state, State::Safe);
}

#[tokio::test]
async fn a_start_never_takes_the_lock_of_a_running_restore() {
    let rig = Rig::new();
    let reclaim = || {
        crate::manager::reclaim_stale_workspace_lock_at(&rig.store, &rig.layout, SPACE, S);
        rig.wm.lock_holder(SPACE).unwrap()
    };
    let held = rig.changes.hold(SPACE, None).await.unwrap();
    assert_eq!(reclaim().as_deref(), Some(CHANGE_LOCK_HOLDER));
    assert!(rig.wm.acquire_lock(SPACE, S).is_err());
    drop(held);
    assert_eq!(reclaim(), None);
    // One that a crash left, taken by the next restore and by a start.
    rig.wm.acquire_lock(SPACE, CHANGE_LOCK_HOLDER).unwrap();
    assert!(rig.go_back(1).await.is_ok());
    rig.wm.acquire_lock(SPACE, CHANGE_LOCK_HOLDER).unwrap();
    assert_eq!(reclaim(), None);
}

// ---- Deleting the data ----

#[tokio::test]
async fn a_full_disk_does_not_stop_a_delete() {
    if !on_a_small_disk("a_full_disk_does_not_stop_a_delete") {
        return;
    }
    // Room for a new small file, but not for the journal of emptying the old one.
    let rig = with_little_space(120 << 10);
    let old = std::fs::symlink_metadata(rig.history_path(&rig.page)).unwrap();
    rig.delete(RemovalKind::Data).await.unwrap();
    let new = std::fs::symlink_metadata(rig.history_path(&rig.page)).unwrap();
    assert_ne!(old.ino(), new.ino(), "it was replaced");
    assert_eq!(rig.numbers(), [4]);
    assert_eq!(rig.newest(&rig.page), []);
    assert!(rig.mark().unwrap().done);
}

#[tokio::test]
async fn deleting_unmoved_data_never_copies_it_first() {
    let node = Node::new();
    let page = node.publish("bills", Some("data"));
    node.set_head(&files(&[(A, b"secret"), ("notes.md", b"n")]));
    let rig = Rig::of(node, page);
    let seen = RefCell::new(Vec::new());
    let watch = |step| {
        seen.borrow_mut().push(step);
        // The row is on disk before the only copy goes.
        if step == Step::Registered {
            assert!(rig.head().contains(&A.to_string()));
            assert_eq!(rig.row(&rig.page).unwrap().state, State::Safe);
        }
    };
    Changer::watched(&rig.store, &rig.layout, &watch)
        .delete(&rig.page, RemovalKind::Data, &alice())
        .unwrap();
    assert_eq!(*seen.borrow(), Step::DELETING_DATA);
    assert_eq!(rig.versions(&rig.page), [(2, Cause::NewApp)]);
    assert_eq!(rig.newest(&rig.page), []);
    assert_eq!(rig.head(), ["notes.md"]);
    let history = std::fs::read(rig.history_path(&rig.page)).unwrap();
    assert!(!contains(&history, b"secret"));
    // Its app starts empty.
    rig.start(S, None);
    assert_eq!(rig.read(S, A), None);
    assert_eq!(rig.held_set(S, &rig.page).version, Some(2));
}

#[tokio::test]
async fn overlapping_apps_never_lose_each_others_files() {
    // The older app's folder holds the newer one's.
    for moved in [true, false] {
        let node = Node::new();
        let older = node.publish("bills", Some("data"));
        let newer = node.publish("bills/data/sub", Some("in"));
        let theirs = "apps/bills/data/sub/in/x";
        node.set_head(&files(&[(A, b"older"), (theirs, b"newer")]));
        if moved {
            node.move_all();
        }
        let rig = Rig::of(node, older.clone());
        let head = rig.head();
        let delete = async |page: &str, kind| rig.delete_as(page, kind, alice()).await;
        for (page, kind) in [
            (&older, RemovalKind::Data),
            (&older, RemovalKind::App),
            (&newer, RemovalKind::Data),
        ] {
            assert_eq!(delete(page, kind).await, unavailable("overlap"), "{moved}");
        }
        assert_eq!(rig.mark(), None);
        assert_eq!(rig.head(), head);
        // The newer one goes alone, and its files stay with the older one.
        delete(&newer, RemovalKind::App).await.unwrap();
        assert!(rig.store.get_page_any_owner(&newer).unwrap().is_none());
        assert_eq!(rig.mark(), None);
        rig.move_all();
        let data = rig.data(&older);
        assert_eq!(data["sub/in/x"].0, b"newer");
        assert_eq!(delete(&older, RemovalKind::Data).await, Ok(()));
    }
}

#[tokio::test]
async fn a_delete_reaches_every_place_this_phase_owns() {
    let rig = Rig::new();
    rig.show("picture", "answer", "error");
    rig.sleep(2);
    rig.store.tell_about_app_data(&rig.page, State::NotSaved);
    let dir = rig.layout.data_sets_dir();
    let aside = dir.join(format!("{}.aside-1", rig.page));
    std::fs::write(&aside, b"old").unwrap();
    let work = dir.join("work").join(&rig.page);
    std::fs::create_dir_all(&work).unwrap();
    std::fs::write(work.join("a"), b"old").unwrap();
    // Another app's data and answers stay.
    let other = rig.publish("other", Some("data"));
    rig.move_all();
    rig.add_version(&other, &a_file(b"other"));

    rig.delete(RemovalKind::Data).await.unwrap();
    assert_eq!(rig.versions(&rig.page), [(3, Cause::NewApp)]);
    assert_eq!(rig.shown(), (None, vec![]));
    assert_eq!(
        rig.count("SELECT count(stderr_tail) FROM page_app_calls"),
        0
    );
    assert_eq!(rig.count("SELECT count(*) FROM run_suspend"), 0);
    assert!(!aside.exists() && !work.exists());
    let open = "SELECT count(*) FROM notifications
                WHERE kind = 'app_data.not_saved' AND resolved_at IS NULL";
    assert_eq!(rig.count(open), 0);
    assert_eq!(rig.newest(&other), a(b"other"));
    let mark = rig.mark().unwrap();
    assert!(mark.done);
    assert_eq!(
        (mark.folder.as_str(), mark.kind),
        (FOLDER, RemovalKind::Data)
    );
    // The app is still there and starts empty.
    assert!(rig.store.get_page_any_owner(&rig.page).unwrap().is_some());
    rig.start(S, None);
    assert_eq!(rig.read(S, A), None);
    rig.write(S, A, b"new");
    rig.press(S, None, &rig.page, "call-1").await;
    assert_eq!(rig.newest(&rig.page), a(b"new"));
}

#[tokio::test]
async fn a_failed_last_save_does_not_stop_a_delete() {
    let rig = Rig::new();
    rig.start(S, None);
    std::fs::remove_dir_all(rig.tree(S).join(FOLDER)).unwrap();
    std::fs::write(rig.tree(S).join(FOLDER), b"no folder").unwrap();
    rig.delete(RemovalKind::Data).await.unwrap();
    assert_eq!(rig.versions(&rig.page), [(3, Cause::NewApp)]);
    assert_eq!(rig.row(&rig.page).unwrap().state, State::Safe);
}

fn contains(bytes: &[u8], what: &[u8]) -> bool {
    bytes.windows(what.len()).any(|w| w == what)
}

/// Every file under `root` whose bytes hold one of `marks`.
fn found_in(root: &std::path::Path, marks: &[&str]) -> Vec<String> {
    let mut found = Vec::new();
    for entry in std::fs::read_dir(root).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            found.extend(found_in(&path, marks));
            continue;
        }
        let bytes = std::fs::read(&path).unwrap();
        for mark in marks {
            if contains(&bytes, mark.as_bytes()) {
                found.push(format!("{mark} in {}", path.display()));
            }
        }
    }
    found
}

#[tokio::test]
async fn no_byte_of_deleted_data_is_in_vams_database() {
    let marks = [
        "DATA-MARK",
        "NAME-MARK",
        "PICTURE-MARK",
        "ANSWER-MARK",
        "ERROR-MARK",
    ];
    for kind in [RemovalKind::Data, RemovalKind::App] {
        let rig = Rig::new();
        let long = |mark: &str| mark.repeat(2000);
        rig.add_version(
            &rig.page,
            &files(&[("NAME-MARK", long("DATA-MARK").as_bytes())]),
        );
        // Written more than once, so that freed pages have them too.
        for _ in 0..3 {
            rig.show(
                &long("PICTURE-MARK"),
                &long("ANSWER-MARK"),
                &long("ERROR-MARK"),
            );
        }
        let owned = || {
            let mut found = found_in(&rig.layout.data_sets_dir(), &marks);
            for name in ["vam.db", "vam.db-wal"] {
                let path = rig.root.path().join(name);
                let bytes = std::fs::read(path).unwrap_or_default();
                let held = marks.iter().filter(|m| contains(&bytes, m.as_bytes()));
                found.extend(held.map(|m| format!("{m} in {name}")));
            }
            found
        };
        for mark in marks {
            assert!(owned().iter().any(|f| f.starts_with(mark)), "{mark}");
        }
        rig.delete(kind).await.unwrap();
        assert_eq!(owned(), Vec::<String>::new());
        assert!(!rig.store.log_to_empty.load(Ordering::Relaxed));
    }
}

/// Another reader holds the log: the delete answers, and the next look empties it.
#[tokio::test]
async fn a_log_that_is_held_is_emptied_later() {
    let rig = Rig::new();
    rig.show("PICTURE-MARK", "x", "x");
    let reader = rusqlite::Connection::open(rig.root.path().join("vam.db")).unwrap();
    reader.execute_batch("BEGIN").unwrap();
    let count = |r: &rusqlite::Row<'_>| r.get::<_, i64>(0);
    reader
        .query_row("SELECT count(*) FROM pages", [], count)
        .unwrap();
    rig.delete(RemovalKind::Data).await.unwrap();
    assert!(rig.store.log_to_empty.load(Ordering::Relaxed));
    reader.execute_batch("COMMIT").unwrap();
    rig.store.empty_log();
    assert!(!rig.store.log_to_empty.load(Ordering::Relaxed));
    let log = std::fs::read(rig.root.path().join("vam.db-wal")).unwrap_or_default();
    assert!(!contains(&log, b"PICTURE-MARK"));
}

#[tokio::test]
async fn deleting_twice_is_fine() {
    let rig = Rig::new();
    rig.delete(RemovalKind::Data).await.unwrap();
    let after = std::fs::read(rig.history_path(&rig.page)).unwrap();
    rig.delete(RemovalKind::Data).await.unwrap();
    assert_eq!(rig.numbers(), [3]);
    assert!(std::fs::read(rig.history_path(&rig.page)).unwrap() == after);
    assert!(rig.store.started_removals().unwrap().is_empty());
}

#[tokio::test]
async fn an_empty_newest_version_does_not_save_the_older_ones() {
    let rig = Rig::new();
    rig.add_version(&rig.page, &files(&[]));
    assert_eq!(rig.numbers(), [3, 2, 1]);
    rig.delete(RemovalKind::Data).await.unwrap();
    assert_eq!(rig.numbers(), [4]);
}

#[tokio::test]
async fn a_waiting_outside_action_is_cancelled_by_a_delete() {
    let rig = Rig::new();
    let later = now_ms() / 1000 + 600;
    let args = || serde_json::json!({"to": "SECRET-ARG"});
    for (confirm, status) in [
        ("cf-confirm", status::AWAITING_CONFIRM),
        ("cf-approval", status::PENDING_APPROVAL),
        ("cf-done", status::DONE),
    ] {
        rig.sql(
            "INSERT INTO page_app_calls (call_id, kind, page_id, space_id, user_id, action, status,
                response_json, created_at, confirm_id, expires_at, tool)
             VALUES ('call-' || ?1, 'outside_action', ?2, ?3, 'alice', 'send', ?4, 'SECRET-ARG', 1,
                ?1, ?5, 'mail.send')",
            &[&confirm, &rig.page, &SPACE, &status, &later],
        );
        crate::outside_action::keep_args_for_approval(confirm, later, args());
    }
    let run = format!("{}pd", crate::outside_action_confirm::SYSTEM_RUN_PREFIX);
    rig.add_run("elsewhere", &run);
    rig.sql(
        "INSERT INTO effect_journal (run_id, call_id, tool, adapter, class, state,
            idempotency_key, args_digest, approval_id, created_at, updated_at)
         VALUES (?1, 'cf-approval', 'mail.send', 'x', 'non_idempotent', 'intended', 'k', 'd',
            'req-1', 0, 0)",
        &[&run],
    );
    rig.sql(
        "INSERT INTO approvals (request_id, run_id, step_id, attempt_id, checkpoint_digest,
            continuation_generation, requested_args_json, card_json, published)
         VALUES ('req-1', ?1, 's', 'a', 'd', 1, 'SECRET-ARG', 'SECRET-ARG', 1)",
        &[&run],
    );
    let status_of = |confirm: &str| rig.store.outside_row(confirm).unwrap().unwrap().status;

    // Going back leaves it.
    rig.go_back(1).await.unwrap();
    assert_eq!(status_of("cf-confirm"), status::AWAITING_CONFIRM);
    assert_eq!(status_of("cf-approval"), status::PENDING_APPROVAL);

    rig.delete(RemovalKind::Data).await.unwrap();
    assert_eq!(status_of("cf-confirm"), status::CANCELLED);
    assert_eq!(status_of("cf-approval"), status::CANCELLED);
    assert_eq!(status_of("cf-done"), status::DONE);
    for confirm in ["cf-confirm", "cf-approval"] {
        assert_eq!(crate::outside_action::take_args(confirm), None);
    }
    crate::outside_action::forget_args("cf-done");
    assert!(crate::receipt::is_terminal(
        &rig.store.get_run_state(&run).unwrap()
    ));
    let decided = "SELECT count(*) FROM approvals WHERE decision = 'CANCELLED'";
    assert_eq!(rig.count(decided), 1);
    assert_eq!(
        rig.count("SELECT count(*) FROM effect_journal WHERE state = 'failed'"),
        1
    );
    let database = std::fs::read(rig.root.path().join("vam.db")).unwrap();
    assert!(!contains(&database, b"SECRET-ARG"));
}

// ---- Cut off ----

/// Whatever step a delete was cut off at, the app stays out of use and the next start finishes it.
#[tokio::test]
async fn a_cut_off_delete_is_finished_by_the_next_start() {
    for step in &Step::DELETING_DATA[1..6] {
        let rig = Rig::new();
        rig.cut_off(RemovalKind::Data, *step);
        assert!(!rig.mark().unwrap().done, "{step:?}");
        let row = rig.page_row();
        assert_eq!(rig.changer().check_readable(&row), unavailable("deleting"));
        assert_eq!(rig.go_back(1).await, unavailable("deleting"));
        let press = crate::data_sets::pressing::before_a_start(
            &rig.store,
            &rig.layout,
            &rig.page,
            rig.row(&rig.page).as_ref(),
        );
        let blocked = crate::data_sets::pressing::PressBlock::Unavailable("deleting");
        assert_eq!(press, Ok(Some(blocked)));
        let store = &rig.store;
        turn::finish_where_free(store, &rig.layout, &SpaceQueues::default()).unwrap();
        assert!(rig.mark().unwrap().done, "{step:?}");
        assert_eq!(rig.numbers(), [3], "{step:?}");
        assert_eq!(rig.changer().check_readable(&row), Ok(()));
        assert_eq!(rig.wm.lock_holder(SPACE).unwrap(), None);
    }
}

/// What people typed is gone in the step that marks the delete (team-apps TA-R184).
#[tokio::test]
async fn a_cut_off_delete_has_already_dropped_the_typed_values() {
    let rig = Rig::new();
    let sql = |text: &str| {
        let connection = rig.store.connection.lock().unwrap();
        connection.execute(text, [&rig.page]).unwrap()
    };
    sql("INSERT INTO app_values VALUES ('c1', ?1, 'kept', '{}', 1)");
    rig.cut_off(RemovalKind::Data, Step::Marked);
    let gone = "UPDATE app_values SET state = state
                WHERE page_id = ?1 AND state = 'gone' AND values_json IS NULL";
    assert_eq!(sql(gone), 1);
}

#[tokio::test]
async fn a_cut_off_delete_never_touches_newer_data() {
    // The app's own newer data: a machine that starts first finishes the delete.
    let rig = Rig::new();
    rig.cut_off(RemovalKind::Data, Step::Marked);
    rig.start(S, None);
    assert!(rig.mark().unwrap().done);
    rig.write(S, A, b"new");
    rig.press(S, None, &rig.page, "call-1").await;
    rig.end(S, Disposition::Live);
    finish_in_space(&rig.store, &rig.layout, SPACE);
    turn::finish_where_free(&rig.store, &rig.layout, &SpaceQueues::default()).unwrap();
    assert_eq!(rig.newest(&rig.page), a(b"new"));

    // Another app that took the folder after the app was deleted.
    let rig = Rig::new();
    rig.cut_off(RemovalKind::App, Step::Unregistered);
    let next = rig.publish("bills", Some("data"));
    assert_ne!(next, rig.page);
    rig.move_all();
    rig.add_version(&next, &a_file(b"next"));
    finish_in_space(&rig.store, &rig.layout, SPACE);
    assert!(rig.mark().unwrap().done);
    assert!(!rig.history_path(&rig.page).exists());
    assert_eq!(rig.newest(&next), a(b"next"));
    assert!(rig.store.get_page_any_owner(&next).unwrap().is_some());
}

/// A machine that is started while a delete can't be finished gets neither old nor new data.
#[tokio::test]
async fn a_machine_gets_no_data_while_a_delete_waits() {
    let rig = Rig::new();
    rig.cut_off(RemovalKind::Data, Step::Marked);
    block_history(&rig);
    rig.start(S, Some(RUN));
    assert_eq!(rig.read(S, A), None);
    assert!(rig.read(S, &format!("{FOLDER}/{NOTE_FILE}")).is_some());
    assert_eq!(rig.held_set(S, &rig.page).version, None);
    assert!(!rig.mark().unwrap().done);
}

/// Puts a folder in the history's place, which nothing here can replace.
fn block_history(rig: &Rig) {
    let path = rig.history_path(&rig.page);
    std::fs::rename(&path, path.with_extension("kept")).unwrap();
    std::fs::create_dir(&path).unwrap();
}

fn unblock_history(rig: &Rig) {
    let path = rig.history_path(&rig.page);
    std::fs::remove_dir(&path).unwrap();
    std::fs::rename(path.with_extension("kept"), &path).unwrap();
}

#[tokio::test]
async fn a_failed_delete_takes_its_mark_back() {
    let rig = Rig::new();
    block_history(&rig);
    for kind in [RemovalKind::Data, RemovalKind::App] {
        let refused = rig.delete(kind).await;
        assert!(matches!(refused, Err(Refusal::NotSaved(_))), "{refused:?}");
        assert_eq!(rig.mark(), None);
        // Its line in the activity list went with the mark (team-apps TA-R186).
        assert_eq!(rig.count("SELECT COUNT(*) FROM app_events"), 0);
    }
    unblock_history(&rig);
    assert_eq!(rig.newest(&rig.page), a(b"two"));
    assert_eq!(rig.go_back(1).await.unwrap().version, 3);
}

#[tokio::test]
async fn each_failed_finish_is_counted() {
    let rig = Rig::new();
    rig.cut_off(RemovalKind::Data, Step::Marked);
    block_history(&rig);
    let queues = SpaceQueues::default();
    for tries in 1..=3 {
        turn::finish_where_free(&rig.store, &rig.layout, &queues).unwrap();
        assert_eq!(rig.mark().unwrap().failed_tries, tries);
        assert!(!rig.mark().unwrap().done);
    }
    // The next request to delete tries again, and counts too.
    let refused = rig.delete(RemovalKind::Data).await;
    assert!(matches!(refused, Err(Refusal::NotSaved(_))), "{refused:?}");
    assert_eq!(rig.mark().unwrap().failed_tries, 4);
    unblock_history(&rig);
    rig.delete(RemovalKind::Data).await.unwrap();
    assert!(rig.mark().unwrap().done);
    assert_eq!(rig.numbers(), [3]);
}

/// Work in the Space keeps the finishing away, and it is tried again later.
#[tokio::test]
async fn a_delete_is_not_finished_under_a_running_agent() {
    let rig = Rig::new();
    rig.cut_off(RemovalKind::Data, Step::Marked);
    rig.add_session(S, Some(RUN));
    let queues = SpaceQueues::default();
    turn::finish_where_free(&rig.store, &rig.layout, &queues).unwrap();
    assert!(!rig.mark().unwrap().done);
    assert_eq!(rig.numbers(), [2, 1]);
    rig.close(S);
    rig.sql("UPDATE runs SET state = 'SUCCEEDED'", &[]);
    turn::finish_where_free(&rig.store, &rig.layout, &queues).unwrap();
    assert!(rig.mark().unwrap().done);
}

// ---- Deleting the app ----

#[tokio::test]
async fn an_app_goes_after_its_data() {
    for moved in [true, false] {
        let node = Node::new();
        let page = node.publish("bills", Some("data"));
        node.set_head(&files(&[(A, b"one"), ("notes.md", b"n")]));
        if moved {
            node.move_all();
        }
        let rig = Rig::of(node, page);
        let manifest = rig.page_row_manifest();
        let seen = RefCell::new(Vec::new());
        let there = || rig.store.get_page_any_owner(&rig.page).unwrap().is_some();
        let watch = |step| {
            seen.borrow_mut().push(step);
            let has_history = rig.history_path(&rig.page).exists();
            match step {
                Step::Emptied => assert_eq!(rig.newest(&rig.page), []),
                Step::Swept => assert!(there() && rig.row(&rig.page).is_some()),
                Step::Unregistered => {
                    assert!(!there() && rig.row(&rig.page).is_none() && has_history)
                }
                Step::Removed => assert!(!has_history),
                _ => {}
            }
            assert_eq!(rig.mark().is_some_and(|m| m.done), step >= Step::Finished);
        };
        Changer::watched(&rig.store, &rig.layout, &watch)
            .delete(&rig.page, RemovalKind::App, &alice())
            .unwrap();
        assert_eq!(*seen.borrow(), Step::DELETING_AN_APP);
        assert_eq!(rig.head(), ["notes.md"]);
        assert!(!manifest.exists(), "the page's own files go too");
        let mark = rig.mark().unwrap();
        assert_eq!(
            (mark.folder.as_str(), mark.kind),
            (FOLDER, RemovalKind::App)
        );
    }
}

impl Rig {
    fn page_row_manifest(&self) -> std::path::PathBuf {
        let versions = self.store.list_page_versions(&self.page).unwrap();
        let name = crate::page_publish::manifest_file_name(&versions[0].manifest_hash);
        let path = self.layout.manifest_path(SPACE, &name);
        assert!(path.exists());
        path
    }
}

/// The way of the workspace clean-up: it has the turn and the write lock itself.
#[tokio::test]
async fn an_app_is_deleted_under_the_callers_locks() {
    let rig = Rig::new();
    let _turn = rig.changes.queues.call_turn(SPACE).await.unwrap();
    rig.wm.acquire_lock(SPACE, "workspace-delete").unwrap();
    rig.changer()
        .delete(&rig.page, RemovalKind::App, &alice())
        .unwrap();
    assert!(rig.store.get_page_any_owner(&rig.page).unwrap().is_none());
    let holder = rig.wm.lock_holder(SPACE).unwrap();
    assert_eq!(holder.as_deref(), Some("workspace-delete"));
    assert!(rig.changes.queues.try_idle_turn(SPACE).is_none());
}

#[tokio::test]
async fn the_mark_names_older_folders() {
    let rig = Rig::new();
    for folder in ["store", "data", "db"] {
        assert_eq!(rig.publish("bills", Some(folder)), rig.page);
    }
    rig.store
        .set_data_set_folder(&rig.page, "apps/bills/db")
        .unwrap();
    rig.delete(RemovalKind::App).await.unwrap();
    let mark = rig.mark().unwrap();
    assert_eq!(mark.folder, "apps/bills/db");
    assert_eq!(mark.older_folders, ["apps/bills/data", "apps/bills/store"]);
    // They block nothing.
    let blocked = rig.store.folders_outside_head(SPACE).unwrap();
    assert_eq!(blocked, ["workspace/apps/bills/db"]);
}

#[tokio::test]
async fn deleting_an_app_twice_is_fine() {
    let rig = Rig::new();
    let delete = |kind| rig.delete(kind);
    delete(RemovalKind::App).await.unwrap();
    delete(RemovalKind::App).await.unwrap();
    assert_eq!(rig.store.removals_in_space(SPACE).unwrap().len(), 1);
    // First the data, cut off, then the app.
    let rig = Rig::new();
    rig.cut_off(RemovalKind::Data, Step::Emptied);
    rig.delete(RemovalKind::App).await.unwrap();
    let marks = rig.store.removals_in_space(SPACE).unwrap();
    assert!(marks.len() == 2 && marks.iter().all(|m| m.done));
    assert!(rig.store.get_page_any_owner(&rig.page).unwrap().is_none());
}

#[tokio::test]
async fn a_page_without_data_is_deleted_as_before() {
    let rig = Rig::new();
    let plain = rig.publish("plain", None);
    let unused = rig.publish("unused", Some("data"));
    // Also while an agent works.
    rig.add_session(S, Some(RUN));
    for page in [plain, unused] {
        rig.delete_as(&page, RemovalKind::App, alice())
            .await
            .unwrap();
        assert!(rig.store.get_page_any_owner(&page).unwrap().is_none());
    }
    assert_eq!(rig.mark(), None);
    let deleting = rig.delete(RemovalKind::App).await;
    assert!(matches!(deleting, Err(Refusal::InUse(_))));
}

/// DS-R334: whoever writes a HEAD or a turn's list, the data of a deleted app stays out of it.
#[tokio::test]
async fn no_head_writer_brings_back_a_deleted_apps_data() {
    let deleted = async || {
        let rig = Rig::new();
        rig.delete(RemovalKind::App).await.unwrap();
        rig
    };
    let without = |rig: &Rig, who: &str| {
        let head = rig.head();
        assert!(head.iter().all(|p| !p.contains("/data")), "{who}: {head:?}");
        assert!(head.contains(&"notes.md".to_string()), "{who}: {head:?}");
    };
    // A session whose machine still has the folder: its commit, its end and its turns.
    for how in ["commit", "end", "stop"] {
        let rig = deleted().await;
        rig.start(S, Some(RUN));
        assert_eq!(rig.read(S, A), None);
        rig.write(S, A, b"old");
        rig.turn(S, RUN, 1);
        match how {
            "commit" => drop(rig.wm.commit(S, SPACE).unwrap()),
            "end" => drop(rig.end(S, Disposition::Live)),
            _ => drop(rig.end(S, Disposition::Stopped)),
        }
        without(&rig, how);
    }
    // An upload beside an old copy, and one into the folder.
    let rig = deleted().await;
    rig.set_head(&files(&[(A, b"old"), ("notes.md", b"n")]));
    let put = |path: &str| {
        crate::api::workspace_files::put_file(&rig.store, &rig.layout, SPACE, path, b"up").is_ok()
    };
    assert!(put("workspace/up.md"));
    without(&rig, "an upload");
    assert!(!put(&format!("workspace/{A}")));
    // A HEAD that comes back from an old snapshot is cleaned by the next start.
    rig.set_head(&files(&[(A, b"old"), ("notes.md", b"n")]));
    rig.start(S, Some(RUN));
    without(&rig, "a restored HEAD");
    assert_eq!(rig.read(S, A), None);
    // A new app with that folder starts from what was written after the delete.
    rig.write(S, A, b"after");
    rig.turn(S, RUN, 1);
    rig.end(S, Disposition::Live);
    let next = rig.publish("bills", Some("data"));
    rig.move_all();
    assert_eq!(rig.newest(&next), []);
}

// ---- The record ----

#[tokio::test]
async fn restore_and_delete_are_in_the_audit_log() {
    let rig = Rig::new();
    let ledger = Arc::new(vam_telemetry::PartitionedAuditLedger::new());
    rig.store.set_audit_ledger(ledger.clone());
    let records = || {
        let key = vam_telemetry::tenant::TenantContext::partition_key(
            vam_telemetry::current_tenant_id().as_str(),
            crate::workflow::IDENTITY_AUDIT_PARTITION,
        );
        ledger.read_partition(&key)
    };
    rig.go_back(1).await.unwrap();
    rig.go_back(3).await.unwrap();
    assert_eq!(records().len(), 1, "nothing changed the second time");
    let admin = Asker {
        user_id: "root".into(),
        as_admin: true,
    };
    let delete = |kind| rig.delete_as(&rig.page, kind, admin.clone());
    delete(RemovalKind::Data).await.unwrap();
    delete(RemovalKind::App).await.unwrap();
    let records = records();
    let said: Vec<_> = records.iter().map(|r| r.event_type.as_str()).collect();
    assert_eq!(said, [AUDIT_RESTORED, AUDIT_DELETED, AUDIT_DELETED]);
    assert_eq!(records[0].user_id.as_deref(), Some("alice"));
    assert_eq!(records[1].user_id.as_deref(), Some("root"));
    let restored = serde_json::json!({
        "pageId": rig.page, "workspaceId": SPACE, "folder": FOLDER, "asAdmin": false,
        "restoredFrom": 1, "version": 3,
    });
    let deleted = |before: u64, version: Option<u64>, app: bool| {
        serde_json::json!({
            "pageId": rig.page, "workspaceId": SPACE, "folder": FOLDER, "asAdmin": true,
            "newestBefore": before, "version": version, "appDeleted": app,
        })
    };
    // The log keeps the digest of what it was given.
    let expected = [restored, deleted(3, Some(4), false), deleted(4, None, true)];
    for (record, facts) in records.iter().zip(expected) {
        let digest = vam_storage::sha256_hex(facts.to_string().as_bytes());
        assert_eq!(record.payload_digest, digest, "{facts}");
    }
}

/// team-apps TA-R21: the records of an app in its own place name no workspace.
#[tokio::test]
async fn the_audit_log_names_no_apps_own_place() {
    let rig = Rig::new();
    let ledger = Arc::new(vam_telemetry::PartitionedAuditLedger::new());
    rig.store.set_audit_ledger(ledger.clone());
    let place = {
        let conn = rig.store.connection.lock().unwrap();
        let place = crate::app_place::new_place_id();
        crate::app_place::make_place_in(&conn, &place, "alice", &rig.page).unwrap();
        place
    };
    rig.sql("UPDATE pages SET space_id = ?1", &[&place]);
    rig.sql("UPDATE data_sets SET space_id = ?1", &[&place]);
    rig.go_back(1).await.unwrap();
    let page = rig.page.clone();
    let deleting = rig
        .changes
        .delete(page, place, RemovalKind::Data, alice())
        .await;
    deleting.unwrap();
    let key = vam_telemetry::tenant::TenantContext::partition_key(
        vam_telemetry::current_tenant_id().as_str(),
        crate::workflow::IDENTITY_AUDIT_PARTITION,
    );
    let restored = serde_json::json!({
        "pageId": rig.page, "folder": FOLDER, "asAdmin": false, "restoredFrom": 1, "version": 3,
    });
    let deleted = serde_json::json!({
        "pageId": rig.page, "folder": FOLDER, "asAdmin": false, "newestBefore": 3, "version": 4,
        "appDeleted": false,
    });
    let records = ledger.read_partition(&key);
    assert_eq!(records.len(), 2);
    for (record, facts) in records.iter().zip([restored, deleted]) {
        let digest = vam_storage::sha256_hex(facts.to_string().as_bytes());
        assert_eq!(record.payload_digest, digest, "{facts}");
    }
}

/// A delete that is finished after a cut says the same as one in one go, and leaves no file.
#[tokio::test]
async fn a_delete_finished_later_leaves_nothing_and_is_recorded_whole() {
    let rig = Rig::new();
    let ledger = Arc::new(vam_telemetry::PartitionedAuditLedger::new());
    rig.store.set_audit_ledger(ledger.clone());
    rig.cut_off(RemovalKind::Data, Step::Emptied);
    rig.changer().finish(&rig.mark().unwrap()).unwrap();
    let key = vam_telemetry::tenant::TenantContext::partition_key(
        vam_telemetry::current_tenant_id().as_str(),
        crate::workflow::IDENTITY_AUDIT_PARTITION,
    );
    let facts = serde_json::json!({
        "pageId": rig.page, "workspaceId": SPACE, "folder": FOLDER, "asAdmin": false,
        "newestBefore": 2, "version": 3, "appDeleted": false,
    });
    let records = ledger.read_partition(&key);
    assert_eq!(records.len(), 1);
    let digest = vam_storage::sha256_hex(facts.to_string().as_bytes());
    assert_eq!(records[0].payload_digest, digest);

    for last in [Step::Swept, Step::Unregistered, Step::Removed] {
        let rig = Rig::new();
        let manifest = rig.page_row_manifest();
        assert!(manifest.exists());
        rig.cut_off(RemovalKind::App, last);
        rig.changer().finish(&rig.mark().unwrap()).unwrap();
        assert!(!manifest.exists(), "{last:?}");
        assert!(!rig.history_path(&rig.page).exists(), "{last:?}");
    }
}

/// An app whose data was deleted and that uses another folder now: its old folder is an ordinary
/// one again. Only a copy made before the delete is kept from bringing the data back.
#[tokio::test]
async fn a_living_apps_old_folder_is_an_ordinary_one_again() {
    let rig = Rig::new();
    let copied = crate::catalog::unix_timestamp();
    rig.delete(RemovalKind::Data).await.unwrap();
    assert_eq!(rig.publish("bills", Some("db")), rig.page);
    rig.start(S, Some(RUN));
    let outside = rig.store.folders_outside_head(SPACE).unwrap();
    assert_eq!(outside, ["workspace/apps/bills/db"]);
    rig.write(S, A, b"an ordinary file");
    rig.turn(S, RUN, 1);
    rig.end(S, Disposition::Live);
    assert!(rig.head().contains(&A.to_string()));
    assert_eq!(rig.saved_file(A), b"an ordinary file");

    let chunks = vam_storage::ChunkStore::new(rig.layout.clone());
    let hidden = |copied_at| {
        crate::data_sets::copying::hidden_folders(&rig.store, &chunks, SPACE, copied_at, &[])
    };
    let old = format!("workspace/{FOLDER}");
    assert!(hidden(copied).unwrap().contains(&old));
    assert!(!hidden(copied + 60).unwrap().contains(&old));
}

/// DS-R629: the copies elsewhere learn of a delete in the same step that makes it `done`.
#[tokio::test]
async fn a_done_delete_is_noted_for_the_copies_in_one_step() {
    let rig = Rig::new();
    let row = "INSERT INTO data_copies (set_name, page_id, folder) VALUES ('s', ?1, 'f')";
    rig.sql(row, &[&rig.page]);
    let noted = || {
        rig.count("SELECT count(*) FROM data_copies WHERE removal IS NOT NULL")
            + rig.count("SELECT max(removal_no) FROM data_copies")
    };
    let done = || rig.count("SELECT count(*) FROM data_removals WHERE state = 'done'");
    // Either write fails: neither is there.
    for (table, when) in [
        ("data_copies", "NEW.removal IS NOT NULL"),
        ("data_removals", "NEW.state = 'done'"),
    ] {
        let stop = format!(
            "CREATE TRIGGER stop BEFORE UPDATE ON {table} WHEN {when}
             BEGIN SELECT RAISE(ABORT, 'stop'); END"
        );
        rig.sql(&stop, &[]);
        let _ = rig.delete(RemovalKind::Data).await;
        assert_eq!((noted(), done()), (0, 0), "{table}");
        rig.sql("DROP TRIGGER stop", &[]);
    }
    // The next try finishes it, and both are.
    rig.delete(RemovalKind::Data).await.unwrap();
    assert_eq!(done(), 1);
    assert_eq!(noted(), 2);
    // An app that is deleted after its data counts as the app.
    rig.delete(RemovalKind::App).await.unwrap();
    let kind = "SELECT count(*) FROM data_copies WHERE removal = 'app' AND removal_no = 2";
    assert_eq!(rig.count(kind), 1);

    // A delete that is taken back leaves nothing.
    let rig = Rig::new();
    rig.sql(row, &[&rig.page]);
    block_history(&rig);
    assert!(rig.delete(RemovalKind::Data).await.is_err());
    unblock_history(&rig);
    let noted = "SELECT count(*) FROM data_copies WHERE removal IS NOT NULL";
    assert_eq!(rig.count(noted), 0);
}

/// Team-apps TA-R186: going back and deleting the data are in the app's activity, once each.
#[tokio::test]
async fn going_back_and_deleting_the_data_are_listed() {
    let rig = Rig::new();
    let listed = |kind: &str| {
        rig.count(&format!(
            "SELECT COUNT(*) FROM app_events WHERE kind = '{kind}'"
        ))
    };
    rig.go_back(1).await.unwrap();
    assert_eq!(listed("data_went_back"), 1);
    // Nothing changes: nothing is listed.
    assert!(!rig.go_back(3).await.unwrap().changed);
    assert_eq!(listed("data_went_back"), 1);
    rig.delete(RemovalKind::Data).await.unwrap();
    assert_eq!(listed("data_deleted"), 1);
}
