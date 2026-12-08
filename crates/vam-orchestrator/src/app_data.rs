//! App data folders (AD-5c.4): the `dataFolder` rule and the session-start read.
//!
//! An app's `page.json` may name a `dataFolder`, a folder under its app folder that a stopped
//! session keeps even when the rest of the turn rolls back. The value is written by the guest, so
//! it is checked twice: by [`validate_data_folder`] (the same rule lane 4's manifest check calls)
//! and again here against HEAD's own manifest (no link on the path, nothing outside the app
//! folder). The set is read once, at session start, and written to `app-data.json`; nothing later
//! reads HEAD for it again (DF-R5).

use std::collections::{BTreeSet, HashSet};

use vam_storage::app_data_state::{write_app_data_state, AppDataState};
use vam_storage::{Drive9Error, ManifestFile, MerkleManifest, WorkspaceManager};

use crate::events::TYPE_WORKSPACE_APP_DATA_DIR_REFUSED;
use crate::workflow::SqliteWorkflowStore;

/// The longest `page.json` read from HEAD (1 MiB).
pub const MAX_PAGE_JSON_BYTES: u64 = 1 << 20;
/// Most workspace names in a `dataFolder`.
const MAX_SEGMENTS: usize = 4;
/// Longest value echoed into an event, in characters.
const MAX_ECHO_CHARS: usize = 200;
/// Mode bits of a file type, and the symlink type, in a manifest's `mode_permissions`.
const S_IFMT: u32 = 0o170000;
const S_IFLNK: u32 = 0o120000;

/// Why a `dataFolder` value or path was refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Refusal {
    /// Fails the rule (empty, too long, a bad name, `.vam`).
    Invalid,
    /// Leaves the app folder (`..` or a leading `/`).
    OutsideAppFolder,
    /// The folder or a parent is a link in HEAD.
    Link,
}

impl Refusal {
    pub fn as_str(self) -> &'static str {
        match self {
            Refusal::Invalid => "invalid",
            Refusal::OutsideAppFolder => "outside_app_folder",
            Refusal::Link => "link",
        }
    }
}

/// A folder name: ASCII letters, digits, `-`, `_`, `.`; not `.`, `..` or `.vam`.
fn valid_name(name: &str) -> bool {
    !name.is_empty()
        && name != "."
        && name != ".."
        && !name.eq_ignore_ascii_case(".vam")
        && name.len() <= 255
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
}

/// DF-R1 rule part and DF-R28: a relative folder path of 1 to 4 valid workspace names, no `..`,
/// no leading `/`, no `.vam`. One trailing slash is dropped, so `data/` and `data` are the same
/// folder. Returns the normalised value.
pub fn validate_data_folder(value: &str) -> Result<String, Refusal> {
    if value.starts_with('/') {
        return Err(Refusal::OutsideAppFolder);
    }
    let trimmed = value.strip_suffix('/').unwrap_or(value);
    if trimmed.split('/').any(|s| s == "..") {
        return Err(Refusal::OutsideAppFolder);
    }
    let segments: Vec<&str> = trimmed.split('/').collect();
    if segments.len() > MAX_SEGMENTS || !segments.iter().all(|s| valid_name(s)) {
        return Err(Refusal::Invalid);
    }
    Ok(trimmed.to_string())
}

/// A `dataFolder` left out of the session's data folders.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Refused {
    /// The app folder, relative to `workspace/` (empty for `workspace/page.json`).
    pub app: String,
    /// The value as written (cut for the event).
    pub data_folder: String,
    pub reason: Refusal,
}

/// What the session-start read found.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct StartRead {
    /// Manifest paths (`workspace/<app>/<folder>`), sorted, no duplicates.
    pub dirs: Vec<String>,
    pub refused: Vec<Refused>,
}

fn is_link(file: &ManifestFile) -> bool {
    file.mode_permissions & S_IFMT == S_IFLNK
}

