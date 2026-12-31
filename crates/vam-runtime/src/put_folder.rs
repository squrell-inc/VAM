//! Guest side of vsock method `PutNewFolder` (team-apps TA-R132): makes a new folder
//! `apps/<name>` in the workspace and puts an app's files into it, all of them or none.
//!
//! The runtime is root in the guest, so the files are written on a thread of their own whose
//! file system user is the agent's: the kernel then lets this write do no more than the agent
//! could, and what it makes is the agent's. The files go into a folder beside the target, every
//! step is taken in an opened folder without following a link, and one rename that never
//! replaces anything gives the folder its name. Nothing is ever read from the workspace.

use std::collections::BTreeSet;
use std::ffi::CString;
use std::io::Write;
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use prost::Message;
use vam_spec::app_files;
use vam_spec::v1::PutNewFolderRequest;

/// The folder of the change files, the one folder an app has.
const FOLDER: libc::c_int = libc::O_RDONLY | libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC;

/// Why nothing was written.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PutFolderError {
    /// Not a folder or files that this message takes.
    Invalid(String),
    /// Something of this name is in `apps/` already.
    Exists,
    /// A link, or something that is no folder, is on the way.
    Blocked(String),
    /// The disk is full.
    Full,
    /// Anything else.
    Failed(String),
}

impl std::fmt::Display for PutFolderError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Invalid(m) | Self::Blocked(m) | Self::Failed(m) => f.write_str(m),
            Self::Exists => f.write_str("there is already something of this name"),
            Self::Full => f.write_str("the disk is full"),
        }
    }
}

impl PutFolderError {
    /// The `VamErrorCode` the envelope carries (INVALID_ARGUMENT 3, ALREADY_EXISTS 6,
    /// RESOURCE_EXHAUSTED 8, FAILED_PRECONDITION 9, INTERNAL 13).
    pub fn code(&self) -> i32 {
        match self {
            Self::Invalid(_) => 3,
            Self::Exists => 6,
            Self::Full => 8,
            Self::Blocked(_) => 9,
            Self::Failed(_) => 13,
        }
    }
}

impl From<std::io::Error> for PutFolderError {
    fn from(e: std::io::Error) -> Self {
        match e.raw_os_error() {
            Some(libc::ENOSPC | libc::EDQUOT) => Self::Full,
            _ => Self::Failed(format!("the folder can't be written: {e}")),
        }
    }
}

/// Where a test can step in.
enum Step<'a> {
    /// This file is written.
    Wrote(#[cfg_attr(not(test), allow(dead_code))] &'a str),
    /// All is written; the folder has not its name yet.
    Named,
}

/// Puts the folder into the workspace of this machine.
pub async fn put_new_folder(req: PutNewFolderRequest) -> Result<(), PutFolderError> {
    put_new_folder_in(crate::primitives::workspace_root(), req).await
}

async fn put_new_folder_in(root: PathBuf, req: PutNewFolderRequest) -> Result<(), PutFolderError> {
    let name = checked(&req)?.to_string();
    let (send, answer) = tokio::sync::oneshot::channel();
    // A thread of its own, which ends afterwards: the user it takes is the thread's.
    std::thread::Builder::new()
        .name("put-folder".to_string())
        .spawn(move || {
            let done = become_agent().and_then(|()| write(&root, &name, &req, &mut |_| Ok(())));
            let _ = send.send(done);
        })?;
    answer
        .await
        .map_err(|_| PutFolderError::Failed("the write stopped".to_string()))?
}

