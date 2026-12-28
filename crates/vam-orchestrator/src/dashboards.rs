//! The `dashboards` table (AH-R405 to AH-R409): the dashboards a person named, beside the main one
//! that everybody has and that has no row. Which pin is on which is kept in [`crate::pins`].

use rusqlite::{params, Connection, Row};

use crate::error::OrchestratorError;
use crate::pins::MAIN_DASHBOARD;
use crate::workflow::SqliteWorkflowStore;

pub const DASHBOARD_PREFIX: &str = "db_";
/// Named dashboards of one person.
pub const MAX_DASHBOARDS: usize = 20;
const MAX_NAME_CHARS: usize = 60;
/// The words for the other places, which no dashboard may take (AH-R406).
pub(crate) const MAIN_NAME: &str = "Main";
pub(crate) const SIDEBAR_NAME: &str = "Sidebar";

pub(crate) fn initialize_schema(connection: &Connection) -> Result<(), OrchestratorError> {
    connection.execute_batch(
        "
        CREATE TABLE IF NOT EXISTS dashboards (
            dashboard_id TEXT PRIMARY KEY NOT NULL,
            user_id TEXT NOT NULL,
            name TEXT NOT NULL,
            position INTEGER NOT NULL
        );
        CREATE INDEX IF NOT EXISTS idx_dashboards_user ON dashboards(user_id, position);
        ",
    )?;
    Ok(())
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Dashboard {
    pub dashboard_id: String,
    pub name: String,
    pub position: i64,
}

fn from_row(r: &Row<'_>) -> rusqlite::Result<Dashboard> {
    Ok(Dashboard {
        dashboard_id: r.get(0)?,
        name: r.get(1)?,
        position: r.get(2)?,
    })
}

pub(crate) fn missing() -> OrchestratorError {
    OrchestratorError::NotFound("dashboard not found".into())
}

pub(crate) fn owns(conn: &Connection, user: &str, id: &str) -> Result<bool, OrchestratorError> {
    Ok(conn.query_row(
        "SELECT EXISTS (SELECT 1 FROM dashboards WHERE dashboard_id = ?1 AND user_id = ?2)",
        params![id, user],
        |r| r.get(0),
    )?)
}

pub(crate) fn list_in(conn: &Connection, user: &str) -> Result<Vec<Dashboard>, OrchestratorError> {
    let mut stmt = conn.prepare(
        "SELECT dashboard_id, name, position FROM dashboards
         WHERE user_id = ?1 ORDER BY position, rowid",
    )?;
    let rows = stmt
        .query_map(params![user], from_row)?
        .collect::<Result<Vec<_>, _>>()?;
    Ok(rows)
}

/// The name as it is kept: no spaces at the ends, and one for each run of them.
fn tidy_name(name: &str) -> Result<String, OrchestratorError> {
    let mut out = String::new();
    for c in name.trim().chars() {
        let space = c.is_whitespace() && !c.is_control();
        if !space {
            out.push(c);
        } else if !out.ends_with(' ') {
            out.push(' ');
        }
    }
    if out.is_empty() || out.chars().count() > MAX_NAME_CHARS || out.chars().any(char::is_control) {
        return Err(OrchestratorError::InvalidContract(format!(
            "name must have 1 to {MAX_NAME_CHARS} characters, and no control characters"
        )));
    }
    Ok(out)
}

/// Whether two tidy names are the same, capital letters aside, in every script.
pub(crate) fn same_name(a: &str, b: &str) -> bool {
    // Letter by letter through the capital: `str::to_lowercase` writes a Greek sigma at the end of
    // a word differently, so "οδοσ" and "ΟΔΟΣ" would be two names.
    let fold = |s: &str| -> String {
        s.chars()
            .flat_map(char::to_uppercase)
            .flat_map(char::to_lowercase)
            .collect()
    };
    fold(a) == fold(b)
}

/// The id of the one in `all` with this name, or of the main dashboard.
pub(crate) fn find_by_name(all: &[Dashboard], name: &str) -> Option<String> {
    let name = tidy_name(name).ok()?;
    if same_name(&name, MAIN_NAME) {
        return Some(MAIN_DASHBOARD.to_string());
    }
    all.iter()
        .find(|d| same_name(&d.name, &name))
        .map(|d| d.dashboard_id.clone())
}

/// A name that is free for the dashboard `own`, or for a new one.
fn free_name(
    all: &[Dashboard],
    own: Option<&str>,
    name: &str,
) -> Result<String, OrchestratorError> {
    let name = tidy_name(name)?;
    let taken = same_name(&name, MAIN_NAME)
        || same_name(&name, SIDEBAR_NAME)
        || all
            .iter()
            .any(|d| Some(d.dashboard_id.as_str()) != own && same_name(&d.name, &name));
    if taken {
        return Err(OrchestratorError::Conflict(
            "name_taken: you already have a place with this name".into(),
        ));
    }
    Ok(name)
}

impl SqliteWorkflowStore {
    fn dashboards_conn(&self) -> Result<std::sync::MutexGuard<'_, Connection>, OrchestratorError> {
        self.connection
            .lock()
            .map_err(|_| OrchestratorError::StorageUnavailable)
    }

    /// The person's named dashboards in order; the main one is not in it.
    pub fn list_dashboards(&self, user: &str) -> Result<Vec<Dashboard>, OrchestratorError> {
        list_in(
            &*self.dashboards_conn()?,
            crate::owner::resolved_owner(user),
        )
    }

    /// Adds a dashboard at the end. `Conflict` is `name_taken: ...` or `too_many: ...` (AH-R406).
    pub fn create_dashboard(&self, user: &str, name: &str) -> Result<Dashboard, OrchestratorError> {
        let user = crate::owner::resolved_owner(user);
        let mut conn = self.dashboards_conn()?;
        let tx = conn.transaction()?;
        let all = list_in(&tx, user)?;
        let name = free_name(&all, None, name)?;
        if all.len() >= MAX_DASHBOARDS {
            return Err(OrchestratorError::Conflict(format!(
                "too_many: you have {MAX_DASHBOARDS} dashboards, which is the most"
            )));
        }
        let made = Dashboard {
            dashboard_id: crate::spaces::mint_id(DASHBOARD_PREFIX),
            name,
            position: all.last().map_or(0, |d| d.position + 1),
        };
        tx.execute(
            "INSERT INTO dashboards (dashboard_id, user_id, name, position) VALUES (?1, ?2, ?3, ?4)",
            params![made.dashboard_id, user, made.name, made.position],
        )?;
        tx.commit()?;
        Ok(made)
    }

    /// `None` when `user` has no such dashboard.
    pub fn rename_dashboard(
        &self,
        user: &str,
        id: &str,
        name: &str,
    ) -> Result<Option<Dashboard>, OrchestratorError> {
        let user = crate::owner::resolved_owner(user);
        let mut conn = self.dashboards_conn()?;
        let tx = conn.transaction()?;
        let all = list_in(&tx, user)?;
        let Some(old) = all.iter().find(|d| d.dashboard_id == id) else {
            return Ok(None);
        };
        let name = free_name(&all, Some(id), name)?;
        tx.execute(
            "UPDATE dashboards SET name = ?2 WHERE dashboard_id = ?1",
            params![id, name],
        )?;
        tx.commit()?;
        Ok(Some(Dashboard {
            name,
            ..old.clone()
        }))
    }

    /// `Ok(false)`, and nothing changes, unless `ids` names every named dashboard exactly once.
    pub fn set_dashboard_order(
        &self,
        user: &str,
        ids: &[String],
    ) -> Result<bool, OrchestratorError> {
        let mut conn = self.dashboards_conn()?;
        let tx = conn.transaction()?;
        let all = list_in(&tx, crate::owner::resolved_owner(user))?;
        let mut have: Vec<&str> = all.iter().map(|d| d.dashboard_id.as_str()).collect();
        let mut want: Vec<&str> = ids.iter().map(String::as_str).collect();
        have.sort_unstable();
        want.sort_unstable();
        if have != want {
            return Ok(false);
        }
        for (i, id) in ids.iter().enumerate() {
            tx.execute(
                "UPDATE dashboards SET position = ?2 WHERE dashboard_id = ?1",
                params![id, i as i64],
            )?;
        }
        tx.commit()?;
        Ok(true)
    }

    /// Deletes a dashboard. Its pins go to the end of the main one in their order, and the sidebar
    /// stays as it is (AH-R407). `false` when `user` has no such dashboard.
    pub fn delete_dashboard(&self, user: &str, id: &str) -> Result<bool, OrchestratorError> {
        let user = crate::owner::resolved_owner(user);
        let mut conn = self.dashboards_conn()?;
        let tx = conn.transaction()?;
        if !owns(&tx, user, id)? {
            return Ok(false);
        }
        crate::pins::move_all_to_main(&tx, user, id)?;
        tx.execute(
            "DELETE FROM dashboards WHERE dashboard_id = ?1",
            params![id],
        )?;
        tx.commit()?;
        Ok(true)
    }

    /// The id of the dashboard with this name, by the rule that keeps names apart; `Main` is
    /// `main` (AH-R408).
    pub fn dashboard_by_name(
        &self,
        user: &str,
        name: &str,
    ) -> Result<Option<String>, OrchestratorError> {
        Ok(find_by_name(&self.list_dashboards(user)?, name))
    }
}

#[cfg(test)]
mod tests;
