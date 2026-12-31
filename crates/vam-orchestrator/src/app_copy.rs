//! Taking a copy of a shared app (team-apps TA-R130 to TA-R134): the files of its newest version
//! go into a new folder of the workspace of the person whose agent asked, and the folder is
//! linked to the app. Only the published files are sent, never the app's data, and only to the
//! machine of the agent's own live run.
//!
//! The link is written as "being made" before the files are sent, so that a copy whose end VAM
//! never learned can't be published as a private second app.

use std::time::Duration;

use prost_types::value::Kind;
use prost_types::Struct;
use serde_json::json;
use vam_spec::app_files;
use vam_spec::v1::{NewFolderFile, PutNewFolderRequest};

use crate::app_place::Link;
use crate::driver::{self, PutFolderCallError};
use crate::page_calls::Reply;
use crate::page_share::Level;
use crate::pages::{PageFilter, PageRow};
use crate::use_app::answer::Answer;
use crate::use_app::press::{own_machine, Call};
use crate::use_app::shared::{self, Asker, NO_SUCH_APP};
use crate::use_app::{layout, refused, reply_fault, Place, Published};
use crate::workflow::SqliteWorkflowStore;

/// What a refused call for a copy says (TA-R132).
pub(crate) const NOTHING_COPIED: &str = "nothing was copied";
/// VAM sent the files and never learned whether they arrived.
const MAY_BE_THERE: &str = "the folder may be there; take a new copy";
const NEW_IMAGE: &str = "this node needs the new image";
/// What `try_app` says for a linked folder and a copy of the data (TA-R134).
const NO_COPY_OF_DATA: &str = "this app's data is in its own place; test with `sample`, and VAM \
                               tries your version on a copy of the real data when you publish";
/// How long each of the two requests to the machine may take.
#[cfg(not(test))]
const WAIT: Duration = Duration::from_secs(30);
#[cfg(test)]
const WAIT: Duration = Duration::from_secs(2);
/// How often a name that the machine already has takes the next number (TA-R132).
const MAX_TAKEN: u32 = 5;
/// More numbers than a workspace's pages and links take.
const MAX_NUMBER: u32 = 1000;
/// Longest name made from a title (TA-R131).
const MAX_SLUG: usize = 40;

pub(crate) fn not_copied(refusal: String) -> String {
    format!("{refusal}; {NOTHING_COPIED}")
}

/// What a call for a copy is told when the person may not take one.
fn level_fault(reply: &Reply) -> String {
    match reply.error_code() {
        Some("level_too_low") => refused(
            "level_too_low",
            "your level on this app does not let you copy it; that takes \"change\"",
        ),
        Some("page_not_found" | "owner_only") => refused("app_not_found", NO_SUCH_APP),
        _ => reply_fault(reply),
    }
}

/// The checks before any card (TA-R133): a shared app, on which the person has "change".
pub(crate) fn check(
    store: &SqliteWorkflowStore,
    place: &Place,
    name: &str,
) -> Result<Published, Answer> {
    let app = shared::open(store, place, name)?;
    if app.shared.is_none() {
        return Err(Answer::refusal(refused(
            "app_bad_request",
            "only a shared app is copied; this one is in this workspace, so change its files",
        )));
    }
    let words = app.words();
    crate::app_call::let_in(store, &app.page.page_id, &place.owner, Level::Change).map_err(
        |reply| Answer {
            words,
            ..Answer::refusal(level_fault(&reply))
        },
    )?;
    Ok(app)
}

/// Runs a cleared call for a copy. The chat is marked already (TA-R109).
pub(crate) async fn take(
    store: &SqliteWorkflowStore,
    call: &Call<'_>,
    place: &Place,
    app: Published,
) -> Answer {
    put(store, call, place, &app)
        .await
        .unwrap_or_else(Answer::refusal)
}

