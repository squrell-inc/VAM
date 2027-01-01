//! The `pages` and `page_versions` tables (design `pages-artifacts-dashboard.md` section 3).
//!
//! vamd writes every row; the agent never names an owner or a Space. A version holds only the
//! hash of its page manifest in the Space's content store: no page bytes live in SQLite (PG-R36).
//! A page is read with its owner: a page another member owns reads exactly as a missing one
//! (PG-R27).

use rusqlite::{params, Connection, OptionalExtension, Row, Transaction};
use vam_spec::widget_size::WidgetSize;

use crate::error::OrchestratorError;
use crate::page_calls::Reply;
use crate::page_share::{page_access_in, reach_in, Access, Caller, Level, Reach};
use crate::workflow::SqliteWorkflowStore;

pub const PAGE_PREFIX: &str = "pg_";

/// Page kinds the table accepts. `app` is lane 4's; the publish tool refuses it until then.
pub const KINDS: &[&str] = &["card", "document", "deck", "app"];

pub(crate) fn initialize_schema(connection: &Connection) -> Result<(), OrchestratorError> {
    connection.execute_batch(
        "
        CREATE TABLE IF NOT EXISTS pages (
            page_id TEXT PRIMARY KEY NOT NULL,
            owner_user_id TEXT NOT NULL,
            space_id TEXT NOT NULL,
            path TEXT NOT NULL,
            kind TEXT NOT NULL CHECK (kind IN ('card', 'document', 'deck', 'app')),
            title TEXT NOT NULL CHECK (length(title) BETWEEN 1 AND 120),
            size TEXT CHECK (size IS NULL OR size IN ('s', 'm', 'l')),
            refresh_note TEXT CHECK (refresh_note IS NULL OR length(refresh_note) <= 1000),
            agent_urn TEXT NOT NULL DEFAULT '',
            agent_version TEXT NOT NULL DEFAULT '',
            origin_thread_id TEXT NOT NULL DEFAULT '',
            refresh_thread_id TEXT,
            current_version INTEGER NOT NULL,
            created_at INTEGER NOT NULL,
            updated_at INTEGER NOT NULL,
            -- Orders the list exactly: raised on every publish, so two pages touched in one
            -- second still sort newest first.
            seq INTEGER NOT NULL DEFAULT 0,
            UNIQUE (space_id, path)
        );
        CREATE INDEX IF NOT EXISTS idx_pages_owner_updated
            ON pages(owner_user_id, seq DESC);
        CREATE TABLE IF NOT EXISTS page_versions (
            page_id TEXT NOT NULL REFERENCES pages(page_id) ON DELETE CASCADE,
            version INTEGER NOT NULL,
            manifest_hash TEXT NOT NULL,
            source_manifest TEXT,
            run_id TEXT NOT NULL,
            call_id TEXT NOT NULL,
            bytes_total INTEGER NOT NULL,
            asset_count INTEGER NOT NULL,
            clean_report TEXT NOT NULL,
            created_at INTEGER NOT NULL,
            PRIMARY KEY (page_id, version)
        );
        CREATE INDEX IF NOT EXISTS idx_page_versions_run ON page_versions(run_id, created_at);
        -- The one shared call-record table (AP-R7). This lane writes kind `app_call`; later lanes
        -- add kinds and nullable columns. Only vamd writes it.
        CREATE TABLE IF NOT EXISTS page_app_calls (
            call_id TEXT PRIMARY KEY NOT NULL,
            kind TEXT NOT NULL DEFAULT 'app_call',
            page_id TEXT,
            version INTEGER,
            space_id TEXT NOT NULL,
            session_id TEXT,
            user_id TEXT NOT NULL,
            action TEXT,
            idempotency_key TEXT,
            input_sha256 TEXT,
            input_bytes INTEGER,
            status TEXT NOT NULL,
            error_code TEXT,
            exit_code INTEGER,
            response_json TEXT,
            stderr_tail TEXT,
            cold_start INTEGER NOT NULL DEFAULT 0,
            created_at INTEGER NOT NULL,
            finished_at INTEGER,
            UNIQUE (page_id, user_id, idempotency_key)
        );
        CREATE INDEX IF NOT EXISTS idx_page_app_calls_space ON page_app_calls(space_id, created_at);
        ",
    )?;
    // AP-R47: NULL or 'org'. Added in place so a database made before this lane upgrades.
    crate::spaces::add_column_if_missing(
        connection,
        "pages",
        "template_scope",
        "TEXT CHECK (template_scope IS NULL OR template_scope = 'org')",
    )?;
    crate::pins::add_size_columns(connection, "pages")?;
    // OA-R30 / SR-R31: the columns kinds other than `app_call` write, all nullable. `confirm_id`
    // and `expires_at` (seconds) hold an outside action's confirm; the rest is the record of
    // what the action called.
    for (column, ty) in CALL_RECORD_COLUMNS {
        crate::spaces::add_column_if_missing(connection, "page_app_calls", column, ty)?;
    }
    // UA-R38: who pressed, and the run of a press by an agent.
    crate::spaces::add_column_if_missing(
        connection,
        "page_app_calls",
        "pressed_by",
        "TEXT NOT NULL DEFAULT 'person'",
    )?;
    crate::spaces::add_column_if_missing(connection, "page_app_calls", "run_id", "TEXT")?;
    // Team-apps TA-R186: a failed press that may have been saved, and the list's order.
    crate::spaces::add_column_if_missing(
        connection,
        "page_app_calls",
        "unsure",
        "INTEGER NOT NULL DEFAULT 0",
    )?;
    connection.execute_batch(
        "CREATE UNIQUE INDEX IF NOT EXISTS idx_page_app_calls_confirm
             ON page_app_calls(confirm_id) WHERE confirm_id IS NOT NULL;
         CREATE INDEX IF NOT EXISTS idx_page_app_calls_page
             ON page_app_calls(page_id, created_at);
         CREATE INDEX IF NOT EXISTS idx_page_app_calls_run
             ON page_app_calls(run_id) WHERE run_id IS NOT NULL;",
    )?;
    add_audience_columns(connection)?;
    // DF-R22: the last good app snapshot (its JSON text) and when it was taken, in ms.
    crate::spaces::add_column_if_missing(connection, "pages", "snapshot_manifest", "TEXT")?;
    crate::spaces::add_column_if_missing(connection, "pages", "snapshot_at", "INTEGER")?;
    connection.execute_batch(
        "
        -- Share links (SL-R1): who besides the owner may read a page, and who did.
        CREATE TABLE IF NOT EXISTS page_audience_users (
            page_id TEXT NOT NULL,
            user_id TEXT NOT NULL,
            added_at INTEGER NOT NULL,
            PRIMARY KEY (page_id, user_id)
        );
        CREATE TABLE IF NOT EXISTS page_reads (
            page_id TEXT NOT NULL,
            reader_user_id TEXT NOT NULL,
            -- UTC `YYYY-MM-DD`.
            day TEXT NOT NULL,
            -- The version read last that day.
            version INTEGER NOT NULL,
            count INTEGER NOT NULL,
            first_at INTEGER NOT NULL,
            last_at INTEGER NOT NULL,
            PRIMARY KEY (page_id, reader_user_id, day)
        );
        CREATE INDEX IF NOT EXISTS idx_page_reads_page_last ON page_reads(page_id, last_at);
        CREATE INDEX IF NOT EXISTS idx_page_reads_day ON page_reads(day);
        ",
    )?;
    // Team-apps TA-R40: the levels on an app. Empty in every row from before, which opens nothing.
    crate::spaces::add_column_if_missing(connection, "pages", "org_level", "TEXT")?;
    crate::spaces::add_column_if_missing(connection, "page_audience_users", "level", "TEXT")?;
    // Team-apps TA-R176: who the owner picked to approve. Nobody in every row from before.
    crate::spaces::add_column_if_missing(
        connection,
        "page_audience_users",
        "approver",
        "INTEGER NOT NULL DEFAULT 0",
    )?;
    // Team-apps TA-R182, TA-R185: what people typed, and who has been told that it is kept.
    crate::app_values::create_tables(connection)?;
    crate::spaces::add_column_if_missing(connection, "page_versions", "published_by", "TEXT")?;
    crate::spaces::add_column_if_missing(connection, "page_versions", "made_from", "INTEGER")?;
    Ok(())
}

