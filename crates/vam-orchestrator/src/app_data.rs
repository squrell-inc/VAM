//! App data folders (AD-5c.4): the `dataFolder` rule and the session-start read.
//!
//! An app's `page.json` may name a `dataFolder`, a folder under its app folder that a stopped
//! session keeps even when the rest of the turn rolls back. The value is written by the guest, so
//! it is checked twice: by [`validate_data_folder`] (the same rule lane 4's manifest check calls)
//! and again here against HEAD's own manifest (no link on the path, nothing outside the app
//! folder). The set is read once, at session start, and written to `app-data.json`; nothing later
//! reads HEAD for it again (DF-R5).
//!
//! The same module holds the data checkpoint (AD-5c.5): the per-session gate, the limits, the
//! per-call outcome and the handler of `CommitTurn` with `app_data`.

use std::collections::{BTreeSet, HashMap, HashSet};
use std::sync::{Arc, Mutex, RwLock};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use vam_spec::v1::CommitTurnResponse;
use vam_storage::app_data_state::{write_app_data_state, AppDataCheckpoint, AppDataState};
use vam_storage::{
    DataCheckpointError, DataLimits, Drive9Error, ManifestFile, MerkleManifest, WorkspaceManager,
};

use crate::events::{
    TYPE_WORKSPACE_APP_DATA_CHECKPOINT_FAILED, TYPE_WORKSPACE_APP_DATA_DIR_REFUSED,
};
use crate::turn_commit::{refusal, DataCheckpointRequest, TurnCommitError, TurnCommitter};
use crate::workflow::SqliteWorkflowStore;

/// The longest `page.json` read from HEAD (1 MiB).
pub const MAX_PAGE_JSON_BYTES: u64 = 1 << 20;
/// Most workspace names in a `dataFolder`.
const MAX_SEGMENTS: usize = 4;
/// Longest value echoed into an event, in characters.
const MAX_ECHO_CHARS: usize = 200;
/// Mode bits of a file type, and the symlink type, in a manifest's `mode_permissions`.
const S_IFMT: u32 = 0o170000;
const S_IFLNK: u32 = 0o120000;

/// Why a `dataFolder` value or path was refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Refusal {
    /// Fails the rule (empty, too long, a bad name, `.vam`).
    Invalid,
    /// Leaves the app folder (`..` or a leading `/`).
    OutsideAppFolder,
    /// The folder or a parent is a link in HEAD.
    Link,
}

impl Refusal {
    pub fn as_str(self) -> &'static str {
        match self {
            Refusal::Invalid => "invalid",
            Refusal::OutsideAppFolder => "outside_app_folder",
            Refusal::Link => "link",
        }
    }
}

/// A folder name: ASCII letters, digits, `-`, `_`, `.`; not `.`, `..` or `.vam`.
fn valid_name(name: &str) -> bool {
    !name.is_empty()
        && name != "."
        && name != ".."
        && !name.eq_ignore_ascii_case(".vam")
        && name.len() <= 255
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
}

/// DF-R1 rule part and DF-R28: a relative folder path of 1 to 4 valid workspace names, no `..`,
/// no leading `/`, no `.vam`. One trailing slash is dropped, so `data/` and `data` are the same
/// folder. Returns the normalised value.
pub fn validate_data_folder(value: &str) -> Result<String, Refusal> {
    if value.starts_with('/') {
        return Err(Refusal::OutsideAppFolder);
    }
    let trimmed = value.strip_suffix('/').unwrap_or(value);
    if trimmed.split('/').any(|s| s == "..") {
        return Err(Refusal::OutsideAppFolder);
    }
    let segments: Vec<&str> = trimmed.split('/').collect();
    if segments.len() > MAX_SEGMENTS || !segments.iter().all(|s| valid_name(s)) {
        return Err(Refusal::Invalid);
    }
    Ok(trimmed.to_string())
}

/// A `dataFolder` left out of the session's data folders.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Refused {
    /// The app folder, relative to `workspace/` (empty for `workspace/page.json`).
    pub app: String,
    /// The value as written (cut for the event).
    pub data_folder: String,
    pub reason: Refusal,
}

/// What the session-start read found.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct StartRead {
    /// Manifest paths (`workspace/<app>/<folder>`), sorted, no duplicates.
    pub dirs: Vec<String>,
    pub refused: Vec<Refused>,
}

fn is_link(file: &ManifestFile) -> bool {
    file.mode_permissions & S_IFMT == S_IFLNK
}