async fn put(
    store: &SqliteWorkflowStore,
    call: &Call<'_>,
    place: &Place,
    app: &Published,
) -> Result<Answer, String> {
    let storage = || {
        not_copied(refused(
            "storage_unavailable",
            "VAM could not read its records",
        ))
    };
    let failed = || refused("copy_failed", NOTHING_COPIED);
    let may_be_there = || refused("copy_failed", MAY_BE_THERE);

    let files = files_of(app).await?;
    let names: Vec<&String> = files.iter().map(|file| &file.0).collect();
    let mut request = PutNewFolderRequest {
        folder: String::new(),
        files: files
            .iter()
            .map(|(name, text)| NewFolderFile {
                name: name.clone(),
                content: text.clone().into_bytes(),
            })
            .collect(),
    };
    let asker = Asker::new(call, place);
    let slug = slug(&app.page.title);
    let mut taken = 0;
    for number in 1..=MAX_NUMBER {
        let folder = match number {
            1 => format!("apps/{slug}"),
            _ => format!("apps/{slug}-{number}"),
        };
        if a_page_has(store, place, &folder).map_err(|()| storage())? {
            continue;
        }
        // Asked again after every wait: the run goes on, the person still has "change", and the
        // app is the version that was checked.
        shared::check_again(store, &asker, app, Level::Change)
            .map_err(|reply| not_copied(level_fault(&reply)))?;
        // The files go to the machine of this run and to no other.
        let target = own_machine(store, call.session_id, call.run_id, &place.space_id)
            .map_err(|reply| not_copied(reply_fault(&reply)))?;
        let link = Link {
            space_id: place.space_id.clone(),
            path: folder.clone(),
            page_id: app.page.page_id.clone(),
            base_version: app.page.current_version,
            made_at: crate::spaces::now(),
        };
        store
            .refuse_if_space_is_going(&place.space_id)
            .map_err(|e| not_copied(refused("copy_failed", e.to_string())))?;
        if !store.begin_copy(&link).map_err(|_| storage())? {
            continue;
        }
        request.folder = folder.clone();
        let vsock = vam_core::jail::vsock_uds_path(&target.vm_id);
        let sent = driver::put_new_folder_on_guest(&vsock, &request, WAIT).await;
        if let Err(e) = &sent {
            tracing::warn!("a copy of app {} was not put: {e:?}", app.page.page_id);
        }
        // A link that stays "being made" refuses a publish, so a failed removal is safe.
        let remove = || {
            if let Err(e) = store.end_copy(&link, false) {
                tracing::warn!("the link of a copy was not removed: {e}");
            }
        };
        match sent {
            Ok(()) => {
                if !matches!(store.end_copy(&link, true), Ok(true)) {
                    return Err(may_be_there());
                }
                return Ok(copied(&folder, link.base_version, &names));
            }
            Err(PutFolderCallError::NoAnswer(_)) => return Err(may_be_there()),
            Err(PutFolderCallError::Taken) => {
                remove();
                taken += 1;
                if taken > MAX_TAKEN {
                    return Err(failed());
                }
            }
            Err(PutFolderCallError::Unknown) => {
                remove();
                return Err(not_copied(refused("not_supported", NEW_IMAGE)));
            }
            Err(PutFolderCallError::NotSent(_) | PutFolderCallError::Refused { .. }) => {
                remove();
                return Err(failed());
            }
        }
    }
    Err(failed())
}

/// The files of the checked version, by name: an app's files alone, so no `page.json` and nothing
/// of `data/`.
async fn files_of(app: &Published) -> Result<Vec<(String, String)>, String> {
    let (space, hash) = (app.page.space_id.clone(), app.version.manifest_hash.clone());
    let layout = layout();
    let read =
        tokio::task::spawn_blocking(move || crate::small_app::pinned_files(&layout, &space, &hash))
            .await;
    let Ok(Ok(files)) = read else {
        return Err(not_copied(refused(
            "storage_unavailable",
            "VAM could not read the app's files",
        )));
    };
    let files: Vec<(String, String)> = files
        .into_iter()
        .filter(|(name, _)| app_files::is_app_file(name))
        .collect();
    if !files.iter().any(|(name, _)| name == app_files::NAMES[0]) {
        return Err(not_copied(refused(
            "app_bad_request",
            "only an app made of files, with app.blocks, is copied",
        )));
    }
    Ok(files)
}

