//! The live text of the answers being written, in memory only (never the database, a log, a
//! receipt or usage). A reply is the answer to one model request; a run has many.
//!
//! What a reply shows is masked first ([`RedactStream`]), then cut where JSON may be a tool
//! call ([`json_gate`]). The model's text is only appended under a short lock
//! ([`LiveReply::push`]); masking happens in [`LiveReply::advance`], under no lock that the
//! model path or a reader takes. Per run only the newest reply and the one before it are kept.
//!
//! The thread recorder starts a reply when it has recorded a request as the main conversation
//! of a run a person started ([`SqliteWorkflowStore::live_run_of_session`]) and finishes it
//! with the model's answer. Each open stream masks what is new before it looks (`advance`
//! takes the text once, whoever asks); without a stream the end of the reply does it all.

pub(crate) mod json_gate;

use std::collections::{HashMap, VecDeque};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{SystemTime, UNIX_EPOCH};

use secrecy::ExposeSecret;
use sha2::{Digest, Sha256};
use vam_security::secret_forms::{RedactStream, StreamPatterns};

use crate::error::OrchestratorError;
use crate::secrets::MaskingRow;
use crate::workflow::SqliteWorkflowStore;
use json_gate::JsonGate;

/// Most live text of one reply, in UTF-8 bytes after masking.
pub(crate) const MAX_REPLY_BYTES: usize = 256 * 1024;
/// Most text of one message, in UTF-8 bytes.
pub(crate) const MAX_PIECE_BYTES: usize = 16 * 1024;
/// Prepared secret sets kept for the next replies.
const KEPT_PATTERN_SETS: usize = 8;

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|e| e.into_inner())
}

/// The largest length up to `most` that does not cut a character of `text`.
fn whole_characters(text: &str, most: usize) -> usize {
    let mut len = most.min(text.len());
    while !text.is_char_boundary(len) {
        len -= 1;
    }
    len
}

/// The secrets to mask could not be read, so nothing of the run's text may be shown. It names
/// no secret.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("the secrets to mask could not be read")]
pub(crate) struct SecretsUnreadable;

/// Where one reader is in one reply.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct Sent {
    bytes: usize,
    /// UTF-16 code units, the `at` of the next piece.
    units: u64,
}

/// One message's worth of a reply's live text.
#[derive(Clone, PartialEq, Eq)]
pub(crate) struct Piece {
    /// UTF-16 code units of the reply's live text before this piece.
    pub(crate) at: u64,
    pub(crate) text: String,
}

impl std::fmt::Debug for Piece {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Piece")
            .field("at", &self.at)
            .field("bytes", &self.text.len())
            .finish()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) enum ReplyState {
    /// Still being written.
    #[default]
    Open,
    /// Complete: its live text does not change any more.
    Done,
    /// Failed or ended: it has no live text.
    Dropped,
}

/// The model's text that is not masked yet.
#[derive(Default)]
struct Incoming {
    raw: String,
    closed: bool,
}

/// What masks and cuts one reply.
struct Work {
    mask: Option<RedactStream>,
    gate: JsonGate,
}

/// What readers see.
#[derive(Default)]
struct Shown {
    text: String,
    state: ReplyState,
    /// The text reached [`MAX_REPLY_BYTES`].
    full: bool,
}

/// The live text of one reply.
pub(crate) struct LiveReply {
    number: u64,
    incoming: Mutex<Incoming>,
    /// `None` once the reply takes no more text.
    work: Mutex<Option<Work>>,
    shown: Mutex<Shown>,
}

impl std::fmt::Debug for LiveReply {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let shown = lock(&self.shown);
        f.debug_struct("LiveReply")
            .field("number", &self.number)
            .field("state", &shown.state)
            .field("bytes", &shown.text.len())
            .finish_non_exhaustive()
    }
}

impl LiveReply {
    fn new(number: u64, sent_tools: Vec<String>) -> Self {
        Self {
            number,
            incoming: Mutex::default(),
            work: Mutex::new(Some(Work {
                mask: None,
                gate: JsonGate::new(sent_tools),
            })),
            shown: Mutex::default(),
        }
    }

