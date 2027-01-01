//! Guest side of vsock method `RunAppHandler` (page apps, `design/pages-apps.md` 4.2 and 4.5).
//!
//! A page-app handler is a one-shot program: argv and cwd come from the host's request, the
//! call's JSON arrives on stdin, one JSON object leaves on stdout. It runs through the same
//! confinement as an `ExecuteTool` subprocess (uid 1000, `env_clear`, rlimits, Landlock
//! filesystem rules, own process group, wall-clock kill) with these differences:
//!
//! - **No proxy variables and no `VAM_SECRET_*` or placeholder variables.** The environment is
//!   exactly `PATH`, `HOME`, `LANG`, `TMPDIR`.
//! - **No network.** Two layers. A Landlock network rule (ABI 4) denies TCP connect and bind on
//!   every port. ABI 4 covers nothing else, so a seccomp-bpf filter ([`crate::seccomp`]) also
//!   makes `socket(2)` fail with `EACCES` for every family (`AF_UNIX`, which reaches the guest
//!   egress proxy's socket in `/tmp`, `AF_VSOCK`, UDP, raw, netlink) and `socketpair(2)` for
//!   every family but `AF_UNIX`, which language runtimes need to talk to their own children.
//!   A kernel without Landlock ABI 4 or seccomp refuses the call with
//!   [`AppHandlerError::MachineUnavailable`]; nothing runs, and a filter that fails to load
//!   in the child does the same.
//! - **No inherited descriptors.** Every descriptor above 2 is marked close-on-exec before exec,
//!   so the handler never sees the vsock connection, the telemetry stream or a secret file.
//! - **The guest, not the handler, writes the snapshot.** On exit 0 with `{"ok": true, "state":
//!   {...}}` the guest writes `state` to `snapshot_path` by temp file and `renameat` in the same
//!   directory. The write is done as the guest (root), so the handler is untrusted input to it:
//!   the path is validated (relative, no `..`), every directory is opened with `O_NOFOLLOW`
//!   starting from a descriptor of the app folder taken before the handler ran, and the temp
//!   file is created `O_EXCL|O_NOFOLLOW`. A symlink the handler plants at any step is never
//!   followed; the final `renameat` replaces the directory entry itself.
//!
//! An app made of files has no program of its own: its command is `vam:app`, and
//! `core_run` starts the guest's `vam-app` for it, under narrower locks (full-apps FA-R40).

use std::collections::VecDeque;
use std::ffi::{CStr, CString};
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::os::unix::ffi::OsStrExt;
use std::path::{Component, Path, PathBuf};
use std::process::Stdio;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::OnceLock;
use std::time::{Duration, Instant};

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::process::Command;
use vam_spec::v1::{ExecutionLease, ResourceUsage, RunAppHandlerRequest, RunAppHandlerResponse};

/// Prefix of the envelope error message when the guest kernel cannot deny TCP connect. The
/// host maps it to its `machine_unavailable` answer.
pub const MACHINE_UNAVAILABLE: &str = "machine_unavailable";
/// How much of stderr the response carries (the last bytes).
pub const STDERR_TAIL_BYTES: usize = 4096;
/// Largest stdout the guest returns (AP-R15, AP-R27); a larger request value is clamped to
/// this. One vsock frame carries at most 64 KiB, so a response that does not fit one frame
/// travels as a chunked stream (see [`RESPONSE_STREAM_FRAME`]).
pub const MAX_STDOUT_BYTES: usize = 256 * 1024;
/// Largest encoded `RunAppHandler` response envelope: the stdout cap, the stderr tail and the
/// other fields with room to spare. The host refuses a longer chunked answer.
pub const MAX_RESPONSE_BYTES: usize = MAX_STDOUT_BYTES + 32 * 1024;
/// Largest encoded `RunAppHandler` request envelope (FA-R41): the `stdin` of an app made of
/// files, up to 2 MiB, and the other fields with room to spare.
pub const MAX_REQUEST_ENVELOPE_BYTES: usize = vam_spec::app_core::MAX_REQUEST_BYTES + 32 * 1024;
/// The frame type of the pieces of a `RunAppHandler` request that does not fit one frame.
pub const REQUEST_STREAM_FRAME: vam_vsock::frame::FrameType = vam_vsock::frame::FrameType::Stdin;
/// The envelope of the request that begins with `first`: that one `ControlGrpc` frame, or the
/// `Stdin` pieces of a long one, read from `stream`. Only `RunAppHandler` and `PutNewFolder` may
/// come in pieces.
pub async fn read_request<S>(
    stream: &mut S,
    first: vam_vsock::frame::Frame,
) -> Result<vam_spec::v1::VsockEnvelope, String>
where
    S: tokio::io::AsyncRead + Unpin,
{
    use prost::Message;
    use vam_vsock::frame::{Frame, FrameType, MessageReassembler};
    let decode =
        |bytes: &[u8]| vam_spec::v1::VsockEnvelope::decode(bytes).map_err(|e| e.to_string());
    if first.frame_type == FrameType::ControlGrpc {
        return decode(&first.payload);
    }
    let id = first.correlation_id;
    let mut pieces = MessageReassembler::new(MAX_REQUEST_ENVELOPE_BYTES);
    let mut frame = first;
    loop {
        if frame.frame_type != REQUEST_STREAM_FRAME || frame.correlation_id != id {
            return Err(format!("Unexpected frame type: {:?}", frame.frame_type));
        }
        if let Some(whole) = pieces.handle_frame(&frame).map_err(|e| e.to_string())? {
            let envelope = decode(&whole)?;
            if !matches!(envelope.method.as_str(), "RunAppHandler" | "PutNewFolder") {
                return Err(format!("{} can't come in pieces", envelope.method));
            }
            return Ok(envelope);
        }
        frame = Frame::read_from(stream).await.map_err(|e| e.to_string())?;
    }
}
/// The frame type of a chunked `RunAppHandler` response. A response whose envelope fits one
/// frame is a single `ControlGrpc` frame, as for every other method. A larger one is sent as
/// `vam_vsock::frame::split_payload` chunks of the encoded envelope in `Stdout` frames (the
/// connection carries one call, so the type is unambiguous) that the host reassembles.
pub const RESPONSE_STREAM_FRAME: vam_vsock::frame::FrameType = vam_vsock::frame::FrameType::Stdout;
/// The frames of an app response: one, or chunks when its envelope does not fit one frame.
pub fn response_frames(response: &vam_spec::v1::VsockEnvelope) -> Vec<vam_vsock::frame::Frame> {
    use prost::Message;
    let bytes = response.encode_to_vec();
    if bytes.len() <= vam_vsock::frame::MAX_PAYLOAD_SIZE {
        return vec![vam_vsock::frame::Frame {
            frame_type: vam_vsock::frame::FrameType::ControlGrpc,
            correlation_id: response.correlation_id,
            payload: bytes.into(),
        }];
    }
    vam_vsock::frame::split_payload(&bytes, response.correlation_id, RESPONSE_STREAM_FRAME)
}

/// Wall-clock limit when the request names none.
pub const DEFAULT_TIMEOUT: Duration = Duration::from_secs(30);
/// Longest wall-clock limit the guest accepts.
pub const MAX_TIMEOUT: Duration = Duration::from_secs(600);
/// How long the pipes may stay open after the handler itself exited (a background child that
/// inherited them) before the guest kills the process group and answers.
const PIPE_DRAIN_GRACE: Duration = Duration::from_millis(250);

/// The environment a handler gets, and nothing else.
const HANDLER_PATH: &str = "/usr/local/bin:/usr/bin:/bin";
const HANDLER_HOME: &str = "/home/guest";
const HANDLER_LANG: &str = "en_US.UTF-8";
const HANDLER_TMPDIR: &str = "/tmp";
/// Names of the variables a handler's environment holds. Tests compare against this.
pub const HANDLER_ENV_NAMES: [&str; 4] = ["PATH", "HOME", "LANG", "TMPDIR"];

/// The errno a `pre_exec` closure returns when the network confinement could not be applied.
/// `exec` never fails with it, so the parent can tell it from a spawn failure.
const NO_CONFINEMENT_ERRNO: i32 = libc::ENOSYS;

pub(crate) const GUEST_UID: u32 = 1000;
pub(crate) const GUEST_GID: u32 = 100;

/// Why the guest did not run the handler. The handler's own failures (non-zero exit, timeout,
/// bad output) are not errors here: they are fields of the response.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AppHandlerError {
    /// The kernel lacks the Landlock network rule (ABI 4) or seccomp, or neither could be
    /// applied to the handler. Nothing ran.
    MachineUnavailable(String),
    /// The request is malformed: empty argv, cwd outside the workspace, bad snapshot path.
    InvalidArgument(String),
    /// The guest could not spawn or supervise the process.
    Internal(String),
    /// The image has no `vam-app`, the core of apps made of files (FA-R33).
    NoProgram,
    /// The app has data and the data folder has no `app.db` (DS-R238). Nothing ran.
    NoData,
}

