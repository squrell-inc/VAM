use std::collections::{BTreeMap, HashMap};
use std::io::Cursor;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use sha2::{Digest, Sha256};
use tempfile::TempDir;

use super::*;
use crate::history_file::copy::{due, CopyReadError, Due, Next, PieceLimits, SummedVersion};
use crate::manifest::DataLimits;
use crate::{Cause, DataInput, Drive9Layout, HistoryFile, HistoryStore, VersionFacts};

const WAIT: Duration = Duration::from_secs(20);
const LIMITS: DataLimits = DataLimits {
    max_bytes: 1 << 30,
    max_entries: 10_000,
};
const DAY: i64 = 86_400_000;
const T0: i64 = 1_798_070_400_000;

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
}

fn name(n: u64) -> String {
    format!("{n:032x}")
}

fn facts(at_ms: i64) -> VersionFacts {
    VersionFacts {
        at_ms,
        cause: Cause::Press,
        who: "u-anna".into(),
        press: Some("call-1".into()),
        app_version: Some("7".into()),
    }
}

/// An app's data folder on disk and its history.
struct App {
    dir: TempDir,
    store: HistoryStore,
    at: i64,
}

type Files = BTreeMap<String, Vec<u8>>;

impl App {
    fn new() -> Self {
        // In memory where the system has it: these tests force thousands of small files to disk.
        let base = Path::new("/dev/shm");
        let dir = match base.is_dir() {
            true => tempfile::tempdir_in(base).unwrap(),
            false => tempfile::tempdir().unwrap(),
        };
        std::fs::create_dir_all(dir.path().join("w/data")).unwrap();
        std::fs::create_dir_all(dir.path().join("d")).unwrap();
        let store = HistoryStore::new(Drive9Layout::new(dir.path().join("d")));
        Self { dir, store, at: T0 }
    }

    fn put(&self, files: &Files) {
        let data = self.dir.path().join("w/data");
        std::fs::remove_dir_all(&data).unwrap();
        std::fs::create_dir_all(&data).unwrap();
        for (path, bytes) in files {
            let path = data.join(path);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(&path, bytes).unwrap();
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644)).unwrap();
        }
    }

    fn save(&mut self, files: &Files) {
        self.put(files);
        let workspace = self.dir.path().join("w");
        let input = DataInput::Folder {
            workspace: &workspace,
            folder: "data",
        };
        self.at += 1000;
        if self.store.exists("a") {
            self.open().save(&input, &LIMITS, &facts(self.at)).unwrap();
        } else {
            self.store
                .create("a", &input, &LIMITS, &facts(self.at), WAIT)
                .unwrap();
        }
    }

    fn open(&self) -> HistoryFile {
        self.store.open("a", WAIT).unwrap()
    }

    /// Every kept version's files, straight from the history.
    fn all(&self) -> BTreeMap<u64, Files> {
        let mut history = self.open();
        let versions = history.versions().unwrap();
        versions
            .into_iter()
            .map(|v| (v.number, version_files(&mut history, v.number)))
            .collect()
    }
}

fn version_files(history: &mut HistoryFile, n: u64) -> Files {
    let (_, files) = history.files(n).unwrap();
    files
        .into_iter()
        .map(|f| {
            let bytes = history.read_file(n, &f.path, u64::MAX).unwrap().unwrap();
            (f.path, bytes)
        })
        .collect()
}

fn listed(v: &SummedVersion) -> ListedVersion {
    ListedVersion {
        n: v.version.number,
        checksum: hex(&v.checksum),
    }
}

/// A copy as the storage has it: its list and its pieces.
#[derive(Default)]
struct Copy {
    facts: HistoryFacts,
    copied: Option<(u64, [u8; 32])>,
    pieces: HashMap<String, Vec<u8>>,
    made: u64,
}

impl Copy {
    fn take(&mut self, app: &App, key: &LockKey, limits: PieceLimits, full: bool) -> Due {
        let mut history = app.open();
        let due = match due(self.copied, &history.sums().unwrap()) {
            Due::Newer | Due::Nothing if full => Due::Full,
            due => due,
        };
        let from = match due {
            Due::Nothing | Due::WentBack => return due,
            Due::Newer => self.facts.to,
            Due::Full => {
                self.facts = HistoryFacts::default();
                self.pieces.clear();
                0
            }
        };
        let mut source = history.copy_after(from, limits).unwrap();
        while let Next::Piece { from, to } = source.next() {
            let mut piece = PieceWriter::history(key, Vec::new(), from, to).unwrap();
            source.write(to, &mut piece).unwrap();
            let bytes = piece.finish().unwrap();
            self.made += 1;
            let piece = Piece {
                name: name(self.made),
                bytes: bytes.len() as u64,
                sha256: hex(&Sha256::digest(&bytes)),
                from,
                to,
            };
            self.pieces.insert(piece.name.clone(), bytes);
            self.facts.pieces.push(piece);
        }
        let new = source.versions().iter();
        let new = new.filter(|v| v.version.number > from);
        self.facts.versions.extend(new.map(listed));
        let last = source.versions().last().unwrap();
        self.facts.to = last.version.number;
        self.copied = Some((last.version.number, last.checksum));
        due
    }

