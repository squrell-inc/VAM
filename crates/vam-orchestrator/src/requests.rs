//! Storage for a person's request to a colleague (ask-colleague AC1, design section 3).
//!
//! One row per `ask_person` request the asker allowed. AC1 writes `state = open` rows only; the
//! reply, decline, expiry and close columns stay NULL until AC2, so AC2 needs no migration.
//! `caller_json` holds the asking run's stored caller for AC2's report run (as
//! `delegations.caller_json` does for delegation reports).

use rusqlite::{params, Connection, OptionalExtension};

use crate::error::OrchestratorError;

pub const REQUEST_PREFIX: &str = "rq_";

pub const STATE_OPEN: &str = "open";

/// A new request id: `rq_` and 26 characters from the same alphabet as Space and thread ids.
pub fn mint_request_id() -> String {
    crate::spaces::mint_id(REQUEST_PREFIX)
}

/// Creates the table. Safe to run on every start.
pub(crate) fn initialize_schema(connection: &Connection) -> Result<(), OrchestratorError> {
    connection.execute_batch(
        "
        CREATE TABLE IF NOT EXISTS requests (
            request_id TEXT PRIMARY KEY NOT NULL,
            from_user_id TEXT NOT NULL,
            from_run_id TEXT NOT NULL,
            from_space_id TEXT NOT NULL,
            from_thread_id TEXT NOT NULL,
            to_user_id TEXT NOT NULL,
            to_space_id TEXT NOT NULL,
            to_thread_id TEXT NOT NULL,
            message TEXT NOT NULL,
            message_digest TEXT NOT NULL,
            state TEXT NOT NULL DEFAULT 'open'
                CHECK (state IN ('open','replied','declined','expired','closed')),
            reply TEXT,
            reply_digest TEXT,
            reason TEXT,
            replied_run_id TEXT,
            caller_json TEXT,
            created_at INTEGER NOT NULL,
            ended_at INTEGER,
            reported_at INTEGER
        );
        CREATE INDEX IF NOT EXISTS idx_requests_from
            ON requests(from_user_id, created_at);
        CREATE INDEX IF NOT EXISTS idx_requests_pair
            ON requests(from_user_id, to_user_id, state);
        CREATE INDEX IF NOT EXISTS idx_requests_run ON requests(from_run_id);
        CREATE INDEX IF NOT EXISTS idx_requests_thread ON requests(to_space_id, to_thread_id);
        ",
    )?;
    Ok(())
}

/// A request to store.
#[derive(Debug, Clone)]
pub struct NewRequest {
    pub request_id: String,
    pub from_user_id: String,
    pub from_run_id: String,
    pub from_space_id: String,
    pub from_thread_id: String,
    pub to_user_id: String,
    pub to_space_id: String,
    pub to_thread_id: String,
    pub message: String,
    /// `sha256:` hex of `message`.
    pub message_digest: String,
    pub caller_json: Option<String>,
}

/// A stored request.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RequestRow {
    pub request_id: String,
    pub from_user_id: String,
    pub from_run_id: String,
    pub from_space_id: String,
    pub from_thread_id: String,
    pub to_user_id: String,
    pub to_space_id: String,
    pub to_thread_id: String,
    pub message: String,
    pub message_digest: String,
    pub state: String,
    pub caller_json: Option<String>,
    pub created_at: i64,
    pub ended_at: Option<i64>,
    pub reported_at: Option<i64>,
}

const COLUMNS: &str = "request_id, from_user_id, from_run_id, from_space_id, from_thread_id, \
     to_user_id, to_space_id, to_thread_id, message, message_digest, state, caller_json, \
     created_at, ended_at, reported_at";

fn read_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<RequestRow> {
    Ok(RequestRow {
        request_id: row.get(0)?,
        from_user_id: row.get(1)?,
        from_run_id: row.get(2)?,
        from_space_id: row.get(3)?,
        from_thread_id: row.get(4)?,
        to_user_id: row.get(5)?,
        to_space_id: row.get(6)?,
        to_thread_id: row.get(7)?,
        message: row.get(8)?,
        message_digest: row.get(9)?,
        state: row.get(10)?,
        caller_json: row.get(11)?,
        created_at: row.get(12)?,
        ended_at: row.get(13)?,
        reported_at: row.get(14)?,
    })
}

