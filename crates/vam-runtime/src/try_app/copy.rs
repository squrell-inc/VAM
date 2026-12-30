//! The throwaway copy of an app folder (UA-R45 to UA-R47, UA-R55).
//!
//! The guest makes it as root, from a folder that the agent's programs may change at any moment.
//! So every step goes from an open descriptor to a name inside it and never follows a link, and a
//! file that the app itself could not read is left out.

use std::collections::{BTreeMap, HashSet};
use std::ffi::{CString, OsStr};
use std::io::{Read, Write};
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use serde_json::Value;
use vam_spec::app_core::{Fault, MAX_APP_BYTES};
use vam_spec::app_files;
use vam_spec::app_manifest::{AppManifest, MAX_PINNED_BYTES, MAX_SNAPSHOT_BYTES};

use super::Hold;
use crate::primitives::{AGENT_GID, AGENT_UID};

/// Largest `page.blocks`, as publishing reads it.
const MAX_PROGRAM_BYTES: u64 = 1024 * 1024;
/// Most bytes of the app's data (UA-R46). The files without it have the limit of publishing.
const MAX_DATA_BYTES: u64 = 64 * 1024 * 1024;
const MAX_FILES: usize = 10_000;
/// Longest path inside the folder of an app made of files: each of its own files has a far shorter
/// one, and the paths of all are held in this process.
const MAX_PATH_BYTES: usize = 300;
/// How much of a longer path a fault shows.
const SHOWN_PATH_CHARS: usize = 80;
/// Each level of folders holds one descriptor open.
const MAX_DEPTH: usize = 100;
/// Names of left-out things the answer gives (UA-R46).
const MAX_LEFT_OUT: usize = 5;
/// How the folder of a copy is called: this, the process id, a number.
const PREFIX: &str = "vam-try-app-";
/// The data folder of an app made of files, which is none of its files.
const SMALL_DATA: &str = "data";
/// What is copied of its data (FA-R93): the database, and what SQLite needs to repair a write that
/// was cut off.
const SMALL_FILES: [&str; 3] = ["app.db", "app.db-wal", "app.db-journal"];
/// How often that is copied when it keeps changing.
const TRIES: usize = 3;

