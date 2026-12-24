//! Whose words drive a run: the firm rule for saved tool choices.
//!
//! A saved choice counts only while the words may be the owner's. This is a security boundary: a
//! wrong "clear" lets a tool run on somebody else's words, so anything missing, unreadable or
//! unknown is "could not check".
//!
//! A pause is lasting. It is written for the chat and the run, moves only from clear to a cause,
//! and nothing takes it back. A missing row never means clear: a run is clear only when it was
//! screened before it was dispatched.

use std::collections::{HashMap, HashSet};
use std::sync::{Mutex, MutexGuard};

use rusqlite::{params, Connection, OptionalExtension};

use crate::error::OrchestratorError;
use crate::workflow::SqliteWorkflowStore;

/// The longest chain of continued threads that is followed.
const MAX_CHAT_CHAIN: usize = 8;

/// Why the words may not be the owner's. The order is the order of precedence.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Cause {
    SharedApp,
    Colleague,
    OutsideTrigger,
    SuspiciousText,
}

/// What could not be checked.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Unchecked {
    NoBoundRun,
    NotScreened,
    /// The run, or a run it comes from.
    Run,
    Source,
    UnknownSource,
    App,
    Thread,
    /// An earlier run of the chat.
    History,
    /// The grant of the owner's own schedule.
    Grant,
    Workspace,
    MarkNotSaved,
    Store,
}

/// Runs that nobody typed and that are no one else's words either. Never clear.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NotCounted {
    CardRefresh,
    StoredCall,
    PageButtonRun,
}

/// Proof that one run was checked and is clear. Only [`check_session`] makes one.
#[derive(Debug, PartialEq, Eq)]
pub struct Clear {
    #[allow(dead_code, reason = "says which run the proof is for")]
    run_id: String,
    workspace: String,
}

impl Clear {
    /// The workspace whose saved choices this run may use.
    #[allow(dead_code, reason = "no call uses a saved choice yet")]
    pub(crate) fn workspace(&self) -> &str {
        &self.workspace
    }
}

#[derive(Debug, PartialEq, Eq)]
pub enum Verdict {
    Clear(Clear),
    Paused(Cause),
    CouldNotCheck(Unchecked),
    NotCounted(NotCounted),
}

impl Verdict {
    /// What a released card says when saved choices are paused.
    pub fn card_reason(&self) -> Option<&'static str> {
        Some(match self {
            Verdict::Clear(_) | Verdict::NotCounted(_) => return None,
            Verdict::Paused(Cause::SharedApp) => "shared App: asks every time",
            Verdict::Paused(Cause::OutsideTrigger) => {
                "started by an outside trigger: asks every time"
            }
            Verdict::Paused(Cause::Colleague) => {
                "a colleague's words are in this chat: asks every time"
            }
            Verdict::Paused(Cause::SuspiciousText) => {
                "suspicious text in this chat: asks every time, a new chat starts clean"
            }
            Verdict::CouldNotCheck(_) => {
                "could not check whose words are in this chat: asks every time"
            }
        })
    }
}

/// A stored pause. A known cause is stronger than "unchecked".
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Mark {
    Unchecked,
    Paused(Cause),
}

impl Mark {
    fn text(self) -> &'static str {
        match self {
            Mark::Unchecked => "unchecked",
            Mark::Paused(Cause::SharedApp) => "shared_app",
            Mark::Paused(Cause::Colleague) => "colleague",
            Mark::Paused(Cause::OutsideTrigger) => "trigger",
            Mark::Paused(Cause::SuspiciousText) => "suspicious",
        }
    }

    fn stronger(self, other: Mark) -> Mark {
        match (self, other) {
            (Mark::Paused(a), Mark::Paused(b)) => Mark::Paused(a.min(b)),
            (Mark::Paused(a), Mark::Unchecked) => Mark::Paused(a),
            (Mark::Unchecked, other) => other,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
enum MarkKey {
    Chat {
        space: String,
        thread: String,
    },
    Run(String),
    /// A flag whose run or chat could not be read; it is resolved again on each retry.
    Session(String),
}

/// Marks that are not in the database yet. A mark is put here before it is written and taken out
/// only once the write succeeded, so a check never misses one that failed to save.
#[derive(Debug, Default)]
pub(crate) struct UnsavedMarks(Mutex<HashMap<MarkKey, Mark>>);

impl UnsavedMarks {
    fn lock(&self) -> MutexGuard<'_, HashMap<MarkKey, Mark>> {
        // Every change is a single insert or remove, so a poisoned map is still whole.
        self.0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    fn put(&self, key: MarkKey, mark: Mark) {
        let mut marks = self.lock();
        let kept = marks.get(&key).map_or(mark, |old| old.stronger(mark));
        marks.insert(key, kept);
    }

    /// Takes `key` out, unless a stronger mark arrived since `mark` was read.
    fn saved(&self, key: &MarkKey, mark: Mark) {
        let mut marks = self.lock();
        if marks.get(key) == Some(&mark) {
            marks.remove(key);
        }
    }

    /// Whether a mark for one of these is still waiting to be written.
    fn holds<'a>(
        &self,
        session_id: Option<&str>,
        mut run_ids: impl Iterator<Item = &'a str>,
        chats: &[(String, String)],
    ) -> bool {
        let marks = self.lock();
        session_id.is_some_and(|id| marks.contains_key(&MarkKey::Session(id.to_string())))
            || run_ids.any(|id| marks.contains_key(&MarkKey::Run(id.to_string())))
            || chats.iter().any(|(space, thread)| {
                marks.contains_key(&MarkKey::Chat {
                    space: space.clone(),
                    thread: thread.clone(),
                })
            })
    }
}

pub(crate) fn initialize_schema(connection: &Connection) -> Result<(), OrchestratorError> {
    // `chat`: key1 = space, key2 = thread, only when paused. `run`: key1 = run; `grant`: key1 =
    // key id. An empty cause on a run or grant means screened and clear.
    connection.execute_batch(
        "CREATE TABLE IF NOT EXISTS paused_marks (
            kind TEXT NOT NULL CHECK (kind IN ('chat','run','grant')),
            key1 TEXT NOT NULL,
            key2 TEXT NOT NULL DEFAULT '',
            cause TEXT NOT NULL,
            marked_at INTEGER NOT NULL,
            PRIMARY KEY (kind, key1, key2)
        );",
    )?;
    Ok(())
}

