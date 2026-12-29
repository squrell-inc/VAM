//! App data folders (AD-5c.4): the `dataFolder` rule and the session-start read.
//!
//! An app's `page.json` may name a `dataFolder`, a folder under its app folder that a stopped
//! session keeps even when the rest of the turn rolls back. The value is written by the guest, so
//! it is checked twice: by [`validate_data_folder`] (the same rule lane 4's manifest check calls)
//! and again here against HEAD's own manifest (no link on the path, nothing outside the app
//! folder). A published app's folder is a data set with a history of its own (`data_sets`); what
//! is refused here stays ordinary files.
//!
//! The same module holds the save after a press, or after the prepare of a publish: the
//! per-session gate with its permit, the limits, the per-call outcome and the handler of
//! `CommitTurn` with `app_data`.

use std::collections::{BTreeSet, HashMap, HashSet};
use std::sync::{Arc, Mutex, RwLock};
use std::time::Duration;

use vam_spec::app_manifest::DataFolderError;
use vam_spec::v1::CommitTurnResponse;
use vam_storage::app_data_state::{saved_folder, HeldSet, LastSave};
use vam_storage::{
    DataFrom, DataLimits, Drive9Error, ManifestFile, MerkleManifest, SaveOutcome, WorkspaceManager,
};

use crate::data_sets::saving::{DataSession, Save, Why};
use crate::data_sets::Reason;
use crate::events::{
    TYPE_WORKSPACE_APP_DATA_CHECKPOINT_FAILED, TYPE_WORKSPACE_APP_DATA_DIR_REFUSED,
};
use crate::turn_commit::{refusal, TurnCommitter};
use crate::workflow::SqliteWorkflowStore;

/// The longest `page.json` read from HEAD (1 MiB).
pub const MAX_PAGE_JSON_BYTES: u64 = 1 << 20;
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

impl From<DataFolderError> for Refusal {
    fn from(e: DataFolderError) -> Self {
        match e {
            DataFolderError::Invalid => Refusal::Invalid,
            DataFolderError::OutsideAppFolder => Refusal::OutsideAppFolder,
        }
    }
}

/// The `dataFolder` rule (DF-R1, DF-R28), [`vam_spec::app_manifest::data_folder`], with the
/// refusal the session start records.
pub fn validate_data_folder(value: &str) -> Result<String, Refusal> {
    Ok(vam_spec::app_manifest::data_folder(value)?)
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

/// Session start: the data folders of HEAD that the rule refuses (DF-R4).
pub fn refused_folders(
    wm: &WorkspaceManager,
    workspace_id: &str,
) -> Result<Vec<Refused>, Drive9Error> {
    match wm.head_manifest(workspace_id)? {
        Some(manifest) => Ok(head_data_dirs(&manifest, |f| read_capped(wm, f))?.refused),
        None => Ok(Vec::new()),
    }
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
// The save after a press: the gate, the limits, the per-call outcome, and the commit handler.
// ---------------------------------------------------------------------------------------------

/// All saves after one press may take this long together; past it vamd answers and the guest thaws
/// (DF-R12, DS-R223).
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

/// Why the data of a pressed app is not in its history.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NotDurable {
    /// The app has no data folder (DF-R14).
    NoDataFolders,
    /// The save failed.
    Failed(Reason),
    /// The node cannot save app data (no committer).
    Unavailable,
}

impl NotDurable {
    pub fn as_str(self) -> &'static str {
        match self {
            NotDurable::NoDataFolders => "no_data_folders",
            NotDurable::Failed(reason) => reason.as_str(),
            NotDurable::Unavailable => "unavailable",
        }
    }
}

/// How the newest allowed save of a session ended for the pressed app, from vamd's own
/// record: never from what the guest says. The reply takes `durable` from here (DS-R221).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CheckpointOutcome {
    /// Its data is on disk as this version.
    Durable {
        version: u64,
    },
    NotDurable(NotDurable),
}

