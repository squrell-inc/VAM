//! The `pins` table (design `pages-artifacts-dashboard.md` section 3, DB-R1).
//!
//! A pin puts a page card, a skill tool card or the Inbox on a person's dashboard. vamd writes
//! every row. A tool card pin stores no IR and no data: the list route reads them from the run's
//! stored `outbox.card` event (DB-R10). Only the tool call arguments are copied, from the host's
//! thread log (DB-R6). Pins are read with their user: another user's pin reads as a missing one.

use rusqlite::{params, Connection, OptionalExtension, Row};
use serde_json::Value;
use vam_spec::widget_size::{WidgetSize, MAX_COLS, MAX_ROWS};

use crate::error::OrchestratorError;
use crate::pages::{page_from_row, PAGE_COLUMNS};
use crate::workflow::SqliteWorkflowStore;

pub const PIN_PREFIX: &str = "pn_";
/// The dashboard everybody has (AH-R401). It has no row in `dashboards`.
pub const MAIN_DASHBOARD: &str = "main";
pub const KINDS: &[&str] = &["page", "tool_card", "inbox"];
/// Size of a pin whose page has none, of a tool card pin and of the Inbox tile (design question 4).
pub const DEFAULT_SIZE: WidgetSize = WidgetSize::MEDIUM;
pub const INBOX_SIZE: WidgetSize = WidgetSize::SMALL;

pub(crate) fn initialize_schema(connection: &Connection) -> Result<(), OrchestratorError> {
    connection.execute_batch(
        "
        CREATE TABLE IF NOT EXISTS pins (
            pin_id TEXT PRIMARY KEY NOT NULL,
            user_id TEXT NOT NULL,
            kind TEXT NOT NULL CHECK (kind IN ('page', 'tool_card', 'inbox')),
            page_id TEXT,
            run_id TEXT,
            call_id TEXT,
            tool TEXT,
            skill TEXT,
            args_json TEXT,
            space_id TEXT,
            size TEXT NOT NULL CHECK (size IN ('s', 'm', 'l')),
            position INTEGER NOT NULL,
            refresh_state TEXT NOT NULL DEFAULT 'idle'
                CHECK (refresh_state IN ('idle', 'running', 'failed')),
            refresh_run_id TEXT,
            refresh_error TEXT,
            pinned_at INTEGER NOT NULL,
            refreshed_at INTEGER,
            UNIQUE (user_id, page_id)
        );
        CREATE UNIQUE INDEX IF NOT EXISTS idx_pins_one_inbox
            ON pins(user_id) WHERE kind = 'inbox';
        CREATE INDEX IF NOT EXISTS idx_pins_user_position ON pins(user_id, position);
        CREATE INDEX IF NOT EXISTS idx_pins_page ON pins(page_id);
        CREATE INDEX IF NOT EXISTS idx_pins_space ON pins(space_id);
        ",
    )?;
    add_size_columns(connection, "pins")?;
    add_places(connection)
}

/// `dashboard_id` (empty: on no dashboard), `sidebar_position` (empty: not in the sidebar) and the
/// `dashboards` table (AH-R400). Apps pinned before are in both places, in the order they had.
fn add_places(connection: &Connection) -> Result<(), OrchestratorError> {
    let tx = connection.unchecked_transaction()?;
    crate::dashboards::initialize_schema(&tx)?;
    let known: bool = tx.query_row(
        "SELECT EXISTS (SELECT 1 FROM pragma_table_info('pins') WHERE name = 'sidebar_position')",
        [],
        |r| r.get(0),
    )?;
    if !known {
        tx.execute_batch(
            "ALTER TABLE pins ADD COLUMN dashboard_id TEXT DEFAULT 'main';
             ALTER TABLE pins ADD COLUMN sidebar_position INTEGER;
             UPDATE pins SET sidebar_position = position
              WHERE page_id IN (SELECT page_id FROM pages WHERE kind = 'app');",
        )?;
    }
    tx.commit()?;
    Ok(())
}

/// `cols` and `rows` beside `size` (AH-R300). Empty means the old size that `size` names.
pub(crate) fn add_size_columns(
    connection: &Connection,
    table: &str,
) -> Result<(), OrchestratorError> {
    for (column, max) in [("cols", MAX_COLS), ("rows", MAX_ROWS)] {
        let check = format!("INTEGER CHECK ({column} IS NULL OR {column} BETWEEN 1 AND {max})");
        crate::spaces::add_column_if_missing(connection, table, column, &check)?;
    }
    Ok(())
}

/// Drops the tool card pins that refresh in a Space (DB-R16). Those of its pages go with them. Runs
/// inside the caller's transaction, before the page rows go.
pub(crate) fn delete_tool_cards_of_space(
    conn: &Connection,
    space_id: &str,
) -> Result<(), OrchestratorError> {
    crate::pin_stored_calls::delete_tool_cards_of_space(conn, space_id)?;
    conn.execute(
        "DELETE FROM pins WHERE kind = 'tool_card' AND space_id = ?1",
        params![space_id],
    )?;
    Ok(())
}

/// Drops every pin of one page (DB-R15), inside the page delete's transaction.
pub(crate) fn delete_rows_of_page(
    conn: &Connection,
    page_id: &str,
) -> Result<(), OrchestratorError> {
    crate::pin_stored_calls::delete_rows_of_page(conn, page_id)?;
    conn.execute("DELETE FROM pins WHERE page_id = ?1", params![page_id])?;
    Ok(())
}

fn now_secs() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

