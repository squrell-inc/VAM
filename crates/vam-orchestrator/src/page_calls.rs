//! The call record of a page app (`page_app_calls`, design `pages-apps.md` section 3) and the
//! input check against the pinned manifest (AP-R9 to AP-R11, AP-R18 to AP-R20).
//!
//! One row per call that reaches the gate, kept with the input's hash and size and never the
//! input. A row also stores the answer it gave (`response_json`), so a retry with the same key
//! returns it, a refusal at the gate included (AP-R18). Only vamd writes the table.

use rusqlite::{params, OptionalExtension, Row};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};

pub use vam_spec::app_input::{check_input, InputError};

use crate::error::OrchestratorError;
use crate::workflow::SqliteWorkflowStore;

/// The `kind` lane 4 writes.
pub const KIND_APP_CALL: &str = "app_call";
/// A going back (team-apps TA-R149): no list of presses takes it for one.
pub const KIND_VERSION_RESTORE: &str = "version_restore";
/// The `kind` of an outside-effect action (OA-R30, design `pages-actions.md` section 3).
pub const KIND_OUTSIDE_ACTION: &str = "outside_action";
/// The `kind` of a stored-call refresh of a pinned card (SR-R30, SR-R31): keyed by `pin_id`, with
/// `page_id`, `session_id` and `version` null.
pub const KIND_STORED_REFRESH: &str = "stored_refresh";
/// Prefix of a confirm id (`oc_...`).
pub const CONFIRM_PREFIX: &str = "oc_";
pub const CALL_PREFIX: &str = "pc_";
/// The last bytes of stderr kept on a row (AP-R32).
pub const STDERR_TAIL_BYTES: usize = 4096;

/// Row status (design section 2, "Call states").
pub mod status {
    pub const REFUSED: &str = "refused";
    pub const RUNNING: &str = "running";
    pub const OK: &str = "ok";
    pub const APP_ERROR: &str = "app_error";
    pub const FAILED: &str = "failed";
    pub const TIMEOUT: &str = "timeout";
    // Kind `outside_action` (OA-R30).
    pub const AWAITING_CONFIRM: &str = "awaiting_confirm";
    pub const CANCELLED: &str = "cancelled";
    pub const EXPIRED: &str = "expired";
    pub const DENIED: &str = "denied";
    pub const PENDING_APPROVAL: &str = "pending_approval";
    pub const DONE: &str = "done";
}

/// Of the presses that VAM refuses before they reach the machine, at most this many a minute are
/// kept for each person and app (team-apps TA-R172).
pub const REFUSED_KEPT_A_MINUTE: i64 = 30;

/// What one call answered: the HTTP status, the JSON body and a `Retry-After`. A row stores it
/// whole, so a replay is byte for byte the first answer.
#[derive(Debug, Clone, PartialEq)]
pub struct Reply {
    pub http_status: u16,
    pub retry_after: Option<u64>,
    pub body: Value,
    /// The change of this failed press may have been saved (team-apps TA-R186). It is noted on
    /// the row, not in the stored answer.
    pub unsure: bool,
}

impl Reply {
    pub fn ok(body: Value) -> Self {
        Self {
            http_status: 200,
            retry_after: None,
            body,
            unsure: false,
        }
    }

    /// An error answer: the VamError shape `{code, message, retryable}` plus `errorCode`.
    pub fn error(
        http_status: u16,
        vam_code: &str,
        error_code: &str,
        message: impl Into<String>,
    ) -> Self {
        Self {
            http_status,
            retry_after: None,
            body: json!({
                "code": vam_code,
                "message": message.into(),
                "retryable": matches!(http_status, 429 | 503 | 504),
                "errorCode": error_code,
            }),
            unsure: false,
        }
    }

    /// One more field in the body.
    pub fn with(mut self, key: &str, value: Value) -> Self {
        if let Some(map) = self.body.as_object_mut() {
            map.insert(key.to_string(), value);
        }
        self
    }

    pub fn retry_after(mut self, secs: u64) -> Self {
        self.retry_after = Some(secs);
        self
    }

    /// The body's `errorCode`, if it is an error answer.
    pub fn error_code(&self) -> Option<&str> {
        self.body.get("errorCode").and_then(Value::as_str)
    }

    pub(crate) fn to_stored(&self) -> String {
        json!({
            "httpStatus": self.http_status,
            "retryAfter": self.retry_after,
            "body": self.body,
        })
        .to_string()
    }

    fn from_stored(text: &str) -> Option<Self> {
        let v: Value = serde_json::from_str(text).ok()?;
        Some(Self {
            http_status: u16::try_from(v.get("httpStatus")?.as_u64()?).ok()?,
            retry_after: v.get("retryAfter").and_then(Value::as_u64),
            body: v.get("body")?.clone(),
            unsure: false,
        })
    }
}

/// SHA-256 (hex) of the call as the caller sent it: the action and the input before any
/// conversion, keys in sorted order. The same key with another hash is a conflict (AP-R19).
pub fn input_hash(action: &str, input: &Value) -> (String, i64) {
    let canonical = format!(
        "[{},{}]",
        Value::String(action.to_string()),
        canonical_json(input)
    );
    let digest = Sha256::digest(canonical.as_bytes());
    let hex: String = digest.iter().map(|b| format!("{b:02x}")).collect();
    (hex, input.to_string().len() as i64)
}

/// [`input_hash`] of a call that also sends a place or a version: each counts only when it is
/// sent, so that the hash of a call without them stays as it was (FA-R258, FA-R260).
pub fn sent_hash(
    action: &str,
    input: &Value,
    at: Option<&Value>,
    version: Option<i64>,
) -> (String, i64) {
    let (hash, bytes) = input_hash(action, input);
    if at.is_none() && version.is_none() {
        return (hash, bytes);
    }
    let mut more = serde_json::Map::new();
    if let Some(at) = at {
        more.insert("at".to_string(), at.clone());
    }
    if let Some(version) = version {
        more.insert("version".to_string(), version.into());
    }
    let canonical = format!("{hash}{}", canonical_json(&Value::Object(more)));
    let digest = Sha256::digest(canonical.as_bytes());
    let hex: String = digest.iter().map(|b| format!("{b:02x}")).collect();
    (hex, bytes)
}

