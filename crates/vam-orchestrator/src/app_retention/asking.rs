//! What a person asks for with `DELETE /v1/apps/{id}/spaces/{space}` (DS-R432 to R435, DS-R445,
//! DS-R446).

use std::future::Future;

use serde_json::json;

use super::removing::{Removed, Remover, Stopped, Why};
use super::{not_found, space_blocked_in};
use crate::data_sets::pressing::DELETING;
use crate::data_sets::removals::{Asker, SpaceMark};
use crate::data_sets::Reason;
use crate::error::OrchestratorError;
use crate::page_calls::Reply;
use crate::page_data::turn::{in_use, Changes, EndAppSession};
use crate::page_data::Refusal;
use crate::workflow::SqliteWorkflowStore;

/// What becomes of the apps with data.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AppData {
    Keep,
    Delete,
}

/// Why a workspace was not deleted or emptied.
#[derive(Debug)]
pub enum NotRemoved {
    /// As before there was app data: not found, not allowed, still in use.
    Error(OrchestratorError),
    BadChoice,
    InUse(Refusal),
    /// It has this many apps with data, and the caller must say what becomes of them.
    ChoiceNeeded(usize),
    /// A delete has begun, which only `delete` finishes. These apps are gone.
    DeleteBegun(Vec<String>),
    Stopped(Stopped),
}

impl From<OrchestratorError> for NotRemoved {
    fn from(e: OrchestratorError) -> Self {
        NotRemoved::Error(e)
    }
}

impl NotRemoved {
    /// The answer. An error comes back for the caller to answer as every route does.
    pub fn reply(
        self,
        store: &SqliteWorkflowStore,
        caller: &str,
    ) -> Result<Reply, OrchestratorError> {
        Ok(match self {
            NotRemoved::Error(e) => return Err(e),
            NotRemoved::BadChoice => Reply::error(
                400,
                "InvalidArgument",
                "input_invalid",
                "appData must be keep or delete",
            )
            .with("field", json!("appData")),
            NotRemoved::InUse(refusal) => refusal.reply(store, caller),
            NotRemoved::ChoiceNeeded(apps) => {
                let what = match apps {
                    1 => "an app with data".to_string(),
                    n => format!("{n} apps with data"),
                };
                Reply::error(
                    409,
                    "Aborted",
                    "app_data_choice_needed",
                    format!(
                        "this workspace has {what}; send appData=keep to keep the apps and their \
                         data, or appData=delete to delete them too"
                    ),
                )
                .with("apps", json!(apps))
                .with("choices", json!(["keep", "delete"]))
            }
            NotRemoved::DeleteBegun(gone) => Reply::error(
                409,
                "Aborted",
                "app_data_delete_begun",
                "deleting this workspace with its apps has begun; send appData=delete to finish it",
            )
            .with("deletedPageIds", json!(gone)),
            NotRemoved::Stopped(stopped) => stopped.reply(),
        })
    }
}

impl Stopped {
    fn reply(&self) -> Reply {
        let failed = match &self.why {
            Why::App { page_id, .. } | Why::CannotKeep { page_id, .. } => Some(page_id),
            _ => None,
        };
        let failed = json!(failed);
        let unavailable = |status, text: &str, reason: &str| {
            Reply::error(status, "Unavailable", "app_data_unavailable", text)
                .with("reason", json!(reason))
        };
        let reply = if self.late {
            unavailable(
                503,
                "the workspace could not be removed completely; it is closed, and VAM tries again \
                 by itself",
                DELETING,
            )
        } else {
            match &self.why {
                Why::InUse => {
                    return Reply::error(409, "Aborted", "app_busy", in_use_as_before().to_string())
                }
                Why::CannotKeep { reason, .. } => {
                    let text = "an app's data can't be moved or read, so the workspace was not \
                                emptied and nothing was removed";
                    return Reply::error(409, "Aborted", "app_data_unavailable", text)
                        .with("reason", json!(reason))
                        .with("failedPageId", failed);
                }
                Why::Workspace(Refusal::NotFound) => {
                    return Reply::error(404, "NotFound", "space_not_found", "space not found")
                }
                Why::App { refusal, .. } | Why::Workspace(refusal) => {
                    let text = "the workspace was not deleted, because something in it could not \
                                be; try again";
                    match refusal {
                        Refusal::NotSaved(reason) => {
                            Reply::error(503, "Unavailable", "app_data_not_saved", text)
                                .with("reason", json!(reason))
                        }
                        Refusal::Unavailable(reason) => unavailable(503, text, reason),
                        Refusal::Busy => unavailable(503, text, Reason::Busy.as_str()),
                        _ => unavailable(503, text, Reason::StorageFailed.as_str()),
                    }
                }
            }
        };
        reply
            .with("deletedPageIds", json!(self.deleted))
            .with("failedPageId", failed)
    }
}