/// The name of the folder, when the whole request is one that is taken.
fn checked(req: &PutNewFolderRequest) -> Result<&str, PutFolderError> {
    let invalid = |m: &str| Err(PutFolderError::Invalid(m.to_string()));
    let Some(name) = app_files::new_folder_name(&req.folder) else {
        return invalid("only a new folder `apps/<name>` is taken");
    };
    if req.encoded_len() > app_files::MAX_NEW_FOLDER_BYTES {
        return invalid("the files are too large");
    }
    if req.files.is_empty() {
        return invalid("there are no files");
    }
    let mut seen = BTreeSet::new();
    for file in &req.files {
        if !app_files::is_app_file(&file.name) {
            return invalid("a name is not one of an app's files");
        }
        if !seen.insert(file.name.as_str()) {
            return invalid("a file is there twice");
        }
    }
    Ok(name)
}

/// Makes this thread's file system user the agent's, when the runtime is root. Never call it on
/// a thread that does anything else afterwards.
fn become_agent() -> Result<(), PutFolderError> {
    // A process guest (tests only) has no agent user: it writes as whoever runs it.
    #[cfg(all(target_os = "linux", not(feature = "process-guest")))]
    // SAFETY: geteuid, setfsuid and setfsgid take numbers only. The last two change this
    // thread alone; asked for -1 they change nothing and answer the current id.
    unsafe {
        use crate::primitives::{AGENT_GID, AGENT_UID};
        if libc::geteuid() == 0 {
            libc::setfsgid(AGENT_GID);
            libc::setfsuid(AGENT_UID);
            if libc::setfsgid(u32::MAX) as u32 != AGENT_GID
                || libc::setfsuid(u32::MAX) as u32 != AGENT_UID
            {
                return Err(PutFolderError::Failed(
                    "can't write as the agent's user".to_string(),
                ));
            }
        }
    }
    Ok(())
}

fn c_name(name: &str) -> Result<CString, PutFolderError> {
    CString::new(name).map_err(|_| PutFolderError::Invalid("a name has a null byte".to_string()))
}

fn owned(raw: libc::c_int) -> std::io::Result<OwnedFd> {
    if raw < 0 {
        return Err(std::io::Error::last_os_error());
    }
    // SAFETY: a fresh descriptor that nothing else owns.
    Ok(unsafe { OwnedFd::from_raw_fd(raw) })
}

fn open_at(
    folder: &OwnedFd,
    name: &CString,
    flags: libc::c_int,
    mode: libc::c_uint,
) -> std::io::Result<OwnedFd> {
    // SAFETY: a valid descriptor and C string; the result is checked.
    owned(unsafe { libc::openat(folder.as_raw_fd(), name.as_ptr(), flags, mode) })
}

/// `false` when something of this name is there already.
fn make_at(folder: &OwnedFd, name: &CString) -> std::io::Result<bool> {
    // SAFETY: a valid descriptor and C string; the result is checked. mkdirat follows no link.
    if unsafe { libc::mkdirat(folder.as_raw_fd(), name.as_ptr(), 0o755) } == 0 {
        return Ok(true);
    }
    match std::io::Error::last_os_error() {
        e if e.kind() == std::io::ErrorKind::AlreadyExists => Ok(false),
        e => Err(e),
    }
}

fn remove_at(folder: &OwnedFd, name: &CString, flags: libc::c_int) {
    // SAFETY: a valid descriptor and C string. Only used to clean up, where the error to report
    // is an earlier one.
    unsafe { libc::unlinkat(folder.as_raw_fd(), name.as_ptr(), flags) };
}

/// The device and inode of what `name` is in `folder`, a link not followed.
fn found_at(folder: &OwnedFd, name: &CString) -> std::io::Result<Option<(u64, u64)>> {
    // SAFETY: a zeroed `stat` is a valid value, which fstatat fills.
    let mut stat: libc::stat = unsafe { std::mem::zeroed() };
    let flags = libc::AT_SYMLINK_NOFOLLOW;
    // SAFETY: a valid descriptor, a C string and room for one `stat`.
    if unsafe { libc::fstatat(folder.as_raw_fd(), name.as_ptr(), &mut stat, flags) } == 0 {
        #[allow(clippy::unnecessary_cast)]
        return Ok(Some((stat.st_dev as u64, stat.st_ino as u64)));
    }
    match std::io::Error::last_os_error() {
        e if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        e => Err(e),
    }
}

