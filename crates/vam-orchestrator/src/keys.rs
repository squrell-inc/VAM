use crate::error::OrchestratorError;
use crate::users::UserRole;
use crate::workflow::SqliteWorkflowStore;
use rusqlite::{params, OptionalExtension};
use sha2::{Digest, Sha256};

/// Superuser scope: mint/list/revoke API keys. Operator/bootstrap only.
pub const KEYS_ADMIN_SCOPE: &str = "keys:admin";

/// Operator-only scope for HSP broker admission (install / replace) and the
/// node model allowlist (`PUT /v1/node/allowed-models`).
/// Distinct from `catalog:write` so a publisher cannot install a host-side broker
/// or publish which models the node may run.
pub const BROKERS_ADMIN_SCOPE: &str = "brokers:admin";

/// Org-admin (and operator) scope for user-management APIs.
/// Distinct from `catalog:write`. Publish-right grant/revoke and catalog
/// ownership reassignment are Phase 7; user CRUD, per-user keys, and
/// org-scope secret write/list/delete are Phase 8. Catalog list/get use a
/// wider predicate when this scope is present (`GET /v1/agents` and
/// `GET /v1/skills/packages`). List/get themselves require `runs:write` or
/// `catalog:write`, not `users:admin`.
pub const USERS_ADMIN_SCOPE: &str = "users:admin";

/// Publisher (and above) scope for the catalog release path.
/// Distinct from `catalog:write` — catalog write does not imply this.
/// Live role is the source of truth so org-admin revoke sticks.
pub const PUBLISH_GRANT_SCOPE: &str = "publish:grant";

/// Scope that lets a caller without `catalog:write` save and edit its own draft agents
/// (`PUT /v1/agents`, `PUT /v1/agents/{urn}/permissions`), under the restricted rules of
/// [`crate::member_draft`]. It opens no other route.
pub const AGENTS_DRAFT_SCOPE: &str = "agents:draft";

/// Scopes added to the role defaults after the `scope_mode` backfill shipped. A key stored
/// with the role's defaults minus these is a default key minted before the scope existed.
const SCOPES_ADDED_AFTER_BACKFILL: &[&str] = &[AGENTS_DRAFT_SCOPE];

/// Scopes tenants must never receive. Bootstrap/operator keys keep them.
pub const OPERATOR_ONLY_SCOPES: &[&str] = &[KEYS_ADMIN_SCOPE, BROKERS_ADMIN_SCOPE];

pub const BOOTSTRAP_SCOPES: &[&str] = &[
    KEYS_ADMIN_SCOPE,
    "catalog:write",
    AGENTS_DRAFT_SCOPE,
    BROKERS_ADMIN_SCOPE,
    USERS_ADMIN_SCOPE,
    PUBLISH_GRANT_SCOPE,
    "sessions:write",
    "runs:write",
    "approvals:write",
    "notifications:read",
    "notifications:write",
    "node:read",
    "secrets:write",
];

/// Default scopes for [`UserRole::OrgAdmin`] (no node master / broker admission).
pub const ORG_ADMIN_SCOPES: &[&str] = &[
    USERS_ADMIN_SCOPE,
    "catalog:write",
    AGENTS_DRAFT_SCOPE,
    PUBLISH_GRANT_SCOPE,
    "sessions:write",
    "runs:write",
    "approvals:write",
    "notifications:read",
    "notifications:write",
    "node:read",
    "secrets:write",
];

/// Default scopes for [`UserRole::Publisher`].
pub const PUBLISHER_SCOPES: &[&str] = &[
    "catalog:write",
    AGENTS_DRAFT_SCOPE,
    PUBLISH_GRANT_SCOPE,
    "sessions:write",
    "runs:write",
    "approvals:write",
    "notifications:read",
    "notifications:write",
    "node:read",
    "secrets:write",
];

/// Default scopes for [`UserRole::Member`]. No catalog publish or user admin; `agents:draft`
/// lets a member save their own draft agents from released parts.
pub const MEMBER_SCOPES: &[&str] = &[
    AGENTS_DRAFT_SCOPE,
    "sessions:write",
    "runs:write",
    "approvals:write",
    "notifications:read",
    "notifications:write",
    "node:read",
    "secrets:write",
];

/// True for scopes reserved to the bootstrap/operator key.
pub fn is_operator_only_scope(scope: &str) -> bool {
    OPERATOR_ONLY_SCOPES.contains(&scope)
}

/// Role → default scopes. Operator keeps node / secrets master / broker /
/// `keys:admin`. `catalog:write` never implies `publish:grant`.
pub fn default_scopes_for_role(role: UserRole) -> Vec<String> {
    let scopes = match role {
        UserRole::Operator => BOOTSTRAP_SCOPES,
        UserRole::OrgAdmin => ORG_ADMIN_SCOPES,
        UserRole::Publisher => PUBLISHER_SCOPES,
        UserRole::Member => MEMBER_SCOPES,
    };
    scopes.iter().map(|s| (*s).to_string()).collect()
}

/// Default scopes for a newly minted key bound to `owner_user_id`.
///
/// Unknown owners are treated as members. Prefer [`default_scopes_for_role`]
/// when the persisted role is available.
pub fn default_scopes_for_owner(owner_user_id: &str) -> Vec<String> {
    let role = if owner_user_id == crate::users::OPERATOR_USER_ID {
        UserRole::Operator
    } else {
        UserRole::Member
    };
    default_scopes_for_role(role)
}

/// Resolve requested scopes for a key bound to `role`.
///
/// Empty `requested` uses [`default_scopes_for_role`]. Non-operators never
/// receive `keys:admin` or `brokers:admin` even if the caller asked for them.
pub fn sanitize_scopes_for_role(role: UserRole, requested: &[String]) -> Vec<String> {
    let source = if requested.is_empty() {
        default_scopes_for_role(role)
    } else {
        requested.to_vec()
    };
    if role == UserRole::Operator {
        return source;
    }
    source
        .into_iter()
        .filter(|scope| !is_operator_only_scope(scope))
        .collect()
}

/// Resolve requested scopes for a key bound to `owner_user_id`.
///
/// Empty `requested` uses [`default_scopes_for_owner`]. Tenant owners never
/// receive operator-only scopes even if the caller asked for them.
pub fn sanitize_scopes_for_owner(owner_user_id: &str, requested: &[String]) -> Vec<String> {
    let role = if owner_user_id == crate::users::OPERATOR_USER_ID {
        UserRole::Operator
    } else {
        UserRole::Member
    };
    sanitize_scopes_for_role(role, requested)
}

/// How a key's scopes relate to its owner's live role (`api_keys.scope_mode`).
///
/// `Role`: minted with no scope list; the key follows the live role's defaults both ways.
/// `Explicit`: minted with a list; the key never exceeds that list or the live role.
/// The narrower `Explicit` is the default, for rows written by code that does not set it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ScopeMode {
    Role,
    #[default]
    Explicit,
}

impl ScopeMode {
    pub fn as_str(self) -> &'static str {
        match self {
            ScopeMode::Role => "role",
            ScopeMode::Explicit => "explicit",
        }
    }

    /// Lenient read: anything but `role` is `explicit` (the narrower).
    pub fn from_db(value: &str) -> Self {
        if value == "role" {
            ScopeMode::Role
        } else {
            ScopeMode::Explicit
        }
    }

    /// Mint rule: no scope list requested is `role`, any list is `explicit`.
    pub fn for_requested(requested: &[String]) -> Self {
        if requested.is_empty() {
            ScopeMode::Role
        } else {
            ScopeMode::Explicit
        }
    }
}

/// The scopes an `http` API key carries on a request, given its owner's live `role`
/// (an unknown owner is passed as `Member`). The only place a stored scope list becomes an
/// effective one; [`SqliteWorkflowStore::authenticate_api_key`] is its only caller.
///
/// - The bootstrap key and any key whose owner is an Operator keep their stored scopes.
/// - `Role` mode: the live role's defaults.
/// - `Explicit` mode: the stored list intersected with the live role's defaults.
///
/// A non-operator result is always inside `default_scopes_for_role(role)`, which holds no
/// `keys:admin` or `brokers:admin`, so operator-only scopes never reach a tenant by any path.
pub fn effective_scopes(record: &ApiKeyRecord, role: UserRole) -> Vec<String> {
    if crate::owner::is_bootstrap_key(&record.key_id) || role == UserRole::Operator {
        return record.scopes.clone();
    }
    let defaults = default_scopes_for_role(role);
    match record.scope_mode {
        ScopeMode::Role => defaults,
        ScopeMode::Explicit => record
            .scopes
            .iter()
            .filter(|s| defaults.contains(s))
            .cloned()
            .collect(),
    }
}

/// `api_keys.target_kind` of an App key: an `http` key bound to one shared App.
pub const TARGET_KIND_APP: &str = "app";

/// `api_keys.issued_via` of an App key.
pub const ISSUED_VIA_APP: &str = "app";

/// The capabilities an App key can hold, each with the base scope the owner's live role must
/// still hold for the capability to survive (`(capability, base scope)`).
pub const APP_KEY_CAPABILITIES: &[(&str, &str)] = &[
    ("runs:start", "runs:write"),
    ("spaces:create", "sessions:write"),
    ("spaces:read", "sessions:write"),
];

