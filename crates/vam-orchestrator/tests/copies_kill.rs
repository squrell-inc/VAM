//! Kills a real process while it sends copies of app data, and checks that the storage always
//! holds whole copies (DS-R623 in `spec/features/data-sets/6-copies-elsewhere.md`).
//!
//! The pretend storage lives in this process, so it survives the kills. A child is this test
//! binary again: it runs rounds on a node on disk and is killed with SIGKILL, after a random wait
//! or by itself right after a named step. Between the kills people save, delete data and apps,
//! versions are thinned out, days pass and the operator makes a new key. After each kill every
//! list on the storage is opened with the recovery key alone, every version it names is rebuilt,
//! and no app that nobody deleted may have lost its copy or gone back in it.
//!
//! This does not prove anything about a power cut: after a kill, the operating system still writes
//! what it holds. Set `VAM_KILL_SEED` to repeat a run with the same choices, and `VAM_KILL_ROUNDS`
//! for another number of random kills.

use std::collections::{BTreeMap, BTreeSet};
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use vam_e2e::copies_read;
use vam_e2e::object_storage::ObjectStorage;
use vam_orchestrator::copies::round::{Ended, Sender};
use vam_orchestrator::copies::Step;
use vam_orchestrator::data_sets::moving::Mover;
use vam_orchestrator::data_sets::removals::{Asker, RemovalKind};
use vam_orchestrator::data_sets::{histories, HISTORY_WAIT};
use vam_orchestrator::node_copies::{self, Change, CopiesSettings, StorageSettings};
use vam_orchestrator::page_data::Changer;
use vam_orchestrator::pages::NewVersion;
use vam_orchestrator::secrets::{SecretKind, SecretsVault};
use vam_orchestrator::workflow::SqliteWorkflowStore;
use vam_storage::copy_format::RecoveryKey;
use vam_storage::{
    Cause, ChunkStore, DataInput, DataLimits, Drive9Layout, ManifestFile, ManifestManager,
    MerkleManifest, VersionFacts,
};

const SPACE: &str = "alice--ws";
const MODE: &str = "VAM_KILL_MODE";
const ROOT: &str = "VAM_KILL_ROOT";
const RANDOM_KILLS: u64 = 200;
const THREADS: u64 = 4;
/// Rounds of one child. After the last nothing waits, whatever happened before.
const ROUNDS: usize = 4;
const HOUR: i64 = 60 * 60 * 1000;
const DAY: i64 = 24 * HOUR;
/// In every text of an app, so that a file that isn't locked is noticed.
const MARK: &str = "TEXT-OF-AN-APP";
/// The bucket and the folder of the copies in it.
const FOLDER: &str = "acme-vam/vam";

fn now_ms() -> i64 {
    let since = SystemTime::now().duration_since(UNIX_EPOCH).unwrap();
    since.as_millis() as i64
}

fn layout(root: &Path) -> Drive9Layout {
    Drive9Layout::new(root.join("drive9"))
}

fn open(root: &Path) -> Arc<SqliteWorkflowStore> {
    let store = Arc::new(SqliteWorkflowStore::open(root.join("vam.db")).unwrap());
    store.set_audit_ledger(Arc::new(vam_telemetry::PartitionedAuditLedger::new()));
    store
}

fn sql(root: &Path) -> rusqlite::Connection {
    rusqlite::Connection::open(root.join("vam.db")).unwrap()
}

/// Repeatable choices.
struct Dice(u64);

impl Dice {
    fn below(&mut self, most: u64) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 >> 8) % most
    }
}

// ---- the process that is killed ----------------------------------------------------------------

fn say(line: &str) {
    let mut out = std::io::stdout().lock();
    writeln!(out, "@{line}").unwrap();
    out.flush().unwrap();
}

/// Not a test of its own: what the killed process runs. Without its settings it does nothing.
#[test]
fn killed_child() {
    let Ok(mode) = std::env::var(MODE) else {
        return;
    };
    let root = PathBuf::from(std::env::var(ROOT).unwrap());
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let store = open(&root);
    let mut sender = Sender::new(store.clone(), SecretsVault::for_tests(store), layout(&root));
    // The disk of a test machine may be nearly full.
    sender.keep_free = 0;
    sender.watch = Arc::new(move |step| {
        let name = format!("{step:?}");
        say(&name);
        if mode == name {
            // SAFETY: a signal to this process itself.
            unsafe { libc::kill(libc::getpid(), libc::SIGKILL) };
        }
    });
    say("ready");
    for _ in 0..ROUNDS {
        let ended = sender.round(runtime.handle());
        if !matches!(ended, Ended::Done) {
            say(&format!("a round ended {ended:?}"));
        }
    }
    say("done");
}

