//! An app's own place (team-apps TA-R6, TA-R11, TA-R12, TA-R21, TA-R22): a workspace that holds
//! one app and nothing else, with no agent and no App. `spaces.app_place_of` names the app's page,
//! and `app_copies` links a folder of a workspace to the app: `moved` for the folder that the app
//! moved out of, `copy` for a folder that somebody took a copy into (team-apps TA-R152). Every
//! rule about an app that left a workspace reads `moved` only; [`SqliteWorkflowStore::linked_app`]
//! reads both.
//!
//! Every read of a workspace by id (`spaces::get_space_in`) leaves places out, so a new caller is
//! refused by itself. Only [`SqliteWorkflowStore::home_of_page`] gives one: for presses, opens,
//! stays and what the page and data routes need.
//!
//! The old workspace keeps the app's files without its data ([`Link::data_folder`], TA-R17), and
//! [`removal`] removes the place once its app is gone (TA-R15).

pub(crate) mod removal;

use rusqlite::{params, Connection, OptionalExtension};

use crate::error::OrchestratorError;
use crate::pages::PageRow;
use crate::spaces::{mint_id, space_from_row, SpaceRow, SPACE_COLUMNS, SPACE_PREFIX};
use crate::workflow::SqliteWorkflowStore;

/// The label of every place. No example files come for it.
const PLACE_LABEL: &str = "App's own place";

/// The column and the table of the places. Run by `spaces::initialize_schema`, safe on every start.
pub(crate) fn initialize_schema(connection: &Connection) -> Result<(), OrchestratorError> {
    crate::spaces::add_column_if_missing(connection, "spaces", "app_place_of", "TEXT")?;
    // At most one place for an app. A second app may use a folder after the first is deleted,
    // while old saves still need the first link, so the page is in the key of a link.
    connection.execute_batch(
        "CREATE UNIQUE INDEX IF NOT EXISTS idx_spaces_app_place ON spaces(app_place_of)
             WHERE app_place_of IS NOT NULL;
         CREATE TABLE IF NOT EXISTS app_copies (
             space_id TEXT NOT NULL,
             path TEXT NOT NULL,
             page_id TEXT NOT NULL,
             base_version INTEGER NOT NULL,
             made_at INTEGER NOT NULL,
             PRIMARY KEY (space_id, path, page_id)
         );",
    )?;
    // Rows from before are all folders that an app moved out of.
    let kind = "TEXT NOT NULL DEFAULT 'moved'";
    crate::spaces::add_column_if_missing(connection, "app_copies", "kind", kind)?;
    let state = "TEXT NOT NULL DEFAULT 'made'";
    crate::spaces::add_column_if_missing(connection, "app_copies", "state", state)?;
    Ok(())
}

/// The workspace that an app is in, for those who may reach a place.
#[derive(Debug)]
pub(crate) struct Home {
    pub space: SpaceRow,
    /// The app is in its own place: it has no agent there, and none is looked for.
    pub is_place: bool,
}

/// A link between a folder and an app, of either kind.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct LinkedApp {
    pub link: Link,
    /// A folder that somebody took a copy into, not the old folder of a moved app.
    pub copy: bool,
    /// The copy was sent to the machine, and no answer said that it is there (TA-R132).
    pub being_made: bool,
}

/// The folder that a moved app came from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Link {
    /// The old workspace.
    pub space_id: String,
    /// The app's folder there, `apps/<name>`.
    pub path: String,
    pub page_id: String,
    /// The app's version at the move.
    pub base_version: i64,
    /// Unix seconds.
    pub made_at: i64,
}

impl Link {
    /// The folder of the app's data in the old workspace, relative to it. Only an app made of
    /// files moves, and such an app keeps its data in `data/` of its own folder.
    pub(crate) fn data_folder(&self) -> String {
        format!("{}/data", self.path)
    }
}

/// The id of a place that is about to be made: the move fills its folder first.
pub(crate) fn new_place_id() -> String {
    mint_id(SPACE_PREFIX)
}

/// Makes the place of `page_id` for the app's owner under `space_id`, on a connection the caller
/// holds. A second place for one app is an error.
pub(crate) fn make_place_in(
    conn: &Connection,
    space_id: &str,
    owner: &str,
    page_id: &str,
) -> rusqlite::Result<()> {
    conn.execute(
        "INSERT INTO spaces (space_id, owner_user_id, label, is_default, created_via, \
         created_at, last_active_at, app_place_of) VALUES (?1, ?2, ?3, 0, 'api', ?4, ?4, ?5)",
        params![space_id, owner, PLACE_LABEL, crate::spaces::now(), page_id],
    )?;
    Ok(())
}