impl std::fmt::Display for AppHandlerError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::MachineUnavailable(m) => write!(f, "{MACHINE_UNAVAILABLE}: {m}"),
            Self::InvalidArgument(m) | Self::Internal(m) => f.write_str(m),
            Self::NoProgram => f.write_str("this machine has no vam-app"),
            Self::NoData => f.write_str("the app's data is missing"),
        }
    }
}

impl AppHandlerError {
    /// The `VamErrorCode` the envelope carries (UNAVAILABLE 14, INVALID_ARGUMENT 3, INTERNAL 13,
    /// UNIMPLEMENTED 12, FAILED_PRECONDITION 9).
    pub fn code(&self) -> i32 {
        match self {
            Self::MachineUnavailable(_) => 14,
            Self::InvalidArgument(_) => 3,
            Self::Internal(_) => 13,
            Self::NoProgram => 12,
            Self::NoData => 9,
        }
    }
}

/// Whether this guest can deny a process the network: Landlock ABI 4 and seccomp.
pub fn network_deny_available() -> bool {
    cfg!(target_os = "linux")
        && crate::landlock::tcp_deny_supported()
        && crate::seccomp::supported()
}

/// Runs one handler for the workspace this guest is configured with. A test that is copying an
/// app is waited for first (`try_app`, UA-R47).
pub async fn run_app_handler(
    req: &RunAppHandlerRequest,
) -> Result<RunAppHandlerResponse, AppHandlerError> {
    let _press = crate::try_app::APP_FILES.press().await;
    run_app_handler_in(req, &crate::primitives::workspace_root()).await
}

/// Makes a folder read-only for the calling process and its children alone. It runs between fork
/// and exec, so it may only make system calls, and before Landlock, which refuses mounts.
pub type ReadOnlyView = fn(&CStr);

static READ_ONLY_VIEW: OnceLock<ReadOnlyView> = OnceLock::new();

/// Set once by the microVM's init, the only place that mounts. The test-only `process-guest`
/// build runs on the host and sets none.
pub fn set_read_only_view(view: ReadOnlyView) {
    let _ = READ_ONLY_VIEW.set(view);
}

/// What differs between a real press and a press in a test (`try_app`, UA-R50).
pub(crate) struct HandlerSetup<'a> {
    /// The folders the handler may write to; `None` is the rules of a real press.
    pub policy: Option<crate::landlock::LandlockPolicy>,
    pub tmpdir: &'a Path,
    /// A folder the handler sees read-only. Landlock stops writes but not a change of a file's
    /// mode or times; a read-only mount of the handler's own does. Only the microVM's init gives
    /// one ([`set_read_only_view`]); without it Landlock is the only lock.
    pub read_only: Option<&'a Path>,
    /// Told the handler's process group once it runs; `false` stops it at once.
    pub started: &'a (dyn Fn(u32) -> bool + Send + Sync),
}

impl HandlerSetup<'_> {
    pub(crate) fn real_press() -> HandlerSetup<'static> {
        HandlerSetup {
            policy: None,
            tmpdir: Path::new(HANDLER_TMPDIR),
            read_only: None,
            started: &|_| true,
        }
    }
}

/// The lease a data checkpoint after an app call is sent under (DF-R30): the lease of the run's
/// prompt task, running or waiting, when the call joined a run's session, else the app session's own. An app
/// session has no run and so no task lease: vamd knows the session from the connection, and
/// accepts this lease for `app_data` only (no run id, a positive generation, an id that names it).
pub fn checkpoint_lease() -> ExecutionLease {
    crate::agent::active_run_lease().unwrap_or_else(app_session_lease)
}

/// The lease of an app session: no run id (see [`checkpoint_lease`]).
pub fn app_session_lease() -> ExecutionLease {
    ExecutionLease {
        run_id: None,
        step_id: String::new(),
        attempt_id: None,
        lease_id: Some(vam_spec::v1::ResourceId {
            urn: "urn:vam:lease:app-session".to_string(),
        }),
        lifecycle_generation: 1,
        fencing_token: Vec::new(),
        expires_at: None,
        idempotency_key: String::new(),
    }
}

/// Runs one handler, then (DF-R7, DF-R30) freezes and asks vamd for a data checkpoint before the
/// answer goes back, so vamd's own record of the checkpoint is complete when the call's reply is
/// built. Nothing is checkpointed when no handler ran (the request was refused before it
/// started), or when the request is marked `only_look` (FA-R41). Whether a checkpoint was taken
/// is vamd's to say; a failed one only makes the call not durable and never changes the
/// handler's answer.
pub async fn run_app_handler_checkpointed(
    req: &RunAppHandlerRequest,
) -> Result<RunAppHandlerResponse, AppHandlerError> {
    run_then_checkpoint(req.only_look, run_app_handler(req), || {
        checkpoint_as_this_machine(
            |lease| async move { crate::pep::checkpoint_app_data(&lease).await },
            crate::agent::active_run_lease,
        )
    })
    .await
}

/// How long a checkpoint waits for the task of a run whose machine has only just started.
const TASK_ARRIVES_WITHIN: Duration = Duration::from_secs(5);

/// Sends a data checkpoint under [`checkpoint_lease`]. A run's machine takes calls from the
/// moment it is up, which can be before its task arrives, above all when a run is picked up
/// again after its machine died. vamd then refuses the app session's lease, and the checkpoint
/// is sent again under the run's lease once the task has brought it. The workspace is not frozen
/// while this waits.
async fn checkpoint_as_this_machine<Fut>(
    send: impl Fn(ExecutionLease) -> Fut,
    task_lease: impl Fn() -> Option<ExecutionLease>,
) -> crate::pep::DataCheckpointOutcome
where
    Fut: std::future::Future<Output = crate::pep::DataCheckpointOutcome>,
{
    use crate::pep::DataCheckpointOutcome::NotDurable;

    if let Some(lease) = task_lease() {
        return send(lease).await;
    }
    let first = send(app_session_lease()).await;
    let needs_run = vam_spec::app_core::CHECKPOINT_NEEDS_RUN_LEASE;
    if !matches!(&first, NotDurable(why) if why.contains(needs_run)) {
        return first;
    }
    let deadline = Instant::now() + TASK_ARRIVES_WITHIN;
    while Instant::now() < deadline {
        tokio::time::sleep(Duration::from_millis(20)).await;
        if let Some(lease) = task_lease() {
            return send(lease).await;
        }
    }
    first
}

/// `run`, and `checkpoint` after it when the handler ran (`Ok`) and may have written.
pub(crate) async fn run_then_checkpoint<CFut>(
    only_look: bool,
    run: impl std::future::Future<Output = Result<RunAppHandlerResponse, AppHandlerError>>,
    checkpoint: impl FnOnce() -> CFut,
) -> Result<RunAppHandlerResponse, AppHandlerError>
where
    CFut: std::future::Future<Output = crate::pep::DataCheckpointOutcome>,
{
    let answer = run.await;
    if answer.is_ok() && !only_look {
        match checkpoint().await {
            crate::pep::DataCheckpointOutcome::Accepted(_) => {}
            crate::pep::DataCheckpointOutcome::NotDurable(why) => {
                eprintln!("[guest-agent] app data not checkpointed: {why}");
            }
        }
    }
    answer
}

/// [`run_app_handler`] with an explicit workspace root (what `cwd` must be inside).
pub async fn run_app_handler_in(
    req: &RunAppHandlerRequest,
    workspace_root: &Path,
) -> Result<RunAppHandlerResponse, AppHandlerError> {
    if req.argv == [vam_spec::small_app::COMMAND] {
        return crate::core_run::run(req, workspace_root).await;
    }
    // The mark says that nothing is saved, and an app's own program may write.
    if req.only_look {
        return Err(AppHandlerError::InvalidArgument(
            "only_look is for the check and the look of an app made of files".into(),
        ));
    }
    run_app_handler_with(req, workspace_root, HandlerSetup::real_press()).await
}

