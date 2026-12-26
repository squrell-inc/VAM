//! The live event stream behind `GET /v1/stream` (task board TB4, TB-R39 to R46).
//!
//! One feed per open connection. It reads the outbox of the caller's own runs, in sequence
//! order, from one cursor: a resume is the same read as the live tail, so there is no seam where
//! an event could be missed or sent twice. The feed is pulled by the HTTP body, so a client that
//! does not read costs no memory: when it comes back and more than [`MAX_REPLAY_EVENTS`] events
//! are waiting (or the first is older than [`MAX_REPLAY_AGE_SECS`]) it gets one `stream.reset`
//! and the backlog is dropped.
//!
//! Rules this module keeps:
//!
//! - **Own runs only.** Every read joins `runs` and keeps rows whose `owner_user_id` is the
//!   caller's, and drops runs of a shared App (their end users' work, never a person's own
//!   chat). The caller's id comes from the authenticated key, never from the request.
//! - **Id is the outbox sequence.** A resume names the last sequence the client saw; the feed
//!   sends the caller's events after it, once each, in order.
//! - **Hints are live only.** `notifications.changed` has no id and is never replayed.
//! - **The token is checked again** before every frame is sent after the open (an event, a
//!   reset, a hint or a heartbeat), frames already waiting in the queue included; a revoked,
//!   expired, narrowed or re-owned token ends the stream and drops what was waiting.
//! - **The outbox is read in slices** of at most [`SCAN_SPAN`] sequences, each under its own
//!   store lock, so a fresh `after=0` on a long outbox never holds the store for the whole scan.
//! - **At most [`MAX_STREAMS_PER_PERSON`] streams per person**; opening one more closes the
//!   oldest.
//! - **Live answer text** (`reply.delta`) comes from memory, not the outbox: no id, no replay.
//!   The `live` module says in which order it is sent and what is checked first.

use std::collections::{HashMap, VecDeque};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use bytes::Bytes;
use rusqlite::params;
use serde_json::{json, Value};
use tokio::sync::watch;
use tokio::time::Instant;

use crate::error::OrchestratorError;
use crate::live_reply::LiveReply;
use crate::workflow::SqliteWorkflowStore;

mod live;

/// Most events a resume may replay; more is one `stream.reset` (TB-R42).
pub const MAX_REPLAY_EVENTS: usize = 1_000;
/// Oldest event a resume may replay, in seconds (24 h); older is one `stream.reset` (TB-R42).
pub const MAX_REPLAY_AGE_SECS: i64 = 24 * 60 * 60;
/// A comment line goes out this often while a stream is open (TB-R44).
pub const HEARTBEAT: Duration = Duration::from_secs(20);
/// How often an idle feed looks at the outbox and the notification rows.
pub const POLL: Duration = Duration::from_millis(250);
/// Open streams a person may hold; the next one closes the oldest (TB-R45).
pub const MAX_STREAMS_PER_PERSON: usize = 4;
/// Rows read from the outbox at a time.
const BATCH: usize = 200;
/// Most outbox sequences one read looks at, whoever they belong to. A read that finds nothing of
/// the caller's in its slice moves the cursor to the end of the slice and reads the next one, so
/// the store lock is let go between slices.
pub(crate) const SCAN_SPAN: i64 = 5_000;

/// One frame of the stream.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Frame {
    /// A stored outbox event of the caller's run.
    Event {
        sequence: i64,
        event_type: String,
        run_id: String,
        payload: String,
    },
    /// The replay or the backlog was too long: reload with REST, then read on from `latest`.
    Reset { latest: i64 },
    /// A piece of the answer being written in the caller's run. Live only: no id.
    Reply {
        run_id: String,
        reply: u64,
        /// UTF-16 code units of the reply's live text before this piece.
        at: u64,
        text: LiveText,
    },
    /// One of the caller's notifications changed. Live only: no id.
    Notifications,
    /// A comment line.
    Heartbeat,
}

/// The words of a live piece. `Debug` shows their size only: they are never logged.
#[derive(Clone, PartialEq, Eq)]
pub struct LiveText(String);

impl std::fmt::Debug for LiveText {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "LiveText({} bytes)", self.0.len())
    }
}

