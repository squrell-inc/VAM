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

/// How long a deactivated App's Spaces live before the reaper erases them (30 days).
pub const DEACTIVATION_GRACE_SECS: i64 = 30 * 24 * 3600;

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
    /// while a run is live on it. The caller removes the workspace tree afterwards, and the
    /// trees of the returned copy Spaces (none for a shared App, which starts no jobs).
    pub fn delete_app_space(
        &self,
        owner: &str,
        app_id: &str,
        space_id: &str,
    ) -> Result<Vec<String>, OrchestratorError> {
        let conn = self.spaces_conn()?;
        let tx = Transaction::new_unchecked(&conn, TransactionBehavior::Immediate)?;
        let app = crate::apps::get_app_in(&tx, owner, app_id, false)?;
        if app.kind != "shared" {
            return Err(OrchestratorError::InvalidContract(
                "only a shared App's Spaces are erased here; a personal Space has its own rules"
                    .into(),
            ));
        }
        let row = get_space_in(&tx, owner, space_id).map_err(|_| not_found())?;
        if row.app_id.as_deref() != Some(app_id) {
            return Err(not_found());
        }
        if space_blocked_in(&tx, space_id)? {
            return Err(OrchestratorError::Conflict(
                "a run is still live on this Space; stop it first".into(),
            ));
        }
        let copies = crate::background::copies_of(&tx, space_id)?;
        erase_space_rows(&tx, space_id)?;
        tx.commit()?;
        Ok(copies)
    }
}