    pub(crate) fn number(&self) -> u64 {
        self.number
    }

    pub(crate) fn state(&self) -> ReplyState {
        lock(&self.shown).state
    }

    /// Whether text arrived that [`Self::advance`] has not taken.
    pub(crate) fn has_new_text(&self) -> bool {
        !lock(&self.incoming).raw.is_empty()
    }

    /// Takes the model's next text: one short lock and one append, safe on the model path.
    pub(crate) fn push(&self, text: &str) {
        let mut incoming = lock(&self.incoming);
        if !incoming.closed {
            incoming.raw.push_str(text);
        }
    }

    /// The secrets to mask with. Until this is called nothing of the reply is shown.
    pub(crate) fn mask_with(&self, patterns: Arc<StreamPatterns>) {
        if let Some(work) = lock(&self.work).as_mut() {
            work.mask.get_or_insert_with(|| RedactStream::new(patterns));
        }
    }

    /// Masks what arrived since the last call and adds what is clear to the live text. CPU
    /// work: keep it off the model path.
    pub(crate) fn advance(&self) {
        let mut slot = lock(&self.work);
        let Some(work) = slot.as_mut() else {
            return;
        };
        let Some(mask) = work.mask.as_mut() else {
            return;
        };
        let raw = std::mem::take(&mut lock(&self.incoming).raw);
        mask.push(&raw);
        work.gate.push(&raw);
        let clear = mask.release(work.gate.limit());
        if !self.append(&clear) {
            *slot = None;
        }
        drop(slot);
        // Dropped while this held the lock: the held text goes now.
        if self.state() == ReplyState::Dropped {
            if let Ok(mut work) = self.work.try_lock() {
                *work = None;
            }
        }
    }

    /// The reply is complete: its live text gets all that is left. `calls_read_from_text`
    /// says whether the log took tool calls from the text, which then stay hidden. A reply
    /// that was never given its secrets is dropped.
    pub(crate) fn finish(&self, calls_read_from_text: bool) {
        let mut slot = lock(&self.work);
        let raw = {
            let mut incoming = lock(&self.incoming);
            incoming.closed = true;
            std::mem::take(&mut incoming.raw)
        };
        if let Some(mut work) = slot.take() {
            let Some(mut mask) = work.mask.take() else {
                self.drop_text();
                return;
            };
            mask.push(&raw);
            work.gate.push(&raw);
            let rest = mask.finish(work.gate.final_limit(calls_read_from_text));
            self.append(&rest);
        }
        let mut shown = lock(&self.shown);
        if shown.state == ReplyState::Open {
            shown.state = ReplyState::Done;
        }
    }

    /// The reply failed or its run ended: nothing of it is shown from now on. Never waits for
    /// masking that is under way.
    pub(crate) fn drop_text(&self) {
        {
            let mut shown = lock(&self.shown);
            shown.state = ReplyState::Dropped;
            shown.text = String::new();
        }
        self.close_incoming();
        // When masking holds it, `advance` lets it go.
        if let Ok(mut work) = self.work.try_lock() {
            *work = None;
        }
    }

    fn close_incoming(&self) {
        let mut incoming = lock(&self.incoming);
        incoming.closed = true;
        incoming.raw = String::new();
    }

    /// Adds masked text, up to the cap. False when the reply takes no more.
    fn append(&self, text: &str) -> bool {
        let takes_more = {
            let mut shown = lock(&self.shown);
            if shown.state != ReplyState::Open || shown.full {
                false
            } else {
                let fits = whole_characters(text, MAX_REPLY_BYTES - shown.text.len());
                shown.text.push_str(&text[..fits]);
                shown.full = fits < text.len();
                !shown.full
            }
        };
        if !takes_more {
            self.close_incoming();
        }
        takes_more
    }

