//! Share links (design `pages-share-links.md`, spec `share-links/1-share-links.md`): who may read
//! a page, the audience the owner sets, and the log of who opened it.
//!
//! [`page_access`] is the one check behind `GET /v1/pages/{id}` and the asset route, and the one
//! function that gives a person's level on an app (team-apps TA-R43). It reads the page, the
//! audience and the org switch from the store on every call and keeps nothing, so a change applies
//! on the next read (SL-R5). Every refusal is `None`, which the routes answer exactly as a missing
//! page (SL-R3).

use std::collections::{BTreeMap, BTreeSet, HashMap};

use rusqlite::{params, Connection, OptionalExtension};

use crate::error::OrchestratorError;
use crate::pages::{page_from_row, PageRow, PAGE_COLUMNS};
use crate::users::{LOCAL_USER_ID, OPERATOR_USER_ID};
use crate::workflow::SqliteWorkflowStore;

/// The audiences a page may have.
pub const AUDIENCES: &[&str] = &["owner", "users", "org"];
/// Most people one page may be shared with by name.
pub const MAX_AUDIENCE_USERS: usize = 50;
/// How far back the readers list looks.
pub const READERS_DAYS: i64 = 90;
/// Most rows the readers list returns.
pub const MAX_READERS: usize = 200;

const DAY_SECS: i64 = 86_400;

/// Who is asking: the user the key or session is bound to, and whether the key is an App key.
#[derive(Debug, Clone, Copy)]
pub struct Caller<'a> {
    pub user_id: &'a str,
    pub app_key: bool,
}

/// What a person who is not the owner may do with an app, from low to high (team-apps).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Level {
    Look,
    Use,
    Change,
}

impl Level {
    pub fn as_str(self) -> &'static str {
        match self {
            Level::Look => "look",
            Level::Use => "use",
            Level::Change => "change",
        }
    }

    /// The level a word stands for. Any other word stands for none.
    pub fn parse(word: &str) -> Option<Level> {
        match word {
            "look" => Some(Level::Look),
            "use" => Some(Level::Use),
            "change" => Some(Level::Change),
            _ => None,
        }
    }
}

/// Who a page is shared with, as one save of the audience stores it. Only an app has levels.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Audience {
    /// One of [`AUDIENCES`].
    pub audience: String,
    /// The level of the whole company, for an app with `org`.
    pub org_level: Option<Level>,
    /// The people named, each with their level on an app.
    pub people: Vec<Named>,
}

/// A person the audience names.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Named {
    pub user_id: String,
    /// Their level by name, on an app.
    pub level: Option<Level>,
    /// The owner picked them to press the approvers-only buttons (team-apps TA-R176).
    pub approver: bool,
}

/// A person who is no approver.
impl From<(String, Option<Level>)> for Named {
    fn from((user_id, level): (String, Option<Level>)) -> Named {
        Named {
            user_id,
            level,
            approver: false,
        }
    }
}

impl Audience {
    /// An audience that gives nobody a level: that of every page that is not an app.
    pub fn without_levels(audience: &str, user_ids: &[String]) -> Audience {
        Audience {
            audience: audience.to_string(),
            org_level: None,
            people: user_ids
                .iter()
                .map(|id| Named::from((id.clone(), None)))
                .collect(),
        }
    }

    pub fn user_ids(&self) -> Vec<String> {
        self.people.iter().map(|p| p.user_id.clone()).collect()
    }
}

/// What the check decided for a caller who may read the page.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Access {
    Owner(PageRow),
    /// Someone else: with their level on an app, and `None` on any other page.
    Viewer(PageRow, Option<Level>),
}

/// A user the audience may name or that may read as a viewer: never the seeded `operator` or
/// `local` rows nor a `marketplace:` row.
pub fn is_nameable_user_id(user_id: &str) -> bool {
    user_id != OPERATOR_USER_ID && user_id != LOCAL_USER_ID && !user_id.starts_with("marketplace:")
}

pub(crate) fn is_active_user(
    connection: &Connection,
    user_id: &str,
) -> Result<bool, OrchestratorError> {
    let active: Option<bool> = connection
        .query_row(
            "SELECT deactivated_at IS NULL FROM users WHERE user_id = ?1",
            params![user_id],
            |r| r.get(0),
        )
        .optional()?;
    Ok(active == Some(true))
}

/// The page and how `caller` may read it, or `None` when they may not (a missing page and a
/// refused reader alike). One store read, taken under one lock; nothing is cached.
///
/// - The owner reads their own page (an App key never does: it never reaches a page route).
/// - Anyone else must be an active user that is not the seeded `operator`/`local` or a
///   `marketplace:` row, and not an App key.
/// - On an app they need a level ([`level_on_app`]); without one they are refused. The owner's
///   account may be closed (team-apps TA-R53).
/// - On any other page the owner must be an active user and the audience must let them in: `users`
///   with a `page_audience_users` row, or `org` while `orgSharing` is on. With `orgSharing` off an
///   `org` page reads as `owner` (the stored value is kept).
pub fn page_access(
    store: &SqliteWorkflowStore,
    caller: &Caller<'_>,
    page_id: &str,
) -> Result<Option<Access>, OrchestratorError> {
    let connection = store.pages_conn()?;
    page_access_in(&connection, caller, page_id)
}

/// [`page_access`] on a connection the caller holds, also inside a transaction.
pub(crate) fn page_access_in(
    connection: &Connection,
    caller: &Caller<'_>,
    page_id: &str,
) -> Result<Option<Access>, OrchestratorError> {
    let page = connection
        .query_row(
            &format!("SELECT {PAGE_COLUMNS} FROM pages WHERE page_id = ?1"),
            params![page_id],
            page_from_row,
        )
        .optional()?;
    let Some(page) = page else {
        return Ok(None);
    };
    if caller.app_key {
        return Ok(None);
    }
    let reader = crate::owner::resolved_owner(caller.user_id);
    if reader == page.owner_user_id {
        return Ok(Some(Access::Owner(page)));
    }
    if !is_nameable_user_id(reader) || !is_active_user(connection, reader)? {
        return Ok(None);
    }
    if page.kind == "app" {
        let level = level_on_app(connection, &page, reader)?;
        return Ok(level.map(|level| Access::Viewer(page, Some(level))));
    }
    if !is_active_user(connection, &page.owner_user_id)? {
        return Ok(None);
    }
    let allowed = match page.audience.as_str() {
        "users" => {
            let row: Option<i64> = connection
                .query_row(
                    "SELECT 1 FROM page_audience_users WHERE page_id = ?1 AND user_id = ?2",
                    params![page.page_id, reader],
                    |r| r.get(0),
                )
                .optional()?;
            row.is_some()
        }
        "org" => crate::node_sharing::settings_on(connection)?.org_sharing,
        _ => false,
    };
    Ok(allowed.then_some(Access::Viewer(page, None)))
}