/// One `pins` row.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PinRow {
    pub pin_id: String,
    pub user_id: String,
    pub kind: String,
    pub page_id: Option<String>,
    pub run_id: Option<String>,
    pub call_id: Option<String>,
    pub tool: Option<String>,
    pub skill: Option<String>,
    pub args_json: Option<String>,
    pub space_id: Option<String>,
    pub size: WidgetSize,
    pub position: i64,
    pub refresh_state: String,
    pub refresh_run_id: Option<String>,
    pub refresh_error: Option<String>,
    pub pinned_at: i64,
    pub refreshed_at: Option<i64>,
    /// `main`, one of the person's dashboards, or `None` for an app that is only in the sidebar.
    pub dashboard_id: Option<String>,
    /// `None` when the pin is not in the sidebar.
    pub sidebar_position: Option<i64>,
}

/// The two places are corrected here, with no write (AH-R401): a dashboard that is gone counts as
/// `main`, and only an app is in the sidebar or on no dashboard.
const PIN_COLUMNS: &str = "pin_id, user_id, kind, page_id, run_id, call_id, tool, skill, \
     args_json, space_id, size, position, refresh_state, refresh_run_id, refresh_error, \
     pinned_at, refreshed_at, cols, rows, \
     CASE WHEN dashboard_id IS NULL AND sidebar_position IS NOT NULL AND EXISTS \
            (SELECT 1 FROM pages g WHERE g.page_id = pins.page_id AND g.kind = 'app') THEN NULL \
          ELSE COALESCE((SELECT d.dashboard_id FROM dashboards d \
            WHERE d.dashboard_id = pins.dashboard_id AND d.user_id = pins.user_id), 'main') END, \
     CASE WHEN EXISTS (SELECT 1 FROM pages g WHERE g.page_id = pins.page_id AND g.kind = 'app') \
          THEN sidebar_position END";

fn pin_from_row(r: &Row<'_>) -> rusqlite::Result<PinRow> {
    Ok(PinRow {
        pin_id: r.get(0)?,
        user_id: r.get(1)?,
        kind: r.get(2)?,
        page_id: r.get(3)?,
        run_id: r.get(4)?,
        call_id: r.get(5)?,
        tool: r.get(6)?,
        skill: r.get(7)?,
        args_json: r.get(8)?,
        space_id: r.get(9)?,
        // The CHECK on `size` leaves no other name.
        size: WidgetSize::stored(&r.get::<_, String>(10)?, r.get(17)?, r.get(18)?)
            .unwrap_or(DEFAULT_SIZE),
        position: r.get(11)?,
        refresh_state: r.get(12)?,
        refresh_run_id: r.get(13)?,
        refresh_error: r.get(14)?,
        pinned_at: r.get(15)?,
        refreshed_at: r.get(16)?,
        dashboard_id: r.get(19)?,
        sidebar_position: r.get(20)?,
    })
}

/// Where a pin should be. What is `None` was not named: a pin that exists keeps it, and a new pin
/// gets it as [`insert_in`] says.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Place {
    /// `Some(None)` takes the pin off its dashboard.
    pub dashboard: Option<Option<String>>,
    pub sidebar: Option<bool>,
    /// The number to stand at. The pins at or after it move one on; past the end is the end.
    pub position: Option<i64>,
    pub sidebar_position: Option<i64>,
}

/// A page's pin before and after [`SqliteWorkflowStore::place_page`]; `None` is not pinned.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Placed {
    pub before: Option<PinRow>,
    pub after: Option<PinRow>,
}

/// What a new pin needs; vamd fills the id, positions and times.
#[derive(Debug, Clone, Default)]
pub struct NewPin<'a> {
    pub user_id: &'a str,
    pub kind: &'a str,
    pub size: WidgetSize,
    pub page_id: Option<&'a str>,
    pub run_id: Option<&'a str>,
    pub call_id: Option<&'a str>,
    pub tool: Option<&'a str>,
    pub skill: Option<&'a str>,
    pub args_json: Option<&'a str>,
    pub space_id: Option<&'a str>,
    pub place: Place,
}

/// A stored `outbox.card` event of a tool call: what a tool card pin shows (DB-R10).
#[derive(Debug, Clone, PartialEq)]
pub struct ToolCardEvent {
    pub tool: String,
    pub skill: String,
    pub jig: String,
    pub ir: Value,
    pub data: Value,
    /// `vam.data` for the built-in data card (SR-R47), empty for a skill card.
    pub template: String,
    /// The data card's drawn page; `Null` for a skill card.
    pub page: Value,
    /// Unix seconds, from the event's `time`.
    pub created_at: i64,
}

/// Reads a card event envelope (`{time, data: {jig, ir, data, tool, callId, skill, source}}`).
fn tool_card_from_event(raw: &str) -> Option<ToolCardEvent> {
    let event: Value = serde_json::from_str(raw).ok()?;
    let data = event.get("data")?;
    let text = |k: &str| {
        data.get(k)
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string()
    };
    let created_at = event
        .get("time")
        .and_then(Value::as_str)
        .and_then(|t| chrono::DateTime::parse_from_rfc3339(t).ok())
        .map(|t| t.timestamp())
        .unwrap_or(0);
    Some(ToolCardEvent {
        tool: text("tool"),
        skill: text("skill"),
        jig: text("jig"),
        ir: data.get("ir").cloned().unwrap_or(Value::Null),
        data: data.get("data").cloned().unwrap_or(Value::Null),
        template: text("template"),
        page: data.get("page").cloned().unwrap_or(Value::Null),
        created_at,
    })
}

fn already_pinned() -> OrchestratorError {
    OrchestratorError::Conflict("already_pinned: this is already on the dashboard".into())
}

fn no_place() -> OrchestratorError {
    OrchestratorError::InvalidContract(
        "a pin needs a place: a dashboardId, or sidebar for an app. DELETE unpins".into(),
    )
}

fn no_page() -> OrchestratorError {
    OrchestratorError::NotFound("page not found".into())
}

