//! How long an App's idle Spaces live, and the ways a Space is kept or erased (design
//! `vam-apps-spaces.md`, Phase 6). A shared App defaults to `idle_ttl` of 30 days; a personal App
//! keeps its Spaces. The App's owner changes the policy while the App is `staging`; once it is
//! `prod` only an org admin does, the same rule as the limit and the App's secrets.

pub mod asking;
pub mod reaping;
pub mod removing;
#[cfg(test)]
pub(crate) mod tests;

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
    erase_space_rows_except(conn, space_id, &[])?;
    conn.execute(
        "DELETE FROM space_create_keys WHERE space_id = ?1",
        params![space_id],
    )?;
    conn.execute("DELETE FROM spaces WHERE space_id = ?1", params![space_id])?;
    Ok(())
}

/// Deletes every row a Space owns but its own row, the caller's ref, and the pages in `kept` with
/// what belongs to them (DS-R436). The notice of a stuck removal is not the Space's to delete
/// (DS-R445).
pub(crate) fn erase_space_rows_except(
    conn: &rusqlite::Connection,
    space_id: &str,
    kept: &[String],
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
    let notices: Vec<(String, String, String)> = {
        let mut stmt =
            conn.prepare("SELECT id, kind, subject_key FROM notifications WHERE space_id = ?1")?;
        let rows = stmt.query_map(params![space_id], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?;
        rows.collect::<Result<_, _>>()?
    };
    for (id, kind, subject) in notices {
        // A resolved one has its id behind its subject.
        let subject = subject.split_once('#').map_or(subject.as_str(), |(s, _)| s);
        let stays = match crate::notifications::Kind::parse(&kind) {
            Some(crate::notifications::Kind::WorkspaceRemovalStuck) => true,
            Some(crate::notifications::Kind::AppDataNotSaved) => kept.iter().any(|p| p == subject),
            _ => false,
        };
        if !stays {
            conn.execute("DELETE FROM notifications WHERE id = ?1", params![id])?;
        }
    }
    // The tool card pins that refresh in the Space, and its pages with their versions, pins,
    // audience and read log (DB-R16, PG-R28, SL-R16). The manifests go with the Space's tree.
    crate::pins::delete_tool_cards_of_space(conn, space_id)?;
    let pages: Vec<String> = {
        let mut stmt = conn.prepare("SELECT page_id FROM pages WHERE space_id = ?1")?;
        let rows = stmt.query_map(params![space_id], |r| r.get(0))?;
        rows.collect::<Result<_, _>>()?
    };
    for page in pages.iter().filter(|page| !kept.contains(page)) {
        crate::pages::delete_page_rows(conn, page)?;
    }
    // Also of the apps that moved out: their chats were here (team-apps TA-R20).
    conn.execute(
        "UPDATE pages SET origin_thread_id = '', refresh_thread_id = NULL WHERE space_id = ?1
            OR page_id IN
                (SELECT page_id FROM app_copies WHERE space_id = ?1 AND kind = 'moved')",
        params![space_id],
    )?;
    // The links of the copies taken here go with the workspace (team-apps TA-R144). The `moved`
    // ones stay while old saves need them (TA-R18).
    conn.execute(
        "DELETE FROM app_copies WHERE space_id = ?1 AND kind = 'copy'",
        params![space_id],
    )?;
    // The questions of threads that wait for the person go with their threads (TM-R512).
    conn.execute(
        "DELETE FROM prepared_threads WHERE space_id = ?1",
        params![space_id],
    )?;
    conn.execute("DELETE FROM threads WHERE space_id = ?1", params![space_id])?;
    Ok(())
}

/// Removes the workspace tree of an erased Space.
pub fn remove_space_tree(store: &SqliteWorkflowStore, space_id: &str) {
    let layout = vam_storage::Drive9Layout::new(crate::api::drive9_root());
    remove_space_tree_in(store, &layout, space_id);
}

/// Removes a workspace's files and disk images. Its pieces are noted first, so that the daily
/// clean-up can remove those that nothing else uses (DS-R424). Best effort: a failure is logged,
/// and the files stay.
pub fn remove_space_tree_in(
    store: &SqliteWorkflowStore,
    layout: &vam_storage::Drive9Layout,
    space_id: &str,
) {
    if let Err(e) = remove_tree(store, layout, space_id, None) {
        tracing::warn!(
            space_id,
            "workspace tree of an erased Space not removed: {e}"
        );
    }
}

/// Which marks the pieces of a workspace's lists belong to: the removal that is under way, and
/// every app data that was deleted there or, for a background copy, in its main workspace.
fn marks_of_lists(
    store: &SqliteWorkflowStore,
    space_id: &str,
    removal: Option<&crate::data_sets::removals::SpaceMark>,
) -> Result<Vec<crate::cleanup::pieces::MarkFiles>, OrchestratorError> {
    use crate::cleanup::pieces::MarkFiles;
    let main = match removal {
        Some(mark) => mark.space_id.clone(),
        None => crate::background::main_space_of_copy(store, space_id)
            .unwrap_or_else(|| space_id.to_string()),
    };
    let mut marks: Vec<MarkFiles> = removal.map(|m| MarkFiles::All(m.id)).into_iter().collect();
    for data in store.removals_in_space(&main)? {
        let folders = crate::cleanup::folders_of(&data);
        marks.push(MarkFiles::In(data.id, folders));
    }

    Ok(marks)
}

/// [`remove_space_tree_in`] that tells what went wrong. `mark` is the removal that all pieces
/// belong to.
pub(crate) fn remove_tree(
    store: &SqliteWorkflowStore,
    layout: &vam_storage::Drive9Layout,
    space_id: &str,
    mark: Option<&crate::data_sets::removals::SpaceMark>,
) -> Result<(), OrchestratorError> {
    use std::io::ErrorKind;
    let failed = |e: vam_storage::Drive9Error| OrchestratorError::Core(e.to_string());
    let dir = layout.manifests_dir(space_id);
    let mut lists = Vec::new();
    for name in vam_storage::names_in(&dir).map_err(failed)? {
        let list = match std::fs::read_to_string(dir.join(&name)) {
            Ok(text) => vam_storage::MerkleManifest::deserialize(&text).ok(),
            Err(e) if e.kind() == ErrorKind::NotFound => continue,
            Err(e) if e.kind() == ErrorKind::InvalidData => None,
            // The disk may answer next time. Until then the folder stays, to be noted then.
            Err(e) => {
                return Err(OrchestratorError::Core(format!(
                    "a list can't be read: {e}"
                )))
            }
        };
        // A damaged list names nothing. What only it had stays in the shared store.
        match list {
            Some(list) => lists.push(list),
            None => tracing::warn!(space_id, "a saved file list could not be noted"),
        }
    }
    if !lists.is_empty() {
        let lists: Vec<&vam_storage::MerkleManifest> = lists.iter().collect();
        let marks = marks_of_lists(store, space_id, mark)?;
        crate::cleanup::note_lists(store, layout, &lists, &marks)?;
    }
    vam_storage::remove_workspace_tree(layout, space_id).map_err(failed)
}