impl SqliteWorkflowStore {
    /// Deletes every Space of a shared App that is idle past its App's TTL: not kept, no live or
    /// parked run, workspace not locked. Returns the ids erased. Each erase is its own
    /// transaction that re-checks the Space, so a run starting meanwhile blocks it.
    pub fn reap_expired_spaces(
        &self,
        now: i64,
        layout: &vam_storage::Drive9Layout,
    ) -> Result<Vec<String>, OrchestratorError> {
        type Candidate = (
            String,
            String,
            String,
            i64,
            Option<String>,
            i64,
            Option<i64>,
        );
        let candidates: Vec<Candidate> = {
            let conn = self.spaces_conn()?;
            let mut stmt = conn.prepare(
                "SELECT s.space_id, s.owner_user_id, a.app_id, s.last_active_at, a.retention_json, \
                 s.keep, a.deactivated_at \
                 FROM spaces s JOIN apps a ON a.app_id = s.app_id WHERE a.kind = 'shared'",
            )?;
            let rows = stmt.query_map([], |r| {
                Ok((
                    r.get(0)?,
                    r.get(1)?,
                    r.get(2)?,
                    r.get(3)?,
                    r.get(4)?,
                    r.get(5)?,
                    r.get(6)?,
                ))
            })?;
            rows.collect::<Result<_, _>>()?
        };
        let mut reaped = Vec::new();
        for (space_id, owner, app_id, last_active_at, retention, keep, deactivated_at) in candidates
        {
            // A deactivated App's Spaces go once its grace has passed, kept or not; the Spaces
            // of a live App go when idle past the App's TTL.
            let reason = match deactivated_at {
                Some(at) if at + DEACTIVATION_GRACE_SECS <= now => "app_deactivated",
                Some(_) => continue,
                None => {
                    let policy = Retention::from_stored(retention.as_deref(), true);
                    match policy.expires_at(last_active_at, keep != 0) {
                        Some(at) if at <= now => "idle_ttl",
                        _ => continue,
                    }
                }
            };
            match vam_storage::read_workspace_lock_holder(layout, &space_id) {
                Ok(None) => {}
                Ok(Some(_)) => continue,
                Err(e) => {
                    tracing::warn!(space_id, "reaper skipped a Space: lock unreadable: {e}");
                    continue;
                }
            }
            let erased = {
                let conn = self.spaces_conn()?;
                let tx = Transaction::new_unchecked(&conn, TransactionBehavior::Immediate)?;
                let still_idle = tx
                    .query_row(
                        "SELECT last_active_at, keep FROM spaces WHERE space_id = ?1",
                        params![space_id],
                        |r| Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?)),
                    )
                    .optional()?
                    .is_some_and(|(at, keep_now)| at == last_active_at && keep_now == keep);
                if still_idle && !space_blocked_in(&tx, &space_id)? {
                    let copies = crate::background::copies_of(&tx, &space_id)?;
                    erase_space_rows(&tx, &space_id)?;
                    tx.commit()?;
                    Some(copies)
                } else {
                    None
                }
            };
            if let Some(copies) = erased {
                for copy in copies {
                    remove_space_tree_in(layout, &copy);
                }
                remove_space_tree_in(layout, &space_id);
                let payload = serde_json::json!({
                    "spaceId": space_id, "appId": app_id, "ownerUserId": owner,
                    "reason": reason,
                })
                .to_string();
                if let Err(e) =
                    self.record_audit_event("space-retention", "space.reaped", payload.as_bytes())
                {
                    tracing::warn!(space_id, "audit of a reaped Space failed: {e}");
                }
                reaped.push(space_id);
            }
        }
        Ok(reaped)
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
    // The Space's background copies, their job rows and open review gates go in the same
    // transaction (BG-R31); the caller removes the copies' trees ([`crate::background::copies_of`]).
    crate::background::erase_copies_in(conn, space_id)?;
    // Content goes now: the prompts and results of the Space's runs, queued messages and
    // notifications. The run rows stay with their state and metering, so usage and billing
    // still add up; they no longer carry anything a customer said.
    conn.execute(
        "DELETE FROM run_inbox WHERE run_id IN (SELECT run_id FROM runs WHERE space_id = ?1)",
        params![space_id],
    )?;
    // The route picks of the Space's runs (TR-R14). The run rows stay, as above; the picks go.
    conn.execute(
        "DELETE FROM run_routes WHERE run_id IN (SELECT run_id FROM runs WHERE space_id = ?1)",
        params![space_id],
    )?;
    // The per-run hook context rows (MPB-R20): system-prompt material the Space's runs kept.
    crate::hook_context::delete_rows_of_space(conn, space_id)?;
    // The saved machines of the Space's parked runs (SU-R10).
    crate::suspend::drop_rows_of_space(conn, space_id)?;
    // Gap notes name the Space only so this delete can find them (GN-R10).
    crate::gap_notes::delete_rows_of_space(conn, space_id)?;
    // The task boards of the Space's threads (TB-R14).
    crate::task_board::delete_rows_of_space(conn, space_id)?;
    // The saved tool choices and the chat pauses. Run and grant marks stay: ids and a cause,
    // which other runs may lead back to.
    conn.execute(
        "DELETE FROM tool_choices WHERE space_id = ?1",
        params![space_id],
    )?;
    conn.execute(
        "DELETE FROM paused_marks WHERE kind = 'chat' AND key1 = ?1",
        params![space_id],
    )?;
    conn.execute(
        "UPDATE runs SET spec_json = NULL, result_json = NULL WHERE space_id = ?1",
        params![space_id],
    )?;
    conn.execute(
        "DELETE FROM notifications WHERE space_id = ?1",
        params![space_id],
    )?;
    // Share links (SL-R16, erase half): who may read the Space's pages and who did. By subquery
    // on `pages.space_id`, so it holds whether or not the page rows themselves are erased here.
    conn.execute(
        "DELETE FROM page_audience_users
         WHERE page_id IN (SELECT page_id FROM pages WHERE space_id = ?1)",
        params![space_id],
    )?;
    conn.execute(
        "DELETE FROM page_reads WHERE page_id IN (SELECT page_id FROM pages WHERE space_id = ?1)",
        params![space_id],
    )?;
    // The pins of the Space's pages and the tool card pins that refresh in it (DB-R16).
    crate::pins::delete_rows_of_space(conn, space_id)?;
    // The Space's pages and their versions (PG-R28); the manifests go with the Space's tree.
    conn.execute(
        "DELETE FROM page_versions WHERE page_id IN (SELECT page_id FROM pages WHERE space_id = ?1)",
        params![space_id],
    )?;
    conn.execute("DELETE FROM pages WHERE space_id = ?1", params![space_id])?;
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
    remove_space_tree_in(&layout, space_id);
}