    /// Every version that the list names, from the pieces and the key alone.
    fn restore(&self, key: &RecoveryKey) -> Result<BTreeMap<u64, Files>, CopyError> {
        let mut reader = HistoryReader::new();
        let mut blocks: HashMap<[u8; 32], Vec<u8>> = HashMap::new();
        for piece in &self.facts.pieces {
            let locked = Cursor::new(&self.pieces[&piece.name]);
            reader.add(piece, locked, key, &mut |sha, bytes| {
                blocks.insert(*sha, bytes.to_vec());
                Ok(())
            })?;
        }
        let mut all = BTreeMap::new();
        for v in &self.facts.versions {
            let (_, files) = reader.version(v)?;
            let whole = |f: CopiedVersionFile| {
                let bytes = f.blocks.iter().flat_map(|b| blocks[b].clone()).collect();
                (f.path, bytes)
            };
            all.insert(v.n, files.into_iter().map(whole).collect());
        }
        Ok(all)
    }
}

fn change(files: &mut Files, rng: &mut Rng) {
    let path = ["a.db", "a.db-wal", "b/c.json", "b/d.bin", "e"][rng.below(5) as usize].to_string();
    match rng.below(5) {
        0 => {
            files.remove(&path);
        }
        1 => {
            let len = rng.below(5 * 4096) as usize;
            let bytes = (0..len).map(|_| rng.next() as u8).collect();
            files.insert(path, bytes);
        }
        2 => {
            let file = files.entry(path).or_default();
            file.truncate(rng.below(file.len() as u64 + 1) as usize);
        }
        3 => {
            let file = files.entry(path).or_default();
            // Whole blocks that come again: SQLite then uses row numbers and blocks anew.
            file.extend(std::iter::repeat_n(rng.below(3) as u8, 4096));
        }
        _ => {
            if let Some(file) = files.get_mut(&path).filter(|f| !f.is_empty()) {
                let at = rng.below(file.len() as u64) as usize;
                file[at] ^= 1 + rng.below(255) as u8;
            }
        }
    }
}

/// One random life of an app, with copies in between.
fn random_life(seed: u64, key: &RecoveryKey) -> (App, Copy) {
    let mut rng = Rng(seed.wrapping_mul(0x9e37_79b9_7f4a_7c15) | 1);
    let lock_key = key.lock_key();
    let (mut app, mut copy, mut files) = (App::new(), Copy::default(), Files::new());
    let mut seen: BTreeMap<u64, Files> = BTreeMap::new();
    let limits = PieceLimits {
        piece_bytes: 4096 * (1 + rng.below(12)),
        ..PieceLimits::default()
    };
    app.save(&files);
    for _ in 0..12 + rng.below(12) {
        match rng.below(12) {
            0..=5 => {
                change(&mut files, &mut rng);
                app.save(&files);
            }
            6 => {
                // By age. The newest day stays.
                app.at += (rng.below(3) as i64) * DAY;
                app.open().thin(app.at, u64::MAX).unwrap();
            }
            7 => {
                let bytes = std::fs::metadata(app.dir.path().join("d/data-sets/a.db"));
                let limit = bytes.unwrap().len() * (3 + rng.below(6)) / 8;
                app.open().thin(app.at, limit).unwrap();
            }
            8 => {
                let versions = app.open().versions().unwrap();
                let to = &versions[rng.below(versions.len() as u64) as usize];
                app.at += 1000;
                app.open().go_back(to.number, &facts(app.at)).unwrap();
                files = app.all().pop_last().unwrap().1;
            }
            9 if rng.below(3) == 0 => {
                app.at += 1000;
                app.store.clear("a", &facts(app.at), WAIT).unwrap();
                files.clear();
            }
            _ => {
                seen.extend(app.all());
                let full = rng.below(6) == 0;
                let due = copy.take(&app, &lock_key, limits, full);
                assert_ne!(due, Due::WentBack, "seed {seed}");
                let back = copy
                    .restore(key)
                    .unwrap_or_else(|e| panic!("seed {seed}: {e}"));
                assert!(back.keys().eq(copy.facts.versions.iter().map(|v| &v.n)));
                for (n, files) in &back {
                    assert_eq!(files, &seen[n], "seed {seed}, version {n}");
                }
                assert_eq!(back.keys().next_back(), app.all().keys().next_back());
            }
        }
    }
    copy.take(&app, &lock_key, limits, false);
    (app, copy)
}

/// Every row of a history, with a block's bytes in place of its number, which may differ.
fn rows(store: &HistoryStore) -> Vec<String> {
    let file = store.layout_for_tests().data_set_path("a");
    let conn = rusqlite::Connection::open(file).unwrap();
    let queries = [
        "SELECT 'v', n, at_ms, cause, who, press, app_version, total_bytes, hex(checksum)
         FROM version ORDER BY n",
        "SELECT 'f', path, from_n, size, mode, gone, '', '', '' FROM file ORDER BY path, from_n",
        "SELECT 'p', path, idx, from_n, hex(sha), length(bytes), hex(lead), length(pad), ''
         FROM place JOIN block ON id = block_id ORDER BY path, idx, from_n",
        "SELECT DISTINCT 'b', hex(sha), '', '', '', '', '', '', '' FROM block ORDER BY 2",
    ];
    let mut all = Vec::new();
    for sql in queries {
        let mut stmt = conn.prepare(sql).unwrap();
        let mut found = stmt.query([]).unwrap();
        while let Some(r) = found.next().unwrap() {
            let row: Vec<rusqlite::types::Value> = (0..9).map(|i| r.get(i).unwrap()).collect();
            all.push(format!("{row:?}"));
        }
    }
    all
}