/// Why there is no copy.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum CopyStop {
    AppTooLarge(String),
    DataTooLarge,
    OutOfTime,
    Failed(String),
    /// The data of an app made of files changed during every try to copy it, or the time ran out
    /// after a try that it changed in.
    KeptChanging,
    /// The data of an app made of files that did not change was not copied in time.
    SmallDataSlow,
    /// A file of the data that the app itself may not read.
    Unreadable(&'static str),
    /// A link, a folder or a file with a second name where the data has a plain file, or `data`
    /// where it has no folder.
    NotAFile(&'static str),
    SmallDataTooLarge,
}

impl CopyStop {
    pub(super) fn text(&self, limit: Duration) -> String {
        match self {
            Self::AppTooLarge(why) => format!("app_too_large: {why}"),
            Self::DataTooLarge => format!(
                "data_too_large: the app's data is over {} MiB; test with data `empty`",
                MAX_DATA_BYTES / (1024 * 1024)
            ),
            Self::OutOfTime => format!(
                "app_too_large: the app could not be copied in {} seconds",
                limit.as_secs()
            ),
            Self::Failed(why) => {
                super::machine_unavailable(&format!("the app could not be copied ({why})"))
            }
            Self::KeptChanging => {
                "app_busy: the app's data kept changing while it was copied; try again later"
                    .to_string()
            }
            Self::SmallDataSlow => format!(
                "data_too_large: the app's data could not be copied in {} seconds; test with \
                 data `sample` or `empty`",
                limit.as_secs()
            ),
            Self::Unreadable(name) => {
                format!("damaged: {name} can't be read; no button was pressed")
            }
            Self::NotAFile(SMALL_DATA) => format!(
                "damaged: {SMALL_DATA} is a link or a file, not a folder; no button was pressed"
            ),
            Self::NotAFile(name) => {
                format!("damaged: {name} is a link or a folder, not a file; no button was pressed")
            }
            Self::SmallDataTooLarge => format!(
                "data_too_large: the app's data is over {} MiB; test with data `sample` or `empty`",
                MAX_DATA_BYTES / (1024 * 1024)
            ),
        }
    }
}

impl From<std::io::Error> for CopyStop {
    fn from(e: std::io::Error) -> Self {
        Self::Failed(e.to_string())
    }
}

/// Opens `name` inside `dir`, never through a link and never waiting on a pipe.
fn open_at(dir: &OwnedFd, name: &OsStr, flags: i32) -> std::io::Result<OwnedFd> {
    let name = CString::new(name.as_bytes())?;
    let flags = flags | libc::O_RDONLY | libc::O_NOFOLLOW | libc::O_NONBLOCK | libc::O_CLOEXEC;
    // SAFETY: a valid descriptor and C string; the result is checked.
    let raw = unsafe { libc::openat(dir.as_raw_fd(), name.as_ptr(), flags) };
    if raw < 0 {
        return Err(std::io::Error::last_os_error());
    }
    // SAFETY: a fresh descriptor that nothing else owns.
    Ok(unsafe { OwnedFd::from_raw_fd(raw) })
}

/// What `name` inside `dir` is, without following or opening it.
fn stat_at(dir: &OwnedFd, name: &OsStr) -> std::io::Result<libc::stat> {
    let name = CString::new(name.as_bytes())?;
    // SAFETY: `stat` is plain data; a valid descriptor and C string; the result is checked.
    unsafe {
        let mut stat: libc::stat = std::mem::zeroed();
        let flags = libc::AT_SYMLINK_NOFOLLOW;
        if libc::fstatat(dir.as_raw_fd(), name.as_ptr(), &mut stat, flags) != 0 {
            return Err(std::io::Error::last_os_error());
        }
        Ok(stat)
    }
}

fn stat_of(fd: &OwnedFd) -> std::io::Result<libc::stat> {
    // SAFETY: `stat` is plain data; a valid descriptor; the result is checked.
    unsafe {
        let mut stat: libc::stat = std::mem::zeroed();
        if libc::fstat(fd.as_raw_fd(), &mut stat) != 0 {
            return Err(std::io::Error::last_os_error());
        }
        Ok(stat)
    }
}

fn is(stat: &libc::stat, kind: libc::mode_t) -> bool {
    stat.st_mode & libc::S_IFMT == kind
}

fn running_as_root() -> bool {
    // SAFETY: geteuid has no preconditions and cannot fail.
    unsafe { libc::geteuid() == 0 }
}

/// Whether the app's own user may read this. The guest reads as root: without the look, a hard
/// link to a file of the guest would end up readable in the copy.
fn app_may_read(stat: &libc::stat) -> bool {
    let bit = if stat.st_uid == AGENT_UID {
        0o400
    } else if stat.st_gid == AGENT_GID {
        0o040
    } else {
        0o004
    };
    !running_as_root() || stat.st_mode & bit != 0
}

/// The app folder in the workspace, opened without following a link.
pub(super) struct AppFolder(OwnedFd);

impl AppFolder {
    pub(super) fn open(workspace: &Path, names: &[String]) -> Result<Self, String> {
        let not_found = |e: std::io::Error| {
            format!(
                "page_not_found_in_workspace: `{}` is not a folder in the workspace ({e})",
                names.join("/")
            )
        };
        let mut dir: OwnedFd = std::fs::File::open(workspace).map_err(not_found)?.into();
        for name in names {
            dir = open_at(&dir, OsStr::new(name), libc::O_DIRECTORY).map_err(not_found)?;
        }
        Ok(Self(dir))
    }

    /// One plain file of the folder, up to `max` bytes.
    pub(super) fn read(&self, name: &str, max: usize) -> Result<Vec<u8>, String> {
        let file = open_at(&self.0, OsStr::new(name), 0).map_err(|e| e.to_string())?;
        let stat = stat_of(&file).map_err(|e| e.to_string())?;
        if !is(&stat, libc::S_IFREG) || !app_may_read(&stat) {
            return Err("not a file the app can read".to_string());
        }
        if stat.st_size as u64 > max as u64 {
            return Err(format!(
                "the file is {} bytes, over its limit",
                stat.st_size
            ));
        }
        let mut bytes = Vec::new();
        std::fs::File::from(file)
            .take(max as u64)
            .read_to_end(&mut bytes)
            .map_err(|e| e.to_string())?;
        Ok(bytes)
    }

    /// The files of an app made of files as they are now (FA-R90): every plain file outside
    /// `data/`, by name, with the bytes of those that an app may have. Any other stays empty, as
    /// the reader judges it by its name. Links are left out. Names and sizes are judged before any
    /// file is read. The listing stops at `stop_at`.
    pub(super) fn small_files(
        &self,
        stop_at: Instant,
    ) -> Result<BTreeMap<String, Vec<u8>>, Vec<Fault>> {
        self.small_files_with(stop_at, || ())
    }

    /// [`Self::small_files`], with `listed` run between the sizes and the reading, where a test
    /// changes the folder.
    fn small_files_with(
        &self,
        stop_at: Instant,
        listed: impl FnOnce(),
    ) -> Result<BTreeMap<String, Vec<u8>>, Vec<Fault>> {
        let mut listing = Listing {
            stop_at,
            seen: 0,
            found: Vec::new(),
            named: &mut |_| (),
        };
        listing.folder(&self.0, "", 0)?;
        let found = listing.found;
        let sizes = |found: &[(String, u64)]| {
            let sizes: Vec<(&str, u64)> = found.iter().map(|(n, s)| (n.as_str(), *s)).collect();
            app_files::too_large(&sizes).map_or(Ok(()), Err)
        };
        sizes(&found)?;
        listed();

        let mut files = BTreeMap::new();
        let mut read = Vec::new();
        // One byte more than fits, so that a file that grew since is seen.
        let mut room = MAX_APP_BYTES + 1;
        for (name, _) in found {
            if !app_files::is_app_file(&name) {
                files.insert(name, Vec::new());
                continue;
            }
            match self.read_small(&name, room) {
                Ok(Some(bytes)) => {
                    room -= bytes.len();
                    read.push((name.clone(), bytes.len() as u64));
                    files.insert(name, bytes);
                }
                // Gone, or a link by now: the reader says what is missing.
                Ok(None) => {}
                Err(e) => return Err(unread(&name, format!("the file can't be read ({e})"))),
            }
        }
        sizes(&read)?;
        Ok(files)
    }

    /// One file of the app by its name inside the folder, at most `most` bytes. `None` when no
    /// plain file that the app can read is there now. No link is followed.
    fn read_small(&self, name: &str, most: usize) -> std::io::Result<Option<Vec<u8>>> {
        let (folders, file) = name.rsplit_once('/').unwrap_or(("", name));
        let mut dir = self.0.try_clone()?;
        let step = |dir: &OwnedFd, name: &str, flags| match open_at(dir, OsStr::new(name), flags) {
            Ok(opened) => Ok(Some(opened)),
            Err(e) if not_there(&e) => Ok(None),
            Err(e) => Err(e),
        };
        for folder in folders.split('/').filter(|f| !f.is_empty()) {
            let Some(next) = step(&dir, folder, libc::O_DIRECTORY)? else {
                return Ok(None);
            };
            dir = next;
        }
        let Some(file) = step(&dir, file, 0)? else {
            return Ok(None);
        };
        let stat = stat_of(&file)?;
        if !is(&stat, libc::S_IFREG) || !app_may_read(&stat) {
            return Ok(None);
        }
        let mut bytes = Vec::new();
        std::fs::File::from(file)
            .take(most as u64)
            .read_to_end(&mut bytes)?;
        Ok(Some(bytes))
    }
}

/// Whether an open failed because no plain file or folder has the name: it is gone, a link, a
/// socket, or no folder on the way.
fn not_there(e: &std::io::Error) -> bool {
    matches!(
        e.raw_os_error(),
        Some(libc::ENOENT | libc::ENOTDIR | libc::ELOOP | libc::ENXIO)
    )
}

/// A fault for what kept the files of an app from being read.
fn unread(file: &str, wrong: String) -> Vec<Fault> {
    vec![Fault {
        file: file.to_string(),
        line: None,
        place: None,
        wrong,
        fix: "Keep only the app's own files in its folder.".to_string(),
    }]
}

/// The walk that lists the plain files of an app made of files with their sizes, `data/` left out.
struct Listing<'a> {
    stop_at: Instant,
    /// Every name that was listed, so that the walk has an end.
    seen: usize,
    found: Vec<(String, u64)>,
    /// Told each name before it is looked at, where a test changes the folder.
    named: &'a mut dyn FnMut(&str),
}