/// JSON text with every object's keys in sorted order (another crate may have turned on
/// serde_json's `preserve_order`, so the map's own order is not relied on).
pub(crate) fn canonical_json(v: &Value) -> String {
    match v {
        Value::Object(map) => {
            let mut keys: Vec<&String> = map.keys().collect();
            keys.sort();
            let parts: Vec<String> = keys
                .into_iter()
                .map(|k| {
                    format!(
                        "{}:{}",
                        Value::String(k.clone()),
                        map.get(k).map(canonical_json).unwrap_or_default()
                    )
                })
                .collect();
            format!("{{{}}}", parts.join(","))
        }
        Value::Array(items) => {
            format!(
                "[{}]",
                items
                    .iter()
                    .map(canonical_json)
                    .collect::<Vec<_>>()
                    .join(",")
            )
        }
        other => other.to_string(),
    }
}

/// One `page_app_calls` row.
#[derive(Debug, Clone, PartialEq)]
pub struct CallRow {
    pub call_id: String,
    pub page_id: Option<String>,
    pub version: Option<i64>,
    pub space_id: String,
    pub session_id: Option<String>,
    pub user_id: String,
    pub action: Option<String>,
    pub idempotency_key: Option<String>,
    pub input_sha256: Option<String>,
    pub input_bytes: Option<i64>,
    pub status: String,
    pub error_code: Option<String>,
    pub exit_code: Option<i64>,
    pub response_json: Option<String>,
    pub stderr_tail: Option<String>,
    pub cold_start: bool,
    pub created_at: i64,
    pub finished_at: Option<i64>,
    /// `true` for a press by an agent (`pressed_by`); a row from before the column is a person's.
    pub by_agent: bool,
    /// The run whose agent pressed, `None` for a person.
    pub agent_run: Option<String>,
}

impl CallRow {
    /// The stored answer, when the row has one (it is kept 24 h, AP-R21).
    pub fn reply(&self) -> Option<Reply> {
        self.response_json.as_deref().and_then(Reply::from_stored)
    }
}

/// `pressed_by` of a press by an agent; a person's is `person`, the column's default (UA-R38).
const PRESSED_BY_AGENT: &str = "agent";

/// Longest action name kept on a call row.
const MAX_ACTION_CHARS: usize = 128;

const CALL_COLUMNS: &str = "call_id, page_id, version, space_id, session_id, user_id, action, \
     idempotency_key, input_sha256, input_bytes, status, error_code, exit_code, response_json, \
     stderr_tail, cold_start, created_at, finished_at, pressed_by, run_id";

fn call_from_row(r: &Row<'_>) -> rusqlite::Result<CallRow> {
    let by_agent = r.get::<_, String>(18)? == PRESSED_BY_AGENT;
    let run_id: Option<String> = r.get(19)?;
    Ok(CallRow {
        call_id: r.get(0)?,
        page_id: r.get(1)?,
        version: r.get(2)?,
        space_id: r.get(3)?,
        session_id: r.get(4)?,
        user_id: r.get(5)?,
        action: r.get(6)?,
        idempotency_key: r.get(7)?,
        input_sha256: r.get(8)?,
        input_bytes: r.get(9)?,
        status: r.get(10)?,
        error_code: r.get(11)?,
        exit_code: r.get(12)?,
        response_json: r.get(13)?,
        stderr_tail: r.get(14)?,
        cold_start: r.get::<_, i64>(15)? != 0,
        created_at: r.get(16)?,
        finished_at: r.get(17)?,
        by_agent,
        agent_run: run_id.filter(|_| by_agent),
    })
}

/// A call as it reaches the gate.
pub struct NewCall<'a> {
    pub page_id: &'a str,
    pub version: i64,
    pub space_id: &'a str,
    pub user_id: &'a str,
    pub action: &'a str,
    /// `None` when the caller sent no `Idempotency-Key` (the row has a NULL key, no replay).
    pub key: Option<&'a str>,
    pub input_sha256: &'a str,
    pub input_bytes: i64,
    /// The run whose agent presses, `None` for a person (UA-R38).
    pub agent_run: Option<&'a str>,
}

/// What [`SqliteWorkflowStore::begin_app_call`] found.
#[derive(Debug, Clone, PartialEq)]
pub enum Begun {
    /// A new row, `running`.
    New { call_id: String },
    /// The caller already has a row with this key.
    Existing(Box<CallRow>),
}

/// How a call ended, written to its row.
#[derive(Debug, Clone)]
pub struct Finish<'a> {
    pub status: &'a str,
    pub error_code: Option<&'a str>,
    pub exit_code: Option<i64>,
    pub stderr_tail: Option<&'a str>,
    pub session_id: Option<&'a str>,
    pub cold_start: bool,
    /// A capacity refusal (`node_full`, `machine_unavailable`, `app_busy`) frees the key, so a
    /// retry with it runs again instead of replaying a "try later". The row stays as the record.
    pub release_key: bool,
}

fn now_secs() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

impl SqliteWorkflowStore {
    /// Writes the row of a call that reached the gate, `running`; or returns the row that
    /// already holds `(page, user, key)`. The check and the insert are one step under the
    /// connection lock, so two calls with one key never both run (AP-R18).
    pub fn begin_app_call(&self, call: &NewCall<'_>) -> Result<Begun, OrchestratorError> {
        self.begin_checked_app_call(call, None)
    }

    /// [`Self::begin_app_call`] for a press that was checked while `checked_owner` owned the
    /// app. When that was the presser and the owner is another by now, the row gets no hash of
    /// what was sent, so no values are kept for it either (team-apps TA-R184, TA-R202).
    pub(crate) fn begin_checked_app_call(
        &self,
        call: &NewCall<'_>,
        checked_owner: Option<&str>,
    ) -> Result<Begun, OrchestratorError> {
        self.begin_call_of_kind(KIND_APP_CALL, call, checked_owner)
    }