fn pins_in(conn: &Connection, user: &str) -> Result<Vec<PinRow>, OrchestratorError> {
    let mut stmt = conn.prepare(&format!(
        "SELECT {PIN_COLUMNS} FROM pins WHERE user_id = ?1 ORDER BY position, rowid"
    ))?;
    let rows = stmt
        .query_map(params![user], pin_from_row)?
        .collect::<Result<Vec<_>, _>>()?;
    Ok(rows)
}

/// The user's pin whose `column` (`pin_id` or `page_id`) is `id`.
pub(crate) fn pin_where(
    conn: &Connection,
    column: &str,
    user: &str,
    id: &str,
) -> Result<Option<PinRow>, OrchestratorError> {
    Ok(conn
        .query_row(
            &format!("SELECT {PIN_COLUMNS} FROM pins WHERE {column} = ?1 AND user_id = ?2"),
            params![id, user],
            pin_from_row,
        )
        .optional()?)
}

/// The number for a pin that comes to `column` (`position` or `sidebar_position`): `at`, with the
/// pins at or after it moved one on, or the end.
fn make_room(
    tx: &Connection,
    user: &str,
    column: &str,
    at: Option<i64>,
) -> Result<i64, OrchestratorError> {
    let end: i64 = tx.query_row(
        &format!("SELECT COALESCE(MAX({column}) + 1, 0) FROM pins WHERE user_id = ?1"),
        params![user],
        |r| r.get(0),
    )?;
    let Some(at) = at.filter(|at| *at < end) else {
        return Ok(end);
    };
    tx.execute(
        &format!("UPDATE pins SET {column} = {column} + 1 WHERE user_id = ?1 AND {column} >= ?2"),
        params![user, at],
    )?;
    Ok(at)
}

/// Refuses a place the pin can't have: a dashboard that isn't the user's (404), or the sidebar for
/// anything but an app (400).
fn check_place(
    tx: &Connection,
    user: &str,
    page_id: Option<&str>,
    place: &Place,
) -> Result<(), OrchestratorError> {
    if place.sidebar == Some(true) && !is_app(tx, page_id)? {
        return Err(OrchestratorError::InvalidContract(
            "only an app can be in the sidebar".into(),
        ));
    }
    match &place.dashboard {
        Some(Some(id)) if id != MAIN_DASHBOARD && !crate::dashboards::owns(tx, user, id)? => {
            Err(crate::dashboards::missing())
        }
        _ => Ok(()),
    }
}

fn is_app(tx: &Connection, page_id: Option<&str>) -> Result<bool, OrchestratorError> {
    Ok(tx.query_row(
        "SELECT EXISTS (SELECT 1 FROM pages WHERE page_id = ?1 AND kind = 'app')",
        params![page_id],
        |r| r.get(0),
    )?)
}

/// Adds a pin. With no place named it is on `main`, and an app also in the sidebar, as before there
/// were places; with one named it is only there. `None`, and no row, when that is no place at all.
fn insert_in(tx: &Connection, p: &NewPin<'_>) -> Result<Option<PinRow>, OrchestratorError> {
    let user = crate::owner::resolved_owner(p.user_id);
    check_place(tx, user, p.page_id, &p.place)?;
    let (dashboard, sidebar) = match (&p.place.dashboard, p.place.sidebar) {
        (None, None) => (Some(MAIN_DASHBOARD), is_app(tx, p.page_id)?),
        (dashboard, sidebar) => (
            dashboard.as_ref().and_then(|d| d.as_deref()),
            sidebar.unwrap_or(false),
        ),
    };
    if dashboard.is_none() && !sidebar {
        return Ok(None);
    }
    let id = crate::spaces::mint_id(PIN_PREFIX);
    let position = make_room(tx, user, "position", p.place.position)?;
    let sidebar_position = match sidebar {
        true => Some(make_room(
            tx,
            user,
            "sidebar_position",
            p.place.sidebar_position,
        )?),
        false => None,
    };
    let inserted = tx.execute(
        "INSERT INTO pins (pin_id, user_id, kind, page_id, run_id, call_id, tool, skill,
            args_json, space_id, size, position, refresh_state, pinned_at, cols, rows,
            dashboard_id, sidebar_position)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, 'idle', ?13, ?14, ?15, ?16,
            ?17)",
        params![
            id,
            user,
            p.kind,
            p.page_id,
            p.run_id,
            p.call_id,
            p.tool,
            p.skill,
            p.args_json,
            p.space_id,
            p.size.old_name(),
            position,
            now_secs(),
            p.size.cols(),
            p.size.rows(),
            dashboard,
            sidebar_position
        ],
    );
    match inserted {
        Ok(_) => pin_where(tx, "pin_id", user, &id),
        Err(rusqlite::Error::SqliteFailure(e, _))
            if e.code == rusqlite::ErrorCode::ConstraintViolation
                && e.extended_code == rusqlite::ffi::SQLITE_CONSTRAINT_UNIQUE =>
        {
            Err(already_pinned())
        }
        Err(e) => Err(e.into()),
    }
}

