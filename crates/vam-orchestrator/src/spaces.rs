//! Spaces and threads: ids are the identity, names are labels (locked decision 10).
//!
//! A Space is stored in Drive9 under its id alone (`sp_…`, no owner or agent prefix); a thread
//! lives under `.vam/threads/th_…`. The owner and the bound agent are columns of the `spaces`
//! row. Labels are plain columns: never part of a key, a directory or a lookup, so renaming one
//! is a row update. Threads are keyed by `(space_id, thread_id)`: a `th_…` id means something
//! only inside its Space.
//!
//! Every read of a Space by id goes through [`SqliteWorkflowStore::get_space`], which takes the
//! owner and answers "not found" for a foreign id exactly as for a missing one.

use rand::RngCore;
use rusqlite::{params, Connection, OptionalExtension, Row};

use crate::error::OrchestratorError;
use crate::workflow::SqliteWorkflowStore;

pub const SPACE_PREFIX: &str = "sp_";
pub const THREAD_PREFIX: &str = "th_";
/// Label of a thread the caller did not name.
pub const UNTITLED: &str = "untitled";
/// Label of a Space the caller did not name.
pub const DEFAULT_SPACE_LABEL: &str = "assistant";
/// Longest label, in characters.
pub const MAX_LABEL_CHARS: usize = 200;

const BASE32: &[u8; 32] = b"abcdefghijklmnopqrstuvwxyz234567";
/// 16 random bytes encode to 26 base32 characters (128 bits).
const ID_BYTES: usize = 16;

/// Mints `prefix` + 26 base32 characters from the OS CSPRNG (`OsRng` panics rather than
/// returning weak bytes, the right failure for an identity).
pub fn mint_id(prefix: &str) -> String {
    let mut bytes = [0u8; ID_BYTES];
    rand::rngs::OsRng.fill_bytes(&mut bytes);
    let mut id = String::with_capacity(prefix.len() + 26);
    id.push_str(prefix);
    let mut acc: u32 = 0;
    let mut bits = 0u32;
    for b in bytes {
        acc = (acc << 8) | u32::from(b);
        bits += 8;
        while bits >= 5 {
            bits -= 5;
            id.push(BASE32[((acc >> bits) & 31) as usize] as char);
        }
    }
    if bits > 0 {
        id.push(BASE32[((acc << (5 - bits)) & 31) as usize] as char);
    }
    id
}

pub(crate) fn has_id_shape(value: &str, prefix: &str) -> bool {
    value.strip_prefix(prefix).is_some_and(|rest| {
        rest.len() == 26
            && rest
                .bytes()
                .all(|c| c.is_ascii_lowercase() || (b'2'..=b'7').contains(&c))
    })
}

/// `sp_` + 26 base32 characters.
pub fn is_space_id(value: &str) -> bool {
    has_id_shape(value, SPACE_PREFIX)
}

/// `th_` + 26 base32 characters.
pub fn is_thread_id(value: &str) -> bool {
    has_id_shape(value, THREAD_PREFIX)
}

/// A label as written: any characters, trimmed, never empty, bounded. Control characters are
/// refused (a label is shown to people and written into `thread.json`).
pub fn clean_label(raw: &str, fallback: &str) -> Result<String, OrchestratorError> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Ok(fallback.to_string());
    }
    if trimmed.chars().count() > MAX_LABEL_CHARS {
        return Err(OrchestratorError::InvalidContract(format!(
            "a label is at most {MAX_LABEL_CHARS} characters"
        )));
    }
    if trimmed.chars().any(char::is_control) {
        return Err(OrchestratorError::InvalidContract(
            "a label must not contain control characters".into(),
        ));
    }
    Ok(trimmed.to_string())
}

/// Which default Space of an agent a run uses: today's draft / released split.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DefaultKind {
    Released,
    Draft,
}

impl DefaultKind {
    pub fn as_str(self) -> &'static str {
        match self {
            DefaultKind::Released => "released",
            DefaultKind::Draft => "draft",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SpaceRow {
    pub space_id: String,
    pub owner_user_id: String,
    pub agent_urn: Option<String>,
    pub label: String,
    pub is_default: bool,
    pub default_key: Option<String>,
    pub default_thread_id: Option<String>,
    pub created_via: String,
    pub created_by_grant_id: Option<String>,
    pub created_at: i64,
    pub last_active_at: i64,
    /// The App this Space belongs to; `None` until filled, or while no agent is bound.
    pub app_id: Option<String>,
    /// A kept Space is never reaped for being idle.
    pub keep: bool,
    /// The pinned agent version label (`1.2.0`, `1.0.0-draft`). NULL until a run binds it or a
    /// read backfills it from `workspace.json`; once set the row is the authority.
    pub agent_version: Option<String>,
    /// The pin before the last change, for a rollback.
    pub previous_agent_version: Option<String>,
    /// The `background_jobs.job_id` this Space is the hidden copy of; `None` for every other
    /// Space. Such a Space is left out of every list and cannot be named by a run (BG-R11).
    pub hidden_for_job: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ThreadRow {
    pub space_id: String,
    pub thread_id: String,
    pub label: String,
    pub state: String,
    pub created_via: String,
    pub created_by_grant_id: Option<String>,
    pub created_at: i64,
    /// An upgrade left this thread's history calling tools the new version may not have: the
    /// next message continues in a new thread (see `continue_thread_fresh`).
    pub fresh_start: bool,
    /// The thread this one continues, when an upgrade started it fresh.
    pub parent_thread: Option<String>,
    /// The thread that continues this one after an upgrade.
    pub continued_by: Option<String>,
    /// Stored origin kind; NULL on rows written before PA2. Read it with [`ThreadRow::origin_kind`].
    pub origin_kind: Option<String>,
    pub origin_space_id: Option<String>,
    pub origin_thread_id: Option<String>,
    pub origin_run_id: Option<String>,
    pub started_by_agent_urn: Option<String>,
    /// The request a `request` thread was opened for (`requests.request_id`); NULL otherwise.
    pub origin_request_id: Option<String>,
}

/// Who started a thread. Checked here, in the store path, not by a database CHECK (Part 2 adds
/// `request`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OriginKind {
    Person,
    SubAgent,
    Schedule,
    /// A colleague's request (AC1): the thread vamd opened for the recipient.
    Request,
    /// A background job's thread in its hidden copy Space (BG-R7).
    Background,
    /// A thread an agent opened with `open_thread`, waiting for the person (TM-R502).
    Prepared,
}

impl OriginKind {
    pub fn as_str(self) -> &'static str {
        match self {
            OriginKind::Person => "person",
            OriginKind::SubAgent => "sub_agent",
            OriginKind::Schedule => "schedule",
            OriginKind::Request => "request",
            OriginKind::Background => "background",
            OriginKind::Prepared => "prepared",
        }
    }

    /// The strict parse used on writes.
    pub fn parse_strict(value: &str) -> Result<Self, OrchestratorError> {
        match value {
            "person" => Ok(OriginKind::Person),
            "sub_agent" => Ok(OriginKind::SubAgent),
            "schedule" => Ok(OriginKind::Schedule),
            "request" => Ok(OriginKind::Request),
            "background" => Ok(OriginKind::Background),
            "prepared" => Ok(OriginKind::Prepared),
            other => Err(OrchestratorError::InvalidContract(format!(
                "unknown thread origin kind: {other}"
            ))),
        }
    }

    /// The reading for a thread with no (or an unknown) stored kind: a grant thread is a
    /// schedule's, any other a person's.
    pub fn from_created_via(created_via: &str) -> Self {
        if created_via == "grant" {
            OriginKind::Schedule
        } else {
            OriginKind::Person
        }
    }
}

impl ThreadRow {
    /// The origin kind: the stored value when it is a known kind, else the `created_via`
    /// fallback. Never writes the row.
    pub fn origin_kind(&self) -> OriginKind {
        self.origin_kind
            .as_deref()
            .and_then(|v| OriginKind::parse_strict(v).ok())
            .unwrap_or_else(|| OriginKind::from_created_via(&self.created_via))
    }
}

pub(crate) const SPACE_COLUMNS: &str =
    "space_id, owner_user_id, agent_urn, label, is_default, default_key, \
     default_thread_id, created_via, created_by_grant_id, created_at, last_active_at, \
     agent_version, previous_agent_version, app_id, keep, hidden_for_job";
const THREAD_COLUMNS: &str = "space_id, thread_id, label, state, created_via, \
     created_by_grant_id, created_at, fresh_start, parent_thread, continued_by, \
     origin_kind, origin_space_id, origin_thread_id, origin_run_id, started_by_agent_urn, \
     origin_request_id";

pub(crate) fn space_from_row(row: &Row<'_>) -> rusqlite::Result<SpaceRow> {
    Ok(SpaceRow {
        space_id: row.get(0)?,
        owner_user_id: row.get(1)?,
        agent_urn: row.get(2)?,
        label: row.get(3)?,
        is_default: row.get::<_, i64>(4)? != 0,
        default_key: row.get(5)?,
        default_thread_id: row.get(6)?,
        created_via: row.get(7)?,
        created_by_grant_id: row.get(8)?,
        created_at: row.get(9)?,
        last_active_at: row.get(10)?,
        agent_version: row.get(11)?,
        previous_agent_version: row.get(12)?,
        app_id: row.get(13)?,
        keep: row.get::<_, i64>(14)? != 0,
        hidden_for_job: row.get(15)?,
    })
}

fn thread_from_row(row: &Row<'_>) -> rusqlite::Result<ThreadRow> {
    Ok(ThreadRow {
        space_id: row.get(0)?,
        thread_id: row.get(1)?,
        label: row.get(2)?,
        state: row.get(3)?,
        created_via: row.get(4)?,
        created_by_grant_id: row.get(5)?,
        created_at: row.get(6)?,
        fresh_start: row.get::<_, i64>(7)? != 0,
        parent_thread: row.get(8)?,
        continued_by: row.get(9)?,
        origin_kind: row.get(10)?,
        origin_space_id: row.get(11)?,
        origin_thread_id: row.get(12)?,
        origin_run_id: row.get(13)?,
        started_by_agent_urn: row.get(14)?,
        origin_request_id: row.get(15)?,
    })
}

/// Creates the tables. Safe to run on every start.
pub(crate) fn initialize_schema(connection: &Connection) -> Result<(), OrchestratorError> {
    connection.execute_batch(
        "
        CREATE TABLE IF NOT EXISTS spaces (
            space_id TEXT PRIMARY KEY NOT NULL,
            app_id TEXT,
            owner_user_id TEXT NOT NULL,
            agent_urn TEXT,
            label TEXT NOT NULL,
            is_default INTEGER NOT NULL DEFAULT 0,
            default_key TEXT CHECK (default_key IS NULL OR default_key IN ('released','draft')),
            default_thread_id TEXT,
            created_via TEXT NOT NULL CHECK (created_via IN ('run','grant','api')),
            created_by_grant_id TEXT,
            created_at INTEGER NOT NULL,
            last_active_at INTEGER NOT NULL
        );
        CREATE UNIQUE INDEX IF NOT EXISTS idx_spaces_default
            ON spaces(owner_user_id, IFNULL(agent_urn, ''), default_key) WHERE is_default = 1;
        CREATE INDEX IF NOT EXISTS idx_spaces_owner ON spaces(owner_user_id, created_at, space_id);
        CREATE TABLE IF NOT EXISTS threads (
            space_id TEXT NOT NULL REFERENCES spaces(space_id),
            thread_id TEXT NOT NULL,
            label TEXT NOT NULL,
            state TEXT NOT NULL DEFAULT 'live' CHECK (state IN ('reserved','live')),
            created_via TEXT NOT NULL CHECK (created_via IN ('run','grant','api')),
            created_by_grant_id TEXT,
            created_at INTEGER NOT NULL,
            PRIMARY KEY (space_id, thread_id)
        );
        CREATE TABLE IF NOT EXISTS space_create_keys (
            owner_user_id TEXT NOT NULL,
            idempotency_key TEXT NOT NULL,
            space_id TEXT NOT NULL REFERENCES spaces(space_id),
            PRIMARY KEY (owner_user_id, idempotency_key)
        );
        ",
    )?;
    add_column_if_missing(connection, "spaces", "agent_version", "TEXT")?;
    add_column_if_missing(connection, "spaces", "previous_agent_version", "TEXT")?;
    // Set when an upgrade left this thread's history calling a tool the new version lacks.
    add_column_if_missing(
        connection,
        "threads",
        "fresh_start",
        "INTEGER NOT NULL DEFAULT 0",
    )?;
    // The permission targets a thread's runs called (allowed calls only), so an upgrade can mark
    // just the threads that used a tool the new version removed or changed.
    connection.execute_batch(
        "CREATE TABLE IF NOT EXISTS thread_tool_use (
            thread_id TEXT NOT NULL,
            target TEXT NOT NULL,
            PRIMARY KEY (thread_id, target)
        );
        CREATE TABLE IF NOT EXISTS thread_tool_use_since (
            started_at INTEGER NOT NULL
        );
        INSERT INTO thread_tool_use_since (started_at)
            SELECT CAST(strftime('%s','now') AS INTEGER)
            WHERE NOT EXISTS (SELECT 1 FROM thread_tool_use_since);",
    )?;
    add_column_if_missing(connection, "threads", "parent_thread", "TEXT")?;
    add_column_if_missing(connection, "threads", "continued_by", "TEXT")?;
    for column in [
        "origin_kind",
        "origin_space_id",
        "origin_thread_id",
        "origin_run_id",
        "started_by_agent_urn",
        "origin_request_id",
    ] {
        add_column_if_missing(connection, "threads", column, "TEXT")?;
    }
    add_column_if_missing(connection, "spaces", "keep", "INTEGER NOT NULL DEFAULT 0")?;
    // Set on the hidden copy Space of a background job (BG-R10, BG-R11).
    add_column_if_missing(connection, "spaces", "hidden_for_job", "TEXT")?;
    // Set on an app's own place (team-apps TA-R6), with its links.
    crate::app_place::initialize_schema(connection)?;
    crate::app_quota::init_schema(connection)?;
    connection.execute_batch(
        "CREATE TABLE IF NOT EXISTS space_version_keys (
            owner_user_id TEXT NOT NULL,
            idempotency_key TEXT NOT NULL,
            space_id TEXT NOT NULL,
            PRIMARY KEY (owner_user_id, idempotency_key)
        );",
    )?;
    Ok(())
}