    /// [`SqliteWorkflowStore::begin_checked_app_call`] for a row of `kind`.
    pub(crate) fn begin_call_of_kind(
        &self,
        kind: &str,
        call: &NewCall<'_>,
        checked_owner: Option<&str>,
    ) -> Result<Begun, OrchestratorError> {
        let conn = self.spaces_conn()?;
        if let Some(key) = call.key {
            let existing = conn
                .query_row(
                    &format!(
                        "SELECT {CALL_COLUMNS} FROM page_app_calls \
                         WHERE page_id = ?1 AND user_id = ?2 AND idempotency_key = ?3"
                    ),
                    params![call.page_id, call.user_id, key],
                    call_from_row,
                )
                .optional()?;
            if let Some(row) = existing {
                return Ok(Begun::Existing(Box::new(row)));
            }
        }
        let call_id = crate::spaces::mint_id(CALL_PREFIX);
        // The row is written before the gate: keep an unchecked action name small.
        // One statement reads the owner of now and writes the row.
        let action: String = call.action.chars().take(MAX_ACTION_CHARS).collect();
        conn.execute(
            "INSERT INTO page_app_calls (call_id, kind, page_id, version, space_id, user_id, \
             action, idempotency_key, input_sha256, input_bytes, status, cold_start, created_at, \
             pressed_by, run_id) \
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, \
             CASE WHEN ?13 = ?6 AND ?13 <> (SELECT owner_user_id FROM pages WHERE page_id = ?3) \
             THEN NULL ELSE ?9 END, \
             ?10, 'running', 0, ?11, CASE WHEN ?12 IS NULL THEN 'person' ELSE 'agent' END, ?12)",
            params![
                call_id,
                kind,
                call.page_id,
                call.version,
                call.space_id,
                call.user_id,
                action,
                call.key,
                call.input_sha256,
                call.input_bytes,
                now_secs(),
                call.agent_run,
                checked_owner,
            ],
        )?;
        Ok(Begun::New { call_id })
    }

    /// The press an agent's run made with this key, whichever app it was on (UA-R33).
    pub(crate) fn agent_app_call(
        &self,
        run_id: &str,
        key: &str,
    ) -> Result<Option<CallRow>, OrchestratorError> {
        let conn = self.spaces_conn()?;
        Ok(conn
            .query_row(
                &format!(
                    "SELECT {CALL_COLUMNS} FROM page_app_calls \
                     WHERE run_id = ?1 AND idempotency_key = ?2 AND pressed_by = 'agent'"
                ),
                params![run_id, key],
                call_from_row,
            )
            .optional()?)
    }

    /// Notes the machine an agent's press is handed to, or takes it back when the press never
    /// left (UA-R35).
    pub(crate) fn set_agent_press_session(
        &self,
        call_id: &str,
        session_id: Option<&str>,
    ) -> Result<(), OrchestratorError> {
        let conn = self.spaces_conn()?;
        conn.execute(
            "UPDATE page_app_calls SET session_id = ?2 \
             WHERE call_id = ?1 AND pressed_by = 'agent' AND status = 'running'",
            params![call_id, session_id],
        )?;
        Ok(())
    }

    /// Keeps a running call with the version that it runs after all: the app was published
    /// while the press waited (FA-R46).
    pub fn move_app_call_to_version(
        &self,
        call_id: &str,
        version: i64,
    ) -> Result<(), OrchestratorError> {
        let conn = self.spaces_conn()?;
        conn.execute(
            "UPDATE page_app_calls SET version = ?2 WHERE call_id = ?1 AND status = 'running'",
            params![call_id, version],
        )?;
        Ok(())
    }

    /// Puts a running call into the workspace that its app moved to while it waited.
    pub(crate) fn move_app_call_to_space(
        &self,
        call_id: &str,
        space_id: &str,
    ) -> Result<(), OrchestratorError> {
        let conn = self.spaces_conn()?;
        conn.execute(
            "UPDATE page_app_calls SET space_id = ?2 WHERE call_id = ?1 AND status = 'running'",
            params![call_id, space_id],
        )?;
        Ok(())
    }

    /// The row a caller made with this key on this page.
    pub fn app_call_by_key(
        &self,
        page_id: &str,
        user_id: &str,
        key: &str,
    ) -> Result<Option<CallRow>, OrchestratorError> {
        let conn = self.spaces_conn()?;
        Ok(conn
            .query_row(
                &format!(
                    "SELECT {CALL_COLUMNS} FROM page_app_calls \
                     WHERE page_id = ?1 AND user_id = ?2 AND idempotency_key = ?3"
                ),
                params![page_id, user_id, key],
                call_from_row,
            )
            .optional()?)
    }

    /// Every call row of a page, oldest first.
    pub fn app_calls_for_page(&self, page_id: &str) -> Result<Vec<CallRow>, OrchestratorError> {
        let conn = self.spaces_conn()?;
        let mut stmt = conn.prepare(&format!(
            "SELECT {CALL_COLUMNS} FROM page_app_calls WHERE page_id = ?1 \
             ORDER BY created_at, rowid"
        ))?;
        let rows = stmt.query_map(params![page_id], call_from_row)?;
        rows.collect::<Result<Vec<_>, _>>()
            .map_err(OrchestratorError::Database)
    }

    pub fn app_call(&self, call_id: &str) -> Result<Option<CallRow>, OrchestratorError> {
        let conn = self.spaces_conn()?;
        Ok(conn
            .query_row(
                &format!("SELECT {CALL_COLUMNS} FROM page_app_calls WHERE call_id = ?1"),
                params![call_id],
                call_from_row,
            )
            .optional()?)
    }

    /// Takes out the running row of a press that is being refused, when its person already has
    /// [`REFUSED_KEPT_A_MINUTE`] refused presses of the app from the last minute, their agent's
    /// among them. Whether it did. Counted and deleted in one statement.
    pub(crate) fn drop_refused_over_the_limit(
        &self,
        call_id: &str,
    ) -> Result<bool, OrchestratorError> {
        let mut conn = self.spaces_conn()?;
        let tx = conn.transaction()?;
        let dropped = tx.execute(
            "DELETE FROM page_app_calls AS this
             WHERE call_id = ?1 AND status = 'running' AND kind = ?2
               AND (SELECT COUNT(*) FROM page_app_calls AS kept
                    WHERE kept.page_id = this.page_id AND kept.user_id = this.user_id
                      AND kept.kind = ?2 AND kept.status = ?3 AND kept.created_at > ?4) >= ?5",
            params![
                call_id,
                KIND_APP_CALL,
                status::REFUSED,
                now_secs() - 60,
                REFUSED_KEPT_A_MINUTE,
            ],
        )?;
        if dropped > 0 {
            tx.execute("DELETE FROM app_values WHERE call_id = ?1", [call_id])?;
        }
        tx.commit()?;
        Ok(dropped > 0)
    }