/// `pages.audience` and `pages.audience_updated_at` on a table made before share links; a
/// column that is already there is fine (the `users.deactivated_at` precedent).
fn add_audience_columns(connection: &Connection) -> Result<(), OrchestratorError> {
    for sql in [
        "ALTER TABLE pages ADD COLUMN audience TEXT NOT NULL DEFAULT 'owner' \
         CHECK (audience IN ('owner', 'users', 'org'))",
        "ALTER TABLE pages ADD COLUMN audience_updated_at INTEGER",
    ] {
        match connection.execute(sql, []) {
            Ok(_) => {}
            Err(e) if e.to_string().to_lowercase().contains("duplicate column") => {}
            Err(e) => return Err(OrchestratorError::Database(e)),
        }
    }
    Ok(())
}

/// Deletes the rows of a page in the caller's transaction and answers the manifests its versions
/// named.
pub(crate) fn delete_page_rows(
    tx: &Connection,
    page_id: &str,
) -> Result<Vec<String>, OrchestratorError> {
    let hashes: Vec<String> = {
        let mut stmt = tx.prepare("SELECT manifest_hash FROM page_versions WHERE page_id = ?1")?;
        let rows = stmt
            .query_map(params![page_id], |r| r.get::<_, String>(0))?
            .collect::<Result<Vec<_>, _>>()?;
        rows
    };
    tx.execute(
        "DELETE FROM page_versions WHERE page_id = ?1",
        params![page_id],
    )?;
    // SL-R16: the audience and the read log go with the page.
    tx.execute(
        "DELETE FROM page_audience_users WHERE page_id = ?1",
        params![page_id],
    )?;
    tx.execute(
        "DELETE FROM page_reads WHERE page_id = ?1",
        params![page_id],
    )?;
    // What a restore brought back about its agent, with the people who may use it.
    tx.execute(
        "DELETE FROM restored_agents WHERE page_id = ?1",
        params![page_id],
    )?;
    // TA-R184: what people typed goes with the app.
    crate::app_values::delete_rows_in(tx, page_id)?;
    // The folders of copies are ordinary folders again (team-apps TA-R144). The link of a moved
    // app stays while old saves need it.
    tx.execute(
        "DELETE FROM app_copies WHERE page_id = ?1 AND kind = 'copy'",
        params![page_id],
    )?;
    // DB-R15: every pin of the page goes in the same transaction.
    crate::pins::delete_rows_of_page(tx, page_id)?;
    crate::app_events::delete_rows_of_page(tx, page_id)?;
    // The open notices about the share go with the app (team-apps TA-R60).
    crate::notifications::resolve_app_shared(tx, page_id, None, "deleted")?;
    crate::notifications::resolve_app_passed_on(tx, page_id, "deleted")?;
    tx.execute("DELETE FROM pages WHERE page_id = ?1", params![page_id])?;
    Ok(hashes)
}

/// Nullable columns added to `page_app_calls` for kind `outside_action` (OA-R30).
const CALL_RECORD_COLUMNS: [(&str, &str); 10] = [
    ("pin_id", "TEXT"),
    ("refresh_trigger", "TEXT"),
    ("confirm_id", "TEXT"),
    ("expires_at", "INTEGER"),
    ("tool", "TEXT"),
    ("connection_id", "TEXT"),
    ("broker_id", "TEXT"),
    ("args_sha256", "TEXT"),
    ("reason", "TEXT"),
    ("bytes", "INTEGER"),
];

fn now_secs() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

/// One `pages` row.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PageRow {
    pub page_id: String,
    pub owner_user_id: String,
    pub space_id: String,
    pub path: String,
    pub kind: String,
    pub title: String,
    pub size: Option<WidgetSize>,
    pub refresh_note: Option<String>,
    pub agent_urn: String,
    pub agent_version: String,
    pub origin_thread_id: String,
    pub current_version: i64,
    pub created_at: i64,
    pub updated_at: i64,
    pub seq: i64,
    /// `None` or `Some("org")` (AP-R39).
    pub template_scope: Option<String>,
    /// Who may read besides the owner: `owner`, `users` or `org` (share links, SL-R1).
    pub audience: String,
    /// The last good snapshot of an app page: the JSON text of an object within lane 4's cap
    /// (DF-R22, DF-R23). `None` until the first good refresh.
    pub snapshot_manifest: Option<String>,
    /// When `snapshot_manifest` was taken, in ms.
    pub snapshot_at: Option<i64>,
}

pub(crate) const PAGE_COLUMNS: &str = "page_id, owner_user_id, space_id, path, kind, title, size, \
     refresh_note, agent_urn, agent_version, origin_thread_id, current_version, created_at, \
     updated_at, seq, template_scope, audience, snapshot_manifest, snapshot_at, cols, rows";

/// The page when `owner` owns it; a foreign or missing id is `None` alike.
pub(crate) fn page_of(
    conn: &Connection,
    owner: &str,
    page_id: &str,
) -> Result<Option<PageRow>, OrchestratorError> {
    Ok(conn
        .query_row(
            &format!("SELECT {PAGE_COLUMNS} FROM pages WHERE page_id = ?1 AND owner_user_id = ?2"),
            params![page_id, owner],
            page_from_row,
        )
        .optional()?)
}

pub(crate) fn page_from_row(r: &Row<'_>) -> rusqlite::Result<PageRow> {
    let (size, cols, rows): (Option<String>, _, _) = (r.get(6)?, r.get(19)?, r.get(20)?);
    Ok(PageRow {
        page_id: r.get(0)?,
        owner_user_id: r.get(1)?,
        space_id: r.get(2)?,
        path: r.get(3)?,
        kind: r.get(4)?,
        title: r.get(5)?,
        size: size.and_then(|name| WidgetSize::stored(&name, cols, rows)),
        refresh_note: r.get(7)?,
        agent_urn: r.get(8)?,
        agent_version: r.get(9)?,
        origin_thread_id: r.get(10)?,
        current_version: r.get(11)?,
        created_at: r.get(12)?,
        updated_at: r.get(13)?,
        seq: r.get(14)?,
        template_scope: r.get(15)?,
        audience: r.get(16)?,
        snapshot_manifest: r.get(17)?,
        snapshot_at: r.get(18)?,
    })
}

/// One `page_versions` row.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VersionRow {
    pub page_id: String,
    pub version: i64,
    pub manifest_hash: String,
    pub source_manifest: Option<String>,
    pub run_id: String,
    pub call_id: String,
    pub bytes_total: i64,
    pub asset_count: i64,
    pub clean_report: String,
    pub created_at: i64,
    /// The person who published it. `None` for a version from before, or from a restore.
    pub published_by: Option<String>,
    /// The version that the folder was copied from, or that was gone back to.
    pub made_from: Option<i64>,
}

const VERSION_COLUMNS: &str = "page_id, version, manifest_hash, source_manifest, run_id, \
     call_id, bytes_total, asset_count, clean_report, created_at, published_by, made_from";

fn version_from_row(r: &Row<'_>) -> rusqlite::Result<VersionRow> {
    Ok(VersionRow {
        page_id: r.get(0)?,
        version: r.get(1)?,
        manifest_hash: r.get(2)?,
        source_manifest: r.get(3)?,
        run_id: r.get(4)?,
        call_id: r.get(5)?,
        bytes_total: r.get(6)?,
        asset_count: r.get(7)?,
        clean_report: r.get(8)?,
        created_at: r.get(9)?,
        published_by: r.get(10)?,
        made_from: r.get(11)?,
    })
}

