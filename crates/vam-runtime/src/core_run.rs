//! Guest side of an app made of files (full-apps FA-R40 to FA-R42): `RunAppHandler` with the
//! command `vam:app` starts the guest's own `vam-app`, the core, for one request.
//!
//! The core runs SQL that an agent wrote, so it gets the agent's user, no environment, 256 MiB,
//! no network, only the app's data folder and its own list of system calls
//! ([`crate::seccomp::CoreFilter`]). If one of these can't be set, it does not start.
//! The data folder is opened from the workspace one name after another, without links, and the
//! lock is set on the opened folder, so a folder that is swapped afterwards is not reached.
//!
//! A trial (FA-R72) may only read the data folder. It writes in one folder more, which the guest
//! makes for it beside the workspace, locks in the same way and removes when the run is over.
//!
//! An app that has data is not started on a data folder without its `app.db`: an agent may have
//! removed it in its run, and the core would make an empty database that VAM saves (DS-R238).
//!
//! A test of an app (FA-R97) starts the core here too, with the same locks, on the folder of a copy.
//!
//! The picture that the core hands over is written here and taken out of the answer (FA-R261).
//!
//! This never answers code 13: that is what a runtime answers that is too old for the command.

use std::ffi::{CStr, CString, OsStr};
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd, RawFd};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::MetadataExt;
use std::path::{Component, Path, PathBuf};
use std::process::Stdio;
use std::time::{Duration, Instant};

use vam_spec::app_core::{CoreAnswer, CoreAsk, CoreRequest, MAX_REQUEST_BYTES};
use vam_spec::v1::{RunAppHandlerRequest, RunAppHandlerResponse};

use crate::app_ask::CopyFolder;
use crate::app_handler::{
    capture, cstring, network_deny_available, response, AppHandlerError, Captured, SnapshotTarget,
    GUEST_UID, MAX_STDOUT_BYTES,
};

/// Where the image has `vam-app`.
const ROOTFS_VAM_APP: &str = "/usr/local/bin/vam-app";
/// The app's data folder, in the app folder.
const DATA: &str = "data";
/// The database, in the data folder.
const DATABASE: &CStr = c"app.db";
/// The picture, as a request names it, and its name in the data folder.
const PICTURE: &str = "data/screen.json";
const PICTURE_FILE: &CStr = c"screen.json";
/// How long after its time the core is killed; it ends itself before.
const GRACE: Duration = Duration::from_secs(1);
/// What the core may print beside an answer: the picture of the first screen, which has a limit
/// of its own (FA-R261), and its field name.
const PICTURE_ROOM: usize = MAX_STDOUT_BYTES + 1024;
/// Address space of the core, as for the other readers (RA-R10).
#[cfg(target_os = "linux")]
const MEMORY_BYTES: u64 = 256 * 1024 * 1024;
/// Largest file the core may write (FA-R42).
const FILE_BYTES: u64 = 256 * 1024 * 1024;
/// And in a test, whose copy lies in the machine's memory (FA-R98).
const TEST_FILE_BYTES: u64 = 100 * 1024 * 1024;

/// Runs the core once for `req`, whose `argv` is `vam:app`.
pub(crate) async fn run(
    req: &RunAppHandlerRequest,
    workspace_root: &Path,
) -> Result<RunAppHandlerResponse, AppHandlerError> {
    let program = find_core().ok_or(AppHandlerError::NoProgram)?;
    run_with(&program, req, workspace_root).await
}

/// The guest's `vam-app`: only the runtime's own places, never the workspace (FA-R18).
pub(crate) fn find_core() -> Option<PathBuf> {
    crate::docs::find_helper("VAM_APP_BIN", "vam-app", ROOTFS_VAM_APP)
}

/// Runs the core once for a test of an app (FA-R97), under the locks of a real run but with the
/// file limit of a test. `data` is the opened data folder of the copy, the only one the core gets,
/// and a check gets none. No picture is written and nothing is saved. `started` is told the core's
/// process group and ends it by saying no. Dropping this kills the core.
pub(crate) async fn run_for_test(
    program: &Path,
    request: &CoreRequest,
    data: Option<&OwnedFd>,
    started: &(dyn Fn(u32) -> bool + Send + Sync),
) -> Result<RunAppHandlerResponse, AppHandlerError> {
    let input =
        serde_json::to_vec(request).map_err(|e| unavailable(&format!("no request: {e}")))?;
    let time = request
        .ask
        .limit()
        .min(Duration::from_millis(request.limit_ms));
    let lock = data
        .filter(|_| request.ask.data_folder().is_some())
        .map(|folder| (folder.as_raw_fd(), !request.ask.only_looks()));
    let since = Instant::now();
    let child = start(program, lock, None, TEST_FILE_BYTES)?;
    let run = capture(child, input, since, time + GRACE, MAX_STDOUT_BYTES, started)
        .await
        .map_err(|e| unavailable(&e.to_string()))?;
    Ok(response(run, false, String::new()))
}

