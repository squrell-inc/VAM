//! A shared App's Spaces: get-or-create by an opaque caller ref, list, and read by App.
//!
//! An App Space is the App's, not its owner's workspace. It is stored with the App's owner (runs,
//! grants and agent access still resolve through the owner) and with `app_id` set at create. The
//! personal routes answer 404 for it (`spaces::space_for_route`); only the App routes reach it.
//!
//! The caller's ref is opaque. Only `app:{app_id}:` plus the hex SHA-256 of its bytes is stored,
//! as the idempotency key in `space_create_keys`; the ref itself is never stored, logged or
//! returned.

use rusqlite::{params, OptionalExtension};
use sha2::{Digest, Sha256};

use crate::error::OrchestratorError;
use crate::spaces::{
    get_space_in, mint_id, now, space_from_row, SpaceRow, SPACE_COLUMNS, SPACE_PREFIX,
};
use crate::workflow::SqliteWorkflowStore;

/// The idempotency-key prefix that belongs to ref-derived keys. `create_space_once` refuses a
/// caller's own key that starts with it.
pub const APP_REF_KEY_PREFIX: &str = "app:";

/// Longest ref, in bytes.
pub const REF_MAX_BYTES: usize = 256;

/// A ref is 1 to [`REF_MAX_BYTES`] bytes of UTF-8 with no NUL. Its exact bytes are the identity:
/// nothing is trimmed or normalised, so `a` and `a ` are two refs.
pub fn validate_ref(raw: &str) -> Result<(), OrchestratorError> {
    if raw.is_empty() || raw.len() > REF_MAX_BYTES || raw.contains('\0') {
        return Err(OrchestratorError::InvalidContract(format!(
            "ref must be 1 to {REF_MAX_BYTES} bytes of UTF-8 with no NUL"
        )));
    }
    Ok(())
}

/// The idempotency key of `(app, ref)`.
pub fn ref_key(app_id: &str, raw_ref: &str) -> String {
    format!(
        "{APP_REF_KEY_PREFIX}{app_id}:{:x}",
        Sha256::digest(raw_ref.as_bytes())
    )
}

fn not_found_space() -> OrchestratorError {
    OrchestratorError::NotFound("space not found".into())
}

impl SqliteWorkflowStore {
    /// True when `row` belongs to a shared App (a personal Space has the owner's personal App).
    pub fn is_shared_app_space(&self, row: &SpaceRow) -> bool {
        let Some(app_id) = row.app_id.as_deref() else {
            return false;
        };
        let Ok(conn) = self.spaces_conn() else {
            return false;
        };
        conn.query_row(
            "SELECT kind FROM apps WHERE app_id = ?1",
            params![app_id],
            |r| r.get::<_, String>(0),
        )
        .optional()
        .ok()
        .flatten()
        .is_some_and(|kind| kind == "shared")
    }

    /// Whether the workspace `space_id` is a shared App's Space. Unlike
    /// [`Self::is_shared_app_space`] it tells an error, for a caller that must give nothing when
    /// the answer can't be read (FA-R128).
    pub(crate) fn is_shared_app_workspace(
        &self,
        space_id: &str,
    ) -> Result<bool, OrchestratorError> {
        let conn = self.spaces_conn()?;
        let found = conn
            .query_row(
                "SELECT 1 FROM spaces s JOIN apps a ON a.app_id = s.app_id \
                 WHERE s.space_id = ?1 AND a.kind = 'shared'",
                params![space_id],
                |_| Ok(()),
            )
            .optional()?;
        Ok(found.is_some())
    }