/// Runs a child, kills it `after` it was ready, and answers the lines it said.
fn child(root: &Path, mode: &str, after: Option<Duration>) -> Vec<String> {
    let mut child = Command::new(std::env::current_exe().unwrap())
        .args(["killed_child", "--exact", "--nocapture", "--test-threads=1"])
        .env(MODE, mode)
        .env(ROOT, root)
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    // The test runner's own output can stand before a line.
    let mut lines = BufReader::new(child.stdout.take().unwrap())
        .lines()
        .filter_map(|line| Some(line.unwrap().split_once('@')?.1.to_string()));
    let mut said: Vec<String> = lines.by_ref().take(1).collect();
    if let Some(after) = after {
        std::thread::sleep(after);
        let _ = child.kill();
    }
    said.extend(lines);
    child.wait().unwrap();
    said
}

// ---- a node, and what its people know --------------------------------------------------------------

#[derive(Default)]
struct App {
    name: String,
    /// The highest version that was seen on the storage since the data was last deleted.
    seen: u64,
    /// The highest version when the data was last deleted. A copy up to there may go.
    deleted: u64,
}

struct Node {
    root: PathBuf,
    storage: ObjectStorage,
    /// The newest one last.
    keys: Vec<RecoveryKey>,
    live: BTreeMap<String, App>,
    /// Every text that any version ever had, by page and version.
    texts: BTreeMap<(String, u64), String>,
    /// The time that versions are saved at. It moves with the days that pass.
    clock: i64,
    named: u64,
    dice: Dice,
}

