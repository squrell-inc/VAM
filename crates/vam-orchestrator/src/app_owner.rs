//! Passing a shared app on to a new owner (team-apps TA-R200 to TA-R209).
//!
//! An app's owner is named in three places: its page, its own place and its data. One commit
//! changes all three and the sharing, after the app's data is saved and its machine put away. So a
//! stop at any moment leaves the app with one owner: the old one until the commit, the new one
//! after it.
//!
//! The order of locks is that of a share (`app_move.rs`): the page's audience order, then the
//! place held for one alone, then the store. Whoever waited behind it reads the owner again.

use std::path::PathBuf;
use std::sync::Arc;

use rusqlite::{params, Connection, OptionalExtension};
use serde_json::{json, Value};
use tokio::time::Instant;

use crate::app_events::{add_event_in, last_event_in, OWNER};
use crate::app_retention::removing::space_is_going_in;
use crate::data_sets::pressing::DELETING;
use crate::error::OrchestratorError;
use crate::page_data::turn::{blocking, detached, Changes, EndAppSession, LET_GO};
use crate::page_data::Refusal;
use crate::page_share::{
    is_active_user, is_nameable_user_id, now_secs, page_access_in, shared_with_anyone_in, Caller,
};
use crate::pages::{page_from_row, PageRow, PAGE_COLUMNS};
use crate::users::{UserRole, LOCAL_USER_ID, OPERATOR_USER_ID};
use crate::workflow::SqliteWorkflowStore;

#[cfg(test)]
mod tests;

/// Who asks to pass a page on, and to whom.
#[derive(Debug, Clone)]
pub(crate) struct PassOn {
    pub page_id: String,
    /// The person who asks.
    pub by: String,
    /// The new owner.
    pub to: String,
    /// The person who asks holds `users:admin`. It counts only while the owner's account is
    /// closed.
    pub admin: bool,
}

/// Why an app was not passed on. Nothing has changed then.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum NotPassed {
    /// The new owner doesn't exist, is closed, or is one of VAM's own accounts.
    PersonNotActive,
    /// No such page for the person who asks.
    NotFound,
    /// The person has a level on the app and is not its owner.
    OwnerOnly,
    /// The new owner is the owner already.
    OwnerAlready,
    /// No small app.
    NotAnApp,
    /// The app is still in a workspace, or, for an admin, nobody but its closed owner has it.
    NotShared,
    /// It was in use for too long.
    Busy,
    /// The data can't be used or saved now, or a delete has begun, in a word of the API.
    Unavailable(&'static str),
    /// VAM's own database or files could not be read or written.
    Storage,
}

impl From<OrchestratorError> for NotPassed {
    fn from(e: OrchestratorError) -> Self {
        Refusal::from(e).into()
    }
}

impl From<rusqlite::Error> for NotPassed {
    fn from(e: rusqlite::Error) -> Self {
        OrchestratorError::from(e).into()
    }
}

/// What holding the app's place, or reading the store, refused.
impl From<Refusal> for NotPassed {
    fn from(refusal: Refusal) -> Self {
        match refusal {
            Refusal::NotFound => NotPassed::NotFound,
            Refusal::Busy | Refusal::InUse(_) => NotPassed::Busy,
            Refusal::Unavailable(why) | Refusal::NotSaved(why) => NotPassed::Unavailable(why),
            Refusal::VersionGone | Refusal::Storage => NotPassed::Storage,
        }
    }
}

/// The moments of a change of owner that a test can watch, or stop it at.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum PassStep {
    /// The place is held, the data is saved and the machine is away. Nothing is written yet.
    Held,
    /// The commit is about to be written. `false` stands for a commit that failed.
    Commit,
    /// The commit is written. `false` stands for an answer that says it may not be.
    Committed,
}

/// `false` stops the change there, as a failure or a stop of VAM would.
pub(crate) type Watch = Arc<dyn Fn(PassStep) -> bool + Send + Sync>;

