//! Apps: the owner-side unit a Space belongs to (design `vam-apps-spaces.md` section 4.1).
//!
//! A personal App is implicit per `(owner, agent)` and is created the first time a Space of that
//! agent is bound (see `spaces.rs`); a shared App is made on purpose and pins one released
//! version. The `apps` table carries the P5/P6 columns as NULL until those phases fill them.

use rusqlite::{params, Connection, OptionalExtension, Row, Transaction, TransactionBehavior};

use crate::error::OrchestratorError;
use crate::keys::{
    hash_api_key_secret, key_cols, mint_api_key_secret, parse_api_key_row, ApiKeyRecord, ScopeMode,
    APP_KEY_CAPABILITIES, ISSUED_VIA_APP, TARGET_KIND_APP,
};
use crate::spaces::mint_id;
use crate::workflow::SqliteWorkflowStore;

pub const APP_PREFIX: &str = "app_";

/// Live (unrevoked) App keys one App may hold at once.
pub const APP_KEY_LIVE_LIMIT: i64 = 25;
/// Longest App key name, in characters.
const APP_KEY_NAME_MAX: usize = 80;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AppRow {
    pub app_id: String,
    pub owner_user_id: String,
    pub name: String,
    /// `personal` or `shared`.
    pub kind: String,
    pub agent_urn: String,
    /// `X.Y.Z`; `None` only for a personal App.
    pub agent_version: Option<String>,
    pub created_at: i64,
    pub deactivated_at: Option<i64>,
}

const APP_COLUMNS: &str =
    "app_id, owner_user_id, name, kind, agent_urn, agent_version, created_at, deactivated_at";

fn app_from_row(row: &Row<'_>) -> rusqlite::Result<AppRow> {
    Ok(AppRow {
        app_id: row.get(0)?,
        owner_user_id: row.get(1)?,
        name: row.get(2)?,
        kind: row.get(3)?,
        agent_urn: row.get(4)?,
        agent_version: row.get(5)?,
        created_at: row.get(6)?,
        deactivated_at: row.get(7)?,
    })
}

/// Creates the tables. Safe to run on every start.
pub(crate) fn initialize_schema(connection: &Connection) -> Result<(), OrchestratorError> {
    connection.execute_batch(
        "
        CREATE TABLE IF NOT EXISTS apps (
            app_id TEXT PRIMARY KEY NOT NULL,
            owner_user_id TEXT NOT NULL,
            name TEXT NOT NULL,
            kind TEXT NOT NULL CHECK (kind IN ('personal','shared')),
            agent_urn TEXT NOT NULL,
            agent_version TEXT,
            limit_policy_id TEXT,
            secret_bindings_json TEXT,
            retention_json TEXT,
            quotas_json TEXT,
            created_at INTEGER NOT NULL,
            deactivated_at INTEGER
        );
        CREATE UNIQUE INDEX IF NOT EXISTS apps_personal
            ON apps(owner_user_id, agent_urn) WHERE kind = 'personal';
        CREATE INDEX IF NOT EXISTS idx_apps_owner ON apps(owner_user_id, created_at, app_id);
        CREATE TABLE IF NOT EXISTS app_limits (
            app_id TEXT NOT NULL REFERENCES apps(app_id),
            seq INTEGER NOT NULL,
            policy_text TEXT,
            digest TEXT,
            set_by TEXT NOT NULL,
            set_at INTEGER NOT NULL,
            PRIMARY KEY (app_id, seq)
        );
        CREATE TABLE IF NOT EXISTS app_surfaces (
            app_id TEXT NOT NULL REFERENCES apps(app_id),
            seq INTEGER NOT NULL,
            surface_json TEXT NOT NULL,
            digest TEXT NOT NULL,
            set_by TEXT NOT NULL,
            set_at INTEGER NOT NULL,
            PRIMARY KEY (app_id, seq)
        );
        CREATE TABLE IF NOT EXISTS app_create_keys (
            owner_user_id TEXT NOT NULL,
            idempotency_key TEXT NOT NULL,
            app_id TEXT NOT NULL REFERENCES apps(app_id),
            PRIMARY KEY (owner_user_id, idempotency_key)
        );
        ",
    )?;
    // `staging` (the default) or `prod`. A prod App's limit changes only through an org admin.
    let _ = connection.execute(
        "ALTER TABLE apps ADD COLUMN stage TEXT NOT NULL DEFAULT 'staging'",
        [],
    );
    Ok(())
}

/// One entry of an App's limit history. A cleared limit has no text and no digest.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AppLimit {
    pub seq: i64,
    pub policy_text: Option<String>,
    pub digest: Option<String>,
    pub set_by: String,
    pub set_at: i64,
}

pub const STAGE_STAGING: &str = "staging";
pub const STAGE_PROD: &str = "prod";

fn limit_from_row(row: &Row<'_>) -> rusqlite::Result<AppLimit> {
    Ok(AppLimit {
        seq: row.get(0)?,
        policy_text: row.get(1)?,
        digest: row.get(2)?,
        set_by: row.get(3)?,
        set_at: row.get(4)?,
    })
}

fn latest_limit_in(conn: &Connection, app_id: &str) -> Result<Option<AppLimit>, OrchestratorError> {
    Ok(conn
        .query_row(
            "SELECT seq, policy_text, digest, set_by, set_at FROM app_limits \
             WHERE app_id = ?1 ORDER BY seq DESC LIMIT 1",
            params![app_id],
            limit_from_row,
        )
        .optional()?
        .filter(|l| l.policy_text.is_some()))
}

/// One stored change of an App's switches (spec AS1). `surface` is `None` when no row exists.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AppSurfaceRow {
    pub seq: i64,
    pub surface_json: String,
    pub digest: String,
    pub set_by: String,
    pub set_at: i64,
}

fn latest_surface_in(
    conn: &Connection,
    app_id: &str,
) -> Result<Option<AppSurfaceRow>, OrchestratorError> {
    Ok(conn
        .query_row(
            "SELECT seq, surface_json, digest, set_by, set_at FROM app_surfaces \
             WHERE app_id = ?1 ORDER BY seq DESC LIMIT 1",
            params![app_id],
            |r| {
                Ok(AppSurfaceRow {
                    seq: r.get(0)?,
                    surface_json: r.get(1)?,
                    digest: r.get(2)?,
                    set_by: r.get(3)?,
                    set_at: r.get(4)?,
                })
            },
        )
        .optional()?)
}

fn shared_app_only(app: &AppRow) -> Result<(), OrchestratorError> {
    if app.kind == "personal" {
        return Err(OrchestratorError::InvalidContract(
            "a personal App has no switches".into(),
        ));
    }
    Ok(())
}

fn now() -> i64 {
    crate::catalog::unix_timestamp()
}

pub(crate) fn not_found_app() -> OrchestratorError {
    OrchestratorError::NotFound("app not found".into())
}

/// The owner's personal App for an agent, created on first use. The partial unique index makes a
/// racing create a no-op; the select then finds the winner's row. Returns the App id.
pub(crate) fn ensure_personal_app_in(
    conn: &Connection,
    owner: &str,
    agent_urn: &str,
) -> Result<String, OrchestratorError> {
    conn.execute(
        "INSERT OR IGNORE INTO apps (app_id, owner_user_id, name, kind, agent_urn, created_at) \
         VALUES (?1, ?2, ?3, 'personal', ?3, ?4)",
        params![mint_id(APP_PREFIX), owner, agent_urn, now()],
    )?;
    conn.query_row(
        "SELECT app_id FROM apps WHERE owner_user_id = ?1 AND agent_urn = ?2 \
         AND kind = 'personal'",
        params![owner, agent_urn],
        |r| r.get(0),
    )
    .optional()?
    .ok_or_else(not_found_app)
}

pub(crate) fn get_app_in(
    conn: &Connection,
    viewer: &str,
    app_id: &str,
    org_admin: bool,
) -> Result<AppRow, OrchestratorError> {
    let row = conn
        .query_row(
            &format!("SELECT {APP_COLUMNS} FROM apps WHERE app_id = ?1"),
            params![app_id],
            app_from_row,
        )
        .optional()?;
    match row {
        Some(app) if org_admin || app.owner_user_id == viewer => Ok(app),
        _ => Err(not_found_app()),
    }
}

/// What a reassign did, for the response and for the work that follows the commit.
#[derive(Debug, Clone)]
pub struct ReassignOutcome {
    pub app: AppRow,
    /// Every App key of the App, live or revoked, as it is after the move.
    pub keys: Vec<ApiKeyRecord>,
    pub spaces_moved: usize,
    /// The old owner's broker grants on the App's Spaces that the move revoked. The caller
    /// discards their queued fires after the commit.
    pub grants_revoked: Vec<String>,
}

