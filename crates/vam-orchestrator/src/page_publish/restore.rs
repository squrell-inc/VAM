//! Going back a version of a shared app (team-apps TA-R146 to TA-R148): the screen, the questions
//! and the buttons of the asked version with the tables, the changes and the title of the newest
//! one, checked and looked at in the app's own place as a publish is, so that no data changes.

use std::sync::Arc;

use vam_spec::app_files::{self, Files};
use vam_spec::small_app::{self as small_app_rules, ReadApp};
use vam_storage::Drive9Layout;

use super::shared::{self, Place};
use super::{
    delete_manifest, has_size, in_the_line, prepare_small_app, root_of, settle_data, store_files,
    DataFolder, PublishError, SmallApp, MAX_ASSETS, MAX_VERSION_BYTES, SMALL_DATA,
};
use crate::app_call::{self, Target};
use crate::manager::SessionManager;
use crate::page_calls::Reply;
use crate::pages::{NewVersion, PageRow};
use crate::small_app;
use crate::workflow::SqliteWorkflowStore;

/// Whether `name` comes from the newest version: what says how the data is. All other files,
/// with the screens, parts, logic and design, come from the asked one.
fn of_the_data(name: &str) -> bool {
    name == app_files::TABLES || name == app_files::SAMPLE || small_app::is_change(name)
}

/// A going back that has its call row and its place in the rate.
pub(crate) struct GoingBack<'a> {
    pub store: &'a Arc<SqliteWorkflowStore>,
    pub manager: &'a SessionManager,
    pub layout: &'a Drive9Layout,
    /// The page as it was at the door.
    pub page: &'a PageRow,
    pub caller: &'a str,
    pub call_id: &'a str,
    pub version: i64,
}

fn does_not_fit(line: &str) -> Reply {
    Reply::error(
        409,
        "FailedPrecondition",
        "does_not_fit",
        "this version doesn't fit the app as it is today",
    )
    .with("appMessage", line.into())
}

fn no_answer() -> Reply {
    Reply::error(
        503,
        "Unavailable",
        "machine_unavailable",
        "the app's machine gave no answer",
    )
    .retry_after(10)
}

/// The check's refusal as the person is told it: its first line.
fn unfit(error: PublishError) -> Reply {
    match error {
        PublishError::Typed(text) => match text.strip_prefix("page_refused: ") {
            Some(lines) => does_not_fit(lines.lines().next().unwrap_or_default()),
            None => no_answer(),
        },
        PublishError::Field(_) | PublishError::Fault(_) => app_call::storage_unavailable(),
    }
}

/// The files of the newest version with the screen, questions and buttons of the asked one.
fn mixed(at: &GoingBack<'_>, page: &PageRow) -> Result<Files, Reply> {
    let read = |version| {
        let row = at
            .store
            .get_page_version(&page.page_id, version)
            .map_err(|_| app_call::storage_unavailable())?
            .ok_or_else(app_call::storage_unavailable)?;
        app_call::off_the_runtime(|| {
            small_app::pinned_files(at.layout, &page.space_id, &row.manifest_hash)
        })
        .map_err(|why| {
            tracing::warn!(page = %page.page_id, why, "a version was not read");
            app_call::storage_unavailable()
        })
    };
    Ok(mix(read(at.version)?, read(page.current_version)?))
}

fn mix(asked: Files, mut newest: Files) -> Files {
    newest.retain(|name, _| of_the_data(name));
    newest.extend(asked.into_iter().filter(|(name, _)| !of_the_data(name)));
    newest
}

/// The buttons that are for approvers in the newest version and would not be in the asked one,
/// which brings its own. Only the owner may go back to such a version (TA-R137).
pub(crate) fn opened(
    store: &SqliteWorkflowStore,
    layout: &Drive9Layout,
    page: &PageRow,
    asked: i64,
) -> Result<Vec<String>, Reply> {
    let read = |version| {
        let row = store
            .get_page_version(&page.page_id, version)
            .map_err(|_| app_call::storage_unavailable())?
            .ok_or_else(app_call::storage_unavailable)?;
        app_call::off_the_runtime(|| {
            app_call::read_pinned_manifest(layout, page, &row.manifest_hash)
        })
    };
    let newest = read(page.current_version)?;
    let marked = newest.approvers_only_buttons();
    if marked.is_empty() {
        return Ok(Vec::new());
    }
    let asked = read(asked)?;
    Ok(marked
        .into_iter()
        .filter(|name| !asked.approvers_only(name))
        .map(str::to_string)
        .collect())
}

