//! Folders, locks, syncs and renames around the history files.

use std::fs::{self, DirBuilder, File, OpenOptions, Permissions};
use std::io;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt, PermissionsExt};
use std::os::unix::io::AsRawFd;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use super::error::Kind;
use super::Patience;

/// The points where a test can watch the order of disk work or make it fail.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Step {
    /// The new history file, complete, before it gets its name.
    SyncFile,
    /// `data-sets/`.
    SyncFolder,
    /// The folder that holds `data-sets/`.
    SyncParent,
    WriteTarget,
    PublishTarget,
}

#[cfg(not(test))]
pub(super) fn step(_: Step) -> io::Result<()> {
    Ok(())
}

#[cfg(test)]
pub(super) use super::tests::step;

/// Forces a file or folder to disk. Never call it on a history file that has its name.
pub(super) fn sync(path: &Path, which: Step) -> Result<(), Kind> {
    step(which)
        .and_then(|()| File::open(path)?.sync_all())
        .map_err(|e| Kind::io("force to disk", &e))
}

/// Makes `data-sets/` for this user only, whatever the umask.
pub(super) fn make_private_dir(dir: &Path) -> Result<(), Kind> {
    const STEP: &str = "make the folder";
    match DirBuilder::new().mode(0o700).create(dir) {
        Err(e) if e.kind() != io::ErrorKind::AlreadyExists => return Err(Kind::io(STEP, &e)),
        _ => {}
    }
    let mode = fs::symlink_metadata(dir)
        .map_err(|e| Kind::io(STEP, &e))?
        .permissions()
        .mode();
    if mode & 0o777 != 0o700 {
        set_mode(dir, 0o700, STEP)?;
    }
    Ok(())
}

fn set_mode(path: &Path, mode: u32, step: &'static str) -> Result<(), Kind> {
    fs::set_permissions(path, Permissions::from_mode(mode)).map_err(|e| Kind::io(step, &e))
}

/// An empty file for this user only. SQLite gives the journal the same rights.
pub(super) fn make_private_file(path: &Path) -> Result<(), Kind> {
    const STEP: &str = "make the file";
    OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(path)
        .map_err(|e| Kind::io(STEP, &e))?;
    set_mode(path, 0o600, STEP)
}

/// Takes the lock of an open folder, if nobody has it. The system drops it when the holder dies.
fn try_lock(folder: &File) -> Result<bool, Kind> {
    // SAFETY: `flock` on a descriptor that `folder` owns and keeps open during the call.
    if unsafe { libc::flock(folder.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } == 0 {
        return Ok(true);
    }
    let e = io::Error::last_os_error();
    match e.raw_os_error() {
        Some(libc::EWOULDBLOCK | libc::EINTR) => Ok(false),
        _ => Err(Kind::io("lock", &e)),
    }
}

/// A folder with work in progress. Dropping it removes the folder and then its lock, if any.
#[derive(Debug)]
pub(super) struct Unfinished {
    path: PathBuf,
    published: bool,
    _lock: Option<File>,
}

impl Drop for Unfinished {
    fn drop(&mut self) {
        if !self.published {
            let _ = fs::remove_dir_all(&self.path);
        }
    }
}

/// A name part that no other live or dead process has used here.
fn nonce() -> String {
    static COUNT: AtomicU64 = AtomicU64::new(0);
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos());
    let count = COUNT.fetch_add(1, Ordering::Relaxed);
    format!("{}-{now:x}-{count}", std::process::id())
}

impl Unfinished {
    fn make(path: PathBuf) -> Result<Self, Kind> {
        const STEP: &str = "make a work folder";
        DirBuilder::new()
            .mode(0o700)
            .create(&path)
            .map_err(|e| Kind::io(STEP, &e))?;
        let made = Self {
            path,
            published: false,
            _lock: None,
        };
        set_mode(&made.path, 0o700, STEP)?;
        Ok(made)
    }

    /// The work folder of a rebuild, on the same disk as its target.
    pub(super) fn beside(target: &Path) -> Result<Self, Kind> {
        let parent = target.parent().ok_or(Kind::TargetExists).map(|p| {
            if p.as_os_str().is_empty() {
                Path::new(".")
            } else {
                p
            }
        })?;
        Self::make(parent.join(format!(".rebuild-{}", nonce())))
    }