async fn run_with(
    program: &Path,
    req: &RunAppHandlerRequest,
    workspace_root: &Path,
) -> Result<RunAppHandlerResponse, AppHandlerError> {
    // 1. Refuse what does not fit, before anything is made or started.
    let mut request = read_request(req)?;
    // Made-up data is for a test of an app, which vamd never asks for (FA-R94).
    if matches!(request.ask, CoreAsk::Sample { .. }) {
        return Err(broken("sample is for the test of an app only"));
    }
    let writes = !request.ask.only_looks();
    // A check and a look are marked, a prepare and a press are not (FA-R41).
    if req.only_look == writes {
        return Err(broken("only_look does not fit the kind of the request"));
    }
    if !matches!(req.snapshot_path.as_str(), "" | PICTURE) {
        return Err(broken("snapshot_path must be data/screen.json"));
    }
    let inside = app_folder(&req.cwd, workspace_root)?;
    if !network_deny_available() {
        return Err(unavailable(
            "the guest kernel lacks Landlock ABI 4 or seccomp, so the core can't be locked",
        ));
    }

    // 2. The data folder: opened, and its real path for the core. A check has none.
    let data = match request.ask.data_folder_mut() {
        None => None,
        Some(data_folder) => {
            if Path::new(data_folder.as_str()).as_os_str()
                != Path::new(&req.cwd).join(DATA).as_os_str()
            {
                return Err(broken("data_folder must be the data folder of cwd"));
            }
            // With data nothing is made: the folder and the database must be there.
            let (path, folder) = open_data(workspace_root, &inside, writes && !req.has_data)?;
            if req.has_data && !folder.as_ref().is_some_and(has_database) {
                return Err(AppHandlerError::NoData);
            }
            *data_folder = path
                .into_os_string()
                .into_string()
                .map_err(|_| broken("the data folder's path is not UTF-8"))?;
            folder
        }
    };

    // 3. Where a trial may copy the data to, whatever vamd sent (FA-R72). Only a full disk leaves
    // the field empty, and then the core says that there is no room. Declared before the core is
    // started, so it is removed after the core is killed.
    let copy = match &mut request.ask {
        CoreAsk::Trial { copy_folder, .. } => {
            let copy = unless_full(CopyFolder::new(workspace_root))?;
            let path = copy.as_ref().and_then(|copy| copy.path.to_str());
            *copy_folder = path.unwrap_or_default().to_string();
            copy
        }
        _ => None,
    };

    // 4. Its time: what the kind may take, or less if the request says so.
    let kind = request.ask.limit();
    let mut time = kind.min(Duration::from_millis(request.limit_ms));
    if let Some(d) = req
        .timeout
        .as_ref()
        .filter(|d| d.seconds > 0 || d.nanos > 0)
    {
        time = time.min(Duration::new(
            d.seconds.max(0) as u64,
            d.nanos.max(0) as u32,
        ));
    }
    request.limit_ms = time.as_millis() as u64;
    let cap = match req.max_output_bytes {
        0 => MAX_STDOUT_BYTES,
        n => (n as usize).min(MAX_STDOUT_BYTES),
    };
    let input =
        serde_json::to_vec(&request).map_err(|e| unavailable(&format!("no request: {e}")))?;

    let lock = data.as_ref().map(|folder| (folder.as_raw_fd(), writes));
    let started = Instant::now();
    let copy_folder = copy.as_ref().map(|c| c.folder.as_raw_fd());
    let child = start(program, lock, copy_folder, FILE_BYTES)?;
    let mut run = capture(
        child,
        input,
        started,
        time + GRACE,
        cap + PICTURE_ROOM,
        &|_| true,
    )
    .await
    .map_err(|e| unavailable(&e.to_string()))?;
    let picture = split(&mut run, cap);

    // 5. The picture, after a prepare or a press that answered with data.
    let mut written = false;
    let mut error = String::new();
    if let Some(folder) = data
        .as_ref()
        .filter(|_| !req.only_look && !req.snapshot_path.is_empty())
    {
        if let Some(picture) = picture {
            match SnapshotTarget::file(PICTURE_FILE).write(folder, &picture) {
                Ok(()) => written = true,
                Err(e) => error = format!("snapshot not written: {e}"),
            }
        }
    }
    Ok(response(run, written, error))
}