/// The mode that every app file and folder gets, whatever the umask took away.
fn set_mode(opened: &OwnedFd, mode: libc::mode_t) -> std::io::Result<()> {
    // SAFETY: a valid descriptor; the result is checked.
    if unsafe { libc::fchmod(opened.as_raw_fd(), mode) } != 0 {
        return Err(std::io::Error::last_os_error());
    }
    Ok(())
}

/// Gives `temp` the name `name`, and fails when anything has that name, an empty folder too.
fn rename_new(folder: &OwnedFd, temp: &CString, name: &CString) -> Result<(), PutFolderError> {
    #[cfg(target_os = "linux")]
    {
        let at = folder.as_raw_fd();
        // SAFETY: valid descriptors and C strings; the result is checked.
        let renamed = unsafe {
            libc::syscall(
                libc::SYS_renameat2,
                at,
                temp.as_ptr(),
                at,
                name.as_ptr(),
                libc::RENAME_NOREPLACE,
            )
        };
        if renamed == 0 {
            return Ok(());
        }
        let e = std::io::Error::last_os_error();
        match e.kind() {
            std::io::ErrorKind::AlreadyExists => Err(PutFolderError::Exists),
            _ => Err(e.into()),
        }
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = (folder, temp, name);
        Err(PutFolderError::Failed(
            "only a Linux machine takes a folder".to_string(),
        ))
    }
}

/// What was made beside the target, so that a failure can take it away again.
struct Staging<'a> {
    apps: &'a OwnedFd,
    name: CString,
    folder: OwnedFd,
    /// The folders made inside it, such as `changes/` and `screens/`: name and descriptor.
    subs: Vec<(CString, OwnedFd)>,
    /// The files made: the folder in `subs`, if any, and the name.
    files: Vec<(Option<usize>, CString)>,
}

impl<'a> Staging<'a> {
    fn new(apps: &'a OwnedFd) -> Result<Self, PutFolderError> {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        for _ in 0..100 {
            let number = NEXT.fetch_add(1, Ordering::Relaxed);
            let name = c_name(&format!(".vam-new-{}-{number}", std::process::id()))?;
            if !make_at(apps, &name)? {
                continue;
            }
            return match open_at(apps, &name, FOLDER, 0) {
                Ok(folder) => Ok(Self {
                    apps,
                    name,
                    folder,
                    subs: Vec::new(),
                    files: Vec::new(),
                }),
                Err(e) => {
                    remove_at(apps, &name, libc::AT_REMOVEDIR);
                    Err(e.into())
                }
            };
        }
        Err(PutFolderError::Failed(
            "no name is free to write to".to_string(),
        ))
    }

    /// The place in `subs` of the folder `name`, made when it is not there yet.
    fn sub(&mut self, name: &str) -> Result<usize, PutFolderError> {
        let name = c_name(name)?;
        if let Some(at) = self.subs.iter().position(|(made, _)| *made == name) {
            return Ok(at);
        }
        make_at(&self.folder, &name)?;
        let opened = open_at(&self.folder, &name, FOLDER, 0)?;
        self.subs.push((name, opened));
        Ok(self.subs.len() - 1)
    }

    fn put(&mut self, path: &str, content: &[u8]) -> Result<(), PutFolderError> {
        let (sub, file) = match path.split_once('/') {
            Some((folder, file)) => (Some(self.sub(folder)?), file),
            None => (None, path),
        };
        let folder = match sub {
            Some(at) => &self.subs[at].1,
            None => &self.folder,
        };
        let file = c_name(file)?;
        let flags =
            libc::O_WRONLY | libc::O_CREAT | libc::O_EXCL | libc::O_NOFOLLOW | libc::O_CLOEXEC;
        let opened = open_at(folder, &file, flags, 0o644)?;
        self.files.push((sub, file));
        set_mode(&opened, 0o644)?;
        let mut opened = std::fs::File::from(opened);
        opened.write_all(content)?;
        opened.sync_all()?;
        Ok(())
    }

    /// Modes of the folders, and all of it on the disk, before it gets its name.
    fn finish(&self) -> Result<(), PutFolderError> {
        let subs = self.subs.iter().map(|(_, folder)| folder);
        for folder in subs.chain([&self.folder]) {
            set_mode(folder, 0o755)?;
            std::fs::File::from(folder.try_clone()?).sync_all()?;
        }
        Ok(())
    }

    /// Whether `name` in `apps/` is the folder that was written.
    fn is_at(&self, name: &CString) -> Result<bool, PutFolderError> {
        let dot = c_name(".")?;
        Ok(found_at(self.apps, name)? == found_at(&self.folder, &dot)?)
    }

    fn remove(&self) {
        for (sub, file) in &self.files {
            match sub {
                Some(at) => remove_at(&self.subs[*at].1, file, 0),
                None => remove_at(&self.folder, file, 0),
            }
        }
        for (name, _) in &self.subs {
            remove_at(&self.folder, name, libc::AT_REMOVEDIR);
        }
        remove_at(self.apps, &self.name, libc::AT_REMOVEDIR);
    }
}

