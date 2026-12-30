//! Guest side of vsock method `AskAppData` (agent-apps UA-R82, UA-R85, UA-R90, UA-R99): runs
//! `vam-ask` once for one question and answers with what it prints.
//!
//! The program runs under the limits of RA-R10, as the agent's user. Its request, with the query,
//! goes to its input, so the list of processes doesn't show it. Nothing here logs the query or the
//! answer.

use std::collections::HashSet;
use std::ffi::CString;
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use vam_spec::app_ask::{AskAnswer, AskInput, Stop, Stopped, ASK_LIMIT, MAX_ANSWER_BYTES};
use vam_spec::v1::{AskAppDataRequest, AskAppDataResponse};

use crate::app_handler::{AppDir, GroupGuard};
use crate::primitives::{AGENT_GID, AGENT_UID};

/// Where the image has `vam-ask`.
const ROOTFS_VAM_ASK: &str = "/usr/local/bin/vam-ask";
/// How long `vam-ask` may take past its time; it ends itself before.
const GRACE: Duration = Duration::from_secs(1);

/// Why the machine could not ask. Everything about the data itself is an answer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AskError {
    /// The image has no `vam-ask`: UNIMPLEMENTED, as from a runtime that is too old to ask.
    NoProgram,
    InvalidArgument(String),
    Internal(String),
}

impl std::fmt::Display for AskError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NoProgram => f.write_str("this machine has no vam-ask"),
            Self::InvalidArgument(m) | Self::Internal(m) => f.write_str(m),
        }
    }
}

impl AskError {
    /// The `VamErrorCode` the envelope carries.
    pub fn code(&self) -> i32 {
        match self {
            Self::NoProgram => 12,
            Self::InvalidArgument(_) => 3,
            Self::Internal(_) => 13,
        }
    }
}

/// Answers one question. Dropping the future kills the program and removes its copy.
pub async fn ask_app_data(req: &AskAppDataRequest) -> Result<AskAppDataResponse, AskError> {
    let program = crate::docs::find_helper("VAM_ASK_BIN", "vam-ask", ROOTFS_VAM_ASK)
        .ok_or(AskError::NoProgram)?;
    ask_with(&program, req, &crate::primitives::workspace_root()).await
}

async fn ask_with(
    program: &Path,
    req: &AskAppDataRequest,
    workspace: &Path,
) -> Result<AskAppDataResponse, AskError> {
    let started = Instant::now();
    let limit = req
        .timeout
        .as_ref()
        .map_or(ASK_LIMIT, |d| {
            Duration::new(d.seconds.max(0) as u64, d.nanos.max(0) as u32)
        })
        .min(ASK_LIMIT);
    let app =
        AppDir::open(&req.cwd, workspace).map_err(|e| AskError::InvalidArgument(e.to_string()))?;
    if led_by_a_link(&req.cwd, workspace, &app.path) {
        let answer = AskAnswer::Stopped(Stop::NoFile.into());
        return Ok(AskAppDataResponse {
            answer_json: serde_json::to_vec(&answer)
                .map_err(|e| AskError::Internal(e.to_string()))?,
        });
    }
    let text = |s: &str| (!s.is_empty()).then(|| s.to_string());
    let notes = if req.notes_json.is_empty() {
        Default::default()
    } else {
        serde_json::from_slice(&req.notes_json)
            .map_err(|_| AskError::InvalidArgument("the notes are not readable".into()))?
    };
    // Dropped after the guard of the program below, so nothing writes into it any more.
    let copies = CopyFolder::new(workspace)
        .inspect_err(|e| eprintln!("[guest-agent] no folder for a copy of an app's data: {e}"))
        .ok();
    let input = AskInput {
        app_folder: app.path.to_string_lossy().into_owned(),
        data_folder: req.data_folder.clone(),
        file: text(&req.file),
        query: text(&req.query),
        notes,
        copy_folder: copies
            .as_ref()
            .map(|c| c.path.to_string_lossy().into_owned()),
        limit_ms: limit.saturating_sub(started.elapsed()).as_millis() as u64,
    };
    let answer = run(program, &input, limit + GRACE).await?;
    Ok(AskAppDataResponse {
        answer_json: serde_json::to_vec(&answer).map_err(|e| AskError::Internal(e.to_string()))?,
    })
}