    /// The live text after what `sent` has, in messages of at most [`MAX_PIECE_BYTES`], and
    /// the state it was read in (read together: `Done` means these are the last pieces).
    pub(crate) fn pieces(&self, sent: &mut Sent) -> (Vec<Piece>, ReplyState) {
        let shown = lock(&self.shown);
        let mut pieces = Vec::new();
        while sent.bytes < shown.text.len() {
            let rest = &shown.text[sent.bytes..];
            let text = &rest[..whole_characters(rest, MAX_PIECE_BYTES)];
            pieces.push(Piece {
                at: sent.units,
                text: text.to_string(),
            });
            sent.bytes += text.len();
            sent.units += text.encode_utf16().count() as u64;
        }
        (pieces, shown.state)
    }
}

#[derive(Default)]
struct Run {
    owner: String,
    /// The newest reply number given.
    last: u64,
    previous: Option<Arc<LiveReply>>,
    current: Option<Arc<LiveReply>>,
    /// A secret could not be read: no more live text for this run.
    off: bool,
}

impl Run {
    fn drop_replies(&mut self) {
        for reply in [self.previous.take(), self.current.take()]
            .into_iter()
            .flatten()
        {
            reply.drop_text();
        }
    }
}

/// One run's replies, as a reader of its owner sees them.
#[derive(Debug)]
pub(crate) struct RunReplies {
    pub(crate) run_id: String,
    /// The newest reply number given, shown or not.
    pub(crate) newest: u64,
    pub(crate) previous: Option<Arc<LiveReply>>,
    pub(crate) current: Option<Arc<LiveReply>>,
}

/// Prepared secret sets, by the hash of the stored rows they were made from.
type PatternSets = VecDeque<([u8; 32], Arc<StreamPatterns>)>;

/// The live replies of every run.
#[derive(Default)]
pub(crate) struct LiveReplies {
    runs: Mutex<HashMap<String, Run>>,
    patterns: Mutex<PatternSets>,
}

impl std::fmt::Debug for LiveReplies {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("LiveReplies")
            .field("runs", &lock(&self.runs).len())
            .finish_non_exhaustive()
    }
}

impl LiveReplies {
    fn knows(&self, run_id: &str) -> bool {
        lock(&self.runs).contains_key(run_id)
    }

    /// A new reply of `run_id`, owned by `owner`. Its number is the largest of `now_ms`, the
    /// run's last number + 1 and `floor_ms`. The reply before stays readable if it is
    /// complete. `None` when the run's live text is off.
    fn start(
        &self,
        run_id: &str,
        owner: &str,
        now_ms: u64,
        floor_ms: u64,
        sent_tools: Vec<String>,
    ) -> Option<Arc<LiveReply>> {
        let mut runs = lock(&self.runs);
        let run = runs.entry(run_id.to_string()).or_default();
        if run.off {
            return None;
        }
        run.owner = owner.to_string();
        run.last = now_ms.max(run.last + 1).max(floor_ms);
        if let Some(before) = run.current.take() {
            if before.state() == ReplyState::Done {
                run.previous = Some(before);
            } else {
                before.drop_text();
            }
        }
        let reply = Arc::new(LiveReply::new(run.last, sent_tools));
        run.current = Some(reply.clone());
        Some(reply)
    }

    /// No more live text for this run.
    pub(crate) fn turn_off(&self, run_id: &str) {
        let mut runs = lock(&self.runs);
        let run = runs.entry(run_id.to_string()).or_default();
        run.off = true;
        run.drop_replies();
    }

    /// The run ended: forgets it and all its text.
    pub(crate) fn end_run(&self, run_id: &str) {
        let run = lock(&self.runs).remove(run_id);
        if let Some(mut run) = run {
            run.drop_replies();
        }
    }

    /// Every run held here, for a sweep of the ones that have ended.
    pub(crate) fn run_ids(&self) -> Vec<String> {
        lock(&self.runs).keys().cloned().collect()
    }

