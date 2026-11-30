//! How long an App's idle Spaces live, and the ways a Space is kept or erased (design
//! `vam-apps-spaces.md`, Phase 6). A shared App defaults to `idle_ttl` of 30 days; a personal App
//! keeps its Spaces. The App's owner changes the policy while the App is `staging`; once it is
//! `prod` only an org admin does, the same rule as the limit and the App's secrets.

use rusqlite::{params, OptionalExtension, Transaction, TransactionBehavior};

use crate::apps::{get_app_in, STAGE_PROD};
use crate::error::OrchestratorError;
use crate::spaces::{get_space_in, SpaceRow};
use crate::workflow::SqliteWorkflowStore;

/// The longest an idle Space may live (30 days).
pub const MAX_IDLE_TTL_SECS: i64 = 30 * 24 * 3600;

/// Run states in which a Space is in use.
const LIVE_RUN_STATES: &str = "('PENDING','RUNNING','SUSPENDING','PAUSED')";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Retention {
    /// Spaces stay until someone deletes them.
    Keep,
    /// An idle Space is deleted this many seconds after its last activity (0 to 30 days).
    IdleTtl(i64),
}

impl Retention {
    pub fn parse(mode: &str, idle_ttl_seconds: Option<i64>) -> Result<Self, OrchestratorError> {
        match mode {
            "keep" => Ok(Retention::Keep),
            "idle_ttl" => {
                let secs = idle_ttl_seconds.unwrap_or(MAX_IDLE_TTL_SECS);
                if !(0..=MAX_IDLE_TTL_SECS).contains(&secs) {
                    return Err(OrchestratorError::InvalidContract(format!(
                        "idleTtlSeconds must be between 0 and {MAX_IDLE_TTL_SECS} (30 days)"
                    )));
                }
                Ok(Retention::IdleTtl(secs))
            }
            _ => Err(OrchestratorError::InvalidContract(
                "mode must be keep or idle_ttl".into(),
            )),
        }
    }

    pub fn to_json(self) -> serde_json::Value {
        match self {
            Retention::Keep => serde_json::json!({ "mode": "keep" }),
            Retention::IdleTtl(secs) => {
                serde_json::json!({ "mode": "idle_ttl", "idleTtlSeconds": secs })
            }
        }
    }

    fn from_stored(text: Option<&str>, shared: bool) -> Self {
        let default = if shared {
            Retention::IdleTtl(MAX_IDLE_TTL_SECS)
        } else {
            Retention::Keep
        };
        let Some(value) = text.and_then(|t| serde_json::from_str::<serde_json::Value>(t).ok())
        else {
            return default;
        };
        let mode = value.get("mode").and_then(|m| m.as_str()).unwrap_or("");
        Retention::parse(mode, value.get("idleTtlSeconds").and_then(|v| v.as_i64()))
            .unwrap_or(default)
    }

    /// When the reaper may first delete a Space last active at `last_active_at`. `None` for a
    /// `keep` policy or a kept Space.
    pub fn expires_at(self, last_active_at: i64, keep: bool) -> Option<i64> {
        match self {
            Retention::IdleTtl(secs) if !keep => Some(last_active_at + secs),
            _ => None,
        }
    }
}