/// Everything known against one run.
#[derive(Debug, Default)]
struct Findings {
    cause: Option<Cause>,
    doubt: Option<Unchecked>,
    /// The run's chat first, then the chats it continues.
    chats: Vec<(String, String)>,
}

impl Findings {
    fn cause(&mut self, cause: Cause) {
        self.cause = Some(self.cause.map_or(cause, |old| old.min(cause)));
    }

    fn doubt(&mut self, doubt: Unchecked) {
        self.doubt.get_or_insert(doubt);
    }

    /// Reads a stored cause. `unchecked` is the doubt for a mark that says so.
    fn mark(&mut self, text: &str, unchecked: Unchecked) {
        match text {
            "" => {}
            "shared_app" => self.cause(Cause::SharedApp),
            "colleague" => self.cause(Cause::Colleague),
            "trigger" => self.cause(Cause::OutsideTrigger),
            "suspicious" => self.cause(Cause::SuspiciousText),
            "unchecked" => self.doubt(unchecked),
            _ => self.doubt(Unchecked::History),
        }
    }

    /// What to write down, `None` when nothing is against the run.
    fn pause(&self) -> Option<Mark> {
        match (self.cause, self.doubt) {
            (Some(cause), _) => Some(Mark::Paused(cause)),
            (None, Some(_)) => Some(Mark::Unchecked),
            (None, None) => None,
        }
    }
}

enum Origin {
    Owner,
    Paused(Cause),
    Unchecked(Unchecked),
    NotCounted(NotCounted),
}

/// What a `runs.source` value says. Sources are written by the host, never by a guest.
fn classify(run_id: &str, source: Option<&str>) -> Origin {
    let Some(source) = source else {
        return if run_id.starts_with(crate::outside_action_confirm::SYSTEM_RUN_PREFIX) {
            Origin::NotCounted(NotCounted::PageButtonRun)
        } else {
            Origin::Owner
        };
    };
    let is = |prefix: &str| source.starts_with(prefix);
    if source == crate::delegation::SCHEDULE_RUN_SOURCE {
        // The owner's own schedule, but what made it is not tracked yet.
        Origin::Unchecked(Unchecked::Grant)
    } else if is("broker:") {
        Origin::Paused(Cause::OutsideTrigger)
    } else if is(crate::delegation::DELEGATE_SOURCE_PREFIX)
        || is(crate::delegation::REPORT_SOURCE_PREFIX)
        || is(crate::background::SOURCE_PREFIX)
    {
        // The runs these come from are not followed yet.
        Origin::Unchecked(Unchecked::Run)
    } else if is(crate::requests::REQUEST_SOURCE_PREFIX) {
        Origin::Paused(Cause::Colleague)
    } else if is(crate::card_refresh::SOURCE_PREFIX) {
        Origin::NotCounted(NotCounted::CardRefresh)
    } else if is(crate::host_session::RUN_SOURCE_PREFIX) {
        Origin::NotCounted(NotCounted::StoredCall)
    } else {
        Origin::Unchecked(Unchecked::UnknownSource)
    }
}

/// Adds what the run's own source says; `Some` when such runs are not counted at all.
fn judge_source(conn: &Connection, run_id: &str, found: &mut Findings) -> Option<NotCounted> {
    let source = conn
        .query_row(
            "SELECT source FROM runs WHERE run_id = ?1",
            [run_id],
            |row| row.get::<_, Option<String>>(0),
        )
        .optional();
    match source {
        Ok(Some(source)) => match classify(run_id, source.as_deref()) {
            Origin::Owner => {}
            Origin::Paused(cause) => found.cause(cause),
            Origin::Unchecked(doubt) => found.doubt(doubt),
            Origin::NotCounted(kind) => return Some(kind),
        },
        Ok(None) => found.doubt(Unchecked::Run),
        Err(_) => found.doubt(Unchecked::Source),
    }
    None
}