/// `ALTER TABLE ADD COLUMN`, once: `CREATE TABLE IF NOT EXISTS` does not add columns to a table
/// an earlier node already made.
pub(crate) fn add_column_if_missing(
    connection: &Connection,
    table: &str,
    column: &str,
    definition: &str,
) -> Result<(), OrchestratorError> {
    let mut stmt = connection.prepare(&format!("PRAGMA table_info({table})"))?;
    let exists = stmt
        .query_map([], |row| row.get::<_, String>(1))?
        .collect::<Result<Vec<_>, _>>()?
        .iter()
        .any(|name| name == column);
    if !exists {
        connection.execute(
            &format!("ALTER TABLE {table} ADD COLUMN {column} {definition}"),
            [],
        )?;
    }
    Ok(())
}

pub fn now() -> i64 {
    crate::catalog::unix_timestamp()
}

fn not_found_space() -> OrchestratorError {
    OrchestratorError::NotFound("space not found".into())
}

/// Gives a Space with an agent and no App the owner's personal App for that agent (created on
/// first use). Writes only a NULL `app_id`, so a shared App's id is never overwritten.
pub(crate) fn fill_personal_app_in(
    conn: &Connection,
    owner: &str,
    space_id: &str,
    agent_urn: &str,
) -> Result<(), OrchestratorError> {
    let app_id = crate::apps::ensure_personal_app_in(conn, owner, agent_urn)?;
    conn.execute(
        "UPDATE spaces SET app_id = ?1 WHERE space_id = ?2 AND owner_user_id = ?3 \
         AND app_id IS NULL",
        params![app_id, space_id, owner],
    )?;
    Ok(())
}

impl SqliteWorkflowStore {
    /// Fills the personal App of a row that has an agent and no App, and returns the row with
    /// the new id. Best effort: a failure logs a warning and returns the row unchanged, so it
    /// never fails a run (design 4.1).
    fn with_app_filled(&self, conn: &Connection, mut row: SpaceRow) -> SpaceRow {
        let Some(agent) = row.agent_urn.clone().filter(|a| !a.is_empty()) else {
            return row;
        };
        if row.app_id.is_some() {
            return row;
        }
        let result = fill_personal_app_in(conn, &row.owner_user_id, &row.space_id, &agent)
            .and_then(|()| get_space_in(conn, &row.owner_user_id, &row.space_id));
        match result {
            Ok(filled) => row = filled,
            Err(e) => tracing::warn!(space_id = %row.space_id, "personal app fill skipped: {e}"),
        }
        row
    }

