//! Kills a real process while it goes back to older app data or deletes it, and checks that the
//! result is whole (DS-R322, DS-R340 in `spec/features/data-sets/3-history-and-going-back.md`).
//!
//! Each round copies a prepared node, starts this test binary again as a child that runs the real
//! change on it with a real database, and kills it with SIGKILL: after a random wait, or by itself
//! right after a named step. The test then does what the next start of vamd does, and looks for
//! every byte that should be gone.
//!
//! This does not prove anything about a power cut: after a kill, the operating system still writes
//! what it holds. Set `VAM_KILL_SEED` to repeat a run with the same waits, and `VAM_KILL_ROUNDS`
//! for another number of random kills of each kind.

use std::collections::BTreeMap;
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use vam_orchestrator::app_queue::SpaceQueues;
use vam_orchestrator::data_sets::moving::Mover;
use vam_orchestrator::data_sets::removals::{Asker, RemovalKind};
use vam_orchestrator::data_sets::{histories, State, HISTORY_WAIT};
use vam_orchestrator::page_calls::{status, Begun, Finish, NewCall, Reply};
use vam_orchestrator::page_data::{turn, Changer, Step};
use vam_orchestrator::pages::NewVersion;
use vam_orchestrator::workflow::SqliteWorkflowStore;
use vam_storage::{
    chunk_bytes, Cause, ChunkStore, DataInput, DataLimits, Drive9Layout, ManifestFile,
    ManifestManager, MerkleManifest, VersionFacts,
};

const SPACE: &str = "alice--ws";
const FOLDER: &str = "apps/bills/data";
const FLOW: &str = "VAM_KILL_FLOW";
const MODE: &str = "VAM_KILL_MODE";
const ROOT: &str = "VAM_KILL_ROOT";
const RANDOM_KILLS: u64 = 100;
const THREADS: usize = 4;
/// Bytes that stand only in the app's data, a file name, the picture, an answer and an error text.
const DATA_MARK: &str = "DATA-MARK";
const MARKS: [&str; 5] = [
    DATA_MARK,
    "NAME-MARK",
    "PICTURE-MARK",
    "ANSWER-MARK",
    "ERROR-MARK",
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Flow {
    GoBack,
    DeleteData,
    DeleteApp,
    /// The history can't be read.
    DeleteDamaged,
    /// The data is still in the workspace's saved files.
    DeleteUnmoved,
}

impl Flow {
    const ALL: [Flow; 5] = [
        Flow::GoBack,
        Flow::DeleteData,
        Flow::DeleteApp,
        Flow::DeleteDamaged,
        Flow::DeleteUnmoved,
    ];

    fn steps(self) -> &'static [Step] {
        match self {
            Flow::GoBack => &Step::GOING_BACK,
            Flow::DeleteApp => &Step::DELETING_AN_APP,
            _ => &Step::DELETING_DATA,
        }
    }

    fn kind(self) -> RemovalKind {
        match self {
            Flow::DeleteApp => RemovalKind::App,
            _ => RemovalKind::Data,
        }
    }
}

fn layout(root: &Path) -> Drive9Layout {
    Drive9Layout::new(root.join("drive9"))
}

fn open(root: &Path) -> Arc<SqliteWorkflowStore> {
    Arc::new(SqliteWorkflowStore::open(root.join("vam.db")).unwrap())
}

/// The app's files in version `n`: about 1 MB, the marks in every block.
fn data(n: u8) -> Vec<(String, Vec<u8>)> {
    let block = |i: usize| {
        let mut block = format!("{DATA_MARK} {n} {i} ").into_bytes();
        block.resize(4096, n);
        block
    };
    vec![
        ("big".to_string(), (0..250).flat_map(block).collect()),
        (format!("NAME-MARK {n}"), vec![n; 10]),
        ("n".to_string(), vec![n]),
    ]
}