impl Listing<'_> {
    /// Lists `dir` and its folders. Only folders are opened.
    fn folder(&mut self, dir: &OwnedFd, relative: &str, depth: usize) -> Result<(), Vec<Fault>> {
        let refused = |wrong: String| unread("app.blocks", wrong);
        let failed = |e: std::io::Error| refused(format!("the app's files can't be listed ({e})"));
        if depth > MAX_DEPTH {
            return Err(refused(format!(
                "its folders are nested more than {MAX_DEPTH} deep"
            )));
        }
        let listed =
            std::fs::read_dir(format!("/proc/self/fd/{}", dir.as_raw_fd())).map_err(failed)?;
        for entry in listed {
            if Instant::now() >= self.stop_at {
                return Err(refused(
                    "the app's files were not listed in the test's time".to_string(),
                ));
            }
            let name = entry.map_err(failed)?.file_name();
            let inside = match relative {
                "" => name.to_string_lossy().into_owned(),
                _ => format!("{relative}/{}", name.to_string_lossy()),
            };
            // Counted before the look, so that names that come and go count too.
            if inside != SMALL_DATA {
                self.seen += 1;
                if self.seen > MAX_FILES {
                    return Err(refused(format!(
                        "the app folder holds more than {MAX_FILES} files"
                    )));
                }
            }
            if inside.len() > MAX_PATH_BYTES {
                let shown: String = inside.chars().take(SHOWN_PATH_CHARS).collect();
                return Err(unread(
                    &format!("{shown}..."),
                    format!("its path is over {MAX_PATH_BYTES} bytes"),
                ));
            }
            (self.named)(&inside);
            // Gone since it was listed.
            let Ok(stat) = stat_at(dir, &name) else {
                continue;
            };
            if is(&stat, libc::S_IFDIR) {
                if inside == SMALL_DATA {
                    continue;
                }
                if let Ok(child) = open_at(dir, &name, libc::O_DIRECTORY) {
                    self.folder(&child, &inside, depth + 1)?;
                }
            } else if is(&stat, libc::S_IFREG) && app_may_read(&stat) {
                self.found.push((inside, stat.st_size as u64));
            }
        }
        Ok(())
    }
}