/// Links the old folder of a moved app, on a connection the caller holds.
pub(crate) fn add_link_in(conn: &Connection, link: &Link) -> Result<(), OrchestratorError> {
    conn.execute(
        "INSERT INTO app_copies (space_id, path, page_id, base_version, made_at) \
         VALUES (?1, ?2, ?3, ?4, ?5)",
        params![
            link.space_id,
            link.path,
            link.page_id,
            link.base_version,
            link.made_at
        ],
    )?;
    Ok(())
}

fn links_in(
    conn: &Connection,
    condition: &str,
    value: &str,
) -> Result<Vec<Link>, OrchestratorError> {
    let mut stmt = conn.prepare(&format!(
        "SELECT space_id, path, page_id, base_version, made_at FROM app_copies \
         WHERE {condition} = ?1 AND kind = 'moved' ORDER BY made_at, path, page_id"
    ))?;
    let links = stmt
        .query_map(params![value], |r| {
            Ok(Link {
                space_id: r.get(0)?,
                path: r.get(1)?,
                page_id: r.get(2)?,
                base_version: r.get(3)?,
                made_at: r.get(4)?,
            })
        })?
        .collect::<Result<Vec<_>, _>>()?;
    Ok(links)
}

/// The page whose place `space_id` is, or `None` for anything else.
pub(crate) fn page_of_place_in(
    conn: &Connection,
    space_id: &str,
) -> Result<Option<String>, OrchestratorError> {
    Ok(conn
        .query_row(
            "SELECT app_place_of FROM spaces WHERE space_id = ?1 AND app_place_of IS NOT NULL",
            params![space_id],
            |r| r.get(0),
        )
        .optional()?)
}

impl SqliteWorkflowStore {
    /// Whether `space_id` is an app's own place. Asks about no owner: for what must leave a place
    /// out or treat it as one.
    pub(crate) fn is_app_place(&self, space_id: &str) -> Result<bool, OrchestratorError> {
        let conn = self.spaces_conn()?;
        Ok(page_of_place_in(&conn, space_id)?.is_some())
    }

    /// The workspace that `page` is in: one of its owner's, or the app's own place. A place of
    /// another app is "not found". A place is found by its app alone, whatever owner `page` was
    /// read with: the app may have been passed on since, and every caller has checked the person.
    pub(crate) fn home_of_page(&self, page: &PageRow) -> Result<Home, OrchestratorError> {
        let conn = self.spaces_conn()?;
        conn.query_row(
            &format!(
                "SELECT {SPACE_COLUMNS}, app_place_of IS NOT NULL FROM spaces \
                 WHERE space_id = ?1 \
                 AND (app_place_of = ?3 OR (app_place_of IS NULL AND owner_user_id = ?2))"
            ),
            params![page.space_id, page.owner_user_id, page.page_id],
            |row| {
                Ok(Home {
                    space: space_from_row(row)?,
                    // The column after `SPACE_COLUMNS`.
                    is_place: row.get("app_place_of IS NOT NULL")?,
                })
            },
        )
        .optional()?
        .ok_or_else(|| OrchestratorError::NotFound("space not found".into()))
    }

    /// The app that `folder` of `space_id` is linked to, whatever the kind of the link. Also for
    /// a background job's copy of that workspace (TA-R16). Not an app that was deleted since; a
    /// folder may have a link to such a one and to a living one (TA-R144).
    pub(crate) fn linked_app(
        &self,
        space_id: &str,
        folder: &str,
    ) -> Result<Option<LinkedApp>, OrchestratorError> {
        Ok(self
            .spaces_conn()?
            .query_row(
                "SELECT c.space_id, c.path, c.page_id, c.base_version, c.made_at, c.kind, c.state \
                 FROM app_copies c JOIN pages p ON p.page_id = c.page_id \
                 WHERE c.path = ?2 AND (c.space_id = ?1 OR c.space_id IN \
                 (SELECT main_space_id FROM background_jobs WHERE copy_space_id = ?1)) \
                 ORDER BY c.space_id = ?1 DESC, c.made_at DESC LIMIT 1",
                params![space_id, folder],
                |r| {
                    Ok(LinkedApp {
                        link: Link {
                            space_id: r.get(0)?,
                            path: r.get(1)?,
                            page_id: r.get(2)?,
                            base_version: r.get(3)?,
                            made_at: r.get(4)?,
                        },
                        copy: r.get::<_, String>(5)? == "copy",
                        being_made: r.get::<_, String>(6)? == "being_made",
                    })
                },
            )
            .optional()?)
    }

