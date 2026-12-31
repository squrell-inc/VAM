use std::cell::RefCell;
use std::os::unix::fs::PermissionsExt;

use rusqlite::params;
use vam_storage::{ChunkStore, ManifestManager, MerkleManifest};

use super::clock::tests::TestClocks;
use super::clock::{DAY_MS, HOUR_MS};
use super::*;
use crate::data_sets::moving::Mover;
use crate::data_sets::removals::{Asker, RemovalKind};
use crate::data_sets::test_node::Node;
use crate::data_sets::tests::{files, publish_app, Files, SPACE};
use crate::page_data::Changer;

const S: &str = "sess-dc";
const RUN: &str = "urn:vam:run:local.vam.dev/acme/run-dc";
/// Bytes that only an app's data holds.
const SECRET: &[u8] = b"IBAN of alice";

/// A node with a clock and the folders beside its store.
pub(crate) struct Bench {
    pub node: Node,
    pub clocks: TestClocks,
    pub places: Places,
    pub queues: SpaceQueues,
    pub max_bytes: u64,
    /// `HEAD` of the workspace when the app's data was still in it.
    pub old_list: String,
    pub page: String,
}

impl std::ops::Deref for Bench {
    type Target = Node;
    fn deref(&self) -> &Node {
        &self.node
    }
}

impl Bench {
    /// The app `bills`, moved, with [`SECRET`] in its data and in the list from before the move.
    pub fn new() -> Self {
        Self::of(Node::new(), |bench| {
            bench.page = bench.publish("bills", Some("data"));
            bench.old_list = bench.set_head(&files(&[
                ("apps/bills/page.json", b"{}"),
                ("apps/bills/data/a", SECRET),
                ("notes.md", b"notes"),
            ]));
            bench.move_all();
        })
    }

    pub fn of(node: Node, fill: impl FnOnce(&mut Bench)) -> Self {
        let root = node.root.path().to_path_buf();
        let places = Places {
            spool: root.join("spool"),
            snapshots: root.join("snapshots"),
        };
        std::fs::create_dir_all(&places.spool).unwrap();
        std::fs::create_dir_all(&places.snapshots).unwrap();
        let mut bench = Self {
            node,
            clocks: TestClocks::new(),
            places,
            queues: SpaceQueues::default(),
            max_bytes: DEFAULT_MAX_BYTES,
            old_list: String::new(),
            page: String::new(),
        };
        fill(&mut bench);
        bench
    }

    pub fn cleaner<'a>(&'a self, watch: &'a dyn Fn(Step)) -> Cleaner<'a> {
        Cleaner {
            store: &self.node.lab.store,
            layout: &self.node.lab.layout,
            queues: &self.queues,
            places: &self.places,
            max_bytes: self.max_bytes,
            counted: self.store.count_time(&self.clocks).unwrap().unwrap(),
            date_ms: self.clocks.date(),
            watch,
        }
    }

    pub fn pass(&self) -> Cleaned {
        self.cleaner(&|_| {}).pass().unwrap()
    }

    /// A pass a day, for `days` days, and one now.
    pub fn days(&self, days: i64) {
        self.pass();
        for _ in 0..days {
            self.clocks.go(DAY_MS);
            self.pass();
        }
    }

    pub fn delete(&self, page: &str, kind: RemovalKind) {
        let alice = Asker {
            user_id: "alice".into(),
            as_admin: false,
        };
        let changer = Changer::new(&self.node.lab.store, &self.layout);
        changer.delete(page, kind, &alice).unwrap();
    }

    fn manifests(&self) -> ManifestManager {
        ManifestManager::new(self.layout.clone(), ChunkStore::new(self.layout.clone()))
    }

    /// A saved file list that is not HEAD.
    pub fn list_in(&self, space: &str, all: &Files) -> String {
        let chunks = ChunkStore::new(self.layout.clone());
        let mut list = MerkleManifest::new(space.to_string(), None);
        for (path, (bytes, mode)) in all {
            list.files.push(vam_storage::ManifestFile {
                path: format!("workspace/{path}"),
                size_bytes: bytes.len() as u64,
                mode_permissions: *mode,
                chunks: vec![chunks.put_chunk(bytes).unwrap()],
            });
        }
        self.manifests().commit_manifest(&list).unwrap()
    }

    fn list(&self, all: &Files) -> String {
        self.list_in(SPACE, all)
    }

    pub fn has_list(&self, name: &str) -> bool {
        self.layout.manifest_path(SPACE, name).exists()
    }

    pub fn has_piece(&self, bytes: &[u8]) -> bool {
        self.layout
            .chunk_path(&vam_storage::sha256_hex(bytes))
            .exists()
    }

    /// A machine's disk image in `templates/`.
    pub fn image(&self, space: &str, head: &str) -> PathBuf {
        let path = self.layout.template_path(space, head, "none");
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, SECRET).unwrap();
        path
    }

    /// A disk copy made through the API.
    pub fn disk_copy(&self, id: &str) -> PathBuf {
        let dir = self.places.snapshots.join(id);
        std::fs::create_dir_all(&dir).unwrap();
        let meta = serde_json::json!({ "workspace_id": SPACE }).to_string();
        std::fs::write(dir.join("meta.json"), meta).unwrap();
        std::fs::write(dir.join("disk.ext4"), SECRET).unwrap();
        dir.join("disk.ext4")
    }

    fn kept_folder(&self, id: &str) -> PathBuf {
        let dir = self.layout.kept_session_dir(id);
        std::fs::create_dir_all(dir.join("workspace")).unwrap();
        std::fs::write(dir.join("workspace/work"), b"work").unwrap();
        dir
    }

    pub fn sql(&self, sql: &str) {
        self.store.pages_conn().unwrap().execute_batch(sql).unwrap();
    }

    pub fn count(&self, sql: &str) -> i64 {
        let conn = self.store.pages_conn().unwrap();
        conn.query_row(sql, [], |r| r.get(0)).unwrap()
    }

    fn marks(&self) -> i64 {
        self.count("SELECT COUNT(*) FROM data_removals")
    }

    /// The payloads of the clean-up's events of one type.
    fn told(&self, kind: &str) -> Vec<serde_json::Value> {
        self.events(NODE, kind)
    }
}

/// A damaged history: its first bytes are gone.
pub(crate) fn damage(bench: &Bench, page: &str) {
    let path = bench.history_path(page);
    let mut bytes = std::fs::read(&path).unwrap();
    bytes[..64].fill(0);
    std::fs::write(path, bytes).unwrap();
}

/// Damages one block of the newest version and nothing else.
fn damage_a_block(bench: &Bench, page: &str, block: &[u8]) {
    let path = bench.history_path(page);
    let mut bytes = std::fs::read(&path).unwrap();
    let at = bytes.windows(block.len()).position(|w| w == block).unwrap();
    bytes[at] ^= 1;
    std::fs::write(path, bytes).unwrap();
}