/// Whether a link in the workspace led from `cwd` to the folder `real` (UA-R86): it may be another
/// app's. Links above the workspace are the machine's own.
fn led_by_a_link(cwd: &str, workspace: &Path, real: &Path) -> bool {
    let Ok(root) = workspace.canonicalize() else {
        return true;
    };
    let asked = Path::new(cwd);
    let asked = asked
        .strip_prefix(workspace)
        .or_else(|_| asked.strip_prefix(&root));
    asked.ok() != real.strip_prefix(&root).ok()
}

async fn run(program: &Path, input: &AskInput, wall: Duration) -> Result<AskAnswer, AskError> {
    let input = serde_json::to_vec(input).map_err(|e| AskError::Internal(e.to_string()))?;
    let mut command = tokio::process::Command::new(program);
    command
        .env_clear()
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true);
    // SAFETY: the closure only makes async-signal-safe system calls on stack values.
    unsafe {
        command.pre_exec(crate::docs::child_limits());
    }
    let mut child = command
        .spawn()
        .map_err(|e| AskError::Internal(format!("vam-ask could not start ({e})")))?;
    let _group = GroupGuard(child.id());
    let (Some(mut stdin), Some(stdout)) = (child.stdin.take(), child.stdout.take()) else {
        return Err(AskError::Internal("vam-ask has no pipes".into()));
    };
    let mut printed = Vec::new();
    let talk = async {
        // A program that ended early reads nothing more; its exit says why.
        let _ = stdin.write_all(&input).await;
        drop(stdin);
        let _ = stdout
            .take(MAX_ANSWER_BYTES as u64 + 1)
            .read_to_end(&mut printed)
            .await;
        child.wait().await
    };
    let status = match tokio::time::timeout(wall, talk).await {
        Err(_) => return Ok(AskAnswer::Stopped(Stop::OutOfTime.into())),
        Ok(status) => status.map_err(|e| AskError::Internal(e.to_string()))?,
    };
    if status.success() && printed.len() <= MAX_ANSWER_BYTES {
        if let Ok(answer) = serde_json::from_slice(&printed) {
            return Ok(answer);
        }
    }
    use std::os::unix::process::ExitStatusExt;
    let why = match status.signal() {
        Some(signal) => format!("signal {signal}, it may have run out of memory"),
        None => format!("exit code {}", status.code().unwrap_or(-1)),
    };
    Ok(AskAnswer::Stopped(Stopped {
        why: Stop::Sqlite,
        detail: format!("the program that reads the data stopped ({why})"),
    }))
}

// ---- the folder for a private copy (UA-R90) -------------------------------------------------

/// Beside the workspace on the data disk, in the one folder that no commit reads. `/tmp` is the
/// machine's memory.
const COPIES_IN: &str = ".vam";
const PREFIX: &str = "vam-ask-";

/// The folders of the questions and trials that run now, by name. Any other one was left by a
/// crash.
static LIVE: Mutex<Option<HashSet<String>>> = Mutex::new(None);

fn live() -> MutexGuard<'static, Option<HashSet<String>>> {
    LIVE.lock().unwrap_or_else(PoisonError::into_inner)
}

/// An empty folder of the agent's user for a copy of an app's data (UA-R90, and a trial's,
/// full-apps FA-R72), gone with all in it when this is dropped.
///
/// The agent owns the folder around `.vam` and may put a link there at any moment, and this runs
/// as root. So every step goes from an open folder to a name inside it.
pub(crate) struct CopyFolder {
    /// The folder itself, opened: a lock set on it stays on it, whatever its name leads to.
    pub(crate) folder: OwnedFd,
    /// Absolute and through no link when it was made.
    pub(crate) path: PathBuf,
    _removed: Removed,
}

/// The folder by its name, which is removed when this is dropped.
struct Removed {
    parent: OwnedFd,
    name: String,
}

fn check(result: libc::c_int) -> std::io::Result<libc::c_int> {
    if result < 0 {
        Err(std::io::Error::last_os_error())
    } else {
        Ok(result)
    }
}

