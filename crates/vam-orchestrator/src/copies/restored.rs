//! After this machine was restored from a set: the note in that set, and one more look at it
//! (DS-R712, R722 to R725).

use rusqlite::{params, Connection, OptionalExtension};
use serde::{de::DeserializeOwned, Deserialize, Serialize};

use vam_spec::v1::{AgentSpec, NetworkMode, ResourceRequirements};
use vam_storage::copy_format::{AgentFacts, TakeOver};

use super::records::{to_json, AppWrite, SetRow, SetState, Written};
use super::round::{Round, Sender, Stop};
use super::storage::{join, Condition, StorageError};
use super::{rfc3339, Code, Step};
use crate::data_sets::now_ms;
use crate::error::OrchestratorError;

/// How often a note is written again because another one came first.
const TRIES: usize = 6;

pub(super) const SCHEMA: &str = "
    -- One row per restore that switched.
    CREATE TABLE IF NOT EXISTS node_restores (
        -- The id that the marker of the restore had.
        id TEXT PRIMARY KEY NOT NULL,
        old_set TEXT NOT NULL,
        new_set TEXT NOT NULL,
        restored_at INTEGER NOT NULL,
        -- The signature of the note that lay in the old set when it was read.
        read_note TEXT,
        note_written INTEGER NOT NULL DEFAULT 0,
        -- The old set was looked at after the note was written.
        looked INTEGER NOT NULL DEFAULT 0,
        -- JSON: what that look found.
        found TEXT NOT NULL,
        -- JSON list: each app folder of the old set, and how far it came back.
        apps TEXT NOT NULL,
        -- JSON list: the folders that the old set's list named as removed.
        removed TEXT NOT NULL,
        -- JSON: what the audit log has to say about the restore. NULL once it does.
        audit TEXT,
        -- The text for the person who ran it. NULL once it was shown with the admin key.
        report TEXT,
        -- The open notice is the one about newer data in the old set.
        newer_told INTEGER NOT NULL DEFAULT 0
    );
    -- The agents of restored apps, for presses until the agent is installed again.
    CREATE TABLE IF NOT EXISTS restored_agents (
        page_id TEXT PRIMARY KEY NOT NULL,
        agent_urn TEXT NOT NULL,
        facts_json TEXT NOT NULL
    );
";

/// One app folder of the old set.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AppNote {
    pub folder: String,
    /// `None` when its list couldn't be read.
    pub page_id: Option<String>,
    /// The list that was read. `None` when there was none.
    pub list_id: Option<String>,
    /// The last version that came back.
    pub to: Option<u64>,
    pub whole: bool,
}

/// What the old set has that this machine doesn't, or no longer has.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Found {
    /// Page ids of apps whose list was replaced since.
    pub changed: Vec<String>,
    /// Page ids of apps that a person deleted on the old machine.
    pub deleted: Vec<String>,
    /// Page ids of apps whose list is no longer there. That says nothing about a delete.
    pub gone: Vec<String>,
    /// Folders of apps that this machine doesn't know.
    pub new_folders: Vec<String>,
}

impl Found {
    pub fn nothing(&self) -> bool {
        *self == Self::default()
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RestoreRow {
    pub id: String,
    pub old_set: String,
    pub new_set: String,
    /// Milliseconds.
    pub restored_at: i64,
    pub read_note: Option<String>,
    pub note_written: bool,
    pub looked: bool,
    pub found: Found,
    pub apps: Vec<AppNote>,
    pub removed: Vec<String>,
}

pub(crate) fn insert(
    conn: &Connection,
    row: &RestoreRow,
    audit: &str,
    report: &str,
) -> rusqlite::Result<()> {
    conn.execute(
        "INSERT INTO node_restores (id, old_set, new_set, restored_at, read_note, note_written,
            looked, found, apps, removed, audit, report)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)",
        params![
            row.id,
            row.old_set,
            row.new_set,
            row.restored_at,
            row.read_note,
            row.note_written,
            row.looked,
            to_json(&row.found)?,
            to_json(&row.apps)?,
            to_json(&row.removed)?,
            audit,
            report
        ],
    )?;
    Ok(())
}