// ---- A pass ----

#[test]
fn a_pass_runs_once_per_counted_day_also_with_daily_restarts() {
    let bench = Bench::new();
    let mut passes = 0;
    for _ in 0..24 * 10 {
        // vamd starts anew every hour: nothing but the database remembers.
        let cleaner = bench.cleaner(&|_| {});
        if cleaner.counted.pass_is_due() {
            cleaner.pass().unwrap();
            passes += 1;
        }
        bench.clocks.go(HOUR_MS);
    }
    assert_eq!(passes, 10);
    assert_eq!(bench.count("SELECT passes FROM cleanup_clock"), 10);
}

#[test]
fn the_fallback_store_removes_nothing() {
    let bench = Bench::new();
    bench.days(29);
    bench.clocks.go(5 * DAY_MS);
    bench.store.set_degraded();
    assert_eq!(bench.pass(), Cleaned::default());
    let mut tried = HashMap::new();
    let big = Cleaner {
        max_bytes: 1,
        ..bench.cleaner(&|_| {})
    };
    assert_eq!(big.trim_big(&mut tried).unwrap(), 0);
    assert!(bench.has_list(&bench.old_list));
}

#[test]
fn an_unreadable_table_ends_the_pass() {
    for (table, break_it) in [
        ("marks", "INSERT INTO data_removals (space_id, owner_user_id, kind, state, who, created_at, failed_tries)
                   VALUES ('x', 'x', 'data', 'done', 'x', 1, 'many')"),
        ("items", "INSERT INTO cleanup_items (kind, space_id, name, first_seen_ms) VALUES ('list', 'x', 'x', 'when')"),
        ("passes", "INSERT INTO cleanup_passes VALUES ('p', 'when', 1, 1, 1, 0)"),
        ("register", "UPDATE data_sets SET state_since = 'when'"),
    ] {
        let bench = Bench::new();
        bench.days(29);
        bench.clocks.go(5 * DAY_MS);
        bench.sql(break_it);
        let cleaner = bench.cleaner(&|_| {});
        assert!(cleaner.pass().is_err(), "{table}");
        assert!(bench.has_list(&bench.old_list), "{table}");
    }
}

#[test]
fn one_failure_does_not_stop_the_pass() {
    let bench = Bench::new();
    let bad = publish_app(&bench.store, &bench.layout, "alice--bad", "a", Some("data"));
    let other = "alice--other";
    let list = bench.list_in(other, &files(&[("notes.md", b"n")]));
    bench.manifests().write_head(other, &list).unwrap();
    let good = publish_app(&bench.store, &bench.layout, other, "b", Some("data"));
    for space in ["alice--bad", other] {
        Mover::new(&bench.store, &bench.layout)
            .move_space(space)
            .unwrap();
    }
    let old = bench.list_in(other, &files(&[("apps/b/data/x", b"x")]));
    let head = bench.list_in("alice--bad", &files(&[("apps/a/data/x", b"y")]));
    bench.manifests().write_head("alice--bad", &head).unwrap();
    damage(&bench, &bad);
    std::fs::write(bench.layout.manifest_path("alice--bad", "broken"), b"{").unwrap();
    crate::data_sets::tests::add_version(&bench.layout, &good, &files(&[("x", b"x")]));
    bench.days(31);
    assert!(!bench.has_list(&bench.old_list));
    assert!(!bench.layout.manifest_path(other, &old).exists());
    assert!(bench.layout.manifest_path("alice--bad", "broken").exists());
}

#[tokio::test(flavor = "multi_thread")]
async fn presses_and_starts_go_on_during_a_pass() {
    let bench = Bench::new();
    bench.delete(&bench.page, RemovalKind::Data);
    let during = RefCell::new(0);
    let watch = |step: Step| {
        if step == Step::CachedFileRemoved {
            // The pass is in its search for pieces.
            assert!(bench.queues.try_idle_turn(SPACE).is_some());
            assert!(bench.store.space_moves.begin_move(SPACE).is_some());
            assert!(bench.store.connection.try_lock().is_ok());
            vam_storage::acquire_workspace_lock(&bench.layout, SPACE, S).unwrap();
            vam_storage::release_workspace_lock(&bench.layout, SPACE, Some(S)).unwrap();
            *during.borrow_mut() += 1;
        }
    };
    tokio::task::block_in_place(|| bench.cleaner(&watch).pass().unwrap());
    assert!(*during.borrow() > 0);
}

#[test]
fn the_event_has_counts_and_no_names() {
    let bench = Bench::new();
    bench.days(32);
    let told = bench.told(crate::events::TYPE_WORKSPACE_APP_DATA_CLEANED);
    assert_eq!(told.len(), 33);
    let all = serde_json::json!(told).to_string();
    for name in [
        "bills",
        "notes",
        "apps/",
        "IBAN",
        "alice",
        SPACE,
        &bench.old_list,
    ] {
        assert!(!all.contains(name), "{name}");
    }
    let with_a_list = told.iter().find(|e| e["removed"]["lists"] == 1).unwrap();
    assert!(with_a_list["kept"].is_object() && with_a_list["bytes"].is_u64());
}

// ---- What may never be removed ----

#[test]
fn a_started_delete_is_left_alone() {
    let bench = Bench::new();
    let image = bench.image(SPACE, "0123");
    bench.delete(&bench.page, RemovalKind::Data);
    bench.sql("UPDATE data_removals SET state = 'started'");
    bench.days(40);
    assert!(bench.has_list(&bench.old_list) && image.exists());
    assert_eq!(bench.versions(&bench.page).len(), 1);
    assert_eq!(bench.marks(), 1);
    bench.sql("UPDATE data_removals SET state = 'done'");
    bench.days(1);
    assert!(!bench.has_list(&bench.old_list) && !image.exists());
}

#[test]
fn data_saved_after_a_delete_is_never_touched() {
    let bench = Bench::new();
    bench.delete(&bench.page, RemovalKind::Data);
    // The same bytes as the deleted ones, and new ones.
    let new = files(&[("a", SECRET), ("b", b"new")]);
    bench.add_version(&bench.page, &new);
    let before = bench.data(&bench.page);
    bench.days(60);
    assert_eq!(bench.data(&bench.page), before);
    assert_eq!(bench.marks(), 0);
}

#[test]
fn a_history_without_a_row_or_mark_stays() {
    let bench = Bench::new();
    let lost = bench.publish("lost", Some("data"));
    bench.move_all();
    let aside = bench.layout.data_sets_dir().join(format!("{lost}.aside-7"));
    std::fs::write(&aside, b"aside").unwrap();
    bench.sql(&format!(
        "DELETE FROM pages WHERE page_id = '{lost}'; DELETE FROM data_sets WHERE page_id = '{lost}';"
    ));
    bench.days(70);
    assert!(bench.history_path(&lost).exists() && aside.exists());
    let told = bench.told(crate::events::TYPE_WORKSPACE_APP_DATA_ORPHAN_KEPT);
    assert_eq!(
        told,
        [serde_json::json!({ "pageId": lost, "reason": "no_page" })]
    );
}

#[test]
fn an_empty_register_removes_no_history() {
    let bench = Bench::new();
    bench.sql("DELETE FROM data_sets");
    bench.days(70);
    assert!(bench.history_path(&bench.page).exists());
    // Without its row nobody knows that the old copy isn't needed.
    assert!(bench.has_list(&bench.old_list));
}

#[test]
fn a_damaged_history_keeps_its_old_copies() {
    let bench = Bench::new();
    bench.add_version(&bench.page, &files(&[("a", b"2")]));
    bench.days(10);
    damage(&bench, &bench.page);
    bench.days(60);
    assert!(bench.has_list(&bench.old_list) && bench.has_piece(SECRET));
    assert_eq!(bench.row(&bench.page).unwrap().state, State::Unreadable);
}

#[test]
fn deleting_one_app_never_removes_the_only_copy_of_another() {
    for case in ["unreadable", "not moved", "move failed"] {
        let bench = Bench::of(Node::new(), |bench| {
            bench.page = bench.publish("bills", Some("data"));
            bench.move_all();
        });
        let other = bench.publish("other", Some("data"));
        bench.set_head(&files(&[
            ("apps/bills/data/a", SECRET),
            ("apps/other/data/o", b"other"),
            ("notes.md", b"notes"),
        ]));
        match case {
            "unreadable" => {
                bench.move_all();
                damage(&bench, &other);
            }
            "not moved" => {}
            _ => bench.store.note_move(&other, true),
        }
        let old = bench.list(&files(&[
            ("apps/bills/data/a", SECRET),
            ("apps/other/data/o", b"other"),
            ("notes.md", b"old notes"),
        ]));
        bench.delete(&bench.page, RemovalKind::App);
        bench.days(60);
        assert!(!bench.has_list(&old), "{case}");
        assert!(!bench.has_piece(SECRET), "{case}");
        assert!(bench.has_piece(b"other"), "{case}");
        let lists = vam_storage::lists_of(&bench.layout, SPACE).unwrap();
        let other_only = lists.iter().any(|(_, list)| {
            let paths = list.files.iter().map(|f| f.path.as_str());
            paths.eq(["workspace/apps/other/data/o"])
        });
        assert!(other_only, "{case}");
        assert_eq!(bench.marks(), 0, "{case}");
    }
}

// ---- Thinning ----

#[tokio::test(flavor = "multi_thread")]
async fn a_press_during_thinning_waits_and_is_saved() {
    let bench = Arc::new(Bench::new());
    let turn = bench.queues.call_turn(SPACE).await.unwrap();
    let pass = {
        let bench = Arc::clone(&bench);
        tokio::task::spawn_blocking(move || bench.pass())
    };
    // The pass waits for the press that runs, which saves meanwhile.
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert!(!pass.is_finished());
    bench.add_version(&bench.page, &files(&[("a", b"2")]));
    drop(turn);
    let next = bench.queues.call_turn(SPACE).await.unwrap();
    bench.add_version(&bench.page, &files(&[("a", b"3")]));
    drop(next);
    pass.await.unwrap();
    assert_eq!(bench.versions(&bench.page).len(), 3);
}

#[tokio::test(flavor = "multi_thread")]
async fn an_app_in_use_all_day_is_still_thinned() {
    let bench = Bench::of(Node::new(), |bench| {
        bench.queues = SpaceQueues::new(4, Duration::from_millis(50));
        bench.page = bench.publish("bills", Some("data"));
        bench.move_all();
    });
    let in_use = |cleaned: &Cleaned| cleaned.in_use.contains(SPACE);
    let turn = bench.queues.call_turn(SPACE).await.unwrap();
    let pass = tokio::task::block_in_place(|| bench.pass());
    assert!(in_use(&pass));
    assert_eq!(bench.count("SELECT COUNT(*) FROM cleanup_passes"), 0);
    drop(turn);
    // An hour later there is a gap between two presses.
    let retry = bench.cleaner(&|_| {});
    let retry = tokio::task::block_in_place(|| retry.retry(&pass.in_use).unwrap());
    assert!(!in_use(&retry));
    assert_eq!(bench.count("SELECT COUNT(*) FROM cleanup_passes"), 1);
}

#[test]
fn the_limit_setting_and_its_default() {
    let default = DEFAULT_MAX_BYTES;
    for (setting, bytes, refused) in [
        (None, default, false),
        (Some("67108864"), 67_108_864, false),
        (Some(" 5000000000 "), 5_000_000_000, false),
        (Some("67108863"), default, true),
        (Some("2GB"), default, true),
        (Some("1.5"), default, true),
        (Some("-1"), default, true),
        (Some(""), default, true),
    ] {
        assert_eq!(max_bytes_of(setting), (bytes, refused), "{setting:?}");
    }
}

/// `mb` megabytes that no compression or sharing makes smaller.
fn noise(seed: u64, mb: usize) -> Files {
    let mut x = seed * 2 + 1;
    let bytes: Vec<u8> = (0..mb << 20)
        .map(|_| {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            (x >> 24) as u8
        })
        .collect();
    files(&[("big", &bytes)])
}

#[test]
fn over_the_limit_the_oldest_go_the_same_hour() {
    let mut bench = Bench::new();
    for n in 1..=9 {
        bench.add_version(&bench.page, &noise(n, 1));
    }
    bench.max_bytes = 100 << 20;
    let mut tried = HashMap::new();
    let trim = |bench: &Bench, tried: &mut _| bench.cleaner(&|_| {}).trim_big(tried).unwrap();
    assert_eq!(trim(&bench, &mut tried), 0);
    bench.max_bytes = 9 << 20;
    assert_eq!(trim(&bench, &mut tried), 4);
    let size = std::fs::metadata(bench.history_path(&bench.page)).unwrap();
    assert!(size.len() <= (9 << 20) / 10 * 8);
    let numbers: Vec<u64> = bench.versions(&bench.page).iter().map(|v| v.0).collect();
    assert_eq!(numbers, [10, 9, 8, 7, 6, 5]);
}

#[test]
fn a_big_newest_version_doesnt_cost_more_than_the_limit_asks() {
    let mut bench = Bench::new();
    for n in 1..=4 {
        bench.add_version(&bench.page, &noise(n, 1));
    }
    bench.add_version(&bench.page, &noise(9, 9));
    // 80% can't be reached with the newest two, and the limit can.
    bench.max_bytes = 13 << 20;
    bench
        .cleaner(&|_| {})
        .trim_big(&mut HashMap::new())
        .unwrap();
    let numbers: Vec<u64> = bench.versions(&bench.page).iter().map(|v| v.0).collect();
    assert_eq!(numbers, [6, 5, 4]);
}

#[test]
fn one_huge_bad_save_never_removes_the_version_before_it() {
    let mut bench = Bench::new();
    bench.add_version(&bench.page, &files(&[("a", b"good")]));
    bench.add_version(&bench.page, &noise(1, 5));
    bench.max_bytes = 1 << 20;
    let mut tried = HashMap::new();
    assert_eq!(bench.cleaner(&|_| {}).trim_big(&mut tried).unwrap(), 1);
    let numbers: Vec<u64> = bench.versions(&bench.page).iter().map(|v| v.0).collect();
    assert_eq!(numbers, [3, 2]);
    // It is not tried again in vain.
    let asked = tried.clone();
    assert_eq!(bench.cleaner(&|_| {}).trim_big(&mut tried).unwrap(), 0);
    assert_eq!(tried, asked);
}

#[test]
fn trimming_by_size_never_removes_by_age() {
    let bench = Bench::new();
    for n in 0..5 {
        bench.add_version(&bench.page, &files(&[("a", &[n])]));
    }
    bench.clocks.go(400 * DAY_MS);
    bench
        .cleaner(&|_| {})
        .trim_big(&mut HashMap::new())
        .unwrap();
    assert_eq!(bench.versions(&bench.page).len(), 6);
}

// ---- Waiting ----

#[test]
fn thirty_days_are_counted_from_the_first_sight_for_every_kind() {
    let bench = Bench::new();
    // Everything was there long before the clean-up: its own date makes nothing due.
    let disk = bench.disk_copy("snap-1");
    let kept = bench.kept_folder("s-1");
    let aside = bench
        .layout
        .data_sets_dir()
        .join(format!("{}.aside-1", bench.page));
    std::fs::copy(bench.history_path(&bench.page), &aside).unwrap();
    let old = std::time::SystemTime::UNIX_EPOCH;
    for path in [&disk, &aside] {
        let file = std::fs::File::options().write(true).open(path).unwrap();
        file.set_modified(old).unwrap();
    }
    let there = || {
        [
            bench.has_list(&bench.old_list),
            disk.exists(),
            kept.exists(),
            aside.exists(),
        ]
    };
    bench.days(29);
    assert_eq!(there(), [true; 4]);
    bench.clocks.go(DAY_MS - 1);
    bench.pass();
    assert_eq!(there(), [true; 4]);
    bench.clocks.go(1);
    bench.pass();
    assert_eq!(there(), [false; 4]);
}

#[test]
fn a_date_jump_makes_nothing_due() {
    let bench = Bench::new();
    let kept = bench.kept_folder("s-1");
    let disk = bench.disk_copy("snap-1");
    bench.pass();
    bench.clocks.set_date(4000 * DAY_MS);
    for _ in 0..29 {
        bench.clocks.go(DAY_MS);
        bench.pass();
    }
    assert!(bench.has_list(&bench.old_list) && kept.exists() && disk.exists());
}

// ---- Old copies ----

#[test]
fn copies_from_before_the_move_go_after_thirty_days() {
    let bench = Bench::new();
    let plain = bench.list(&files(&[("notes.md", b"older notes")]));
    bench.days(29);
    assert!(bench.has_list(&bench.old_list) && bench.has_piece(SECRET));
    bench.clocks.go(DAY_MS);
    bench.pass();
    assert!(!bench.has_list(&bench.old_list) && bench.has_piece(SECRET));
    bench.clocks.go(DAY_MS);
    bench.pass();
    assert!(!bench.has_piece(SECRET));
    // The rest is as it was: a list with no app data is not looked at.
    assert!(bench.has_list(&plain) && bench.has_piece(b"notes"));
    let data = bench.newest(&bench.page);
    assert_eq!(data, [("a".to_string(), SECRET.to_vec())]);
    assert_eq!(bench.head(), ["apps/bills/page.json", "notes.md"]);
}

#[test]
fn a_mark_makes_old_copies_due_at_once() {
    let bench = Bench::new();
    let (old, new) = (bench.image(SPACE, "0123"), bench.head_hash().unwrap());
    let current = bench.image(SPACE, &new);
    let disk = bench.disk_copy("snap-1");
    bench.delete(&bench.page, RemovalKind::Data);
    bench.pass();
    assert!(!bench.has_list(&bench.old_list));
    assert!(!old.exists() && !current.exists() && !disk.exists());
    assert!(disk.with_file_name("meta.json").exists());
    bench.clocks.go(DAY_MS);
    bench.pass();
    assert!(!bench.has_piece(SECRET));
    assert_eq!(bench.marks(), 0);
}

#[test]
fn a_list_under_an_older_folder_name_is_found() {
    let bench = Bench::new();
    let renamed = bench.publish("bills", Some("store"));
    assert_eq!(renamed, bench.page);
    bench.move_all();
    assert_eq!(bench.row(&bench.page).unwrap().folder, "apps/bills/store");
    bench.pass();
    // Now the version that named the old folder goes as well: the list stays noted.
    bench.sql("DELETE FROM page_versions WHERE version = 1");
    bench.days(31);
    assert!(!bench.has_list(&bench.old_list));
}

#[test]
fn an_app_published_at_a_deleted_apps_folder_keeps_its_copies() {
    let bench = Bench::new();
    bench.delete(&bench.page, RemovalKind::App);
    let new = bench.publish("bills", Some("data"));
    assert_ne!(new, bench.page);
    bench.move_all();
    bench.add_version(&new, &files(&[("a", b"new")]));
    bench.days(29);
    assert!(bench.has_list(&bench.old_list));
    bench.days(2);
    assert!(!bench.has_list(&bench.old_list));
}

#[test]
fn one_bad_block_in_the_newest_version_keeps_the_old_copies() {
    let bench = Bench::new();
    let block = [b"IBAN".as_slice(), &[7; 5000]].concat();
    bench.add_version(&bench.page, &files(&[("a", &block)]));
    bench.days(20);
    damage_a_block(&bench, &bench.page, &[7; 400]);
    bench.days(60);
    assert!(bench.has_list(&bench.old_list) && bench.has_piece(SECRET));
    assert_eq!(bench.row(&bench.page).unwrap().state, State::Unreadable);
}

#[test]
fn an_app_that_never_had_a_file_keeps_what_a_list_has() {
    let bench = Bench::new();
    bench.delete(&bench.page, RemovalKind::Data);
    bench.sql("DELETE FROM data_removals");
    bench.days(60);
    assert!(bench.has_list(&bench.old_list));
}

#[test]
fn every_kind_of_list_in_use_stays() {
    type Case = (&'static str, fn(&Bench) -> String);
    let cases: [Case; 6] = [
        ("a live, paused or parked run", |bench| {
            bench.add_run(S, RUN);
            let conn = bench.store.pages_conn().unwrap();
            conn.execute("UPDATE runs SET state = 'QUEUED'", [])
                .unwrap();
            conn.execute(
                "INSERT INTO turn_commits (run_id, round, log_seq, log_digest, manifest_hash,
                    state, created_at) VALUES (?1, 1, 1, '', ?2, 'complete', 1)",
                params![RUN, bench.old_list],
            )
            .unwrap();
            "UPDATE runs SET state = 'SUCCEEDED'".into()
        }),
        ("the base of a background job", |bench| {
            job(bench, "review", &bench.old_list, "");
            "DELETE FROM background_jobs".into()
        }),
        ("a list of a send back", |bench| {
            let lists = serde_json::json!({ "rebuilding": { "to": bench.old_list } });
            job(bench, "running", "", &lists.to_string());
            "DELETE FROM background_jobs".into()
        }),
        ("a session's file", |bench| {
            bench.add_session(S, None);
            bench.sql("UPDATE sessions SET workspace_id = 'elsewhere'");
            let dir = bench.layout.session_dir(S);
            std::fs::create_dir_all(&dir).unwrap();
            let state = serde_json::json!({
                "dirs": ["apps/bills/data"],
                "checkpoint": {
                    "manifest_hash": bench.old_list, "taken_at_ms": 1, "turn_round": 0
                },
            });
            std::fs::write(dir.join("app-data.json"), state.to_string()).unwrap();
            "DELETE FROM sessions".into()
        }),
        ("a sleeping machine", |bench| {
            bench
                .store
                .pages_conn()
                .unwrap()
                .execute(
                    "INSERT INTO run_suspend (run_id, state, golden_key, workspace_head, vm_size,
                        dir, expires_at, created_at, workspace_id)
                     VALUES ('r', 'SUSPENDED', '', ?1, '', '', 0, 0, 'elsewhere')",
                    [&bench.old_list],
                )
                .unwrap();
            "DELETE FROM run_suspend".into()
        }),
        ("HEAD", |bench| {
            bench
                .manifests()
                .write_head(SPACE, &bench.old_list)
                .unwrap();
            String::new()
        }),
    ];
    for (what, use_it) in cases {
        let bench = Bench::new();
        let end = use_it(&bench);
        bench.days(40);
        assert!(bench.has_list(&bench.old_list), "{what}");
        if end.is_empty() {
            continue;
        }
        bench.sql(&end);
        bench.days(1);
        assert!(!bench.has_list(&bench.old_list), "{what}");
    }
    // A published page's list, also of an older version.
    let bench = Bench::new();
    bench.publish("bills", Some("data"));
    let pages = || {
        let lists = vam_storage::lists_of(&bench.layout, SPACE).unwrap();
        lists.iter().filter(|(n, _)| n.starts_with("page-")).count()
    };
    let before = pages();
    bench.days(40);
    assert!(before > 0 && pages() == before);
}