impl Node {
    fn new(root: PathBuf, seed: u64) -> Self {
        std::fs::create_dir_all(&root).unwrap();
        drop(open(&root));
        sql(&root)
            .execute_batch(&format!(
                "INSERT INTO spaces (space_id, owner_user_id, agent_urn, label, created_via,
                    created_at, last_active_at)
                 VALUES ('{SPACE}', 'alice', 'urn:vam:agent:test', 'Work', 'api', 1, 1);
                 INSERT INTO users (user_id, username, tenant_id, created_at, namespace,
                    password_hash, password_updated_at)
                 VALUES ('alice', 'alice', 'alice', 1, 'ns-alice', 'scrambled', 1);"
            ))
            .unwrap();
        let mut node = Self {
            root,
            storage: ObjectStorage::start().unwrap(),
            keys: Vec::new(),
            live: BTreeMap::new(),
            texts: BTreeMap::new(),
            clock: now_ms(),
            named: 0,
            dice: Dice(seed | 1),
        };
        let store = open(&node.root);
        let there = ["127.0.0.1".to_string()];
        SecretsVault::for_tests(store)
            .put_copies_secret("copies/p", "password", SecretKind::Egress, &there, None)
            .unwrap();
        node.new_key();
        for _ in 0..3 {
            node.publish();
        }
        node
    }

    /// Stores a new key and turns the copies over to it, as `vam node copies new-key` does.
    fn new_key(&mut self) {
        let key = RecoveryKey::generate();
        let (public, store) = (key.lock_key(), open(&self.root));
        let vault = SecretsVault::for_tests(store.clone());
        let code = format!("{public}:{}", key.check_code().to_hex());
        vault
            .put_copies_secret(
                &public.check_code_name(),
                &code,
                SecretKind::Egress,
                &[],
                None,
            )
            .unwrap();
        let updated: Option<i64> = sql(&self.root)
            .query_row(
                "SELECT max(updated_at) FROM node_copies_settings",
                [],
                |r| r.get(0),
            )
            .unwrap();
        let based_on = updated.map(|at| {
            let at = chrono::DateTime::from_timestamp(at, 0).unwrap();
            at.to_rfc3339_opts(chrono::SecondsFormat::Secs, true)
        });
        let (bucket, folder) = FOLDER.split_once('/').unwrap();
        let change = Change {
            settings: CopiesSettings {
                enabled: true,
                storage: Some(StorageSettings {
                    endpoint: format!("https://127.0.0.1:{}", self.storage.port),
                    region: "auto".into(),
                    bucket: bucket.into(),
                    folder: folder.into(),
                    access_key_id: "AK123".into(),
                    secret_key_ref: "copies/p".into(),
                }),
                recipient: Some(public.to_string()),
            },
            based_on,
            start_over: false,
            forget_older: Vec::new(),
        };
        let runtime = tokio::runtime::Runtime::new().unwrap();
        runtime
            .block_on(node_copies::change(&store, &vault, &change, "operator"))
            .unwrap();
        self.keys.push(key);
    }

    /// A text that no other version has.
    fn text(&mut self) -> String {
        self.named += 1;
        format!("{MARK}-{}-{:x}.", self.named, self.dice.below(u64::MAX))
    }

    fn publish(&mut self) {
        let text = self.text();
        let name = format!("app{}", self.named);
        let (store, layout) = (open(&self.root), layout(&self.root));
        let page = br#"{"v":1,"format":"blocks/1","page":"page.blocks","dataFolder":"data"}"#;
        let files = [("page.json".to_string(), page.to_vec())];
        let stored =
            vam_orchestrator::page_publish::store_files(&layout, SPACE, &files, 1).unwrap();
        let path = format!("apps/{name}/page.json");
        let published = store.publish_page_version(&NewVersion {
            owner_user_id: "alice",
            space_id: SPACE,
            path: &path,
            kind: "app",
            title: &name,
            size: None,
            refresh_note: None,
            agent_urn: "urn:vam:agent:test",
            agent_version: "1.0.0",
            thread_id: "",
            manifest_hash: &stored.manifest_hash,
            source_manifest: None,
            run_id: "",
            call_id: "",
            bytes_total: stored.bytes_total,
            asset_count: stored.asset_count,
            clean_report: "[]",
            published_by: None,
            made_from: None,
        });
        let page = published.unwrap().page_id;
        let chunks = ChunkStore::new(layout.clone());
        let mut list = MerkleManifest::new(SPACE.to_string(), None);
        list.files.push(ManifestFile {
            path: format!("workspace/apps/{name}/data/a"),
            size_bytes: text.len() as u64,
            mode_permissions: 0o100_644,
            chunks: vec![chunks.put_chunk(text.as_bytes()).unwrap()],
        });
        let lists = ManifestManager::new(layout.clone(), chunks);
        let head = lists.commit_manifest(&list).unwrap();
        lists.write_head(SPACE, &head).unwrap();
        let moved = Mover::new(&store, &layout).move_space(SPACE).unwrap();
        assert!(moved.apps.iter().all(|app| app.result.is_ok()));
        self.live.insert(
            page.clone(),
            App {
                name,
                ..App::default()
            },
        );
        self.note(&page, text);
    }

    /// Writes down the text of the newest version.
    fn note(&mut self, page: &str, text: String) {
        let mut history = histories(&layout(&self.root))
            .open(page, HISTORY_WAIT)
            .unwrap();
        let newest = history.versions().unwrap()[0].number;
        let before = self.texts.insert((page.to_string(), newest), text);
        assert!(before.is_none(), "a version number was used twice");
    }

    fn any_app(&mut self) -> String {
        let at = self.dice.below(self.live.len() as u64) as usize;
        self.live.keys().nth(at).unwrap().clone()
    }

    fn save(&mut self, page: &str) {
        let text = self.text();
        self.clock += HOUR;
        let folder = tempfile::tempdir().unwrap();
        std::fs::create_dir(folder.path().join("d")).unwrap();
        std::fs::write(folder.path().join("d/a"), &text).unwrap();
        // Something that takes a moment to lock and send.
        let size = self.dice.below(400_000);
        let big: Vec<u8> = (0..size / 8)
            .flat_map(|_| self.dice.below(u64::MAX).to_le_bytes())
            .collect();
        std::fs::write(folder.path().join("d/big"), big).unwrap();
        let facts = VersionFacts {
            at_ms: self.clock,
            cause: Cause::Press,
            who: "alice".into(),
            press: None,
            app_version: None,
        };
        let input = DataInput::Folder {
            workspace: folder.path(),
            folder: "d",
        };
        let limits = DataLimits {
            max_bytes: u64::MAX,
            max_entries: u64::MAX,
        };
        let layout = layout(&self.root);
        let mut history = histories(&layout).open(page, HISTORY_WAIT).unwrap();
        history.save(&input, &limits, &facts).unwrap();
        drop(history);
        self.note(page, text);
    }

    fn thin(&self, page: &str) {
        let layout = layout(&self.root);
        let mut history = histories(&layout).open(page, HISTORY_WAIT).unwrap();
        history.thin(self.clock + 90 * DAY, 1 << 40).unwrap();
    }

    fn delete(&mut self, page: &str, kind: RemovalKind) {
        let alice = Asker {
            user_id: "alice".into(),
            as_admin: false,
        };
        let (store, layout) = (open(&self.root), layout(&self.root));
        let changer = Changer::new(&store, &layout);
        let before = histories(&layout)
            .open(page, HISTORY_WAIT)
            .unwrap()
            .versions()
            .unwrap();
        changer.delete(page, kind, &alice).unwrap();
        match kind {
            RemovalKind::App => drop(self.live.remove(page)),
            RemovalKind::Data => {
                let app = self.live.get_mut(page).unwrap();
                (app.seen, app.deleted) = (0, before[0].number);
            }
        }
    }

    /// All that VAM and the storage keep gets a day older.
    fn a_day_passes(&mut self) {
        self.clock += DAY;
        for name in self.storage.objects().keys() {
            self.storage.change(name, |object| object.modified -= DAY);
        }
        let conn = sql(&self.root);
        conn.execute_batch(&format!(
            "UPDATE data_copies SET last_full_at = last_full_at - {DAY},
                last_ok_at = last_ok_at - {DAY}, last_try_at = last_try_at - {DAY},
                first_failed_at = first_failed_at - {DAY}, taken_off_at = taken_off_at - {DAY};
             UPDATE data_copy_sets SET created_at = created_at - {DAY},
                state_at = state_at - {DAY}, looked_at = looked_at - {DAY};"
        ))
        .unwrap();
        for table in ["data_copies", "data_copy_sets"] {
            let mut stmt = conn
                .prepare(&format!("SELECT rowid, intended FROM {table}"))
                .unwrap();
            let rows = stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?)));
            let rows: Vec<(i64, String)> = rows.unwrap().map(Result::unwrap).collect();
            for (id, intended) in rows {
                let mut writes: serde_json::Value = serde_json::from_str(&intended).unwrap();
                for write in writes.as_array_mut().unwrap() {
                    let at = &mut write["written"]["supersededAt"];
                    if let Some(was) = at.as_i64() {
                        *at = (was - DAY).into();
                    }
                }
                let sql = format!("UPDATE {table} SET intended = ?1 WHERE rowid = ?2");
                conn.execute(&sql, rusqlite::params![writes.to_string(), id])
                    .unwrap();
            }
        }
    }

    /// Something that happens on a node between two kills.
    fn something_happens(&mut self) {
        let page = self.any_app();
        match self.dice.below(100) {
            0..50 => self.save(&page),
            50..62 if self.live.len() < 5 => self.publish(),
            62..72 => self.delete(&page, RemovalKind::Data),
            72..80 if self.live.len() > 1 => self.delete(&page, RemovalKind::App),
            80..90 => self.thin(&page),
            90..100 => self.a_day_passes(),
            _ => self.save(&page),
        }
    }

    // ---- what is on the storage ----

    /// Every list opens, every version it names is what the app had, and no app that nobody
    /// deleted lost its copy or went back in it.
    fn look(&mut self, what: &str) {
        let objects = self.storage.objects();
        let mut highest: BTreeMap<String, u64> = BTreeMap::new();
        for set in copies_read::sets(&objects, FOLDER) {
            let opened: Vec<_> = self
                .keys
                .iter()
                .map(|key| copies_read::open_set(&objects, FOLDER, &set, key))
                .collect();
            let Some(opened) = opened.iter().find_map(|set| set.as_ref().ok()) else {
                let why: Vec<_> = opened.iter().map(|o| o.as_ref().err()).collect();
                panic!("{what}: the set {set} doesn't open: {why:?}");
            };
            for (page, app) in &opened.apps {
                assert!(!app.versions.is_empty(), "{what}: {page} has no version");
                for (n, files) in &app.versions {
                    let text = files.get("a").map(|a| String::from_utf8_lossy(a));
                    let was = self.texts.get(&(page.clone(), *n));
                    // The version that a delete of the data leaves is empty.
                    assert_eq!(
                        text.as_deref(),
                        was.map(String::as_str),
                        "{what}: {page} {n}"
                    );
                }
                let to = highest.entry(page.clone()).or_default();
                *to = (*to).max(app.list.history.to);
            }
        }
        for (page, app) in &mut self.live {
            let now = highest.get(page).copied().unwrap_or(0);
            assert!(
                now >= app.seen,
                "{what}: the copy of {} went from {} to {now}",
                app.name,
                app.seen
            );
            if now > app.deleted {
                app.seen = now;
            }
        }
        self.nothing_unlocked_on_disk(what);
    }

    /// What waits to be sent is locked (DS-R611).
    fn nothing_unlocked_on_disk(&self, what: &str) {
        let work = layout(&self.root).data_sets_dir().join("copies-work");
        for file in std::fs::read_dir(work).into_iter().flatten() {
            let path = file.unwrap().path();
            let bytes = std::fs::read(&path).unwrap();
            assert!(
                bytes.is_empty()
                    || b"age-encryption.org/".starts_with(&bytes[..bytes.len().min(19)]),
                "{what}: {path:?} isn't locked"
            );
        }
    }

    /// Lets the node work in peace, and checks that all is copied and all that is deleted is gone.
    fn finish(&mut self, what: &str) {
        for _ in 0..3 {
            let said = child(&self.root, "peace", None);
            assert_eq!(said.last().map(String::as_str), Some("done"), "{what}");
            let bad: Vec<_> = said.iter().filter(|s| s.contains("ended")).collect();
            assert!(bad.is_empty(), "{what}: {bad:?}");
            self.look(what);
            self.a_day_passes();
        }
        let objects = self.storage.objects();
        let sets = copies_read::sets(&objects, FOLDER);
        assert_eq!(sets.len(), 1, "{what}: an old set is still there");
        let key = self.keys.last().unwrap();
        let opened = copies_read::open_set(&objects, FOLDER, &sets[0], key).expect(what);
        let copied: BTreeSet<&String> = opened.apps.keys().collect();
        assert_eq!(copied, self.live.keys().collect(), "{what}");

        let mut there: BTreeSet<&str> = BTreeSet::new();
        for page in self.live.keys() {
            let layout = layout(&self.root);
            let mut history = histories(&layout).open(page, HISTORY_WAIT).unwrap();
            let kept: Vec<u64> = history
                .versions()
                .unwrap()
                .iter()
                .map(|v| v.number)
                .collect();
            let copy: Vec<u64> = opened.apps[page].versions.keys().copied().collect();
            assert_eq!(copy.iter().max(), kept.iter().max(), "{what}: {page}");
            for n in kept {
                there.extend(self.texts.get(&(page.clone(), n)).map(String::as_str));
            }
        }
        let mut found: BTreeMap<String, String> = BTreeMap::new();
        for key in &self.keys {
            for (name, bytes) in copies_read::unlocked(&objects, key) {
                let text = String::from_utf8_lossy(&bytes);
                for part in text.split(MARK).skip(1) {
                    let end = part.find('.').expect("a text is cut off");
                    found.insert(format!("{MARK}{}", &part[..=end]), name.clone());
                }
            }
        }
        // Which app and version each one was, and whether today's list still names its file.
        let left: Vec<_> = found
            .iter()
            .filter(|(text, _)| !there.contains(text.as_str()))
            .map(|(text, file)| {
                let was = self
                    .texts
                    .iter()
                    .find(|(_, t)| *t == text)
                    .map(|(at, _)| at);
                let lists = opened.apps.values().map(|app| &app.list);
                let named = lists
                    .flat_map(|list| list.piece_names())
                    .any(|n| file.ends_with(n));
                (was, file, named)
            })
            .collect();
        assert!(left.is_empty(), "{what}: deleted texts are left: {left:#?}");
        assert!(there.iter().all(|t| found.contains_key(*t)), "{what}");
    }
}