fn parsed<T: DeserializeOwned>(r: &rusqlite::Row<'_>, at: usize) -> rusqlite::Result<T> {
    let text: String = r.get(at)?;
    serde_json::from_str(&text).map_err(|e| {
        rusqlite::Error::FromSqlConversionFailure(at, rusqlite::types::Type::Text, Box::new(e))
    })
}

const COLUMNS: &str = "id, old_set, new_set, restored_at, read_note, note_written, looked, found, \
    apps, removed";

fn row(r: &rusqlite::Row<'_>) -> rusqlite::Result<RestoreRow> {
    Ok(RestoreRow {
        id: r.get(0)?,
        old_set: r.get(1)?,
        new_set: r.get(2)?,
        restored_at: r.get(3)?,
        read_note: r.get(4)?,
        note_written: r.get(5)?,
        looked: r.get(6)?,
        found: parsed(r, 7)?,
        apps: parsed(r, 8)?,
        removed: parsed(r, 9)?,
    })
}

/// The restore of this machine. A machine is restored once, because only an empty one can be.
pub(crate) fn restore_in(conn: &Connection) -> rusqlite::Result<Option<RestoreRow>> {
    let sql = format!("SELECT {COLUMNS} FROM node_restores ORDER BY restored_at DESC LIMIT 1");
    conn.query_row(&sql, [], row).optional()
}

/// The text that nobody has seen yet.
pub(crate) fn report_in(conn: &Connection) -> rusqlite::Result<Option<String>> {
    let sql = "SELECT report FROM node_restores WHERE report IS NOT NULL LIMIT 1";
    conn.query_row(sql, [], |r| r.get(0)).optional()
}

pub(crate) fn put_found(
    store: &crate::workflow::SqliteWorkflowStore,
    row: &RestoreRow,
) -> Result<(), OrchestratorError> {
    store.durably(|conn| {
        conn.execute(
            "UPDATE node_restores SET found = ?2 WHERE id = ?1",
            [&row.id, &to_json(&row.found)?],
        )?;
        Ok(())
    })
}

pub const AUDIT_RESTORED: &str = "vam.v1.node.restored";

/// Writes the restore of this machine to the audit log. The commit of the restore holds what it
/// says, because the log is a file of its own (DS-R727).
pub fn audit_what_is_owed(
    store: &crate::workflow::SqliteWorkflowStore,
) -> Result<(), OrchestratorError> {
    let owed: Option<(String, String)> = {
        let conn = store.pages_conn()?;
        let sql = "SELECT id, audit FROM node_restores WHERE audit IS NOT NULL LIMIT 1";
        conn.query_row(sql, [], |r| Ok((r.get(0)?, r.get(1)?)))
            .optional()?
    };
    let Some((id, facts)) = owed else {
        return Ok(());
    };
    store.record_identity_audit_event("system", AUDIT_RESTORED, facts.as_bytes())?;
    store.durably(|conn| {
        conn.execute("UPDATE node_restores SET audit = NULL WHERE id = ?1", [&id])?;
        Ok(())
    })
}