/// An App row's kind, as joined to a run or a Space that names `app_id`.
fn judge_app(app_id: Option<&str>, kind: Option<&str>, found: &mut Findings) {
    match (app_id, kind) {
        (None, _) | (Some(_), Some("personal")) => {}
        (Some(_), Some("shared")) => found.cause(Cause::SharedApp),
        (Some(_), _) => found.doubt(Unchecked::App),
    }
}

fn judge_run_app(conn: &Connection, run_id: &str, found: &mut Findings) {
    let row = conn.query_row(
        "SELECT r.app_id, a.kind FROM runs r LEFT JOIN apps a ON a.app_id = r.app_id \
         WHERE r.run_id = ?1",
        [run_id],
        |row| {
            Ok((
                row.get::<_, Option<String>>(0)?,
                row.get::<_, Option<String>>(1)?,
            ))
        },
    );
    match row {
        Ok((app_id, kind)) => judge_app(app_id.as_deref(), kind.as_deref(), found),
        Err(_) => found.doubt(Unchecked::App),
    }
}

/// The strict flagged-text read: an error is not "clean".
fn judge_flagged(conn: &Connection, run_id: &str, found: &mut Findings) {
    let flagged = conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM workflow_outbox WHERE run_id = ?1 AND event_type = ?2)",
        params![run_id, crate::host_tools::EVENT_VENDOR_TEXT_FLAGGED],
        |row| row.get::<_, bool>(0),
    );
    match flagged {
        Ok(false) => {}
        Ok(true) => found.cause(Cause::SuspiciousText),
        Err(_) => found.doubt(Unchecked::Store),
    }
}

fn stored_mark(
    conn: &Connection,
    kind: &str,
    key1: &str,
    key2: &str,
) -> rusqlite::Result<Option<String>> {
    conn.query_row(
        "SELECT cause FROM paused_marks WHERE kind = ?1 AND key1 = ?2 AND key2 = ?3",
        params![kind, key1, key2],
        |row| row.get(0),
    )
    .optional()
}

/// The `(space, thread)` of the run's own stored spec; `None` when it names no chat.
fn chat_of_run(
    conn: &Connection,
    run_id: &str,
) -> Result<Option<(String, String)>, OrchestratorError> {
    let spec: Option<String> = conn
        .query_row(
            "SELECT spec_json FROM runs WHERE run_id = ?1",
            [run_id],
            |row| row.get(0),
        )
        .optional()?
        .flatten();
    let Some(spec) = spec else {
        return Ok(None);
    };
    let spec = vam_spec::encoding::json_to_proto::<vam_spec::v1::RunSpec>("vam.v1.RunSpec", &spec)
        .map_err(OrchestratorError::InvalidContract)?;
    Ok((!spec.space_id.is_empty() && !spec.thread_id.is_empty())
        .then_some((spec.space_id, spec.thread_id)))
}

/// The Space, the thread and the threads it continues.
fn judge_chat(conn: &Connection, run_id: &str, space: &str, thread: &str, found: &mut Findings) {
    let row = conn.query_row(
        "SELECT s.owner_user_id, s.hidden_for_job, s.app_id, a.kind, \
                (SELECT owner_user_id FROM runs WHERE run_id = ?2) \
         FROM spaces s LEFT JOIN apps a ON a.app_id = s.app_id WHERE s.space_id = ?1",
        params![space, run_id],
        |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, Option<String>>(1)?,
                row.get::<_, Option<String>>(2)?,
                row.get::<_, Option<String>>(3)?,
                row.get::<_, Option<String>>(4)?,
            ))
        },
    );
    match row {
        Ok((space_owner, hidden_for_job, app_id, kind, run_owner)) => {
            judge_app(app_id.as_deref(), kind.as_deref(), found);
            let run_owner = run_owner.unwrap_or_default();
            // A job's hidden copy uses the main workspace's choices, which is not looked up yet.
            if hidden_for_job.is_some() || space_owner != crate::owner::resolved_owner(&run_owner) {
                found.doubt(Unchecked::Workspace);
            }
        }
        Err(_) => found.doubt(Unchecked::Workspace),
    }

    let mut current = thread.to_string();
    let mut visited = HashSet::new();
    loop {
        if visited.len() >= MAX_CHAT_CHAIN || !visited.insert(current.clone()) {
            found.doubt(Unchecked::Thread);
            return;
        }
        let continued = !found.chats.is_empty();
        found.chats.push((space.to_string(), current.clone()));
        match stored_mark(conn, "chat", space, &current) {
            Ok(Some(cause)) => found.mark(&cause, Unchecked::History),
            // An earlier thread with no mark was not necessarily clean: its runs are not read.
            Ok(None) if continued => found.doubt(Unchecked::Thread),
            Ok(None) => {}
            Err(_) => found.doubt(Unchecked::Store),
        }
        let row = conn.query_row(
            "SELECT origin_kind, origin_request_id, parent_thread FROM threads \
             WHERE space_id = ?1 AND thread_id = ?2",
            params![space, current],
            |row| {
                Ok((
                    row.get::<_, Option<String>>(0)?,
                    row.get::<_, Option<String>>(1)?,
                    row.get::<_, Option<String>>(2)?,
                ))
            },
        );
        let Ok((origin_kind, origin_request, parent)) = row else {
            found.doubt(Unchecked::Thread);
            return;
        };
        if origin_request.is_some()
            || origin_kind.as_deref() == Some(crate::spaces::OriginKind::Request.as_str())
        {
            found.cause(Cause::Colleague);
        }
        match parent {
            Some(parent) => current = parent,
            None => return,
        }
    }
}

