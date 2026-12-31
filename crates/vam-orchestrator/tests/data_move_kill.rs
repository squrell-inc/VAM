//! Kills a real process while it moves an app's data out of a workspace's saved files, and checks
//! that nothing is lost (DS-R209 in `spec/features/data-sets/2-data-moves-in.md`).
//!
//! Each round copies a prepared node, starts this test binary again as a child that runs the real
//! move on it with a real database, and kills it with SIGKILL: after a random wait, or by itself
//! right after a named step. A second process then does what the next start does.
//!
//! This does not prove anything about a power cut: after a kill, the operating system still writes
//! what it holds. Set `VAM_KILL_SEED` to repeat a run with the same waits.

use std::collections::{BTreeMap, BTreeSet};
use std::io::{BufRead, BufReader, Write};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::Mutex;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use vam_orchestrator::data_sets::moving::{Mover, Step};
use vam_orchestrator::data_sets::{histories, State, HISTORY_WAIT};
use vam_orchestrator::pages::NewVersion;
use vam_orchestrator::workflow::SqliteWorkflowStore;
use vam_storage::{
    chunk_bytes, sha256_hex, ChunkStore, Drive9Layout, ManifestFile, ManifestManager,
    MerkleManifest,
};

const SPACE: &str = "alice--ws";
const FOLDER: &str = "workspace/apps/bills/data/";
const MODE: &str = "VAM_KILL_MODE";
const ROOT: &str = "VAM_KILL_ROOT";
const RANDOM_KILLS: usize = 200;
const THREADS: usize = 4;

struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }
    fn below(&mut self, n: u64) -> u64 {
        (self.next() >> 8) % n
    }
    fn bytes(&mut self, len: usize) -> Vec<u8> {
        (0..len).map(|_| self.next() as u8).collect()
    }
}

fn layout(root: &Path) -> Drive9Layout {
    Drive9Layout::new(root.join("drive9"))
}

fn database(root: &Path) -> PathBuf {
    root.join("vam.db")
}

/// The app's files in HEAD: path inside the data folder, bytes, rights.
fn app_files(rng: &mut Rng) -> Vec<(&'static str, Vec<u8>, u32)> {
    vec![
        ("8 mb", rng.bytes(8 * 1024 * 1024), 0o100_644),
        ("a name with spaces/and 'quotes'", rng.bytes(700), 0o100_644),
        ("block", rng.bytes(4096), 0o100_600),
        ("block and one", rng.bytes(4097), 0o100_644),
        ("empty", Vec::new(), 0o100_644),
        ("tool.sh", b"#!/bin/sh\n".to_vec(), 0o100_700),
    ]
}