/// Writes only what is named, so a place that is corrected when read stays stored as it is. A pin
/// that comes to another dashboard or into the sidebar goes to the end there. `None` when no place
/// is left: the pin is then gone.
fn move_in(
    tx: &Connection,
    pin: &PinRow,
    place: &Place,
    size: Option<WidgetSize>,
) -> Result<Option<PinRow>, OrchestratorError> {
    let user = pin.user_id.as_str();
    check_place(tx, user, pin.page_id.as_deref(), place)?;
    let dashboard = place.dashboard.as_ref().unwrap_or(&pin.dashboard_id);
    let sidebar = place.sidebar.unwrap_or(pin.sidebar_position.is_some());
    if dashboard.is_none() && !sidebar {
        remove_in(tx, &pin.pin_id)?;
        return Ok(None);
    }
    let write = |column: &str, value: &dyn rusqlite::ToSql| {
        tx.execute(
            &format!("UPDATE pins SET {column} = ?2 WHERE pin_id = ?1"),
            params![pin.pin_id, value],
        )
    };
    if (dashboard.is_some() && *dashboard != pin.dashboard_id) || place.position.is_some() {
        write(
            "position",
            &make_room(tx, user, "position", place.position)?,
        )?;
    }
    if place.dashboard.is_some() {
        write("dashboard_id", dashboard)?;
    }
    if !sidebar && place.sidebar.is_some() {
        write("sidebar_position", &None::<i64>)?;
    } else if sidebar && (pin.sidebar_position.is_none() || place.sidebar_position.is_some()) {
        let at = make_room(tx, user, "sidebar_position", place.sidebar_position)?;
        write("sidebar_position", &at)?;
    }
    if let Some(size) = size {
        write("size", &size.old_name())?;
        write("cols", &size.cols())?;
        write("rows", &size.rows())?;
    }
    pin_where(tx, "pin_id", user, &pin.pin_id)
}

/// [`SqliteWorkflowStore::place_page`] inside the caller's transaction, so that `pin_app` saves the
/// change together with its event (CH-R505).
pub(crate) fn place_page_in(
    tx: &Connection,
    user: &str,
    page_id: &str,
    place: &Place,
    size: Option<WidgetSize>,
) -> Result<Placed, OrchestratorError> {
    let page = crate::pages::page_of(tx, user, page_id)?.ok_or_else(no_page)?;
    put_page_in(tx, user, page_id, page.size, place, size)
}

/// The rest of [`place_page_in`], for a page that `user` may pin and whose own size is
/// `page_size`.
fn put_page_in(
    tx: &Connection,
    user: &str,
    page_id: &str,
    page_size: Option<WidgetSize>,
    place: &Place,
    size: Option<WidgetSize>,
) -> Result<Placed, OrchestratorError> {
    let before = pin_where(tx, "page_id", user, page_id)?;
    let after = match &before {
        Some(pin) => move_in(tx, pin, place, size)?,
        None => insert_in(
            tx,
            &NewPin {
                user_id: user,
                kind: "page",
                size: size.or(page_size).unwrap_or(DEFAULT_SIZE),
                page_id: Some(page_id),
                place: place.clone(),
                ..Default::default()
            },
        )?,
    };
    Ok(Placed { before, after })
}

/// Moves every pin of a dashboard to the end of the main one, in their order (AH-R407).
pub(crate) fn move_all_to_main(
    tx: &Connection,
    user: &str,
    dashboard_id: &str,
) -> Result<(), OrchestratorError> {
    for pin in pins_in(tx, user)? {
        if pin.dashboard_id.as_deref() == Some(dashboard_id) {
            let place = Place {
                dashboard: Some(Some(MAIN_DASHBOARD.to_string())),
                ..Default::default()
            };
            move_in(tx, &pin, &place, None)?;
        }
    }
    Ok(())
}

/// Drops a pin with its stored call.
fn remove_in(tx: &Connection, pin_id: &str) -> Result<(), OrchestratorError> {
    for table in ["pin_stored_calls", "pins"] {
        tx.execute(
            &format!("DELETE FROM {table} WHERE pin_id = ?1"),
            params![pin_id],
        )?;
    }
    Ok(())
}

