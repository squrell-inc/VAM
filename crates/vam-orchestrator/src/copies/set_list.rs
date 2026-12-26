//! The list of a set: its people and the folders of its apps, and who gets a folder (DS-R617,
//! R634, R645).

use rusqlite::{params, Transaction};
use vam_storage::copy_format::{LockKey, SetList, FORMAT};

use super::facts::{digest, people_in};
use super::records::{
    after_confirm, copies_in, sets_in, signed, to_json, SetRow, SetState, SetWrite, Written,
};
use super::round::{is_live, Round, Stop};
use super::storage::{join, Condition, Look, StorageError};
use super::{random_name, rfc3339, Code, Step};
use crate::data_sets::now_ms;
use crate::error::OrchestratorError;

/// What lies where a set's list belongs.
pub(super) enum SetHere {
    Nothing,
    /// The list VAM wrote last.
    Ours {
        etag: String,
    },
    /// Another machine's, or none although there was one.
    NotOurs,
}

/// Whether a look shows this write.
pub(super) fn is_it(look: &Look, written: &Written) -> bool {
    look.list_id.as_deref() == Some(&written.id)
        && look.size == written.size
        && (written.etag.is_none() || written.etag == look.etag)
}

impl Round<'_> {
    /// Looks at a set's list. One that VAM was about to write counts as written from now on.
    pub(super) fn set_list(&self, name: &str) -> Result<SetHere, Stop> {
        let set = self.set(name)?;
        let look = self.ask(self.storage.look(&join(&set.path(), "list")))?;
        let Some(look) = look else {
            return Ok(match set.confirmed {
                None => SetHere::Nothing,
                Some(_) => SetHere::NotOurs,
            });
        };
        let no_etag = || Stop::Failed(StorageError::of(Code::StorageError));
        let etag = look.etag.clone().ok_or_else(no_etag)?;
        if set.confirmed.is_some_and(|w| is_it(&look, &w.written)) {
            return Ok(SetHere::Ours { etag });
        }
        let intended = set.intended.iter().find(|w| is_it(&look, &w.written));
        match intended {
            Some(w) if w.written.superseded_at.is_none() => {
                self.confirm_set_list(name, &w.written.id, &etag)?;
                Ok(SetHere::Ours { etag })
            }
            _ => Ok(SetHere::NotOurs),
        }
    }

    fn confirm_set_list(&self, name: &str, id: &str, etag: &str) -> Result<(), Stop> {
        let now = now_ms();
        self.write(|tx| {
            let sets = sets_in(tx)?;
            let Some(set) = sets.iter().find(|set| set.name == name) else {
                return Ok(());
            };
            let Some(mut write) = set.intended.iter().find(|w| w.written.id == id).cloned() else {
                return Ok(());
            };
            write.written.etag = Some(etag.to_string());
            tx.execute(
                "UPDATE data_copy_sets SET confirmed = ?2, intended = ?3, problem = NULL,
                    waiting_ms = 0 WHERE name = ?1",
                params![
                    name,
                    to_json(&write)?,
                    to_json(&after_confirm(&set.intended, id))?
                ],
            )?;
            for folder in &write.removed {
                tx.execute(
                    "UPDATE data_copies SET taken_off_at = coalesce(taken_off_at, ?3)
                     WHERE set_name = ?1 AND folder = ?2",
                    params![name, folder, now],
                )?;
            }
            Ok(())
        })?;
        self.did(Step::SetListConfirmed);
        Ok(())
    }

    fn set_problem(&self, name: &str, problem: Option<Code>) -> Result<(), Stop> {
        let problem = problem.map(Code::as_str);
        self.write(|tx| {
            tx.execute(
                "UPDATE data_copy_sets SET problem = ?2,
                    waiting_ms = CASE WHEN ?2 IS NULL THEN 0 ELSE waiting_ms END
                 WHERE name = ?1 AND problem IS NOT ?2",
                params![name, problem],
            )
        })?;
        if let Some(code) = problem {
            tracing::warn!(
                set = name,
                code,
                "copies: the list of people and apps stays as it is"
            );
        }
        Ok(())
    }

    /// Brings a set's list up to date. Answers whether it is.
    pub(super) fn write_set_list(&self, name: &str) -> Result<bool, Stop> {
        let set = self.set(name)?;
        let blocked = set.problem == Some(Code::ListChanged);
        if blocked && set.confirmed.is_none() && set.intended.is_empty() {
            // Taken over from the set with the older key, which another machine writes to.
            return Ok(false);
        }
        let (mut list, facts, whole) = wanted_set_list(self.store(), &set)?;
        if !whole {
            self.set_problem(name, Some(Code::RecordsMissing))?;
            return Ok(false);
        }
        let is_there = |set: &SetRow| {
            let confirmed = set.confirmed.as_ref();
            confirmed.is_some_and(|w| w.facts == facts)
        };
        if is_there(&set) && !blocked {
            self.set_problem(name, None)?;
            return Ok(true);
        }
        let (Some(code), Some(key)) = (self.code(name), LockKey::parse(&set.recipient)) else {
            return Ok(false);
        };
        self.check_note(name)?;
        let condition = match self.set_list(name)? {
            SetHere::Nothing => Condition::New,
            SetHere::Ours { etag } => Condition::Still(etag),
            SetHere::NotOurs => return self.leave_list_alone(&set),
        };
        // The look may have found one that VAM didn't know it had written.
        let set = self.set(name)?;
        if is_there(&set) {
            self.set_problem(name, None)?;
            return Ok(true);
        }

        list.list_id = random_name();
        list.written_at = rfc3339(now_ms());
        list.seq = set.seq + 1;
        let not_locked = |e| Stop::Store(OrchestratorError::Io(e));
        let bytes = list.make(&key, code).map_err(not_locked)?;
        let write = SetWrite {
            written: Written {
                id: list.list_id.clone(),
                size: bytes.len() as u64,
                ..Written::default()
            },
            seq: list.seq,
            users: list.people.iter().map(|p| p.user_id.clone()).collect(),
            apps: list.apps,
            removed: list.removed_apps,
            facts,
        };
        self.write(|tx| {
            let mut intended = set.intended.clone();
            intended.push(write.clone());
            tx.execute(
                "UPDATE data_copy_sets SET seq = ?2, intended = ?3 WHERE name = ?1",
                params![name, signed(write.seq), to_json(&intended)?],
            )
        })?;
        self.did(Step::SetListNoted);
        let path = join(&set.path(), "list");
        let id = Some(write.written.id.as_str());
        match self.try_ask(self.storage.put(&path, &bytes, id, &condition))? {
            Ok(_) => {}
            Err(e) if e.condition => {}
            Err(e) => return Err(Stop::Failed(e)),
        }
        self.did(Step::SetListSent);
        // Only a look counts: it confirms ours, or shows who came first.
        let ours = matches!(self.set_list(name)?, SetHere::Ours { .. });
        let there = self.set(name)?.confirmed;
        if ours && there.is_some_and(|w| w.written.id == write.written.id) {
            return Ok(true);
        }
        if !ours {
            return self.leave_list_alone(&set);
        }
        Ok(false)
    }

    /// Somebody else changed a set's list, so VAM leaves it alone (DS-R631). In the set this
    /// machine was restored from that is no problem: VAM needs nothing from that list any more.
    fn leave_list_alone(&self, set: &SetRow) -> Result<bool, Stop> {
        let problem = (!set.is_restored()).then_some(Code::ListChanged);
        self.set_problem(&set.name, problem)?;
        Ok(false)
    }

    /// Gives every new app its folder in today's set, in one step with the look at VAM's own rows
    /// (DS-R645).
    pub(super) fn assign_folders(&self) -> Result<(), Stop> {
        let named = self.write(|tx| {
            let sets = sets_in(tx)?;
            let Some(today) = sets.iter().find(|set| set.name == self.current) else {
                return Ok(0);
            };
            // No new folder could get into this list. The apps wait.
            if today.problem == Some(Code::ListChanged) {
                return Ok(0);
            }
            let safe = self.all_known_in(tx, today)?;
            // While an older set holds a folder nobody knows, an app that isn't in it may be the
            // one that was lost.
            let mut old_apps: Vec<String> = Vec::new();
            let mut old_known = true;
            for old in sets.iter().filter(|set| is_live(set)) {
                if old.state == SetState::Replaced && !old.is_restored() {
                    old_known &= self.all_known_in(tx, old)?;
                    let rows = copies_in(tx, &old.name)?;
                    let with_folder = rows.into_iter().filter(|row| row.folder.is_some());
                    old_apps.extend(with_folder.map(|row| row.page_id));
                }
            }
            let mut named = 0;
            for page in apps_without_folder(tx, &self.current)? {
                let row = super::records::copy_in(tx, &self.current, &page)?;
                let problem = row.and_then(|row| row.problem);
                let left_alone = [Code::ListChanged, Code::DataWentBack];
                if problem.is_some_and(|code| left_alone.contains(&code)) {
                    continue;
                }
                let good = safe && (old_known || old_apps.contains(&page));
                let folder = good.then(random_name);
                let code = (!good).then_some(Code::RecordsMissing.as_str());
                tx.execute(
                    "INSERT INTO data_copies (set_name, page_id, folder, problem, first_failed_at)
                     VALUES (?1, ?2, ?3, ?4, ?5)
                     ON CONFLICT(set_name, page_id) DO UPDATE SET folder = excluded.folder,
                        problem = excluded.problem,
                        first_failed_at = CASE WHEN excluded.problem IS NULL THEN NULL
                            ELSE coalesce(first_failed_at, excluded.first_failed_at) END",
                    params![self.current, page, folder, code, code.map(|_| now_ms())],
                )?;
                named += i32::from(good);
            }
            Ok(named)
        })?;
        if named > 0 {
            self.did(Step::FoldersNamed);
        }
        Ok(())
    }
}