/// A node as an older VAM left it: a published app, its data in HEAD, no register row.
fn old_node(root: &Path, rng: &mut Rng) -> BTreeMap<String, (String, u32)> {
    let layout = layout(root);
    let store = SqliteWorkflowStore::open(database(root)).unwrap();
    let page = r#"{"v":1,"format":"blocks/1","page":"page.blocks","dataFolder":"data"}"#;
    let pinned = [("page.json".to_string(), page.as_bytes().to_vec())];
    let stored = vam_orchestrator::page_publish::store_files(&layout, SPACE, &pinned, 1).unwrap();
    store
        .publish_page_version(&NewVersion {
            owner_user_id: "alice",
            space_id: SPACE,
            path: "apps/bills/page.json",
            kind: "app",
            title: "Bills",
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
        .unwrap();
    let chunks = ChunkStore::new(layout.clone());
    let mut head = MerkleManifest::new(SPACE.to_string(), None);
    let mut want = BTreeMap::new();
    let mut put = |path: String, bytes: &[u8], mode| {
        head.files.push(ManifestFile {
            path,
            size_bytes: bytes.len() as u64,
            mode_permissions: mode,
            chunks: chunk_bytes(bytes)
                .iter()
                .map(|c| chunks.put_chunk(c).unwrap())
                .collect(),
        });
    };
    put(
        "workspace/apps/bills/page.json".into(),
        page.as_bytes(),
        0o100_644,
    );
    put("workspace/notes.md".into(), b"notes", 0o100_644);
    for (name, bytes, mode) in app_files(rng) {
        put(format!("{FOLDER}{name}"), &bytes, mode);
        let saved = if mode & 0o111 == 0 { 0o644 } else { 0o755 };
        want.insert(name.to_string(), (sha256_hex(&bytes), saved));
    }
    let manifests = ManifestManager::new(layout, chunks);
    let hash = manifests.commit_manifest(&head).unwrap();
    manifests.write_head(SPACE, &hash).unwrap();
    want
}

fn copy_tree(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).unwrap();
    for e in std::fs::read_dir(from).unwrap() {
        let e = e.unwrap();
        let target = to.join(e.file_name());
        if e.file_type().unwrap().is_dir() {
            copy_tree(&e.path(), &target);
        } else {
            std::fs::copy(e.path(), target).unwrap();
        }
    }
}

/// HEAD, its list and every chunk: all that must not change before the row exists.
fn old_copy(root: &Path) -> BTreeMap<PathBuf, String> {
    fn walk(dir: &Path, root: &Path, out: &mut BTreeMap<PathBuf, String>) {
        for e in std::fs::read_dir(dir).unwrap() {
            let path = e.unwrap().path();
            let skip = path.ends_with("data-sets") || path.extension().is_some_and(|x| x == "lock");
            if path.is_dir() && !skip {
                walk(&path, root, out);
            } else if !skip {
                let hash = sha256_hex(&std::fs::read(&path).unwrap());
                out.insert(path.strip_prefix(root).unwrap().to_path_buf(), hash);
            }
        }
    }
    let mut out = BTreeMap::new();
    walk(&root.join("drive9"), &root.join("drive9"), &mut out);
    out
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
    let store = SqliteWorkflowStore::open(database(&root)).unwrap();
    let layout = layout(&root);
    say("ready");
    let watch = |step: Step| {
        say(&format!("{step:?}"));
        if mode == format!("{step:?}") {
            // SAFETY: a signal to this process itself.
            unsafe { libc::kill(libc::getpid(), libc::SIGKILL) };
        }
    };
    let moved = Mover::watched(&store, &layout, &watch)
        .move_space(SPACE)
        .unwrap();
    assert!(moved.apps.iter().all(|a| a.result.is_ok()), "{moved:?}");
    say("done");
}

fn child(root: &Path, mode: &str) -> Child {
    Command::new(std::env::current_exe().unwrap())
        .args(["killed_child", "--exact", "--nocapture", "--test-threads=1"])
        .env(MODE, mode)
        .env(ROOT, root)
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .unwrap()
}

/// Runs a child, kills it `after` it was ready, and answers the lines it said.
fn run(root: &Path, mode: &str, after: Option<Duration>) -> Vec<String> {
    let mut child = child(root, mode);
    let mut out = BufReader::new(child.stdout.take().unwrap()).lines();
    let mut said = Vec::new();
    let mut keep = |line: std::io::Result<String>| {
        // The test runner's own output can stand before a line.
        if let Some((_, line)) = line.unwrap().split_once('@') {
            said.push(line.to_string());
        }
    };
    if let Some(after) = after {
        for line in out.by_ref() {
            let ready = line.as_ref().is_ok_and(|l| l.contains("@ready"));
            keep(line);
            if ready {
                break;
            }
        }
        std::thread::sleep(after);
        let _ = child.kill();
    }
    out.for_each(keep);
    child.wait().unwrap();
    said
}

/// What the register says, read as another process would.
fn has_row(root: &Path) -> bool {
    let store = SqliteWorkflowStore::open(database(root)).unwrap();
    !store.data_sets_in_space(SPACE).unwrap().is_empty()
}

fn check(root: &Path, before: &Path, want: &BTreeMap<String, (String, u32)>, what: &str) {
    if !has_row(root) {
        assert!(
            old_copy(root) == old_copy(before),
            "{what}: the old copy changed"
        );
    }
    // The next start.
    let said = run(root, "start", None);
    assert_eq!(
        said.last().map(String::as_str),
        Some("done"),
        "{what}: {said:?}"
    );

    let store = SqliteWorkflowStore::open(database(root)).unwrap();
    let sets = store.data_sets_in_space(SPACE).unwrap();
    assert_eq!(sets.len(), 1, "{what}");
    assert_eq!(sets[0].state, State::Safe, "{what}");
    let layout = layout(root);
    let mut history = histories(&layout).open(&sets[0].id, HISTORY_WAIT).unwrap();
    assert_eq!(history.versions().unwrap().len(), 1, "{what}: made twice");
    let target = root.join("rebuilt");
    history.rebuild(1, &target).unwrap();
    let mut have = BTreeMap::new();
    for name in want.keys() {
        let path = target.join(name);
        let mode = std::fs::metadata(&path).unwrap().permissions().mode() & 0o777;
        have.insert(
            name.clone(),
            (sha256_hex(&std::fs::read(path).unwrap()), mode),
        );
    }
    assert!(have == *want, "{what}: the data differs");
    assert_eq!(history.files(1).unwrap().1.len(), want.len(), "{what}");

    let manifests = ManifestManager::new(layout.clone(), ChunkStore::new(layout.clone()));
    let head = manifests.read_head(SPACE).unwrap().unwrap();
    let head = manifests.get_manifest(SPACE, &head).unwrap();
    let paths: Vec<&str> = head.files.iter().map(|f| f.path.as_str()).collect();
    assert_eq!(
        paths,
        ["workspace/apps/bills/page.json", "workspace/notes.md"],
        "{what}"
    );
    // Nothing is left over, and nothing was put aside: HEAD never changed.
    let names: Vec<_> = std::fs::read_dir(layout.data_sets_dir())
        .unwrap()
        .map(|e| e.unwrap().file_name().into_string().unwrap())
        .filter(|n| n != "work")
        .collect();
    assert_eq!(names, [format!("{}.db", sets[0].id)], "{what}");
}

fn seed() -> u64 {
    let given = std::env::var("VAM_KILL_SEED").ok();
    let seed = given.map(|s| s.parse().unwrap()).unwrap_or_else(|| {
        let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap();
        now.as_nanos() as u64 | 1
    });
    println!("VAM_KILL_SEED={seed}");
    seed
}

#[test]
fn a_killed_move_loses_nothing() {
    let mut rng = Rng(seed());
    let dir = tempfile::tempdir().unwrap();
    let node = dir.path().join("node");
    std::fs::create_dir(&node).unwrap();
    let want = old_node(&node, &mut rng);

    // How long a whole move takes here, as `THREADS` of them run at once.
    let whole = std::thread::scope(|s| {
        let runs: Vec<_> = (0..THREADS)
            .map(|n| {
                let (node, root) = (&node, dir.path().join(format!("whole-{n}")));
                s.spawn(move || {
                    copy_tree(node, &root);
                    let started = Instant::now();
                    run(&root, "whole", None);
                    let took = started.elapsed();
                    std::fs::remove_dir_all(root).unwrap();
                    took
                })
            })
            .collect();
        runs.into_iter().map(|r| r.join().unwrap()).max().unwrap()
    });
    println!("a whole move takes {whole:?}");

    let mut rounds: Vec<(String, Option<Duration>)> = Step::ALL
        .iter()
        .map(|step| (format!("{step:?}"), None))
        .collect();
    for _ in 0..RANDOM_KILLS {
        let after = Duration::from_micros(rng.below(whole.as_micros() as u64));
        rounds.push(("random".to_string(), Some(after)));
    }
    let queue = Mutex::new(rounds.into_iter().enumerate());
    // The last step each killed child had done.
    let last: Mutex<BTreeMap<String, usize>> = Mutex::default();
    let killed_at: Mutex<BTreeSet<String>> = Mutex::default();
    std::thread::scope(|s| {
        for _ in 0..THREADS {
            s.spawn(|| loop {
                let next = queue.lock().unwrap().next();
                let Some((n, (mode, after))) = next else {
                    return;
                };
                let root = dir.path().join(format!("round-{n}"));
                copy_tree(&node, &root);
                let said = run(&root, &mode, after);
                let at = said.last().cloned().unwrap_or_default();
                if after.is_none() {
                    assert_eq!(at, mode, "it went on after the step");
                    killed_at.lock().unwrap().insert(mode.clone());
                }
                *last.lock().unwrap().entry(at.clone()).or_default() += 1;
                check(
                    &root,
                    &node,
                    &want,
                    &format!("round {n}, {mode} {after:?}, killed at {at}"),
                );
                std::fs::remove_dir_all(root).unwrap();
            });
        }
    });
    println!("last step before the kill: {:?}", last.lock().unwrap());
    let every: BTreeSet<String> = Step::ALL.iter().map(|s| format!("{s:?}")).collect();
    assert_eq!(*killed_at.lock().unwrap(), every, "a step was never hit");
}