impl SqliteWorkflowStore {
    fn pins_conn(&self) -> Result<std::sync::MutexGuard<'_, Connection>, OrchestratorError> {
        self.connection
            .lock()
            .map_err(|_| OrchestratorError::StorageUnavailable)
    }

    /// Adds a pin (AH-R402). A second pin of the same page or a second Inbox pin is
    /// `Conflict("already_pinned: ...")` (DB-R3).
    pub fn insert_pin(&self, p: &NewPin<'_>) -> Result<PinRow, OrchestratorError> {
        let mut conn = self.pins_conn()?;
        let tx = conn.transaction()?;
        let row = insert_in(&tx, p)?.ok_or_else(no_place)?;
        tx.commit()?;
        Ok(row)
    }

    /// The one way to change where a page is shown (AH-R408): pins it, moves its pin, or removes
    /// the pin when no place is left. `size` is for a new pin the page's own when `None`, and a
    /// pin that exists keeps the size it has.
    pub fn place_page(
        &self,
        user: &str,
        page_id: &str,
        place: &Place,
        size: Option<WidgetSize>,
    ) -> Result<Placed, OrchestratorError> {
        let user = crate::owner::resolved_owner(user);
        let mut conn = self.pins_conn()?;
        let tx = conn.transaction()?;
        let placed = place_page_in(&tx, user, page_id, place, size)?;
        tx.commit()?;
        Ok(placed)
    }

    /// [`Self::place_page`] that only creates: a page with a pin is `Conflict` and keeps it.
    pub fn pin_page(
        &self,
        user: &str,
        page_id: &str,
        place: &Place,
        size: Option<WidgetSize>,
    ) -> Result<PinRow, OrchestratorError> {
        let user = crate::owner::resolved_owner(user);
        let mut conn = self.pins_conn()?;
        let tx = conn.transaction()?;
        if pin_where(&tx, "page_id", user, page_id)?.is_some() {
            return Err(already_pinned());
        }
        let placed = place_page_in(&tx, user, page_id, place, size)?;
        let row = placed.after.ok_or_else(no_place)?;
        tx.commit()?;
        Ok(row)
    }

    /// [`Self::pin_page`] for an app of someone else (team-apps TA-R70). Nothing here asks who
    /// may pin it: the caller must have asked [`crate::page_share::page_access`] first and got a
    /// level. That check locks the same connection, so it can't be asked in here.
    pub fn pin_shared_app(
        &self,
        user: &str,
        page_id: &str,
        place: &Place,
        size: Option<WidgetSize>,
    ) -> Result<PinRow, OrchestratorError> {
        let user = crate::owner::resolved_owner(user);
        let mut conn = self.pins_conn()?;
        let tx = conn.transaction()?;
        let page = tx
            .query_row(
                &format!("SELECT {PAGE_COLUMNS} FROM pages WHERE page_id = ?1 AND kind = 'app'"),
                params![page_id],
                page_from_row,
            )
            .optional()?
            .ok_or_else(no_page)?;
        if pin_where(&tx, "page_id", user, page_id)?.is_some() {
            return Err(already_pinned());
        }
        let placed = put_page_in(&tx, user, page_id, page.size, place, size)?;
        let row = placed.after.ok_or_else(no_place)?;
        tx.commit()?;
        Ok(row)
    }

    /// Changes the place and the size of a pin together (AH-R403); `None` when `user` has no such
    /// pin. It never removes one: no place left is `InvalidContract`.
    pub fn change_pin(
        &self,
        user: &str,
        pin_id: &str,
        place: &Place,
        size: Option<WidgetSize>,
    ) -> Result<Option<PinRow>, OrchestratorError> {
        let user = crate::owner::resolved_owner(user);
        let mut conn = self.pins_conn()?;
        let tx = conn.transaction()?;
        let Some(pin) = pin_where(&tx, "pin_id", user, pin_id)? else {
            return Ok(None);
        };
        let row = move_in(&tx, &pin, place, size)?.ok_or_else(no_place)?;
        tx.commit()?;
        Ok(Some(row))
    }

    /// The pin when `user` owns it; a foreign or missing id is `None` alike.
    pub fn get_pin(&self, user: &str, pin_id: &str) -> Result<Option<PinRow>, OrchestratorError> {
        let conn = self.pins_conn()?;
        Ok(conn
            .query_row(
                &format!("SELECT {PIN_COLUMNS} FROM pins WHERE pin_id = ?1 AND user_id = ?2"),
                params![pin_id, crate::owner::resolved_owner(user)],
                pin_from_row,
            )
            .optional()?)
    }

    /// The user's pins in board order (DB-R8).
    pub fn list_pins(&self, user: &str) -> Result<Vec<PinRow>, OrchestratorError> {
        pins_in(&*self.pins_conn()?, crate::owner::resolved_owner(user))
    }

    /// Stores the board order in one transaction. `Ok(false)` unless `ids` names every one of the
    /// user's pins exactly once, in which case nothing changes (DB-R13).
    pub fn set_pin_order(&self, user: &str, ids: &[String]) -> Result<bool, OrchestratorError> {
        self.set_order(user, ids, "position", |_| true)
    }

    /// The same for the pins in the sidebar, which have their own order (AH-R404).
    pub fn set_sidebar_order(&self, user: &str, ids: &[String]) -> Result<bool, OrchestratorError> {
        self.set_order(user, ids, "sidebar_position", |p| {
            p.sidebar_position.is_some()
        })
    }

    fn set_order(
        &self,
        user: &str,
        ids: &[String],
        column: &str,
        listed: impl Fn(&PinRow) -> bool,
    ) -> Result<bool, OrchestratorError> {
        let user = crate::owner::resolved_owner(user);
        let mut conn = self.pins_conn()?;
        let tx = conn.transaction()?;
        let mut have: Vec<String> = pins_in(&tx, user)?
            .into_iter()
            .filter(|p| listed(p))
            .map(|p| p.pin_id)
            .collect();
        let mut want: Vec<String> = ids.to_vec();
        have.sort();
        want.sort();
        if have != want {
            return Ok(false);
        }
        for (i, id) in ids.iter().enumerate() {
            tx.execute(
                &format!("UPDATE pins SET {column} = ?3 WHERE pin_id = ?1 AND user_id = ?2"),
                params![id, user, i as i64],
            )?;
        }
        tx.commit()?;
        Ok(true)
    }

    /// Drops the pin and nothing else (DB-R14); `false` when `user` has no such pin.
    pub fn delete_pin(&self, user: &str, pin_id: &str) -> Result<bool, OrchestratorError> {
        let mut conn = self.pins_conn()?;
        let tx = conn.transaction()?;
        let owner = crate::owner::resolved_owner(user);
        let found = pin_where(&tx, "pin_id", owner, pin_id)?.is_some();
        if found {
            remove_in(&tx, pin_id)?;
        }
        tx.commit()?;
        Ok(found)
    }

    /// The newest `outbox.card` event a tool call of `run_id` posted with `call_id` (DB-R4, DB-R10).
    pub fn find_tool_card_event(
        &self,
        run_id: &str,
        call_id: &str,
    ) -> Result<Option<ToolCardEvent>, OrchestratorError> {
        let conn = self.pins_conn()?;
        let raw: Option<String> = conn
            .query_row(
                "SELECT payload FROM workflow_outbox
                 WHERE run_id = ?1 AND event_type = ?2
                   AND json_extract(payload, '$.data.source') = 'tool'
                   AND json_extract(payload, '$.data.callId') = ?3
                 ORDER BY sequence DESC LIMIT 1",
                params![run_id, crate::events::TYPE_OUTBOX_CARD, call_id],
                |r| r.get(0),
            )
            .optional()?;
        Ok(raw.as_deref().and_then(tool_card_from_event))
    }

    // ------------------------------------------------------------------------------------
    // Card refresh (DB-R17 to DB-R33). Every state change below is one conditional UPDATE keyed
    // on the refresh run id, so a stale run never touches a newer refresh and the publish hook
    // and the run-end hook cannot undo one another.
    // ------------------------------------------------------------------------------------

    /// Takes the pin for a refresh: `running` with `run_id` (the id the run will have), the old
    /// error cleared. `None` when it is already `running`, which makes two refreshes that arrive
    /// together one start and one `refresh_running`. Otherwise the state it had, for
    /// [`Self::release_refresh`].
    pub fn claim_refresh(
        &self,
        user: &str,
        pin_id: &str,
        run_id: &str,
    ) -> Result<Option<RefreshBefore>, OrchestratorError> {
        let user = crate::owner::resolved_owner(user);
        let mut conn = self.pins_conn()?;
        let tx = conn.transaction()?;
        let before = tx
            .query_row(
                "SELECT refresh_state, refresh_run_id, refresh_error FROM pins
                 WHERE pin_id = ?1 AND user_id = ?2",
                params![pin_id, user],
                |r| {
                    Ok(RefreshBefore {
                        state: r.get(0)?,
                        run_id: r.get(1)?,
                        error: r.get(2)?,
                    })
                },
            )
            .optional()?;
        let Some(before) = before.filter(|b| b.state != "running") else {
            return Ok(None);
        };
        tx.execute(
            "UPDATE pins SET refresh_state = 'running', refresh_run_id = ?3, refresh_error = NULL
             WHERE pin_id = ?1 AND user_id = ?2",
            params![pin_id, user, run_id],
        )?;
        tx.commit()?;
        Ok(Some(before))
    }

    /// Puts back what [`Self::claim_refresh`] found, when the start was refused and nothing ran.
    /// Does nothing when the pin has moved on (the run ended, or a newer refresh holds it).
    pub fn release_refresh(
        &self,
        pin_id: &str,
        run_id: &str,
        before: &RefreshBefore,
    ) -> Result<(), OrchestratorError> {
        let conn = self.pins_conn()?;
        conn.execute(
            "UPDATE pins SET refresh_state = ?3, refresh_run_id = ?4, refresh_error = ?5
             WHERE pin_id = ?1 AND refresh_run_id = ?2 AND refresh_state = 'running'",
            params![pin_id, run_id, before.state, before.run_id, before.error],
        )?;
        Ok(())
    }

    /// Ends a refresh as `failed` with a host reason, only while `run_id` still holds the pin as
    /// `running`. `run_id` is cleared when `clear_run` (the run never existed). Returns whether
    /// the row changed.
    pub fn fail_refresh(
        &self,
        pin_id: &str,
        run_id: &str,
        reason: &str,
        clear_run: bool,
    ) -> Result<bool, OrchestratorError> {
        let conn = self.pins_conn()?;
        let n = conn.execute(
            "UPDATE pins SET refresh_state = 'failed', refresh_error = ?3,
                 refresh_run_id = CASE WHEN ?4 THEN NULL ELSE refresh_run_id END
             WHERE pin_id = ?1 AND refresh_run_id = ?2 AND refresh_state = 'running'",
            params![pin_id, run_id, reason, clear_run],
        )?;
        Ok(n > 0)
    }

    /// Startup sweep: a pin still `running` whose run is missing or already ended is `failed`.
    /// It covers a vamd crash between [`Self::claim_refresh`] and the run row being written, and
    /// a run that ended while vamd was down. Call it only at start, before requests are served,
    /// so no refresh is mid-claim. Returns how many pins changed.
    pub fn fail_orphan_refreshes(&self) -> Result<usize, OrchestratorError> {
        let live = crate::receipt::TERMINAL_STATES
            .iter()
            .map(|s| format!("'{s}'"))
            .collect::<Vec<_>>()
            .join(",");
        let conn = self.pins_conn()?;
        let n = conn.execute(
            &format!(
                "UPDATE pins SET refresh_state = 'failed', refresh_error = ?1
                 WHERE refresh_state = 'running' AND (refresh_run_id IS NULL OR refresh_run_id NOT IN
                   (SELECT run_id FROM runs WHERE state NOT IN ({live})))"
            ),
            params![REASON_FAILED],
        )?;
        Ok(n)
    }

    /// The pin a refresh run holds as `running`.
    pub fn pin_of_refresh_run(&self, run_id: &str) -> Result<Option<PinRow>, OrchestratorError> {
        let conn = self.pins_conn()?;
        Ok(conn
            .query_row(
                &format!(
                    "SELECT {PIN_COLUMNS} FROM pins
                     WHERE refresh_run_id = ?1 AND refresh_state = 'running'"
                ),
                params![run_id],
                pin_from_row,
            )
            .optional()?)
    }

    /// The publish hook (DB-R29): a run whose source is `card_refresh:<pinId>` published the pin's
    /// page, so the pin is `idle` with `refreshed_at`. A run that ended `failed` before its
    /// publish was recorded still counts: the page did change. A publish of a run that does not
    /// hold the pin (a person's, a schedule's, a stale refresh's) changes nothing.
    pub fn mark_pin_refreshed(
        &self,
        run_id: &str,
        page_id: &str,
    ) -> Result<bool, OrchestratorError> {
        let conn = self.pins_conn()?;
        let n = conn.execute(
            "UPDATE pins SET refresh_state = 'idle', refresh_error = NULL, refreshed_at = ?3
             WHERE refresh_run_id = ?1 AND page_id = ?2 AND refresh_state IN ('running', 'failed')
               AND EXISTS (SELECT 1 FROM runs
                           WHERE run_id = ?1 AND source = ?4 || pins.pin_id)",
            params![
                run_id,
                page_id,
                now_secs(),
                crate::card_refresh::SOURCE_PREFIX
            ],
        )?;
        Ok(n > 0)
    }

    /// The `created_at` seconds of the `card_refresh:<pinId>` runs started at or after `since`,
    /// oldest first (DB-R23, DB-R33: no other source counts).
    pub fn refresh_run_times_since(
        &self,
        pin_id: &str,
        since: i64,
    ) -> Result<Vec<i64>, OrchestratorError> {
        let conn = self.pins_conn()?;
        let mut stmt = conn.prepare(
            "SELECT COALESCE(created_at, 0) FROM runs
             WHERE source = ?1 AND COALESCE(created_at, 0) >= ?2 ORDER BY created_at, rowid",
        )?;
        let rows = stmt
            .query_map(
                params![
                    format!("{}{pin_id}", crate::card_refresh::SOURCE_PREFIX),
                    since
                ],
                |r| r.get::<_, i64>(0),
            )?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(rows)
    }

    /// The newest `outbox.card` a run posted from `tool`: its call id and skill (DB-R30).
    pub fn newest_tool_card_of_run(
        &self,
        run_id: &str,
        tool: &str,
    ) -> Result<Option<(String, String)>, OrchestratorError> {
        let conn = self.pins_conn()?;
        let found = conn
            .query_row(
                "SELECT json_extract(payload, '$.data.callId'),
                        COALESCE(json_extract(payload, '$.data.skill'), '')
                 FROM workflow_outbox
                 WHERE run_id = ?1 AND event_type = ?2
                   AND json_extract(payload, '$.data.source') = 'tool'
                   AND json_extract(payload, '$.data.tool') = ?3
                   AND json_extract(payload, '$.data.callId') IS NOT NULL
                 ORDER BY sequence DESC LIMIT 1",
                params![run_id, crate::events::TYPE_OUTBOX_CARD, tool],
                |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)),
            )
            .optional()?;
        Ok(found)
    }

    /// Points a tool card pin at a newer call and ends the refresh as `idle` (DB-R30), only while
    /// `refresh_run_id` still holds it as `running`. `args_json` keeps its old value when `None`.
    pub fn move_tool_card_pin(
        &self,
        pin_id: &str,
        refresh_run_id: &str,
        call_id: &str,
        skill: &str,
        args_json: Option<&str>,
    ) -> Result<bool, OrchestratorError> {
        let conn = self.pins_conn()?;
        let n = conn.execute(
            "UPDATE pins SET run_id = ?2, call_id = ?3, skill = ?4,
                 args_json = COALESCE(?5, args_json),
                 refresh_state = 'idle', refresh_error = NULL, refreshed_at = ?6
             WHERE pin_id = ?1 AND refresh_run_id = ?2 AND refresh_state = 'running'",
            params![
                pin_id,
                refresh_run_id,
                call_id,
                skill,
                args_json,
                now_secs()
            ],
        )?;
        Ok(n > 0)
    }

    /// What `runs` says of a run's end: its state and the `reason` of its result, when it has one.
    fn run_end(&self, run_id: &str) -> Option<(String, Option<String>)> {
        let conn = self.pins_conn().ok()?;
        let (state, result): (String, Option<String>) = conn
            .query_row(
                "SELECT state, result_json FROM runs WHERE run_id = ?1",
                params![run_id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()
            .ok()??;
        let reason = result
            .and_then(|j| serde_json::from_str::<Value>(&j).ok())
            .and_then(|v| v.get("reason").and_then(Value::as_str).map(str::to_string));
        Some((state, reason))
    }
}

/// What a pin's refresh fields held before a refresh claimed it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RefreshBefore {
    pub state: String,
    pub run_id: Option<String>,
    pub error: Option<String>,
}