impl SqliteWorkflowStore {
    /// The retention of an App (its stored policy, else the default for its kind).
    pub fn app_retention(&self, app_id: &str) -> Result<Retention, OrchestratorError> {
        let conn = self.apps_conn()?;
        let row: Option<(String, Option<String>)> = conn
            .query_row(
                "SELECT kind, retention_json FROM apps WHERE app_id = ?1",
                params![app_id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;
        let (kind, text) =
            row.ok_or_else(|| OrchestratorError::NotFound("app not found".into()))?;
        Ok(Retention::from_stored(text.as_deref(), kind == "shared"))
    }

    /// Sets the retention of a shared, active App. The owner may while the App is `staging`;
    /// once it is `prod` only an org admin may (403 otherwise).
    pub fn set_app_retention(
        &self,
        viewer: &str,
        app_id: &str,
        org_admin: bool,
        retention: Retention,
    ) -> Result<Retention, OrchestratorError> {
        let conn = self.apps_conn()?;
        let tx = Transaction::new_unchecked(&conn, TransactionBehavior::Immediate)?;
        let app = get_app_in(&tx, viewer, app_id, org_admin)?;
        if app.kind == "personal" {
            return Err(OrchestratorError::InvalidContract(
                "a personal app keeps its Spaces; only a shared App has a retention policy".into(),
            ));
        }
        if app.deactivated_at.is_some() {
            return Err(OrchestratorError::Conflict(
                "the App is deactivated; its retention cannot change".into(),
            ));
        }
        let stage: String = tx.query_row(
            "SELECT stage FROM apps WHERE app_id = ?1",
            params![app_id],
            |r| r.get(0),
        )?;
        if stage == STAGE_PROD && !org_admin {
            return Err(OrchestratorError::PermissionDenied(
                "a prod App's retention can be changed only by an org admin".into(),
            ));
        }
        tx.execute(
            "UPDATE apps SET retention_json = ?2 WHERE app_id = ?1",
            params![app_id, retention.to_json().to_string()],
        )?;
        tx.commit()?;
        Ok(retention)
    }

    /// True while a run is live, queued or parked on the Space, or a parked run holds its
    /// workspace: the reaper and a delete both leave such a Space alone.
    pub fn space_reap_blocked(&self, space_id: &str) -> Result<bool, OrchestratorError> {
        let conn = self.spaces_conn()?;
        space_blocked_in(&conn, space_id)
    }

    /// Marks a Space of the App as kept (or not). 404 for another App's Space.
    pub fn set_app_space_keep(
        &self,
        owner: &str,
        app_id: &str,
        space_id: &str,
        keep: bool,
    ) -> Result<SpaceRow, OrchestratorError> {
        let conn = self.spaces_conn()?;
        crate::apps::get_app_in(&conn, owner, app_id, false)?;
        let row = get_space_in(&conn, owner, space_id).map_err(|_| not_found())?;
        if row.app_id.as_deref() != Some(app_id) {
            return Err(not_found());
        }
        conn.execute(
            "UPDATE spaces SET keep = ?3 WHERE space_id = ?1 AND owner_user_id = ?2",
            params![space_id, owner, keep as i64],
        )?;
        get_space_in(&conn, owner, space_id)
    }

    /// Erases a Space of the App: its threads, its create-key row and the Space itself. 409
    /// while a run is live on it. The caller removes the workspace tree afterwards.
    pub fn delete_app_space(
        &self,
        owner: &str,
        app_id: &str,
        space_id: &str,
    ) -> Result<(), OrchestratorError> {
        let conn = self.spaces_conn()?;
        let tx = Transaction::new_unchecked(&conn, TransactionBehavior::Immediate)?;
        crate::apps::get_app_in(&tx, owner, app_id, false)?;
        let row = get_space_in(&tx, owner, space_id).map_err(|_| not_found())?;
        if row.app_id.as_deref() != Some(app_id) {
            return Err(not_found());
        }
        if space_blocked_in(&tx, space_id)? {
            return Err(OrchestratorError::Conflict(
                "a run is still live on this Space; stop it first".into(),
            ));
        }
        erase_space_rows(&tx, space_id)?;
        tx.commit()?;
        Ok(())
    }
}

fn not_found() -> OrchestratorError {
    OrchestratorError::NotFound("space not found".into())
}

pub(crate) fn space_blocked_in(
    conn: &rusqlite::Connection,
    space_id: &str,
) -> Result<bool, OrchestratorError> {
    let live: i64 = conn.query_row(
        &format!("SELECT COUNT(*) FROM runs WHERE space_id = ?1 AND state IN {LIVE_RUN_STATES}"),
        params![space_id],
        |r| r.get(0),
    )?;
    if live > 0 {
        return Ok(true);
    }
    let reserved: i64 = conn.query_row(
        "SELECT COUNT(*) FROM run_reservations WHERE workspace_id = ?1",
        params![space_id],
        |r| r.get(0),
    )?;
    Ok(reserved > 0)
}

/// Deletes every row a Space owns, in one transaction.
pub(crate) fn erase_space_rows(
    conn: &rusqlite::Connection,
    space_id: &str,
) -> Result<(), OrchestratorError> {
    conn.execute("DELETE FROM threads WHERE space_id = ?1", params![space_id])?;
    conn.execute(
        "DELETE FROM space_create_keys WHERE space_id = ?1",
        params![space_id],
    )?;
    conn.execute("DELETE FROM spaces WHERE space_id = ?1", params![space_id])?;
    Ok(())
}

/// Removes the workspace tree of an erased Space. Best effort: a failure is logged, because the
/// rows are already gone and the next storage sweep collects what is left.
pub fn remove_space_tree(space_id: &str) {
    let layout = vam_storage::Drive9Layout::new(crate::api::drive9_root());
    if let Err(e) = vam_storage::remove_workspace_tree(&layout, space_id) {
        tracing::warn!(
            space_id,
            "workspace tree of an erased Space not removed: {e}"
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn idle_ttl_is_capped_at_thirty_days_and_keep_never_expires() {
        assert!(Retention::parse("idle_ttl", Some(MAX_IDLE_TTL_SECS + 1)).is_err());
        assert!(Retention::parse("idle_ttl", Some(-1)).is_err());
        assert!(Retention::parse("forever", None).is_err());
        assert_eq!(
            Retention::parse("idle_ttl", None).unwrap(),
            Retention::IdleTtl(MAX_IDLE_TTL_SECS)
        );
        assert_eq!(Retention::IdleTtl(60).expires_at(100, false), Some(160));
        assert_eq!(Retention::IdleTtl(60).expires_at(100, true), None);
        assert_eq!(Retention::Keep.expires_at(100, false), None);
    }

    #[test]
    fn a_shared_app_defaults_to_thirty_days_and_a_personal_app_keeps() {
        assert_eq!(
            Retention::from_stored(None, true),
            Retention::IdleTtl(MAX_IDLE_TTL_SECS)
        );
        assert_eq!(Retention::from_stored(None, false), Retention::Keep);
        assert_eq!(
            Retention::from_stored(Some("{\"mode\":\"keep\"}"), true),
            Retention::Keep
        );
        assert_eq!(
            Retention::from_stored(Some("not json"), true),
            Retention::IdleTtl(MAX_IDLE_TTL_SECS)
        );
    }
}