    /// Ends a call: its status, error code, the stderr tail and the answer it gave. A row that
    /// is no longer `running` is left alone (the first ending wins).
    pub fn finish_app_call(
        &self,
        call_id: &str,
        finish: &Finish<'_>,
        reply: &Reply,
    ) -> Result<(), OrchestratorError> {
        let mut conn = self.spaces_conn()?;
        let tx = conn.transaction()?;
        let ended = tx.execute(
            "UPDATE page_app_calls SET status = ?2, error_code = ?3, exit_code = ?4, \
             stderr_tail = ?5, session_id = COALESCE(?6, session_id), cold_start = ?7, \
             response_json = ?8, finished_at = ?9, unsure = ?11, \
             idempotency_key = CASE WHEN ?10 = 1 THEN NULL ELSE idempotency_key END \
             WHERE call_id = ?1 AND status = 'running'",
            params![
                call_id,
                finish.status,
                finish.error_code,
                finish.exit_code,
                finish.stderr_tail,
                finish.session_id,
                finish.cold_start as i64,
                reply.to_stored(),
                now_secs(),
                finish.release_key as i64,
                reply.unsure,
            ],
        )?;
        // A refused press keeps no values, also one refused after they were written
        // (team-apps TA-R172).
        if ended > 0 && finish.status == status::REFUSED {
            tx.execute("DELETE FROM app_values WHERE call_id = ?1", [call_id])?;
        }
        tx.commit()?;
        Ok(())
    }
}

/// An outside action's `awaiting_confirm` row, as the start route writes it (OA-R7).
pub struct NewOutsideAction<'a> {
    pub page_id: &'a str,
    pub version: i64,
    pub space_id: &'a str,
    pub user_id: &'a str,
    pub action: &'a str,
    pub key: &'a str,
    /// Hash and size of the values as sent ([`input_hash`]).
    pub input_sha256: &'a str,
    pub input_bytes: i64,
    pub confirm_id: &'a str,
    /// Seconds.
    pub expires_at: i64,
    /// The vendor tool name.
    pub tool: &'a str,
    pub connection_id: Option<&'a str>,
    pub broker_id: Option<&'a str>,
    /// SHA-256 (hex) of the built args.
    pub args_sha256: &'a str,
    /// The 200 answer, stored so a repeat of the key returns it (OA-R10).
    pub response: &'a Reply,
}

/// What [`SqliteWorkflowStore::begin_outside_action`] found.
#[derive(Debug, Clone, PartialEq)]
pub enum OutsideBegun {
    New,
    Existing(Box<CallRow>),
}

impl SqliteWorkflowStore {
    /// Writes the `awaiting_confirm` row of an outside action, or returns the row that already
    /// holds `(page, user, key)`. Check and insert are one step under the connection lock, so
    /// two starts with one key write one row.
    pub fn begin_outside_action(
        &self,
        new: &NewOutsideAction<'_>,
    ) -> Result<OutsideBegun, OrchestratorError> {
        let conn = self.spaces_conn()?;
        let existing = conn
            .query_row(
                &format!(
                    "SELECT {CALL_COLUMNS} FROM page_app_calls \
                     WHERE page_id = ?1 AND user_id = ?2 AND idempotency_key = ?3"
                ),
                params![new.page_id, new.user_id, new.key],
                call_from_row,
            )
            .optional()?;
        if let Some(row) = existing {
            return Ok(OutsideBegun::Existing(Box::new(row)));
        }
        let action: String = new.action.chars().take(MAX_ACTION_CHARS).collect();
        conn.execute(
            "INSERT INTO page_app_calls (call_id, kind, page_id, version, space_id, user_id, \
             action, idempotency_key, input_sha256, input_bytes, status, response_json, \
             cold_start, created_at, confirm_id, expires_at, tool, connection_id, broker_id, \
             args_sha256) \
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, 0, ?13, ?14, ?15, ?16, \
             ?17, ?18, ?19)",
            params![
                crate::spaces::mint_id(CALL_PREFIX),
                KIND_OUTSIDE_ACTION,
                new.page_id,
                new.version,
                new.space_id,
                new.user_id,
                action,
                new.key,
                new.input_sha256,
                new.input_bytes,
                status::AWAITING_CONFIRM,
                new.response.to_stored(),
                now_secs(),
                new.confirm_id,
                new.expires_at,
                new.tool,
                new.connection_id,
                new.broker_id,
                new.args_sha256,
            ],
        )?;
        Ok(OutsideBegun::New)
    }

    /// The row of a confirm id.
    pub fn outside_action_by_confirm(
        &self,
        confirm_id: &str,
    ) -> Result<Option<CallRow>, OrchestratorError> {
        let conn = self.spaces_conn()?;
        Ok(conn
            .query_row(
                &format!("SELECT {CALL_COLUMNS} FROM page_app_calls WHERE confirm_id = ?1"),
                params![confirm_id],
                call_from_row,
            )
            .optional()?)
    }

    /// The outside-action fields of a confirm id's row (OA-R18 to OA-R28).
    pub fn outside_row(&self, confirm_id: &str) -> Result<Option<OutsideRow>, OrchestratorError> {
        let conn = self.spaces_conn()?;
        Ok(conn
            .query_row(
                "SELECT call_id, confirm_id, page_id, version, space_id, user_id, action, status, \
                 expires_at, tool, connection_id, broker_id, args_sha256, session_id \
                 FROM page_app_calls WHERE confirm_id = ?1 AND kind = ?2",
                params![confirm_id, KIND_OUTSIDE_ACTION],
                |r| {
                    Ok(OutsideRow {
                        call_id: r.get(0)?,
                        confirm_id: r.get(1)?,
                        page_id: r.get::<_, Option<String>>(2)?.unwrap_or_default(),
                        version: r.get::<_, Option<i64>>(3)?.unwrap_or_default(),
                        space_id: r.get(4)?,
                        user_id: r.get(5)?,
                        action: r.get::<_, Option<String>>(6)?.unwrap_or_default(),
                        status: r.get(7)?,
                        expires_at: r.get::<_, Option<i64>>(8)?.unwrap_or_default(),
                        tool: r.get::<_, Option<String>>(9)?.unwrap_or_default(),
                        connection_id: r.get(10)?,
                        broker_id: r.get(11)?,
                        args_sha256: r.get::<_, Option<String>>(12)?.unwrap_or_default(),
                        session_id: r.get(13)?,
                    })
                },
            )
            .optional()?)
    }