    pub(super) fn path(&self) -> &Path {
        &self.path
    }

    /// Gives the finished folder its name, unless something has that name by now.
    pub(super) fn publish(mut self, target: &Path) -> Result<(), Kind> {
        const STEP: &str = "finish the rebuild";
        set_mode(&self.path, 0o755, STEP)?;
        step(Step::PublishTarget).map_err(|e| Kind::io(STEP, &e))?;
        rename_new(&self.path, target, Kind::TargetExists)?;
        self.published = true;
        Ok(())
    }
}

/// An id has no '.', so no other id's work folder starts like this.
fn new_prefix(id: &str) -> String {
    format!(".new-{id}.")
}

/// Removes a file that may not be there. Answers whether it was.
fn remove_file(path: &Path) -> Result<bool, Kind> {
    match fs::remove_file(path) {
        Ok(()) => Ok(true),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(Kind::io("remove a file", &e)),
    }
}

/// Whether a journal lies beside a history file.
pub(super) fn has_journal(history: &Path) -> bool {
    let mut journal = history.as_os_str().to_owned();
    journal.push("-journal");
    Path::new(&journal).exists()
}

/// Removes what SQLite keeps beside a history file, in any journal mode.
pub(super) fn remove_journals(history: &Path) -> Result<(), Kind> {
    for end in ["-journal", "-wal", "-shm"] {
        let mut name = history.as_os_str().to_os_string();
        name.push(end);
        remove_file(Path::new(&name))?;
    }
    Ok(())
}

/// Removes a history file for good. Nobody may have it open for writing.
pub(super) fn remove_history(history: &Path) -> Result<(), Kind> {
    remove_file(history)?;
    remove_journals(history)
}

/// Removes the histories of this id that were set aside, and what dead creates of it left.
pub(super) fn remove_leftovers(dir: &Path, id: &str, patience: &Patience) -> Result<(), Kind> {
    const STEP: &str = "remove set-aside histories";
    let aside = format!("{id}.aside-");
    let entries = match fs::read_dir(dir) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(()),
        entries => entries.map_err(|e| Kind::io(STEP, &e))?,
    };
    for entry in entries {
        let entry = entry.map_err(|e| Kind::io(STEP, &e))?;
        if entry.file_name().as_bytes().starts_with(aside.as_bytes()) {
            remove_file(&entry.path())?;
        }
    }
    drop(begin_create(dir, id, patience)?);
    Ok(())
}

/// Clears what dead creates of this id left, and makes a locked work folder for a new one. Both
/// happen under the lock of `data-sets/`, so a folder without its own lock has no living maker.
pub(super) fn begin_create(dir: &Path, id: &str, patience: &Patience) -> Result<Unfinished, Kind> {
    const STEP: &str = "begin a history";
    let io_kind = |e: io::Error| Kind::io(STEP, &e);
    let folder = File::open(dir).map_err(io_kind)?;
    while !try_lock(&folder)? {
        if !patience.wait() {
            return Err(Kind::Busy { step: STEP });
        }
    }
    let prefix = new_prefix(id);
    for entry in fs::read_dir(dir).map_err(io_kind)? {
        let entry = entry.map_err(io_kind)?;
        if !entry.file_name().as_bytes().starts_with(prefix.as_bytes()) {
            continue;
        }
        let left = match File::open(entry.path()) {
            Ok(left) => left,
            // Its maker has just finished.
            Err(e) if e.kind() == io::ErrorKind::NotFound => continue,
            Err(e) => return Err(io_kind(e)),
        };
        if try_lock(&left)? {
            match fs::remove_dir_all(entry.path()) {
                Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(io_kind(e)),
                _ => {}
            }
        }
    }
    let mut made = Unfinished::make(dir.join(format!("{prefix}{}", nonce())))?;
    let lock = File::open(&made.path).map_err(io_kind)?;
    if !try_lock(&lock)? {
        return Err(Kind::Busy { step: STEP });
    }
    made._lock = Some(lock);
    Ok(made)
}