    pub(crate) fn spaces_conn(
        &self,
    ) -> Result<std::sync::MutexGuard<'_, Connection>, OrchestratorError> {
        self.connection
            .lock()
            .map_err(|_| OrchestratorError::StorageUnavailable)
    }

    /// The one access function: a Space by id **for this owner**. A foreign id answers the same
    /// "not found" as a missing one, so an id leaks nothing about who holds it.
    pub fn get_space(&self, owner: &str, space_id: &str) -> Result<SpaceRow, OrchestratorError> {
        let conn = self.spaces_conn()?;
        get_space_in(&conn, owner, space_id)
    }

    /// Fills the personal App of a Space read by id (a row made before Apps, or whose agent was
    /// bound later). Best effort; see `with_app_filled`.
    pub fn fill_space_app(&self, row: SpaceRow) -> SpaceRow {
        match self.spaces_conn() {
            Ok(conn) => self.with_app_filled(&conn, row),
            Err(_) => row,
        }
    }

    /// A thread by id inside the Space the caller names, owner checked first.
    /// Whether the thread is in a workspace of this person.
    pub(crate) fn owns_thread(
        &self,
        owner: &str,
        thread_id: &str,
    ) -> Result<bool, OrchestratorError> {
        Ok(self.spaces_conn()?.query_row(
            "SELECT EXISTS (SELECT 1 FROM threads t JOIN spaces s ON s.space_id = t.space_id
             WHERE t.thread_id = ?2 AND s.owner_user_id = ?1)",
            params![owner, thread_id],
            |r| r.get(0),
        )?)
    }

    pub fn get_thread(
        &self,
        owner: &str,
        space_id: &str,
        thread_id: &str,
    ) -> Result<ThreadRow, OrchestratorError> {
        let conn = self.spaces_conn()?;
        get_thread_in(&conn, owner, space_id, thread_id)
    }

    /// The owner's default Space for an agent and a draft / released side, created on first use.
    /// `label` names it only when it is created.
    pub fn default_space(
        &self,
        owner: &str,
        agent_urn: Option<&str>,
        kind: DefaultKind,
        label: &str,
    ) -> Result<SpaceRow, OrchestratorError> {
        let conn = self.spaces_conn()?;
        let row = default_space_in(&conn, owner, agent_urn, kind, label)?;
        Ok(self.with_app_filled(&conn, row))
    }

    /// The owner's default Space for `agent_urn` and `kind`, `None` when it does not exist yet.
    /// Read-only: unlike [`Self::default_space`] it never creates the row.
    pub fn find_default_space(
        &self,
        owner: &str,
        agent_urn: &str,
        kind: DefaultKind,
    ) -> Result<Option<SpaceRow>, OrchestratorError> {
        let conn = self.spaces_conn()?;
        Ok(conn
            .query_row(
                &format!(
                    "SELECT {SPACE_COLUMNS} FROM spaces WHERE owner_user_id = ?1 \
                     AND IFNULL(agent_urn, '') = ?2 AND is_default = 1 AND default_key = ?3 \
                     AND app_place_of IS NULL"
                ),
                params![owner, agent_urn, kind.as_str()],
                space_from_row,
            )
            .optional()?)
    }

    /// A new (non-default) Space for the owner, labelled as given and bound to `agent_urn` when
    /// it is known. Used by the API that creates Spaces and by grants (`created_by_grant_id`).
    pub fn create_space(
        &self,
        owner: &str,
        agent_urn: Option<&str>,
        label: &str,
        created_via: &str,
        created_by_grant_id: Option<&str>,
    ) -> Result<SpaceRow, OrchestratorError> {
        let space_id = mint_id(SPACE_PREFIX);
        let agent = agent_urn.filter(|u| !u.is_empty());
        let conn = self.spaces_conn()?;
        let t = now();
        conn.execute(
            "INSERT INTO spaces (space_id, owner_user_id, agent_urn, label, is_default, \
             created_via, created_by_grant_id, created_at, last_active_at) \
             VALUES (?1, ?2, ?3, ?4, 0, ?5, ?6, ?7, ?7)",
            params![
                space_id,
                owner,
                agent,
                label,
                created_via,
                created_by_grant_id,
                t
            ],
        )?;
        let row = get_space_in(&conn, owner, &space_id)?;
        Ok(self.with_app_filled(&conn, row))
    }

    /// Creates a Space once per (owner, idempotency key): a retry with the same key returns the
    /// Space the first call made. The connection lock makes the check and the insert one step.
    pub fn create_space_once(
        &self,
        owner: &str,
        idempotency_key: &str,
        agent_urn: &str,
        label: &str,
    ) -> Result<SpaceRow, OrchestratorError> {
        // `app:` keys are derived from an App's caller ref (`app_spaces.rs`); a caller's own
        // key may not start there, so the two never collide.
        if idempotency_key.starts_with(crate::app_spaces::APP_REF_KEY_PREFIX) {
            return Err(OrchestratorError::InvalidContract(
                "an Idempotency-Key may not start with 'app:'".into(),
            ));
        }
        let conn = self.spaces_conn()?;
        let existing: Option<String> = conn
            .query_row(
                "SELECT space_id FROM space_create_keys WHERE owner_user_id = ?1 \
                 AND idempotency_key = ?2",
                params![owner, idempotency_key],
                |r| r.get(0),
            )
            .optional()?;
        if let Some(space_id) = existing {
            let row = get_space_in(&conn, owner, &space_id)?;
            return Ok(self.with_app_filled(&conn, row));
        }
        let space_id = mint_id(SPACE_PREFIX);
        let t = now();
        conn.execute(
            "INSERT INTO spaces (space_id, owner_user_id, agent_urn, label, is_default, \
             created_via, created_at, last_active_at) VALUES (?1, ?2, ?3, ?4, 0, 'api', ?5, ?5)",
            params![space_id, owner, agent_urn, label, t],
        )?;
        conn.execute(
            "INSERT INTO space_create_keys (owner_user_id, idempotency_key, space_id) \
             VALUES (?1, ?2, ?3)",
            params![owner, idempotency_key, space_id],
        )?;
        let row = get_space_in(&conn, owner, &space_id)?;
        Ok(self.with_app_filled(&conn, row))
    }

    /// Renames a Space in place: only the label changes. Same call twice, same result.
    pub fn rename_space(
        &self,
        owner: &str,
        space_id: &str,
        label: &str,
    ) -> Result<SpaceRow, OrchestratorError> {
        let conn = self.spaces_conn()?;
        get_space_in(&conn, owner, space_id)?;
        conn.execute(
            "UPDATE spaces SET label = ?3 WHERE space_id = ?1 AND owner_user_id = ?2",
            params![space_id, owner, label],
        )?;
        get_space_in(&conn, owner, space_id)
    }

    /// Renames a thread in place (owner and Space checked first): only the label changes.
    pub fn rename_thread(
        &self,
        owner: &str,
        space_id: &str,
        thread_id: &str,
        label: &str,
    ) -> Result<ThreadRow, OrchestratorError> {
        let conn = self.spaces_conn()?;
        get_thread_in(&conn, owner, space_id, thread_id)?;
        conn.execute(
            "UPDATE threads SET label = ?3 WHERE space_id = ?1 AND thread_id = ?2",
            params![space_id, thread_id, label],
        )?;
        get_thread_in(&conn, owner, space_id, thread_id)
    }

    /// Binds the agent of a Space that has none yet (the first run). A bound Space is unchanged.
    pub fn bind_space_agent(
        &self,
        owner: &str,
        space_id: &str,
        agent_urn: &str,
    ) -> Result<(), OrchestratorError> {
        let conn = self.spaces_conn()?;
        let bound = conn.execute(
            "UPDATE spaces SET agent_urn = ?3 WHERE space_id = ?1 AND owner_user_id = ?2 \
             AND (agent_urn IS NULL OR agent_urn = '') AND is_default = 0 \
             AND app_place_of IS NULL",
            params![space_id, owner, agent_urn],
        )?;
        if bound > 0 {
            if let Err(e) = fill_personal_app_in(&conn, owner, space_id, agent_urn) {
                tracing::warn!(space_id, "personal app fill skipped: {e}");
            }
        }
        Ok(())
    }

    /// A new thread in the Space (owner checked), labelled as written or [`UNTITLED`].
    pub fn create_thread(
        &self,
        owner: &str,
        space_id: &str,
        label: &str,
        created_via: &str,
    ) -> Result<ThreadRow, OrchestratorError> {
        let conn = self.spaces_conn()?;
        get_space_in(&conn, owner, space_id)?;
        let thread_id = mint_id(THREAD_PREFIX);
        let t = now();
        let origin =
            OriginKind::parse_strict(OriginKind::from_created_via(created_via).as_str())?.as_str();
        conn.execute(
            "INSERT INTO threads (space_id, thread_id, label, state, created_via, created_at, \
             origin_kind) VALUES (?1, ?2, ?3, 'live', ?4, ?5, ?6)",
            params![space_id, thread_id, label, created_via, t, origin],
        )?;
        conn.execute(
            "UPDATE spaces SET last_active_at = ?2, \
             default_thread_id = COALESCE(default_thread_id, ?3) WHERE space_id = ?1",
            params![space_id, t, thread_id],
        )?;
        get_thread_in(&conn, owner, space_id, &thread_id)
    }

    /// After an upgrade that changed the tool surface: marks every live thread of the Space
    /// that has history to continue in a new thread. A prepared thread that waits for its
    /// answer stays where it is (TM-R511). Returns the marked ids.
    pub fn mark_threads_fresh_start(
        &self,
        owner: &str,
        space_id: &str,
    ) -> Result<Vec<String>, OrchestratorError> {
        let conn = self.spaces_conn()?;
        get_space_in(&conn, owner, space_id)?;
        let mut stmt = conn.prepare(
            "SELECT thread_id FROM threads WHERE space_id = ?1 AND state = 'live' \
             AND fresh_start = 0 ORDER BY created_at, thread_id",
        )?;
        let ids = stmt
            .query_map(params![space_id], |r| r.get::<_, String>(0))?
            .collect::<Result<Vec<_>, _>>()?;
        let mut marked = Vec::new();
        for id in ids {
            if crate::open_thread::waits_for_answer(&conn, space_id, &id)? {
                continue;
            }
            conn.execute(
                "UPDATE threads SET fresh_start = 1 WHERE space_id = ?1 AND thread_id = ?2",
                params![space_id, id],
            )?;
            marked.push(id);
        }
        Ok(marked)
    }

    /// Notes that a thread's run called `target`. Best effort: a failure is ignored.
    pub fn record_thread_tool_use(&self, thread_id: &str, target: &str) {
        if thread_id.is_empty() || target.is_empty() {
            return;
        }
        if let Ok(conn) = self.spaces_conn() {
            let _ = conn.execute(
                "INSERT OR IGNORE INTO thread_tool_use (thread_id, target) VALUES (?1, ?2)",
                params![thread_id, target],
            );
        }
    }

    /// After an upgrade that changed only skill tools: marks the live threads of the Space that
    /// called a target in `changed`, and the threads with no record of any call (the host cannot
    /// say what they used, so replay is the unsafe choice). A prepared thread that waits for its
    /// answer stays where it is (TM-R511). Returns the marked ids.
    pub fn mark_threads_fresh_start_using(
        &self,
        owner: &str,
        space_id: &str,
        changed: &std::collections::BTreeSet<String>,
    ) -> Result<Vec<String>, OrchestratorError> {
        let conn = self.spaces_conn()?;
        get_space_in(&conn, owner, space_id)?;
        let mut stmt = conn.prepare(
            "SELECT thread_id, created_at FROM threads WHERE space_id = ?1 AND state = 'live' \
             AND fresh_start = 0 ORDER BY created_at, thread_id",
        )?;
        let candidates = stmt
            .query_map(params![space_id], |r| {
                Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?))
            })?
            .collect::<Result<Vec<_>, _>>()?;
        // Calls are recorded from this moment; a thread older than it has history we did not
        // record, so its record says nothing about what it used.
        let since: i64 = conn
            .query_row(
                "SELECT MIN(started_at) FROM thread_tool_use_since",
                [],
                |r| r.get::<_, Option<i64>>(0),
            )?
            .unwrap_or(0);
        let mut marked = Vec::new();
        for (id, created_at) in candidates {
            if crate::open_thread::waits_for_answer(&conn, space_id, &id)? {
                continue;
            }
            let mut used_stmt =
                conn.prepare("SELECT target FROM thread_tool_use WHERE thread_id = ?1")?;
            let used = used_stmt
                .query_map(params![id], |r| r.get::<_, String>(0))?
                .collect::<Result<Vec<_>, _>>()?;
            if created_at < since || used.is_empty() || used.iter().any(|t| changed.contains(t)) {
                conn.execute(
                    "UPDATE threads SET fresh_start = 1 WHERE space_id = ?1 AND thread_id = ?2",
                    params![space_id, id],
                )?;
                marked.push(id);
            }
        }
        Ok(marked)
    }

    /// A rollback to the surface the threads were written under clears the marks.
    pub fn clear_threads_fresh_start(
        &self,
        owner: &str,
        space_id: &str,
    ) -> Result<(), OrchestratorError> {
        let conn = self.spaces_conn()?;
        get_space_in(&conn, owner, space_id)?;
        conn.execute(
            "UPDATE threads SET fresh_start = 0 WHERE space_id = ?1 AND continued_by IS NULL",
            params![space_id],
        )?;
        Ok(())
    }

    /// The thread that continues a marked thread: the one an earlier message already started,
    /// else a new thread linked back by `parent_thread`. The old thread's log is not touched.
    pub fn continue_thread_fresh(
        &self,
        owner: &str,
        space_id: &str,
        thread_id: &str,
    ) -> Result<ThreadRow, OrchestratorError> {
        let conn = self.spaces_conn()?;
        let old = get_thread_in(&conn, owner, space_id, thread_id)?;
        if let Some(next) = old.continued_by.as_deref() {
            return get_thread_in(&conn, owner, space_id, next);
        }
        let new_id = mint_id(THREAD_PREFIX);
        // The continuation keeps the origin of the thread it continues (its stored columns, or
        // the `created_via` reading when they are NULL).
        let kind = OriginKind::parse_strict(old.origin_kind().as_str())?.as_str();
        // The new thread, the request it takes over and the link are one step (AC-R301): a stop
        // in between leaves none of them, so a retry never strands an open request.
        let tx = conn.unchecked_transaction()?;
        tx.execute(
            "INSERT INTO threads (space_id, thread_id, label, state, created_via, created_at, \
             parent_thread, origin_kind, origin_space_id, origin_thread_id, origin_run_id, \
             started_by_agent_urn, origin_request_id) \
             VALUES (?1, ?2, ?3, 'live', 'api', ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)",
            params![
                space_id,
                new_id,
                old.label,
                now(),
                thread_id,
                kind,
                old.origin_space_id,
                old.origin_thread_id,
                old.origin_run_id,
                old.started_by_agent_urn,
                old.origin_request_id
            ],
        )?;
        // An open request this thread holds moves with it, so the reply check and the thread
        // view find it from the continuing thread (AC-R301). An ended one stays put (AC-R302).
        if let Some(request_id) = old.origin_request_id.as_deref() {
            let moved = tx.execute(
                "UPDATE requests SET to_thread_id = ?3 WHERE request_id = ?1 \
                 AND to_space_id = ?2 AND to_thread_id = ?4 AND state = 'open'",
                params![request_id, space_id, new_id, thread_id],
            )?;
            // Her open `request.received` follows the request to the thread that holds it.
            if moved > 0 {
                crate::notifications::move_request_received(&tx, request_id, &new_id)?;
            }
        }
        tx.execute(
            "UPDATE threads SET continued_by = ?3 WHERE space_id = ?1 AND thread_id = ?2",
            params![space_id, thread_id, new_id],
        )?;
        // A paused chat stays paused in the thread that continues it.
        crate::whose_words::copy_chat_mark(&tx, space_id, thread_id, &new_id)?;
        tx.commit()?;
        get_thread_in(&conn, owner, space_id, &new_id)
    }

    /// Marks the Space as used now.
    pub fn touch_space(&self, owner: &str, space_id: &str) -> Result<(), OrchestratorError> {
        let conn = self.spaces_conn()?;
        conn.execute(
            "UPDATE spaces SET last_active_at = ?3 WHERE space_id = ?1 AND owner_user_id = ?2 \
             AND app_place_of IS NULL",
            params![space_id, owner, now()],
        )?;
        Ok(())
    }

    /// The owner's Spaces, oldest first, after `after` (a `(created_at, space_id)` cursor).
    pub fn list_spaces(
        &self,
        owner: &str,
        agent_urn: Option<&str>,
        after: Option<(i64, String)>,
        limit: usize,
    ) -> Result<Vec<SpaceRow>, OrchestratorError> {
        let conn = self.spaces_conn()?;
        let (after_t, after_id) = after.unwrap_or((i64::MIN, String::new()));
        let mut stmt = conn.prepare(&format!(
            "SELECT {SPACE_COLUMNS} FROM spaces WHERE owner_user_id = ?1 \
             AND (?2 IS NULL OR agent_urn = ?2) AND (created_at, space_id) > (?3, ?4) \
             AND hidden_for_job IS NULL AND app_place_of IS NULL \
             AND (app_id IS NULL OR app_id NOT IN (SELECT app_id FROM apps WHERE kind = 'shared')) \
             ORDER BY created_at, space_id LIMIT ?5"
        ))?;
        let rows = stmt
            .query_map(
                params![owner, agent_urn, after_t, after_id, limit as i64],
                space_from_row,
            )?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(rows)
    }

    /// Ids of the owner's default Spaces (released and draft) bound to `agent_urn`. Read only:
    /// unlike [`Self::default_space`] it never creates one.
    pub fn default_space_ids(
        &self,
        owner: &str,
        agent_urn: &str,
    ) -> Result<Vec<String>, OrchestratorError> {
        let conn = self.spaces_conn()?;
        let mut stmt = conn.prepare(
            "SELECT space_id FROM spaces WHERE owner_user_id = ?1 \
             AND IFNULL(agent_urn, '') = ?2 AND is_default = 1 AND hidden_for_job IS NULL \
             AND app_place_of IS NULL",
        )?;
        let rows = stmt
            .query_map(params![owner, agent_urn], |row| row.get::<_, String>(0))?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(rows)
    }

    /// A live thread `thread_id` that is a sub-agent child thread in a Space the owner holds
    /// and that is bound to `agent_urn`. Read only. Any miss (foreign, missing, another
    /// agent's, not a child thread, an App's Space) is `None`.
    pub fn find_child_thread(
        &self,
        owner: &str,
        agent_urn: &str,
        thread_id: &str,
    ) -> Result<Option<(SpaceRow, ThreadRow)>, OrchestratorError> {
        let space_id = {
            let conn = self.spaces_conn()?;
            conn.query_row(
                "SELECT t.space_id FROM threads t JOIN spaces s ON s.space_id = t.space_id \
                 WHERE t.thread_id = ?1 AND s.owner_user_id = ?2 AND s.agent_urn = ?3 \
                 AND t.state = 'live' AND t.origin_kind = 'sub_agent' \
                 ORDER BY t.created_at LIMIT 1",
                params![thread_id, owner, agent_urn],
                |row| row.get::<_, String>(0),
            )
            .optional()?
        };
        let Some(space_id) = space_id else {
            return Ok(None);
        };
        let space = self.get_space(owner, &space_id)?;
        if self.is_shared_app_space(&space) {
            return Ok(None);
        }
        let thread = self.get_thread(owner, &space_id, thread_id)?;
        Ok(Some((space, thread)))
    }

    /// The threads of a Space (owner checked), oldest first.
    pub fn list_thread_rows(
        &self,
        owner: &str,
        space_id: &str,
    ) -> Result<Vec<ThreadRow>, OrchestratorError> {
        let conn = self.spaces_conn()?;
        get_space_in(&conn, owner, space_id)?;
        let mut stmt = conn.prepare(&format!(
            "SELECT {THREAD_COLUMNS} FROM threads WHERE space_id = ?1 ORDER BY created_at, thread_id"
        ))?;
        let rows = stmt
            .query_map(params![space_id], thread_from_row)?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(rows)
    }
}