impl CheckpointOutcome {
    pub fn durable(&self) -> bool {
        matches!(self, CheckpointOutcome::Durable { .. })
    }
}

/// What one save is allowed for: the app it speaks for, and what a new version says about itself
/// (DS-R220): who pressed what, or the run whose publish prepared the app (FA-R38).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Permit {
    pub page_id: String,
    pub why: Why,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Phase {
    /// No read is the current one.
    Idle,
    /// The read of the call with this generation is running; it may still be abandoned.
    Reading(u64),
    /// That call does the last step of one app's save; it can no longer be abandoned.
    Writing(u64),
    /// The same, and the call was abandoned meanwhile: no further app is saved.
    LastWrite(u64),
}

#[derive(Debug)]
struct SessionGate {
    /// A save is allowed and has not begun: a handler ran since the last checkpoint (DF-R10).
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
    /// The newest permit. It stays after its save: a change found at the end came from it.
    permit: Option<Permit>,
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
            permit: None,
        }
    }
}

/// A started checkpoint call: the right to move the pointer, checked by generation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Ticket {
    generation: u64,
}

/// Per-session state of the saves after presses, kept in memory (a restart has no live guest to
/// ask).
#[derive(Debug, Default)]
pub struct AppDataGate {
    sessions: Mutex<HashMap<String, SessionGate>>,
    /// Instead of [`CHECKPOINT_TIMEOUT`], for tests.
    #[cfg(test)]
    pub(crate) time_limit: Mutex<Option<Duration>>,
}

impl AppDataGate {
    fn time_limit(&self) -> Duration {
        #[cfg(test)]
        if let Some(limit) = *self.time_limit.lock().unwrap() {
            return limit;
        }
        CHECKPOINT_TIMEOUT
    }

    fn with<R>(&self, session_id: &str, f: impl FnOnce(&mut SessionGate) -> R) -> R {
        let mut sessions = self.sessions.lock().unwrap_or_else(|p| p.into_inner());
        f(sessions.entry(session_id.to_string()).or_default())
    }

    /// An app handler is about to run in this session: the next `app_data` commit is allowed
    /// (DF-R10). It also drops the previous call's outcome, so the outcome read after the
    /// checkpoint is this call's.
    pub fn allow_save(&self, session_id: &str, permit: Permit) {
        self.with(session_id, |g| {
            g.permit = Some(permit);
            g.handler_ran = true;
            g.outcome = None;
        });
    }

    /// No save is allowed any more, if the one that was has not begun.
    pub fn take_back(&self, session_id: &str) {
        self.with(session_id, |g| g.handler_ran = false);
    }