const COPY: &str = "sp_copy";

fn job(bench: &Bench, state: &str, base: &str, changed: &str) {
    let conn = bench.store.pages_conn().unwrap();
    conn.execute(
        "INSERT INTO background_jobs (job_id, owner_user_id, agent_urn, main_space_id,
            main_thread_id, parent_run_id, copy_space_id, copy_thread_id, run_id, title,
            base_manifest, state, changed_files, created_at)
         VALUES ('j', 'alice', '', ?1, '', '', ?2, '', 'run-j', '', ?3, ?4, ?5, 1)",
        params![SPACE, COPY, base, state, changed],
    )
    .unwrap();
}

#[test]
fn head_that_changes_during_the_pass_is_kept() {
    let bench = Bench::new();
    bench.days(29);
    bench.clocks.go(2 * DAY_MS);
    // The last moment before the workspace is held: HEAD becomes the old list again.
    let watch = |step: Step| {
        if step == Step::Thinned {
            bench
                .manifests()
                .write_head(SPACE, &bench.old_list)
                .unwrap();
        }
    };
    bench.cleaner(&watch).pass().unwrap();
    assert!(bench.has_list(&bench.old_list));
}

/// Records a snapshot row of the workspace that names a list.
fn snapshot_row(bench: &Bench, list: &str) {
    crate::manager::record_workspace_snapshot(&bench.store, S, SPACE, "snap-1", list, None, None)
        .unwrap();
}