/// The copies in use in this process: the sweep leaves them alone.
static LIVE: Mutex<Option<HashSet<PathBuf>>> = Mutex::new(None);

fn live(change: impl FnOnce(&mut HashSet<PathBuf>)) {
    let mut live = LIVE.lock().unwrap_or_else(|e| e.into_inner());
    change(live.get_or_insert_with(HashSet::new));
}

/// The copy. Dropping it deletes it.
#[derive(Debug)]
pub(super) struct AppCopy {
    /// Holds `app` and `tmp`, and nothing of it is writable by the app but those two.
    pub(super) root: PathBuf,
    pub(super) app: PathBuf,
    pub(super) tmp: PathBuf,
    /// Unique to the call.
    pub(super) id: String,
    /// The files a publish would pin, relative to the app folder.
    pub(super) pinned: Vec<String>,
    /// The first things that are not in the copy.
    pub(super) left_out: Vec<String>,
    /// The Blocks program, or the page fault it stands for.
    pub(super) program: Result<String, String>,
    /// The data the page opens with: the snapshot, when it is a JSON object of a fair size.
    pub(super) snapshot: Option<Value>,
}

impl AppCopy {
    /// Copies the folder. Stops at `stop_at`; a copy that is not complete is deleted. `hold` keeps
    /// real presses waiting, so it is given back before anything else is done.
    pub(super) fn make(
        folder: &AppFolder,
        manifest: &AppManifest,
        with_data: bool,
        scratch: &Path,
        stop_at: Instant,
        hold: Hold,
    ) -> Result<Self, CopyStop> {
        let mut copy = Self::empty(scratch)?;
        let mut walk = Walk {
            manifest,
            with_data,
            stop_at,
            files: 0,
            app_bytes: 0,
            data_bytes: 0,
            pinned: Vec::new(),
            left_out: Vec::new(),
        };
        let folder_stat = stat_of(&folder.0)?;
        let walked = walk.folder(&folder.0, "", &copy.app, 0);
        drop(hold);
        walked?;
        settle(&copy.app, &folder_stat, 0o700)?;
        copy.pinned = walk.pinned;
        copy.left_out = walk.left_out;
        // Read while the copy is closed and holds only plain files. Once it is open, a program of
        // the agent could put a link in it, and this process reads as root.
        copy.program = read_program(&copy.app.join(&manifest.page), &manifest.page);
        copy.snapshot = read_snapshot(&copy.app, manifest);
        // Only now can the app's user reach the folder.
        std::fs::set_permissions(&copy.root, std::fs::Permissions::from_mode(0o755))?;
        Ok(copy)
    }

