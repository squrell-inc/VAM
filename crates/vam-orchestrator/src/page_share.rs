//! Share links (design `pages-share-links.md`, spec `share-links/1-share-links.md`): who may read
//! a page, the audience the owner sets, and the log of who opened it.
//!
//! [`page_access`] is the one check behind `GET /v1/pages/{id}` and the asset route. It reads the
//! page, the audience and the org switch from the store on every call and keeps nothing, so a
//! change applies on the next read (SL-R5). Every refusal is `None`, which the routes answer
//! exactly as a missing page (SL-R3).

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

/// What the check decided for a caller who may read the page.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Access {
    Owner(PageRow),
    Viewer(PageRow),
}

/// A user the audience may name or that may read as a viewer: never the seeded `operator` or
/// `local` rows nor a `marketplace:` row.
pub fn is_nameable_user_id(user_id: &str) -> bool {
    user_id != OPERATOR_USER_ID && user_id != LOCAL_USER_ID && !user_id.starts_with("marketplace:")
}

fn is_active_user(connection: &Connection, user_id: &str) -> Result<bool, OrchestratorError> {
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
/// - Anyone else is a viewer only when the owner is an active user, the caller is an active user
///   that is not the seeded `operator`/`local` or a `marketplace:` row and not an App key, and the
///   audience lets them in: `users` with a `page_audience_users` row, or `org` while `orgSharing`
///   is on. With `orgSharing` off an `org` page reads as `owner` (the stored value is kept).
pub fn page_access(
    store: &SqliteWorkflowStore,
    caller: &Caller<'_>,
    page_id: &str,
) -> Result<Option<Access>, OrchestratorError> {
    let connection = store.pages_conn()?;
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
    if !is_nameable_user_id(reader) || !is_active_user(&connection, reader)? {
        return Ok(None);
    }
    if !is_active_user(&connection, &page.owner_user_id)? {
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
        "org" => crate::node_sharing::settings_on(&connection)?.org_sharing,
        _ => false,
    };
    Ok(allowed.then_some(Access::Viewer(page)))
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

/// The writes of [`SqliteWorkflowStore::set_page_audience`] in a transaction of the caller, for
/// the move that stores the audience in its own step (team-apps TA-R6).
pub(crate) fn set_page_audience_in(
    tx: &rusqlite::Connection,
    owner: &str,
    page_id: &str,
    audience: &str,
    user_ids: &[String],
) -> Result<bool, OrchestratorError> {
    let now = now_secs();
    let changed = tx.execute(
        "UPDATE pages SET audience = ?3, audience_updated_at = ?4
         WHERE page_id = ?1 AND owner_user_id = ?2",
        params![page_id, crate::owner::resolved_owner(owner), audience, now],
    )?;
    if changed == 0 {
        return Ok(false);
    }
    tx.execute(
        "DELETE FROM page_audience_users WHERE page_id = ?1",
        params![page_id],
    )?;
    if audience == "users" {
        for id in user_ids {
            tx.execute(
                "INSERT OR IGNORE INTO page_audience_users (page_id, user_id, added_at)
                 VALUES (?1, ?2, ?3)",
                params![page_id, id, now],
            )?;
        }
    }
    tx.execute(
        "DELETE FROM page_audience_users WHERE page_id = ?1 AND user_id IN
            (SELECT user_id FROM users WHERE deactivated_at IS NOT NULL)",
        params![page_id],
    )?;
    Ok(true)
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
    /// `audience_updated_at`, and the named rows replaced by `user_ids` (none for `owner` and
    /// `org`). A stored row for a user deactivated since is dropped too (SL-R38). `false` when
    /// `owner` does not own the page.
    pub fn set_page_audience(
        &self,
        owner: &str,
        page_id: &str,
        audience: &str,
        user_ids: &[String],
    ) -> Result<bool, OrchestratorError> {
        let mut connection = self.pages_conn()?;
        let tx = connection.transaction()?;
        if !set_page_audience_in(&tx, owner, page_id, audience, user_ids)? {
            return Ok(false);
        }
        tx.commit()?;
        Ok(true)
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
            "SELECT u.user_id, u.username, u.display_name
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
            Some(Access::Viewer(_)) => "viewer",
            None => "none",
        }
    }

    fn check(store: &SqliteWorkflowStore, user: &str, id: &str) -> &'static str {
        kind(page_access(store, &who(user), id).unwrap())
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