/// The data folders HEAD's `page.json` files name. Every `page.json` under `workspace/` with a
/// string `dataFolder` counts, published or not (tracker open question 3). `read` returns a
/// file's bytes; it is called only for a regular file of at most [`MAX_PAGE_JSON_BYTES`].
pub fn head_data_dirs(
    manifest: &MerkleManifest,
    mut read: impl FnMut(&ManifestFile) -> Result<Vec<u8>, Drive9Error>,
) -> Result<StartRead, Drive9Error> {
    let links: HashSet<&str> = manifest
        .files
        .iter()
        .filter(|f| is_link(f))
        .map(|f| f.path.as_str())
        .collect();
    let mut dirs = BTreeSet::new();
    let mut refused = Vec::new();
    for file in &manifest.files {
        let Some(app) = page_json_app(&file.path) else {
            continue;
        };
        if is_link(file) || file.size_bytes > MAX_PAGE_JSON_BYTES {
            continue;
        }
        // An unreadable page.json names no data folder: that folder then follows
        // the normal rollback, which is today's behaviour, rather than failing the start.
        let Ok(data) = read(file) else {
            tracing::warn!(path = %file.path, "page.json unreadable at session start; no data folder taken from it");
            continue;
        };
        if data.len() as u64 > MAX_PAGE_JSON_BYTES {
            continue;
        }
        let Ok(page) = serde_json::from_slice::<serde_json::Value>(&data) else {
            continue;
        };
        let Some(value) = page.get("dataFolder").and_then(|v| v.as_str()) else {
            continue;
        };
        let mut refuse = |reason| {
            refused.push(Refused {
                app: app.to_string(),
                data_folder: value.chars().take(MAX_ECHO_CHARS).collect(),
                reason,
            });
        };
        let folder = match validate_data_folder(value) {
            Ok(f) => f,
            Err(reason) => {
                refuse(reason);
                continue;
            }
        };
        let base = if app.is_empty() {
            "workspace".to_string()
        } else {
            format!("workspace/{app}")
        };
        let path = format!("{base}/{folder}");
        if vam_storage::validate_manifest_path(&path).is_err() {
            refuse(Refusal::Invalid);
            continue;
        }
        // The folder itself or any parent, down from `workspace/`, is a link in HEAD.
        let through_link = path
            .match_indices('/')
            .map(|(i, _)| &path[..i])
            .chain(std::iter::once(path.as_str()))
            .any(|prefix| links.contains(prefix));
        if through_link {
            refuse(Refusal::Link);
            continue;
        }
        dirs.insert(path);
    }
    Ok(StartRead {
        dirs: dirs.into_iter().collect(),
        refused,
    })
}

/// The app folder of a `workspace/**/page.json` manifest path.
fn page_json_app(path: &str) -> Option<&str> {
    let rest = path.strip_prefix("workspace/")?;
    if rest == "page.json" {
        return Some("");
    }
    rest.strip_suffix("/page.json")
}

/// Reads a file's chunks, never more than [`MAX_PAGE_JSON_BYTES`].
fn read_capped(wm: &WorkspaceManager, file: &ManifestFile) -> Result<Vec<u8>, Drive9Error> {
    let mut data = Vec::new();
    for chunk in &file.chunks {
        data.extend_from_slice(&wm.chunk_store().get_chunk(chunk)?);
        if data.len() as u64 > MAX_PAGE_JSON_BYTES {
            break;
        }
    }
    Ok(data)
}

/// Session start (DF-R3, DF-R29): reads HEAD's data folders, writes
/// `{dirs, checkpoint: null}` to the session's `app-data.json`, and returns what was refused.
/// Call it once, after `materialize` (which holds the workspace lease). A later change to HEAD or
/// to a `page.json` in the session changes nothing until the next session (DF-R5).
pub fn start_app_data(
    wm: &WorkspaceManager,
    workspace_id: &str,
    session_id: &str,
) -> Result<Vec<Refused>, Drive9Error> {
    let read = match wm.head_manifest(workspace_id)? {
        Some(manifest) => head_data_dirs(&manifest, |f| read_capped(wm, f))?,
        None => StartRead::default(),
    };
    write_app_data_state(
        wm.layout(),
        session_id,
        &AppDataState {
            dirs: read.dirs,
            checkpoint: None,
        },
    )?;
    Ok(read.refused)
}

/// Payload of `vam.v1.workspace.app_data_dir_refused`.
pub fn refused_payload(refused: &Refused) -> serde_json::Value {
    serde_json::json!({
        "app": refused.app,
        "dataFolder": refused.data_folder,
        "reason": refused.reason.as_str(),
    })
}

/// Writes one refused event per entry on the session's run. A session with no run (an app
/// session) has nowhere to put them and writes none.
pub fn emit_refused(store: &SqliteWorkflowStore, session_id: &str, refused: &[Refused]) {
    if refused.is_empty() {
        return;
    }
    let Ok(Some(run_id)) = store.find_run_id_for_session(session_id) else {
        return;
    };
    for r in refused {
        if let Err(e) = store.append_outbox_event(
            &run_id,
            TYPE_WORKSPACE_APP_DATA_DIR_REFUSED,
            &refused_payload(r).to_string(),
        ) {
            tracing::error!("failed to emit {TYPE_WORKSPACE_APP_DATA_DIR_REFUSED}: {e}");
        }
    }
}

// ---------------------------------------------------------------------------------------------
// Data checkpoint (AD-5c.5): the gate, the limits, the per-call outcome, and the commit handler.
// ---------------------------------------------------------------------------------------------

/// A data checkpoint's read may take this long; past it vamd answers and the guest thaws
/// (DF-R12).
pub const CHECKPOINT_TIMEOUT: Duration = Duration::from_secs(5);

/// `VAMD_APP_DATA_MAX_BYTES`: default 256 MiB.
pub const DEFAULT_MAX_BYTES: u64 = 268_435_456;
/// `VAMD_APP_DATA_MAX_ENTRIES`: default 10,000.
pub const DEFAULT_MAX_ENTRIES: u64 = 10_000;

static LIMITS: RwLock<DataLimits> = RwLock::new(DataLimits {
    max_bytes: DEFAULT_MAX_BYTES,
    max_entries: DEFAULT_MAX_ENTRIES,
});

/// Installs the node's limits (read from `VAMD_APP_DATA_MAX_*` by `DaemonConfig`) for the
/// checkpoints taken after this call.
pub fn install_limits(limits: DataLimits) {
    *LIMITS.write().unwrap_or_else(|p| p.into_inner()) = limits;
}

/// The limits a checkpoint read is held to.
pub fn limits() -> DataLimits {
    *LIMITS.read().unwrap_or_else(|p| p.into_inner())
}

/// Why a checkpoint is not durable.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NotDurable {
    /// The session has no data folders (DF-R14): nothing was read.
    NoDataFolders,
    OverBytes,
    OverEntries,
    /// The read passed [`CHECKPOINT_TIMEOUT`].
    Timeout,
    ReadFailed,
    /// The node cannot take data checkpoints (no committer).
    Unavailable,
}