/// Makes the folder `name` in `parent` when it is not there, and opens it.
fn folder_in(parent: &OwnedFd, name: &str, mode: libc::mode_t) -> std::io::Result<OwnedFd> {
    let name = CString::new(name)?;
    // SAFETY: a valid descriptor and C string; the results are checked. mkdirat and O_NOFOLLOW
    // follow no link.
    unsafe {
        match check(libc::mkdirat(parent.as_raw_fd(), name.as_ptr(), mode)) {
            Err(e) if e.kind() != std::io::ErrorKind::AlreadyExists => return Err(e),
            _ => {}
        }
        let flags = libc::O_RDONLY | libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC;
        let fd = check(libc::openat(parent.as_raw_fd(), name.as_ptr(), flags))?;
        Ok(OwnedFd::from_raw_fd(fd))
    }
}

/// A path to `name` in the open folder `parent`, whatever happens to the folder's own name.
fn path_in(parent: &OwnedFd, name: &str) -> PathBuf {
    let open_folders = if cfg!(target_os = "linux") {
        "/proc/self/fd"
    } else {
        "/dev/fd"
    };
    Path::new(open_folders)
        .join(parent.as_raw_fd().to_string())
        .join(name)
}

impl CopyFolder {
    pub(crate) fn new(workspace: &Path) -> std::io::Result<Self> {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let workspace = workspace.canonicalize()?;
        let disk = workspace.parent().unwrap_or(&workspace);
        let parent = folder_in(&std::fs::File::open(disk)?.into(), COPIES_IN, 0o755)?;
        // The agent can move `.vam` aside and put a folder of its own there. This runs as root and
        // removes what it finds, so only a folder that no one else can write in will do.
        let folder = std::fs::File::from(parent.try_clone()?);
        let meta = folder.metadata()?;
        // SAFETY: geteuid has no preconditions.
        if meta.uid() != unsafe { libc::geteuid() } || meta.mode() & 0o022 != 0 {
            return Err(std::io::Error::other(".vam belongs to someone else"));
        }
        // Whatever the umask took away: the agent's user must get to its folder in there.
        folder.set_permissions(std::fs::Permissions::from_mode(0o755))?;
        Self::sweep(&parent);
        let n = NEXT.fetch_add(1, Ordering::Relaxed);
        let name = format!("{PREFIX}{}-{n}", std::process::id());
        live().get_or_insert_default().insert(name.clone());
        let path = disk.join(COPIES_IN).join(&name);
        // From here on a failure removes what is there.
        let removed = Removed { parent, name };
        let opened = folder_in(&removed.parent, &removed.name, 0o700)?;
        // SAFETY: geteuid has no preconditions; a valid descriptor, and the result is checked.
        unsafe {
            if libc::geteuid() == 0 {
                check(libc::fchown(opened.as_raw_fd(), AGENT_UID, AGENT_GID))?;
            }
        }
        Ok(CopyFolder {
            folder: opened,
            path,
            _removed: removed,
        })
    }

    /// Removes the folders that no running question or trial has.
    fn sweep(parent: &OwnedFd) {
        let Ok(entries) = std::fs::read_dir(path_in(parent, "")) else {
            return;
        };
        for entry in entries.flatten() {
            let name = entry.file_name();
            let Some(name) = name.to_str().filter(|n| n.starts_with(PREFIX)) else {
                continue;
            };
            let in_use = live().as_ref().is_some_and(|live| live.contains(name));
            if !in_use {
                let _ = std::fs::remove_dir_all(path_in(parent, name));
            }
        }
    }
}

impl Drop for Removed {
    fn drop(&mut self) {
        let path = path_in(&self.parent, &self.name);
        // A program that was just killed may still finish one write.
        for _ in 0..20 {
            match std::fs::remove_dir_all(&path) {
                Err(e) if e.kind() != std::io::ErrorKind::NotFound => {
                    std::thread::sleep(Duration::from_millis(5));
                }
                _ => break,
            }
        }
        if let Some(live) = live().as_mut() {
            live.remove(&self.name);
        }
    }
}

#[cfg(test)]
mod tests;