/// A constraint failure inside the move is a 409 and the transaction is dropped unchanged.
fn conflict_on_constraint(e: rusqlite::Error) -> OrchestratorError {
    match e {
        rusqlite::Error::SqliteFailure(f, _)
            if f.code == rusqlite::ErrorCode::ConstraintViolation =>
        {
            OrchestratorError::Conflict(
                "the App could not be moved without a conflict; nothing was changed".into(),
            )
        }
        other => OrchestratorError::Database(other),
    }
}

/// The App keys of `app_id` (holder `http`, target kind `app`), oldest first; only those of
/// `owner` when given.
fn app_keys_in(
    conn: &Connection,
    app_id: &str,
    owner: Option<&str>,
) -> Result<Vec<ApiKeyRecord>, OrchestratorError> {
    let mut stmt = conn.prepare(&format!(
        "SELECT {} FROM api_keys WHERE target_kind = ?1 AND target_id = ?2 \
         AND (holder IS NULL OR holder IN ('', 'http')) \
         AND (?3 IS NULL OR owner_user_id = ?3) ORDER BY created_at, key_id",
        key_cols!()
    ))?;
    let rows = stmt
        .query_map(params![TARGET_KIND_APP, app_id, owner], parse_api_key_row)?
        .collect::<Result<Vec<_>, _>>()?;
    Ok(rows)
}