/// `None` when the disk has no room for the folder. Anything else that keeps it from being made
/// is a fault of the machine (FA-R73).
fn unless_full<T>(made: std::io::Result<T>) -> Result<Option<T>, AppHandlerError> {
    match made {
        Ok(folder) => Ok(Some(folder)),
        Err(e) if matches!(e.raw_os_error(), Some(libc::ENOSPC | libc::EDQUOT)) => {
            eprintln!("[guest-agent] no room for a copy of an app's data: {e}");
            Ok(None)
        }
        Err(e) => Err(unavailable(&format!(
            "no folder for a copy of the app's data: {e}"
        ))),
    }
}

fn broken(why: &str) -> AppHandlerError {
    AppHandlerError::InvalidArgument(why.to_string())
}

fn unavailable(why: &str) -> AppHandlerError {
    AppHandlerError::MachineUnavailable(why.to_string())
}

fn read_request(req: &RunAppHandlerRequest) -> Result<CoreRequest, AppHandlerError> {
    if req.stdin.len() > MAX_REQUEST_BYTES {
        return Err(broken("the request is over 2 MiB"));
    }
    // The parser's own words could quote the request, which no log may hold.
    serde_json::from_slice(&req.stdin).map_err(|_| broken("stdin is not a request for the core"))
}

/// The names that lead from the workspace to `cwd`. The folder itself may be missing.
fn app_folder<'a>(cwd: &'a str, workspace_root: &Path) -> Result<Vec<&'a OsStr>, AppHandlerError> {
    let outside = || broken("cwd must be an absolute path inside the workspace");
    let cwd = Path::new(cwd);
    let inside = cwd
        .strip_prefix(workspace_root)
        .ok()
        .or_else(|| {
            let real = workspace_root.canonicalize().ok()?;
            cwd.strip_prefix(real).ok()
        })
        .ok_or_else(outside)?;
    inside
        .components()
        .map(|part| match part {
            Component::Normal(name) => Ok(name),
            _ => Err(outside()),
        })
        .collect()
}

const FOLDER: libc::c_int = libc::O_RDONLY | libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC;

/// Opens `name` under `parent`, or the path `name` itself without a parent, as a folder and not
/// through a link. `None` when nothing is there.
fn open_folder(parent: Option<&OwnedFd>, name: &CStr) -> Result<Option<OwnedFd>, AppHandlerError> {
    let at = parent.map_or(libc::AT_FDCWD, AsRawFd::as_raw_fd);
    // SAFETY: a valid descriptor or AT_FDCWD, and a C string; the result is checked.
    let raw = unsafe { libc::openat(at, name.as_ptr(), FOLDER) };
    if raw >= 0 {
        // SAFETY: a fresh descriptor that nothing else owns.
        return Ok(Some(unsafe { OwnedFd::from_raw_fd(raw) }));
    }
    let e = std::io::Error::last_os_error();
    match e.raw_os_error() {
        Some(libc::ENOENT) => Ok(None),
        Some(libc::ENOTDIR | libc::ELOOP) => Err(broken(
            "there is a link, or something that is no folder, on the way to the data folder",
        )),
        _ => Err(unavailable(&format!("a folder can't be opened: {e}"))),
    }
}

/// Makes the folder `name` in `parent`, owned by the agent's user, and opens it. A new folder
/// that can't be opened or given to that user is removed again.
fn make_folder(parent: &OwnedFd, name: &CString) -> Result<OwnedFd, AppHandlerError> {
    // SAFETY: a valid descriptor and C string. mkdirat follows no link.
    let made = unsafe { libc::mkdirat(parent.as_raw_fd(), name.as_ptr(), 0o755) } == 0;
    if !made {
        let e = std::io::Error::last_os_error();
        if e.kind() != std::io::ErrorKind::AlreadyExists {
            return Err(not_made(e));
        }
    }
    let folder = open_folder(Some(parent), name)
        .and_then(|found| found.ok_or_else(|| unavailable("the data folder is gone")))
        .and_then(|folder| {
            if made {
                give_to_agent(&folder).map_err(not_made)?;
            } else {
                mend(&folder)?;
            }
            Ok(folder)
        });
    if made && folder.is_err() {
        // SAFETY: a valid descriptor and C string. This removes an empty folder only. The
        // error to report is the one above, so this result is not read.
        unsafe { libc::unlinkat(parent.as_raw_fd(), name.as_ptr(), libc::AT_REMOVEDIR) };
    }
    folder
}