/// The run itself and its chat, not its own run mark.
fn judge_run(conn: &Connection, run_id: &str) -> Result<Findings, NotCounted> {
    let mut found = Findings::default();
    if let Some(kind) = judge_source(conn, run_id, &mut found) {
        return Err(kind);
    }
    judge_run_app(conn, run_id, &mut found);
    judge_flagged(conn, run_id, &mut found);
    match chat_of_run(conn, run_id) {
        Ok(Some((space, thread))) => judge_chat(conn, run_id, &space, &thread, &mut found),
        Ok(None) => found.doubt(Unchecked::Thread),
        Err(_) => found.doubt(Unchecked::Run),
    }
    Ok(found)
}

/// An earlier run whose words are in the history: its mark, or for a run from before marks were
/// kept, its source and App. Its flagged text counts either way.
fn judge_seen(conn: &Connection, run_id: &str, found: &mut Findings) {
    if run_id.is_empty() {
        found.doubt(Unchecked::History);
        return;
    }
    match stored_mark(conn, "run", run_id, "") {
        Ok(Some(cause)) => found.mark(&cause, Unchecked::History),
        Ok(None) => {
            // A run nobody typed adds no one else's words.
            if judge_source(conn, run_id, found).is_none() {
                judge_run_app(conn, run_id, found);
            }
        }
        Err(_) => found.doubt(Unchecked::History),
    }
    judge_flagged(conn, run_id, found);
}

fn write_mark(
    store: &SqliteWorkflowStore,
    kind: &str,
    key1: &str,
    key2: &str,
    cause: &str,
) -> Result<(), OrchestratorError> {
    let connection = store
        .connection
        .lock()
        .map_err(|_| OrchestratorError::StorageUnavailable)?;
    // Only from clear to a cause: a pause is never lifted or replaced.
    connection.execute(
        "INSERT INTO paused_marks (kind, key1, key2, cause, marked_at) \
         VALUES (?1, ?2, ?3, ?4, ?5) \
         ON CONFLICT (kind, key1, key2) DO UPDATE SET cause = excluded.cause \
         WHERE paused_marks.cause = ''",
        params![kind, key1, key2, cause, crate::spaces::now()],
    )?;
    Ok(())
}

/// The run bound to the session. Never the lease's run, which the guest echoes.
fn bound_run(conn: &Connection, session_id: &str) -> rusqlite::Result<Option<String>> {
    if session_id.is_empty() {
        return Ok(None);
    }
    conn.query_row(
        "SELECT run_id FROM runs WHERE session_id = ?1 ORDER BY rowid DESC LIMIT 1",
        [session_id],
        |row| row.get(0),
    )
    .optional()
}

/// Turns a session's unresolved flag into run and chat marks, once both can be read.
fn resolve_session_mark(store: &SqliteWorkflowStore, session_id: &str, mark: Mark) {
    let resolved = {
        let Ok(conn) = store.connection.lock() else {
            return;
        };
        match bound_run(&conn, session_id) {
            Ok(Some(run_id)) => chat_of_run(&conn, &run_id).ok().map(|chat| (run_id, chat)),
            _ => None,
        }
    };
    let Some((run_id, chat)) = resolved else {
        return;
    };
    let unsaved = &store.unsaved_marks;
    unsaved.put(MarkKey::Run(run_id), mark);
    if let Some((space, thread)) = chat {
        unsaved.put(MarkKey::Chat { space, thread }, mark);
    }
    unsaved.saved(&MarkKey::Session(session_id.to_string()), mark);
}

/// Writes every mark that is not saved yet. Called on each check and when a run ends.
pub(crate) fn retry_unsaved(store: &SqliteWorkflowStore) {
    let sessions: Vec<(String, Mark)> = store
        .unsaved_marks
        .lock()
        .iter()
        .filter_map(|(key, mark)| match key {
            MarkKey::Session(id) => Some((id.clone(), *mark)),
            _ => None,
        })
        .collect();
    for (session_id, mark) in sessions {
        resolve_session_mark(store, &session_id, mark);
    }
    let pending: Vec<(MarkKey, Mark)> = store
        .unsaved_marks
        .lock()
        .iter()
        .map(|(key, mark)| (key.clone(), *mark))
        .collect();
    for (key, mark) in pending {
        let written = match &key {
            MarkKey::Chat { space, thread } => {
                write_mark(store, "chat", space, thread, mark.text())
            }
            MarkKey::Run(run_id) => write_mark(store, "run", run_id, "", mark.text()),
            MarkKey::Session(_) => continue,
        };
        match written {
            Ok(()) => store.unsaved_marks.saved(&key, mark),
            Err(e) => tracing::error!("a paused mark was not saved, choices stay paused: {e}"),
        }
    }
}