impl SqliteWorkflowStore {
    pub(crate) fn apps_conn(
        &self,
    ) -> Result<std::sync::MutexGuard<'_, Connection>, OrchestratorError> {
        self.connection
            .lock()
            .map_err(|_| OrchestratorError::StorageUnavailable)
    }

    /// An App by id for its owner (or an org admin). A foreign id is NotFound, like a missing one.
    pub fn get_app(
        &self,
        viewer: &str,
        app_id: &str,
        org_admin: bool,
    ) -> Result<AppRow, OrchestratorError> {
        let conn = self.apps_conn()?;
        get_app_in(&conn, viewer, app_id, org_admin)
    }

    /// The owner's Apps, oldest first, after `after` (a `(created_at, app_id)` cursor), filtered by
    /// `kind` (`personal` or `shared`) when given.
    pub fn list_apps(
        &self,
        owner: &str,
        kind: Option<&str>,
        after: Option<(i64, String)>,
        limit: usize,
    ) -> Result<Vec<AppRow>, OrchestratorError> {
        let conn = self.apps_conn()?;
        let (after_t, after_id) = after.unwrap_or((i64::MIN, String::new()));
        let mut stmt = conn.prepare(&format!(
            "SELECT {APP_COLUMNS} FROM apps WHERE owner_user_id = ?1 \
             AND (?2 IS NULL OR kind = ?2) AND (created_at, app_id) > (?3, ?4) \
             ORDER BY created_at, app_id LIMIT ?5"
        ))?;
        let rows = stmt
            .query_map(
                params![owner, kind, after_t, after_id, limit as i64],
                app_from_row,
            )?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(rows)
    }

    /// Creates a shared App once per (owner, idempotency key): a retry returns the first App.
    /// `agent_version` is stored exact; the caller has already checked access and released-ness.
    pub fn create_shared_app_once(
        &self,
        owner: &str,
        idempotency_key: &str,
        name: &str,
        agent_urn: &str,
        agent_version: &str,
    ) -> Result<AppRow, OrchestratorError> {
        let conn = self.apps_conn()?;
        let existing: Option<String> = conn
            .query_row(
                "SELECT app_id FROM app_create_keys WHERE owner_user_id = ?1 \
                 AND idempotency_key = ?2",
                params![owner, idempotency_key],
                |r| r.get(0),
            )
            .optional()?;
        if let Some(app_id) = existing {
            return get_app_in(&conn, owner, &app_id, false);
        }
        let app_id = mint_id(APP_PREFIX);
        let tx = conn.unchecked_transaction()?;
        tx.execute(
            "INSERT INTO apps (app_id, owner_user_id, name, kind, agent_urn, agent_version, \
             created_at) VALUES (?1, ?2, ?3, 'shared', ?4, ?5, ?6)",
            params![app_id, owner, name, agent_urn, agent_version, now()],
        )?;
        tx.execute(
            "INSERT INTO app_create_keys (owner_user_id, idempotency_key, app_id) \
             VALUES (?1, ?2, ?3)",
            params![owner, idempotency_key, app_id],
        )?;
        tx.commit()?;
        get_app_in(&conn, owner, &app_id, false)
    }

    /// Deactivates a shared App (owner or org admin) and, in the same transaction, revokes every
    /// live App key it holds. Idempotent; a personal App is refused.
    pub fn deactivate_app(
        &self,
        viewer: &str,
        app_id: &str,
        org_admin: bool,
    ) -> Result<AppRow, OrchestratorError> {
        let conn = self.apps_conn()?;
        let tx = Transaction::new_unchecked(&conn, TransactionBehavior::Immediate)?;
        let app = get_app_in(&tx, viewer, app_id, org_admin)?;
        if app.kind == "personal" {
            return Err(OrchestratorError::InvalidContract(
                "a personal app cannot be deactivated".into(),
            ));
        }
        let t = now();
        tx.execute(
            "UPDATE apps SET deactivated_at = ?2 WHERE app_id = ?1 AND deactivated_at IS NULL",
            params![app_id, t],
        )?;
        tx.execute(
            "UPDATE api_keys SET revoked_at = ?2 WHERE target_kind = ?3 AND target_id = ?1 \
             AND revoked_at IS NULL",
            params![app_id, t, TARGET_KIND_APP],
        )?;
        tx.commit()?;
        get_app_in(&conn, viewer, app_id, org_admin)
    }

    /// Moves a shared, active App's pin to `version` (a released `X.Y.Z`). Every Space of the App
    /// follows at its next run; a live run keeps the version it started with. A personal App is
    /// 400, a deactivated one 409.
    pub fn set_app_version(
        &self,
        viewer: &str,
        app_id: &str,
        org_admin: bool,
        version: &str,
    ) -> Result<AppRow, OrchestratorError> {
        let conn = self.apps_conn()?;
        let tx = Transaction::new_unchecked(&conn, TransactionBehavior::Immediate)?;
        let app = get_app_in(&tx, viewer, app_id, org_admin)?;
        if app.kind == "personal" {
            return Err(OrchestratorError::InvalidContract(
                "a personal app has no pin to move".into(),
            ));
        }
        if app.deactivated_at.is_some() {
            return Err(OrchestratorError::Conflict(
                "the App is deactivated; its pin cannot move".into(),
            ));
        }
        tx.execute(
            "UPDATE apps SET agent_version = ?2 WHERE app_id = ?1",
            params![app_id, version],
        )?;
        tx.commit()?;
        get_app_in(&conn, viewer, app_id, org_admin)
    }

    /// The App's stage, `staging` or `prod`.
    pub fn app_stage(&self, app_id: &str) -> Result<String, OrchestratorError> {
        let conn = self.apps_conn()?;
        conn.query_row(
            "SELECT stage FROM apps WHERE app_id = ?1",
            params![app_id],
            |r| r.get(0),
        )
        .optional()?
        .ok_or_else(not_found_app)
    }

    /// Moves a shared App between `staging` and `prod`. The caller has checked the viewer is an
    /// org admin; a personal App is 400.
    pub fn set_app_stage(&self, app_id: &str, stage: &str) -> Result<AppRow, OrchestratorError> {
        if stage != STAGE_STAGING && stage != STAGE_PROD {
            return Err(OrchestratorError::InvalidContract(
                "stage must be staging or prod".into(),
            ));
        }
        let conn = self.apps_conn()?;
        let tx = Transaction::new_unchecked(&conn, TransactionBehavior::Immediate)?;
        let app = get_app_in(&tx, "", app_id, true)?;
        if app.kind == "personal" {
            return Err(OrchestratorError::InvalidContract(
                "a personal app has no stage".into(),
            ));
        }
        tx.execute(
            "UPDATE apps SET stage = ?2 WHERE app_id = ?1",
            params![app_id, stage],
        )?;
        tx.commit()?;
        get_app_in(&conn, "", app_id, true)
    }

    /// Sets (`Some(text)`) or clears (`None`) the limit of a shared, active App. The text is
    /// validated as forbid-only and scoped to this App. The App's owner may do this while it is
    /// `staging`; once it is `prod` only an org admin may (403 otherwise). Every change is a new
    /// history row, so the earlier limit stays readable. Returns the new current limit.
    pub fn set_app_limit(
        &self,
        viewer: &str,
        app_id: &str,
        org_admin: bool,
        text: Option<&str>,
    ) -> Result<Option<AppLimit>, OrchestratorError> {
        let conn = self.apps_conn()?;
        let tx = Transaction::new_unchecked(&conn, TransactionBehavior::Immediate)?;
        let app = get_app_in(&tx, viewer, app_id, org_admin)?;
        if app.kind == "personal" {
            return Err(OrchestratorError::InvalidContract(
                "a personal app has no limit; it runs with its owner's authority".into(),
            ));
        }
        if app.deactivated_at.is_some() {
            return Err(OrchestratorError::Conflict(
                "the App is deactivated; its limit cannot change".into(),
            ));
        }
        let stage: String = tx.query_row(
            "SELECT stage FROM apps WHERE app_id = ?1",
            params![app_id],
            |r| r.get(0),
        )?;
        if stage == STAGE_PROD && !org_admin {
            return Err(OrchestratorError::PermissionDenied(
                "a prod App's limit can be changed only by an org admin".into(),
            ));
        }
        let digest = match text {
            Some(t) => Some(
                vam_security::app_limit::validate_app_limit(t, app_id)
                    .map_err(OrchestratorError::InvalidContract)?
                    .digest,
            ),
            None => None,
        };
        let seq: i64 = tx.query_row(
            "SELECT COALESCE(MAX(seq), 0) + 1 FROM app_limits WHERE app_id = ?1",
            params![app_id],
            |r| r.get(0),
        )?;
        tx.execute(
            "INSERT INTO app_limits (app_id, seq, policy_text, digest, set_by, set_at) \
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            params![app_id, seq, text, digest, viewer, now()],
        )?;
        let current = latest_limit_in(&tx, app_id)?;
        tx.commit()?;
        Ok(current)
    }

    /// The App's current limit, if one is set (the owner or an org admin reads it).
    pub fn get_app_limit(
        &self,
        viewer: &str,
        app_id: &str,
        org_admin: bool,
    ) -> Result<Option<AppLimit>, OrchestratorError> {
        let conn = self.apps_conn()?;
        get_app_in(&conn, viewer, app_id, org_admin)?;
        latest_limit_in(&conn, app_id)
    }

    /// Every limit change of the App, oldest first, clears included.
    pub fn app_limit_history(
        &self,
        viewer: &str,
        app_id: &str,
        org_admin: bool,
    ) -> Result<Vec<AppLimit>, OrchestratorError> {
        let conn = self.apps_conn()?;
        get_app_in(&conn, viewer, app_id, org_admin)?;
        let mut stmt = conn.prepare(
            "SELECT seq, policy_text, digest, set_by, set_at FROM app_limits \
             WHERE app_id = ?1 ORDER BY seq",
        )?;
        let rows = stmt
            .query_map(params![app_id], limit_from_row)?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(rows)
    }

    /// The App and its latest switches row (AS-R3, AS-R4). A personal App is 400; a foreign or
    /// missing App is NotFound.
    pub fn get_app_surface(
        &self,
        viewer: &str,
        app_id: &str,
        org_admin: bool,
    ) -> Result<Option<AppSurfaceRow>, OrchestratorError> {
        let conn = self.apps_conn()?;
        let app = get_app_in(&conn, viewer, app_id, org_admin)?;
        shared_app_only(&app)?;
        latest_surface_in(&conn, app_id)
    }

    /// Stores new switches for a shared, active App (AS-R2, AS-R6 to AS-R11). `build` gets the
    /// current row (if any) and returns the record to store, or a 400 message; it runs inside the
    /// transaction so two racing PUTs each start from the row they replace. The owner may while
    /// the App is `staging`; once it is `prod` only an org admin may (403).
    pub fn set_app_surface<F>(
        &self,
        viewer: &str,
        app_id: &str,
        org_admin: bool,
        build: F,
    ) -> Result<(AppRow, AppSurfaceRow), OrchestratorError>
    where
        F: FnOnce(Option<&AppSurfaceRow>) -> Result<(String, String), OrchestratorError>,
    {
        let conn = self.apps_conn()?;
        let tx = Transaction::new_unchecked(&conn, TransactionBehavior::Immediate)?;
        let app = get_app_in(&tx, viewer, app_id, org_admin)?;
        shared_app_only(&app)?;
        if app.deactivated_at.is_some() {
            return Err(OrchestratorError::Conflict(
                "the App is deactivated; its switches cannot change".into(),
            ));
        }
        let stage: String = tx.query_row(
            "SELECT stage FROM apps WHERE app_id = ?1",
            params![app_id],
            |r| r.get(0),
        )?;
        if stage == STAGE_PROD && !org_admin {
            return Err(OrchestratorError::PermissionDenied(
                "a prod App's switches can be changed only by an org admin".into(),
            ));
        }
        let current = latest_surface_in(&tx, app_id)?;
        let (text, digest) = build(current.as_ref())?;
        let seq = current.as_ref().map_or(0, |c| c.seq) + 1;
        let set_at = now();
        tx.execute(
            "INSERT INTO app_surfaces (app_id, seq, surface_json, digest, set_by, set_at) \
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            params![app_id, seq, text, digest, viewer, set_at],
        )?;
        tx.commit()?;
        Ok((
            app,
            AppSurfaceRow {
                seq,
                surface_json: text,
                digest,
                set_by: viewer.to_string(),
                set_at,
            },
        ))
    }

    /// The App's latest switches row, with no viewer check (the run path, AS2).
    pub fn current_app_surface(
        &self,
        app_id: &str,
    ) -> Result<Option<AppSurfaceRow>, OrchestratorError> {
        let conn = self.apps_conn()?;
        latest_surface_in(&conn, app_id)
    }

    /// The text of the App's current limit for the policy point, with no viewer check.
    pub fn current_app_limit_text(
        &self,
        app_id: &str,
    ) -> Result<Option<String>, OrchestratorError> {
        let conn = self.apps_conn()?;
        Ok(latest_limit_in(&conn, app_id)?.and_then(|l| l.policy_text))
    }

    /// Mints an App key for a shared, active App of `owner` and returns the record with the
    /// secret, which is shown once and never stored (only its SHA-256 is). One lock hold and
    /// one `IMMEDIATE` transaction: the App, its owner and the live-key cap are read inside it.
    /// A foreign or missing App is NotFound; a personal App is 400; a deactivated App or a full
    /// cap is 409; `expires_at` must be absent or in the future.
    pub fn create_app_key(
        &self,
        owner: &str,
        app_id: &str,
        name: &str,
        expires_at: Option<i64>,
        capabilities: Option<&[String]>,
    ) -> Result<(ApiKeyRecord, String), OrchestratorError> {
        let granted = granted_app_key_capabilities(capabilities)?;
        let name = name.trim();
        if name.is_empty()
            || name.chars().count() > APP_KEY_NAME_MAX
            || name.chars().any(char::is_control)
        {
            return Err(OrchestratorError::InvalidContract(format!(
                "name must be 1 to {APP_KEY_NAME_MAX} printable characters"
            )));
        }
        crate::owner::reject_reserved_bootstrap_name("key name", name)?;
        let t = now();
        if expires_at.is_some_and(|at| at <= t) {
            return Err(OrchestratorError::InvalidContract(
                "expiresAt must be in the future".into(),
            ));
        }
        let conn = self.apps_conn()?;
        let tx = Transaction::new_unchecked(&conn, TransactionBehavior::Immediate)?;
        // The owner's own read: a foreign App is NotFound, like a missing one.
        let app = get_app_in(&tx, owner, app_id, false)?;
        if app.kind != "shared" {
            return Err(OrchestratorError::InvalidContract(
                "a personal App has no keys".into(),
            ));
        }
        if app.deactivated_at.is_some() {
            return Err(OrchestratorError::Conflict(
                "the App is deactivated; it takes no new keys".into(),
            ));
        }
        crate::users::reject_deactivated_user(&crate::users::get_user_on(&tx, owner)?)?;
        let live: i64 = tx.query_row(
            "SELECT COUNT(*) FROM api_keys WHERE target_kind = ?1 AND target_id = ?2 \
             AND revoked_at IS NULL",
            params![TARGET_KIND_APP, app_id],
            |r| r.get(0),
        )?;
        if live >= APP_KEY_LIVE_LIMIT {
            return Err(OrchestratorError::Conflict(format!(
                "an App holds at most {APP_KEY_LIVE_LIMIT} live keys; revoke one first"
            )));
        }
        let key_id = format!("key-{}", crate::api::uuid_like());
        let secret = mint_api_key_secret();
        let scopes_json =
            serde_json::to_string(&granted).map_err(|e| OrchestratorError::Core(e.to_string()))?;
        tx.execute(
            "INSERT INTO api_keys (key_id, name, sha256_secret, principal, scopes, created_at, \
             owner_user_id, scope_mode, holder, target_kind, target_id, issued_via, expires_at) \
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, 'http', ?9, ?10, ?11, ?12)",
            params![
                key_id,
                name,
                hash_api_key_secret(&secret),
                format!("App::\"{app_id}\""),
                scopes_json,
                t,
                owner,
                ScopeMode::Explicit.as_str(),
                TARGET_KIND_APP,
                app_id,
                ISSUED_VIA_APP,
                expires_at,
            ],
        )?;
        let record = tx.query_row(
            &format!("SELECT {} FROM api_keys WHERE key_id = ?1", key_cols!()),
            [&key_id],
            parse_api_key_row,
        )?;
        tx.commit()?;
        Ok((record, secret))
    }

    /// The App keys of `owner`'s App, live and revoked, oldest first, with no secret. A foreign
    /// or missing App is NotFound; `users:admin` has no key access to an App it does not own.
    pub fn list_app_keys(
        &self,
        owner: &str,
        app_id: &str,
    ) -> Result<Vec<ApiKeyRecord>, OrchestratorError> {
        let conn = self.apps_conn()?;
        get_app_in(&conn, owner, app_id, false)?;
        app_keys_in(&conn, app_id, Some(owner))
    }

    /// Moves a shared App to `target` in one `IMMEDIATE` transaction on the held connection:
    /// the App, its Spaces and their create keys, then the App keys (moved, or revoked when
    /// `revoke_keys`), and the old owner's live broker grants on those Spaces are revoked. The
    /// App, the target and the target's access to the App's agent are read again inside the
    /// transaction. Any error, including a constraint, leaves every row as it was. The same
    /// owner is a no-op. `app_create_keys` rows stay: they only serve a retry of the original
    /// create, which then answers 404 to the old owner.
    pub fn reassign_app(
        &self,
        app_id: &str,
        target: &str,
        revoke_keys: bool,
    ) -> Result<ReassignOutcome, OrchestratorError> {
        let conn = self.apps_conn()?;
        let tx = Transaction::new_unchecked(&conn, TransactionBehavior::Immediate)?;
        let app = get_app_in(&tx, "", app_id, true)?;
        if app.kind != "shared" {
            return Err(OrchestratorError::InvalidContract(
                "a personal App cannot be reassigned".into(),
            ));
        }
        if app.owner_user_id == target {
            let keys = app_keys_in(&tx, app_id, None)?;
            return Ok(ReassignOutcome {
                app,
                keys,
                spaces_moved: 0,
                grants_revoked: Vec::new(),
            });
        }
        let user = crate::users::get_user_on(&tx, target)?;
        crate::users::reject_deactivated_user(&user)?;
        crate::users::reject_operator_user_admin_target(&user.user_id)?;
        let target_is_admin = crate::keys::default_scopes_for_role(user.role)
            .iter()
            .any(|s| s == crate::keys::USERS_ADMIN_SCOPE);
        let access = crate::agent_access::agent_access_on(
            &tx,
            &app.agent_urn,
            &user.user_id,
            target_is_admin,
            false,
        )?;
        if access != crate::agent_access::AgentAccess::Usable {
            let version = app.agent_version.clone().unwrap_or_default();
            return Err(crate::agent_access::refusal(access, &app.agent_urn, || {
                OrchestratorError::NotFound(format!(
                    "agents '{}' {version} not found in catalog",
                    app.agent_urn
                ))
            }));
        }
        let old = app.owner_user_id.clone();
        let t = now();
        let moved = tx
            .execute(
                "UPDATE apps SET owner_user_id = ?1 WHERE app_id = ?2 AND owner_user_id = ?3",
                params![target, app_id, old],
            )
            .map_err(conflict_on_constraint)?;
        if moved != 1 {
            return Err(OrchestratorError::Conflict(
                "the App changed owner while it was being moved".into(),
            ));
        }
        let default_spaces: i64 = tx.query_row(
            "SELECT COUNT(*) FROM spaces WHERE app_id = ?1 AND is_default = 1",
            [app_id],
            |r| r.get(0),
        )?;
        if default_spaces > 0 {
            return Err(OrchestratorError::Conflict(
                "a shared App holds a default Space; nothing was changed".into(),
            ));
        }
        let spaces_moved = tx
            .execute(
                "UPDATE spaces SET owner_user_id = ?1 WHERE app_id = ?2 AND owner_user_id = ?3",
                params![target, app_id, old],
            )
            .map_err(conflict_on_constraint)?;
        tx.execute(
            "UPDATE space_create_keys SET owner_user_id = ?1 \
             WHERE space_id IN (SELECT space_id FROM spaces WHERE app_id = ?2) \
             AND owner_user_id = ?3",
            params![target, app_id, old],
        )
        .map_err(conflict_on_constraint)?;
        let grants_revoked: Vec<String> = {
            let mut stmt = tx.prepare(
                "SELECT key_id FROM api_keys WHERE holder LIKE 'broker:%' \
                 AND target_kind = 'space' AND owner_user_id = ?1 AND revoked_at IS NULL \
                 AND target_id IN (SELECT space_id FROM spaces WHERE app_id = ?2)",
            )?;
            let ids = stmt
                .query_map(params![old, app_id], |r| r.get(0))?
                .collect::<Result<Vec<String>, _>>()?;
            ids
        };
        for id in &grants_revoked {
            tx.execute(
                "UPDATE api_keys SET revoked_at = ?2 WHERE key_id = ?1 AND revoked_at IS NULL",
                params![id, t],
            )?;
            crate::notifications::resolve_grant_expiring(&tx, id, "acted")?;
        }
        // The history follows the App: every App key row moves, live or revoked. `revoke_keys`
        // first revokes the live ones, so what moves is dead.
        if revoke_keys {
            tx.execute(
                "UPDATE api_keys SET revoked_at = ?2 WHERE target_kind = ?3 AND target_id = ?1 \
                 AND (holder IS NULL OR holder IN ('', 'http')) AND revoked_at IS NULL",
                params![app_id, t, TARGET_KIND_APP],
            )
            .map_err(conflict_on_constraint)?;
        }
        tx.execute(
            "UPDATE api_keys SET owner_user_id = ?2 WHERE target_kind = ?3 AND target_id = ?1 \
             AND (holder IS NULL OR holder IN ('', 'http')) AND owner_user_id = ?4",
            params![app_id, target, TARGET_KIND_APP, old],
        )
        .map_err(conflict_on_constraint)?;
        let keys = app_keys_in(&tx, app_id, None)?;
        tx.commit()?;
        let app = get_app_in(&conn, "", app_id, true)?;
        Ok(ReassignOutcome {
            app,
            keys,
            spaces_moved,
            grants_revoked,
        })
    }
}