/// Makes a history of a copy, in a folder of its own.
fn built(copy: &Copy, key: &RecoveryKey) -> (App, CameBack) {
    let app = App::new();
    let mut fetch = |piece: &Piece| Ok(copy.pieces.get(&piece.name).map(Cursor::new));
    let done: Result<_, BringBackError<()>> =
        bring_back(&copy.facts, key, &mut fetch, Some((&app.store, "a")));
    let done = done.unwrap();
    // A rehearsal finds the same.
    let checked: Result<_, BringBackError<()>> = bring_back(&copy.facts, key, &mut fetch, None);
    assert_eq!(checked.unwrap(), done);
    assert_eq!(app.store.exists("a"), !done.versions.is_empty());
    (app, done)
}

/// What is built from a copy is the source, and after a damage an exact beginning of it
/// (DS-R709, DS-R710).
#[test]
fn a_built_history_is_an_exact_beginning_of_the_source() {
    let key = RecoveryKey::generate();
    let next = std::sync::atomic::AtomicU64::new(1);
    let exact = std::sync::atomic::AtomicU64::new(0);
    let one = |seed: u64| {
        let (app, mut copy) = random_life(seed, &key);
        let (back, done) = built(&copy, &key);
        assert!(done.whole, "seed {seed}");
        // The copy keeps thinned versions until its next full one.
        let (whole, mut source) = (back.all(), app.all());
        if whole.len() == source.len() {
            exact.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            assert!(rows(&back.store) == rows(&app.store), "seed {seed}");
        }
        let newest = *whole.keys().next_back().unwrap();
        source.retain(|n, _| *n <= newest);
        for (n, files) in &source {
            assert_eq!(whole.get(n), Some(files), "seed {seed}, version {n}");
        }

        // One damage: a piece is gone, cut, or has one wrong bit.
        let mut rng = Rng(seed << 20 | 5);
        let at = rng.below(copy.facts.pieces.len() as u64) as usize;
        let piece = copy.facts.pieces[at].clone();
        let bytes = copy.pieces.get_mut(&piece.name).unwrap();
        let place = rng.below(bytes.len() as u64) as usize;
        match rng.below(3) {
            0 => drop(copy.pieces.remove(&piece.name)),
            1 => bytes.truncate(place),
            _ => bytes[place] ^= 1 << rng.below(8),
        }
        let (back, done) = built(&copy, &key);
        let listed = &copy.facts.versions;
        let good: Vec<u64> = listed
            .iter()
            .map(|v| v.n)
            .filter(|n| *n <= piece.from)
            .collect();
        let came: Vec<u64> = done.versions.iter().map(|v| v.version.number).collect();
        assert_eq!(came, good, "seed {seed}");
        assert!(!done.whole);
        if !good.is_empty() {
            let mut beginning = whole;
            beginning.retain(|n, _| good.contains(n));
            assert_eq!(back.all(), beginning, "seed {seed}");
            // It goes on like any other history.
            let mut history = back.open();
            assert_eq!(history.check_all().unwrap(), done.versions);
            let input = DataInput::Folder {
                workspace: &back.dir.path().join("w"),
                folder: "data",
            };
            history.save(&input, &LIMITS, &facts(back.at)).unwrap();
        }
    };
    std::thread::scope(|s| {
        for _ in 0..4 {
            s.spawn(|| loop {
                let seed = next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                if seed > 300 {
                    break;
                }
                one(seed);
            });
        }
    });
    assert!(exact.into_inner() > 30, "too few lives compared row by row");
}

/// A machine that can't write is no damage of the copy.
#[test]
fn a_failure_here_is_never_called_damage() {
    let key = RecoveryKey::generate();
    let (mut app, mut copy) = (App::new(), Copy::default());
    app.save(&[("a".to_string(), vec![1; 5000])].into());
    copy.take(&app, &key.lock_key(), PieceLimits::default(), false);
    // The name is taken.
    let mut fetch = |piece: &Piece| Ok(copy.pieces.get(&piece.name).map(Cursor::new));
    let done: Result<_, BringBackError<()>> =
        bring_back(&copy.facts, &key, &mut fetch, Some((&app.store, "a")));
    assert!(matches!(done, Err(BringBackError::History(_))));
    // The storage doesn't answer.
    let mut fetch = |_: &Piece| Err::<Option<Cursor<Vec<u8>>>, _>("no answer");
    let done = bring_back(&copy.facts, &key, &mut fetch, None);
    assert!(matches!(done, Err(BringBackError::Fetch("no answer"))));
}

#[test]
fn every_named_version_comes_back_from_the_pieces() {
    let key = RecoveryKey::generate();
    let next = std::sync::atomic::AtomicU64::new(1);
    std::thread::scope(|s| {
        for _ in 0..4 {
            s.spawn(|| loop {
                let seed = next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                if seed > 1000 {
                    break;
                }
                random_life(seed, &key);
            });
        }
    });
}

#[test]
fn a_file_deleted_in_a_thinned_version_stays_deleted() {
    let key = RecoveryKey::generate();
    let (mut app, mut copy) = (App::new(), Copy::default());
    let with: Files = [("a".to_string(), vec![1; 5000]), ("b".into(), vec![2; 10])].into();
    let without: Files = [("b".to_string(), vec![2; 10])].into();
    app.save(&with); // 1
    copy.take(&app, &key.lock_key(), PieceLimits::default(), false);
    app.save(&without); // 2 says that `a` is gone
    app.at += 40 * DAY;
    let last: Files = [("b".to_string(), vec![3; 10])].into();
    app.save(&last); // 3
    app.open().thin(app.at, u64::MAX).unwrap();
    assert!(app.all().keys().eq([3].iter()));
    let due = copy.take(&app, &key.lock_key(), PieceLimits::default(), false);
    assert_eq!(due, Due::Full);
    assert_eq!(copy.restore(&key).unwrap(), [(3, last)].into());
}

