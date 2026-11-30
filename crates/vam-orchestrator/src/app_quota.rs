//! Per-App quotas (design `vam-apps-spaces.md`, Phase 6): how many runs may be in flight at once
//! and how many Spaces the App may make per minute. Both are counted per App, so one site cannot
//! use up the owner's personal capacity. The owner sets them while the App is `staging`; once it
//! is `prod` only an org admin does.

use rusqlite::{params, Connection, OptionalExtension, Transaction, TransactionBehavior};

use crate::apps::{get_app_in, STAGE_PROD};
use crate::error::OrchestratorError;
use crate::workflow::SqliteWorkflowStore;

pub const DEFAULT_MAX_CONCURRENT_RUNS: i64 = 10;
pub const DEFAULT_SPACE_CREATES_PER_MINUTE: i64 = 30;
const MAX_QUOTA: i64 = 100_000;

/// Run states that hold compute. A run parked on an approval holds none and does not count.
const RUNNING_STATES: &str = "('PENDING','RUNNING','SUSPENDING')";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AppQuota {
    pub max_concurrent_runs: i64,
    pub space_creates_per_minute: i64,
}

impl Default for AppQuota {
    fn default() -> Self {
        Self {
            max_concurrent_runs: DEFAULT_MAX_CONCURRENT_RUNS,
            space_creates_per_minute: DEFAULT_SPACE_CREATES_PER_MINUTE,
        }
    }
}

impl AppQuota {
    /// A quota from a request body; a missing field keeps `base`'s value.
    pub fn from_request(
        value: &serde_json::Value,
        base: AppQuota,
    ) -> Result<Self, OrchestratorError> {
        let field = |name: &str, current: i64| -> Result<i64, OrchestratorError> {
            match value.get(name) {
                None => Ok(current),
                Some(v) => v
                    .as_i64()
                    .filter(|n| (1..=MAX_QUOTA).contains(n))
                    .ok_or_else(|| {
                        OrchestratorError::InvalidContract(format!(
                            "{name} must be a whole number from 1 to {MAX_QUOTA}"
                        ))
                    }),
            }
        };
        Ok(Self {
            max_concurrent_runs: field("maxConcurrentRuns", base.max_concurrent_runs)?,
            space_creates_per_minute: field(
                "spaceCreatesPerMinute",
                base.space_creates_per_minute,
            )?,
        })
    }

    pub fn to_json(self) -> serde_json::Value {
        serde_json::json!({
            "maxConcurrentRuns": self.max_concurrent_runs,
            "spaceCreatesPerMinute": self.space_creates_per_minute,
        })
    }

    fn from_stored(text: Option<&str>) -> Self {
        text.and_then(|t| serde_json::from_str::<serde_json::Value>(t).ok())
            .and_then(|v| Self::from_request(&v, Self::default()).ok())
            .unwrap_or_default()
    }
}

pub(crate) fn init_schema(conn: &Connection) -> Result<(), OrchestratorError> {
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS app_space_creates (
            app_id TEXT NOT NULL,
            minute INTEGER NOT NULL,
            n INTEGER NOT NULL,
            PRIMARY KEY (app_id, minute)
        );",
    )?;
    Ok(())
}

/// Counts one Space create against the App's per-minute quota, inside the caller's transaction.
/// A refused create counts nothing.
pub(crate) fn charge_space_create(
    tx: &Connection,
    app_id: &str,
    now: i64,
) -> Result<(), OrchestratorError> {
    let text: Option<String> = tx
        .query_row(
            "SELECT quotas_json FROM apps WHERE app_id = ?1",
            params![app_id],
            |r| r.get(0),
        )
        .optional()?
        .flatten();
    let limit = AppQuota::from_stored(text.as_deref()).space_creates_per_minute;
    let minute = now / 60;
    tx.execute(
        "DELETE FROM app_space_creates WHERE minute < ?1",
        params![minute - 5],
    )?;
    let used: i64 = tx
        .query_row(
            "SELECT n FROM app_space_creates WHERE app_id = ?1 AND minute = ?2",
            params![app_id, minute],
            |r| r.get(0),
        )
        .optional()?
        .unwrap_or(0);
    if used >= limit {
        return Err(OrchestratorError::QuotaExceeded {
            reason: "app_space_rate",
            limit,
            retry_after_secs: (60 - now % 60).max(1) as u64,
        });
    }
    tx.execute(
        "INSERT INTO app_space_creates (app_id, minute, n) VALUES (?1, ?2, 1) \
         ON CONFLICT(app_id, minute) DO UPDATE SET n = n + 1",
        params![app_id, minute],
    )?;
    Ok(())
}