    /// The folders of a copy, closed to everyone else until it is complete.
    fn empty(scratch: &Path) -> Result<Self, CopyStop> {
        static NUMBER: AtomicU64 = AtomicU64::new(0);
        let since_1970 = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default();
        let id = format!(
            "{}-{:x}{:x}",
            std::process::id(),
            since_1970.as_micros(),
            NUMBER.fetch_add(1, Ordering::Relaxed)
        );
        let root = scratch.join(format!("{PREFIX}{id}"));
        let closed = |path: &Path| std::fs::DirBuilder::new().mode(0o700).create(path);
        closed(&root)?;
        live(|live| {
            live.insert(root.clone());
        });
        // From here on a drop deletes it.
        let copy = Self {
            app: root.join("app"),
            tmp: root.join("tmp"),
            root,
            id,
            pinned: Vec::new(),
            left_out: Vec::new(),
            program: Err(String::new()),
            snapshot: None,
        };
        closed(&copy.app)?;
        closed(&copy.tmp)?;
        if running_as_root() {
            std::os::unix::fs::chown(&copy.tmp, Some(AGENT_UID), Some(AGENT_GID))?;
        }
        Ok(copy)
    }
}

/// The snapshot of a copy that is still closed.
fn read_snapshot(app: &Path, manifest: &AppManifest) -> Option<Value> {
    let path = app.join(manifest.snapshot.as_deref()?);
    if std::fs::metadata(&path).ok()?.len() > MAX_SNAPSHOT_BYTES as u64 {
        return None;
    }
    let value: Value = serde_json::from_slice(&std::fs::read(path).ok()?).ok()?;
    value.is_object().then_some(value)
}

/// The Blocks program of a copy that is still closed, or the page fault it stands for.
fn read_program(path: &Path, name: &str) -> Result<String, String> {
    let size = std::fs::metadata(path)
        .map_err(|_| format!("{name} is missing"))?
        .len();
    if size > MAX_PROGRAM_BYTES {
        return Err(format!("{name}: the file is {size} bytes, over its limit"));
    }
    let bytes = std::fs::read(path).map_err(|e| format!("{name}: {e}"))?;
    String::from_utf8(bytes).map_err(|_| format!("{name} is not UTF-8 text"))
}

impl Drop for AppCopy {
    fn drop(&mut self) {
        delete(&self.root);
        live(|live| {
            live.remove(&self.root);
        });
    }
}

/// Deletes a copy, links in it not followed. A program that left its press's group may still be
/// writing there, so it tries more than once; the next test deletes what is left.
fn delete(root: &Path) {
    for _ in 0..3 {
        match std::fs::remove_dir_all(root) {
            Ok(()) => return,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return,
            Err(_) => std::thread::sleep(Duration::from_millis(5)),
        }
    }
}

/// Deletes the copies that a crash left: those of a process that is gone, or of this one but not
/// in use.
pub(super) fn sweep(scratch: &Path) {
    let Ok(entries) = std::fs::read_dir(scratch) else {
        return;
    };
    for entry in entries.flatten() {
        let name = entry.file_name();
        let Some(rest) = name.to_str().and_then(|n| n.strip_prefix(PREFIX)) else {
            continue;
        };
        let owner = rest.split('-').next().and_then(|p| p.parse::<u32>().ok());
        let left_over = match owner {
            Some(pid) if pid == std::process::id() => {
                let mut in_use = false;
                live(|live| in_use = live.contains(&entry.path()));
                !in_use
            }
            Some(pid) => !process_exists(pid),
            None => true,
        };
        if left_over {
            delete(&entry.path());
        }
    }
}

fn process_exists(pid: u32) -> bool {
    let Some(pid) = i32::try_from(pid).ok().filter(|p| *p > 0) else {
        return false;
    };
    // SAFETY: signal 0 only checks existence.
    let found = unsafe { libc::kill(pid, 0) } == 0;
    found || std::io::Error::last_os_error().raw_os_error() == Some(libc::EPERM)
}