#[test]
fn what_is_due_follows_from_the_copied_version() {
    let v = |n: u64, sum: u8| SummedVersion {
        version: crate::Version {
            number: n,
            facts: facts(0),
            total_bytes: 0,
        },
        checksum: [sum; 32],
    };
    let kept = [v(3, 3), v(5, 5)];
    assert_eq!(due(None, &kept), Due::Full);
    assert_eq!(due(Some((5, [5; 32])), &kept), Due::Nothing);
    assert_eq!(due(Some((3, [3; 32])), &kept), Due::Newer);
    assert_eq!(due(Some((4, [4; 32])), &kept), Due::Full);
    assert_eq!(due(Some((6, [6; 32])), &kept), Due::WentBack);
    assert_eq!(due(Some((5, [9; 32])), &kept), Due::WentBack);
    assert_eq!(due(Some((3, [9; 32])), &kept), Due::WentBack);
}

#[test]
fn a_thinning_while_a_piece_is_written_ends_it() {
    let key = RecoveryKey::generate();
    let mut app = App::new();
    app.save(&[("a".to_string(), vec![1; 9000])].into());
    app.at += 40 * DAY;
    app.save(&[("a".to_string(), vec![2; 9000])].into());
    let mut history = app.open();
    let mut source = history.copy_after(0, PieceLimits::default()).unwrap();
    // More versions don't matter, fewer do.
    app.save(&[("a".to_string(), vec![3; 9000])].into());
    let mut piece = PieceWriter::history(&key.lock_key(), Vec::new(), 0, 2).unwrap();
    assert_eq!(source.next(), Next::Piece { from: 0, to: 2 });
    source.write(2, &mut piece).unwrap();
    let mut source = history.copy_after(0, PieceLimits::default()).unwrap();
    assert_eq!(app.open().thin(app.at, u64::MAX).unwrap().removed, [1]);
    let mut piece = PieceWriter::history(&key.lock_key(), Vec::new(), 0, 3).unwrap();
    let done = source.write(3, &mut piece);
    assert!(matches!(done, Err(CopyReadError::Changed)), "{done:?}");
}

#[test]
fn large_versions_are_split_and_too_large_ones_stop() {
    let mut app = App::new();
    for n in 1..=5u8 {
        let blocks = if n == 4 { 9 } else { 2 };
        app.save(&[("a".to_string(), vec![n; 4096 * blocks])].into());
    }
    let limits = PieceLimits {
        piece_bytes: 3 * 4096,
        version_bytes: 8 * 4096,
    };
    let mut history = app.open();
    let mut source = history.copy_after(0, limits).unwrap();
    let key = RecoveryKey::generate().lock_key();
    let mut steps = Vec::new();
    loop {
        let next = source.next();
        steps.push(next);
        let Next::Piece { from, to } = next else {
            break;
        };
        let mut piece = PieceWriter::history(&key, std::io::sink(), from, to).unwrap();
        source.write(to, &mut piece).unwrap();
    }
    let expected = [
        Next::Piece { from: 0, to: 2 },
        Next::Piece { from: 2, to: 3 },
        Next::TooLarge { left: 2 },
    ];
    assert_eq!(steps, expected);
}

/// A set with one app, two pieces and its published files, as the storage has it.
struct Example {
    key: RecoveryKey,
    set: SetList,
    app: AppList,
    set_bytes: Vec<u8>,
    app_bytes: Vec<u8>,
    pieces: HashMap<String, Vec<u8>>,
}