impl Frame {
    /// The frame as the bytes of an SSE message.
    pub fn encode(&self) -> Bytes {
        let text = match self {
            Frame::Event {
                sequence,
                event_type,
                run_id,
                payload,
            } => {
                // The stored payload as JSON when it is JSON, else as one string.
                let payload = serde_json::from_str::<Value>(payload)
                    .unwrap_or_else(|_| Value::String(payload.clone()));
                let data = json!({ "runId": run_id, "payload": payload });
                format!(
                    "id: {sequence}\nevent: {}\ndata: {data}\n\n",
                    one_line(event_type)
                )
            }
            Frame::Reset { latest } => {
                format!("id: {latest}\nevent: stream.reset\ndata: {{\"latest\":{latest}}}\n\n")
            }
            Frame::Reply {
                run_id,
                reply,
                at,
                text,
            } => {
                let data = json!({
                    "runId": run_id,
                    "payload": { "reply": reply, "at": at, "text": text.0 },
                });
                format!("event: reply.delta\ndata: {data}\n\n")
            }
            Frame::Notifications => "event: notifications.changed\ndata: {}\n\n".to_string(),
            Frame::Heartbeat => ": keep-alive\n\n".to_string(),
        };
        Bytes::from(text)
    }
}

/// An event name must stay on one line.
fn one_line(s: &str) -> String {
    s.chars().filter(|c| *c != '\n' && *c != '\r').collect()
}

/// A stored outbox row of the caller's run.
#[derive(Debug, Clone)]
pub(crate) struct Row {
    pub sequence: i64,
    pub run_id: String,
    pub event_type: String,
    pub payload: String,
    /// Unix seconds the row was written; `None` for a row older than the column.
    pub emitted_at: Option<i64>,
}

/// What one read of the outbox found.
#[derive(Debug)]
pub(crate) struct Fetched {
    pub rows: Vec<Row>,
    /// The highest sequence in the whole outbox when the rows were read (same lock).
    pub latest: i64,
    /// Every sequence up to here was looked at: when fewer than `limit` rows came back, none of
    /// the caller's events up to this sequence is missing from them.
    pub scanned_to: i64,
}

/// Adds `workflow_outbox.emitted_at`, set by a trigger on insert, so a resume can tell how old
/// the events it would replay are. Rows written before the column read as old (`NULL`).
pub(crate) fn initialize_schema(
    connection: &rusqlite::Connection,
) -> Result<(), OrchestratorError> {
    let has_column: bool = connection
        .prepare("SELECT 1 FROM pragma_table_info('workflow_outbox') WHERE name = 'emitted_at'")?
        .exists([])?;
    if !has_column {
        connection.execute(
            "ALTER TABLE workflow_outbox ADD COLUMN emitted_at INTEGER",
            [],
        )?;
    }
    connection.execute_batch(
        "CREATE TRIGGER IF NOT EXISTS workflow_outbox_emitted_at
         AFTER INSERT ON workflow_outbox
         WHEN NEW.emitted_at IS NULL
         BEGIN
             UPDATE workflow_outbox
                SET emitted_at = CAST(strftime('%s', 'now') AS INTEGER)
              WHERE sequence = NEW.sequence;
         END;",
    )?;
    Ok(())
}

fn now_secs() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

/// The rows a person may see: their own runs, and not a shared App's (those are its end users').
const OWN_RUNS: &str = "FROM workflow_outbox o JOIN runs r ON r.run_id = o.run_id
     WHERE o.sequence > ?1 AND r.owner_user_id = ?2
       AND NOT EXISTS (SELECT 1 FROM apps a WHERE a.app_id = r.app_id AND a.kind = 'shared')";

impl SqliteWorkflowStore {
    /// The highest outbox sequence (0 when empty).
    pub fn stream_latest_sequence(&self) -> Result<i64, OrchestratorError> {
        let connection = self
            .connection
            .lock()
            .map_err(|_| OrchestratorError::StorageUnavailable)?;
        Ok(connection.query_row(
            "SELECT COALESCE(MAX(sequence), 0) FROM workflow_outbox",
            [],
            |r| r.get(0),
        )?)
    }

