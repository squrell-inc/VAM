use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io::{self, Read};
use std::os::unix::fs::{symlink, PermissionsExt};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};

use rusqlite::Connection;
use tempfile::{tempdir, TempDir};

use super::disk::Step;
use super::*;
use crate::disk::{Drive9ImageIo, E2fsImageIo};
use crate::error::Drive9Error;
use crate::image_read::{ImageEntry, ImageEntryKind, ImageLimits, ImageVisitor, WalkReport};

const ID: &str = "set-1";
const FOLDER: &str = "apps/bills/data";
const WAIT: Duration = Duration::from_secs(20);
const LIMITS: DataLimits = DataLimits {
    max_bytes: 256 * 1024 * 1024,
    max_entries: 10_000,
};
const HOUR: i64 = 3_600_000;
const DAY: i64 = 24 * HOUR;
/// 2026-12-24 00:00 UTC.
const T0: i64 = 1_798_070_400_000;

type Hook = Box<dyn FnMut(Step) -> io::Result<()>>;

thread_local! {
    static HOOK: RefCell<Option<Hook>> = const { RefCell::new(None) };
}

/// The library calls this at each [`Step`] in test builds.
pub(super) fn step(which: Step) -> io::Result<()> {
    HOOK.with(|h| match h.borrow_mut().as_mut() {
        Some(hook) => hook(which),
        None => Ok(()),
    })
}

/// Runs `body` with a hook on this thread's disk steps.
fn with_hook<T>(hook: impl FnMut(Step) -> io::Result<()> + 'static, body: impl FnOnce() -> T) -> T {
    HOOK.with(|h| *h.borrow_mut() = Some(Box::new(hook)));
    let out = body();
    HOOK.with(|h| *h.borrow_mut() = None);
    out
}

/// The files of a data folder: path to bytes and rights.
type Files = BTreeMap<String, (Vec<u8>, u32)>;

fn files(list: &[(&str, &[u8])]) -> Files {
    list.iter()
        .map(|(p, b)| (p.to_string(), (b.to_vec(), 0o644)))
        .collect()
}

/// `len` bytes that differ per seed and hold no repeated block.
fn noise(seed: u64, len: usize) -> Vec<u8> {
    let mut rng = Rng(seed.wrapping_mul(2_654_435_761) + 1);
    (0..len).map(|_| rng.next() as u8).collect()
}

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

/// An image reader that serves files from memory, in pieces of any size, and can go wrong.
#[derive(Debug, Clone)]
struct FakeImage {
    files: Files,
    piece: usize,
    /// The declared size of this file is off by so many bytes.
    wrong_size: Option<(String, i64)>,
    /// Reading this file fails after so many bytes.
    fail_at: Option<(String, usize)>,
    reads: std::sync::Arc<std::sync::Mutex<Vec<String>>>,
}

impl FakeImage {
    fn new(files: &Files) -> Self {
        Self {
            files: files.clone(),
            piece: usize::MAX,
            wrong_size: None,
            fail_at: None,
            reads: Default::default(),
        }
    }
    fn input(&self) -> DataInput<'_> {
        static NO_LIMITS: std::sync::OnceLock<ImageLimits> = std::sync::OnceLock::new();
        DataInput::Image {
            io: self,
            image: Path::new("unused"),
            limits: NO_LIMITS.get_or_init(ImageLimits::default),
            folder: FOLDER,
        }
    }
}

struct Pieces<'a> {
    bytes: &'a [u8],
    piece: usize,
    fail_after: Option<usize>,
    read: usize,
}

impl Read for Pieces<'_> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let mut n = buf.len().min(self.piece).min(self.bytes.len());
        if let Some(at) = self.fail_after {
            if self.read >= at {
                return Err(io::Error::from_raw_os_error(libc::EIO));
            }
            n = n.min(at - self.read);
        }
        buf[..n].copy_from_slice(&self.bytes[..n]);
        self.bytes = &self.bytes[n..];
        self.read += n;
        Ok(n)
    }
}

impl Drive9ImageIo for FakeImage {
    fn build_image(&self, _: &Path, _: &Path, _: u64) -> Result<(), Drive9Error> {
        Ok(())
    }
    fn walk_image(
        &self,
        _: &Path,
        _: &ImageLimits,
        visitor: &mut dyn ImageVisitor,
    ) -> Result<WalkReport, Drive9Error> {
        let mut entry = |path: String, kind, size, mode, content: Option<&mut dyn Read>| {
            let entry = ImageEntry {
                path,
                kind,
                size,
                mode,
            };
            let wanted = visitor.wants_content(&entry);
            visitor.visit(&entry, content.filter(|_| wanted))
        };
        for dir in ["apps", "apps/bills", FOLDER] {
            entry(dir.to_string(), ImageEntryKind::Dir, 0, 0o755, None)?;
        }
        for (path, (bytes, mode)) in &self.files {
            let mut size = bytes.len() as u64;
            if let Some((_, off)) = self.wrong_size.as_ref().filter(|w| w.0 == *path) {
                size = size.saturating_add_signed(*off);
            }
            let fail = self.fail_at.as_ref().filter(|f| f.0 == *path);
            let mut content = Counted {
                inner: Pieces {
                    bytes,
                    piece: self.piece,
                    fail_after: fail.map(|f| f.1),
                    read: 0,
                },
                path,
                reads: &self.reads,
            };
            let path = format!("{FOLDER}/{path}");
            entry(path, ImageEntryKind::File, size, *mode, Some(&mut content))?;
        }
        Ok(WalkReport::default())
    }
    fn overlay_dir(&self, _: &Path, _: &Path, _: &str) -> Result<(), Drive9Error> {
        Ok(())
    }
}

/// Notes the first read of each file.
struct Counted<'a> {
    inner: Pieces<'a>,
    path: &'a str,
    reads: &'a std::sync::Mutex<Vec<String>>,
}

impl Read for Counted<'_> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if self.inner.read == 0 {
            self.reads.lock().unwrap().push(self.path.to_string());
        }
        self.inner.read(buf)
    }
}

fn facts(at_ms: i64) -> VersionFacts {
    VersionFacts {
        at_ms,
        cause: Cause::Press,
        who: "roshan".into(),
        press: None,
        app_version: None,
    }
}

struct Lab {
    root: TempDir,
    store: HistoryStore,
}

impl Lab {
    fn new() -> Self {
        let root = tempdir().unwrap();
        let store = HistoryStore::new(Drive9Layout::new(root.path()));
        Self { root, store }
    }
    /// A lab whose history holds `versions`, one second apart from `T0` on.
    fn with(versions: &[Files]) -> Self {
        let lab = Self::new();
        lab.create(&versions[0]).unwrap();
        let mut h = lab.open();
        for (i, v) in versions.iter().enumerate().skip(1) {
            let report = save_at(&mut h, v, T0 + i as i64 * 1000).unwrap();
            assert_eq!(report.outcome, SaveOutcome::Added(i as u64 + 1));
        }
        lab
    }
    fn create(&self, files: &Files) -> Result<SaveReport, HistoryError> {
        self.create_id(ID, files)
    }
    fn create_id(&self, id: &str, files: &Files) -> Result<SaveReport, HistoryError> {
        let image = FakeImage::new(files);
        self.store
            .create(id, &image.input(), &LIMITS, &facts(T0), WAIT)
    }
    fn open(&self) -> HistoryFile {
        self.store.open(ID, WAIT).unwrap()
    }
    fn open_err(&self) -> HistoryErrorKind {
        self.store.open(ID, WAIT).unwrap_err().kind
    }
    fn dir(&self) -> PathBuf {
        self.root.path().join("data-sets")
    }
    fn path(&self) -> PathBuf {
        self.dir().join(format!("{ID}.db"))
    }
    /// The names in `data-sets/`.
    fn names(&self) -> Vec<String> {
        names(&self.dir())
    }
    /// Another connection, for damage and locks. Never `fs::read` the file while one is open.
    fn raw(&self) -> Connection {
        Connection::open(self.path()).unwrap()
    }
    fn copy(&self) -> Self {
        let copy = Self::new();
        fs::create_dir(copy.dir()).unwrap();
        fs::copy(self.path(), copy.path()).unwrap();
        copy
    }
    fn target(&self) -> PathBuf {
        self.root.path().join("target")
    }
    /// The files of a kept version, through a real rebuild.
    fn rebuilt(&self, h: &mut HistoryFile, n: u64) -> Files {
        rebuilt(h, n, &self.target()).unwrap()
    }
}

fn names(dir: &Path) -> Vec<String> {
    let mut names: Vec<String> = fs::read_dir(dir)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();
    names
}

fn rebuilt(h: &mut HistoryFile, n: u64, target: &Path) -> Result<Files, HistoryError> {
    h.rebuild(n, target)?;
    let files = read_tree(target);
    fs::remove_dir_all(target).unwrap();
    Ok(files)
}

fn read_tree(root: &Path) -> Files {
    fn walk(dir: &Path, rel: &str, out: &mut Files) {
        for e in fs::read_dir(dir).unwrap() {
            let e = e.unwrap();
            let path = format!("{rel}{}", e.file_name().to_str().unwrap());
            let meta = e.metadata().unwrap();
            if meta.is_dir() {
                walk(&e.path(), &format!("{path}/"), out);
            } else {
                let mode = meta.permissions().mode() & 0o7777;
                out.insert(path, (fs::read(e.path()).unwrap(), mode));
            }
        }
    }
    let mut out = Files::new();
    walk(root, "", &mut out);
    out
}

fn save_at(h: &mut HistoryFile, files: &Files, at: i64) -> Result<SaveReport, HistoryError> {
    h.save(&FakeImage::new(files).input(), &LIMITS, &facts(at))
}

fn numbers(h: &mut HistoryFile) -> Vec<u64> {
    h.versions().unwrap().iter().map(|v| v.number).collect()
}

fn count(conn: &Connection, table: &str) -> i64 {
    conn.query_row(&format!("SELECT count(*) FROM {table}"), [], |r| r.get(0))
        .unwrap()
}

/// A workspace folder with the data folder in it.
fn workspace(files: &Files) -> TempDir {
    let ws = tempdir().unwrap();
    let data = ws.path().join(FOLDER);
    fs::create_dir_all(&data).unwrap();
    for (path, (bytes, mode)) in files {
        let path = data.join(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, bytes).unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(*mode)).unwrap();
    }
    ws
}

fn folder(ws: &TempDir) -> DataInput<'_> {
    DataInput::Folder {
        workspace: ws.path(),
        folder: FOLDER,
    }
}

fn has_mke2fs() -> bool {
    let found = Command::new("mke2fs").arg("-V").output().is_ok();
    if !found {
        eprintln!("Skipping: mke2fs is not installed");
    }
    found
}

/// Saves the same workspace from the folder and from a real ext4 image of it, checks that both give
/// the same version, and answers the files and what was left out.
fn from_both(ws: &TempDir) -> (Files, LeftOut) {
    let lab = Lab::new();
    let out = tempdir().unwrap();
    let image = out.path().join("disk.ext4");
    let io = E2fsImageIo::new();
    io.build_image(ws.path(), &image, 16 * 1024 * 1024).unwrap();
    let from_image = DataInput::Image {
        io: &io,
        image: &image,
        limits: &ImageLimits::default(),
        folder: FOLDER,
    };
    let a = lab
        .store
        .create("image", &from_image, &LIMITS, &facts(T0), WAIT);
    let b = lab
        .store
        .create("folder", &folder(ws), &LIMITS, &facts(T0), WAIT);
    let (a, b) = (a.unwrap(), b.unwrap());
    assert_eq!(a.left_out, b.left_out);
    let checksum = |id: &str| -> Vec<u8> {
        Connection::open(lab.dir().join(format!("{id}.db")))
            .unwrap()
            .query_row("SELECT checksum FROM version", [], |r| r.get(0))
            .unwrap()
    };
    assert_eq!(checksum("image"), checksum("folder"));
    let mut h = lab.store.open("folder", WAIT).unwrap();
    // The other source finds nothing to add.
    let again = h.save(&from_image, &LIMITS, &facts(T0 + 1)).unwrap();
    assert_eq!(again.outcome, SaveOutcome::Unchanged(1));
    (lab.rebuilt(&mut h, 1), a.left_out)
}

// ---- Make and open ----

#[test]
fn create_makes_the_file_with_version_1() {
    let lab = Lab::new();
    let first = files(&[("app.db", &noise(1, 9000)), ("sub/note.txt", b"hello")]);
    let report = lab.create(&first).unwrap();
    assert_eq!(report.outcome, SaveOutcome::Added(1));
    assert_eq!(lab.names(), ["set-1.db"]);
    let mut h = lab.open();
    assert_eq!(numbers(&mut h), [1]);
    assert_eq!(lab.rebuilt(&mut h, 1), first);
    drop(h);

    let before = fs::read(lab.path()).unwrap();
    let again = lab.create(&files(&[("other", b"x")])).unwrap_err();
    assert_eq!(again.kind, HistoryErrorKind::AlreadyExists);
    assert_eq!(fs::read(lab.path()).unwrap(), before);
    assert_eq!(lab.names(), ["set-1.db"]);
}

#[test]
fn two_creators_one_wins_and_the_other_is_told() {
    for round in 0..10u64 {
        let lab = Lab::new();
        let start = std::sync::Barrier::new(2);
        let results: Vec<_> = std::thread::scope(|s| {
            let threads: Vec<_> = (0..2u64)
                .map(|who| {
                    let (lab, start) = (&lab, &start);
                    s.spawn(move || {
                        let mine = files(&[("a", &noise(round * 2 + who, 20_000))]);
                        start.wait();
                        (mine.clone(), lab.create(&mine))
                    })
                })
                .collect();
            threads.into_iter().map(|t| t.join().unwrap()).collect()
        });
        let (won, lost): (Vec<_>, Vec<_>) = results.into_iter().partition(|r| r.1.is_ok());
        assert_eq!((won.len(), lost.len()), (1, 1));
        let told = lost[0].1.as_ref().unwrap_err();
        assert_eq!(told.kind, HistoryErrorKind::AlreadyExists);
        assert_eq!(lab.rebuilt(&mut lab.open(), 1), won[0].0);
        assert_eq!(lab.names(), ["set-1.db"]);
    }
}