/// Whether the account is closed. One of VAM's own without a row is not.
fn is_closed(conn: &Connection, user_id: &str) -> rusqlite::Result<bool> {
    conn.query_row(
        "SELECT EXISTS (SELECT 1 FROM users WHERE user_id = ?1 AND deactivated_at IS NOT NULL)",
        params![user_id],
        |r| r.get(0),
    )
}

/// Whether the account of somebody who asked with `users:admin` still gives it. The key or session
/// said so when the request came, and the request may have waited since. One of VAM's own without
/// an account has nothing to lose.
fn still_admin(conn: &Connection, user_id: &str) -> rusqlite::Result<bool> {
    let account: Option<(String, Option<i64>)> = conn
        .query_row(
            "SELECT role, deactivated_at FROM users WHERE user_id = ?1",
            params![user_id],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?;
    Ok(account.is_none_or(|(role, closed)| {
        let scopes = |role| crate::keys::default_scopes_for_role(role);
        closed.is_none()
            && UserRole::parse(&role).is_ok_and(|role| {
                scopes(role)
                    .iter()
                    .any(|s| s == crate::keys::USERS_ADMIN_SCOPE)
            })
    }))
}

fn page_of(conn: &Connection, page_id: &str) -> rusqlite::Result<Option<PageRow>> {
    let sql = format!("SELECT {PAGE_COLUMNS} FROM pages WHERE page_id = ?1");
    conn.query_row(&sql, [page_id], page_from_row).optional()
}

/// The page, when the last change of its owner was this very request: by this person, to that one,
/// who still has it (TA-R207).
fn repeated(conn: &Connection, ask: &PassOn) -> Result<Option<PageRow>, NotPassed> {
    let Some((by, detail)) = last_event_in(conn, &ask.page_id, OWNER)? else {
        return Ok(None);
    };
    let detail: Value = serde_json::from_str(&detail).unwrap_or_default();
    if by != crate::owner::resolved_owner(&ask.by) || detail["to"] != ask.to.as_str() {
        return Ok(None);
    }
    let page = page_of(conn, &ask.page_id)?;
    Ok(page.filter(|page| page.owner_user_id == ask.to))
}

/// [`repeated`], on disk before anyone hears so: the first answer may have been lost because the
/// database could not say that the change was written.
fn said_again(store: &SqliteWorkflowStore, ask: &PassOn) -> Result<Option<PageRow>, NotPassed> {
    let page = repeated(&*store.pages_conn()?, ask)?;
    if page.is_some() {
        store.durably::<()>(|_| Ok(()))?;
    }
    Ok(page)
}

/// Every rule for passing a page on, in the order of TA-R200, on what the database says now.
/// "Is the owner already" comes after access, so that a stranger learns nothing from it. Gives the
/// page.
pub(crate) fn may_pass_on(conn: &Connection, ask: &PassOn) -> Result<PageRow, NotPassed> {
    if !is_nameable_user_id(&ask.to) || !is_active_user(conn, &ask.to)? {
        return Err(NotPassed::PersonNotActive);
    }
    let by = crate::owner::resolved_owner(&ask.by);
    let Some(page) = page_of(conn, &ask.page_id)? else {
        return Err(NotPassed::NotFound);
    };
    let closed = is_closed(conn, &page.owner_user_id)?;
    let is_owner = by == page.owner_user_id && !closed;
    let as_admin = !is_owner && ask.admin && closed && page.kind == "app" && still_admin(conn, by)?;
    if !is_owner && !as_admin {
        let caller = Caller {
            user_id: by,
            app_key: false,
        };
        // The owner whose account is closed is nobody to the page.
        let reads =
            by != page.owner_user_id && page_access_in(conn, &caller, &ask.page_id)?.is_some();
        return Err(match reads {
            true => NotPassed::OwnerOnly,
            false => NotPassed::NotFound,
        });
    }
    if ask.to == page.owner_user_id {
        return Err(NotPassed::OwnerAlready);
    }
    if page.kind != "app" || !vam_spec::small_app::is_small_app(&page.path) {
        return Err(NotPassed::NotAnApp);
    }
    let place_of = crate::app_place::page_of_place_in(conn, &page.space_id)?;
    if place_of.as_deref() != Some(page.page_id.as_str()) {
        return Err(NotPassed::NotShared);
    }
    if as_admin && !shared_with_anyone_in(conn, &page.page_id)? {
        return Err(NotPassed::NotShared);
    }
    let deleting: bool = conn.query_row(
        "SELECT EXISTS (SELECT 1 FROM data_removals WHERE page_id = ?1
             AND state = 'started' AND kind IN ('data', 'app'))",
        [&page.page_id],
        |r| r.get(0),
    )?;
    if deleting || space_is_going_in(conn, &page.space_id)? {
        return Err(NotPassed::Unavailable(DELETING));
    }
    Ok(page)
}