// ---- the kills ---------------------------------------------------------------------------------

fn number(name: &str) -> Option<u64> {
    std::env::var(name).ok().map(|s| s.parse().unwrap())
}

/// Kills a child right after `step`, on a node where every kind of work waits.
fn kill_at(step: Step, root: PathBuf, seed: u64) {
    let mode = format!("{step:?}");
    let what = format!("seed {seed}, killed at {mode}");
    let mut node = Node::new(root, seed);
    let mut hit = false;
    let mut kill = |node: &mut Node| {
        if !hit {
            let said = child(&node.root, &mode, None);
            hit = said.last() == Some(&mode);
        }
        node.look(&what);
    };
    kill(&mut node);
    child(&node.root, "peace", None);
    let pages: Vec<String> = node.live.keys().cloned().collect();
    // Pieces that nothing names any more, a folder that goes, and one that comes.
    for _ in 0..3 {
        node.save(&pages[0]);
    }
    child(&node.root, "peace", None);
    node.thin(&pages[0]);
    node.a_day_passes();
    node.delete(&pages[1], RemovalKind::App);
    node.delete(&pages[2], RemovalKind::Data);
    node.publish();
    kill(&mut node);
    node.new_key();
    node.save(&pages[0]);
    kill(&mut node);
    assert!(hit, "{what}: the step was never hit");
    node.finish(&what);
}

