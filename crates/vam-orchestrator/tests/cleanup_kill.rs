//! Kills a real process during the daily clean-up of app data and checks that nothing is lost and
//! that the next passes finish the work (DS-R409 in `spec/features/data-sets/4-cleanup.md`).
//!
//! Each round copies a prepared node on which one pass has something of every kind to remove,
//! starts this test binary again as a child that runs that pass on it, and kills it with SIGKILL:
//! after a random wait, or by itself right after a named step. The test then reads everything
//! that must stay, runs the passes of the next days, and looks for every byte that must be gone.
//!
//! This does not prove anything about a power cut: after a kill, the operating system still writes
//! what it holds. Set `VAM_KILL_SEED` to repeat a run with the same waits, and `VAM_KILL_ROUNDS`
//! for another number of random kills.

use std::collections::BTreeMap;
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use vam_orchestrator::app_queue::SpaceQueues;
use vam_orchestrator::cleanup::clock::{Clocks, Reading, DAY_MS};
use vam_orchestrator::cleanup::{Cleaned, Cleaner, Places, Step};
use vam_orchestrator::data_sets::moving::Mover;
use vam_orchestrator::data_sets::removals::{Asker, RemovalKind};
use vam_orchestrator::data_sets::{histories, State, HISTORY_WAIT};
use vam_orchestrator::page_data::Changer;
use vam_orchestrator::pages::NewVersion;
use vam_orchestrator::workflow::SqliteWorkflowStore;
use vam_storage::{
    lists_of, sha256_hex, Cause, ChunkStore, DataInput, DataLimits, Drive9Layout, ManifestFile,
    ManifestManager, MerkleManifest, VersionFacts,
};

/// A workspace with a good app, a damaged one and one that was deleted.
const SPACE: &str = "alice--ws";
/// A workspace with one app and nothing deleted.
const QUIET: &str = "alice--quiet";
/// A workspace whose deleted app the killed pass is done with.
const EARLY: &str = "alice--early";
const MODE: &str = "VAM_KILL_MODE";
const ROOT: &str = "VAM_KILL_ROOT";
const FIRST_DAY: &str = "VAM_KILL_FIRST_DAY";
const RANDOM_KILLS: u64 = 100;
const THREADS: usize = 4;

/// Only in the deleted app's data.
const DELETED: &str = "DELETED-MARK";
/// Only in copies from before the move that the history doesn't need.
const OLD: &str = "OLD-COPY-MARK";
/// The only good copy of the damaged app's data.
const ONLY_COPY: &str = "ONLY-COPY-MARK";
/// A piece of the deleted app that a run's record names.
const EVIDENCE: &str = "EVIDENCE-MARK";
const NEWEST: &str = "NEWEST-MARK";
/// The day of the pass that is killed.
const DAY: i64 = 32;

fn layout(root: &Path) -> Drive9Layout {
    Drive9Layout::new(root.join("drive9"))
}

fn open(root: &Path) -> Arc<SqliteWorkflowStore> {
    Arc::new(SqliteWorkflowStore::open(root.join("vam.db")).unwrap())
}

/// The start of day 0. It is today: the move of the apps' data saves its version with the real
/// date, and the passes compare it with theirs. A child gets the day of the test that starts it.
fn first_day_ms() -> i64 {
    static FIRST: OnceLock<i64> = OnceLock::new();
    *FIRST.get_or_init(|| {
        if let Ok(given) = std::env::var(FIRST_DAY) {
            return given.parse().unwrap();
        }
        let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap();
        now.as_millis() as i64 / DAY_MS * DAY_MS
    })
}

/// The computer's clocks on a day after the node was made.
struct OnDay(i64);

impl Clocks for OnDay {
    fn read(&self) -> Option<Reading> {
        Some(Reading {
            boot_id: "boot".into(),
            running_ms: 1000 + self.0 * DAY_MS,
            date_ms: first_day_ms() + self.0 * DAY_MS,
        })
    }
}