impl<E: EndAppSession + Clone> Changes<E> {
    /// Passes a shared app on to a new owner and gives the page as it is then. It takes its turn
    /// after the shares of the page and after what runs in the app, saves the data, puts the
    /// machine away and writes one commit (TA-R201). The change goes on when the caller hangs up.
    /// The same request again gives the page and writes nothing (TA-R207).
    pub(crate) async fn pass_on(&self, ask: PassOn) -> Result<PageRow, NotPassed> {
        self.pass_on_watched(ask, Arc::new(|_| true)).await
    }

    pub(crate) async fn pass_on_watched(
        &self,
        ask: PassOn,
        watch: Watch,
    ) -> Result<PageRow, NotPassed> {
        let me = self.clone();
        let work = async move {
            let deadline = Instant::now() + LET_GO;
            let _turn = me.store.audience_order.turn(&ask.page_id).await;
            // Before any rule: the same request again, also one that waited behind the first.
            let (store, again) = (me.store.clone(), ask.clone());
            if let Some(page) = blocking(move || Ok(said_again(&store, &again))).await?? {
                return Ok(page);
            }
            // Refused before anybody's machine is touched.
            let page = may_pass_on(&*me.store.pages_conn()?, &ask)?;
            let held = me
                .hold_for_move(&page.space_id, &page.page_id, deadline)
                .await;
            let write = move || match held {
                Ok(_held) => write(&me.store, &ask, &page, &watch),
                // The page may be gone meanwhile: that is what to say then.
                Err(refusal) => {
                    may_pass_on(&*me.store.pages_conn()?, &ask)?;
                    Err(refusal.into())
                }
            };
            blocking(move || Ok(write())).await?
        };
        detached(async move { Ok(work.await) }).await?
    }
}

/// Writes the commit and removes what the old owner's sleeping machines left. When the database
/// answers an error, who owns the page says what happened.
fn write(
    store: &SqliteWorkflowStore,
    ask: &PassOn,
    page: &PageRow,
    watch: &Watch,
) -> Result<PageRow, NotPassed> {
    if !watch(PassStep::Held) || store.is_degraded() {
        return Err(NotPassed::Storage);
    }
    let written = match watch(PassStep::Commit) {
        true => store.durably(|conn| {
            let tx = conn.transaction()?;
            let done = in_the_commit(&tx, ask, &page.owner_user_id);
            if done.is_ok() {
                tx.commit()?;
            }
            Ok(done)
        }),
        false => Err(OrchestratorError::StorageUnavailable),
    };
    let written = match written {
        Ok(_) if !watch(PassStep::Committed) => Err(OrchestratorError::StorageUnavailable),
        written => written,
    };
    let now = || -> Result<PageRow, NotPassed> {
        let now = store.get_page_any_owner(&ask.page_id)?;
        now.ok_or(NotPassed::Storage)
    };
    let slept = match written {
        Ok(done) => done?,
        Err(e) => {
            tracing::error!(page = %ask.page_id, "a change of owner answered an error: {e}");
            if now()?.owner_user_id != ask.to {
                return Err(NotPassed::Storage);
            }
            // It is the new owner's: forced to disk before anyone hears so.
            store.durably::<()>(|_| Ok(()))?;
            Vec::new()
        }
    };
    for dir in &slept {
        crate::suspend::remove_taken(dir);
    }
    now()
}