    /// Up to `limit` of `user`'s events after `after`, oldest first, looking at no more than
    /// [`SCAN_SPAN`] sequences, and the outbox's highest sequence read under the same lock. `user` is an owner id from an authenticated key.
    pub(crate) fn stream_fetch(
        &self,
        user: &str,
        after: i64,
        limit: usize,
    ) -> Result<Fetched, OrchestratorError> {
        let connection = self
            .connection
            .lock()
            .map_err(|_| OrchestratorError::StorageUnavailable)?;
        let latest: i64 = connection.query_row(
            "SELECT COALESCE(MAX(sequence), 0) FROM workflow_outbox",
            [],
            |r| r.get(0),
        )?;
        let mut stmt = connection.prepare(&format!(
            "SELECT o.sequence, o.run_id, o.event_type, o.payload, o.emitted_at {OWN_RUNS}
               AND o.sequence <= ?4
             ORDER BY o.sequence ASC LIMIT ?3"
        ))?;
        let scanned_to = after.saturating_add(SCAN_SPAN).min(latest).max(after);
        let rows = stmt
            .query_map(params![after, user, limit as i64, scanned_to], |row| {
                Ok(Row {
                    sequence: row.get(0)?,
                    run_id: row.get(1)?,
                    event_type: row.get(2)?,
                    payload: row.get(3)?,
                    emitted_at: row.get(4)?,
                })
            })?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(Fetched {
            rows,
            latest,
            scanned_to,
        })
    }

    /// How many of `user`'s events lie after `after`, counted up to `cap`.
    pub(crate) fn stream_count_after(
        &self,
        user: &str,
        after: i64,
        cap: usize,
    ) -> Result<usize, OrchestratorError> {
        let connection = self
            .connection
            .lock()
            .map_err(|_| OrchestratorError::StorageUnavailable)?;
        let n: i64 = connection.query_row(
            &format!("SELECT COUNT(*) FROM (SELECT 1 {OWN_RUNS} ORDER BY o.sequence ASC LIMIT ?3)"),
            params![after, user, cap as i64],
            |r| r.get(0),
        )?;
        Ok(usize::try_from(n).unwrap_or(0))
    }

    /// A value that changes when one of `user`'s notifications is created, read, acted on,
    /// resolved or pruned. Read only: it marks nothing as shown.
    pub(crate) fn stream_notification_fingerprint(
        &self,
        user: &str,
    ) -> Result<String, OrchestratorError> {
        let connection = self
            .connection
            .lock()
            .map_err(|_| OrchestratorError::StorageUnavailable)?;
        let (total, read, resolved, updated, count): (i64, i64, i64, i64, i64) = connection
            .query_row(
                "SELECT COUNT(*),
                        COALESCE(SUM(read_at IS NOT NULL), 0),
                        COALESCE(SUM(resolved_at IS NOT NULL), 0),
                        COALESCE(MAX(updated_at), 0),
                        COALESCE(SUM(count), 0)
                 FROM notifications WHERE user_id = ?1",
                [user],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
            )?;
        Ok(format!("{total}-{read}-{resolved}-{updated}-{count}"))
    }
}

/// A person's open streams, oldest first: id and the signal that closes it.
type OpenList = Vec<(u64, watch::Sender<bool>)>;

/// The open streams of each person, so the fifth closes the oldest (TB-R45).
#[derive(Default)]
pub struct Streams {
    open: Mutex<HashMap<String, OpenList>>,
    next_id: AtomicU64,
}

impl Streams {
    /// Registers a stream for `user`. When `user` already holds [`MAX_STREAMS_PER_PERSON`], the
    /// oldest is told to close and forgotten first.
    pub fn open(self: &Arc<Self>, user: &str) -> Slot {
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        let (tx, rx) = watch::channel(false);
        let mut open = self.open.lock().unwrap_or_else(|e| e.into_inner());
        let list = open.entry(user.to_string()).or_default();
        while list.len() >= MAX_STREAMS_PER_PERSON {
            let (_, oldest) = list.remove(0);
            let _ = oldest.send(true);
        }
        list.push((id, tx));
        Slot {
            streams: self.clone(),
            user: user.to_string(),
            id,
            rx,
        }
    }