pub const REASON_FAILED: &str = "the run failed";
pub const REASON_STOPPED: &str = "the run was stopped";
pub const REASON_NO_PUBLISH: &str = "the run ended without publishing";
pub const REASON_NO_CARD: &str = "the run ended without a new card";
pub const REASON_NO_AGENT: &str = "agent no longer available";

/// The run-end hook, beside `delegation::on_run_state` (DB-R30, DB-R31). On a terminal state of
/// the run a pin holds as `running`: a tool card pin whose run posted a card from the same tool
/// moves to it; anything else is `failed` with a host reason. A page pin whose run published is
/// already `idle` (the publish hook ran inside the call), so it is not `running` here and
/// nothing changes: a run that publishes and then fails stays `idle`.
pub fn on_run_state(store: &SqliteWorkflowStore, run_id: &str, run_state: &str) {
    if !crate::receipt::is_terminal(run_state) {
        return;
    }
    let pin = match store.pin_of_refresh_run(run_id) {
        Ok(Some(pin)) => pin,
        Ok(None) => return,
        Err(e) => {
            tracing::warn!("pins: {run_id}: refresh not settled: {e}");
            return;
        }
    };
    let stopped = run_state == "CANCELLED"
        || store
            .run_end(run_id)
            .is_some_and(|(_, reason)| reason.as_deref() == Some("stopped"));
    let failed_reason = if stopped {
        REASON_STOPPED
    } else {
        REASON_FAILED
    };
    let result = if run_state != "SUCCEEDED" {
        store.fail_refresh(&pin.pin_id, run_id, failed_reason, false)
    } else if pin.kind == "tool_card" {
        settle_tool_card(store, &pin, run_id)
    } else {
        store.fail_refresh(&pin.pin_id, run_id, REASON_NO_PUBLISH, false)
    };
    if let Err(e) = result {
        tracing::warn!("pins: {run_id}: refresh not settled: {e}");
    }
}