/// Writes the checked request below `root`.
fn write(
    root: &Path,
    name: &str,
    req: &PutNewFolderRequest,
    step: &mut dyn FnMut(Step<'_>) -> std::io::Result<()>,
) -> Result<(), PutFolderError> {
    let path = CString::new(root.as_os_str().as_bytes())
        .map_err(|_| PutFolderError::Failed("the workspace has no path".to_string()))?;
    // SAFETY: a C string; the result is checked. The workspace itself may be reached by a link.
    let root = owned(unsafe {
        libc::open(
            path.as_ptr(),
            libc::O_RDONLY | libc::O_DIRECTORY | libc::O_CLOEXEC,
        )
    })?;
    let apps_name = c_name("apps")?;
    let made_apps = make_at(&root, &apps_name)?;
    let done = open_at(&root, &apps_name, FOLDER, 0)
        .map_err(|e| match e.raw_os_error() {
            Some(libc::ELOOP | libc::ENOTDIR) => {
                PutFolderError::Blocked("`apps` is a link, or no folder".to_string())
            }
            _ => e.into(),
        })
        .and_then(|apps| write_in(&apps, &c_name(name)?, req, step));
    if made_apps && done.is_err() {
        // Only when it is empty.
        remove_at(&root, &apps_name, libc::AT_REMOVEDIR);
    }
    done
}

fn write_in(
    apps: &OwnedFd,
    name: &CString,
    req: &PutNewFolderRequest,
    step: &mut dyn FnMut(Step<'_>) -> std::io::Result<()>,
) -> Result<(), PutFolderError> {
    if found_at(apps, name)?.is_some() {
        return Err(PutFolderError::Exists);
    }
    let mut staging = Staging::new(apps)?;
    let done = (|| {
        for file in &req.files {
            staging.put(&file.name, &file.content)?;
            step(Step::Wrote(&file.name))?;
        }
        staging.finish()?;
        step(Step::Named)?;
        rename_new(apps, &staging.name, name)?;
        // Another process of the agent can have put its own thing under the name of the
        // staging folder. Then that, not these files, is at the target.
        if !staging.is_at(name)? {
            return Err(PutFolderError::Blocked(
                "the folder was changed while it was written".to_string(),
            ));
        }
        // The folder is there; a sync that fails now must not say that nothing was made.
        if let Ok(apps) = apps.try_clone() {
            let _ = std::fs::File::from(apps).sync_all();
        }
        Ok(())
    })();
    if done.is_err() {
        staging.remove();
    }
    done
}

#[cfg(test)]
mod tests;