/// The data folders HEAD's `page.json` files name. Every `page.json` under `workspace/` with a
/// string `dataFolder` counts, published or not (tracker open question 3). `read` returns a
/// file's bytes; it is called only for a regular file of at most [`MAX_PAGE_JSON_BYTES`].
pub fn head_data_dirs(
    manifest: &MerkleManifest,
    mut read: impl FnMut(&ManifestFile) -> Result<Vec<u8>, Drive9Error>,
) -> Result<StartRead, Drive9Error> {
    let links: HashSet<&str> = manifest
        .files
        .iter()
        .filter(|f| is_link(f))
        .map(|f| f.path.as_str())
        .collect();
    let mut dirs = BTreeSet::new();
    let mut refused = Vec::new();
    for file in &manifest.files {
        let Some(app) = page_json_app(&file.path) else {
            continue;
        };
        if is_link(file) || file.size_bytes > MAX_PAGE_JSON_BYTES {
            continue;
        }
        // An unreadable page.json names no data folder: that folder then follows
        // the normal rollback, which is today's behaviour, rather than failing the start.
        let Ok(data) = read(file) else {
            tracing::warn!(path = %file.path, "page.json unreadable at session start; no data folder taken from it");
            continue;
        };
        if data.len() as u64 > MAX_PAGE_JSON_BYTES {
            continue;
        }
        let Ok(page) = serde_json::from_slice::<serde_json::Value>(&data) else {
            continue;
        };
        let Some(value) = page.get("dataFolder").and_then(|v| v.as_str()) else {
            continue;
        };
        let mut refuse = |reason| {
            refused.push(Refused {
                app: app.to_string(),
                data_folder: value.chars().take(MAX_ECHO_CHARS).collect(),
                reason,
            });
        };
        let folder = match validate_data_folder(value) {
            Ok(f) => f,
            Err(reason) => {
                refuse(reason);
                continue;
            }
        };
        let base = if app.is_empty() {
            "workspace".to_string()
        } else {
            format!("workspace/{app}")
        };
        let path = format!("{base}/{folder}");
        if vam_storage::validate_manifest_path(&path).is_err() {
            refuse(Refusal::Invalid);
            continue;
        }
        // The folder itself or any parent, down from `workspace/`, is a link in HEAD.
        let through_link = path
            .match_indices('/')
            .map(|(i, _)| &path[..i])
            .chain(std::iter::once(path.as_str()))
            .any(|prefix| links.contains(prefix));
        if through_link {
            refuse(Refusal::Link);
            continue;
        }
        dirs.insert(path);
    }
    Ok(StartRead {
        dirs: dirs.into_iter().collect(),
        refused,
    })
}

/// The app folder of a `workspace/**/page.json` manifest path.
fn page_json_app(path: &str) -> Option<&str> {
    let rest = path.strip_prefix("workspace/")?;
    if rest == "page.json" {
        return Some("");
    }
    rest.strip_suffix("/page.json")
}

/// Reads a file's chunks, never more than [`MAX_PAGE_JSON_BYTES`].
fn read_capped(wm: &WorkspaceManager, file: &ManifestFile) -> Result<Vec<u8>, Drive9Error> {
    let mut data = Vec::new();
    for chunk in &file.chunks {
        data.extend_from_slice(&wm.chunk_store().get_chunk(chunk)?);
        if data.len() as u64 > MAX_PAGE_JSON_BYTES {
            break;
        }
    }
    Ok(data)
}

/// Session start (DF-R3, DF-R29): reads HEAD's data folders, writes
/// `{dirs, checkpoint: null}` to the session's `app-data.json`, and returns what was refused.
/// Call it once, after `materialize` (which holds the workspace lease). A later change to HEAD or
/// to a `page.json` in the session changes nothing until the next session (DF-R5).
pub fn start_app_data(
    wm: &WorkspaceManager,
    workspace_id: &str,
    session_id: &str,
) -> Result<Vec<Refused>, Drive9Error> {
    let read = match wm.head_manifest(workspace_id)? {
        Some(manifest) => head_data_dirs(&manifest, |f| read_capped(wm, f))?,
        None => StartRead::default(),
    };
    write_app_data_state(
        wm.layout(),
        session_id,
        &AppDataState {
            dirs: read.dirs,
            checkpoint: None,
        },
    )?;
    Ok(read.refused)
}

/// Payload of `vam.v1.workspace.app_data_dir_refused`.
pub fn refused_payload(refused: &Refused) -> serde_json::Value {
    serde_json::json!({
        "app": refused.app,
        "dataFolder": refused.data_folder,
        "reason": refused.reason.as_str(),
    })
}