fn pass(root: &Path, day: i64, watch: &dyn Fn(Step)) -> Cleaned {
    let (store, layout) = (open(root), layout(root));
    let places = Places {
        spool: root.join("spool"),
        snapshots: root.join("snapshots"),
    };
    Cleaner {
        store: &store,
        layout: &layout,
        queues: &SpaceQueues::default(),
        places: &places,
        max_bytes: 1 << 40,
        counted: store.count_time(&OnDay(day)).unwrap().unwrap(),
        date_ms: OnDay(day).read().unwrap().date_ms,
        watch,
    }
    .pass()
    .unwrap()
}

fn publish(store: &SqliteWorkflowStore, layout: &Drive9Layout, space: &str, app: &str) -> String {
    let page = r#"{"v":1,"format":"blocks/1","page":"page.blocks","dataFolder":"data"}"#;
    let pinned = [("page.json".to_string(), page.as_bytes().to_vec())];
    let stored = vam_orchestrator::page_publish::store_files(layout, space, &pinned, 1).unwrap();
    let path = format!("apps/{app}/page.json");
    store
        .publish_page_version(&NewVersion {
            owner_user_id: "alice",
            space_id: space,
            path: &path,
            kind: "app",
            title: app,
            size: None,
            refresh_note: None,
            agent_urn: "",
            agent_version: "",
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
        })
        .unwrap()
        .page_id
}

fn manifests(layout: &Drive9Layout) -> ManifestManager {
    ManifestManager::new(layout.clone(), ChunkStore::new(layout.clone()))
}

/// Writes a saved file list and answers its name.
fn list(layout: &Drive9Layout, space: &str, files: &[(&str, &str)]) -> String {
    let chunks = ChunkStore::new(layout.clone());
    let mut list = MerkleManifest::new(space.to_string(), None);
    for (path, text) in files {
        list.files.push(ManifestFile {
            path: format!("workspace/{path}"),
            size_bytes: text.len() as u64,
            mode_permissions: 0o100_644,
            chunks: vec![chunks.put_chunk(text.as_bytes()).unwrap()],
        });
    }
    manifests(layout).commit_manifest(&list).unwrap()
}

fn save(layout: &Drive9Layout, id: &str, text: &str, day: i64) {
    let ws = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(ws.path().join("d")).unwrap();
    std::fs::write(ws.path().join("d/a"), text).unwrap();
    let facts = VersionFacts {
        at_ms: OnDay(day).read().unwrap().date_ms,
        cause: Cause::Press,
        who: "alice".into(),
        press: None,
        app_version: None,
    };
    let input = DataInput::Folder {
        workspace: ws.path(),
        folder: "d",
    };
    let limits = DataLimits {
        max_bytes: u64::MAX,
        max_entries: u64::MAX,
    };
    let mut history = histories(layout).open(id, HISTORY_WAIT).unwrap();
    history.save(&input, &limits, &facts).unwrap();
}

struct Pages {
    good: String,
    damaged: String,
    quiet: String,
}

fn write(path: &Path, text: &str) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, text).unwrap();
}

/// The name in `cache/files_v2/` of a file with one piece.
fn cached(layout: &Drive9Layout, text: &str) -> PathBuf {
    let name = sha256_hex(sha256_hex(text.as_bytes()).as_bytes());
    layout.cached_files_dir().join(name)
}