/// [`SqliteWorkflowStore::default_space`] on a connection the caller holds (inside its
/// transaction), without the personal App fill.
pub(crate) fn default_space_in(
    conn: &Connection,
    owner: &str,
    agent_urn: Option<&str>,
    kind: DefaultKind,
    label: &str,
) -> Result<SpaceRow, OrchestratorError> {
    let agent = agent_urn.filter(|u| !u.is_empty());
    let t = now();
    // The partial unique index makes a racing create a no-op; the select then finds the
    // winner's row.
    conn.execute(
        "INSERT OR IGNORE INTO spaces (space_id, owner_user_id, agent_urn, label, is_default, \
         default_key, created_via, created_at, last_active_at) \
         VALUES (?1, ?2, ?3, ?4, 1, ?5, 'run', ?6, ?6)",
        params![mint_id(SPACE_PREFIX), owner, agent, label, kind.as_str(), t],
    )?;
    conn.query_row(
        &format!(
            "SELECT {SPACE_COLUMNS} FROM spaces WHERE owner_user_id = ?1 \
             AND IFNULL(agent_urn, '') = ?2 AND is_default = 1 AND default_key = ?3"
        ),
        params![owner, agent.unwrap_or(""), kind.as_str()],
        space_from_row,
    )
    .optional()?
    .ok_or_else(not_found_space)
}