/// The level of `reader`, an active person who is not the owner, on an app (team-apps TA-R43,
/// TA-R44): the higher of their own level by name, under `users` or `org`, and that of the whole
/// company, under `org` while `orgSharing` is on. None for an app that is not in its own place.
fn level_on_app(
    connection: &Connection,
    page: &PageRow,
    reader: &str,
) -> Result<Option<Level>, OrchestratorError> {
    let place_of = crate::app_place::page_of_place_in(connection, &page.space_id)?;
    if place_of.as_deref() != Some(page.page_id.as_str())
        || !matches!(page.audience.as_str(), "users" | "org")
    {
        return Ok(None);
    }
    let named: Option<String> = connection
        .query_row(
            "SELECT level FROM page_audience_users WHERE page_id = ?1 AND user_id = ?2",
            params![page.page_id, reader],
            |r| r.get(0),
        )
        .optional()?
        .flatten();
    let company =
        if page.audience == "org" && crate::node_sharing::settings_on(connection)?.org_sharing {
            org_level_of(connection, &page.page_id)?
        } else {
            None
        };
    // `None` is below every level.
    Ok(named.as_deref().and_then(Level::parse).max(company))
}

/// Whether someone who isn't the owner has a level on the app now, so that the values of its
/// presses are kept (team-apps TA-R182): it is in its own place, and an active person is named
/// with a level or, while the org switch is on, the company has one and has such a person.
pub(crate) fn shared_with_anyone_in(
    connection: &Connection,
    page_id: &str,
) -> Result<bool, OrchestratorError> {
    let company_on = crate::node_sharing::settings_on(connection)?.org_sharing;
    let shared = connection.query_row(
        "SELECT EXISTS (SELECT 1 FROM pages p JOIN users u
             ON u.user_id <> p.owner_user_id AND u.deactivated_at IS NULL
                 AND u.user_id NOT IN (?3, ?4) AND u.user_id NOT LIKE 'marketplace:%'
         WHERE p.page_id = ?1 AND p.kind = 'app' AND p.audience IN ('users', 'org')
             AND EXISTS (SELECT 1 FROM spaces s
                 WHERE s.space_id = p.space_id AND s.app_place_of = p.page_id)
             AND (EXISTS (SELECT 1 FROM page_audience_users a
                     WHERE a.page_id = p.page_id AND a.user_id = u.user_id
                         AND a.level IN ('look', 'use', 'change'))
                 OR (?2 AND p.audience = 'org' AND p.org_level IN ('look', 'use', 'change'))))",
        params![page_id, company_on, OPERATOR_USER_ID, LOCAL_USER_ID],
        |r| r.get(0),
    )?;
    Ok(shared)
}

/// How many people other than its owner an app is for. A company is more than any number.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, serde::Serialize, serde::Deserialize,
)]
pub(crate) enum Reach {
    People(i64),
    Company,
}

impl SqliteWorkflowStore {
    /// Who has a level on the app now (team-apps TA-R137): the whole company, or the active
    /// people named with a level, without the owner.
    pub(crate) fn reach_of_app(&self, page_id: &str) -> Result<Reach, OrchestratorError> {
        reach_in(&*self.pages_conn()?, page_id)
    }
}

/// [`SqliteWorkflowStore::reach_of_app`] on a connection the caller holds, also inside a
/// transaction.
pub(crate) fn reach_in(connection: &Connection, page_id: &str) -> Result<Reach, OrchestratorError> {
    let company_on = crate::node_sharing::settings_on(connection)?.org_sharing;
    let company: bool = connection.query_row(
        "SELECT EXISTS (SELECT 1 FROM pages WHERE page_id = ?1 AND audience = 'org'
                 AND ?2 AND org_level IN ('look', 'use', 'change'))",
        params![page_id, company_on],
        |r| r.get(0),
    )?;
    if company {
        return Ok(Reach::Company);
    }
    let people = connection.query_row(
        "SELECT COUNT(*) FROM pages p
             JOIN page_audience_users a ON a.page_id = p.page_id
             JOIN users u ON u.user_id = a.user_id
             WHERE p.page_id = ?1 AND p.audience IN ('users', 'org')
                 AND a.level IN ('look', 'use', 'change') AND u.user_id <> p.owner_user_id
                 AND u.deactivated_at IS NULL AND u.user_id NOT IN (?2, ?3)
                 AND u.user_id NOT LIKE 'marketplace:%'",
        params![page_id, OPERATOR_USER_ID, LOCAL_USER_ID],
        |r| r.get(0),
    )?;
    Ok(Reach::People(people))
}

fn org_level_of(
    connection: &Connection,
    page_id: &str,
) -> Result<Option<Level>, OrchestratorError> {
    let word: Option<String> = connection
        .query_row(
            "SELECT org_level FROM pages WHERE page_id = ?1",
            params![page_id],
            |r| r.get(0),
        )
        .optional()?
        .flatten();
    Ok(word.as_deref().and_then(Level::parse))
}

impl SqliteWorkflowStore {
    /// The apps `caller` has a level on now, newest first, at most `limit` after `after`, each with
    /// that level (team-apps TA-R52). The rule of [`page_access`] is in the query itself, so that a
    /// page of the list is full.
    pub fn list_shared_apps(
        &self,
        caller: &Caller<'_>,
        after: Option<i64>,
        limit: usize,
    ) -> Result<Vec<(PageRow, Level)>, OrchestratorError> {
        let connection = self.pages_conn()?;
        let reader = crate::owner::resolved_owner(caller.user_id);
        if caller.app_key || !is_nameable_user_id(reader) || !is_active_user(&connection, reader)? {
            return Ok(Vec::new());
        }
        let company_on = crate::node_sharing::settings_on(&connection)?.org_sharing;
        let mut stmt = connection.prepare(&format!(
            "SELECT {PAGE_COLUMNS} FROM pages
             WHERE kind = 'app' AND owner_user_id <> ?1 AND audience IN ('users', 'org')
               AND EXISTS (SELECT 1 FROM spaces s
                   WHERE s.space_id = pages.space_id AND s.app_place_of = pages.page_id)
               AND (EXISTS (SELECT 1 FROM page_audience_users a
                       WHERE a.page_id = pages.page_id AND a.user_id = ?1
                           AND a.level IN ('look', 'use', 'change'))
                   OR (?2 AND audience = 'org' AND org_level IN ('look', 'use', 'change')))
               AND (?3 IS NULL OR seq < ?3)
             ORDER BY seq DESC
             LIMIT ?4"
        ))?;
        let rows = stmt
            .query_map(
                params![reader, company_on, after, limit as i64],
                page_from_row,
            )?
            .collect::<Result<Vec<_>, _>>()?;
        let mut apps = Vec::with_capacity(rows.len());
        for page in rows {
            if let Some(level) = level_on_app(&connection, &page, reader)? {
                apps.push((page, level));
            }
        }
        Ok(apps)
    }