fn not_made(e: std::io::Error) -> AppHandlerError {
    unavailable(&format!("the data folder can't be made: {e}"))
}

/// Gives the opened folder to the agent's user. A runtime that is not root keeps it.
fn give_to_agent(folder: &OwnedFd) -> std::io::Result<()> {
    // SAFETY: a valid descriptor; the results are checked. The mode again, whatever the umask
    // took away.
    let given = unsafe {
        libc::fchmod(folder.as_raw_fd(), 0o755) == 0
            && (libc::geteuid() != 0
                || libc::fchown(folder.as_raw_fd(), GUEST_UID, crate::app_handler::GUEST_GID) == 0)
    };
    if given {
        Ok(())
    } else {
        Err(std::io::Error::last_os_error())
    }
}

/// A stop between making a folder and giving it away leaves it to root, and empty. Such a folder
/// is given to the agent's user now. One with content, or of another owner, stays as it is.
fn mend(folder: &OwnedFd) -> Result<(), AppHandlerError> {
    // SAFETY: no preconditions.
    if unsafe { libc::geteuid() } != 0 {
        return Ok(());
    }
    // The opened folder itself, whatever has its name by now.
    let opened = format!("/proc/self/fd/{}", folder.as_raw_fd());
    let left = std::fs::metadata(&opened).is_ok_and(|meta| meta.uid() == 0)
        && std::fs::read_dir(&opened).is_ok_and(|mut entries| entries.next().is_none());
    if left {
        give_to_agent(folder).map_err(not_made)?;
    }
    Ok(())
}

/// The data folder of the app folder that `inside` leads to: its real path, and the opened folder,
/// which is `None` when it is missing and `make` is off. No name from the workspace on may be a
/// link; links above the workspace are the machine's own.
fn open_data(
    workspace_root: &Path,
    inside: &[&OsStr],
    make: bool,
) -> Result<(PathBuf, Option<OwnedFd>), AppHandlerError> {
    let (Some(above), Some(name)) = (workspace_root.parent(), workspace_root.file_name()) else {
        return Err(unavailable("the workspace root has no parent"));
    };
    let mut path = above
        .canonicalize()
        .map_err(|e| unavailable(&format!("the workspace is not readable: {e}")))?
        .join(name);
    let mut folder = open_folder(None, &cstring(path.as_os_str().as_bytes())?)?;
    if folder.is_none() {
        return Err(unavailable("the workspace is missing"));
    }
    for name in inside.iter().copied().chain([OsStr::new(DATA)]) {
        path.push(name);
        if let Some(parent) = folder.take() {
            let name = cstring(name.as_bytes())?;
            folder = match open_folder(Some(&parent), &name)? {
                None if make => Some(make_folder(&parent, &name)?),
                Some(found) if make => {
                    mend(&found)?;
                    Some(found)
                }
                found => found,
            };
        }
    }
    Ok((path, folder))
}

/// Whether `folder` holds a database: a plain file, not empty, and not a link.
fn has_database(folder: &OwnedFd) -> bool {
    // SAFETY: a zeroed `stat` is a valid value, which fstatat fills.
    let mut found: libc::stat = unsafe { std::mem::zeroed() };
    // SAFETY: a valid descriptor, a C string and room for one `stat`.
    let looked = unsafe {
        libc::fstatat(
            folder.as_raw_fd(),
            DATABASE.as_ptr(),
            &mut found,
            libc::AT_SYMLINK_NOFOLLOW,
        )
    };
    looked == 0 && found.st_mode & libc::S_IFMT == libc::S_IFREG && found.st_size > 0
}