#[test]
fn a_failed_create_leaves_no_history() {
    let lab = Lab::new();
    let mut image = FakeImage::new(&files(&[
        ("a", &noise(1, 50_000)),
        ("b", &noise(2, 50_000)),
    ]));
    image.fail_at = Some(("b".into(), 20_000));
    let e = lab
        .store
        .create(ID, &image.input(), &LIMITS, &facts(T0), WAIT)
        .unwrap_err();
    assert!(matches!(
        e.kind,
        HistoryErrorKind::InputUnreadable {
            code: Some(libc::EIO),
            ..
        }
    ));
    assert!(lab.names().is_empty());
    // A failure at the last step before the name is given leaves nothing either.
    let full = |s| match s {
        Step::SyncFile => Err(io::Error::from_raw_os_error(libc::ENOSPC)),
        _ => Ok(()),
    };
    let e = with_hook(full, || lab.create(&files(&[]))).unwrap_err();
    assert!(matches!(e.kind, HistoryErrorKind::DiskFull { .. }));
    assert!(lab.names().is_empty());
    lab.create(&files(&[])).unwrap();
}

#[test]
fn the_next_create_clears_an_unfinished_one() {
    let lab = Lab::new();
    lab.create_id("other", &files(&[])).unwrap();
    for name in [".new-set-1.dead", ".new-set-10.dead"] {
        fs::create_dir(lab.dir().join(name)).unwrap();
        fs::write(lab.dir().join(name).join("history.db"), b"half").unwrap();
    }
    lab.create(&files(&[])).unwrap();
    assert_eq!(lab.names(), [".new-set-10.dead", "other.db", "set-1.db"]);
}

/// Runs `during` in the middle of a create, before the files are read.
struct SlowImage<'a> {
    image: FakeImage,
    during: &'a (dyn Fn() + Send + Sync),
}

impl std::fmt::Debug for SlowImage<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("SlowImage")
    }
}

impl Drive9ImageIo for SlowImage<'_> {
    fn build_image(&self, _: &Path, _: &Path, _: u64) -> Result<(), Drive9Error> {
        Ok(())
    }
    fn walk_image(
        &self,
        image: &Path,
        limits: &ImageLimits,
        visitor: &mut dyn ImageVisitor,
    ) -> Result<WalkReport, Drive9Error> {
        (self.during)();
        self.image.walk_image(image, limits, visitor)
    }
    fn overlay_dir(&self, _: &Path, _: &Path, _: &str) -> Result<(), Drive9Error> {
        Ok(())
    }
}

#[test]
fn clearing_never_touches_a_running_create() {
    let lab = Lab::new();
    let quick = files(&[("a", b"quick")]);
    let work = || -> Vec<String> {
        let all = lab.names().into_iter();
        all.filter(|n| n.starts_with(".new-")).collect()
    };
    let during = || {
        let mine = work();
        assert_eq!(mine.len(), 1);
        lab.create(&quick).unwrap();
        assert_eq!(work(), mine, "the running create lost its work folder");
        assert!(lab.dir().join(&mine[0]).join("history.db").exists());
    };
    let slow = SlowImage {
        image: FakeImage::new(&files(&[("a", b"slow")])),
        during: &during,
    };
    let input = DataInput::Image {
        io: &slow,
        image: Path::new("unused"),
        limits: &ImageLimits::default(),
        folder: FOLDER,
    };
    let e = lab
        .store
        .create(ID, &input, &LIMITS, &facts(T0), WAIT)
        .unwrap_err();
    assert_eq!(e.kind, HistoryErrorKind::AlreadyExists);
    assert_eq!(lab.rebuilt(&mut lab.open(), 1), quick);
    assert_eq!(lab.names(), ["set-1.db"]);
}

#[test]
fn an_id_can_never_leave_the_folder() {
    let lab = Lab::new();
    let long = "a".repeat(65);
    for id in [
        "", ".", "..", "../x", "a/b", "a.b", "a b", "é", "a\0", &long,
    ] {
        let e = lab.create_id(id, &files(&[])).unwrap_err();
        assert_eq!(e.kind, HistoryErrorKind::BadId);
        let e = lab.store.open(id, WAIT).unwrap_err();
        assert_eq!(e.kind, HistoryErrorKind::BadId);
    }
    assert!(names(lab.root.path()).is_empty(), "the disk was touched");
    for id in ["a", "A-z_09", &long[..64]] {
        lab.create_id(id, &files(&[])).unwrap();
    }
}

const UMASK_CHILD: &str = "VAM_HISTORY_UMASK_CHILD";

/// Not a test of its own: the body of the next test, in a process with its own umask.
#[test]
fn umask_child() {
    if std::env::var_os(UMASK_CHILD).is_none() {
        return;
    }
    let lab = Lab::new();
    let mode = |p: &Path| fs::metadata(p).unwrap().permissions().mode() & 0o7777;
    fs::set_permissions(lab.root.path(), fs::Permissions::from_mode(0o755)).unwrap();
    lab.create(&files(&[("a", b"1")])).unwrap();
    assert_eq!(mode(&lab.dir()), 0o700);
    assert_eq!(mode(&lab.path()), 0o600);
    let h = lab.open();
    h.conn.execute_batch("BEGIN IMMEDIATE").unwrap();
    h.conn.execute("UPDATE version SET who = 'x'", []).unwrap();
    assert_eq!(mode(&lab.dir().join("set-1.db-journal")), 0o600);
    h.conn.execute_batch("ROLLBACK").unwrap();
    println!("umask child done");
}

#[test]
fn folder_file_and_journal_are_host_only() {
    for umask in ["000", "022", "077", "277"] {
        let out = Command::new("sh")
            .arg("-c")
            .arg(format!("umask {umask}; exec \"$0\" \"$@\""))
            .arg(std::env::current_exe().unwrap())
            .args(["--exact", "history_file::tests::umask_child", "--nocapture"])
            .env(UMASK_CHILD, "1")
            .output()
            .unwrap();
        let text = String::from_utf8_lossy(&out.stdout);
        assert!(
            out.status.success() && text.contains("umask child done"),
            "umask {umask}: {text} {}",
            String::from_utf8_lossy(&out.stderr)
        );
    }
}

#[test]
fn opening_a_missing_history_is_an_error_and_makes_no_file() {
    let lab = Lab::new();
    assert_eq!(lab.open_err(), HistoryErrorKind::NotFound);
    assert!(names(lab.root.path()).is_empty());
    lab.create_id("other", &files(&[])).unwrap();
    assert_eq!(lab.open_err(), HistoryErrorKind::NotFound);
    assert_eq!(lab.names(), ["other.db"]);
}

#[test]
fn a_newer_format_is_refused_untouched() {
    let lab = Lab::with(&[files(&[("a", b"1")])]);
    lab.raw().execute_batch("PRAGMA user_version=2").unwrap();
    let before = fs::read(lab.path()).unwrap();
    assert_eq!(lab.open_err(), HistoryErrorKind::NewerFormat { format: 2 });
    assert_eq!(fs::read(lab.path()).unwrap(), before);
    assert_eq!(lab.names(), ["set-1.db"]);
}

#[test]
fn an_empty_cut_or_foreign_file_is_damaged_never_an_empty_history() {
    let sound = Lab::with(&[files(&[("a", &noise(1, 30_000))]), files(&[("a", b"2")])]);
    let whole = fs::read(sound.path()).unwrap();
    let sqlite = |sql: &str| {
        let other = tempdir().unwrap();
        let path = other.path().join("x.db");
        Connection::open(&path).unwrap().execute_batch(sql).unwrap();
        fs::read(path).unwrap()
    };
    let changed = |sql: &str| {
        let copy = sound.copy();
        copy.raw().execute_batch(sql).unwrap();
        fs::read(copy.path()).unwrap()
    };
    let mut cases = vec![
        (
            "text",
            b"not a database, but long enough to look at".repeat(40),
        ),
        (
            "foreign",
            sqlite("CREATE TABLE claim(id); INSERT INTO claim VALUES (1)"),
        ),
        (
            "foreign in WAL mode",
            sqlite("PRAGMA journal_mode=WAL; CREATE TABLE claim(id)"),
        ),
        (
            "marked, no tables",
            sqlite(&format!(
                "PRAGMA application_id={APPLICATION_ID}; PRAGMA user_version=1"
            )),
        ),
        ("no version", changed("DELETE FROM version")),
        ("format 0", changed("PRAGMA user_version=0")),
        ("no mark", changed("PRAGMA application_id=0")),
    ];
    for cut in [
        0,
        1,
        50,
        100,
        4095,
        4096,
        whole.len() / 2,
        whole.len() - 4096,
        whole.len() - 1,
    ] {
        cases.push(("cut", whole[..cut].to_vec()));
    }
    for (what, bytes) in cases {
        let lab = sound.copy();
        fs::write(lab.path(), &bytes).unwrap();
        let kind = lab.open_err();
        assert!(
            matches!(kind, HistoryErrorKind::Damaged { .. }),
            "{what} ({} bytes): {kind:?}",
            bytes.len()
        );
        assert_eq!(fs::read(lab.path()).unwrap(), bytes, "{what}: changed");
        assert_eq!(lab.names(), ["set-1.db"], "{what}");
    }
    // A link in place of the file is not followed.
    let lab = sound.copy();
    fs::remove_file(lab.path()).unwrap();
    symlink(sound.path(), lab.path()).unwrap();
    assert!(matches!(lab.open_err(), HistoryErrorKind::Damaged { .. }));
}

// ---- Read the input ----

#[test]
fn an_image_and_a_folder_with_the_same_files_give_the_same_version() {
    if !has_mke2fs() {
        return;
    }
    let mut data = files(&[
        ("app.db", &noise(1, 200_001)),
        ("empty", b""),
        ("one-block", &noise(2, 4096)),
        ("sub/deep/er/file.json", b"{}"),
        ("sub/z", b"z"),
        ("sub.txt", b"sorts between"),
        ("naïve name", b"utf-8"),
    ]);
    data.insert("run.sh".into(), (b"#!/bin/sh".to_vec(), 0o755));
    let ws = workspace(&data);
    // Files outside the data folder never count.
    fs::write(ws.path().join("apps/bills/page.html"), b"page").unwrap();
    fs::write(ws.path().join("apps/bills/data2"), b"no").unwrap();
    let (got, left_out) = from_both(&ws);
    assert_eq!(got, data);
    assert_eq!(left_out, LeftOut::default());
}

#[test]
fn rights_become_755_or_644_from_both() {
    if !has_mke2fs() {
        return;
    }
    let cases = [
        (0o600, 0o644),
        (0o400, 0o644),
        (0o666, 0o644),
        (0o100, 0o755),
        (0o645, 0o755),
        (0o4755, 0o755),
        (0o4644, 0o644),
        (0o1777, 0o755),
    ];
    let mut data = Files::new();
    let mut want = Files::new();
    for (mode, stored) in cases {
        data.insert(format!("m{mode:o}"), (b"x".to_vec(), mode));
        want.insert(format!("m{mode:o}"), (b"x".to_vec(), stored));
    }
    assert_eq!(from_both(&workspace(&data)).0, want);
}

fn mkfifo(path: &Path) {
    assert!(Command::new("mkfifo").arg(path).status().unwrap().success());
}

#[test]
fn links_and_special_files_are_left_out_and_counted() {
    if !has_mke2fs() {
        return;
    }
    let data = files(&[("a", b"1"), ("sub/b", b"2")]);
    let ws = workspace(&data);
    let dir = ws.path().join(FOLDER);
    let outside = tempdir().unwrap();
    fs::write(outside.path().join("secret"), b"secret").unwrap();
    symlink("a", dir.join("link-to-file")).unwrap();
    symlink(outside.path(), dir.join("link-to-folder")).unwrap();
    symlink("nowhere", dir.join("sub/dangling")).unwrap();
    mkfifo(&dir.join("pipe"));
    let _socket = std::os::unix::net::UnixListener::bind(dir.join("sub/socket")).unwrap();
    let (got, left_out) = from_both(&ws);
    assert_eq!(got, data);
    let want = LeftOut {
        links: 3,
        special: 2,
        names: 0,
    };
    assert_eq!(left_out, want);
}

#[test]
fn empty_folders_are_left_out() {
    if !has_mke2fs() {
        return;
    }
    let data = files(&[("a", b"1")]);
    let ws = workspace(&data);
    fs::create_dir_all(ws.path().join(FOLDER).join("none/in/here")).unwrap();
    assert_eq!(from_both(&ws), (data, LeftOut::default()));
}

#[test]
fn odd_names_are_left_out_the_same_from_image_and_folder() {
    use std::os::unix::ffi::OsStrExt;
    if !has_mke2fs() {
        return;
    }
    let data = files(&[("back\\slash", b"1"), ("sub/ok", b"2"), ("...", b"3")]);
    let ws = workspace(&data);
    let dir = ws.path().join(FOLDER);
    for bad in [&b"new\nline"[..], b"sub/del\x7f", b"sub/not-utf8-\xff"] {
        fs::write(dir.join(std::ffi::OsStr::from_bytes(bad)), b"x").unwrap();
    }
    // A refused folder counts once and is not entered.
    fs::create_dir(dir.join("bad\tfolder")).unwrap();
    fs::write(dir.join("bad\tfolder/inner"), b"x").unwrap();
    // The same outside the data folder does not count.
    fs::write(ws.path().join("apps/bills/new\nline"), b"x").unwrap();
    let (got, left_out) = from_both(&ws);
    assert_eq!(got, data);
    assert_eq!(left_out.names, 4);
}

#[test]
fn a_missing_data_folder_never_becomes_an_empty_version() {
    let lab = Lab::with(&[files(&[("a", b"1")])]);
    let mut h = lab.open();
    let real = workspace(&files(&[("a", b"other")]));
    type Break = fn(&Path, &Path);
    let cases: [(&str, Break); 6] = [
        ("missing", |ws, _| {
            fs::remove_dir_all(ws.join(FOLDER)).unwrap();
        }),
        ("all missing", |ws, _| {
            fs::remove_dir_all(ws.join("apps")).unwrap();
        }),
        ("a file", |ws, _| {
            fs::remove_dir_all(ws.join(FOLDER)).unwrap();
            fs::write(ws.join(FOLDER), b"x").unwrap();
        }),
        ("a link", |ws, real| {
            fs::remove_dir_all(ws.join(FOLDER)).unwrap();
            symlink(real.join(FOLDER), ws.join(FOLDER)).unwrap();
        }),
        ("below a link", |ws, real| {
            fs::remove_dir_all(ws.join("apps/bills")).unwrap();
            symlink(real.join("apps/bills"), ws.join("apps/bills")).unwrap();
        }),
        ("below a file", |ws, _| {
            fs::remove_dir_all(ws.join("apps")).unwrap();
            fs::write(ws.join("apps"), b"x").unwrap();
        }),
    ];
    for (what, break_it) in cases {
        let ws = workspace(&files(&[("a", b"2")]));
        break_it(ws.path(), real.path());
        let kind = match what {
            "missing" | "all missing" => HistoryErrorKind::InputMissing,
            _ => HistoryErrorKind::InputReplaced,
        };
        let e = h.save(&folder(&ws), &LIMITS, &facts(T0 + 1)).unwrap_err();
        assert_eq!(e.kind, kind, "{what}");
        if has_mke2fs() {
            let out = tempdir().unwrap();
            let image = out.path().join("disk.ext4");
            let io = E2fsImageIo::new();
            io.build_image(ws.path(), &image, 8 * 1024 * 1024).unwrap();
            let input = DataInput::Image {
                io: &io,
                image: &image,
                limits: &ImageLimits::default(),
                folder: FOLDER,
            };
            let e = h.save(&input, &LIMITS, &facts(T0 + 1)).unwrap_err();
            assert_eq!(e.kind, kind, "{what}, image");
        }
    }
    for odd in ["", "/", "apps/", "../x", "apps/../x", ".vam", ".vam/data"] {
        let input = DataInput::Folder {
            workspace: real.path(),
            folder: odd,
        };
        let e = h.save(&input, &LIMITS, &facts(T0 + 1)).unwrap_err();
        assert_eq!(e.kind, HistoryErrorKind::InputMissing, "{odd}");
    }
    assert_eq!(numbers(&mut h), [1]);
}