/// Marks a run and its chat as paused.
fn pause(store: &SqliteWorkflowStore, run_id: &str, chat: Option<&(String, String)>, mark: Mark) {
    if let Some((space, thread)) = chat {
        store.unsaved_marks.put(
            MarkKey::Chat {
                space: space.clone(),
                thread: thread.clone(),
            },
            mark,
        );
    }
    store
        .unsaved_marks
        .put(MarkKey::Run(run_id.to_string()), mark);
    retry_unsaved(store);
}

/// Checks a run before it is dispatched and records the answer. `seen_runs` are the runs whose
/// words are in the history it is given; `history_whole` is false when some of that history could
/// not be read. A run with no record is "could not check" from then on.
pub(crate) fn screen_run(
    store: &SqliteWorkflowStore,
    run_id: &str,
    seen_runs: &[String],
    history_whole: bool,
) {
    if run_id.is_empty() {
        return;
    }
    retry_unsaved(store);
    let found = {
        let Ok(conn) = store.connection.lock() else {
            return;
        };
        let Ok(mut found) = judge_run(&conn, run_id) else {
            return;
        };
        for seen in seen_runs.iter().filter(|seen| *seen != run_id) {
            judge_seen(&conn, seen, &mut found);
        }
        if !history_whole {
            found.doubt(Unchecked::History);
        }
        let runs = seen_runs.iter().map(String::as_str).chain([run_id]);
        if store.unsaved_marks.holds(None, runs, &found.chats) {
            found.doubt(Unchecked::MarkNotSaved);
        }
        found
    };
    match found.pause() {
        Some(mark) => pause(store, run_id, found.chats.first(), mark),
        None => {
            // No retry for a clear record: without it the run reads as not screened.
            if let Err(e) = write_mark(store, "run", run_id, "", "") {
                tracing::warn!("run {run_id} was not recorded as screened: {e}");
            }
        }
    }
}

/// Text that matched an injection rule is about to reach the session's run. Marks the bound run
/// and its chat, and the lease's run too when it differs. Must return before the text is handed
/// back.
pub(crate) fn note_flagged(store: &SqliteWorkflowStore, session_id: &str, lease_run_id: &str) {
    let mark = Mark::Paused(Cause::SuspiciousText);
    let unresolved = || {
        store
            .unsaved_marks
            .put(MarkKey::Session(session_id.to_string()), mark);
    };
    let bound = match store.connection.lock() {
        Ok(conn) => bound_run(&conn, session_id).map_err(OrchestratorError::Database),
        Err(_) => Err(OrchestratorError::StorageUnavailable),
    };
    let bound = bound.unwrap_or_else(|_| {
        unresolved();
        None
    });
    let lease = Some(lease_run_id)
        .filter(|run| !run.is_empty() && bound.as_deref() != Some(*run))
        .map(str::to_string);
    for run_id in bound.iter().chain(lease.iter()) {
        let chat = match store.connection.lock() {
            Ok(conn) => chat_of_run(&conn, run_id),
            Err(_) => Err(OrchestratorError::StorageUnavailable),
        };
        let chat = chat.unwrap_or_else(|_| {
            unresolved();
            None
        });
        pause(store, run_id, chat.as_ref(), mark);
    }
    retry_unsaved(store);
}

/// Whether the session's run may use saved choices right now. Reads everything again on each
/// call, and writes down a pause it finds. Takes the store's connection: do not hold it.
pub(crate) fn check_session(store: &SqliteWorkflowStore, session_id: &str) -> Verdict {
    retry_unsaved(store);
    let (run_id, found) = {
        let Ok(conn) = store.connection.lock() else {
            return Verdict::CouldNotCheck(Unchecked::Store);
        };
        let run_id = match bound_run(&conn, session_id) {
            Ok(Some(run_id)) => run_id,
            Ok(None) => return Verdict::CouldNotCheck(Unchecked::NoBoundRun),
            Err(_) => return Verdict::CouldNotCheck(Unchecked::Store),
        };
        let mut found = match judge_run(&conn, &run_id) {
            Ok(found) => found,
            Err(kind) => return Verdict::NotCounted(kind),
        };
        let runs = [run_id.as_str()].into_iter();
        if store
            .unsaved_marks
            .holds(Some(session_id), runs, &found.chats)
        {
            found.doubt(Unchecked::MarkNotSaved);
        }
        match stored_mark(&conn, "run", &run_id, "") {
            Ok(Some(cause)) => found.mark(&cause, Unchecked::Run),
            Ok(None) => found.doubt(Unchecked::NotScreened),
            Err(_) => found.doubt(Unchecked::Store),
        }
        (run_id, found)
    };
    if let Some(mark) = found.pause() {
        pause(store, &run_id, found.chats.first(), mark);
    }
    match (found.cause, found.doubt, found.chats.into_iter().next()) {
        (Some(cause), _, _) => Verdict::Paused(cause),
        (None, Some(doubt), _) => Verdict::CouldNotCheck(doubt),
        (None, None, Some((workspace, _))) => Verdict::Clear(Clear { run_id, workspace }),
        (None, None, None) => Verdict::CouldNotCheck(Unchecked::Thread),
    }
}