/// A node on which the pass of day [`DAY`] has something of every kind to remove.
fn node(root: &Path) -> Pages {
    std::fs::create_dir_all(root.join("spool")).unwrap();
    let (layout, store) = (layout(root), open(root));
    let deleted = publish(&store, &layout, SPACE, "gone");
    let good = publish(&store, &layout, SPACE, "good");
    let damaged = publish(&store, &layout, SPACE, "damaged");
    let head = list(
        &layout,
        SPACE,
        &[
            ("apps/gone/data/a", DELETED),
            ("apps/gone/data/e", EVIDENCE),
            ("apps/good/data/a", OLD),
            ("apps/damaged/data/a", ONLY_COPY),
            ("notes.md", "notes"),
        ],
    );
    manifests(&layout).write_head(SPACE, &head).unwrap();
    let quiet = publish(&store, &layout, QUIET, "quiet");
    let head = list(
        &layout,
        QUIET,
        &[("apps/quiet/data/a", OLD), ("notes.md", "notes")],
    );
    manifests(&layout).write_head(QUIET, &head).unwrap();
    let early = publish(&store, &layout, EARLY, "early");
    let early_text = format!("{DELETED} early");
    let head = [
        ("apps/early/data/a", early_text.as_str()),
        ("notes.md", "notes"),
    ];
    let head = list(&layout, EARLY, &head);
    manifests(&layout).write_head(EARLY, &head).unwrap();
    for space in [SPACE, QUIET, EARLY] {
        let moved = Mover::new(&store, &layout).move_space(space).unwrap();
        assert!(moved.apps.iter().all(|app| app.result.is_ok()));
    }
    vam_orchestrator::manager::record_workspace_snapshot(
        &store, "s", QUIET, "snap", &head, None, None,
    )
    .unwrap();
    let digest = sha256_hex(EVIDENCE.as_bytes());
    let payload = format!("{{\"arguments_digest\":\"sha256:{digest}\"}}");
    store
        .append_outbox_event("run", "vam.v1.tool.invoked", &payload)
        .unwrap();

    rusqlite::Connection::open(root.join("vam.db"))
        .unwrap()
        .execute(
            "INSERT INTO workspace_kept (session_id, workspace_id, kept_id, error, created_at)
             VALUES ('s-1', ?1, 's-1', 'e', 1)",
            [QUIET],
        )
        .unwrap();
    pass(root, 0, &|_| {});
    for hour in [2, 3] {
        save(&layout, &good, &format!("{hour}"), hour / 24);
    }
    pass(root, 1, &|_| {});
    // These wait 30 days from the pass of day 2.
    write(&layout.kept_session_dir("s-1").join("work"), OLD);
    write(&layout.data_sets_dir().join(format!("{good}.aside-1")), OLD);
    let snapshot = root.join("snapshots/snap");
    write(
        &snapshot.join("meta.json"),
        &serde_json::json!({ "workspace_id": QUIET }).to_string(),
    );
    write(&snapshot.join("disk.ext4"), OLD);
    pass(root, 2, &|_| {});
    let mut bytes = std::fs::read(layout.data_set_path(&damaged)).unwrap();
    bytes[..64].fill(0);
    std::fs::write(layout.data_set_path(&damaged), bytes).unwrap();

    // The mark's own lists go now, and its pieces are found unused for the first time.
    let alice = Asker {
        user_id: "alice".into(),
        as_admin: false,
    };
    let changer = Changer::new(&store, &layout);
    for page in [&deleted, &early] {
        changer.delete(page, RemovalKind::App, &alice).unwrap();
    }
    pass(root, DAY - 1, &|_| {});

    // What the pass of the day itself finds.
    save(&layout, &good, NEWEST, DAY);
    let more = format!("{DELETED} in another list");
    let rest = &[
        ("apps/gone/data/a", more.as_str()),
        ("apps/damaged/data/a", ONLY_COPY),
        ("apps/good/data/a", OLD),
    ];
    list(&layout, SPACE, rest);
    write(&cached(&layout, &more), &more);
    write(&layout.template_path(SPACE, "0123", "none"), DELETED);
    write(&layout.template_path(QUIET, "0123", "none"), OLD);
    Pages {
        good,
        damaged,
        quiet,
    }
}

fn copy_tree(from: &Path, to: &Path) {
    let done = Command::new("cp").arg("-a").args([from, to]).status();
    assert!(done.unwrap().success());
}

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
    say("ready");
    pass(&root, DAY, &|step: Step| {
        say(&format!("{step:?}"));
        if mode == format!("{step:?}") {
            // SAFETY: a signal to this process itself.
            unsafe { libc::kill(libc::getpid(), libc::SIGKILL) };
        }
    });
    say("done");
}

