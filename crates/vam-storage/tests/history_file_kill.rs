//! Kills a real process while it saves, thins, creates, goes back in and empties app data
//! histories, and checks what is left (DS-R2, DS-R26 in
//! `spec/features/data-sets/1-history-file.md`, DS-R314, DS-R324 in
//! `3-history-and-going-back.md`).
//!
//! Each round starts this test binary again as a child that runs the real store and prints a line
//! only after a call has answered. The parent kills it with SIGKILL after a random wait.
//!
//! This does not prove anything about a power cut: after a kill, the operating system still writes
//! what it holds. Set `VAM_KILL_SEED` to repeat a run with the same waits.

use std::collections::{BTreeMap, BTreeSet};
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use vam_storage::{
    kept_versions, sha256_hex, Cause, DataInput, DataLimits, Drive9Layout, HistoryErrorKind,
    HistoryFile, HistoryStore, SaveOutcome, VersionFacts,
};

const WAIT: Duration = Duration::from_secs(20);
const LIMITS: DataLimits = DataLimits {
    max_bytes: 64 * 1024 * 1024,
    max_entries: 1000,
};
const FOLDER: &str = "apps/a/data";
const HOUR: i64 = 3_600_000;
/// The time at which the child thins: 2026-12-24 00:00 UTC.
const NOW: i64 = 1_798_070_400_000;
const MODE: &str = "VAM_KILL_MODE";
const ROOT: &str = "VAM_KILL_ROOT";
const SEED: &str = "VAM_KILL_CHILD_SEED";
/// In every version of the data, so that a test can look for it after the data was deleted.
const MARK: &[u8] = b"KILL-TEST-MARK-7f3a";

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

/// A workspace folder whose data the child changes before each save.
struct Workspace {
    root: PathBuf,
    rng: Rng,
}

impl Workspace {
    fn new(root: &Path, seed: u64) -> Self {
        let data = root.join(FOLDER);
        std::fs::create_dir_all(&data).unwrap();
        let mut rng = Rng(seed | 1);
        std::fs::write(data.join("app.db"), rng.bytes(120_000)).unwrap();
        std::fs::write(data.join("snapshot.json"), rng.bytes(9_000)).unwrap();
        std::fs::write(data.join("mark"), MARK).unwrap();
        Self {
            root: root.to_path_buf(),
            rng,
        }
    }
    fn data(&self) -> PathBuf {
        self.root.join(FOLDER)
    }
    fn input(&self) -> DataInput<'_> {
        DataInput::Folder {
            workspace: &self.root,
            folder: FOLDER,
        }
    }
    /// What a press does: a few changed blocks, one file written anew, one that comes and goes.
    fn change(&mut self) {
        let data = self.data();
        let mut app = std::fs::read(data.join("app.db")).unwrap();
        for _ in 0..6 {
            let at = self.rng.below(app.len() as u64 - 4096) as usize;
            let new = self.rng.bytes(4096);
            app[at..at + 4096].copy_from_slice(&new);
        }
        std::fs::write(data.join("app.db"), app).unwrap();
        let len = 5_000 + self.rng.below(10_000) as usize;
        std::fs::write(data.join("snapshot.json"), self.rng.bytes(len)).unwrap();
        let extra = data.join("extra");
        if std::fs::remove_file(&extra).is_err() {
            std::fs::write(&extra, self.rng.bytes(3_000)).unwrap();
        }
    }
}

/// One checksum over the names and bytes of a data folder.
fn digest(dir: &Path) -> String {
    let mut names: Vec<_> = std::fs::read_dir(dir)
        .unwrap()
        .map(|e| e.unwrap().path())
        .collect();
    names.sort();
    let mut all = String::new();
    for path in names {
        let bytes = std::fs::read(&path).unwrap();
        all.push_str(&format!(
            "{:?} {}\n",
            path.file_name().unwrap(),
            sha256_hex(&bytes)
        ));
    }
    sha256_hex(all.as_bytes())
}

fn facts(at_ms: i64) -> VersionFacts {
    VersionFacts {
        at_ms,
        cause: Cause::Press,
        who: "kill test".into(),
        press: None,
        app_version: None,
    }
}

fn say(line: &str) {
    let mut out = std::io::stdout().lock();
    writeln!(out, "@{line}").unwrap();
    out.flush().unwrap();
}

fn save(h: &mut HistoryFile, ws: &Workspace, at: i64) {
    let report = h.save(&ws.input(), &LIMITS, &facts(at)).unwrap();
    let SaveOutcome::Added(n) = report.outcome else {
        panic!("the data had changed");
    };
    say(&format!("saved {n} {at} {}", digest(&ws.data())));
}