    /// The replies of the runs that `owner` started.
    pub(crate) fn of_owner(&self, owner: &str) -> Vec<RunReplies> {
        lock(&self.runs)
            .iter()
            .filter(|(_, run)| !run.off && run.owner == owner)
            .map(|(run_id, run)| RunReplies {
                run_id: run_id.clone(),
                newest: run.last,
                previous: run.previous.clone(),
                current: run.current.clone(),
            })
            .collect()
    }

    fn kept_patterns(&self, rows: &[u8; 32]) -> Option<Arc<StreamPatterns>> {
        let mut sets = lock(&self.patterns);
        let at = sets.iter().position(|(hash, _)| hash == rows)?;
        let set = sets.remove(at)?;
        let patterns = set.1.clone();
        sets.push_front(set);
        Some(patterns)
    }

    fn keep_patterns(&self, rows: [u8; 32], patterns: Arc<StreamPatterns>) {
        let mut sets = lock(&self.patterns);
        sets.push_front((rows, patterns));
        sets.truncate(KEPT_PATTERN_SETS);
    }
}

/// Changes when any row is added, removed or written again.
pub(crate) fn hash_rows(rows: &[MaskingRow]) -> [u8; 32] {
    let mut hash = Sha256::new();
    for row in rows {
        for part in [&row.nonce, &row.ciphertext] {
            hash.update((part.len() as u64).to_le_bytes());
            hash.update(part);
        }
    }
    hash.finalize().into()
}

/// A run whose live text may be shown, and to whom.
pub(crate) struct LiveRun {
    pub(crate) run_id: String,
    pub(crate) owner: String,
}

/// The columns [`live_run`] judges.
const RUN_COLUMNS: &str = "SELECT r.run_id, r.owner_user_id, r.state,
        r.source IS NULL AND r.ended_at IS NULL
        AND (r.app_id IS NULL
             OR EXISTS (SELECT 1 FROM apps a WHERE a.app_id = r.app_id AND a.kind <> 'shared'))
     FROM runs r";

/// The run of one [`RUN_COLUMNS`] row when a person started it for themselves and it has not
/// ended; anything else, a value that cannot be read included, is no run to show.
fn live_run(row: &rusqlite::Row<'_>) -> rusqlite::Result<Option<LiveRun>> {
    let run_id: String = row.get(0)?;
    let owner: Option<String> = row.get(1)?;
    let state: String = row.get(2)?;
    let own: bool = row.get(3)?;
    let system = run_id.starts_with(crate::outside_action_confirm::SYSTEM_RUN_PREFIX);
    Ok(owner
        .filter(|o| own && !system && !o.is_empty() && !crate::receipt::is_terminal(&state))
        .map(|owner| LiveRun { run_id, owner }))
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as u64)
}

impl SqliteWorkflowStore {
    /// Starts the live text of a run's next reply. `None` when the run has none: it is off,
    /// or the store cannot say where its numbers must start. `sent_tools` are the names of the
    /// tools the guest sent with the request.
    pub(crate) fn start_live_reply(
        &self,
        run_id: &str,
        owner: &str,
        sent_tools: Vec<String>,
    ) -> Option<Arc<LiveReply>> {
        // Only the first reply of a run in this process asks the database, outside the lock.
        let floor = if self.live.knows(run_id) {
            0
        } else {
            match self.live_number_floor(run_id) {
                Ok(floor) => floor,
                Err(e) => {
                    tracing::warn!("no live text for a reply: {e}");
                    return None;
                }
            }
        };
        self.live.start(run_id, owner, now_ms(), floor, sent_tools)
    }

    fn read_live_run(&self, filter: &str, value: &str) -> Option<LiveRun> {
        let connection = self.connection.lock().ok()?;
        connection
            .query_row(&format!("{RUN_COLUMNS} WHERE {filter}"), [value], live_run)
            .ok()
            .flatten()
    }

    /// The newest run of a session, when its live text may be shown.
    pub(crate) fn live_run_of_session(&self, session_id: &str) -> Option<LiveRun> {
        self.read_live_run(
            "r.session_id = ?1 ORDER BY r.rowid DESC LIMIT 1",
            session_id,
        )
    }