#[test]
fn a_lost_head_is_restored_after_a_clean_up() {
    let bench = Bench::new();
    snapshot_row(&bench, &bench.old_list);
    let head = bench.head();
    bench.days(31);
    assert!(!bench.has_list(&bench.old_list));
    std::fs::remove_file(bench.layout.head_path(SPACE)).unwrap();
    let newest = bench.store.find_latest_snapshot_for_workspace(SPACE);
    let newest = newest.unwrap().unwrap().drive9_manifest_hash;
    bench.manifests().write_head(SPACE, &newest).unwrap();
    assert_eq!(bench.head(), head);
}

#[test]
fn a_workspace_without_a_good_head_is_left_alone() {
    for case in ["missing", "empty", "unknown list", "damaged list"] {
        let bench = Bench::new();
        let image = bench.image(SPACE, "0123");
        let head = bench.layout.head_path(SPACE);
        match case {
            "missing" => std::fs::remove_file(&head).unwrap(),
            "empty" => std::fs::write(&head, b"").unwrap(),
            "unknown list" => std::fs::write(&head, "ab".repeat(32)).unwrap(),
            _ => {
                let list = bench.head_hash().unwrap();
                std::fs::write(bench.layout.manifest_path(SPACE, &list), b"{").unwrap();
            }
        }
        bench.days(60);
        assert!(bench.has_list(&bench.old_list) && image.exists(), "{case}");
    }
}