/// Where a sub-agent thread came from (PA-R211): the asking run's Space, thread and run, and
/// the agent that asked.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SubAgentOrigin {
    pub from_space_id: String,
    pub from_thread_id: String,
    pub from_run_id: String,
    pub started_by_agent_urn: String,
}

/// A new thread a delegation starts in (owner checked), on a connection the caller holds:
/// `created_via = 'run'` (today's set) and `origin_kind = sub_agent` with the asking run's ids.
pub(crate) fn create_sub_agent_thread_in(
    conn: &Connection,
    owner: &str,
    space_id: &str,
    label: &str,
    origin: &SubAgentOrigin,
) -> Result<ThreadRow, OrchestratorError> {
    get_space_in(conn, owner, space_id)?;
    let thread_id = mint_id(THREAD_PREFIX);
    let t = now();
    conn.execute(
        "INSERT INTO threads (space_id, thread_id, label, state, created_via, created_at, \
         origin_kind, origin_space_id, origin_thread_id, origin_run_id, started_by_agent_urn) \
         VALUES (?1, ?2, ?3, 'live', 'run', ?4, ?5, ?6, ?7, ?8, ?9)",
        params![
            space_id,
            thread_id,
            label,
            t,
            OriginKind::SubAgent.as_str(),
            origin.from_space_id,
            origin.from_thread_id,
            origin.from_run_id,
            origin.started_by_agent_urn,
        ],
    )?;
    conn.execute(
        "UPDATE spaces SET last_active_at = ?2, \
         default_thread_id = COALESCE(default_thread_id, ?3) WHERE space_id = ?1",
        params![space_id, t, thread_id],
    )?;
    get_thread_in(conn, owner, space_id, &thread_id)
}

/// A new thread a background job runs in (owner checked), on a connection the caller holds:
/// `created_via = 'run'` and `origin_kind = background` with the main run's Space, thread and
/// run, so the thread read answers where the job came from (BG-R7, BG-R15).
pub(crate) fn create_background_thread_in(
    conn: &Connection,
    owner: &str,
    space_id: &str,
    label: &str,
    origin: &SubAgentOrigin,
) -> Result<ThreadRow, OrchestratorError> {
    get_space_in(conn, owner, space_id)?;
    let thread_id = mint_id(THREAD_PREFIX);
    let t = now();
    conn.execute(
        "INSERT INTO threads (space_id, thread_id, label, state, created_via, created_at, \
         origin_kind, origin_space_id, origin_thread_id, origin_run_id, started_by_agent_urn) \
         VALUES (?1, ?2, ?3, 'live', 'run', ?4, ?5, ?6, ?7, ?8, ?9)",
        params![
            space_id,
            thread_id,
            label,
            t,
            OriginKind::Background.as_str(),
            origin.from_space_id,
            origin.from_thread_id,
            origin.from_run_id,
            origin.started_by_agent_urn,
        ],
    )?;
    conn.execute(
        "UPDATE spaces SET last_active_at = ?2, \
         default_thread_id = COALESCE(default_thread_id, ?3) WHERE space_id = ?1",
        params![space_id, t, thread_id],
    )?;
    get_thread_in(conn, owner, space_id, &thread_id)
}

/// A new thread that holds an agent's question and waits for the person, on a connection the
/// caller holds: `created_via = 'run'` and `origin_kind = prepared` with the opening Space,
/// thread and run (TM-R502). It never becomes the Space's default thread.
pub(crate) fn create_prepared_thread_in(
    conn: &Connection,
    owner: &str,
    space_id: &str,
    label: &str,
    from_thread_id: &str,
    from_run_id: &str,
) -> Result<ThreadRow, OrchestratorError> {
    get_space_in(conn, owner, space_id)?;
    let thread_id = mint_id(THREAD_PREFIX);
    let t = now();
    conn.execute(
        "INSERT INTO threads (space_id, thread_id, label, state, created_via, created_at, \
         origin_kind, origin_space_id, origin_thread_id, origin_run_id) \
         VALUES (?1, ?2, ?3, 'live', 'run', ?4, ?5, ?1, ?6, ?7)",
        params![
            space_id,
            thread_id,
            label,
            t,
            OriginKind::Prepared.as_str(),
            from_thread_id,
            from_run_id,
        ],
    )?;
    conn.execute(
        "UPDATE spaces SET last_active_at = ?2 WHERE space_id = ?1",
        params![space_id, t],
    )?;
    get_thread_in(conn, owner, space_id, &thread_id)
}

/// The hidden copy Space of a background job (BG-R6), on a connection the caller holds: not a
/// default Space, the main Space's owner, agent and pinned version, `hidden_for_job` set.
pub(crate) fn create_hidden_space_in(
    conn: &Connection,
    owner: &str,
    space_id: &str,
    agent_urn: Option<&str>,
    agent_version: Option<&str>,
    label: &str,
    job_id: &str,
) -> Result<SpaceRow, OrchestratorError> {
    let t = now();
    conn.execute(
        "INSERT INTO spaces (space_id, owner_user_id, agent_urn, label, is_default, \
         created_via, created_at, last_active_at, agent_version, hidden_for_job) \
         VALUES (?1, ?2, ?3, ?4, 0, 'run', ?5, ?5, ?6, ?7)",
        params![
            space_id,
            owner,
            agent_urn.filter(|u| !u.is_empty()),
            label,
            t,
            agent_version,
            job_id
        ],
    )?;
    get_space_in(conn, owner, space_id)
}

/// A new thread for a request on the recipient's Space (owner checked), on a connection the
/// caller holds: `created_via = 'run'` (today's set), `origin_kind = request` and the request id.
/// The label is a snapshot ("Request from {asker}").
pub(crate) fn create_request_thread_in(
    conn: &Connection,
    owner: &str,
    space_id: &str,
    label: &str,
    request_id: &str,
) -> Result<ThreadRow, OrchestratorError> {
    get_space_in(conn, owner, space_id)?;
    let thread_id = mint_id(THREAD_PREFIX);
    let t = now();
    conn.execute(
        "INSERT INTO threads (space_id, thread_id, label, state, created_via, created_at, \
         origin_kind, origin_request_id) VALUES (?1, ?2, ?3, 'live', 'run', ?4, ?5, ?6)",
        params![
            space_id,
            thread_id,
            label,
            t,
            OriginKind::Request.as_str(),
            request_id
        ],
    )?;
    conn.execute(
        "UPDATE spaces SET last_active_at = ?2, \
         default_thread_id = COALESCE(default_thread_id, ?3) WHERE space_id = ?1",
        params![space_id, t, thread_id],
    )?;
    get_thread_in(conn, owner, space_id, &thread_id)
}

/// A Space by id for this owner, on a connection the caller holds. An app's own place is "not
/// found" here (team-apps TA-R22); [`SqliteWorkflowStore::home_of_page`] gives one.
pub(crate) fn get_space_in(
    conn: &Connection,
    owner: &str,
    space_id: &str,
) -> Result<SpaceRow, OrchestratorError> {
    conn.query_row(
        &format!(
            "SELECT {SPACE_COLUMNS} FROM spaces WHERE space_id = ?1 AND owner_user_id = ?2 \
             AND app_place_of IS NULL"
        ),
        params![space_id, owner],
        space_from_row,
    )
    .optional()?
    .ok_or_else(not_found_space)
}

pub(crate) fn get_thread_in(
    conn: &Connection,
    owner: &str,
    space_id: &str,
    thread_id: &str,
) -> Result<ThreadRow, OrchestratorError> {
    get_space_in(conn, owner, space_id)?;
    conn.query_row(
        &format!("SELECT {THREAD_COLUMNS} FROM threads WHERE space_id = ?1 AND thread_id = ?2"),
        params![space_id, thread_id],
        thread_from_row,
    )
    .optional()?
    .ok_or_else(not_found_thread)
}

/// The answer for a thread that is missing, foreign or not the one asked for. One constructor,
/// so every route that refuses a thread says the same thing (also `delegate_run`, owner
/// decision 5).
pub(crate) fn not_found_thread() -> OrchestratorError {
    OrchestratorError::NotFound("thread not found".into())
}