/// What a set's list has to say now, and whether nobody in it is missing without a reason.
fn wanted_set_list(
    store: &crate::workflow::SqliteWorkflowStore,
    set: &SetRow,
) -> Result<(SetList, String, bool), OrchestratorError> {
    let sharing = store.node_org_sharing()?;
    let (people, rows) = {
        let conn = store.pages_conn()?;
        let rows = copies_in(&conn, &set.name)?;
        (people_in(&conn)?, rows)
    };
    let mut list = SetList {
        format: FORMAT,
        vam_version: env!("CARGO_PKG_VERSION").to_string(),
        set: set.name.clone(),
        list_id: String::new(),
        written_at: String::new(),
        seq: 0,
        apps: Vec::new(),
        removed_apps: Vec::new(),
        org_sharing: sharing,
        people,
    };
    for row in rows {
        let deleted = row.app_deleted();
        match row.folder {
            Some(folder) if deleted => list.removed_apps.push(folder),
            Some(folder) => list.apps.push(folder),
            None => {}
        }
    }
    let had = set.confirmed.clone().unwrap_or_default();
    if set.is_restored() {
        // Folders that didn't come back have no row here, and stay as they were (DS-R725).
        let known = |list: &SetList, folder: &String| {
            list.apps.contains(folder) || list.removed_apps.contains(folder)
        };
        for folder in &had.removed {
            if !known(&list, folder) {
                list.removed_apps.push(folder.clone());
            }
        }
        for folder in &had.apps {
            if !known(&list, folder) {
                list.apps.push(folder.clone());
            }
        }
    }
    list.apps.sort();
    list.removed_apps.sort();

    let has_user = |id: &String| list.people.iter().any(|person| person.user_id == *id);
    let has_app = |id: &String| list.apps.contains(id) || list.removed_apps.contains(id);
    let whole =
        had.users.iter().chain(&set.must_have_users).all(has_user) && had.apps.iter().all(has_app);
    let facts = (
        &list.people,
        &list.apps,
        &list.removed_apps,
        list.org_sharing,
    );
    let facts = digest(&facts)?;
    Ok((list, facts, whole))
}

