//! Asking the core about an app made of files (full-apps FA-R32, FA-R33): a check, a look, a
//! prepare or a press on a machine, and what of its answer to believe. The machine is not
//! trusted, so an answer is bounded and compared with the app's files.

use std::collections::HashSet;
use std::path::Path;
use std::sync::{Mutex, OnceLock, PoisonError};
use std::time::Duration;

use vam_spec::app_core::{CoreAsk, CoreRequest};
use vam_spec::app_files::{self, Files};
use vam_spec::app_output::{clip_chars, MAX_APP_MESSAGE_CHARS};
use vam_spec::app_place::At;
use vam_spec::small_app::{answered, BadAnswer, COMMAND};
pub(crate) use vam_spec::small_app::{judge_check, saved_unseen, Answered, CheckFound, CANT_RUN};
use vam_spec::v1::{RunAppHandlerRequest, RunAppHandlerResponse};
// What its tests name, of what moved to `vam-spec`.
use vam_storage::Drive9Layout;
#[cfg(test)]
use {
    std::collections::BTreeMap,
    vam_spec::app_ask::Column,
    vam_spec::app_core::{CoreAnswer, CorePart, MAX_ANSWER_BYTES},
    vam_spec::app_files::App,
};

use crate::app_call::{app_folder_in, guest_workspace_root, Target, GUEST_GRACE, MAX_STDOUT_BYTES};
use crate::app_data::{CheckpointOutcome, Permit};
use crate::driver::{self, AppHandlerCallError};
use crate::pages::PageRow;
use crate::timing::{app_part, AppPart};
use crate::workflow::SqliteWorkflowStore;

/// The file that only an app made of files pins.
const SCREEN: &str = "app.blocks";
/// The picture, as a request names it.
const PICTURE: &str = "data/screen.json";
/// The data folder, in the app folder.
const DATA: &str = "data";
/// How long after its time the guest kills the core (FA-R42).
const KILL_AFTER: Duration = Duration::from_secs(1);
/// The codes of the guest that say it can't start the core: it has no `vam-app`, or its runtime
/// does not know the command (FA-R33).
const NO_PROGRAM: i32 = 12;
const OLD_RUNTIME: i32 = 13;
/// The code of the guest that did not start the core: the app has data, and its folder on the
/// machine has no `app.db` (DS-R238).
pub(crate) const NO_DATA: i32 = 9;
/// The most machines that are remembered as able to start the core.
const MAX_KNOWN: usize = 4096;

/// Why the core gave no answer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum NoAnswer {
    /// The machine can't run apps made of files (FA-R33).
    CantRun,
    /// The app's data is not on the machine, so the core was not started (DS-R238).
    NoData,
    /// It did not answer in time.
    Hung(String),
    /// It was not reached.
    Unreachable(String),
    /// It ran and gave no answer that can be used: its exit code, 0 for a bad output.
    Bad { exit_code: i32, why: String },
}

tokio::task_local! {
    /// Set while the answers of the core may hold no value of the app's data.
    static NO_VALUES: bool;
}

/// Runs `asked`, and when `on` has every request that it sends say that the answer may hold no
/// value of the app's data (team-apps TA-R139).
pub(crate) async fn without_values<F: std::future::Future>(on: bool, asked: F) -> F::Output {
    NO_VALUES.scope(on, asked).await
}

/// The machines, by session and VM, whose guest has answered for the core.
fn known() -> &'static Mutex<HashSet<(String, String)>> {
    static KNOWN: OnceLock<Mutex<HashSet<(String, String)>>> = OnceLock::new();
    KNOWN.get_or_init(Mutex::default)
}

/// Sends one prepare, for the place `at`, that may be saved once, as `permit` says, and takes the permit back when
/// the request ends (FA-R38). Gives the answer and what became of the save. The caller holds the
/// Space's turn.
pub(crate) async fn prepare(
    store: &SqliteWorkflowStore,
    target: &Target,
    page_path: &str,
    files: Files,
    has_data: bool,
    at: Option<At>,
    permit: Permit,
) -> (Result<Answered, NoAnswer>, Option<CheckpointOutcome>) {
    let gate = &store.app_data;
    let answered = {
        let _allowed = gate.allow_save_while(&target.session_id, permit);
        let asked = CoreAsk::Prepare {
            data_folder: String::new(),
            at,
        };
        ask(target, page_path, files, asked, has_data).await
    };
    (answered, gate.outcome(&target.session_id))
}

/// How long after the guest vamd waits for the look of an open (FA-R156): a look saves nothing,
/// which is what [`GUEST_GRACE`] is for.
pub(crate) const OPEN_LOOK_GRACE: Duration = Duration::from_secs(2);