#[test]
fn new_lists_are_on_disk_before_old_ones_go() {
    let bench = Bench::new();
    bench.publish("other", Some("data"));
    let both = files(&[
        ("apps/bills/data/a", SECRET),
        ("apps/other/data/o", b"other"),
    ]);
    let old = bench.list(&both);
    snapshot_row(&bench, &old);
    bench.delete(&bench.page, RemovalKind::Data);
    let steps = RefCell::new(Vec::new());
    let watch = |step: Step| {
        let lists_there = [&bench.old_list, &old].map(|list| bench.has_list(list));
        match step {
            Step::Noted | Step::Replaced | Step::HeadOnDisk | Step::SnapshotPointed => {
                assert_eq!(lists_there, [true, true], "{step:?}");
                let noted = bench.count(&format!(
                    "SELECT COUNT(*) FROM cleanup_items WHERE kind = 'piece' AND name = '{}'",
                    vam_storage::sha256_hex(SECRET)
                ));
                assert_eq!(noted, 1, "{step:?}");
            }
            _ => {}
        }
        steps.borrow_mut().push(step);
    };
    bench.cleaner(&watch).pass().unwrap();
    let steps = steps.into_inner();
    let from = steps.iter().position(|s| *s == Step::Noted).unwrap();
    assert_eq!(
        steps[from..from + 6],
        [
            Step::Noted,
            Step::Replaced,
            Step::HeadOnDisk,
            Step::SnapshotPointed,
            Step::ListRemoved,
            Step::ListRemoved
        ]
    );
}

