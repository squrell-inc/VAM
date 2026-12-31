//! The activity of an app: one row for each thing that was done to it, kept for its owner's list
//! (team-apps TA-R186, TA-R187, TA-R206).
//!
//! `app_events` holds what no other table knows: a change of who has or owns the app, going back
//! in its data and a delete of it. Each is written in the commit of its change, except going back,
//! whose change is in the data history's own file. The list itself also reads the presses and the
//! versions.

use std::collections::BTreeMap;

use rusqlite::{params, Connection, OptionalExtension};
use serde_json::{json, Value};

use crate::error::OrchestratorError;
use crate::workflow::SqliteWorkflowStore;

/// The app was passed on to a new owner. `detail` is `{"from", "to", "asAdmin"}`, and the row's
/// user is who did it.
pub(crate) const OWNER: &str = "owner";
pub(crate) const SHARED: &str = "shared";
pub(crate) const LEVEL: &str = "level";
pub(crate) const DATA_WENT_BACK: &str = "data_went_back";
pub(crate) const DATA_DELETED: &str = "data_deleted";

/// The key of a `data_deleted` event that names its delete's mark, so that both go together.
pub(crate) const REMOVAL: &str = "removal";

/// Safe on every start.
pub(crate) fn initialize_schema(connection: &Connection) -> Result<(), OrchestratorError> {
    connection.execute_batch(
        "CREATE TABLE IF NOT EXISTS app_events (
             id INTEGER PRIMARY KEY AUTOINCREMENT,
             page_id TEXT NOT NULL,
             user_id TEXT NOT NULL,
             kind TEXT NOT NULL,
             detail TEXT NOT NULL,
             at INTEGER NOT NULL
         );
         CREATE INDEX IF NOT EXISTS idx_app_events_page ON app_events(page_id, at, id);",
    )?;
    Ok(())
}

/// Writes one event, in the transaction that makes the change it tells of. `detail` is a JSON
/// object.
pub(crate) fn add_event_in(
    tx: &Connection,
    page_id: &str,
    user_id: &str,
    kind: &str,
    detail: &Value,
) -> rusqlite::Result<()> {
    tx.execute(
        "INSERT INTO app_events (page_id, user_id, kind, detail, at) VALUES (?1, ?2, ?3, ?4, ?5)",
        params![
            page_id,
            user_id,
            kind,
            detail.to_string(),
            crate::page_share::now_secs()
        ],
    )?;
    Ok(())
}