fn in_use_as_before() -> OrchestratorError {
    OrchestratorError::Conflict("a run is still live on this Space; stop it first".into())
}

/// A workspace that the caller may remove.
enum Found {
    Space,
    /// Its removal has begun. The row may be gone.
    Begun(Box<SpaceMark>),
}

/// A request to remove a workspace.
#[derive(Debug, Clone)]
pub struct Request {
    pub owner: String,
    pub app_id: String,
    pub space_id: String,
    /// The `appData` of the caller.
    pub app_data: Option<String>,
}

impl SqliteWorkflowStore {
    /// The Space of a shared App of this owner (404 for any other).
    fn find_to_remove(&self, ask: &Request) -> Result<Found, OrchestratorError> {
        let mark = self.started_space_mark(&ask.space_id)?;
        let conn = self.spaces_conn()?;
        let app = crate::apps::get_app_in(&conn, &ask.owner, &ask.app_id, false)?;
        if app.kind != "shared" {
            return Err(OrchestratorError::InvalidContract(
                "only a shared App's Spaces are erased here; a personal Space has its own rules"
                    .into(),
            ));
        }
        if let Some(mark) = mark {
            let owner = crate::owner::resolved_owner(&ask.owner);
            let own = crate::owner::resolved_owner(&mark.owner_user_id) == owner;
            return match own && mark.facts.app_id == ask.app_id {
                true => Ok(Found::Begun(Box::new(mark))),
                false => Err(not_found()),
            };
        }
        let row = crate::spaces::get_space_in(&conn, &ask.owner, &ask.space_id);
        match row.map_err(|_| not_found())?.app_id.as_deref() == Some(&ask.app_id) {
            true => Ok(Found::Space),
            false => Err(not_found()),
        }
    }
}

impl<E: EndAppSession + Clone> Changes<E> {
    /// Deletes a workspace, or empties it when its apps with data should stay. It goes on when the
    /// caller hangs up.
    pub async fn remove_space(&self, ask: Request) -> Result<Removed, NotRemoved> {
        let me = self.clone();
        detached(async move { me.remove_space_now(ask).await }).await
    }

    async fn remove_space_now(self, ask: Request) -> Result<Removed, NotRemoved> {
        let found = {
            let (me, ask) = (self.clone(), ask.clone());
            blocking(move || Ok(me.store.find_to_remove(&ask)?)).await?
        };
        let choice = match ask.app_data.as_deref() {
            None => None,
            Some("keep") => Some(AppData::Keep),
            Some("delete") => Some(AppData::Delete),
            Some(_) => return Err(NotRemoved::BadChoice),
        };
        if let Found::Begun(mark) = found {
            let (me, space) = (self.clone(), ask.space_id.clone());
            blocking(move || {
                let remover = Remover::new(&me.store, &me.layout);
                match (mark.is_workspace(), choice) {
                    (true, Some(AppData::Delete)) | (false, Some(_)) => Ok(()),
                    (true, _) => Err(NotRemoved::DeleteBegun(remover.deleted_apps(&mark))),
                    (false, None) => match remover.apps_with_data(&space)? {
                        0 => Ok(()),
                        apps => Err(NotRemoved::ChoiceNeeded(apps)),
                    },
                }
            })
            .await?;
        } else {
            let (me, ask) = (self.clone(), ask.clone());
            blocking(move || me.may_begin(&ask.space_id, choice)).await?;
        }
        let held = self.hold(&ask.space_id, None).await;
        let held = held.map_err(NotRemoved::InUse)?;
        blocking(move || {
            let _held = held;
            self.remove_held(&ask, choice)
        })
        .await
    }