impl SqliteWorkflowStore {
    /// The App's quota: its stored values, else the defaults.
    pub fn app_quota(&self, app_id: &str) -> Result<AppQuota, OrchestratorError> {
        let conn = self.apps_conn()?;
        let text: Option<Option<String>> = conn
            .query_row(
                "SELECT quotas_json FROM apps WHERE app_id = ?1",
                params![app_id],
                |r| r.get(0),
            )
            .optional()?;
        let text = text.ok_or_else(|| OrchestratorError::NotFound("app not found".into()))?;
        Ok(AppQuota::from_stored(text.as_deref()))
    }

    /// Sets the quota of a shared, active App. The owner may while the App is `staging`; once it
    /// is `prod` only an org admin may (403 otherwise).
    pub fn set_app_quota(
        &self,
        viewer: &str,
        app_id: &str,
        org_admin: bool,
        body: &serde_json::Value,
    ) -> Result<AppQuota, OrchestratorError> {
        let conn = self.apps_conn()?;
        let tx = Transaction::new_unchecked(&conn, TransactionBehavior::Immediate)?;
        let app = get_app_in(&tx, viewer, app_id, org_admin)?;
        if app.kind == "personal" {
            return Err(OrchestratorError::InvalidContract(
                "a personal app has no quota; only a shared App does".into(),
            ));
        }
        if app.deactivated_at.is_some() {
            return Err(OrchestratorError::Conflict(
                "the App is deactivated; its quota cannot change".into(),
            ));
        }
        let (stage, current): (String, Option<String>) = tx.query_row(
            "SELECT stage, quotas_json FROM apps WHERE app_id = ?1",
            params![app_id],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?;
        if stage == STAGE_PROD && !org_admin {
            return Err(OrchestratorError::PermissionDenied(
                "a prod App's quota can be changed only by an org admin".into(),
            ));
        }
        let quota = AppQuota::from_request(body, AppQuota::from_stored(current.as_deref()))?;
        tx.execute(
            "UPDATE apps SET quotas_json = ?2 WHERE app_id = ?1",
            params![app_id, quota.to_json().to_string()],
        )?;
        tx.commit()?;
        Ok(quota)
    }

    /// Refuses a new run of a shared App that is at its concurrent-run quota (429
    /// `app_run_quota`). Steers and queued messages are not new runs and never reach this.
    pub fn check_run_quota(&self, app_id: &str) -> Result<(), OrchestratorError> {
        let limit = self.app_quota(app_id)?.max_concurrent_runs;
        let conn = self.apps_conn()?;
        let running: i64 = conn.query_row(
            &format!("SELECT COUNT(*) FROM runs WHERE app_id = ?1 AND state IN {RUNNING_STATES}"),
            params![app_id],
            |r| r.get(0),
        )?;
        if running >= limit {
            return Err(OrchestratorError::QuotaExceeded {
                reason: "app_run_quota",
                limit,
                retry_after_secs: 5,
            });
        }
        Ok(())
    }
}

/// Runs, tokens and spend of one Space of an App, including Spaces since erased.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SpaceUsage {
    pub space_id: String,
    pub runs: i64,
    pub prompt_tokens: i64,
    pub completion_tokens: i64,
    pub spend_micro: i64,
    /// The Space is gone (erased or reaped); its runs still count here.
    pub erased: bool,
}