fn example() -> Example {
    let key = RecoveryKey::generate();
    let (lock_key, code) = (key.lock_key(), key.check_code());
    let mut app = App::new();
    let mut copy = Copy::default();
    app.save(
        &[
            ("orders.db".to_string(), vec![7; 9000]),
            ("log/a".into(), vec![1; 3]),
        ]
        .into(),
    );
    copy.take(&app, &lock_key, PieceLimits::default(), false);
    app.save(&[("orders.db".to_string(), vec![8; 9000])].into());
    copy.take(&app, &lock_key, PieceLimits::default(), false);

    let mut files = PieceWriter::files(&lock_key, Vec::new()).unwrap();
    files
        .whole_file("page.json", 0o644, br#"{"dataFolder":"data"}"#)
        .unwrap();
    files.whole_file("css/a.css", 0o644, b"").unwrap();
    let files = files.finish().unwrap();
    let files_piece = FilesPiece {
        name: name(99),
        bytes: files.len() as u64,
        sha256: hex(&Sha256::digest(&files)),
    };
    copy.pieces.insert(name(99), files);

    let set = SetList {
        format: FORMAT,
        vam_version: "0.1.0".into(),
        set: name(1000),
        list_id: "list-of-the-set".into(),
        written_at: "2026-12-24T18:07:11Z".into(),
        seq: 41,
        apps: vec![name(2000)],
        removed_apps: vec![name(2001)],
        org_sharing: true,
        people: vec![Person {
            user_id: "u-anna".into(),
            username: "anna".into(),
            display_name: Some("Anna".into()),
            namespace: Some("anna".into()),
            tenant_id: "default".into(),
            role: "org_admin".into(),
            password_hash: Some("$argon2id$v=19$m=19456,t=2,p=1$c2FsdA$aGFzaA".into()),
            password_updated_at: Some(1_798_000_000),
            created_at: 1_797_000_000,
            deactivated_at: None,
        }],
    };
    let app_list = AppList {
        format: FORMAT,
        vam_version: "0.1.0".into(),
        set: name(1000),
        app: name(2000),
        list_id: "list-of-the-app".into(),
        written_at: "2026-12-24T18:07:12Z".into(),
        set_seq: 41,
        page: PageFacts {
            page_id: "pg-1".into(),
            owner_user_id: "u-anna".into(),
            path: "apps/orders/page.json".into(),
            title: "Orders".into(),
            size: Some("m".into()),
            refresh_note: None,
            version: 7,
            version_created_at: 1_798_000_100,
            created_at: 1_797_000_100,
            updated_at: 1_798_000_100,
            template_scope: None,
            audience: "users".into(),
            audience_user_ids: vec!["u-ben".into()],
            org_level: None,
            audience_levels: Default::default(),
            approvers: Default::default(),
        },
        workspace: WorkspaceFacts {
            space_id: "sp-1".into(),
            label: "Shop".into(),
            owner_user_id: "u-anna".into(),
            app: Some(SharedApp {
                app_id: "app-1".into(),
                name: "Shop".into(),
                kind: "shared".into(),
                stage: "live".into(),
                owner_user_id: "u-anna".into(),
                created_at: 1_797_000_050,
                deactivated_at: None,
                retention: Some(serde_json::json!({"idleDays": 30})),
            }),
            ref_key: Some("ref:5f2c".into()),
            app_place: false,
        },
        agent: AgentFacts {
            urn: "urn:vam:agent:anna/sales-helper".into(),
            display_name: "Sales helper".into(),
            version: "1.4.0".into(),
            owner_user_id: "u-anna".into(),
            image_ref: Some("vam/python:3".into()),
            vm_size: serde_json::json!({
                "vcpuCount": 1, "memoryMib": 512, "storageGib": 10,
                "networkMode": "NETWORK_MODE_BROKERED",
            }),
            visibility: "org".into(),
            access_mode: "restricted".into(),
            user_ids: vec!["u-anna".into(), "u-ben".into()],
            needs: Needs {
                passwords: vec!["crm-token".into()],
                connections: vec!["linear".into()],
            },
        },
        data_set: DataSetFacts {
            folder: "apps/orders/data".into(),
            created_at: 1_797_000_200_000,
        },
        history: copy.facts.clone(),
        files: PublishedFiles {
            page_version: 7,
            piece: files_piece,
        },
    };
    Example {
        set_bytes: set.make(&lock_key, &code).unwrap(),
        app_bytes: app_list.make(&lock_key, &code).unwrap(),
        key,
        set,
        app: app_list,
        pieces: copy.pieces,
    }
}

fn stored<'a>(bytes: &'a [u8], list_id: &'a str) -> Stored<'a> {
    Stored { bytes, list_id }
}

impl Example {
    fn open_set(&self) -> SetList {
        let stored = stored(&self.set_bytes, &self.set.list_id);
        SetList::open(stored, &self.key, &self.set.set).unwrap()
    }

    fn open_app(&self, bytes: &[u8]) -> Result<AppList, CopyError> {
        let stored = stored(bytes, &self.app.list_id);
        AppList::open(stored, &self.key, &self.set, &self.app.app)
    }

    /// Reads all that the app's list names and answers the newest version's files.
    fn read_all(&self) -> Result<Vec<CopiedVersionFile>, CopyError> {
        let list = self.open_app(&self.app_bytes)?;
        let mut reader = HistoryReader::new();
        for piece in &list.history.pieces {
            let locked = Cursor::new(&self.pieces[&piece.name]);
            reader.add(piece, locked, &self.key, &mut |_, _| Ok(()))?;
        }
        let mut newest = Vec::new();
        for v in &list.history.versions {
            newest = reader.version(v)?.1;
        }
        let files = &list.files.piece;
        read_files(files, Cursor::new(&self.pieces[&files.name]), &self.key)?;
        Ok(newest)
    }
}

#[test]
fn a_forged_swapped_cut_or_changed_file_is_refused() {
    let e = example();
    assert_eq!(e.open_set(), e.set);
    assert_eq!(e.read_all().unwrap().len(), 1);
    let (lock_key, code) = (e.key.lock_key(), e.key.check_code());

    // The wrong key, and the right lock with another signature, are told apart.
    let other = RecoveryKey::generate();
    let set_list = stored(&e.set_bytes, &e.set.list_id);
    let wrong = SetList::open(set_list, &other, &e.set.set);
    assert!(matches!(wrong, Err(CopyError::WrongKey)));
    let forged = e.app.make(&lock_key, &other.check_code()).unwrap();
    assert!(matches!(e.open_app(&forged), Err(CopyError::NotSigned)));

    // A list moved to another set, app or header, and one kind of list as the other.
    let wrong_place = |r: Result<AppList, CopyError>| {
        assert!(matches!(r, Err(CopyError::WrongPlace)), "{r:?}");
    };
    let app_list = stored(&e.app_bytes, &e.app.list_id);
    wrong_place(AppList::open(app_list, &e.key, &e.set, &name(3)));
    let elsewhere = SetList {
        set: name(4),
        ..e.set.clone()
    };
    wrong_place(AppList::open(app_list, &e.key, &elsewhere, &e.app.app));
    let old_header = stored(&e.app_bytes, "another-list");
    wrong_place(AppList::open(old_header, &e.key, &e.set, &e.app.app));
    let set_list = stored(&e.set_bytes, &e.set.list_id);
    let moved = SetList::open(set_list, &e.key, &name(4));
    assert!(matches!(moved, Err(CopyError::WrongPlace)));
    let as_app = AppList::open(set_list, &e.key, &e.set, &e.app.app);
    assert!(matches!(as_app, Err(CopyError::NotSigned)));
    let as_set = SetList::open(app_list, &e.key, &e.set.set);
    assert!(matches!(as_set, Err(CopyError::NotSigned)));

    // A deleted app, folder names that aren't ours, and a later format.
    let removed = SetList {
        removed_apps: vec![e.app.app.clone()],
        ..e.set.clone()
    };
    let deleted = AppList::open(app_list, &e.key, &removed, &e.app.app);
    assert!(matches!(deleted, Err(CopyError::RemovedApp)));
    for bad in [
        "..",
        "",
        "ABCDEF0123456789ABCDEF0123456789",
        "../../etc/passwd",
    ] {
        let mut list = e.app.clone();
        list.history.pieces[0].name = bad.into();
        wrong_place(e.open_app(&list.make(&lock_key, &code).unwrap()));
        let mut list = e.set.clone();
        list.apps.push(bad.into());
        let bytes = list.make(&lock_key, &code).unwrap();
        let opened = SetList::open(stored(&bytes, &list.list_id), &e.key, &list.set);
        assert!(matches!(opened, Err(CopyError::WrongPlace)));
    }
    // Whoever broke into the machine can sign a list, so its paths are checked too.
    for bad in ["", "/etc", "../other", "apps/../../x", "apps//x"] {
        let mut list = e.app.clone();
        list.page.path = bad.into();
        wrong_place(e.open_app(&list.make(&lock_key, &code).unwrap()));
        let mut list = e.app.clone();
        list.data_set.folder = bad.into();
        wrong_place(e.open_app(&list.make(&lock_key, &code).unwrap()));
    }
    let later = AppList {
        format: FORMAT + 1,
        vam_version: "9.0.0".into(),
        ..e.app.clone()
    };
    let later = e.open_app(&later.make(&lock_key, &code).unwrap());
    let newer =
        matches!(&later, Err(CopyError::NewerFormat { vam_version, .. }) if vam_version == "9.0.0");
    assert!(newer, "{later:?}");

    // One flipped byte anywhere in a list, and a list cut anywhere.
    for at in (0..e.app_bytes.len()).step_by(7) {
        let mut bytes = e.app_bytes.clone();
        bytes[at] ^= 1;
        assert!(e.open_app(&bytes).is_err(), "byte {at}");
        assert!(e.open_app(&e.app_bytes[..at]).is_err(), "cut at {at}");
    }

    // A piece that isn't the one the list names.
    for piece in e.app.piece_names() {
        let mut other = example();
        let good = e.pieces[piece].clone();
        let mut set_to = |bytes: Vec<u8>, what: &str| {
            other.app = e.app.clone();
            other.pieces.clone_from(&e.pieces);
            other.key = RecoveryKey::parse(e.key.text_for_tests().as_str()).unwrap();
            other.set = e.set.clone();
            other.app_bytes.clone_from(&e.app_bytes);
            other.pieces.insert(piece.to_string(), bytes);
            assert!(other.read_all().is_err(), "{what}");
        };
        let mut flipped = good.clone();
        flipped[good.len() / 2] ^= 1;
        set_to(flipped, "flipped");
        set_to(good[..good.len() - 1].to_vec(), "cut");
        set_to([good.clone(), vec![0]].concat(), "longer");
        let another = e.app.piece_names().find(|p| *p != piece).unwrap();
        set_to(e.pieces[another].clone(), "another piece");
    }
}

/// Builds a piece by hand, with its right size and checksum, and answers what the reader says.
fn hand_made(records: &[(u8, &str)]) -> Result<(), CopyError> {
    use std::io::Write;
    let key = RecoveryKey::generate();
    let mut out = lock::LockWriter::new(&key.lock_key(), Vec::new()).unwrap();
    for (kind, content) in records {
        out.write_all(&[*kind]).unwrap();
        out.write_all(&(content.len() as u32).to_be_bytes())
            .unwrap();
        out.write_all(content.as_bytes()).unwrap();
    }
    let bytes = out.finish().unwrap();
    let piece = Piece {
        name: name(1),
        bytes: bytes.len() as u64,
        sha256: hex(&Sha256::digest(&bytes)),
        from: 0,
        to: 1,
    };
    HistoryReader::new().add(&piece, Cursor::new(bytes), &key, &mut |_, _| Ok(()))
}

#[test]
fn a_signed_piece_with_wrong_records_is_refused() {
    let head = r#"{"format":1,"kind":"history","from":0,"to":1}"#;
    let version = r#"{"n":1,"atMs":0,"cause":"press","who":"a","press":null,"appVersion":null,"totalBytes":0,"checksum":"0000000000000000000000000000000000000000000000000000000000000000"}"#;
    let file =
        |path: &str| format!(r#"{{"path":"{path}","fromN":1,"size":0,"mode":420,"gone":false}}"#);
    let end = |counts: &str| format!(r#"{{"counts":{counts}}}"#);
    let good = [
        (b'H', head),
        (b'V', version),
        (b'F', &file("a/b")),
        (b'E', &end(r#"{"V":1,"F":1}"#)),
    ];
    hand_made(&good).unwrap();
    // Cut at every record, although size and checksum fit.
    for n in 0..good.len() {
        assert!(hand_made(&good[..n]).is_err(), "cut at {n}");
    }
    let with_path = |path: &str| {
        let file = file(path);
        let all = [good[0], good[1], (b'F', file.as_str()), good[3]];
        hand_made(&all)
    };
    for bad in ["/etc/passwd", "../a", "a/../b", "a//b", "", ".", "a/."] {
        assert!(matches!(with_path(bad), Err(CopyError::BadPath)), "{bad}");
    }
    let after_end = [good.as_slice(), &[good[1]]].concat();
    assert!(hand_made(&after_end).is_err());
    let wrong_count = end(r#"{"V":2,"F":1}"#);
    assert!(hand_made(&[good[0], good[1], good[2], (b'E', &wrong_count)]).is_err());
    let missing_block = r#"{"path":"a","idx":0,"fromN":1,"block":"0000000000000000000000000000000000000000000000000000000000000000"}"#;
    let end = end(r#"{"V":1,"P":1}"#);
    let all = [
        good[0],
        good[1],
        (b'P', missing_block),
        (b'E', end.as_str()),
    ];
    assert!(hand_made(&all).is_err());
}

#[test]
fn an_older_people_list_is_refused() {
    let e = example();
    let older = SetList {
        seq: e.app.set_seq - 1,
        ..e.set.clone()
    };
    let list = stored(&e.app_bytes, &e.app.list_id);
    let opened = AppList::open(list, &e.key, &older, &e.app.app);
    assert!(matches!(opened, Err(CopyError::OlderPeople)));
}

#[test]
fn a_note_of_another_set_or_key_is_no_note() {
    let code = RecoveryKey::generate().check_code();
    let note = TakeOver::new(&name(1), &name(2), "2026-12-24T18:07:11Z", &code);
    let bytes = serde_json::to_vec(&note).unwrap();
    assert_eq!(TakeOver::read(&bytes, &name(1), &code), Some(note.clone()));
    assert_eq!(TakeOver::read(&bytes, &name(3), &code), None);
    let other = RecoveryKey::generate().check_code();
    assert_eq!(TakeOver::read(&bytes, &name(1), &other), None);
    let forged = TakeOver {
        by: name(5),
        ..note
    };
    let forged = serde_json::to_vec(&forged).unwrap();
    assert_eq!(TakeOver::read(&forged, &name(1), &code), None);
}

#[test]
fn a_recovery_key_is_never_printed_and_forgives_how_it_is_typed() {
    let key = RecoveryKey::generate();
    let text = key.text_for_tests();
    assert!(text.starts_with(RECOVERY_KEY_PREFIX));
    assert_eq!(
        format!("{key:?} {:?}", key.check_code()),
        "RecoveryKey(..) CheckCode(..)"
    );
    let typed = [" ", &text[..20].to_lowercase(), " ", &text[20..], "\n"].concat();
    let again = RecoveryKey::parse(&typed).unwrap();
    assert_eq!(again.lock_key(), key.lock_key());
    assert!(RecoveryKey::parse(&text[..text.len() - 1]).is_none());
    assert!(LockKey::parse(&text).is_none());
    assert!(LockKey::parse(&key.lock_key().to_string().to_uppercase()).is_none());
}

fn example_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/copy-format-1")
}

/// Writes the fixed example. Only for a new format: `cargo test -p vam-storage -- --ignored
/// make_the_fixed_example`, then move it to a folder of its own. The one of format 1 stays.
#[test]
#[ignore = "writes files into the repository"]
fn make_the_fixed_example() {
    let e = example();
    let dir = example_dir();
    std::fs::create_dir_all(&dir).unwrap();
    let write = |file: &str, bytes: &[u8]| std::fs::write(dir.join(file), bytes).unwrap();
    let json = |file: &str, value: serde_json::Value| {
        write(file, format!("{value:#}\n").as_bytes());
    };
    write(
        "recovery-key.txt",
        format!("{}\n", e.key.text_for_tests()).as_bytes(),
    );
    write(
        "check-code.txt",
        format!("{}\n", e.key.check_code().to_hex()).as_bytes(),
    );
    write("set-list", &e.set_bytes);
    json("set-list.json", serde_json::to_value(&e.set).unwrap());
    write("app-list", &e.app_bytes);
    json("app-list.json", serde_json::to_value(&e.app).unwrap());
    for (name, bytes) in &e.pieces {
        write(name, bytes);
    }
    let note = TakeOver::new(
        &e.set.set,
        &name(1001),
        "2026-12-24T19:00:00Z",
        &e.key.check_code(),
    );
    json("taken-over", serde_json::to_value(&note).unwrap());
}

/// Copies that were made once with this format have to open for ever.
#[test]
fn the_fixed_example_opens() {
    let dir = example_dir();
    let read = |file: &str| std::fs::read(dir.join(file)).unwrap();
    let text = |file: &str| String::from_utf8(read(file)).unwrap().trim().to_string();
    let key = RecoveryKey::parse(&text("recovery-key.txt")).unwrap();
    let code = key.check_code();
    assert_eq!(code.to_hex(), text("check-code.txt"));
    // The `vam` command has the same name in its own test.
    assert_eq!(
        key.lock_key().check_code_name(),
        "copies/check-c113e1c14efe8c97"
    );
    let json = |file: &str| serde_json::from_slice::<serde_json::Value>(&read(file)).unwrap();

    let set: SetList = serde_json::from_value(json("set-list.json")).unwrap();
    let app: AppList = serde_json::from_value(json("app-list.json")).unwrap();
    // Nothing is lost or renamed on the way through this build's types.
    assert_eq!(serde_json::to_value(&set).unwrap(), json("set-list.json"));
    assert_eq!(serde_json::to_value(&app).unwrap(), json("app-list.json"));
    let mut e = Example {
        key,
        set_bytes: read("set-list"),
        app_bytes: read("app-list"),
        pieces: HashMap::new(),
        set,
        app,
    };
    assert_eq!(e.open_set(), e.set);
    assert_eq!(e.open_app(&e.app_bytes).unwrap(), e.app);
    let names: Vec<String> = e.app.piece_names().map(str::to_string).collect();
    e.pieces = names.into_iter().map(|n| (n.clone(), read(&n))).collect();
    let newest = e.read_all().unwrap();
    assert_eq!((newest.len(), newest[0].size), (1, 9000));
    let note = TakeOver::read(&read("taken-over"), &e.set.set, &code).unwrap();
    assert_eq!(note.by, name(1001));
}

/// The longest wait of a save while a big history is read for a copy (DS-R621). The orchestrator
/// measures presses; this one is about the file alone.
#[test]
fn a_big_read_never_holds_the_history_for_long() {
    let mut app = App::new();
    let mut rng = Rng(7);
    let big: Vec<u8> = (0..60 * 1024 * 1024 / 8)
        .flat_map(|_| rng.next().to_le_bytes())
        .collect();
    app.save(&[("big".to_string(), big)].into());
    let store = app.store.clone();
    let key = RecoveryKey::generate().lock_key();
    let reader = std::thread::spawn(move || {
        let mut history = store.open("a", WAIT).unwrap();
        let mut source = history.copy_after(0, PieceLimits::default()).unwrap();
        let Next::Piece { from, to } = source.next() else {
            panic!()
        };
        let mut piece = PieceWriter::history(&key, std::io::sink(), from, to).unwrap();
        source.write(to, &mut piece).unwrap();
    });
    // What a save asks for: the file for itself, for a moment.
    let path = app.dir.path().join("d/data-sets/a.db");
    let conn = rusqlite::Connection::open(path).unwrap();
    conn.busy_timeout(WAIT).unwrap();
    let (mut longest, mut looks) = (Duration::ZERO, 0);
    while !reader.is_finished() {
        let began = Instant::now();
        conn.execute_batch("BEGIN EXCLUSIVE; ROLLBACK").unwrap();
        longest = longest.max(began.elapsed());
        looks += 1;
        std::thread::sleep(Duration::from_millis(3));
    }
    reader.join().unwrap();
    println!("{looks} looks, longest wait {longest:?}");
    assert!(looks > 5);
    // 100 ms is the rule; a busy test machine gets some room on top.
    assert!(longest < Duration::from_millis(400), "{longest:?}");
}

/// FA-R76: the word of a version that a prepare with changes saved comes back from a copy.
#[test]
fn a_version_of_changed_tables_comes_back_from_the_pieces() {
    let key = RecoveryKey::generate();
    let mut app = App::new();
    app.save(&BTreeMap::from([("app.db".to_string(), b"old".to_vec())]));
    app.put(&BTreeMap::from([("app.db".to_string(), b"new".to_vec())]));
    let facts = VersionFacts {
        cause: Cause::TablesChanged,
        who: "vam".into(),
        press: None,
        ..facts(app.at + 1000)
    };
    let workspace = app.dir.path().join("w");
    let input = DataInput::Folder {
        workspace: &workspace,
        folder: "data",
    };
    app.open().save(&input, &LIMITS, &facts).unwrap();
    let mut copy = Copy::default();
    copy.take(&app, &key.lock_key(), PieceLimits::default(), false);

    let (back, _) = built(&copy, &key);

    let newest = back.open().newest().unwrap();
    assert_eq!(newest.facts, facts);
    assert_eq!(rows(&back.store), rows(&app.store));
}

/// TA-R24: a list says that a workspace is an app's own place, and any other list is as before.
#[test]
fn only_the_list_of_an_app_place_names_it() {
    let mut list = example().app;
    let plain = serde_json::to_value(&list.workspace).unwrap();
    assert!(plain.get("appPlace").is_none(), "{plain}");
    let before: WorkspaceFacts = serde_json::from_value(plain).unwrap();
    assert!(!before.app_place);

    list.workspace.app_place = true;
    let marked = serde_json::to_value(&list.workspace).unwrap();
    assert_eq!(marked["appPlace"], true);
    let read: WorkspaceFacts = serde_json::from_value(marked).unwrap();
    assert_eq!(read, list.workspace);
}

/// The levels of an app's list are left out when there are none, so that the list of an app
/// without them stays as it was (team-apps TA-R61).
#[test]
fn a_list_holds_levels_only_when_there_are_some() {
    let mut page = example().app.page;
    let without = serde_json::to_value(&page).unwrap();
    assert!(without.get("orgLevel").is_none() && without.get("audienceLevels").is_none());
    assert_eq!(
        serde_json::from_value::<PageFacts>(without).unwrap(),
        page.clone()
    );
    page.org_level = Some("look".into());
    page.audience_levels = [("u-ben".to_string(), "use".to_string())].into();
    let with = serde_json::to_value(&page).unwrap();
    assert_eq!(with["orgLevel"], "look");
    assert_eq!(with["audienceLevels"]["u-ben"], "use");
    assert_eq!(
        serde_json::from_value::<PageFacts>(with).unwrap(),
        page.clone()
    );
    // Team-apps TA-R178: a list without the field reads as nobody.
    assert!(serde_json::to_value(&page)
        .unwrap()
        .get("approvers")
        .is_none());
    page.approvers = ["u-ben".to_string()].into();
    let with = serde_json::to_value(&page).unwrap();
    assert_eq!(with["approvers"], serde_json::json!(["u-ben"]));
    assert_eq!(serde_json::from_value::<PageFacts>(with).unwrap(), page);
}