/// What the agent is told. The folder is named after the title and the files by whoever wrote
/// them, so both are in the app's part.
fn copied(folder: &str, version: i64, names: &[&String]) -> Answer {
    Answer::of(
        "Copied the app's files, without its data, into the new folder named below. Next: change \
         the files there; test them with try_app and `data` \"sample\"; then, in a later step, \
         publish with page_publish, kind \"app\". That publishes to the shared app, after the \
         person says yes.",
        json!({ "folder": folder, "version": version, "files": names }).to_string(),
    )
}

/// The folder's name from the app's title: small letters, digits and `-`, at most
/// [`MAX_SLUG`], `app` when nothing is left (TA-R131).
fn slug(title: &str) -> String {
    let words: Vec<String> = title
        .to_lowercase()
        .split(|c: char| !c.is_ascii_alphanumeric())
        .filter(|word| !word.is_empty())
        .map(str::to_string)
        .collect();
    let mut name = words.join("-");
    name.truncate(MAX_SLUG);
    match name.trim_end_matches('-') {
        "" => "app".to_string(),
        name => name.to_string(),
    }
}

/// Whether a page of the workspace is in `folder`, or has its name.
fn a_page_has(store: &SqliteWorkflowStore, place: &Place, folder: &str) -> Result<bool, ()> {
    let filter = PageFilter {
        space_id: Some(&place.space_id),
        kind: None,
        after: None,
    };
    let pages: Vec<PageRow> = store
        .list_pages(&place.owner, &filter, i32::MAX as usize)
        .map_err(|_| ())?;
    Ok(pages.iter().any(|page| {
        page.path
            .strip_prefix(folder)
            .is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
    }))
}

/// Why a `try_app` call may not test with a copy of the data: its folder is linked to an app
/// whose data is in a place of its own (TA-R134). `data` left out means `copy`.
pub(crate) fn try_app_refusal(
    store: &SqliteWorkflowStore,
    session_id: &str,
    args: Option<&Struct>,
) -> Option<String> {
    let args = args?;
    let argument = |name: &str| args.fields.get(name).and_then(|value| value.kind.as_ref());
    match argument("data") {
        None | Some(Kind::NullValue(_)) => {}
        Some(Kind::StringValue(data)) if data == "copy" => {}
        _ => return None,
    }
    let Some(Kind::StringValue(path)) = argument("path") else {
        return None;
    };
    let (folders, _) = vam_spec::small_app::tested_app(path)?;
    let run_id = store.find_run_id_for_session(session_id).ok()??;
    let (space_id, _) =
        crate::run_checkpoint::thread_scope_for_session(store, session_id, &run_id).ok()?;
    match store.linked_app(&space_id, &folders.join("/")) {
        Ok(None) => None,
        Ok(Some(_)) => Some(NO_COPY_OF_DATA.to_string()),
        Err(_) => Some("VAM could not read its records, try again soon".to_string()),
    }
}

#[cfg(test)]
mod tests {
    use super::slug;

    #[test]
    fn a_name_is_made_from_any_title() {
        for (title, name) in [
            ("Snack money", "snack-money"),
            ("  Harbour\nCRM (v2)! ", "harbour-crm-v2"),
            ("../../etc", "etc"),
            ("चाय का हिसाब", "app"),
            ("", "app"),
            ("Café", "caf"),
        ] {
            assert_eq!(slug(title), name, "{title:?}");
        }
        let long = slug(&format!("{} tail", "a".repeat(39)));
        assert_eq!(long, "a".repeat(39));
        for n in [1, 1000] {
            let folder = format!("apps/{}-{n}", slug(&"b".repeat(80)));
            assert!(vam_spec::app_files::new_folder_name(&folder).is_some());
        }
    }
}