#[test]
fn old_disk_images_go_and_the_next_start_works() {
    let bench = Bench::new();
    let old = bench.image(SPACE, "0123");
    let current = bench.image(SPACE, &bench.head_hash().unwrap());
    let earlier_name = current.with_file_name(format!("{}_none.ext4", bench.head_hash().unwrap()));
    std::fs::write(&earlier_name, SECRET).unwrap();
    bench.pass();
    assert!(!old.exists() && !earlier_name.exists() && current.exists());
    bench.start(S, None);
    assert_eq!(bench.read(S, "apps/bills/data/a").unwrap(), SECRET);
}

#[test]
fn a_restore_works_after_its_disk_copy_went() {
    let bench = Bench::new();
    let disk = bench.disk_copy("snap-1");
    bench.days(29);
    assert!(disk.exists());
    bench.days(2);
    assert!(!disk.exists());
    // All a restore takes from the folder.
    let meta = std::fs::read_to_string(disk.with_file_name("meta.json")).unwrap();
    assert!(meta.contains(SPACE));
}

#[test]
fn saved_work_of_failed_runs_goes_after_thirty_days() {
    let bench = Bench::new();
    let kept = bench.kept_folder(S);
    bench.sql(&format!(
        "INSERT INTO workspace_kept (session_id, workspace_id, kept_id, error, created_at)
         VALUES ('{S}', 'any-workspace', '{S}', 'e', 1)"
    ));
    bench.days(29);
    assert!(kept.exists());
    bench.days(2);
    assert!(!kept.exists());
    let state = "SELECT COUNT(*) FROM workspace_kept WHERE state = 'removed'";
    assert_eq!(bench.count(state), 1);
}

#[test]
fn saved_work_stays_while_an_app_is_not_saved() {
    for state in ["not_saved", "unreadable"] {
        let bench = Bench::new();
        bench.add_session(S, None);
        bench.close(S);
        let kept = bench.kept_folder(&format!("{S}-2"));
        // Data entered after a delete can be in the folder too.
        bench.delete(&bench.page, RemovalKind::Data);
        bench.sql(&format!("UPDATE data_sets SET state = '{state}'"));
        bench.days(60);
        assert!(kept.exists(), "{state}");
        bench.sql("UPDATE data_sets SET state = 'safe'");
        bench.days(1);
        assert!(!kept.exists(), "{state}");
    }
}

#[test]
fn the_folder_of_an_ended_session_goes_after_thirty_days() {
    let bench = Bench::new();
    bench.add_session(S, None);
    let dir = bench.layout.session_dir(S);
    std::fs::create_dir_all(dir.join("materialized")).unwrap();
    bench.days(40);
    assert!(dir.exists(), "the session is live");
    bench.close(S);
    bench.sql("UPDATE data_sets SET state = 'not_saved'");
    bench.days(40);
    assert!(dir.exists(), "it may hold the only copy");
    bench.sql("UPDATE data_sets SET state = 'safe'");
    bench.days(1);
    assert!(!dir.exists());
}

#[test]
fn a_kept_folder_without_a_row_or_workspace_is_handled() {
    let bench = Bench::new();
    let kept = bench.kept_folder("nobody-knows");
    // Any app's data could be in there.
    bench.sql("UPDATE data_sets SET state = 'not_saved'");
    bench.days(40);
    assert!(kept.exists());
    bench.sql("UPDATE data_sets SET state = 'safe'");
    bench.days(1);
    assert!(!kept.exists());
}

#[test]
fn a_set_aside_history_goes_after_thirty_days() {
    for good in [true, false] {
        let bench = Bench::new();
        let aside = bench
            .layout
            .data_sets_dir()
            .join(format!("{}.aside-1", bench.page));
        std::fs::write(&aside, SECRET).unwrap();
        bench.days(29);
        assert!(aside.exists());
        if !good {
            damage(&bench, &bench.page);
        }
        bench.days(5);
        assert_eq!(aside.exists(), !good);
    }
}

// ---- Pieces ----

#[test]
fn pieces_are_noted_and_on_disk_before_the_list_goes() {
    let bench = Bench::new();
    bench.days(29);
    bench.clocks.go(2 * DAY_MS);
    let noted = RefCell::new(0);
    let watch = |step: Step| {
        if step == Step::ListRemoved {
            // Another reader sees them already.
            let path = bench.root.path().join("vam.db");
            let other = Connection::open(path).unwrap();
            let sql = "SELECT COUNT(*) FROM cleanup_items WHERE kind = 'piece' AND name = ?1";
            let name = vam_storage::sha256_hex(SECRET);
            *noted.borrow_mut() = other.query_row(sql, [name], |r| r.get(0)).unwrap();
        }
    };
    bench.cleaner(&watch).pass().unwrap();
    assert_eq!(*noted.borrow(), 1);
}

#[test]
fn a_piece_nobody_noted_is_never_looked_at() {
    let bench = Bench::new();
    let chunks = ChunkStore::new(bench.layout.clone());
    chunks.put_chunk(b"evidence of a run").unwrap();
    bench.delete(&bench.page, RemovalKind::App);
    bench.days(60);
    assert!(!bench.has_piece(SECRET) && bench.has_piece(b"evidence of a run"));
}

#[test]
fn a_piece_goes_in_the_second_pass() {
    let bench = Bench::new();
    bench.delete(&bench.page, RemovalKind::Data);
    bench.pass();
    assert!(!bench.has_list(&bench.old_list) && bench.has_piece(SECRET));
    bench.clocks.go(DAY_MS - 1);
    bench.pass();
    assert!(bench.has_piece(SECRET));
    bench.clocks.go(1);
    bench.pass();
    assert!(!bench.has_piece(SECRET));
}

#[test]
fn a_piece_used_again_between_the_passes_stays() {
    let bench = Bench::new();
    bench.delete(&bench.page, RemovalKind::Data);
    bench.pass();
    // Someone writes the same bytes into an ordinary file.
    std::thread::sleep(Duration::from_millis(20));
    let list = bench.list(&files(&[("copy.txt", SECRET)]));
    bench.days(5);
    assert!(bench.has_piece(SECRET));
    // The list goes: two passes from the first one that finds the piece unused.
    std::fs::remove_file(bench.layout.manifest_path(SPACE, &list)).unwrap();
    bench.pass();
    assert!(bench.has_piece(SECRET));
    // Stored again without a list yet, as a save that is under way does.
    std::thread::sleep(Duration::from_millis(20));
    ChunkStore::new(bench.layout.clone())
        .put_chunk(SECRET)
        .unwrap();
    bench.clocks.go(DAY_MS);
    bench.pass();
    assert!(bench.has_piece(SECRET));
    bench.clocks.go(DAY_MS);
    bench.pass();
    assert!(!bench.has_piece(SECRET));
}