impl NotDurable {
    pub fn as_str(self) -> &'static str {
        match self {
            NotDurable::NoDataFolders => "no_data_folders",
            NotDurable::OverBytes => "over_bytes",
            NotDurable::OverEntries => "over_entries",
            NotDurable::Timeout => "timeout",
            NotDurable::ReadFailed => "read_failed",
            NotDurable::Unavailable => "unavailable",
        }
    }
}

/// How the newest data checkpoint call of a session ended, from vamd's own record: never from
/// what the guest says. Lane 4's reply takes `durable` from here.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CheckpointOutcome {
    /// The pointer moved to this manifest.
    Durable {
        manifest_hash: String,
    },
    NotDurable(NotDurable),
}

impl CheckpointOutcome {
    pub fn durable(&self) -> bool {
        matches!(self, CheckpointOutcome::Durable { .. })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Phase {
    /// No read is the current one.
    Idle,
    /// The read of the call with this generation is running; it may still be abandoned.
    Reading(u64),
    /// That call has claimed the right to move the pointer; it can no longer be abandoned.
    Writing(u64),
}

#[derive(Debug)]
struct SessionGate {
    /// A handler ran since the last checkpoint began (DF-R10).
    handler_ran: bool,
    /// Counts the checkpoint calls of the session; a call may move the pointer only while its
    /// own generation is the current one and the call has not been abandoned.
    generation: u64,
    phase: Phase,
    outcome: Option<CheckpointOutcome>,
    /// Reads that finished after their call had been abandoned (their result was dropped).
    late_reads: u64,
    /// The session's end has taken the pointer as it is (AD-5c.7): no call may begin or move it
    /// any more.
    sealed: bool,
}

impl Default for SessionGate {
    fn default() -> Self {
        Self {
            handler_ran: false,
            generation: 0,
            phase: Phase::Idle,
            outcome: None,
            late_reads: 0,
            sealed: false,
        }
    }
}

/// A started checkpoint call: the right to move the pointer, checked by generation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Ticket {
    generation: u64,
}

/// Per-session state of data checkpoints, kept in memory (a restart has no live guest to ask).
#[derive(Debug, Default)]
pub struct AppDataGate {
    sessions: Mutex<HashMap<String, SessionGate>>,
}

impl AppDataGate {
    fn with<R>(&self, session_id: &str, f: impl FnOnce(&mut SessionGate) -> R) -> R {
        let mut sessions = self.sessions.lock().unwrap_or_else(|p| p.into_inner());
        f(sessions.entry(session_id.to_string()).or_default())
    }

    /// An app handler ran in this session: the next `app_data` commit is allowed (DF-R10).
    /// Lane 4's call path calls this when the handler has run. It also drops the previous call's
    /// outcome, so the outcome read after the checkpoint is this call's.
    pub fn mark_handler_ran(&self, session_id: &str) {
        self.with(session_id, |g| {
            g.handler_ran = true;
            g.outcome = None;
        });
    }

    /// Whether a handler ran since the last checkpoint began.
    pub fn handler_ran(&self, session_id: &str) -> bool {
        self.with(session_id, |g| g.handler_ran)
    }

    /// Starts a checkpoint call: takes the mark (so the same handler run is checkpointed once)
    /// and makes this call the session's current one. `None` when no handler ran since the last
    /// checkpoint.
    pub fn begin(&self, session_id: &str) -> Option<Ticket> {
        self.with(session_id, |g| {
            if !g.handler_ran || g.sealed {
                return None;
            }
            g.handler_ran = false;
            g.generation += 1;
            g.phase = Phase::Reading(g.generation);
            Some(Ticket {
                generation: g.generation,
            })
        })
    }

    /// The read is done and the call wants to move the pointer. `false` when the call was
    /// abandoned (or superseded) meanwhile: its result is dropped and the pointer stays.
    pub fn claim_write(&self, session_id: &str, ticket: Ticket) -> bool {
        self.with(session_id, |g| {
            if !g.sealed && g.phase == Phase::Reading(ticket.generation) {
                g.phase = Phase::Writing(ticket.generation);
                true
            } else {
                g.late_reads += 1;
                false
            }
        })
    }

    /// The call timed out. `true`: its read can no longer move the pointer. `false`: it has
    /// already claimed the write, so the caller must wait for it to end.
    pub fn abandon(&self, session_id: &str, ticket: Ticket) -> bool {
        self.with(session_id, |g| {
            if g.phase == Phase::Reading(ticket.generation) {
                g.phase = Phase::Idle;
                true
            } else {
                false
            }
        })
    }

    /// The pointer write of this call is over (stored or failed): the end may now read the
    /// pointer. Called by the blocking read itself, so it holds even when the handler future
    /// that waits for it has been dropped.
    pub fn write_done(&self, session_id: &str, ticket: Ticket) {
        self.with(session_id, |g| {
            if g.phase == Phase::Writing(ticket.generation) {
                g.phase = Phase::Idle;
            }
        });
    }

    /// The handler future of this call was dropped (the guest's connection went away, the
    /// session ended) before the call was over: abandon its read, so a read still running on
    /// its blocking thread can never move the pointer. A call that has claimed the write is left
    /// to finish it ([`write_done`](Self::write_done)).
    fn abandon_dropped(&self, session_id: &str, ticket: Ticket) {
        self.with(session_id, |g| {
            if g.phase == Phase::Reading(ticket.generation) {
                g.phase = Phase::Idle;
                g.outcome = Some(CheckpointOutcome::NotDurable(NotDurable::ReadFailed));
            }
        });
    }