    /// [`AppDataGate::allow_save`] for as long as the answer is held: the permit can't outlive
    /// the request that it is for.
    pub(crate) fn allow_save_while<'a>(
        &'a self,
        session_id: &'a str,
        permit: Permit,
    ) -> Allowed<'a> {
        self.allow_save(session_id, permit);
        Allowed {
            gate: self,
            session_id,
        }
    }

    /// The newest permit of this session.
    pub fn permit(&self, session_id: &str) -> Option<Permit> {
        self.with(session_id, |g| g.permit.clone())
    }

    /// Whether a handler ran since the last checkpoint began.
    pub fn handler_ran(&self, session_id: &str) -> bool {
        self.with(session_id, |g| g.handler_ran)
    }

    /// Starts a checkpoint call: takes the mark (so the same handler run is checkpointed once)
    /// and makes this call the session's current one. `None` when no handler ran since the last
    /// checkpoint.
    pub fn begin(&self, session_id: &str) -> Option<Ticket> {
        self.with(session_id, take_the_mark)
    }

    /// [`AppDataGate::begin`] with the permit that the call uses, read in one step.
    fn begin_permitted(&self, session_id: &str) -> Option<(Ticket, Permit)> {
        self.with(session_id, |g| {
            let permit = g.permit.clone()?;
            take_the_mark(g).map(|ticket| (ticket, permit))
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

    /// The call timed out. `true`: its read can no longer add a version. `false`: it has already
    /// claimed the last step of one app's save, so the caller must wait for it to end; no further
    /// app is saved then.
    pub fn abandon(&self, session_id: &str, ticket: Ticket) -> bool {
        self.with(session_id, |g| match g.phase {
            Phase::Reading(n) if n == ticket.generation => {
                g.phase = Phase::Idle;
                true
            }
            Phase::Writing(n) if n == ticket.generation => {
                g.phase = Phase::LastWrite(n);
                false
            }
            _ => false,
        })
    }

    /// Whether this call still runs: not timed out, not dropped, not ended with its session.
    fn is_current(&self, session_id: &str, ticket: Ticket) -> bool {
        self.with(session_id, |g| {
            !g.sealed
                && matches!(g.phase, Phase::Reading(n) | Phase::Writing(n) if n == ticket.generation)
        })
    }

    /// One app's save is over and the call goes on with the next one: it may be abandoned again.
    pub fn next_write(&self, session_id: &str, ticket: Ticket) {
        self.with(session_id, |g| {
            g.phase = match g.phase {
                Phase::Writing(n) if n == ticket.generation => Phase::Reading(n),
                Phase::LastWrite(n) if n == ticket.generation => Phase::Idle,
                phase => phase,
            };
        });
    }

    /// The handler future of this call was dropped (the guest's connection went away, the
    /// session ended) before the call was over: abandon it, so that a read still running on its
    /// blocking thread can never add a version. A step that has begun is left to finish.
    fn abandon_dropped(&self, session_id: &str, ticket: Ticket) {
        if self.abandon(session_id, ticket) {
            let failed = NotDurable::Failed(Reason::ReadFailed);
            self.with(session_id, |g| {
                g.outcome = Some(CheckpointOutcome::NotDurable(failed));
            });
        }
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
        while self.with(session_id, |g| {
            matches!(g.phase, Phase::Writing(_) | Phase::LastWrite(_))
        }) {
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

    /// Whether a save was allowed in this session and its end has not begun.
    pub fn is_open(&self, session_id: &str) -> bool {
        self.with(session_id, |g| g.permit.is_some() && !g.sealed)
    }

    /// The call is over (its answer is decided).
    pub fn finish(&self, session_id: &str, ticket: Ticket, outcome: CheckpointOutcome) {
        self.with(session_id, |g| {
            if matches!(g.phase, Phase::Reading(n) | Phase::Writing(n) | Phase::LastWrite(n) if n == ticket.generation) {
                g.phase = Phase::Idle;
            }
            g.outcome = Some(outcome);
        });
    }

    /// The newest call's outcome, if a call ended since the last `allow_save`.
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

/// The body of [`AppDataGate::begin`].
fn take_the_mark(g: &mut SessionGate) -> Option<Ticket> {
    if !g.handler_ran || g.sealed {
        return None;
    }
    g.handler_ran = false;
    g.generation += 1;
    g.phase = Phase::Reading(g.generation);
    Some(Ticket {
        generation: g.generation,
    })
}

/// A permit to save that is taken back when this is dropped.
#[must_use = "the permit is taken back when this is dropped"]
pub(crate) struct Allowed<'a> {
    gate: &'a AppDataGate,
    session_id: &'a str,
}

impl Drop for Allowed<'_> {
    fn drop(&mut self) {
        self.gate.take_back(self.session_id);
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
    reason: Reason,
    set: &HeldSet,
) {
    if let Err(e) = store.append_outbox_event(
        run_id,
        TYPE_WORKSPACE_APP_DATA_CHECKPOINT_FAILED,
        &checkpoint_failed_payload(reason, set).to_string(),
    ) {
        tracing::error!("failed to emit {TYPE_WORKSPACE_APP_DATA_CHECKPOINT_FAILED}: {e}");
    }
}

/// Payload of `vam.v1.workspace.app_data_checkpoint_failed`. `version` is the newest one that is
/// saved.
pub fn checkpoint_failed_payload(reason: Reason, set: &HeldSet) -> serde_json::Value {
    serde_json::json!({
        "reason": reason.as_str(),
        "dirs": [saved_folder(&set.folder)],
        "pageId": set.id,
        "version": set.version,
    })
}

/// Payload of `app_data_checkpoint_failed` at the end of a session (DF-R19): the stop-time
/// compose could not read the folder's checkpoint and used the base's copy.
pub fn end_failed_payload(dirs: &[String]) -> serde_json::Value {
    serde_json::json!({
        "reason": Reason::ReadFailed.as_str(),
        "dirs": dirs,
        "phase": "end",
    })
}

/// [`checkpoint_failed_payload`] for a save at the end of a session (DS-R237).
pub fn end_save_failed_payload(reason: Reason, set: &HeldSet) -> serde_json::Value {
    let mut payload = checkpoint_failed_payload(reason, set);
    payload["phase"] = "end".into();
    payload
}

/// Payload of `vam.v1.workspace.app_data_kept` (DF-R31): a `Stopped` end kept this data folder
/// from its checkpoint.
pub fn kept_payload(dir: &str, checkpoint_at_ms: u64) -> serde_json::Value {
    serde_json::json!({"dir": dir, "checkpointAt": checkpoint_at_ms})
}

/// How the save of each app went so far. Shared with the thread that saves, so that an answer
/// given at the time limit knows what is on disk already.
type Progress = Arc<Mutex<Vec<(String, Result<u64, Reason>)>>>;

/// `CommitTurn` with `app_data` (DF-R8, DF-R10, DF-R12, DF-R14; DS-R220 to R223): the guest is
/// frozen until this answers. Every app of the session whose folder changed gets its own new
/// version. Writes no turn commit row and ignores `round`. The lease is already bound: to
/// `run_id` for a run's session, to no run for an app session, whose failures write no event
/// here (see `app_call::after_successful_call`).
///
/// * No handler ran since the last save: refused with code 9.
/// * No data sets: nothing is read; refused with code 9 `no_data_folders` and recorded as not
///   durable. No event.
/// * The saves run on a blocking thread, the pressed app's first, under one shared limit of
///   bytes, entries and time. An app that can't be saved does not stop the others.
/// * A save that is given up never adds a version: it must claim the last step from the gate
///   (by generation) first, and a timed-out call has given that up.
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
    let Some((ticket, permit)) = gate.begin_permitted(session_id) else {
        return refusal(9, "no app handler has run since the last data checkpoint");
    };
    // From here the call has a ticket; every way out records an outcome.
    let end = |outcome: CheckpointOutcome| gate.finish(session_id, ticket, outcome);
    // If this future is dropped from here on (the connection went away, the session ended), the
    // read that may still be running on its blocking thread must not add a version.
    let _abandon_on_drop = CallGuard {
        gate,
        session_id,
        ticket,
    };
    let Some(wm) = committer.workspaces().cloned() else {
        end(CheckpointOutcome::NotDurable(NotDurable::Unavailable));
        return refusal(12, "data checkpoints not enabled");
    };
    let failed = |reason: Reason| {
        end(CheckpointOutcome::NotDurable(NotDurable::Failed(reason)));
        refusal(
            13,
            format!("app_data_checkpoint_failed: {}", reason.as_str()),
        )
    };
    let Ok(space_id) = store.session_workspace_id(session_id) else {
        return failed(Reason::StorageFailed);
    };
    let session = DataSession {
        store,
        wm: &wm,
        space_id: &space_id,
        session_id,
    };
    let mut sets = match session.held() {
        Ok(held) => held.sets,
        Err(reason) => return failed(reason),
    };
    if sets.is_empty() {
        end(CheckpointOutcome::NotDurable(NotDurable::NoDataFolders));
        return refusal(9, NotDurable::NoDataFolders.as_str());
    }
    sets.sort_by_key(|set| set.id != permit.page_id);
    let progress = Progress::default();
    let mut work = {
        let (store, wm, space_id) = (store.clone(), wm.clone(), space_id.clone());
        let (session, sets, progress) = (session_id.to_string(), sets.clone(), progress.clone());
        // The newest turn commit round of the run, any state: a commit still waiting for its
        // boundary was snapshotted before this save (frozen sections never overlap), so a save
        // at its round is newer than it.
        let at = run_id.map(|run| LastSave {
            run: run.to_string(),
            round: store.max_turn_commit_round(run).unwrap_or(0),
        });
        let why = permit.why.clone();
        tokio::task::spawn_blocking(move || {
            let session = DataSession {
                store: &store,
                wm: &wm,
                space_id: &space_id,
                session_id: &session,
            };
            save_all(&session, &sets, ticket, &why, at, &progress);
        })
    };
    let mut timed_out = false;
    let mut ended = tokio::time::timeout(gate.time_limit(), &mut work).await;
    if ended.is_err() {
        timed_out = true;
        if !gate.abandon(session_id, ticket) {
            // One app's last step has begun. It is quick, and its result counts.
            ended = Ok(work.await);
        }
    }
    if let Ok(Err(join)) = ended {
        tracing::error!("saving app data of session {session_id}: {join}");
    }
    let done = progress
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .clone();
    let missing = match timed_out {
        true => Reason::Timeout,
        false => Reason::ReadFailed,
    };
    let mut first_failure = None;
    let mut outcome = CheckpointOutcome::NotDurable(NotDurable::NoDataFolders);
    for set in &sets {
        let result = done.iter().find(|(id, _)| *id == set.id);
        // A data set without a readable history is not saved, and was reported at the start.
        if set.version.is_none() {
            continue;
        }
        // Its app was deleted while the machine ran (DS-R203).
        if result.is_none() && matches!(store.data_set_of_page(&set.id), Ok(None)) {
            continue;
        }
        let result = result.map_or(Err(missing), |(_, result)| *result);
        if let Err(reason) = result {
            first_failure.get_or_insert(reason);
            if reason == missing {
                session.note(&set.id, Some(reason));
            }
            tracing::warn!(
                page = %set.id, folder = %set.folder, version = set.version,
                reason = reason.as_str(), "an app's data was not saved after a handler ran"
            );
            if let Some(run_id) = run_id {
                emit_checkpoint_failed(store, run_id, reason, set);
            }
        }
        if set.id == permit.page_id {
            outcome = match result {
                Ok(version) => CheckpointOutcome::Durable { version },
                Err(reason) => CheckpointOutcome::NotDurable(NotDurable::Failed(reason)),
            };
        }
    }
    end(outcome.clone());
    let Some(reason) = first_failure else {
        return CommitTurnResponse {
            accepted: true,
            error: None,
            state: vam_spec::v1::TurnCommitState::Complete as i32,
            manifest_hash: match outcome {
                CheckpointOutcome::Durable { version } => format!("version:{version}"),
                CheckpointOutcome::NotDurable(_) => String::new(),
            },
        };
    };
    let code = match reason {
        Reason::OverBytes | Reason::OverEntries => 8,
        Reason::Timeout => 4,
        _ => 13,
    };
    refusal(
        code,
        format!("app_data_checkpoint_failed: {}", reason.as_str()),
    )
}

/// Saves the folders one after the other under one shared limit. Blocking.
fn save_all(
    session: &DataSession<'_>,
    sets: &[HeldSet],
    ticket: Ticket,
    why: &Why,
    at: Option<LastSave>,
    progress: &Progress,
) {
    let gate = &session.store.app_data;
    let mut left = limits();
    for set in sets {
        let save = Save {
            from: DataFrom::Live,
            why,
            at: at.clone(),
            limits: left,
            may_finish: &|| gate.claim_write(session.session_id, ticket),
        };
        let result = match session.save(&set.id, &save) {
            Ok(None) => continue,
            Ok(Some(saved)) => {
                left.max_bytes = left.max_bytes.saturating_sub(saved.read.bytes);
                left.max_entries = left.max_entries.saturating_sub(saved.read.entries);
                let (SaveOutcome::Added(n) | SaveOutcome::Unchanged(n)) = saved.outcome;
                Ok(n)
            }
            Err(reason) => Err(reason),
        };
        progress
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .push((set.id.clone(), result));
        gate.next_write(session.session_id, ticket);
        if !gate.is_current(session.session_id, ticket) {
            return;
        }
    }
}

/// The permit of a press on `page_id` by alice.
#[cfg(test)]
pub(crate) fn test_press(page_id: &str) -> Permit {
    Permit {
        page_id: page_id.to_string(),
        why: Why {
            cause: vam_storage::Cause::Press,
            who: "alice".to_string(),
            press: Some("call-1".to_string()),
        },
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use vam_storage::{CacheManager, ChunkStore, Drive9Config, E2fsImageIo, ManifestManager};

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
        let cache = CacheManager::new(layout.clone(), chunks.clone()).expect("cache");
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
            refused_folders(&self.wm, WS).expect("start")
        }

        fn dirs(&self) -> Vec<String> {
            let head = self.wm.head_manifest(WS).expect("read").expect("head");
            head_data_dirs(&head, |f| read_capped(&self.wm, f))
                .expect("dirs")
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
        CheckpointOutcome::Durable { version: 2 }
    }

    #[test]
    fn app_data_commit_without_call_has_no_ticket_until_a_handler_ran() {
        let gate = AppDataGate::default();
        assert!(gate.begin(S).is_none());
        assert!(!gate.handler_ran(S));
        gate.allow_save(S, test_press("page"));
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
        gate.allow_save("s", test_press("page"));
        let ticket = gate.begin("s").expect("begins");
        assert!(
            gate.seal("s", Duration::from_millis(10)),
            "a read was abandoned"
        );
        assert!(!gate.claim_write("s", ticket), "its late result is dropped");
        assert_eq!(gate.late_reads("s"), 1);
        gate.allow_save("s", test_press("page"));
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
        gate.allow_save("s", test_press("page"));
        let ticket = gate.begin("s").expect("begins");
        assert!(gate.claim_write("s", ticket));
        let writer = {
            let gate = gate.clone();
            std::thread::spawn(move || {
                std::thread::sleep(Duration::from_millis(80));
                gate.next_write("s", ticket);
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
        gate.allow_save(S, test_press("page"));
        let ticket = gate.begin(S).unwrap();
        gate.finish(S, ticket, durable());
        assert_eq!(gate.outcome(S), Some(durable()));
        gate.allow_save(S, test_press("page"));
        assert_eq!(gate.outcome(S), None);
        assert!(durable().durable());
        assert!(!CheckpointOutcome::NotDurable(NotDurable::Failed(Reason::Timeout)).durable());
    }

    #[test]
    fn an_abandoned_call_can_never_claim_the_pointer() {
        let gate = AppDataGate::default();
        gate.allow_save(S, test_press("page"));
        let ticket = gate.begin(S).unwrap();
        assert!(gate.abandon(S, ticket), "still reading: abandoned");
        assert!(!gate.claim_write(S, ticket), "its late read is refused");
        assert_eq!(gate.late_reads(S), 1);
    }

    #[test]
    fn a_call_that_claimed_the_write_cannot_be_abandoned() {
        let gate = AppDataGate::default();
        gate.allow_save(S, test_press("page"));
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
        gate.allow_save(S, test_press("page"));
        let old = gate.begin(S).unwrap();
        assert!(gate.abandon(S, old));
        gate.allow_save(S, test_press("page"));
        let new = gate.begin(S).unwrap();
        assert_ne!(old, new);
        assert!(!gate.claim_write(S, old), "the old generation is dead");
        assert!(gate.claim_write(S, new));
    }

    #[test]
    fn forgetting_a_session_drops_its_mark() {
        let gate = AppDataGate::default();
        gate.allow_save(S, test_press("page"));
        gate.forget(S);
        assert!(gate.begin(S).is_none());
    }

    #[test]
    fn the_failed_event_payload_names_the_reason_and_the_dirs() {
        let set = HeldSet {
            id: "page".into(),
            folder: "a/d".into(),
            version: Some(3),
            last_save: None,
            saving: None,
        };
        let want = serde_json::json!({
            "reason": "over_bytes", "dirs": ["workspace/a/d"], "pageId": "page", "version": 3,
        });
        assert_eq!(checkpoint_failed_payload(Reason::OverBytes, &set), want);
    }

    #[test]
    fn the_limits_default_to_256_mib_and_10000_entries() {
        assert_eq!(DEFAULT_MAX_BYTES, 256 * 1024 * 1024);
        assert_eq!(DEFAULT_MAX_ENTRIES, 10_000);
        assert_eq!(CHECKPOINT_TIMEOUT, Duration::from_secs(5));
    }
}

/// Saves after presses, on a node with real histories (DS-R220 to R223).
#[cfg(test)]
mod press_tests {
    use vam_storage::{Cause, DataLimits};

    use super::*;
    use crate::data_sets::test_node::Node;
    use crate::data_sets::State;

    const S: &str = "sess-press";
    const RUN: &str = "urn:vam:run:local.vam.dev/acme/run-press";

    /// Three apps, each with a file `a` in version 1, in a running session of a run.
    fn three_apps() -> (Node, [String; 3]) {
        let node = Node::new();
        let pages = ["a", "b", "c"].map(|name| node.publish(name, Some("data")));
        let one: &[u8] = b"one";
        node.set_head(&crate::data_sets::tests::files(&[
            ("apps/a/data/a", one),
            ("apps/b/data/a", one),
            ("apps/c/data/a", one),
        ]));
        node.start(S, Some(RUN));
        (node, pages)
    }

    fn failures(node: &Node) -> Vec<(String, String)> {
        let events = node.events(RUN, TYPE_WORKSPACE_APP_DATA_CHECKPOINT_FAILED);
        let text = |v: &serde_json::Value| v.as_str().unwrap().to_string();
        events
            .iter()
            .map(|e| (text(&e["pageId"]), text(&e["reason"])))
            .collect()
    }

    #[tokio::test]
    async fn a_press_adds_one_version_with_caller_press_and_app_version() {
        let (node, page) = Node::with_bills(&[("a", b"one")]);
        node.publish("bills", Some("data"));
        node.start(S, Some(RUN));
        node.write(S, "apps/bills/data/a", b"two");
        assert!(node.press(S, Some(RUN), &page, "press-7").await.accepted);
        let versions = node.history(&page).versions().unwrap();
        assert_eq!(versions.len(), 2);
        let facts = &versions[0].facts;
        assert_eq!(facts.cause, Cause::Press);
        assert_eq!(facts.who, "alice");
        assert_eq!(facts.press.as_deref(), Some("press-7"));
        assert_eq!(facts.app_version.as_deref(), Some("2"));
        assert_eq!(node.newest(&page), [("a".to_string(), b"two".to_vec())]);

        // A press that changed nothing adds none, and its data is safe all the same.
        assert!(node.press(S, Some(RUN), &page, "press-8").await.accepted);
        assert_eq!(node.versions(&page).len(), 2);
        let durable = CheckpointOutcome::Durable { version: 2 };
        assert_eq!(node.outcome(S), Some(durable));
    }

    #[tokio::test]
    async fn two_changed_apps_get_a_version_each() {
        let (node, [a, b, c]) = three_apps();
        node.write(S, "apps/a/data/a", b"two");
        node.write(S, "apps/b/data/b", b"new");
        assert!(node.press(S, Some(RUN), &b, "press-1").await.accepted);
        for (page, count) in [(&a, 2), (&b, 2), (&c, 1)] {
            let versions = node.history(page).versions().unwrap();
            assert_eq!(versions.len(), count);
            if count == 2 {
                assert_eq!(versions[0].facts.press.as_deref(), Some("press-1"));
            }
        }
    }

    #[tokio::test]
    async fn one_damaged_history_does_not_stop_the_other() {
        let (node, [a, b, _]) = three_apps();
        node.damage(&a);
        node.write(S, "apps/a/data/a", b"two");
        node.write(S, "apps/b/data/a", b"two");
        let reply = node.press(S, Some(RUN), &b, "press-1").await;
        assert!(!reply.accepted, "one of the apps is not saved");
        // The pressed app is what the answer to the press is about.
        assert!(node.outcome(S).unwrap().durable());
        assert_eq!(node.versions(&b).len(), 2);
        assert_eq!(node.row(&b).unwrap().state, State::Safe);
        assert_eq!(node.row(&a).unwrap().state, State::Unreadable);
        assert_eq!(failures(&node), [(a, "damaged".to_string())]);
    }

    /// The limits are the node's, so this test and the next one take turns.
    static LIMITS_TURN: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

    struct Limited;
    impl Limited {
        fn to(max_bytes: u64, max_entries: u64) -> Self {
            install_limits(DataLimits {
                max_bytes,
                max_entries,
            });
            Self
        }
    }
    impl Drop for Limited {
        fn drop(&mut self) {
            install_limits(DataLimits {
                max_bytes: DEFAULT_MAX_BYTES,
                max_entries: DEFAULT_MAX_ENTRIES,
            });
        }
    }

    #[tokio::test]
    async fn the_limits_cover_all_folders_together() {
        let _turn = LIMITS_TURN.lock().await;
        let (node, [a, b, c]) = three_apps();
        // 400 KiB each: two fit into 1,000 KiB, three do not.
        let big = vec![7; 400 * 1024];
        for app in ["a", "b", "c"] {
            node.write(S, &format!("apps/{app}/data/a"), &big);
        }
        let _limited = Limited::to(1000 * 1024, DEFAULT_MAX_ENTRIES);
        let reply = node.press(S, Some(RUN), &c, "press-1").await;
        assert_eq!(reply.error.unwrap().code, 8);
        // The pressed app goes first.
        assert!(node.outcome(S).unwrap().durable());
        assert_eq!(node.versions(&c).len(), 2);
        assert_eq!(node.versions(&a).len(), 2);
        assert_eq!(node.versions(&b).len(), 1);
        assert_eq!(failures(&node), [(b.clone(), "over_bytes".to_string())]);
        assert_eq!(node.row(&b).unwrap().state, State::NotSaved);
    }

    /// A slow save of the pressed app is given up at the limit and adds nothing later, also when
    /// it has read everything by then.
    #[tokio::test]
    async fn a_read_given_up_at_the_limit_never_becomes_a_version() {
        let (node, page) = Node::with_bills(&[("a", b"one")]);
        node.start(S, Some(RUN));
        node.write(S, "apps/bills/data/a", b"two");
        *node.store.app_data.time_limit.lock().unwrap() = Some(Duration::from_millis(150));
        // The history file is in use, as when a disk is slow: the save waits for it.
        let path = node.history_path(&page);
        let busy = rusqlite::Connection::open(&path).unwrap();
        busy.execute_batch("BEGIN IMMEDIATE").unwrap();
        let reply = node.press(S, Some(RUN), &page, "press-1").await;
        assert_eq!(reply.error.unwrap().code, 4);
        assert_eq!(failures(&node), [(page.clone(), "timeout".to_string())]);
        busy.execute_batch("ROLLBACK").unwrap();
        drop(busy);
        for _ in 0..500 {
            if node.store.app_data.late_reads(S) > 0 {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        assert_eq!(node.store.app_data.late_reads(S), 1);
        assert_eq!(node.versions(&page).len(), 1);
        // The next press saves it (DS-R226).
        *node.store.app_data.time_limit.lock().unwrap() = None;
        assert!(node.press(S, Some(RUN), &page, "press-2").await.accepted);
        assert_eq!(node.newest(&page), [("a".to_string(), b"two".to_vec())]);
        assert_eq!(node.row(&page).unwrap().state, State::Safe);
    }
}