/// The scopes an App key carries on a request, given its owner's live `role`.
///
/// Not [`effective_scopes`]: this ignores `scope_mode` and never takes the operator branch, so
/// a row that says `role` or belongs to an operator still ends with capabilities only. A stored
/// scope is kept iff it is one of [`APP_KEY_CAPABILITIES`] and the role still holds its base
/// scope; `users:admin`, `keys:admin` and every unknown name are dropped even when stored.
/// Order follows the capability table; duplicates collapse.
pub fn app_key_scopes(record: &ApiKeyRecord, role: UserRole) -> Vec<String> {
    app_key_scopes_within(record, &default_scopes_for_role(role))
}

/// [`app_key_scopes`] against an explicit list of the scopes the owner's role holds.
fn app_key_scopes_within(record: &ApiKeyRecord, role_scopes: &[String]) -> Vec<String> {
    APP_KEY_CAPABILITIES
        .iter()
        .filter(|(capability, base)| {
            record.scopes.iter().any(|s| s == capability) && role_scopes.iter().any(|d| d == base)
        })
        .map(|(capability, _)| (*capability).to_string())
        .collect()
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ApiKeyRecord {
    pub key_id: String,
    pub name: String,
    pub sha256_secret: String,
    pub principal: String,
    pub scopes: Vec<String>,
    pub created_at: i64,
    pub last_used_at: Option<i64>,
    pub revoked_at: Option<i64>,
    /// FK to `users.user_id`. List/get/revoke filter on this unless `keys:admin`.
    pub owner_user_id: String,
    /// Credential fields (E5). NULL `holder` reads as `http`; see [`ApiKeyRecord::holder`].
    pub holder: Option<String>,
    pub target_kind: Option<String>,
    pub target_id: Option<String>,
    pub constraints_json: Option<String>,
    pub issued_via: Option<String>,
    pub external_ref: Option<String>,
    pub expires_at: Option<i64>,
    pub source_run_id: Option<String>,
    pub tool_name: Option<String>,
    /// `role` or `explicit`; see [`ScopeMode`]. Applied by [`effective_scopes`] at authentication.
    pub scope_mode: ScopeMode,
}

impl ApiKeyRecord {
    /// The holder; NULL or empty reads as `http` (every key minted before grants).
    pub fn holder(&self) -> &str {
        match self.holder.as_deref() {
            None | Some("") => HOLDER_HTTP,
            Some(h) => h,
        }
    }

    pub fn is_http(&self) -> bool {
        self.holder() == HOLDER_HTTP
    }
}

/// Holder of every user-minted API key and session-style bearer.
pub const HOLDER_HTTP: &str = "http";

/// Prefix of the full grant token: `vam_rg_<grant_id>.<secret>`.
pub const GRANT_TOKEN_PREFIX: &str = "vam_rg_";

macro_rules! key_cols {
    () => {
        "key_id, name, sha256_secret, principal, scopes, created_at, last_used_at, revoked_at, \
         owner_user_id, holder, target_kind, target_id, constraints_json, issued_via, \
         external_ref, expires_at, source_run_id, tool_name, scope_mode"
    };
}
pub(crate) use key_cols;

/// How the caller proved identity. Session tokens stamp the logged-in user;
/// API keys stamp `api_keys.owner_user_id` (bootstrap stays `operator`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AuthSource {
    ApiKey,
    Session,
}

#[derive(Debug, Clone)]
pub struct AuthenticatedKey {
    pub record: ApiKeyRecord,
    pub source: AuthSource,
    /// Persisted role of the bound user. Isolation filters attach to this.
    pub role: UserRole,
}

/// Which `api_keys` rows a listing returns.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeyKind {
    /// Rows held by `http` (every key before grants). The default listing.
    Http,
    /// Rows held by a broker.
    Grants,
    All,
}

pub fn hash_api_key_secret(secret: &str) -> String {
    format!("{:x}", Sha256::digest(secret.as_bytes()))
}

/// Prefix of every minted API key secret. The `dev` segment is historical and
/// kept so existing parsers, redaction rules and docs keep matching.
const API_KEY_SECRET_PREFIX: &str = "vam_sk_dev_";

/// Random bytes in a minted secret (256 bits), hex encoded to twice this length.
const API_KEY_SECRET_BYTES: usize = 32;

/// Nullable `api_keys` columns added for credentials held by something other than HTTP.
const CREDENTIAL_COLUMNS: &[(&str, &str)] = &[
    ("holder", "TEXT"),
    ("target_kind", "TEXT"),
    ("target_id", "TEXT"),
    ("constraints_json", "TEXT"),
    ("issued_via", "TEXT"),
    ("external_ref", "TEXT"),
    ("expires_at", "INTEGER"),
    ("source_run_id", "TEXT"),
    ("tool_name", "TEXT"),
];

/// Mints an API key secret: `vam_sk_dev_` followed by 32 bytes from the OS
/// CSPRNG, hex encoded (64 chars). Only the SHA-256 of the secret is stored.
pub fn mint_api_key_secret() -> String {
    use rand::RngCore;
    use std::fmt::Write as _;
    let mut bytes = [0u8; API_KEY_SECRET_BYTES];
    // `OsRng` panics rather than returning weak bytes if the OS source fails,
    // which is the right failure for a credential (same as `signing.rs`).
    rand::rngs::OsRng.fill_bytes(&mut bytes);
    let mut secret = String::with_capacity(API_KEY_SECRET_PREFIX.len() + bytes.len() * 2);
    secret.push_str(API_KEY_SECRET_PREFIX);
    for b in bytes {
        let _ = write!(secret, "{b:02x}");
    }
    secret
}

impl SqliteWorkflowStore {
    pub fn initialize_api_keys_schema(&self) -> Result<(), OrchestratorError> {
        let connection = self
            .connection
            .lock()
            .map_err(|_| OrchestratorError::StorageUnavailable)?;
        connection.execute_batch(
            "
            CREATE TABLE IF NOT EXISTS api_keys (
                key_id TEXT PRIMARY KEY NOT NULL,
                name TEXT NOT NULL,
                sha256_secret TEXT NOT NULL UNIQUE,
                principal TEXT NOT NULL,
                scopes TEXT NOT NULL,
                created_at INTEGER NOT NULL,
                last_used_at INTEGER,
                revoked_at INTEGER
            );
            CREATE INDEX IF NOT EXISTS idx_api_keys_principal ON api_keys(principal);
            ",
        )?;
        // Credential columns (E5). Nullable, no default: an old row reads as holder `http`.
        let mut have = std::collections::HashSet::new();
        {
            let mut stmt = connection.prepare("PRAGMA table_info(api_keys)")?;
            let names = stmt.query_map([], |r| r.get::<_, String>(1))?;
            for n in names {
                have.insert(n?);
            }
        }
        for (col, ty) in CREDENTIAL_COLUMNS {
            if !have.contains(*col) {
                connection.execute_batch(&format!("ALTER TABLE api_keys ADD COLUMN {col} {ty}"))?;
            }
        }
        // `scope_mode`: added once, with its backfill, in one transaction. Gating on the
        // column's absence makes the backfill run exactly once: a later start never
        // reclassifies a key minted `explicit` whose list happens to equal a role's defaults.
        if !have.contains("scope_mode") {
            let tx = connection.unchecked_transaction()?;
            tx.execute_batch(
                "ALTER TABLE api_keys ADD COLUMN scope_mode TEXT NOT NULL DEFAULT 'explicit'
                 CHECK (scope_mode IN ('role', 'explicit'))",
            )?;
            backfill_scope_mode(&tx, have.contains("owner_user_id"))?;
            tx.commit()?;
        }
        // App keys are found by their target (list, cap, deactivate, reassign).
        connection.execute_batch(
            "CREATE INDEX IF NOT EXISTS idx_api_keys_target ON api_keys(target_kind, target_id) \
             WHERE target_kind IS NOT NULL",
        )?;
        Ok(())
    }

    pub fn api_key_count(&self) -> Result<usize, OrchestratorError> {
        let connection = self
            .connection
            .lock()
            .map_err(|_| OrchestratorError::StorageUnavailable)?;
        let count: i64 =
            connection.query_row("SELECT COUNT(*) FROM api_keys", [], |row| row.get(0))?;
        Ok(count as usize)
    }

    pub fn create_api_key(
        &self,
        key_id: &str,
        name: &str,
        secret: &str,
        principal: &str,
        scopes: &[String],
    ) -> Result<ApiKeyRecord, OrchestratorError> {
        let owner = crate::owner::owner_user_id_for_key(key_id, principal);
        self.create_api_key_owned(key_id, name, secret, principal, scopes, owner)
    }

    /// Mints an `explicit` key (the narrower mode). Mint routes use
    /// [`Self::create_api_key_owned_with_mode`].
    pub fn create_api_key_owned(
        &self,
        key_id: &str,
        name: &str,
        secret: &str,
        principal: &str,
        scopes: &[String],
        owner_user_id: &str,
    ) -> Result<ApiKeyRecord, OrchestratorError> {
        self.create_api_key_owned_with_mode(
            key_id,
            name,
            secret,
            principal,
            scopes,
            owner_user_id,
            ScopeMode::Explicit,
        )
    }