/// Not a test of its own: what the killed process runs. Without its settings it does nothing.
#[test]
fn killed_child() {
    let Ok(mode) = std::env::var(MODE) else {
        return;
    };
    let root = PathBuf::from(std::env::var(ROOT).unwrap());
    let seed: u64 = std::env::var(SEED).unwrap().parse().unwrap();
    let store = HistoryStore::new(Drive9Layout::new(&root));
    let name = std::env::var("VAM_KILL_WS").unwrap_or_else(|_| "ws".to_string());
    let mut ws = Workspace::new(&root.join(name), seed);
    if mode == "create" {
        for i in 0.. {
            ws.change();
            say(&format!("creating c{i} {}", digest(&ws.data())));
            store
                .create(&format!("c{i}"), &ws.input(), &LIMITS, &facts(NOW), WAIT)
                .unwrap();
            say(&format!("created c{i}"));
        }
    }
    let mut h = store.open("h", WAIT).unwrap();
    say("ready");
    if mode == "ten" {
        for i in 0..10 {
            ws.change();
            save(&mut h, &ws, NOW + i);
        }
        return;
    }
    if mode == "save" {
        for i in 0.. {
            ws.change();
            save(&mut h, &ws, NOW + i);
        }
    }
    if mode == "back" {
        let mut digests = BTreeMap::from([(1, rebuilt(&mut h, 1, &root))]);
        let mut newest = 1;
        for i in 0.. {
            for _ in 0..2 {
                ws.change();
                save(&mut h, &ws, NOW + i);
                newest += 1;
                digests.insert(newest, digest(&ws.data()));
            }
            let to = 1 + ws.rng.below(newest - 1);
            let old = digests[&to].clone();
            say(&format!("going back {old}"));
            let done = h.go_back(to, &facts(NOW + i)).unwrap();
            newest += 1;
            assert_eq!(done, SaveOutcome::Added(newest));
            say(&format!("saved {newest} {} {old}", NOW + i));
            digests.insert(newest, old);
        }
    }
    if mode == "empty" {
        drop(h);
        for i in 0.. {
            let mut h = store.open("h", WAIT).unwrap();
            for _ in 0..3 {
                ws.change();
                save(&mut h, &ws, NOW + i);
            }
            drop(h);
            if i % 2 == 1 {
                // A damaged history gets a new file in its place.
                rusqlite::Connection::open(root.join("data-sets/h.db"))
                    .unwrap()
                    .execute_batch("DROP TABLE version")
                    .unwrap();
                say("damaged");
            }
            say("emptying");
            let done = store.clear("h", &facts(NOW + i), WAIT).unwrap();
            assert_eq!(done.replaced, i % 2 == 1);
            say(&format!("emptied {}", done.version));
        }
        return;
    }
    // Rounds of a few saves with times over the last 40 days, then a thinning.
    for _ in 0.. {
        for _ in 0..12 {
            ws.change();
            let at = NOW - ws.rng.below(40 * 24) as i64 * HOUR;
            save(&mut h, &ws, at);
        }
        say("thinning");
        h.thin(NOW, u64::MAX).unwrap();
        say("thinned");
    }
}

fn seed() -> u64 {
    let seed = match std::env::var("VAM_KILL_SEED") {
        Ok(text) => text.parse().unwrap(),
        Err(_) => SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos() as u64,
    };
    println!("VAM_KILL_SEED={seed}");
    seed | 1
}

/// Runs the child in `mode`, kills it up to `max_ms` after it says `from`, and answers its lines.
fn run_and_kill(mode: &str, from: &str, root: &Path, rng: &mut Rng, max_ms: u64) -> Vec<String> {
    let mut child = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "killed_child", "--nocapture"])
        .env(MODE, mode)
        .env(ROOT, root)
        .env(SEED, rng.next().to_string())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let mut out = BufReader::new(child.stdout.take().unwrap());
    // The test harness prints lines and part-lines of its own.
    let ours = |text: &str| {
        text.split_once('@')
            .map(|(_, line)| line.trim_end().to_string())
    };
    let mut lines: Vec<String> = Vec::new();
    while !lines.last().is_some_and(|l| l.starts_with(from)) {
        let mut text = String::new();
        if out.read_line(&mut text).unwrap() == 0 {
            let out = child.wait_with_output().unwrap();
            panic!("the child failed: {}", String::from_utf8_lossy(&out.stderr));
        }
        lines.extend(ours(&text));
    }
    // Read on in another thread, so that a full pipe never holds the child.
    let reader = std::thread::spawn(move || {
        let mut text = String::new();
        let mut lines = Vec::new();
        // A line cut off by the kill was not reported.
        while out.read_line(&mut text).unwrap() > 0 && text.ends_with('\n') {
            lines.extend(ours(&text));
            text.clear();
        }
        lines
    });
    std::thread::sleep(Duration::from_micros(rng.below(max_ms * 1000)));
    let ended = child.try_wait().unwrap();
    child.kill().unwrap();
    let result = child.wait_with_output().unwrap();
    assert!(
        ended.is_none(),
        "the child stopped by itself: {}",
        String::from_utf8_lossy(&result.stderr)
    );
    lines.extend(reader.join().unwrap());
    lines
}