/// Asks the core on `target` about the app of the page at `page_path`, with the files of a
/// version. The data folder of `ask` is filled in here; `has_data` says that the app has data
/// that the machine must have (DS-R238).
pub(crate) async fn ask(
    target: &Target,
    page_path: &str,
    files: Files,
    ask: CoreAsk,
    has_data: bool,
) -> Result<Answered, NoAnswer> {
    ask_within(target, page_path, files, ask, has_data, GUEST_GRACE).await
}

/// [`ask`], where vamd waits `grace` after the guest's time for the answer. The first check of a
/// machine keeps [`GUEST_GRACE`].
pub(crate) async fn ask_within(
    target: &Target,
    page_path: &str,
    files: Files,
    ask: CoreAsk,
    has_data: bool,
    grace: Duration,
) -> Result<Answered, NoAnswer> {
    greet(target).await?;
    let root = guest_workspace_root(&target.session_id);
    let cwd = app_folder_in(&root, page_path);
    let (request, wait) = request(&cwd, files, ask, has_data, grace)?;
    judge(dial(&target.vm_id, &request, wait).await)
}

/// The first time for a machine, sends a short check without files: an old runtime can't read a
/// long request, and it looks for the folder before the command, so this one goes to the
/// workspace itself (FA-R33). Nothing is saved after a check.
pub(crate) async fn greet(target: &Target) -> Result<(), NoAnswer> {
    let machine = (target.session_id.clone(), target.vm_id.clone());
    let lock = || known().lock().unwrap_or_else(PoisonError::into_inner);
    if lock().contains(&machine) {
        return Ok(());
    }
    let root = guest_workspace_root(&target.session_id);
    let check = CoreAsk::Check { old: None };
    let (request, wait) = request(&root, Files::new(), check, false, GUEST_GRACE)?;
    let started = std::time::Instant::now();
    let greeted = judge(dial_untimed(&target.vm_id, &request, wait).await);
    // A machine's first check counts as starting it (FA-R421).
    app_part(AppPart::Machine, started);
    greeted?;
    let mut known = lock();
    if known.len() >= MAX_KNOWN {
        known.clear();
    }
    known.insert(machine);
    Ok(())
}

/// The request that asks the core about the app in the folder `cwd`, and how long the host waits
/// for its answer: the core's time, the guest's time to kill it, and `grace`. The data folder of
/// `ask` is filled in here.
pub(crate) fn request(
    cwd: &Path,
    files: Files,
    mut ask: CoreAsk,
    has_data: bool,
    grace: Duration,
) -> Result<(RunAppHandlerRequest, Duration), NoAnswer> {
    if let Some(data_folder) = ask.data_folder_mut() {
        *data_folder = cwd.join(DATA).to_string_lossy().into_owned();
    }
    let kind = ask.limit();
    let limit = kind.min(Duration::from_secs(crate::app_manifest::call_max_secs()));
    let only_look = ask.only_looks();
    let request = CoreRequest {
        files,
        ask,
        limit_ms: limit.as_millis() as u64,
        no_values: NO_VALUES.try_with(|on| *on).unwrap_or(false),
    };
    let stdin = serde_json::to_vec(&request)
        .map_err(|e| NoAnswer::Unreachable(format!("no request: {e}")))?;
    let request = RunAppHandlerRequest {
        argv: vec![COMMAND.to_string()],
        cwd: cwd.to_string_lossy().into_owned(),
        stdin,
        timeout: Some(prost_types::Duration {
            seconds: limit.as_secs() as i64,
            nanos: limit.subsec_nanos() as i32,
        }),
        max_output_bytes: MAX_STDOUT_BYTES,
        snapshot_path: if only_look {
            String::new()
        } else {
            PICTURE.to_string()
        },
        only_look,
        has_data,
    };
    Ok((request, limit + KILL_AFTER + grace))
}

/// Sends `request` to the machine and waits for its answer. A dial that fails sent nothing, so it
/// may be tried again while the guest settles; a request that was sent is never sent again.
pub(crate) async fn dial(
    vm_id: &str,
    request: &RunAppHandlerRequest,
    wait: Duration,
) -> Result<RunAppHandlerResponse, AppHandlerCallError> {
    let started = std::time::Instant::now();
    let response = dial_untimed(vm_id, request, wait).await;
    app_part(AppPart::Core, started);
    response
}