/// The one commit. It looks again at all that could have changed, and answers the folders of the
/// place's sleeping machines, which must not wake for the new owner.
fn in_the_commit(tx: &Connection, ask: &PassOn, from: &str) -> Result<Vec<PathBuf>, NotPassed> {
    let page = may_pass_on(tx, ask)?;
    if page.owner_user_id != from {
        return Err(NotPassed::Busy);
    }
    let (id, to) = (page.page_id.as_str(), ask.to.as_str());
    let by = crate::owner::resolved_owner(&ask.by);
    // An old owner whose account is open keeps "change" (TA-R202). One of VAM's own accounts has
    // no level, ever.
    let stays = is_nameable_user_id(from) && !is_closed(tx, from)?;
    let now = now_secs();
    // An app that only its owner had is then shared with the old owner.
    tx.execute(
        "UPDATE pages SET owner_user_id = ?2, audience_updated_at = ?3,
             audience = CASE WHEN audience = 'owner' AND ?4 THEN 'users' ELSE audience END
         WHERE page_id = ?1",
        params![id, to, now, stays],
    )?;
    tx.execute(
        "UPDATE spaces SET owner_user_id = ?2 WHERE space_id = ?1",
        params![page.space_id, to],
    )?;
    tx.execute(
        "UPDATE data_sets SET owner_user_id = ?2 WHERE page_id = ?1",
        params![id, to],
    )?;
    tx.execute(
        "DELETE FROM page_audience_users WHERE page_id = ?1 AND user_id IN (?2, ?3)",
        params![id, to, from],
    )?;
    if stays {
        tx.execute(
            "INSERT INTO page_audience_users (page_id, user_id, added_at, level)
             VALUES (?1, ?2, ?3, 'change')",
            params![id, from, now],
        )?;
    }
    let detail = json!({ "from": from, "to": to, "asAdmin": by != from });
    add_event_in(tx, id, by, OWNER, &detail)?;
    crate::app_values::forget_told_in(tx, id)?;
    crate::app_values::forget_of_in(tx, id, from)?;
    crate::notifications::record_app_passed_on(tx, id, by, to)?;
    Ok(crate::suspend::take_rows_of_space(tx, &page.space_id)?)
}

impl SqliteWorkflowStore {
    /// The apps of this person that are shared with anyone now, as an admin who closed the account
    /// is told them: the title and how many have it, and nothing of the data (TA-R208).
    pub(crate) fn shared_apps_of(&self, user_id: &str) -> Result<Vec<Value>, OrchestratorError> {
        let conn = self.pages_conn()?;
        let company_on = crate::node_sharing::settings_on(&conn)?.org_sharing;
        let mut apps = conn.prepare(
            "SELECT p.page_id, p.title,
                 ?2 AND p.audience = 'org' AND IFNULL(p.org_level, '') IN ('look', 'use', 'change'),
                 (SELECT COUNT(*) FROM page_audience_users a
                      JOIN users u ON u.user_id = a.user_id AND u.deactivated_at IS NULL
                  WHERE a.page_id = p.page_id AND a.level IN ('look', 'use', 'change')
                      AND u.user_id <> p.owner_user_id AND u.user_id NOT IN (?3, ?4)
                      AND u.user_id NOT LIKE 'marketplace:%')
             FROM pages p WHERE p.owner_user_id = ?1 AND p.kind = 'app'
             ORDER BY p.title, p.page_id",
        )?;
        let apps = apps.query_map(
            params![user_id, company_on, OPERATOR_USER_ID, LOCAL_USER_ID],
            |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, bool>(2)?,
                    r.get::<_, i64>(3)?,
                ))
            },
        )?;
        let mut shared = Vec::new();
        for app in apps {
            let (page_id, title, whole_company, people) = app?;
            if shared_with_anyone_in(&conn, &page_id)? {
                shared.push(json!({
                    "pageId": page_id,
                    "title": title,
                    "people": people,
                    "wholeCompany": whole_company,
                }));
            }
        }
        Ok(shared)
    }
}