/// [`run_app_handler_in`] with its folder rules, temp folder and start hook given.
pub(crate) async fn run_app_handler_with(
    req: &RunAppHandlerRequest,
    workspace_root: &Path,
    setup: HandlerSetup<'_>,
) -> Result<RunAppHandlerResponse, AppHandlerError> {
    // 1. Validate before anything runs.
    if req.argv.is_empty() || req.argv[0].is_empty() {
        return Err(AppHandlerError::InvalidArgument(
            "argv must name a program".into(),
        ));
    }
    if req.argv.iter().any(|a| a.contains('\0')) {
        return Err(AppHandlerError::InvalidArgument(
            "argv contains a NUL byte".into(),
        ));
    }
    let snapshot = if req.snapshot_path.is_empty() {
        None
    } else {
        Some(SnapshotTarget::parse(&req.snapshot_path)?)
    };
    let app_dir = AppDir::open(&req.cwd, workspace_root)?;

    // 2. Fail closed when the kernel cannot deny TCP: before spawning anything.
    if !network_deny_available() {
        return Err(AppHandlerError::MachineUnavailable(
            "the guest kernel lacks Landlock ABI 4 or seccomp, so a handler cannot be denied network access"
                .into(),
        ));
    }

    let wall = match req.timeout.as_ref() {
        Some(d) if d.seconds > 0 || d.nanos > 0 => {
            Duration::new(d.seconds.max(0) as u64, d.nanos.max(0) as u32)
        }
        _ => DEFAULT_TIMEOUT,
    }
    .clamp(Duration::from_millis(100), MAX_TIMEOUT);
    let cap = match req.max_output_bytes {
        0 => MAX_STDOUT_BYTES,
        n => (n as usize).min(MAX_STDOUT_BYTES),
    };

    let run = spawn_and_capture(req, &app_dir, wall, cap, setup).await?;

    // 3. The snapshot: only after a clean exit 0, complete output, and `ok: true` with a state
    //    object.
    let mut snapshot_written = false;
    let mut snapshot_error = String::new();
    if let Some(target) = snapshot.as_ref() {
        if run.exit_code == 0 && !run.timed_out && !run.stdout_truncated {
            if let Some(state) = state_to_snapshot(&run.stdout) {
                match target.write(&app_dir.fd, &state) {
                    Ok(()) => snapshot_written = true,
                    Err(e) => snapshot_error = format!("snapshot not written: {e}"),
                }
            }
        }
    }

    Ok(response(run, snapshot_written, snapshot_error))
}

/// The answer that goes back for a process that ran.
pub(crate) fn response(
    run: Captured,
    snapshot_written: bool,
    snapshot_error: String,
) -> RunAppHandlerResponse {
    RunAppHandlerResponse {
        exit_code: run.exit_code,
        stdout: run.stdout,
        stderr_tail: run.stderr_tail,
        timed_out: run.timed_out,
        snapshot_written,
        resource_usage: Some(ResourceUsage {
            wall_time_ms: run.wall_ms,
            cpu_time_ms: 0,
            peak_rss_bytes: 0,
            bytes_written: 0,
            exit_signal: run.exit_signal,
            limit_exceeded: run.timed_out || run.stdout_truncated,
            limit_type: if run.timed_out {
                "WALL_CLOCK_TIMEOUT".into()
            } else if run.stdout_truncated {
                "OUTPUT_CAP".into()
            } else {
                String::new()
            },
        }),
        stdout_truncated: run.stdout_truncated,
        snapshot_error,
    }
}

/// `state` from a handler's stdout when the output is one JSON object with `ok: true` and an
/// object `state`; the serialized state. Anything else writes no snapshot.
fn state_to_snapshot(stdout: &[u8]) -> Option<Vec<u8>> {
    let v: serde_json::Value = serde_json::from_slice(stdout).ok()?;
    let obj = v.as_object()?;
    if obj.get("ok") != Some(&serde_json::Value::Bool(true)) {
        return None;
    }
    let state = obj.get("state")?;
    if !state.is_object() {
        return None;
    }
    // Indented, with a closing newline: the agent and the owner read this file as text.
    let mut bytes = serde_json::to_vec_pretty(state).ok()?;
    bytes.push(b'\n');
    Some(bytes)
}

// ---------------------------------------------------------------------------------------------
// The app folder and the snapshot target
// ---------------------------------------------------------------------------------------------

/// The app folder: its canonical path (inside the workspace) and a descriptor of it opened
/// before the handler runs. The snapshot is written relative to the descriptor, so a handler
/// that renames the folder or swaps a path component for a symlink cannot redirect the write.
pub(crate) struct AppDir {
    pub(crate) path: PathBuf,
    fd: OwnedFd,
}

impl AppDir {
    pub(crate) fn open(cwd: &str, workspace_root: &Path) -> Result<Self, AppHandlerError> {
        if cwd.is_empty() || cwd.contains('\0') || !Path::new(cwd).is_absolute() {
            return Err(AppHandlerError::InvalidArgument(
                "cwd must be an absolute path inside the workspace".into(),
            ));
        }
        let root = workspace_root.canonicalize().map_err(|e| {
            AppHandlerError::Internal(format!("workspace root is not readable: {e}"))
        })?;
        let path = Path::new(cwd)
            .canonicalize()
            .map_err(|e| AppHandlerError::InvalidArgument(format!("cwd does not resolve: {e}")))?;
        if !path.starts_with(&root) {
            return Err(AppHandlerError::InvalidArgument(
                "cwd is outside the workspace".into(),
            ));
        }
        let c = cstring(path.as_os_str().as_bytes())?;
        // SAFETY: `c` is a valid NUL-terminated string; the result is checked.
        let raw = unsafe {
            libc::open(
                c.as_ptr(),
                libc::O_RDONLY | libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC,
            )
        };
        if raw < 0 {
            return Err(AppHandlerError::InvalidArgument(format!(
                "cwd is not a directory: {}",
                std::io::Error::last_os_error()
            )));
        }
        // SAFETY: `raw` is a freshly opened descriptor that nothing else owns.
        let fd = unsafe { OwnedFd::from_raw_fd(raw) };
        Ok(Self { path, fd })
    }
}

pub(crate) fn cstring(bytes: &[u8]) -> Result<CString, AppHandlerError> {
    CString::new(bytes).map_err(|_| AppHandlerError::InvalidArgument("path contains NUL".into()))
}

/// A validated snapshot path: directories to walk under the app folder, then the file name.
pub(crate) struct SnapshotTarget {
    dirs: Vec<CString>,
    name: CString,
}

impl SnapshotTarget {
    /// Relative, no `..`, no absolute path, no empty or NUL components. `./` is skipped.
    fn parse(raw: &str) -> Result<Self, AppHandlerError> {
        let bad = |why: &str| AppHandlerError::InvalidArgument(format!("snapshot_path {why}"));
        if raw.contains('\0') {
            return Err(bad("contains a NUL byte"));
        }
        if raw.len() > 1024 {
            return Err(bad("is too long"));
        }
        let mut parts: Vec<CString> = Vec::new();
        for c in Path::new(raw).components() {
            match c {
                Component::Normal(n) => parts.push(cstring(n.as_bytes())?),
                Component::CurDir => {}
                Component::ParentDir => return Err(bad("must not contain `..`")),
                Component::RootDir | Component::Prefix(_) => {
                    return Err(bad("must be relative to the app folder"))
                }
            }
        }
        let name = parts.pop().ok_or_else(|| bad("names no file"))?;
        // The file name is also the middle of a temp name: keep that name short enough.
        if name.as_bytes().len() > 200 {
            return Err(bad("file name is too long"));
        }
        Ok(Self { dirs: parts, name })
    }

    /// A file right in the folder that it is written to.
    pub(crate) fn file(name: &CStr) -> Self {
        Self {
            dirs: Vec::new(),
            name: name.to_owned(),
        }
    }

    /// Writes `bytes` as the snapshot under the opened folder `base`: temp file in the target
    /// directory, fsync, then `renameat` over the target name. See the module notes for the
    /// symlink rules.
    pub(crate) fn write(&self, base: &OwnedFd, bytes: &[u8]) -> std::io::Result<()> {
        use std::io::Write;
        let mut dir = dup_cloexec(base.as_raw_fd())?;
        for comp in &self.dirs {
            dir = open_or_make_dir(&dir, comp)?;
        }
        let tmp = temp_name(&self.name);
        // O_EXCL fails on any existing entry, symlinks included; O_NOFOLLOW is belt and braces.
        // SAFETY: valid fd and C string; result checked.
        let raw = unsafe {
            libc::openat(
                dir.as_raw_fd(),
                tmp.as_ptr(),
                libc::O_WRONLY | libc::O_CREAT | libc::O_EXCL | libc::O_NOFOLLOW | libc::O_CLOEXEC,
                0o644 as libc::c_uint,
            )
        };
        if raw < 0 {
            return Err(std::io::Error::last_os_error());
        }
        // SAFETY: fresh descriptor that nothing else owns.
        let mut file = unsafe { std::fs::File::from_raw_fd(raw) };
        let result = (|| {
            // The create mode is masked by the guest's umask; make the intent explicit and let
            // the agent (uid 1000) edit or replace the file later.
            // SAFETY: valid fd.
            if unsafe { libc::fchmod(file.as_raw_fd(), 0o644) } != 0 {
                return Err(std::io::Error::last_os_error());
            }
            #[cfg(target_os = "linux")]
            // SAFETY: valid fd. Best effort: only root may chown, and a refusal leaves the file
            // owned by the guest, which is still readable.
            unsafe {
                if libc::geteuid() == 0 {
                    libc::fchown(file.as_raw_fd(), GUEST_UID, GUEST_GID);
                }
            }
            file.write_all(bytes)?;
            file.sync_all()?;
            // SAFETY: valid fd and C strings; both names are relative to the same directory
            // descriptor, so the rename is atomic and stays in this directory.
            if unsafe {
                libc::renameat(
                    dir.as_raw_fd(),
                    tmp.as_ptr(),
                    dir.as_raw_fd(),
                    self.name.as_ptr(),
                )
            } != 0
            {
                return Err(std::io::Error::last_os_error());
            }
            Ok(())
        })();
        if result.is_err() {
            // SAFETY: valid fd and C string. The temp name is ours; ignore a failure.
            unsafe { libc::unlinkat(dir.as_raw_fd(), tmp.as_ptr(), 0) };
        }
        result
    }
}