/// Who did the last thing of this kind to the app, and its detail.
pub(crate) fn last_event_in(
    connection: &Connection,
    page_id: &str,
    kind: &str,
) -> rusqlite::Result<Option<(String, String)>> {
    connection
        .query_row(
            "SELECT user_id, detail FROM app_events WHERE page_id = ?1 AND kind = ?2
             ORDER BY id DESC LIMIT 1",
            params![page_id, kind],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()
}

/// The events go with the page.
pub(crate) fn delete_rows_of_page(tx: &Connection, page_id: &str) -> rusqlite::Result<()> {
    tx.execute(
        "DELETE FROM app_events WHERE page_id = ?1",
        params![page_id],
    )?;
    Ok(())
}

/// Takes out the event of a delete whose mark is taken back, before the mark goes.
pub(crate) fn delete_of_removal_in(tx: &Connection, removal: i64) -> rusqlite::Result<()> {
    tx.execute(
        "DELETE FROM app_events
         WHERE kind = ?2 AND json_extract(detail, '$.removal') = ?1
           AND page_id = (SELECT page_id FROM data_removals WHERE id = ?1)",
        params![removal, DATA_DELETED],
    )?;
    Ok(())
}

/// Who had an app at one moment: its audience and the people named with a level.
pub(crate) struct Sharing {
    audience: String,
    org_level: Option<String>,
    /// By user id: the level and whether they are an approver.
    people: BTreeMap<String, (String, bool)>,
}

/// The sharing of an app now; `None` for a page that is no app.
pub(crate) fn sharing_in(
    connection: &Connection,
    page_id: &str,
) -> Result<Option<Sharing>, OrchestratorError> {
    let page: Option<(Option<String>, Option<String>)> = connection
        .query_row(
            "SELECT audience, org_level FROM pages WHERE page_id = ?1 AND kind = 'app'",
            params![page_id],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?;
    let Some((audience, org_level)) = page else {
        return Ok(None);
    };
    let mut stmt = connection.prepare(
        "SELECT user_id, level, approver FROM page_audience_users
         WHERE page_id = ?1 AND level IN ('look', 'use', 'change')",
    )?;
    let people = stmt
        .query_map(params![page_id], |r| {
            Ok((r.get(0)?, (r.get(1)?, r.get(2)?)))
        })?
        .collect::<Result<_, _>>()?;
    Ok(Some(Sharing {
        audience: audience.unwrap_or_else(|| "owner".into()),
        org_level,
        people,
    }))
}

/// Writes what a save of the audience changed: one `shared` when the audience or the company's
/// level did, and one `level` for each named person whose level or pick did. An equal save
/// writes nothing.
pub(crate) fn note_sharing_in(
    tx: &Connection,
    page_id: &str,
    by: &str,
    before: &Sharing,
) -> Result<(), OrchestratorError> {
    let Some(after) = sharing_in(tx, page_id)? else {
        return Ok(());
    };
    if (&before.audience, &before.org_level) != (&after.audience, &after.org_level) {
        let side = |s: &Sharing| json!({ "audience": s.audience, "orgLevel": s.org_level });
        let detail = json!({ "from": side(before), "to": side(&after) });
        add_event_in(tx, page_id, by, SHARED, &detail)?;
    }
    let mut people: Vec<&String> = before.people.keys().chain(after.people.keys()).collect();
    people.sort();
    people.dedup();
    for person in people {
        let (from, to) = (before.people.get(person), after.people.get(person));
        if from == to {
            continue;
        }
        let detail = json!({
            "about": person,
            "from": from.map(|p| &p.0),
            "to": to.map(|p| &p.0),
            "approverFrom": from.is_some_and(|p| p.1),
            "approverTo": to.is_some_and(|p| p.1),
        });
        add_event_in(tx, page_id, by, LEVEL, &detail)?;
    }
    Ok(())
}

/// Where an item stands in the list: by time, then by what it was read from, then by its row.
pub(crate) type At = (i64, i64, i64);

const FROM_VERSIONS: i64 = 0;
const FROM_PRESSES: i64 = 1;
const FROM_EVENTS: i64 = 2;

/// One thing that happened, as stored.
pub(crate) enum Happened {
    Press {
        user_id: String,
        action: Option<String>,
        /// The version that the press was for.
        version: Option<i64>,
        status: String,
        error_code: Option<String>,
        unsure: bool,
        /// The run of a press by an agent.
        agent_run: Option<String>,
        by_agent: bool,
        /// The state of the kept values and their text.
        values: Option<(String, Option<String>)>,
    },
    /// A version by a publish, or by going back to an earlier one.
    Published {
        user_id: String,
        version: i64,
        /// The version it was made from, when VAM kept it.
        made_from: Option<i64>,
        went_back: bool,
    },
    Event {
        user_id: String,
        kind: String,
        detail: Value,
    },
}

impl SqliteWorkflowStore {
    /// Writes that the app's data went back, right after the change: the data history is a file
    /// of its own. Once more on an error, then only a log line: the change stands.
    pub(crate) fn note_data_went_back(&self, page_id: &str, user_id: &str) {
        let write = || {
            self.durably(|conn| add_event_in(conn, page_id, user_id, DATA_WENT_BACK, &json!({})))
        };
        if let Err(e) = write().or_else(|_| write()) {
            tracing::error!(
                page = page_id,
                "going back in an app's data was not listed: {e}"
            );
        }
    }

    /// The agent of a run, by the name its person sees; `None` when the run has none.
    pub(crate) fn run_agent_urn(&self, run_id: &str) -> Result<Option<String>, OrchestratorError> {
        let urn: Option<Option<String>> = self
            .pages_conn()?
            .query_row(
                "SELECT agent_urn FROM runs WHERE run_id = ?1",
                params![run_id],
                |r| r.get(0),
            )
            .optional()?;
        Ok(urn.flatten())
    }

    /// The newest `limit` items of an app's activity that come after `after`, newest first.
    /// Each of the three tables gives at most `limit`, under one lock. A version is listed only
    /// when VAM knows who published it (`published_by`). Going back is the one way that sets
    /// `made_from` and has no run (team-apps TA-R148).
    pub(crate) fn app_activity(
        &self,
        page_id: &str,
        after: Option<At>,
        limit: usize,
    ) -> Result<Vec<(At, Happened)>, OrchestratorError> {
        let (at, source, row) = after.unwrap_or((i64::MAX, i64::MAX, i64::MAX));
        let limit = limit as i64;
        let conn = self.pages_conn()?;
        let mut items: Vec<(At, Happened)> = Vec::new();

        let mut presses = conn.prepare(
            "SELECT c.created_at, c.rowid, c.user_id, c.action, c.status, c.error_code,
                    c.unsure, c.run_id, c.pressed_by = 'agent', v.state, v.values_json, c.version
             FROM page_app_calls c LEFT JOIN app_values v ON v.call_id = c.call_id
             WHERE c.page_id = ?1 AND c.kind = ?6 AND (c.created_at, ?7, c.rowid) < (?2, ?3, ?4)
             ORDER BY c.created_at DESC, c.rowid DESC LIMIT ?5",
        )?;
        let kind = crate::page_calls::KIND_APP_CALL;
        let rows = presses.query_map(
            params![page_id, at, source, row, limit, kind, FROM_PRESSES],
            |r| {
                let state: Option<String> = r.get(9)?;
                let values = match state {
                    Some(state) => Some((state, r.get(10)?)),
                    None => None,
                };
                Ok((
                    (r.get(0)?, FROM_PRESSES, r.get(1)?),
                    Happened::Press {
                        user_id: r.get(2)?,
                        action: r.get(3)?,
                        version: r.get(11)?,
                        status: r.get(4)?,
                        error_code: r.get(5)?,
                        unsure: r.get(6)?,
                        agent_run: r.get(7)?,
                        by_agent: r.get(8)?,
                        values,
                    },
                ))
            },
        )?;
        for item in rows {
            items.push(item?);
        }

        let mut versions = conn.prepare(
            "SELECT created_at, version, published_by, made_from, run_id = ''
             FROM page_versions
             WHERE page_id = ?1 AND published_by IS NOT NULL
                 AND (created_at, ?6, version) < (?2, ?3, ?4)
             ORDER BY created_at DESC, version DESC LIMIT ?5",
        )?;
        let rows = versions.query_map(
            params![page_id, at, source, row, limit, FROM_VERSIONS],
            |r| {
                let made_from: Option<i64> = r.get(3)?;
                let no_run: bool = r.get(4)?;
                Ok((
                    (r.get(0)?, FROM_VERSIONS, r.get(1)?),
                    Happened::Published {
                        version: r.get(1)?,
                        user_id: r.get(2)?,
                        made_from,
                        went_back: no_run && made_from.is_some(),
                    },
                ))
            },
        )?;
        for item in rows {
            items.push(item?);
        }

        let mut events = conn.prepare(
            "SELECT at, id, user_id, kind, detail FROM app_events
             WHERE page_id = ?1 AND (at, ?6, id) < (?2, ?3, ?4)
             ORDER BY at DESC, id DESC LIMIT ?5",
        )?;
        let rows =
            events.query_map(params![page_id, at, source, row, limit, FROM_EVENTS], |r| {
                let detail: String = r.get(4)?;
                Ok((
                    (r.get(0)?, FROM_EVENTS, r.get(1)?),
                    Happened::Event {
                        user_id: r.get(2)?,
                        kind: r.get(3)?,
                        detail: serde_json::from_str(&detail).unwrap_or_default(),
                    },
                ))
            })?;
        for item in rows {
            items.push(item?);
        }

        items.sort_by(|(a, _), (b, _)| b.cmp(a));
        items.truncate(limit as usize);
        Ok(items)
    }
}

#[cfg(test)]
mod tests;