impl crate::workflow::SqliteWorkflowStore {
    /// Whether the confirmed list of a set says what it would say now.
    pub(super) fn set_list_is_current(&self, set: &SetRow) -> Result<bool, OrchestratorError> {
        let (_, facts, whole) = wanted_set_list(self, set)?;
        let same = set.confirmed.as_ref().is_some_and(|w| w.facts == facts);
        Ok(whole && same && set.problem.is_none())
    }
}

/// The apps with data that have no folder in a set yet, and no delete under way.
fn apps_without_folder(tx: &Transaction<'_>, set: &str) -> rusqlite::Result<Vec<String>> {
    let mut stmt = tx.prepare(
        "SELECT d.page_id FROM data_sets d JOIN pages p ON p.page_id = d.page_id
         WHERE NOT EXISTS (SELECT 1 FROM data_copies c
                WHERE c.set_name = ?1 AND c.page_id = d.page_id AND c.folder IS NOT NULL)
           AND NOT EXISTS (SELECT 1 FROM data_removals r
                WHERE r.page_id = d.page_id AND r.state = 'started' AND r.kind IN ('data', 'app'))
         ORDER BY d.created_at, d.rowid",
    )?;
    let pages = stmt.query_map([set], |r| r.get(0))?;
    pages.collect()
}