#[test]
fn an_existing_empty_folder_is_a_version_with_no_files() {
    let lab = Lab::with(&[files(&[("a", b"1")])]);
    let mut h = lab.open();
    let ws = workspace(&Files::new());
    let report = h.save(&folder(&ws), &LIMITS, &facts(T0 + 1)).unwrap();
    assert_eq!(report.outcome, SaveOutcome::Added(2));
    assert_eq!(h.versions().unwrap()[0].total_bytes, 0);
    assert!(lab.rebuilt(&mut h, 2).is_empty());
    assert_eq!(lab.rebuilt(&mut h, 1), files(&[("a", b"1")]));
}

#[test]
fn input_exactly_at_the_limits_is_saved() {
    let ws = workspace(&files(&[
        ("a", &noise(1, 6000)),
        ("sub/b", &noise(2, 4000)),
    ]));
    symlink("a", ws.path().join(FOLDER).join("link")).unwrap();
    fs::write(ws.path().join(FOLDER).join("bad\nname"), b"x").unwrap();
    // a, sub, sub/b, the link and the refused name.
    let exact = DataLimits {
        max_bytes: 10_000,
        max_entries: 5,
    };
    let lab = Lab::new();
    lab.store
        .create(ID, &folder(&ws), &exact, &facts(T0), WAIT)
        .unwrap();
    let mut h = lab.open();
    let one_less = [
        DataLimits {
            max_bytes: 9_999,
            ..exact
        },
        DataLimits {
            max_entries: 4,
            ..exact
        },
    ];
    let kinds = one_less.map(|l| h.save(&folder(&ws), &l, &facts(T0 + 1)).unwrap_err().kind);
    assert_eq!(kinds[0], HistoryErrorKind::OverBytes { limit: 9_999 });
    assert_eq!(kinds[1], HistoryErrorKind::OverEntries { limit: 4 });

    if has_mke2fs() {
        let out = tempdir().unwrap();
        let image = out.path().join("disk.ext4");
        let io = E2fsImageIo::new();
        io.build_image(ws.path(), &image, 8 * 1024 * 1024).unwrap();
        let input = DataInput::Image {
            io: &io,
            image: &image,
            limits: &ImageLimits::default(),
            folder: FOLDER,
        };
        let same = h.save(&input, &exact, &facts(T0 + 1)).unwrap();
        assert_eq!(same.outcome, SaveOutcome::Unchanged(1));
        let kinds_image = one_less.map(|l| h.save(&input, &l, &facts(T0 + 1)).unwrap_err().kind);
        assert_eq!(kinds_image, kinds);
    }
}

#[test]
fn input_over_a_limit_is_refused_before_the_read() {
    let lab = Lab::with(&[files(&[("a", b"1")])]);
    let mut h = lab.open();
    let data = files(&[("a", &[1; 600]), ("b", &[2; 600]), ("c", &[3; 1])]);
    let image = FakeImage::new(&data);
    let over = DataLimits {
        max_bytes: 1000,
        max_entries: 9,
    };
    let e = h.save(&image.input(), &over, &facts(T0 + 1)).unwrap_err();
    assert_eq!(e.kind, HistoryErrorKind::OverBytes { limit: 1000 });
    assert_eq!(*image.reads.lock().unwrap(), ["a"]);

    let image = FakeImage::new(&data);
    let over = DataLimits {
        max_bytes: 9000,
        max_entries: 2,
    };
    let e = h.save(&image.input(), &over, &facts(T0 + 1)).unwrap_err();
    assert_eq!(e.kind, HistoryErrorKind::OverEntries { limit: 2 });
    assert_eq!(*image.reads.lock().unwrap(), ["a", "b"]);

    // A sparse file far over the limit is refused by its size alone.
    let ws = workspace(&Files::new());
    fs::File::create(ws.path().join(FOLDER).join("huge"))
        .unwrap()
        .set_len(1 << 40)
        .unwrap();
    let start = Instant::now();
    let e = h.save(&folder(&ws), &LIMITS, &facts(T0 + 1)).unwrap_err();
    assert!(matches!(e.kind, HistoryErrorKind::OverBytes { .. }));
    assert!(start.elapsed() < Duration::from_secs(10));
    assert_eq!(numbers(&mut h), [1]);
}

// ---- Save ----

#[test]
fn only_changed_blocks_are_stored() {
    let mut data = files(&[
        ("app.db", &noise(1, 10 * 4096 + 7)),
        ("other", &noise(2, 5000)),
    ]);
    let lab = Lab::with(std::slice::from_ref(&data));
    let mut h = lab.open();
    assert_eq!(count(&h.conn, "block"), 11 + 2);
    let last: i64 = h
        .conn
        .query_row("SELECT min(length(bytes)) FROM block", [], |r| r.get(0))
        .unwrap();
    assert_eq!(last, 7);
    // One byte in block 3, and the short last block grows.
    let app = &mut data.get_mut("app.db").unwrap().0;
    app[3 * 4096 + 5] ^= 1;
    app.push(9);
    save_at(&mut h, &data, T0 + 1).unwrap();
    assert_eq!(count(&h.conn, "block"), 13 + 2);
    let places: Vec<i64> = {
        let mut s = h
            .conn
            .prepare("SELECT idx FROM place WHERE from_n = 2 ORDER BY idx")
            .unwrap();
        let rows = s.query_map([], |r| r.get(0)).unwrap();
        rows.map(Result::unwrap).collect()
    };
    assert_eq!(places, [3, 10]);
    assert_eq!(lab.rebuilt(&mut h, 2), data);
}

#[test]
fn the_size_of_the_pieces_read_does_not_matter() {
    let data = files(&[("a", &noise(1, 20_000)), ("b", &noise(2, 8192)), ("c", b"")]);
    let lab = Lab::with(std::slice::from_ref(&data));
    let mut h = lab.open();
    for piece in [1, 7, 4095, 4096, 4097, 9000] {
        let mut image = FakeImage::new(&data);
        image.piece = piece;
        let report = h.save(&image.input(), &LIMITS, &facts(T0 + 1)).unwrap();
        assert_eq!(report.outcome, SaveOutcome::Unchanged(1), "{piece}");
    }
}

#[test]
fn a_version_keeps_its_whole_record() {
    let lab = Lab::with(&[files(&[("a", b"0")])]);
    let mut h = lab.open();
    let mut want = Vec::new();
    for (i, cause) in Cause::ALL.into_iter().enumerate() {
        let record = VersionFacts {
            at_ms: T0 + 17 + i as i64,
            cause,
            who: format!("person {i}"),
            press: (i % 2 == 0).then(|| format!("press {i}")),
            app_version: (i % 3 == 0).then(|| format!("v{i}")),
        };
        let data = files(&[("a", &noise(i as u64, 5000 + i)), ("b", b"four")]);
        h.save(&FakeImage::new(&data).input(), &LIMITS, &record)
            .unwrap();
        want.push(Version {
            number: i as u64 + 2,
            facts: record,
            total_bytes: 5004 + i as u64,
        });
    }
    want.reverse();
    let got = h.versions().unwrap();
    assert_eq!(got[..want.len()], want);
    assert_eq!(got.last().unwrap().number, 1);
}

#[test]
fn numbers_only_go_up_also_after_thinning() {
    let lab = Lab::with(&[files(&[("a", b"1")])]);
    let mut h = lab.open();
    for i in 2..=5 {
        save_at(&mut h, &files(&[("a", &[i])]), T0).unwrap();
    }
    // Only the newest is left.
    h.thin(T0 + 90 * DAY, u64::MAX).unwrap();
    assert_eq!(numbers(&mut h), [5]);
    let report = save_at(&mut h, &files(&[("a", b"6")]), T0 - DAY).unwrap();
    assert_eq!(report.outcome, SaveOutcome::Added(6));
    assert_eq!(numbers(&mut h), [6, 5]);
}

#[test]
fn an_unchanged_save_adds_no_version_but_still_syncs() {
    let data = files(&[("a", b"1"), ("b", &noise(1, 9000))]);
    let lab = Lab::with(&[data.clone(), files(&[]), data.clone()]);
    let before = fs::read(lab.path()).unwrap();
    let mut h = lab.open();
    let steps = std::rc::Rc::new(RefCell::new(Vec::new()));
    let seen = steps.clone();
    let hook = move |s| {
        seen.borrow_mut().push(s);
        Ok(())
    };
    let report = with_hook(hook, || save_at(&mut h, &data, T0 + 99)).unwrap();
    assert_eq!(report.outcome, SaveOutcome::Unchanged(3));
    assert_eq!(*steps.borrow(), [Step::SyncFolder]);
    let broken = |_| Err(io::Error::from_raw_os_error(libc::EIO));
    let e = with_hook(broken, || save_at(&mut h, &data, T0 + 99)).unwrap_err();
    assert!(matches!(
        e.kind,
        HistoryErrorKind::Io {
            code: Some(libc::EIO),
            ..
        }
    ));
    drop(h);
    assert_eq!(fs::read(lab.path()).unwrap(), before);
}

#[test]
fn a_change_of_rights_alone_is_a_new_version_with_no_blocks() {
    let mut data = files(&[("a", &noise(1, 9000))]);
    let lab = Lab::with(std::slice::from_ref(&data));
    let mut h = lab.open();
    let blocks = count(&h.conn, "block");
    data.get_mut("a").unwrap().1 = 0o755;
    let report = save_at(&mut h, &data, T0 + 1).unwrap();
    assert_eq!(report.outcome, SaveOutcome::Added(2));
    assert_eq!(count(&h.conn, "block"), blocks);
    assert_eq!(lab.rebuilt(&mut h, 2), data);
    assert_eq!(lab.rebuilt(&mut h, 1)["a"].1, 0o644);
}

fn assert_safe(conn: &Connection) {
    let get = |name| pragma(conn, name).unwrap();
    assert_eq!(get("synchronous"), 3, "EXTRA");
    assert_eq!(get("secure_delete"), 1);
    assert_eq!(get("auto_vacuum"), 1, "FULL");
    assert_eq!(get("temp_store"), 2, "MEMORY");
    let mode: String = conn
        .query_row("PRAGMA journal_mode", [], |r| r.get(0))
        .unwrap();
    assert_eq!(mode, "delete");
}

#[test]
fn every_connection_uses_the_safe_settings() {
    let lab = Lab::with(&[files(&[("a", b"1")])]);
    let h = lab.open();
    assert_safe(&h.conn);
    drop(h);
    // The connection that makes the file.
    let new = lab.dir().join("new.db");
    disk::make_private_file(&new).unwrap();
    let mut conn = connect(&new, &Patience::new(WAIT)).unwrap();
    let image = FakeImage::new(&files(&[]));
    write_first_version(&mut conn, &image.input(), &LIMITS, &facts(T0)).unwrap();
    assert_safe(&conn);
    drop(conn);
    // Someone else's change of the lasting settings does not stick.
    lab.raw()
        .query_row("PRAGMA journal_mode=WAL", [], |_| Ok(()))
        .unwrap();
    assert_safe(&lab.open().conn);
}

#[test]
fn create_syncs_the_file_and_both_folders_before_it_answers() {
    let all = [Step::SyncFile, Step::SyncParent, Step::SyncFolder];
    let steps = std::rc::Rc::new(RefCell::new(Vec::new()));
    let seen = steps.clone();
    let lab = Lab::new();
    let path = lab.path();
    let hook = move |s| {
        // The name appears once everything but its own entry is forced.
        assert_eq!(path.exists(), s == Step::SyncFolder);
        seen.borrow_mut().push(s);
        Ok(())
    };
    with_hook(hook, || lab.create(&files(&[("a", b"1")]))).unwrap();
    assert_eq!(*steps.borrow(), all);
    for bad in all {
        let hook = move |s| match s == bad {
            true => Err(io::Error::from_raw_os_error(libc::EIO)),
            false => Ok(()),
        };
        let lab = Lab::new();
        with_hook(hook, || lab.create(&files(&[]))).unwrap_err();
        assert!(lab.names().is_empty(), "{bad:?}: nothing is left");
        lab.create(&files(&[])).unwrap();
    }
}

#[test]
fn a_full_disk_keeps_the_last_good_version() {
    let old = files(&[("a", &noise(1, 40_000)), ("gone", b"x")]);
    let lab = Lab::with(&[files(&[("a", b"1")]), old.clone()]);
    let before = fs::read(lab.path()).unwrap();
    let mut h = lab.open();
    let pages = pragma(&h.conn, "page_count").unwrap();
    for more in [0, 1, 20, 100] {
        h.conn
            .query_row(
                &format!("PRAGMA max_page_count={}", pages + more),
                [],
                |_| Ok(()),
            )
            .unwrap();
        let big = files(&[("a", &noise(2, 3_000_000))]);
        let e = save_at(&mut h, &big, T0 + 9000).unwrap_err();
        assert!(matches!(e.kind, HistoryErrorKind::DiskFull { .. }), "{e}");
        assert_eq!(numbers(&mut h), [2, 1]);
        assert_eq!(lab.names(), ["set-1.db"]);
    }
    assert_eq!(lab.rebuilt(&mut h, 2), old);
    drop(h);
    assert_eq!(fs::read(lab.path()).unwrap(), before);
    assert_eq!(
        save_at(&mut lab.open(), &files(&[]), T0 + 9000)
            .unwrap()
            .outcome,
        SaveOutcome::Added(3)
    );
}