/// A node with one app that has two versions of its data, a picture and a press's answer.
fn node(root: &Path, flow: Flow) {
    std::fs::create_dir_all(root).unwrap();
    let (layout, store) = (layout(root), open(root));
    let page = r#"{"v":1,"format":"blocks/1","page":"page.blocks","dataFolder":"data"}"#;
    let pinned = [("page.json".to_string(), page.as_bytes().to_vec())];
    let stored = vam_orchestrator::page_publish::store_files(&layout, SPACE, &pinned, 1).unwrap();
    let id = store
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
        .unwrap()
        .page_id;
    let chunks = ChunkStore::new(layout.clone());
    let mut head = MerkleManifest::new(SPACE.to_string(), None);
    let mut put = |path: String, bytes: &[u8]| {
        let pieces = chunk_bytes(bytes).into_iter();
        head.files.push(ManifestFile {
            path,
            size_bytes: bytes.len() as u64,
            mode_permissions: 0o100_644,
            chunks: pieces.map(|c| chunks.put_chunk(&c).unwrap()).collect(),
        });
    };
    for (name, bytes) in data(1) {
        put(format!("workspace/{FOLDER}/{name}"), &bytes);
    }
    put("workspace/notes.md".into(), b"notes");
    let manifests = ManifestManager::new(layout.clone(), ChunkStore::new(layout.clone()));
    let hash = manifests.commit_manifest(&head).unwrap();
    manifests.write_head(SPACE, &hash).unwrap();

    if flow != Flow::DeleteUnmoved {
        let moved = Mover::new(&store, &layout).move_space(SPACE).unwrap();
        assert!(moved.apps[0].result.is_ok());
        let ws = root.join("ws");
        std::fs::create_dir_all(ws.join("d")).unwrap();
        for (name, bytes) in data(2) {
            std::fs::write(ws.join("d").join(name), bytes).unwrap();
        }
        let facts = VersionFacts {
            at_ms: 1,
            cause: Cause::Press,
            who: "alice".into(),
            press: None,
            app_version: None,
        };
        let input = DataInput::Folder {
            workspace: &ws,
            folder: "d",
        };
        let limits = DataLimits {
            max_bytes: u64::MAX,
            max_entries: u64::MAX,
        };
        let mut history = histories(&layout).open(&id, HISTORY_WAIT).unwrap();
        history.save(&input, &limits, &facts).unwrap();
        std::fs::remove_dir_all(ws).unwrap();
    }
    if flow == Flow::DeleteDamaged {
        let path = layout.data_set_path(&id);
        let mut bytes = std::fs::read(&path).unwrap();
        bytes[..64].fill(0);
        std::fs::write(path, bytes).unwrap();
    }

    let long = |mark: &str| format!("\"{}\"", mark.repeat(1000));
    store
        .set_page_snapshot(&id, &long("PICTURE-MARK"), 1)
        .unwrap();
    let call = NewCall {
        page_id: &id,
        version: 1,
        space_id: SPACE,
        user_id: "alice",
        action: "add",
        key: Some("k"),
        input_sha256: "",
        input_bytes: 0,
        agent_run: None,
    };
    let Begun::New { call_id } = store.begin_app_call(&call).unwrap() else {
        panic!("a new call");
    };
    let end = Finish {
        status: status::OK,
        error_code: None,
        exit_code: Some(0),
        stderr_tail: Some("ERROR-MARK"),
        session_id: None,
        cold_start: false,
        release_key: false,
    };
    let answer = Reply::ok(serde_json::json!(long("ANSWER-MARK")));
    store.finish_app_call(&call_id, &end, &answer).unwrap();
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
    let flow = std::env::var(FLOW).unwrap();
    let is_flow = |f: &Flow| format!("{f:?}") == flow;
    let flow = Flow::ALL.into_iter().find(is_flow).unwrap();
    let (store, layout) = (open(&root), layout(&root));
    let page = store.apps_in_space(SPACE).unwrap()[0].page_id.clone();
    let row = store.get_page_any_owner(&page).unwrap().unwrap();
    say("ready");
    let watch = |step: Step| {
        say(&format!("{step:?}"));
        if mode == format!("{step:?}") {
            // SAFETY: a signal to this process itself.
            unsafe { libc::kill(libc::getpid(), libc::SIGKILL) };
        }
    };
    let changer = Changer::watched(&store, &layout, &watch);
    if flow == Flow::GoBack {
        let done = changer.go_back(&row, 1, "alice").unwrap();
        assert!(done.changed);
    } else {
        let alice = Asker {
            user_id: "alice".into(),
            as_admin: false,
        };
        changer.delete(&page, flow.kind(), &alice).unwrap();
    }
    say("done");
}

