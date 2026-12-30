//! The reaper of idle workspaces, and the finishing of removals that were cut off (DS-R438,
//! DS-R444, DS-R445).

use std::collections::HashMap;
use std::sync::{Arc, MutexGuard};

use rusqlite::{params, OptionalExtension};
use vam_storage::Drive9Layout;

use super::removing::{Removed, Remover, Stopped, Why};
use super::{Retention, DEACTIVATION_GRACE_SECS};
use crate::app_queue::SpaceQueues;
use crate::data_sets::removals::{Asker, SpaceMark};
use crate::data_sets::{histories, State, HISTORY_WAIT};
use crate::error::OrchestratorError;
use crate::page_data::turn::{finish_where_free, hold_if_free};
use crate::workflow::SqliteWorkflowStore;

/// Who a removal that nobody asked for is noted as.
const REAPER: &str = "vam";
/// How long the reaper leaves a workspace alone that could not be emptied or deleted (DS-R437).
const LEAVE_ALONE_SECS: i64 = 24 * 3600;
/// How often a removal that could not be finished is tried again.
const TRY_AGAIN_SECS: i64 = 3600;

/// What one round of the reaper did.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Reaped {
    pub deleted: Vec<String>,
    /// Those that have only their apps with data now.
    pub emptied: Vec<String>,
}

/// A workspace that may be idle for too long.
struct Candidate {
    space_id: String,
    owner: String,
    app_id: String,
    last_active_at: i64,
    keep: bool,
    reason: &'static str,
}

/// Finishes the removals of whole workspaces that were cut off, in those that are free now. One
/// that failed is tried once an hour, or now with `all`.
pub fn finish_removals(
    store: &Arc<SqliteWorkflowStore>,
    layout: &Drive9Layout,
    queues: &SpaceQueues,
    now: i64,
    all: bool,
) -> Result<Reaped, OrchestratorError> {
    let mut done = Reaped::default();
    if store.is_degraded() {
        return Ok(done);
    }
    for mark in store.started_space_marks()? {
        let space = mark.space_id.as_str();
        if !all && store.is_left_alone(space, now) {
            continue;
        }
        let Some(_held) = hold_if_free(store, layout, queues, space)? else {
            continue;
        };
        match Remover::new(store, layout).finish(space) {
            Ok(Some(removed)) => {
                store.leave_alone_until(space, None);
                if !mark.facts.reason.is_empty() {
                    done.note(store, &mark, removed);
                }
            }
            Ok(None) => {}
            Err(_) => store.leave_alone_until(space, Some(now + TRY_AGAIN_SECS)),
        }
    }
    Ok(done)
}

impl Reaped {
    fn note(&mut self, store: &SqliteWorkflowStore, mark: &SpaceMark, removed: Removed) {
        let mut facts = serde_json::json!({
            "spaceId": mark.space_id, "appId": mark.facts.app_id,
            "ownerUserId": mark.owner_user_id, "reason": mark.facts.reason,
        });
        let event = match removed {
            Removed::Deleted => {
                self.deleted.push(mark.space_id.clone());
                "space.reaped"
            }
            Removed::Emptied { apps_kept } => {
                self.emptied.push(mark.space_id.clone());
                facts["appsKept"] = apps_kept.into();
                "space.emptied"
            }
        };
        let facts = facts.to_string();
        if let Err(e) = store.record_audit_event("space-retention", event, facts.as_bytes()) {
            tracing::warn!(space_id = %mark.space_id, "audit of a reaped Space failed: {e}");
        }
    }
}

/// One round: finishes what was cut off, then deletes every Space of a shared App that is idle
/// past its App's TTL (not kept, no live or parked run, workspace free), or empties it when it has
/// an app with data. With `all`, removals that failed lately are tried too, also those of single
/// apps.
pub fn reap(
    store: &Arc<SqliteWorkflowStore>,
    layout: &Drive9Layout,
    queues: &SpaceQueues,
    now: i64,
    all: bool,
) -> Result<Reaped, OrchestratorError> {
    if store.is_degraded() {
        return Ok(Reaped::default());
    }
    if all {
        finish_where_free(store, layout, queues)?;
    }
    let mut done = finish_removals(store, layout, queues, now, all)?;
    for candidate in store.idle_spaces(now)? {
        let space = candidate.space_id.as_str();
        if !all && store.is_left_alone(space, now) {
            continue;
        }
        let remover = Remover::new(store, layout);
        // It stays emptied until someone uses it, for as long as it has an app (DS-R438).
        if store.is_emptied(space, candidate.last_active_at)? && remover.apps_with_data(space)? > 0
        {
            continue;
        }
        let Some(_held) = hold_if_free(store, layout, queues, space)? else {
            continue;
        };
        if store.space_is_going(space)? || !store.is_still_idle(&candidate)? {
            continue;
        }
        // As for an app that is still there and can't be read (DS-R437).
        if !moved_apps_are_sound(store, layout, space)? {
            tracing::warn!(
                space_id = space,
                "an idle workspace stays: it may hold the only good copy of a moved app's data"
            );
            store.leave_alone_until(space, Some(now + LEAVE_ALONE_SECS));
            continue;
        }
        let asker = Asker {
            user_id: REAPER.to_string(),
            as_admin: false,
        };
        let removed = match remover.apps_with_data(space)? {
            0 => remover.delete(space, &candidate.owner, &asker, candidate.reason),
            _ => remover.empty(space, &candidate.owner, &asker, candidate.reason),
        };
        match removed {
            Ok(removed) => {
                store.leave_alone_until(space, None);
                let mark = SpaceMark::for_audit(
                    space,
                    &candidate.owner,
                    &candidate.app_id,
                    candidate.reason,
                );
                done.note(store, &mark, removed);
            }
            Err(Stopped {
                why: Why::InUse, ..
            }) => {}
            Err(stopped) => {
                tracing::warn!(
                    space_id = space,
                    reason = stopped.why.word(),
                    late = stopped.late,
                    "an idle workspace could not be removed"
                );
                let wait = match stopped.late {
                    true => TRY_AGAIN_SECS,
                    false => LEAVE_ALONE_SECS,
                };
                store.leave_alone_until(space, Some(now + wait));
            }
        }
    }
    Ok(done)
}