/// Startup pass: gives every Space that has an agent and no App its personal App. Writes only
/// NULL `app_id` columns, so it is safe to rerun. Spaces with no agent are skipped. A failure
/// for one row is logged and the pass goes on. Returns how many Spaces were filled.
pub(crate) fn fill_personal_apps(conn: &Connection) -> Result<usize, OrchestratorError> {
    let mut stmt = conn.prepare(
        "SELECT space_id, owner_user_id, agent_urn FROM spaces \
         WHERE app_id IS NULL AND agent_urn IS NOT NULL AND agent_urn != ''",
    )?;
    let pending = stmt
        .query_map([], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
            ))
        })?
        .collect::<Result<Vec<_>, _>>()?;
    drop(stmt);
    let mut filled = 0;
    for (space_id, owner, agent) in pending {
        match crate::spaces::fill_personal_app_in(conn, &owner, &space_id, &agent) {
            Ok(()) => filled += 1,
            Err(e) => tracing::warn!(space_id, "personal app fill skipped: {e}"),
        }
    }
    Ok(filled)
}

/// The capabilities an App key is minted with: all of them when `requested` is `None` or empty,
/// else exactly the named ones (each must be an App key capability; duplicates collapse, order
/// follows the capability table). A request can only narrow, never add.
pub fn granted_app_key_capabilities(
    requested: Option<&[String]>,
) -> Result<Vec<&'static str>, OrchestratorError> {
    let wanted = requested.unwrap_or(&[]);
    if let Some(bad) = wanted
        .iter()
        .find(|w| !APP_KEY_CAPABILITIES.iter().any(|(c, _)| c == &w.as_str()))
    {
        return Err(OrchestratorError::InvalidContract(format!(
            "unknown capability '{bad}'; an App key can hold runs:start, spaces:create and spaces:read"
        )));
    }
    Ok(APP_KEY_CAPABILITIES
        .iter()
        .filter(|(c, _)| wanted.is_empty() || wanted.iter().any(|w| w == c))
        .map(|(c, _)| *c)
        .collect())
}