/// Runs a child, kills it `after` it was ready, and answers the lines it said.
fn run(root: &Path, flow: Flow, mode: &str, after: Option<Duration>) -> Vec<String> {
    let mut child = Command::new(std::env::current_exe().unwrap())
        .args(["killed_child", "--exact", "--nocapture", "--test-threads=1"])
        .env(MODE, mode)
        .env(FLOW, format!("{flow:?}"))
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

/// The files under `data-sets/` and of VAM's database that hold one of the marks.
fn found(root: &Path) -> Vec<String> {
    fn walk(dir: &Path, files: &mut Vec<PathBuf>) {
        for entry in std::fs::read_dir(dir).into_iter().flatten() {
            let path = entry.unwrap().path();
            match path.is_dir() {
                true => walk(&path, files),
                false => files.push(path),
            }
        }
    }
    let mut files: Vec<PathBuf> = ["vam.db", "vam.db-wal", "vam.db-journal"]
        .iter()
        .map(|name| root.join(name))
        .collect();
    walk(&layout(root).data_sets_dir(), &mut files);
    let mut found = Vec::new();
    for path in files {
        let bytes = std::fs::read(&path).unwrap_or_default();
        for mark in MARKS {
            if bytes.windows(mark.len()).any(|w| w == mark.as_bytes()) {
                found.push(format!("{mark} in {}", path.display()));
            }
        }
    }
    found
}

/// The number of each version and what its files are the data of, newest first.
fn versions(layout: &Drive9Layout, id: &str) -> Vec<(u64, u8)> {
    let mut history = histories(layout).open(id, HISTORY_WAIT).unwrap();
    let numbers: Vec<u64> = history
        .versions()
        .unwrap()
        .iter()
        .map(|v| v.number)
        .collect();
    let of = |number: u64| {
        let (_, files) = history.files(number).unwrap();
        if files.is_empty() {
            return 0;
        }
        let mut read = |path: &str| history.read_file(number, path, u64::MAX).unwrap().unwrap();
        let n = read("n")[0];
        let have: Vec<_> = files
            .iter()
            .map(|f| (f.path.clone(), read(&f.path)))
            .collect();
        let mut want = data(n);
        want.sort();
        assert!(have == want, "version {number} is mixed");
        n
    };
    let list: Vec<u8> = numbers.clone().into_iter().map(of).collect();
    numbers.into_iter().zip(list).collect()
}

fn head(layout: &Drive9Layout) -> Vec<String> {
    let manifests = ManifestManager::new(layout.clone(), ChunkStore::new(layout.clone()));
    let head = manifests.read_head(SPACE).unwrap().unwrap();
    let head = manifests.get_manifest(SPACE, &head).unwrap();
    head.files.into_iter().map(|f| f.path).collect()
}

/// What the next vamd finds, before and after its start.
fn check(root: &Path, flow: Flow, page: &str, said: &[String], what: &str) {
    let (store, layout) = (open(root), layout(root));
    let has = |step: Step| said.contains(&format!("{step:?}"));
    let mut marks = store.removals_in_space(SPACE).unwrap();
    assert!(marks.len() < 2, "{what}");
    let mark = marks.pop();
    if flow == Flow::GoBack {
        assert_eq!(mark, None, "{what}");
        let gone_back = vec![(3, 1), (2, 2), (1, 1)];
        let have = versions(&layout, page);
        match has(Step::WentBack) {
            true => assert_eq!(have, gone_back, "{what}"),
            false => assert!(
                have == gone_back || have == gone_back[1..],
                "{what}: {have:?}"
            ),
        }
        return;
    }
    let Some(mark) = mark else {
        // Nothing was begun, so nothing is gone.
        assert!(!has(Step::Marked), "{what}");
        match flow {
            Flow::DeleteUnmoved => {
                assert!(!layout.data_set_path(page).exists(), "{what}");
                assert_eq!(head(&layout).len(), 4, "{what}");
            }
            Flow::DeleteDamaged => {}
            _ => assert_eq!(versions(&layout, page), [(2, 2), (1, 1)], "{what}"),
        }
        assert!(store.get_page_any_owner(page).unwrap().is_some(), "{what}");
        return;
    };
    assert!(mark.done || !has(Step::Finished), "{what}");
    assert_eq!(
        (mark.folder.as_str(), mark.kind),
        (FOLDER, flow.kind()),
        "{what}"
    );
    turn::finish_where_free(&store, &layout, &SpaceQueues::default()).unwrap();
    store.empty_log();
    assert!(store.started_removals().unwrap().is_empty(), "{what}");
    assert_eq!(found(root), Vec::<String>::new(), "{what}");
    assert_eq!(head(&layout), ["workspace/notes.md"], "{what}");
    let app = store.get_page_any_owner(page).unwrap();
    let set = store.data_set_of_page(page).unwrap();
    let mut names: Vec<String> = std::fs::read_dir(layout.data_sets_dir())
        .unwrap()
        .map(|e| e.unwrap().file_name().into_string().unwrap())
        .filter(|name| name != "work")
        .collect();
    names.sort();
    if flow == Flow::DeleteApp {
        assert!(app.is_none() && set.is_none(), "{what}");
        assert_eq!(names, Vec::<String>::new(), "{what}");
        return;
    }
    assert!(app.is_some(), "{what}");
    assert_eq!(set.map(|set| set.state), Some(State::Safe), "{what}");
    assert_eq!(names, [format!("{page}.db")], "{what}");
    // One empty version, with a number no machine from before can hold.
    let have = versions(&layout, page);
    let next = match flow {
        Flow::DeleteData => 3,
        _ => 2,
    };
    assert_eq!(have, [(next, 0)], "{what}");
}

fn number(name: &str) -> Option<u64> {
    std::env::var(name).ok().map(|s| s.parse().unwrap())
}

fn kill_all(flow: Flow, seed: u64) {
    let dir = tempfile::tempdir().unwrap();
    let start = dir.path().join("node");
    node(&start, flow);
    assert!(!found(&start).is_empty());
    let page = open(&start).apps_in_space(SPACE).unwrap()[0]
        .page_id
        .clone();

    // How long a whole change takes here, as `THREADS` of them run at once.
    let whole = |n: usize| {
        let root = dir.path().join(format!("whole-{n}"));
        copy_tree(&start, &root);
        let started = Instant::now();
        let said = run(&root, flow, "whole", None);
        let took = started.elapsed();
        assert_eq!(said.last().map(String::as_str), Some("done"), "{said:?}");
        check(&root, flow, &page, &said, "whole");
        took
    };
    let whole = std::thread::scope(|s| {
        let runs: Vec<_> = (0..THREADS).map(|n| s.spawn(move || whole(n))).collect();
        runs.into_iter().map(|r| r.join().unwrap()).max().unwrap()
    });

    let steps = flow.steps().iter();
    let mut rounds: Vec<(String, Option<Duration>)> =
        steps.map(|step| (format!("{step:?}"), None)).collect();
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
                let said = run(&root, flow, &mode, after);
                let at = said.last().cloned().unwrap_or_default();
                if after.is_none() {
                    assert_eq!(at, mode, "{flow:?}: the step was never hit");
                }
                *last.lock().unwrap().entry(at.clone()).or_default() += 1;
                let what = format!("{flow:?}, seed {seed}, round {n}, {after:?}, killed at {at}");
                check(&root, flow, &page, &said, &what);
                std::fs::remove_dir_all(root).unwrap();
            });
        }
    });
    println!(
        "{flow:?}: a whole change takes {whole:?}; last step before the kill: {:?}",
        last.lock().unwrap()
    );
}

#[test]
fn a_killed_restore_or_delete_is_whole() {
    let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap();
    let seed = number("VAM_KILL_SEED").unwrap_or(now.as_nanos() as u64 | 1);
    println!("VAM_KILL_SEED={seed}");
    for flow in Flow::ALL {
        kill_all(flow, seed);
    }
}
