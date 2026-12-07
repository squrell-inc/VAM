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