    /// The apps of someone else that `caller` has pinned and has a level on now, by page id, each
    /// with that level (team-apps TA-R71, TA-R72). The query only picks the candidates: the level
    /// is [`page_access`]'s, from [`level_on_app`], all read under one lock.
    pub fn pinned_shared_apps(
        &self,
        caller: &Caller<'_>,
    ) -> Result<HashMap<String, (PageRow, Level)>, OrchestratorError> {
        let connection = self.pages_conn()?;
        let reader = crate::owner::resolved_owner(caller.user_id);
        if caller.app_key || !is_nameable_user_id(reader) || !is_active_user(&connection, reader)? {
            return Ok(HashMap::new());
        }
        let mut stmt = connection.prepare(&format!(
            "SELECT {PAGE_COLUMNS} FROM pages
             WHERE kind = 'app' AND owner_user_id <> ?1
               AND page_id IN (SELECT page_id FROM pins WHERE user_id = ?1)"
        ))?;
        let rows = stmt
            .query_map(params![reader], page_from_row)?
            .collect::<Result<Vec<_>, _>>()?;
        let mut apps = HashMap::new();
        for page in rows {
            if let Some(level) = level_on_app(&connection, &page, reader)? {
                apps.insert(page.page_id.clone(), (page, level));
            }
        }
        Ok(apps)
    }
}

impl SqliteWorkflowStore {
    /// The apps of `owner` that are in their own place, newest first.
    pub(crate) fn list_own_placed_apps(
        &self,
        owner: &str,
    ) -> Result<Vec<PageRow>, OrchestratorError> {
        let connection = self.pages_conn()?;
        let mut stmt = connection.prepare(&format!(
            "SELECT {PAGE_COLUMNS} FROM pages
             WHERE kind = 'app' AND owner_user_id = ?1
               AND EXISTS (SELECT 1 FROM spaces s
                   WHERE s.space_id = pages.space_id AND s.app_place_of = pages.page_id)
             ORDER BY seq DESC"
        ))?;
        let apps = stmt
            .query_map(params![crate::owner::resolved_owner(owner)], page_from_row)?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(apps)
    }
}

/// One reader in the owner's "who opened it" list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReaderRow {
    pub user_id: String,
    pub display_name: String,
    pub first_at: i64,
    pub last_at: i64,
    pub count: i64,
    /// The version they read last.
    pub version: i64,
}

/// A person the audience names, read from the user row now.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AudiencePerson {
    pub user_id: String,
    pub username: String,
    pub display_name: Option<String>,
    /// Their level by name on an app.
    pub level: Option<Level>,
    /// Stored as one who may press the approvers-only buttons.
    pub approver: bool,
}

pub fn now_secs() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

/// `YYYY-MM-DD` of `secs` in UTC.
pub fn utc_day(secs: i64) -> String {
    chrono::DateTime::from_timestamp(secs, 0)
        .map(|t| t.format("%Y-%m-%d").to_string())
        .unwrap_or_default()
}

/// The writes of [`SqliteWorkflowStore::save_page_audience`] in a transaction of the caller, for
/// the move that stores the audience in its own step (team-apps TA-R6). Levels are kept for an app
/// only. An app with `org` keeps the named people too, any other page does not.
pub(crate) fn set_page_audience_in(
    tx: &rusqlite::Connection,
    owner: &str,
    page_id: &str,
    to: &Audience,
) -> Result<bool, OrchestratorError> {
    let now = now_secs();
    // Read before the rows go: who already had a level by name is not told again (TA-R60).
    let told_before = named_levels_in(tx, page_id)?;
    // Read before the change too: the activity list says what it was (TA-R186).
    let had = crate::app_events::sharing_in(tx, page_id)?;
    let changed = tx.execute(
        "UPDATE pages SET audience = ?3, audience_updated_at = ?4,
             org_level = CASE WHEN kind = 'app' AND ?3 = 'org' THEN ?5 END
         WHERE page_id = ?1 AND owner_user_id = ?2",
        params![
            page_id,
            crate::owner::resolved_owner(owner),
            to.audience,
            now,
            to.org_level.map(Level::as_str)
        ],
    )?;
    if changed == 0 {
        return Ok(false);
    }
    tx.execute(
        "DELETE FROM page_audience_users WHERE page_id = ?1",
        params![page_id],
    )?;
    for person in &to.people {
        tx.execute(
            "INSERT OR IGNORE INTO page_audience_users
                 (page_id, user_id, added_at, level, approver)
             SELECT page_id, ?2, ?3, CASE WHEN kind = 'app' THEN ?4 END,
                 CASE WHEN kind = 'app' THEN ?5 ELSE 0 END FROM pages
             WHERE page_id = ?1
                 AND (audience = 'users' OR (audience = 'org' AND kind = 'app'))",
            params![
                page_id,
                person.user_id,
                now,
                person.level.map(Level::as_str),
                person.approver
            ],
        )?;
    }
    tx.execute(
        "DELETE FROM page_audience_users WHERE page_id = ?1 AND user_id IN
            (SELECT user_id FROM users WHERE deactivated_at IS NOT NULL)",
        params![page_id],
    )?;
    if let Some(had) = &had {
        let by = crate::owner::resolved_owner(owner);
        crate::app_events::note_sharing_in(tx, page_id, by, had)?;
    }
    let named = named_levels_in(tx, page_id)?;
    for person in named.keys() {
        if !told_before.contains_key(person) {
            crate::notifications::record_app_shared(tx, page_id, person)?;
        }
    }
    // A notice goes when this save leaves its person no access: no level by name and none for
    // the whole company. The org switch is not this save's doing, so it isn't asked.
    if to.audience != "org" || org_level_of(tx, page_id)?.is_none() {
        let holders: Vec<String> = {
            let mut stmt = tx.prepare(
                "SELECT user_id FROM notifications
                 WHERE kind = 'app.shared' AND subject_key = ?1 AND resolved_at IS NULL",
            )?;
            let rows = stmt.query_map(params![page_id], |r| r.get(0))?;
            rows.collect::<rusqlite::Result<_>>()?
        };
        for person in holders.iter().filter(|p| !named.contains_key(*p)) {
            crate::notifications::resolve_app_shared(tx, page_id, Some(person), "access_ended")?;
        }
    }
    Ok(true)
}