#[test]
fn a_killed_sender_leaves_whole_copies() {
    let seed = number("VAM_KILL_SEED").unwrap_or(now_ms() as u64 | 1);
    println!("VAM_KILL_SEED={seed}");
    let dir = tempfile::tempdir().unwrap();
    let wanted = number("VAM_KILL_ROUNDS").unwrap_or(RANDOM_KILLS);
    let steps = Mutex::new(Step::ALL.iter().enumerate());
    // The last step each killed child had done.
    let last: Mutex<BTreeMap<String, usize>> = Mutex::default();
    std::thread::scope(|s| {
        for thread in 0..THREADS {
            let (steps, last, dir) = (&steps, &last, dir.path());
            s.spawn(move || {
                loop {
                    let next = steps.lock().unwrap().next();
                    let Some((n, step)) = next else { break };
                    let root = dir.join(format!("step-{n}"));
                    kill_at(*step, root.clone(), seed.wrapping_add(n as u64 * 7919));
                    std::fs::remove_dir_all(root).unwrap();
                }
                let share = (wanted + thread) / THREADS;
                let seed_here = seed.wrapping_mul(thread + 3);
                let mut node = Node::new(dir.join(format!("random-{thread}")), seed_here);
                // How long the rounds of a child take when it isn't killed, learned on the way.
                let mut whole = Duration::from_millis(300);
                let (mut killed, mut tries) = (0, 0);
                while killed < share {
                    tries += 1;
                    assert!(tries < 10 * share + 20, "the children are never hit");
                    if killed == share / 2 && node.keys.len() == 1 {
                        node.new_key();
                    }
                    for _ in 0..=node.dice.below(3) {
                        node.something_happens();
                    }
                    let after = node.dice.below(whole.as_micros() as u64);
                    let after = Duration::from_micros(after);
                    let started = Instant::now();
                    let said = child(&node.root, "random", Some(after));
                    let at = said.last().cloned().unwrap_or_default();
                    if at == "done" {
                        whole = (whole * 3 + started.elapsed()) / 4;
                    } else {
                        killed += 1;
                        *last.lock().unwrap().entry(at.clone()).or_default() += 1;
                        // Work that is killed again and again is never done, so the next one
                        // may take longer.
                        whole = whole * 21 / 20;
                    }
                    node.look(&format!(
                        "seed {seed}, thread {thread}, kill {killed}, {after:?}, killed at {at}"
                    ));
                    if killed % 20 == 19 {
                        child(&node.root, "peace", None);
                        node.look(&format!(
                            "seed {seed}, thread {thread}, after {killed} kills"
                        ));
                    }
                }
                node.finish(&format!("seed {seed}, thread {thread}, at the end"));
            });
        }
    });
    println!("last step before the kill: {:?}", last.lock().unwrap());
}