/// Writes one refused event per entry on the session's run. A session with no run (an app
/// session) has nowhere to put them and writes none.
pub fn emit_refused(store: &SqliteWorkflowStore, session_id: &str, refused: &[Refused]) {
    if refused.is_empty() {
        return;
    }
    let Ok(Some(run_id)) = store.find_run_id_for_session(session_id) else {
        return;
    };
    for r in refused {
        if let Err(e) = store.append_outbox_event(
            &run_id,
            TYPE_WORKSPACE_APP_DATA_DIR_REFUSED,
            &refused_payload(r).to_string(),
        ) {
            tracing::error!("failed to emit {TYPE_WORKSPACE_APP_DATA_DIR_REFUSED}: {e}");
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use vam_storage::app_data_state::read_app_data_state;
    use vam_storage::{
        CacheManager, ChunkStore, Drive9Config, E2fsImageIo, ManifestManager, StorageProfile,
    };

    use super::*;

    const WS: &str = "ws-a";
    const SESSION: &str = "sess-ad";
    const RUN: &str = "urn:vam:run:local.vam.dev/acme/run-app-data";

    fn page(folder: &str) -> Vec<u8> {
        serde_json::json!({"v": 1, "format": "blocks/1", "dataFolder": folder})
            .to_string()
            .into_bytes()
    }

    struct Rig {
        _dir: tempfile::TempDir,
        wm: Arc<WorkspaceManager>,
        manifests: ManifestManager,
        chunks: ChunkStore,
    }

    fn rig() -> Rig {
        let dir = tempfile::tempdir().expect("dir");
        let layout = Drive9Config::new(dir.path()).layout();
        let chunks = ChunkStore::new(layout.clone());
        let layout2 = layout.clone();
        let manifests = ManifestManager::new(layout.clone(), chunks.clone());
        let cache = CacheManager::new(layout.clone(), chunks.clone(), 1 << 24).expect("cache");
        let wm = Arc::new(WorkspaceManager::new(
            layout,
            chunks.clone(),
            ManifestManager::new(layout2, chunks.clone()),
            cache,
            Box::new(E2fsImageIo::new()),
        ));
        Rig {
            _dir: dir,
            wm,
            manifests,
            chunks,
        }
    }

    impl Rig {
        /// Commits a HEAD of `(path, mode, bytes)` files.
        fn head(&self, files: &[(&str, u32, Vec<u8>)]) {
            let mut manifest = MerkleManifest::new(WS.to_string(), None);
            for (path, mode, bytes) in files {
                let chunks = vam_storage::chunk_bytes(bytes)
                    .iter()
                    .map(|c| self.chunks.put_chunk(c).expect("chunk"))
                    .collect();
                manifest.files.push(ManifestFile {
                    path: path.to_string(),
                    size_bytes: bytes.len() as u64,
                    mode_permissions: *mode,
                    chunks,
                });
            }
            manifest.files.sort_by(|a, b| a.path.cmp(&b.path));
            let hash = self.manifests.commit_manifest(&manifest).expect("commit");
            self.manifests.write_head(WS, &hash).expect("head");
        }

        fn start(&self) -> Vec<Refused> {
            start_app_data(&self.wm, WS, SESSION).expect("start")
        }

        fn dirs(&self) -> Vec<String> {
            read_app_data_state(self.wm.layout(), SESSION)
                .expect("state")
                .dirs
        }
    }

    const FILE: u32 = 0o100644;

    #[test]
    fn app_data_rule_accepts_one_to_four_valid_names() {
        for ok in [
            "data",
            "data/",
            "a/b/c/d",
            "a/b/c/d/",
            "my-data_1.x",
            ".cache",
        ] {
            assert!(validate_data_folder(ok).is_ok(), "{ok}");
        }
        for bad in [
            "",
            "a//b",
            "data//",
            "a/b/c/d/e",
            ".",
            "./data",
            ".vam",
            "data/.vam/x",
            ".VAM",
            "a b",
            "a\\b",
            "a\0b",
            "dä",
            "data/\n",
        ] {
            assert_eq!(validate_data_folder(bad), Err(Refusal::Invalid), "{bad:?}");
        }
    }

    #[test]
    fn app_data_rule_calls_dot_dot_and_a_leading_slash_outside() {
        for bad in [
            "..",
            "../shared",
            "data/../../x",
            "a/..",
            "/etc",
            "/data",
            "../",
        ] {
            assert_eq!(
                validate_data_folder(bad),
                Err(Refusal::OutsideAppFolder),
                "{bad:?}"
            );
        }
    }

    #[test]
    fn app_data_normalising_drops_one_trailing_slash() {
        assert_eq!(validate_data_folder("data/").as_deref(), Ok("data"));
        assert_eq!(validate_data_folder("data").as_deref(), Ok("data"));
        assert_eq!(validate_data_folder("a/b/").as_deref(), Ok("a/b"));
    }

    #[test]
    fn app_data_dirs_come_from_every_page_json_normalised_and_sorted() {
        let r = rig();
        r.head(&[
            ("workspace/notes/page.json", FILE, page("data/")),
            ("workspace/apps/todo/page.json", FILE, page("store/db")),
            ("workspace/other/page.json", FILE, page("data")),
            ("workspace/dup/page.json", FILE, page("data/")),
            ("workspace/nodata/page.json", FILE, b"{\"v\":1}".to_vec()),
            (
                "workspace/notstring/page.json",
                FILE,
                b"{\"dataFolder\":3}".to_vec(),
            ),
            ("workspace/broken/page.json", FILE, b"{nope".to_vec()),
            ("workspace/notes/readme.md", FILE, page("x")),
            ("notes/page.json", FILE, page("outside-workspace")),
            ("workspace/page.json", FILE, page("root-data")),
        ]);
        assert!(r.start().is_empty());
        assert_eq!(
            r.dirs(),
            [
                "workspace/apps/todo/store/db",
                "workspace/dup/data",
                "workspace/notes/data",
                "workspace/other/data",
                "workspace/root-data",
            ]
        );
        assert_eq!(
            read_app_data_state(r.wm.layout(), SESSION)
                .unwrap()
                .checkpoint,
            None
        );
    }

    #[test]
    fn app_data_outside_the_app_folder_is_refused_and_left_out() {
        let r = rig();
        r.head(&[
            ("workspace/notes/page.json", FILE, page("../shared")),
            ("workspace/ok/page.json", FILE, page("data")),
            ("workspace/abs/page.json", FILE, page("/etc")),
            ("workspace/deep/page.json", FILE, page("a/b/c/d/e")),
        ]);
        let refused = r.start();
        assert_eq!(r.dirs(), ["workspace/ok/data"]);
        let got: Vec<_> = refused
            .iter()
            .map(|x| (x.app.as_str(), x.data_folder.as_str(), x.reason))
            .collect();
        // Manifest order is by path: abs, deep, notes.
        assert_eq!(
            got,
            [
                ("abs", "/etc", Refusal::OutsideAppFolder),
                ("deep", "a/b/c/d/e", Refusal::Invalid),
                ("notes", "../shared", Refusal::OutsideAppFolder),
            ]
        );
    }

    #[test]
    fn app_data_a_link_on_the_folder_or_a_parent_is_refused() {
        let r = rig();
        r.head(&[
            ("workspace/a/page.json", FILE, page("data")),
            ("workspace/a/data", 0o120777, b"/etc".to_vec()),
            ("workspace/b/page.json", FILE, page("x/y/data")),
            ("workspace/b/x", 0o120777, b"../../..".to_vec()),
            ("workspace/c/page.json", FILE, page("data")),
            ("workspace/c/data/f.txt", FILE, b"ok".to_vec()),
            // A link is never read as a page.
            ("workspace/d/page.json", 0o120777, page("data")),
        ]);
        let refused = r.start();
        assert_eq!(r.dirs(), ["workspace/c/data"]);
        assert_eq!(
            refused
                .iter()
                .map(|x| (x.app.as_str(), x.reason))
                .collect::<Vec<_>>(),
            [("a", Refusal::Link), ("b", Refusal::Link)]
        );
    }

    #[test]
    fn app_data_a_link_at_the_app_folder_is_refused() {
        let r = rig();
        r.head(&[
            ("workspace/app/page.json", FILE, page("data")),
            ("workspace/app", 0o120777, b"/".to_vec()),
        ]);
        let refused = r.start();
        assert!(r.dirs().is_empty());
        assert_eq!(refused[0].reason, Refusal::Link);
    }

    #[test]
    fn app_data_a_page_json_over_one_mib_is_not_read() {
        let r = rig();
        let mut big = page("data");
        big.extend(std::iter::repeat_n(
            b' ',
            (MAX_PAGE_JSON_BYTES as usize) + 1,
        ));
        r.head(&[("workspace/big/page.json", FILE, big)]);
        let mut manifest_read = 0;
        let m =
            r.wm.head_manifest(WS)
                .unwrap()
                .expect("head manifest present");
        let read = head_data_dirs(&m, |_| {
            manifest_read += 1;
            Ok(Vec::new())
        })
        .unwrap();
        assert_eq!(manifest_read, 0);
        assert!(read.dirs.is_empty() && read.refused.is_empty());
        assert!(r.start().is_empty());
        assert!(r.dirs().is_empty());
    }

    #[test]
    fn app_data_json_is_written_at_start_even_with_no_data_folders() {
        let r = rig();
        // No HEAD at all.
        assert!(r.start().is_empty());
        let path = vam_storage::app_data_state::app_data_path(r.wm.layout(), SESSION);
        assert_eq!(
            serde_json::from_slice::<serde_json::Value>(&std::fs::read(path).unwrap()).unwrap(),
            serde_json::json!({"dirs": [], "checkpoint": null})
        );
    }

    #[test]
    fn app_data_set_is_fixed_after_start_until_the_next_session() {
        let r = rig();
        r.head(&[("workspace/notes/page.json", FILE, page("data"))]);
        r.start();
        assert_eq!(r.dirs(), ["workspace/notes/data"]);
        // The page is edited and committed during the session: the file is not touched.
        r.head(&[("workspace/notes/page.json", FILE, page("other"))]);
        assert_eq!(r.dirs(), ["workspace/notes/data"]);
        // The next session reads HEAD again.
        start_app_data(&r.wm, WS, "sess-next").unwrap();
        let next = read_app_data_state(r.wm.layout(), "sess-next").unwrap();
        assert_eq!(next.dirs, ["workspace/notes/other"]);
    }

    #[test]
    fn app_data_start_after_materialize_reads_head() {
        let r = rig();
        r.head(&[("workspace/notes/page.json", FILE, page("data/"))]);
        r.wm.materialize(
            SESSION,
            WS,
            &StorageProfile::new("t".into(), 8 * 1024 * 1024),
            None,
            None,
            None,
        )
        .expect("materialize");
        r.start();
        assert_eq!(r.dirs(), ["workspace/notes/data"]);
    }

    fn store_with_run() -> SqliteWorkflowStore {
        let store = SqliteWorkflowStore::in_memory().expect("store");
        store
            .persist_run_spec(
                RUN,
                r#"{"inputs":{"prompt":"go"}}"#,
                Some(SESSION),
                "urn:vam:agent:test",
                None,
                "User::\"tester\"",
            )
            .expect("run");
        store
    }

    fn refused_one() -> Vec<Refused> {
        vec![Refused {
            app: "notes".into(),
            data_folder: "../shared".into(),
            reason: Refusal::OutsideAppFolder,
        }]
    }

    #[test]
    fn app_data_refusal_event_goes_on_the_sessions_run() {
        let store = store_with_run();
        emit_refused(&store, SESSION, &refused_one());
        let events = store.read_outbox_for_run(RUN, 0).expect("events");
        let got: Vec<_> = events
            .iter()
            .filter(|e| e.event_type == TYPE_WORKSPACE_APP_DATA_DIR_REFUSED)
            .collect();
        assert_eq!(got.len(), 1);
        let payload: serde_json::Value = serde_json::from_str(&got[0].payload).unwrap();
        assert_eq!(
            payload,
            serde_json::json!({
                "app": "notes",
                "dataFolder": "../shared",
                "reason": "outside_app_folder"
            })
        );
    }

    #[test]
    fn app_data_refusal_event_is_not_written_for_a_session_with_no_run() {
        let store = store_with_run();
        emit_refused(&store, "sess-app-only", &refused_one());
        let events = store.read_outbox_for_run(RUN, 0).expect("events");
        assert!(events
            .iter()
            .all(|e| e.event_type != TYPE_WORKSPACE_APP_DATA_DIR_REFUSED));
    }

    #[test]
    fn app_data_refused_value_is_cut_in_the_event() {
        let r = rig();
        let long = format!("../{}", "x".repeat(5000));
        r.head(&[("workspace/n/page.json", FILE, page(&long))]);
        let refused = r.start();
        assert_eq!(refused[0].data_folder.chars().count(), MAX_ECHO_CHARS);
    }
}