    #[allow(clippy::too_many_arguments)] // the mint fields plus the mode; a struct adds nothing
    pub fn create_api_key_owned_with_mode(
        &self,
        key_id: &str,
        name: &str,
        secret: &str,
        principal: &str,
        scopes: &[String],
        owner_user_id: &str,
        scope_mode: ScopeMode,
    ) -> Result<ApiKeyRecord, OrchestratorError> {
        let connection = self
            .connection
            .lock()
            .map_err(|_| OrchestratorError::StorageUnavailable)?;
        let now = unix_timestamp();
        let hash = hash_api_key_secret(secret);
        let scopes_json =
            serde_json::to_string(scopes).map_err(|e| OrchestratorError::Core(e.to_string()))?;
        let owner = crate::owner::resolved_owner(owner_user_id).to_string();
        connection.execute(
            "INSERT INTO api_keys (key_id, name, sha256_secret, principal, scopes, created_at, owner_user_id, scope_mode)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
            params![
                key_id,
                name,
                hash,
                principal,
                scopes_json,
                now,
                owner,
                scope_mode.as_str()
            ],
        )?;
        Ok(ApiKeyRecord {
            key_id: key_id.to_string(),
            name: name.to_string(),
            sha256_secret: hash,
            principal: principal.to_string(),
            scopes: scopes.to_vec(),
            created_at: now,
            last_used_at: None,
            revoked_at: None,
            owner_user_id: owner,
            scope_mode,
            ..Default::default()
        })
    }

    pub fn list_api_keys(&self) -> Result<Vec<ApiKeyRecord>, OrchestratorError> {
        self.list_api_keys_filtered(None)
    }

    /// Keys owned by `owner_user_id` (`idx_api_keys_owner_user_id`).
    pub fn list_api_keys_for_owner(
        &self,
        owner_user_id: &str,
    ) -> Result<Vec<ApiKeyRecord>, OrchestratorError> {
        self.list_api_keys_filtered(Some(crate::owner::resolved_owner(owner_user_id)))
    }

    fn list_api_keys_filtered(
        &self,
        owner_user_id: Option<&str>,
    ) -> Result<Vec<ApiKeyRecord>, OrchestratorError> {
        match owner_user_id {
            Some(owner) => self.list_keys_of_kind(owner, false, KeyKind::Http),
            None => self.list_keys_of_kind("", true, KeyKind::Http),
        }
    }

    /// Keys of `kind` visible to `owner_user_id`. `http_admin` (`keys:admin`) widens only the
    /// `http` rows to every owner; grant rows are owner-scoped for every role.
    pub fn list_keys_of_kind(
        &self,
        owner_user_id: &str,
        http_admin: bool,
        kind: KeyKind,
    ) -> Result<Vec<ApiKeyRecord>, OrchestratorError> {
        let owner = crate::owner::resolved_owner(owner_user_id).to_string();
        let http = if http_admin {
            // `?1` is bound on every listing; the admin form uses it only to keep it referenced.
            "((holder IS NULL OR holder IN ('', 'http')) AND ?1 IS NOT NULL)"
        } else {
            "((holder IS NULL OR holder IN ('', 'http')) AND owner_user_id = ?1)"
        };
        // Action handles (issued_via 'notification') are internal to the notification path: not listed.
        let grants = "(holder IS NOT NULL AND holder NOT IN ('', 'http') AND owner_user_id = ?1
            AND COALESCE(issued_via, '') <> 'notification')";
        let clause = match kind {
            KeyKind::Http => http.to_string(),
            KeyKind::Grants => grants.to_string(),
            KeyKind::All => format!("({http} OR {grants})"),
        };
        let connection = self
            .connection
            .lock()
            .map_err(|_| OrchestratorError::StorageUnavailable)?;
        let sql = format!(
            "SELECT {} FROM api_keys WHERE {clause} ORDER BY created_at ASC, key_id ASC",
            key_cols!()
        );
        let mut stmt = connection.prepare(&sql)?;
        let rows = stmt.query_map([owner], parse_api_key_row)?;
        rows.collect::<Result<Vec<_>, _>>()
            .map_err(OrchestratorError::Database)
    }

    pub fn get_api_key(&self, key_id: &str) -> Result<ApiKeyRecord, OrchestratorError> {
        self.get_api_key_filtered(key_id, None)
    }

    /// Get a key owned by `owner_user_id`. Missing or foreign → NotFound
    /// (same message; no existence leak).
    pub fn get_api_key_for_owner(
        &self,
        key_id: &str,
        owner_user_id: &str,
    ) -> Result<ApiKeyRecord, OrchestratorError> {
        self.get_api_key_filtered(key_id, Some(crate::owner::resolved_owner(owner_user_id)))
    }

    fn get_api_key_filtered(
        &self,
        key_id: &str,
        owner_user_id: Option<&str>,
    ) -> Result<ApiKeyRecord, OrchestratorError> {
        let connection = self
            .connection
            .lock()
            .map_err(|_| OrchestratorError::StorageUnavailable)?;
        let missing = || OrchestratorError::NotFound(format!("API key '{key_id}' not found"));
        let result = if let Some(owner) = owner_user_id {
            connection.query_row(
                concat!(
                    "SELECT ",
                    key_cols!(),
                    "
                 FROM api_keys WHERE key_id = ?1 AND owner_user_id = ?2"
                ),
                params![key_id, owner],
                parse_api_key_row,
            )
        } else {
            connection.query_row(
                concat!(
                    "SELECT ",
                    key_cols!(),
                    "
                 FROM api_keys WHERE key_id = ?1 AND (holder IS NULL OR holder IN ('', 'http'))"
                ),
                [key_id],
                parse_api_key_row,
            )
        };
        result.map_err(|e| {
            if e == rusqlite::Error::QueryReturnedNoRows {
                missing()
            } else {
                OrchestratorError::Database(e)
            }
        })
    }

    pub fn revoke_api_key(&self, key_id: &str) -> Result<ApiKeyRecord, OrchestratorError> {
        self.revoke_api_key_filtered(key_id, None)
    }

    /// Revoke a key owned by `owner_user_id`. Missing or foreign → NotFound.
    pub fn revoke_api_key_for_owner(
        &self,
        key_id: &str,
        owner_user_id: &str,
    ) -> Result<ApiKeyRecord, OrchestratorError> {
        self.revoke_api_key_filtered(key_id, Some(crate::owner::resolved_owner(owner_user_id)))
    }

    fn revoke_api_key_filtered(
        &self,
        key_id: &str,
        owner_user_id: Option<&str>,
    ) -> Result<ApiKeyRecord, OrchestratorError> {
        let guard = self
            .connection
            .lock()
            .map_err(|_| OrchestratorError::StorageUnavailable)?;
        let now = unix_timestamp();
        let tx = guard.unchecked_transaction()?;
        let connection = &tx;
        let changed = if let Some(owner) = owner_user_id {
            connection.execute(
                "UPDATE api_keys SET revoked_at = ?1
                 WHERE key_id = ?2 AND owner_user_id = ?3 AND revoked_at IS NULL",
                params![now, key_id, owner],
            )?
        } else {
            connection.execute(
                "UPDATE api_keys SET revoked_at = ?1 WHERE key_id = ?2 AND revoked_at IS NULL
                 AND (holder IS NULL OR holder IN ('', 'http'))",
                params![now, key_id],
            )?
        };
        if changed == 0 {
            return Err(OrchestratorError::NotFound(format!(
                "API key '{key_id}' not found or already revoked"
            )));
        }
        // A revoked grant has nothing left to renew: its `grant.expiring` record is acted.
        crate::notifications::resolve_grant_expiring(connection, key_id, "acted")?;
        tx.commit()?;
        drop(guard);
        self.get_api_key_filtered(key_id, owner_user_id)
    }

    /// Revoke for a caller. `keys:admin` reaches every `http` key; a grant is revoked only by
    /// its owner, whatever the caller's role. A foreign grant is NotFound, like a missing key.
    pub fn revoke_api_key_as(
        &self,
        key_id: &str,
        owner_user_id: &str,
        keys_admin: bool,
    ) -> Result<ApiKeyRecord, OrchestratorError> {
        if keys_admin {
            match self.revoke_api_key(key_id) {
                Err(OrchestratorError::NotFound(_)) => {}
                other => return other,
            }
        }
        self.revoke_api_key_for_owner(key_id, owner_user_id)
    }

    /// Revoke every live API key owned by `owner_user_id`. Used on deactivate.
    pub fn revoke_api_keys_for_owner(&self, owner_user_id: &str) -> Result<u64, OrchestratorError> {
        let owner = crate::owner::resolved_owner(owner_user_id);
        let connection = self
            .connection
            .lock()
            .map_err(|_| OrchestratorError::StorageUnavailable)?;
        let now = unix_timestamp();
        let tx = connection.unchecked_transaction()?;
        let ids: Vec<String> = {
            let mut stmt = tx.prepare(
                "SELECT key_id FROM api_keys WHERE owner_user_id = ?1 AND revoked_at IS NULL",
            )?;
            let rows = stmt
                .query_map([owner], |r| r.get(0))?
                .collect::<Result<Vec<_>, _>>()?;
            rows
        };
        let changed = tx.execute(
            "UPDATE api_keys SET revoked_at = ?1
             WHERE owner_user_id = ?2 AND revoked_at IS NULL",
            params![now, owner],
        )?;
        for id in &ids {
            crate::notifications::resolve_grant_expiring(&tx, id, "acted")?;
        }
        tx.commit()?;
        Ok(changed as u64)
    }

    pub fn authenticate_bearer(&self, secret: &str) -> Result<AuthenticatedKey, OrchestratorError> {
        // A grant is not an HTTP credential: the full token is refused before any lookup.
        if secret.starts_with(GRANT_TOKEN_PREFIX) {
            return Err(OrchestratorError::Unauthenticated);
        }
        match self.authenticate_api_key(secret) {
            Ok(key) => Ok(key),
            Err(OrchestratorError::Unauthenticated) => self.authenticate_session_bearer(secret),
            Err(e) => Err(e),
        }
    }

    fn authenticate_api_key(&self, secret: &str) -> Result<AuthenticatedKey, OrchestratorError> {
        let hash = hash_api_key_secret(secret);
        let connection = self
            .connection
            .lock()
            .map_err(|_| OrchestratorError::StorageUnavailable)?;
        let mut record = connection
            .query_row(
                concat!(
                    "SELECT ",
                    key_cols!(),
                    "
                 FROM api_keys WHERE sha256_secret = ?1"
                ),
                [hash],
                parse_api_key_row,
            )
            .optional()?
            .ok_or(OrchestratorError::Unauthenticated)?;

        // A bare grant secret hashes to a grant row: refuse every non-`http` holder here,
        // before the revoked check (no 403 that confirms the secret) and before any write.
        if !record.is_http() {
            return Err(OrchestratorError::Unauthenticated);
        }

        if record.revoked_at.is_some() {
            return Err(OrchestratorError::PermissionDenied(
                "API key has been revoked".to_string(),
            ));
        }

        let now = unix_timestamp();
        // No expiry (NULL) never expires; an expiry that has come is refused, as a grant's is.
        if record.expires_at.is_some_and(|at| at <= now) {
            return Err(OrchestratorError::PermissionDenied(
                "API key has expired".to_string(),
            ));
        }

        // The target decides what kind of key this is. Exact match only: anything that is not
        // empty and not exactly `app` is a key this code does not know, and fails closed.
        let is_app_key = match record.target_kind.as_deref() {
            None | Some("") => false,
            Some(TARGET_KIND_APP) => {
                check_app_key_target(&connection, &record)?;
                true
            }
            Some(_) => return Err(OrchestratorError::Unauthenticated),
        };

        // Every refusal above comes before this write: a refused key does not look used.
        connection.execute(
            "UPDATE api_keys SET last_used_at = ?1 WHERE key_id = ?2",
            params![now, record.key_id],
        )?;
        drop(connection);

        let role = match self.get_user(&record.owner_user_id) {
            Ok(user) => {
                crate::users::reject_deactivated_user(&user)?;
                user.role
            }
            // An App cannot belong to a user that does not exist.
            Err(OrchestratorError::NotFound(_)) if is_app_key => {
                return Err(OrchestratorError::PermissionDenied(
                    "the owner of this App key does not exist".to_string(),
                ))
            }
            Err(OrchestratorError::NotFound(_)) => UserRole::Member,
            Err(e) => return Err(e),
        };

        // The one place a stored scope list becomes the caller's effective scopes. An App key
        // never takes the role or operator branches of `effective_scopes`.
        record.scopes = if is_app_key {
            app_key_scopes(&record, role)
        } else {
            effective_scopes(&record, role)
        };

        Ok(AuthenticatedKey {
            record,
            source: AuthSource::ApiKey,
            role,
        })
    }
}