#[test]
fn a_read_error_halfway_leaves_nothing_behind() {
    let lab = Lab::with(&[files(&[("a", b"1")])]);
    let before = fs::read(lab.path()).unwrap();
    let mut h = lab.open();
    let data = files(&[("a", &noise(1, 3_000_000)), ("b", &noise(2, 30_000))]);
    let mut images = Vec::new();
    for at in [0, 1, 4096, 29_999] {
        let mut image = FakeImage::new(&data);
        image.fail_at = Some(("b".into(), at));
        images.push(image);
    }
    for off in [-1, 1, -4096, 4096] {
        let mut image = FakeImage::new(&data);
        image.wrong_size = Some(("b".into(), off));
        images.push(image);
    }
    for image in images {
        let e = h.save(&image.input(), &LIMITS, &facts(T0 + 1)).unwrap_err();
        assert!(
            matches!(e.kind, HistoryErrorKind::InputUnreadable { .. }),
            "{e}"
        );
        assert_eq!(numbers(&mut h), [1]);
        assert_eq!(lab.names(), ["set-1.db"]);
    }
    drop(h);
    assert_eq!(fs::read(lab.path()).unwrap(), before);
}

/// Every kind of damage to version 2, the newest, of [`damageable`].
const DAMAGE: [&str; 17] = [
    "UPDATE version SET at_ms = at_ms + 1 WHERE n = 2",
    "UPDATE version SET who = 'someone' WHERE n = 2",
    "UPDATE version SET cause = 'odd' WHERE n = 2",
    "UPDATE version SET press = 'p' WHERE n = 2",
    "UPDATE version SET total_bytes = 1 WHERE n = 2",
    "UPDATE version SET checksum = zeroblob(32) WHERE n = 2",
    "UPDATE version SET checksum = x'00' WHERE n = 2",
    "UPDATE file SET size = size - 1 WHERE path = 'a'",
    "UPDATE file SET size = 9000000000000000000 WHERE path = 'a'",
    "UPDATE file SET mode = 493 WHERE path = 'a'",
    "UPDATE file SET gone = 1 WHERE path = 'a'",
    "DELETE FROM file WHERE path = 'a'",
    "UPDATE file SET path = 'z' WHERE path = 'a'",
    "DELETE FROM place WHERE path = 'a' AND idx = 1",
    "UPDATE place SET idx = 4000000000000000000 WHERE path = 'a' AND idx = 1",
    "UPDATE place SET block_id = (SELECT block_id FROM place WHERE idx = 0) WHERE idx = 1",
    "DELETE FROM block WHERE id = (SELECT block_id FROM place WHERE path = 'a' AND idx = 1)",
];

const FLIPPED: &str = "UPDATE block SET bytes = CAST(x'ff' || substr(bytes, 2) AS BLOB)
     WHERE id = (SELECT block_id FROM place WHERE path = 'a' AND idx = 1)";

fn damageable() -> Lab {
    Lab::with(&[
        files(&[("b", b"1")]),
        files(&[("a", &noise(1, 10_000)), ("b", b"1")]),
    ])
}

fn is_damaged(e: &HistoryError, version: Option<u64>) -> bool {
    matches!(e.kind, HistoryErrorKind::Damaged { version: v, .. } if version.is_none() || v == version)
}

#[test]
fn a_save_over_a_damaged_newest_version_is_refused() {
    let sound = damageable();
    let same = files(&[("a", &noise(1, 10_000)), ("b", b"1")]);
    let table = |t: &str| format!("DROP TABLE {t}");
    // Without its record, version 2's rows would mix into the next version 2.
    let lost = "DELETE FROM version WHERE n = 2".to_string();
    let all = DAMAGE.iter().map(|s| s.to_string()).chain([lost]);
    let all = all.chain([
        FLIPPED.to_string(),
        table("place"),
        table("block"),
        table("file"),
    ]);
    for sql in all {
        let lab = sound.copy();
        lab.raw().execute_batch(&sql).unwrap();
        let before = fs::read(lab.path()).unwrap();
        let mut h = lab.open();
        for data in [&same, &files(&[("c", b"new")])] {
            let e = save_at(&mut h, data, T0 + 5000).unwrap_err();
            assert!(is_damaged(&e, None), "{sql}: {e}");
        }
        drop(h);
        assert_eq!(fs::read(lab.path()).unwrap(), before, "{sql}");
    }
}

// ---- Rebuild and list ----

/// One random step in the life of a data folder.
fn mutate(rng: &mut Rng, data: &mut Files) {
    for _ in 0..=rng.below(3) {
        let name = format!("f{}", rng.below(8));
        let name = match rng.below(3) {
            0 => format!("sub/{name}"),
            _ => name,
        };
        let sizes = [0, 1, 100, 4095, 4096, 4097, 8192, 20_000, 40_960];
        let size = sizes[rng.below(9) as usize];
        match rng.below(8) {
            0 | 1 => {
                data.insert(name, (noise(rng.next(), size), 0o644));
            }
            2 => {
                data.remove(&name);
            }
            3 => {
                if let Some(f) = data.remove(&name) {
                    data.insert(format!("{name}-moved"), f);
                }
            }
            4 => {
                if let Some(f) = data.get_mut(&name) {
                    f.0.truncate(size);
                }
            }
            5 => {
                if let Some(f) = data.get_mut(&name) {
                    f.1 ^= 0o755 ^ 0o644;
                }
            }
            6 => {
                if let Some(f) = data.get_mut(&name) {
                    f.0.resize(f.0.len() + size, 7);
                }
            }
            _ => {
                if let Some(f) = data.get_mut(&name).filter(|f| !f.0.is_empty()) {
                    let at = rng.below(f.0.len() as u64) as usize;
                    f.0[at] ^= 0x55;
                }
            }
        }
    }
}

/// A history of about `steps` random versions with the given times, and what each held.
fn random_history(seed: u64, times: &[i64]) -> (Lab, BTreeMap<u64, Files>) {
    let mut rng = Rng(seed);
    let mut data = files(&[("f0", &noise(seed, 30_000)), ("sub/f1", b"start")]);
    let lab = Lab::with(std::slice::from_ref(&data));
    let mut held = BTreeMap::from([(1, data.clone())]);
    let mut h = lab.open();
    for at in times {
        mutate(&mut rng, &mut data);
        if let SaveOutcome::Added(n) = save_at(&mut h, &data, *at).unwrap().outcome {
            held.insert(n, data.clone());
        }
    }
    drop(h);
    (lab, held)
}

fn assert_exact(lab: &Lab, h: &mut HistoryFile, held: &BTreeMap<u64, Files>) {
    let mut kept = numbers(h);
    kept.reverse();
    assert_eq!(kept, held.keys().copied().collect::<Vec<_>>());
    for (n, files) in held {
        assert!(lab.rebuilt(h, *n) == *files, "version {n} differs");
    }
}

#[test]
fn every_version_of_a_random_history_rebuilds_exactly() {
    for seed in 1..=4 {
        let times: Vec<i64> = (0..60).map(|i| T0 + i).collect();
        let (lab, held) = random_history(seed, &times);
        assert!(held.len() > 25);
        assert_exact(&lab, &mut lab.open(), &held);
    }
}

#[test]
fn a_very_deep_and_long_path_comes_back() {
    // Longer than the 4096 bytes that Linux takes as one path.
    let deep = vec!["d".repeat(250); 20].join("/");
    let mut data = files(&[("a", b"1"), ("z", b"3")]);
    data.insert(format!("{deep}/end"), (b"2".to_vec(), 0o755));
    data.insert(format!("{}/other", &deep[..501]), (b"4".to_vec(), 0o644));
    let lab = Lab::with(std::slice::from_ref(&data));
    let mut h = lab.open();
    let target = lab.root.path().join("ws").join(FOLDER);
    fs::create_dir_all(target.parent().unwrap()).unwrap();
    h.rebuild(1, &target).unwrap();
    // The library's own reader finds the same files there.
    let input = DataInput::Folder {
        workspace: &lab.root.path().join("ws"),
        folder: FOLDER,
    };
    let report = h.save(&input, &LIMITS, &facts(T0 + 1)).unwrap();
    assert_eq!(report.outcome, SaveOutcome::Unchanged(1));
}

#[test]
fn deleted_then_made_again_shows_no_old_bytes() {
    let first = files(&[("a", &noise(1, 12_000)), ("b", b"b")]);
    let versions = [
        first.clone(),
        files(&[("b", b"b")]),
        files(&[("a", b"new"), ("b", b"b")]),
        files(&[("a", &[&b"new"[..], &[0; 9000]].concat()), ("b", b"b")]),
        first,
    ];
    let lab = Lab::with(&versions);
    let mut h = lab.open();
    for (i, want) in versions.iter().enumerate() {
        assert_eq!(
            lab.rebuilt(&mut h, i as u64 + 1),
            *want,
            "version {}",
            i + 1
        );
    }
}

#[test]
fn shrunk_then_grown_shows_no_old_bytes() {
    let long = noise(1, 20_000);
    let versions = [
        files(&[("a", &long)]),
        files(&[("a", &long[..5000])]),
        files(&[("a", &[&long[..5000], &[0; 15_000]].concat())]),
        files(&[("a", b"")]),
        files(&[("a", &long)]),
    ];
    let lab = Lab::with(&versions);
    let mut h = lab.open();
    for (i, want) in versions.iter().enumerate() {
        assert_eq!(
            lab.rebuilt(&mut h, i as u64 + 1),
            *want,
            "version {}",
            i + 1
        );
    }
}

#[test]
fn the_target_appears_only_when_complete() {
    let data = files(&[("a", &noise(1, 9000)), ("sub/b", b"b")]);
    let lab = Lab::with(std::slice::from_ref(&data));
    let mut h = lab.open();
    let target = lab.target();
    let seen = std::rc::Rc::new(RefCell::new(0));
    let (at, count) = (target.clone(), seen.clone());
    let hook = move |_| {
        assert!(!at.exists());
        *count.borrow_mut() += 1;
        Ok(())
    };
    with_hook(hook, || h.rebuild(1, &target)).unwrap();
    assert_eq!(*seen.borrow(), 5, "4 blocks and the last step");
    assert_eq!(read_tree(&target), data);
    assert_eq!(names(lab.root.path()), ["data-sets", "target"]);
    let mode = fs::metadata(&target).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode, 0o755);
}

#[test]
fn an_existing_target_is_refused_untouched() {
    let lab = Lab::with(&[files(&[("a", b"1")])]);
    let mut h = lab.open();
    let target = lab.target();
    fs::create_dir(&target).unwrap();
    fs::write(target.join("mine"), b"x").unwrap();
    let e = h.rebuild(1, &target).unwrap_err();
    assert_eq!(e.kind, HistoryErrorKind::TargetExists);
    assert_eq!(names(&target), ["mine"]);
    fs::remove_dir_all(&target).unwrap();
    // An empty folder made during the rebuild, which a plain rename would replace.
    let at = target.clone();
    let hook = move |s| match s {
        Step::PublishTarget => fs::create_dir(&at),
        _ => Ok(()),
    };
    let e = with_hook(hook, || h.rebuild(1, &target)).unwrap_err();
    assert_eq!(e.kind, HistoryErrorKind::TargetExists);
    assert!(names(&target).is_empty());
    assert_eq!(names(lab.root.path()), ["data-sets", "target"]);
}

#[test]
fn a_full_disk_during_a_rebuild_leaves_no_target() {
    let lab = Lab::with(&[files(&[("a", &noise(1, 40_000)), ("b", b"b")])]);
    let mut h = lab.open();
    for fail_at in [0, 5, 10] {
        let mut writes = 0;
        let hook = move |_| {
            writes += 1;
            match writes > fail_at {
                true => Err(io::Error::from_raw_os_error(libc::ENOSPC)),
                false => Ok(()),
            }
        };
        let e = with_hook(hook, || h.rebuild(1, &lab.target())).unwrap_err();
        assert!(matches!(e.kind, HistoryErrorKind::DiskFull { .. }));
        assert_eq!(names(lab.root.path()), ["data-sets"]);
    }
}

fn assert_rebuild_damaged(sound: &Lab, sql: &str) {
    let lab = sound.copy();
    lab.raw().execute_batch(sql).unwrap();
    let mut h = lab.open();
    let e = h.rebuild(2, &lab.target()).unwrap_err();
    assert!(is_damaged(&e, Some(2)), "{sql}: {e}");
    assert_eq!(names(lab.root.path()), ["data-sets"], "{sql}");
}

#[test]
fn one_flipped_byte_in_a_block_is_damaged() {
    let sound = damageable();
    assert_rebuild_damaged(&sound, FLIPPED);
    let resized = "UPDATE block SET bytes = CAST(bytes || x'00' AS BLOB)";
    assert_rebuild_damaged(&sound, resized);
    // Also straight in the file, below SQLite.
    let lab = sound.copy();
    let mut raw = fs::read(lab.path()).unwrap();
    let needle = &noise(1, 10_000)[5000..5032];
    let at = raw.windows(32).position(|w| w == needle).unwrap();
    raw[at] ^= 1;
    fs::write(lab.path(), raw).unwrap();
    let mut h = lab.open();
    let e = h.rebuild(2, &lab.target()).unwrap_err();
    assert!(is_damaged(&e, Some(2)), "{e}");
    assert_eq!(names(lab.root.path()), ["data-sets"]);
    // The version without that block is still good.
    assert_eq!(lab.rebuilt(&mut h, 1), files(&[("b", b"1")]));
}

#[test]
fn a_missing_or_wrong_row_is_damaged() {
    let sound = damageable();
    for sql in DAMAGE {
        assert_rebuild_damaged(&sound, sql);
    }
}

#[test]
fn a_stored_path_that_leaves_the_folder_is_damaged() {
    let sound = damageable();
    for bad in [
        "../a",
        "/etc/a",
        "x/../a",
        "x//a",
        "",
        "a\n",
        "b/below-a-file",
    ] {
        let lab = sound.copy();
        let raw = lab.raw();
        for table in ["file", "place"] {
            let sql = format!("UPDATE {table} SET path = ?1 WHERE path = 'a'");
            raw.execute(&sql, [bad]).unwrap();
        }
        // The version's checksum fits the bad path, so only the check of the path can catch it.
        let mut content = load_version(&sound.open().conn, 2).unwrap().1;
        let moved = content.remove("a").unwrap();
        content.insert(bad.to_string(), moved);
        let version = sound.open().versions().unwrap().remove(0);
        let checksum = VersionDigest::of(&version, &content);
        raw.execute("UPDATE version SET checksum = ?1 WHERE n = 2", [checksum])
            .unwrap();
        drop(raw);
        let e = lab.open().rebuild(2, &lab.target()).unwrap_err();
        assert!(is_damaged(&e, Some(2)), "{bad:?}: {e}");
        assert_eq!(names(lab.root.path()), ["data-sets"], "{bad:?}");
    }
}

