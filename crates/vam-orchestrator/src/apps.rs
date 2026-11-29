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
        CREATE TABLE IF NOT EXISTS app_create_keys (
            owner_user_id TEXT NOT NULL,
            idempotency_key TEXT NOT NULL,
            app_id TEXT NOT NULL REFERENCES apps(app_id),
            PRIMARY KEY (owner_user_id, idempotency_key)
        );
        ",
    )?;
    Ok(())
}

fn now() -> i64 {
    crate::catalog::unix_timestamp()
}

fn not_found_app() -> OrchestratorError {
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

fn get_app_in(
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
    fn apps_conn(&self) -> Result<std::sync::MutexGuard<'_, Connection>, OrchestratorError> {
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
    ) -> Result<(ApiKeyRecord, String), OrchestratorError> {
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
        let scopes: Vec<&str> = APP_KEY_CAPABILITIES.iter().map(|(c, _)| *c).collect();
        let scopes_json =
            serde_json::to_string(&scopes).map_err(|e| OrchestratorError::Core(e.to_string()))?;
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
                "UPDATE spaces SET owner_user_id = ?1 WHERE app_id = ?2",
                params![target, app_id],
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
}