/// A tool card refresh run that succeeded: the pin moves to its newest card from the same tool
/// with that call's arguments, or fails when there is none.
fn settle_tool_card(
    store: &SqliteWorkflowStore,
    pin: &PinRow,
    run_id: &str,
) -> Result<bool, OrchestratorError> {
    let tool = pin.tool.as_deref().unwrap_or_default();
    let Some((call_id, skill)) = store.newest_tool_card_of_run(run_id, tool)? else {
        return store.fail_refresh(&pin.pin_id, run_id, REASON_NO_CARD, false);
    };
    let (_, args) = logged_arguments(store, run_id, &call_id);
    store.move_tool_card_pin(&pin.pin_id, run_id, &call_id, &skill, args.as_deref())
}

/// The Space of a run and the tool call's arguments from its thread log, byte-exact (DB-R6).
/// The arguments are `None` when the log does not hold the call; nothing is invented.
pub fn logged_arguments(
    store: &SqliteWorkflowStore,
    run_id: &str,
    call_id: &str,
) -> (String, Option<String>) {
    let scope = store
        .get_run_spec_context(run_id)
        .ok()
        .and_then(|(_, session, _)| session)
        .and_then(|s| crate::run_checkpoint::thread_scope_for_session(store, &s, run_id).ok());
    let Some((space, thread)) = scope else {
        return (String::new(), None);
    };
    let Ok(plan) = crate::api::threads::live_plan_in(store, &space) else {
        return (space, None);
    };
    let loaded = crate::api::threads::load_thread(plan, space.clone(), thread)
        .ok()
        .flatten();
    let args = loaded.and_then(|l| tool_arguments(&l.records, call_id));
    (space, args)
}