fn rebuilt(h: &mut HistoryFile, n: u64, root: &Path) -> String {
    let target = root.join("rebuilt");
    h.rebuild(n, &target).unwrap();
    let digest = digest(&target);
    std::fs::remove_dir_all(target).unwrap();
    digest
}

fn integrity(path: &Path) {
    let conn = rusqlite::Connection::open(path).unwrap();
    let says: String = conn
        .query_row("PRAGMA integrity_check", [], |r| r.get(0))
        .unwrap();
    assert_eq!(says, "ok");
}

/// Runs `rounds` rounds on a few threads. Each says whether its kill landed inside a write.
fn rounds(count: usize, round: impl Fn(&mut Rng) -> bool + Sync) {
    let seed = seed();
    let next = std::sync::atomic::AtomicUsize::new(0);
    let inside = std::sync::atomic::AtomicUsize::new(0);
    std::thread::scope(|s| {
        for _ in 0..4 {
            s.spawn(|| loop {
                let i = next.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                if i >= count {
                    break;
                }
                let mut rng = Rng((seed ^ (i as u64 + 1).wrapping_mul(0x9e37_79b9_7f4a_7c15)) | 1);
                rng.next();
                if round(&mut rng) {
                    inside.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                }
            });
        }
    });
    let inside = inside.into_inner();
    println!("{inside} of {count} kills landed inside a write");
    assert!(inside > 0, "no kill landed inside a write (seed {seed})");
}

/// A history "h" with one version, and that version's digest.
fn start(root: &Path, rng: &mut Rng) -> (HistoryStore, Workspace, String) {
    let store = HistoryStore::new(Drive9Layout::new(root));
    let ws = Workspace::new(&root.join("first"), rng.next());
    store
        .create(
            "h",
            &ws.input(),
            &LIMITS,
            &facts(NOW - 50 * 24 * HOUR),
            WAIT,
        )
        .unwrap();
    let digest = digest(&ws.data());
    (store, ws, digest)
}

/// Checks a history after a kill: `exact` are the reported versions, and `sets` the version numbers
/// that may be there. Then saves once more.
fn check(
    store: &HistoryStore,
    root: &Path,
    ws: &mut Workspace,
    exact: &BTreeMap<u64, String>,
    sets: &[BTreeSet<u64>],
) {
    let mut h = store.open("h", WAIT).unwrap();
    let there: BTreeSet<u64> = h.versions().unwrap().iter().map(|v| v.number).collect();
    assert!(sets.contains(&there), "{there:?} is none of {sets:?}");
    for n in &there {
        let got = rebuilt(&mut h, *n, root);
        if let Some(want) = exact.get(n) {
            assert_eq!(got, *want, "version {n}");
        }
    }
    let newest = there.last().unwrap();
    ws.change();
    let report = h.save(&ws.input(), &LIMITS, &facts(NOW)).unwrap();
    assert_eq!(report.outcome, SaveOutcome::Added(newest + 1));
    drop(h);
    integrity(&root.join("data-sets/h.db"));
    let left: Vec<_> = std::fs::read_dir(root.join("data-sets"))
        .unwrap()
        .map(|e| e.unwrap().file_name())
        .collect();
    assert_eq!(left, ["h.db"], "nothing is left beside the history");
}

/// `saved <n> <at> <digest>`
fn parse_saved(line: &str) -> Option<(u64, i64, String)> {
    let mut parts = line.strip_prefix("saved ")?.split(' ');
    let (n, at, digest) = (parts.next()?, parts.next()?, parts.next()?);
    Some((n.parse().ok()?, at.parse().ok()?, digest.to_string()))
}