/// Inserts an `open` request on a connection (or transaction) the caller holds.
pub fn insert_request_on(
    conn: &Connection,
    new: &NewRequest,
) -> Result<RequestRow, OrchestratorError> {
    conn.execute(
        "INSERT INTO requests (request_id, from_user_id, from_run_id, from_space_id, \
         from_thread_id, to_user_id, to_space_id, to_thread_id, message, message_digest, state, \
         caller_json, created_at) \
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, 'open', ?11, ?12)",
        params![
            new.request_id,
            new.from_user_id,
            new.from_run_id,
            new.from_space_id,
            new.from_thread_id,
            new.to_user_id,
            new.to_space_id,
            new.to_thread_id,
            new.message,
            new.message_digest,
            new.caller_json,
            crate::catalog::unix_timestamp(),
        ],
    )?;
    get_request_on(conn, &new.request_id)?
        .ok_or_else(|| OrchestratorError::Core("request row vanished".into()))
}

/// One request by id.
pub fn get_request_on(
    conn: &Connection,
    request_id: &str,
) -> Result<Option<RequestRow>, OrchestratorError> {
    Ok(conn
        .query_row(
            &format!("SELECT {COLUMNS} FROM requests WHERE request_id = ?1"),
            params![request_id],
            read_row,
        )
        .optional()?)
}

/// A person as the API shows one: `{userId, label, username}`.
fn person_value(p: &vam_spec::v1::Person) -> serde_json::Value {
    serde_json::json!({ "userId": p.user_id, "label": p.label, "username": p.username })
}

/// The request a thread of the recipient's holds, when the thread row names one that really
/// sits in this Space and thread (a row cannot point at somebody else's request).
fn request_of_thread(
    store: &crate::workflow::SqliteWorkflowStore,
    row: &crate::spaces::ThreadRow,
) -> Option<(RequestRow, Option<vam_spec::v1::Person>)> {
    let id = row.origin_request_id.as_deref()?;
    let c = store.connection.lock().ok()?;
    let request = get_request_on(&c, id).ok().flatten()?;
    if request.to_space_id != row.space_id || request.to_thread_id != row.thread_id {
        return None;
    }
    let from = crate::users::person_on(&c, &request.from_user_id);
    Some((request, from))
}

/// `fromUser` of a request thread's `origin`: the asker as a person, read now. Never the
/// asker's Space, thread or run ids (AC-R35).
pub(crate) fn origin_from_user(
    store: &crate::workflow::SqliteWorkflowStore,
    row: &crate::spaces::ThreadRow,
) -> Option<serde_json::Value> {
    let (_, from) = request_of_thread(store, row)?;
    from.as_ref().map(person_value)
}

/// `request` on a request thread's read: `{requestId, from, message, state, createdAt}`
/// (`endedAt` arrives with AC2). `None` for any other thread.
pub(crate) fn thread_request_json(
    store: &crate::workflow::SqliteWorkflowStore,
    row: &crate::spaces::ThreadRow,
) -> Option<serde_json::Value> {
    let (request, from) = request_of_thread(store, row)?;
    Some(serde_json::json!({
        "requestId": request.request_id,
        "from": from.as_ref().map(person_value),
        "message": request.message,
        "state": request.state,
        "createdAt": request.created_at,
    }))
}

/// The line that says whose words the request is, without the colon the fence adds.
pub(crate) fn written_by(asker_label: &str) -> String {
    let asker = crate::delegation::neutralise(asker_label);
    format!("Written by {asker}'s assistant and approved by {asker}, not checked by VAM")
}

/// The fence the first task in a request thread starts with (AC-R36): names and text pass
/// through `neutralise`, so neither can close the fence or forge another.
pub(crate) fn fence(from: &vam_spec::v1::Person, request: &RequestRow) -> String {
    use crate::delegation::neutralise;
    let sent = chrono::DateTime::from_timestamp(request.created_at, 0)
        .map(|t| t.to_rfc3339_opts(chrono::SecondsFormat::Secs, true))
        .unwrap_or_default();
    format!(
        "<vam:request from=\"{} (@{})\" request=\"{}\" sent=\"{}\">\n{}:\n{}\n</vam:request>",
        neutralise(&from.label),
        neutralise(&from.username),
        request.request_id,
        sent,
        written_by(&from.label),
        neutralise(&request.message),
    )
}