fn dup_cloexec(fd: i32) -> std::io::Result<OwnedFd> {
    // SAFETY: F_DUPFD_CLOEXEC on a valid fd; the result is checked.
    let raw = unsafe { libc::fcntl(fd, libc::F_DUPFD_CLOEXEC, 3) };
    if raw < 0 {
        return Err(std::io::Error::last_os_error());
    }
    // SAFETY: fresh descriptor that nothing else owns.
    Ok(unsafe { OwnedFd::from_raw_fd(raw) })
}

/// Opens `name` under `parent` as a directory without following a symlink; creates it (mode
/// 0755, owned by the guest user) when it does not exist.
fn open_or_make_dir(parent: &OwnedFd, name: &CString) -> std::io::Result<OwnedFd> {
    let open = || {
        // SAFETY: valid fd and C string; result checked.
        let raw = unsafe {
            libc::openat(
                parent.as_raw_fd(),
                name.as_ptr(),
                libc::O_RDONLY | libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC,
            )
        };
        if raw < 0 {
            Err(std::io::Error::last_os_error())
        } else {
            // SAFETY: fresh descriptor that nothing else owns.
            Ok(unsafe { OwnedFd::from_raw_fd(raw) })
        }
    };
    match open() {
        Ok(fd) => Ok(fd),
        Err(e) if e.raw_os_error() == Some(libc::ENOENT) => {
            // SAFETY: valid fd and C string. mkdirat never follows a final symlink: it fails
            // with EEXIST.
            if unsafe { libc::mkdirat(parent.as_raw_fd(), name.as_ptr(), 0o755) } != 0 {
                return Err(std::io::Error::last_os_error());
            }
            let fd = open()?;
            #[cfg(target_os = "linux")]
            // SAFETY: valid fd; best effort as above.
            unsafe {
                if libc::geteuid() == 0 {
                    libc::fchown(fd.as_raw_fd(), GUEST_UID, GUEST_GID);
                }
            }
            Ok(fd)
        }
        Err(e) => Err(e),
    }
}

/// `.<name>.tmp-<pid>-<n>`: unique per call and per process, in the target's directory.
fn temp_name(name: &CString) -> CString {
    static N: AtomicU64 = AtomicU64::new(0);
    let mut v = Vec::with_capacity(name.as_bytes().len() + 40);
    v.push(b'.');
    v.extend_from_slice(name.as_bytes());
    v.extend_from_slice(
        format!(
            ".tmp-{}-{}-{}",
            std::process::id(),
            N.fetch_add(1, Ordering::Relaxed),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.subsec_nanos())
                .unwrap_or(0)
        )
        .as_bytes(),
    );
    // The inputs have no NUL, so this cannot fail.
    CString::new(v).expect("no interior NUL")
}

// ---------------------------------------------------------------------------------------------
// Spawn and capture
// ---------------------------------------------------------------------------------------------

pub(crate) struct Captured {
    pub(crate) exit_code: i32,
    exit_signal: i32,
    pub(crate) stdout: Vec<u8>,
    stderr_tail: Vec<u8>,
    pub(crate) timed_out: bool,
    pub(crate) stdout_truncated: bool,
    wall_ms: u64,
}

#[cfg(test)]
impl Captured {
    /// A run that printed `stdout` and ended.
    pub(crate) fn of(stdout: Vec<u8>, exit_code: i32) -> Self {
        Self {
            exit_code,
            exit_signal: 0,
            stdout,
            stderr_tail: Vec::new(),
            timed_out: false,
            stdout_truncated: false,
            wall_ms: 0,
        }
    }
}

/// Exit code of a process ended by a signal, as a shell reports it: never 0.
fn exit_code_of(status: &std::process::ExitStatus) -> (i32, i32) {
    use std::os::unix::process::ExitStatusExt;
    match (status.code(), status.signal()) {
        (Some(c), _) => (c, 0),
        (None, Some(sig)) => (128 + sig, sig),
        (None, None) => (1, 0),
    }
}

/// Whether `pgid` still has a member. A group with no member has no pid reserved, so it is not
/// signalled.
fn group_alive(pgid: u32) -> bool {
    pgid > 1
        && pgid <= i32::MAX as u32
        // SAFETY: signal 0 only checks existence.
        && unsafe { libc::kill(-(pgid as i32), 0) } == 0
}

fn kill_group_if_alive(pgid: u32) {
    if group_alive(pgid) {
        crate::exec::kill_process_group(pgid, libc::SIGKILL);
    }
}

/// Kills the handler's whole group when its call is dropped half way; `kill_on_drop` reaches the
/// handler alone.
pub(crate) struct GroupGuard(pub(crate) Option<u32>);

impl Drop for GroupGuard {
    fn drop(&mut self) {
        if let Some(pgid) = self.0 {
            kill_group_if_alive(pgid);
        }
    }
}

async fn spawn_and_capture(
    req: &RunAppHandlerRequest,
    app: &AppDir,
    wall: Duration,
    cap: usize,
    setup: HandlerSetup<'_>,
) -> Result<Captured, AppHandlerError> {
    let mut cmd = Command::new(&req.argv[0]);
    cmd.args(&req.argv[1..]);
    // The whole environment. Nothing is inherited: no proxy variable, no VAM_SECRET_*, no
    // placeholder, no VAM_EGRESS_ENDPOINT.
    cmd.env_clear();
    cmd.env("PATH", HANDLER_PATH);
    cmd.env("HOME", HANDLER_HOME);
    cmd.env("LANG", HANDLER_LANG);
    cmd.env("TMPDIR", setup.tmpdir);
    cmd.current_dir(&app.path);
    cmd.stdin(Stdio::piped());
    cmd.stdout(Stdio::piped());
    cmd.stderr(Stdio::piped());
    // A dropped future must not leave the handler running.
    cmd.kill_on_drop(true);

    // Same default limits as `ExecuteTool` (exec.rs): 30 s CPU, 1 GiB, 64 processes.
    let base = std::path::Path::new(&req.argv[0])
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let is_jit = base.contains("bun") || base.contains("node");

    #[cfg(target_os = "linux")]
    {
        let policy = setup
            .policy
            .unwrap_or_else(crate::landlock::LandlockPolicy::from_configured_roots);
        fn running_as_root() -> bool {
            // SAFETY: geteuid has no preconditions and cannot fail.
            unsafe { libc::geteuid() == 0 }
        }
        let limits = crate::exec::ChildLimits {
            max_cpu_sec: 30,
            max_cpu_hard: 32,
            max_mem: 1024 * 1024 * 1024,
            limit_address_space: !is_jit,
            // RLIMIT_NPROC counts every process of the uid. In the guest the handler drops to
            // uid 1000, which runs nothing else; a non-root caller (tests, a host process)
            // keeps its own busy uid, so no limit there (0).
            max_procs: if running_as_root() { 64 } else { 0 },
            max_files: 256,
            max_fsize: 100 * 1024 * 1024,
        };
        let read_only = setup.read_only.map(|p| cstring(p.as_os_str().as_bytes()));
        let read_only = read_only.transpose()?.zip(READ_ONLY_VIEW.get().copied());
        // Built before the fork: the closure must not allocate.
        let socket_filter = crate::seccomp::SocketFilter::new();
        // SAFETY: the closure allocates nothing and reads no env: the policy and the filter
        // are prepared above, and everything it calls is a raw syscall or `apply_*`
        // (documented pre_exec-safe).
        unsafe {
            cmd.pre_exec(move || {
                libc::setsid();
                // Every inherited descriptor above 2 closes on exec. Best effort: an older
                // kernel without close_range(2) relies on the guest opening its own
                // descriptors with CLOEXEC, as std and tokio do.
                libc::syscall(
                    libc::SYS_close_range,
                    3u32,
                    u32::MAX,
                    4u32, /* CLOEXEC */
                );
                if let Some((folder, see_read_only)) = &read_only {
                    see_read_only(folder);
                }
                crate::exec::apply_rlimits(&limits)?;
                // Fail closed: no network, or no handler. A failure here reaches the parent
                // as `ENOSYS` (`NO_CONFINEMENT_ERRNO`), which it reports as machine_unavailable.
                match crate::landlock::apply_landlock_sandbox_deny_tcp(&policy) {
                    Ok(true) => {}
                    _ => return Err(std::io::Error::from_raw_os_error(NO_CONFINEMENT_ERRNO)),
                }
                // Landlock ABI 4 covers TCP only: no socket of any kind from here on.
                if socket_filter.install().is_err() {
                    return Err(std::io::Error::from_raw_os_error(NO_CONFINEMENT_ERRNO));
                }
                if libc::getuid() == 0 {
                    libc::setgroups(0, std::ptr::null());
                    if libc::setgid(GUEST_GID) != 0 {
                        return Err(std::io::Error::last_os_error());
                    }
                    if libc::setuid(GUEST_UID) != 0 {
                        return Err(std::io::Error::last_os_error());
                    }
                }
                Ok(())
            });
        }
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = is_jit;
        return Err(AppHandlerError::MachineUnavailable(
            "page-app handlers run on Linux guests only".into(),
        ));
    }

    let started = Instant::now();
    let child = cmd.spawn().map_err(|e| {
        if e.raw_os_error() == Some(NO_CONFINEMENT_ERRNO) {
            AppHandlerError::MachineUnavailable(
                "the handler's network confinement (Landlock rule or seccomp filter) could not be applied"
                    .into(),
            )
        } else {
            AppHandlerError::Internal(format!("failed to spawn handler: {e}"))
        }
    })?;
    capture(child, req.stdin.clone(), started, wall, cap, setup.started).await
}