    /// Moves an `awaiting_confirm` row that has not expired to `to` (`cancelled` or `running`).
    /// One UPDATE with the condition in its WHERE, so of two racing decisions exactly one wins
    /// (OA-R26). `true` when this call won.
    pub fn decide_outside_action(
        &self,
        confirm_id: &str,
        to: &str,
        now: i64,
    ) -> Result<bool, OrchestratorError> {
        let conn = self.spaces_conn()?;
        let changed = conn.execute(
            "UPDATE page_app_calls SET status = ?2, \
             finished_at = CASE WHEN ?2 = 'running' THEN NULL ELSE ?3 END \
             WHERE confirm_id = ?1 AND kind = ?4 AND status = 'awaiting_confirm' \
             AND expires_at > ?3",
            params![confirm_id, to, now, KIND_OUTSIDE_ACTION],
        )?;
        Ok(changed == 1)
    }

    /// An `awaiting_confirm` row past its `expires_at` becomes `expired` (OA-R24). `true` when
    /// this call changed it.
    pub fn expire_outside_action(
        &self,
        confirm_id: &str,
        now: i64,
    ) -> Result<bool, OrchestratorError> {
        let conn = self.spaces_conn()?;
        let changed = conn.execute(
            "UPDATE page_app_calls SET status = 'expired', error_code = 'confirm_expired', \
             reason = 'confirm_expired', finished_at = ?2 \
             WHERE confirm_id = ?1 AND kind = ?3 AND status = 'awaiting_confirm' \
             AND expires_at <= ?2",
            params![confirm_id, now, KIND_OUTSIDE_ACTION],
        )?;
        Ok(changed == 1)
    }

    /// Moves a row from `from` to `to`, recording the session; `true` when this call changed it.
    /// The approve path claims `pending_approval -> running` with it, so an approval runs the
    /// tool once (OA-R21).
    pub fn move_outside_action(
        &self,
        confirm_id: &str,
        from: &str,
        to: &str,
        session_id: Option<&str>,
    ) -> Result<bool, OrchestratorError> {
        let conn = self.spaces_conn()?;
        let changed = conn.execute(
            "UPDATE page_app_calls SET status = ?3, session_id = COALESCE(?4, session_id) \
             WHERE confirm_id = ?1 AND kind = ?5 AND status = ?2",
            params![confirm_id, from, to, session_id, KIND_OUTSIDE_ACTION],
        )?;
        Ok(changed == 1)
    }

    /// Writes how an outside action ended (OA-R28): status, reason, session, bytes, time and the
    /// answer. Only a row still in `from` is changed (the first ending wins).
    pub fn finish_outside_action(
        &self,
        confirm_id: &str,
        from: &str,
        end: &OutsideEnd<'_>,
        reply: &Reply,
    ) -> Result<bool, OrchestratorError> {
        let conn = self.spaces_conn()?;
        let changed = conn.execute(
            "UPDATE page_app_calls SET status = ?3, error_code = ?4, reason = ?4, \
             session_id = COALESCE(?5, session_id), bytes = ?6, response_json = ?7, \
             finished_at = ?8 \
             WHERE confirm_id = ?1 AND kind = ?9 AND status = ?2",
            params![
                confirm_id,
                from,
                end.status,
                end.reason,
                end.session_id,
                end.bytes,
                reply.to_stored(),
                now_secs(),
                KIND_OUTSIDE_ACTION
            ],
        )?;
        Ok(changed == 1)
    }

    /// When the lease of an attempt runs out (seconds), so the approve path presents the
    /// attempt's own lease again.
    pub fn attempt_expires_at(
        &self,
        run_id: &str,
        step_id: &str,
        attempt_id: &str,
    ) -> Result<Option<i64>, OrchestratorError> {
        let conn = self.spaces_conn()?;
        Ok(conn
            .query_row(
                "SELECT expires_at FROM attempts \
                 WHERE run_id = ?1 AND step_id = ?2 AND attempt_id = ?3",
                params![run_id, step_id, attempt_id],
                |r| r.get(0),
            )
            .optional()?)
    }
}

/// The outside-action fields of a call row.
#[derive(Debug, Clone, PartialEq)]
pub struct OutsideRow {
    pub call_id: String,
    pub confirm_id: String,
    pub page_id: String,
    pub version: i64,
    pub space_id: String,
    /// The page owner, who started the action.
    pub user_id: String,
    pub action: String,
    pub status: String,
    /// Seconds.
    pub expires_at: i64,
    pub tool: String,
    pub connection_id: Option<String>,
    pub broker_id: Option<String>,
    pub args_sha256: String,
    pub session_id: Option<String>,
}

/// How an outside action ended, for [`SqliteWorkflowStore::finish_outside_action`].
#[derive(Debug, Clone)]
pub struct OutsideEnd<'a> {
    pub status: &'a str,
    pub reason: Option<&'a str>,
    pub session_id: Option<&'a str>,
    pub bytes: Option<i64>,
}

/// A call row's answer is kept this long, then `response_json` is set NULL (AP-R21).
pub const RESPONSE_KEEP_SECS: i64 = 24 * 3600;
/// A call row's stderr tail is kept this long, then `stderr_tail` is set NULL (AP-R21).
pub const STDERR_KEEP_SECS: i64 = 7 * 24 * 3600;