#[test]
fn a_version_can_reuse_old_blocks_and_outlive_their_first_version() {
    let (one, two) = (noise(1, 10_000), noise(2, 10_000));
    let lab = Lab::with(&[files(&[("a", &one)]), files(&[("a", &two)])]);
    let blocks = count(&lab.raw(), "block");
    // Version 3 points at version 1's blocks, as going back will.
    let mut h = lab.open();
    let (_, old) = load_version(&h.conn, 1).unwrap();
    let version = Version {
        number: 3,
        facts: facts(T0 + 2 * DAY),
        total_bytes: 10_000,
    };
    let checksum = VersionDigest::of(&version, &old);
    h.conn
        .execute_batch(
            "INSERT INTO place SELECT path, idx, 3, block_id FROM place WHERE from_n = 1;
             INSERT INTO file SELECT path, 3, size, mode, gone FROM file WHERE from_n = 1;",
        )
        .unwrap();
    h.conn
        .execute(
            "INSERT INTO version VALUES (3, ?1, 'press', 'roshan', NULL, NULL, 10000, ?2)",
            params![version.facts.at_ms, checksum],
        )
        .unwrap();
    for (n, want) in [(1, &one), (2, &two), (3, &one)] {
        assert_eq!(lab.rebuilt(&mut h, n)["a"].0, *want, "version {n}");
    }
    let report = h.thin(T0 + 60 * DAY, u64::MAX).unwrap();
    assert_eq!(report.removed, [1, 2]);
    assert_eq!(count(&h.conn, "block"), blocks / 2);
    assert_eq!(lab.rebuilt(&mut h, 3)["a"].0, one);
    // The next save builds on them.
    let report = save_at(&mut h, &files(&[("a", &one)]), T0 + 61 * DAY).unwrap();
    assert_eq!(report.outcome, SaveOutcome::Unchanged(3));
}

#[test]
fn listing_works_when_every_block_is_damaged() {
    let lab = damageable();
    let want = lab.open().versions().unwrap();
    lab.raw()
        .execute_batch("UPDATE block SET bytes = x'00', sha = x'00'")
        .unwrap();
    let mut h = lab.open();
    assert_eq!(h.versions().unwrap(), want);
    assert_eq!(numbers(&mut h), [2, 1]);
    assert!(is_damaged(
        &h.rebuild(1, &lab.target()).unwrap_err(),
        Some(1)
    ));
}

#[test]
fn a_version_that_is_not_kept_is_gone() {
    let lab = Lab::with(&[files(&[("a", b"1")]), files(&[("a", b"2")])]);
    let mut h = lab.open();
    h.thin(T0 + 60 * DAY, u64::MAX).unwrap();
    for n in [0, 1, 3, u64::MAX >> 1, u64::MAX] {
        let e = h.rebuild(n, &lab.target()).unwrap_err();
        assert_eq!(e.kind, HistoryErrorKind::VersionGone { version: n });
    }
    assert_eq!(names(lab.root.path()), ["data-sets"]);
}

// ---- Thin ----

#[test]
fn thinning_keeps_by_the_table_at_every_boundary() {
    let kept = |versions: &[(u64, i64)], now| {
        let kept = kept_versions(versions, now);
        kept.into_iter().collect::<Vec<_>>()
    };
    // Each pair shares a clock hour; the last entry is the newest and sits far away.
    let now = T0 + 40 * DAY;
    let newest = (99, now);
    let pair = |age: i64| [(1, now - age), (2, now - age + 1), newest];
    // `now` is a full hour, so an age of exactly N hours starts a clock hour.
    assert_eq!(kept(&pair(DAY), now), [1, 2, 99], "exactly 24 hours");
    // 24 hours and 1 ms is the last ms of the hour before.
    let edge = [(1, now - DAY - 2), (2, now - DAY - 1), newest];
    assert_eq!(kept(&edge, now), [2, 99], "past 24 hours");
    assert_eq!(
        kept(&[(1, now - DAY - 1), (2, now - DAY), newest], now),
        [1, 2, 99]
    );
    // An hour counts its younger versions too: 1 is past 24 hours, 2 is not, same hour.
    let half = now + HOUR / 2;
    let split = [(1, half - DAY - 1), (2, half - DAY), newest];
    assert_eq!(kept(&split, half), [2, 99]);

    let week = [(1, now - 7 * DAY), (2, now - 7 * DAY + HOUR), newest];
    assert_eq!(kept(&week, now), [1, 2, 99], "exactly 7 days");
    let past = [
        (1, now - 7 * DAY - 2 * HOUR),
        (2, now - 7 * DAY - HOUR),
        (3, now - 7 * DAY - 1),
        newest,
    ];
    assert_eq!(kept(&past, now), [3, 99], "past 7 days, one a day");
    let noon = now + DAY / 2;
    let split = [(1, noon - 7 * DAY - 1), (2, noon - 7 * DAY + HOUR), newest];
    assert_eq!(
        kept(&split, noon),
        [2, 99],
        "a day counts its younger versions"
    );

    let month = [(1, now - 30 * DAY - 1), (2, now - 30 * DAY), newest];
    assert_eq!(kept(&month, now), [2, 99], "30 days");
    assert_eq!(kept(&[(5, 0)], now), [5], "the newest stays, however old");
    assert_eq!(kept(&[(5, 1), (6, 0)], now), [6], "newest goes by number");
    assert_eq!(
        kept(&[(1, now + 5), (2, now + 6), newest], now),
        [1, 2, 99],
        "future"
    );
    assert!(kept(&[], now).is_empty());
    // Before 1970, hours still start on the hour.
    assert_eq!(
        kept(&[(1, -HOUR), (2, -1), (3, 0), (4, 5 * DAY)], 2 * DAY),
        [2, 3, 4]
    );
    kept(&[(1, i64::MIN), (2, i64::MAX)], i64::MAX);

    // The file does what the function says.
    let mut rng = Rng(5);
    let times: Vec<i64> = (0..60)
        .map(|_| T0 + rng.below(35 * DAY as u64) as i64)
        .collect();
    let (lab, _) = random_history(5, &times);
    let mut h = lab.open();
    let all: Vec<(u64, i64)> = h
        .versions()
        .unwrap()
        .iter()
        .map(|v| (v.number, v.facts.at_ms))
        .collect();
    let report = h.thin(T0 + 36 * DAY, u64::MAX).unwrap();
    let want = kept_versions(&all, T0 + 36 * DAY);
    assert_eq!(numbers(&mut h).into_iter().collect::<BTreeSet<_>>(), want);
    assert_eq!(report.removed.len() + want.len(), all.len());
    assert!(report.removed.iter().all(|n| !want.contains(n)));
}

#[test]
fn thinning_daily_or_once_ends_the_same() {
    for seed in 1..=20 {
        let mut rng = Rng(seed);
        // About 20 a day for 45 days, from a clock that sometimes jumps back up to two days.
        let mut at = T0;
        let all: Vec<(u64, i64)> = (1..=900)
            .map(|n| {
                at += rng.below(2 * DAY as u64 / 20) as i64;
                let back = if rng.below(10) == 0 {
                    rng.below(2 * DAY as u64) as i64
                } else {
                    0
                };
                (n, at - back)
            })
            .collect();
        let end = at + DAY;
        let mut daily: Vec<(u64, i64)> = Vec::new();
        let mut added = 0;
        let mut now = T0 + DAY;
        while now < end {
            // Versions arrive in the order of their numbers.
            let more = all[added..].iter().take_while(|v| v.1 <= now).count();
            daily.extend(&all[added..added + more]);
            added += more;
            let kept = kept_versions(&daily, now);
            daily.retain(|v| kept.contains(&v.0));
            now += DAY;
        }
        daily.extend(&all[added..]);
        let kept = |v: &[(u64, i64)]| kept_versions(v, end);
        assert_eq!(kept(&daily), kept(&all), "seed {seed}");
    }
}

#[test]
fn a_clock_that_went_back_removes_nothing_too_early() {
    // The clock was a year ahead for versions 1 to 3, then right again.
    let ahead = T0 + 365 * DAY;
    let lab = Lab::with(&[files(&[("a", b"0")])]);
    let mut h = lab.open();
    for (i, at) in [ahead, ahead + 1, ahead + 2, T0, T0 + 1].iter().enumerate() {
        save_at(&mut h, &files(&[("a", &[i as u8 + 1])]), *at).unwrap();
    }
    assert!(h.thin(T0 + HOUR, u64::MAX).unwrap().removed.is_empty());
    assert_eq!(numbers(&mut h), [6, 5, 4, 3, 2, 1]);
    // A day later, only what is really older goes.
    let report = h.thin(T0 + 2 * DAY, u64::MAX).unwrap();
    assert_eq!(report.removed, [1, 5]);
}

#[test]
fn over_the_cap_the_oldest_go_first() {
    let versions: Vec<Files> = (0..12)
        .map(|i| files(&[("a", &noise(i, 60_000)), ("b", &noise(100 + i, 500))]))
        .collect();
    let sound = Lab::with(&versions);
    let now = T0 + 60_000;
    let start = fs::metadata(sound.path()).unwrap().len();
    let thin = |cap| {
        let lab = sound.copy();
        let report = lab.open().thin(now, cap).unwrap();
        assert_eq!(report.file_bytes, fs::metadata(lab.path()).unwrap().len());
        let again = lab.open().thin(now, report.file_bytes).unwrap();
        assert!(again.removed.is_empty(), "it fits, so nothing more goes");
        report
    };
    assert!(thin(start).removed.is_empty(), "exactly at the cap");
    let mut cap = start;
    for gone in 1..=10u64 {
        let report = thin(cap - 1);
        assert_eq!(report.removed, (1..=gone).collect::<Vec<_>>());
        assert!(report.file_bytes < cap);
        // No version too many: a twentieth more room, less than a version takes, changes nothing.
        assert_eq!(thin(report.file_bytes * 21 / 20), report);
        cap = report.file_bytes;
    }
}

#[test]
fn the_size_before_a_commit_is_the_size_after_it() {
    let (lab, _) = random_history(3, &[T0; 80]);
    let mut h = lab.open();
    let mut rng = Rng(9);
    for _ in 0..40 {
        let tx = h.conn.transaction().unwrap();
        tx.execute(
            "DELETE FROM block WHERE id % 40 = ?1",
            [rng.below(40) as i64],
        )
        .unwrap();
        let says = thin::file_bytes_after_commit(&tx).unwrap();
        tx.commit().unwrap();
        assert_eq!(fs::metadata(lab.path()).unwrap().len(), says);
    }
}

#[test]
fn the_size_cap_keeps_the_newest_two() {
    let last = files(&[("a", &noise(3, 100_000))]);
    let lab = Lab::with(&[files(&[("a", b"1")]), files(&[("a", b"2")]), last.clone()]);
    let mut h = lab.open();
    assert_eq!(h.thin(T0 + 5000, 0).unwrap().removed, [1]);
    assert!(h.thin(T0 + 5000, 0).unwrap().removed.is_empty());
    assert_eq!(numbers(&mut h), [3, 2]);
    assert_eq!(lab.rebuilt(&mut h, 3), last);
    assert_eq!(lab.rebuilt(&mut h, 2), files(&[("a", b"2")]));
    // Age still takes the second one.
    assert_eq!(h.thin(T0 + 60 * DAY, 0).unwrap().removed, [2]);
}

#[test]
fn a_version_that_is_not_on_the_list_stays_whatever_its_age() {
    let versions: Vec<Files> = (0..5).map(|i| files(&[("a", &noise(i, 9000))])).collect();
    let lab = Lab::with(&versions);
    let mut h = lab.open();
    let late = T0 + 90 * DAY;
    let list = |numbers: &[u64]| numbers.iter().copied().collect::<BTreeSet<u64>>();
    assert!(h
        .thin_listed(late, u64::MAX, &list(&[]))
        .unwrap()
        .removed
        .is_empty());
    // The table still has its say: at T0 nothing is old, and the newest never goes.
    let all = list(&[1, 2, 3, 4, 5, 6]);
    assert!(h
        .thin_listed(T0, u64::MAX, &all)
        .unwrap()
        .removed
        .is_empty());
    let report = h.thin_listed(late, u64::MAX, &list(&[2, 4, 5])).unwrap();
    assert_eq!(report.removed, [2, 4]);
    assert_eq!(numbers(&mut h), [5, 3, 1]);
    // The size limit ignores the list.
    assert_eq!(h.thin_listed(T0, 0, &list(&[])).unwrap().removed, [1]);
}

#[test]
fn a_trim_goes_to_its_aim_or_only_as_far_as_the_limit_asks() {
    let small = |i: u64| files(&[("a", &noise(i, 40_000))]);
    let size = |lab: &Lab| fs::metadata(lab.path()).unwrap().len();
    let lab = Lab::with(&(0..10).map(small).collect::<Vec<_>>());
    let full = size(&lab);
    let mut h = lab.open();
    assert!(
        h.trim(full, full / 2).unwrap().removed.is_empty(),
        "it fits"
    );
    let report = h.trim(full - 1, full * 65 / 100).unwrap();
    assert!(report.file_bytes <= full * 65 / 100);
    assert_eq!(report.removed, [1, 2, 3, 4]);
    drop(h);

    // The newest two alone are over the aim: one version less is enough for the limit.
    let mut versions: Vec<Files> = (0..5).map(small).collect();
    versions.push(files(&[("a", &noise(77, 400_000))]));
    let lab = Lab::with(&versions);
    let full = size(&lab);
    let report = lab.open().trim(full - 1, full / 2).unwrap();
    assert_eq!(report.removed, [1]);
    assert_eq!(report.file_bytes, size(&lab));
    // Nothing helps: the newest two stay, and only they.
    let report = lab.open().trim(1000, 800).unwrap();
    assert_eq!(numbers(&mut lab.open()), [6, 5]);
    assert_eq!(report.removed, [2, 3, 4]);
}