#[test]
fn the_cache_folder_of_earlier_versions_goes() {
    let bench = Bench::new();
    let earlier = bench.layout.cache_dir().join("files");
    std::fs::create_dir_all(&earlier).unwrap();
    std::fs::write(earlier.join("a"), SECRET).unwrap();
    bench.pass();
    assert!(!earlier.exists());
}

fn cached_file(bench: &Bench, bytes: &[u8]) -> PathBuf {
    let name = vam_storage::sha256_hex(vam_storage::sha256_hex(bytes).as_bytes());
    let path = bench.layout.cached_files_dir().join(name);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(&path, bytes).unwrap();
    path
}

#[test]
fn a_cached_file_goes_when_a_record_keeps_its_piece() {
    let bench = Bench::new();
    let (cached, notes) = (cached_file(&bench, SECRET), cached_file(&bench, b"notes"));
    let payload = format!("{{\"output\":\"{}\"}}", vam_storage::sha256_hex(SECRET));
    bench
        .store
        .append_outbox_event(RUN, "vam.v1.tool.completed", &payload)
        .unwrap();
    bench.delete(&bench.page, RemovalKind::Data);
    bench.days(3);
    assert!(!cached.exists() && bench.has_piece(SECRET));
    assert!(notes.exists());
}

#[test]
fn evidence_of_a_run_is_kept() {
    let digest = vam_storage::sha256_hex(SECRET);
    let named = format!("{{\"arguments_digest\":\"sha256:{digest}\"}}");
    let sealed = {
        use base64::Engine;
        let inside = format!("{{\"trajectory_digest\":\"{digest}\"}}");
        let claims = base64::engine::general_purpose::STANDARD.encode(inside);
        format!("{{\"claims\":\"{claims}\",\"signature\":\"x\"}}")
    };
    for (kind, event, payload) in [
        ("arguments", "vam.v1.tool.invoked", &named),
        ("output", "vam.v1.tool.completed", &named),
        ("answers", "vam.v1.model.completed", &named),
        ("replay", "vam.v1.run.attested", &sealed),
        ("receipt", "", &named),
        ("telemetry file", "", &named),
        ("sealed telemetry file", "", &sealed),
    ] {
        let bench = Bench::new();
        match kind {
            "receipt" => {
                let conn = bench.store.pages_conn().unwrap();
                conn.execute(
                    "INSERT INTO run_receipts VALUES (?1, 1, ?2, '', '', 1)",
                    params![RUN, payload],
                )
                .unwrap();
            }
            "telemetry file" | "sealed telemetry file" => {
                let dir = bench.places.spool.join("tenant/audit");
                std::fs::create_dir_all(&dir).unwrap();
                std::fs::write(dir.join("1.jsonl"), format!("{{}}\n{payload}\n")).unwrap();
            }
            _ => bench
                .store
                .append_outbox_event(RUN, event, payload)
                .unwrap(),
        }
        bench.delete(&bench.page, RemovalKind::Data);
        bench.days(5);
        assert!(bench.has_piece(SECRET), "{kind}");
        assert!(!bench.has_list(&bench.old_list), "{kind}");
        // The mark does not wait for what a record keeps.
        assert_eq!(bench.marks(), 0, "{kind}");
    }
}

#[test]
fn one_unreadable_list_stops_the_removal_of_pieces() {
    for case in ["list", "record"] {
        let bench = Bench::new();
        let blocked = match case {
            "list" => {
                let dir = bench.layout.manifests_dir("alice--elsewhere");
                std::fs::create_dir_all(&dir).unwrap();
                std::fs::write(dir.join("broken"), b"{").unwrap();
                dir.join("broken")
            }
            _ => {
                let link = bench.places.spool.join("1.jsonl");
                std::fs::create_dir_all(&link).unwrap();
                std::fs::set_permissions(&link, std::fs::Permissions::from_mode(0o000)).unwrap();
                link
            }
        };
        // Rights don't stop root, who runs these tests in a container.
        let is_blocked = case == "list" || std::fs::read_dir(&blocked).is_err();
        bench.delete(&bench.page, RemovalKind::Data);
        bench.days(5);
        if is_blocked {
            assert!(bench.has_piece(SECRET), "{case}");
            let told = bench.told(crate::events::TYPE_WORKSPACE_APP_DATA_CLEANED);
            let why = format!("{case}_unreadable");
            assert_eq!(told.last().unwrap()["kept"][&why], 1, "{case}");
            assert_eq!(bench.marks(), 1, "{case}");
        }
        std::fs::set_permissions(&blocked, std::fs::Permissions::from_mode(0o700)).unwrap();
    }
}

// ---- Marks ----

#[test]
fn a_mark_stays_until_the_last_piece_is_gone() {
    let bench = Bench::new();
    bench.delete(&bench.page, RemovalKind::App);
    bench.pass();
    assert_eq!(bench.marks(), 1);
    let folders = bench.store.marked_folders(SPACE).unwrap();
    assert_eq!(folders, ["apps/bills/data"]);
    bench.clocks.go(DAY_MS);
    bench.pass();
    assert_eq!(bench.marks(), 0);
    assert_eq!(
        bench.count("SELECT COUNT(*) FROM cleanup_items WHERE mark_id <> 0"),
        0
    );
}

#[test]
fn a_mark_stays_while_a_background_copy_holds_the_folder() {
    let bench = Bench::new();
    let head = bench.list_in(COPY, &files(&[("apps/bills/data/a", SECRET)]));
    bench.manifests().write_head(COPY, &head).unwrap();
    let old = bench.list_in(COPY, &files(&[("apps/bills/data/a", b"older")]));
    job(&bench, "review", &head, "");
    bench.delete(&bench.page, RemovalKind::Data);
    bench.days(10);
    assert_eq!(bench.marks(), 1);
    // Its other lists went, and the copy itself is not touched.
    assert!(!bench.layout.manifest_path(COPY, &old).exists());
    assert!(bench.layout.manifest_path(COPY, &head).exists() && bench.has_piece(SECRET));
    bench.sql("DELETE FROM background_jobs");
    crate::app_retention::remove_space_tree_in(&bench.store, &bench.layout, COPY);
    bench.days(2);
    assert_eq!(bench.marks(), 0);
    assert!(!bench.has_piece(SECRET));
}