#[cfg(test)]
pub(crate) mod testing {
    use std::sync::Arc;

    use rusqlite::Params;

    use super::*;

    pub(crate) const OWNER: &str = "alice";

    /// A person's Space and thread, with runs recorded in it as a start records them.
    pub(crate) struct Chat {
        pub(crate) store: Arc<SqliteWorkflowStore>,
        pub(crate) space: String,
        pub(crate) thread: String,
    }

    impl Chat {
        pub(crate) fn new() -> Self {
            Self::on(Arc::new(SqliteWorkflowStore::in_memory().unwrap()))
        }

        pub(crate) fn on(store: Arc<SqliteWorkflowStore>) -> Self {
            let _ = store.create_user(OWNER, OWNER);
            let space = store
                .create_space(OWNER, Some("urn:agent:a"), "s", "run", None)
                .unwrap()
                .space_id;
            let thread = store
                .create_thread(OWNER, &space, "t", "run")
                .unwrap()
                .thread_id;
            Self {
                store,
                space,
                thread,
            }
        }

        pub(crate) fn sql(&self, sql: &str, params: impl Params) {
            self.store
                .connection
                .lock()
                .unwrap()
                .execute(sql, params)
                .unwrap();
        }

        /// Records a run bound to `session_id`, not screened.
        pub(crate) fn run(&self, run_id: &str, session_id: &str, source: Option<&str>) {
            let spec = vam_spec::v1::RunSpec {
                space_id: self.space.clone(),
                thread_id: self.thread.clone(),
                ..Default::default()
            };
            let spec = vam_spec::encoding::proto_to_json("vam.v1.RunSpec", &spec).unwrap();
            self.store
                .persist_run_spec_with_origin(
                    run_id,
                    &spec,
                    Some(session_id),
                    "urn:agent:a",
                    None,
                    "p",
                    OWNER,
                    source,
                    None,
                )
                .unwrap();
        }

        /// A run that was screened with `seen` in its history, then asked about.
        pub(crate) fn screened(
            &self,
            run_id: &str,
            session_id: &str,
            source: Option<&str>,
            seen: &[&str],
        ) -> Verdict {
            self.run(run_id, session_id, source);
            let seen: Vec<String> = seen.iter().map(|run| run.to_string()).collect();
            screen_run(&self.store, run_id, &seen, true);
            check_session(&self.store, session_id)
        }