/// Starts `program` under the core's locks (FA-R42). `data` is the opened data folder and whether
/// it may be written to, `copy` the opened folder of a trial's copy, `file_bytes` the largest file
/// it may write. A lock, a limit or a change of user that fails stops the start.
fn start(
    program: &Path,
    data: Option<(RawFd, bool)>,
    copy: Option<RawFd>,
    file_bytes: u64,
) -> Result<tokio::process::Child, AppHandlerError> {
    // Absolute and real: the lock and the start name the same file, and no search path is used.
    let program = program
        .canonicalize()
        .map_err(|e| unavailable(&format!("the core can't be found: {e}")))?;
    let mut command = tokio::process::Command::new(&program);
    command
        .env_clear()
        .current_dir("/")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    #[cfg(target_os = "linux")]
    {
        let limits = crate::exec::ChildLimits {
            max_cpu_sec: 30,
            max_cpu_hard: 32,
            max_mem: MEMORY_BYTES,
            limit_address_space: true,
            // A limit would count every thread of the agent's user, also those of a live run,
            // and the core needs one of its own for its clock.
            max_procs: 0,
            max_files: 64,
            max_fsize: file_bytes,
        };
        // Built before the fork: the closure must not allocate.
        let filter = crate::seccomp::CoreFilter::new();
        // SAFETY: the closure allocates nothing and reads no env: everything is prepared above,
        // and it only makes system calls. `data` and `copy` name descriptors that the caller
        // holds open until the child has started.
        unsafe {
            command.pre_exec(move || {
                let check = |result: libc::c_long| {
                    if result < 0 {
                        Err(std::io::Error::last_os_error())
                    } else {
                        Ok(())
                    }
                };
                check(libc::setsid().into())?;
                // Every inherited descriptor above 2 closes on exec.
                check(libc::syscall(
                    libc::SYS_close_range,
                    3u32,
                    u32::MAX,
                    libc::CLOSE_RANGE_CLOEXEC,
                ))?;
                crate::exec::apply_rlimits(&limits)?;
                crate::landlock::apply_for_core(&crate::landlock::CorePolicy {
                    program: &program,
                    data: data
                        .map(|(fd, writable)| (std::os::fd::BorrowedFd::borrow_raw(fd), writable)),
                    copy: copy.map(|fd| std::os::fd::BorrowedFd::borrow_raw(fd)),
                })?;
                filter.install()?;
                // As a press: a runtime that is not root keeps its own user.
                if libc::geteuid() == 0 {
                    check(libc::setgroups(0, std::ptr::null()).into())?;
                    check(libc::setgid(crate::app_handler::GUEST_GID).into())?;
                    check(libc::setuid(GUEST_UID).into())?;
                }
                Ok(())
            });
        }
        command.spawn().map_err(|e| {
            unavailable(&format!(
                "the core could not be started under its locks: {e}"
            ))
        })
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = (command, data, copy, file_bytes);
        Err(unavailable("apps made of files run on Linux guests only"))
    }
}

/// Splits what the core printed into the picture to save and the answer for vamd, which has no
/// `core.picture` any more and may be `cap` bytes, as every answer. A longer one is cut and
/// marked, as output over the cap is, and then there is no picture either.
fn split(run: &mut Captured, cap: usize) -> Option<Vec<u8>> {
    let mut picture = None;
    if !run.stdout_truncated {
        if let Ok(answer) = serde_json::from_slice::<CoreAnswer>(&run.stdout) {
            let sent = answer.core.as_ref().is_some_and(|c| c.picture.is_some());
            if run.exit_code == 0 && !run.timed_out {
                picture = picture_of(answer);
            }
            if sent {
                if let Some(rest) = without_picture(&run.stdout) {
                    run.stdout = rest;
                }
            }
        }
    }
    if run.stdout.len() > cap {
        run.stdout.truncate(cap);
        run.stdout_truncated = true;
        return None;
    }
    picture
}

/// The printed answer anew, without `core.picture`.
fn without_picture(stdout: &[u8]) -> Option<Vec<u8>> {
    let mut answer: serde_json::Value = serde_json::from_slice(stdout).ok()?;
    answer.get_mut("core")?.as_object_mut()?.remove("picture");
    serde_json::to_vec(&answer).ok()
}

/// The picture that an answer asks to keep: the first screen that it hands over (FA-R261), else
/// its own data, when it is that screen and worked out (FA-R48). `old_picture` keeps the old one.
fn picture_of(answer: CoreAnswer) -> Option<Vec<u8>> {
    let core = answer.core.unwrap_or_default();
    let data = match core.picture {
        Some(first) => serde_json::Value::Object(first),
        None if core.old_picture => return None,
        None => {
            let state = answer.state.filter(|_| answer.ok)?;
            vam_spec::small_app::page_data(state, &core.more, &core.pages)
        }
    };
    let mut bytes = serde_json::to_vec_pretty(&data).ok()?;
    bytes.push(b'\n');
    Some(bytes)
}

#[cfg(test)]
pub(crate) mod tests;