#[test]
fn kept_versions_stay_exact_after_thinning() {
    for seed in 11..=16 {
        let mut rng = Rng(seed);
        let mut at = T0;
        let times: Vec<i64> = (0..70)
            .map(|_| {
                at += rng.below(DAY as u64) as i64;
                at
            })
            .collect();
        let (lab, mut held) = random_history(seed, &times);
        let mut h = lab.open();
        let mut data = held.values().last().unwrap().clone();
        // Thin, save on top, thin again: also with a cap.
        for round in 0..3 {
            let now = at - 20 * DAY + round * 10 * DAY;
            let size = fs::metadata(lab.path()).unwrap().len();
            let cap = if round == 2 { size * 2 / 3 } else { u64::MAX };
            let report = h.thin(now, cap).unwrap();
            assert!(!report.removed.is_empty());
            held.retain(|n, _| !report.removed.contains(n));
            assert_exact(&lab, &mut h, &held);
            for _ in 0..5 {
                mutate(&mut rng, &mut data);
                if let SaveOutcome::Added(n) = save_at(&mut h, &data, now).unwrap().outcome {
                    held.insert(n, data.clone());
                }
            }
            assert_exact(&lab, &mut h, &held);
        }
    }
}

#[test]
fn a_failed_thinning_changes_nothing() {
    let versions: Vec<Files> = (0..8).map(|i| files(&[("a", &noise(i, 50_000))])).collect();
    let lab = Lab::with(&versions);
    let before = fs::read(lab.path()).unwrap();
    // The last rows to go are refused, after most of the work is done.
    let mut h = lab.open();
    h.conn
        .execute_batch(
            "CREATE TEMP TRIGGER stop BEFORE DELETE ON main.block
             WHEN (SELECT count(*) FROM block) < 20 BEGIN SELECT RAISE(ABORT, 'stop'); END",
        )
        .unwrap();
    h.thin(T0 + 60 * DAY, u64::MAX).unwrap_err();
    assert_eq!(numbers(&mut h).len(), 8);
    drop(h);
    assert_eq!(fs::read(lab.path()).unwrap(), before);
    // A reader that never lets go stops the commit.
    let reader = lab.raw();
    reader
        .execute_batch("BEGIN; SELECT * FROM version")
        .unwrap();
    let _: i64 = reader
        .query_row("SELECT count(*) FROM version", [], |r| r.get(0))
        .unwrap();
    let mut h = lab.store.open(ID, Duration::from_millis(50)).unwrap();
    let e = h.thin(T0 + 60 * DAY, u64::MAX).unwrap_err();
    assert!(matches!(e.kind, HistoryErrorKind::Busy { .. }), "{e}");
    drop((h, reader));
    assert_eq!(fs::read(lab.path()).unwrap(), before);
}

/// Every byte of every file in `data-sets/`.
fn raw_bytes(lab: &Lab) -> Vec<u8> {
    let names = lab.names();
    names
        .iter()
        .flat_map(|n| fs::read(lab.dir().join(n)).unwrap())
        .collect()
}

/// The marks in `raw`: 16 hex digits after "MARK".
fn marks(raw: &[u8]) -> BTreeSet<Vec<u8>> {
    raw.windows(20)
        .filter(|w| w.starts_with(b"MARK") && w[4..].iter().all(u8::is_ascii_hexdigit))
        .map(<[u8]>::to_vec)
        .collect()
}

#[test]
fn removed_bytes_and_names_are_in_no_file_of_the_folder() {
    // Small files and long names make SQLite move many rows between pages, which is where a stale
    // copy could stay behind. Every name and every content carries a mark of its own.
    for seed in 1..=6 {
        let mut rng = Rng(seed);
        let mark = |rng: &mut Rng| format!("MARK{:016x}", rng.next());
        let mut data = Files::new();
        let lab = Lab::with(std::slice::from_ref(&data));
        let mut h = lab.open();
        for round in 0..60 {
            for _ in 0..12 {
                let name = format!("sub{}/{}", rng.below(5), mark(&mut rng));
                let mut body = mark(&mut rng).into_bytes();
                body.resize(20 + rng.below(6000) as usize, b'.');
                let tail = mark(&mut rng);
                body.extend(tail.bytes());
                data.insert(name, (body, 0o644));
            }
            let doomed: Vec<String> = data.keys().filter(|_| rng.below(3) == 0).cloned().collect();
            for (i, name) in doomed.iter().enumerate() {
                match i % 3 {
                    0 => data.get_mut(name).unwrap().0.truncate(20),
                    1 => data.get_mut(name).unwrap().0[..20]
                        .copy_from_slice(mark(&mut rng).as_bytes()),
                    _ => drop(data.remove(name)),
                }
            }
            let who = VersionFacts {
                who: mark(&mut rng),
                press: Some(mark(&mut rng)),
                ..facts(T0 + round * HOUR / 6)
            };
            h.save(&FakeImage::new(&data).input(), &LIMITS, &who)
                .unwrap();
            if round % 20 != 19 {
                continue;
            }
            let cap = if round == 59 { 0 } else { u64::MAX };
            let report = h.thin(T0 + round * HOUR / 6 + 2 * DAY, cap).unwrap();
            assert!(!report.removed.is_empty());
            // What may still be there: everything the kept versions hold.
            let mut allowed = BTreeSet::new();
            for v in h.versions().unwrap() {
                allowed.extend(marks(v.facts.who.as_bytes()));
                allowed.extend(marks(v.facts.press.unwrap_or_default().as_bytes()));
                for (name, (body, _)) in lab.rebuilt(&mut h, v.number) {
                    allowed.extend(marks(name.as_bytes()));
                    allowed.extend(marks(&body));
                }
            }
            drop(h);
            let left = marks(&raw_bytes(&lab));
            let stale: Vec<_> = left.difference(&allowed).collect();
            assert!(
                stale.is_empty(),
                "seed {seed}, round {round}: {} removed marks are still in the file",
                stale.len()
            );
            h = lab.open();
        }
    }
}

#[test]
fn a_block_row_keeps_no_app_bytes_beside_other_rows() {
    // The promise about removed bytes rests on this: SQLite moves the pages that rows share, and
    // can leave stale copies there. For every length, only zeros may be on them.
    let every: Files = (1..=4096)
        .step_by(37)
        .chain([1, 57, 58, 59, 507, 508, 509, 4095, 4096])
        .map(|len| (format!("f{len}"), (vec![0xA5; len], 0o644)))
        .collect();
    let lab = Lab::with(std::slice::from_ref(&every));
    let conn = lab.raw();
    let local: i64 = conn
        .query_row(
            "SELECT max(mx_payload) FROM dbstat WHERE name = 'block' AND pagetype = 'overflow'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert!(local <= OVERFLOW_BYTES as i64);
    let leaves: Vec<i64> = {
        let mut s = conn
            .prepare("SELECT pageno FROM dbstat WHERE name = 'block' AND pagetype != 'overflow'")
            .unwrap();
        let rows = s.query_map([], |r| r.get(0)).unwrap();
        rows.map(Result::unwrap).collect()
    };
    drop(conn);
    let raw = raw_bytes(&lab);
    assert!(leaves.len() > 5);
    for page in leaves {
        let at = (page as usize - 1) * PAGE_BYTES;
        let page = &raw[at..at + PAGE_BYTES];
        assert!(!page.windows(2).any(|w| w == [0xA5, 0xA5]));
    }
    // A full block and its padding fill nine pages.
    assert_eq!(
        LEAD_BYTES + 8 + 32 + 4096 + pad_len(4096),
        LOCAL_BYTES + 9 * OVERFLOW_BYTES
    );
}

#[test]
fn blocks_of_a_deleted_or_shrunk_file_go_too() {
    let lab = Lab::with(&[
        files(&[("gone", &noise(1, 20_000)), ("short", &noise(2, 20_000))]),
        files(&[("short", &noise(2, 20_000)[..4096]), ("new", b"n")]),
    ]);
    let holds = |needle: &[u8]| {
        let raw = raw_bytes(&lab);
        raw.windows(needle.len()).any(|w| w == needle)
    };
    // The first bytes of blocks that only version 1 uses.
    let (gone, short) = (noise(1, 20_000), noise(2, 20_000));
    let first_of = |file: &[u8], block: usize| file[block * 4096..][..32].to_vec();
    let useless = [first_of(&gone, 0), first_of(&gone, 4), first_of(&short, 2)];
    assert!(useless.iter().all(|b| holds(b)));
    let mut h = lab.open();
    assert_eq!(h.thin(T0 + 60 * DAY, u64::MAX).unwrap().removed, [1]);
    assert_eq!(count(&h.conn, "block"), 2);
    assert_eq!(count(&h.conn, "place"), 2);
    assert_eq!(count(&h.conn, "file"), 2, "no row names the deleted file");
    drop(h);
    assert!(!useless.iter().any(|b| holds(b)));
    assert!(holds(&first_of(&short, 0)));
}

#[test]
fn the_file_gets_smaller() {
    let versions: Vec<Files> = (0..20)
        .map(|i| files(&[("a", &noise(i, 100_000))]))
        .collect();
    let lab = Lab::with(&versions);
    let before = fs::metadata(lab.path()).unwrap().len();
    let mut h = lab.open();
    let report = h.thin(T0 + 60 * DAY, u64::MAX).unwrap();
    assert!(report.file_bytes < before / 10);
    assert_eq!(fs::metadata(lab.path()).unwrap().len(), report.file_bytes);
    assert_eq!(pragma(&h.conn, "freelist_count").unwrap(), 0);
}

#[test]
fn thinning_a_damaged_history_removes_nothing() {
    let sound = damageable();
    save_at(
        &mut sound.open(),
        &files(&[("a", &noise(1, 10_000))]),
        T0 + 9000,
    )
    .unwrap();
    // A wrong time in any version, and any damage to a row or a block of the newest.
    let any = ["UPDATE version SET at_ms = 0 WHERE n = 1"];
    let orphans = [
        "INSERT INTO file VALUES ('x', 9, 0, 420, 0)",
        "INSERT INTO place VALUES ('x', 0, 1, 1)",
    ];
    for sql in DAMAGE.iter().chain(&any).chain(&orphans).chain(&[FLIPPED]) {
        let lab = sound.copy();
        lab.raw().execute_batch(sql).unwrap();
        let before = fs::read(lab.path()).unwrap();
        for (now, cap) in [(T0 + 60 * DAY, u64::MAX), (T0 + 10_000, 0)] {
            let e = lab.open().thin(now, cap).unwrap_err();
            assert!(is_damaged(&e, None), "{sql}: {e}");
        }
        assert_eq!(fs::read(lab.path()).unwrap(), before, "{sql}");
    }
}

// ---- Together ----

#[test]
fn two_writers_never_share_a_number() {
    let lab = Lab::with(&[files(&[("a", b"0")])]);
    let saved: Vec<(u64, Files)> = std::thread::scope(|s| {
        let threads: Vec<_> = (0..3u64)
            .map(|who| {
                let lab = &lab;
                s.spawn(move || {
                    let mut h = lab.open();
                    (0..12)
                        .map(|i| {
                            let data = files(&[("a", &noise(who * 1000 + i, 9000))]);
                            match save_at(&mut h, &data, T0).unwrap().outcome {
                                SaveOutcome::Added(n) => (n, data),
                                other => panic!("{other:?}"),
                            }
                        })
                        .collect::<Vec<_>>()
                })
            })
            .collect();
        let all = threads.into_iter().flat_map(|t| t.join().unwrap());
        all.collect()
    });
    let held: BTreeMap<u64, Files> = saved.iter().cloned().collect();
    assert_eq!(held.len(), 36);
    assert_eq!(
        held.keys().copied().collect::<Vec<_>>(),
        (2..=37).collect::<Vec<_>>()
    );
    let mut h = lab.open();
    for (n, data) in held {
        assert_eq!(lab.rebuilt(&mut h, n), data);
    }
}

#[test]
fn reading_an_old_version_while_saving_and_thinning_is_exact() {
    let old = files(&[("a", &noise(7, 150_000)), ("b/c", b"old")]);
    let lab = Lab::with(std::slice::from_ref(&old));
    let done = std::sync::atomic::AtomicBool::new(false);
    std::thread::scope(|s| {
        let writer = s.spawn(|| {
            let mut h = lab.open();
            for i in 0..40 {
                // Old times, so that the thinning removes them while version 1 stays.
                let data = files(&[("a", &noise(i, 60_000))]);
                save_at(&mut h, &data, T0 - 60 * DAY).unwrap();
            }
            done.store(true, Ordering::SeqCst);
        });
        let thinner = s.spawn(|| {
            let mut h = lab.open();
            let mut removed = 0;
            while !done.load(Ordering::SeqCst) {
                removed += h.thin(T0, u64::MAX).unwrap().removed.len();
            }
            removed
        });
        let mut h = lab.open();
        let target = lab.root.path().join("read");
        let mut reads = 0;
        while !done.load(Ordering::SeqCst) || reads == 0 {
            assert!(rebuilt(&mut h, 1, &target).unwrap() == old);
            let listed = numbers(&mut h);
            assert!(listed.contains(&1) && listed.is_sorted_by(|a, b| a > b));
            reads += 1;
        }
        writer.join().unwrap();
        assert!(thinner.join().unwrap() > 0);
    });
}

#[test]
fn a_wait_that_is_too_long_is_busy() {
    let lab = Lab::with(&[files(&[("a", b"1")])]);
    let other = lab.raw();
    let wait = Duration::from_millis(120);
    let mut h = lab.store.open(ID, wait).unwrap();
    let new = files(&[("a", b"2")]);
    let busy = |h: &mut HistoryFile| {
        let start = Instant::now();
        let e = save_at(h, &new, T0 + 1).unwrap_err();
        assert!(matches!(e.kind, HistoryErrorKind::Busy { .. }), "{e}");
        assert!(start.elapsed() >= wait);
        assert!(start.elapsed() < Duration::from_secs(5));
    };
    // Another writer, before the save starts.
    other.execute_batch("BEGIN IMMEDIATE").unwrap();
    busy(&mut h);
    other.execute_batch("ROLLBACK").unwrap();
    // A reader, at the save's commit.
    other.execute_batch("BEGIN").unwrap();
    assert_eq!(count(&other, "version"), 1);
    busy(&mut h);
    other.execute_batch("ROLLBACK").unwrap();
    // The other user goes away in time.
    let mut h = lab.store.open(ID, WAIT).unwrap();
    other.execute_batch("BEGIN IMMEDIATE").unwrap();
    std::thread::scope(|s| {
        s.spawn(move || {
            std::thread::sleep(Duration::from_millis(100));
            other.execute_batch("ROLLBACK").unwrap();
        });
        let report = save_at(&mut h, &new, T0 + 1).unwrap();
        assert_eq!(report.outcome, SaveOutcome::Added(2));
    });
    // A creator that waits for the lock of the folder.
    let folder = fs::File::open(lab.dir()).unwrap();
    // SAFETY: `flock` on a descriptor this test owns.
    assert_eq!(
        unsafe { libc::flock(std::os::fd::AsRawFd::as_raw_fd(&folder), libc::LOCK_EX) },
        0
    );
    let image = FakeImage::new(&new);
    let e = lab
        .store
        .create("second", &image.input(), &LIMITS, &facts(T0), wait)
        .unwrap_err();
    assert!(matches!(e.kind, HistoryErrorKind::Busy { .. }), "{e}");
}

/// Collects the text of every log line and span on this thread.
#[derive(Clone, Default)]
struct Logs(std::sync::Arc<std::sync::Mutex<String>>);

impl tracing::field::Visit for Logs {
    fn record_debug(&mut self, field: &tracing::field::Field, value: &dyn std::fmt::Debug) {
        let mut text = self.0.lock().unwrap();
        text.push_str(&format!("{field}={value:?}\n"));
    }
}

impl tracing::Subscriber for Logs {
    fn enabled(&self, _: &tracing::Metadata<'_>) -> bool {
        true
    }
    fn new_span(&self, span: &tracing::span::Attributes<'_>) -> tracing::span::Id {
        span.record(&mut self.clone());
        tracing::span::Id::from_u64(1)
    }
    fn record(&self, _: &tracing::span::Id, values: &tracing::span::Record<'_>) {
        values.record(&mut self.clone());
    }
    fn record_follows_from(&self, _: &tracing::span::Id, _: &tracing::span::Id) {}
    fn event(&self, event: &tracing::Event<'_>) {
        event.record(&mut self.clone());
    }
    fn enter(&self, _: &tracing::span::Id) {}
    fn exit(&self, _: &tracing::span::Id) {}
}

#[test]
fn errors_and_logs_never_show_app_data_or_names() {
    const SECRET: &str = "SECRET";
    let logs = Logs::default();
    let mut errors: Vec<HistoryError> = Vec::new();
    tracing::subscriber::with_default(logs.clone(), || {
        tracing::warn!(check = "the collector works");
        let secret = files(&[("SECRET-name", b"SECRET bytes")]);
        let lab = Lab::with(std::slice::from_ref(&secret));
        let mut h = lab.open();
        let mut save = |input: &DataInput<'_>, limits: &DataLimits| {
            errors.push(h.save(input, limits, &facts(T0 + 1)).unwrap_err());
        };
        // Every way the input can fail, from a folder, a fake and a broken image.
        let ws = workspace(&secret);
        let none = DataLimits {
            max_bytes: 0,
            max_entries: 9,
        };
        save(&folder(&ws), &none);
        save(
            &folder(&ws),
            &DataLimits {
                max_bytes: 9999,
                max_entries: 0,
            },
        );
        for folder in ["SECRET/x", "../SECRET"] {
            let workspace = ws.path();
            save(&DataInput::Folder { workspace, folder }, &LIMITS);
        }
        let mut image = FakeImage::new(&secret);
        image.fail_at = Some(("SECRET-name".into(), 3));
        save(&image.input(), &LIMITS);
        image.fail_at = None;
        image.wrong_size = Some(("SECRET-name".into(), 5));
        save(&image.input(), &LIMITS);
        let broken = ws.path().join("SECRET.ext4");
        for bytes in [&b"SECRET"[..], &[0; 100_000]] {
            fs::write(&broken, bytes).unwrap();
            for image in [&broken, &ws.path().join("SECRET-missing")] {
                let input = DataInput::Image {
                    io: &E2fsImageIo::new(),
                    image,
                    limits: &ImageLimits::default(),
                    folder: FOLDER,
                };
                save(&input, &LIMITS);
            }
        }
        // Rebuilds into bad places, and damage.
        errors.push(h.rebuild(1, &ws.path().join("SECRET.ext4")).unwrap_err());
        errors.push(h.rebuild(1, &ws.path().join("SECRET/none/x")).unwrap_err());
        errors.push(h.rebuild(7, &lab.target()).unwrap_err());
        h.conn
            .execute_batch("UPDATE block SET bytes = CAST('SECRET' AS BLOB)")
            .unwrap();
        errors.push(h.rebuild(1, &lab.target()).unwrap_err());
        errors.push(save_at(&mut h, &secret, T0 + 1).unwrap_err());
        errors.push(h.thin(T0, 0).unwrap_err());
        errors.push(lab.create(&secret).unwrap_err());
        errors.push(lab.store.open("../SECRET", WAIT).unwrap_err());
        errors.push(lab.store.open("missing", WAIT).unwrap_err());
    });
    assert!(errors.len() >= 17);
    for e in &errors {
        let text = format!("{e} {e:?}");
        assert!(!text.contains(SECRET) && !text.contains('/'), "{text}");
    }
    let logs = logs.0.lock().unwrap();
    assert!(logs.contains("the collector works"));
    assert!(!logs.contains(SECRET), "{logs}");
}