/// The Space a route names: an `sp_…` id the owner holds. A name is a label, not a key, so it
/// reaches nothing; a foreign id is "not found" like a missing one. A background job's hidden
/// copy Space is not found either (BG-R11): only the routes that read a thread reach it
/// ([`space_for_thread_read`]), and Stop goes by run id.
pub fn space_for_route(
    store: &SqliteWorkflowStore,
    owner: &str,
    raw: &str,
) -> Result<String, OrchestratorError> {
    routed_space(store, owner, raw, false)
}

/// [`space_for_route`] for the two routes that read a thread by id, and the two voice routes that
/// take names from one (VI-R203). They also reach the background thread of a hidden copy Space
/// (BG-R11, BG-R15). Nothing else may call it: files, renames, upgrades, sessions and the thread
/// list answer not found for a hidden Space.
pub fn space_for_thread_read(
    store: &SqliteWorkflowStore,
    owner: &str,
    raw: &str,
) -> Result<String, OrchestratorError> {
    routed_space(store, owner, raw, true)
}

fn routed_space(
    store: &SqliteWorkflowStore,
    owner: &str,
    raw: &str,
    allow_hidden: bool,
) -> Result<String, OrchestratorError> {
    let id = raw.trim();
    if !is_space_id(id) {
        return Err(not_found_space());
    }
    let row = store.get_space(owner, id)?;
    // An App's Spaces are the App's, not the owner's workspaces: the personal routes answer 404
    // and the owner reads them through `/v1/apps/{id}/spaces`.
    if store.is_shared_app_space(&row) {
        return Err(not_found_space());
    }
    if row.hidden_for_job.is_some() && !allow_hidden {
        return Err(not_found_space());
    }
    Ok(row.space_id)
}

/// Where a run goes: its Space and thread, resolved by ids with the defaults.
#[derive(Debug, Clone)]
pub struct Place {
    pub space: SpaceRow,
    pub thread: ThreadRow,
}

/// What a request names.
pub struct PlaceRequest<'a> {
    pub owner: &'a str,
    pub space_id: &'a str,
    pub thread_id: &'a str,
    /// The thread label the caller gave (`threadRef`); only a label, never a lookup key.
    pub thread_label: &'a str,
    /// The Space label the caller gave (`workspaceRefUri`); names a default Space on creation.
    pub space_label: &'a str,
    pub agent_urn: Option<&'a str>,
    pub kind: DefaultKind,
    /// The background job whose run this is: the only caller that may name that job's hidden
    /// copy Space (BG-R11). `None` for every other run.
    pub job_id: Option<&'a str>,
}