/// The title of each app, by its page.
pub(crate) fn titles(
    store: &crate::workflow::SqliteWorkflowStore,
) -> Result<std::collections::BTreeMap<String, String>, OrchestratorError> {
    let conn = store.pages_conn()?;
    let mut stmt = conn.prepare("SELECT page_id, title FROM pages")?;
    let rows = stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

/// What the last look at the old set found, for the person at the terminal.
pub(crate) fn found_in_words(row: &RestoreRow, name: &dyn Fn(&str) -> String) -> Vec<String> {
    let set = &row.old_set;
    let named = |pages: &[String]| {
        let names: Vec<String> = pages.iter().map(|page| name(page)).collect();
        names.join(", ")
    };
    let mut lines = Vec::new();
    let found = &row.found;
    if !found.changed.is_empty() {
        lines.push(format!(
            "The old machine sent newer data after this restore read it. It is only in the old \
             copy {set}, which stays: {}",
            named(&found.changed)
        ));
    }
    if !found.new_folders.is_empty() {
        lines.push(format!(
            "The old machine sent new apps after this restore. They are only in the old copy \
             {set}, which stays: folder {}",
            found.new_folders.join(", ")
        ));
    }
    if !found.deleted.is_empty() {
        lines.push(format!(
            "These apps were deleted on the old machine meanwhile, so delete them here too: {}",
            named(&found.deleted)
        ));
    }
    if !found.gone.is_empty() {
        lines.push(format!(
            "These apps are no longer in the old copy. Another machine that was restored from it \
             may be clearing it. Check that before you delete them here: {}",
            named(&found.gone)
        ));
    }
    lines
}

// ---- the note, and the last look ----------------------------------------------------------------

/// How the old set differs from this machine, while VAM still works on that set. Apps that
/// somebody deleted here since, or whose data, are left out.
pub(crate) fn newer_in(conn: &Connection) -> rusqlite::Result<Option<Found>> {
    let Some(mut row) = restore_in(conn)? else {
        return Ok(None);
    };
    let live = super::records::sets_in(conn)?;
    let live = live
        .iter()
        .any(|set| set.name == row.old_set && set.state == SetState::Replaced);
    let here = |page: &String| {
        let copy = super::records::copy_in(conn, &row.old_set, page)?;
        Ok::<_, rusqlite::Error>(copy.is_some_and(|copy| !copy.app_deleted() && !copy.files_gone))
    };
    let found = &mut row.found;
    for pages in [&mut found.changed, &mut found.gone, &mut found.deleted] {
        let mut left = Vec::new();
        for page in std::mem::take(pages) {
            if here(&page)? {
                left.push(page);
            }
        }
        *pages = left;
    }
    let newer = *found != Found::default();
    Ok((live && newer).then_some(row.found))
}

pub(super) fn has_newer(conn: &Connection) -> rusqlite::Result<bool> {
    Ok(newer_in(conn)?.is_some())
}

/// Whether the open notice is the one about newer data.
pub(super) fn newer_is_told(conn: &Connection) -> rusqlite::Result<bool> {
    let sql = "SELECT EXISTS (SELECT 1 FROM node_restores WHERE newer_told)";
    conn.query_row(sql, [], |r| r.get(0))
}

pub(super) fn note_told(conn: &Connection, newer: bool) -> rusqlite::Result<()> {
    conn.execute("UPDATE node_restores SET newer_told = ?1", [newer])?;
    Ok(())
}

// ---- presses before an agent is installed again ------------------------------------------------

impl crate::workflow::SqliteWorkflowStore {
    /// What a button needs of the agent of a restored app, for a person that the copy names, and
    /// only while no version of that agent is released here (DS-R718).
    pub fn restored_agent(
        &self,
        page_id: &str,
        urn: &str,
        user_id: &str,
    ) -> Result<Option<AgentSpec>, OrchestratorError> {
        let agent = {
            let conn = self.pages_conn()?;
            waiting_agent(&conn, page_id)?
        };
        let named =
            |agent: &AgentFacts| agent.urn == urn && agent.user_ids.iter().any(|id| id == user_id);
        Ok(agent.filter(named).map(|agent| spec_of(&agent)))
    }

    /// Whether an app came back and its agent isn't released here yet.
    pub fn waits_for_its_agent(&self, page_id: &str) -> Result<bool, OrchestratorError> {
        Ok(waiting_agent(&*self.pages_conn()?, page_id)?.is_some())
    }
}

pub(super) fn waiting_agent(
    conn: &Connection,
    page_id: &str,
) -> rusqlite::Result<Option<AgentFacts>> {
    let sql = "SELECT facts_json FROM restored_agents r WHERE page_id = ?1
                 AND NOT EXISTS (SELECT 1 FROM agents a
                                 WHERE a.urn = r.agent_urn AND a.channel <> 'draft')";
    conn.query_row(sql, [page_id], |r| parsed(r, 0)).optional()
}

fn spec_of(agent: &AgentFacts) -> AgentSpec {
    let number = |name: &str| {
        let number = agent.vm_size.get(name).and_then(serde_json::Value::as_i64);
        number.and_then(|n| i32::try_from(n).ok()).unwrap_or(0)
    };
    let network = agent
        .vm_size
        .get("networkMode")
        .and_then(serde_json::Value::as_str);
    let network = network.and_then(NetworkMode::from_str_name);
    let size = agent
        .vm_size
        .get("vcpuCount")
        .map(|_| ResourceRequirements {
            vcpu_count: number("vcpuCount"),
            memory_mib: number("memoryMib"),
            storage_gib: number("storageGib"),
            network_mode: network.unwrap_or(NetworkMode::Unspecified) as i32,
        });
    let image = agent.image_ref.as_deref();
    AgentSpec {
        display_name: agent.display_name.clone(),
        image_ref: image.and_then(|image| vam_spec::image_ref::short_to_ref(image).ok()),
        resource_requirements: size,
        ..AgentSpec::default()
    }
}

impl Sender {
    /// Step 9 of a restore. A round does the same before anything else, so what fails here is only
    /// late. Blocks: never call it on a thread of `rt`.
    pub(crate) fn after_restore(&self, rt: &tokio::runtime::Handle) {
        let round = &self.store.copies_line.round;
        let _alone = round.lock().unwrap_or_else(|p| p.into_inner());
        let status = match self.store.copies_status() {
            Ok(Some(status)) => status,
            _ => return,
        };
        let done = Round::begin(self, rt, status.generation, &status)
            .and_then(|round| round.after_restore());
        match done {
            Ok(()) => {}
            Err(Stop::TakenOver) => self.taken_over(status.generation),
            Err(Stop::Failed(e)) => tracing::warn!(
                code = e.code.as_str(),
                "copies: the old machine isn't told to stop yet"
            ),
            Err(_) => tracing::warn!("copies: the old machine isn't told to stop yet"),
        }
    }
}

impl Round<'_> {
    /// Whether a set is one that this machine makes or made.
    pub(super) fn is_own_set(&self, name: &str) -> Result<bool, Stop> {
        let conn = self.store().pages_conn()?;
        let read = || -> rusqlite::Result<bool> {
            let sets = super::records::sets_in(&conn)?;
            let restored = restore_in(&conn)?;
            Ok(sets.iter().any(|set| set.name == name)
                || restored.is_some_and(|row| row.new_set == name))
        };
        Ok(read().map_err(OrchestratorError::from)?)
    }

    /// Writes the note into the set that this machine was restored from, and then looks at that
    /// set once more. Nothing can change there unseen after the note.
    pub(super) fn after_restore(&self) -> Result<(), Stop> {
        let row = {
            let conn = self.store().pages_conn()?;
            restore_in(&conn).map_err(OrchestratorError::from)?
        };
        let Some(row) = row.filter(|row| !row.note_written || !row.looked) else {
            return Ok(());
        };
        let sets = self.live_sets()?;
        let old = sets.iter().find(|set| set.name == row.old_set);
        // Copies that were moved or started over leave the old set alone for good (DS-R724).
        let Some(old) = old.filter(|set| set.is_restored()) else {
            return Ok(());
        };
        if !row.note_written {
            self.tell_the_old_machine(&row, old)?;
            self.write(|tx| {
                tx.execute(
                    "UPDATE node_restores SET note_written = 1 WHERE id = ?1",
                    [&row.id],
                )
            })?;
            self.did(Step::NoteConfirmed);
        }
        self.look_at_old_set(&row, old)?;
        self.did(Step::OldSetSeen);
        Ok(())
    }

    /// Ends when a note of this machine is there. A write counts only once it was read back.
    fn tell_the_old_machine(&self, row: &RestoreRow, old: &SetRow) -> Result<(), Stop> {
        let failed = |code| Stop::Failed(StorageError::of(code));
        let code = self
            .code(&old.name)
            .ok_or_else(|| failed(Code::CheckCodeChanged))?;
        let key = join(&old.path(), "taken-over");
        let mut unsigned = 0;
        for _ in 0..TRIES {
            let there = self.ask(self.storage.read_list(&key))?;
            let condition = match there {
                None => Condition::New,
                Some(there) => {
                    let note = TakeOver::read(&there.bytes, &old.name, code);
                    match note {
                        Some(note) if self.is_own_set(&note.by)? => return Ok(()),
                        // The one that the restore read may be replaced, and no other.
                        Some(note) if row.read_note.as_ref() != Some(&note.mac) => {
                            return Err(Stop::TakenOver)
                        }
                        Some(_) => {}
                        None => {
                            unsigned += 1;
                            if unsigned == 1 {
                                continue;
                            }
                        }
                    }
                    let etag = there.etag.ok_or_else(|| failed(Code::StorageError))?;
                    Condition::Still(etag)
                }
            };
            let note = TakeOver::new(&old.name, &row.new_set, &rfc3339(now_ms()), code);
            let note = serde_json::to_vec(&note).map_err(|_| failed(Code::StorageError))?;
            match self.try_ask(self.storage.put(&key, &note, None, &condition))? {
                Ok(_) => self.did(Step::NoteSent),
                // Somebody else was first. The next look shows who.
                Err(e) if e.condition => {}
                Err(e) => return Err(Stop::Failed(e)),
            }
        }
        Err(failed(Code::StorageError))
    }

    /// What the old machine did after the restore read its copies (DS-R712). Nothing here can open
    /// a list, so a missing one is only said to be missing.
    fn look_at_old_set(&self, row: &RestoreRow, old: &SetRow) -> Result<(), Stop> {
        let inside = format!("{}/", old.path());
        let mut found = Found::default();
        // Folders with a list, without those that the old set's list named as removed.
        let files = self.ask(self.storage.list(&inside))?;
        let lists = files
            .iter()
            .filter_map(|file| file.key.strip_prefix(&inside)?.strip_suffix("/list"));
        for folder in lists {
            let known = row.apps.iter().any(|app| app.folder == folder)
                || row.removed.iter().any(|gone| gone == folder);
            if !known {
                found.new_folders.push(folder.to_string());
            }
        }
        let mut other: Vec<(&str, Option<AppWrite>)> = Vec::new();
        for app in &row.apps {
            let key = join(&join(&old.path(), &app.folder), "list");
            let look = self.ask(self.storage.look(&key))?;
            let now = look
                .as_ref()
                .map(|look| look.list_id.clone().unwrap_or_default());
            if now == app.list_id {
                continue;
            }
            // Nothing is written there any more, so this list is VAM's to delete once a person
            // deletes the app here. It is never added to: no list has this number of deletes.
            let last = look.map(|look| AppWrite {
                written: Written {
                    id: look.list_id.unwrap_or_default(),
                    size: look.size,
                    etag: look.etag,
                    superseded_at: Some(now_ms()),
                },
                removal_no: -1,
                ..AppWrite::default()
            });
            other.push((&app.folder, last));
            match (&app.page_id, now) {
                (Some(page), Some(_)) => found.changed.push(page.clone()),
                (Some(page), None) => found.gone.push(page.clone()),
                (None, Some(_)) => found.new_folders.push(app.folder.clone()),
                (None, None) => {}
            }
        }
        if !found.gone.is_empty() {
            tracing::warn!(
                pages = found.gone.join(","),
                "copies: apps are no longer in the copy this machine was restored from; check \
                 why before anybody deletes them here"
            );
        }
        self.write(|tx| {
            for (folder, last) in &other {
                // Their old copies stay (DS-R725).
                tx.execute(
                    "UPDATE data_copies SET restored_whole = 0 WHERE set_name = ?1 AND folder = ?2",
                    [&old.name, *folder],
                )?;
                let Some(last) = last else { continue };
                let sql = "SELECT intended FROM data_copies WHERE set_name = ?1 AND folder = ?2";
                let known: Option<String> = tx
                    .query_row(sql, [&old.name, *folder], |r| r.get(0))
                    .optional()?;
                let Some(known) = known else { continue };
                let mut intended: Vec<AppWrite> = super::records::from_json(&known)?;
                intended.push(last.clone());
                tx.execute(
                    "UPDATE data_copies SET intended = ?3 WHERE set_name = ?1 AND folder = ?2",
                    params![old.name, folder, to_json(&intended)?],
                )?;
            }
            tx.execute(
                "UPDATE node_restores SET looked = 1, found = ?2 WHERE id = ?1",
                [&row.id, &to_json(&found)?],
            )?;
            Ok(())
        })?;
        Ok(())
    }
}