impl SqliteWorkflowStore {
    /// Per-Space usage of an App from `run_metering` (no new metering). `since` and `until` are
    /// unix seconds on the run's creation time. A Space with no runs in the window reads zero.
    pub fn app_usage(
        &self,
        owner: &str,
        app_id: &str,
        space_id: Option<&str>,
        since: Option<i64>,
        until: Option<i64>,
    ) -> Result<Vec<SpaceUsage>, OrchestratorError> {
        let conn = self.apps_conn()?;
        get_app_in(&conn, owner, app_id, false)?;
        let mut stmt = conn.prepare(
            "SELECT u.space_id, COUNT(r.run_id), COALESCE(SUM(m.prompt_tokens), 0), \
             COALESCE(SUM(m.completion_tokens), 0), COALESCE(SUM(m.spend_micro), 0), \
             EXISTS(SELECT 1 FROM spaces x WHERE x.space_id = u.space_id) \
             FROM (SELECT space_id, created_at FROM spaces WHERE owner_user_id = ?1 AND app_id = ?2 \
                   UNION \
                   SELECT DISTINCT space_id, 0 FROM runs WHERE app_id = ?2 \
                     AND space_id IS NOT NULL \
                     AND space_id NOT IN (SELECT space_id FROM spaces)) u \
             LEFT JOIN runs r ON r.space_id = u.space_id AND r.app_id = ?2 \
               AND (?3 IS NULL OR r.created_at >= ?3) AND (?4 IS NULL OR r.created_at < ?4) \
             LEFT JOIN run_metering m ON m.run_id = r.run_id \
             WHERE (?5 IS NULL OR u.space_id = ?5) \
             GROUP BY u.space_id ORDER BY u.created_at, u.space_id",
        )?;
        let rows = stmt.query_map(params![owner, app_id, since, until, space_id], |r| {
            Ok(SpaceUsage {
                space_id: r.get(0)?,
                runs: r.get(1)?,
                prompt_tokens: r.get(2)?,
                completion_tokens: r.get(3)?,
                spend_micro: r.get(4)?,
                erased: r.get::<_, i64>(5)? == 0,
            })
        })?;
        Ok(rows.collect::<Result<_, _>>()?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_quota_takes_whole_numbers_in_range_and_keeps_unsent_fields() {
        let base = AppQuota::default();
        let q = AppQuota::from_request(&json!({"maxConcurrentRuns": 3}), base).unwrap();
        assert_eq!(q.max_concurrent_runs, 3);
        assert_eq!(q.space_creates_per_minute, DEFAULT_SPACE_CREATES_PER_MINUTE);
        for bad in [
            json!({"maxConcurrentRuns": 0}),
            json!({"spaceCreatesPerMinute": 100001}),
            json!({"maxConcurrentRuns": "5"}),
            json!({"maxConcurrentRuns": 1.5}),
        ] {
            assert!(AppQuota::from_request(&bad, base).is_err(), "{bad}");
        }
        assert_eq!(AppQuota::from_stored(Some("garbage")), base);
        assert_eq!(AppQuota::from_stored(None), base);
    }

    #[test]
    fn a_space_create_over_the_minute_quota_is_refused_and_counts_nothing() {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(
            "CREATE TABLE apps (app_id TEXT PRIMARY KEY, quotas_json TEXT);
             INSERT INTO apps VALUES ('a', '{\"spaceCreatesPerMinute\":2}');",
        )
        .unwrap();
        init_schema(&conn).unwrap();
        charge_space_create(&conn, "a", 600).unwrap();
        charge_space_create(&conn, "a", 610).unwrap();
        let err = charge_space_create(&conn, "a", 615).unwrap_err();
        assert!(matches!(
            err,
            OrchestratorError::QuotaExceeded {
                reason: "app_space_rate",
                limit: 2,
                ..
            }
        ));
        // The next minute starts clean.
        charge_space_create(&conn, "a", 660).unwrap();
    }
}