/// Runs a child, kills it `after` it was ready, and answers the lines it said.
fn run(root: &Path, mode: &str, after: Option<Duration>) -> Vec<String> {
    let mut child = Command::new(std::env::current_exe().unwrap())
        .args(["killed_child", "--exact", "--nocapture", "--test-threads=1"])
        .env(MODE, mode)
        .env(ROOT, root)
        .env(FIRST_DAY, first_day_ms().to_string())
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

/// The files of the node, the database aside, that hold `text`.
fn found(root: &Path, text: &str) -> Vec<PathBuf> {
    fn walk(dir: &Path, files: &mut Vec<PathBuf>) {
        for entry in std::fs::read_dir(dir).into_iter().flatten() {
            let path = entry.unwrap().path();
            match path.is_dir() {
                true => walk(&path, files),
                false => files.push(path),
            }
        }
    }
    let mut files = Vec::new();
    for part in ["drive9", "snapshots"] {
        walk(&root.join(part), &mut files);
    }
    files.retain(|path| {
        let bytes = std::fs::read(path).unwrap();
        bytes.windows(text.len()).any(|w| w == text.as_bytes())
    });
    files
}

/// Everything that must stay opens: each HEAD, each page, each version, each saved list, the only
/// good copy of the damaged app, and the record of a run.
fn nothing_is_lost(root: &Path, pages: &Pages, what: &str) {
    let (store, layout) = (open(root), layout(root));
    let chunks = ChunkStore::new(layout.clone());
    for space in [SPACE, QUIET, EARLY] {
        let head = manifests(&layout).read_head(space).unwrap().expect(what);
        let head = manifests(&layout).get_manifest(space, &head).expect(what);
        let paths: Vec<_> = head.files.iter().map(|f| f.path.as_str()).collect();
        assert_eq!(paths, ["workspace/notes.md"], "{what}");
        for (name, list) in lists_of(&layout, space).expect(what) {
            for piece in list.files.iter().flat_map(|f| &f.chunks) {
                assert!(chunks.get_chunk(piece).is_ok(), "{what}: {name}");
            }
        }
        for page in store.apps_in_space(space).unwrap() {
            let list = manifests(&layout)
                .get_manifest(space, &format!("page-{}", page.manifest_hash))
                .is_ok()
                || vam_orchestrator::page_publish::read_app_file(
                    &layout,
                    space,
                    &page.manifest_hash,
                    "page.json",
                )
                .is_ok_and(|file| file.is_some());
            assert!(list, "{what}");
        }
        let newest = store.find_latest_snapshot_for_workspace(space).unwrap();
        if let Some(newest) = newest {
            let list = newest.drive9_manifest_hash;
            assert!(
                manifests(&layout).get_manifest(space, &list).is_ok(),
                "{what}"
            );
        }
    }
    for (page, text) in [(&pages.good, NEWEST), (&pages.quiet, OLD)] {
        let mut history = histories(&layout).open(page, HISTORY_WAIT).unwrap();
        let versions = history.versions().unwrap();
        for version in &versions {
            assert!(history.files(version.number).is_ok(), "{what}");
        }
        let newest = history.read_file(versions[0].number, "a", 1 << 20).unwrap();
        assert_eq!(newest.unwrap(), text.as_bytes(), "{what}");
    }
    let only = sha256_hex(ONLY_COPY.as_bytes());
    let holds = |list: &MerkleManifest| list.files.iter().any(|f| f.chunks.contains(&only));
    let lists = lists_of(&layout, SPACE).unwrap();
    assert!(lists.iter().any(|(_, list)| holds(list)), "{what}");
    assert!(chunks.get_chunk(&only).is_ok(), "{what}");
    assert!(
        chunks.get_chunk(&sha256_hex(EVIDENCE.as_bytes())).is_ok(),
        "{what}"
    );
    assert!(layout.data_set_path(&pages.damaged).exists(), "{what}");
}

/// What the next vamd finds, and what it has after the passes of the next days.
fn check(root: &Path, pages: &Pages, what: &str) {
    nothing_is_lost(root, pages, what);
    for day in DAY..DAY + 4 {
        pass(root, day, &|_| {});
    }
    nothing_is_lost(root, pages, what);
    assert_eq!(found(root, DELETED), Vec::<PathBuf>::new(), "{what}");
    // Only the history of the quiet app has its data now.
    let layout = layout(root);
    let history = layout.data_set_path(&pages.quiet);
    assert_eq!(found(root, OLD), [history], "{what}");
    let store = open(root);
    for space in [SPACE, EARLY] {
        assert!(store.removals_in_space(space).unwrap().is_empty(), "{what}");
    }
    let damaged = store.data_set_of_page(&pages.damaged).unwrap().unwrap();
    assert_eq!(damaged.state, State::Unreadable, "{what}");
}

fn number(name: &str) -> Option<u64> {
    std::env::var(name).ok().map(|s| s.parse().unwrap())
}

#[test]
fn a_killed_pass_removes_nothing_that_is_used() {
    let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap();
    let seed = number("VAM_KILL_SEED").unwrap_or(now.as_nanos() as u64 | 1);
    println!("VAM_KILL_SEED={seed}");
    let dir = tempfile::tempdir().unwrap();
    let start = dir.path().join("node");
    let pages = node(&start);
    assert!(!found(&start, DELETED).is_empty());

    // How long a whole pass takes here, as `THREADS` of them run at once.
    let whole = |n: usize| {
        let root = dir.path().join(format!("whole-{n}"));
        copy_tree(&start, &root);
        let started = Instant::now();
        let said = run(&root, "whole", None);
        let took = started.elapsed();
        assert_eq!(said.last().map(String::as_str), Some("done"), "{said:?}");
        check(&root, &pages, "whole");
        took
    };
    let whole = std::thread::scope(|s| {
        let runs: Vec<_> = (0..THREADS).map(|n| s.spawn(move || whole(n))).collect();
        runs.into_iter().map(|r| r.join().unwrap()).max().unwrap()
    });

    // This node has no dead place of a deleted app, so that step is never reached here; it is
    // watched in `cleanup/moved/tests.rs`.
    let mut rounds: Vec<(String, Option<Duration>)> = Step::ALL
        .iter()
        .filter(|step| **step != Step::PlaceRemoved)
        .map(|step| (format!("{step:?}"), None))
        .collect();
    let mut waits = seed;
    for _ in 0..number("VAM_KILL_ROUNDS").unwrap_or(RANDOM_KILLS) {
        waits ^= waits << 13;
        waits ^= waits >> 7;
        waits ^= waits << 17;
        let after = Duration::from_micros((waits >> 8) % whole.as_micros() as u64);
        rounds.push(("random".to_string(), Some(after)));
    }
    let queue = Mutex::new(rounds.into_iter().enumerate());
    // The last step each killed child had done.
    let last: Mutex<BTreeMap<String, usize>> = Mutex::default();
    std::thread::scope(|s| {
        for _ in 0..THREADS {
            s.spawn(|| loop {
                let next = queue.lock().unwrap().next();
                let Some((n, (mode, after))) = next else {
                    return;
                };
                let root = dir.path().join(format!("round-{n}"));
                copy_tree(&start, &root);
                let said = run(&root, &mode, after);
                let at = said.last().cloned().unwrap_or_default();
                if after.is_none() {
                    assert_eq!(at, mode, "the step was never hit");
                }
                *last.lock().unwrap().entry(at.clone()).or_default() += 1;
                let what = format!("seed {seed}, round {n}, {after:?}, killed at {at}");
                check(&root, &pages, &what);
                std::fs::remove_dir_all(root).unwrap();
            });
        }
    });
    println!(
        "a whole pass takes {whole:?}; last step before the kill: {:?}",
        last.lock().unwrap()
    );
}