    /// The session's end takes the pointer (AD-5c.7): an in-flight read is abandoned (its late
    /// result is dropped, the pointer stays as it is), a pointer write that has already begun is
    /// waited for (it is short, bounded by `wait`), and no further call may begin or move the
    /// pointer. After this returns, `app-data.json` can be read once and trusted. Blocking.
    /// Returns whether a read was abandoned.
    pub fn seal(&self, session_id: &str, wait: Duration) -> bool {
        let abandoned = self.with(session_id, |g| {
            g.sealed = true;
            if matches!(g.phase, Phase::Reading(_)) {
                g.phase = Phase::Idle;
                true
            } else {
                false
            }
        });
        let started = std::time::Instant::now();
        while self.with(session_id, |g| matches!(g.phase, Phase::Writing(_))) {
            if started.elapsed() >= wait {
                tracing::warn!(
                    session = session_id,
                    "a data checkpoint pointer write was still running at the end"
                );
                break;
            }
            std::thread::sleep(Duration::from_millis(2));
        }
        abandoned
    }

    /// The call is over (its answer is decided).
    pub fn finish(&self, session_id: &str, ticket: Ticket, outcome: CheckpointOutcome) {
        self.with(session_id, |g| {
            if matches!(g.phase, Phase::Reading(n) | Phase::Writing(n) if n == ticket.generation) {
                g.phase = Phase::Idle;
            }
            g.outcome = Some(outcome);
        });
    }

    /// The newest call's outcome, if a call ended since the last `mark_handler_ran`.
    pub fn outcome(&self, session_id: &str) -> Option<CheckpointOutcome> {
        self.with(session_id, |g| g.outcome.clone())
    }

    /// Reads that ended after their call was abandoned.
    pub fn late_reads(&self, session_id: &str) -> u64 {
        self.with(session_id, |g| g.late_reads)
    }

    /// Drops a finished session's state.
    pub fn forget(&self, session_id: &str) {
        self.sessions
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .remove(session_id);
    }
}

/// Abandons the call's read when the handler future is dropped before the call is over. After
/// `finish` (or `claim_write`) it finds nothing to abandon and does nothing.
struct CallGuard<'a> {
    gate: &'a AppDataGate,
    session_id: &'a str,
    ticket: Ticket,
}

impl Drop for CallGuard<'_> {
    fn drop(&mut self) {
        self.gate.abandon_dropped(self.session_id, self.ticket);
    }
}

/// Writes `vam.v1.workspace.app_data_checkpoint_failed` on `run_id`.
pub fn emit_checkpoint_failed(
    store: &SqliteWorkflowStore,
    run_id: &str,
    reason: NotDurable,
    dirs: &[String],
) {
    if let Err(e) = store.append_outbox_event(
        run_id,
        TYPE_WORKSPACE_APP_DATA_CHECKPOINT_FAILED,
        &checkpoint_failed_payload(reason, dirs).to_string(),
    ) {
        tracing::error!("failed to emit {TYPE_WORKSPACE_APP_DATA_CHECKPOINT_FAILED}: {e}");
    }
}

/// Payload of `vam.v1.workspace.app_data_checkpoint_failed`.
pub fn checkpoint_failed_payload(reason: NotDurable, dirs: &[String]) -> serde_json::Value {
    serde_json::json!({"reason": reason.as_str(), "dirs": dirs})
}

/// Payload of `app_data_checkpoint_failed` at the end of a session (DF-R19): the stop-time
/// compose could not read the folder's checkpoint and used the base's copy.
pub fn end_failed_payload(dirs: &[String]) -> serde_json::Value {
    serde_json::json!({
        "reason": NotDurable::ReadFailed.as_str(),
        "dirs": dirs,
        "phase": "end",
    })
}