#[test]
fn a_mark_goes_when_the_folder_was_published_again() {
    let bench = Bench::new();
    bench.delete(&bench.page, RemovalKind::App);
    let new = bench.publish("bills", Some("data"));
    bench.move_all();
    bench.add_version(&new, &files(&[("a", b"new")]));
    bench.days(2);
    assert_eq!(bench.marks(), 0);
    assert!(bench.has_list(&bench.old_list));
    bench.days(31);
    assert!(!bench.has_list(&bench.old_list) && !bench.has_piece(SECRET));
}

#[test]
fn a_mark_goes_when_other_files_share_its_pieces() {
    let bench = Bench::new();
    bench.list(&files(&[("copy.txt", SECRET)]));
    bench.delete(&bench.page, RemovalKind::Data);
    bench.days(2);
    assert_eq!(bench.marks(), 0);
    assert!(bench.has_piece(SECRET));
}

/// Deletes the workspace with everything in it.
fn delete_workspace(bench: &Bench) {
    let alice = Asker {
        user_id: "alice".into(),
        as_admin: false,
    };
    let (store, layout) = (&bench.node.lab.store, &bench.node.lab.layout);
    let remover = crate::app_retention::removing::Remover::new(store, layout);
    remover.delete(SPACE, "alice", &alice, "").unwrap();
}

#[test]
fn a_deleted_workspace_is_cleaned_until_nothing_is_left() {
    // Without an app, only the workspace's own mark tells of it.
    for with_app in [true, false] {
        let bench = Bench::new();
        if !with_app {
            bench.delete(&bench.page, RemovalKind::App);
            bench.sql("DELETE FROM data_removals");
        }
        bench.sql(&format!(
            "INSERT INTO spaces (space_id, owner_user_id, agent_urn, label, created_via, created_at,
                last_active_at) VALUES ('{SPACE}', 'alice', '', 's', 'api', 1, 1)"
        ));
        let disk = bench.disk_copy("snap-1");
        delete_workspace(&bench);
        assert!(bench.marks() > 0);
        bench.pass();
        assert!(!disk.exists(), "{with_app}");
        bench.days(3);
        assert_eq!(bench.marks(), 0, "{with_app}");
        assert!(!bench.has_piece(SECRET), "{with_app}");
        let waiting = "SELECT COUNT(*) FROM cleanup_items WHERE kind = 'list'";
        assert_eq!(bench.count(waiting), 0, "{with_app}");
    }
}

#[test]
fn a_mark_stays_while_head_is_bad_and_a_copy_holds_the_folder() {
    let bench = Bench::new();
    let head = bench.list_in(COPY, &files(&[("apps/bills/data/a", SECRET)]));
    bench.manifests().write_head(COPY, &head).unwrap();
    job(&bench, "review", &head, "");
    bench.delete(&bench.page, RemovalKind::Data);
    std::fs::remove_file(bench.layout.manifest_path(SPACE, &bench.old_list)).unwrap();
    bench.sql("DELETE FROM cleanup_items");
    std::fs::write(bench.layout.head_path(SPACE), "").unwrap();
    bench.days(3);
    assert_eq!(bench.marks(), 1);
}

#[test]
fn saved_work_stays_while_a_delete_is_not_finished() {
    let bench = Bench::new();
    bench.add_session(S, None);
    bench.close(S);
    let kept = bench.kept_folder(S);
    bench.delete(&bench.page, RemovalKind::Data);
    bench.sql("UPDATE data_removals SET state = 'started'");
    bench.days(40);
    assert!(kept.exists());
    bench.sql("UPDATE data_removals SET state = 'done'");
    bench.days(1);
    assert!(!kept.exists());
}

#[test]
fn a_record_behind_a_linked_folder_is_found() {
    let mut bench = Bench::new();
    let link = bench.places.spool.with_file_name("linked");
    std::os::unix::fs::symlink(&bench.places.spool, &link).unwrap();
    let name = vam_storage::sha256_hex(SECRET);
    std::fs::write(bench.places.spool.join("events"), format!("{name}\n")).unwrap();
    bench.places.spool = link;
    bench.delete(&bench.page, RemovalKind::Data);
    bench.days(5);
    assert!(bench.has_piece(SECRET));
}

// ---- after a move (team-apps TA-R7, TA-R8) ----

#[derive(Clone)]
struct NoMachines;

impl crate::page_data::turn::EndAppSession for NoMachines {
    async fn end(&self, session: String, _space: String) -> Result<(), OrchestratorError> {
        panic!("no machine to end: {session}");
    }
}

/// Shares the app of the bench, which moves it into its own place.
pub(crate) fn share(bench: &Bench) -> String {
    bench.sql(&format!(
        "INSERT INTO spaces (space_id, owner_user_id, label, is_default, created_via,
             created_at, last_active_at)
         VALUES ('{SPACE}', 'alice', 'Money', 0, 'api', 1, 1)"
    ));
    let changes = crate::page_data::turn::Changes {
        store: bench.node.store.clone(),
        layout: bench.layout.clone(),
        queues: Box::leak(Box::new(SpaceQueues::default())),
        machines: NoMachines,
    };
    let page = bench
        .store
        .get_page_any_owner(&bench.page)
        .unwrap()
        .unwrap();
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let shared = changes.share(
        page,
        crate::page_share::Audience::without_levels("org", &[]),
    );
    runtime.block_on(shared).unwrap();
    let page = bench
        .store
        .get_page_any_owner(&bench.page)
        .unwrap()
        .unwrap();
    assert_ne!(page.space_id, SPACE);
    page.space_id
}

#[test]
fn a_days_pass_takes_the_lists_that_a_moved_app_left_and_nothing_of_its_place() {
    let bench = Bench::new();
    let versions = bench.store.list_page_versions(&bench.page).unwrap();
    let name = crate::page_publish::manifest_file_name(&versions[0].manifest_hash);
    let place = share(&bench);
    let in_place = bench.layout.manifest_path(&place, &name);
    assert!(bench.has_list(&name) && in_place.exists());
    // Not while somebody is in the old workspace.
    let turn = bench.queues.try_idle_turn(SPACE).unwrap();
    bench.pass();
    assert!(bench.has_list(&name));
    drop(turn);
    bench.days(40);
    assert!(!bench.has_list(&name));
    assert!(in_place.exists());
    assert!(bench.layout.workspace_dir(&place).exists());
    assert_eq!(
        bench.newest(&bench.page),
        [("a".to_string(), SECRET.to_vec())]
    );
}

#[test]
fn the_turn_that_a_pass_waits_for_is_that_of_where_the_app_is() {
    let bench = Bench::new();
    let place = share(&bench);
    let cleaner = bench.cleaner(&|_| {});
    // The pass read the workspace before the move.
    let turn = cleaner.wait_for_turn_of(&bench.page, SPACE).unwrap();
    assert!(bench.queues.try_idle_turn(&place).is_none());
    assert!(bench.queues.try_idle_turn(SPACE).is_some());
    drop(turn);
}