/// Renames `from` to `to`, or answers `taken` when `to` exists. A plain rename would replace a
/// file, or an empty folder, that appeared in the meantime.
pub(super) fn rename_new(from: &Path, to: &Path, taken: Kind) -> Result<(), Kind> {
    match rename_no_replace(from, to) {
        Ok(()) => Ok(()),
        Err(e) if matches!(e.raw_os_error(), Some(libc::EEXIST | libc::ENOTEMPTY)) => Err(taken),
        Err(e) => Err(Kind::io("rename", &e)),
    }
}

fn rename_no_replace(from: &Path, to: &Path) -> io::Result<()> {
    let c = |p: &Path| std::ffi::CString::new(p.as_os_str().as_bytes()).map_err(io::Error::from);
    let (from, to) = (c(from)?, c(to)?);
    // SAFETY: both are NUL-terminated strings that live until the call returns.
    #[cfg(target_os = "linux")]
    let done = unsafe {
        libc::renameat2(
            libc::AT_FDCWD,
            from.as_ptr(),
            libc::AT_FDCWD,
            to.as_ptr(),
            libc::RENAME_NOREPLACE,
        )
    };
    // SAFETY: as above.
    #[cfg(target_os = "macos")]
    let done = unsafe { libc::renamex_np(from.as_ptr(), to.as_ptr(), libc::RENAME_EXCL) };
    if done == 0 {
        Ok(())
    } else {
        Err(io::Error::last_os_error())
    }
}

/// An open folder. On Linux the names in it are reached through the descriptor: a folder that is
/// swapped for a link after it was opened is not followed, and deep folders can't make a path that
/// is too long for the system.
#[derive(Debug)]
pub(super) struct OpenDir {
    names: PathBuf,
    _file: File,
}

impl OpenDir {
    /// The last name of `path` must not be a link.
    pub(super) fn open(path: &Path) -> io::Result<Self> {
        let file = OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW)
            .open(path)?;
        #[cfg(target_os = "linux")]
        let names = PathBuf::from(format!("/proc/self/fd/{}", file.as_raw_fd()));
        #[cfg(not(target_os = "linux"))]
        let names = path.to_path_buf();
        Ok(Self { names, _file: file })
    }

    /// The path to join a name in this folder to, while the folder is open.
    pub(super) fn names(&self) -> &Path {
        &self.names
    }
}

/// Writes the files of a rebuild into its work folder. Paths come sorted, so the files of one
/// folder follow each other and only the folders on the way to the current file stay open.
#[derive(Debug)]
pub(super) struct TargetWriter {
    root: OpenDir,
    open: Vec<(String, OpenDir)>,
}

impl TargetWriter {
    const STEP: &'static str = "make a rebuilt file";

    pub(super) fn new(root: &Path) -> Result<Self, Kind> {
        let root = OpenDir::open(root).map_err(|e| Kind::io(Self::STEP, &e))?;
        Ok(Self {
            root,
            open: Vec::new(),
        })
    }

    fn current(&self) -> &Path {
        self.open.last().map_or(&self.root, |o| &o.1).names()
    }

    /// `path` holds only checked components.
    pub(super) fn create(&mut self, path: &str, mode: u32) -> Result<File, Kind> {
        let failed = |e: io::Error| Kind::io(Self::STEP, &e);
        let (folders, name) = path.rsplit_once('/').unwrap_or(("", path));
        let folders: Vec<&str> = folders.split('/').filter(|p| !p.is_empty()).collect();
        let shared = folders
            .iter()
            .zip(&self.open)
            .take_while(|(want, have)| **want == have.0)
            .count();
        self.open.truncate(shared);
        for part in &folders[shared..] {
            let dir = self.current().join(part);
            fs::create_dir(&dir).map_err(failed)?;
            set_mode(&dir, 0o755, Self::STEP)?;
            let dir = OpenDir::open(&dir).map_err(failed)?;
            self.open.push((part.to_string(), dir));
        }
        let file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(self.current().join(name))
            .map_err(failed)?;
        file.set_permissions(Permissions::from_mode(mode))
            .map_err(failed)?;
        Ok(file)
    }
}