/// Resolves the place of a run: a Space id (owner checked) or the agent's default Space; a
/// thread id (inside that Space only) or a new thread labelled as given.
pub fn resolve_place(
    store: &SqliteWorkflowStore,
    req: &PlaceRequest<'_>,
) -> Result<Place, OrchestratorError> {
    let space = if req.space_id.trim().is_empty() {
        store.default_space(
            req.owner,
            req.agent_urn,
            req.kind,
            &clean_label(req.space_label, DEFAULT_SPACE_LABEL)?,
        )?
    } else {
        let space = store.get_space(req.owner, req.space_id.trim())?;
        // A hidden copy is named by its own job's run alone; anyone else is told it is not found.
        if let Some(job) = space.hidden_for_job.as_deref() {
            if req.job_id != Some(job) {
                return Err(not_found_space());
            }
        }
        store.fill_space_app(space)
    };
    let thread = if req.thread_id.trim().is_empty() {
        store.create_thread(
            req.owner,
            &space.space_id,
            &clean_label(req.thread_label, UNTITLED)?,
            "run",
        )?
    } else {
        store.get_thread(req.owner, &space.space_id, req.thread_id.trim())?
    };
    Ok(Place { space, thread })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn store() -> SqliteWorkflowStore {
        SqliteWorkflowStore::in_memory().expect("store")
    }

    fn req<'a>(owner: &'a str, space_id: &'a str, thread_id: &'a str) -> PlaceRequest<'a> {
        PlaceRequest {
            owner,
            space_id,
            thread_id,
            thread_label: "",
            space_label: "",
            agent_urn: Some("urn:agent:a"),
            kind: DefaultKind::Released,
            job_id: None,
        }
    }

    #[test]
    fn ids_have_the_shape_and_differ() {
        let a = mint_id(SPACE_PREFIX);
        let b = mint_id(SPACE_PREFIX);
        assert!(is_space_id(&a) && is_space_id(&b));
        assert_ne!(a, b);
        assert!(is_thread_id(&mint_id(THREAD_PREFIX)));
        assert!(!is_space_id(&mint_id(THREAD_PREFIX)));
        assert!(!is_space_id("sp_short"));
    }

    #[test]
    fn a_foreign_space_id_is_not_found_exactly_like_a_missing_one() {
        let s = store();
        let space = s
            .default_space(
                "alice",
                Some("urn:agent:a"),
                DefaultKind::Released,
                "assistant",
            )
            .unwrap();
        let foreign = s.get_space("bob", &space.space_id).unwrap_err().to_string();
        let missing = s
            .get_space("bob", &mint_id(SPACE_PREFIX))
            .unwrap_err()
            .to_string();
        assert!(matches!(
            s.get_space("bob", &space.space_id),
            Err(OrchestratorError::NotFound(_))
        ));
        assert_eq!(foreign, missing);
        assert!(s.get_space("alice", &space.space_id).is_ok());
        // Threads and the place resolver are behind the same door.
        let thread = s
            .create_thread("alice", &space.space_id, "t", "run")
            .unwrap();
        assert!(s
            .get_thread("bob", &space.space_id, &thread.thread_id)
            .is_err());
        assert!(s.create_thread("bob", &space.space_id, "t", "run").is_err());
        assert!(s.list_thread_rows("bob", &space.space_id).is_err());
        assert!(resolve_place(&s, &req("bob", &space.space_id, "")).is_err());
        assert!(s.list_spaces("bob", None, None, 10).unwrap().is_empty());
    }

    #[test]
    fn default_space_is_one_per_owner_agent_and_side() {
        let s = store();
        let r1 = s
            .default_space("alice", Some("urn:agent:a"), DefaultKind::Released, "x y")
            .unwrap();
        let r2 = s
            .default_space("alice", Some("urn:agent:a"), DefaultKind::Released, "other")
            .unwrap();
        let d = s
            .default_space("alice", Some("urn:agent:a"), DefaultKind::Draft, "x y")
            .unwrap();
        let b = s
            .default_space("bob", Some("urn:agent:a"), DefaultKind::Released, "x y")
            .unwrap();
        let other_agent = s
            .default_space("alice", Some("urn:agent:b"), DefaultKind::Released, "x y")
            .unwrap();
        assert_eq!(r1.space_id, r2.space_id);
        assert_eq!(r1.label, "x y");
        let ids = [
            &r1.space_id,
            &d.space_id,
            &b.space_id,
            &other_agent.space_id,
        ];
        for (i, a) in ids.iter().enumerate() {
            for z in &ids[i + 1..] {
                assert_ne!(a, z);
            }
        }
    }

    #[test]
    fn threads_are_labels_not_names_and_resolve_only_in_their_space() {
        let s = store();
        let sp1 = s
            .default_space("alice", Some("urn:agent:a"), DefaultKind::Released, "a")
            .unwrap();
        let sp2 = s
            .default_space("alice", Some("urn:agent:a"), DefaultKind::Draft, "a")
            .unwrap();
        let mut r = req("alice", "", "");
        r.thread_label = "  daily notes  ";
        let one = resolve_place(&s, &r).unwrap();
        let two = resolve_place(&s, &r).unwrap();
        assert_eq!(one.thread.label, "daily notes");
        assert_eq!(two.thread.label, "daily notes");
        assert_ne!(one.thread.thread_id, two.thread.thread_id);
        assert_eq!(one.space.space_id, sp1.space_id);
        r.thread_label = "";
        assert_eq!(resolve_place(&s, &r).unwrap().thread.label, UNTITLED);
        // By id, in its Space.
        let again = resolve_place(&s, &req("alice", &sp1.space_id, &one.thread.thread_id)).unwrap();
        assert_eq!(again.thread.thread_id, one.thread.thread_id);
        // The same thread id means nothing in another Space.
        assert!(resolve_place(&s, &req("alice", &sp2.space_id, &one.thread.thread_id)).is_err());
        // A thread id with no Space named uses the default Space and is checked there.
        assert!(resolve_place(&s, &req("alice", "", &one.thread.thread_id)).is_ok());
    }

    #[test]
    fn a_label_is_a_plain_row_update() {
        let s = store();
        let sp = s
            .default_space("alice", None, DefaultKind::Released, "before")
            .unwrap();
        let t = s
            .create_thread("alice", &sp.space_id, "one", "run")
            .unwrap();
        {
            let conn = s.connection.lock().unwrap();
            conn.execute(
                "UPDATE threads SET label = 'two words' WHERE space_id = ?1 AND thread_id = ?2",
                params![sp.space_id, t.thread_id],
            )
            .unwrap();
        }
        let t2 = s.get_thread("alice", &sp.space_id, &t.thread_id).unwrap();
        assert_eq!(t2.label, "two words");
        assert_eq!(t2.thread_id, t.thread_id);
    }

    #[test]
    fn labels_keep_spaces_and_refuse_control_characters() {
        assert_eq!(clean_label("my notes", UNTITLED).unwrap(), "my notes");
        assert_eq!(clean_label("   ", UNTITLED).unwrap(), UNTITLED);
        assert!(clean_label("a\nb", UNTITLED).is_err());
        assert!(clean_label(&"x".repeat(MAX_LABEL_CHARS + 1), UNTITLED).is_err());
    }

    #[test]
    fn concurrent_default_creation_yields_one_space() {
        let s = std::sync::Arc::new(store());
        let handles: Vec<_> = (0..8)
            .map(|_| {
                let s = s.clone();
                std::thread::spawn(move || {
                    s.default_space("alice", Some("urn:agent:a"), DefaultKind::Draft, "d")
                        .unwrap()
                        .space_id
                })
            })
            .collect();
        let ids: std::collections::BTreeSet<_> =
            handles.into_iter().map(|h| h.join().unwrap()).collect();
        assert_eq!(ids.len(), 1);
    }

    #[test]
    fn listing_is_owner_scoped_and_filters_by_agent() {
        let s = store();
        s.default_space("alice", Some("urn:agent:a"), DefaultKind::Released, "a")
            .unwrap();
        s.default_space("alice", Some("urn:agent:b"), DefaultKind::Released, "b")
            .unwrap();
        s.default_space("bob", Some("urn:agent:a"), DefaultKind::Released, "a")
            .unwrap();
        assert_eq!(s.list_spaces("alice", None, None, 10).unwrap().len(), 2);
        assert_eq!(
            s.list_spaces("alice", Some("urn:agent:b"), None, 10)
                .unwrap()
                .len(),
            1
        );
        assert_eq!(s.list_spaces("bob", None, None, 10).unwrap().len(), 1);
    }

    fn app_count(s: &SqliteWorkflowStore) -> i64 {
        let conn = s.connection.lock().unwrap();
        conn.query_row("SELECT COUNT(*) FROM apps", [], |r| r.get(0))
            .unwrap()
    }

    #[test]
    fn default_draft_and_released_share_one_personal_app() {
        let s = store();
        let r = s
            .default_space("alice", Some("urn:agent:a"), DefaultKind::Released, "a")
            .unwrap();
        let d = s
            .default_space("alice", Some("urn:agent:a"), DefaultKind::Draft, "a")
            .unwrap();
        assert!(r.app_id.is_some());
        assert_eq!(r.app_id, d.app_id);
        assert_eq!(app_count(&s), 1);
        let b = s
            .default_space("bob", Some("urn:agent:a"), DefaultKind::Released, "a")
            .unwrap();
        assert_ne!(b.app_id, r.app_id);
        // A second call returns the same App and makes no new one.
        let again = s
            .default_space("alice", Some("urn:agent:a"), DefaultKind::Released, "a")
            .unwrap();
        assert_eq!(again.app_id, r.app_id);
        assert_eq!(app_count(&s), 2);
    }

    #[test]
    fn grant_and_api_spaces_get_the_personal_app() {
        let s = store();
        let g = s
            .create_space("alice", Some("urn:agent:a"), "g", "grant", Some("gr1"))
            .unwrap();
        let a = s
            .create_space_once("alice", "k1", "urn:agent:a", "api")
            .unwrap();
        let retry = s
            .create_space_once("alice", "k1", "urn:agent:a", "api")
            .unwrap();
        assert!(g.app_id.is_some());
        assert_eq!(g.app_id, a.app_id);
        assert_eq!(a, retry);
        assert_eq!(app_count(&s), 1);
    }

    #[test]
    fn a_null_agent_default_stays_null_until_bound_and_bind_fills() {
        let s = store();
        let d = s
            .default_space("alice", None, DefaultKind::Released, "a")
            .unwrap();
        assert!(d.app_id.is_none());
        assert_eq!(app_count(&s), 0);
        assert!(resolve_place(&s, &{
            let mut r = req("alice", &d.space_id, "");
            r.agent_urn = None;
            r
        })
        .unwrap()
        .space
        .app_id
        .is_none());
        // A non-default Space created without an agent is filled when the first run binds one.
        let sp = s.create_space("alice", None, "x", "run", None).unwrap();
        assert!(sp.app_id.is_none());
        s.bind_space_agent("alice", &sp.space_id, "urn:agent:a")
            .unwrap();
        assert!(s.get_space("alice", &sp.space_id).unwrap().app_id.is_some());
    }

    #[test]
    fn resolve_place_fills_a_legacy_row_and_never_overwrites_a_shared_app() {
        let s = store();
        let sp = s
            .create_space("alice", Some("urn:agent:a"), "x", "run", None)
            .unwrap();
        {
            let conn = s.connection.lock().unwrap();
            conn.execute("UPDATE spaces SET app_id = NULL", []).unwrap();
        }
        let p = resolve_place(&s, &req("alice", &sp.space_id, "")).unwrap();
        assert!(p.space.app_id.is_some());
        let shared = s
            .create_shared_app_once("alice", "k", "n", "urn:agent:a", "1.0.0")
            .unwrap();
        {
            let conn = s.connection.lock().unwrap();
            conn.execute("UPDATE spaces SET app_id = ?1", params![shared.app_id])
                .unwrap();
        }
        let p = resolve_place(&s, &req("alice", &sp.space_id, "")).unwrap();
        assert_eq!(p.space.app_id.as_deref(), Some(shared.app_id.as_str()));
        s.bind_space_agent("alice", &sp.space_id, "urn:agent:b")
            .unwrap();
        assert_eq!(
            s.get_space("alice", &sp.space_id)
                .unwrap()
                .app_id
                .as_deref(),
            Some(shared.app_id.as_str())
        );
    }

    #[test]
    fn the_startup_pass_fills_only_null_with_an_agent_and_is_rerunnable() {
        let s = store();
        let sp = s
            .create_space("alice", Some("urn:agent:a"), "x", "run", None)
            .unwrap();
        let null_agent = s
            .default_space("alice", None, DefaultKind::Draft, "n")
            .unwrap();
        let conn = s.connection.lock().unwrap();
        conn.execute("UPDATE spaces SET app_id = NULL", []).unwrap();
        conn.execute("DELETE FROM apps", []).unwrap();
        assert_eq!(crate::apps::fill_personal_apps(&conn).unwrap(), 1);
        let after = |id: &str| -> Option<String> {
            conn.query_row(
                "SELECT app_id FROM spaces WHERE space_id = ?1",
                params![id],
                |r| r.get(0),
            )
            .unwrap()
        };
        let first = after(&sp.space_id);
        assert!(first.is_some());
        assert!(after(&null_agent.space_id).is_none());
        assert_eq!(crate::apps::fill_personal_apps(&conn).unwrap(), 0);
        assert_eq!(after(&sp.space_id), first);
    }

    #[test]
    fn a_fill_failure_never_fails_the_call() {
        let s = store();
        {
            let conn = s.connection.lock().unwrap();
            conn.execute_batch("DROP TABLE app_create_keys; DROP TABLE apps;")
                .unwrap();
        }
        let r = s
            .default_space("alice", Some("urn:agent:a"), DefaultKind::Released, "a")
            .unwrap();
        assert!(r.app_id.is_none());
        let sp = s
            .create_space("alice", Some("urn:agent:a"), "x", "run", None)
            .unwrap();
        assert!(resolve_place(&s, &req("alice", &sp.space_id, "")).is_ok());
    }

    fn origin_of(s: &SqliteWorkflowStore, space: &str, thread: &str) -> (Option<String>, String) {
        let row = s.get_thread("alice", space, thread).unwrap();
        (
            row.origin_kind.clone(),
            row.origin_kind().as_str().to_string(),
        )
    }

    #[test]
    fn thread_origin_columns_added_without_rewrite() {
        let conn = rusqlite::Connection::open_in_memory().unwrap();
        conn.execute_batch(
            "CREATE TABLE spaces (space_id TEXT PRIMARY KEY, owner_user_id TEXT);
             CREATE TABLE threads (space_id TEXT, thread_id TEXT, label TEXT, created_via TEXT);
             INSERT INTO threads VALUES ('s', 't', 'old', 'grant');",
        )
        .unwrap();
        for _ in 0..2 {
            initialize_schema_threads_only(&conn);
        }
        let cols: Vec<String> = conn
            .prepare("PRAGMA table_info(threads)")
            .unwrap()
            .query_map([], |r| r.get::<_, String>(1))
            .unwrap()
            .map(|c| c.unwrap())
            .collect();
        for c in [
            "origin_kind",
            "origin_space_id",
            "origin_thread_id",
            "origin_run_id",
            "started_by_agent_urn",
        ] {
            assert!(cols.iter().any(|x| x == c), "missing {c}");
        }
        let row: (String, String, String, Option<String>, Option<String>) = conn
            .query_row(
                "SELECT space_id, thread_id, label, origin_kind, started_by_agent_urn FROM threads",
                [],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
            )
            .unwrap();
        assert_eq!(row, ("s".into(), "t".into(), "old".into(), None, None));
    }

    fn initialize_schema_threads_only(conn: &Connection) {
        for column in [
            "origin_kind",
            "origin_space_id",
            "origin_thread_id",
            "origin_run_id",
            "started_by_agent_urn",
        ] {
            add_column_if_missing(conn, "threads", column, "TEXT").unwrap();
        }
    }

    #[test]
    fn origin_kind_checked_in_the_store_path() {
        for ok in ["person", "sub_agent", "schedule", "prepared"] {
            assert_eq!(OriginKind::parse_strict(ok).unwrap().as_str(), ok);
        }
        assert_eq!(
            OriginKind::parse_strict("request").unwrap().as_str(),
            "request"
        );
        assert!(OriginKind::parse_strict("").is_err());
        assert!(OriginKind::parse_strict("nonsense").is_err());
        // No database CHECK: a value stored by another version reads by the fallback.
        let s = store();
        let sp = s
            .create_space("alice", Some("urn:agent:a"), "x", "run", None)
            .unwrap();
        let t = s.create_thread("alice", &sp.space_id, "t", "api").unwrap();
        s.connection
            .lock()
            .unwrap()
            .execute(
                "UPDATE threads SET origin_kind = 'nonsense' WHERE thread_id = ?1",
                params![t.thread_id],
            )
            .unwrap();
        let (stored, read) = origin_of(&s, &sp.space_id, &t.thread_id);
        assert_eq!(stored.as_deref(), Some("nonsense"));
        assert_eq!(read, "person");
    }

    #[test]
    fn a_request_thread_stores_its_origin_and_request_id() {
        let s = store();
        let sp = s
            .create_space("bob", Some("urn:agent:a"), "x", "run", None)
            .unwrap();
        let t = {
            let conn = s.connection.lock().unwrap();
            create_request_thread_in(&conn, "bob", &sp.space_id, "Request from Ada", "rq_1")
                .unwrap()
        };
        assert_eq!(t.origin_kind.as_deref(), Some("request"));
        assert_eq!(t.origin_kind(), OriginKind::Request);
        assert_eq!(t.origin_request_id.as_deref(), Some("rq_1"));
        assert_eq!(t.created_via, "run");
        assert_eq!(t.label, "Request from Ada");
        assert!(t.origin_space_id.is_none() && t.origin_run_id.is_none());
        // Only the owner's Space takes it.
        let conn = s.connection.lock().unwrap();
        assert!(create_request_thread_in(&conn, "eve", &sp.space_id, "x", "rq_2").is_err());
        drop(conn);
        // An upgrade's continuation keeps the request id.
        let next = s
            .continue_thread_fresh("bob", &sp.space_id, &t.thread_id)
            .unwrap();
        assert_eq!(next.origin_kind(), OriginKind::Request);
        assert_eq!(next.origin_request_id.as_deref(), Some("rq_1"));
    }

    #[test]
    fn continuing_a_request_thread_moves_the_open_request() {
        let s = SqliteWorkflowStore::in_memory().unwrap();
        let (request_id, space, thread) =
            crate::request_reply::test_support::seed_request_to(&s, "bob", "urn:agent:a");
        let next = s.continue_thread_fresh("bob", &space, &thread).unwrap();
        let row = crate::request_reply::test_support::request_row(&s, &request_id);
        assert_eq!(row.to_thread_id, next.thread_id);
        // Her request.received now opens the continuing thread.
        let (target, action): (String, String) = s
            .connection
            .lock()
            .unwrap()
            .query_row(
                "SELECT thread_id, action FROM notifications \
                 WHERE kind = 'request.received' AND subject_key = ?1",
                params![request_id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap();
        assert_eq!(target, next.thread_id);
        assert!(action.contains(&next.thread_id), "{action}");
        // The continuing thread's view finds the request.
        assert!(crate::requests::origin_from_user(&s, &next).is_some());
        // Continuing again returns the same thread and leaves the request there.
        let again = s.continue_thread_fresh("bob", &space, &thread).unwrap();
        assert_eq!(again.thread_id, next.thread_id);
        let row = crate::request_reply::test_support::request_row(&s, &request_id);
        assert_eq!(row.to_thread_id, next.thread_id);
    }

    #[test]
    fn continuing_a_request_thread_leaves_an_ended_request() {
        let s = SqliteWorkflowStore::in_memory().unwrap();
        let (request_id, space, thread) =
            crate::request_reply::test_support::seed_request_to(&s, "bob", "urn:agent:a");
        s.connection
            .lock()
            .unwrap()
            .execute(
                "UPDATE requests SET state = 'replied' WHERE request_id = ?1",
                params![request_id],
            )
            .unwrap();
        s.continue_thread_fresh("bob", &space, &thread).unwrap();
        let row = crate::request_reply::test_support::request_row(&s, &request_id);
        assert_eq!(
            row.to_thread_id, thread,
            "an ended request stays on its thread"
        );
    }

    #[test]
    fn legacy_thread_rows_read_origin_from_created_via() {
        let s = store();
        let sp = s
            .create_space("alice", Some("urn:agent:a"), "x", "run", None)
            .unwrap();
        let mut ids = Vec::new();
        for via in ["run", "api", "grant"] {
            let t = s.create_thread("alice", &sp.space_id, via, via).unwrap();
            ids.push((via, t.thread_id));
        }
        s.connection
            .lock()
            .unwrap()
            .execute("UPDATE threads SET origin_kind = NULL", [])
            .unwrap();
        for (via, id) in ids {
            let (stored, read) = origin_of(&s, &sp.space_id, &id);
            assert_eq!(stored, None, "reading must not write");
            assert_eq!(read, if via == "grant" { "schedule" } else { "person" });
        }
    }

    #[test]
    fn create_thread_writes_person_origin_for_run_and_api() {
        let s = store();
        let sp = s
            .create_space("alice", Some("urn:agent:a"), "x", "run", None)
            .unwrap();
        for via in ["run", "api"] {
            let t = s.create_thread("alice", &sp.space_id, "t", via).unwrap();
            assert_eq!(t.origin_kind.as_deref(), Some("person"));
            assert!(t.origin_space_id.is_none() && t.origin_thread_id.is_none());
            assert!(t.origin_run_id.is_none() && t.started_by_agent_urn.is_none());
        }
    }

    #[test]
    fn create_thread_writes_schedule_origin_for_grant() {
        let s = store();
        let sp = s
            .create_space("alice", Some("urn:agent:a"), "x", "run", None)
            .unwrap();
        let t = s
            .create_thread("alice", &sp.space_id, "t", "grant")
            .unwrap();
        assert_eq!(t.origin_kind.as_deref(), Some("schedule"));
        assert!(t.origin_space_id.is_none() && t.started_by_agent_urn.is_none());
    }

    #[test]
    fn continued_thread_copies_origin_columns() {
        let s = store();
        let sp = s
            .create_space("alice", Some("urn:agent:a"), "x", "run", None)
            .unwrap();
        let old = s
            .create_thread("alice", &sp.space_id, "t", "grant")
            .unwrap();
        s.connection
            .lock()
            .unwrap()
            .execute(
                "UPDATE threads SET origin_space_id = 'sp_x', origin_thread_id = 'th_x', \
                 origin_run_id = 'run_x', started_by_agent_urn = 'urn:agent:z' \
                 WHERE thread_id = ?1",
                params![old.thread_id],
            )
            .unwrap();
        let next = s
            .continue_thread_fresh("alice", &sp.space_id, &old.thread_id)
            .unwrap();
        assert_eq!(next.created_via, "api");
        assert_eq!(next.origin_kind.as_deref(), Some("schedule"));
        assert_eq!(next.origin_space_id.as_deref(), Some("sp_x"));
        assert_eq!(next.origin_thread_id.as_deref(), Some("th_x"));
        assert_eq!(next.origin_run_id.as_deref(), Some("run_x"));
        assert_eq!(next.started_by_agent_urn.as_deref(), Some("urn:agent:z"));
    }

    #[test]
    fn continued_thread_of_null_origin_grant_row_reads_schedule() {
        let s = store();
        let sp = s
            .create_space("alice", Some("urn:agent:a"), "x", "run", None)
            .unwrap();
        let old = s
            .create_thread("alice", &sp.space_id, "t", "grant")
            .unwrap();
        s.connection
            .lock()
            .unwrap()
            .execute("UPDATE threads SET origin_kind = NULL", [])
            .unwrap();
        let next = s
            .continue_thread_fresh("alice", &sp.space_id, &old.thread_id)
            .unwrap();
        assert_eq!(next.origin_kind.as_deref(), Some("schedule"));
    }

    #[test]
    fn real_writers_store_only_strictly_parsed_origin_kinds() {
        let s = store();
        let sp = s
            .create_space("alice", Some("urn:agent:a"), "x", "run", None)
            .unwrap();
        for via in ["run", "grant", "api"] {
            let t = s.create_thread("alice", &sp.space_id, "t", via).unwrap();
            let next = s
                .continue_thread_fresh("alice", &sp.space_id, &t.thread_id)
                .unwrap();
            for row in [t, next] {
                let kind = row.origin_kind.as_deref().expect("kind written");
                assert!(OriginKind::parse_strict(kind).is_ok(), "{kind}");
            }
        }
    }

    #[test]
    fn a_continued_thread_stays_paused() {
        use crate::whose_words::{note_flagged, testing::Chat};

        let chat = Chat::new();
        chat.clear_run("run-1", "sess-1");
        note_flagged(&chat.store, "sess-1", "run-1");
        let next = chat.continued();
        // The mark is on the new thread itself, before anything runs there.
        let cause: String = chat
            .store
            .connection
            .lock()
            .unwrap()
            .query_row(
                "SELECT cause FROM paused_marks WHERE kind = 'chat' AND key2 = ?1",
                [&next.thread],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(cause, "suspicious");
    }
}