    /// Looks who is in the way before anyone is disturbed (DS-R433).
    fn may_begin(&self, space_id: &str, choice: Option<AppData>) -> Result<(), NotRemoved> {
        let apps = Remover::new(&self.store, &self.layout).apps_with_data(space_id)?;
        if apps == 0 {
            // A held lock means a machine may still write there, an app's idle one too.
            let holder = vam_storage::read_workspace_lock_holder(&self.layout, space_id);
            if !matches!(holder, Ok(None)) {
                return Err(NotRemoved::Error(OrchestratorError::Conflict(
                    "the Space's workspace is still in use; try again in a moment".into(),
                )));
            }
            if space_blocked_in(&*self.store.spaces_conn()?, space_id)? {
                return Err(NotRemoved::Error(in_use_as_before()));
            }
            return Ok(());
        }
        if let Some(in_use) = in_use(&self.store, &self.layout, space_id)? {
            return Err(NotRemoved::InUse(Refusal::InUse(in_use)));
        }
        match choice {
            Some(_) => Ok(()),
            None => Err(NotRemoved::ChoiceNeeded(apps)),
        }
    }

    /// The work itself, in a workspace that is held. All is read again: another call may have done
    /// it, or taken its mark back.
    fn remove_held(&self, ask: &Request, choice: Option<AppData>) -> Result<Removed, NotRemoved> {
        let space = ask.space_id.as_str();
        let remover = Remover::new(&self.store, &self.layout);
        if let Some(mark) = self.store.started_space_mark(space)? {
            if mark.is_workspace() && choice != Some(AppData::Delete) {
                return Err(NotRemoved::DeleteBegun(remover.deleted_apps(&mark)));
            }
            let done = remover.finish(space).map_err(NotRemoved::Stopped)?;
            self.store.leave_alone_until(space, None);
            match done {
                Some(removed) if mark.is_workspace() || choice == Some(AppData::Keep) => {
                    return Ok(removed)
                }
                _ => {}
            }
        }
        if self.store.find_to_remove(ask).is_err() {
            let gone = self.store.space_marks_of(space)?;
            return match gone.iter().any(|mark| mark.is_workspace() && mark.done) {
                true => Ok(Removed::Deleted),
                false => Err(NotRemoved::Error(not_found())),
            };
        }
        let asker = Asker {
            user_id: crate::owner::resolved_owner(&ask.owner).to_string(),
            as_admin: false,
        };
        let apps = remover.apps_with_data(space)?;
        let removed = match choice {
            _ if apps == 0 => remover.delete(space, &ask.owner, &asker, ""),
            Some(AppData::Delete) => remover.delete(space, &ask.owner, &asker, ""),
            Some(AppData::Keep) => remover.empty(space, &ask.owner, &asker, ""),
            None => return Err(NotRemoved::ChoiceNeeded(apps)),
        };
        removed.map_err(|stopped| match stopped.why {
            Why::InUse => NotRemoved::Error(in_use_as_before()),
            _ => NotRemoved::Stopped(stopped),
        })
    }
}

/// Runs work to its end, also when the caller is gone.
async fn detached<T: Send + 'static>(
    work: impl Future<Output = Result<T, NotRemoved>> + Send + 'static,
) -> Result<T, NotRemoved> {
    tokio::spawn(work).await.unwrap_or_else(|e| {
        tracing::error!("removing a workspace stopped before its end: {e}");
        Err(NotRemoved::Error(OrchestratorError::StorageUnavailable))
    })
}

async fn blocking<T: Send + 'static>(
    work: impl FnOnce() -> Result<T, NotRemoved> + Send + 'static,
) -> Result<T, NotRemoved> {
    tokio::task::spawn_blocking(work).await.unwrap_or_else(|e| {
        tracing::error!("removing a workspace stopped before its end: {e}");
        Err(NotRemoved::Error(OrchestratorError::StorageUnavailable))
    })
}