    /// Whether `run_id` is still a run whose live text `owner` may get.
    pub(crate) fn live_run_is_of(&self, run_id: &str, owner: &str) -> bool {
        self.read_live_run("r.run_id = ?1", run_id)
            .is_some_and(|run| run.owner == owner)
    }

    /// Forgets the live text of every run that has ended or is gone, however it ended.
    pub(crate) fn sweep_live_runs(&self) {
        let held = self.live.run_ids();
        if held.is_empty() {
            return;
        }
        match self.ended_among(&held) {
            Ok(ended) => ended.iter().for_each(|run_id| self.live.end_run(run_id)),
            Err(e) => tracing::warn!("ended runs not swept from live text: {e}"),
        }
    }

    fn ended_among(&self, run_ids: &[String]) -> Result<Vec<String>, OrchestratorError> {
        let held = serde_json::to_string(run_ids)
            .map_err(|e| OrchestratorError::InvalidContract(e.to_string()))?;
        let terminal = serde_json::to_string(&crate::receipt::TERMINAL_STATES)
            .map_err(|e| OrchestratorError::InvalidContract(e.to_string()))?;
        let connection = self
            .connection
            .lock()
            .map_err(|_| OrchestratorError::StorageUnavailable)?;
        let mut statement = connection.prepare(
            "SELECT h.value FROM json_each(?1) h WHERE NOT EXISTS (
                 SELECT 1 FROM runs r WHERE r.run_id = h.value
                   AND r.state NOT IN (SELECT value FROM json_each(?2)))",
        )?;
        let ended = statement
            .query_map([held, terminal], |row| row.get(0))?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(ended)
    }

    /// One second after the run's newest stored event, in milliseconds: above every number
    /// an earlier process can have given, also when the clock was set back.
    fn live_number_floor(&self, run_id: &str) -> Result<u64, OrchestratorError> {
        let connection = self
            .connection
            .lock()
            .map_err(|_| OrchestratorError::StorageUnavailable)?;
        let newest: Option<i64> = connection.query_row(
            "SELECT MAX(emitted_at) FROM workflow_outbox WHERE run_id = ?1",
            [run_id],
            |row| row.get(0),
        )?;
        Ok(newest
            .and_then(|secs| u64::try_from(secs).ok())
            .map_or(0, |secs| (secs + 1) * 1000))
    }

    /// The current secrets of the organisation and of `owner`, ready to mask with. Read at
    /// every call; the prepared set is used again while the stored rows are the same. No
    /// secret is marked as used. Blocking: see [`live_patterns`].
    fn read_live_patterns(&self, owner: &str) -> Result<Arc<StreamPatterns>, SecretsUnreadable> {
        let vault = self.host_vault().ok_or(SecretsUnreadable)?;
        let rows = vault.masking_rows(owner).map_err(|_| SecretsUnreadable)?;
        let hash = hash_rows(&rows);
        if let Some(patterns) = self.live.kept_patterns(&hash) {
            return Ok(patterns);
        }
        let values = vault.masking_values(&rows).map_err(|_| SecretsUnreadable)?;
        let values: Vec<&[u8]> = values
            .iter()
            .map(|v| v.expose_secret().as_bytes())
            .collect();
        let patterns = Arc::new(StreamPatterns::new(&values).ok_or(SecretsUnreadable)?);
        self.live.keep_patterns(hash, patterns.clone());
        Ok(patterns)
    }
}

/// [`SqliteWorkflowStore::read_live_patterns`], off the async threads.
pub(crate) async fn live_patterns(
    store: Arc<SqliteWorkflowStore>,
    owner: String,
) -> Result<Arc<StreamPatterns>, SecretsUnreadable> {
    tokio::task::spawn_blocking(move || store.read_live_patterns(&owner))
        .await
        .unwrap_or(Err(SecretsUnreadable))
}

#[cfg(test)]
mod tests;