/// What the person of a publish to a shared app was shown.
pub(crate) struct Shown<'a> {
    pub title: &'a str,
    pub people: Reach,
    /// The publish opens a button that was for approvers: only the owner's may (TA-R137).
    pub opens_buttons: bool,
}

/// What a publish writes. Owner, Space and agent come from the leased run.
#[derive(Debug, Clone)]
pub struct NewVersion<'a> {
    pub owner_user_id: &'a str,
    pub space_id: &'a str,
    pub path: &'a str,
    pub kind: &'a str,
    pub title: &'a str,
    pub size: Option<WidgetSize>,
    pub refresh_note: Option<&'a str>,
    pub agent_urn: &'a str,
    pub agent_version: &'a str,
    pub thread_id: &'a str,
    pub manifest_hash: &'a str,
    pub source_manifest: Option<&'a str>,
    pub run_id: &'a str,
    pub call_id: &'a str,
    pub bytes_total: i64,
    pub asset_count: i64,
    pub clean_report: &'a str,
    pub published_by: Option<&'a str>,
    /// Only a publish from a linked folder and a going back set it.
    pub made_from: Option<i64>,
}

/// The page and version a publish wrote.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Published {
    pub page_id: String,
    pub version: i64,
    /// Manifest hashes of the versions this publish pruned (PG-R18): the caller deletes a
    /// manifest file when no remaining version names it.
    pub pruned: Vec<String>,
}

/// Versions a page keeps (PG-R18).
pub const MAX_VERSIONS: i64 = 20;
/// Pages one Space holds (PG-R12).
pub const MAX_PAGES_PER_SPACE: i64 = 200;

/// A filter and cursor for [`SqliteWorkflowStore::list_pages`].
#[derive(Debug, Clone, Default)]
pub struct PageFilter<'a> {
    pub space_id: Option<&'a str>,
    pub kind: Option<&'a str>,
    /// `seq` of the last row of the previous page.
    pub after: Option<i64>,
}

fn publish_in(tx: &Transaction<'_>, v: &NewVersion<'_>) -> Result<Published, OrchestratorError> {
    let now = now_secs();
    let (size, cols, rows) = (
        v.size.map(WidgetSize::old_name),
        v.size.map(WidgetSize::cols),
        v.size.map(WidgetSize::rows),
    );
    let existing: Option<(String, i64)> = tx
        .query_row(
            "SELECT page_id, owner_user_id FROM pages WHERE space_id = ?1 AND path = ?2",
            params![v.space_id, v.path],
            |r| Ok((r.get::<_, String>(0)?, 0)),
        )
        .optional()?;
    let page_id = match existing {
        Some((id, _)) => id,
        None => {
            let id = crate::spaces::mint_id(PAGE_PREFIX);
            tx.execute(
                "INSERT INTO pages (page_id, owner_user_id, space_id, path, kind, title, size,
                    refresh_note, agent_urn, agent_version, origin_thread_id, current_version,
                    created_at, updated_at, cols, rows)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, 0, ?12, ?12, ?13, ?14)",
                params![
                    id,
                    v.owner_user_id,
                    v.space_id,
                    v.path,
                    v.kind,
                    v.title,
                    size,
                    v.refresh_note,
                    v.agent_urn,
                    v.agent_version,
                    v.thread_id,
                    now,
                    cols,
                    rows
                ],
            )?;
            id
        }
    };
    // `MAX(version) + 1`: a pruned or deleted number is never handed out again.
    let version: i64 = tx.query_row(
        "SELECT COALESCE(MAX(version), 0) + 1 FROM page_versions WHERE page_id = ?1",
        params![page_id],
        |r| r.get(0),
    )?;
    tx.execute(
        "INSERT INTO page_versions (page_id, version, manifest_hash, source_manifest, run_id,
            call_id, bytes_total, asset_count, clean_report, created_at, published_by, made_from)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)",
        params![
            page_id,
            version,
            v.manifest_hash,
            v.source_manifest,
            v.run_id,
            v.call_id,
            v.bytes_total,
            v.asset_count,
            v.clean_report,
            now,
            v.published_by,
            v.made_from
        ],
    )?;
    tx.execute(
        "UPDATE pages SET current_version = ?2, title = ?3, kind = ?4, size = ?5,
            refresh_note = ?6, updated_at = ?7, cols = ?8, rows = ?9,
            seq = (SELECT COALESCE(MAX(seq), 0) + 1 FROM pages) WHERE page_id = ?1",
        params![
            page_id,
            version,
            v.title,
            v.kind,
            size,
            v.refresh_note,
            now,
            cols,
            rows
        ],
    )?;
    // Past MAX_VERSIONS, the oldest rows go (never the version just added).
    let pruned: Vec<(i64, String)> = {
        let mut stmt = tx.prepare(
            "SELECT version, manifest_hash FROM page_versions WHERE page_id = ?1
             ORDER BY version DESC LIMIT -1 OFFSET ?2",
        )?;
        let rows = stmt
            .query_map(params![page_id, MAX_VERSIONS], |r| {
                Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?))
            })?
            .collect::<Result<Vec<_>, _>>()?;
        rows
    };
    for (old, _) in &pruned {
        tx.execute(
            "DELETE FROM page_versions WHERE page_id = ?1 AND version = ?2",
            params![page_id, old],
        )?;
    }
    Ok(Published {
        page_id,
        version,
        pruned: pruned.into_iter().map(|(_, hash)| hash).collect(),
    })
}