    /// Links `folder` as a copy of the app that is "being made" (team-apps TA-R132). `false`: a
    /// link has the folder already, of any app, and nothing is written.
    pub(crate) fn begin_copy(&self, link: &Link) -> Result<bool, OrchestratorError> {
        let written = self.spaces_conn()?.execute(
            "INSERT INTO app_copies (space_id, path, page_id, base_version, made_at, kind, state) \
             SELECT ?1, ?2, ?3, ?4, ?5, 'copy', 'being_made' WHERE NOT EXISTS \
             (SELECT 1 FROM app_copies WHERE space_id = ?1 AND path = ?2)",
            params![
                link.space_id,
                link.path,
                link.page_id,
                link.base_version,
                link.made_at
            ],
        )?;
        Ok(written == 1)
    }

    /// Ends a link of [`Self::begin_copy`]: the machine has the folder (`made`), or it has not
    /// and the link goes. Whether the link was still there.
    pub(crate) fn end_copy(&self, link: &Link, made: bool) -> Result<bool, OrchestratorError> {
        let change = if made {
            "UPDATE app_copies SET state = 'made'"
        } else {
            "DELETE FROM app_copies"
        };
        let ended = self.spaces_conn()?.execute(
            &format!(
                "{change} WHERE space_id = ?1 AND path = ?2 AND page_id = ?3 \
                 AND kind = 'copy' AND state = 'being_made'"
            ),
            params![link.space_id, link.path, link.page_id],
        )?;
        Ok(ended == 1)
    }

    /// The workspaces that an app moved out of.
    pub(crate) fn moved_from(&self) -> Result<Vec<String>, OrchestratorError> {
        let conn = self.spaces_conn()?;
        let mut stmt = conn.prepare(
            "SELECT DISTINCT space_id FROM app_copies WHERE kind = 'moved' ORDER BY space_id",
        )?;
        let spaces = stmt
            .query_map([], |r| r.get(0))?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(spaces)
    }

    /// The links of the folders that apps moved out of `space_id`, the oldest first.
    pub(crate) fn links_of_space(&self, space_id: &str) -> Result<Vec<Link>, OrchestratorError> {
        links_in(&*self.spaces_conn()?, "space_id", space_id)
    }

    /// The folders that moved apps had their data in, as manifests name them, each with the
    /// second of its move (TA-R17).
    pub(crate) fn moved_data_folders(
        &self,
        space_id: &str,
    ) -> Result<Vec<(String, i64)>, OrchestratorError> {
        let links = self.links_of_space(space_id)?.into_iter();
        let folder = |l: Link| (crate::data_sets::saved_folder(&l.data_folder()), l.made_at);
        Ok(links.map(folder).collect())
    }

    /// The link of a moved app, `None` for an app that didn't move.
    pub(crate) fn link_of_page(&self, page_id: &str) -> Result<Option<Link>, OrchestratorError> {
        Ok(links_in(&*self.spaces_conn()?, "page_id", page_id)?.pop())
    }
}

/// Makes the app's folder in the files of a machine that is about to start in its place. In a
/// workspace the agent's files make the folder; in a place nothing does, and an app without data
/// could not start (TA-R12). Nothing for a workspace.
pub(crate) fn make_app_folder(
    store: &SqliteWorkflowStore,
    wm: &vam_storage::WorkspaceManager,
    space_id: &str,
    session_id: &str,
) -> Result<(), OrchestratorError> {
    let path: Option<String> = store
        .spaces_conn()?
        .query_row(
            "SELECT p.path FROM spaces s JOIN pages p ON p.page_id = s.app_place_of \
             WHERE s.space_id = ?1",
            params![space_id],
            |r| r.get(0),
        )
        .optional()?;
    let Some((folder, _)) = path.as_deref().and_then(|path| path.rsplit_once('/')) else {
        return Ok(());
    };
    wm.make_folder(session_id, &format!("workspace/{folder}"))
        .map_err(|e| OrchestratorError::Core(format!("the app's folder was not made: {e}")))
}

#[cfg(test)]
mod tests;