    /// The Space of `(app, ref)`: found, or made when `may_create`. Returns the row and whether
    /// this call made it. One lock holds the lookup and the insert, so two racing calls with the
    /// same ref get one Space. A found Space is touched (`last_active_at`).
    ///
    /// `owner` must own the App (a foreign or missing App is NotFound). The App must be shared and
    /// active to make a Space (409 otherwise); a lookup of an existing Space does not need that.
    /// An unknown ref without `may_create` is NotFound.
    pub fn get_or_create_app_space(
        &self,
        owner: &str,
        app_id: &str,
        raw_ref: &str,
        label: &str,
        may_create: bool,
    ) -> Result<(SpaceRow, bool), OrchestratorError> {
        validate_ref(raw_ref)?;
        let conn = self.spaces_conn()?;
        let app = crate::apps::get_app_in(&conn, owner, app_id, false)?;
        if app.kind != "shared" {
            return Err(OrchestratorError::InvalidContract(
                "a personal App has no Spaces by ref".into(),
            ));
        }
        let key = ref_key(app_id, raw_ref);
        let existing: Option<String> = conn
            .query_row(
                "SELECT space_id FROM space_create_keys WHERE owner_user_id = ?1 \
                 AND idempotency_key = ?2",
                params![owner, key],
                |r| r.get(0),
            )
            .optional()?;
        if let Some(space_id) = existing {
            conn.execute(
                "UPDATE spaces SET last_active_at = ?3 WHERE space_id = ?1 AND owner_user_id = ?2",
                params![space_id, owner, now()],
            )?;
            return Ok((get_space_in(&conn, owner, &space_id)?, false));
        }
        if !may_create {
            return Err(not_found_space());
        }
        if app.deactivated_at.is_some() {
            return Err(OrchestratorError::Conflict(
                "the App is deactivated; it takes no new Spaces".into(),
            ));
        }
        let space_id = mint_id(SPACE_PREFIX);
        let t = now();
        // One transaction: a Space never exists without its ref key (a retry would make a second).
        let tx =
            rusqlite::Transaction::new_unchecked(&conn, rusqlite::TransactionBehavior::Immediate)?;
        // The App's per-minute Space-create quota; a replay of a known ref returned above.
        crate::app_quota::charge_space_create(&tx, app_id, t)?;
        tx.execute(
            "INSERT INTO spaces (space_id, owner_user_id, agent_urn, label, is_default, \
             created_via, created_at, last_active_at, app_id) \
             VALUES (?1, ?2, ?3, ?4, 0, 'api', ?5, ?5, ?6)",
            params![space_id, owner, app.agent_urn, label, t, app_id],
        )?;
        tx.execute(
            "INSERT INTO space_create_keys (owner_user_id, idempotency_key, space_id) \
             VALUES (?1, ?2, ?3)",
            params![owner, key, space_id],
        )?;
        tx.commit()?;
        Ok((get_space_in(&conn, owner, &space_id)?, true))
    }

    /// One Space of an App, for the App's owner. A Space of another App, a foreign id and a
    /// missing id all answer the same NotFound.
    pub fn get_app_space(
        &self,
        owner: &str,
        app_id: &str,
        space_id: &str,
    ) -> Result<SpaceRow, OrchestratorError> {
        let conn = self.spaces_conn()?;
        crate::apps::get_app_in(&conn, owner, app_id, false)?;
        let row = get_space_in(&conn, owner, space_id).map_err(|_| not_found_space())?;
        if row.app_id.as_deref() != Some(app_id) {
            return Err(not_found_space());
        }
        Ok(row)
    }