pub fn remove_space_tree_in(layout: &vam_storage::Drive9Layout, space_id: &str) {
    if let Err(e) = vam_storage::remove_workspace_tree(layout, space_id) {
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

    /// SL-R16 (erase half): erasing a Space deletes the audience and read rows of its pages
    /// and leaves another Space's pages alone.
    #[test]
    fn vam_orchestrator_space_erase_removes_audience_and_reads() {
        use crate::pages::NewVersion;
        use crate::workflow::SqliteWorkflowStore;
        let store = SqliteWorkflowStore::in_memory().unwrap();
        let mut ids = Vec::new();
        for space in ["sp_gone", "sp_kept"] {
            let page = store
                .publish_page_version(&NewVersion {
                    owner_user_id: "local",
                    space_id: space,
                    path: "a.html",
                    kind: "document",
                    title: "A",
                    size: None,
                    refresh_note: None,
                    agent_urn: "urn:vam:agent:x",
                    agent_version: "1.0.0",
                    thread_id: "th_1",
                    manifest_hash: "h",
                    source_manifest: None,
                    run_id: "run-1",
                    call_id: "call-1",
                    bytes_total: 1,
                    asset_count: 0,
                    clean_report: "[]",
                })
                .unwrap();
            ids.push(page.page_id);
        }
        let conn = store.connection.lock().unwrap();
        for id in &ids {
            conn.execute(
                "INSERT INTO page_audience_users (page_id, user_id, added_at) VALUES (?1, 'u1', 1)",
                params![id],
            )
            .unwrap();
            conn.execute(
                "INSERT INTO page_reads (page_id, reader_user_id, day, version, count, first_at, last_at)
                 VALUES (?1, 'u1', '2026-12-08', 1, 1, 1, 1)",
                params![id],
            )
            .unwrap();
        }
        erase_space_rows(&conn, "sp_gone").unwrap();
        let count = |table: &str, id: &str| -> i64 {
            conn.query_row(
                &format!("SELECT COUNT(*) FROM {table} WHERE page_id = ?1"),
                params![id],
                |r| r.get(0),
            )
            .unwrap()
        };
        assert_eq!(count("page_audience_users", &ids[0]), 0);
        assert_eq!(count("page_reads", &ids[0]), 0);
        assert_eq!(count("page_audience_users", &ids[1]), 1);
        assert_eq!(count("page_reads", &ids[1]), 1);
    }

    #[test]
    fn erasing_a_space_deletes_this_run_choices() {
        use crate::whose_words::testing::Chat;

        let gone = Chat::new();
        let kept = gone.elsewhere();
        for (chat, run, session) in [(&gone, "run-1", "sess-1"), (&kept, "run-2", "sess-2")] {
            chat.clear_run(run, session);
            chat.sql(
                "INSERT INTO tool_choices \
                 (choice_id, space_id, run_id, target, decision, created_at, approval_id) \
                 VALUES (?1, ?1, ?2, 'builtin:write_file', 'allow', 0, 'a')",
                [chat.space.as_str(), run],
            );
        }
        let conn = gone.store.connection.lock().unwrap();
        erase_space_rows(&conn, &gone.space).unwrap();
        let count = |space: &str| -> i64 {
            conn.query_row(
                "SELECT COUNT(*) FROM tool_choices WHERE space_id = ?1 AND run_id <> ''",
                [space],
                |row| row.get(0),
            )
            .unwrap()
        };
        assert_eq!(count(&gone.space), 0);
        assert_eq!(count(&kept.space), 1);
    }

    #[test]
    fn erasing_a_space_deletes_its_choices() {
        use crate::whose_words::testing::Chat;
        use crate::whose_words::{check_session, note_flagged};

        let gone = Chat::new();
        let kept = gone.elsewhere();
        for (chat, run, session) in [(&gone, "run-1", "sess-1"), (&kept, "run-2", "sess-2")] {
            chat.clear_run(run, session);
            note_flagged(&chat.store, session, run);
            chat.sql(
                "INSERT INTO tool_choices \
                 (choice_id, space_id, target, decision, created_at, approval_id) \
                 VALUES (?1, ?1, 'builtin:write_file', 'allow', 0, 'a')",
                [&chat.space],
            );
        }
        let conn = gone.store.connection.lock().unwrap();
        erase_space_rows(&conn, &gone.space).unwrap();
        let count =
            |sql: &str, key: &str| -> i64 { conn.query_row(sql, [key], |row| row.get(0)).unwrap() };
        let choices = "SELECT COUNT(*) FROM tool_choices WHERE space_id = ?1";
        let chats = "SELECT COUNT(*) FROM paused_marks WHERE kind = 'chat' AND key1 = ?1";
        let runs = "SELECT COUNT(*) FROM paused_marks WHERE kind = 'run' AND key1 = ?1";
        assert_eq!(count(choices, &gone.space), 0);
        assert_eq!(count(chats, &gone.space), 0);
        assert_eq!(count(choices, &kept.space), 1);
        assert_eq!(count(chats, &kept.space), 1);
        // Other runs may lead back to a run's mark.
        assert_eq!(count(runs, "run-1"), 1);
        drop(conn);
        assert!(!matches!(
            check_session(&gone.store, "sess-1"),
            crate::whose_words::Verdict::Clear(_)
        ));
    }
}