impl SqliteWorkflowStore {
    /// Retention (AP-R21): a row 24 h old loses `response_json`, one 7 days old loses
    /// `stderr_tail`. Rows stay as the record; only the two columns are emptied. Returns the
    /// rows changed for each column.
    pub fn sweep_app_call_retention(&self, now: i64) -> Result<(usize, usize), OrchestratorError> {
        let conn = self.spaces_conn()?;
        let answers = conn.execute(
            "UPDATE page_app_calls SET response_json = NULL \
             WHERE response_json IS NOT NULL AND status != 'running' AND created_at <= ?1",
            params![now.saturating_sub(RESPONSE_KEEP_SECS)],
        )?;
        let tails = conn.execute(
            "UPDATE page_app_calls SET stderr_tail = NULL \
             WHERE stderr_tail IS NOT NULL AND created_at <= ?1",
            params![now.saturating_sub(STDERR_KEEP_SECS)],
        )?;
        // What people typed is kept 90 days (team-apps TA-R184).
        crate::app_values::sweep_in(&conn, now)?;
        Ok((answers, tails))
    }

    /// Every row still `running` becomes `failed` with a stored 503 answer, so a retry with the
    /// same key replays it (AP-R18); a going back's key is freed instead. Called at vamd start, when no call of this process can be
    /// running yet, and for a call whose machine died (AP-R34). Returns the rows changed.
    pub fn fail_running_app_calls(&self, now: i64) -> Result<usize, OrchestratorError> {
        let cut_short = "the call was cut short because the machine or vamd stopped";
        let reply = |words: String| {
            Reply::error(503, "Unavailable", "machine_unavailable", words)
                .retry_after(10)
                .to_stored()
        };
        let conn = self.spaces_conn()?;
        // A person's press of an app made of files may have been saved (full-apps FA-R44), so
        // that nobody presses twice.
        let may = format!("{cut_short}. {}", crate::app_call::MAY_BE_SAVED);
        // Noted for the activity list, an agent's press too (team-apps TA-R186).
        conn.execute(
            "UPDATE page_app_calls SET unsure = 1 WHERE status = 'running' AND kind = ?1 \
             AND page_id IN (SELECT page_id FROM pages WHERE path LIKE 'apps/%/app.blocks')",
            params![KIND_APP_CALL],
        )?;
        let small = conn.execute(
            "UPDATE page_app_calls SET status = 'failed', error_code = 'machine_unavailable', \
             response_json = ?1, finished_at = ?2 \
             WHERE status = 'running' AND kind = ?3 AND pressed_by <> 'agent' \
             AND page_id IN (SELECT page_id FROM pages WHERE path LIKE 'apps/%/app.blocks')",
            params![reply(may), now, KIND_APP_CALL],
        )?;
        // A going back ends its row in the same commit as its version, so one that still runs
        // stored nothing: its key is free (team-apps TA-R149).
        let restores = conn.execute(
            "UPDATE page_app_calls SET status = 'failed', error_code = 'machine_unavailable', \
             response_json = ?1, finished_at = ?2, idempotency_key = NULL \
             WHERE status = 'running' AND kind = ?3",
            params![reply(cut_short.to_string()), now, KIND_VERSION_RESTORE],
        )?;
        let others = conn.execute(
            "UPDATE page_app_calls SET status = 'failed', error_code = 'machine_unavailable', \
             response_json = ?1, finished_at = ?2 WHERE status = 'running'",
            params![reply(cut_short.to_string()), now],
        )?;
        Ok(small + restores + others)
    }

    /// The `state` of the newest successful call on a page whose stored answer is still kept
    /// (24 h, AP-R21); `None` when there is none (AP-R35). With `only_version`, of the calls
    /// that ran that version: an app made of files shows no data of older questions (FA-R47).
    pub fn newest_call_state(
        &self,
        page_id: &str,
        only_version: Option<i64>,
    ) -> Result<Option<Value>, OrchestratorError> {
        let conn = self.spaces_conn()?;
        let mut stmt = conn.prepare(
            "SELECT response_json FROM page_app_calls \
             WHERE page_id = ?1 AND kind = ?2 AND status = ?3 AND response_json IS NOT NULL \
             AND (?4 IS NULL OR version = ?4) \
             ORDER BY created_at DESC, rowid DESC",
        )?;
        let of = params![page_id, KIND_APP_CALL, status::OK, only_version];
        let rows = stmt.query_map(of, |r| r.get::<_, String>(0))?;
        for text in rows {
            let state = Reply::from_stored(&text?)
                // The state of a place is not the picture of the app (FA-R261).
                .filter(|reply| reply.body.get("at").is_none())
                .and_then(|reply| reply.body.get("state").cloned())
                .filter(Value::is_object);
            if state.is_some() {
                return Ok(state);
            }
        }
        Ok(None)
    }

    /// The presses a run's receipt lists, oldest first: a person's that ran on its session
    /// (AP-R24), and its own agent's that were handed to any machine of the run (UA-R39).
    pub fn app_calls_for_receipt(
        &self,
        session_id: &str,
        run_id: &str,
    ) -> Result<Vec<CallRow>, OrchestratorError> {
        let conn = self.spaces_conn()?;
        let mut stmt = conn.prepare(&format!(
            "SELECT {CALL_COLUMNS} FROM page_app_calls WHERE kind = ?3 AND \
             ((session_id = ?1 AND pressed_by <> 'agent') \
              OR (run_id = ?2 AND pressed_by = 'agent' AND session_id IS NOT NULL)) \
             ORDER BY created_at, rowid"
        ))?;
        let rows = stmt.query_map(params![session_id, run_id, KIND_APP_CALL], call_from_row)?;
        rows.collect::<Result<Vec<_>, _>>()
            .map_err(OrchestratorError::Database)
    }
}

/// Drops the stored answers of a page's presses, in the caller's transaction. An outside action
/// that waits for a yes keeps its text (DS-R317, DS-R330).
pub(crate) fn forget_answers_in(
    conn: &rusqlite::Connection,
    page_id: &str,
) -> rusqlite::Result<usize> {
    conn.execute(
        "UPDATE page_app_calls SET response_json = NULL
         WHERE page_id = ?1 AND kind = ?2 AND status <> 'running' AND response_json IS NOT NULL",
        params![page_id, KIND_APP_CALL],
    )
}

/// What waited for a person when an app's data was deleted.
#[derive(Debug, Default)]
pub(crate) struct Forgotten {
    /// The confirms whose values are still in memory.
    pub confirm_ids: Vec<String>,
    /// The runs that approvals were raised under.
    pub run_ids: Vec<String>,
}