/// Gives a finished file or folder the owner and the mode it has in the app, without the special
/// bits. `at_least` keeps a folder open to its owner.
fn settle(path: &Path, stat: &libc::stat, at_least: u32) -> std::io::Result<()> {
    if running_as_root() {
        std::os::unix::fs::chown(path, Some(stat.st_uid), Some(stat.st_gid))?;
    }
    let mode = (stat.st_mode & 0o777) | at_least;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode))
}

/// Copies the first `bytes` of `source` to the new file `to`; `false` when it ends before that.
fn copy_bytes(source: OwnedFd, to: &Path, bytes: u64, stop_at: Instant) -> Result<bool, CopyStop> {
    let mut source = std::fs::File::from(source);
    let mut target = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(to)?;
    let mut rest = bytes;
    let mut block = vec![0u8; 256 * 1024];
    while rest > 0 {
        if Instant::now() >= stop_at {
            return Err(CopyStop::OutOfTime);
        }
        let most = block.len().min(rest as usize);
        let n = source.read(&mut block[..most])?;
        if n == 0 {
            break;
        }
        target.write_all(&block[..n])?;
        rest -= n as u64;
    }
    Ok(rest == 0)
}

// ---- the data of an app made of files -----------------------------------------------------------

/// The data of an app made of files in a folder of its own, for a test (FA-R93). Dropping it
/// deletes it.
#[derive(Debug)]
pub(super) struct SmallCopy {
    /// The copy's data folder, opened: the lock of the core is set on it.
    pub(super) folder: OwnedFd,
    /// Its real path, `<root>/app/data`: the core follows no link anywhere in it.
    pub(super) path: PathBuf,
    _copy: AppCopy,
}

/// Where a test changes the app's files while they are copied.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Step {
    /// The files were looked at, and none is opened.
    Looked,
    /// They are copied, and not yet looked at again.
    Copied,
}

impl SmallCopy {
    /// Makes the data folder of a test: with `with_data` it holds the app's database as it is at
    /// one moment, else nothing. `hold` keeps real presses waiting, so only a test that reads data
    /// takes it, and it is given back as soon as the files are read.
    pub(super) fn make(
        app: &AppFolder,
        with_data: bool,
        scratch: &Path,
        stop_at: Instant,
        hold: Option<Hold>,
    ) -> Result<Self, CopyStop> {
        Self::make_with(app, with_data, scratch, stop_at, hold, &mut |_| ())
    }

    fn make_with(
        app: &AppFolder,
        with_data: bool,
        scratch: &Path,
        stop_at: Instant,
        hold: Option<Hold>,
        meanwhile: &mut dyn FnMut(Step),
    ) -> Result<Self, CopyStop> {
        // Closed to everyone else until it is complete.
        let copy = AppCopy::empty(scratch)?;
        let data = copy.app.join(SMALL_DATA);
        std::fs::DirBuilder::new().mode(0o700).create(&data)?;
        let copied = match with_data {
            true => copy_data(&app.0, &data, stop_at, meanwhile),
            false => Ok(()),
        };
        drop(hold);
        copied?;
        let path = data.canonicalize()?;
        let folder: OwnedFd = std::fs::File::open(&path)?.into();
        // The data folder is the agent's user's. Those around it are not, and are opened to that
        // user last.
        if running_as_root() {
            std::os::unix::fs::lchown(&path, Some(AGENT_UID), Some(AGENT_GID))?;
        }
        for around in [&copy.app, &copy.root] {
            std::fs::set_permissions(around, std::fs::Permissions::from_mode(0o755))?;
        }
        Ok(Self {
            folder,
            path,
            _copy: copy,
        })
    }
}

/// Whether there may be data to copy: anything at `data/app.db`, or a `data` that can't be looked
/// into, which the copy then says.
pub(super) fn has_data(app: &AppFolder) -> bool {
    let gone = |e: &std::io::Error| e.kind() == std::io::ErrorKind::NotFound;
    match open_at(&app.0, OsStr::new(SMALL_DATA), libc::O_DIRECTORY) {
        Ok(data) => !matches!(stat_at(&data, OsStr::new(SMALL_FILES[0])), Err(e) if gone(&e)),
        Err(e) => !gone(&e),
    }
}