/// The people named on a page who have a level, each with its word. Only an app has any.
fn named_levels_in(
    connection: &Connection,
    page_id: &str,
) -> Result<BTreeMap<String, String>, OrchestratorError> {
    let mut stmt = connection.prepare(
        "SELECT user_id, level FROM page_audience_users
         WHERE page_id = ?1 AND level IN ('look', 'use', 'change')",
    )?;
    let rows = stmt
        .query_map(params![page_id], |r| Ok((r.get(0)?, r.get(1)?)))?
        .collect::<Result<_, _>>()?;
    Ok(rows)
}

impl SqliteWorkflowStore {
    /// Why `user_ids` may not be named on the page, or `None` when every one may: an id must be
    /// an active user and not the owner's own, the seeded `operator`/`local` or a `marketplace:`
    /// row (the `GET /v1/people` rules).
    pub fn audience_user_problem(
        &self,
        owner: &str,
        user_ids: &[String],
    ) -> Result<Option<String>, OrchestratorError> {
        let connection = self.pages_conn()?;
        let owner = crate::owner::resolved_owner(owner);
        for id in user_ids {
            if id == owner {
                return Ok(Some("the owner is not named in their own audience".into()));
            }
            if !is_nameable_user_id(id) || !is_active_user(&connection, id)? {
                return Ok(Some(format!("user '{id}' cannot be named")));
            }
        }
        Ok(None)
    }

    /// Sets the audience of a page `owner` owns, in one transaction: the `audience`, its
    /// `audience_updated_at`, the company's level, and the named rows with their levels replaced
    /// (none for `owner`, and for `org` on a page that is not an app). A stored row for a user
    /// deactivated since is dropped too (SL-R38). `false` when `owner` does not own the page.
    pub fn save_page_audience(
        &self,
        owner: &str,
        page_id: &str,
        to: &Audience,
    ) -> Result<bool, OrchestratorError> {
        let mut connection = self.pages_conn()?;
        let tx = connection.transaction()?;
        if !set_page_audience_in(&tx, owner, page_id, to)? {
            return Ok(false);
        }
        tx.commit()?;
        Ok(true)
    }

    /// [`save_page_audience`](Self::save_page_audience) without levels.
    pub fn set_page_audience(
        &self,
        owner: &str,
        page_id: &str,
        audience: &str,
        user_ids: &[String],
    ) -> Result<bool, OrchestratorError> {
        let to = Audience::without_levels(audience, user_ids);
        self.save_page_audience(owner, page_id, &to)
    }

    /// The stored level of the whole company on the page, whether the org switch is on or not.
    pub fn page_org_level(&self, page_id: &str) -> Result<Option<Level>, OrchestratorError> {
        org_level_of(&*self.pages_conn()?, page_id)
    }

    /// The levels stored by name on the page, deactivated people too.
    pub(crate) fn page_audience_levels(
        &self,
        page_id: &str,
    ) -> Result<BTreeMap<String, String>, OrchestratorError> {
        named_levels_in(&*self.pages_conn()?, page_id)
    }

    /// Whether the person is stored as an approver of the page (team-apps TA-R177).
    pub(crate) fn page_approver(
        &self,
        page_id: &str,
        user_id: &str,
    ) -> Result<bool, OrchestratorError> {
        let sql = "SELECT 1 FROM page_audience_users
             WHERE page_id = ?1 AND user_id = ?2 AND approver = 1";
        let found = self
            .pages_conn()?
            .query_row(sql, params![page_id, user_id], |_| Ok(()))
            .optional()?;
        Ok(found.is_some())
    }

    /// Whether the person is stored as an approver and still has "use" or "change" by name
    /// (team-apps TA-R171): the company's level does not count. It doesn't look at the account or
    /// at whether the page is shared: ask for the level first.
    pub(crate) fn may_approve(
        &self,
        page_id: &str,
        user_id: &str,
    ) -> Result<bool, OrchestratorError> {
        let sql = "SELECT 1 FROM page_audience_users
             WHERE page_id = ?1 AND user_id = ?2 AND approver = 1 AND level IN ('use', 'change')";
        let found = self
            .pages_conn()?
            .query_row(sql, params![page_id, user_id], |_| Ok(()))
            .optional()?;
        Ok(found.is_some())
    }

    /// The approvers stored for the page, deactivated people too.
    pub(crate) fn page_approvers(
        &self,
        page_id: &str,
    ) -> Result<BTreeSet<String>, OrchestratorError> {
        let connection = self.pages_conn()?;
        let mut stmt = connection.prepare(
            "SELECT user_id FROM page_audience_users WHERE page_id = ?1 AND approver = 1",
        )?;
        let rows = stmt
            .query_map(params![page_id], |r| r.get(0))?
            .collect::<Result<_, _>>()?;
        Ok(rows)
    }

    /// The user ids stored for the page, deactivated or not, sorted.
    pub fn page_audience_user_ids(&self, page_id: &str) -> Result<Vec<String>, OrchestratorError> {
        let connection = self.pages_conn()?;
        let mut stmt = connection.prepare(
            "SELECT user_id FROM page_audience_users WHERE page_id = ?1 ORDER BY user_id",
        )?;
        let rows = stmt
            .query_map(params![page_id], |r| r.get::<_, String>(0))?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(rows)
    }

    /// The active users the page is shared with by name, read from their user rows now.
    pub fn page_audience_people(
        &self,
        page_id: &str,
    ) -> Result<Vec<AudiencePerson>, OrchestratorError> {
        let connection = self.pages_conn()?;
        let mut stmt = connection.prepare(
            "SELECT u.user_id, u.username, u.display_name, a.level, a.approver
             FROM page_audience_users a JOIN users u ON u.user_id = a.user_id
             WHERE a.page_id = ?1 AND u.deactivated_at IS NULL
             ORDER BY a.added_at, u.user_id",
        )?;
        let rows = stmt
            .query_map(params![page_id], |r| {
                Ok(AudiencePerson {
                    user_id: r.get(0)?,
                    username: r.get(1)?,
                    display_name: r.get(2)?,
                    level: r
                        .get::<_, Option<String>>(3)?
                        .as_deref()
                        .and_then(Level::parse),
                    approver: r.get(4)?,
                })
            })?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(rows)
    }

    /// Counts one allowed read by `reader`: one `page_reads` row per reader per page per UTC day,
    /// with the version read last, a count and the first and last time (SL-R13).
    pub fn record_page_read(
        &self,
        page_id: &str,
        reader: &str,
        version: i64,
        now: i64,
    ) -> Result<(), OrchestratorError> {
        let connection = self.pages_conn()?;
        connection.execute(
            "INSERT INTO page_reads (page_id, reader_user_id, day, version, count, first_at, last_at)
             VALUES (?1, ?2, ?3, ?4, 1, ?5, ?5)
             ON CONFLICT(page_id, reader_user_id, day) DO UPDATE SET
                version = excluded.version, count = count + 1, last_at = excluded.last_at",
            params![page_id, reader, utc_day(now), version, now],
        )?;
        Ok(())
    }