    /// Streams `user` holds open now.
    pub fn count(&self, user: &str) -> usize {
        let open = self.open.lock().unwrap_or_else(|e| e.into_inner());
        open.get(user).map_or(0, Vec::len)
    }

    fn close(&self, user: &str, id: u64) {
        let mut open = self.open.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(list) = open.get_mut(user) {
            list.retain(|(i, _)| *i != id);
            if list.is_empty() {
                open.remove(user);
            }
        }
    }
}

/// One open stream's place in [`Streams`]; dropping it frees the place.
pub struct Slot {
    streams: Arc<Streams>,
    user: String,
    id: u64,
    rx: watch::Receiver<bool>,
}

impl Slot {
    fn is_cancelled(&self) -> bool {
        *self.rx.borrow()
    }

    /// Resolves when this stream was closed to make room for a newer one.
    async fn cancelled(&mut self) {
        // A dropped sender means the registry let go of this stream: closed as well.
        let _ = self.rx.wait_for(|closed| *closed).await;
    }
}

impl Drop for Slot {
    fn drop(&mut self) {
        self.streams.close(&self.user, self.id);
    }
}

/// Whether the credential that opened the stream still holds (same person, still allowed).
pub type StillValid = Box<dyn FnMut() -> bool + Send>;

/// One connection's reader of the outbox.
pub struct Feed {
    store: Arc<SqliteWorkflowStore>,
    user: String,
    /// Every event of `user` at or below this sequence has been sent or skipped on purpose.
    cursor: i64,
    queue: VecDeque<Queued>,
    /// Where this connection is in each run's live text.
    live: HashMap<String, live::Reading>,
    /// The next look waits until here: live text goes out once per [`POLL`], not as fast as
    /// the model writes it.
    rest_until: Option<Instant>,
    notifications: String,
    last_beat: Instant,
    slot: Slot,
    valid: StillValid,
}

enum Fill {
    /// Frames were queued.
    Queued,
    /// Nothing of the caller's in the slice that was read, and more outbox lies beyond it.
    More,
    /// Caught up with the outbox; nothing to send.
    Idle,
    Ended,
}

/// A frame waiting to go out; a live piece with the reply it came from.
struct Queued {
    frame: Frame,
    reply: Option<Arc<LiveReply>>,
}

impl From<Frame> for Queued {
    fn from(frame: Frame) -> Self {
        Queued { frame, reply: None }
    }
}

impl Feed {
    /// Opens a feed for `user`. `resume` is the last sequence the client saw; `None` starts at
    /// the end of the outbox (live only). A resume point beyond the end of the outbox (a client
    /// from before a restore, or a made-up id) is answered with one `stream.reset`.
    pub fn open(
        store: Arc<SqliteWorkflowStore>,
        user: &str,
        resume: Option<i64>,
        valid: StillValid,
    ) -> Result<Feed, OrchestratorError> {
        let latest = store.stream_latest_sequence()?;
        let notifications = store.stream_notification_fingerprint(user)?;
        let slot = store.streams.open(user);
        let live = live::at_open(&store, user);
        let mut queue = VecDeque::new();
        let cursor = match resume {
            Some(after) if after > latest => {
                queue.push_back(Frame::Reset { latest }.into());
                latest
            }
            Some(after) => after.max(0),
            None => latest,
        };
        Ok(Feed {
            store,
            user: user.to_string(),
            cursor,
            queue,
            live,
            rest_until: None,
            notifications,
            last_beat: Instant::now(),
            slot,
            valid,
        })
    }