        pub(crate) fn clear_run(&self, run_id: &str, session_id: &str) -> Clear {
            match self.screened(run_id, session_id, None, &[]) {
                Verdict::Clear(clear) => clear,
                other => panic!("expected a clear run, got {other:?}"),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::testing::{Chat, OWNER};
    use super::*;

    const NO_MARKS: &str = "CREATE TRIGGER no_marks BEFORE INSERT ON paused_marks \
                            BEGIN SELECT RAISE(ABORT, 'no'); END";

    fn is_clear(verdict: &Verdict) -> bool {
        matches!(verdict, Verdict::Clear(_))
    }

    fn shared_app(chat: &Chat) {
        chat.sql(
            "INSERT INTO apps (app_id, owner_user_id, name, kind, agent_urn, created_at) \
             VALUES ('app_shared', ?1, 'n', 'shared', 'urn:agent:a', 0)",
            [OWNER],
        );
    }

    fn flag_event(chat: &Chat, run_id: &str) {
        chat.store
            .append_outbox_event(run_id, crate::host_tools::EVENT_VENDOR_TEXT_FLAGGED, "{}")
            .unwrap();
    }

    fn marks_with(chat: &Chat, cause: &str) -> i64 {
        chat.store
            .connection
            .lock()
            .unwrap()
            .query_row(
                "SELECT COUNT(*) FROM paused_marks WHERE cause = ?1",
                [cause],
                |row| row.get(0),
            )
            .unwrap()
    }

    #[test]
    fn each_outside_source_pauses_choices() {
        let check = |setup: &dyn Fn(&Chat), source: Option<&str>, cause: Cause| {
            let chat = Chat::new();
            chat.run("run-1", "sess-1", source);
            setup(&chat);
            screen_run(&chat.store, "run-1", &[], true);
            assert_eq!(
                check_session(&chat.store, "sess-1"),
                Verdict::Paused(cause),
                "{source:?}"
            );
            // The chat keeps the cause for the owner's own next message.
            chat.sql("UPDATE runs SET app_id = NULL", []);
            chat.sql("UPDATE spaces SET app_id = NULL", []);
            chat.sql("UPDATE threads SET origin_request_id = NULL", []);
            assert_eq!(
                chat.screened("run-2", "sess-2", None, &[]),
                Verdict::Paused(cause)
            );
        };
        let nothing = |_: &Chat| {};
        check(&nothing, Some("broker:vam.web"), Cause::OutsideTrigger);
        check(
            &nothing,
            Some("broker:vam.schedule2"),
            Cause::OutsideTrigger,
        );
        check(&nothing, Some("request:rq_1"), Cause::Colleague);
        let app_run = |chat: &Chat| {
            shared_app(chat);
            chat.sql("UPDATE runs SET app_id = 'app_shared'", []);
        };
        check(&app_run, None, Cause::SharedApp);
        // A shared App outranks what started the run.
        check(&app_run, Some("broker:vam.web"), Cause::SharedApp);
        let app_space = |chat: &Chat| {
            shared_app(chat);
            chat.sql("UPDATE spaces SET app_id = 'app_shared'", []);
        };
        check(&app_space, None, Cause::SharedApp);
        let request_thread = |chat: &Chat| {
            chat.sql("UPDATE threads SET origin_request_id = 'rq_1'", []);
        };
        check(&request_thread, None, Cause::Colleague);
    }

    #[test]
    fn unreadable_source_asks() {
        let broken = |sql: &str, doubt: Unchecked| {
            let chat = Chat::new();
            chat.clear_run("run-1", "sess-1");
            chat.sql(sql, []);
            assert_eq!(
                check_session(&chat.store, "sess-1"),
                Verdict::CouldNotCheck(doubt),
                "{sql}"
            );
        };
        broken("UPDATE runs SET source = x'00'", Unchecked::Source);
        broken("DROP TABLE apps", Unchecked::App);
        broken("UPDATE spaces SET app_id = 'app_gone'", Unchecked::App);
        broken("DELETE FROM threads", Unchecked::Thread);
        broken("UPDATE runs SET spec_json = '{'", Unchecked::Run);
        broken("DROP TABLE workflow_outbox", Unchecked::Store);
    }

    #[test]
    fn unknown_source_asks() {
        for source in ["api", "", "trigger"] {
            let chat = Chat::new();
            assert_eq!(
                chat.screened("run-1", "sess-1", Some(source), &[]),
                Verdict::CouldNotCheck(Unchecked::UnknownSource),
                "{source}"
            );
        }
    }

    #[test]
    fn a_run_from_another_run_or_a_schedule_is_not_clear() {
        for source in [
            "delegate:run-0",
            "report:run-0",
            "background:job_1",
            "broker:vam.schedule",
        ] {
            let chat = Chat::new();
            let verdict = chat.screened("run-1", "sess-1", Some(source), &[]);
            assert!(
                matches!(verdict, Verdict::CouldNotCheck(_)),
                "{source}: {verdict:?}"
            );
        }
    }

    #[test]
    fn a_hidden_copy_or_another_owners_space_is_not_clear() {
        for sql in [
            "UPDATE spaces SET hidden_for_job = 'job_1'",
            "UPDATE spaces SET owner_user_id = 'bob'",
        ] {
            let chat = Chat::new();
            chat.clear_run("run-1", "sess-1");
            chat.sql(sql, []);
            assert_eq!(
                check_session(&chat.store, "sess-1"),
                Verdict::CouldNotCheck(Unchecked::Workspace),
                "{sql}"
            );
        }
    }

    #[test]
    fn host_started_runs_are_not_counted_and_leave_the_chat_alone() {
        let page_button = format!("{}c1", crate::outside_action_confirm::SYSTEM_RUN_PREFIX);
        for (run_id, source, kind) in [
            ("run-1", Some("card_refresh:pin_1"), NotCounted::CardRefresh),
            ("run-1", Some("pin_stored_call:p"), NotCounted::StoredCall),
            (page_button.as_str(), None, NotCounted::PageButtonRun),
        ] {
            let chat = Chat::new();
            assert_eq!(
                chat.screened(run_id, "sess-1", source, &[]),
                Verdict::NotCounted(kind)
            );
            assert!(is_clear(&chat.screened("run-2", "sess-2", None, &[run_id])));
        }
    }

    #[test]
    fn call_without_a_run_asks() {
        let chat = Chat::new();
        for session in ["sess-none", ""] {
            assert_eq!(
                check_session(&chat.store, session),
                Verdict::CouldNotCheck(Unchecked::NoBoundRun)
            );
        }
        // Bound but never screened: no record is not a clear record.
        chat.run("run-1", "sess-1", None);
        assert_eq!(
            check_session(&chat.store, "sess-1"),
            Verdict::CouldNotCheck(Unchecked::NotScreened)
        );
        assert_eq!(
            chat.screened("run-2", "sess-2", None, &[]),
            Verdict::CouldNotCheck(Unchecked::History)
        );
    }

    #[test]
    fn a_screening_that_cannot_be_recorded_asks() {
        let chat = Chat::new();
        chat.sql(NO_MARKS, []);
        assert_eq!(
            chat.screened("run-1", "sess-1", None, &[]),
            Verdict::CouldNotCheck(Unchecked::NotScreened)
        );
        chat.sql("DROP TRIGGER no_marks", []);
        assert!(!is_clear(&check_session(&chat.store, "sess-1")));
    }

    #[test]
    fn unsaved_mark_asks() {
        let chat = Chat::new();
        chat.clear_run("run-1", "sess-1");
        chat.sql(NO_MARKS, []);
        note_flagged(&chat.store, "sess-1", "run-1");
        assert_eq!(
            check_session(&chat.store, "sess-1"),
            Verdict::CouldNotCheck(Unchecked::MarkNotSaved)
        );
        // Another run of the chat sees the mark that is only in memory.
        assert_eq!(
            chat.screened("run-2", "sess-2", None, &[]),
            Verdict::CouldNotCheck(Unchecked::MarkNotSaved)
        );
        assert_eq!(marks_with(&chat, "suspicious"), 0);

        chat.sql("DROP TRIGGER no_marks", []);
        assert_eq!(
            check_session(&chat.store, "sess-1"),
            Verdict::Paused(Cause::SuspiciousText)
        );
        // The chat and both runs.
        assert_eq!(marks_with(&chat, "suspicious"), 2);
        assert_eq!(
            check_session(&chat.store, "sess-2"),
            Verdict::Paused(Cause::SuspiciousText)
        );
    }

    #[test]
    fn an_unsaved_mark_is_written_when_the_run_ends() {
        let chat = Chat::new();
        chat.clear_run("run-1", "sess-1");
        chat.sql(NO_MARKS, []);
        note_flagged(&chat.store, "sess-1", "run-1");
        chat.sql("DROP TRIGGER no_marks", []);
        chat.store.update_run_state("run-1", "SUCCEEDED").unwrap();
        // The run and its chat.
        assert_eq!(marks_with(&chat, "suspicious"), 2);
    }

    #[test]
    fn pause_survives_a_shortened_chat() {
        let chat = Chat::new();
        chat.clear_run("run-1", "sess-1");
        note_flagged(&chat.store, "sess-1", "run-1");
        // After the chat is shortened the history names no earlier run.
        assert_eq!(
            chat.screened("run-2", "sess-2", None, &[]),
            Verdict::Paused(Cause::SuspiciousText)
        );
        let fresh = Chat {
            thread: chat
                .store
                .create_thread(OWNER, &chat.space, "new", "run")
                .unwrap()
                .thread_id,
            store: chat.store.clone(),
            space: chat.space.clone(),
        };
        assert!(is_clear(&fresh.screened("run-3", "sess-3", None, &[])));
    }

    #[test]
    fn pause_survives_a_restart() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("state.db");
        let open = || Arc::new(SqliteWorkflowStore::open(&path).unwrap());
        let chat = Chat::on(open());
        chat.clear_run("run-1", "sess-1");
        note_flagged(&chat.store, "sess-1", "run-1");
        let (space, thread) = (chat.space.clone(), chat.thread.clone());
        drop(chat);

        let chat = Chat {
            store: open(),
            space,
            thread,
        };
        assert_eq!(
            check_session(&chat.store, "sess-1"),
            Verdict::Paused(Cause::SuspiciousText)
        );
        assert_eq!(
            chat.screened("run-2", "sess-2", None, &[]),
            Verdict::Paused(Cause::SuspiciousText)
        );
    }

    #[test]
    fn a_clean_second_message_stays_clear() {
        let chat = Chat::new();
        chat.clear_run("run-1", "sess-1");
        assert!(is_clear(&chat.screened(
            "run-2",
            "sess-2",
            None,
            &["run-1"]
        )));
        // A run from before marks were kept, judged by what it left behind. The run itself is
        // in its own history after a crash.
        chat.run("run-old", "sess-old", None);
        assert!(is_clear(&chat.screened(
            "run-3",
            "sess-3",
            None,
            &["run-old", "run-1", "run-2", "run-3"],
        )));
    }

    #[test]
    fn an_old_chat_with_flagged_text_is_screened() {
        let chat = Chat::new();
        chat.run("run-old", "sess-old", None);
        flag_event(&chat, "run-old");
        assert_eq!(
            chat.screened("run-1", "sess-1", None, &["run-old"]),
            Verdict::Paused(Cause::SuspiciousText)
        );

        let chat = Chat::new();
        chat.run("run-old", "sess-old", Some("broker:vam.web"));
        assert_eq!(
            chat.screened("run-1", "sess-1", None, &["run-old"]),
            Verdict::Paused(Cause::OutsideTrigger)
        );
    }

    #[test]
    fn history_that_cannot_be_read_asks() {
        let chat = Chat::new();
        assert_eq!(
            chat.screened("run-1", "sess-1", None, &["run-gone"]),
            Verdict::CouldNotCheck(Unchecked::History)
        );

        let chat = Chat::new();
        chat.run("run-1", "sess-1", None);
        screen_run(&chat.store, "run-1", &[], false);
        assert!(!is_clear(&check_session(&chat.store, "sess-1")));
    }

    #[test]
    fn a_continued_thread_is_not_clear() {
        let continued = |chat: &Chat| Chat {
            thread: chat
                .store
                .continue_thread_fresh(OWNER, &chat.space, &chat.thread)
                .unwrap()
                .thread_id,
            store: chat.store.clone(),
            space: chat.space.clone(),
        };
        let chat = Chat::new();
        chat.clear_run("run-1", "sess-1");
        note_flagged(&chat.store, "sess-1", "run-1");
        assert_eq!(
            continued(&chat).screened("run-2", "sess-2", None, &[]),
            Verdict::Paused(Cause::SuspiciousText)
        );

        // With no mark on the earlier thread, its runs are unknown.
        let chat = Chat::new();
        assert_eq!(
            continued(&chat).screened("run-2", "sess-2", None, &[]),
            Verdict::CouldNotCheck(Unchecked::History)
        );
    }
}