/// Whether every app that moved out of the workspace has a history to rely on. While one has
/// not, the old saves here may be all that is left of its data (team-apps TA-R18).
fn moved_apps_are_sound(
    store: &SqliteWorkflowStore,
    layout: &Drive9Layout,
    space_id: &str,
) -> Result<bool, OrchestratorError> {
    for link in store.links_of_space(space_id)? {
        let id = link.page_id.as_str();
        // A delete that is not finished may still be taken back.
        if store.started_removal(id)?.is_some() {
            return Ok(false);
        }
        // Somebody deleted the data or the app: nothing of it is wanted.
        if store.data_deleted_since(id, link.made_at)? {
            continue;
        }
        let Some(set) = store.data_set_of_page(id)? else {
            continue;
        };
        let checked = histories(layout)
            .open(id, HISTORY_WAIT)
            .and_then(|mut history| history.check_newest());
        if set.state == State::Unreadable || checked.is_err() {
            return Ok(false);
        }
    }
    Ok(true)
}

impl SqliteWorkflowStore {
    fn left_alone(&self) -> MutexGuard<'_, HashMap<String, i64>> {
        self.removals_wait.lock().unwrap_or_else(|p| p.into_inner())
    }

    pub(super) fn is_left_alone(&self, space_id: &str, now: i64) -> bool {
        self.left_alone()
            .get(space_id)
            .is_some_and(|until| now < *until)
    }

    pub(crate) fn leave_alone_until(&self, space_id: &str, until: Option<i64>) {
        let mut waits = self.left_alone();
        match until {
            Some(until) => waits.insert(space_id.to_string(), until),
            None => waits.remove(space_id),
        };
    }

    /// The Spaces of shared Apps that are past their App's TTL. A deactivated App's Spaces go once
    /// its grace has passed, kept or not.
    fn idle_spaces(&self, now: i64) -> Result<Vec<Candidate>, OrchestratorError> {
        let conn = self.spaces_conn()?;
        let mut stmt = conn.prepare(
            "SELECT s.space_id, s.owner_user_id, a.app_id, s.last_active_at, s.keep,
                    a.retention_json, a.deactivated_at
             FROM spaces s JOIN apps a ON a.app_id = s.app_id WHERE a.kind = 'shared'",
        )?;
        let rows = stmt.query_map([], |r| {
            let candidate = Candidate {
                space_id: r.get(0)?,
                owner: r.get(1)?,
                app_id: r.get(2)?,
                last_active_at: r.get(3)?,
                keep: r.get::<_, i64>(4)? != 0,
                reason: "",
            };
            Ok((
                candidate,
                r.get::<_, Option<String>>(5)?,
                r.get::<_, Option<i64>>(6)?,
            ))
        })?;
        let mut idle = Vec::new();
        for row in rows {
            let (mut candidate, retention, deactivated_at) = row?;
            candidate.reason = match deactivated_at {
                Some(at) if at + DEACTIVATION_GRACE_SECS <= now => "app_deactivated",
                Some(_) => continue,
                None => {
                    let policy = Retention::from_stored(retention.as_deref(), true);
                    match policy.expires_at(candidate.last_active_at, candidate.keep) {
                        Some(at) if at <= now => "idle_ttl",
                        _ => continue,
                    }
                }
            };
            idle.push(candidate);
        }
        Ok(idle)
    }

    fn is_still_idle(&self, candidate: &Candidate) -> Result<bool, OrchestratorError> {
        let row: Option<(i64, i64)> = self
            .spaces_conn()?
            .query_row(
                "SELECT last_active_at, keep FROM spaces WHERE space_id = ?1",
                params![candidate.space_id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;
        Ok(row == Some((candidate.last_active_at, i64::from(candidate.keep))))
    }

    /// Whether the shared agent of a workspace has been switched off for so long that its apps are
    /// only for looking (DS-R439).
    pub(crate) fn space_is_retired(
        &self,
        space_id: &str,
        now: i64,
    ) -> Result<bool, OrchestratorError> {
        let conn = self.spaces_conn()?;
        Ok(conn.query_row(
            "SELECT EXISTS (SELECT 1 FROM spaces s JOIN apps a ON a.app_id = s.app_id
                 WHERE s.space_id = ?1 AND a.kind = 'shared' AND a.deactivated_at + ?2 <= ?3)",
            params![space_id, DEACTIVATION_GRACE_SECS, now],
            |r| r.get(0),
        )?)
    }
}
