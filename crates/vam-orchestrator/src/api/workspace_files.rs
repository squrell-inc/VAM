//! Drive9 HEAD workspace file list, download, and upload (`/v1/workspaces/:id/files`).

use axum::body::Bytes;
use axum::extract::{DefaultBodyLimit, Path, State};
use axum::http::header::{CONTENT_DISPOSITION, CONTENT_TYPE};
use axum::http::{HeaderMap, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use axum::Router;
use base64::Engine;
use serde::{Deserialize, Serialize};
use vam_spec::v1::VamErrorCode;
use vam_storage::{
    list_workspace_files_from_head, normalize_workspace_write_path, put_workspace_file_checked,
    read_workspace_file_from_head, Drive9Error, Drive9Layout, PutWorkspaceFile, WorkspaceFileEntry,
    WorkspaceFilesListing, DEFAULT_MAX_LIST_FILES, MAX_DOWNLOAD_BYTES,
};

use crate::api::auth::AuthContext;
use crate::api::error::ApiError;
use crate::api::{drive9_root, ensure_ready, json_http_response, percent_decode_path, AppState};
use crate::app_idle::{put_app_away, PutAway, RUN_START_WAIT};
use crate::app_queue::{queues, SpaceQueues};
use crate::data_sets::{reading, DataSet, Reason};
use crate::error::OrchestratorError;
use crate::page_data::turn::{EndAppSession, Machines};
use crate::workflow::SqliteWorkflowStore;

const SCOPE: &str = "sessions:write";
/// What a plain file's mode has besides its rights, as in the saved lists.
const FILE_KIND: u32 = 0o100_000;

/// HTTP body cap for JSON base64 uploads (~32 MiB decoded plus encoding overhead).
const MAX_UPLOAD_HTTP_BODY_BYTES: usize = ((MAX_DOWNLOAD_BYTES as u128 * 4 / 3) + 8192) as usize;

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct PutJsonBody {
    #[serde(default)]
    name: Option<String>,
    #[serde(default, alias = "media_type")]
    media_type: Option<String>,
    base64: String,
}

fn decode_upload_body(content_type: Option<&str>, body: &Bytes) -> Result<Vec<u8>, ApiError> {
    let is_json = content_type
        .and_then(|v| v.split(';').next())
        .map(str::trim)
        .is_some_and(|v| v.eq_ignore_ascii_case("application/json"));
    if !is_json {
        return Ok(body.to_vec());
    }

    let payload: PutJsonBody = serde_json::from_slice(body)
        .map_err(|e| OrchestratorError::InvalidContract(format!("upload JSON body: {e}")))?;
    let _ = (payload.name, payload.media_type);

    base64::engine::general_purpose::STANDARD
        .decode(payload.base64.trim())
        .map_err(|e| OrchestratorError::InvalidContract(format!("invalid base64: {e}")).into())
}

pub fn list_route() -> axum::routing::MethodRouter<AppState> {
    get(list_workspace_files)
}

pub fn path_routes() -> Router<AppState> {
    Router::new()
        .route(
            "/v1/workspaces/{id}/files/{*path}",
            get(download_workspace_file).put(put_workspace_file),
        )
        .layer(DefaultBodyLimit::max(MAX_UPLOAD_HTTP_BODY_BYTES))
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct ListResponse<'a> {
    workspace_id: &'a str,
    head: &'a str,
    files: Vec<FileView>,
    truncated: bool,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct PutResponse<'a> {
    workspace_id: &'a str,
    path: &'a str,
    head: &'a str,
    size_bytes: u64,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct FileView {
    path: String,
    size_bytes: u64,
    mode: u32,
}

fn map_drive9_error(err: Drive9Error) -> ApiError {
    match err {
        Drive9Error::NotFound(msg) => OrchestratorError::NotFound(msg).into(),
        Drive9Error::FileTooLarge { size, max } => ApiError {
            denials: Vec::new(),
            status: StatusCode::PAYLOAD_TOO_LARGE,
            code: VamErrorCode::InvalidArgument,
            message: format!("file size {size} bytes exceeds maximum {max} bytes"),
            retryable: false,
        },
        Drive9Error::SandboxViolation { .. }
        | Drive9Error::InvalidPathCharacters(_)
        | Drive9Error::Layout(_) => OrchestratorError::InvalidContract(err.to_string()).into(),
        other => OrchestratorError::Core(other.to_string()).into(),
    }
}

impl From<Drive9Error> for ApiError {
    fn from(err: Drive9Error) -> Self {
        map_drive9_error(err)
    }
}

/// 503: the file belongs to an app whose data can't be read. Never "not found" (DS-R254).
fn data_unreadable(set: &DataSet, reason: Reason) -> ApiError {
    ApiError {
        denials: Vec::new(),
        status: StatusCode::SERVICE_UNAVAILABLE,
        code: VamErrorCode::Unavailable,
        message: format!(
            "the app data in '{}' can't be read right now ({})",
            set.folder,
            reason.as_str()
        ),
        retryable: false,
    }
}

/// The workspace's committed files, with every app's data as its newest version (DS-R254). An app
/// whose data can't be read has no files in the list.
fn list_files(
    store: &SqliteWorkflowStore,
    layout: &Drive9Layout,
    workspace_id: &str,
    max_files: usize,
) -> Result<WorkspaceFilesListing, ApiError> {
    let sets = store.data_sets_in_space(workspace_id)?;
    let mut listing = list_workspace_files_from_head(layout, workspace_id, usize::MAX)?;
    listing
        .files
        .retain(|file| reading::set_of(&sets, &file.path).is_none());
    for set in &sets {
        match reading::newest_files(layout, set) {
            Ok(files) => listing.files.extend(files.into_iter().filter_map(|file| {
                let path = format!("{}/{}", set.saved_folder(), file.path);
                vam_storage::normalize_workspace_file_path(&path).ok()?;
                Some(WorkspaceFileEntry {
                    path,
                    size_bytes: file.size,
                    mode: FILE_KIND | file.mode,
                })
            })),
            Err(reason) => tracing::warn!(
                page = %set.id, folder = %set.folder, reason = reason.as_str(),
                "app data left out of a file list"
            ),
        }
    }
    listing.files.sort_by(|a, b| a.path.cmp(&b.path));
    listing.truncated = listing.files.len() > max_files;
    listing.files.truncate(max_files);
    Ok(listing)
}

/// One committed file, from the newest version of the app's data when it lies in a data folder.
fn read_file(
    store: &SqliteWorkflowStore,
    layout: &Drive9Layout,
    workspace_id: &str,
    rel_path: &str,
) -> Result<Vec<u8>, ApiError> {
    let path = vam_storage::normalize_workspace_file_path(rel_path)?;
    let sets = store.data_sets_in_space(workspace_id)?;
    let Some((set, inside)) = reading::set_of(&sets, &path) else {
        let read =
            read_workspace_file_from_head(layout, workspace_id, rel_path, MAX_DOWNLOAD_BYTES);
        return Ok(read?);
    };
    match reading::newest_file(layout, set, inside, MAX_DOWNLOAD_BYTES) {
        Ok(Some(bytes)) => Ok(bytes),
        Ok(None) => Err(Drive9Error::NotFound(path).into()),
        Err(Reason::OverBytes) => {
            let files = reading::newest_files(layout, set).unwrap_or_default();
            let size = files
                .iter()
                .find(|f| f.path == inside)
                .map_or(0, |f| f.size);
            Err(Drive9Error::FileTooLarge {
                size,
                max: MAX_DOWNLOAD_BYTES,
            }
            .into())
        }
        Err(reason) => Err(data_unreadable(set, reason)),
    }
}

/// Writes an upload, unless its path belongs to an app's data (DS-R255). The register is read
/// under the lock that a move takes before it changes HEAD, so no upload is taken and lost
/// (DS-R207).
pub(crate) fn put_file(
    store: &SqliteWorkflowStore,
    layout: &Drive9Layout,
    workspace_id: &str,
    rel_path: &str,
    bytes: &[u8],
) -> Result<PutWorkspaceFile, ApiError> {
    put_workspace_file_checked(layout, workspace_id, rel_path, bytes, |path| {
        // Asked again under the lock that a removal takes after its mark.
        store.refuse_if_space_is_going(workspace_id)?;
        store.refuse_if_space_is_gone(workspace_id)?;
        let sets = store.data_sets_in_space(workspace_id)?;
        match reading::set_of(&sets, path) {
            Some((set, _)) => Err(OrchestratorError::InvalidContract(format!(
                "'{}' is the data folder of an app, and only the app writes there",
                set.folder
            ))
            .into()),
            None => {
                let outside = store.folders_outside_head(workspace_id)?;
                let gone = |folder: &&String| {
                    path.strip_prefix(folder.as_str())
                        .is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
                };
                match outside.iter().find(gone) {
                    Some(_) => Err(OrchestratorError::InvalidContract(
                        "an app's data was deleted in this folder, and nothing is kept there; \
                         choose another folder"
                            .to_string(),
                    )
                    .into()),
                    None => Ok(outside),
                }
            }
        }
    })
}

/// Echo a caller-supplied full workspace id. A bare name stays the guest suffix
/// so existing clients that send `assistant` still see `assistant`.
fn display_workspace_id(guest_workspace_id: &str, resolved: &str) -> String {
    let guest = guest_workspace_id.trim().trim_end_matches('/');
    let guest = guest.rsplit('/').next().unwrap_or(guest);
    if guest == resolved {
        return resolved.to_string();
    }
    vam_storage::guest_id_suffix(guest_workspace_id)
        .unwrap_or_else(|_| guest_workspace_id.to_string())
}

fn attachment_basename(manifest_path: &str) -> String {
    let name = manifest_path.rsplit('/').next().unwrap_or("download");
    name.chars()
        .filter(|c| !c.is_control() && *c != '"' && *c != '\\' && *c != '/')
        .collect()
}

async fn list_workspace_files(
    State(state): State<AppState>,
    auth: AuthContext,
    Path(guest_workspace_id): Path<String>,
) -> Result<Response, ApiError> {
    ensure_ready(&state, false)?;
    state.pdp.authorize(&auth, "ListWorkspaceFiles", SCOPE)?;

    let workspace_id =
        crate::spaces::space_for_route(&state.store, auth.owner_user_id(), &guest_workspace_id)?;
    let layout = Drive9Layout::new(drive9_root());
    let listing = list_files(&state.store, &layout, &workspace_id, DEFAULT_MAX_LIST_FILES)?;

    let files = listing
        .files
        .into_iter()
        .map(|f| FileView {
            path: f.path,
            size_bytes: f.size_bytes,
            mode: f.mode,
        })
        .collect();

    let workspace_id_display = display_workspace_id(&guest_workspace_id, &workspace_id);

    let body = serde_json::to_string(&ListResponse {
        workspace_id: &workspace_id_display,
        head: &listing.head,
        files,
        truncated: listing.truncated,
    })
    .map_err(|e| OrchestratorError::Core(format!("list workspace files json: {e}")))?;

    Ok(json_http_response(StatusCode::OK, body))
}

async fn download_workspace_file(
    State(state): State<AppState>,
    auth: AuthContext,
    Path((guest_workspace_id, rest)): Path<(String, String)>,
) -> Result<Response, ApiError> {
    ensure_ready(&state, false)?;
    state.pdp.authorize(&auth, "GetWorkspaceFile", SCOPE)?;

    let workspace_id =
        crate::spaces::space_for_route(&state.store, auth.owner_user_id(), &guest_workspace_id)?;
    let rel_path = percent_decode_path(rest.trim_start_matches('/'));
    let normalized =
        vam_storage::normalize_workspace_file_path(&rel_path).map_err(map_drive9_error)?;
    let layout = Drive9Layout::new(drive9_root());
    let bytes = read_file(&state.store, &layout, &workspace_id, &rel_path)?;

    let filename = attachment_basename(&normalized);
    let disposition = format!("attachment; filename=\"{filename}\"");
    let disposition_header = HeaderValue::from_str(&disposition)
        .map_err(|e| OrchestratorError::Core(format!("content-disposition header: {e}")))?;

    Ok((
        StatusCode::OK,
        [
            (
                CONTENT_TYPE,
                HeaderValue::from_static("application/octet-stream"),
            ),
            (CONTENT_DISPOSITION, disposition_header),
        ],
        bytes,
    )
        .into_response())
}

/// The refusals of an upload that need no lock.
fn refuse_upload(store: &SqliteWorkflowStore, workspace_id: &str) -> Result<(), ApiError> {
    if let Some(active) = super::inbox::working_session_on(store, workspace_id)? {
        let run_id = store
            .find_run_id_for_session(&active.session_id)?
            .unwrap_or_else(|| "unknown".to_string());
        return Err(OrchestratorError::AgentRunning {
            workspace_id: workspace_id.to_string(),
            session_id: active.session_id,
            run_id,
        }
        .into());
    }
    store.refuse_if_space_is_going(workspace_id)?;
    // A background apply holds the Space by a reservation while it moves HEAD; an upload then
    // could be lost or could undo the applied changes.
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0);
    if let Some(held) = store.active_workspace_reservation(workspace_id, now)? {
        if store.get_background_job_of_run(&held.run_id)?.is_some() {
            return Err(OrchestratorError::WorkspaceReserved {
                workspace_id: workspace_id.to_string(),
                cancel_command: crate::error::cancel_run_command(&held.run_id),
                run_id: held.run_id,
            }
            .into());
        }
    }
    Ok(())
}

/// Stores an upload that passed [`refuse_upload`]. The app's machine is put away first and the
/// Space stays held until the file is stored (FA-R164), or a press would start a machine on the
/// old files and its end would undo the upload.
async fn upload<E: EndAppSession + Clone>(
    store: &SqliteWorkflowStore,
    layout: &Drive9Layout,
    queues: &SpaceQueues,
    machines: &E,
    workspace_id: &str,
    rel_path: &str,
    bytes: &[u8],
) -> Result<PutWorkspaceFile, ApiError> {
    // A path or a size that is refused leaves the machine alone.
    normalize_workspace_write_path(rel_path)?;
    let size = bytes.len() as u64;
    if size > MAX_DOWNLOAD_BYTES {
        return Err(Drive9Error::FileTooLarge {
            size,
            max: MAX_DOWNLOAD_BYTES,
        }
        .into());
    }
    let away = put_app_away(store, queues, machines, workspace_id, RUN_START_WAIT, false).await?;
    let _hold = match away {
        PutAway::Free(hold) => hold,
        PutAway::Working(live) | PutAway::Stuck(live) => {
            let run_id = store
                .find_run_id_for_session(&live.session_id)?
                .unwrap_or_else(|| "unknown".to_string());
            return Err(OrchestratorError::AgentRunning {
                workspace_id: workspace_id.to_string(),
                session_id: live.session_id,
                run_id,
            }
            .into());
        }
    };
    // What came while this waited.
    refuse_upload(store, workspace_id)?;
    #[cfg(test)]
    assert!(queues.held_alone(workspace_id), "stored without the hold");
    put_file(store, layout, workspace_id, rel_path, bytes)
}

async fn put_workspace_file(
    State(state): State<AppState>,
    auth: AuthContext,
    Path((guest_workspace_id, rest)): Path<(String, String)>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Response, ApiError> {
    ensure_ready(&state, true)?;
    state.pdp.authorize(&auth, "PutWorkspaceFile", SCOPE)?;

    let workspace_id =
        crate::spaces::space_for_route(&state.store, auth.owner_user_id(), &guest_workspace_id)?;
    refuse_upload(&state.store, &workspace_id)?;

    let content_type = headers.get(CONTENT_TYPE).and_then(|v| v.to_str().ok());
    let bytes = decode_upload_body(content_type, &body)?;

    let rel_path = percent_decode_path(rest.trim_start_matches('/'));
    let layout = Drive9Layout::new(drive9_root());
    let machines = Machines {
        manager: state.manager.clone(),
        layout: crate::manager::drive9_layout(),
    };
    let put = upload(
        &state.store,
        &layout,
        queues(),
        &machines,
        &workspace_id,
        &rel_path,
        &bytes,
    )
    .await?;

    let workspace_id_display = display_workspace_id(&guest_workspace_id, &workspace_id);
    let json = serde_json::to_string(&PutResponse {
        workspace_id: &workspace_id_display,
        path: &put.path,
        head: &put.head,
        size_bytes: put.size_bytes,
    })
    .map_err(|e| OrchestratorError::Core(format!("put workspace file json: {e}")))?;

    Ok(json_http_response(StatusCode::OK, json))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app_idle::made_up::Machines as MadeUp;
    use crate::data_sets::test_node::Node;
    use crate::data_sets::tests::SPACE;
    use crate::session_end::Disposition;
    use std::sync::{Arc, Mutex};
    use std::time::Duration;

    const NEW: &str = "workspace/new.txt";

    /// A node with an app awake in the workspace that wrote a file of its own.
    fn awake() -> (Arc<Node>, &'static SpaceQueues) {
        let (node, _) = Node::with_bills(&[("a.txt", b"one")]);
        node.start("s-app", None);
        node.write("s-app", "by-the-app.txt", b"app");
        (Arc::new(node), Box::leak(Box::default()))
    }

    fn ending(node: &Arc<Node>) -> MadeUp {
        let node = node.clone();
        MadeUp::new(move |session| {
            node.end(session, Disposition::Live);
            Ok(())
        })
    }

    async fn add(
        node: &Node,
        queues: &SpaceQueues,
        machines: &MadeUp,
        path: &str,
    ) -> Result<PutWorkspaceFile, StatusCode> {
        let put = upload(
            &node.store,
            &node.layout,
            queues,
            machines,
            SPACE,
            path,
            b"new",
        );
        put.await.map_err(|e| e.status)
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_file_is_stored_while_the_apps_machine_is_awake_and_a_press_then_has_it() {
        let (node, queues) = awake();
        // A press that comes right after the machine is gone, before the file is stored.
        let press = Arc::new(Mutex::new(None));
        let machines = {
            let (node, press) = (node.clone(), press.clone());
            MadeUp::new(move |session| {
                node.end(session, Disposition::Live);
                let node = node.clone();
                *press.lock().unwrap() = Some(tokio::spawn(async move {
                    let _turn = queues.call_turn(SPACE).await.unwrap();
                    node.start("s-next", None);
                    node.read("s-next", "new.txt")
                }));
                std::thread::sleep(Duration::from_millis(100));
                Ok(())
            })
        };
        add(&node, queues, &machines, NEW).await.unwrap();
        assert_eq!(machines.ended(), ["s-app"]);
        let press = press.lock().unwrap().take().expect("a press");
        assert_eq!(press.await.unwrap(), Some(b"new".to_vec()));
        // Ending that machine keeps the upload, and what the first one wrote is there too.
        node.end("s-next", Disposition::Live);
        assert_eq!(node.saved_file("new.txt"), b"new");
        assert_eq!(node.saved_file("by-the-app.txt"), b"app");
    }

    #[tokio::test]
    async fn a_machine_that_stays_or_a_run_refuses_the_file_and_nothing_is_stored() {
        let (node, queues) = awake();
        let head = node.head_hash();
        let stuck = MadeUp::stuck();
        let refused = add(&node, queues, &stuck, NEW).await;
        assert_eq!(refused.err(), Some(StatusCode::CONFLICT));

        // A run of vamd's own on the app's machine, and then a run's machine.
        node.add_run("s-app", "sys-1");
        assert!(refuse_upload(&node.store, SPACE).is_err());
        let machines = ending(&node);
        let refused = add(&node, queues, &machines, NEW).await;
        assert_eq!(refused.err(), Some(StatusCode::CONFLICT));
        node.close("s-app");
        node.add_session("s-run", Some("run-1"));
        assert!(refuse_upload(&node.store, SPACE).is_err());
        let refused = add(&node, queues, &machines, NEW).await;
        assert_eq!(refused.err(), Some(StatusCode::CONFLICT));
        assert!(machines.ended().is_empty());
        assert_eq!(node.head_hash(), head);
        assert!(!queues.is_held(SPACE));
    }

    #[tokio::test]
    async fn a_refused_path_leaves_the_apps_machine_alone() {
        let (node, queues) = awake();
        assert!(refuse_upload(&node.store, SPACE).is_ok());
        let machines = ending(&node);
        let refused = add(&node, queues, &machines, "skills/x").await;
        assert!(refused.is_err());
        assert!(machines.ended().is_empty());
    }

    fn paths(node: &Node, max: usize) -> (Vec<String>, bool) {
        let listing = list_files(&node.store, &node.layout, SPACE, max).unwrap();
        let paths = listing.files.into_iter().map(|f| f.path).collect();
        (paths, listing.truncated)
    }

    #[test]
    fn an_upload_that_was_on_its_way_never_reaches_a_removed_workspace() {
        let (node, _) = Node::with_bills(&[("a.txt", b"one")]);
        let put = || {
            put_file(
                &node.store,
                &node.layout,
                SPACE,
                "workspace/late.txt",
                b"late",
            )
        };
        for (state, status) in [("started", 409), ("done", 404)] {
            let conn = node.store.connection.lock().unwrap();
            conn.execute_batch(&format!(
                "DELETE FROM data_removals;
                 INSERT INTO data_removals (space_id, owner_user_id, page_id, folder, kind, state,
                     who, as_admin, created_at)
                 VALUES ('{SPACE}', 'alice', '', '', 'workspace', '{state}', 'alice', 0, 1)"
            ))
            .unwrap();
            drop(conn);
            assert_eq!(put().unwrap_err().status.as_u16(), status);
        }
        assert!(!node.head().contains(&"late.txt".to_string()));
    }

    #[test]
    fn data_files_come_from_the_history() {
        let (node, page) = Node::with_bills(&[("a.txt", b"one"), (".vam/x", b"hidden")]);
        node.add_version(
            &page,
            &crate::data_sets::tests::files(&[("a.txt", b"three"), ("sub/b.txt", b"new")]),
        );
        let data = "workspace/apps/bills/data";
        let all = [
            format!("{data}/a.txt"),
            format!("{data}/sub/b.txt"),
            "workspace/apps/bills/page.json".to_string(),
            "workspace/notes.md".to_string(),
        ];
        assert_eq!(paths(&node, 100), (all.to_vec(), false));
        assert_eq!(paths(&node, 2), (all[..2].to_vec(), true));
        let listing = list_files(&node.store, &node.layout, SPACE, 100).unwrap();
        assert_eq!(
            (listing.files[0].size_bytes, listing.files[0].mode),
            (5, 0o100_644)
        );
        let read = |path: &str| read_file(&node.store, &node.layout, SPACE, path);
        assert_eq!(read("workspace/apps/bills/data/a.txt").unwrap(), b"three");
        assert_eq!(read("workspace/notes.md").unwrap(), b"notes");
        let missing = read("workspace/apps/bills/data/nope.txt").unwrap_err();
        assert_eq!(missing.status, StatusCode::NOT_FOUND);

        // Unreadable data is never "not found", and the other files still come.
        node.damage(&page);
        for path in [
            "workspace/apps/bills/data/a.txt",
            "workspace/apps/bills/data/nope.txt",
        ] {
            let refused = read(path).unwrap_err();
            assert_eq!(refused.status, StatusCode::SERVICE_UNAVAILABLE, "{path}");
            assert!(refused.message.contains("apps/bills/data"));
            assert!(!refused.message.contains(".txt"), "{}", refused.message);
        }
        assert_eq!(paths(&node, 100), (all[2..].to_vec(), false));
        assert_eq!(read("workspace/notes.md").unwrap(), b"notes");
    }

    #[test]
    fn an_upload_into_a_data_folder_is_refused() {
        let (node, page) = Node::with_bills(&[("a.txt", b"one")]);
        let head = node.head_hash();
        let put = |path: &str| put_file(&node.store, &node.layout, SPACE, path, b"mine");
        for path in [
            "workspace/apps/bills/data",
            "workspace/apps/bills/data/a.txt",
            "workspace/apps/bills/data/new/b.txt",
        ] {
            let refused = put(path).unwrap_err();
            assert_eq!(refused.status, StatusCode::BAD_REQUEST, "{path}");
            assert!(refused.message.contains("data folder of an app"));
        }
        assert_eq!(node.head_hash(), head, "nothing changed");
        assert_eq!(node.newest(&page), [("a.txt".into(), b"one".to_vec())]);

        put("workspace/apps/bills/data2.txt").unwrap();
        put("workspace/apps/bills/logo.svg").unwrap();
        assert_ne!(node.head_hash(), head);
        assert!(node.head().contains(&"apps/bills/data2.txt".to_string()));
    }
}