/// What tells whether a file changed while it was copied: device, inode, size and both times.
type Stamp = (libc::dev_t, libc::ino_t, libc::off_t, [i64; 4]);

fn stamp(stat: &libc::stat) -> Stamp {
    let times = [
        stat.st_mtime,
        stat.st_mtime_nsec,
        stat.st_ctime,
        stat.st_ctime_nsec,
    ];
    (stat.st_dev, stat.st_ino, stat.st_size, times)
}

/// The database and its helper files as they are, none opened. What the core would not open is
/// refused here: a copy of its bytes would look like a plain file.
fn look(data: &OwnedFd) -> Result<[Option<Stamp>; 3], CopyStop> {
    let mut found = [None; 3];
    for (found, name) in found.iter_mut().zip(SMALL_FILES) {
        match stat_at(data, OsStr::new(name)) {
            Ok(stat) if is(&stat, libc::S_IFREG) && stat.st_nlink == 1 => {
                *found = Some(stamp(&stat));
            }
            Ok(_) => return Err(CopyStop::NotAFile(name)),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(e.into()),
        }
    }
    Ok(found)
}

/// Copies the data of the app folder `app` into `to`, anew while it changes.
fn copy_data(
    app: &OwnedFd,
    to: &Path,
    stop_at: Instant,
    meanwhile: &mut dyn FnMut(Step),
) -> Result<(), CopyStop> {
    let mut changed = false;
    for _ in 0..TRIES {
        for name in SMALL_FILES {
            match std::fs::remove_file(to.join(name)) {
                Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(e.into()),
                _ => {}
            }
        }
        let tried = match Instant::now() >= stop_at {
            true => Err(CopyStop::OutOfTime),
            false => copy_once(app, to, stop_at, meanwhile),
        };
        match tried {
            Ok(true) => return Ok(()),
            Ok(false) => changed = true,
            // Data that keeps changing is not data that is slow to copy.
            Err(CopyStop::OutOfTime) if changed => break,
            Err(stop) => return Err(stop),
        }
    }
    Err(CopyStop::KeptChanging)
}

/// One try: `false` when a file changed while it was copied.
fn copy_once(
    app: &OwnedFd,
    to: &Path,
    stop_at: Instant,
    meanwhile: &mut dyn FnMut(Step),
) -> Result<bool, CopyStop> {
    let data = match open_at(app, OsStr::new(SMALL_DATA), libc::O_DIRECTORY) {
        Ok(data) => data,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(true),
        Err(e) if not_there(&e) => return Err(CopyStop::NotAFile(SMALL_DATA)),
        Err(e) => return Err(e.into()),
    };
    let before = look(&data)?;
    // Without a database the test starts as with `empty`.
    if before[0].is_none() {
        return Ok(true);
    }
    let bytes = before
        .iter()
        .flatten()
        .fold(0u64, |sum, stamp| sum.saturating_add(stamp.2 as u64));
    // A file with holes is judged by its full size before any of it is read.
    if bytes > MAX_DATA_BYTES {
        return Err(CopyStop::SmallDataTooLarge);
    }
    meanwhile(Step::Looked);
    for (name, seen) in SMALL_FILES.into_iter().zip(before) {
        let Some(seen) = seen else {
            continue;
        };
        let source = match open_at(&data, OsStr::new(name), 0) {
            Ok(source) => source,
            // The next try says what is there now.
            Err(e) if not_there(&e) => return Ok(false),
            Err(e) if e.kind() == std::io::ErrorKind::PermissionDenied => {
                return Err(CopyStop::Unreadable(name))
            }
            Err(e) => return Err(e.into()),
        };
        let stat = stat_of(&source)?;
        if stamp(&stat) != seen {
            return Ok(false);
        }
        // This reads as root, and the copy is the agent's.
        if !app_may_read(&stat) {
            return Err(CopyStop::Unreadable(name));
        }
        let to = to.join(name);
        if !copy_bytes(source, &to, seen.2 as u64, stop_at)? {
            return Ok(false);
        }
        if running_as_root() {
            std::os::unix::fs::lchown(&to, Some(AGENT_UID), Some(AGENT_GID))?;
        }
    }
    meanwhile(Step::Copied);
    // The same files with the same stamps, or it is not one moment's data.
    Ok(matches!(look(&data), Ok(after) if after == before))
}

