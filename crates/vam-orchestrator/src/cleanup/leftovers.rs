//! The saved work of failed runs (DS-R422), and app data that nothing points to (DS-R412).

use std::collections::BTreeSet;
use std::path::Path;

use rusqlite::{params, OptionalExtension};
use vam_storage::names_in;

use super::clock::DAY_MS;
use super::items::{self, Kind};
use super::{Cleaned, Cleaner, Step, WAIT_MS};
use crate::error::OrchestratorError;
use crate::events::TYPE_WORKSPACE_APP_DATA_ORPHAN_KEPT;

fn unreadable(e: vam_storage::Drive9Error) -> OrchestratorError {
    OrchestratorError::Core(format!("a folder can't be read: {e}"))
}

impl Cleaner<'_> {
    /// Removes the folders of `kept/`, and of ended sessions in `sessions/`, that have been there
    /// for 30 counted days, except where one may hold the only newest data of an app.
    pub(super) fn clean_kept(&self, done: &mut Cleaned) -> Result<(), OrchestratorError> {
        let kept = names_in(&self.layout.kept_dir()).map_err(unreadable)?;
        for name in self.due(Kind::Kept, &kept, done)? {
            if !self.remove_folder(Kind::Kept, &self.layout.kept_dir(), &name, done)? {
                continue;
            }
            self.store.pages_conn()?.execute(
                "UPDATE workspace_kept SET state = 'removed' WHERE kept_id = ?1",
                [&name],
            )?;
            done.removed("saved_work", 1);
            (self.watch)(Step::KeptRemoved);
        }
        let mut ended = Vec::new();
        for name in names_in(&self.layout.sessions_dir()).map_err(unreadable)? {
            if self.has_ended(&name)? {
                ended.push(name);
            }
        }
        for name in self.due(Kind::Session, &ended, done)? {
            if self.remove_folder(Kind::Session, &self.layout.sessions_dir(), &name, done)? {
                done.removed("ended_session", 1);
            }
        }
        Ok(())
    }

    /// Which of these folders have been there for 30 counted days and hold nothing that is
    /// missing elsewhere.
    fn due(
        &self,
        kind: Kind,
        there: &[String],
        done: &mut Cleaned,
    ) -> Result<Vec<String>, OrchestratorError> {
        items::forget_gone(self.store, kind, "", there)?;
        let mut due = Vec::new();
        for name in there {
            let now = self.counted.ms;
            let since = items::first_seen(self.store, kind, "", name, now)?;
            if now - since < WAIT_MS {
                done.kept("waiting");
            } else if self.may_be_the_only_copy(name)? {
                done.kept("app_data_not_safe");
            } else {
                due.push(name.clone());
            }
        }
        Ok(due)
    }

    /// Removes one folder of `dir`. False when it is still there.
    fn remove_folder(
        &self,
        kind: Kind,
        dir: &Path,
        name: &str,
        done: &mut Cleaned,
    ) -> Result<bool, OrchestratorError> {
        let path = dir.join(name);
        let gone = match std::fs::symlink_metadata(&path) {
            Ok(meta) if meta.is_dir() => vam_storage::remove_session_files(&path),
            Ok(_) => std::fs::remove_file(&path),
            Err(e) => Err(e),
        };
        if let Err(e) = gone.and_then(|()| super::sync(dir)) {
            tracing::error!(folder = name, "files of a session were not removed: {e}");
            done.kept("failed");
            return Ok(false);
        }
        items::forget(self.store, kind, "", name)?;
        tracing::info!(folder = name, "files of a session removed after 30 days");
        Ok(true)
    }

    /// Whether a session is over. One without a row is: its row is written before its folder.
    fn has_ended(&self, session_id: &str) -> Result<bool, OrchestratorError> {
        Ok(self.store.pages_conn()?.query_row(
            "SELECT NOT EXISTS (SELECT 1 FROM sessions WHERE session_id = ?1
                 AND observed_state NOT IN ('TERMINATED', 'FAILED'))",
            [session_id],
            |r| r.get(0),
        )?)
    }

    /// Whether an app of the folder's workspace has data that isn't safe, or a delete there has
    /// begun and isn't finished (DS-R443). Without knowing the workspace, whether any app has.
    fn may_be_the_only_copy(&self, kept_id: &str) -> Result<bool, OrchestratorError> {
        let conn = self.store.pages_conn()?;
        // `<session id>`, or `<session id>-<n>` when that name was taken.
        let session = kept_id
            .rsplit_once('-')
            .map_or(kept_id, |(session, _)| session);
        let space: Option<String> = conn
            .query_row(
                "SELECT workspace_id FROM workspace_kept WHERE kept_id = ?1
                 UNION ALL SELECT workspace_id FROM sessions WHERE session_id = ?1
                 UNION ALL SELECT workspace_id FROM sessions WHERE session_id = ?2
                 LIMIT 1",
                params![kept_id, session],
                |r| r.get(0),
            )
            .optional()?;
        // Rows without a page count too: this only keeps more.
        Ok(conn.query_row(
            "SELECT EXISTS (SELECT 1 FROM data_sets d
                 WHERE d.state <> 'safe' AND (?1 IS NULL OR d.space_id = ?1 OR d.space_id IN
                     (SELECT main_space_id FROM background_jobs WHERE copy_space_id = ?1)))
                 OR EXISTS (SELECT 1 FROM data_removals m
                 WHERE m.state = 'started' AND (?1 IS NULL OR m.space_id = ?1))
                 -- An app that moved out: a folder of the old workspace may be from before.
                 OR EXISTS (SELECT 1 FROM app_copies c JOIN data_sets d ON d.page_id = c.page_id
                 WHERE c.kind = 'moved' AND d.state <> 'safe' AND (?1 IS NULL OR c.space_id = ?1 OR c.space_id IN
                     (SELECT main_space_id FROM background_jobs WHERE copy_space_id = ?1)))",
            [space],
            |r| r.get(0),
        )?)
    }

    /// Tells once about each history, set-aside file or register row that nothing points to and
    /// nobody deleted. It stays. Unknown work folders go in the next pass: no move takes a day.
    pub(super) fn report_orphans(&self, done: &mut Cleaned) -> Result<(), OrchestratorError> {
        let dir = self.layout.data_sets_dir();
        // The files first: one that is made meanwhile then has its row.
        let files: BTreeSet<String> = names_in(&dir)
            .map_err(unreadable)?
            .into_iter()
            .filter(|name| name != "work")
            .collect();
        let id_of = |name: &str| {
            let id = name.split_once(".aside-").map(|(id, _)| id);
            id.or_else(|| name.strip_suffix(".db")).map(str::to_string)
        };
        let mut orphans: BTreeSet<(String, &'static str)> = BTreeSet::new();
        {
            let conn = self.store.pages_conn()?;
            let known = |id: &str| -> rusqlite::Result<(bool, bool, bool)> {
                conn.query_row(
                    "SELECT EXISTS (SELECT 1 FROM pages WHERE page_id = ?1),
                            EXISTS (SELECT 1 FROM data_sets WHERE data_set_id = ?1),
                            EXISTS (SELECT 1 FROM data_removals WHERE page_id = ?1)",
                    [id],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
                )
            };
            for id in files.iter().filter_map(|name| id_of(name)) {
                match known(&id)? {
                    (_, _, true) | (true, true, _) => {}
                    (false, _, _) => drop(orphans.insert((id, "no_page"))),
                    (true, false, _) => drop(orphans.insert((id, "no_row"))),
                }
            }
            let mut stmt = conn.prepare("SELECT data_set_id FROM data_sets")?;
            let ids = stmt.query_map([], |r| r.get::<_, String>(0))?;
            for id in ids {
                let id = id?;
                let (page, _, marked) = known(&id)?;
                let has_file = self.layout.data_set_path(&id).exists();
                if !marked && !(page && has_file) {
                    let why = if page { "no_history" } else { "no_page" };
                    orphans.insert((id, why));
                }
            }
        }
        for (id, reason) in orphans {
            done.kept("orphan");
            let new = {
                let conn = self.store.pages_conn()?;
                items::note_in(&conn, Kind::Orphan, reason, &id, self.counted.ms)?
            };
            if new {
                tracing::warn!(page = id, reason, "app data without an owner is kept");
                let facts = serde_json::json!({ "pageId": id, "reason": reason });
                self.event(TYPE_WORKSPACE_APP_DATA_ORPHAN_KEPT, &facts);
            }
        }

        let work = dir.join("work");
        let there = names_in(&work).map_err(unreadable)?;
        items::forget_gone(self.store, Kind::Work, "", &there)?;
        for name in there {
            let is_known = {
                let conn = self.store.pages_conn()?;
                conn.query_row(
                    "SELECT EXISTS (SELECT 1 FROM pages WHERE page_id = ?1)
                         OR EXISTS (SELECT 1 FROM background_jobs WHERE copy_space_id = ?1)",
                    [&name],
                    |r| r.get::<_, bool>(0),
                )?
            };
            // Those go while their workspace is held.
            if is_known {
                continue;
            }
            let now = self.counted.ms;
            let since = items::first_seen(self.store, Kind::Work, "", &name, now)?;
            if now - since >= DAY_MS {
                if let Err(e) = std::fs::remove_dir_all(work.join(&name)) {
                    tracing::warn!("a work folder was not removed: {e}");
                    continue;
                }
                items::forget(self.store, Kind::Work, "", &name)?;
                done.removed("work_folders", 1);
            }
        }
        Ok(())
    }
}