/// A `POST /v1/pins` body, checked (DB-R5).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CreatePin {
    Page {
        page_id: String,
        size: Option<WidgetSize>,
    },
    ToolCard {
        run_id: String,
        call_id: String,
        size: Option<WidgetSize>,
    },
    Inbox {
        size: Option<WidgetSize>,
    },
}

/// The size in a request body, checked (AH-R303): `cols` with `rows`, else an old `size`. `None`
/// when the body has none of the three.
pub fn parse_size(body: &Value) -> Result<Option<WidgetSize>, String> {
    let given = |k: &str| body.get(k).filter(|v| !v.is_null());
    let old = match given("size") {
        None => None,
        Some(v) => Some(
            v.as_str()
                .map(str::trim)
                .and_then(WidgetSize::from_old_name)
                .ok_or("size must be s, m or l")?,
        ),
    };
    let whole = |v: &Value| {
        v.as_f64()
            .filter(|n| n.fract() == 0.0)
            .map_or(0, |n| n as i64)
    };
    match (given("cols"), given("rows")) {
        (None, None) => Ok(old),
        (Some(cols), Some(rows)) => WidgetSize::new(whole(cols), whole(rows))
            .map(Some)
            .ok_or_else(|| {
                format!(
                    "cols must be a whole number from 1 to {MAX_COLS} and rows one from 1 to {MAX_ROWS}"
                )
            }),
        _ => Err("cols and rows must be sent together".into()),
    }
}

/// `dashboardId` and `sidebar` of a request body (AH-R402, AH-R403). `dashboardId: null` is on no
/// dashboard, and differs from none at all.
pub fn parse_place(body: &Value) -> Result<Place, String> {
    let dashboard = match body.get("dashboardId") {
        None => None,
        Some(Value::Null) => Some(None),
        Some(Value::String(id)) if !id.trim().is_empty() => Some(Some(id.trim().to_string())),
        Some(_) => return Err("dashboardId must be main, the id of a dashboard, or null".into()),
    };
    let sidebar = match body.get("sidebar") {
        None | Some(Value::Null) => None,
        Some(Value::Bool(on)) => Some(*on),
        Some(_) => return Err("sidebar must be true or false".into()),
    };
    Ok(Place {
        dashboard,
        sidebar,
        ..Default::default()
    })
}

/// The place of a new pin, with the numbers to stand at (AH-R402).
pub fn parse_new_place(body: &Value) -> Result<Place, String> {
    let number = |k: &str| match body.get(k) {
        None | Some(Value::Null) => Ok(None),
        Some(v) => v
            .as_f64()
            .filter(|n| n.fract() == 0.0 && *n >= 0.0)
            .map(|n| Some(n as i64))
            .ok_or(format!("{k} must be a whole number from 0")),
    };
    let place = Place {
        position: number("position")?,
        sidebar_position: number("sidebarPosition")?,
        ..parse_place(body)?
    };
    if place.sidebar_position.is_some() && place.sidebar != Some(true) {
        return Err("sidebarPosition needs sidebar: true".into());
    }
    Ok(place)
}

/// Checks a create body: an unknown `kind`, a bad `size` or a missing field is `Err(message)`.
pub fn parse_create(body: &Value) -> Result<CreatePin, String> {
    let obj = body.as_object().ok_or("the body must be a JSON object")?;
    let text = |k: &str| -> Result<Option<String>, String> {
        match obj.get(k) {
            None | Some(Value::Null) => Ok(None),
            Some(Value::String(s)) if !s.trim().is_empty() => Ok(Some(s.trim().to_string())),
            Some(_) => Err(format!("{k} must be a non-empty string")),
        }
    };
    let need = |k: &str| text(k)?.ok_or_else(|| format!("{k} is required"));
    let size = parse_size(body)?;
    match text("kind")?.as_deref() {
        Some("page") => Ok(CreatePin::Page {
            page_id: need("pageId")?,
            size,
        }),
        Some("tool_card") => Ok(CreatePin::ToolCard {
            run_id: need("runId")?,
            call_id: need("callId")?,
            size,
        }),
        Some("inbox") => Ok(CreatePin::Inbox { size }),
        Some(_) => Err("kind must be page, tool_card or inbox".into()),
        None => Err("kind is required".into()),
    }
}

/// The arguments string of the tool call `call_id` in a thread log (`ToolUse.arguments`,
/// byte-exact), the newest such call when a log repeats an id.
pub fn tool_arguments(
    records: &[vam_storage::thread_log::Record],
    call_id: &str,
) -> Option<String> {
    use vam_storage::thread_log::Part;
    let mut found = None;
    for record in records {
        let Some(message) = record.message() else {
            continue;
        };
        for part in &message.parts {
            if let Part::ToolUse { id, arguments, .. } = part {
                if id == call_id {
                    found = Some(arguments.clone());
                }
            }
        }
    }
    found
}

#[cfg(test)]
mod tests;