async fn dial_untimed(
    vm_id: &str,
    request: &RunAppHandlerRequest,
    wait: Duration,
) -> Result<RunAppHandlerResponse, AppHandlerCallError> {
    let vsock = vam_core::jail::vsock_uds_path(vm_id);
    let mut response = driver::run_app_handler_on_guest(&vsock, request, wait).await;
    for _ in 0..10 {
        if !matches!(response, Err(AppHandlerCallError::Dial(_))) {
            break;
        }
        tokio::time::sleep(Duration::from_millis(200)).await;
        response = driver::run_app_handler_on_guest(&vsock, request, wait).await;
    }
    response
}

/// What a response of the guest, or the lack of one, means.
fn judge(
    response: Result<RunAppHandlerResponse, AppHandlerCallError>,
) -> Result<Answered, NoAnswer> {
    let response = response.map_err(|e| match e {
        AppHandlerCallError::Guest {
            code: NO_PROGRAM | OLD_RUNTIME,
            ..
        } => NoAnswer::CantRun,
        AppHandlerCallError::Guest { code: NO_DATA, .. } => NoAnswer::NoData,
        AppHandlerCallError::Timeout(why) => NoAnswer::Hung(why),
        AppHandlerCallError::Dial(why)
        | AppHandlerCallError::Transport(why)
        | AppHandlerCallError::Protocol(why)
        | AppHandlerCallError::MachineUnavailable(why) => NoAnswer::Unreachable(why),
        AppHandlerCallError::Guest { code, message } => NoAnswer::Unreachable(format!(
            "code {code}: {}",
            clip_chars(&message, MAX_APP_MESSAGE_CHARS)
        )),
    })?;
    answered(&response).map_err(|bad| match bad {
        BadAnswer::Late => NoAnswer::Hung("the core did not end in time".to_string()),
        BadAnswer::Exited(exit_code) => NoAnswer::Bad {
            exit_code,
            why: "the core failed".to_string(),
        },
        BadAnswer::Unusable(why) => NoAnswer::Bad {
            exit_code: 0,
            why: why.to_string(),
        },
    })
}

/// The files of a version of an app made of files, as the core takes them: all that is pinned
/// but the `page.json` that VAM made.
pub(crate) fn pinned_files(
    layout: &Drive9Layout,
    space_id: &str,
    manifest_hash: &str,
) -> Result<Files, String> {
    let listed = crate::page_publish::read_app_files(layout, space_id, manifest_hash)?;
    let mut files = Files::new();
    for (name, _) in listed {
        if name == crate::app_manifest::MANIFEST_FILE {
            continue;
        }
        let bytes = crate::page_publish::read_app_file(layout, space_id, manifest_hash, &name)?
            .ok_or_else(|| format!("{name} is gone"))?;
        let text = String::from_utf8(bytes).map_err(|_| format!("{name} is not text"))?;
        files.insert(name, text);
    }
    Ok(files)
}

/// Whether `name`, a file of an app, is a change file.
pub(crate) fn is_change(name: &str) -> bool {
    app_files::is_change_file(name)
}

/// How many of `files` are change files.
pub(crate) fn change_count(files: &Files) -> u32 {
    files.keys().filter(|name| is_change(name)).count() as u32
}

/// What the newest version of a page that was published as an app holds (FA-R62, FA-R63).
pub(crate) struct Published {
    pub files: Files,
    /// How many change files it has.
    pub changes: u32,
}

/// The newest version of `page` that was published as an app. The page may show a card or a
/// document since, while the data is still that app's. `None`: no version that is kept was one.
pub(crate) fn published(
    store: &SqliteWorkflowStore,
    layout: &Drive9Layout,
    space_id: &str,
    page: &PageRow,
) -> Result<Option<Published>, String> {
    let Some(hash) = app_version_of(store, layout, space_id, page)? else {
        return Ok(None);
    };
    let files = pinned_files(layout, space_id, &hash)?;
    let changes = change_count(&files);
    Ok(Some(Published { files, changes }))
}

/// The stored files of that version. Only an app made of files pins an `app.blocks`.
fn app_version_of(
    store: &SqliteWorkflowStore,
    layout: &Drive9Layout,
    space_id: &str,
    page: &PageRow,
) -> Result<Option<String>, String> {
    let versions = store.list_page_versions(&page.page_id);
    for version in versions.map_err(|e| e.to_string())? {
        let files = crate::page_publish::read_app_files(layout, space_id, &version.manifest_hash)?;
        if files.iter().any(|(name, _)| name == SCREEN) {
            return Ok(Some(version.manifest_hash));
        }
    }
    Ok(None)
}

#[cfg(test)]
pub(crate) mod tests;