/// The checks that tie an App key to its App, on the connection the caller already holds: the
/// target has the App id shape and names an `apps` row that is shared, active and owned by the
/// key's owner. Any other state is a 403, never a pass.
fn check_app_key_target(
    connection: &rusqlite::Connection,
    record: &ApiKeyRecord,
) -> Result<(), OrchestratorError> {
    let mismatch = || OrchestratorError::PermissionDenied("API key does not match an App".into());
    let target = record.target_id.as_deref().unwrap_or_default();
    if !crate::spaces::has_id_shape(target, crate::apps::APP_PREFIX) {
        return Err(mismatch());
    }
    let row: Option<(String, Option<i64>, String)> = connection
        .query_row(
            "SELECT kind, deactivated_at, owner_user_id FROM apps WHERE app_id = ?1",
            [target],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .optional()?;
    let Some((kind, deactivated_at, app_owner)) = row else {
        return Err(mismatch());
    };
    if kind != "shared" {
        return Err(mismatch());
    }
    if deactivated_at.is_some() {
        return Err(OrchestratorError::PermissionDenied(
            "the App of this key is deactivated".into(),
        ));
    }
    if app_owner != record.owner_user_id {
        return Err(OrchestratorError::PermissionDenied(
            "the App of this key belongs to another owner".into(),
        ));
    }
    Ok(())
}

/// One-shot backfill of `api_keys.scope_mode` (locked decision 2): an `http` key is `role`
/// when its stored list equals, as a set, the defaults of its owner's CURRENT role, with or
/// without the scopes in [`SCOPES_ADDED_AFTER_BACKFILL`]; every
/// other row keeps the column default `explicit`. A missing owner column (a database older
/// than owner stamps) reads as `local`, and `bootstrap` as the operator, like the stamps do.
fn backfill_scope_mode(
    connection: &rusqlite::Connection,
    has_owner_column: bool,
) -> Result<(), OrchestratorError> {
    let owner_expr = if has_owner_column {
        "owner_user_id"
    } else {
        "NULL"
    };
    let rows: Vec<(String, String, Option<String>)> = {
        let mut stmt = connection.prepare(&format!(
            "SELECT key_id, scopes, {owner_expr} FROM api_keys
             WHERE holder IS NULL OR holder IN ('', 'http')"
        ))?;
        let rows = stmt
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
            .collect::<Result<Vec<_>, _>>()?;
        rows
    };
    let mut roles = std::collections::HashMap::new();
    {
        let mut stmt = connection.prepare("SELECT user_id, role FROM users")?;
        let users = stmt
            .query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?
            .collect::<Result<Vec<_>, _>>()?;
        for (user_id, role) in users {
            roles.insert(user_id, UserRole::from_db(&role));
        }
    }
    for (key_id, scopes_json, owner) in rows {
        let Ok(stored) = serde_json::from_str::<Vec<String>>(&scopes_json) else {
            continue;
        };
        let owner = match owner.as_deref() {
            Some(o) if !o.is_empty() => o,
            _ if crate::owner::is_bootstrap_key(&key_id) => crate::users::OPERATOR_USER_ID,
            _ => crate::users::LOCAL_USER_ID,
        };
        let role = roles.get(owner).copied().unwrap_or(UserRole::Member);
        let stored: std::collections::HashSet<String> = stored.into_iter().collect();
        let defaults: std::collections::HashSet<String> =
            default_scopes_for_role(role).into_iter().collect();
        // A key stored with the defaults minus a scope added later is a default key minted
        // before that scope existed: nobody could have narrowed away a scope that was not
        // there, and any real narrowing drops another scope and fails both comparisons.
        let pre_scope_defaults: std::collections::HashSet<String> = defaults
            .iter()
            .filter(|s| !SCOPES_ADDED_AFTER_BACKFILL.contains(&s.as_str()))
            .cloned()
            .collect();
        if stored == defaults || stored == pre_scope_defaults {
            connection.execute(
                "UPDATE api_keys SET scope_mode = 'role' WHERE key_id = ?1",
                [&key_id],
            )?;
        }
    }
    Ok(())
}

pub(crate) fn parse_api_key_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<ApiKeyRecord> {
    let scopes_json: String = row.get(4)?;
    let scopes: Vec<String> = serde_json::from_str(&scopes_json).unwrap_or_default();
    let owner_user_id: Option<String> = row.get(8)?;
    Ok(ApiKeyRecord {
        key_id: row.get(0)?,
        name: row.get(1)?,
        sha256_secret: row.get(2)?,
        principal: row.get(3)?,
        scopes,
        created_at: row.get(5)?,
        last_used_at: row.get(6)?,
        revoked_at: row.get(7)?,
        owner_user_id: owner_user_id.unwrap_or_else(|| crate::users::LOCAL_USER_ID.to_string()),
        holder: row.get(9)?,
        target_kind: row.get(10)?,
        target_id: row.get(11)?,
        constraints_json: row.get(12)?,
        issued_via: row.get(13)?,
        external_ref: row.get(14)?,
        expires_at: row.get(15)?,
        source_run_id: row.get(16)?,
        tool_name: row.get(17)?,
        scope_mode: ScopeMode::from_db(&row.get::<_, String>(18)?),
    })
}

fn unix_timestamp() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(i64::MAX)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::users::{UserRole, LOCAL_USER_ID, OPERATOR_USER_ID};

    #[test]
    fn minted_secrets_are_unique_prefixed_and_full_length() {
        let a = mint_api_key_secret();
        let b = mint_api_key_secret();
        assert_ne!(a, b);
        for s in [&a, &b] {
            let body = s.strip_prefix("vam_sk_dev_").expect("prefix");
            assert_eq!(body.len(), 64, "32 bytes hex encoded: {s}");
            assert!(body.bytes().all(|c| c.is_ascii_hexdigit()));
            assert!(s.starts_with("vam_sk_"));
        }
        // Many mints in one process never collide (the old time^pid^counter
        // scheme was only 64 bits and predictable).
        let set: std::collections::HashSet<_> = (0..1000).map(|_| mint_api_key_secret()).collect();
        assert_eq!(set.len(), 1000);
    }

    #[test]
    fn tenant_scopes_never_include_keys_admin() {
        let requested = vec![
            KEYS_ADMIN_SCOPE.to_string(),
            "node:read".to_string(),
            BROKERS_ADMIN_SCOPE.to_string(),
        ];
        let scopes = sanitize_scopes_for_owner(LOCAL_USER_ID, &requested);
        assert_eq!(scopes, vec!["node:read".to_string()]);
        assert!(!scopes.iter().any(|s| is_operator_only_scope(s)));
    }

    #[test]
    fn every_role_default_holds_agents_draft() {
        for role in [
            UserRole::Operator,
            UserRole::OrgAdmin,
            UserRole::Publisher,
            UserRole::Member,
        ] {
            assert!(
                default_scopes_for_role(role)
                    .iter()
                    .any(|s| s == AGENTS_DRAFT_SCOPE),
                "{role:?}"
            );
        }
        assert!(BOOTSTRAP_SCOPES.contains(&AGENTS_DRAFT_SCOPE));
        assert!(!is_operator_only_scope(AGENTS_DRAFT_SCOPE));
    }

    #[test]
    fn operator_scopes_keep_keys_admin() {
        let requested = vec![KEYS_ADMIN_SCOPE.to_string(), "node:read".to_string()];
        let scopes = sanitize_scopes_for_owner(OPERATOR_USER_ID, &requested);
        assert!(scopes.iter().any(|s| s == KEYS_ADMIN_SCOPE));
        assert!(scopes.iter().any(|s| s == "node:read"));
    }

    #[test]
    fn default_tenant_scopes_omit_operator_only() {
        let scopes = default_scopes_for_owner(LOCAL_USER_ID);
        assert!(!scopes.is_empty());
        assert!(!scopes.iter().any(|s| is_operator_only_scope(s)));
        assert!(scopes.iter().any(|s| s == "node:read"));
        assert!(!scopes.iter().any(|s| s == USERS_ADMIN_SCOPE));
        assert!(!scopes.iter().any(|s| s == PUBLISH_GRANT_SCOPE));
    }

    #[test]
    fn role_default_scopes_map_four_roles() {
        let operator = default_scopes_for_role(UserRole::Operator);
        assert!(operator.iter().any(|s| s == KEYS_ADMIN_SCOPE));
        assert!(operator.iter().any(|s| s == BROKERS_ADMIN_SCOPE));
        assert!(operator.iter().any(|s| s == USERS_ADMIN_SCOPE));
        assert!(operator.iter().any(|s| s == PUBLISH_GRANT_SCOPE));
        assert!(operator.iter().any(|s| s == "node:read"));
        assert!(operator.iter().any(|s| s == "secrets:write"));

        let org_admin = default_scopes_for_role(UserRole::OrgAdmin);
        assert!(org_admin.iter().any(|s| s == USERS_ADMIN_SCOPE));
        assert!(org_admin.iter().any(|s| s == PUBLISH_GRANT_SCOPE));
        assert!(org_admin.iter().any(|s| s == "node:read"));
        assert!(!org_admin.iter().any(|s| is_operator_only_scope(s)));

        let publisher = default_scopes_for_role(UserRole::Publisher);
        assert!(publisher.iter().any(|s| s == PUBLISH_GRANT_SCOPE));
        assert!(publisher.iter().any(|s| s == "catalog:write"));
        assert!(publisher.iter().any(|s| s == "node:read"));
        assert!(!publisher.iter().any(|s| s == USERS_ADMIN_SCOPE));
        assert!(!publisher.iter().any(|s| is_operator_only_scope(s)));

        let member = default_scopes_for_role(UserRole::Member);
        assert!(member.iter().any(|s| s == "sessions:write"));
        assert!(member.iter().any(|s| s == "node:read"));
        assert!(!member.iter().any(|s| s == "catalog:write"));
        assert!(!member.iter().any(|s| s == USERS_ADMIN_SCOPE));
        assert!(!member.iter().any(|s| s == PUBLISH_GRANT_SCOPE));
    }

    #[test]
    fn catalog_write_does_not_imply_publish_grant_on_role_defaults() {
        let member = default_scopes_for_role(UserRole::Member);
        assert!(!member.iter().any(|s| s == PUBLISH_GRANT_SCOPE));
        let requested = sanitize_scopes_for_role(UserRole::Member, &["catalog:write".to_string()]);
        assert_eq!(requested, vec!["catalog:write".to_string()]);
        assert!(!requested.iter().any(|s| s == PUBLISH_GRANT_SCOPE));
        // The stored list is kept on the row, but authentication caps it by the live role:
        // a member's effective scopes never include `catalog:write`.
        let stored = ApiKeyRecord {
            key_id: "key-m".to_string(),
            scopes: requested,
            scope_mode: ScopeMode::Explicit,
            ..Default::default()
        };
        let effective = effective_scopes(&stored, UserRole::Member);
        assert!(!effective.iter().any(|s| s == "catalog:write"));
        assert!(!effective.iter().any(|s| s == PUBLISH_GRANT_SCOPE));
    }

    #[test]
    fn mint_api_key_attaches_user_id() {
        let store = SqliteWorkflowStore::in_memory().expect("store");
        let secret = mint_api_key_secret();
        let scopes = sanitize_scopes_for_owner(LOCAL_USER_ID, &["node:read".to_string()]);
        let record = store
            .create_api_key_owned(
                "key-alice",
                "alice",
                &secret,
                "User::\"alice\"",
                &scopes,
                LOCAL_USER_ID,
            )
            .expect("mint");
        assert_eq!(record.owner_user_id, LOCAL_USER_ID);
        let listed = store
            .list_api_keys()
            .expect("list")
            .into_iter()
            .find(|k| k.key_id == "key-alice")
            .expect("found");
        assert_eq!(listed.owner_user_id, LOCAL_USER_ID);
        let auth = store.authenticate_bearer(&secret).expect("auth");
        assert_eq!(auth.record.owner_user_id, LOCAL_USER_ID);
        assert_eq!(auth.source, AuthSource::ApiKey);
        assert_eq!(auth.role, UserRole::Member);
    }

    #[test]
    fn keys_list_get_revoke_are_owner_scoped() {
        let store = SqliteWorkflowStore::in_memory().expect("store");
        store.create_user("alice", "alice").expect("alice user");
        store.create_user("bob", "bob").expect("bob user");
        let scopes = sanitize_scopes_for_owner("alice", &["node:read".to_string()]);
        store
            .create_api_key_owned(
                "alice-key",
                "alice",
                &mint_api_key_secret(),
                "User::\"alice\"",
                &scopes,
                "alice",
            )
            .expect("alice key");
        store
            .create_api_key_owned(
                "bob-key",
                "bob",
                &mint_api_key_secret(),
                "User::\"bob\"",
                &scopes,
                "bob",
            )
            .expect("bob key");

        let alice_list = store.list_api_keys_for_owner("alice").expect("alice list");
        assert_eq!(alice_list.len(), 1);
        assert_eq!(alice_list[0].key_id, "alice-key");
        assert!(store.get_api_key_for_owner("alice-key", "alice").is_ok());
        let foreign = store
            .get_api_key_for_owner("bob-key", "alice")
            .expect_err("alice must not get bob key");
        match foreign {
            OrchestratorError::NotFound(msg) => assert!(msg.contains("bob-key"), "{msg}"),
            other => panic!("expected NotFound, got {other}"),
        }
        let revoke_foreign = store
            .revoke_api_key_for_owner("bob-key", "alice")
            .expect_err("alice must not revoke bob key");
        match revoke_foreign {
            OrchestratorError::NotFound(msg) => assert!(msg.contains("bob-key"), "{msg}"),
            other => panic!("expected NotFound, got {other}"),
        }
        store
            .revoke_api_key_for_owner("alice-key", "alice")
            .expect("alice revokes own key");
        assert!(store
            .get_api_key_for_owner("alice-key", "alice")
            .expect("still visible to owner")
            .revoked_at
            .is_some());
    }

    // ---- scope_mode and effective scopes (member-draft-agents Phase 1) ----

    fn strs(list: &[&str]) -> Vec<String> {
        list.iter().map(|s| (*s).to_string()).collect()
    }

    fn rec(key_id: &str, scopes: Vec<String>, mode: ScopeMode) -> ApiKeyRecord {
        ApiKeyRecord {
            key_id: key_id.to_string(),
            scopes,
            scope_mode: mode,
            ..Default::default()
        }
    }

    fn has(scopes: &[String], scope: &str) -> bool {
        scopes.iter().any(|s| s == scope)
    }

    fn mint(
        store: &SqliteWorkflowStore,
        key_id: &str,
        owner: &str,
        scopes: &[String],
        mode: ScopeMode,
    ) -> String {
        let secret = mint_api_key_secret();
        store
            .create_api_key_owned_with_mode(
                key_id,
                key_id,
                &secret,
                "User::\"t\"",
                scopes,
                owner,
                mode,
            )
            .expect("mint");
        secret
    }

    #[test]
    fn effective_scopes_bootstrap_and_operator_keep_stored() {
        let stored = strs(&["keys:admin", "catalog:write", "node:read"]);
        for mode in [ScopeMode::Role, ScopeMode::Explicit] {
            // The bootstrap key, whatever role the lookup yields (even an unknown owner).
            let boot = rec(crate::owner::BOOTSTRAP_KEY_ID, stored.clone(), mode);
            assert_eq!(effective_scopes(&boot, UserRole::Member), stored);
            // Any key whose owner's live role is Operator.
            let op = rec("key-op", stored.clone(), mode);
            assert_eq!(effective_scopes(&op, UserRole::Operator), stored);
        }
    }

    #[test]
    fn effective_scopes_role_mode_follows_promotion_and_demotion() {
        let stored = default_scopes_for_role(UserRole::Member);
        let key = rec("key-a", stored, ScopeMode::Role);
        let member = effective_scopes(&key, UserRole::Member);
        assert!(!has(&member, "catalog:write"));
        let publisher = effective_scopes(&key, UserRole::Publisher);
        assert!(has(&publisher, "catalog:write") && has(&publisher, PUBLISH_GRANT_SCOPE));
        assert_eq!(publisher, default_scopes_for_role(UserRole::Publisher));
        let admin = effective_scopes(&key, UserRole::OrgAdmin);
        assert!(has(&admin, USERS_ADMIN_SCOPE));
        let demoted = effective_scopes(&key, UserRole::Member);
        assert_eq!(demoted, default_scopes_for_role(UserRole::Member));
    }

    #[test]
    fn effective_scopes_explicit_is_capped_and_never_widened() {
        let narrow = rec(
            "key-n",
            strs(&["sessions:write", "runs:write"]),
            ScopeMode::Explicit,
        );
        // Promotion never widens past the list.
        for role in [UserRole::Member, UserRole::Publisher, UserRole::OrgAdmin] {
            assert_eq!(
                effective_scopes(&narrow, role),
                strs(&["sessions:write", "runs:write"])
            );
        }
        // A list above the live role is capped by it, and regained on promotion.
        let above = rec(
            "key-x",
            strs(&["runs:write", "catalog:write"]),
            ScopeMode::Explicit,
        );
        assert_eq!(
            effective_scopes(&above, UserRole::Member),
            strs(&["runs:write"])
        );
        assert_eq!(
            effective_scopes(&above, UserRole::Publisher),
            strs(&["runs:write", "catalog:write"])
        );
        // Demotion takes it away again.
        assert_eq!(
            effective_scopes(&above, UserRole::Member),
            strs(&["runs:write"])
        );
    }

    #[test]
    fn effective_scopes_never_grant_operator_only_to_non_operator() {
        let stored = strs(&["keys:admin", "brokers:admin", "node:read"]);
        for role in [UserRole::Member, UserRole::Publisher, UserRole::OrgAdmin] {
            for mode in [ScopeMode::Role, ScopeMode::Explicit] {
                let got = effective_scopes(&rec("key-t", stored.clone(), mode), role);
                assert!(
                    !got.iter().any(|s| is_operator_only_scope(s)),
                    "{role:?} {mode:?}"
                );
            }
        }
    }

    #[test]
    fn scope_mode_follows_what_was_requested() {
        assert_eq!(ScopeMode::for_requested(&[]), ScopeMode::Role);
        assert_eq!(
            ScopeMode::for_requested(&strs(&["node:read"])),
            ScopeMode::Explicit
        );
        assert_eq!(ScopeMode::from_db("role"), ScopeMode::Role);
        assert_eq!(ScopeMode::from_db("explicit"), ScopeMode::Explicit);
        assert_eq!(ScopeMode::from_db("anything"), ScopeMode::Explicit);
    }

    #[test]
    fn legacy_create_writes_explicit_and_mode_round_trips() {
        let store = SqliteWorkflowStore::in_memory().expect("store");
        let scopes = default_scopes_for_role(UserRole::Member);
        let legacy = store
            .create_api_key_owned(
                "k-legacy",
                "n",
                &mint_api_key_secret(),
                "p",
                &scopes,
                LOCAL_USER_ID,
            )
            .expect("legacy");
        assert_eq!(legacy.scope_mode, ScopeMode::Explicit);
        assert_eq!(
            store.get_api_key("k-legacy").expect("get").scope_mode,
            ScopeMode::Explicit
        );
        mint(&store, "k-role", LOCAL_USER_ID, &scopes, ScopeMode::Role);
        assert_eq!(
            store.get_api_key("k-role").expect("get").scope_mode,
            ScopeMode::Role
        );
        // A raw insert by older code (no scope_mode column named) takes the narrow default.
        {
            let c = store.connection.lock().expect("lock");
            c.execute(
                "INSERT INTO api_keys (key_id, name, sha256_secret, principal, scopes, created_at)
                 VALUES ('k-raw', 'n', 'h-raw', 'p', '[]', 1)",
                [],
            )
            .expect("raw");
        }
        assert_eq!(
            store.get_api_key("k-raw").expect("get").scope_mode,
            ScopeMode::Explicit
        );
    }

    #[test]
    fn authenticate_applies_effective_scopes_and_keeps_stored_on_the_row() {
        let store = SqliteWorkflowStore::in_memory().expect("store");
        store.create_user("alice", "alice").expect("alice");
        let default_key = mint(
            &store,
            "alice-default",
            "alice",
            &default_scopes_for_role(UserRole::Member),
            ScopeMode::Role,
        );
        let above = strs(&["runs:write", "catalog:write"]);
        let above_key = mint(&store, "alice-above", "alice", &above, ScopeMode::Explicit);

        let auth = store.authenticate_bearer(&default_key).expect("auth");
        assert!(!has(&auth.record.scopes, "catalog:write"));
        let auth = store.authenticate_bearer(&above_key).expect("auth");
        assert_eq!(auth.record.scopes, strs(&["runs:write"]));
        // The stored list stays on the row.
        assert_eq!(store.get_api_key("alice-above").expect("row").scopes, above);

        store
            .set_user_role("alice", UserRole::Publisher)
            .expect("promote");
        let auth = store.authenticate_bearer(&default_key).expect("auth");
        assert!(
            has(&auth.record.scopes, "catalog:write")
                && has(&auth.record.scopes, PUBLISH_GRANT_SCOPE)
        );
        let auth = store.authenticate_bearer(&above_key).expect("auth");
        assert_eq!(auth.record.scopes, above);

        store
            .set_user_role("alice", UserRole::Member)
            .expect("demote");
        let auth = store.authenticate_bearer(&default_key).expect("auth");
        assert!(!has(&auth.record.scopes, "catalog:write"));
        let auth = store.authenticate_bearer(&above_key).expect("auth");
        assert_eq!(auth.record.scopes, strs(&["runs:write"]));
    }

    #[test]
    fn unknown_owner_gets_member_defaults() {
        let store = SqliteWorkflowStore::in_memory().expect("store");
        // No users row for "ghost": the lookup falls back to Member.
        {
            let c = store.connection.lock().expect("lock");
            c.execute_batch("PRAGMA foreign_keys = OFF")
                .expect("fk off");
        }
        let secret = mint(
            &store,
            "ghost-key",
            "ghost",
            &default_scopes_for_role(UserRole::Publisher),
            ScopeMode::Role,
        );
        let auth = store.authenticate_bearer(&secret).expect("auth");
        assert_eq!(auth.role, UserRole::Member);
        assert_eq!(
            auth.record.scopes,
            default_scopes_for_role(UserRole::Member)
        );
    }

    #[test]
    fn deactivated_owner_is_refused_and_revoked_key_first() {
        let store = SqliteWorkflowStore::in_memory().expect("store");
        store.create_user("alice", "alice").expect("alice");
        let secret = mint(
            &store,
            "alice-k",
            "alice",
            &default_scopes_for_role(UserRole::Member),
            ScopeMode::Role,
        );
        {
            let c = store.connection.lock().expect("lock");
            c.execute(
                "UPDATE users SET deactivated_at = 1 WHERE user_id = 'alice'",
                [],
            )
            .expect("deactivate");
        }
        assert!(store.authenticate_bearer(&secret).is_err());
        {
            let c = store.connection.lock().expect("lock");
            c.execute(
                "UPDATE users SET deactivated_at = NULL WHERE user_id = 'alice'",
                [],
            )
            .expect("reactivate");
        }
        store.authenticate_bearer(&secret).expect("active again");
        store.revoke_api_key("alice-k").expect("revoke");
        let err = store.authenticate_bearer(&secret).expect_err("revoked");
        assert!(
            matches!(err, OrchestratorError::PermissionDenied(ref m) if m.contains("revoked")),
            "{err}"
        );
    }

    #[test]
    fn non_http_holder_secret_is_still_refused() {
        let store = SqliteWorkflowStore::in_memory().expect("store");
        let secret = mint_api_key_secret();
        {
            let c = store.connection.lock().expect("lock");
            c.execute(
                "INSERT INTO api_keys (key_id, name, sha256_secret, principal, scopes, created_at, owner_user_id, holder)
                 VALUES ('rg_1', 'g', ?1, 'broker:x', '[\"runs:write\"]', 1, 'local', 'broker:x')",
                [hash_api_key_secret(&secret)],
            )
            .expect("grant row");
        }
        assert!(matches!(
            store.authenticate_bearer(&secret),
            Err(OrchestratorError::Unauthenticated)
        ));
    }

    /// An `api_keys` table as older code left it: no `scope_mode`, no owner stamps yet.
    fn legacy_store_with_keys(rows: &[(&str, &str, &[&str])]) -> rusqlite::Connection {
        let conn = rusqlite::Connection::open_in_memory().expect("conn");
        conn.execute_batch(
            "CREATE TABLE api_keys (key_id TEXT PRIMARY KEY NOT NULL, name TEXT NOT NULL,
               sha256_secret TEXT NOT NULL UNIQUE, principal TEXT NOT NULL, scopes TEXT NOT NULL,
               created_at INTEGER NOT NULL, last_used_at INTEGER, revoked_at INTEGER,
               owner_user_id TEXT);",
        )
        .expect("old table");
        for (key_id, owner, scopes) in rows {
            conn.execute(
                "INSERT INTO api_keys (key_id, name, sha256_secret, principal, scopes, created_at, owner_user_id)
                 VALUES (?1, ?1, ?1, 'p', ?2, 1, ?3)",
                rusqlite::params![key_id, serde_json::to_string(scopes).expect("json"), owner],
            )
            .expect("old row");
        }
        conn
    }

    fn mode_of(store: &SqliteWorkflowStore, key_id: &str) -> ScopeMode {
        store.get_api_key(key_id).expect("key").scope_mode
    }

    #[test]
    fn backfill_follows_the_owners_current_role() {
        let member_set: Vec<&str> = MEMBER_SCOPES.to_vec();
        let mut member_plus = member_set.clone();
        member_plus.push("catalog:write");
        let publisher_set: Vec<&str> = PUBLISHER_SCOPES.to_vec();
        let conn = legacy_store_with_keys(&[
            ("member-default", "local", &member_set),
            ("member-plus-extra", "local", &member_plus),
            ("publisher-member-sized", "pubby", &member_set),
            ("publisher-default", "pubby", &publisher_set),
            (
                "member-reordered",
                "local",
                &member_set.iter().rev().copied().collect::<Vec<_>>(),
            ),
        ]);
        conn.execute_batch(
            "CREATE TABLE users (user_id TEXT PRIMARY KEY NOT NULL, username TEXT NOT NULL UNIQUE,
               tenant_id TEXT NOT NULL, created_at INTEGER NOT NULL, password_hash TEXT,
               password_updated_at INTEGER, role TEXT NOT NULL DEFAULT 'member', deactivated_at INTEGER);
             INSERT INTO users (user_id, username, tenant_id, created_at, role)
               VALUES ('pubby', 'pubby', 'pubby', 1, 'publisher');",
        )
        .expect("users");
        let store = SqliteWorkflowStore::initialize(conn).expect("migrate");
        assert_eq!(mode_of(&store, "member-default"), ScopeMode::Role);
        assert_eq!(mode_of(&store, "member-reordered"), ScopeMode::Role);
        assert_eq!(mode_of(&store, "member-plus-extra"), ScopeMode::Explicit);
        assert_eq!(
            mode_of(&store, "publisher-member-sized"),
            ScopeMode::Explicit
        );
        assert_eq!(mode_of(&store, "publisher-default"), ScopeMode::Role);
    }

    #[test]
    fn backfill_runs_once_and_a_reopened_store_keeps_the_column() {
        let dir = tempfile::tempdir().expect("tmp");
        let path = dir.path().join("vamd.db");
        let member_set: Vec<&str> = MEMBER_SCOPES.to_vec();
        {
            let conn = rusqlite::Connection::open(&path).expect("conn");
            conn.execute_batch(
                "CREATE TABLE api_keys (key_id TEXT PRIMARY KEY NOT NULL, name TEXT NOT NULL,
                   sha256_secret TEXT NOT NULL UNIQUE, principal TEXT NOT NULL, scopes TEXT NOT NULL,
                   created_at INTEGER NOT NULL, last_used_at INTEGER, revoked_at INTEGER);",
            )
            .expect("table without owner stamps");
            conn.execute(
                "INSERT INTO api_keys (key_id, name, sha256_secret, principal, scopes, created_at)
                 VALUES ('old-member', 'n', 'h1', 'p', ?1, 1)",
                [serde_json::to_string(&member_set).expect("json")],
            )
            .expect("row");
        }
        {
            let store = SqliteWorkflowStore::open(&path).expect("first open migrates");
            assert_eq!(mode_of(&store, "old-member"), ScopeMode::Role);
            // An explicit key whose list equals the defaults must stay explicit on restart.
            let scopes = default_scopes_for_role(UserRole::Member);
            mint(
                &store,
                "explicit-same",
                LOCAL_USER_ID,
                &scopes,
                ScopeMode::Explicit,
            );
            // And a role key stays role.
            mint(&store, "role-same", LOCAL_USER_ID, &scopes, ScopeMode::Role);
        }
        let store = SqliteWorkflowStore::open(&path).expect("reopen");
        store.initialize_api_keys_schema().expect("idempotent");
        assert_eq!(mode_of(&store, "old-member"), ScopeMode::Role);
        assert_eq!(mode_of(&store, "explicit-same"), ScopeMode::Explicit);
        assert_eq!(mode_of(&store, "role-same"), ScopeMode::Role);
    }
    /// A role set as it was before `agents:draft` existed.
    fn without_agents_draft(set: &'static [&'static str]) -> Vec<&'static str> {
        set.iter()
            .copied()
            .filter(|s| *s != AGENTS_DRAFT_SCOPE)
            .collect()
    }

    fn users_table_with_publisher() -> &'static str {
        "CREATE TABLE users (user_id TEXT PRIMARY KEY NOT NULL, username TEXT NOT NULL UNIQUE,
           tenant_id TEXT NOT NULL, created_at INTEGER NOT NULL, password_hash TEXT,
           password_updated_at INTEGER, role TEXT NOT NULL DEFAULT 'member', deactivated_at INTEGER);
         INSERT INTO users (user_id, username, tenant_id, created_at, role)
           VALUES ('pubby', 'pubby', 'pubby', 1, 'publisher');"
    }

    #[test]
    fn backfill_old_member_set_becomes_role_and_gains_agents_draft() {
        let old_member = without_agents_draft(MEMBER_SCOPES);
        assert!(!old_member.contains(&AGENTS_DRAFT_SCOPE));
        let conn = legacy_store_with_keys(&[("old-member", "local", &old_member)]);
        let store = SqliteWorkflowStore::initialize(conn).expect("migrate");
        assert_eq!(mode_of(&store, "old-member"), ScopeMode::Role);
        let record = store.get_api_key("old-member").expect("key");
        let effective = effective_scopes(&record, UserRole::Member);
        assert!(effective.iter().any(|s| s == AGENTS_DRAFT_SCOPE));
        assert!(!effective.iter().any(|s| s == "catalog:write"));
    }

    #[test]
    fn backfill_old_publisher_set_becomes_role() {
        let old_publisher = without_agents_draft(PUBLISHER_SCOPES);
        let conn = legacy_store_with_keys(&[("old-pub", "pubby", &old_publisher)]);
        conn.execute_batch(users_table_with_publisher())
            .expect("users");
        let store = SqliteWorkflowStore::initialize(conn).expect("migrate");
        assert_eq!(mode_of(&store, "old-pub"), ScopeMode::Role);
    }

    #[test]
    fn backfill_publisher_key_with_old_member_set_stays_explicit() {
        let old_member = without_agents_draft(MEMBER_SCOPES);
        let conn = legacy_store_with_keys(&[("pub-narrow", "pubby", &old_member)]);
        conn.execute_batch(users_table_with_publisher())
            .expect("users");
        let store = SqliteWorkflowStore::initialize(conn).expect("migrate");
        assert_eq!(mode_of(&store, "pub-narrow"), ScopeMode::Explicit);
    }

    #[test]
    fn backfill_narrowed_member_key_stays_explicit() {
        let mut narrowed = without_agents_draft(MEMBER_SCOPES);
        narrowed.retain(|s| *s != "secrets:write");
        let conn = legacy_store_with_keys(&[
            ("narrow", "local", &narrowed),
            (
                "narrow-plus-draft",
                "local",
                &[AGENTS_DRAFT_SCOPE, "runs:write"],
            ),
        ]);
        let store = SqliteWorkflowStore::initialize(conn).expect("migrate");
        assert_eq!(mode_of(&store, "narrow"), ScopeMode::Explicit);
        assert_eq!(mode_of(&store, "narrow-plus-draft"), ScopeMode::Explicit);
        let record = store.get_api_key("narrow").expect("key");
        assert!(!effective_scopes(&record, UserRole::Member)
            .iter()
            .any(|s| s == AGENTS_DRAFT_SCOPE));
    }

    // ----- App keys and key expiry (AS-2.7) -----

    const THREE: [&str; 3] = ["runs:start", "spaces:create", "spaces:read"];

    /// A store with `owner` (a user of `role`), a shared App of theirs and one App key for it.
    fn app_key_store(owner: &str, role: UserRole) -> (SqliteWorkflowStore, String, String, String) {
        let store = SqliteWorkflowStore::in_memory().expect("store");
        if owner != OPERATOR_USER_ID {
            store
                .create_user_with_role(owner, owner, role)
                .expect("user");
        }
        let app = store
            .create_shared_app_once(owner, "k", "app", "urn:agent:a", "1.0.0")
            .expect("app");
        let (record, secret) = store
            .create_app_key(owner, &app.app_id, "backend", None, None)
            .expect("app key");
        (store, app.app_id, record.key_id, secret)
    }

    fn sql(store: &SqliteWorkflowStore, statement: &str) {
        store
            .connection
            .lock()
            .expect("lock")
            .execute(statement, [])
            .expect(statement);
    }

    fn last_used(store: &SqliteWorkflowStore, key_id: &str) -> Option<i64> {
        store.get_api_key(key_id).expect("key").last_used_at
    }

    #[test]
    fn an_ordinary_key_with_no_expiry_and_no_target_behaves_as_before() {
        let store = SqliteWorkflowStore::in_memory().expect("store");
        store.create_user("alice", "alice").expect("alice");
        let secret = mint(
            &store,
            "alice-k",
            "alice",
            &default_scopes_for_role(UserRole::Member),
            ScopeMode::Role,
        );
        let auth = store.authenticate_bearer(&secret).expect("ok");
        assert_eq!(
            auth.record.scopes,
            default_scopes_for_role(UserRole::Member)
        );
        assert_eq!(auth.role, UserRole::Member);
        assert!(auth.record.expires_at.is_none() && auth.record.target_kind.is_none());
        assert!(last_used(&store, "alice-k").is_some());
        // An empty target kind is no target at all.
        sql(
            &store,
            "UPDATE api_keys SET target_kind = '' WHERE key_id = 'alice-k'",
        );
        store
            .authenticate_bearer(&secret)
            .expect("empty target kind is an ordinary key");
        // An owner row that does not exist is still a Member for an ordinary key.
        store.create_user("ghost", "ghost").expect("ghost");
        let ghost = mint(
            &store,
            "ghost-k",
            "ghost",
            &strs(&["runs:write"]),
            ScopeMode::Explicit,
        );
        sql(&store, "PRAGMA foreign_keys = OFF");
        sql(&store, "DELETE FROM users WHERE user_id = 'ghost'");
        assert_eq!(
            store.authenticate_bearer(&ghost).expect("ghost").role,
            UserRole::Member
        );
    }

    #[test]
    fn an_expired_key_is_refused_and_revoked_is_said_first() {
        let store = SqliteWorkflowStore::in_memory().expect("store");
        store.create_user("alice", "alice").expect("alice");
        let secret = mint(
            &store,
            "k",
            "alice",
            &strs(&["runs:write"]),
            ScopeMode::Explicit,
        );
        let now = unix_timestamp();
        for at in [now, now - 1, 1] {
            sql(
                &store,
                &format!("UPDATE api_keys SET expires_at = {at} WHERE key_id = 'k'"),
            );
            let err = store.authenticate_bearer(&secret).expect_err("expired");
            assert!(
                matches!(err, OrchestratorError::PermissionDenied(ref m) if m == "API key has expired"),
                "{at}: {err}"
            );
        }
        assert!(
            last_used(&store, "k").is_none(),
            "a refused key does not look used"
        );
        sql(
            &store,
            &format!(
                "UPDATE api_keys SET expires_at = {} WHERE key_id = 'k'",
                now + 3600
            ),
        );
        store
            .authenticate_bearer(&secret)
            .expect("a future expiry passes");
        sql(
            &store,
            &format!(
                "UPDATE api_keys SET expires_at = {} WHERE key_id = 'k'",
                now - 5
            ),
        );
        store.revoke_api_key("k").expect("revoke");
        let err = store.authenticate_bearer(&secret).expect_err("revoked");
        assert!(
            matches!(err, OrchestratorError::PermissionDenied(ref m) if m.contains("revoked")),
            "revoked beats expired: {err}"
        );
    }

    #[test]
    fn a_target_kind_other_than_exactly_app_is_401() {
        for kind in ["space", "App", " app", "APP", "app ", "apps", "broker"] {
            let (store, _, key_id, secret) = app_key_store("alice", UserRole::Member);
            store
                .authenticate_bearer(&secret)
                .expect("the App key itself is fine");
            sql(&store, &format!("UPDATE api_keys SET target_kind = '{kind}', last_used_at = NULL WHERE key_id = '{key_id}'"));
            assert!(
                matches!(
                    store.authenticate_bearer(&secret),
                    Err(OrchestratorError::Unauthenticated)
                ),
                "{kind:?}"
            );
            assert!(
                last_used(&store, &key_id).is_none(),
                "{kind:?} left a stamp"
            );
        }
    }

    #[test]
    fn an_app_key_in_any_bad_state_is_refused_and_never_looks_used() {
        let cases: &[(&str, &str)] = &[
            ("missing App row", "DELETE FROM apps"),
            (
                "personal App",
                "UPDATE apps SET kind = 'personal', agent_version = NULL",
            ),
            ("deactivated App", "UPDATE apps SET deactivated_at = 5"),
            ("owner mismatch", "UPDATE apps SET owner_user_id = 'bob'"),
            (
                "malformed target",
                "UPDATE api_keys SET target_id = 'app_short' WHERE target_kind = 'app'",
            ),
            (
                "empty target",
                "UPDATE api_keys SET target_id = '' WHERE target_kind = 'app'",
            ),
            (
                "null target",
                "UPDATE api_keys SET target_id = NULL WHERE target_kind = 'app'",
            ),
            ("owner missing", "DELETE FROM users WHERE user_id = 'alice'"),
            (
                "owner deactivated",
                "UPDATE users SET deactivated_at = 5 WHERE user_id = 'alice'",
            ),
        ];
        for (name, statement) in cases {
            let (store, _, key_id, secret) = app_key_store("alice", UserRole::Member);
            store.authenticate_bearer(&secret).expect("live before");
            sql(&store, "UPDATE api_keys SET last_used_at = NULL");
            sql(&store, "PRAGMA foreign_keys = OFF");
            sql(&store, statement);
            let err = store.authenticate_bearer(&secret).expect_err(name);
            let stamped = last_used(&store, &key_id).is_some();
            assert!(
                matches!(err, OrchestratorError::PermissionDenied(_)),
                "{name}: {err}"
            );
            // The owner checks run after the stamp (as for any key); the App checks before it.
            if !name.starts_with("owner") {
                assert!(!stamped, "{name}: a refused key does not look used");
            }
        }
    }

    #[test]
    fn an_app_key_gets_the_three_capabilities_and_never_a_role_default() {
        for role in [
            UserRole::Member,
            UserRole::Publisher,
            UserRole::OrgAdmin,
            UserRole::Operator,
        ] {
            let (store, _, key_id, secret) = app_key_store(
                if role == UserRole::Operator {
                    OPERATOR_USER_ID
                } else {
                    "alice"
                },
                role,
            );
            let auth = store.authenticate_bearer(&secret).expect("auth");
            assert_eq!(auth.record.scopes, strs(&THREE), "{role:?}");
            // A stored row that asks for more, or for `role` mode, still ends with the three.
            sql(&store, &format!(
                "UPDATE api_keys SET scope_mode = 'role', \
                 scopes = '[\"users:admin\",\"keys:admin\",\"sessions:write\",\"runs:write\",\"made:up\",\"runs:start\"]' \
                 WHERE key_id = '{key_id}'"
            ));
            let auth = store.authenticate_bearer(&secret).expect("auth");
            assert_eq!(auth.record.scopes, strs(&["runs:start"]), "{role:?}");
            sql(&store, &format!(
                "UPDATE api_keys SET scope_mode = 'explicit', scopes = '[\"spaces:read\",\"spaces:read\",\"keys:admin\"]' WHERE key_id = '{key_id}'"
            ));
            let auth = store.authenticate_bearer(&secret).expect("auth");
            assert_eq!(auth.record.scopes, strs(&["spaces:read"]), "{role:?}");
            let ctx = crate::api::auth::AuthContext { key: auth };
            assert!(!ctx.has_users_admin() && !ctx.has_keys_admin(), "{role:?}");
        }
    }

    #[test]
    fn app_key_scopes_follow_what_the_owners_role_still_holds() {
        let record = ApiKeyRecord {
            scopes: strs(&THREE),
            ..Default::default()
        };
        assert_eq!(
            app_key_scopes_within(&record, &strs(&["sessions:write", "runs:write"])),
            strs(&THREE)
        );
        assert_eq!(
            app_key_scopes_within(&record, &strs(&["sessions:write"])),
            strs(&["spaces:create", "spaces:read"]),
            "no runs:write loses runs:start only"
        );
        assert_eq!(
            app_key_scopes_within(&record, &strs(&["runs:write"])),
            strs(&["runs:start"])
        );
        assert!(app_key_scopes_within(&record, &[]).is_empty());
        assert!(app_key_scopes_within(&record, &strs(&["users:admin", "keys:admin"])).is_empty());
    }

    #[test]
    fn app_key_is_some_only_for_an_app_key_and_a_session_never_has_one() {
        let (store, app_id, _, secret) = app_key_store("alice", UserRole::Member);
        let auth = crate::api::auth::AuthContext {
            key: store.authenticate_bearer(&secret).expect("auth"),
        };
        assert_eq!(auth.app_key(), Some(app_id.as_str()));
        let ordinary = mint(
            &store,
            "o",
            "alice",
            &strs(&["runs:write"]),
            ScopeMode::Explicit,
        );
        let ctx = crate::api::auth::AuthContext {
            key: store.authenticate_bearer(&ordinary).expect("auth"),
        };
        assert_eq!(ctx.app_key(), None);
    }
}