    /// [`record_page_read`](Self::record_page_read) for a read already allowed: a failure is
    /// logged and never fails the read (SL-R14).
    pub fn log_page_read(&self, page_id: &str, reader: &str, version: i64) {
        if let Err(e) = self.record_page_read(page_id, reader, version, now_secs()) {
            tracing::warn!("page {page_id}: read log write failed: {e}");
        }
    }

    /// SL-R15: deletes read log rows whose UTC day is older than 90 days; returns how many.
    /// A row of the day exactly 90 days back stays, matching the 90-day readers list.
    pub fn prune_page_reads(&self, now: i64) -> Result<usize, OrchestratorError> {
        let connection = self.pages_conn()?;
        Ok(connection.execute(
            "DELETE FROM page_reads WHERE day < ?1",
            params![utc_day(now - READERS_DAYS * DAY_SECS)],
        )?)
    }

    /// Who opened the page in the last 90 days, one row per reader (their days added up), most
    /// recent first, at most 200.
    pub fn list_page_readers(
        &self,
        page_id: &str,
        now: i64,
    ) -> Result<Vec<ReaderRow>, OrchestratorError> {
        let connection = self.pages_conn()?;
        let mut stmt = connection.prepare(
            "SELECT r.reader_user_id, COALESCE(NULLIF(u.display_name, ''), u.username, r.reader_user_id),
                    MIN(r.first_at), MAX(r.last_at), SUM(r.count),
                    (SELECT version FROM page_reads x
                      WHERE x.page_id = r.page_id AND x.reader_user_id = r.reader_user_id
                      ORDER BY x.last_at DESC, x.day DESC LIMIT 1)
             FROM page_reads r LEFT JOIN users u ON u.user_id = r.reader_user_id
             WHERE r.page_id = ?1 AND r.last_at >= ?2
             GROUP BY r.reader_user_id
             ORDER BY MAX(r.last_at) DESC, r.reader_user_id
             LIMIT ?3",
        )?;
        let rows = stmt
            .query_map(
                params![page_id, now - READERS_DAYS * DAY_SECS, MAX_READERS as i64],
                |r| {
                    Ok(ReaderRow {
                        user_id: r.get(0)?,
                        display_name: r.get(1)?,
                        first_at: r.get(2)?,
                        last_at: r.get(3)?,
                        count: r.get(4)?,
                        version: r.get(5)?,
                    })
                },
            )?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(rows)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pages::NewVersion;
    use crate::users::UserRole;

    fn store_with(users: &[&str]) -> SqliteWorkflowStore {
        let store = SqliteWorkflowStore::in_memory().unwrap();
        for u in users {
            store.create_user_with_role(u, u, UserRole::Member).unwrap();
        }
        store
    }

    fn publish(store: &SqliteWorkflowStore, owner: &str) -> String {
        store
            .publish_page_version(&NewVersion {
                owner_user_id: owner,
                space_id: "sp_a",
                path: "r.html",
                kind: "document",
                title: "Report",
                size: None,
                refresh_note: None,
                agent_urn: "urn:vam:agent:x",
                agent_version: "1.0.0",
                thread_id: "th_1",
                manifest_hash: "h1",
                source_manifest: None,
                run_id: "run-1",
                call_id: "call-1",
                bytes_total: 1,
                asset_count: 0,
                clean_report: "[]",
                published_by: None,
                made_from: None,
            })
            .unwrap()
            .page_id
    }

    fn who(user_id: &str) -> Caller<'_> {
        Caller {
            user_id,
            app_key: false,
        }
    }