#[test]
fn a_killed_save_keeps_every_reported_version() {
    rounds(100, |rng| {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let (store, mut ws, first) = start(root, rng);
        let lines = run_and_kill("save", "ready", root, rng, 150);
        let journal = root.join("data-sets/h.db-journal").exists();
        let mut exact = BTreeMap::from([(1, first)]);
        exact.extend(
            lines
                .iter()
                .filter_map(|l| parse_saved(l))
                .map(|(n, _, d)| (n, d)),
        );
        let reported: BTreeSet<u64> = exact.keys().copied().collect();
        // The save that was running may be whole on disk although it was never reported.
        let mut one_more = reported.clone();
        one_more.insert(reported.last().unwrap() + 1);
        check(&store, root, &mut ws, &exact, &[reported, one_more]);
        journal
    });
}

#[test]
fn a_killed_thinning_is_whole_or_not_at_all() {
    rounds(100, |rng| {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let (store, mut ws, first) = start(root, rng);
        let lines = run_and_kill("thin", "thinning", root, rng, 60);
        let journal = root.join("data-sets/h.db-journal").exists();
        let mut exact = BTreeMap::from([(1, first)]);
        let mut times = BTreeMap::from([(1u64, NOW - 50 * 24 * HOUR)]);
        let mut thinning = false;
        let thinned = |times: &BTreeMap<u64, i64>| {
            let list: Vec<(u64, i64)> = times.iter().map(|(n, at)| (*n, *at)).collect();
            kept_versions(&list, NOW)
        };
        for line in &lines {
            if let Some((n, at, digest)) = parse_saved(line) {
                exact.insert(n, digest);
                times.insert(n, at);
            }
            thinning = line == "thinning";
            if line == "thinned" {
                let kept = thinned(&times);
                times.retain(|n, _| kept.contains(n));
            }
        }
        let before: BTreeSet<u64> = times.keys().copied().collect();
        let other = if thinning {
            thinned(&times)
        } else {
            let mut one_more = before.clone();
            one_more.insert(before.last().unwrap() + 1);
            one_more
        };
        check(&store, root, &mut ws, &exact, &[before, other]);
        journal && thinning
    });
}

#[test]
fn a_killed_create_leaves_no_history() {
    rounds(20, |rng| {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let lines = run_and_kill("create", "creating", root, rng, 80);
        let folder = root.join("data-sets");
        let inside = std::fs::read_dir(&folder)
            .into_iter()
            .flatten()
            .any(|e| e.unwrap().path().join("history.db-journal").exists());
        let store = HistoryStore::new(Drive9Layout::new(root));
        let mut created: BTreeSet<&str> = BTreeSet::new();
        for id in lines.iter().filter_map(|l| l.strip_prefix("created ")) {
            created.insert(id);
        }
        let mut ws = Workspace::new(&root.join("next"), 7);
        for line in lines.iter().filter_map(|l| l.strip_prefix("creating ")) {
            let (id, want) = line.split_once(' ').unwrap();
            let opened = store.open(id, WAIT);
            if let Err(e) = &opened {
                assert_eq!(e.kind, HistoryErrorKind::NotFound);
                assert!(!created.contains(id), "{id} was reported and is gone");
            }
            // The next create clears up, whether or not the killed one got its name.
            let again = store.create(id, &ws.input(), &LIMITS, &facts(NOW), WAIT);
            if let Ok(mut h) = opened {
                assert_eq!(again.unwrap_err().kind, HistoryErrorKind::AlreadyExists);
                assert_eq!(rebuilt(&mut h, 1, root), want);
            } else {
                again.unwrap();
            }
            ws.change();
            let mut h = store.open(id, WAIT).unwrap();
            let report = h.save(&ws.input(), &LIMITS, &facts(NOW)).unwrap();
            assert_eq!(report.outcome, SaveOutcome::Added(2));
            drop(h);
            integrity(&folder.join(format!("{id}.db")));
        }
        for e in std::fs::read_dir(&folder).unwrap() {
            let name = e.unwrap().file_name().into_string().unwrap();
            assert!(name.ends_with(".db"), "{name} was left behind");
        }
        inside
    });
}

#[test]
fn a_killed_going_back_is_whole_or_not_at_all() {
    rounds(50, |rng| {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let (store, mut ws, first) = start(root, rng);
        let lines = run_and_kill("back", "going back", root, rng, 60);
        let journal = root.join("data-sets/h.db-journal").exists();
        let mut exact = BTreeMap::from([(1, first)]);
        let saved = lines.iter().filter_map(|l| parse_saved(l));
        exact.extend(saved.map(|(n, _, d)| (n, d)));
        let reported: BTreeSet<u64> = exact.keys().copied().collect();
        let next = reported.last().unwrap() + 1;
        // A going back that was running may be whole on disk: then with the old files.
        let running = lines.last().and_then(|l| l.strip_prefix("going back "));
        if let Some(old) = running {
            exact.insert(next, old.to_string());
        }
        let mut one_more = reported.clone();
        one_more.insert(next);
        check(&store, root, &mut ws, &exact, &[reported, one_more]);
        journal && running.is_some()
    });
}