/// One walk through the app folder.
struct Walk<'a> {
    manifest: &'a AppManifest,
    with_data: bool,
    stop_at: Instant,
    files: usize,
    app_bytes: u64,
    data_bytes: u64,
    pinned: Vec<String>,
    left_out: Vec<String>,
}

impl Walk<'_> {
    /// Whether this is the data folder, in it, or the snapshot: what a publish does not pin.
    fn is_data(&self, relative: &str) -> bool {
        let in_folder = self.manifest.data_folder.as_deref().is_some_and(|data| {
            relative
                .strip_prefix(data)
                .is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
        });
        in_folder || self.manifest.snapshot.as_deref() == Some(relative)
    }

    fn leave_out(&mut self, relative: &str, why: &str) {
        if self.left_out.len() < MAX_LEFT_OUT {
            self.left_out.push(format!("{relative} ({why})"));
        }
    }

    fn in_time(&self) -> Result<(), CopyStop> {
        if Instant::now() >= self.stop_at {
            return Err(CopyStop::OutOfTime);
        }
        Ok(())
    }

    fn folder(
        &mut self,
        from: &OwnedFd,
        relative: &str,
        to: &Path,
        depth: usize,
    ) -> Result<(), CopyStop> {
        if depth > MAX_DEPTH {
            return Err(CopyStop::AppTooLarge(format!(
                "its folders are nested more than {MAX_DEPTH} deep"
            )));
        }
        // The open folder itself, whatever its path means by now.
        let listed = std::fs::read_dir(format!("/proc/self/fd/{}", from.as_raw_fd()))?;
        for entry in listed {
            self.in_time()?;
            let name = entry?.file_name();
            let inside = match relative {
                "" => name.to_string_lossy().into_owned(),
                _ => format!("{relative}/{}", name.to_string_lossy()),
            };
            if !self.with_data && self.is_data(&inside) {
                continue;
            }
            // Gone since it was listed.
            let Ok(stat) = stat_at(from, &name) else {
                continue;
            };
            if is(&stat, libc::S_IFLNK) {
                self.leave_out(&inside, "a link");
            } else if is(&stat, libc::S_IFDIR) {
                let Ok(child) = open_at(from, &name, libc::O_DIRECTORY) else {
                    self.leave_out(&inside, "can't be opened");
                    continue;
                };
                let stat = stat_of(&child)?;
                let to = to.join(&name);
                std::fs::DirBuilder::new().mode(0o700).create(&to)?;
                self.folder(&child, &inside, &to, depth + 1)?;
                settle(&to, &stat, 0)?;
            } else if is(&stat, libc::S_IFREG) {
                self.file(from, &name, &inside, &to.join(&name))?;
            } else {
                self.leave_out(&inside, "not a file");
            }
        }
        Ok(())
    }

    fn file(
        &mut self,
        from: &OwnedFd,
        name: &OsStr,
        relative: &str,
        to: &Path,
    ) -> Result<(), CopyStop> {
        let Ok(source) = open_at(from, name, 0) else {
            self.leave_out(relative, "can't be opened");
            return Ok(());
        };
        let stat = stat_of(&source)?;
        if !is(&stat, libc::S_IFREG) || !app_may_read(&stat) {
            self.leave_out(relative, "not a file the app can read");
            return Ok(());
        }
        self.files += 1;
        if self.files > MAX_FILES {
            return Err(CopyStop::AppTooLarge(format!(
                "the app folder holds more than {MAX_FILES} files"
            )));
        }
        let data = self.is_data(relative);
        // A file with holes is judged by its full size before any of it is read.
        self.count(data, stat.st_size as u64)?;
        copy_bytes(source, to, stat.st_size as u64, self.stop_at)?;
        settle(to, &stat, 0)?;
        if !data {
            self.pinned.push(relative.to_string());
        }
        Ok(())
    }

    fn count(&mut self, data: bool, bytes: u64) -> Result<(), CopyStop> {
        if data {
            self.data_bytes += bytes;
            if self.data_bytes > MAX_DATA_BYTES {
                return Err(CopyStop::DataTooLarge);
            }
        } else {
            self.app_bytes += bytes;
            if self.app_bytes > MAX_PINNED_BYTES {
                return Err(CopyStop::AppTooLarge(format!(
                    "the app folder's files, without its data, are over {} MiB",
                    MAX_PINNED_BYTES / (1024 * 1024)
                )));
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests;