// ---- Added for DS2 (`2-data-moves-in.md`, "Added to DS1's library") ----

#[test]
fn one_file_and_the_file_list_of_a_version_are_read_and_checked() {
    let big = noise(5, 3 * BLOCK_BYTES + 7);
    let old = files(&[("a b.txt", b"old"), ("big", &big)]);
    let new = files(&[("a b.txt", b"newer"), ("empty", b"")]);
    let lab = Lab::with(&[old, new]);
    let mut h = lab.open();
    assert_eq!(h.newest().unwrap().number, 2);
    let list = |h: &mut HistoryFile, n| {
        let (version, files) = h.files(n).unwrap();
        assert_eq!(version.number, n);
        files
            .into_iter()
            .map(|f| (f.path, f.size, f.mode))
            .collect::<Vec<_>>()
    };
    assert_eq!(
        list(&mut h, 1),
        [
            ("a b.txt".to_string(), 3, 0o644),
            ("big".to_string(), big.len() as u64, 0o644)
        ]
    );
    assert_eq!(
        list(&mut h, 2),
        [
            ("a b.txt".to_string(), 5, 0o644),
            ("empty".to_string(), 0, 0o644)
        ]
    );
    let read = |h: &mut HistoryFile, n, path: &str| h.read_file(n, path, 1 << 20).unwrap();
    assert_eq!(read(&mut h, 1, "a b.txt").unwrap(), b"old");
    assert_eq!(read(&mut h, 1, "big").unwrap(), big);
    assert_eq!(read(&mut h, 2, "a b.txt").unwrap(), b"newer");
    assert_eq!(read(&mut h, 2, "empty").unwrap(), b"");
    assert_eq!(read(&mut h, 2, "big"), None);
    let size = big.len() as u64;
    assert!(h.read_file(1, "big", size).unwrap().is_some());
    let over = h.read_file(1, "big", size - 1).unwrap_err().kind;
    assert_eq!(over, HistoryErrorKind::OverBytes { limit: size - 1 });
    let gone = h.files(3).unwrap_err().kind;
    assert_eq!(gone, HistoryErrorKind::VersionGone { version: 3 });

    // A wrong block is met by reading its file, a wrong row by the list.
    lab.raw()
        .execute(
            "UPDATE block SET bytes = zeroblob(length(bytes)) WHERE id = 1",
            [],
        )
        .unwrap();
    assert!(is_damaged(
        &h.read_file(1, "a b.txt", 99).unwrap_err(),
        Some(1)
    ));
    assert_eq!(read(&mut h, 1, "big").unwrap(), big);
    lab.raw()
        .execute(
            "UPDATE file SET size = 4 WHERE from_n = 1 AND path = 'a b.txt'",
            [],
        )
        .unwrap();
    assert!(is_damaged(&h.files(1).unwrap_err(), Some(1)));
}

#[test]
fn a_save_on_another_base_than_the_newest_adds_nothing() {
    let v = |n: u8| files(&[("a", &[n])]);
    let lab = Lab::with(&[v(1), v(2)]);
    let mut h = lab.open();
    let on = |h: &mut HistoryFile, base, data: &Files| {
        let rules = SaveRules {
            base: Some(base),
            ..Default::default()
        };
        h.save_with(
            rules,
            &FakeImage::new(data).input(),
            &LIMITS,
            &facts(T0 + 9000),
        )
    };
    for base in [1, 3] {
        // Also when the data equals the newest version.
        for data in [v(2), v(7)] {
            let kind = on(&mut h, base, &data).unwrap_err().kind;
            assert_eq!(kind, HistoryErrorKind::Moved { newest: 2 });
        }
    }
    assert_eq!(numbers(&mut h), [2, 1]);
    assert_eq!(
        on(&mut h, 2, &v(2)).unwrap().outcome,
        SaveOutcome::Unchanged(2)
    );
    assert_eq!(on(&mut h, 2, &v(7)).unwrap().outcome, SaveOutcome::Added(3));
}

#[test]
fn a_save_the_caller_gives_up_at_the_last_question_adds_nothing() {
    let old = files(&[("a", b"1")]);
    let new = files(&[("a", b"2")]);
    let lab = Lab::with(std::slice::from_ref(&old));
    let mut h = lab.open();
    let mut asked = Vec::new();
    let mut save = |h: &mut HistoryFile, data: &Files, answer| {
        let mut ask = |n| {
            asked.push(n);
            answer
        };
        let rules = SaveRules {
            last_question: Some(&mut ask),
            ..Default::default()
        };
        h.save_with(
            rules,
            &FakeImage::new(data).input(),
            &LIMITS,
            &facts(T0 + 1),
        )
    };
    let kind = save(&mut h, &new, false).unwrap_err().kind;
    assert_eq!(kind, HistoryErrorKind::GivenUp);
    assert_eq!(numbers(&mut h), [1]);
    assert_eq!(count(&h.conn, "block"), 1);
    // Nothing changed: nothing to ask.
    save(&mut h, &old, false).unwrap();
    let added = save(&mut h, &new, true).unwrap().outcome;
    assert_eq!(added, SaveOutcome::Added(2));
    assert_eq!(asked, [2, 2]);
    assert_eq!(lab.rebuilt(&mut h, 2), new);
}

#[test]
fn a_history_set_aside_keeps_everything_and_frees_the_id() {
    let old = files(&[("a", b"1")]);
    let new = files(&[("a", b"2")]);
    let lab = Lab::with(std::slice::from_ref(&old));
    assert!(lab.store.exists(ID) && lab.store.any());
    let aside = lab.store.set_aside(ID, T0, WAIT).unwrap();
    assert_eq!(lab.names(), [format!("{ID}.aside-{T0}")]);
    assert!(!lab.store.exists(ID) && !lab.store.any());
    lab.create(&new).unwrap();
    assert_eq!(lab.rebuilt(&mut lab.open(), 1), new);
    // The same name twice is refused, and both files stay.
    let kind = lab.store.set_aside(ID, T0, WAIT).unwrap_err().kind;
    assert_eq!(kind, HistoryErrorKind::AlreadyExists);
    assert_eq!(lab.rebuilt(&mut lab.open(), 1), new);

    let back = Lab::new();
    fs::create_dir(back.dir()).unwrap();
    fs::copy(aside, back.path()).unwrap();
    assert_eq!(back.rebuilt(&mut back.open(), 1), old);
    let kind = back.store.set_aside("other", T0, WAIT).unwrap_err().kind;
    assert_eq!(kind, HistoryErrorKind::NotFound);
}

#[test]
fn a_history_with_no_files_needs_no_folder() {
    let lab = Lab::new();
    let made = lab
        .store
        .create(ID, &DataInput::Empty, &LIMITS, &facts(T0), WAIT);
    assert_eq!(made.unwrap().outcome, SaveOutcome::Added(1));
    let mut h = lab.open();
    assert_eq!(h.files(1).unwrap().1, []);
    assert_eq!(lab.rebuilt(&mut h, 1), Files::new());
    let some = files(&[("a", b"1")]);
    save_at(&mut h, &some, T0 + 1).unwrap();
    let emptied = h.save(&DataInput::Empty, &LIMITS, &facts(T0 + 2)).unwrap();
    assert_eq!(emptied.outcome, SaveOutcome::Added(3));
    assert_eq!(lab.rebuilt(&mut h, 2), some);
    assert_eq!(lab.rebuilt(&mut h, 3), Files::new());
}

// ---- Go back and empty ----

fn by(who: &str, at: i64) -> VersionFacts {
    VersionFacts {
        who: who.into(),
        ..facts(at)
    }
}

/// What the tables hold, without the version list.
fn rows(conn: &Connection) -> [i64; 3] {
    ["file", "place", "block"].map(|t| count(conn, t))
}

#[test]
fn going_back_adds_the_old_files_and_no_blocks() {
    let old = files(&[("a", &noise(1, 20_000)), ("b", b"1"), ("e", b"")]);
    let mut exec = old.clone();
    exec.get_mut("b").unwrap().1 = 0o755;
    let lab = Lab::with(&[
        old.clone(),
        files(&[("a", &noise(2, 9_000)), ("c", b"new")]),
        exec.clone(),
        files(&[]),
        files(&[("a", &noise(1, 30_000))]),
    ]);
    let mut h = lab.open();
    let mut want = vec![
        old.clone(),
        files(&[("a", &noise(2, 9_000)), ("c", b"new")]),
    ];
    want.extend([exec, files(&[]), files(&[("a", &noise(1, 30_000))])]);
    let blocks = count(&h.conn, "block");
    for (i, number) in [1u64, 4, 2, 3, 5, 1].into_iter().enumerate() {
        let next = 6 + i as u64;
        let before = fs::metadata(lab.path()).unwrap().len();
        assert_eq!(h.check_go_back(number).unwrap(), SaveOutcome::Added(next));
        let at = T0 + 60_000 + i as i64;
        let went = h.go_back(number, &by("owner", at)).unwrap();
        assert_eq!(went, SaveOutcome::Added(next));
        assert_eq!(count(&h.conn, "block"), blocks, "no block is stored again");
        let grown = fs::metadata(lab.path()).unwrap().len() - before;
        assert!(grown <= 65_536, "{grown} bytes for one version's lists");
        want.push(want[number as usize - 1].clone());
        let newest = h.versions().unwrap()[0].clone();
        assert_eq!((newest.number, newest.facts), (next, by("owner", at)));
        for (n, files) in want.iter().enumerate() {
            assert_eq!(
                &lab.rebuilt(&mut h, n as u64 + 1),
                files,
                "version {}",
                n + 1
            );
        }
    }
    // Saves and the cleanup go on from there.
    let next = files(&[("a", &noise(1, 20_001)), ("z", b"1")]);
    assert_eq!(
        save_at(&mut h, &next, T0 + 70_000).unwrap().outcome,
        SaveOutcome::Added(12)
    );
    h.thin(T0 + 400 * DAY, 0).unwrap();
    let kept = numbers(&mut h);
    assert_eq!(kept[0], 12);
    assert_eq!(lab.rebuilt(&mut h, 12), next);
}