/// Makes the version and ends the call row with its answer. `still` says whether the person may
/// still go back to it, and is asked at the turn, after each wait and before the store.
pub(crate) async fn put(
    at: GoingBack<'_>,
    still: impl Fn() -> Result<(PageRow, app_call::MayPress), Reply>,
) -> Result<Reply, Reply> {
    let GoingBack {
        store,
        layout,
        page,
        caller,
        call_id,
        ..
    } = at;
    let into = Place {
        store,
        manager: at.manager,
        layout,
        place: &page.space_id,
        person: caller,
        label: format!("app-restore-{call_id}"),
    };
    let (turn, target) = shared::take_place(into, &still, |reply| reply).await?;
    let (page, _) = still()?;
    let files = mixed(&at, &page)?;
    let fitted = fit(&at, &page, &target, files).await?;
    // The check and the look were waits too.
    let (page, _) = still()?;
    let opens_buttons = !opened(store, layout, &page, at.version)?.is_empty();
    let space = page.space_id.clone();
    let count = fitted.version.asset_count as i64;
    let pinned = fitted.version.files;
    let stored = {
        let (layout, space) = (layout.clone(), space.clone());
        tokio::task::spawn_blocking(move || store_files(&layout, &space, &pinned, count))
            .await
            .map_err(|_| app_call::storage_unavailable())?
            .map_err(|_| app_call::storage_unavailable())?
    };
    let unstore = || {
        if !store
            .page_manifest_in_use(&stored.manifest_hash)
            .unwrap_or(true)
        {
            delete_manifest(store, layout, &space, &stored.manifest_hash);
        }
    };
    let version = NewVersion {
        owner_user_id: &page.owner_user_id,
        space_id: &page.space_id,
        path: &page.path,
        kind: "app",
        title: &page.title,
        size: page.size.filter(|_| has_size("app")),
        refresh_note: page.refresh_note.as_deref(),
        agent_urn: &page.agent_urn,
        agent_version: "",
        thread_id: "",
        manifest_hash: &stored.manifest_hash,
        source_manifest: None,
        run_id: "",
        call_id: "",
        bytes_total: stored.bytes_total,
        asset_count: stored.asset_count,
        clean_report: "[]",
        published_by: Some(caller),
        made_from: Some(at.version),
    };
    let answer = |new| Reply::ok(serde_json::json!({ "version": new, "madeFrom": at.version }));
    let (published, reply) = store
        .publish_restored_version(
            &version,
            &page.page_id,
            page.current_version,
            opens_buttons,
            call_id,
            answer,
        )
        .map_err(|_| app_call::storage_unavailable())
        .and_then(|out| match out {
            Some(out) => Ok(out),
            // The words of the check that the commit failed, when one has some.
            None => {
                still()?;
                Err(changed())
            }
        })
        .inspect_err(|_| unstore())?;
    if fitted.version.data.is_some() {
        let session = &target.session_id;
        settle_data(store, layout, &space, session, "", &page.page_id, true);
    }
    // The one prepare, so that the first screen is made (TA-R147). The version stands anyway.
    let in_line = publishing(&at, &page, &target);
    let to_run = in_the_line::Runs::default();
    if let Some(warning) = in_the_line::prepare(&in_line, &page.page_id, fitted.files, to_run).await
    {
        tracing::warn!(page = %page.page_id, warning, "a version was gone back to");
    }
    drop(turn);
    for hash in &published.pruned {
        if !store.page_manifest_in_use(hash).unwrap_or(true) {
            delete_manifest(store, layout, &space, hash);
        }
    }
    Ok(reply)
}

/// The answer when the app is no longer as it was checked.
pub(crate) fn changed() -> Reply {
    Reply::error(
        409,
        "FailedPrecondition",
        "version_changed",
        "the app has changed meanwhile",
    )
}

fn publishing<'a>(
    at: &'a GoingBack<'_>,
    page: &'a PageRow,
    target: &'a Target,
) -> in_the_line::Publishing<'a> {
    in_the_line::Publishing {
        store: at.store,
        layout: at.layout,
        session_id: &target.session_id,
        run_id: "",
        space_id: &page.space_id,
        path: &page.path,
        place: Some(target),
    }
}

/// A version that fits: what is stored, and the files the prepare gets.
struct Fitted {
    version: super::Prepared,
    files: Files,
}

async fn fit(
    at: &GoingBack<'_>,
    page: &PageRow,
    target: &Target,
    files: Files,
) -> Result<Fitted, Reply> {
    let raw = files
        .into_iter()
        .map(|(name, text)| (name, text.into_bytes()))
        .collect();
    let ReadApp { files, app } =
        small_app_rules::read_app(raw).map_err(|faults| unfit(super::refused(&faults)))?;
    let read = SmallApp {
        files,
        app: app.map_err(|faults| super::refused(&faults)),
        data: DataFolder {
            folder: format!("{}{SMALL_DATA}", root_of(&page.path)),
            has_files: false,
        },
    };
    let in_line = publishing(at, page, target);
    let mut version = prepare_small_app(&in_line, read, None)
        .await
        .map_err(unfit)?;
    let small = version
        .small
        .take()
        .ok_or_else(app_call::storage_unavailable)?;
    let changes = small_app::change_count(&small.files) as usize;
    if version.asset_count - changes > MAX_ASSETS || version.asset_bytes > MAX_VERSION_BYTES {
        return Err(does_not_fit("the version is too large"));
    }
    in_the_line::today(&in_line, &page.page_id, &small.files)
        .await
        .map_err(|today| match today {
            in_the_line::Today::Busy => app_call::app_busy("the app is busy"),
            in_the_line::Today::DoesNotFit(lines) => {
                does_not_fit(lines.first().map_or("", String::as_str))
            }
            in_the_line::Today::CantUse => Reply::error(
                503,
                "Unavailable",
                "app_data_unavailable",
                "the app's data can't be looked at now; open the app and try again",
            ),
            in_the_line::Today::NoAnswer => no_answer(),
        })?;
    Ok(Fitted {
        files: small.files,
        version,
    })
}

#[cfg(test)]
mod tests {
    use super::{mix, Files};

    #[test]
    fn a_going_back_takes_every_screen_of_the_asked_version_and_the_newest_tables() {
        let files = |of: &str, names: &[&str]| -> Files {
            names
                .iter()
                .map(|name| (name.to_string(), of.to_string()))
                .collect()
        };
        let asked = files(
            "asked",
            &["app.blocks", "screens/a.blocks", "tables.sql", "logic/x.js"],
        );
        let newest = files(
            "newest",
            &[
                "app.blocks",
                "screens/b.blocks",
                "tables.sql",
                "changes/001-a.sql",
            ],
        );
        let mut want = files("asked", &["app.blocks", "screens/a.blocks", "logic/x.js"]);
        want.extend(files("newest", &["tables.sql", "changes/001-a.sql"]));
        assert_eq!(mix(asked, newest), want);
    }
}