/// The fence text for the first task of a request thread, or `None` when the thread is no
/// request thread, the request or its asker no longer reads, or an earlier run (other than
/// `this_run`) already used the thread.
pub(crate) fn first_task_fence(
    store: &crate::workflow::SqliteWorkflowStore,
    thread: &crate::spaces::ThreadRow,
    this_run: &str,
) -> Option<String> {
    if thread.origin_kind() != crate::spaces::OriginKind::Request {
        return None;
    }
    let (request, from) = request_of_thread(store, thread)?;
    let from = from?;
    {
        let c = store.connection.lock().ok()?;
        // Run specs name the thread by id; thread ids are random and unique.
        let used: bool = c
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM runs WHERE run_id != ?1 AND owner_user_id = ?2 \
                 AND spec_json LIKE '%' || ?3 || '%')",
                params![this_run, request.to_user_id, thread.thread_id],
                |r| r.get(0),
            )
            .ok()?;
        if used {
            return None;
        }
    }
    Some(fence(&from, &request))
}

/// What a read of a `request.received` notification shows, taken from the stored request and
/// the asker's row now: the title ("Request from {label}", a rename shows on the next read),
/// the label of the asker's words and the message. `None` when the notification names no
/// request of this recipient.
pub(crate) struct ReceivedView {
    pub title: String,
    pub label: String,
    pub message: String,
}

pub(crate) fn received_view(
    store: &crate::workflow::SqliteWorkflowStore,
    recipient: &str,
    space_id: Option<&str>,
    thread_id: Option<&str>,
) -> Option<ReceivedView> {
    let (space_id, thread_id) = (space_id?, thread_id?);
    let c = store.connection.lock().ok()?;
    let request: RequestRow = c
        .query_row(
            &format!(
                "SELECT {COLUMNS} FROM requests WHERE to_space_id = ?1 AND to_thread_id = ?2 \
                 AND to_user_id = ?3"
            ),
            params![space_id, thread_id, recipient],
            read_row,
        )
        .optional()
        .ok()??;
    let asker = crate::users::person_on(&c, &request.from_user_id)?;
    let (title, _) = crate::notifications::render(
        crate::notifications::Kind::RequestReceived,
        "",
        &asker.label,
        None,
    );
    Some(ReceivedView {
        title,
        label: written_by(&asker.label),
        message: request.message,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn conn() -> Connection {
        let c = Connection::open_in_memory().unwrap();
        initialize_schema(&c).unwrap();
        c
    }

    fn new(id: &str) -> NewRequest {
        NewRequest {
            request_id: id.into(),
            from_user_id: "usr_a".into(),
            from_run_id: "run-1".into(),
            from_space_id: "sp_a".into(),
            from_thread_id: "th_a".into(),
            to_user_id: "usr_b".into(),
            to_space_id: "sp_b".into(),
            to_thread_id: "th_b".into(),
            message: "hello".into(),
            message_digest: "sha256:00".into(),
            caller_json: Some("{}".into()),
        }
    }

    #[test]
    fn request_ids_use_the_rq_prefix() {
        let id = mint_request_id();
        assert!(id.starts_with("rq_") && id.len() == 29, "{id}");
    }

    #[test]
    fn a_request_is_stored_open_with_the_end_columns_empty() {
        let c = conn();
        let row = insert_request_on(&c, &new("rq_1")).unwrap();
        assert_eq!(row.state, STATE_OPEN);
        assert_eq!(row.caller_json.as_deref(), Some("{}"));
        assert!(row.ended_at.is_none() && row.reported_at.is_none());
        initialize_schema(&c).unwrap();
        assert!(get_request_on(&c, "rq_1").unwrap().is_some());
        assert!(get_request_on(&c, "rq_2").unwrap().is_none());
    }
}