/// The base scopes a minting credential must hold for `granted` capabilities (the scope the
/// owner's role must also hold for each capability to survive).
pub fn base_scopes_for(granted: &[&str]) -> Vec<&'static str> {
    let mut out: Vec<&'static str> = Vec::new();
    for (c, base) in APP_KEY_CAPABILITIES {
        if granted.contains(c) && !out.contains(base) {
            out.push(base);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::spaces::DefaultKind;

    fn store() -> SqliteWorkflowStore {
        SqliteWorkflowStore::in_memory().expect("store")
    }

    #[test]
    fn schema_has_the_design_columns_and_is_rerunnable() {
        let s = store();
        let conn = s.connection.lock().unwrap();
        initialize_schema(&conn).unwrap();
        let cols: Vec<String> = conn
            .prepare("SELECT name FROM pragma_table_info('apps')")
            .unwrap()
            .query_map([], |r| r.get(0))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap();
        for c in [
            "app_id",
            "owner_user_id",
            "name",
            "kind",
            "agent_urn",
            "agent_version",
            "limit_policy_id",
            "secret_bindings_json",
            "retention_json",
            "quotas_json",
            "created_at",
            "deactivated_at",
        ] {
            assert!(cols.contains(&c.to_string()), "missing {c}");
        }
        assert!(conn
            .execute(
                "INSERT INTO apps (app_id, owner_user_id, name, kind, agent_urn, created_at) \
                 VALUES ('x','o','n','other','u',1)",
                [],
            )
            .is_err());
    }

    #[test]
    fn one_personal_app_per_owner_and_agent_but_many_shared() {
        let s = store();
        let conn = s.connection.lock().unwrap();
        let a = ensure_personal_app_in(&conn, "alice", "urn:agent:a").unwrap();
        let again = ensure_personal_app_in(&conn, "alice", "urn:agent:a").unwrap();
        let other_agent = ensure_personal_app_in(&conn, "alice", "urn:agent:b").unwrap();
        let other_owner = ensure_personal_app_in(&conn, "bob", "urn:agent:a").unwrap();
        assert_eq!(a, again);
        assert!(crate::spaces::has_id_shape(&a, APP_PREFIX));
        assert!(a != other_agent && a != other_owner);
        drop(conn);
        let s1 = s
            .create_shared_app_once("alice", "k1", "one", "urn:agent:a", "1.0.0")
            .unwrap();
        let s2 = s
            .create_shared_app_once("alice", "k2", "two", "urn:agent:a", "1.0.0")
            .unwrap();
        assert_ne!(s1.app_id, s2.app_id);
        assert_eq!(s1.kind, "shared");
        assert_eq!(s1.agent_version.as_deref(), Some("1.0.0"));
    }

    #[test]
    fn foreign_get_is_not_found_and_an_admin_sees_it() {
        let s = store();
        let app = s
            .create_shared_app_once("alice", "k", "n", "urn:agent:a", "1.0.0")
            .unwrap();
        let foreign = s
            .get_app("bob", &app.app_id, false)
            .unwrap_err()
            .to_string();
        let missing = s
            .get_app("bob", &mint_id(APP_PREFIX), false)
            .unwrap_err()
            .to_string();
        assert!(matches!(
            s.get_app("bob", &app.app_id, false),
            Err(OrchestratorError::NotFound(_))
        ));
        assert_eq!(foreign, missing);
        assert!(s.get_app("alice", &app.app_id, false).is_ok());
        assert!(s.get_app("bob", &app.app_id, true).is_ok());
    }

    #[test]
    fn the_pin_of_a_shared_app_moves_and_a_personal_or_deactivated_one_does_not() {
        let s = store();
        let app = s
            .create_shared_app_once("alice", "k", "n", "urn:agent:a", "1.0.0")
            .unwrap();
        let moved = s
            .set_app_version("alice", &app.app_id, false, "1.1.0")
            .unwrap();
        assert_eq!(moved.agent_version.as_deref(), Some("1.1.0"));
        assert!(matches!(
            s.set_app_version("bob", &app.app_id, false, "1.2.0"),
            Err(OrchestratorError::NotFound(_))
        ));
        assert_eq!(
            s.get_app("alice", &app.app_id, false)
                .unwrap()
                .agent_version
                .as_deref(),
            Some("1.1.0")
        );
        let personal = {
            let conn = s.connection.lock().unwrap();
            ensure_personal_app_in(&conn, "alice", "urn:agent:a").unwrap()
        };
        assert!(matches!(
            s.set_app_version("alice", &personal, false, "2.0.0"),
            Err(OrchestratorError::InvalidContract(_))
        ));
        s.deactivate_app("alice", &app.app_id, false).unwrap();
        assert!(matches!(
            s.set_app_version("alice", &app.app_id, false, "1.3.0"),
            Err(OrchestratorError::Conflict(_))
        ));
    }

    fn surface_record(preset: &str) -> Result<(String, String), OrchestratorError> {
        let s = crate::app_surface::Surface::preset(preset).unwrap();
        Ok((s.canonical_text(), s.digest()))
    }

    #[test]
    fn app_surfaces_table_is_created_once() {
        let s = store();
        let conn = s.connection.lock().unwrap();
        initialize_schema(&conn).unwrap();
        initialize_schema(&conn).unwrap();
        let cols: Vec<String> = conn
            .prepare("SELECT name FROM pragma_table_info('app_surfaces')")
            .unwrap()
            .query_map([], |r| r.get(0))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap();
        assert_eq!(
            cols,
            [
                "app_id",
                "seq",
                "surface_json",
                "digest",
                "set_by",
                "set_at"
            ]
        );
    }

    #[test]
    fn each_put_appends_a_row_and_keeps_history() {
        let s = store();
        let app = s
            .create_shared_app_once("alice", "k", "n", "urn:agent:a", "1.0.0")
            .unwrap();
        let id = app.app_id.clone();
        assert!(s.get_app_surface("alice", &id, false).unwrap().is_none());
        let (_, first) = s
            .set_app_surface("alice", &id, false, |cur| {
                assert!(cur.is_none());
                surface_record("assistant")
            })
            .unwrap();
        assert_eq!(first.seq, 1);
        let (_, second) = s
            .set_app_surface("alice", &id, false, |cur| {
                assert_eq!(cur.unwrap().seq, 1);
                surface_record("agent")
            })
            .unwrap();
        assert_eq!(second.seq, 2);
        let latest = s.get_app_surface("alice", &id, false).unwrap().unwrap();
        assert_eq!(latest, second);
        let conn = s.connection.lock().unwrap();
        let rows: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM app_surfaces WHERE app_id = ?1",
                params![id],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(rows, 2);
    }

    #[test]
    fn surface_roles_follow_stage_and_kind() {
        let s = store();
        let app = s
            .create_shared_app_once("alice", "k", "n", "urn:agent:a", "1.0.0")
            .unwrap();
        let id = app.app_id.clone();
        // A stranger sees nothing; nothing is stored.
        assert!(matches!(
            s.set_app_surface("bob", &id, false, |_| surface_record("agent")),
            Err(OrchestratorError::NotFound(_))
        ));
        assert!(matches!(
            s.get_app_surface("bob", &id, false),
            Err(OrchestratorError::NotFound(_))
        ));
        // Prod: only an admin.
        s.set_app_stage(&id, STAGE_PROD).unwrap();
        assert!(matches!(
            s.set_app_surface("alice", &id, false, |_| surface_record("agent")),
            Err(OrchestratorError::PermissionDenied(_))
        ));
        s.set_app_surface("admin", &id, true, |_| surface_record("answer"))
            .unwrap();
        // A personal App has no switches.
        let personal = {
            let conn = s.connection.lock().unwrap();
            ensure_personal_app_in(&conn, "alice", "urn:agent:p").unwrap()
        };
        assert!(matches!(
            s.get_app_surface("alice", &personal, false),
            Err(OrchestratorError::InvalidContract(m)) if m.contains("personal App has no switches")
        ));
        // A deactivated App is 409.
        s.deactivate_app("admin", &id, true).unwrap();
        assert!(matches!(
            s.set_app_surface("admin", &id, true, |_| surface_record("agent")),
            Err(OrchestratorError::Conflict(_))
        ));
    }

    #[test]
    fn an_unreadable_row_is_an_error_not_a_default() {
        let s = store();
        let app = s
            .create_shared_app_once("alice", "k", "n", "urn:agent:a", "1.0.0")
            .unwrap();
        let id = app.app_id.clone();
        s.set_app_surface("alice", &id, false, |_| {
            Ok(("{\"preset\":\"agent\"}".to_string(), "sha256:x".to_string()))
        })
        .unwrap();
        let row = s.current_app_surface(&id).unwrap().unwrap();
        assert!(crate::app_surface::Surface::from_stored(&row.surface_json).is_err());
    }

    #[test]
    fn a_limit_is_validated_kept_in_history_and_guarded_by_stage() {
        let s = store();
        let app = s
            .create_shared_app_once("alice", "k", "n", "urn:agent:a", "1.0.0")
            .unwrap();
        let id = app.app_id.clone();
        let forbid = |action: &str| {
            format!(
                "forbid (principal in App::\"{id}\", action == Action::\"{action}\", resource);"
            )
        };
        // A permit is refused and nothing is stored.
        let permit = format!("permit (principal in App::\"{id}\", action, resource);");
        assert!(matches!(
            s.set_app_limit("alice", &id, false, Some(&permit)),
            Err(OrchestratorError::InvalidContract(_))
        ));
        assert!(s.get_app_limit("alice", &id, false).unwrap().is_none());
        // Staging: the owner sets, a stranger sees nothing.
        let first = s
            .set_app_limit("alice", &id, false, Some(&forbid("WriteFile")))
            .unwrap()
            .unwrap();
        assert_eq!(first.seq, 1);
        assert!(matches!(
            s.set_app_limit("bob", &id, false, Some(&forbid("ReadFile"))),
            Err(OrchestratorError::NotFound(_))
        ));
        // Prod: the owner is refused, an admin may change it, and the digest changes.
        s.set_app_stage(&id, STAGE_PROD).unwrap();
        assert!(matches!(
            s.set_app_limit("alice", &id, false, Some(&forbid("ReadFile"))),
            Err(OrchestratorError::PermissionDenied(_))
        ));
        assert!(matches!(
            s.set_app_limit("alice", &id, false, None),
            Err(OrchestratorError::PermissionDenied(_))
        ));
        let second = s
            .set_app_limit("admin", &id, true, Some(&forbid("ReadFile")))
            .unwrap()
            .unwrap();
        assert_eq!(second.seq, 2);
        assert_ne!(first.digest, second.digest);
        // Clear keeps the history and leaves no current limit.
        s.set_app_limit("admin", &id, true, None).unwrap();
        assert!(s.get_app_limit("alice", &id, false).unwrap().is_none());
        assert!(s.current_app_limit_text(&id).unwrap().is_none());
        let history = s.app_limit_history("alice", &id, false).unwrap();
        assert_eq!(history.len(), 3);
        assert!(history[2].policy_text.is_none());
        // A personal App has no limit.
        let personal = {
            let conn = s.connection.lock().unwrap();
            ensure_personal_app_in(&conn, "alice", "urn:agent:a").unwrap()
        };
        assert!(matches!(
            s.set_app_limit("alice", &personal, false, Some(&forbid("WriteFile"))),
            Err(OrchestratorError::InvalidContract(_))
        ));
    }

    #[test]
    fn create_shared_app_is_idempotent_per_owner_and_key() {
        let s = store();
        let a = s
            .create_shared_app_once("alice", "k", "n", "urn:agent:a", "1.0.0")
            .unwrap();
        let b = s
            .create_shared_app_once("alice", "k", "other", "urn:agent:b", "2.0.0")
            .unwrap();
        assert_eq!(a, b);
        let c = s
            .create_shared_app_once("bob", "k", "n", "urn:agent:a", "1.0.0")
            .unwrap();
        assert_ne!(a.app_id, c.app_id);
        assert_eq!(s.list_apps("alice", None, None, 10).unwrap().len(), 1);
    }

    #[test]
    fn list_filters_by_kind_and_pages() {
        let s = store();
        s.default_space("alice", Some("urn:agent:a"), DefaultKind::Released, "a")
            .unwrap();
        s.create_shared_app_once("alice", "k1", "n1", "urn:agent:a", "1.0.0")
            .unwrap();
        s.create_shared_app_once("alice", "k2", "n2", "urn:agent:a", "1.0.0")
            .unwrap();
        assert_eq!(s.list_apps("alice", None, None, 10).unwrap().len(), 3);
        assert_eq!(
            s.list_apps("alice", Some("personal"), None, 10)
                .unwrap()
                .len(),
            1
        );
        assert_eq!(
            s.list_apps("alice", Some("shared"), None, 10)
                .unwrap()
                .len(),
            2
        );
        assert!(s.list_apps("bob", None, None, 10).unwrap().is_empty());
        let first = s.list_apps("alice", None, None, 2).unwrap();
        let last = first.last().unwrap();
        let rest = s
            .list_apps(
                "alice",
                None,
                Some((last.created_at, last.app_id.clone())),
                10,
            )
            .unwrap();
        assert!(rest
            .iter()
            .all(|a| !first.iter().any(|f| f.app_id == a.app_id)));
        assert_eq!(first.len() + rest.len(), 3);
    }

    #[test]
    fn deactivate_is_idempotent_owner_scoped_and_refuses_personal() {
        let s = store();
        let app = s
            .create_shared_app_once("alice", "k", "n", "urn:agent:a", "1.0.0")
            .unwrap();
        assert!(s.deactivate_app("bob", &app.app_id, false).is_err());
        let one = s.deactivate_app("alice", &app.app_id, false).unwrap();
        assert!(one.deactivated_at.is_some());
        let two = s.deactivate_app("alice", &app.app_id, false).unwrap();
        assert_eq!(one.deactivated_at, two.deactivated_at);
        let personal = {
            let conn = s.connection.lock().unwrap();
            ensure_personal_app_in(&conn, "alice", "urn:agent:z").unwrap()
        };
        assert!(matches!(
            s.deactivate_app("alice", &personal, false),
            Err(OrchestratorError::InvalidContract(_))
        ));
    }

    // ----- App keys, reassign and deactivate (AS-2.7, AS-2.5) -----

    use crate::agent_access::{AccessMode, Visibility};
    use crate::credentials::GrantInsert;
    use crate::users::UserRole;

    const AGENT: &str = "urn:agent:a";

    fn people(s: &SqliteWorkflowStore) {
        for (id, role) in [
            ("alice", UserRole::Publisher),
            ("bob", UserRole::Member),
            ("carol", UserRole::Member),
        ] {
            s.create_user_with_role(id, id, role).unwrap();
        }
    }

    fn shared(s: &SqliteWorkflowStore, owner: &str, key: &str) -> String {
        s.create_shared_app_once(owner, key, "n", AGENT, "1.0.0")
            .unwrap()
            .app_id
    }

    fn sql(s: &SqliteWorkflowStore, statement: &str) {
        s.connection
            .lock()
            .unwrap()
            .execute_batch(statement)
            .unwrap();
    }

    fn count(s: &SqliteWorkflowStore, query: &str) -> i64 {
        s.connection
            .lock()
            .unwrap()
            .query_row(query, [], |r| r.get(0))
            .unwrap()
    }

    #[test]
    fn mint_writes_the_exact_row_and_stores_only_the_hash() {
        let s = store();
        people(&s);
        let app = shared(&s, "alice", "k");
        let future = now() + 3600;
        let (rec, secret) = s
            .create_app_key("alice", &app, "  backend  ", Some(future), None)
            .unwrap();
        assert!(secret.starts_with("vam_sk_dev_"));
        assert!(rec.key_id.starts_with("key-"));
        assert_eq!(rec.name, "backend");
        assert_eq!(rec.principal, format!("App::\"{app}\""));
        assert_eq!(
            rec.scopes,
            ["runs:start", "spaces:create", "spaces:read"].map(String::from)
        );
        assert_eq!(rec.scope_mode, ScopeMode::Explicit);
        assert_eq!(rec.holder.as_deref(), Some("http"));
        assert_eq!(rec.target_kind.as_deref(), Some("app"));
        assert_eq!(rec.target_id.as_deref(), Some(app.as_str()));
        assert_eq!(rec.issued_via.as_deref(), Some("app"));
        assert_eq!(rec.owner_user_id, "alice");
        assert_eq!(rec.expires_at, Some(future));
        assert!(rec.revoked_at.is_none() && rec.last_used_at.is_none());
        assert_eq!(rec.sha256_secret, hash_api_key_secret(&secret));
        assert!(!format!("{rec:?}").contains(&secret));
        assert_eq!(
            count(
                &s,
                &format!("SELECT COUNT(*) FROM api_keys WHERE sha256_secret = '{secret}'")
            ),
            0,
            "the secret itself is not stored"
        );
        let (second, other) = s
            .create_app_key("alice", &app, "again", None, None)
            .unwrap();
        assert_ne!(second.key_id, rec.key_id);
        assert_ne!(other, secret);
        assert_eq!(second.expires_at, None);
    }

    #[test]
    fn mint_is_owner_only_shared_only_active_only_capped_and_checks_input() {
        let s = store();
        people(&s);
        let app = shared(&s, "alice", "k");
        // A foreign or missing App is NotFound, an org admin's role makes no difference here.
        assert!(matches!(
            s.create_app_key("bob", &app, "x", None, None),
            Err(OrchestratorError::NotFound(_))
        ));
        assert!(matches!(
            s.create_app_key("alice", &mint_id(APP_PREFIX), "x", None, None),
            Err(OrchestratorError::NotFound(_))
        ));
        let long = "n".repeat(81);
        for bad in [
            "",
            "   ",
            "bootstrap",
            "BOOTSTRAP",
            "a\u{7}b",
            long.as_str(),
        ] {
            assert!(
                matches!(
                    s.create_app_key("alice", &app, bad, None, None),
                    Err(OrchestratorError::InvalidContract(_))
                ),
                "{bad:?}"
            );
        }
        for at in [now(), now() - 1, 0] {
            assert!(matches!(
                s.create_app_key("alice", &app, "x", Some(at), None),
                Err(OrchestratorError::InvalidContract(_))
            ));
        }
        assert_eq!(
            count(
                &s,
                "SELECT COUNT(*) FROM api_keys WHERE target_kind = 'app'"
            ),
            0
        );
        // Personal App.
        let personal = {
            let conn = s.connection.lock().unwrap();
            ensure_personal_app_in(&conn, "alice", "urn:agent:z").unwrap()
        };
        assert!(matches!(
            s.create_app_key("alice", &personal, "x", None, None),
            Err(OrchestratorError::InvalidContract(_))
        ));
        // The cap: 25 live keys, a revoked one frees a slot.
        let mut first = None;
        for i in 0..APP_KEY_LIVE_LIMIT {
            let (rec, _) = s
                .create_app_key("alice", &app, &format!("k{i}"), None, None)
                .unwrap();
            first.get_or_insert(rec.key_id);
        }
        assert!(matches!(
            s.create_app_key("alice", &app, "over", None, None),
            Err(OrchestratorError::Conflict(_))
        ));
        s.revoke_api_key_for_owner(&first.unwrap(), "alice")
            .unwrap();
        s.create_app_key("alice", &app, "fits", None, None).unwrap();
        // Deactivated owner, deactivated App.
        let app2 = shared(&s, "bob", "k");
        sql(
            &s,
            "UPDATE users SET deactivated_at = 5 WHERE user_id = 'bob'",
        );
        assert!(matches!(
            s.create_app_key("bob", &app2, "x", None, None),
            Err(OrchestratorError::PermissionDenied(_))
        ));
        let app3 = shared(&s, "carol", "k");
        s.deactivate_app("carol", &app3, false).unwrap();
        assert!(matches!(
            s.create_app_key("carol", &app3, "x", None, None),
            Err(OrchestratorError::Conflict(_))
        ));
    }

    #[test]
    fn list_app_keys_is_the_owners_with_live_and_revoked_and_nothing_foreign() {
        let s = store();
        people(&s);
        let app = shared(&s, "alice", "k");
        let other = shared(&s, "alice", "k2");
        let (a, _) = s.create_app_key("alice", &app, "a", None, None).unwrap();
        s.create_app_key("alice", &app, "b", None, None).unwrap();
        s.create_app_key("alice", &other, "c", None, None).unwrap();
        s.revoke_api_key_for_owner(&a.key_id, "alice").unwrap();
        // An ordinary key of the same owner is not listed.
        sql(&s, "INSERT INTO api_keys (key_id, name, sha256_secret, principal, scopes, created_at, owner_user_id) VALUES ('plain','p','h','p','[]',1,'alice')");
        let keys = s.list_app_keys("alice", &app).unwrap();
        assert_eq!(keys.len(), 2);
        assert!(keys
            .iter()
            .all(|k| k.target_id.as_deref() == Some(app.as_str())));
        assert!(keys.iter().any(|k| k.revoked_at.is_some()));
        assert!(matches!(
            s.list_app_keys("bob", &app),
            Err(OrchestratorError::NotFound(_))
        ));
    }

    #[test]
    fn deactivating_an_app_revokes_its_keys_only_and_is_idempotent() {
        let s = store();
        people(&s);
        let app = shared(&s, "alice", "k");
        let other = shared(&s, "alice", "k2");
        let (mine, _) = s.create_app_key("alice", &app, "a", None, None).unwrap();
        let (theirs, _) = s.create_app_key("alice", &other, "b", None, None).unwrap();
        let first = s.deactivate_app("alice", &app, false).unwrap();
        let revoked_at = s.get_api_key(&mine.key_id).unwrap().revoked_at;
        assert!(revoked_at.is_some());
        assert!(s.get_api_key(&theirs.key_id).unwrap().revoked_at.is_none());
        let second = s.deactivate_app("alice", &app, false).unwrap();
        assert_eq!(first.deactivated_at, second.deactivated_at);
        assert_eq!(s.get_api_key(&mine.key_id).unwrap().revoked_at, revoked_at);
    }

    /// A Space of a shared App, its create key, and a live run grant of `owner` on it.
    fn app_space(s: &SqliteWorkflowStore, app: &str, owner: &str, n: u32) -> (String, String) {
        let space = format!("sp_{n:0>26}");
        sql(
            s,
            &format!(
                "INSERT INTO spaces (space_id, app_id, owner_user_id, agent_urn, label, is_default, \
                 created_via, created_at, last_active_at) \
                 VALUES ('{space}', '{app}', '{owner}', '{AGENT}', 'l', 0, 'api', 1, 1);
                 INSERT INTO space_create_keys (owner_user_id, idempotency_key, space_id) \
                 VALUES ('{owner}', 'app:{app}:{n}', '{space}');"
            ),
        );
        let (grant, _) = s
            .insert_grant_credential(&GrantInsert {
                name: "g".into(),
                owner_user_id: owner.into(),
                holder: "broker:vam.test".into(),
                target_kind: "space".into(),
                target_id: space.clone(),
                constraints_json: "{}".into(),
                issued_via: "invoke".into(),
                source_run_id: None,
                tool_name: None,
                scopes: vec!["runs:write".into()],
                expires_at: now() + 3600,
            })
            .unwrap();
        (space, grant.key_id)
    }

    fn grant_revoked(s: &SqliteWorkflowStore, key_id: &str) -> bool {
        count(
            s,
            &format!("SELECT COUNT(*) FROM api_keys WHERE key_id = '{key_id}' AND revoked_at IS NOT NULL"),
        ) == 1
    }

    fn owner_of(s: &SqliteWorkflowStore, table: &str, id_col: &str, id: &str) -> String {
        s.connection
            .lock()
            .unwrap()
            .query_row(
                &format!("SELECT owner_user_id FROM {table} WHERE {id_col} = ?1"),
                [id],
                |r| r.get(0),
            )
            .unwrap()
    }

    #[test]
    fn reassign_moves_the_app_its_spaces_create_keys_and_keys_and_ends_old_grants() {
        let s = store();
        people(&s);
        let app = shared(&s, "alice", "k");
        let (space, grant) = app_space(&s, &app, "alice", 1);
        let (live, secret) = s.create_app_key("alice", &app, "live", None, None).unwrap();
        let (dead, _) = s.create_app_key("alice", &app, "dead", None, None).unwrap();
        s.revoke_api_key_for_owner(&dead.key_id, "alice").unwrap();
        // alice's own, unrelated key and a grant on a Space that is not the App's stay alice's.
        let (_, unrelated) = app_space(&s, &mint_id(APP_PREFIX), "alice", 2);
        let out = s.reassign_app(&app, "bob", false).unwrap();
        assert_eq!(out.app.owner_user_id, "bob");
        assert_eq!(out.spaces_moved, 1);
        assert_eq!(out.grants_revoked, vec![grant.clone()]);
        assert_eq!(out.keys.len(), 2);
        assert!(out.keys.iter().all(|k| k.owner_user_id == "bob"));
        assert_eq!(owner_of(&s, "spaces", "space_id", &space), "bob");
        assert_eq!(owner_of(&s, "space_create_keys", "space_id", &space), "bob");
        assert_eq!(owner_of(&s, "api_keys", "key_id", &live.key_id), "bob");
        assert_eq!(owner_of(&s, "api_keys", "key_id", &dead.key_id), "bob");
        assert!(grant_revoked(&s, &grant));
        assert!(!grant_revoked(&s, &unrelated));
        // The key follows the App and still authenticates, as bob's.
        let auth = s.authenticate_bearer(&secret).unwrap();
        assert_eq!(auth.record.owner_user_id, "bob");
        // The old owner no longer sees the App; its create-key row stays and answers 404.
        assert!(matches!(
            s.get_app("alice", &app, false),
            Err(OrchestratorError::NotFound(_))
        ));
        assert_eq!(
            count(
                &s,
                "SELECT COUNT(*) FROM app_create_keys WHERE owner_user_id = 'alice'"
            ),
            1
        );
        assert!(matches!(
            s.create_shared_app_once("alice", "k", "n", AGENT, "1.0.0")
                .and_then(|a| s.get_app("alice", &a.app_id, false)),
            Err(OrchestratorError::NotFound(_))
        ));
    }

    #[test]
    fn an_app_key_is_minted_with_all_capabilities_or_only_the_named_ones() {
        let s = store();
        people(&s);
        let app = shared(&s, "alice", "k");
        let all = ["runs:start", "spaces:create", "spaces:read"].map(String::from);
        let (rec, _) = s.create_app_key("alice", &app, "all", None, None).unwrap();
        assert_eq!(rec.scopes, all);
        let (rec, _) = s
            .create_app_key("alice", &app, "empty", None, Some(&[]))
            .unwrap();
        assert_eq!(rec.scopes, all);
        let want = ["spaces:read".to_string(), "spaces:read".to_string()];
        let (rec, _) = s
            .create_app_key("alice", &app, "one", None, Some(&want))
            .unwrap();
        assert_eq!(rec.scopes, vec!["spaces:read".to_string()]);
        for bad in ["keys:admin", "sessions:write", "runs:write", "x"] {
            let r = s.create_app_key("alice", &app, "bad", None, Some(&[bad.to_string()]));
            assert!(
                matches!(r, Err(OrchestratorError::InvalidContract(_))),
                "{bad}"
            );
        }
        assert_eq!(
            base_scopes_for(&["spaces:read", "spaces:create"]),
            vec!["sessions:write"]
        );
        assert_eq!(
            base_scopes_for(&["runs:start", "spaces:read"]),
            vec!["runs:write", "sessions:write"]
        );
    }

    #[test]
    fn reassign_leaves_a_space_of_the_app_that_another_user_holds() {
        let s = store();
        people(&s);
        let app = shared(&s, "alice", "k");
        let (mine, _) = app_space(&s, &app, "alice", 1);
        let (other, _) = app_space(&s, &app, "carol", 2);
        let out = s.reassign_app(&app, "bob", false).unwrap();
        assert_eq!(out.spaces_moved, 1);
        assert_eq!(owner_of(&s, "spaces", "space_id", &mine), "bob");
        assert_eq!(owner_of(&s, "spaces", "space_id", &other), "carol");
    }

    #[test]
    fn reassign_with_revoke_keys_moves_dead_keys_and_the_same_owner_is_a_no_op() {
        let s = store();
        people(&s);
        let app = shared(&s, "alice", "k");
        let (rec, secret) = s.create_app_key("alice", &app, "live", None, None).unwrap();
        let noop = s.reassign_app(&app, "alice", true).unwrap();
        assert_eq!(noop.spaces_moved, 0);
        assert!(
            noop.keys[0].revoked_at.is_none(),
            "same owner changes nothing"
        );
        s.authenticate_bearer(&secret).unwrap();
        let out = s.reassign_app(&app, "bob", true).unwrap();
        assert!(out.keys[0].revoked_at.is_some());
        assert_eq!(out.keys[0].owner_user_id, "bob");
        assert!(matches!(
            s.authenticate_bearer(&secret),
            Err(OrchestratorError::PermissionDenied(ref m)) if m.contains("revoked")
        ));
        assert!(s.get_api_key(&rec.key_id).unwrap().revoked_at.is_some());
    }

    #[test]
    fn reassign_refuses_a_bad_target_or_app_and_writes_nothing() {
        let s = store();
        people(&s);
        s.create_user_with_role("dana", "dana", UserRole::Member)
            .unwrap();
        let app = shared(&s, "alice", "k");
        let (space, grant) = app_space(&s, &app, "alice", 1);
        let (key, _) = s.create_app_key("alice", &app, "k", None, None).unwrap();
        let untouched = |s: &SqliteWorkflowStore| {
            assert_eq!(owner_of(s, "apps", "app_id", &app), "alice");
            assert_eq!(owner_of(s, "spaces", "space_id", &space), "alice");
            assert_eq!(owner_of(s, "api_keys", "key_id", &key.key_id), "alice");
            assert!(!grant_revoked(s, &grant));
            assert!(s.get_api_key(&key.key_id).unwrap().revoked_at.is_none());
        };
        // Unknown target.
        assert!(matches!(
            s.reassign_app(&app, "nobody", false),
            Err(OrchestratorError::NotFound(_))
        ));
        // Operator row.
        assert!(matches!(
            s.reassign_app(&app, crate::users::OPERATOR_USER_ID, false),
            Err(OrchestratorError::PermissionDenied(_))
        ));
        // Deactivated target.
        sql(
            &s,
            "UPDATE users SET deactivated_at = 5 WHERE user_id = 'dana'",
        );
        assert!(matches!(
            s.reassign_app(&app, "dana", false),
            Err(OrchestratorError::PermissionDenied(_))
        ));
        // Hidden and Visible.
        s.put_agent_access_policy(AGENT, Visibility::Restricted, AccessMode::Approval, "alice")
            .unwrap();
        let hidden = s.reassign_app(&app, "bob", false).unwrap_err();
        assert!(
            matches!(hidden, OrchestratorError::NotFound(ref m) if m.contains("not found in catalog")),
            "{hidden}"
        );
        s.put_agent_access_policy(AGENT, Visibility::Org, AccessMode::Approval, "alice")
            .unwrap();
        assert!(matches!(
            s.reassign_app(&app, "bob", false),
            Err(OrchestratorError::AgentAccessRequired { .. })
        ));
        untouched(&s);
        // Personal App and an unknown App.
        let personal = {
            let conn = s.connection.lock().unwrap();
            ensure_personal_app_in(&conn, "alice", "urn:agent:z").unwrap()
        };
        assert!(matches!(
            s.reassign_app(&personal, "bob", false),
            Err(OrchestratorError::InvalidContract(_))
        ));
        assert!(matches!(
            s.reassign_app(&mint_id(APP_PREFIX), "bob", false),
            Err(OrchestratorError::NotFound(_))
        ));
    }

    #[test]
    fn a_failure_midway_leaves_every_row_as_it_was() {
        for last in [
            // The last statement of the move (the App keys) fails.
            "CREATE TRIGGER boom BEFORE UPDATE ON api_keys WHEN NEW.target_kind = 'app' \
             BEGIN SELECT RAISE(ABORT, 'boom'); END;",
            // An earlier statement (the Spaces) fails after the App row moved.
            "CREATE TRIGGER boom BEFORE UPDATE ON spaces \
             BEGIN SELECT RAISE(ABORT, 'boom'); END;",
        ] {
            let s = store();
            people(&s);
            let app = shared(&s, "alice", "k");
            let (space, grant) = app_space(&s, &app, "alice", 1);
            let (key, _) = s.create_app_key("alice", &app, "k", None, None).unwrap();
            sql(&s, last);
            let err = s.reassign_app(&app, "bob", false).unwrap_err();
            assert!(matches!(err, OrchestratorError::Conflict(_)), "{err}");
            assert_eq!(owner_of(&s, "apps", "app_id", &app), "alice");
            assert_eq!(owner_of(&s, "spaces", "space_id", &space), "alice");
            assert_eq!(
                owner_of(&s, "space_create_keys", "space_id", &space),
                "alice"
            );
            assert_eq!(owner_of(&s, "api_keys", "key_id", &key.key_id), "alice");
            assert!(!grant_revoked(&s, &grant));
        }
    }

    #[test]
    fn a_shared_app_with_a_default_space_cannot_move() {
        let s = store();
        people(&s);
        let app = shared(&s, "alice", "k");
        let (space, _) = app_space(&s, &app, "alice", 1);
        sql(
            &s,
            &format!("UPDATE spaces SET is_default = 1, default_key = 'released' WHERE space_id = '{space}'"),
        );
        assert!(matches!(
            s.reassign_app(&app, "bob", false),
            Err(OrchestratorError::Conflict(_))
        ));
        assert_eq!(owner_of(&s, "apps", "app_id", &app), "alice");
    }

    #[test]
    fn minting_while_an_app_is_reassigned_never_leaves_a_key_of_the_wrong_owner() {
        let s = std::sync::Arc::new(store());
        people(&s);
        let app = shared(&s, "alice", "k");
        let minter = {
            let (s, app) = (s.clone(), app.clone());
            std::thread::spawn(move || {
                let mut minted = 0;
                for i in 0..200 {
                    match s.create_app_key("alice", &app, &format!("k{i}"), None, None) {
                        Ok(_) => minted += 1,
                        Err(OrchestratorError::NotFound(_)) => break,
                        Err(OrchestratorError::Conflict(_)) => {
                            // The cap: free a slot as the owner would.
                            let keys = s.list_app_keys("alice", &app).unwrap();
                            if let Some(k) = keys.iter().find(|k| k.revoked_at.is_none()) {
                                // The App may have moved since the list: then the owner is done.
                                if s.revoke_api_key_for_owner(&k.key_id, "alice").is_err() {
                                    break;
                                }
                            }
                        }
                        Err(e) => panic!("{e}"),
                    }
                }
                minted
            })
        };
        std::thread::sleep(std::time::Duration::from_millis(5));
        s.reassign_app(&app, "bob", false).unwrap();
        let minted = minter.join().unwrap();
        assert!(minted > 0);
        let wrong = count(
            &s,
            &format!(
                "SELECT COUNT(*) FROM api_keys k JOIN apps a ON a.app_id = k.target_id \
                 WHERE k.target_id = '{app}' AND k.owner_user_id <> a.owner_user_id"
            ),
        );
        assert_eq!(wrong, 0);
    }
}