    /// The App's Spaces, oldest first, after `after` (a `(created_at, space_id)` cursor).
    pub fn list_app_spaces(
        &self,
        owner: &str,
        app_id: &str,
        after: Option<(i64, String)>,
        limit: usize,
    ) -> Result<Vec<SpaceRow>, OrchestratorError> {
        let conn = self.spaces_conn()?;
        crate::apps::get_app_in(&conn, owner, app_id, false)?;
        let (after_t, after_id) = after.unwrap_or((i64::MIN, String::new()));
        let mut stmt = conn.prepare(&format!(
            "SELECT {SPACE_COLUMNS} FROM spaces WHERE owner_user_id = ?1 AND app_id = ?2 \
             AND hidden_for_job IS NULL AND app_place_of IS NULL AND (created_at, space_id) > (?3, ?4) ORDER BY created_at, space_id LIMIT ?5"
        ))?;
        let rows = stmt
            .query_map(
                params![owner, app_id, after_t, after_id, limit as i64],
                space_from_row,
            )?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(rows)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::users::UserRole;

    const AGENT: &str = "urn:agent:a";

    fn store() -> SqliteWorkflowStore {
        SqliteWorkflowStore::in_memory().expect("store")
    }

    fn shared(s: &SqliteWorkflowStore, owner: &str, key: &str) -> String {
        s.create_shared_app_once(owner, key, "n", AGENT, "1.0.0")
            .unwrap()
            .app_id
    }

    fn people(s: &SqliteWorkflowStore) {
        for (id, role) in [("alice", UserRole::Publisher), ("bob", UserRole::Member)] {
            s.create_user_with_role(id, id, role).unwrap();
        }
    }

    #[test]
    fn ref_rules_are_exact_bytes() {
        assert!(validate_ref("a").is_ok());
        assert!(validate_ref(" a ").is_ok());
        assert!(validate_ref(&"x".repeat(REF_MAX_BYTES)).is_ok());
        assert!(validate_ref("héllo").is_ok());
        assert!(validate_ref("").is_err());
        assert!(validate_ref(&"x".repeat(REF_MAX_BYTES + 1)).is_err());
        assert!(validate_ref("a\0b").is_err());
        assert_ne!(ref_key("app_x", "a"), ref_key("app_x", "a "));
        assert_ne!(ref_key("app_x", "a"), ref_key("app_y", "a"));
        assert!(!ref_key("app_x", "secret-ref").contains("secret-ref"));
    }

    #[test]
    fn the_same_ref_returns_the_same_space_and_never_stores_the_ref() {
        let s = store();
        people(&s);
        let app = shared(&s, "alice", "k");
        let (a, made) = s
            .get_or_create_app_space("alice", &app, "customer-1", "untitled", true)
            .unwrap();
        assert!(made);
        assert_eq!(a.app_id.as_deref(), Some(app.as_str()));
        assert_eq!(a.created_via, "api");
        assert_eq!(a.agent_urn.as_deref(), Some(AGENT));
        let (b, made) = s
            .get_or_create_app_space("alice", &app, "customer-1", "other", true)
            .unwrap();
        assert!(!made);
        assert_eq!(a.space_id, b.space_id);
        assert_eq!(b.label, "untitled", "a second label changes nothing");
        let (c, _) = s
            .get_or_create_app_space("alice", &app, "customer-2", "untitled", true)
            .unwrap();
        assert_ne!(a.space_id, c.space_id);
        let stored: Vec<String> = {
            let conn = s.spaces_conn().unwrap();
            let mut stmt = conn
                .prepare("SELECT idempotency_key FROM space_create_keys")
                .unwrap();
            stmt.query_map([], |r| r.get(0))
                .unwrap()
                .collect::<Result<_, _>>()
                .unwrap()
        };
        assert_eq!(stored.len(), 2);
        assert!(stored
            .iter()
            .all(|k| k.starts_with("app:") && !k.contains("customer")));
    }

    #[test]
    fn the_same_ref_in_two_apps_makes_two_spaces_and_a_read_only_lookup_never_creates() {
        let s = store();
        people(&s);
        let one = shared(&s, "alice", "k1");
        let two = shared(&s, "alice", "k2");
        let (a, _) = s
            .get_or_create_app_space("alice", &one, "r", "x", true)
            .unwrap();
        let (b, _) = s
            .get_or_create_app_space("alice", &two, "r", "x", true)
            .unwrap();
        assert_ne!(a.space_id, b.space_id);
        assert!(matches!(
            s.get_or_create_app_space("alice", &one, "unknown", "x", false),
            Err(OrchestratorError::NotFound(_))
        ));
        let found = s
            .get_or_create_app_space("alice", &one, "r", "x", false)
            .unwrap();
        assert_eq!(found.0.space_id, a.space_id);
    }

    #[test]
    fn another_apps_space_and_a_foreign_owner_are_not_found() {
        let s = store();
        people(&s);
        let one = shared(&s, "alice", "k1");
        let two = shared(&s, "alice", "k2");
        let (a, _) = s
            .get_or_create_app_space("alice", &one, "r", "x", true)
            .unwrap();
        assert!(s.get_app_space("alice", &one, &a.space_id).is_ok());
        for r in [
            s.get_app_space("alice", &two, &a.space_id),
            s.get_app_space("bob", &one, &a.space_id),
            s.get_app_space("alice", &one, &mint_id(SPACE_PREFIX)),
        ] {
            assert!(matches!(r, Err(OrchestratorError::NotFound(_))));
        }
        assert!(matches!(
            s.get_or_create_app_space("bob", &one, "r", "x", true),
            Err(OrchestratorError::NotFound(_))
        ));
        assert!(s.list_app_spaces("bob", &one, None, 10).is_err());
        assert!(s
            .list_app_spaces("alice", &two, None, 10)
            .unwrap()
            .is_empty());
    }

    #[test]
    fn a_deactivated_app_takes_no_new_space_and_a_personal_app_has_none() {
        let s = store();
        people(&s);
        let app = shared(&s, "alice", "k");
        s.get_or_create_app_space("alice", &app, "r", "x", true)
            .unwrap();
        s.deactivate_app("alice", &app, false).unwrap();
        assert!(matches!(
            s.get_or_create_app_space("alice", &app, "new", "x", true),
            Err(OrchestratorError::Conflict(_))
        ));
        assert!(s
            .get_or_create_app_space("alice", &app, "r", "x", true)
            .is_ok());
        let personal = {
            let conn = s.spaces_conn().unwrap();
            crate::apps::ensure_personal_app_in(&conn, "alice", AGENT).unwrap()
        };
        assert!(matches!(
            s.get_or_create_app_space("alice", &personal, "r", "x", true),
            Err(OrchestratorError::InvalidContract(_))
        ));
    }

    #[test]
    fn listing_pages_in_order_and_the_owner_list_and_route_guard_hide_app_spaces() {
        let s = store();
        people(&s);
        let app = shared(&s, "alice", "k");
        let mine = s
            .create_space_once("alice", "own-key", AGENT, "mine")
            .unwrap();
        let mut ids = Vec::new();
        for i in 0..3 {
            let (sp, _) = s
                .get_or_create_app_space("alice", &app, &format!("r{i}"), "x", true)
                .unwrap();
            ids.push(sp.space_id);
        }
        let first = s.list_app_spaces("alice", &app, None, 2).unwrap();
        assert_eq!(first.len(), 2);
        let last = first.last().unwrap();
        let rest = s
            .list_app_spaces(
                "alice",
                &app,
                Some((last.created_at, last.space_id.clone())),
                10,
            )
            .unwrap();
        assert_eq!(rest.len(), 1);
        let owner_list = s.list_spaces("alice", None, None, 50).unwrap();
        assert!(owner_list.iter().any(|r| r.space_id == mine.space_id));
        assert!(owner_list.iter().all(|r| !ids.contains(&r.space_id)));
        for id in &ids {
            assert!(matches!(
                crate::spaces::space_for_route(&s, "alice", id),
                Err(OrchestratorError::NotFound(_))
            ));
        }
        assert!(crate::spaces::space_for_route(&s, "alice", &mine.space_id).is_ok());
    }

    #[test]
    fn a_header_key_cannot_start_with_the_ref_prefix() {
        let s = store();
        people(&s);
        assert!(matches!(
            s.create_space_once("alice", "app:app_x:abc", AGENT, "x"),
            Err(OrchestratorError::InvalidContract(_))
        ));
        assert!(s.create_space_once("alice", "Xapp:1", AGENT, "x").is_ok());
    }

    #[test]
    fn the_reaper_erases_idle_spaces_spares_kept_ones_and_follows_a_deactivated_app() {
        use crate::app_retention::{Retention, DEACTIVATION_GRACE_SECS};
        let s = std::sync::Arc::new(store());
        people(&s);
        let app = shared(&s, "alice", "k1");
        let queues = crate::app_queue::SpaceQueues::default();
        let reap = |now, layout: &vam_storage::Drive9Layout| {
            crate::app_retention::reaping::reap(&s, layout, &queues, now, false).unwrap()
        };
        s.set_app_retention("alice", &app, false, Retention::IdleTtl(0))
            .unwrap();
        let dir = tempfile::tempdir().unwrap();
        let layout = vam_storage::Drive9Layout::new(dir.path());
        let (idle, _) = s
            .get_or_create_app_space("alice", &app, "idle", "x", true)
            .unwrap();
        let (kept, _) = s
            .get_or_create_app_space("alice", &app, "kept", "x", true)
            .unwrap();
        s.set_app_space_keep("alice", &app, &kept.space_id, true)
            .unwrap();
        let t = now();
        let reaped = reap(t + 1, &layout).deleted;
        assert_eq!(reaped, vec![idle.space_id.clone()]);
        assert!(s.get_app_space("alice", &app, &idle.space_id).is_err());
        assert!(s.get_app_space("alice", &app, &kept.space_id).is_ok());
        // The erased Space's create key went with it: the same ref makes a new Space.
        let (again, made) = s
            .get_or_create_app_space("alice", &app, "idle", "x", true)
            .unwrap();
        assert!(made && again.space_id != idle.space_id);
        // A deactivated App's Spaces, kept ones too, go once the grace has passed.
        s.deactivate_app("alice", &app, false).unwrap();
        assert!(reap(t + 10, &layout).deleted.is_empty());
        let gone = reap(t + DEACTIVATION_GRACE_SECS + 10, &layout).deleted;
        assert_eq!(gone.len(), 2);
    }

    #[test]
    fn usage_sums_runs_tokens_and_spend_per_space_and_a_quiet_space_reads_zero() {
        let s = store();
        people(&s);
        let app = shared(&s, "alice", "k1");
        let (busy, _) = s
            .get_or_create_app_space("alice", &app, "busy", "x", true)
            .unwrap();
        let (quiet, _) = s
            .get_or_create_app_space("alice", &app, "quiet", "x", true)
            .unwrap();
        {
            let conn = s.spaces_conn().unwrap();
            for (run, spend) in [("r1", 100), ("r2", 50)] {
                conn.execute(
                    "INSERT INTO runs (run_id, state, revision, app_id, space_id, created_at) \
                     VALUES (?1, 'SUCCEEDED', 1, ?2, ?3, 1000)",
                    rusqlite::params![run, app, busy.space_id],
                )
                .unwrap();
                conn.execute(
                    "INSERT INTO run_metering (run_id, iteration, spend_micro, token_count, \
                     prompt_tokens, completion_tokens) VALUES (?1, 1, ?2, 30, 20, 10)",
                    rusqlite::params![run, spend],
                )
                .unwrap();
            }
        }
        let all = s.app_usage("alice", &app, None, None, None).unwrap();
        let busy_row = all.iter().find(|u| u.space_id == busy.space_id).unwrap();
        assert_eq!(
            (
                busy_row.runs,
                busy_row.prompt_tokens,
                busy_row.completion_tokens,
                busy_row.spend_micro
            ),
            (2, 40, 20, 150)
        );
        let quiet_row = all.iter().find(|u| u.space_id == quiet.space_id).unwrap();
        assert_eq!(quiet_row.runs, 0);
        let later = s
            .app_usage("alice", &app, Some(&busy.space_id), Some(2000), None)
            .unwrap();
        assert_eq!(later.len(), 1);
        assert_eq!(later[0].runs, 0);
        assert!(s.app_usage("bob", &app, None, None, None).is_err());
    }

    #[test]
    fn a_new_run_is_refused_at_the_concurrent_run_quota_and_a_parked_run_does_not_count() {
        let s = store();
        people(&s);
        let app = shared(&s, "alice", "k1");
        s.set_app_quota(
            "alice",
            &app,
            false,
            &serde_json::json!({"maxConcurrentRuns": 1}),
        )
        .unwrap();
        s.check_run_quota(&app).unwrap();
        let insert = |run: &str, state: &str| {
            s.spaces_conn()
                .unwrap()
                .execute(
                    "INSERT INTO runs (run_id, state, revision, app_id) VALUES (?1, ?2, 1, ?3)",
                    rusqlite::params![run, state, app],
                )
                .unwrap();
        };
        insert("parked", "PAUSED");
        s.check_run_quota(&app).unwrap();
        insert("live", "RUNNING");
        let err = s.check_run_quota(&app).unwrap_err();
        assert!(matches!(
            err,
            OrchestratorError::QuotaExceeded {
                reason: "app_run_quota",
                limit: 1,
                ..
            }
        ));
    }
}