    /// The next frame, waiting for one; `None` when the stream is over (closed for a newer
    /// one, the token no longer holds, or the store failed).
    pub async fn next(&mut self) -> Option<Frame> {
        loop {
            if self.slot.is_cancelled() {
                return None;
            }
            if let Some(Queued { frame, reply }) = self.queue.pop_front() {
                // A live piece is checked again against its reply and its run.
                if let Some(reply) = reply {
                    if !self.may_still_send(&frame, &reply) {
                        continue;
                    }
                }
                // Nothing leaves before the credential is checked again, however long the
                // frame has waited in the queue.
                if !(self.valid)() {
                    self.queue.clear();
                    return None;
                }
                return Some(frame);
            }
            let rest = self.rest_until.take().filter(|at| *at > Instant::now());
            if rest.is_none() {
                let writing = self.mask_new_text().await;
                match self.fill(&writing) {
                    Fill::Ended => return None,
                    Fill::Queued => continue,
                    Fill::More => {
                        // Let go of the thread between slices of a long outbox.
                        tokio::task::yield_now().await;
                        continue;
                    }
                    Fill::Idle => {}
                }
            }
            let beat_at = self.last_beat + HEARTBEAT;
            let wake = rest.unwrap_or_else(|| Instant::now() + POLL).min(beat_at);
            tokio::select! {
                _ = self.slot.cancelled() => return None,
                _ = tokio::time::sleep_until(wake) => {}
            }
            if Instant::now() >= beat_at {
                self.last_beat = Instant::now();
                if !(self.valid)() {
                    return None;
                }
                return Some(Frame::Heartbeat);
            }
        }
    }

    /// Reads what is new for the caller into the queue: the outbox first, then live memory,
    /// so that the reply which asked for a stored event is already complete when the event
    /// is read. `writing` is what [`Self::mask_new_text`] saw before this look.
    fn fill(&mut self, writing: &live::Writing) -> Fill {
        let fetched = match self.store.stream_fetch(&self.user, self.cursor, BATCH) {
            Ok(f) => f,
            Err(e) => {
                tracing::warn!("stream read failed, closing it: {e}");
                return Fill::Ended;
            }
        };
        let mut frames: Vec<Queued> = Vec::new();
        let mut reset = false;
        let full = fetched.rows.len() >= BATCH;
        let mut next_cursor = self.cursor;
        if let Some(first) = fetched.rows.first() {
            let too_old = first
                .emitted_at
                .is_none_or(|at| at < now_secs() - MAX_REPLAY_AGE_SECS);
            let too_many = full
                && self
                    .store
                    .stream_count_after(&self.user, self.cursor, MAX_REPLAY_EVENTS + 1)
                    .map(|n| n > MAX_REPLAY_EVENTS)
                    // A count that cannot be read is treated as too many: reset, never guess.
                    .unwrap_or(true);
            if too_old || too_many {
                reset = true;
                next_cursor = fetched.latest;
            } else {
                for row in &fetched.rows {
                    frames.push(
                        Frame::Event {
                            sequence: row.sequence,
                            event_type: row.event_type.clone(),
                            run_id: row.run_id.clone(),
                            payload: row.payload.clone(),
                        }
                        .into(),
                    );
                    next_cursor = row.sequence;
                }
                if !full {
                    // Nothing of the caller's is left up to the end of the slice: do not scan
                    // it again.
                    next_cursor = next_cursor.max(fetched.scanned_to);
                }
            }
        } else {
            next_cursor = next_cursor.max(fetched.scanned_to);
        }
        match self.store.stream_notification_fingerprint(&self.user) {
            Ok(fp) if fp != self.notifications => {
                self.notifications = fp;
                frames.push(Frame::Notifications.into());
            }
            Ok(_) => {}
            Err(e) => tracing::warn!("stream notification read failed: {e}"),
        }
        self.cursor = next_cursor;
        let caught_up = next_cursor >= fetched.latest;
        if reset {
            // The client drops what it has: each run's newest reply goes again, from 0.
            self.live = live::at_open(&self.store, &self.user);
            self.queue.push_back(
                Frame::Reset {
                    latest: fetched.latest,
                }
                .into(),
            );
        }
        // The rest of finished replies, the stored events, then the reply still being
        // written, once no stored event is left to read (LS-R15).
        let (finished, open) = self.live_pieces(writing, caught_up);
        if caught_up && !(finished.is_empty() && open.is_empty()) {
            self.rest_until = Some(Instant::now() + POLL);
        }
        self.queue.extend(finished);
        self.queue.extend(frames);
        self.queue.extend(open);
        if !self.queue.is_empty() {
            Fill::Queued
        } else if caught_up {
            Fill::Idle
        } else {
            Fill::More
        }
    }
}

#[cfg(test)]
mod tests;