impl SqliteWorkflowStore {
    pub(crate) fn pages_conn(
        &self,
    ) -> Result<std::sync::MutexGuard<'_, Connection>, OrchestratorError> {
        self.connection
            .lock()
            .map_err(|_| OrchestratorError::StorageUnavailable)
    }

    /// Adds a page on the first publish of `(space_id, path)`, else version n+1 (PG-R16, PG-R17),
    /// in one transaction.
    pub fn publish_page_version(&self, v: &NewVersion<'_>) -> Result<Published, OrchestratorError> {
        let mut conn = self.pages_conn()?;
        let tx = conn.transaction()?;
        let out = publish_in(&tx, v)?;
        tx.commit()?;
        Ok(out)
    }

    /// Adds the next version to the shared app `page_id` and makes it the base of the linked
    /// `folder` it came from, in one transaction (team-apps TA-R140). `None`, and nothing is
    /// written, when the page is not at `(v.space_id, v.path)` at the version `v.made_from`, or
    /// the folder is not linked to it at that version, or the publisher may no longer change it,
    /// or it has another title or is for more people than `shown`, or the publisher is not the
    /// owner and `shown` opens a button. It never adds a page.
    pub(crate) fn publish_to_shared_app(
        &self,
        v: &NewVersion<'_>,
        page_id: &str,
        folder_space: &str,
        folder: &str,
        shown: &Shown<'_>,
    ) -> Result<Option<Published>, OrchestratorError> {
        let mut conn = self.pages_conn()?;
        let tx = conn.transaction()?;
        // Level, title and audience in the same transaction as the write (TA-R138).
        let publisher = Caller {
            user_id: v.published_by.unwrap_or_default(),
            app_key: false,
        };
        let title = match page_access_in(&tx, &publisher, page_id)? {
            Some(Access::Owner(page)) => page.title,
            Some(Access::Viewer(page, Some(Level::Change))) if !shown.opens_buttons => page.title,
            _ => return Ok(None),
        };
        if title != shown.title || reach_in(&tx, page_id)? > shown.people {
            return Ok(None);
        }
        let there: Option<i64> = tx
            .query_row(
                "SELECT 1 FROM pages WHERE page_id = ?1 AND space_id = ?2 AND path = ?3 \
                 AND current_version = ?4",
                params![page_id, v.space_id, v.path, v.made_from],
                |r| r.get(0),
            )
            .optional()?;
        if there.is_none() {
            return Ok(None);
        }
        let out = publish_in(&tx, v)?;
        let based = tx.execute(
            "UPDATE app_copies SET base_version = ?4 WHERE space_id = ?1 AND path = ?2 \
             AND page_id = ?3 AND base_version = ?5 AND state = 'made'",
            params![folder_space, folder, page_id, out.version, v.made_from],
        )?;
        if based != 1 {
            return Ok(None);
        }
        tx.commit()?;
        Ok(Some(out))
    }

    /// Adds the version that a going back made and ends its call row `call_id` with `reply`, in
    /// one transaction (team-apps TA-R148): a request that is cut off later is answered again,
    /// not run again. `None`, and nothing is written, when the publisher may no longer change
    /// the app, or the app is not at the version or title that `v` was made from, or the
    /// publisher is not the owner and `v` opens a button of `newest` (TA-R137).
    pub(crate) fn publish_restored_version(
        &self,
        v: &NewVersion<'_>,
        page_id: &str,
        newest: i64,
        opens_buttons: bool,
        call_id: &str,
        reply: impl FnOnce(i64) -> Reply,
    ) -> Result<Option<(Published, Reply)>, OrchestratorError> {
        let mut conn = self.pages_conn()?;
        let tx = conn.transaction()?;
        let publisher = Caller {
            user_id: v.published_by.unwrap_or_default(),
            app_key: false,
        };
        match page_access_in(&tx, &publisher, page_id)? {
            Some(Access::Owner(_)) => {}
            Some(Access::Viewer(_, Some(Level::Change))) if !opens_buttons => {}
            _ => return Ok(None),
        }
        let there: Option<i64> = tx
            .query_row(
                "SELECT 1 FROM pages WHERE page_id = ?1 AND space_id = ?2 AND path = ?3 \
                 AND current_version = ?4 AND title = ?5",
                params![page_id, v.space_id, v.path, newest, v.title],
                |r| r.get(0),
            )
            .optional()?;
        if there.is_none() {
            return Ok(None);
        }
        let out = publish_in(&tx, v)?;
        let reply = reply(out.version);
        tx.execute(
            "UPDATE page_app_calls SET status = 'ok', response_json = ?2, finished_at = ?3 \
             WHERE call_id = ?1 AND status = 'running'",
            params![call_id, reply.to_stored(), now_secs()],
        )?;
        tx.commit()?;
        Ok(Some((out, reply)))
    }

    /// The page of `(space_id, path)`, when it has one: a publish to it adds a version and is not
    /// a new page for the per-Space cap.
    pub fn page_at(
        &self,
        space_id: &str,
        path: &str,
    ) -> Result<Option<PageRow>, OrchestratorError> {
        let conn = self.pages_conn()?;
        Ok(conn
            .query_row(
                &format!("SELECT {PAGE_COLUMNS} FROM pages WHERE space_id = ?1 AND path = ?2"),
                params![space_id, path],
                page_from_row,
            )
            .optional()?)
    }

    pub fn page_exists(&self, space_id: &str, path: &str) -> Result<bool, OrchestratorError> {
        Ok(self.page_at(space_id, path)?.is_some())
    }

    /// How many pages a Space holds (PG-R12).
    pub fn count_pages_in_space(&self, space_id: &str) -> Result<i64, OrchestratorError> {
        let conn = self.pages_conn()?;
        Ok(conn.query_row(
            "SELECT COUNT(*) FROM pages WHERE space_id = ?1",
            params![space_id],
            |r| r.get(0),
        )?)
    }

    /// The owner of the App a Space belongs to, `None` for a Space with no App (PG-R39).
    pub fn app_owner_of_space(&self, space_id: &str) -> Result<Option<String>, OrchestratorError> {
        let conn = self.pages_conn()?;
        Ok(conn
            .query_row(
                "SELECT a.owner_user_id FROM spaces s JOIN apps a ON a.app_id = s.app_id
                 WHERE s.space_id = ?1",
                params![space_id],
                |r| r.get(0),
            )
            .optional()?)
    }

    /// The page when `owner` owns it; a foreign or missing id is `None` alike.
    pub fn get_page(
        &self,
        owner: &str,
        page_id: &str,
    ) -> Result<Option<PageRow>, OrchestratorError> {
        let owner = crate::owner::resolved_owner(owner);
        page_of(&*self.pages_conn()?, owner, page_id)
    }

    /// The page by id whoever owns it. Only the call route reads this way: it must tell a
    /// caller who is not the owner (403 `owner_only`, AP-R12) from a missing page (404).
    pub fn get_page_any_owner(&self, page_id: &str) -> Result<Option<PageRow>, OrchestratorError> {
        let conn = self.pages_conn()?;
        Ok(conn
            .query_row(
                &format!("SELECT {PAGE_COLUMNS} FROM pages WHERE page_id = ?1"),
                params![page_id],
                page_from_row,
            )
            .optional()?)
    }

    /// Sets (`Some("org")`) or clears the page's template scope; `false` when no such page.
    pub fn set_template_scope(
        &self,
        page_id: &str,
        scope: Option<&str>,
    ) -> Result<bool, OrchestratorError> {
        let conn = self.pages_conn()?;
        let n = conn.execute(
            "UPDATE pages SET template_scope = ?2 WHERE page_id = ?1",
            params![page_id, scope],
        )?;
        Ok(n > 0)
    }

    /// The name others see of a user, or nothing for one that is gone.
    pub fn shown_name(&self, user_id: &str) -> String {
        let Ok(user) = self.get_user(user_id) else {
            return String::new();
        };
        let named = user.display_name.filter(|name| !name.trim().is_empty());
        named.unwrap_or(user.username)
    }

    /// The app pages of a Space: `(page_id, path, snapshot_manifest)`.
    pub fn app_pages_in_space(
        &self,
        space_id: &str,
    ) -> Result<Vec<(String, String, Option<String>)>, OrchestratorError> {
        let conn = self.pages_conn()?;
        let mut stmt = conn.prepare(
            "SELECT page_id, path, snapshot_manifest FROM pages
             WHERE space_id = ?1 AND kind = 'app' ORDER BY path",
        )?;
        let rows = stmt
            .query_map(params![space_id], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows)
    }

    /// Sets the page's last good snapshot (DF-R23); `false` when no such page.
    pub fn set_page_snapshot(
        &self,
        page_id: &str,
        snapshot: &str,
        at_ms: i64,
    ) -> Result<bool, OrchestratorError> {
        let conn = self.pages_conn()?;
        let n = conn.execute(
            "UPDATE pages SET snapshot_manifest = ?2, snapshot_at = ?3 WHERE page_id = ?1",
            params![page_id, snapshot, at_ms],
        )?;
        Ok(n > 0)
    }

    /// The org templates (app pages with `template_scope = 'org'`), most recently updated first;
    /// `after` is the `seq` of the last row of the previous page.
    pub fn list_templates(
        &self,
        after: Option<i64>,
        limit: usize,
    ) -> Result<Vec<PageRow>, OrchestratorError> {
        let conn = self.pages_conn()?;
        let mut stmt = conn.prepare(&format!(
            "SELECT {PAGE_COLUMNS} FROM pages
             WHERE template_scope = 'org' AND kind = 'app'
               AND (?1 IS NULL OR seq < ?1)
             ORDER BY seq DESC
             LIMIT ?2"
        ))?;
        let rows = stmt
            .query_map(params![after, limit as i64], page_from_row)?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(rows)
    }

    /// The owner's pages, most recently updated first; `limit` rows.
    pub fn list_pages(
        &self,
        owner: &str,
        filter: &PageFilter<'_>,
        limit: usize,
    ) -> Result<Vec<PageRow>, OrchestratorError> {
        let conn = self.pages_conn()?;
        let mut stmt = conn.prepare(&format!(
            "SELECT {PAGE_COLUMNS} FROM pages
             WHERE owner_user_id = ?1
               AND (?2 IS NULL OR space_id = ?2)
               AND (?3 IS NULL OR kind = ?3)
               AND (?4 IS NULL OR seq < ?4)
             ORDER BY seq DESC
             LIMIT ?5"
        ))?;
        let rows = stmt
            .query_map(
                params![
                    crate::owner::resolved_owner(owner),
                    filter.space_id,
                    filter.kind,
                    filter.after,
                    limit as i64
                ],
                page_from_row,
            )?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(rows)
    }

    /// A page's versions, newest first.
    /// The thread a page's refresh runs use, once the first refresh made it (DB-R24).
    pub fn page_refresh_thread(&self, page_id: &str) -> Result<Option<String>, OrchestratorError> {
        let conn = self.pages_conn()?;
        Ok(conn
            .query_row(
                "SELECT refresh_thread_id FROM pages WHERE page_id = ?1",
                params![page_id],
                |r| r.get::<_, Option<String>>(0),
            )
            .optional()?
            .flatten()
            .filter(|t| !t.is_empty()))
    }

    /// Stores the page's refresh thread (the first refresh, or a replacement for a gone one).
    pub fn set_page_refresh_thread(
        &self,
        page_id: &str,
        thread_id: &str,
    ) -> Result<(), OrchestratorError> {
        let conn = self.pages_conn()?;
        conn.execute(
            "UPDATE pages SET refresh_thread_id = ?2 WHERE page_id = ?1",
            params![page_id, thread_id],
        )?;
        Ok(())
    }

    pub fn list_page_versions(&self, page_id: &str) -> Result<Vec<VersionRow>, OrchestratorError> {
        let conn = self.pages_conn()?;
        let mut stmt = conn.prepare(&format!(
            "SELECT {VERSION_COLUMNS} FROM page_versions WHERE page_id = ?1 ORDER BY version DESC"
        ))?;
        let rows = stmt
            .query_map(params![page_id], version_from_row)?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(rows)
    }

    pub fn get_page_version(
        &self,
        page_id: &str,
        version: i64,
    ) -> Result<Option<VersionRow>, OrchestratorError> {
        let conn = self.pages_conn()?;
        Ok(conn
            .query_row(
                &format!(
                    "SELECT {VERSION_COLUMNS} FROM page_versions WHERE page_id = ?1 AND version = ?2"
                ),
                params![page_id, version],
                version_from_row,
            )
            .optional()?)
    }

    /// Drops the page and its versions; returns the Space and the manifest hashes the versions
    /// held, so the caller can delete the files. `None` when `owner` does not own the page.
    pub fn delete_page(
        &self,
        owner: &str,
        page_id: &str,
    ) -> Result<Option<(String, Vec<String>)>, OrchestratorError> {
        let mut conn = self.pages_conn()?;
        let tx = conn.transaction()?;
        let space: Option<String> = tx
            .query_row(
                "SELECT space_id FROM pages WHERE page_id = ?1 AND owner_user_id = ?2",
                params![page_id, crate::owner::resolved_owner(owner)],
                |r| r.get(0),
            )
            .optional()?;
        let Some(space) = space else {
            return Ok(None);
        };
        let hashes = delete_page_rows(&tx, page_id)?;
        tx.commit()?;
        Ok(Some((space, hashes)))
    }

    /// How many versions (any page) still name `manifest_hash`: a manifest file is deleted only
    /// when none do.
    pub fn page_manifest_in_use(&self, manifest_hash: &str) -> Result<bool, OrchestratorError> {
        let conn = self.pages_conn()?;
        let n: i64 = conn.query_row(
            "SELECT COUNT(*) FROM page_versions WHERE manifest_hash = ?1",
            params![manifest_hash],
            |r| r.get(0),
        )?;
        Ok(n > 0)
    }

    /// Whether a version of a page other than `page_id` names `manifest_hash` too.
    pub(crate) fn manifest_of_another_page(
        &self,
        manifest_hash: &str,
        page_id: &str,
    ) -> Result<bool, OrchestratorError> {
        Ok(self.pages_conn()?.query_row(
            "SELECT EXISTS (SELECT 1 FROM page_versions
                WHERE manifest_hash = ?1 AND page_id <> ?2)",
            params![manifest_hash, page_id],
            |r| r.get(0),
        )?)
    }

    /// The versions one run published, oldest first, with their page ids (the receipt's page
    /// lines).
    /// Whether the version is the first one of an app that the run published: no version of an app
    /// page with this run was stored before it (full-apps FA-R206).
    pub(crate) fn is_first_app_of_run(
        &self,
        run_id: &str,
        page_id: &str,
        version: i64,
    ) -> Result<bool, OrchestratorError> {
        let earlier: bool = self.pages_conn()?.query_row(
            "SELECT EXISTS(SELECT 1 FROM page_versions v JOIN pages p ON p.page_id = v.page_id \
             WHERE v.run_id = ?1 AND p.kind = 'app' AND v.rowid < \
             (SELECT rowid FROM page_versions WHERE page_id = ?2 AND version = ?3))",
            params![run_id, page_id, version],
            |row| row.get(0),
        )?;
        Ok(!earlier)
    }

    pub fn page_versions_for_run(
        &self,
        run_id: &str,
    ) -> Result<Vec<VersionRow>, OrchestratorError> {
        let conn = self.pages_conn()?;
        let mut stmt = conn.prepare(&format!(
            "SELECT {VERSION_COLUMNS} FROM page_versions WHERE run_id = ?1
             ORDER BY created_at, rowid"
        ))?;
        let rows = stmt
            .query_map(params![run_id], version_from_row)?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(rows)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn new_version<'a>(space: &'a str, path: &'a str, hash: &'a str) -> NewVersion<'a> {
        NewVersion {
            owner_user_id: "local",
            space_id: space,
            path,
            kind: "document",
            title: "Report",
            size: None,
            refresh_note: None,
            agent_urn: "urn:vam:agent:x",
            agent_version: "1.0.0",
            thread_id: "th_1",
            manifest_hash: hash,
            source_manifest: Some("src1"),
            run_id: "run-1",
            call_id: "call-1",
            bytes_total: 10,
            asset_count: 1,
            clean_report: "[]",
            published_by: None,
            made_from: None,
        }
    }

    #[test]
    fn pages_tables_exist_with_the_design_columns() {
        let store = SqliteWorkflowStore::in_memory().unwrap();
        let conn = store.pages_conn().unwrap();
        let cols = |table: &str| -> Vec<String> {
            let mut stmt = conn
                .prepare(&format!("SELECT name FROM pragma_table_info('{table}')"))
                .unwrap();
            stmt.query_map([], |r| r.get::<_, String>(0))
                .unwrap()
                .map(|c| c.unwrap())
                .collect()
        };
        for want in [
            "page_id",
            "owner_user_id",
            "space_id",
            "path",
            "kind",
            "title",
            "size",
            "refresh_note",
            "agent_urn",
            "agent_version",
            "origin_thread_id",
            "refresh_thread_id",
            "current_version",
            "created_at",
            "updated_at",
        ] {
            assert!(cols("pages").contains(&want.to_string()), "pages.{want}");
        }
        for want in [
            "page_id",
            "version",
            "manifest_hash",
            "source_manifest",
            "run_id",
            "call_id",
            "bytes_total",
            "asset_count",
            "clean_report",
            "created_at",
        ] {
            assert!(
                cols("page_versions").contains(&want.to_string()),
                "page_versions.{want}"
            );
        }
        // The kind and size checks hold in the table itself.
        assert!(conn
            .execute(
                "INSERT INTO pages (page_id, owner_user_id, space_id, path, kind, title,
                    current_version, created_at, updated_at)
                 VALUES ('pg_x', 'local', 'sp', 'a', 'nope', 't', 1, 1, 1)",
                [],
            )
            .is_err());
    }

    #[test]
    fn first_publish_mints_an_id_and_the_same_path_adds_versions() {
        let store = SqliteWorkflowStore::in_memory().unwrap();
        let first = store
            .publish_page_version(&new_version("sp_a", "report.html", "h1"))
            .unwrap();
        assert!(first.page_id.starts_with("pg_"));
        assert_eq!(first.page_id.len(), 3 + 26);
        assert_eq!(first.version, 1);
        let second = store
            .publish_page_version(&new_version("sp_a", "report.html", "h2"))
            .unwrap();
        assert_eq!(second.page_id, first.page_id);
        assert_eq!(second.version, 2);
        let other = store
            .publish_page_version(&new_version("sp_a", "other.html", "h3"))
            .unwrap();
        assert_ne!(other.page_id, first.page_id);
        assert_eq!(other.version, 1);
        let page = store.get_page("local", &first.page_id).unwrap().unwrap();
        assert_eq!(page.current_version, 2);
        assert_eq!(page.space_id, "sp_a");
        assert_eq!(page.agent_urn, "urn:vam:agent:x");
        let versions = store.list_page_versions(&first.page_id).unwrap();
        assert_eq!(
            versions.iter().map(|v| v.version).collect::<Vec<_>>(),
            vec![2, 1]
        );
    }

    #[test]
    fn a_version_number_is_never_reused() {
        let store = SqliteWorkflowStore::in_memory().unwrap();
        let first = store
            .publish_page_version(&new_version("sp_a", "r.html", "h1"))
            .unwrap();
        store
            .publish_page_version(&new_version("sp_a", "r.html", "h2"))
            .unwrap();
        // The newest row is dropped by hand (a prune would drop the oldest): the next number
        // still follows the highest one the table holds.
        store
            .pages_conn()
            .unwrap()
            .execute(
                "DELETE FROM page_versions WHERE page_id = ?1 AND version = 1",
                params![first.page_id],
            )
            .unwrap();
        let third = store
            .publish_page_version(&new_version("sp_a", "r.html", "h3"))
            .unwrap();
        assert_eq!(third.version, 3);
    }

    /// TA-R140, TA-R148: who published and from what; a version from before or from a restore
    /// has neither, and no run.
    #[test]
    fn a_version_may_be_without_publisher_base_and_run() {
        let store = SqliteWorkflowStore::in_memory().unwrap();
        let mut v = new_version("sp_a", "r.html", "h1");
        v.published_by = Some("bo");
        v.made_from = Some(4);
        let page = store.publish_page_version(&v).unwrap().page_id;
        let row = store.get_page_version(&page, 1).unwrap().unwrap();
        assert_eq!(
            (row.published_by.as_deref(), row.made_from),
            (Some("bo"), Some(4))
        );
        store
            .pages_conn()
            .unwrap()
            .execute(
                "UPDATE page_versions SET published_by = NULL, made_from = NULL, run_id = ''",
                [],
            )
            .unwrap();
        let row = store.get_page_version(&page, 1).unwrap().unwrap();
        assert_eq!(
            (row.published_by, row.made_from, row.run_id.as_str()),
            (None, None, "")
        );
    }

    #[test]
    fn a_version_row_holds_every_stored_field() {
        let store = SqliteWorkflowStore::in_memory().unwrap();
        let p = store
            .publish_page_version(&new_version("sp_a", "r.html", "hash-1"))
            .unwrap();
        let row = store.get_page_version(&p.page_id, 1).unwrap().unwrap();
        assert_eq!(row.manifest_hash, "hash-1");
        assert_eq!(row.source_manifest.as_deref(), Some("src1"));
        assert_eq!(row.run_id, "run-1");
        assert_eq!(row.call_id, "call-1");
        assert_eq!(row.bytes_total, 10);
        assert_eq!(row.asset_count, 1);
        assert_eq!(row.clean_report, "[]");
        assert!(row.created_at > 0);
    }

    #[test]
    fn a_foreign_owner_reads_none_and_the_list_is_filtered_and_ordered() {
        let store = SqliteWorkflowStore::in_memory().unwrap();
        let a = store
            .publish_page_version(&new_version("sp_a", "a.html", "h1"))
            .unwrap();
        let mut deck = new_version("sp_b", "b.html", "h2");
        deck.kind = "deck";
        let b = store.publish_page_version(&deck).unwrap();
        assert!(store
            .get_page("someone-else", &a.page_id)
            .unwrap()
            .is_none());
        assert!(store
            .list_pages("someone-else", &PageFilter::default(), 10)
            .unwrap()
            .is_empty());
        let all = store
            .list_pages("local", &PageFilter::default(), 10)
            .unwrap();
        assert_eq!(all.len(), 2);
        let only_decks = store
            .list_pages(
                "local",
                &PageFilter {
                    kind: Some("deck"),
                    ..Default::default()
                },
                10,
            )
            .unwrap();
        assert_eq!(only_decks.len(), 1);
        assert_eq!(only_decks[0].page_id, b.page_id);
        let in_space = store
            .list_pages(
                "local",
                &PageFilter {
                    space_id: Some("sp_a"),
                    ..Default::default()
                },
                10,
            )
            .unwrap();
        assert_eq!(in_space.len(), 1);
        assert_eq!(in_space[0].page_id, a.page_id);
    }

    #[test]
    fn delete_drops_versions_and_answers_the_manifests_it_held() {
        let store = SqliteWorkflowStore::in_memory().unwrap();
        let p = store
            .publish_page_version(&new_version("sp_a", "r.html", "h1"))
            .unwrap();
        store
            .publish_page_version(&new_version("sp_a", "r.html", "h2"))
            .unwrap();
        assert!(store
            .delete_page("someone-else", &p.page_id)
            .unwrap()
            .is_none());
        let (space, mut hashes) = store.delete_page("local", &p.page_id).unwrap().unwrap();
        hashes.sort();
        assert_eq!(space, "sp_a");
        assert_eq!(hashes, vec!["h1", "h2"]);
        assert!(store.get_page("local", &p.page_id).unwrap().is_none());
        assert!(store.list_page_versions(&p.page_id).unwrap().is_empty());
        assert!(store.delete_page("local", &p.page_id).unwrap().is_none());
    }
    fn columns(conn: &Connection, table: &str) -> Vec<(String, String, i64, Option<String>)> {
        let mut stmt = conn
            .prepare(&format!(
                "SELECT name, type, \"notnull\", dflt_value FROM pragma_table_info('{table}')"
            ))
            .unwrap();
        stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))
            .unwrap()
            .map(|c| c.unwrap())
            .collect()
    }

    #[test]
    fn page_app_calls_migration_is_the_shared_call_table_and_runs_twice() {
        let store = SqliteWorkflowStore::in_memory().unwrap();
        let conn = store.pages_conn().unwrap();
        initialize_schema(&conn).unwrap();
        let cols = columns(&conn, "page_app_calls");
        let get = |n: &str| {
            cols.iter()
                .find(|c| c.0 == n)
                .unwrap_or_else(|| panic!("{n}"))
        };
        for want in [
            "call_id",
            "kind",
            "page_id",
            "version",
            "space_id",
            "session_id",
            "user_id",
            "action",
            "idempotency_key",
            "input_sha256",
            "input_bytes",
            "status",
            "error_code",
            "exit_code",
            "response_json",
            "stderr_tail",
            "cold_start",
            "created_at",
            "finished_at",
        ] {
            get(want);
        }
        // Nullable for kinds other than app_call; `kind` defaults to the one this lane writes.
        for nullable in [
            "page_id",
            "version",
            "session_id",
            "idempotency_key",
            "confirm_id",
            "expires_at",
            "tool",
            "connection_id",
            "broker_id",
            "args_sha256",
            "reason",
            "bytes",
            "pin_id",
            "refresh_trigger",
        ] {
            assert_eq!(get(nullable).2, 0, "{nullable} must be nullable");
        }
        assert_eq!(get("kind").3.as_deref(), Some("'app_call'"));
        // SR-R31: a stored-call refresh row is keyed by pin, with page, session and version null.
        conn.execute(
            "INSERT INTO page_app_calls (call_id, kind, pin_id, space_id, user_id, status, tool,
                connection_id, args_sha256, refresh_trigger, reason, bytes, created_at)
             VALUES ('sr1', 'stored_refresh', 'pn_1', '', 'u', 'refreshed', 'list_issues', 'linear',
                'abc', 'click', NULL, 12, 1)",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO page_app_calls (call_id, kind, pin_id, space_id, user_id, status, created_at)
             VALUES ('sr2', 'stored_refresh', 'pn_1', '', 'u', 'kept', 2)",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO page_app_calls (call_id, kind, space_id, user_id, status, created_at)
             VALUES ('c1', 'other', 'sp', 'u', 'ok', 1)",
            [],
        )
        .unwrap();
        // One key per page and user.
        let insert = |id: &str| {
            conn.execute(
                "INSERT INTO page_app_calls (call_id, page_id, space_id, user_id, idempotency_key,
                    status, created_at) VALUES (?1, 'pg', 'sp', 'u', 'k', 'ok', 1)",
                [id],
            )
        };
        insert("c2").unwrap();
        assert!(insert("c3").is_err());
    }

    #[test]
    fn sessions_origin_migration_defaults_to_run_and_runs_twice() {
        let store = SqliteWorkflowStore::in_memory().unwrap();
        let conn = store.pages_conn().unwrap();
        crate::session::initialize_session_schema(&conn).unwrap();
        let origin = columns(&conn, "sessions")
            .into_iter()
            .find(|c| c.0 == "origin")
            .unwrap();
        assert_eq!(origin.2, 1);
        assert_eq!(origin.3.as_deref(), Some("'run'"));
        let insert = |id: &str, origin: Option<&str>| {
            conn.execute(
                "INSERT INTO sessions (session_id, desired_state, observed_state, vm_id,
                    workspace_id, storage_profile_id, created_at, updated_at, origin)
                 VALUES (?1, 'RUNNING', 'RUNNING', ?1, 'w', 'p', 0, 0, COALESCE(?2, 'run'))",
                params![id, origin],
            )
        };
        insert("s1", None).unwrap();
        insert("s2", Some("app")).unwrap();
        assert!(insert("s3", Some("other")).is_err());
        let got: String = conn
            .query_row(
                "SELECT origin FROM sessions WHERE session_id = 's1'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(got, "run");
    }

    #[test]
    fn pages_template_scope_migration_is_null_or_org_and_upgrades_an_old_table() {
        let conn = Connection::open_in_memory().unwrap();
        // A database made before this lane: the `pages` table without the column.
        conn.execute_batch(
            "CREATE TABLE pages (
                page_id TEXT PRIMARY KEY NOT NULL, owner_user_id TEXT NOT NULL,
                space_id TEXT NOT NULL, path TEXT NOT NULL, kind TEXT NOT NULL, title TEXT NOT NULL,
                size TEXT, refresh_note TEXT, agent_urn TEXT NOT NULL DEFAULT '',
                agent_version TEXT NOT NULL DEFAULT '', origin_thread_id TEXT NOT NULL DEFAULT '',
                refresh_thread_id TEXT, current_version INTEGER NOT NULL,
                created_at INTEGER NOT NULL, updated_at INTEGER NOT NULL,
                seq INTEGER NOT NULL DEFAULT 0, UNIQUE (space_id, path));",
        )
        .unwrap();
        initialize_schema(&conn).unwrap();
        initialize_schema(&conn).unwrap();
        let col = columns(&conn, "pages")
            .into_iter()
            .find(|c| c.0 == "template_scope")
            .unwrap();
        assert_eq!(col.2, 0);
        let insert = |id: &str, scope: Option<&str>| {
            conn.execute(
                "INSERT INTO pages (page_id, owner_user_id, space_id, path, kind, title,
                    current_version, created_at, updated_at, template_scope)
                 VALUES (?1, 'u', 's', ?1, 'app', 't', 1, 0, 0, ?2)",
                params![id, scope],
            )
        };
        insert("a", None).unwrap();
        insert("b", Some("org")).unwrap();
        assert!(insert("c", Some("public")).is_err());
    }

    /// SL-R1: the share tables and the audience columns exist; an older `pages` table gains the
    /// columns and a second start leaves it alone.
    #[test]
    fn vam_orchestrator_share_tables() {
        let store = SqliteWorkflowStore::in_memory().unwrap();
        let conn = store.pages_conn().unwrap();
        let cols = |table: &str| -> Vec<String> {
            let mut stmt = conn
                .prepare(&format!("SELECT name FROM pragma_table_info('{table}')"))
                .unwrap();
            stmt.query_map([], |r| r.get::<_, String>(0))
                .unwrap()
                .map(|c| c.unwrap())
                .collect()
        };
        for want in ["audience", "audience_updated_at", "org_level"] {
            assert!(cols("pages").contains(&want.to_string()), "pages.{want}");
        }
        assert_eq!(
            cols("page_audience_users"),
            vec!["page_id", "user_id", "added_at", "level", "approver"]
        );
        assert_eq!(
            cols("page_reads"),
            vec![
                "page_id",
                "reader_user_id",
                "day",
                "version",
                "count",
                "first_at",
                "last_at"
            ]
        );
        // The default is `owner` and the CHECK holds in the table itself.
        conn.execute(
            "INSERT INTO pages (page_id, owner_user_id, space_id, path, kind, title,
                current_version, created_at, updated_at)
             VALUES ('pg_a', 'local', 'sp', 'a', 'document', 't', 1, 1, 1)",
            [],
        )
        .unwrap();
        let audience: String = conn
            .query_row(
                "SELECT audience FROM pages WHERE page_id = 'pg_a'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(audience, "owner");
        assert!(conn
            .execute("UPDATE pages SET audience = 'everyone'", [])
            .is_err());
        // A `pages` table from before this phase gets the columns, and a repeat start is quiet.
        let old = Connection::open_in_memory().unwrap();
        old.execute_batch(
            "CREATE TABLE pages (
                page_id TEXT PRIMARY KEY NOT NULL, owner_user_id TEXT NOT NULL,
                space_id TEXT NOT NULL, path TEXT NOT NULL, kind TEXT NOT NULL,
                title TEXT NOT NULL, size TEXT, refresh_note TEXT,
                agent_urn TEXT NOT NULL DEFAULT '', agent_version TEXT NOT NULL DEFAULT '',
                origin_thread_id TEXT NOT NULL DEFAULT '', refresh_thread_id TEXT,
                current_version INTEGER NOT NULL, created_at INTEGER NOT NULL,
                updated_at INTEGER NOT NULL, seq INTEGER NOT NULL DEFAULT 0);
             INSERT INTO pages (page_id, owner_user_id, space_id, path, kind, title,
                current_version, created_at, updated_at)
             VALUES ('pg_old', 'local', 'sp', 'a', 'document', 't', 1, 1, 1);",
        )
        .unwrap();
        initialize_schema(&old).unwrap();
        initialize_schema(&old).unwrap();
        let audience: String = old
            .query_row(
                "SELECT audience FROM pages WHERE page_id = 'pg_old'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(audience, "owner");
    }

    /// SL-R16 (delete half): a deleted page takes its audience rows and its read log with it,
    /// and leaves another page's rows alone.
    #[test]
    fn vam_orchestrator_page_delete_removes_audience_and_reads() {
        let store = SqliteWorkflowStore::in_memory().unwrap();
        let a = store
            .publish_page_version(&new_version("sp_a", "a.html", "h1"))
            .unwrap();
        let b = store
            .publish_page_version(&new_version("sp_a", "b.html", "h2"))
            .unwrap();
        {
            let conn = store.pages_conn().unwrap();
            for id in [&a.page_id, &b.page_id] {
                conn.execute(
                    "INSERT INTO page_audience_users (page_id, user_id, added_at)
                     VALUES (?1, 'u1', 1)",
                    params![id],
                )
                .unwrap();
                conn.execute(
                    "INSERT INTO page_reads (page_id, reader_user_id, day, version, count,
                        first_at, last_at)
                     VALUES (?1, 'u1', '2026-12-08', 1, 1, 1, 1)",
                    params![id],
                )
                .unwrap();
            }
        }
        store.delete_page("local", &a.page_id).unwrap().unwrap();
        let conn = store.pages_conn().unwrap();
        let count = |table: &str, id: &str| -> i64 {
            conn.query_row(
                &format!("SELECT COUNT(*) FROM {table} WHERE page_id = ?1"),
                params![id],
                |r| r.get(0),
            )
            .unwrap()
        };
        assert_eq!(count("page_audience_users", &a.page_id), 0);
        assert_eq!(count("page_reads", &a.page_id), 0);
        assert_eq!(count("page_audience_users", &b.page_id), 1);
        assert_eq!(count("page_reads", &b.page_id), 1);
    }

    #[test]
    fn pages_snapshot_columns_are_nullable_and_upgrade_an_old_table() {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(
            "CREATE TABLE pages (
                page_id TEXT PRIMARY KEY NOT NULL, owner_user_id TEXT NOT NULL,
                space_id TEXT NOT NULL, path TEXT NOT NULL, kind TEXT NOT NULL, title TEXT NOT NULL,
                size TEXT, refresh_note TEXT, agent_urn TEXT NOT NULL DEFAULT '',
                agent_version TEXT NOT NULL DEFAULT '', origin_thread_id TEXT NOT NULL DEFAULT '',
                refresh_thread_id TEXT, current_version INTEGER NOT NULL,
                created_at INTEGER NOT NULL, updated_at INTEGER NOT NULL,
                seq INTEGER NOT NULL DEFAULT 0, UNIQUE (space_id, path));
             INSERT INTO pages (page_id, owner_user_id, space_id, path, kind, title,
                current_version, created_at, updated_at)
             VALUES ('old', 'u', 's', 'p', 'app', 't', 1, 0, 0);",
        )
        .unwrap();
        initialize_schema(&conn).unwrap();
        initialize_schema(&conn).unwrap();
        let cols = columns(&conn, "pages");
        let find = |n: &str| cols.iter().find(|c| c.0 == n).unwrap().clone();
        let (m, a) = (find("snapshot_manifest"), find("snapshot_at"));
        assert_eq!((m.1.as_str(), m.2), ("TEXT", 0));
        assert_eq!((a.1.as_str(), a.2), ("INTEGER", 0));
        let (sm, sa): (Option<String>, Option<i64>) = conn
            .query_row(
                "SELECT snapshot_manifest, snapshot_at FROM pages WHERE page_id = 'old'",
                [],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap();
        assert_eq!((sm, sa), (None, None));
    }

    #[test]
    fn past_twenty_versions_the_oldest_row_goes_and_its_number_is_not_reused() {
        let store = SqliteWorkflowStore::in_memory().unwrap();
        let hashes: Vec<String> = (1..=23).map(|n| format!("h{n}")).collect();
        let mut last = None;
        for (i, h) in hashes.iter().enumerate() {
            let p = store
                .publish_page_version(&new_version("sp_a", "r.html", h))
                .unwrap();
            // The first twenty keep everything; each one after prunes exactly the oldest.
            if i < 20 {
                assert!(p.pruned.is_empty(), "version {}", p.version);
            } else {
                assert_eq!(p.pruned, vec![format!("h{}", i + 1 - 20)]);
            }
            last = Some(p);
        }
        let last = last.unwrap();
        assert_eq!(last.version, 23);
        let kept: Vec<i64> = store
            .list_page_versions(&last.page_id)
            .unwrap()
            .iter()
            .map(|v| v.version)
            .collect();
        assert_eq!(kept.len(), 20);
        assert_eq!((kept[0], kept[19]), (23, 4));
        assert!(store.get_page_version(&last.page_id, 3).unwrap().is_none());
        // The page still points at the newest, and the next number is 24.
        assert_eq!(
            store
                .get_page("local", &last.page_id)
                .unwrap()
                .unwrap()
                .current_version,
            23
        );
        let next = store
            .publish_page_version(&new_version("sp_a", "r.html", "h24"))
            .unwrap();
        assert_eq!(next.version, 24);
    }

    #[test]
    fn a_space_counts_its_pages_and_a_republish_is_not_a_new_page() {
        let store = SqliteWorkflowStore::in_memory().unwrap();
        for n in 0..3 {
            store
                .publish_page_version(&new_version("sp_a", &format!("p{n}.html"), "h"))
                .unwrap();
        }
        store
            .publish_page_version(&new_version("sp_b", "p0.html", "h"))
            .unwrap();
        assert_eq!(store.count_pages_in_space("sp_a").unwrap(), 3);
        assert!(store.page_exists("sp_a", "p1.html").unwrap());
        assert!(!store.page_exists("sp_a", "p9.html").unwrap());
        assert!(!store.page_exists("sp_c", "p1.html").unwrap());
    }

    /// Review finding: a publish into an existing `(space_id, path)` does not compare owners.
    /// That is safe only while one Space has exactly one owner and every run in it belongs to
    /// that owner. The `spaces` row has one `owner_user_id` and a Space is read only through
    /// it, so two owners cannot share a `space_id` (this test is the record of that).
    #[test]
    fn two_owners_never_share_a_space_id() {
        let store = SqliteWorkflowStore::in_memory().unwrap();
        let a = store
            .create_space("owner-a", Some("urn:vam:agent:x"), "one", "api", None)
            .unwrap();
        let b = store
            .create_space("owner-b", Some("urn:vam:agent:x"), "two", "api", None)
            .unwrap();
        assert_ne!(a.space_id, b.space_id);
        assert!(store.get_space("owner-b", &a.space_id).is_err());
        assert!(store.get_space("owner-a", &b.space_id).is_err());
        // `space_id` is the primary key: a second row with the same id cannot exist.
        let conn = store.pages_conn().unwrap();
        let clash = conn.execute(
            "INSERT INTO spaces (space_id, owner_user_id, agent_urn, label, is_default, \
             created_via, created_at, last_active_at) \
             VALUES (?1, 'owner-b', 'urn:vam:agent:x', 'x', 0, 'api', 0, 0)",
            params![a.space_id],
        );
        assert!(clash.is_err());
    }

    #[test]
    fn an_app_space_names_the_app_owner() {
        let store = SqliteWorkflowStore::in_memory().unwrap();
        let app = store
            .create_shared_app_once("owner-a", "k1", "App", "urn:vam:agent:x", "1.0.0")
            .unwrap();
        let (space, _) = store
            .get_or_create_app_space("owner-a", &app.app_id, "ref-1", "s", true)
            .unwrap();
        assert_eq!(
            store
                .app_owner_of_space(&space.space_id)
                .unwrap()
                .as_deref(),
            Some("owner-a")
        );
        // An unknown or App-less Space has none.
        assert_eq!(store.app_owner_of_space("sp_none").unwrap(), None);
    }
    #[test]
    fn app_erase_removes_the_spaces_pages_and_versions_only() {
        let store = SqliteWorkflowStore::in_memory().unwrap();
        let gone = store
            .publish_page_version(&new_version("sp_a", "r.html", "h1"))
            .unwrap();
        store
            .publish_page_version(&new_version("sp_a", "r.html", "h2"))
            .unwrap();
        store
            .publish_page_version(&new_version("sp_a", "s.html", "h3"))
            .unwrap();
        let kept = store
            .publish_page_version(&new_version("sp_b", "r.html", "h4"))
            .unwrap();
        {
            let conn = store.pages_conn().unwrap();
            crate::app_retention::erase_space_rows(&conn, "sp_a").unwrap();
        }
        assert_eq!(store.count_pages_in_space("sp_a").unwrap(), 0);
        assert!(store.get_page("local", &gone.page_id).unwrap().is_none());
        assert!(store.list_page_versions(&gone.page_id).unwrap().is_empty());
        assert!(!store.page_manifest_in_use("h1").unwrap());
        assert!(!store.page_manifest_in_use("h3").unwrap());
        // Another Space keeps its page and version.
        assert!(store.get_page("local", &kept.page_id).unwrap().is_some());
        assert!(store.page_manifest_in_use("h4").unwrap());
    }
}