#[test]
fn a_random_history_with_going_back_rebuilds_exactly() {
    for seed in 1..=8 {
        let mut rng = Rng(seed);
        let lab = Lab::with(&[files(&[])]);
        let mut h = lab.open();
        let mut data = Files::new();
        let mut want = BTreeMap::from([(1u64, Files::new())]);
        for round in 0..60 {
            let at = T0 + round * HOUR * 3;
            let newest = *want.keys().last().unwrap();
            if rng.below(3) == 0 {
                let list: Vec<u64> = want.keys().copied().collect();
                let number = list[rng.below(list.len() as u64) as usize];
                data = want[&number].clone();
                let expect = match data == want[&newest] {
                    true => SaveOutcome::Unchanged(newest),
                    false => SaveOutcome::Added(newest + 1),
                };
                assert_eq!(h.go_back(number, &facts(at)).unwrap(), expect);
            } else {
                for _ in 0..1 + rng.below(3) {
                    let name = format!("f{}", rng.below(5));
                    let body = noise(rng.below(6), rng.below(14_000) as usize);
                    match rng.below(4) {
                        0 => drop(data.remove(&name)),
                        _ => drop(data.insert(name, (body, 0o644))),
                    }
                }
                save_at(&mut h, &data, at).unwrap();
            }
            if data != want[&newest] {
                want.insert(newest + 1, data.clone());
            }
            if round % 15 == 14 {
                for n in h.thin(at, u64::MAX).unwrap().removed {
                    want.remove(&n);
                }
            }
            let kept: Vec<u64> = want.keys().rev().copied().collect();
            assert_eq!(numbers(&mut h), kept, "seed {seed}, round {round}");
        }
        for (n, files) in &want {
            assert_eq!(&lab.rebuilt(&mut h, *n), files, "seed {seed}, version {n}");
        }
    }
}

#[test]
fn going_back_to_the_same_data_adds_nothing() {
    let data = files(&[("a", &noise(1, 9_000)), ("b", b"1")]);
    let lab = Lab::with(&[data.clone(), files(&[("a", b"2")]), data]);
    let before = fs::read(lab.path()).unwrap();
    let mut h = lab.open();
    for number in [3, 1] {
        assert_eq!(
            h.go_back(number, &facts(T0 + 9_000)).unwrap(),
            SaveOutcome::Unchanged(3)
        );
        assert_eq!(h.check_go_back(number).unwrap(), SaveOutcome::Unchanged(3));
    }
    drop(h);
    assert_eq!(fs::read(lab.path()).unwrap(), before);
}

#[test]
fn going_back_to_or_over_a_damaged_version_is_refused() {
    let sound = damageable();
    let all = DAMAGE.iter().copied().chain([FLIPPED]);
    for sql in all {
        // Version 2 is the damaged one: first as the newest, then as the one to go back to.
        let over = sound.copy();
        let to = Lab::with(&[
            files(&[("b", b"1")]),
            files(&[("a", &noise(1, 10_000)), ("b", b"1")]),
            files(&[("b", b"3")]),
        ]);
        for (lab, number) in [(over, 1), (to, 2)] {
            lab.raw().execute_batch(sql).unwrap();
            let before = fs::read(lab.path()).unwrap();
            let mut h = lab.open();
            for e in [
                h.check_go_back(number).unwrap_err(),
                h.go_back(number, &facts(T0 + 9_000)).unwrap_err(),
            ] {
                assert!(is_damaged(&e, None), "{sql}: {e}");
            }
            drop(h);
            assert_eq!(fs::read(lab.path()).unwrap(), before, "{sql}");
        }
    }
}

#[test]
fn going_back_to_a_version_that_is_not_there_is_no_such_version() {
    let lab = Lab::with(&[files(&[("a", b"1")]), files(&[("a", b"2")])]);
    let before = fs::read(lab.path()).unwrap();
    let mut h = lab.open();
    for number in [0, 3, u64::MAX] {
        for e in [
            h.check_go_back(number).unwrap_err(),
            h.go_back(number, &facts(T0)).unwrap_err(),
        ] {
            assert!(
                matches!(e.kind, HistoryErrorKind::VersionGone { .. }),
                "{e}"
            );
        }
    }
    drop(h);
    assert_eq!(fs::read(lab.path()).unwrap(), before);
}

/// The marks anywhere under the lab's folder.
fn marks_left(lab: &Lab) -> BTreeSet<Vec<u8>> {
    marks(&raw_bytes(lab))
}

/// A kill can leave a journal that SQLite had only begun: it is not played back, and nothing but
/// the next write takes it away.
#[test]
fn emptying_again_takes_a_begun_journal_away() {
    let lab = Lab::with(&[files(&[])]);
    lab.store.clear(ID, &by("owner", T0 + 1), WAIT).unwrap();
    let mut begun = vec![0; 512];
    begun.extend(b"MARK of a page that was going to change");
    fs::write(lab.path().with_extension("db-journal"), begun).unwrap();
    let done = lab.store.clear(ID, &by("owner", T0 + 2), WAIT).unwrap();
    assert!(done.unchanged);
    assert_eq!(lab.names(), ["set-1.db"]);
    assert_eq!(lab.open().versions().unwrap().len(), 1);
}

#[test]
fn emptying_leaves_no_byte_and_the_next_number() {
    for seed in 1..=6 {
        let mut rng = Rng(seed);
        let mark = |rng: &mut Rng| format!("MARK{:016x}", rng.next());
        let lab = Lab::with(&[files(&[])]);
        let mut h = lab.open();
        let mut data = Files::new();
        for round in 0..25 {
            for _ in 0..8 {
                let mut body = mark(&mut rng).into_bytes();
                body.resize(20 + rng.below(9000) as usize, b'.');
                body.extend(mark(&mut rng).bytes());
                data.insert(mark(&mut rng), (body, 0o644));
            }
            let gone: Vec<_> = data.keys().filter(|_| rng.below(4) == 0).cloned().collect();
            gone.iter().for_each(|n| drop(data.remove(n)));
            let who = VersionFacts {
                press: Some(mark(&mut rng)),
                ..by(&mark(&mut rng), T0 + round)
            };
            h.save(&FakeImage::new(&data).input(), &LIMITS, &who)
                .unwrap();
        }
        drop(h);
        assert!(marks_left(&lab).len() > 100);
        let done = lab.store.clear(ID, &by("owner", T0 + 99), WAIT).unwrap();
        assert_eq!(
            done,
            Cleared {
                version: 27,
                before: Some(26),
                unchanged: false,
                replaced: false
            }
        );
        assert_eq!(marks_left(&lab), BTreeSet::new(), "seed {seed}");
        assert_eq!(lab.names(), ["set-1.db"]);
        assert!(fs::metadata(lab.path()).unwrap().len() < 100_000);
        let mut h = lab.open();
        let list = h.versions().unwrap();
        assert_eq!(list.len(), 1);
        assert_eq!((list[0].number, list[0].total_bytes), (27, 0));
        assert_eq!(list[0].facts, by("owner", T0 + 99));
        assert_eq!(rows(&h.conn), [0, 0, 0]);
        assert_eq!(lab.rebuilt(&mut h, 27), files(&[]));
        // Emptying it again changes nothing.
        let before = fs::read(lab.path()).unwrap();
        let again = lab.store.clear(ID, &by("other", T0 + 100), WAIT).unwrap();
        assert_eq!((again.version, again.unchanged), (27, true));
        assert_eq!(fs::read(lab.path()).unwrap(), before);
        // Saves go on, with the number after it.
        let next = files(&[("new", b"1")]);
        assert_eq!(
            save_at(&mut h, &next, T0 + 101).unwrap().outcome,
            SaveOutcome::Added(28)
        );
        assert_eq!(lab.rebuilt(&mut h, 28), next);
    }
}

#[test]
fn a_damaged_history_is_replaced_in_one_step() {
    let marked = b"MARK0123456789abcdef and more".as_slice();
    let sound = Lab::with(&[
        files(&[("a", marked)]),
        files(&[("a", marked), ("b", &noise(3, 50_000))]),
        files(&[("b", &noise(3, 50_000))]),
    ]);
    type Harm = fn(&Lab);
    let harms: [(&str, Harm, Option<u64>); 8] = [
        (
            "no version rows",
            |l| l.raw().execute_batch("DELETE FROM version").unwrap(),
            Some(3),
        ),
        (
            "no version table",
            |l| l.raw().execute_batch("DROP TABLE version").unwrap(),
            Some(3),
        ),
        (
            "a newer format",
            |l| l.raw().execute_batch("PRAGMA user_version=99").unwrap(),
            Some(3),
        ),
        (
            "a huge number",
            |l| {
                let sql = "UPDATE version SET n = 9000000000000000000 WHERE n = 3";
                l.raw().execute_batch(sql).unwrap();
            },
            Some(3),
        ),
        (
            "cut short",
            |l| {
                let half = fs::read(l.path()).unwrap();
                fs::write(l.path(), &half[..half.len() / 2]).unwrap();
            },
            None,
        ),
        (
            "noise all over",
            |l| fs::write(l.path(), noise(9, 70_000)).unwrap(),
            None,
        ),
        ("empty", |l| fs::write(l.path(), b"").unwrap(), None),
        ("missing", |l| fs::remove_file(l.path()).unwrap(), None),
    ];
    for (name, harm, before) in harms {
        let lab = sound.copy();
        harm(&lab);
        // What a killed write leaves beside it must not be played into the new file.
        fs::write(lab.dir().join("set-1.db-journal"), marked).unwrap();
        let done = lab.store.clear(ID, &by("admin", T0 + 5), WAIT);
        let done = done.unwrap_or_else(|e| panic!("{name}: {e}"));
        assert!(!done.unchanged, "{name}");
        assert!(done.version >= 2, "{name}: {done:?}");
        if let Some(before) = before {
            assert!(done.version > before, "{name}: {done:?}");
        }
        assert_eq!(lab.names(), ["set-1.db"], "{name}");
        assert_eq!(marks_left(&lab), BTreeSet::new(), "{name}");
        let mut h = lab.open();
        assert_eq!(numbers(&mut h), [done.version], "{name}");
        assert_eq!(lab.rebuilt(&mut h, done.version), files(&[]), "{name}");
        assert_eq!(
            save_at(&mut h, &files(&[("a", b"1")]), T0 + 6)
                .unwrap()
                .outcome,
            SaveOutcome::Added(done.version + 1),
            "{name}"
        );
    }
}

#[test]
fn a_history_with_damaged_rows_is_emptied_all_the_same() {
    let sound = damageable();
    for sql in DAMAGE.iter().copied().chain([FLIPPED]) {
        let lab = sound.copy();
        lab.raw().execute_batch(sql).unwrap();
        let done = lab.store.clear(ID, &facts(T0 + 5), WAIT).unwrap();
        assert!(done.version > 2, "{sql}: {done:?}");
        assert_eq!(numbers(&mut lab.open()), [done.version], "{sql}");
    }
}

#[test]
fn a_replace_that_fails_halfway_leaves_the_old_file_or_the_new_one() {
    for at in 0..12 {
        let lab = damageable();
        lab.raw().execute_batch("DROP TABLE version").unwrap();
        let before = fs::read(lab.path()).unwrap();
        let mut seen = 0;
        let hook = move |_: Step| {
            seen += 1;
            match seen == at + 1 {
                true => Err(io::Error::from_raw_os_error(5)),
                false => Ok(()),
            }
        };
        let done = with_hook(hook, || lab.store.clear(ID, &facts(T0 + 5), WAIT));
        if done.is_err() && fs::read(lab.path()).unwrap() != before {
            assert_eq!(numbers(&mut lab.open()).len(), 1);
        }
        // The next try ends it.
        lab.store.clear(ID, &facts(T0 + 6), WAIT).unwrap();
        assert_eq!(numbers(&mut lab.open()).len(), 1);
        assert_eq!(lab.names(), ["set-1.db"]);
    }
}

#[test]
fn removing_a_history_takes_all_its_files_and_no_other() {
    let lab = Lab::with(&[files(&[("a", b"1")])]);
    lab.create_id("set-10", &files(&[("a", b"other")])).unwrap();
    let make = |name: &str| fs::write(lab.dir().join(name), b"MARK0123456789abcdef").unwrap();
    make("set-1.aside-17");
    make("set-1.db-journal");
    make("set-10.aside-17");
    fs::create_dir(lab.dir().join(".new-set-1.dead")).unwrap();
    lab.store.remove_leftovers(ID, WAIT).unwrap();
    assert_eq!(
        lab.names(),
        [
            "set-1.db",
            "set-1.db-journal",
            "set-10.aside-17",
            "set-10.db"
        ]
    );
    lab.store.remove(ID, WAIT).unwrap();
    assert_eq!(lab.names(), ["set-10.aside-17", "set-10.db"]);
    lab.store.remove(ID, WAIT).unwrap();
    assert_eq!(lab.store.file_bytes(ID), None);
    assert!(lab.store.file_bytes("set-10").unwrap() > 0);
    assert!(lab.store.remove("../x", WAIT).is_err());
}

#[test]
fn what_a_killed_commit_left_behind_the_end_goes_too() {
    // SQLite cuts the file after the commit. A kill in between leaves the removed pages there.
    let leave = |lab: &Lab| {
        let mut raw = fs::read(lab.path()).unwrap();
        raw.extend(b"MARK0123456789abcdef".repeat(512));
        fs::write(lab.path(), raw).unwrap();
        assert_eq!(marks_left(lab).len(), 1);
    };
    let data = files(&[("a", &noise(1, 9_000))]);
    let lab = Lab::with(&[files(&[]), data.clone()]);
    leave(&lab);
    let report = lab.open().thin(T0 + 2_000, u64::MAX).unwrap();
    assert_eq!(report.removed, [0u64; 0]);
    assert_eq!(marks_left(&lab), BTreeSet::new());
    assert_eq!(lab.rebuilt(&mut lab.open(), 2), data);
    lab.store.clear(ID, &facts(T0 + 3_000), WAIT).unwrap();
    leave(&lab);
    let again = lab.store.clear(ID, &facts(T0 + 4_000), WAIT).unwrap();
    assert_eq!((again.version, again.unchanged), (3, true));
    assert_eq!(marks_left(&lab), BTreeSet::new());
}