/// Feeds `stdin` to a child that leads its own process group, and reads what it prints until it
/// ends or `wall` is over. Nothing of the group is left behind.
pub(crate) async fn capture(
    mut child: tokio::process::Child,
    stdin: Vec<u8>,
    started: Instant,
    wall: Duration,
    cap: usize,
    on_start: &(dyn Fn(u32) -> bool + Send + Sync),
) -> Result<Captured, AppHandlerError> {
    let pgid = child.id().unwrap_or(0);
    // Declared after `child`, so it drops first: the group's leader is not reaped yet.
    let mut group = GroupGuard(Some(pgid));
    if !on_start(pgid) {
        kill_group_if_alive(pgid);
    }

    // stdin: written from its own task so a handler that never reads cannot stall the guest;
    // the pipe closes (EOF) once written. Aborted when the call ends.
    let stdin_task = child.stdin.take().map(|mut pipe| {
        tokio::spawn(async move {
            let _ = pipe.write_all(&stdin).await;
            let _ = pipe.shutdown().await;
        })
    });
    let (Some(mut stdout_pipe), Some(mut stderr_pipe)) = (child.stdout.take(), child.stderr.take())
    else {
        kill_group_if_alive(pgid);
        return Err(AppHandlerError::Internal("handler pipes missing".into()));
    };

    let mut out: Vec<u8> = Vec::new();
    let mut err_tail: VecDeque<u8> = VecDeque::with_capacity(STDERR_TAIL_BYTES + 8192);
    let mut truncated = false;
    let mut status: Option<std::process::ExitStatus> = None;

    let supervise = async {
        let mut out_buf = [0u8; 8192];
        let mut err_buf = [0u8; 8192];
        let mut out_open = true;
        let mut err_open = true;
        let mut drain_deadline: Option<tokio::time::Instant> = None;
        loop {
            if !out_open && !err_open && status.is_some() {
                break;
            }
            let drain = async {
                match drain_deadline {
                    Some(d) => tokio::time::sleep_until(d).await,
                    None => std::future::pending::<()>().await,
                }
            };
            tokio::select! {
                r = stdout_pipe.read(&mut out_buf), if out_open => match r {
                    Ok(n) if n > 0 => {
                        if out.len() + n > cap {
                            let room = cap - out.len();
                            out.extend_from_slice(&out_buf[..room]);
                            truncated = true;
                            out_open = false;
                            // More output than the cap is a failed call: stop the handler now
                            // rather than let it block on a full pipe until the timeout.
                            kill_group_if_alive(pgid);
                        } else {
                            out.extend_from_slice(&out_buf[..n]);
                        }
                    }
                    _ => out_open = false,
                },
                r = stderr_pipe.read(&mut err_buf), if err_open => match r {
                    Ok(n) if n > 0 => {
                        err_tail.extend(&err_buf[..n]);
                        while err_tail.len() > STDERR_TAIL_BYTES {
                            err_tail.pop_front();
                        }
                    }
                    _ => err_open = false,
                },
                s = child.wait(), if status.is_none() => {
                    status = s.ok().or(Some(std::process::ExitStatus::default()));
                    // The handler is gone; a background child holding a pipe gets a short
                    // grace, then the group is killed.
                    drain_deadline = Some(tokio::time::Instant::now() + PIPE_DRAIN_GRACE);
                }
                _ = drain, if drain_deadline.is_some() => {
                    kill_group_if_alive(pgid);
                    break;
                }
            }
        }
    };

    let timed_out = tokio::time::timeout(wall, supervise).await.is_err();
    if let Some(t) = stdin_task {
        t.abort();
    }
    if timed_out {
        // The child is not reaped yet, so its group id is still ours. SIGKILL the whole group
        // (no cleanup: the handler is one-shot), then reap.
        crate::exec::kill_process_group(pgid, libc::SIGKILL);
        if status.is_none() {
            status = child.wait().await.ok();
        }
    } else {
        // Anything the handler left in its group dies with the call.
        kill_group_if_alive(pgid);
    }
    group.0 = None;

    let (exit_code, exit_signal) = if timed_out {
        (124, 9)
    } else {
        status.as_ref().map(exit_code_of).unwrap_or((1, 0))
    };
    Ok(Captured {
        exit_code,
        exit_signal,
        stdout: out,
        stderr_tail: err_tail.into_iter().collect(),
        timed_out,
        stdout_truncated: truncated,
        wall_ms: started.elapsed().as_millis() as u64,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    fn ran() -> Result<RunAppHandlerResponse, AppHandlerError> {
        Ok(RunAppHandlerResponse::default())
    }

    #[tokio::test]
    async fn a_handler_that_ran_is_checkpointed_before_its_answer_returns() {
        let asked = std::sync::atomic::AtomicUsize::new(0);
        let answer = run_then_checkpoint(false, async { ran() }, || async {
            asked.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            crate::pep::DataCheckpointOutcome::Accepted("m".into())
        })
        .await;
        assert!(answer.is_ok());
        assert_eq!(asked.load(std::sync::atomic::Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn a_failed_checkpoint_never_changes_the_handlers_answer() {
        let answer = run_then_checkpoint(false, async { ran() }, || async {
            crate::pep::DataCheckpointOutcome::NotDurable("over_entries".into())
        })
        .await;
        assert!(answer.is_ok());
    }

    #[tokio::test]
    async fn a_request_refused_before_the_handler_ran_asks_for_no_checkpoint() {
        let asked = std::sync::atomic::AtomicUsize::new(0);
        let answer = run_then_checkpoint(
            false,
            async { Err(AppHandlerError::InvalidArgument("argv".into())) },
            || async {
                asked.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                crate::pep::DataCheckpointOutcome::Accepted("m".into())
            },
        )
        .await;
        assert!(answer.is_err());
        assert_eq!(asked.load(std::sync::atomic::Ordering::SeqCst), 0);
    }

    /// A call can reach a run's machine before the run's task does.
    #[tokio::test]
    async fn a_checkpoint_waits_for_the_task_of_a_run_whose_machine_just_started() {
        use crate::pep::DataCheckpointOutcome::{Accepted, NotDurable};

        let run = ExecutionLease {
            run_id: Some(vam_spec::v1::ResourceId {
                urn: "urn:vam:run:r".to_string(),
            }),
            ..app_session_lease()
        };
        let looks = std::sync::atomic::AtomicUsize::new(0);
        let answer = checkpoint_as_this_machine(
            |lease| async move {
                match lease.run_id {
                    Some(_) => Accepted("m".into()),
                    None => NotDurable(vam_spec::app_core::CHECKPOINT_NEEDS_RUN_LEASE.into()),
                }
            },
            // The task arrives after the first looks.
            || (looks.fetch_add(1, std::sync::atomic::Ordering::SeqCst) > 2).then(|| run.clone()),
        )
        .await;
        assert_eq!(answer, Accepted("m".into()));

        // Any other refusal is the answer at once.
        let answer =
            checkpoint_as_this_machine(|_| async { NotDurable("over_entries".into()) }, || None)
                .await;
        assert_eq!(answer, NotDurable("over_entries".into()));
    }

    #[test]
    fn an_app_session_checkpoints_under_a_lease_with_no_run_and_a_run_session_under_its_own() {
        let lease = app_session_lease();
        assert!(lease.run_id.is_none());
        assert!(lease.lifecycle_generation > 0);
    }

    /// A workspace under /tmp (always inside the handler's Landlock read-write set) that a
    /// handler running as uid 1000 can write, with an app folder in it.
    struct Ws {
        _dir: tempfile::TempDir,
        root: PathBuf,
        app: PathBuf,
    }

    fn ws() -> Ws {
        let dir = tempfile::tempdir_in("/tmp").unwrap();
        let root = dir.path().canonicalize().unwrap();
        let app = root.join("app");
        std::fs::create_dir(&app).unwrap();
        for p in [&root, &app] {
            std::fs::set_permissions(p, std::fs::Permissions::from_mode(0o777)).unwrap();
        }
        Ws {
            _dir: dir,
            root,
            app,
        }
    }

    fn request(w: &Ws, argv: &[&str]) -> RunAppHandlerRequest {
        RunAppHandlerRequest {
            argv: argv.iter().map(|s| s.to_string()).collect(),
            cwd: w.app.to_string_lossy().into_owned(),
            timeout: Some(prost_types::Duration {
                seconds: 20,
                nanos: 0,
            }),
            ..Default::default()
        }
    }

    /// Runs a handler; `None` (and a note) when this kernel lacks Landlock ABI 4, where the
    /// call must be refused instead (see `a_kernel_without_abi_4_refuses_every_call`).
    async fn run(w: &Ws, req: &RunAppHandlerRequest) -> Option<RunAppHandlerResponse> {
        if !network_deny_available() {
            eprintln!("skipped: kernel lacks Landlock ABI 4");
            return None;
        }
        Some(run_app_handler_in(req, &w.root).await.unwrap())
    }

    fn text(b: &[u8]) -> String {
        String::from_utf8_lossy(b).into_owned()
    }

    #[tokio::test]
    async fn a_kernel_without_abi_4_refuses_every_call() {
        if network_deny_available() {
            return;
        }
        let w = ws();
        let err = run_app_handler_in(&request(&w, &["/bin/true"]), &w.root)
            .await
            .unwrap_err();
        assert!(matches!(err, AppHandlerError::MachineUnavailable(_)));
        assert_eq!(err.code(), 14);
        assert!(err.to_string().starts_with(MACHINE_UNAVAILABLE));
    }

    #[tokio::test]
    async fn the_environment_is_exactly_path_home_lang_tmpdir() {
        let w = ws();
        // Names the guest and ExecuteTool would copy or add, planted in this process.
        let planted = [
            ("VAM_SECRET_APPHANDLER_TEST", "s3cret"),
            ("vamsec_apphandler_test", "s3cret"),
            ("APPHANDLER_PLACEHOLDER_TEST", "x"),
            ("HTTPS_PROXY", "http://127.0.0.1:3128"),
            ("https_proxy", "http://127.0.0.1:3128"),
            ("ALL_PROXY", "http://127.0.0.1:3128"),
            ("VAM_EGRESS_ENDPOINT", "http://127.0.0.1:3128"),
        ];
        for (k, v) in planted {
            std::env::set_var(k, v);
        }
        let out = run(&w, &request(&w, &["/usr/bin/env"])).await;
        for (k, _) in planted {
            std::env::remove_var(k);
        }
        let Some(out) = out else { return };
        assert_eq!(out.exit_code, 0, "{}", text(&out.stderr_tail));
        let mut names: Vec<String> = text(&out.stdout)
            .lines()
            .filter_map(|l| l.split('=').next().map(str::to_string))
            .collect();
        names.sort();
        let mut want: Vec<String> = HANDLER_ENV_NAMES.iter().map(|s| s.to_string()).collect();
        want.sort();
        assert_eq!(names, want, "{}", text(&out.stdout));
        assert!(!text(&out.stdout).contains("s3cret"));
    }

    #[tokio::test]
    async fn tcp_connect_is_denied_and_a_listener_is_reachable_without_the_confinement() {
        let w = ws();
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        // The listener works for an ordinary client, so a failure below is the confinement
        // (seccomp refuses the socket; Landlock would refuse the connect behind it).
        std::net::TcpStream::connect(("127.0.0.1", port)).unwrap();
        let code = format!(
            "import socket,sys\ntry:\n s=socket.socket()\n s.connect(('127.0.0.1',{port}))\nexcept OSError as e:\n print(e.errno)\n sys.exit(3)\nprint('connected')"
        );
        let Some(out) = run(&w, &request(&w, &["python3", "-c", &code])).await else {
            return;
        };
        assert_eq!(
            out.exit_code,
            3,
            "{} {}",
            text(&out.stdout),
            text(&out.stderr_tail)
        );
        // EACCES: the confinement refused it, the network did not.
        assert_eq!(text(&out.stdout).trim(), libc::EACCES.to_string());
    }

    #[tokio::test]
    async fn tcp_bind_is_denied_too() {
        let w = ws();
        let code = "import socket,sys\ntry:\n s=socket.socket()\n s.bind(('127.0.0.1',0))\nexcept OSError as e:\n sys.exit(3)\nprint('bound')";
        let Some(out) = run(&w, &request(&w, &["python3", "-c", code])).await else {
            return;
        };
        assert_eq!(out.exit_code, 3, "{}", text(&out.stdout));
    }

    /// Runs `code` under python3 as a handler and returns its stdout lines.
    async fn python_lines(w: &Ws, code: &str) -> Option<Vec<String>> {
        let out = run(w, &request(w, &["python3", "-c", code])).await?;
        assert_eq!(
            out.exit_code,
            0,
            "{} {}",
            text(&out.stdout),
            text(&out.stderr_tail)
        );
        Some(text(&out.stdout).lines().map(str::to_string).collect())
    }

    #[tokio::test]
    async fn a_handler_cannot_create_any_socket_but_a_unix_socketpair_works() {
        let w = ws();
        // Every family a handler could use to reach the guest proxy (AF_UNIX), the host
        // (AF_VSOCK 40), or the network (INET, INET6, UDP, raw, netlink 16, packet 17).
        let code = r#"
import socket, errno
for name, fam, typ in [('unix', 1, 1), ('unix_dgram', 1, 2), ('tcp', 2, 1), ('udp', 2, 2),
                       ('raw', 2, 3), ('tcp6', 10, 1), ('udp6', 10, 2), ('vsock', 40, 1),
                       ('netlink', 16, 3), ('packet', 17, 3)]:
    try:
        socket.socket(fam, typ).close()
        print(name, 'created')
    except OSError as e:
        print(name, errno.errorcode[e.errno])
a, b = socket.socketpair(socket.AF_UNIX)
a.sendall(b'hi')
print('pair', b.recv(2).decode())
try:
    socket.socketpair(socket.AF_INET)
    print('inet_pair created')
except OSError as e:
    print('inet_pair', errno.errorcode[e.errno])
"#;
        let Some(lines) = python_lines(&w, code).await else {
            return;
        };
        let want = [
            "unix EACCES",
            "unix_dgram EACCES",
            "tcp EACCES",
            "udp EACCES",
            "raw EACCES",
            "tcp6 EACCES",
            "udp6 EACCES",
            "vsock EACCES",
            "netlink EACCES",
            "packet EACCES",
            "pair hi",
            // An unsupported family fails with some error; never "created".
        ];
        assert_eq!(&lines[..want.len()], want, "{lines:?}");
        assert!(
            lines[want.len()].starts_with("inet_pair ") && !lines[want.len()].contains("created")
        );
    }

    #[tokio::test]
    async fn a_handler_cannot_connect_to_a_unix_socket_in_tmp() {
        let w = ws();
        // Stands in for the guest egress proxy's /tmp/vam-egress.sock (mode 0666).
        let sock = w.root.join("proxy.sock");
        let listener = std::os::unix::net::UnixListener::bind(&sock).unwrap();
        std::fs::set_permissions(&sock, std::fs::Permissions::from_mode(0o666)).unwrap();
        // The socket works for an ordinary client, so a failure below is the filter.
        std::os::unix::net::UnixStream::connect(&sock).unwrap();
        let code = format!(
            "import socket\ntry:\n s=socket.socket(socket.AF_UNIX)\n s.connect({:?})\n print('connected')\nexcept OSError as e:\n print('denied',e.errno)\n",
            sock.to_string_lossy()
        );
        let Some(lines) = python_lines(&w, &code).await else {
            return;
        };
        assert_eq!(lines, vec![format!("denied {}", libc::EACCES)]);
        drop(listener);
    }

    #[cfg(any(target_arch = "x86_64", target_arch = "aarch64"))]
    #[tokio::test]
    async fn a_handler_cannot_use_io_uring() {
        let w = ws();
        let code = format!(
            "import ctypes\nl=ctypes.CDLL(None,use_errno=True)\nr=l.syscall({},1,ctypes.create_string_buffer(120))\nprint(r,ctypes.get_errno())\n",
            libc::SYS_io_uring_setup
        );
        let Some(lines) = python_lines(&w, &code).await else {
            return;
        };
        assert_eq!(lines, vec![format!("-1 {}", libc::EACCES)]);
    }

    #[cfg(any(target_arch = "x86_64", target_arch = "aarch64"))]
    #[tokio::test]
    async fn a_handler_cannot_reach_into_another_process() {
        let w = ws();
        // ptrace(PTRACE_ATTACH, 1), process_vm_readv(1, ...), pidfd_getfd(0, 0, 0).
        let code = format!(
            "import ctypes\nl=ctypes.CDLL(None,use_errno=True)\nfor n,a in (({},(16,1,0,0)),({},(1,0,0,0,0,0)),({},(0,0,0)),({},(1,0,0,0,0,0))):\n    r=l.syscall(n,*a)\n    print(r,ctypes.get_errno())\n",
            libc::SYS_ptrace,
            libc::SYS_process_vm_readv,
            libc::SYS_pidfd_getfd,
            libc::SYS_process_vm_writev
        );
        let Some(lines) = python_lines(&w, &code).await else {
            return;
        };
        assert_eq!(lines, vec![format!("-1 {}", libc::EACCES); 4]);
    }

    #[tokio::test]
    async fn node_and_shell_handlers_still_run() {
        let w = ws();
        let Some(out) = run(&w, &request(&w, &["sh", "-c", "echo ok | cat"])).await else {
            return;
        };
        assert_eq!(out.exit_code, 0, "{}", text(&out.stderr_tail));
        assert_eq!(text(&out.stdout).trim(), "ok");
        if std::path::Path::new("/opt/node22/bin/node").exists() {
            let mut req = request(
                &w,
                &[
                    "/opt/node22/bin/node",
                    "-e",
                    "require('child_process').execSync('true');console.log('node ok')",
                ],
            );
            req.max_output_bytes = 1000;
            let out = run(&w, &req).await.unwrap();
            assert_eq!(out.exit_code, 0, "{}", text(&out.stderr_tail));
            assert_eq!(text(&out.stdout).trim(), "node ok");
        }
    }

    #[tokio::test]
    async fn the_handler_gets_stdin_cwd_and_a_closed_descriptor_table() {
        let w = ws();
        // A descriptor this process leaks (no CLOEXEC) must not reach the handler.
        // SAFETY: opens /dev/null; the result is checked.
        let leaked = unsafe { libc::open(c"/dev/null".as_ptr(), libc::O_RDONLY) };
        assert!(leaked > 2);
        let mut req = request(
            &w,
            &[
                "sh",
                "-c",
                &format!("pwd; wc -c; [ -e /proc/$$/fd/{leaked} ] && echo LEAK || echo closed"),
            ],
        );
        req.stdin = vec![b'x'; 200_000]; // more than a pipe holds
        let out = run(&w, &req).await;
        // SAFETY: closes the descriptor opened above.
        unsafe { libc::close(leaked) };
        let Some(out) = out else { return };
        let lines: Vec<String> = text(&out.stdout)
            .lines()
            .map(|l| l.trim().to_string())
            .collect();
        assert_eq!(
            lines,
            [
                w.app.to_string_lossy().into_owned(),
                "200000".into(),
                "closed".into()
            ]
        );
    }

    #[tokio::test]
    async fn a_non_zero_exit_is_reported_with_the_stderr_tail() {
        let w = ws();
        let req = request(
            &w,
            &[
                "sh",
                "-c",
                "head -c 10000 /dev/zero | tr '\\0' 'a' >&2; echo END >&2; exit 7",
            ],
        );
        let Some(out) = run(&w, &req).await else {
            return;
        };
        assert_eq!(out.exit_code, 7);
        assert!(!out.timed_out);
        assert_eq!(out.stderr_tail.len(), STDERR_TAIL_BYTES);
        assert!(text(&out.stderr_tail).ends_with("aaaEND\n"));
    }

    #[tokio::test]
    async fn stdout_is_capped_and_the_handler_is_stopped() {
        let w = ws();
        let mut req = request(
            &w,
            &[
                "sh",
                "-c",
                "head -c 5000000 /dev/zero | tr '\\0' 'b'; sleep 20",
            ],
        );
        req.max_output_bytes = 1000;
        req.snapshot_path = "snap.json".into();
        let t = Instant::now();
        let Some(out) = run(&w, &req).await else {
            return;
        };
        assert_eq!(out.stdout.len(), 1000);
        assert!(out.stdout_truncated);
        assert!(!out.timed_out);
        assert!(!out.snapshot_written);
        assert!(
            t.elapsed() < Duration::from_secs(10),
            "killed at the cap, not the timeout"
        );
        // A request above the frame-sized ceiling is clamped to it.
        let mut big = request(&w, &["sh", "-c", "head -c 300000 /dev/zero | tr '\\0' 'b'"]);
        big.max_output_bytes = 10_000_000;
        let out = run(&w, &big).await.unwrap();
        assert_eq!(out.stdout.len(), MAX_STDOUT_BYTES);
        assert!(out.stdout_truncated);
    }

    #[tokio::test]
    async fn a_timeout_kills_the_whole_process_group() {
        let w = ws();
        let pidfile = w.app.join("child.pid");
        let mut req = request(&w, &["sh", "-c", "sleep 60 & echo $! > child.pid; wait"]);
        req.timeout = Some(prost_types::Duration {
            seconds: 1,
            nanos: 0,
        });
        let t = Instant::now();
        let Some(out) = run(&w, &req).await else {
            return;
        };
        assert!(out.timed_out);
        assert_eq!(out.exit_code, 124);
        assert!(t.elapsed() < Duration::from_secs(10));
        let pid: i32 = std::fs::read_to_string(&pidfile)
            .unwrap()
            .trim()
            .parse()
            .unwrap();
        // The background `sleep` is gone (a zombie awaiting reaping counts as gone).
        let mut gone = false;
        for _ in 0..50 {
            gone = match std::fs::read_to_string(format!("/proc/{pid}/stat")) {
                Err(_) => true,
                Ok(s) => s
                    .rsplit(')')
                    .next()
                    .is_some_and(|r| r.trim_start().starts_with('Z')),
            };
            if gone {
                break;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        assert!(gone, "background child {pid} survived the group kill");
    }

    #[tokio::test]
    async fn a_background_child_cannot_hold_the_call_open() {
        let w = ws();
        let req = request(&w, &["sh", "-c", "sleep 60 & echo done"]);
        let t = Instant::now();
        let Some(out) = run(&w, &req).await else {
            return;
        };
        assert_eq!(out.exit_code, 0);
        assert_eq!(text(&out.stdout).trim(), "done");
        assert!(t.elapsed() < Duration::from_secs(5));
    }

    const OK_STATE: &str =
        r#"{"ok": true, "result": {"message": "hi"}, "state": {"items": [1, 2]}}"#;

    #[tokio::test]
    async fn state_is_written_to_the_snapshot_by_temp_file_and_rename() {
        let w = ws();
        let mut req = request(&w, &["sh", "-c", &format!("echo '{OK_STATE}'")]);
        req.snapshot_path = "data/snapshot.json".into();
        let Some(out) = run(&w, &req).await else {
            return;
        };
        assert!(out.snapshot_written, "{}", out.snapshot_error);
        let got: serde_json::Value =
            serde_json::from_slice(&std::fs::read(w.app.join("data/snapshot.json")).unwrap())
                .unwrap();
        assert_eq!(got, serde_json::json!({"items": [1, 2]}));
        // Only the snapshot is left: no temp file.
        let names: Vec<_> = std::fs::read_dir(w.app.join("data"))
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        assert_eq!(names, ["snapshot.json"]);
        // The handler's stdout is still returned whole.
        assert!(text(&out.stdout).contains("\"result\""));
    }

    #[tokio::test]
    async fn no_snapshot_unless_exit_0_ok_true_and_a_state_object() {
        let w = ws();
        let snap = w.app.join("snapshot.json");
        std::fs::write(&snap, "old").unwrap();
        for stdout in [
            r#"{"ok": false, "error": {"code": "x", "message": "m"}, "state": {"a": 1}}"#,
            r#"{"ok": true, "result": {}}"#,
            r#"{"ok": true, "state": [1]}"#,
            r#"{"ok": "true", "state": {"a": 1}}"#,
            "not json",
        ] {
            let mut req = request(&w, &["sh", "-c", &format!("echo '{stdout}'")]);
            req.snapshot_path = "snapshot.json".into();
            let Some(out) = run(&w, &req).await else {
                return;
            };
            assert!(!out.snapshot_written, "{stdout}");
            assert_eq!(std::fs::read_to_string(&snap).unwrap(), "old", "{stdout}");
        }
        // A good body with a non-zero exit writes nothing either.
        let mut req = request(&w, &["sh", "-c", &format!("echo '{OK_STATE}'; exit 1")]);
        req.snapshot_path = "snapshot.json".into();
        let out = run(&w, &req).await.unwrap();
        assert!(!out.snapshot_written);
        assert_eq!(std::fs::read_to_string(&snap).unwrap(), "old");
        // And no snapshot_path means none is written even for a good body.
        let out = run(
            &w,
            &request(&w, &["sh", "-c", &format!("echo '{OK_STATE}'")]),
        )
        .await
        .unwrap();
        assert!(!out.snapshot_written);
        assert_eq!(std::fs::read_to_string(&snap).unwrap(), "old");
    }

    #[tokio::test]
    async fn bad_snapshot_paths_and_cwds_are_refused_before_the_handler_runs() {
        let w = ws();
        let outside = tempfile::tempdir_in("/tmp").unwrap();
        std::os::unix::fs::symlink(outside.path(), w.root.join("link")).unwrap();
        for bad in ["../x", "a/../x", "/etc/passwd", "a/..", "..", "./", "a\0b"] {
            let mut req = request(&w, &["sh", "-c", "touch ran"]);
            req.snapshot_path = bad.into();
            let err = run_app_handler_in(&req, &w.root).await.unwrap_err();
            assert!(
                matches!(err, AppHandlerError::InvalidArgument(_)),
                "{bad:?}: {err}"
            );
        }
        assert!(!w.app.join("ran").exists());
        for cwd in [
            "relative/dir".to_string(),
            "/etc".to_string(),
            w.root.join("app/../../tmp").to_string_lossy().into_owned(),
            w.root.join("link").to_string_lossy().into_owned(), // symlink out of the workspace
            w.root.join("missing").to_string_lossy().into_owned(),
            String::new(),
        ] {
            let mut req = request(&w, &["sh", "-c", "touch ran"]);
            req.cwd = cwd.clone();
            let err = run_app_handler_in(&req, &w.root).await.unwrap_err();
            assert!(
                matches!(err, AppHandlerError::InvalidArgument(_)),
                "{cwd:?}: {err}"
            );
        }
        let mut req = request(&w, &[]);
        assert!(matches!(
            run_app_handler_in(&req, &w.root).await.unwrap_err(),
            AppHandlerError::InvalidArgument(_)
        ));
        req.argv = vec![String::new()];
        assert!(matches!(
            run_app_handler_in(&req, &w.root).await.unwrap_err(),
            AppHandlerError::InvalidArgument(_)
        ));
    }

    /// The write runs as the guest (root) after the handler ran: a symlink the handler left at
    /// the snapshot name or in its directory path is never followed.
    #[test]
    fn the_snapshot_write_never_follows_a_symlink() {
        let w = ws();
        let outside = tempfile::tempdir_in("/tmp").unwrap();
        let victim = outside.path().join("victim");
        std::fs::write(&victim, "keep").unwrap();
        let app = AppDir::open(w.app.to_str().unwrap(), &w.root).unwrap();

        // 1. The snapshot name is a symlink to a file outside: the entry is replaced, the
        //    target is untouched.
        std::os::unix::fs::symlink(&victim, w.app.join("snap.json")).unwrap();
        SnapshotTarget::parse("snap.json")
            .unwrap()
            .write(&app.fd, b"{}")
            .unwrap();
        assert_eq!(std::fs::read_to_string(&victim).unwrap(), "keep");
        assert!(!std::fs::symlink_metadata(w.app.join("snap.json"))
            .unwrap()
            .file_type()
            .is_symlink());
        assert_eq!(
            std::fs::read_to_string(w.app.join("snap.json")).unwrap(),
            "{}"
        );

        // 2. A directory in the path is a symlink to a directory outside: refused.
        std::os::unix::fs::symlink(outside.path(), w.app.join("data")).unwrap();
        assert!(SnapshotTarget::parse("data/snap.json")
            .unwrap()
            .write(&app.fd, b"{}")
            .is_err());
        assert!(!outside.path().join("snap.json").exists());

        // 3. A successful write leaves no temp file behind.
        let t = SnapshotTarget::parse("fresh.json").unwrap();
        t.write(&app.fd, b"{\"a\":1}").unwrap();
        let leftovers: Vec<_> = std::fs::read_dir(&w.app)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .filter(|n| n.contains(".tmp-"))
            .collect();
        assert!(leftovers.is_empty(), "{leftovers:?}");

        // 4. The app folder swapped out after the descriptor was taken: the write lands in
        //    the folder the call started in, not in the swapped-in symlink's target.
        let moved = w.root.join("moved");
        std::fs::rename(&w.app, &moved).unwrap();
        std::os::unix::fs::symlink(outside.path(), &w.app).unwrap();
        t.write(&app.fd, b"{\"b\":2}").unwrap();
        assert_eq!(
            std::fs::read_to_string(moved.join("fresh.json")).unwrap(),
            "{\"b\":2}"
        );
        assert!(!outside.path().join("fresh.json").exists());
        std::fs::remove_file(&w.app).unwrap();
    }

    #[test]
    fn the_snapshot_directory_is_created_under_the_app_folder_only() {
        let w = ws();
        let app = AppDir::open(w.app.to_str().unwrap(), &w.root).unwrap();
        SnapshotTarget::parse("./a/b/s.json")
            .unwrap()
            .write(&app.fd, b"{}")
            .unwrap();
        assert!(w.app.join("a/b/s.json").is_file());
    }

    /// A `RunAppHandler` envelope, or one of `method`, that is exactly `bytes` long.
    fn long_envelope(method: &str, bytes: usize) -> vam_spec::v1::VsockEnvelope {
        use prost::Message;
        let mut env = vam_spec::v1::VsockEnvelope {
            method: method.into(),
            correlation_id: 7,
            payload: vec![b'x'; bytes],
            error: None,
            trace_context: None,
        };
        let over = env.encoded_len() - bytes;
        env.payload.truncate(bytes - over);
        assert_eq!(env.encoded_len(), bytes);
        env
    }

    fn pieces(env: &vam_spec::v1::VsockEnvelope) -> Vec<vam_vsock::frame::Frame> {
        use prost::Message;
        vam_vsock::frame::split_payload(
            &env.encode_to_vec(),
            env.correlation_id,
            REQUEST_STREAM_FRAME,
        )
    }

    /// What the guest makes of `frames`, after which the connection closes.
    async fn read(
        frames: Vec<vam_vsock::frame::Frame>,
    ) -> Result<vam_spec::v1::VsockEnvelope, String> {
        let mut bytes = Vec::new();
        for frame in &frames[1..] {
            frame.write_to(&mut bytes).await.unwrap();
        }
        read_request(&mut bytes.as_slice(), frames[0].clone()).await
    }

    #[tokio::test]
    async fn a_request_in_one_frame_and_in_pieces_reads_the_same() {
        use prost::Message;
        let short = long_envelope("RunAppHandler", vam_vsock::frame::MAX_PAYLOAD_SIZE);
        let one = vam_vsock::frame::Frame {
            frame_type: vam_vsock::frame::FrameType::ControlGrpc,
            correlation_id: 7,
            payload: short.encode_to_vec().into(),
        };
        assert_eq!(read(vec![one]).await.unwrap(), short);

        let long = long_envelope("RunAppHandler", vam_vsock::frame::MAX_PAYLOAD_SIZE + 1);
        assert!(pieces(&long).len() > 1);
        assert_eq!(read(pieces(&long)).await.unwrap(), long);
    }

    #[tokio::test]
    async fn a_request_in_pieces_holds_2_mib_of_input_and_no_more_than_that() {
        const { assert!(MAX_REQUEST_ENVELOPE_BYTES > 2 * 1024 * 1024) };
        let most = long_envelope("RunAppHandler", MAX_REQUEST_ENVELOPE_BYTES);
        assert_eq!(read(pieces(&most)).await.unwrap(), most);
        let over = long_envelope("RunAppHandler", MAX_REQUEST_ENVELOPE_BYTES + 1);
        let error = read(pieces(&over)).await.unwrap_err();
        assert!(error.contains("exceeds maximum"), "{error}");
    }

    #[tokio::test]
    async fn a_request_that_breaks_off_or_changes_on_the_way_is_refused() {
        let long = long_envelope("RunAppHandler", 200_000);
        let mut cut = pieces(&long);
        cut.pop();
        assert!(read(cut).await.is_err());

        let mut lost = pieces(&long);
        lost.remove(1);
        assert!(read(lost).await.is_err());

        let mut mixed = pieces(&long);
        mixed[1].correlation_id = 8;
        assert!(read(mixed).await.is_err());

        let other = long_envelope("AskAppData", 200_000);
        let error = read(pieces(&other)).await.unwrap_err();
        assert!(error.contains("can't come in pieces"), "{error}");
    }
}