/// Payload of `vam.v1.workspace.app_data_kept` (DF-R31): a `Stopped` end kept this data folder
/// from its checkpoint.
pub fn kept_payload(dir: &str, checkpoint_at_ms: u64) -> serde_json::Value {
    serde_json::json!({"dir": dir, "checkpointAt": checkpoint_at_ms})
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

/// How a blocking checkpoint attempt ended.
enum Attempt {
    Stored { manifest_hash: String },
    Failed(NotDurable),
}

/// `CommitTurn` with `app_data` (DF-R8, DF-R10, DF-R12, DF-R14): the answer to the guest, which
/// is frozen until it arrives. Writes no turn commit row and ignores `round`. The lease is
/// already bound: to `run_id` for a run's session, to no run for an app session (`None`), whose
/// failures write no event (an event belongs to a run; the call path writes it, see
/// `app_call::after_successful_call`).
///
/// * No handler ran since the last checkpoint: refused with code 9.
/// * No data folders: nothing is read; refused with code 9 `no_data_folders` and recorded as
///   not durable. No event (the guest cannot know, tracker open question 5).
/// * The read (dirs from `app-data.json`, never HEAD) runs on a blocking thread under
///   [`CHECKPOINT_TIMEOUT`]. Past a limit, a timeout or a read error, vamd answers at once,
///   keeps the pointer and writes `app_data_checkpoint_failed`.
/// * A read abandoned at the timeout never moves the pointer: it must claim the write from the
///   gate (by generation) first, and a timed-out call has given that up.
/// * Success: the pointer moves (under the session lock), then the manifest hash is answered.
pub(crate) async fn handle_app_data_commit(
    store: &Arc<SqliteWorkflowStore>,
    committer: &Arc<dyn TurnCommitter>,
    session_id: &str,
    run_id: Option<&str>,
) -> CommitTurnResponse {
    if store.session_ends.stop_requested(session_id) {
        return refusal(9, "the task is being stopped");
    }
    let gate = &store.app_data;
    let Some(ticket) = gate.begin(session_id) else {
        return refusal(9, "no app handler has run since the last data checkpoint");
    };
    // From here the call has a ticket; every way out records an outcome.
    let end = |outcome: CheckpointOutcome| gate.finish(session_id, ticket, outcome);
    // If this future is dropped from here on (the connection went away, the session ended), the
    // read that may still be running on its blocking thread must not move the pointer.
    let _abandon_on_drop = CallGuard {
        gate,
        session_id,
        ticket,
    };

    let dirs = match committer.app_data_dirs(session_id) {
        Ok(dirs) => dirs,
        Err(TurnCommitError::Unavailable(message)) => {
            end(CheckpointOutcome::NotDurable(NotDurable::Unavailable));
            return refusal(12, message);
        }
        Err(err) => {
            tracing::error!("app-data.json of session {session_id} unreadable: {err}");
            end(CheckpointOutcome::NotDurable(NotDurable::ReadFailed));
            return refusal(13, "app_data_checkpoint_failed: read_failed");
        }
    };
    if dirs.is_empty() {
        end(CheckpointOutcome::NotDurable(NotDurable::NoDataFolders));
        return refusal(9, NotDurable::NoDataFolders.as_str());
    }
    let workspace_id = match store.session_workspace_id(session_id) {
        Ok(workspace_id) => workspace_id,
        Err(err) => {
            tracing::error!("data checkpoint of session {session_id}: {err}");
            end(CheckpointOutcome::NotDurable(NotDurable::ReadFailed));
            return refusal(13, "app_data_checkpoint_failed: read_failed");
        }
    };
    // The newest turn commit round of the run, any state: a commit still waiting for its
    // boundary was snapshotted before this checkpoint (frozen sections never overlap), so a
    // checkpoint at its round is newer than it (DF-R9).
    let turn_round = run_id.map_or(0, |run| store.max_turn_commit_round(run).unwrap_or(0));
    let request = DataCheckpointRequest {
        workspace_id: workspace_id.clone(),
        session_id: session_id.to_string(),
        dirs: dirs.clone(),
        limits: limits(),
    };

    let mut work = {
        let committer = committer.clone();
        let store = store.clone();
        let session = session_id.to_string();
        tokio::task::spawn_blocking(move || -> Attempt {
            let stored = match committer.checkpoint_data(&request) {
                Ok(stored) => stored,
                Err(DataCheckpointError::OverBytes { .. }) => {
                    return Attempt::Failed(NotDurable::OverBytes)
                }
                Err(DataCheckpointError::OverEntries { .. }) => {
                    return Attempt::Failed(NotDurable::OverEntries)
                }
                Err(DataCheckpointError::ReadFailed(err)) => {
                    tracing::error!("data checkpoint of session {session} failed: {err}");
                    return Attempt::Failed(NotDurable::ReadFailed);
                }
            };
            // The chunks and the manifest are stored. Only a call that was not abandoned may
            // now move the pointer.
            if !store.app_data.claim_write(&session, ticket) {
                tracing::warn!(
                    "data checkpoint of session {session} finished after its call timed out; \
                     the pointer stays"
                );
                return Attempt::Failed(NotDurable::Timeout);
            }
            let checkpoint = AppDataCheckpoint {
                manifest_hash: stored.manifest_hash.clone(),
                taken_at_ms: now_ms(),
                turn_round,
            };
            let recorded =
                committer.record_data_checkpoint(&request.workspace_id, &session, checkpoint);
            // The end waits for a write that has begun; say it is over even if nobody awaits us.
            store.app_data.write_done(&session, ticket);
            match recorded {
                Ok(()) => Attempt::Stored {
                    manifest_hash: stored.manifest_hash,
                },
                Err(err) => {
                    tracing::error!("data checkpoint pointer of session {session}: {err}");
                    Attempt::Failed(NotDurable::ReadFailed)
                }
            }
        })
    };
    let attempt = match tokio::time::timeout(CHECKPOINT_TIMEOUT, &mut work).await {
        Ok(joined) => joined,
        // The read is still running. If it has not claimed the pointer write it never will;
        // if it has, that write is quick and its result is the answer.
        Err(_elapsed) if gate.abandon(session_id, ticket) => {
            Ok(Attempt::Failed(NotDurable::Timeout))
        }
        Err(_elapsed) => work.await,
    };
    let attempt = attempt.unwrap_or_else(|join| {
        tracing::error!("data checkpoint task of session {session_id}: {join}");
        Attempt::Failed(NotDurable::ReadFailed)
    });
    match attempt {
        Attempt::Stored { manifest_hash } => {
            end(CheckpointOutcome::Durable {
                manifest_hash: manifest_hash.clone(),
            });
            CommitTurnResponse {
                accepted: true,
                error: None,
                state: vam_spec::v1::TurnCommitState::Complete as i32,
                manifest_hash,
            }
        }
        Attempt::Failed(reason) => {
            end(CheckpointOutcome::NotDurable(reason));
            if let Some(run_id) = run_id {
                emit_checkpoint_failed(store, run_id, reason, &dirs);
            }
            let (code, message) = match reason {
                NotDurable::OverBytes | NotDurable::OverEntries => (8, reason.as_str()),
                NotDurable::Timeout => (4, reason.as_str()),
                _ => (13, "read_failed"),
            };
            refusal(code, format!("app_data_checkpoint_failed: {message}"))
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use vam_storage::app_data_state::read_app_data_state;
    use vam_storage::{
        CacheManager, ChunkStore, Drive9Config, E2fsImageIo, ManifestManager, StorageProfile,
    };

    use super::*;

    const WS: &str = "ws-a";
    const SESSION: &str = "sess-ad";
    const RUN: &str = "urn:vam:run:local.vam.dev/acme/run-app-data";

    fn page(folder: &str) -> Vec<u8> {
        serde_json::json!({"v": 1, "format": "blocks/1", "dataFolder": folder})
            .to_string()
            .into_bytes()
    }

    struct Rig {
        _dir: tempfile::TempDir,
        wm: Arc<WorkspaceManager>,
        manifests: ManifestManager,
        chunks: ChunkStore,
    }

    fn rig() -> Rig {
        let dir = tempfile::tempdir().expect("dir");
        let layout = Drive9Config::new(dir.path()).layout();
        let chunks = ChunkStore::new(layout.clone());
        let layout2 = layout.clone();
        let manifests = ManifestManager::new(layout.clone(), chunks.clone());
        let cache = CacheManager::new(layout.clone(), chunks.clone(), 1 << 24).expect("cache");
        let wm = Arc::new(WorkspaceManager::new(
            layout,
            chunks.clone(),
            ManifestManager::new(layout2, chunks.clone()),
            cache,
            Box::new(E2fsImageIo::new()),
        ));
        Rig {
            _dir: dir,
            wm,
            manifests,
            chunks,
        }
    }

    impl Rig {
        /// Commits a HEAD of `(path, mode, bytes)` files.
        fn head(&self, files: &[(&str, u32, Vec<u8>)]) {
            let mut manifest = MerkleManifest::new(WS.to_string(), None);
            for (path, mode, bytes) in files {
                let chunks = vam_storage::chunk_bytes(bytes)
                    .iter()
                    .map(|c| self.chunks.put_chunk(c).expect("chunk"))
                    .collect();
                manifest.files.push(ManifestFile {
                    path: path.to_string(),
                    size_bytes: bytes.len() as u64,
                    mode_permissions: *mode,
                    chunks,
                });
            }
            manifest.files.sort_by(|a, b| a.path.cmp(&b.path));
            let hash = self.manifests.commit_manifest(&manifest).expect("commit");
            self.manifests.write_head(WS, &hash).expect("head");
        }

        fn start(&self) -> Vec<Refused> {
            start_app_data(&self.wm, WS, SESSION).expect("start")
        }

        fn dirs(&self) -> Vec<String> {
            read_app_data_state(self.wm.layout(), SESSION)
                .expect("state")
                .dirs
        }
    }

    const FILE: u32 = 0o100644;

    #[test]
    fn app_data_rule_accepts_one_to_four_valid_names() {
        for ok in [
            "data",
            "data/",
            "a/b/c/d",
            "a/b/c/d/",
            "my-data_1.x",
            ".cache",
        ] {
            assert!(validate_data_folder(ok).is_ok(), "{ok}");
        }
        for bad in [
            "",
            "a//b",
            "data//",
            "a/b/c/d/e",
            ".",
            "./data",
            ".vam",
            "data/.vam/x",
            ".VAM",
            "a b",
            "a\\b",
            "a\0b",
            "dä",
            "data/\n",
        ] {
            assert_eq!(validate_data_folder(bad), Err(Refusal::Invalid), "{bad:?}");
        }
    }

    #[test]
    fn app_data_rule_calls_dot_dot_and_a_leading_slash_outside() {
        for bad in [
            "..",
            "../shared",
            "data/../../x",
            "a/..",
            "/etc",
            "/data",
            "../",
        ] {
            assert_eq!(
                validate_data_folder(bad),
                Err(Refusal::OutsideAppFolder),
                "{bad:?}"
            );
        }
    }

    #[test]
    fn app_data_normalising_drops_one_trailing_slash() {
        assert_eq!(validate_data_folder("data/").as_deref(), Ok("data"));
        assert_eq!(validate_data_folder("data").as_deref(), Ok("data"));
        assert_eq!(validate_data_folder("a/b/").as_deref(), Ok("a/b"));
    }

    #[test]
    fn app_data_dirs_come_from_every_page_json_normalised_and_sorted() {
        let r = rig();
        r.head(&[
            ("workspace/notes/page.json", FILE, page("data/")),
            ("workspace/apps/todo/page.json", FILE, page("store/db")),
            ("workspace/other/page.json", FILE, page("data")),
            ("workspace/dup/page.json", FILE, page("data/")),
            ("workspace/nodata/page.json", FILE, b"{\"v\":1}".to_vec()),
            (
                "workspace/notstring/page.json",
                FILE,
                b"{\"dataFolder\":3}".to_vec(),
            ),
            ("workspace/broken/page.json", FILE, b"{nope".to_vec()),
            ("workspace/notes/readme.md", FILE, page("x")),
            ("notes/page.json", FILE, page("outside-workspace")),
            ("workspace/page.json", FILE, page("root-data")),
        ]);
        assert!(r.start().is_empty());
        assert_eq!(
            r.dirs(),
            [
                "workspace/apps/todo/store/db",
                "workspace/dup/data",
                "workspace/notes/data",
                "workspace/other/data",
                "workspace/root-data",
            ]
        );
        assert_eq!(
            read_app_data_state(r.wm.layout(), SESSION)
                .unwrap()
                .checkpoint,
            None
        );
    }

    #[test]
    fn app_data_outside_the_app_folder_is_refused_and_left_out() {
        let r = rig();
        r.head(&[
            ("workspace/notes/page.json", FILE, page("../shared")),
            ("workspace/ok/page.json", FILE, page("data")),
            ("workspace/abs/page.json", FILE, page("/etc")),
            ("workspace/deep/page.json", FILE, page("a/b/c/d/e")),
        ]);
        let refused = r.start();
        assert_eq!(r.dirs(), ["workspace/ok/data"]);
        let got: Vec<_> = refused
            .iter()
            .map(|x| (x.app.as_str(), x.data_folder.as_str(), x.reason))
            .collect();
        // Manifest order is by path: abs, deep, notes.
        assert_eq!(
            got,
            [
                ("abs", "/etc", Refusal::OutsideAppFolder),
                ("deep", "a/b/c/d/e", Refusal::Invalid),
                ("notes", "../shared", Refusal::OutsideAppFolder),
            ]
        );
    }

    #[test]
    fn app_data_a_link_on_the_folder_or_a_parent_is_refused() {
        let r = rig();
        r.head(&[
            ("workspace/a/page.json", FILE, page("data")),
            ("workspace/a/data", 0o120777, b"/etc".to_vec()),
            ("workspace/b/page.json", FILE, page("x/y/data")),
            ("workspace/b/x", 0o120777, b"../../..".to_vec()),
            ("workspace/c/page.json", FILE, page("data")),
            ("workspace/c/data/f.txt", FILE, b"ok".to_vec()),
            // A link is never read as a page.
            ("workspace/d/page.json", 0o120777, page("data")),
        ]);
        let refused = r.start();
        assert_eq!(r.dirs(), ["workspace/c/data"]);
        assert_eq!(
            refused
                .iter()
                .map(|x| (x.app.as_str(), x.reason))
                .collect::<Vec<_>>(),
            [("a", Refusal::Link), ("b", Refusal::Link)]
        );
    }

    #[test]
    fn app_data_a_link_at_the_app_folder_is_refused() {
        let r = rig();
        r.head(&[
            ("workspace/app/page.json", FILE, page("data")),
            ("workspace/app", 0o120777, b"/".to_vec()),
        ]);
        let refused = r.start();
        assert!(r.dirs().is_empty());
        assert_eq!(refused[0].reason, Refusal::Link);
    }

    #[test]
    fn app_data_a_page_json_over_one_mib_is_not_read() {
        let r = rig();
        let mut big = page("data");
        big.extend(std::iter::repeat_n(
            b' ',
            (MAX_PAGE_JSON_BYTES as usize) + 1,
        ));
        r.head(&[("workspace/big/page.json", FILE, big)]);
        let mut manifest_read = 0;
        let m =
            r.wm.head_manifest(WS)
                .unwrap()
                .expect("head manifest present");
        let read = head_data_dirs(&m, |_| {
            manifest_read += 1;
            Ok(Vec::new())
        })
        .unwrap();
        assert_eq!(manifest_read, 0);
        assert!(read.dirs.is_empty() && read.refused.is_empty());
        assert!(r.start().is_empty());
        assert!(r.dirs().is_empty());
    }

    #[test]
    fn app_data_json_is_written_at_start_even_with_no_data_folders() {
        let r = rig();
        // No HEAD at all.
        assert!(r.start().is_empty());
        let path = vam_storage::app_data_state::app_data_path(r.wm.layout(), SESSION);
        assert_eq!(
            serde_json::from_slice::<serde_json::Value>(&std::fs::read(path).unwrap()).unwrap(),
            serde_json::json!({"dirs": [], "checkpoint": null})
        );
    }

    #[test]
    fn app_data_set_is_fixed_after_start_until_the_next_session() {
        let r = rig();
        r.head(&[("workspace/notes/page.json", FILE, page("data"))]);
        r.start();
        assert_eq!(r.dirs(), ["workspace/notes/data"]);
        // The page is edited and committed during the session: the file is not touched.
        r.head(&[("workspace/notes/page.json", FILE, page("other"))]);
        assert_eq!(r.dirs(), ["workspace/notes/data"]);
        // The next session reads HEAD again.
        start_app_data(&r.wm, WS, "sess-next").unwrap();
        let next = read_app_data_state(r.wm.layout(), "sess-next").unwrap();
        assert_eq!(next.dirs, ["workspace/notes/other"]);
    }

    #[test]
    fn app_data_start_after_materialize_reads_head() {
        let r = rig();
        r.head(&[("workspace/notes/page.json", FILE, page("data/"))]);
        r.wm.materialize(
            SESSION,
            WS,
            &StorageProfile::new("t".into(), 8 * 1024 * 1024),
            None,
            None,
            None,
        )
        .expect("materialize");
        r.start();
        assert_eq!(r.dirs(), ["workspace/notes/data"]);
    }

    fn store_with_run() -> SqliteWorkflowStore {
        let store = SqliteWorkflowStore::in_memory().expect("store");
        store
            .persist_run_spec(
                RUN,
                r#"{"inputs":{"prompt":"go"}}"#,
                Some(SESSION),
                "urn:vam:agent:test",
                None,
                "User::\"tester\"",
            )
            .expect("run");
        store
    }

    fn refused_one() -> Vec<Refused> {
        vec![Refused {
            app: "notes".into(),
            data_folder: "../shared".into(),
            reason: Refusal::OutsideAppFolder,
        }]
    }

    #[test]
    fn app_data_refusal_event_goes_on_the_sessions_run() {
        let store = store_with_run();
        emit_refused(&store, SESSION, &refused_one());
        let events = store.read_outbox_for_run(RUN, 0).expect("events");
        let got: Vec<_> = events
            .iter()
            .filter(|e| e.event_type == TYPE_WORKSPACE_APP_DATA_DIR_REFUSED)
            .collect();
        assert_eq!(got.len(), 1);
        let payload: serde_json::Value = serde_json::from_str(&got[0].payload).unwrap();
        assert_eq!(
            payload,
            serde_json::json!({
                "app": "notes",
                "dataFolder": "../shared",
                "reason": "outside_app_folder"
            })
        );
    }

    #[test]
    fn app_data_refusal_event_is_not_written_for_a_session_with_no_run() {
        let store = store_with_run();
        emit_refused(&store, "sess-app-only", &refused_one());
        let events = store.read_outbox_for_run(RUN, 0).expect("events");
        assert!(events
            .iter()
            .all(|e| e.event_type != TYPE_WORKSPACE_APP_DATA_DIR_REFUSED));
    }

    #[test]
    fn app_data_refused_value_is_cut_in_the_event() {
        let r = rig();
        let long = format!("../{}", "x".repeat(5000));
        r.head(&[("workspace/n/page.json", FILE, page(&long))]);
        let refused = r.start();
        assert_eq!(refused[0].data_folder.chars().count(), MAX_ECHO_CHARS);
    }
}

#[cfg(test)]
mod checkpoint_tests {
    use super::*;

    const S: &str = "sess-gate";

    fn durable() -> CheckpointOutcome {
        CheckpointOutcome::Durable {
            manifest_hash: "m".into(),
        }
    }

    #[test]
    fn app_data_commit_without_call_has_no_ticket_until_a_handler_ran() {
        let gate = AppDataGate::default();
        assert!(gate.begin(S).is_none());
        assert!(!gate.handler_ran(S));
        gate.mark_handler_ran(S);
        assert!(gate.handler_ran(S));
        // Another session's mark is not this one's.
        assert!(gate.begin("other").is_none());
        assert!(gate.begin(S).is_some());
        // The mark is taken: one handler run, one checkpoint.
        assert!(!gate.handler_ran(S));
        assert!(gate.begin(S).is_none());
    }

    #[test]
    fn the_end_abandons_a_read_in_flight_and_closes_the_gate() {
        let gate = AppDataGate::default();
        gate.mark_handler_ran("s");
        let ticket = gate.begin("s").expect("begins");
        assert!(
            gate.seal("s", Duration::from_millis(10)),
            "a read was abandoned"
        );
        assert!(!gate.claim_write("s", ticket), "its late result is dropped");
        assert_eq!(gate.late_reads("s"), 1);
        gate.mark_handler_ran("s");
        assert!(
            gate.begin("s").is_none(),
            "no call begins after the end read the pointer"
        );
        // Sealing again is harmless and abandons nothing.
        assert!(!gate.seal("s", Duration::from_millis(10)));
    }

    #[test]
    fn the_end_waits_for_a_pointer_write_that_has_begun() {
        let gate = Arc::new(AppDataGate::default());
        gate.mark_handler_ran("s");
        let ticket = gate.begin("s").expect("begins");
        assert!(gate.claim_write("s", ticket));
        let writer = {
            let gate = gate.clone();
            std::thread::spawn(move || {
                std::thread::sleep(Duration::from_millis(80));
                gate.write_done("s", ticket);
            })
        };
        let started = std::time::Instant::now();
        assert!(
            !gate.seal("s", Duration::from_secs(5)),
            "nothing to abandon, the write is theirs"
        );
        assert!(
            started.elapsed() >= Duration::from_millis(60),
            "it waited for the write"
        );
        writer.join().expect("writer");
    }

    #[test]
    fn a_new_handler_run_drops_the_previous_outcome() {
        let gate = AppDataGate::default();
        gate.mark_handler_ran(S);
        let ticket = gate.begin(S).unwrap();
        gate.finish(S, ticket, durable());
        assert_eq!(gate.outcome(S), Some(durable()));
        gate.mark_handler_ran(S);
        assert_eq!(gate.outcome(S), None);
        assert!(durable().durable());
        assert!(!CheckpointOutcome::NotDurable(NotDurable::Timeout).durable());
    }

    #[test]
    fn an_abandoned_call_can_never_claim_the_pointer() {
        let gate = AppDataGate::default();
        gate.mark_handler_ran(S);
        let ticket = gate.begin(S).unwrap();
        assert!(gate.abandon(S, ticket), "still reading: abandoned");
        assert!(!gate.claim_write(S, ticket), "its late read is refused");
        assert_eq!(gate.late_reads(S), 1);
    }

    #[test]
    fn a_call_that_claimed_the_write_cannot_be_abandoned() {
        let gate = AppDataGate::default();
        gate.mark_handler_ran(S);
        let ticket = gate.begin(S).unwrap();
        assert!(gate.claim_write(S, ticket));
        assert!(
            !gate.abandon(S, ticket),
            "the caller must wait for the write"
        );
        gate.finish(S, ticket, durable());
        assert_eq!(gate.late_reads(S), 0);
    }

    #[test]
    fn an_older_call_cannot_claim_after_a_newer_one_began() {
        let gate = AppDataGate::default();
        gate.mark_handler_ran(S);
        let old = gate.begin(S).unwrap();
        assert!(gate.abandon(S, old));
        gate.mark_handler_ran(S);
        let new = gate.begin(S).unwrap();
        assert_ne!(old, new);
        assert!(!gate.claim_write(S, old), "the old generation is dead");
        assert!(gate.claim_write(S, new));
    }

    #[test]
    fn forgetting_a_session_drops_its_mark() {
        let gate = AppDataGate::default();
        gate.mark_handler_ran(S);
        gate.forget(S);
        assert!(gate.begin(S).is_none());
    }

    #[test]
    fn the_failed_event_payload_names_the_reason_and_the_dirs() {
        let payload = checkpoint_failed_payload(NotDurable::OverBytes, &["workspace/a/d".into()]);
        assert_eq!(
            payload,
            serde_json::json!({"reason": "over_bytes", "dirs": ["workspace/a/d"]})
        );
    }

    #[test]
    fn the_limits_default_to_256_mib_and_10000_entries() {
        assert_eq!(DEFAULT_MAX_BYTES, 256 * 1024 * 1024);
        assert_eq!(DEFAULT_MAX_ENTRIES, 10_000);
        assert_eq!(CHECKPOINT_TIMEOUT, Duration::from_secs(5));
    }
}