/// Whether any file under `dir` holds the mark.
fn has_mark(dir: &Path) -> bool {
    std::fs::read_dir(dir).unwrap().any(|e| {
        let path = e.unwrap().path();
        match path.is_dir() {
            true => has_mark(&path),
            false => {
                let bytes = std::fs::read(&path).unwrap();
                bytes.windows(MARK.len()).any(|w| w == MARK)
            }
        }
    })
}

#[test]
fn a_killed_emptying_is_whole_or_not_at_all() {
    rounds(50, |rng| {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let (store, mut ws, first) = start(root, rng);
        let lines = run_and_kill("empty", "emptying", root, rng, 60);
        let folder = root.join("data-sets");
        let inside = folder.join("h.db-journal").exists()
            || std::fs::read_dir(&folder)
                .unwrap()
                .any(|e| e.unwrap().path().is_dir());
        let mut exact = BTreeMap::from([(1, first)]);
        let mut highest = 1;
        let (mut emptying, mut damaged) = (false, false);
        for line in &lines {
            if let Some((n, _, digest)) = parse_saved(line) {
                exact.insert(n, digest);
                highest = n;
            }
            emptying = line == "emptying";
            damaged |= line == "damaged";
            if let Some(n) = line.strip_prefix("emptied ") {
                highest = n.parse().unwrap();
                exact.clear();
                damaged = false;
            }
        }
        let emptied = |h: &mut HistoryFile| {
            let list = h.versions().unwrap();
            list.len() == 1 && list[0].total_bytes == 0
        };
        match store.open("h", WAIT) {
            // Damaged by the child, and not replaced yet.
            Err(e) => assert!(matches!(e.kind, HistoryErrorKind::Damaged { .. }), "{e}"),
            Ok(mut h) if emptying => {
                let list = h.versions().unwrap();
                if emptied(&mut h) {
                    assert_eq!(list[0].number, highest + 1);
                    drop(h);
                } else {
                    assert!(!damaged, "a new file that is not empty");
                    assert_eq!(list[0].number, highest);
                    for (n, want) in &exact {
                        assert_eq!(rebuilt(&mut h, *n, root), *want, "version {n}");
                    }
                }
            }
            Ok(_) => {}
        }
        // Ending it, as the next start of VAM does.
        store.clear("h", &facts(NOW), WAIT).unwrap();
        store.remove_leftovers("h", WAIT).unwrap();
        assert!(!has_mark(&folder), "deleted data is still there");
        let mut h = store.open("h", WAIT).unwrap();
        assert!(emptied(&mut h));
        let number = h.versions().unwrap()[0].number;
        assert!(number >= highest, "{number} was given out before");
        drop(h);
        let only = BTreeSet::from([number]);
        check(&store, root, &mut ws, &BTreeMap::new(), &[only]);
        inside && emptying
    });
}

/// DS-R25 across processes; the threads of one process are tested beside the library.
#[test]
fn two_processes_never_share_a_number() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let (store, _, first) = start(root, &mut Rng(seed()));
    let children: Vec<_> = (1..=3)
        .map(|seed| {
            Command::new(std::env::current_exe().unwrap())
                .args(["--exact", "killed_child", "--nocapture"])
                .env(MODE, "ten")
                .env(ROOT, root)
                .env(SEED, (seed * 7919).to_string())
                .env("VAM_KILL_WS", format!("ws{seed}"))
                .stdout(Stdio::piped())
                .spawn()
                .unwrap()
        })
        .collect();
    // This process reads the first version meanwhile.
    let mut h = store.open("h", WAIT).unwrap();
    for _ in 0..10 {
        assert_eq!(rebuilt(&mut h, 1, root), first);
    }
    let mut saved = BTreeMap::new();
    for child in children {
        let out = child.wait_with_output().unwrap();
        assert!(out.status.success());
        for line in String::from_utf8(out.stdout).unwrap().lines() {
            let line = line.split_once('@').map(|(_, line)| line);
            if let Some((n, _, digest)) = line.and_then(parse_saved) {
                assert!(saved.insert(n, digest).is_none(), "{n} was given twice");
            }
        }
    }
    assert_eq!(
        saved.keys().copied().collect::<Vec<_>>(),
        (2..=31).collect::<Vec<_>>()
    );
    for (n, digest) in saved {
        assert_eq!(rebuilt(&mut h, n, root), digest, "version {n}");
    }
}