    fn kind(a: Option<Access>) -> &'static str {
        match a {
            Some(Access::Owner(_)) => "owner",
            Some(Access::Viewer(..)) => "viewer",
            None => "none",
        }
    }

    fn check(store: &SqliteWorkflowStore, user: &str, id: &str) -> &'static str {
        kind(page_access(store, &who(user), id).unwrap())
    }

    /// A small app of `owner` that was published in a workspace and, with `moved`, is in its own
    /// place.
    fn app(store: &SqliteWorkflowStore, owner: &str, moved: bool) -> String {
        app_at(store, owner, 0, moved)
    }

    /// [`app`], the `n`th one of `owner`.
    fn app_at(store: &SqliteWorkflowStore, owner: &str, n: usize, moved: bool) -> String {
        let (path, place) = (format!("apps/{n}/app.blocks"), format!("sp_place{n}"));
        let id = store
            .publish_page_version(&NewVersion {
                owner_user_id: owner,
                space_id: "sp_a",
                path: &path,
                kind: "app",
                title: "Snacks",
                size: None,
                refresh_note: None,
                agent_urn: "urn:vam:agent:x",
                agent_version: "1.0.0",
                thread_id: "th_1",
                manifest_hash: "h1",
                source_manifest: None,
                run_id: "run-1",
                call_id: "call-1",
                bytes_total: 1,
                asset_count: 0,
                clean_report: "[]",
                published_by: None,
                made_from: None,
            })
            .unwrap()
            .page_id;
        if moved {
            let conn = store.pages_conn().unwrap();
            crate::app_place::make_place_in(&conn, &place, owner, &id).unwrap();
            conn.execute(
                "UPDATE pages SET space_id = ?2 WHERE page_id = ?1",
                params![id, place],
            )
            .unwrap();
        }
        id
    }

    fn give(
        store: &SqliteWorkflowStore,
        id: &str,
        audience: &str,
        org_level: Option<Level>,
        people: &[(&str, Option<Level>)],
    ) {
        let to = Audience {
            audience: audience.to_string(),
            org_level,
            people: people
                .iter()
                .map(|(p, l)| (p.to_string(), *l).into())
                .collect(),
        };
        assert!(store.save_page_audience("alice", id, &to).unwrap());
    }

    fn level(store: &SqliteWorkflowStore, user: &str, id: &str) -> &'static str {
        match page_access(store, &who(user), id).unwrap() {
            Some(Access::Owner(_)) => "owner",
            Some(Access::Viewer(_, level)) => level.map_or("viewer", Level::as_str),
            None => "none",
        }
    }

    /// Every notice about a share, oldest first: who, title, and why it was closed.
    fn notices(store: &SqliteWorkflowStore) -> Vec<(String, String, Option<String>)> {
        let conn = store.pages_conn().unwrap();
        let mut stmt = conn
            .prepare(
                "SELECT user_id, title, resolved_reason FROM notifications
                 WHERE kind = 'app.shared' ORDER BY rowid",
            )
            .unwrap();
        let rows = stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)));
        rows.unwrap().collect::<Result<_, _>>().unwrap()
    }

    /// Team-apps TA-R59, TA-R60: who is told, when a notice goes, and that a title of any length
    /// is one line.
    #[test]
    fn a_person_who_gets_a_level_by_name_is_told_once() {
        use Level::{Look, Use};
        let store = store_with(&["alice", "bob", "cat"]);
        let id = app(&store, "alice", true);
        let set_title = format!("Snack\n{}", "s".repeat(100));
        let conn = store.pages_conn().unwrap();
        conn.execute("UPDATE pages SET title = ?1", params![set_title])
            .unwrap();
        drop(conn);
        // Named as in phase 1, without a level.
        give(&store, &id, "users", None, &[("bob", None)]);
        assert!(notices(&store).is_empty());
        give(&store, &id, "org", Some(Look), &[("bob", Some(Look))]);
        let told = notices(&store);
        let title = format!("alice shared Snack {}… with you", "s".repeat(54));
        assert_eq!(told, [("bob".to_string(), title, None)]);
        give(&store, &id, "users", None, &[("bob", Some(Use))]);
        // Dropped from the names and still let in by the company: the notice stays.
        give(&store, &id, "org", Some(Look), &[]);
        assert_eq!(notices(&store), told);
        // Named again: a new one in place of the old one.
        give(&store, &id, "users", None, &[("bob", Some(Use))]);
        let ends: Vec<_> = notices(&store).into_iter().map(|n| n.2).collect();
        assert_eq!(ends, [Some("superseded".to_string()), None]);
        give(&store, &id, "users", None, &[("cat", Some(Use))]);
        let open: Vec<_> = notices(&store)
            .into_iter()
            .filter(|n| n.2.is_none())
            .map(|n| n.0)
            .collect();
        assert_eq!(open, ["cat"]);
    }

    /// Team-apps TA-R52: the list has exactly the apps the check lets in, with the same level, and
    /// its pages are full although apps without access lie between. Team-apps TA-R71: so have the
    /// pinned apps, when every app is pinned.
    #[test]
    fn the_shared_list_and_the_check_agree() {
        use Level::{Look, Use};
        // Audience, the company's level, bob's row (and its level), and whether the app moved.
        type Kind = (&'static str, Option<Level>, Option<Option<Level>>, bool);
        let store = store_with(&["alice", "bob", "carol"]);
        let mut ids = Vec::new();
        let kinds: [Kind; 9] = [
            ("users", None, Some(Some(Use)), true),
            ("users", None, None, true),
            ("org", Some(Look), None, true),
            ("org", Some(Look), Some(Some(Use)), true),
            ("users", None, Some(None), true),
            ("owner", None, None, true),
            ("org", None, None, true),
            ("org", None, Some(Some(Look)), true),
            ("users", None, Some(Some(Use)), false),
        ];
        for (n, (audience, org_level, named, moved)) in kinds.into_iter().enumerate() {
            let id = app_at(&store, "alice", n, moved);
            let people: Vec<(&str, Option<Level>)> =
                named.map(|level| ("bob", level)).into_iter().collect();
            give(&store, &id, audience, org_level, &people);
            ids.push(id);
        }
        assert!(store.pinned_shared_apps(&who("bob")).unwrap().is_empty());
        for user in ["alice", "bob", "carol", "nobody"] {
            for id in &ids {
                // It asks nothing about who may pin, so everyone pins every app here.
                store
                    .pin_shared_app(user, id, &Default::default(), None)
                    .unwrap();
            }
        }
        let agree = |user: &str| {
            let listed = store.list_shared_apps(&who(user), None, 100).unwrap();
            let mut checked = Vec::new();
            for id in ids.iter().rev() {
                if let Some(Access::Viewer(page, Some(level))) =
                    page_access(&store, &who(user), id).unwrap()
                {
                    checked.push((page, level));
                }
            }
            assert_eq!(listed, checked, "{user}");
            let pinned = store.pinned_shared_apps(&who(user)).unwrap();
            let of_pins: std::collections::HashMap<_, _> = checked
                .iter()
                .map(|(page, level)| (page.page_id.clone(), (page.clone(), *level)))
                .collect();
            assert_eq!(pinned, of_pins, "{user}");
            let key = Caller {
                user_id: user,
                app_key: true,
            };
            assert!(store.pinned_shared_apps(&key).unwrap().is_empty());
            let mut paged = Vec::new();
            let mut after = None;
            loop {
                let some = store.list_shared_apps(&who(user), after, 2).unwrap();
                after = some.last().map(|(page, _)| page.seq);
                let last = some.len() < 2;
                paged.extend(some);
                if last {
                    break;
                }
            }
            assert_eq!(paged, checked, "{user}");
            checked.len()
        };
        assert_eq!(agree("bob"), 4);
        assert_eq!(agree("carol"), 2);
        assert_eq!(agree("alice"), 0, "own apps are left out");
        assert_eq!(agree("nobody"), 0);
        store.put_node_org_sharing(false).unwrap();
        assert_eq!(agree("bob"), 3);
        assert_eq!(agree("carol"), 0);
        store.put_node_org_sharing(true).unwrap();
        store.deactivate_user("alice").unwrap();
        assert_eq!(agree("bob"), 4);
        store.deactivate_user("bob").unwrap();
        assert_eq!(agree("bob"), 0);
    }

    /// Team-apps TA-R43: who has no level, and the level of a named person.
    #[test]
    fn an_app_gives_a_level_only_from_its_own_place_to_an_active_person() {
        use Level::{Change, Look, Use};
        let store = store_with(&["alice", "bob", "carol", "gone"]);
        let id = app(&store, "alice", true);
        assert_eq!(level(&store, "alice", &id), "owner");
        assert_eq!(level(&store, "bob", &id), "none");
        for (given, word) in [(Look, "look"), (Use, "use"), (Change, "change")] {
            give(&store, &id, "users", None, &[("bob", Some(given))]);
            assert_eq!(level(&store, "bob", &id), word);
            assert_eq!(level(&store, "carol", &id), "none");
        }
        // A company level is not stored beside `users`, and would not count there.
        give(&store, &id, "users", Some(Use), &[("bob", Some(Look))]);
        assert_eq!(store.page_org_level(&id).unwrap(), None);
        assert_eq!(level(&store, "carol", &id), "none");
        // A row and an `org` of phase 1, without a level.
        give(&store, &id, "users", None, &[("bob", None)]);
        assert_eq!(level(&store, "bob", &id), "none");
        give(&store, &id, "org", None, &[("bob", None)]);
        assert_eq!(level(&store, "bob", &id), "none");
        assert_eq!(level(&store, "carol", &id), "none");
        // A word nobody knows.
        give(&store, &id, "org", Some(Look), &[("bob", Some(Use))]);
        let sql = |sql: &str| store.pages_conn().unwrap().execute(sql, []).unwrap();
        sql("UPDATE page_audience_users SET level = 'approver'");
        sql("UPDATE pages SET org_level = 'all'");
        assert_eq!(level(&store, "bob", &id), "none");
        // An audience of `owner` with rows left behind.
        give(&store, &id, "users", None, &[("bob", Some(Use))]);
        sql("UPDATE pages SET audience = 'owner'");
        assert_eq!(level(&store, "bob", &id), "none");

        // The seeded rows, a `marketplace:` row, an unknown id, an App key, a closed account.
        give(
            &store,
            &id,
            "org",
            Some(Use),
            &[("bob", Some(Use)), ("operator", Some(Change))],
        );
        for refused in [
            OPERATOR_USER_ID,
            LOCAL_USER_ID,
            "marketplace:acme",
            "nobody",
        ] {
            assert_eq!(level(&store, refused, &id), "none", "{refused}");
        }
        let key = Caller {
            user_id: "bob",
            app_key: true,
        };
        assert!(page_access(&store, &key, &id).unwrap().is_none());
        store.deactivate_user("gone").unwrap();
        assert_eq!(level(&store, "gone", &id), "none");

        // An app still in a workspace, whatever is stored on it.
        let store = store_with(&["alice", "bob"]);
        let id = app(&store, "alice", false);
        give(&store, &id, "org", Some(Use), &[("bob", Some(Change))]);
        assert_eq!(level(&store, "bob", &id), "none");
        assert_eq!(level(&store, "alice", &id), "owner");
    }

    /// Team-apps TA-R44, TA-R53: the higher of the two levels; the org switch takes the
    /// company's away and keeps it stored; a closed account of the owner closes a document and
    /// not an app in its place.
    #[test]
    fn the_higher_level_counts_and_the_switch_takes_only_the_companys() {
        use Level::{Change, Look, Use};
        let store = store_with(&["alice", "bob", "carol", "dave"]);
        let id = app(&store, "alice", true);
        let doc = publish(&store, "alice");
        let people = [("bob", Some(Change)), ("dave", Some(Look))];
        give(&store, &id, "org", Some(Use), &people);
        assert_eq!(level(&store, "bob", &id), "change");
        assert_eq!(level(&store, "carol", &id), "use");
        assert_eq!(level(&store, "dave", &id), "use");
        store.put_node_org_sharing(false).unwrap();
        assert_eq!(level(&store, "bob", &id), "change");
        assert_eq!(level(&store, "carol", &id), "none");
        assert_eq!(level(&store, "dave", &id), "look");
        assert_eq!(store.page_org_level(&id).unwrap(), Some(Use));
        store.put_node_org_sharing(true).unwrap();
        assert_eq!(level(&store, "carol", &id), "use");

        store.set_page_audience("alice", &doc, "org", &[]).unwrap();
        assert_eq!(level(&store, "carol", &doc), "viewer");
        store.deactivate_user("alice").unwrap();
        assert_eq!(level(&store, "carol", &doc), "none");
        assert_eq!(level(&store, "carol", &id), "use");
        assert_eq!(level(&store, "bob", &id), "change");
    }

    /// Team-apps TA-R42: a page that is not an app keeps no level and no names beside `org`.
    #[test]
    fn a_document_stores_no_level() {
        use Level::{Change, Use};
        let store = store_with(&["alice", "bob"]);
        let doc = publish(&store, "alice");
        give(&store, &doc, "users", None, &[("bob", Some(Change))]);
        assert_eq!(store.page_audience_people(&doc).unwrap()[0].level, None);
        assert_eq!(level(&store, "bob", &doc), "viewer");
        give(&store, &doc, "org", Some(Use), &[("bob", Some(Change))]);
        assert_eq!(store.page_org_level(&doc).unwrap(), None);
        assert!(store.page_audience_user_ids(&doc).unwrap().is_empty());
        assert_eq!(level(&store, "bob", &doc), "viewer");
    }

    /// Team-apps TA-R43: a database from before the levels opens, and what it shares of an app
    /// gives nobody a level.
    #[test]
    fn a_database_without_levels_opens_and_gives_nobody_one() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("vam.db");
        let (people, company) = {
            let store = SqliteWorkflowStore::open(&path).unwrap();
            for u in ["alice", "bob"] {
                store.create_user_with_role(u, u, UserRole::Member).unwrap();
            }
            let people = app(&store, "alice", true);
            give(&store, &people, "users", None, &[("bob", None)]);
            let company = publish(&store, "alice");
            let conn = store.pages_conn().unwrap();
            conn.execute_batch(&format!(
                "UPDATE pages SET kind = 'app', space_id = 'sp_two', audience = 'org'
                     WHERE page_id = '{company}';
                 ALTER TABLE pages DROP COLUMN org_level;
                 ALTER TABLE page_audience_users DROP COLUMN level;
                 ALTER TABLE page_audience_users DROP COLUMN approver;"
            ))
            .unwrap();
            crate::app_place::make_place_in(&conn, "sp_two", "alice", &company).unwrap();
            (people, company)
        };
        let store = SqliteWorkflowStore::open(&path).unwrap();
        assert_eq!(level(&store, "bob", &people), "none");
        assert_eq!(level(&store, "bob", &company), "none");
        assert_eq!(level(&store, "alice", &people), "owner");
        assert_eq!(store.page_audience_user_ids(&people).unwrap(), vec!["bob"]);
        assert!(store.page_approvers(&people).unwrap().is_empty());
    }

    /// SL-R2, SL-R5, SL-R6: the owner always reads; the others by audience, read fresh each call;
    /// `org` follows the node switch and keeps the stored value.
    #[test]
    fn the_audience_decides_and_a_change_applies_on_the_next_check() {
        let store = store_with(&["alice", "bob", "carol"]);
        let id = publish(&store, "alice");
        assert_eq!(check(&store, "alice", &id), "owner");
        assert_eq!(check(&store, "bob", &id), "none");
        assert_eq!(check(&store, "bob", "pg_nosuchpage00"), "none");
        store
            .set_page_audience("alice", &id, "users", &["bob".into()])
            .unwrap();
        assert_eq!(check(&store, "bob", &id), "viewer");
        assert_eq!(check(&store, "carol", &id), "none");
        store.set_page_audience("alice", &id, "owner", &[]).unwrap();
        assert_eq!(check(&store, "bob", &id), "none");
        store.set_page_audience("alice", &id, "org", &[]).unwrap();
        assert_eq!(check(&store, "carol", &id), "viewer");
        store.put_node_org_sharing(false).unwrap();
        assert_eq!(check(&store, "carol", &id), "none");
        assert_eq!(check(&store, "alice", &id), "owner");
        let stored = store.get_page("alice", &id).unwrap().unwrap();
        assert_eq!(stored.audience, "org");
        store.put_node_org_sharing(true).unwrap();
        assert_eq!(check(&store, "carol", &id), "viewer");
    }

    /// SL-R3 (owner deactivated half): a viewer of a page whose owner is deactivated gets none.
    #[test]
    fn a_deactivated_owner_hides_the_page_from_viewers() {
        let store = store_with(&["alice", "bob"]);
        let id = publish(&store, "alice");
        store.set_page_audience("alice", &id, "org", &[]).unwrap();
        assert_eq!(check(&store, "bob", &id), "viewer");
        store.deactivate_user("alice").unwrap();
        assert_eq!(check(&store, "bob", &id), "none");
    }

    /// SL-R7: a deactivated user, an App key, the seeded `operator` and `local` rows and a
    /// `marketplace:` row never read a shared page, even an `org` one.
    #[test]
    fn deactivated_app_seeded_and_marketplace_callers_are_refused() {
        let store = store_with(&["alice", "bob"]);
        assert!(!is_nameable_user_id("marketplace:acme"));
        let id = publish(&store, "alice");
        store.set_page_audience("alice", &id, "org", &[]).unwrap();
        assert_eq!(check(&store, "bob", &id), "viewer");
        for refused in ["operator", "local", "marketplace:acme", "nobody-at-all"] {
            assert_eq!(check(&store, refused, &id), "none", "{refused}");
        }
        let app = Caller {
            user_id: "bob",
            app_key: true,
        };
        assert!(page_access(&store, &app, &id).unwrap().is_none());
        store.deactivate_user("bob").unwrap();
        assert_eq!(check(&store, "bob", &id), "none");
        // A deactivated name stored in the list does not read either.
        let named = store_with(&["alice", "bob"]);
        let id = publish(&named, "alice");
        named
            .set_page_audience("alice", &id, "users", &["bob".into()])
            .unwrap();
        named.deactivate_user("bob").unwrap();
        assert_eq!(check(&named, "bob", &id), "none");
    }

    /// SL-R13: one row per reader per page per UTC day; the count rises, `first_at` stays and
    /// the version is the last one read.
    #[test]
    fn a_read_adds_one_row_per_reader_per_day() {
        let store = store_with(&["alice", "bob"]);
        let id = publish(&store, "alice");
        let day1 = 1_796_688_000; // 2026-12-08 00:00:00 UTC
        store.record_page_read(&id, "bob", 1, day1 + 10).unwrap();
        store.record_page_read(&id, "bob", 2, day1 + 20).unwrap();
        store
            .record_page_read(&id, "bob", 2, day1 + DAY_SECS + 5)
            .unwrap();
        assert_eq!(utc_day(day1 + 10), "2026-12-08");
        let rows = store.list_page_readers(&id, day1 + DAY_SECS + 6).unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].user_id, "bob");
        assert_eq!(
            (
                rows[0].count,
                rows[0].first_at,
                rows[0].last_at,
                rows[0].version
            ),
            (3, day1 + 10, day1 + DAY_SECS + 5, 2)
        );
        // Older than 90 days drops out of the list.
        let later = day1 + 92 * DAY_SECS;
        assert!(store.list_page_readers(&id, later).unwrap().is_empty());
    }

    /// SL-R15: the sweep deletes read rows older than 90 days and keeps the rest.
    #[test]
    fn vam_orchestrator_read_log_sweep() {
        let store = store_with(&["alice", "bob"]);
        let id = publish(&store, "alice");
        let now = 1_796_688_000 + 100 * DAY_SECS + 50; // 100 days after 2026-12-08
        for ago in [0, 89, 90, 91, 99] {
            store
                .record_page_read(&id, "bob", 1, now - ago * DAY_SECS)
                .unwrap();
        }
        let days = |store: &SqliteWorkflowStore| -> i64 {
            store
                .pages_conn()
                .unwrap()
                .query_row("SELECT COUNT(*) FROM page_reads", [], |r| r.get(0))
                .unwrap()
        };
        assert_eq!(days(&store), 5);
        // Days 91 and 99 ago go; 0, 89 and the 90th day (the edge) stay.
        assert_eq!(store.prune_page_reads(now).unwrap(), 2);
        assert_eq!(days(&store), 3);
        // Nothing left to delete, and an empty log is fine.
        assert_eq!(store.prune_page_reads(now).unwrap(), 0);
        // Later the older rows go too.
        assert_eq!(store.prune_page_reads(now + 365 * DAY_SECS).unwrap(), 3);
        assert_eq!(days(&store), 0);
    }

    /// SL-R14: a read log write that fails is logged and nothing else; the check still answers.
    #[test]
    fn vam_orchestrator_read_log_failure_does_not_fail_read() {
        let store = store_with(&["alice", "bob"]);
        let id = publish(&store, "alice");
        store.set_page_audience("alice", &id, "org", &[]).unwrap();
        store
            .pages_conn()
            .unwrap()
            .execute("DROP TABLE page_reads", [])
            .unwrap();
        assert!(store.record_page_read(&id, "bob", 1, 1).is_err());
        store.log_page_read(&id, "bob", 1);
        assert_eq!(check(&store, "bob", &id), "viewer");
    }

    /// SL-R38: a PUT drops a stored name that was deactivated since.
    #[test]
    fn a_put_drops_deactivated_names() {
        let store = store_with(&["alice", "bob", "carol"]);
        let id = publish(&store, "alice");
        store
            .set_page_audience("alice", &id, "users", &["bob".into(), "carol".into()])
            .unwrap();
        store.deactivate_user("bob").unwrap();
        assert_eq!(
            store.page_audience_user_ids(&id).unwrap(),
            vec!["bob", "carol"]
        );
        store
            .set_page_audience("alice", &id, "users", &["carol".into()])
            .unwrap();
        assert_eq!(store.page_audience_user_ids(&id).unwrap(), vec!["carol"]);
    }

    /// SL-R21: who may be named.
    #[test]
    fn who_may_be_named() {
        let store = store_with(&["alice", "bob", "gone"]);
        store.deactivate_user("gone").unwrap();
        let problem = |ids: &[&str]| {
            let ids: Vec<String> = ids.iter().map(|s| s.to_string()).collect();
            store.audience_user_problem("alice", &ids).unwrap()
        };
        assert!(problem(&["bob"]).is_none());
        for bad in [
            "alice",
            "gone",
            "operator",
            "local",
            "marketplace:x",
            "usr_none",
        ] {
            assert!(problem(&["bob", bad]).is_some(), "{bad}");
        }
    }
}