/// Drops every stored answer and error text of a page's calls, and cancels its outside actions
/// that wait for a confirm or an approval, with their values, in the caller's transaction
/// (DS-R326, DS-R330).
pub(crate) fn forget_calls_in(
    conn: &rusqlite::Connection,
    page_id: &str,
) -> Result<Forgotten, OrchestratorError> {
    let mut forgotten = Forgotten::default();
    let waiting: Vec<(String, String)> = {
        let mut stmt = conn.prepare(
            "SELECT confirm_id, status FROM page_app_calls
             WHERE page_id = ?1 AND kind = ?2 AND confirm_id IS NOT NULL
               AND status IN (?3, ?4)",
        )?;
        let of = params![
            page_id,
            KIND_OUTSIDE_ACTION,
            status::AWAITING_CONFIRM,
            status::PENDING_APPROVAL
        ];
        let rows = stmt.query_map(of, |r| Ok((r.get(0)?, r.get(1)?)))?;
        rows.collect::<rusqlite::Result<_>>()?
    };
    for (confirm_id, was) in waiting {
        conn.execute(
            "UPDATE page_app_calls SET status = ?2, error_code = 'data_deleted',
                reason = 'data_deleted', finished_at = ?3
             WHERE confirm_id = ?1",
            params![confirm_id, status::CANCELLED, now_secs()],
        )?;
        if was == status::PENDING_APPROVAL {
            let raised: Option<(String, Option<String>)> = conn
                .query_row(
                    "SELECT run_id, approval_id FROM effect_journal
                     WHERE call_id = ?1 AND state = 'intended' LIMIT 1",
                    [&confirm_id],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
                .optional()?;
            if let Some((run_id, approval_id)) = raised {
                conn.execute(
                    "UPDATE effect_journal SET state = 'failed', detail = 'data_deleted',
                        updated_at = ?3
                     WHERE run_id = ?1 AND call_id = ?2 AND state = 'intended'",
                    params![run_id, confirm_id, now_secs() * 1000],
                )?;
                if let Some(approval_id) = approval_id {
                    conn.execute(
                        "UPDATE approvals SET requested_args_json = '{}', card_json = NULL,
                            amended_args_json = NULL,
                            decision_revision = decision_revision + (decision IS NULL),
                            decision = COALESCE(decision, 'CANCELLED')
                         WHERE request_id = ?1",
                        [&approval_id],
                    )?;
                    crate::notifications::resolve(conn, &approval_id, "superseded", None)?;
                }
                forgotten.run_ids.push(run_id);
            }
        }
        forgotten.confirm_ids.push(confirm_id);
    }
    conn.execute(
        "UPDATE page_app_calls SET response_json = NULL, stderr_tail = NULL
         WHERE page_id = ?1 AND (response_json IS NOT NULL OR stderr_tail IS NOT NULL)",
        [page_id],
    )?;
    crate::app_values::forget_in(conn, page_id)?;
    Ok(forgotten)
}

/// The last `max` bytes of `bytes` as text (a cut multi-byte character becomes U+FFFD).
pub fn tail_text(bytes: &[u8], max: usize) -> String {
    let start = bytes.len().saturating_sub(max);
    String::from_utf8_lossy(&bytes[start..]).into_owned()
}

pub use vam_spec::app_output::clip_chars;

#[cfg(test)]
mod tests {
    use super::*;

    /// FA-R258, FA-R260: the key's hash of a press without a place or a version stays as it was.
    #[test]
    fn a_place_and_a_version_count_for_the_hash_only_when_they_are_sent() {
        let input = json!({"title": "tea"});
        let plain = sent_hash("add", &input, None, None);
        // The SHA-256 of `["add",{"title":"tea"}]`.
        assert_eq!(
            plain.0,
            "15b972e039c8fe766f2bad30979c482d00529c7cd60a61faea5e6e6c4326520c"
        );
        let at = json!({"screen": "people"});
        let other = json!({"screen": "notes"});
        let hashes = [
            plain,
            sent_hash("add", &input, Some(&at), None),
            sent_hash("add", &input, Some(&other), None),
            sent_hash("add", &input, None, Some(1)),
            sent_hash("add", &input, None, Some(2)),
            sent_hash("add", &input, Some(&at), Some(1)),
        ];
        let different: std::collections::HashSet<_> = hashes.iter().map(|h| &h.0).collect();
        assert_eq!(different.len(), hashes.len());
    }

    #[test]
    fn the_hash_ignores_key_order_and_names_the_action() {
        let (a, n) = input_hash("add", &json!({"a": 1, "b": 2}));
        let (b, _) = input_hash("add", &json!({"b": 2, "a": 1}));
        let (c, _) = input_hash("sub", &json!({"a": 1, "b": 2}));
        assert_eq!(a, b);
        assert_ne!(a, c);
        assert_eq!(n, 13);
    }

    #[test]
    fn a_reply_survives_its_row() {
        let r = Reply::error(429, "ResourceExhausted", "app_busy", "busy")
            .retry_after(10)
            .with("x", json!(1));
        let back = Reply::from_stored(&r.to_stored()).unwrap();
        assert_eq!(back, r);
        assert_eq!(back.error_code(), Some("app_busy"));
        assert_eq!(back.body["retryable"], json!(true));
    }

    #[test]
    fn tails_and_clips_keep_the_end_and_the_start() {
        assert_eq!(tail_text(b"abcdef", 3), "def");
        assert_eq!(tail_text(b"ab", 10), "ab");
        assert_eq!(clip_chars("héllo", 2), "hé");
    }
    fn new_row(store: &SqliteWorkflowStore, key: &str) -> String {
        let begun = store
            .begin_app_call(&NewCall {
                page_id: "pg_1",
                version: 1,
                space_id: "sp_1",
                user_id: "u",
                action: "add",
                key: Some(key),
                input_sha256: "h",
                input_bytes: 2,
                agent_run: None,
            })
            .unwrap();
        match begun {
            Begun::New { call_id } => call_id,
            other => panic!("{other:?}"),
        }
    }

    fn age(store: &SqliteWorkflowStore, call_id: &str, created_at: i64) {
        store
            .spaces_conn()
            .unwrap()
            .execute(
                "UPDATE page_app_calls SET created_at = ?2 WHERE call_id = ?1",
                params![call_id, created_at],
            )
            .unwrap();
    }

    fn end_with_tail(store: &SqliteWorkflowStore, call_id: &str) {
        let reply = Reply::error(422, "InvalidArgument", "handler_exit", "exit 3");
        store
            .finish_app_call(
                call_id,
                &Finish {
                    status: status::FAILED,
                    error_code: Some("handler_exit"),
                    exit_code: Some(3),
                    stderr_tail: Some("boom"),
                    session_id: Some("sess-1"),
                    cold_start: false,
                    release_key: false,
                },
                &reply,
            )
            .unwrap();
    }

    fn end_ok(store: &SqliteWorkflowStore, call_id: &str, state: Value) {
        let reply = Reply::ok(json!({ "status": "ok", "state": state }));
        store
            .finish_app_call(
                call_id,
                &Finish {
                    status: status::OK,
                    error_code: None,
                    exit_code: Some(0),
                    stderr_tail: None,
                    session_id: Some("sess-1"),
                    cold_start: false,
                    release_key: false,
                },
                &reply,
            )
            .unwrap();
    }

    #[test]
    fn the_newest_successful_call_state_wins_and_failures_and_expired_answers_do_not() {
        let store = SqliteWorkflowStore::in_memory().unwrap();
        assert_eq!(store.newest_call_state("pg_1", None).unwrap(), None);
        let (a, b, c, d) = (
            new_row(&store, "a"),
            new_row(&store, "b"),
            new_row(&store, "c"),
            new_row(&store, "d"),
        );
        end_ok(&store, &a, json!({ "count": 1 }));
        end_ok(&store, &b, json!({ "count": 2 }));
        end_with_tail(&store, &c);
        for (id, at) in [(&a, 100), (&b, 200), (&c, 300), (&d, 400)] {
            age(&store, id, at);
        }
        // `d` is still running (no answer), `c` failed: `b` is the newest success.
        assert_eq!(
            store.newest_call_state("pg_1", None).unwrap(),
            Some(json!({ "count": 2 }))
        );
        // Another page's calls are not read.
        assert_eq!(store.newest_call_state("pg_2", None).unwrap(), None);
        // Once `b`'s answer is emptied (past its 24 h), `a` is the newest that is kept.
        store
            .spaces_conn()
            .unwrap()
            .execute(
                "UPDATE page_app_calls SET response_json = NULL WHERE call_id = ?1",
                params![b],
            )
            .unwrap();
        assert_eq!(
            store.newest_call_state("pg_1", None).unwrap(),
            Some(json!({ "count": 1 }))
        );
    }

    #[test]
    fn retention_empties_the_answer_at_24_hours_and_the_stderr_at_7_days() {
        let store = SqliteWorkflowStore::in_memory().unwrap();
        let now = 2_000_000_000;
        let fresh = new_row(&store, "fresh");
        let day = new_row(&store, "day");
        let week = new_row(&store, "week");
        for id in [&fresh, &day, &week] {
            end_with_tail(&store, id);
        }
        age(&store, &fresh, now - RESPONSE_KEEP_SECS + 60);
        age(&store, &day, now - RESPONSE_KEEP_SECS);
        age(&store, &week, now - STDERR_KEEP_SECS);

        let (answers, tails) = store.sweep_app_call_retention(now).unwrap();
        assert_eq!((answers, tails), (2, 1));
        let row = |id: &str| store.app_call(id).unwrap().unwrap();
        // Under 24 h: both kept.
        assert!(row(&fresh).response_json.is_some());
        assert_eq!(row(&fresh).stderr_tail.as_deref(), Some("boom"));
        // 24 h: the answer goes, the tail stays.
        assert!(row(&day).response_json.is_none());
        assert_eq!(row(&day).stderr_tail.as_deref(), Some("boom"));
        // 7 days: both go; the row stays as the record.
        assert!(row(&week).response_json.is_none());
        assert!(row(&week).stderr_tail.is_none());
        assert_eq!(row(&week).error_code.as_deref(), Some("handler_exit"));
        // A second pass changes nothing.
        assert_eq!(store.sweep_app_call_retention(now).unwrap(), (0, 0));
    }

    #[test]
    fn a_running_row_is_left_alone_by_retention() {
        let store = SqliteWorkflowStore::in_memory().unwrap();
        let id = new_row(&store, "run");
        age(&store, &id, 1);
        assert_eq!(
            store.sweep_app_call_retention(2_000_000_000).unwrap(),
            (0, 0)
        );
        assert_eq!(store.app_call(&id).unwrap().unwrap().status, "running");
    }

    #[test]
    fn running_rows_become_failed_and_replay_a_503_with_the_same_key() {
        let store = SqliteWorkflowStore::in_memory().unwrap();
        let running = new_row(&store, "k1");
        let done = new_row(&store, "k2");
        end_with_tail(&store, &done);

        assert_eq!(store.fail_running_app_calls(1_700_000_000).unwrap(), 1);
        let row = store.app_call(&running).unwrap().unwrap();
        assert_eq!(row.status, "failed");
        assert_eq!(row.error_code.as_deref(), Some("machine_unavailable"));
        assert_eq!(row.finished_at, Some(1_700_000_000));
        // The key stays: a retry replays the stored 503, never runs the call again.
        assert_eq!(row.idempotency_key.as_deref(), Some("k1"));
        let reply = row.reply().unwrap();
        assert_eq!(reply.http_status, 503);
        assert_eq!(reply.error_code(), Some("machine_unavailable"));
        // The finished row is untouched.
        assert_eq!(
            store
                .app_call(&done)
                .unwrap()
                .unwrap()
                .error_code
                .as_deref(),
            Some("handler_exit")
        );
        assert_eq!(store.fail_running_app_calls(1_700_000_001).unwrap(), 0);
    }

    #[test]
    fn calls_of_a_session_are_listed_for_its_receipt() {
        let store = SqliteWorkflowStore::in_memory().unwrap();
        let a = new_row(&store, "a");
        let _b = new_row(&store, "b");
        end_with_tail(&store, &a);
        let rows = store.app_calls_for_receipt("sess-1", "run-1").unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].call_id, a);
        assert!(store
            .app_calls_for_receipt("sess-2", "run-1")
            .unwrap()
            .is_empty());
    }
}
