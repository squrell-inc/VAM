//! The `page_publish` host built-in agent tool (design `pages-artifacts-dashboard.md` section 4).
//!
//! The agent names a file it wrote in its workspace. vamd reads it from the newest complete turn
//! commit of the Space (never the live files), checks it with the lane 1 cleaner, writes one page
//! manifest (`index.html`, `clean.json` and the assets, as chunks in the shared content store)
//! and then the `pages` and `page_versions` rows, and posts an `outbox.card` event unless `show`
//! is false. Run, owner, Space and agent come from the leased run, never from the arguments.
//!
//! A Blocks card (kind `card`) is read as `page.blocks`, `page.json` if present, the snapshot file
//! `page.json` names (else `snapshot.json` beside `page.blocks` if present) and the assets the
//! program names, and nothing else (PG-R44). Lane 1's `vam_spec::blocks::check` judges it at
//! publish (refusal: `page_refused: <issues>`); the version stores those sources and assets as
//! chunks and no HTML (PG-R45); the page GET renders `html` and `clean` from the stored snapshot
//! (PG-R46). An app (kind `app`) is published from its `page.json` with its Blocks page, handler
//! and files (lane 4). An app made of files is published from its `app.blocks`: the files are
//! read, the run's machine checks the SQL, and VAM makes the `page.json` (full-apps FA-R30 to
//! FA-R34). Then, in its place in the Space's line, the app's data is looked at with the new files
//! before the version is stored, and prepared after (`in_the_line`, FA-R35, FA-R38, FA-R73,
//! FA-R74).
//!
//! On the process backend the commit is a manifest of chunks; on a microVM it is a private copy
//! of the guest's image, read through `walk_ext4_image` with an only-list (entry first, then
//! the files the cleaner names). Limits: 10 publishes a minute per run, 40 assets and 20 MiB a
//! version, 200 pages a Space, 20 versions a page.

use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use vam_spec::workspace_path::{place, Place, SKILLS_MOUNT};

use serde_json::{json, Value};
use vam_page::{CleanOptions, CleanPage, FileSource, IssueKind, PageIssue, ReadError};
use vam_spec::app_ask::Column;
use vam_spec::app_core::{CoreAsk, OldTables, MAX_FAULTS};
use vam_spec::app_files::{self, App, Files};
use vam_spec::app_place::At;
use vam_spec::blocks::fit::{self, Contents};
use vam_spec::blocks::layout;
use vam_spec::widget_size::WidgetSize;
use vam_storage::app_data_state::LastSave;
use vam_storage::{
    chunk_bytes, normalize_workspace_file_path, ChunkStore, Drive9Layout, ManifestFile,
    ManifestManager, MerkleManifest,
};

use crate::data_sets::moving::{Mover, TurnFiles};
use crate::data_sets::publishing::TurnData;
use crate::data_sets::reading;
use crate::data_sets::starting::report_moves;
use crate::manager::SessionManager;
use crate::page_clean::{guarded, CHECK_BUDGET, CHECK_FAILED};
use crate::pages::{NewVersion, PageRow, Published, Shown, VersionRow, MAX_PAGES_PER_SPACE};
use crate::session::ToolCatalogEntry;
use crate::small_app::{self, CheckFound, NoAnswer, CANT_RUN};
use crate::turn_commit::TurnCommitRow;
use crate::workflow::SqliteWorkflowStore;
use vam_spec::small_app::{self as small_app_rules, NotMade, ReadApp, NOT_CHECKED, TOO_BIG};

pub(crate) mod card;
mod in_the_line;
pub(crate) mod restore;
mod shared;

pub const TOOL: &str = "page_publish";
pub const MAX_TITLE_CHARS: usize = 120;
pub const MAX_REFRESH_CHARS: usize = 1000;
/// The folder of a copy that may or may not have arrived (team-apps TA-R132).
const BEING_MADE: &str = "page_refused: the folder may be there; take a new copy";
/// A publish from a linked folder for which there is no card with a yes (team-apps TA-R137).
const NOT_APPROVED: &str =
    "page_refused: this publish of a shared app was not approved, publish again";
/// What the answer says when a publish to a shared app asked for a refresh (team-apps TA-R140).
const NO_REFRESH: &str = "`refresh` was left out: a shared app is not refreshed by an agent";
/// The warning of a failed prepare when the chat could not be marked for its words.
const NOT_PREPARED: &str = "The app is published, but VAM could not make its tables and screen";
/// Prefix of a page manifest's file name in the Space's manifest folder.
pub const MANIFEST_PREFIX: &str = "page-";
const INDEX_FILE: &str = "index.html";
const CLEAN_FILE: &str = "clean.json";
const ASSET_DIR: &str = "assets/";
/// A Blocks version's stored sources (no `index.html` and no `clean.json`: PG-R45).
const BLOCKS_FILE: &str = "blocks/page.blocks";
const BLOCKS_JSON: &str = "blocks/page.json";
const BLOCKS_SNAPSHOT: &str = "blocks/snapshot.json";
/// Caps on what a Blocks card reads besides the assets.
const BLOCKS_SOURCE_MAX: usize = 256 * 1024;
const BLOCKS_SNAPSHOT_MAX: usize = 1024 * 1024;
/// Publishes one run may make in a window (PG-R6).
pub const MAX_PUBLISHES_PER_WINDOW: usize = 10;
pub const RATE_WINDOW: Duration = Duration::from_secs(60);
/// Assets and bytes one version may hold (PG-R12): the cleaner's own caps, checked again here.
pub const MAX_ASSETS: usize = 40;
pub const MAX_VERSION_BYTES: usize = 20 * 1024 * 1024;
/// Most files one image read may take in one pass (the entry, or the files the cleaner named).
const IMAGE_READ_TOTAL: u64 = (MAX_VERSION_BYTES as u64) + 4 * 1024 * 1024;
/// Most times the image is walked for one page (the entry, then what each read names).
const IMAGE_PASSES: usize = 6;

/// Publish times per run in the last window: the run's own rate (PG-R6). Kept in memory: a
/// restart forgets it, as it forgets the run's lease.
#[derive(Debug, Default)]
pub struct PublishRate {
    windows: Mutex<HashMap<String, VecDeque<Instant>>>,
}

impl PublishRate {
    /// Counts one call at `now`; `false` when the run already made 10 in the last minute.
    pub fn allow(&self, run_id: &str, now: Instant) -> bool {
        let Ok(mut all) = self.windows.lock() else {
            return true;
        };
        // Other runs' empty windows are dropped as we pass, so the map does not grow.
        all.retain(|_, w| {
            w.back()
                .is_some_and(|t| now.saturating_duration_since(*t) < RATE_WINDOW)
        });
        let window = all.entry(run_id.to_string()).or_default();
        while window
            .front()
            .is_some_and(|t| now.saturating_duration_since(*t) >= RATE_WINDOW)
        {
            window.pop_front();
        }
        if window.len() >= MAX_PUBLISHES_PER_WINDOW {
            return false;
        }
        window.push_back(now);
        true
    }
}

#[cfg(test)]
impl PublishRate {
    fn forget(&self, run_id: &str) {
        self.windows.lock().unwrap().remove(run_id);
    }
}

fn publish_rate() -> &'static PublishRate {
    static RATE: std::sync::OnceLock<PublishRate> = std::sync::OnceLock::new();
    RATE.get_or_init(PublishRate::default)
}

/// Most warnings the answer for an app carries (UA-R5). The stored report keeps all of them.
const MAX_ANSWER_WARNINGS: usize = 10;

/// What a publish of an app with a `page.json` hears (full-apps FA-R404). It asks for nothing: such
/// an app, the Today app among them, is published as before.
const OLD_FORMAT_WARNING: &str =
    "This app is of the older kind, with a page.json. It is published \
    and keeps working. This format goes away in a later version of VAM.";
/// Where that warning stands in the stored report.
const OLD_FORMAT_PATH: &str = "/format";

/// The content types the asset route serves (lane 1's allow-list).
pub const ASSET_TYPES: &[&str] = &[
    "image/png",
    "image/jpeg",
    "image/webp",
    "image/gif",
    "image/avif",
    "image/svg+xml",
    "font/woff2",
];

/// Catalog entry: a host tool of the host's own. The agent's permission rules decide whether it
/// is offered (`builtin:page_publish`), as for any built-in.
pub fn catalog_entry() -> ToolCatalogEntry {
    ToolCatalogEntry {
        tool_name: TOOL.to_string(),
        command: "host".to_string(),
        entrypoint: TOOL.to_string(),
        digest: vam_spec::validation::host_tool_digest(TOOL),
        side_effect: vam_spec::v1::SideEffectClass::MutableLocal as i32,
        skill_name: String::new(),
        approval_required: false,
        brings_outside_words: false,
    }
}

/// Why a call did not publish.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PublishError {
    /// A bad argument: a tool error naming the field.
    Field(String),
    /// A typed answer (`page_not_saved`, `page_refused: ...`): the tool result text.
    Typed(String),
    /// VAM could not read or write something it needs. The words are for the host log.
    Fault(String),
}

impl PublishError {
    pub fn text(&self) -> &str {
        match self {
            PublishError::Field(t) | PublishError::Typed(t) | PublishError::Fault(t) => t,
        }
    }
}

fn typed(text: impl Into<String>) -> PublishError {
    PublishError::Typed(text.into())
}

fn fault(text: impl Into<String>) -> PublishError {
    PublishError::Fault(text.into())
}

fn field(text: impl Into<String>) -> PublishError {
    PublishError::Field(text.into())
}

/// The checked arguments of one call.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Args {
    /// The entry file, relative to the workspace.
    pub path: String,
    pub kind: String,
    pub title: String,
    pub size: Option<WidgetSize>,
    pub refresh: Option<String>,
    pub show: bool,
}

fn string_arg(args: &prost_types::Struct, name: &str) -> Result<Option<String>, PublishError> {
    use prost_types::value::Kind as K;
    match args.fields.get(name).and_then(|v| v.kind.as_ref()) {
        None | Some(K::NullValue(_)) => Ok(None),
        Some(K::StringValue(s)) => Ok(Some(s.clone())),
        _ => Err(field(format!("page_publish: {name} must be a string"))),
    }
}

/// What `size` takes, for its errors (AH-R305).
const SIZES: &str = "1x1, 2x1, 2x2, 4x2, 4x3, s, m or l";

/// Whether a page of this kind has a size on the dashboard (AH-R305).
fn has_size(kind: &str) -> bool {
    matches!(kind, "card" | "app")
}

/// Checks the arguments (PG-R1, PG-R3 to PG-R5, PG-R33, PG-R34). Field errors name the field.
pub fn parse_args(args: &prost_types::Struct) -> Result<Args, PublishError> {
    use prost_types::value::Kind as K;
    let title = string_arg(args, "title")?
        .ok_or_else(|| field("page_publish: title is required, 1 to 120 characters"))?;
    let n = title.trim().chars().count();
    if n == 0 || title.chars().count() > MAX_TITLE_CHARS {
        return Err(field("page_publish: title must be 1 to 120 characters"));
    }
    let bad_size = || field(format!("page_publish: size must be {SIZES}"));
    let size = match string_arg(args, "size").map_err(|_| bad_size())? {
        None => None,
        Some(text) => Some(WidgetSize::from_agent(&text).ok_or_else(bad_size)?),
    };
    let refresh = string_arg(args, "refresh")?;
    if let Some(refresh) = &refresh {
        if refresh.chars().count() > MAX_REFRESH_CHARS {
            return Err(field(
                "page_publish: refresh must be at most 1000 characters",
            ));
        }
    }
    let show = match args.fields.get("show").and_then(|v| v.kind.as_ref()) {
        None | Some(K::NullValue(_)) => true,
        Some(K::BoolValue(b)) => *b,
        _ => return Err(field("page_publish: show must be true or false")),
    };
    let kind = string_arg(args, "kind")?
        .ok_or_else(|| field("page_publish: kind is required: card, document, deck or app"))?;
    if !matches!(kind.as_str(), "card" | "document" | "deck" | "app") {
        return Err(typed(format!(
            "kind_not_supported: kind `{kind}` cannot be published yet; use card, document, deck or app"
        )));
    }
    if size.is_some() && !has_size(&kind) {
        return Err(field(format!(
            "page_publish: size is only for kind card or app, and takes {SIZES}"
        )));
    }
    let raw = string_arg(args, "path")?.ok_or_else(|| field("page_publish: path is required"))?;
    let path = normalize_entry_path(&raw)?;
    if kind == "app" && !vam_spec::small_app::is_small_app(&path) {
        // Else the path names the app folder's `page.json` (AP-R1), in a folder of its own.
        let (dir, name) = path.rsplit_once('/').unwrap_or(("", path.as_str()));
        if name != crate::app_manifest::MANIFEST_FILE || dir.is_empty() {
            return Err(field(
                "page_publish: for kind app, path must be apps/<name>/app.blocks (the name is 1 to 64 of a-z, 0-9, - and _) or name page.json inside the app folder, such as apps/counter/page.json",
            ));
        }
    }
    Ok(Args {
        path,
        kind,
        title: title.trim().to_string(),
        size,
        refresh,
        show,
    })
}

/// The workspace-relative entry path, or `page_not_found_in_workspace` when it leaves the
/// workspace.
pub(crate) fn normalize_entry_path(raw: &str) -> Result<String, PublishError> {
    let not_found = || {
        typed(format!(
            "page_not_found_in_workspace: `{raw}` is not a file in the workspace"
        ))
    };
    let mut rel = vam_spec::validation::entry_path(raw).to_string();
    // The long address of a workspace file names that file (BA-R106).
    if rel.starts_with('/') {
        match place(&rel, SKILLS_MOUNT) {
            Ok(Place::Workspace(below)) => rel = below,
            _ => return Err(not_found()),
        }
    }
    if rel.is_empty() {
        return Err(not_found());
    }
    let normalized =
        normalize_workspace_file_path(&format!("workspace/{rel}")).map_err(|_| not_found())?;
    normalized
        .strip_prefix("workspace/")
        .map(str::to_string)
        .filter(|p| !p.is_empty())
        .ok_or_else(not_found)
}

/// A [`FileSource`] over one turn commit's manifest. Every file it hands out is remembered, so
/// storing the assets reads nothing a second time (PG-R7).
struct CommitFiles {
    store: ChunkStore,
    manifest: Arc<MerkleManifest>,
    /// The commit's app data, which its list leaves out (DS-R248).
    data: TurnData,
    read: Arc<Mutex<HashMap<String, Vec<u8>>>>,
}

impl FileSource for CommitFiles {
    fn read(&self, path: &str, max_bytes: usize) -> Result<Vec<u8>, ReadError> {
        let Ok(full) = normalize_workspace_file_path(&format!("workspace/{path}")) else {
            return Err(ReadError::Missing);
        };
        let Some(file) = self.manifest.files.iter().find(|f| f.path == full) else {
            return match self.data.read(&full, max_bytes as u64) {
                Ok(bytes) => bytes.ok_or(ReadError::Missing),
                Err(bytes) => Err(ReadError::TooLarge { bytes }),
            };
        };
        if file.size_bytes > max_bytes as u64 {
            return Err(ReadError::TooLarge {
                bytes: file.size_bytes,
            });
        }
        let mut data = Vec::with_capacity(file.size_bytes as usize);
        for chunk in &file.chunks {
            match self.store.get_chunk(chunk) {
                Ok(bytes) => data.extend_from_slice(&bytes),
                Err(e) => {
                    tracing::debug!(path, error = %e, "page publish: chunk not read");
                    return Err(ReadError::Missing);
                }
            }
        }
        if let Ok(mut read) = self.read.lock() {
            read.insert(path.to_string(), data.clone());
        }
        Ok(data)
    }
}

impl PageFiles for CommitFiles {
    fn list(&self, root: &str) -> Vec<(String, u64)> {
        let prefix = format!("workspace/{root}");
        self.manifest
            .files
            .iter()
            .filter_map(|f| Some((f.path.strip_prefix(&prefix)?.to_string(), f.size_bytes)))
            .collect()
    }
}

/// Turns the cleaner's refusal into the typed answer (PG-R10, PG-R11). An asset the commit does
/// not hold is `asset_missing: <path>`, one whose magic bytes are off the list `asset_type:
/// <path>`; anything else is `page_refused: <every issue>`.
fn refusal(issues: &[PageIssue]) -> PublishError {
    let named = |issue: &PageIssue| -> Option<String> {
        let start = issue.message.find('`')? + 1;
        let end = start + issue.message[start..].find('`')?;
        Some(issue.message[start..end].to_string())
    };
    if let Some(first) = issues.iter().find(|i| i.kind == IssueKind::TooManyAssets) {
        return typed(format!("too_large: {}", first.message));
    }
    if let Some(first) = issues.first() {
        let code = match first.kind {
            IssueKind::AssetMissing => Some("asset_missing"),
            IssueKind::AssetType => Some("asset_type"),
            _ => None,
        };
        if let (Some(code), Some(path)) = (code, named(first)) {
            return typed(format!("{code}: {path}"));
        }
    }
    let list = issues
        .iter()
        .map(|i| i.to_string())
        .collect::<Vec<_>>()
        .join("\n");
    typed(format!("page_refused: {list}"))
}

/// The fixed document a version's `index.html` holds, built from the clean page.
pub fn index_html(page: &CleanPage) -> String {
    let esc = |s: &str| {
        s.replace('&', "&amp;")
            .replace('<', "&lt;")
            .replace('>', "&gt;")
            .replace('"', "&quot;")
    };
    let lang = page
        .lang
        .as_deref()
        .map(|l| format!(" lang=\"{}\"", esc(l)))
        .unwrap_or_default();
    // `\/` is `/` inside CSS, so a stray close tag cannot end the style block.
    let css = page.css.replace("</", "<\\/");
    format!(
        "<!doctype html>\n<html{lang}><head><meta charset=\"utf-8\"><title>{}</title><style>{css}</style></head><body>{}</body></html>\n",
        esc(&page.title),
        page.body
    )
}

/// What one publish stored.
#[derive(Debug, Clone)]
pub struct Stored {
    pub manifest_hash: String,
    pub bytes_total: i64,
    pub asset_count: i64,
}

pub(crate) fn manifest_file_name(hash: &str) -> String {
    format!("{MANIFEST_PREFIX}{hash}")
}

/// Serialises a page manifest as `page-<hash>` in the Space's manifest folder (skipped when it
/// already exists) and returns its hash.
fn write_page_manifest(
    layout: &Drive9Layout,
    space_id: &str,
    manifest: &MerkleManifest,
) -> Result<String, String> {
    let hash = manifest.hash().map_err(|e| e.to_string())?;
    let body = manifest.serialize().map_err(|e| e.to_string())?;
    let path = layout.manifest_path(space_id, &manifest_file_name(&hash));
    if !path.exists() {
        let dir = path.parent().ok_or("manifest folder")?;
        std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
        // A name starting `.` is skipped by the content sweep until the rename.
        let tmp = dir.join(format!(".tmp-page-{hash}"));
        std::fs::write(&tmp, body.as_bytes()).map_err(|e| e.to_string())?;
        std::fs::rename(&tmp, &path).map_err(|e| {
            let _ = std::fs::remove_file(&tmp);
            e.to_string()
        })?;
    }
    Ok(hash)
}

/// Writes the chunks and then the page manifest (a valid `MerkleManifest`, named `page-<hash>`
/// in the Space's manifest folder), before any row (PG-R13, PG-R36).
pub fn store_page(
    layout: &Drive9Layout,
    space_id: &str,
    page: &CleanPage,
    asset_bytes: &[(String, Vec<u8>)],
) -> Result<Stored, String> {
    let mut files = vec![
        (INDEX_FILE.to_string(), index_html(page).into_bytes()),
        (
            CLEAN_FILE.to_string(),
            serde_json::to_vec(page).map_err(|e| e.to_string())?,
        ),
    ];
    for (path, bytes) in asset_bytes {
        files.push((format!("{ASSET_DIR}{path}"), bytes.clone()));
    }
    store_files(layout, space_id, &files, asset_bytes.len() as i64)
}

/// Writes `files` (manifest path and bytes) as chunks and one page manifest; the shared core of
/// a document's and a Blocks card's store.
pub fn store_files(
    layout: &Drive9Layout,
    space_id: &str,
    files: &[(String, Vec<u8>)],
    asset_count: i64,
) -> Result<Stored, String> {
    let chunks = ChunkStore::new(layout.clone());
    let mut manifest = MerkleManifest::new(space_id.to_string(), None);
    let mut put = |path: String, bytes: &[u8]| -> Result<(), String> {
        let mut hashes = Vec::new();
        for payload in chunk_bytes(bytes) {
            hashes.push(chunks.put_chunk(&payload).map_err(|e| e.to_string())?);
        }
        manifest.files.push(ManifestFile {
            path,
            size_bytes: bytes.len() as u64,
            mode_permissions: 0o100644,
            chunks: hashes,
        });
        Ok(())
    };
    for (path, bytes) in files {
        put(path.clone(), bytes)?;
    }
    manifest.files.sort_by(|a, b| a.path.cmp(&b.path));
    let hash = write_page_manifest(layout, space_id, &manifest)?;
    Ok(Stored {
        manifest_hash: hash,
        bytes_total: manifest.files.iter().map(|f| f.size_bytes as i64).sum(),
        asset_count,
    })
}

// ---- kind app (AP-R1 to AP-R6) ------------------------------------------------------------

/// A [`FileSource`] whose paths are relative to the app folder.
struct AppFolder<'a> {
    files: &'a dyn PageFiles,
    root: String,
}

impl FileSource for AppFolder<'_> {
    fn read(&self, path: &str, max_bytes: usize) -> Result<Vec<u8>, ReadError> {
        self.files.read(&format!("{}{path}", self.root), max_bytes)
    }
}

/// The files a version is about to pin, as a print style may use them: a file that is not pinned
/// (in the data folder, say) would be gone when the page is opened (CO-R209).
struct PinnedNow<'a>(&'a [(String, Result<Vec<u8>, ReadError>)]);

impl FileSource for PinnedNow<'_> {
    fn read(&self, path: &str, max_bytes: usize) -> Result<Vec<u8>, ReadError> {
        match self.0.iter().find(|(rel, _)| rel == path) {
            Some((_, Ok(b))) if b.len() > max_bytes => Err(ReadError::TooLarge {
                bytes: b.len() as u64,
            }),
            Some((_, read)) => read.clone(),
            None => Err(ReadError::Missing),
        }
    }
}

/// What a checked app folder hands the store.
struct AppOut {
    /// Paths relative to the app folder, bytes.
    pinned: Vec<(String, Vec<u8>)>,
    /// `(path, message)` from the settings (UA-R5).
    settings_warnings: Vec<(String, String)>,
    /// `(path, message)` from the Blocks check (UA-R5).
    blocks_warnings: Vec<(String, String)>,
    /// What wastes the width of the screen (AL-R262).
    layout_warnings: Vec<String>,
    contents: Contents,
    data: Option<DataFolder>,
    trial: Option<Trial>,
}

/// The data folder of a version that is about to be published.
struct DataFolder {
    /// Relative to the workspace.
    folder: String,
    /// Whether the commit's list has a file in it.
    has_files: bool,
}

fn manifest_error(e: crate::app_manifest::ManifestError) -> PublishError {
    typed(e.text())
}

fn invalid_at(pointer: &str, message: impl std::fmt::Display) -> PublishError {
    manifest_error(crate::app_manifest::ManifestError::Invalid {
        pointer: pointer.to_string(),
        message: message.to_string(),
    })
}

fn read_error_text(e: &ReadError) -> String {
    match e {
        ReadError::Missing => "the file is not in the newest saved step".to_string(),
        ReadError::TooLarge { bytes } => format!("the file is {bytes} bytes, over its limit"),
    }
}

/// The app check as a job: `entry` is the app folder's `page.json`. The same job runs over a
/// manifest (process backend) and over an image copy (microVM), where it is repeated until every
/// file it asked for has been read (PG-R35).
fn app_job(entry: &str) -> Job<AppOut> {
    let entry = entry.to_string();
    let mut job = Job::new(move |files| check_app(&entry, files));
    job.app = true;
    job
}

/// Reads `page.json`, the Blocks page and the snapshot, checks them (AP-R1 to AP-R5) and reads
/// the files to pin (AP-R6): the app folder's files, leaving out the `dataFolder` and the
/// `snapshot` file.
fn check_app(entry: &str, files: &dyn PageFiles) -> Result<AppOut, PublishError> {
    use crate::app_manifest as am;
    use vam_spec::blocks::PrintCssError;
    let root = root_of(entry);
    let folder = AppFolder {
        files,
        root: root.clone(),
    };
    let raw = folder
        .read(am::MANIFEST_FILE, am::MAX_MANIFEST_BYTES)
        .map_err(|e| invalid_at("", format!("page.json: {}", read_error_text(&e))))?;
    let value: Value = serde_json::from_slice(&raw)
        .map_err(|e| invalid_at("", format!("page.json is not valid JSON ({e})")))?;
    let manifest = am::validate(&value).map_err(manifest_error)?;
    let print_file = manifest.print_css.clone().map_err(manifest_error)?;
    manifest.accent.clone().map_err(manifest_error)?;

    // The files to pin (AP-R6); every one counts against the version caps.
    let skip_dir = manifest.data_folder.as_ref().map(|d| format!("{d}/"));
    let listed = files.list(&root);
    let data = manifest.data_folder.as_ref().map(|folder| DataFolder {
        folder: format!("{root}{folder}"),
        has_files: listed
            .iter()
            .any(|(rel, _)| skip_dir.as_deref().is_some_and(|d| rel.starts_with(d))),
    });
    let chosen: Vec<(String, u64)> = listed
        .into_iter()
        .filter(|(rel, _)| {
            !rel.is_empty()
                && manifest.snapshot.as_deref() != Some(rel.as_str())
                && !skip_dir.as_deref().is_some_and(|d| rel.starts_with(d))
        })
        .collect();
    let total: u64 = chosen.iter().map(|(_, n)| n).sum();
    if total > am::MAX_PINNED_BYTES {
        return Err(typed(format!(
            "page_refused: the app folder's files are {total} bytes; the limit is {}",
            am::MAX_PINNED_BYTES
        )));
    }

    // Everything is asked for before any of it is judged: on an image that makes one pass.
    let pinned: Vec<(String, Result<Vec<u8>, ReadError>)> = chosen
        .into_iter()
        .map(|(rel, size)| {
            let read = folder.read(&rel, size as usize);
            (rel, read)
        })
        .collect();
    let program = folder.read(&manifest.page, 1024 * 1024);
    let snapshot_read = manifest
        .snapshot
        .as_ref()
        .map(|name| (name, folder.read(name, am::MAX_SNAPSHOT_BYTES)));

    let print_check = print_file
        .as_deref()
        .map(|name| (name, vam_spec::blocks::print_css(name, &PinnedNow(&pinned))));

    let program = program.map_err(|e| {
        invalid_at(
            "/page",
            format!("{}: {}", manifest.page, read_error_text(&e)),
        )
    })?;
    let program = String::from_utf8(program)
        .map_err(|_| invalid_at("/page", format!("{} is not UTF-8 text", manifest.page)))?;

    // A declared snapshot that is not in the commit is the same as none (the app may start empty).
    let snapshot: Option<Value> = match snapshot_read {
        None => None,
        Some((name, Ok(bytes))) => Some(
            serde_json::from_slice(&bytes)
                .map_err(|e| invalid_at("/snapshot", format!("{name} is not valid JSON ({e})")))?,
        ),
        Some((_, Err(ReadError::Missing))) => None,
        Some((name, Err(e))) => {
            return Err(invalid_at(
                "/snapshot",
                format!("{name}: {}", read_error_text(&e)),
            ))
        }
    };
    if !manifest.has_schema && snapshot.is_none() {
        return Err(invalid_at(
            "/schema",
            "an app needs a schema in page.json or a readable snapshot file to check its data against",
        ));
    }

    let opts = vam_spec::blocks::CheckOptions {
        kind: vam_spec::blocks::Kind::App,
        files: Some(&folder),
        app: None,
        stored: false,
    };
    let checked =
        vam_spec::blocks::check(&program, Some(&manifest.value), snapshot.as_ref(), &opts)
            .map_err(|failed| {
                use vam_spec::blocks::Code;
                // An action the page uses that page.json does not list is a manifest fault (AP-R4).
                if let Some(i) = failed.issues.iter().find(|i| i.code == Code::UnknownAction) {
                    return invalid_at(
                        "/actions",
                        format!("{} ({}, line {})", i.message, manifest.page, i.line),
                    );
                }
                let list = failed
                    .issues
                    .iter()
                    .map(|i| format!("{} {}:{}: {}", i.path, i.line, i.col, i.message))
                    .collect::<Vec<_>>()
                    .join("\n");
                typed(format!("page_refused: {list}"))
            })?;
    let blocks_warnings = checked
        .warnings
        .iter()
        .map(|w| (w.path.clone(), w.message.clone()))
        .collect();

    // The print style is checked here, because a trial drawing never refuses an app (CO-R206).
    let print = match print_check {
        Some((name, Err(e @ PrintCssError::Missing))) => {
            return Err(invalid_at("/printCss", format!("{name}: {e}")))
        }
        Some((_, Err(PrintCssError::Refused(why)))) => {
            return Err(typed(format!("page_refused: {why}")))
        }
        Some((_, Ok(css))) => Some(css),
        None => None,
    };

    let mut out = Vec::with_capacity(pinned.len());
    for (rel, read) in pinned {
        let bytes =
            read.map_err(|e| typed(format!("page_not_saved: `{rel}`: {}", read_error_text(&e))))?;
        out.push((rel, bytes));
    }
    // Last, so every other refusal reads as it did before the settings existed (UA-R4).
    am::check_publish_rules(&manifest, &checked.asking_actions).map_err(manifest_error)?;
    Ok(AppOut {
        pinned: out,
        settings_warnings: am::risky_name_warnings(&manifest),
        blocks_warnings,
        layout_warnings: layout::warnings(&checked.program),
        contents: fit::contents_of(&checked),
        data,
        // With no data there are no rows to be too many.
        trial: snapshot.map(|data| Trial {
            checked,
            data,
            print,
            root,
        }),
    })
}

/// Where the rows warning stands in the stored report (AL-R113).
const ROWS_PATH: &str = "/rows";
/// Where the warning about a `Filter` stands there (AL-R330).
const FILTER_PATH: &str = "/filter";
/// Where the warnings about the data of an app made of files stand there (FA-R35, FA-R38).
const DATA_PATH: &str = "/data";

/// A page to draw once more before it is published, to see whether today's data fits.
struct Trial {
    checked: vam_spec::blocks::Checked,
    data: Value,
    print: Option<String>,
    root: String,
}

/// The files a job was handed, by workspace-relative path.
struct GivenFiles(HashMap<String, Vec<u8>>);

impl FileSource for GivenFiles {
    fn read(&self, path: &str, max_bytes: usize) -> Result<Vec<u8>, ReadError> {
        match self.0.get(path) {
            None => Err(ReadError::Missing),
            Some(b) if b.len() > max_bytes => Err(ReadError::TooLarge {
                bytes: b.len() as u64,
            }),
            Some(b) => Ok(b.clone()),
        }
    }
}

impl Trial {
    /// What only a drawing with today's data shows, each with its place in the report: lists that
    /// are cut because the page is too big (AL-R113), then each `Filter` with too many values
    /// (AL-R330). A page that can't be drawn says nothing: that is not the publish's to say.
    fn warnings(&self, files: &dyn FileSource) -> Vec<(String, String)> {
        let scoped = Scoped {
            inner: files,
            root: self.root.clone(),
        };
        let theme = vam_spec::blocks::Theme::default();
        let draw =
            |print| vam_spec::blocks::draw(&self.checked, &self.data, &theme, &scoped, print);
        let drawn = match self.print.as_deref() {
            Some(css) => draw(Some(css)).or_else(|_| draw(None)),
            None => draw(None),
        };
        let Ok(drawn) = drawn else {
            return Vec::new();
        };
        let rows = drawn.row_limit.map(|most| {
            format!(
                "With today's data this page is too big. Each table and list shows at most {most} \
                 rows. Set a lower limit, or show totals."
            )
        });
        let filters = drawn.crowded.iter().map(|filter| {
            format!(
                "Filter \"{}\" has {} values today and shows the first {}. Set options, or filter \
                 by a field with fewer values.",
                filter.field,
                filter.values,
                vam_spec::blocks::MAX_CHOICES
            )
        });
        rows.map(|text| (ROWS_PATH.to_string(), text))
            .into_iter()
            .chain(filters.map(|text| (FILTER_PATH.to_string(), text)))
            .collect()
    }
}

/// The time for the warnings of a publish. The tests run thousands at once on a small machine,
/// where an unoptimised drawing of a long list takes more than the real limit.
const DATA_BUDGET: Duration = if cfg!(test) {
    Duration::from_secs(30)
} else {
    CHECK_BUDGET
};

/// The warnings of [`Trial::warnings`]. The drawing and the search for a limit have `budget`; when
/// they fail or run out of it, there are none.
async fn data_warnings(
    trial: Trial,
    files: HashMap<String, Vec<u8>>,
    budget: Duration,
) -> Vec<(String, String)> {
    let files = GivenFiles(files);
    let said = guarded(budget, move || Ok::<_, ()>(trial.warnings(&files))).await;
    said.ok().and_then(Result::ok).unwrap_or_default()
}

/// Where a fit warning stands in the stored report (AH-R310).
const FIT_PATH: &str = "/size";
/// Where a layout warning stands there (AL-R262).
const LAYOUT_PATH: &str = "/layout";

/// An app version stores its pinned files as they are (no `index.html`); each counts as an asset
/// against lane 2's caps (PG-R12).
fn prepare_app(
    read: Read<AppOut>,
    judged_at: Option<WidgetSize>,
    from_data: Vec<(String, String)>,
) -> Prepared {
    let AppOut {
        pinned,
        settings_warnings,
        blocks_warnings,
        layout_warnings,
        contents,
        data,
        trial: _,
    } = read.value;
    let mut warnings: Vec<(String, String)> = layout_warnings
        .into_iter()
        .map(|text| (LAYOUT_PATH.to_string(), text))
        .collect();
    warnings.extend(settings_warnings);
    let fit = judged_at.and_then(|size| fit::warning(&contents, size));
    warnings.extend(fit.map(|text| (FIT_PATH.to_string(), text)));
    warnings.extend(from_data);
    warnings.extend(blocks_warnings);
    // Last in the list; the answer keeps it also when there are more than it carries.
    warnings.push((OLD_FORMAT_PATH.to_string(), OLD_FORMAT_WARNING.to_string()));
    let cut = warnings.len() > MAX_ANSWER_WARNINGS;
    let mut version = app_version(pinned, warnings, data);
    if let Some(last) = version.answer_warnings.last_mut().filter(|_| cut) {
        *last = OLD_FORMAT_WARNING.to_string();
    }
    version
}

/// An app version of `pinned` files, with the warnings as `(path, message)`.
fn app_version(
    pinned: Vec<(String, Vec<u8>)>,
    warnings: Vec<(String, String)>,
    data: Option<DataFolder>,
) -> Prepared {
    let mut version = Prepared {
        data,
        small: None,
        asset_count: pinned.len(),
        asset_bytes: pinned.iter().map(|(_, b)| b.len()).sum(),
        clean_report: String::new(),
        files: pinned,
        answer_warnings: Vec::new(),
    };
    version.warn(warnings);
    version
}

// ---- an app made of files (full-apps FA-R30 to FA-R34) --------------------------------------

/// The publish of an app that another publish changed since it was checked (FA-R63).
const PUBLISHED_MEANWHILE: &str = "page_not_saved: the app was published meanwhile; publish again";
/// The most characters of a published change file that a refusal shows (FA-R62).
const MAX_PUBLISHED_SHOWN: usize = 4000;
/// The app's data folder, in the app folder.
const SMALL_DATA: &str = "data";

/// The files of an app made of files, and what they say.
struct SmallApp {
    files: Files,
    /// Or the reader's faults, told after those of the published change files.
    app: Result<App, PublishError>,
    /// Relative to the workspace.
    data: DataFolder,
}

/// An app made of files that was checked, with what its publish still needs in the line.
struct Small {
    /// The files as they are published.
    files: Files,
    checked: vam_spec::blocks::Checked,
    /// Whether the publish says how the app fits (AH-R308).
    judged: bool,
    warnings: Vec<(String, String)>,
    /// Where the warnings from the app's data belong in `warnings`.
    rows_at: usize,
    /// The first screen of an app with screens, which the look's data is of.
    first: Option<vam_spec::app_place::At>,
    /// The newest published version of the app, if one is kept (FA-R62, FA-R63).
    published: Option<small_app::Published>,
    /// The page as the check saw it: its id and version, `None` before a first publish.
    seen: Option<(String, i64)>,
}

impl Small {
    /// The warnings of the publish with what the look found: what it says of the data first, and
    /// those of too many rows where an old app has them. `root` is the app folder. Says also
    /// whether any of them came from the data.
    async fn warnings_after(
        self,
        root: String,
        looked: in_the_line::Looked,
    ) -> (Vec<(String, String)>, bool) {
        let mut from_data = looked.warning.is_some();
        let Small {
            checked,
            judged,
            mut warnings,
            rows_at,
            first,
            ..
        } = self;
        if let Some(data) = looked.data.filter(|_| judged) {
            let data = match &first {
                Some(at) => vam_spec::blocks::with_here(&data, at),
                None => data,
            };
            let trial = Trial {
                checked,
                data,
                print: None,
                root,
            };
            let rows = data_warnings(trial, HashMap::new(), CHECK_BUDGET).await;
            from_data |= !rows.is_empty();
            warnings.splice(rows_at..rows_at, rows);
        }
        if let Some(text) = looked.warning {
            warnings.insert(0, (DATA_PATH.to_string(), text));
        }
        (warnings, from_data)
    }
}

/// The reading of an app made of files as a job; `entry` is its `app.blocks`.
fn small_app_job(entry: &str) -> Job<SmallApp> {
    let entry = entry.to_string();
    let mut job = Job::new(move |files| read_small_app(&entry, files));
    job.app = true;
    job
}

/// `page_refused:` with each of `lines` on its own line.
fn refused(lines: &[impl ToString]) -> PublishError {
    typed(small_app_rules::refused(lines))
}

/// Reads the folder of an app made of files and lets the shared reader judge it (FA-R31,
/// FA-R32). `data/` is left out; names and sizes are checked before any file is read.
fn read_small_app(entry: &str, files: &dyn PageFiles) -> Result<SmallApp, PublishError> {
    let root = root_of(entry);
    let folder = AppFolder {
        files,
        root: root.clone(),
    };
    let data_prefix = format!("{SMALL_DATA}/");
    let listed = files.list(&root);
    let data = DataFolder {
        folder: format!("{root}{SMALL_DATA}"),
        has_files: listed
            .iter()
            .any(|(name, _)| name.starts_with(&data_prefix)),
    };
    let chosen: Vec<(&str, u64)> = listed
        .iter()
        .filter(|(name, _)| !name.is_empty() && !name.starts_with(&data_prefix))
        .map(|(name, bytes)| (name.as_str(), *bytes))
        .collect();
    if let Some(faults) = app_files::too_large(&chosen) {
        return Err(refused(&faults));
    }

    // Everything is asked for before any of it is judged: on an image that makes one pass.
    // A file that is none of an app's is judged by its name alone.
    let read: Vec<(&str, Result<Vec<u8>, ReadError>)> = chosen
        .into_iter()
        .map(|(name, bytes)| {
            if app_files::is_app_file(name) {
                (name, folder.read(name, bytes as usize))
            } else {
                (name, Ok(Vec::new()))
            }
        })
        .collect();
    let mut raw = BTreeMap::new();
    for (name, read) in read {
        let bytes =
            read.map_err(|e| typed(format!("page_not_saved: `{name}`: {}", read_error_text(&e))))?;
        raw.insert(name.to_string(), bytes);
    }
    let ReadApp { files, app } = small_app_rules::read_app(raw).map_err(|f| refused(&f))?;
    Ok(SmallApp {
        files,
        app: app.map_err(|faults| refused(&faults)),
        data,
    })
}

/// Which page this is and at which version, to see whether another publish came between.
fn version_of(page: Option<&PageRow>) -> Option<(String, i64)> {
    page.map(|page| (page.page_id.clone(), page.current_version))
}

/// One line for each published change file that is gone, renamed or says something else, with its
/// published text after it when that is short enough to read (FA-R62).
fn changed_published(published: &Files, files: &Files) -> Vec<String> {
    let kept = |name: &str, text: &str| {
        let new = files.get(name);
        new.is_some_and(|new| app_files::same_statements(text, new))
    };
    published
        .iter()
        .filter(|(name, text)| small_app::is_change(name) && !kept(name, text))
        .take(MAX_FAULTS)
        .flat_map(|(name, text)| {
            let words = format!(
                "{name} is published and can't change. Put it back, and add a new file for a new \
                 change"
            );
            let short = text.chars().count() <= MAX_PUBLISHED_SHOWN;
            [Some(words), short.then(|| text.trim_end().to_string())]
        })
        .flatten()
        .collect()
}

/// Compares with what is published, sends the check to the machine of the agent's own run, then
/// checks the page against what it answered (FA-R32, FA-R34, FA-R62, FA-R63). Nothing is in the
/// line and nothing is saved.
async fn prepare_small_app(
    at: &in_the_line::Publishing<'_>,
    read: SmallApp,
    judged_at: Option<WidgetSize>,
) -> Result<Prepared, PublishError> {
    let SmallApp { files, app, data } = read;
    let (store, layout, space_id, path) = (at.store, at.layout, at.space_id, at.path);
    let not_checked = |why: String| {
        tracing::warn!(space = space_id, why, "an app could not be checked");
        typed(NOT_CHECKED)
    };
    let page = store
        .page_at(space_id, path)
        .map_err(|_| fault("page_not_saved: the page could not be recorded"))?;
    let published = match &page {
        Some(page) => {
            let read = || small_app::published(store, layout, space_id, page);
            crate::app_call::off_the_runtime(read).map_err(|why| {
                tracing::warn!(page = %page.page_id, why, "the published files were not read");
                fault("page_not_saved: the published app could not be read")
            })?
        }
        None => None,
    };
    let old = match &published {
        Some(published) => {
            let changed = changed_published(&published.files, &files);
            if !changed.is_empty() {
                return Err(refused(&changed));
            }
            let tables = published.files.get("tables.sql").cloned();
            Some(OldTables {
                tables: tables.unwrap_or_default(),
                changes: published.changes,
            })
        }
        None => None,
    };
    // After the published files: a gap that a removed one leaves is told as that (FA-R62).
    let app = app?;
    let target = at
        .machine()
        .ok_or_else(|| not_checked("the run's machine is not there".to_string()))?;
    // Nothing is saved after a check (FA-R41), also not by what an earlier request left open. A
    // press holds the Space's line while it runs, and its permit is its own then. In an app's own
    // place the publish holds the line itself.
    let idle = at.place.is_none().then(|| {
        let queues = crate::app_queue::queues();
        queues.try_idle_turn(space_id)
    });
    if !matches!(idle, Some(None)) {
        store.app_data.take_back(&target.session_id);
    }
    drop(idle);
    let answered = small_app::ask(&target, path, files.clone(), CoreAsk::Check { old }, false)
        .await
        .map_err(|e| match e {
            NoAnswer::CantRun => typed(CANT_RUN),
            // A check has no data folder.
            NoAnswer::NoData => not_checked("the check was answered as for data".to_string()),
            NoAnswer::Hung(why) | NoAnswer::Unreachable(why) | NoAnswer::Bad { why, .. } => {
                not_checked(why)
            }
        })?;
    let columns = match small_app::judge_check(&app, &answered) {
        Some(CheckFound::Columns(columns)) => columns,
        Some(CheckFound::Wrong(lines)) => return Err(refused(&lines)),
        None => return Err(not_checked("the answer can't be used".to_string())),
    };
    let shapes = small_app_rules::trusted_shapes(&app, &answered);
    let tried = answered.core.tried;
    let checked = guarded(CHECK_BUDGET * 5, move || {
        check_small_page(files, &app, &columns, &shapes, &tried, data, judged_at)
    })
    .await;
    let mut version = checked.unwrap_or_else(|()| Err(typed(CHECK_FAILED)))?;
    if let Some(small) = &mut version.small {
        small.published = published;
        small.seen = version_of(page.as_ref());
    }
    Ok(version)
}

/// Makes the `page.json` of an app made of files, checks `app.blocks` against it (FA-R34,
/// FA-R37) and gives the version to store: the files as they are, and that `page.json`.
fn check_small_page(
    files: Files,
    app: &App,
    columns: &BTreeMap<String, Vec<Column>>,
    shapes: &BTreeMap<String, Value>,
    tried: &[serde_json::Map<String, Value>],
    data: DataFolder,
    judged_at: Option<WidgetSize>,
) -> Result<Prepared, PublishError> {
    use crate::app_manifest as am;
    // The reader of the files keeps every rule of `page.json`, so a break is VAM's own fault.
    let broken = |why: String| {
        fault(format!(
            "page_not_saved: the made page.json breaks a rule ({why})"
        ))
    };
    let max_secs = am::call_max_secs();
    let (manifest, made) = small_app_rules::made_page_json(app, columns, shapes, max_secs)
        .map_err(|e| match e {
            NotMade::TooBig => typed(TOO_BIG),
            NotMade::Broken(why) => broken(why),
        })?;
    let mut page_json = small_app_rules::page_json(app, columns, max_secs);
    small_app_rules::shaped(&mut page_json, shapes);
    let first = vam_spec::app_place::first(&page_json);
    let checked = small_app_rules::page_faults_tried(&files, app, &page_json, tried)
        .map_err(|faults| refused(&faults))?;
    am::check_publish_rules(&manifest, &checked.asking_actions).map_err(|e| broken(e.text()))?;

    let mut warnings: Vec<(String, String)> = layout::warnings_of(&checked, "app.blocks")
        .into_iter()
        .map(|text| (LAYOUT_PATH.to_string(), text))
        .collect();
    let risky = vam_spec::small_app::risky_name_warnings(app);
    warnings.extend(
        risky
            .into_iter()
            .map(|(file, text)| (format!("/{file}"), text)),
    );
    let fit = judged_at.and_then(|size| fit::warning(&fit::contents_of(&checked), size));
    warnings.extend(fit.map(|text| (FIT_PATH.to_string(), text)));
    let rows_at = warnings.len();
    let of_file = |file: &str, text: String| (format!("/{file}"), text);
    let of_files = app.warnings.iter();
    warnings.extend(of_files.map(|w| of_file(&w.file, w.to_string())));
    warnings.extend(checked.warnings.iter().map(|w| {
        let text = vam_spec::small_app::warning_line(w);
        of_file(w.file.as_deref().unwrap_or("app.blocks"), text)
    }));

    let mut pinned: Vec<(String, Vec<u8>)> = files
        .iter()
        .map(|(name, text)| (name.clone(), text.clone().into_bytes()))
        .collect();
    pinned.push((am::MANIFEST_FILE.to_string(), made));
    let mut version = app_version(pinned, warnings.clone(), Some(data));
    version.small = Some(Box::new(Small {
        files,
        checked,
        judged: judged_at.is_some(),
        warnings,
        rows_at,
        first,
        published: None,
        seen: None,
    }));
    Ok(version)
}

/// The file list of a stored app version: `(path, bytes)` (the pinned files).
pub fn read_app_files(
    layout: &Drive9Layout,
    space_id: &str,
    manifest_hash: &str,
) -> Result<Vec<(String, u64)>, String> {
    let manifest = load_manifest(layout, space_id, manifest_hash)?;
    Ok(manifest
        .files
        .iter()
        .map(|f| (f.path.clone(), f.size_bytes))
        .collect())
}

/// One pinned file of an app version (`path` relative to the app folder), or `None` when the
/// version does not hold it. The call path reads `page.json` this way: vamd uses the manifest
/// pinned at publish, never the live file.
pub fn read_app_file(
    layout: &Drive9Layout,
    space_id: &str,
    manifest_hash: &str,
    path: &str,
) -> Result<Option<Vec<u8>>, String> {
    let manifest = load_manifest(layout, space_id, manifest_hash)?;
    read_file(&ChunkStore::new(layout.clone()), &manifest, path)
}

/// What a template copy needs (AP-R43).
pub struct CopyRequest<'a> {
    /// The template page (an app page).
    pub template: &'a crate::pages::PageRow,
    /// The manifest of the template's pinned version.
    pub manifest_hash: &'a str,
    /// The caller, who owns the new Space and page.
    pub owner: &'a str,
    pub space_id: &'a str,
}

/// Whether `file` of the pinned version of the app at `page_path` stays out of a workspace that is
/// filled from the pin: the `page.json` that VAM made for an app made of files, with which its
/// next publish would be refused (FA-R39).
pub(crate) fn stays_out_of_workspace(page_path: &str, file: &str) -> bool {
    file == crate::app_manifest::MANIFEST_FILE && vam_spec::small_app::is_small_app(page_path)
}

/// Copies a template into a new Space: the pinned version's app files become the Space's first
/// commit (workspace HEAD; the pin holds no data folder file and no snapshot), then the copy is
/// published as an app page of the caller's. The version has no run and no chat card. The files
/// were checked when the template was published, so they are stored as they are.
pub fn publish_copy(
    store: &SqliteWorkflowStore,
    layout: &Drive9Layout,
    req: &CopyRequest<'_>,
) -> Result<Published, PublishError> {
    let failed = |what: &str, e: String| typed(format!("page_not_saved: {what} ({e})"));
    let template = req.template;
    let manifest = load_manifest(layout, &template.space_id, req.manifest_hash)
        .map_err(|e| failed("the template could not be read", e))?;
    let chunks = ChunkStore::new(layout.clone());
    let root = root_of(&template.path);
    // DF-R26: the copy's data folder starts empty. The pin should hold none of it; any file under
    // the template's `dataFolder`, and its snapshot file, is dropped here all the same.
    let (skip_dir, skip_snapshot) = pinned_data_paths(&manifest, &chunks);
    let mut files: Vec<(String, Vec<u8>)> = Vec::with_capacity(manifest.files.len());
    for file in &manifest.files {
        if skip_dir
            .as_deref()
            .is_some_and(|d| file.path.starts_with(d))
            || skip_snapshot.as_deref() == Some(file.path.as_str())
        {
            continue;
        }
        let bytes = read_file(&chunks, &manifest, &file.path)
            .map_err(|e| failed("the template could not be read", e))?
            .unwrap_or_default();
        files.push((file.path.clone(), bytes));
    }

    // The first commit: the files at the template's own path in the new workspace.
    let mut head = MerkleManifest::new(req.space_id.to_string(), None);
    let in_workspace = files
        .iter()
        .filter(|(rel, _)| !stays_out_of_workspace(&template.path, rel));
    for (rel, bytes) in in_workspace {
        let mut hashes = Vec::new();
        for payload in chunk_bytes(bytes) {
            hashes.push(
                chunks
                    .put_chunk(&payload)
                    .map_err(|e| failed("the files could not be stored", e.to_string()))?,
            );
        }
        head.files.push(ManifestFile {
            path: format!("workspace/{root}{rel}"),
            size_bytes: bytes.len() as u64,
            mode_permissions: 0o100644,
            chunks: hashes,
        });
    }
    head.files.sort_by(|a, b| a.path.cmp(&b.path));
    let manager = ManifestManager::new(layout.clone(), chunks);
    let head_hash = manager
        .commit_manifest(&head)
        .map_err(|e| failed("the first commit could not be written", e.to_string()))?;
    manager
        .write_head(req.space_id, &head_hash)
        .map_err(|e| failed("the first commit could not be written", e.to_string()))?;

    let stored = store_files(layout, req.space_id, &files, files.len() as i64)
        .map_err(|e| failed("the page could not be stored", e))?;
    store
        .publish_page_version(&NewVersion {
            owner_user_id: req.owner,
            space_id: req.space_id,
            path: &template.path,
            kind: "app",
            title: &template.title,
            size: template.size,
            refresh_note: None,
            agent_urn: &template.agent_urn,
            agent_version: &template.agent_version,
            thread_id: "",
            manifest_hash: &stored.manifest_hash,
            source_manifest: Some(&head_hash),
            run_id: "",
            call_id: "",
            bytes_total: stored.bytes_total,
            asset_count: stored.asset_count,
            clean_report: "[]",
            published_by: Some(req.owner),
            made_from: None,
        })
        .map_err(|_| failed("the page could not be recorded", String::new()))
        .inspect(|_| {
            // Its own empty history (DS-R247). What fails here is made at the first start.
            match Mover::new(store, layout).move_space(req.space_id) {
                Ok(moved) => report_moves(store, None, &moved.apps),
                Err(reason) => tracing::warn!(
                    space = req.space_id,
                    reason = reason.as_str(),
                    "the data set of a copied app was not made"
                ),
            }
        })
}

/// `(data folder prefix with a trailing slash, snapshot path)` named by the pinned `page.json`.
fn pinned_data_paths(
    manifest: &MerkleManifest,
    chunks: &ChunkStore,
) -> (Option<String>, Option<String>) {
    let app = read_file(chunks, manifest, crate::app_manifest::MANIFEST_FILE)
        .ok()
        .flatten()
        .and_then(|raw| serde_json::from_slice::<Value>(&raw).ok())
        .and_then(|v| crate::app_manifest::validate(&v).ok());
    match app {
        Some(a) => (a.data_folder.map(|d| format!("{d}/")), a.snapshot),
        None => (None, None),
    }
}

/// Where the run's files and identity come from.
struct RunContext {
    owner: String,
    space_id: String,
    thread_id: String,
    agent_urn: String,
    agent_version: String,
}

fn run_context(
    store: &SqliteWorkflowStore,
    session_id: &str,
    run_id: &str,
) -> Result<RunContext, PublishError> {
    let unreadable = || fault("page_not_saved: the run could not be read");
    if run_id.trim().is_empty() {
        return Err(typed("page_publish needs a run"));
    }
    let owner = store.run_owner_user_id(run_id).map_err(|_| unreadable())?;
    let (space_id, _) = crate::run_checkpoint::thread_scope_for_session(store, session_id, run_id)
        .map_err(|_| unreadable())?;
    let (spec_json, _, agent_urn) = store
        .get_run_spec_context(run_id)
        .map_err(|_| unreadable())?;
    let spec = spec_json.and_then(|j| {
        vam_spec::encoding::json_to_proto::<vam_spec::v1::RunSpec>("vam.v1.RunSpec", &j).ok()
    });
    let (thread_id, agent_version, spec_urn) = spec
        .map(|s| {
            let version = s
                .agent_ref
                .as_ref()
                .and_then(|r| r.version.as_ref())
                .map(|v| format!("{}.{}.{}", v.major, v.minor, v.patch))
                .unwrap_or_default();
            let urn = s
                .agent_ref
                .as_ref()
                .and_then(|r| r.resource_id.as_ref())
                .map(|i| i.urn.clone())
                .unwrap_or_default();
            (s.thread_id.trim().to_string(), version, urn)
        })
        .unwrap_or_default();
    // In an App's Space the owner is the App owner (PG-R39). A run there starts as that owner, and
    // a Space has one owner, so this never differs from the run's own; it is stated here so the
    // rule does not depend on how the run was started.
    let owner = store
        .app_owner_of_space(&space_id)
        .ok()
        .flatten()
        .unwrap_or(owner);
    Ok(RunContext {
        owner,
        space_id,
        thread_id,
        agent_urn: agent_urn.filter(|u| !u.is_empty()).unwrap_or(spec_urn),
        agent_version,
    })
}

/// Whether the run was started to refresh a pinned card. Its publish is not checked for fit, so a
/// refresh never leads the agent to change the look of a card (AH-R308).
fn is_card_refresh(store: &SqliteWorkflowStore, run_id: &str) -> bool {
    let source = store.run_source(run_id).ok().flatten();
    source.is_some_and(|source| source.starts_with(crate::card_refresh::SOURCE_PREFIX))
}

/// What the answer of the first publish of an app in a run says before the company's rules
/// (full-apps FA-R206).
const COMPANY_RULES: &str = "Your company's rules for apps, written by an admin. If this app \
    breaks one, change it and publish once more, unless the person asked for it. If not, do nothing.";

/// The `companyRules` part of the answer to the stored version of an app (FA-R206): only for the
/// first one of the run, and never in a run that only refreshes a pinned page, which nobody
/// watches and which must not change the app (AH-R308). Where VAM can't tell, there is none.
fn company_rules(
    store: &SqliteWorkflowStore,
    session_id: &str,
    run_id: &str,
    page_id: &str,
    version: i64,
) -> Option<String> {
    let rules = crate::app_rules::for_session(store, session_id);
    if rules.is_empty() {
        return None;
    }
    // Not `is_card_refresh`: that one takes an unreadable source for no refresh.
    let asked = store.run_source(run_id).and_then(|source| {
        let refresh = crate::card_refresh::SOURCE_PREFIX;
        Ok(!source.is_some_and(|source| source.starts_with(refresh))
            && store.is_first_app_of_run(run_id, page_id, version)?)
    });
    match asked {
        Ok(true) => Some(format!("{COMPANY_RULES}\n\n{rules}")),
        Ok(false) => None,
        Err(why) => {
            tracing::warn!("{run_id}: the answer has no rules for apps: {why}");
            None
        }
    }
}

/// The newest complete commit of the Space (PG-R2): the saved files a publish reads.
fn newest_save(
    store: &SqliteWorkflowStore,
    layout: &Drive9Layout,
    space_id: &str,
    session_id: &str,
    run_id: &str,
    path: &str,
) -> Result<TurnCommitRow, PublishError> {
    let mut commit = store
        .newest_complete_turn_commit_for_space(space_id)
        .map_err(|_| fault("page_not_saved: the saved files could not be read"))?
        .ok_or_else(|| {
            typed(format!(
                "page_not_saved: `{path}` is not saved yet; publish in a later step"
            ))
        })?;
    // On a microVM a turn's copy is a file in its session's folder, which goes when the session
    // ends. HEAD holds what an ended session left, so a run that publishes what an earlier one
    // wrote reads it there (DS-R249).
    if let Some(round) = crate::turn_commit::parse_image_token(&commit.manifest_hash) {
        let ended = commit.run_id != run_id || commit.session_id != session_id;
        let copy = layout.session_turn_image_path(&commit.session_id, round);
        if ended && !copy.exists() {
            let head = ManifestManager::new(layout.clone(), ChunkStore::new(layout.clone()))
                .read_head(space_id)
                .map_err(|_| typed("page_not_saved: the saved files could not be read"))?;
            if let Some(head) = head {
                commit.manifest_hash = head;
            }
        }
    }
    Ok(commit)
}

/// Where the files of one save are.
fn source_of(
    store: &SqliteWorkflowStore,
    layout: &Drive9Layout,
    space_id: &str,
    session_id: &str,
    round: u32,
    hash: &str,
) -> Result<Source, PublishError> {
    // Files by the entry's folder: from the manifest on the process backend, from the commit's
    // private image copy on a microVM (PG-R35).
    Ok(match crate::turn_commit::parse_image_token(hash) {
        Some(image) => Source::Image(layout.session_turn_image_path(session_id, image)),
        None => Source::Manifest {
            space_id: space_id.to_string(),
            hash: hash.to_string(),
            data: TurnData::new(store, layout, space_id, session_id, round)
                .map_err(|_| typed("page_not_saved: the saved files could not be read"))?,
        },
    })
}

/// One call of the tool, with what the run says about itself.
struct Ask {
    session_id: String,
    run_id: String,
    call_id: String,
    ctx: RunContext,
    args: Args,
    schedule_offered: bool,
}

/// What a publish to a shared app has beside that: the yes, and what starts a machine.
struct Shared {
    plan: card::PublishPlan,
    store: Arc<SqliteWorkflowStore>,
    manager: SessionManager,
}

/// Where the app of a publish is. The files are always those of the run's workspace.
struct AppAt {
    space_id: String,
    path: String,
}

/// Runs one call: `Ok` is the tool result text (`{"pageId","version","kind","title"}`, `"size"`
/// for a card or an app that has one, `"warnings"` when there are any, and `"companyRules"` as
/// [`company_rules`] says).
pub async fn run(
    store: &SqliteWorkflowStore,
    layout: Drive9Layout,
    session_id: &str,
    run_id: &str,
    call_id: &str,
    args: &prost_types::Struct,
    schedule_offered: bool,
) -> Result<String, PublishError> {
    let args = parse_args(args)?;
    let ctx = run_context(store, session_id, run_id)?;
    store
        .refuse_if_space_is_going(&ctx.space_id)
        .map_err(|e| typed(format!("page_not_saved: {e}")))?;
    // What the person said yes to on the card of a shared app, once (team-apps TA-R137).
    let plan = store.publish_cleared.take(session_id, call_id);
    // A linked folder publishes to the shared app and never makes one of its own (TA-R135).
    let folder = args.path.rsplit_once('/').filter(|_| args.kind == "app");
    let linked = match folder {
        Some((folder, _)) => store
            .linked_app(&ctx.space_id, folder)
            .map_err(|_| fault("page_not_saved: the page could not be recorded"))?,
        None => None,
    };
    match (&linked, &plan) {
        (Some(linked), _) if linked.being_made => return Err(typed(BEING_MADE)),
        (Some(_), None) => return Err(typed(NOT_APPROVED)),
        // The app was deleted since: the yes was not for an app of this folder's own.
        (None, Some(_)) => return Err(typed(card::CHANGED)),
        _ => {}
    }
    if !publish_rate().allow(run_id, Instant::now()) {
        return Err(typed(format!(
            "rate_limited: a run publishes at most {MAX_PUBLISHES_PER_WINDOW} pages a minute; wait and try again"
        )));
    }
    let ask = Ask {
        session_id: session_id.to_string(),
        run_id: run_id.to_string(),
        call_id: call_id.to_string(),
        ctx,
        args,
        schedule_offered,
    };
    let Some(plan) = plan else {
        return publish(store, &layout, &ask, None).await;
    };
    let (store, manager) = store
        .machines()
        .ok_or_else(|| typed("page_not_saved: the app's machine could not be started"))?;
    let shared = Shared {
        plan,
        store,
        manager,
    };
    // A task of its own: a call that is dropped leaves neither half a machine nor a version
    // without its tables.
    let task =
        tokio::spawn(async move { publish(&shared.store, &layout, &ask, Some(&shared)).await });
    task.await.unwrap_or_else(|e| {
        tracing::error!("a publish of a shared app stopped unexpectedly: {e}");
        Err(fault("page_not_saved: the publish stopped unexpectedly"))
    })
}

/// The publish of `ask`: of a page of the run's workspace, or with `shared` of the shared app.
async fn publish(
    store: &SqliteWorkflowStore,
    layout: &Drive9Layout,
    ask: &Ask,
    shared: Option<&Shared>,
) -> Result<String, PublishError> {
    let Ask {
        session_id,
        run_id,
        call_id,
        ctx,
        args,
        schedule_offered,
    } = ask;
    let (session_id, run_id, call_id) = (session_id.as_str(), run_id.as_str(), call_id.as_str());
    let recorded = || fault("page_not_saved: the page could not be recorded");
    let folder = args.path.rsplit_once('/').map_or("", |(folder, _)| folder);
    let call = shared.map(|shared| shared::Call {
        store,
        ctx,
        session_id,
        run_id,
        call_id,
        folder,
        plan: &shared.plan,
    });
    let at = match shared {
        Some(Shared { plan, .. }) => {
            let page = store
                .get_page_any_owner(&plan.page_id)
                .map_err(|_| recorded())?;
            let a_place = |page: &PageRow| store.is_app_place(&page.space_id).unwrap_or(false);
            let page = page.filter(a_place).ok_or_else(|| typed(card::CHANGED))?;
            // The card is for an app made of files with this title, and for no other call.
            let for_this = args.kind == "app"
                && vam_spec::small_app::is_small_app(&args.path)
                && args.title == plan.title;
            if !for_this {
                return Err(typed(card::CHANGED));
            }
            AppAt {
                space_id: page.space_id,
                path: page.path,
            }
        }
        None => AppAt {
            space_id: ctx.space_id.clone(),
            path: args.path.clone(),
        },
    };
    // The save the card was for, else the newest one.
    let (saved_by, round, saved) = match shared {
        Some(Shared { plan, .. }) => (
            plan.save.session_id.clone(),
            plan.save.round,
            plan.save.hash.clone(),
        ),
        None => {
            let commit = newest_save(store, layout, &ctx.space_id, session_id, run_id, &args.path)?;
            (commit.session_id, commit.round, commit.manifest_hash)
        }
    };
    // A save that the card was for and that can't be read now is gone.
    let gone = |e: PublishError| match shared {
        Some(_) => typed(card::SAVE_GONE),
        None => e,
    };
    let source = source_of(store, layout, &ctx.space_id, &saved_by, round, &saved).map_err(gone)?;
    // Files that the commit's list leaves out because an app's data was deleted in their folder.
    let left_out = match &source {
        Source::Manifest { data, .. } => data.clone(),
        Source::Image(_) => TurnData::default(),
    };
    let page_now = || {
        store
            .page_at(&at.space_id, &at.path)
            .map_err(|_| recorded())
    };
    // The stated size, else the one the page has. A card always has one (AH-R306).
    let size_of = |page: Option<&PageRow>| {
        let kept = page.and_then(|page| page.size);
        let size = args.size.or(kept).filter(|_| has_size(&args.kind));
        size.or((args.kind == "card").then_some(WidgetSize::SMALL))
    };
    let known = page_now()?;
    let mut size = size_of(known.as_ref());
    let mut known = known.is_some();
    let judged_at =
        (!is_card_refresh(store, run_id)).then(|| size.unwrap_or(crate::pins::DEFAULT_SIZE));
    // The app's place in its line, and its machine. For a shared app both are taken before the
    // check, which needs that machine (TA-R138).
    let mut turn = None;
    let mut place = None;
    let mut prepared = if args.kind == "card" {
        let mut read = read_with(layout, source, &args.path, blocks_job(&args.path)).await?;
        let from_data = match (read.value.trial.take(), judged_at) {
            (Some(trial), Some(_)) => data_warnings(trial, read.files.clone(), DATA_BUDGET).await,
            _ => Vec::new(),
        };
        prepare_blocks(read, judged_at, from_data)?
    } else if args.kind == "app" && vam_spec::small_app::is_small_app(&args.path) {
        let job = small_app_job(&args.path);
        let read = read_with(layout, source, &args.path, job)
            .await
            .map_err(gone)?;
        if let (Some(call), Some(shared)) = (&call, shared) {
            let entered =
                shared::enter(call, &shared.store, &shared.manager, layout, &at.space_id).await?;
            (turn, place) = (Some(entered.0), Some(entered.1));
        }
        let in_line = in_the_line::Publishing {
            store,
            layout,
            session_id,
            run_id,
            space_id: &at.space_id,
            path: &at.path,
            place: place.as_ref(),
        };
        prepare_small_app(&in_line, read.value, judged_at).await?
    } else if args.kind == "app" {
        let mut read = read_with(layout, source, &args.path, app_job(&args.path)).await?;
        // A refresh of a pinned card hears nothing about its rows, so nothing is drawn for it.
        let from_data = match (read.value.trial.take(), judged_at) {
            (Some(trial), Some(_)) => data_warnings(trial, read.files.clone(), DATA_BUDGET).await,
            _ => Vec::new(),
        };
        prepare_app(read, judged_at, from_data)
    } else {
        let read = read_with(layout, source, &args.path, clean_job(&args.path)).await?;
        prepare_document(read, &args.path)?
    };

    // Caps (PG-R12): the cleaner enforces the version's, this checks what is about to be stored,
    // and a new page must fit the Space.
    // An app made of files may hold more files (FA-R241). Its change files don't count towards
    // them (FA-R60), and neither does the `page.json` that VAM made.
    let (files, most) = match &prepared.small {
        Some(small) => {
            let own = small.files.len() - small_app::change_count(&small.files) as usize;
            (own, app_files::MAX_FILES)
        }
        None => (prepared.asset_count, MAX_ASSETS),
    };
    if files > most || prepared.asset_bytes > MAX_VERSION_BYTES {
        return Err(typed(format!(
            "too_large: a version holds at most {most} files and {MAX_VERSION_BYTES} bytes"
        )));
    }
    let has_room = |data: Option<&DataFolder>, known: bool| {
        // A shared app is there already, and its data folder stays where it is.
        if shared.is_some() {
            return Ok(());
        }
        if let Some(data) = data {
            let has_files = data.has_files || left_out.has_files(&data.folder);
            check_data_folder(
                store,
                layout,
                &ctx.space_id,
                &args.path,
                &data.folder,
                has_files,
            )?;
        }
        if !known
            && store
                .count_pages_in_space(&ctx.space_id)
                .map_err(|_| recorded())?
                >= MAX_PAGES_PER_SPACE
        {
            return Err(typed(format!(
                "too_large: a Space holds at most {MAX_PAGES_PER_SPACE} pages"
            )));
        }
        Ok(())
    };
    has_room(prepared.data.as_ref(), known)?;

    // An app made of files takes its place in the Space's line, where its data is looked at with
    // the new files before anything is stored (FA-R35, FA-R73). The place is given back when this
    // ends.
    let small = prepared.small.take();
    let mut to_prepare = None;
    let mut data_warning = None;
    if let Some(small) = small {
        if turn.is_none() {
            turn = Some(in_the_line::turn(&at.space_id).await?);
        }
        store
            .refuse_if_space_is_going(&at.space_id)
            .map_err(|e| typed(format!("page_not_saved: {e}")))?;
        // Another publish may have been here while this one waited.
        let page = page_now()?;
        // What was compared at the check is not what is published now (FA-R63).
        if version_of(page.as_ref()) != small.seen {
            return Err(typed(PUBLISHED_MEANWHILE));
        }
        (size, known) = (size_of(page.as_ref()), page.is_some());
        let published = small.published.as_ref();
        let in_line = in_the_line::Publishing {
            store,
            layout,
            session_id,
            run_id,
            space_id: &at.space_id,
            path: &at.path,
            place: place.as_ref(),
        };
        let looked = in_the_line::look(&in_line, page.as_ref(), published, &small.files).await;
        // A refusal can say what the data of a shared app is like.
        if let (Some(call), Err(_)) = (&call, &looked) {
            shared::mark_words(call)?;
        }
        let looked = looked?;
        // Nothing is prepared on a machine that has lost the app's data.
        to_prepare = (!looked.data_missing).then(|| (small.files.clone(), looked.runs));
        data_warning = looked.warning.clone();
        let root = root_of(&args.path);
        let (said, from_data) = small.warnings_after(root, looked).await;
        if let Some(call) = call.as_ref().filter(|_| from_data) {
            shared::mark_words(call)?;
        }
        prepared.warn(said);
        // Meanwhile another publish may have taken the folder or the Space's last place.
        has_room(prepared.data.as_ref(), known)?;
    }

    let stored = {
        let (layout, space) = (layout.clone(), at.space_id.clone());
        let (files, count) = (prepared.files, prepared.asset_count as i64);
        tokio::task::spawn_blocking(move || store_files(&layout, &space, &files, count))
            .await
            .map_err(|_| fault("page_not_saved: the page could not be stored"))?
            .map_err(|e| {
                fault(format!(
                    "page_not_saved: the page could not be stored ({e})"
                ))
            })?
    };

    let clean_report = prepared.clean_report;
    let mut warnings = prepared.answer_warnings;
    // Asked once more right before the version is stored: the look and the trial were waits too.
    // What a refused publish has stored is named by no version.
    let unstore = || {
        if !store
            .page_manifest_in_use(&stored.manifest_hash)
            .unwrap_or(true)
        {
            delete_manifest(store, layout, &at.space_id, &stored.manifest_hash);
        }
    };
    let now = call.as_ref().map(shared::still).transpose();
    let now = now.inspect_err(|_| unstore())?;
    // The note of a shared app stays as it is (TA-R140).
    let refresh_note = match &now {
        Some((page, _)) => page.refresh_note.as_deref(),
        None => args.refresh.as_deref(),
    };
    let version = NewVersion {
        owner_user_id: &ctx.owner,
        space_id: &at.space_id,
        path: &at.path,
        kind: &args.kind,
        title: &args.title,
        size,
        refresh_note,
        agent_urn: &ctx.agent_urn,
        agent_version: &ctx.agent_version,
        thread_id: &ctx.thread_id,
        manifest_hash: &stored.manifest_hash,
        source_manifest: Some(&saved),
        run_id,
        call_id,
        bytes_total: stored.bytes_total,
        asset_count: stored.asset_count,
        clean_report: &clean_report,
        published_by: Some(&ctx.owner),
        made_from: shared.map(|shared| shared.plan.base),
    };
    let published = match shared {
        Some(Shared { plan, .. }) => {
            let shown = Shown {
                title: &plan.app_title,
                people: plan.people,
                opens_buttons: !plan.opens.is_empty(),
            };
            store
                .publish_to_shared_app(&version, &plan.page_id, &ctx.space_id, folder, &shown)
                .map_err(|_| recorded())
                .and_then(|out| match out {
                    Some(out) => Ok(out),
                    // The words of the check that the commit failed, when one has some.
                    None => {
                        call.as_ref().map(shared::still).transpose()?;
                        Err(typed(card::CHANGED))
                    }
                })
                .inspect_err(|_| unstore())?
        }
        None => store
            .publish_page_version(&version)
            .map_err(|_| recorded())?,
    };
    if shared.is_some() && args.refresh.is_some() {
        warnings.insert(0, NO_REFRESH.to_string());
    }

    if prepared.data.is_some() {
        settle_data(
            store,
            layout,
            &at.space_id,
            place.as_ref().map_or(session_id, |place| &place.session_id),
            run_id,
            &published.page_id,
            known,
        );
    }
    // The changes, the tables and the first screen, still in the line (FA-R38, FA-R74). A failure
    // is a warning: the publish stands.
    if let Some((files, runs)) = to_prepare {
        let in_line = in_the_line::Publishing {
            store,
            layout,
            session_id,
            run_id,
            space_id: &at.space_id,
            path: &at.path,
            place: place.as_ref(),
        };
        let prepared = in_the_line::prepare(&in_line, &published.page_id, files, runs).await;
        if let Some(mut warning) = prepared {
            // The version is stored, so a chat that can't be marked is told no words instead.
            if call
                .as_ref()
                .is_some_and(|call| shared::mark_words(call).is_err())
            {
                warning = NOT_PREPARED.to_string();
            }
            // After a failed trial of the changes there is one warning of them (FA-R74).
            if runs.changes && !runs.tried {
                warnings.retain(|said| Some(said) != data_warning.as_ref());
            }
            warnings.insert(0, warning);
            warnings.truncate(MAX_ANSWER_WARNINGS);
        }
    }
    drop(turn);

    // A card refresh run that publishes the pin's page settles the pin (DB-R29).
    if let Err(e) = store.mark_pin_refreshed(run_id, &published.page_id) {
        tracing::warn!("pins: {run_id}: refresh not settled: {e}");
    }

    // Past 20 versions the oldest rows are gone: delete a manifest file only when no version
    // still names it (identical content shares one file).
    for hash in &published.pruned {
        if !store.page_manifest_in_use(hash).unwrap_or(true) {
            delete_manifest(store, layout, &at.space_id, hash);
        }
    }

    if args.show {
        append_page_card(
            store,
            run_id,
            &published.page_id,
            published.version,
            &args.kind,
            &args.title,
            size,
            &page_card_offers(&args.kind, *schedule_offered),
        );
    }
    let mut answer = json!({
        "pageId": published.page_id,
        "version": published.version,
        "kind": args.kind,
        "title": args.title,
    });
    if let Some(size) = size {
        answer["size"] = json!(size.to_string());
    }
    if !warnings.is_empty() {
        answer["warnings"] = json!(warnings);
    }
    if args.kind == "app" {
        let (page_id, version) = (&published.page_id, published.version);
        if let Some(rules) = company_rules(store, session_id, run_id, page_id, version) {
            answer["companyRules"] = json!(rules);
        }
    }
    Ok(answer.to_string())
}

/// Refuses a data folder that would mix up two apps' data, or leave this app's behind (DS-R204,
/// DS-R246). An agent's background copy has no data sets.
fn check_data_folder(
    store: &SqliteWorkflowStore,
    layout: &Drive9Layout,
    space_id: &str,
    path: &str,
    folder: &str,
    has_files: bool,
) -> Result<(), PublishError> {
    let unread = |_| typed("page_not_saved: the page could not be recorded");
    let apps = store.apps_in_space(space_id).map_err(unread)?;
    // By its path, whatever kind it shows now: a page that was an app keeps its own data set.
    let page = store.page_at(space_id, path).map_err(unread)?;
    let refusal = crate::data_sets::publishing::check_folder(
        store,
        layout,
        space_id,
        page.as_ref().map(|page| page.page_id.as_str()),
        folder,
        has_files,
    )
    .map_err(unread)?;
    let Some(refusal) = refusal else {
        return Ok(());
    };
    // The author of an app made of files has no `page.json` to look in: the folder is named
    // (FA-R50). That holds for an old app in the folder of such an app too.
    let made_of_files = |path: &str| vam_spec::small_app::is_small_app(path);
    let with_one = made_of_files(path)
        || apps.iter().any(|other| {
            made_of_files(&other.path)
                && crate::data_sets::overlaps(
                    &format!("{}{SMALL_DATA}", root_of(&other.path)),
                    folder,
                )
        });
    if with_one {
        let text = refusal.text();
        return Err(typed(format!("manifest_invalid: {folder}: {text}")));
    }
    Err(invalid_at("/dataFolder", refusal.text()))
}

/// The data set of the app that was just published. A failure is an event on the run and never
/// one of the publish.
fn settle_data(
    store: &SqliteWorkflowStore,
    layout: &Drive9Layout,
    space_id: &str,
    session_id: &str,
    run_id: &str,
    page_id: &str,
    known: bool,
) {
    // Only this session's own commit: another session's is older than the files this one began
    // with, which are HEAD.
    let commit = store
        .newest_complete_turn_commit_for_space(space_id)
        .ok()
        .flatten()
        .filter(|commit| commit.session_id == session_id);
    let files = match &commit {
        Some(commit) => match crate::turn_commit::parse_image_token(&commit.manifest_hash) {
            Some(round) => TurnFiles::Image(layout.session_turn_image_path(session_id, round)),
            None => TurnFiles::Manifest(commit.manifest_hash.clone()),
        },
        None => ManifestManager::new(layout.clone(), ChunkStore::new(layout.clone()))
            .read_head(space_id)
            .ok()
            .flatten()
            .map_or(TurnFiles::Nothing, TurnFiles::Manifest),
    };
    let settle = || {
        crate::data_sets::publishing::Published {
            store,
            layout,
            space_id,
            session_id,
            run_id,
            page_id,
            known,
            files,
            at: commit.map(|commit| LastSave {
                run: commit.run_id,
                round: commit.round,
            }),
        }
        .settle()
    };
    crate::app_call::off_the_runtime(settle);
}

/// Where a page's files come from.
enum Source {
    /// A turn commit's manifest of chunks (process backend).
    Manifest {
        space_id: String,
        hash: String,
        data: TurnData,
    },
    /// A microVM turn commit's private image copy.
    Image(PathBuf),
}

/// What a job gave and every file it was handed, by workspace-relative path.
struct Read<T> {
    value: T,
    files: HashMap<String, Vec<u8>>,
}

type JobFn<T> = Arc<dyn Fn(&dyn PageFiles) -> Result<T, PublishError> + Send + Sync>;

/// One reading job: it asks its [`PageFiles`] only for what it needs. On an image it runs again
/// for each set of files the last run asked for that were not read yet, so it must be repeatable.
struct Job<T> {
    run: JobFn<T>,
    /// An app check: it lists the app folder (to choose the files to pin) and gets the longer
    /// budget its larger read needs.
    app: bool,
}

impl<T> Clone for Job<T> {
    fn clone(&self) -> Self {
        Self {
            run: self.run.clone(),
            app: self.app,
        }
    }
}

impl<T> Job<T> {
    fn new(
        run: impl Fn(&dyn PageFiles) -> Result<T, PublishError> + Send + Sync + 'static,
    ) -> Self {
        Self {
            run: Arc::new(run),
            app: false,
        }
    }
}

/// What a job reads through: files by workspace-relative path, and (for an app) the names and
/// sizes of the files under a folder.
trait PageFiles: FileSource {
    /// `(path relative to root, bytes)` of every file under `root` (a folder with a trailing `/`).
    fn list(&self, root: &str) -> Vec<(String, u64)>;
}

/// Runs the job on the guarded thread (big stack, panic caught, time budget).
async fn run_job<T, F>(job: Job<T>, files: F) -> Result<T, PublishError>
where
    T: Send + 'static,
    F: PageFiles + Send + 'static,
{
    let budget = if job.app {
        CHECK_BUDGET * 5
    } else {
        CHECK_BUDGET
    };
    match guarded(budget, move || (job.run)(&files)).await {
        Ok(result) => result,
        Err(()) => Err(typed(CHECK_FAILED)),
    }
}

async fn read_with<T: Send + 'static>(
    layout: &Drive9Layout,
    source: Source,
    entry: &str,
    job: Job<T>,
) -> Result<Read<T>, PublishError> {
    match source {
        Source::Manifest {
            space_id,
            hash,
            data,
        } => read_from_manifest(layout, &space_id, &hash, data, entry, job).await,
        Source::Image(image) => read_from_image(image, entry, job).await,
    }
}

/// Lane 1's cleaner over the entry HTML file: it reads only that file and the files it names
/// (PG-R7, PG-R9).
fn clean_job(entry: &str) -> Job<CleanPage> {
    let entry = entry.to_string();
    Job::new(move |files| {
        vam_page::clean(&entry, files, &CleanOptions::default()).map_err(|i| refusal(&i))
    })
}

/// Reads from a turn commit's manifest (process backend). The map holds each file the job was
/// given, by workspace-relative path.
async fn read_from_manifest<T: Send + 'static>(
    layout: &Drive9Layout,
    space_id: &str,
    manifest_hash: &str,
    data: TurnData,
    entry: &str,
    job: Job<T>,
) -> Result<Read<T>, PublishError> {
    let manifest = {
        let manager = ManifestManager::new(layout.clone(), ChunkStore::new(layout.clone()));
        let (space, hash) = (space_id.to_string(), manifest_hash.to_string());
        tokio::task::spawn_blocking(move || manager.get_manifest(&space, &hash))
            .await
            .map_err(|_| fault("page_not_saved: the saved files could not be read"))?
            .map_err(|e| {
                fault(format!(
                    "page_not_saved: the saved copy cannot be read ({e})"
                ))
            })?
    };
    let entry_full = format!("workspace/{entry}");
    if !manifest.files.iter().any(|f| f.path == entry_full) {
        let is_dir = manifest
            .files
            .iter()
            .any(|f| f.path.starts_with(&format!("{entry_full}/")));
        // The commit's list has no app data.
        if !is_dir && data.holds(&entry_full) {
            return Err(in_app_data(entry));
        }
        return Err(not_in_commit(entry, is_dir));
    }
    let read: Arc<Mutex<HashMap<String, Vec<u8>>>> = Arc::default();
    let files = CommitFiles {
        store: ChunkStore::new(layout.clone()),
        manifest: Arc::new(manifest),
        data,
        read: read.clone(),
    };
    let value = run_job(job, files).await?;
    let files = read
        .lock()
        .map_err(|_| fault("page_refused: the page files could not be read"))?
        .clone();
    Ok(Read { value, files })
}

fn in_app_data(entry: &str) -> PublishError {
    if entry.ends_with(&format!("/{}", crate::app_manifest::MANIFEST_FILE)) {
        let refusal = crate::data_sets::publishing::FolderRefusal::Overlap;
        return invalid_at("/dataFolder", refusal.text());
    }
    typed(format!(
        "page_not_found_in_workspace: `{entry}` is in the data folder of an app; move the page out \
         of it"
    ))
}

fn not_in_commit(entry: &str, is_dir: bool) -> PublishError {
    if is_dir {
        typed(format!(
            "page_not_found_in_workspace: `{entry}` is not a file"
        ))
    } else {
        typed(format!(
            "page_not_saved: `{entry}` is not in the newest saved step; publish in a later step"
        ))
    }
}

/// What the image reads have found so far, shared with the [`FileSource`] the cleaner reads.
#[derive(Default)]
struct ImageState {
    /// Files read, by image path (`workspace/...`).
    files: HashMap<String, Vec<u8>>,
    /// Wanted files over a read cap, with their size.
    too_large: HashMap<String, u64>,
    /// Every image path a walk has been asked for: one not in `files` is missing.
    walked: HashSet<String>,
    /// Image paths the cleaner asked for that no walk has covered yet.
    requested: BTreeSet<String>,
    /// Every file under the app folder with its size (an app check only), by image path.
    listed: Vec<(String, u64)>,
}

struct ImageFiles(Arc<Mutex<ImageState>>);

impl FileSource for ImageFiles {
    fn read(&self, path: &str, max_bytes: usize) -> Result<Vec<u8>, ReadError> {
        let Ok(full) = normalize_workspace_file_path(&format!("workspace/{path}")) else {
            return Err(ReadError::Missing);
        };
        let Ok(mut state) = self.0.lock() else {
            return Err(ReadError::Missing);
        };
        if let Some(bytes) = state.files.get(&full) {
            if bytes.len() > max_bytes {
                return Err(ReadError::TooLarge {
                    bytes: bytes.len() as u64,
                });
            }
            return Ok(bytes.clone());
        }
        if let Some(bytes) = state.too_large.get(&full) {
            return Err(ReadError::TooLarge { bytes: *bytes });
        }
        if !state.walked.contains(&full) {
            // Not looked for yet: the next pass reads it, and the cleaner runs again.
            state.requested.insert(full);
        }
        Err(ReadError::Missing)
    }
}

impl PageFiles for ImageFiles {
    fn list(&self, root: &str) -> Vec<(String, u64)> {
        let prefix = format!("workspace/{root}");
        let Ok(state) = self.0.lock() else {
            return Vec::new();
        };
        state
            .listed
            .iter()
            .filter_map(|(p, n)| Some((p.strip_prefix(&prefix)?.to_string(), *n)))
            .collect()
    }
}

/// Walks the image once for `wanted` and folds what it found into `state`. With `list_under`
/// the walk also records the name and size of every file under that image folder (no content).
async fn image_pass(
    image: &Path,
    wanted: HashSet<String>,
    list_under: Option<String>,
    state: &Arc<Mutex<ImageState>>,
) -> Result<HashSet<String>, PublishError> {
    let unreadable = |why: String| {
        tracing::debug!(why, "page publish: image copy not read");
        fault("page_not_saved: the saved copy of this workspace cannot be read")
    };
    let (image, to_walk) = (image.to_path_buf(), wanted.clone());
    let reader = tokio::task::spawn_blocking(move || {
        let mut reader =
            vam_storage::MemoryReader::new(to_walk, MAX_VERSION_BYTES as u64, IMAGE_READ_TOTAL);
        if let Some(prefix) = list_under {
            reader = reader.list_under(prefix);
        }
        vam_storage::image_read::walk_ext4_image(
            &image,
            &vam_storage::ImageLimits::from_env(),
            &mut reader,
        )
        .map(|_| reader)
    })
    .await
    .map_err(|e| unreadable(e.to_string()))?
    .map_err(|e| unreadable(e.to_string()))?;
    let mut state = state.lock().map_err(|_| unreadable("state lock".into()))?;
    state.walked.extend(wanted);
    state.files.extend(reader.files);
    state.too_large.extend(reader.too_large);
    state.listed.extend(reader.listed);
    Ok(reader.dirs)
}

/// Reads a page from a microVM's private turn copy through `walk_ext4_image` with an only-list
/// (PG-R35): pass 1 the entry; then, each time the job names files not read yet, one more pass
/// for exactly those (the assets, `page.json`, the snapshot, anything a linked style file names).
/// Nothing else in the image is read. The map holds the files the job was given, by workspace
/// path.
async fn read_from_image<T: Send + 'static>(
    image: PathBuf,
    entry: &str,
    job: Job<T>,
) -> Result<Read<T>, PublishError> {
    let state: Arc<Mutex<ImageState>> = Arc::default();
    let entry_full = format!("workspace/{entry}");
    // An app check lists its folder in the first pass, so the files to pin can be chosen.
    let list_under = job.app.then(|| format!("workspace/{}", root_of(entry)));
    let dirs = image_pass(
        &image,
        HashSet::from([entry_full.clone()]),
        list_under,
        &state,
    )
    .await?;
    {
        let state = state.lock().map_err(|_| fault("page_not_saved: state"))?;
        if !state.files.contains_key(&entry_full) && !state.too_large.contains_key(&entry_full) {
            return Err(not_in_commit(entry, dirs.contains(&entry_full)));
        }
    }
    for _ in 0..IMAGE_PASSES {
        let result = run_job(job.clone(), ImageFiles(state.clone())).await;
        let wanted: HashSet<String> = {
            let mut state = state.lock().map_err(|_| fault("page_not_saved: state"))?;
            std::mem::take(&mut state.requested).into_iter().collect()
        };
        if wanted.is_empty() {
            let value = result?;
            let state = state.lock().map_err(|_| fault("page_not_saved: state"))?;
            let files = state
                .files
                .iter()
                .filter_map(|(path, bytes)| {
                    Some((path.strip_prefix("workspace/")?.to_string(), bytes.clone()))
                })
                .collect();
            return Ok(Read { value, files });
        }
        image_pass(&image, wanted, None, &state).await?;
    }
    Err(typed(
        "page_refused: the page names files through too many levels of style files",
    ))
}

// ---- Blocks cards ---------------------------------------------------------------------------

/// The folder of an entry path, with a trailing `/` (empty at the workspace root).
pub(crate) fn root_of(entry: &str) -> String {
    entry
        .rsplit_once('/')
        .map(|(dir, _)| format!("{dir}/"))
        .unwrap_or_default()
}

/// A workspace-relative path under `root`, normalised; `None` when it leaves the workspace.
fn join_path(root: &str, rel: &str) -> Option<String> {
    if rel.is_empty() || rel.starts_with('/') || rel.contains('\\') {
        return None;
    }
    let full = normalize_workspace_file_path(&format!("workspace/{root}{rel}")).ok()?;
    full.strip_prefix("workspace/").map(str::to_string)
}

/// The files a Blocks card may name, relative to its `page.blocks` folder.
struct Scoped<'a> {
    inner: &'a dyn FileSource,
    root: String,
}

impl FileSource for Scoped<'_> {
    fn read(&self, path: &str, max_bytes: usize) -> Result<Vec<u8>, ReadError> {
        match join_path(&self.root, path) {
            Some(full) => self.inner.read(&full, max_bytes),
            None => Err(ReadError::Missing),
        }
    }
}

/// What the Blocks job found: which files to store, and the checker's notes.
struct BlocksOut {
    /// `(stored name, workspace path)` for `page.blocks`, `page.json` and the snapshot.
    sources: Vec<(&'static str, String)>,
    /// Asset paths relative to the card's folder, as the renderer lists them.
    assets: Vec<String>,
    /// `{catalogDigest, warnings}`, kept as the version's `clean_report`.
    report: Value,
    contents: Contents,
    root: String,
    /// Set when the card is too big with all its rows.
    trial: Option<Trial>,
}

fn issues_text(issues: &[vam_spec::blocks::Issue]) -> String {
    issues
        .iter()
        .map(vam_spec::blocks::Issue::to_text)
        .collect::<Vec<_>>()
        .join("\n")
}

/// Lane 1's Blocks check and a trial render. Reads only `page.blocks`, `page.json` if present,
/// the snapshot file `page.json` names (else `snapshot.json` beside `page.blocks` if present) and
/// the assets the program names (PG-R44).
fn blocks_job(entry: &str) -> Job<BlocksOut> {
    use vam_spec::blocks::{
        check, draw_once, files_of_all_rows, CheckOptions, Kind, Refused, Theme,
    };
    let entry = entry.to_string();
    Job::new(move |files| {
        let root = root_of(&entry);
        let scoped = Scoped {
            inner: files,
            root: root.clone(),
        };
        let refuse = |m: String| typed(format!("page_refused: {m}"));
        let too_big =
            |what: &str, cap: usize| typed(format!("too_large: {what} is over {} KiB", cap / 1024));
        let program = files
            .read(&entry, BLOCKS_SOURCE_MAX)
            .map_err(|e| match e {
                ReadError::TooLarge { .. } => too_big("page.blocks", BLOCKS_SOURCE_MAX),
                _ => not_in_commit(&entry, false),
            })
            .and_then(|b| {
                String::from_utf8(b).map_err(|_| refuse("page.blocks is not UTF-8 text".into()))
            })?;
        let manifest: Option<Value> = match scoped.read("page.json", BLOCKS_SOURCE_MAX) {
            Ok(b) => Some(
                serde_json::from_slice(&b)
                    .map_err(|e| refuse(format!("page.json is not valid JSON: {e}")))?,
            ),
            Err(ReadError::TooLarge { .. }) => return Err(too_big("page.json", BLOCKS_SOURCE_MAX)),
            Err(_) => None,
        };
        let (snap_name, named) = match manifest.as_ref().and_then(|m| m.get("snapshot")) {
            Some(Value::String(n)) => (n.clone(), true),
            None | Some(Value::Null) => ("snapshot.json".to_string(), false),
            Some(_) => return Err(refuse("page.json `snapshot` must be a file name".into())),
        };
        if named && join_path(&root, &snap_name).is_none() {
            return Err(refuse(format!(
                "page.json `snapshot` `{snap_name}` is not a relative workspace path"
            )));
        }
        let snapshot: Option<Value> = match scoped.read(&snap_name, BLOCKS_SNAPSHOT_MAX) {
            Ok(b) => Some(
                serde_json::from_slice(&b)
                    .map_err(|e| refuse(format!("{snap_name} is not valid JSON: {e}")))?,
            ),
            Err(ReadError::TooLarge { .. }) => {
                return Err(too_big(&snap_name, BLOCKS_SNAPSHOT_MAX))
            }
            Err(_) if named => {
                return Err(refuse(format!(
                    "page.json names the snapshot `{snap_name}`, which is not in the saved files"
                )))
            }
            Err(_) => None,
        };
        let opts = CheckOptions {
            kind: Kind::Card,
            files: Some(&scoped),
            app: None,
            stored: false,
        };
        let checked = check(&program, manifest.as_ref(), snapshot.as_ref(), &opts)
            .map_err(|f| refuse(f.to_text()))?;
        // A trial render finds what the page names (the assets) and refuses what could not be
        // drawn; nothing of it is stored.
        let empty = Value::Object(Default::default());
        let data = snapshot.as_ref().unwrap_or(&empty);
        let draw = |limit| draw_once(&checked, data, &Theme::default(), &scoped, None, limit);
        let refused = |r: Refused| refuse(issues_text(&r.into_issues()));
        let paths = |page: vam_page::CleanPage| page.assets.into_iter().map(|a| a.path).collect();
        let (assets, too_big): (Vec<String>, bool) = match draw(None) {
            Ok(page) => (paths(page), false),
            // Too big with all its rows: it must open with one row in each list (AL-R112). The
            // limit it gets is looked for later, with a time of its own.
            Err(first @ Refused::TooBig { .. }) => match draw(Some(1)) {
                Ok(page) => {
                    let all = files_of_all_rows(&checked, data, &Theme::default(), &scoped);
                    match all {
                        Ok(names) => (names, true),
                        // Too big even for that: the files of what is shown at least.
                        Err(Refused::TooBig { .. }) => (paths(page), true),
                        Err(other) => return Err(refused(other)),
                    }
                }
                Err(Refused::TooBig { .. }) => return Err(refused(first)),
                Err(other) => return Err(refused(other)),
            },
            Err(other) => return Err(refused(other)),
        };
        let mut sources = vec![(BLOCKS_FILE, entry.clone())];
        if manifest.is_some() {
            sources.push((
                BLOCKS_JSON,
                join_path(&root, "page.json").unwrap_or_default(),
            ));
        }
        if snapshot.is_some() {
            sources.push((
                BLOCKS_SNAPSHOT,
                join_path(&root, &snap_name).unwrap_or_default(),
            ));
        }
        Ok(BlocksOut {
            sources,
            assets,
            report: json!({
                "catalogDigest": checked.catalog_digest,
                "warnings": checked.warnings,
            }),
            contents: fit::contents_of(&checked),
            root: root.clone(),
            trial: too_big.then(|| Trial {
                checked: checked.clone(),
                data: data.clone(),
                print: None,
                root: root.clone(),
            }),
        })
    })
}

/// What a publish is about to store.
struct Prepared {
    /// What is still to do in the Space's line, for an app made of files.
    small: Option<Box<Small>>,
    files: Vec<(String, Vec<u8>)>,
    asset_count: usize,
    asset_bytes: usize,
    clean_report: String,
    /// The warnings the tool answer carries: all of an app's (UA-R5), and of a card only that its
    /// size does not fit (AH-R310) and that it shows fewer rows (AL-R113).
    answer_warnings: Vec<String>,
    /// Only for an app that names one.
    data: Option<DataFolder>,
}

impl Prepared {
    /// Sets the warnings, as `(path, message)`: the stored report and what the answer says.
    fn warn(&mut self, warnings: Vec<(String, String)>) {
        let report: Vec<Value> = warnings
            .iter()
            .map(|(path, message)| json!({ "path": path, "message": message }))
            .collect();
        self.clean_report = serde_json::to_string(&report).unwrap_or_else(|_| "[]".into());
        self.answer_warnings = warnings
            .into_iter()
            .map(|(_, message)| message)
            .take(MAX_ANSWER_WARNINGS)
            .collect();
    }
}

fn file_of(read: &HashMap<String, Vec<u8>>, path: &str) -> Result<Vec<u8>, PublishError> {
    read.get(path)
        .cloned()
        .ok_or_else(|| typed(format!("page_not_saved: `{path}` could not be read")))
}

fn prepare_blocks(
    read: Read<BlocksOut>,
    judged_at: Option<WidgetSize>,
    from_data: Vec<(String, String)>,
) -> Result<Prepared, PublishError> {
    let Read {
        value: mut out,
        files,
    } = read;
    let fit = judged_at.and_then(|size| fit::warning(&out.contents, size));
    let mut said: Vec<(String, String)> = Vec::new();
    said.extend(fit.map(|text| (FIT_PATH.to_string(), text)));
    said.extend(from_data);
    if let Some(notes) = out.report["warnings"].as_array_mut() {
        let own = said
            .iter()
            .map(|(path, text)| json!({ "path": path, "message": text }));
        notes.splice(0..0, own);
    }
    let mut stored = Vec::new();
    for (name, path) in &out.sources {
        stored.push((name.to_string(), file_of(&files, path)?));
    }
    let mut asset_bytes = 0;
    for asset in &out.assets {
        let bytes = join_path(&out.root, asset)
            .and_then(|p| files.get(&p))
            .ok_or_else(|| typed(format!("asset_missing: {asset}")))?;
        asset_bytes += bytes.len();
        stored.push((format!("{ASSET_DIR}{asset}"), bytes.clone()));
    }
    Ok(Prepared {
        small: None,
        files: stored,
        asset_count: out.assets.len(),
        asset_bytes,
        clean_report: out.report.to_string(),
        answer_warnings: said.into_iter().map(|(_, text)| text).collect(),
        data: None,
    })
}

/// A document or deck: the clean page as `index.html` and `clean.json`, plus the assets.
fn prepare_document(read: Read<CleanPage>, entry: &str) -> Result<Prepared, PublishError> {
    let Read { value: page, files } = read;
    let root = root_of(entry);
    let mut assets: Vec<(String, Vec<u8>)> = Vec::new();
    for asset in &page.assets {
        let bytes = files
            .get(&format!("{root}{}", asset.path))
            .ok_or_else(|| typed(format!("asset_missing: {}", asset.path)))?;
        assets.push((asset.path.clone(), bytes.clone()));
    }
    let mut stored = vec![
        (INDEX_FILE.to_string(), index_html(&page).into_bytes()),
        (
            CLEAN_FILE.to_string(),
            serde_json::to_vec(&page)
                .map_err(|_| fault("page_not_saved: the page could not be stored"))?,
        ),
    ];
    let asset_bytes = assets.iter().map(|(_, b)| b.len()).sum();
    for (path, bytes) in &assets {
        stored.push((format!("{ASSET_DIR}{path}"), bytes.clone()));
    }
    Ok(Prepared {
        small: None,
        asset_count: assets.len(),
        asset_bytes,
        clean_report: serde_json::to_string(&page.warnings).unwrap_or_else(|_| "[]".into()),
        files: stored,
        answer_warnings: Vec::new(),
        data: None,
    })
}

/// The offer `refresh_daily`: the app may draw "Refresh every morning" (HP-R15).
pub const OFFER_REFRESH_DAILY: &str = "refresh_daily";

/// The buttons the app may draw on a page card (HP-R15, HP-R16): `refresh_daily` for a card whose
/// run may call `schedule_create` (allowed or asks first), else none.
pub fn page_card_offers(kind: &str, schedule_offered: bool) -> Vec<&'static str> {
    if kind == "card" && schedule_offered {
        vec![OFFER_REFRESH_DAILY]
    } else {
        Vec::new()
    }
}

/// The `outbox.card` event of a published page (PG-R21): the host's own card, so a republish in
/// the same run replaces it where it stands (`card_id`).
#[allow(clippy::too_many_arguments)]
pub fn append_page_card(
    store: &SqliteWorkflowStore,
    run_id: &str,
    page_id: &str,
    version: i64,
    kind: &str,
    title: &str,
    size: Option<WidgetSize>,
    offers: &[&str],
) {
    crate::outbox::append_card_event(
        store,
        run_id,
        crate::events::TYPE_OUTBOX_CARD,
        json!({
            "source": "page",
            "pageId": page_id,
            "version": version,
            "kind": kind,
            "title": title,
            // The old name: an app draws a name it does not know as M.
            "size": size.map(WidgetSize::old_name),
            "card_id": format!("page:{page_id}"),
            "offers": offers,
        }),
    );
}

/// The receipt's page lines for a run: `{callId, pageId, version, manifestHash}` per publish
/// (PG-R20).
pub fn receipt_lines(store: &SqliteWorkflowStore, run_id: &str) -> Vec<Value> {
    store
        .page_versions_for_run(run_id)
        .unwrap_or_default()
        .iter()
        .map(|v| {
            let mut line = json!({
                "callId": v.call_id,
                "pageId": v.page_id,
                "version": v.version,
                "manifestHash": v.manifest_hash,
            });
            // A shared app is not the run's own, so its line says which and whose (TA-R143).
            if let Some(page) = shared_page_of(store, v) {
                line["title"] = json!(page.title);
                line["owner"] = json!(store.shown_name(&page.owner_user_id));
            }
            line
        })
        .collect()
}

/// The page of a version in an app's own place, while it exists and the person who published may
/// still see it: a title and an owner's name can change after that ends.
fn shared_page_of(store: &SqliteWorkflowStore, version: &VersionRow) -> Option<PageRow> {
    let page = store.get_page_any_owner(&version.page_id).ok()??;
    if !store.is_app_place(&page.space_id).ok()? {
        return None;
    }
    let who = version.published_by.as_deref()?;
    crate::app_call::let_in(store, &version.page_id, who, crate::page_share::Level::Look).ok()
}

// ---- reading a stored page (the routes' side) ---------------------------------------------

/// One asset a version holds.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AssetMeta {
    pub path: String,
    pub content_type: String,
    pub bytes: u64,
    pub sha256: String,
}

/// Why a stored page could not be read or drawn. Only the text of a [`DrawError::Page`] may
/// reach the page's owner (AR-R4, AR-R6). `Display` is the text alone, as the log lines write it.
/// Anything not known to be the page's own fault is [`DrawError::Storage`], so a plain `?` on a
/// `String` makes that kind.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum DrawError {
    /// The Blocks check or the drawing refuses the page, or its own files are not valid.
    #[error("{0}")]
    Page(String),
    /// A stored file that is missing or cannot be read, or anything else on the node's side.
    #[error("{0}")]
    Storage(String),
}

impl From<String> for DrawError {
    fn from(text: String) -> Self {
        DrawError::Storage(text)
    }
}

impl From<&str> for DrawError {
    fn from(text: &str) -> Self {
        DrawError::Storage(text.to_string())
    }
}

impl From<DrawError> for String {
    fn from(e: DrawError) -> Self {
        e.to_string()
    }
}

/// A stored version read back from its page manifest.
#[derive(Debug, Clone)]
pub struct StoredVersion {
    pub html: String,
    pub clean: Value,
    pub assets: Vec<AssetMeta>,
}

pub(crate) fn load_manifest(
    layout: &Drive9Layout,
    space_id: &str,
    hash: &str,
) -> Result<MerkleManifest, String> {
    let path = layout.manifest_path(space_id, &manifest_file_name(hash));
    let text = std::fs::read_to_string(path).map_err(|e| e.to_string())?;
    MerkleManifest::deserialize(&text).map_err(|e| e.to_string())
}

fn read_file(
    store: &ChunkStore,
    manifest: &MerkleManifest,
    path: &str,
) -> Result<Option<Vec<u8>>, String> {
    let Some(file) = manifest.files.iter().find(|f| f.path == path) else {
        return Ok(None);
    };
    let mut data = Vec::with_capacity(file.size_bytes as usize);
    for chunk in &file.chunks {
        data.extend_from_slice(&store.get_chunk(chunk).map_err(|e| e.to_string())?);
    }
    Ok(Some(data))
}

/// The files a version's manifest lists, read for the checker and the renderer. Both only hear
/// "missing" from a file source, so what went wrong in storage is remembered here and
/// [`Listed::settle`] reports it (AR-R6).
struct Listed<'a> {
    chunks: &'a ChunkStore,
    manifest: &'a MerkleManifest,
    /// A listed file that could not be read.
    unreadable: RefCell<Option<String>>,
    /// A file asked for that the manifest does not list.
    unlisted: Cell<bool>,
}

impl<'a> Listed<'a> {
    fn new(chunks: &'a ChunkStore, manifest: &'a MerkleManifest) -> Self {
        Listed {
            chunks,
            manifest,
            unreadable: RefCell::new(None),
            unlisted: Cell::new(false),
        }
    }

    fn read_listed(&self, name: &str, max_bytes: usize) -> Result<Vec<u8>, ReadError> {
        match self.manifest.files.iter().find(|f| f.path == name) {
            Some(f) if f.size_bytes > max_bytes as u64 => Err(ReadError::TooLarge {
                bytes: f.size_bytes,
            }),
            Some(_) => match read_file(self.chunks, self.manifest, name) {
                Ok(Some(bytes)) => Ok(bytes),
                Ok(None) => Err(ReadError::Missing),
                Err(e) => {
                    self.unreadable.borrow_mut().get_or_insert(e);
                    Err(ReadError::Missing)
                }
            },
            None => {
                self.unlisted.set(true);
                Err(ReadError::Missing)
            }
        }
    }

    /// The outcome of a check and render over these files. A file that could not be read makes it
    /// a storage fault whatever they said, a success included; a file that is not listed makes a
    /// failure a storage fault. A failure keeps its own text for the log.
    fn settle<T>(&self, outcome: Result<T, DrawError>) -> Result<T, DrawError> {
        match (outcome, self.unreadable.borrow().as_ref()) {
            (Err(e), Some(_)) => Err(DrawError::Storage(e.to_string())),
            (Ok(_), Some(read)) => Err(DrawError::Storage(read.clone())),
            (Err(DrawError::Page(text)), None) if self.unlisted.get() => {
                Err(DrawError::Storage(text))
            }
            (outcome, None) => outcome,
        }
    }
}

/// The files of a stored Blocks version as the renderer asks for them: an asset path is read
/// from `assets/<path>` of the page manifest (PG-R46).
struct StoredAssets<'a>(Listed<'a>);

impl FileSource for StoredAssets<'_> {
    fn read(&self, path: &str, max_bytes: usize) -> Result<Vec<u8>, ReadError> {
        let Some(rel) = join_path("", path) else {
            return Err(ReadError::Missing);
        };
        self.0.read_listed(&format!("{ASSET_DIR}{rel}"), max_bytes)
    }
}

/// Renders a stored Blocks version: the program is checked again against the stored `page.json`
/// and snapshot (the checker is pure), then drawn with `theme` (PG-R46). No HTML is stored.
fn render_blocks(
    chunks: &ChunkStore,
    manifest: &MerkleManifest,
    theme: &vam_spec::blocks::Theme,
) -> Result<CleanPage, DrawError> {
    use vam_spec::blocks::{check, render, CheckOptions, Kind};
    let program = read_file(chunks, manifest, BLOCKS_FILE)?.ok_or("page.blocks missing")?;
    let program = String::from_utf8(program).map_err(|e| DrawError::Page(e.to_string()))?;
    let json_of = |name: &str| -> Result<Option<Value>, DrawError> {
        read_file(chunks, manifest, name)?
            .map(|b| {
                serde_json::from_slice(&b).map_err(|e| DrawError::Page(format!("{name}: {e}")))
            })
            .transpose()
    };
    let page_json = json_of(BLOCKS_JSON)?;
    let snapshot = json_of(BLOCKS_SNAPSHOT)?;
    let files = StoredAssets(Listed::new(chunks, manifest));
    let opts = CheckOptions {
        kind: Kind::Card,
        files: Some(&files),
        app: None,
        stored: true,
    };
    let draw = || {
        let checked = check(&program, page_json.as_ref(), snapshot.as_ref(), &opts)
            .map_err(|f| DrawError::Page(f.to_text()))?;
        let empty = Value::Object(Default::default());
        render(&checked, snapshot.as_ref().unwrap_or(&empty), theme, &files)
            .map_err(|issues| DrawError::Page(issues_text(&issues)))
    };
    let outcome = draw();
    files.0.settle(outcome)
}

/// Where an app page's data comes from when it is opened (AP-R35).
#[derive(Debug, Clone, PartialEq)]
pub enum AppData {
    /// The snapshot file in the Space's workspace HEAD (no VM). A missing or unreadable file is
    /// the empty state.
    Head,
    /// The `state` of the newest successful call, while a session is live in the Space.
    Call(Value),
    /// The page's last good snapshot, kept at the last session end (DF-R25): used in place of
    /// reading HEAD when no session is live.
    Stored(Value),
    /// No picture at all: the empty state.
    Nothing,
    // Hook for lane 5 (DF): when `page.json` declares a data folder, the snapshot lives in it and
    // `Head` reads it from there (see `head_snapshot`).
}

impl AppData {
    /// What a page open draws: while a session is live in the Space, the newest successful call's
    /// `state` if one is kept; otherwise (no session, or no call state) the workspace HEAD, whose
    /// missing snapshot is the empty state.
    pub fn pick(
        session_live: bool,
        newest_call_state: Option<Value>,
        stored_snapshot: Option<&str>,
    ) -> Self {
        match newest_call_state {
            Some(state) if session_live => AppData::Call(state),
            _ if !session_live => stored_snapshot
                .and_then(|text| serde_json::from_str(text).ok())
                .map_or(AppData::Head, AppData::Stored),
            _ => AppData::Head,
        }
    }

    /// The value itself, `None` when there is none yet. `snapshot` is the file the app's
    /// `page.json` names.
    fn read(
        &self,
        layout: &Drive9Layout,
        space_id: &str,
        page_path: &str,
        snapshot: Option<&str>,
    ) -> Result<Option<Value>, DrawError> {
        match (self, snapshot) {
            (AppData::Call(state) | AppData::Stored(state), _) => Ok(Some(state.clone())),
            (AppData::Head, Some(name)) => head_snapshot(layout, space_id, page_path, name),
            (AppData::Head, None) | (AppData::Nothing, _) => Ok(None),
        }
    }
}

/// The data an app page would open with (AP-R35), the empty state when there is none.
pub(crate) fn app_data_value(
    layout: &Drive9Layout,
    page: &crate::pages::PageRow,
    snapshot: Option<&str>,
    data: AppData,
) -> Result<Value, String> {
    data.read(layout, &page.space_id, &page.path, snapshot)
        .map(|value| value.unwrap_or_else(|| Value::Object(Default::default())))
        .map_err(String::from)
}

/// The pinned files of an app version as the renderer asks for them: a path relative to the app
/// folder, read from the version's own manifest.
struct PinnedFiles<'a>(Listed<'a>);

impl FileSource for PinnedFiles<'_> {
    fn read(&self, path: &str, max_bytes: usize) -> Result<Vec<u8>, ReadError> {
        self.0.read_listed(path, max_bytes)
    }
}

/// The snapshot file of an app in the Space's workspace HEAD, or `None` when there is no HEAD, no
/// file, the file is not JSON or it is over the size limit (the empty state). A HEAD, manifest or
/// chunk that is there and cannot be read is a storage fault (AR-R6). `page_path` is the page's
/// `page.json` path.
fn head_snapshot(
    layout: &Drive9Layout,
    space_id: &str,
    page_path: &str,
    snapshot: &str,
) -> Result<Option<Value>, DrawError> {
    let chunks = ChunkStore::new(layout.clone());
    let manager = ManifestManager::new(layout.clone(), chunks.clone());
    let Some(head) = manager.read_head(space_id).map_err(|e| e.to_string())? else {
        return Ok(None);
    };
    let manifest = manager
        .get_manifest(space_id, &head)
        .map_err(|e| e.to_string())?;
    let Some(rel) = join_path(&root_of(page_path), snapshot) else {
        return Ok(None);
    };
    let full = format!("workspace/{rel}");
    let Some(file) = manifest.files.iter().find(|f| f.path == full) else {
        return Ok(None);
    };
    if file.size_bytes > crate::app_manifest::MAX_SNAPSHOT_BYTES as u64 {
        return Ok(None);
    }
    Ok(read_file(&chunks, &manifest, &full)?.and_then(|bytes| serde_json::from_slice(&bytes).ok()))
}

/// The snapshot of the app at `page_path`, read from the manifest `head_hash`: the file that the
/// HEAD's own `page.json` names (`pinned`, the published one, for an app made of files), kept only when it is a JSON object within lane 4's
/// cap (DF-R23, DF-R24). `None` when the page file, the snapshot, or a good object is missing.
fn good_snapshot_at(
    store: &SqliteWorkflowStore,
    layout: &Drive9Layout,
    space_id: &str,
    head_hash: &str,
    page_path: &str,
    pinned: Option<Vec<u8>>,
) -> Option<String> {
    use crate::app_manifest as am;
    let chunks = ChunkStore::new(layout.clone());
    let manager = ManifestManager::new(layout.clone(), chunks.clone());
    let manifest = manager.get_manifest(space_id, head_hash).ok()?;
    let sets = store.data_sets_in_space(space_id).ok()?;
    let read = |rel: &str, cap: u64| -> Option<Vec<u8>> {
        let full = format!("workspace/{rel}");
        if let Some((set, inside)) = reading::set_of(&sets, &full) {
            return reading::newest_file(layout, set, inside, cap).ok()?;
        }
        let file = manifest.files.iter().find(|f| f.path == full)?;
        if file.size_bytes > cap {
            return None;
        }
        read_file(&chunks, &manifest, &full).ok()?
    };
    let raw = match pinned {
        Some(raw) => raw,
        None => read(page_path, am::MAX_MANIFEST_BYTES as u64)?,
    };
    let value: Value = serde_json::from_slice(&raw).ok()?;
    let app = am::validate(&value).ok()?;
    let rel = join_path(&root_of(page_path), app.snapshot.as_deref()?)?;
    let bytes = read(&rel, am::MAX_SNAPSHOT_BYTES as u64)?;
    let parsed: Value = serde_json::from_slice(&bytes).ok()?;
    parsed.is_object().then(|| String::from_utf8(bytes).ok())?
}

/// The picture file that an app version's pinned `page.json` names, as manifests name it.
pub(crate) fn snapshot_path(
    layout: &Drive9Layout,
    page: &crate::pages::PageRow,
    manifest_hash: &str,
) -> Option<String> {
    let file = crate::app_manifest::MANIFEST_FILE;
    let raw = read_app_file(layout, &page.space_id, manifest_hash, file).ok()??;
    let app = crate::app_manifest::validate(&serde_json::from_slice(&raw).ok()?).ok()?;
    let rel = join_path(&root_of(&page.path), app.snapshot.as_deref()?)?;
    Some(format!("workspace/{rel}"))
}

/// The snapshot in the newest version of an app's data, when it is a good one (DS-R253). `Err` when
/// the app has no data set.
pub fn data_set_snapshot(
    store: &SqliteWorkflowStore,
    layout: &Drive9Layout,
    page: &crate::pages::PageRow,
) -> Result<Result<Option<Value>, NoDataSet>, crate::error::OrchestratorError> {
    let Some(set) = store.data_set_of_page(&page.page_id)? else {
        return Ok(Err(NoDataSet));
    };
    let snapshot = || {
        let version = store
            .get_page_version(&page.page_id, page.current_version)
            .ok()??;
        let full = snapshot_path(layout, page, &version.manifest_hash)?;
        let (set, inside) = reading::set_of(std::slice::from_ref(&set), &full)?;
        let cap = crate::app_manifest::MAX_SNAPSHOT_BYTES as u64;
        let bytes = reading::newest_file(layout, set, inside, cap).ok()??;
        let value: Value = serde_json::from_slice(&bytes).ok()?;
        value.is_object().then_some(value)
    };
    Ok(Ok(snapshot()))
}

/// The app keeps no data of its own.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NoDataSet;

/// After HEAD moves at a session end: for each app page of the Space, stores the snapshot the new
/// HEAD holds when it is a good JSON object, else leaves the last good one (DF-R23, DF-R24).
/// Returns how many pages were updated. A failure is the caller's to log; it never fails an end.
pub fn refresh_app_snapshots(
    store: &SqliteWorkflowStore,
    layout: &Drive9Layout,
    space_id: &str,
    head_hash: &str,
    now_ms: i64,
) -> Result<usize, crate::error::OrchestratorError> {
    let mut updated = 0;
    for (page_id, path, _) in store.app_pages_in_space(space_id)? {
        // A workspace holds no `page.json` of an app made of files (FA-R39).
        let pinned = if vam_spec::small_app::is_small_app(&path) {
            let Some(raw) = published_page_json(store, layout, &page_id)? else {
                continue;
            };
            Some(raw)
        } else {
            None
        };
        if let Some(text) = good_snapshot_at(store, layout, space_id, head_hash, &path, pinned) {
            if store.set_page_snapshot(&page_id, &text, now_ms)? {
                updated += 1;
            }
        }
    }
    Ok(updated)
}

/// The `page.json` of the page's current version.
fn published_page_json(
    store: &SqliteWorkflowStore,
    layout: &Drive9Layout,
    page_id: &str,
) -> Result<Option<Vec<u8>>, crate::error::OrchestratorError> {
    let Some(page) = store.get_page_any_owner(page_id)? else {
        return Ok(None);
    };
    let Some(version) = store.get_page_version(page_id, page.current_version)? else {
        return Ok(None);
    };
    let file = crate::app_manifest::MANIFEST_FILE;
    Ok(
        read_app_file(layout, &page.space_id, &version.manifest_hash, file)
            .ok()
            .flatten(),
    )
}

/// Renders an app version's pinned `page.blocks` with `theme` and the data `data` names (AP-R35,
/// PG-R47): checked against the pinned `page.json`, drawn through lane 1's renderer and cleaner.
/// No VM is started. `page_path` is the page's `page.json` path in the Space. An app with screens
/// is drawn at the place `at`, or on its first screen (full-apps FA-R256): `data` is that place's.
/// Each of its screens gets the look of all of them (FA-R267).
pub fn read_app_rendered(
    layout: &Drive9Layout,
    space_id: &str,
    manifest_hash: &str,
    page_path: &str,
    data: &AppData,
    at: Option<&At>,
    theme: &vam_spec::blocks::Theme,
) -> Result<StoredVersion, DrawError> {
    let look = Look::AllScreens;
    render_app(
        layout,
        space_id,
        manifest_hash,
        page_path,
        data,
        at,
        theme,
        look,
    )
}

/// Which style and names a screen of an app is drawn with.
#[derive(Clone, Copy)]
enum Look {
    /// Those of every screen, so that a move swaps the screen in place (FA-R267).
    AllScreens,
    /// Its own alone, which is all that a widget needs.
    OwnScreen,
}

#[allow(clippy::too_many_arguments)]
fn render_app(
    layout: &Drive9Layout,
    space_id: &str,
    manifest_hash: &str,
    page_path: &str,
    data: &AppData,
    at: Option<&At>,
    theme: &vam_spec::blocks::Theme,
    look: Look,
) -> Result<StoredVersion, DrawError> {
    use vam_spec::app_files::design::PRINT_CSS;
    use vam_spec::blocks::design::Shown;
    use vam_spec::blocks::{
        check_app_page, check_app_screen, draw_app_open, share_look, with_here,
    };
    let manifest = load_manifest(layout, space_id, manifest_hash)?;
    let chunks = ChunkStore::new(layout.clone());
    let files = PinnedFiles(Listed::new(&chunks, &manifest));
    let raw = read_file(&chunks, &manifest, crate::app_manifest::MANIFEST_FILE)?
        .ok_or("the version pins no page.json")?;
    let value: Value =
        serde_json::from_slice(&raw).map_err(|e| DrawError::Page(format!("page.json: {e}")))?;
    let app = crate::app_manifest::validate(&value).map_err(|e| DrawError::Page(e.text()))?;
    let program =
        read_file(&chunks, &manifest, &app.page)?.ok_or_else(|| format!("{} missing", app.page))?;
    let program = String::from_utf8(program).map_err(|e| DrawError::Page(e.to_string()))?;
    let mut snapshot = data.read(layout, space_id, page_path, app.snapshot.as_deref())?;
    // Only an app made of files has screens: a place with its file.
    let screen = match vam_spec::small_app::is_small_app(page_path) {
        true => at.cloned().or_else(|| vam_spec::app_place::first(&value)),
        false => None,
    };
    let screen = match screen {
        Some(at) => {
            let name = format!("screens/{}.blocks", at.screen);
            let bytes =
                read_file(&chunks, &manifest, &name)?.ok_or_else(|| format!("{name} missing"))?;
            let text = String::from_utf8(bytes).map_err(|e| DrawError::Page(e.to_string()))?;
            let empty = Value::Object(Default::default());
            snapshot = Some(with_here(snapshot.as_ref().unwrap_or(&empty), &at));
            Some((at.screen, text))
        }
        None => None,
    };
    // The own blocks and the design of an app made of files, from the files that the version
    // pins. The design is checked again here, once for all screens.
    let small = vam_spec::small_app::is_small_app(page_path);
    let shown = match small {
        true => {
            let mut sources = app_files::Files::new();
            for file in &manifest.files {
                let name = file.path.as_str();
                let drawn = ["parts/", "screens/", "design/"]
                    .iter()
                    .any(|folder| name.starts_with(folder));
                if drawn || name == app.page {
                    if let Some(bytes) = read_file(&chunks, &manifest, name)? {
                        let text =
                            String::from_utf8(bytes).map_err(|e| DrawError::Page(e.to_string()))?;
                        sources.insert(name.to_string(), text);
                    }
                }
            }
            Shown::of(&sources)
        }
        false => Shown::default(),
    };
    if let Some(fault) = &shown.left_out {
        tracing::warn!(
            page = page_path,
            file = fault.file,
            line = fault.line.unwrap_or_default(),
            "the app's design no longer passes and was left out"
        );
    }
    // The design's own print style is drawn as checked, never read as a file (FA-R345).
    let own_paper = small && matches!(&app.print_css, Ok(Some(name)) if name == PRINT_CSS);
    // The print style reads through its own source, so a fault in it never counts against the page.
    let print_files = PinnedFiles(Listed::new(&chunks, &manifest));
    let draw = || {
        let mut checked = match &screen {
            Some((name, text)) => check_app_screen(&program, text, name, &value, &files, &shown),
            None => check_app_page(&program, &value, snapshot.as_ref(), &files, &shown),
        }
        .map_err(DrawError::Page)?;
        if let (Look::AllScreens, Some((open, _))) = (look, &screen) {
            let mut all = Vec::new();
            for name in value["screens"]
                .as_object()
                .into_iter()
                .flat_map(|s| s.keys())
            {
                if name == open {
                    all.push((name.clone(), checked.clone()));
                    continue;
                }
                // A screen that can't be read or checked opens for no one, so it adds nothing.
                let file = format!("screens/{name}.blocks");
                let Some(bytes) = read_file(&chunks, &manifest, &file)? else {
                    continue;
                };
                let text = String::from_utf8_lossy(&bytes);
                if let Ok(other) = check_app_screen(&program, &text, name, &value, &files, &shown) {
                    all.push((name.clone(), other));
                }
            }
            share_look(&mut checked, all);
        }
        let render = |source: &PinnedFiles<'_>, print: Option<&str>| {
            let (page, left_empty) =
                draw_app_open(&checked, snapshot.as_ref(), theme, source, print)
                    .map_err(DrawError::Page)?;
            // Never the words of a fault: they could quote the app's data.
            for issue in left_empty {
                tracing::warn!(
                    page = page_path,
                    file = issue.file.as_deref().unwrap_or_default(),
                    line = issue.line,
                    code = ?issue.code,
                    "a place of an HTML part was left empty"
                );
            }
            Ok(page)
        };
        // A page that is too big keeps its print style and shows fewer rows (AL-R114). A print
        // style that breaks another cap never stops the page from opening (CO-R210).
        let print = (!own_paper).then(|| app_print_css(&app, &print_files));
        if let Some(css) = print.flatten() {
            match print_files.0.settle(render(&print_files, Some(&css))) {
                Ok(page) => return Ok(page),
                Err(with_style) => {
                    tracing::warn!("{page_path}: drawn without its print style: {with_style}");
                }
            }
        }
        render(&files, None)
    };
    let outcome = draw();
    let page = files.0.settle(outcome)?;
    let mut clean = serde_json::to_value(&page).map_err(|e| e.to_string())?;
    // The app's colour, if the company allows that name now (FA-R347).
    if let Ok(Some(accent)) = &app.accent {
        if theme.accents.contains(accent) {
            clean["accent"] = Value::from(accent.as_str());
        }
    }
    Ok(StoredVersion {
        html: index_html(&page),
        assets: assets_of(&clean),
        clean,
    })
}

/// The app's own print style, ready for the page. One that is wrong is left out with a warning.
fn app_print_css(
    app: &crate::app_manifest::AppManifest,
    files: &PinnedFiles<'_>,
) -> Option<String> {
    let name = match &app.print_css {
        Ok(name) => name.as_deref()?,
        Err(e) => {
            tracing::warn!("app print style ignored: {}", e.text());
            return None;
        }
    };
    vam_spec::blocks::print_css(name, files)
        .map_err(|e| tracing::warn!("app print style {name} ignored: {e}"))
        .ok()
}

/// [`read_app_rendered`] on the guarded thread (big stack, time budget).
pub async fn read_app_rendered_guarded(
    layout: Drive9Layout,
    space_id: String,
    manifest_hash: String,
    page_path: String,
    data: AppData,
    at: Option<At>,
    theme: vam_spec::blocks::Theme,
) -> Result<Result<StoredVersion, DrawError>, ()> {
    guarded(Duration::from_secs(5), move || {
        read_app_rendered(
            &layout,
            &space_id,
            &manifest_hash,
            &page_path,
            &data,
            at.as_ref(),
            &theme,
        )
    })
    .await
}

/// The first screen of an app as a page read shows it, and so a widget: with no more style than
/// it needs itself (FA-R261, FA-R267).
pub async fn read_app_widget_guarded(
    layout: Drive9Layout,
    space_id: String,
    manifest_hash: String,
    page_path: String,
    data: AppData,
    theme: vam_spec::blocks::Theme,
) -> Result<Result<StoredVersion, DrawError>, ()> {
    guarded(Duration::from_secs(5), move || {
        render_app(
            &layout,
            &space_id,
            &manifest_hash,
            &page_path,
            &data,
            None,
            &theme,
            Look::OwnScreen,
        )
    })
    .await
}

/// The asset list a clean page reports.
fn assets_of(clean: &Value) -> Vec<AssetMeta> {
    clean
        .get("assets")
        .and_then(Value::as_array)
        .map(|list| {
            list.iter()
                .filter_map(|a| {
                    Some(AssetMeta {
                        path: a.get("path")?.as_str()?.to_string(),
                        content_type: a.get("mime")?.as_str()?.to_string(),
                        bytes: a.get("bytes")?.as_u64()?,
                        sha256: a.get("digest")?.as_str()?.to_string(),
                    })
                })
                .collect()
        })
        .unwrap_or_default()
}

/// Reads a version's html, clean page and asset list from the content store (no VM, PG-R23),
/// drawing a Blocks card with the default theme.
pub fn read_version(
    layout: &Drive9Layout,
    space_id: &str,
    manifest_hash: &str,
) -> Result<StoredVersion, DrawError> {
    read_version_themed(
        layout,
        space_id,
        manifest_hash,
        &vam_spec::blocks::Theme::default(),
    )
}

/// As [`read_version`]; a Blocks card is rendered here from its stored snapshot with `theme`
/// (PG-R46), a document or deck is read as stored.
pub fn read_version_themed(
    layout: &Drive9Layout,
    space_id: &str,
    manifest_hash: &str,
    theme: &vam_spec::blocks::Theme,
) -> Result<StoredVersion, DrawError> {
    let manifest = load_manifest(layout, space_id, manifest_hash)?;
    let chunks = ChunkStore::new(layout.clone());
    let (html, clean) = if manifest.files.iter().any(|f| f.path == BLOCKS_FILE) {
        let page = render_blocks(&chunks, &manifest, theme)?;
        (
            index_html(&page).into_bytes(),
            serde_json::to_value(&page).map_err(|e| e.to_string())?,
        )
    } else {
        let html = read_file(&chunks, &manifest, INDEX_FILE)?.ok_or("index.html missing")?;
        let clean_bytes = read_file(&chunks, &manifest, CLEAN_FILE)?.ok_or("clean.json missing")?;
        (
            html,
            serde_json::from_slice(&clean_bytes).map_err(|e| e.to_string())?,
        )
    };
    let assets = assets_of(&clean);
    Ok(StoredVersion {
        html: String::from_utf8_lossy(&html).into_owned(),
        clean,
        assets,
    })
}

/// [`read_version_themed`] on the guarded thread (big stack, time budget): the renderer is the
/// cleaner's recursion. `Err(())` is a panic or a timeout.
pub async fn read_version_guarded(
    layout: Drive9Layout,
    space_id: String,
    manifest_hash: String,
    theme: vam_spec::blocks::Theme,
) -> Result<Result<StoredVersion, DrawError>, ()> {
    guarded(Duration::from_secs(5), move || {
        read_version_themed(&layout, &space_id, &manifest_hash, &theme)
    })
    .await
}

/// One asset's bytes and content type from a version; `None` when the path is not one of its
/// assets (PG-R25, PG-R48).
pub fn read_asset(
    layout: &Drive9Layout,
    space_id: &str,
    manifest_hash: &str,
    path: &str,
) -> Result<Option<(Vec<u8>, String)>, String> {
    let version = read_version(layout, space_id, manifest_hash)?;
    let Some(meta) = version.assets.iter().find(|a| a.path == path) else {
        return Ok(None);
    };
    let manifest = load_manifest(layout, space_id, manifest_hash)?;
    let chunks = ChunkStore::new(layout.clone());
    Ok(
        read_file(&chunks, &manifest, &format!("{ASSET_DIR}{path}"))?
            .map(|bytes| (bytes, meta.content_type.clone())),
    )
}

/// [`read_asset`] on the guarded thread (a Blocks card lists its assets by rendering).
pub async fn read_asset_guarded(
    layout: Drive9Layout,
    space_id: String,
    manifest_hash: String,
    path: String,
) -> Result<Result<Option<(Vec<u8>, String)>, String>, ()> {
    guarded(Duration::from_secs(5), move || {
        read_asset(&layout, &space_id, &manifest_hash, &path)
    })
    .await
}

/// Removes a version's page manifest file. Its pieces are noted first: the daily clean-up removes
/// those that nothing else uses (DS-R424). Without the note the file stays.
pub fn delete_manifest(
    store: &SqliteWorkflowStore,
    layout: &Drive9Layout,
    space_id: &str,
    manifest_hash: &str,
) {
    let path = layout.manifest_path(space_id, &manifest_file_name(manifest_hash));
    if let Ok(list) = load_manifest(layout, space_id, manifest_hash) {
        if let Err(e) = crate::cleanup::note_lists(store, layout, &[&list], &[]) {
            tracing::warn!("page manifest {manifest_hash} not removed: {e}");
            return;
        }
    }
    if let Err(e) = std::fs::remove_file(&path) {
        if e.kind() != std::io::ErrorKind::NotFound {
            tracing::warn!("page manifest {manifest_hash} not removed: {e}");
        }
    }
}

/// At start: deletes every page manifest file that no version of a page of its workspace names
/// (PG-R14, team-apps TA-R7). The manifest is written before its row, so a crash between the two
/// leaves one of these, and so does an app that moved out. A name that is not a page manifest (a
/// turn manifest, a `.tmp-` file) is never touched. Returns how many went.
pub fn sweep_orphan_manifests(store: &SqliteWorkflowStore, layout: &Drive9Layout) -> usize {
    let Ok(spaces) = std::fs::read_dir(layout.workspaces_dir()) else {
        return 0;
    };
    let mut removed = 0;
    for space in spaces.flatten() {
        let Some(space_id) = space.file_name().to_str().map(str::to_string) else {
            continue;
        };
        removed += crate::app_move::remove_unused_lists(store, layout, &space_id);
    }
    crate::app_move::remove_left_places(store, layout, true);
    if removed > 0 {
        tracing::info!(removed, "orphan page manifests removed at start");
    }
    removed
}

#[cfg(test)]
mod tests {
    use super::*;
    use prost_types::{value::Kind, Struct, Value as PValue};
    use vam_storage::Drive9Config;

    fn args(pairs: &[(&str, Kind)]) -> Struct {
        Struct {
            fields: pairs
                .iter()
                .map(|(k, v)| {
                    (
                        k.to_string(),
                        PValue {
                            kind: Some(v.clone()),
                        },
                    )
                })
                .collect(),
        }
    }

    fn s(v: &str) -> Kind {
        Kind::StringValue(v.to_string())
    }

    fn ok_args() -> Vec<(&'static str, Kind)> {
        vec![
            ("path", s("report.html")),
            ("kind", s("document")),
            ("title", s("Q3 report")),
        ]
    }

    #[test]
    fn the_tool_spec_is_a_mutable_local_host_tool_with_the_design_inputs() {
        let spec = vam_runtime::skills::page_publish_tool_spec();
        assert_eq!(spec.name, "page_publish");
        assert_eq!(
            spec.side_effect,
            vam_spec::v1::SideEffectClass::MutableLocal as i32
        );
        let schema: Value = serde_json::from_str(&spec.input_schema_json).unwrap();
        for name in ["path", "kind", "title", "size", "refresh", "show"] {
            assert!(schema["properties"].get(name).is_some(), "{name}");
        }
        assert_eq!(
            schema["properties"]["kind"]["enum"],
            json!(["card", "document", "deck", "app"])
        );
        let sizes = schema["properties"]["size"]["enum"].as_array().unwrap();
        assert_eq!(sizes.len(), 8);
        for size in sizes {
            assert!(WidgetSize::from_agent(size.as_str().unwrap()).is_some());
        }
        assert_eq!(schema["required"], json!(["path", "kind", "title"]));
        assert!(matches!(
            spec.execution_provider,
            Some(vam_spec::v1::tool_spec::ExecutionProvider::HostExec(_))
        ));
        let boot = vam_runtime::skills::boot_candidate_tools(&[], "", false);
        assert!(boot.iter().any(|t| t.name == "page_publish"));
        let entry = catalog_entry();
        assert_eq!(entry.command, "host");
        assert!(!entry.approval_required);
        assert!(crate::effect_path::is_internal_adapter(TOOL));
    }

    #[test]
    fn a_good_call_parses_with_show_on_by_default() {
        let a = parse_args(&args(&ok_args())).unwrap();
        assert_eq!(a.path, "report.html");
        assert_eq!(a.kind, "document");
        assert!(a.show);
        assert!(a.size.is_none());
    }

    #[test]
    fn the_path_is_normalised_and_cannot_leave_the_workspace() {
        let with_path = |p: &str| {
            let mut v = ok_args();
            v[0] = ("path", s(p));
            parse_args(&args(&v))
        };
        assert_eq!(with_path("./a/b.html").unwrap().path, "a/b.html");
        assert_eq!(with_path("/workspace/a.html").unwrap().path, "a.html");
        assert_eq!(with_path("workspace/a.html").unwrap().path, "a.html");
        for bad in ["../x.html", "a/../../x.html", "/etc/passwd", "", "   "] {
            let err = with_path(bad).unwrap_err();
            assert!(
                err.text().starts_with("page_not_found_in_workspace"),
                "{bad}: {err:?}"
            );
        }
    }

    #[test]
    fn the_long_address_names_the_same_file() {
        for long in [
            "/mnt/drive9/workspace/a/b.html",
            "/mnt/drive9/workspace//a/./b.html",
        ] {
            assert_eq!(normalize_entry_path(long).unwrap(), "a/b.html", "{long}");
        }
        for bad in [
            "/mnt/drive9/workspace",
            "/mnt/drive9/workspace/",
            "/mnt/drive9/workspacefoo/a.html",
            "/mnt/drive9/skills/a.html",
            "/mnt/drive9/workspace/../a.html",
            "/mnt/drive9/workspace/.vam/SYSTEM.md",
        ] {
            assert!(normalize_entry_path(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn unknown_kinds_are_not_supported_and_card_and_app_are_accepted() {
        let mut v = ok_args();
        v[1] = ("kind", s("nope"));
        let err = parse_args(&args(&v)).unwrap_err();
        assert!(
            matches!(&err, PublishError::Typed(t) if t.starts_with("kind_not_supported")),
            "{err:?}"
        );
        let mut v = ok_args();
        v[1] = ("kind", s("deck"));
        assert_eq!(parse_args(&args(&v)).unwrap().kind, "deck");
        let mut v = ok_args();
        v[0] = ("path", s("cards/a/page.blocks"));
        v[1] = ("kind", s("card"));
        v.push(("size", s("m")));
        let got = parse_args(&args(&v)).unwrap();
        assert_eq!(
            (got.kind.as_str(), got.size),
            ("card", Some(WidgetSize::MEDIUM))
        );
        v[0] = ("path", s("apps/a/page.json"));
        v[1] = ("kind", s("app"));
        v[3] = ("size", s("4x2"));
        assert_eq!(parse_args(&args(&v)).unwrap().size, WidgetSize::new(4, 2));
    }

    #[test]
    fn bad_fields_are_tool_errors_naming_the_field() {
        let check = |extra: Vec<(&'static str, Kind)>, replace_title: Option<&str>, word: &str| {
            let mut v = ok_args();
            if let Some(t) = replace_title {
                v[2] = ("title", s(t));
            }
            v.extend(extra);
            let err = parse_args(&args(&v)).unwrap_err();
            assert!(
                matches!(&err, PublishError::Field(t) if t.contains(word)),
                "{word}: {err:?}"
            );
        };
        check(vec![], Some(""), "title");
        check(vec![], Some("   "), "title");
        check(vec![], Some(&"x".repeat(121)), "title");
        // A document has no size (AH-R305).
        check(
            vec![("size", s("m"))],
            None,
            "size is only for kind card or app",
        );
        for bad in ["3x1", "1x3", "xl", "4 by 2", ""] {
            check(
                vec![("size", s(bad))],
                None,
                "size must be 1x1, 2x1, 2x2, 4x2, 4x3, s, m or l",
            );
        }
        check(vec![("refresh", s(&"r".repeat(1001)))], None, "refresh");
        check(
            vec![("show", Kind::StringValue("yes".into()))],
            None,
            "show",
        );
        // Edges that pass.
        let mut v = ok_args();
        v[2] = ("title", s(&"x".repeat(120)));
        v.push(("refresh", s(&"r".repeat(1000))));
        assert!(parse_args(&args(&v)).is_ok());
    }

    fn page(title: &str, body: &str) -> CleanPage {
        CleanPage {
            format: 1,
            title: title.into(),
            lang: Some("en".into()),
            css: "h1{color:red}".into(),
            body: body.into(),
            assets: vec![vam_page::Asset {
                path: "chart.png".into(),
                digest: vam_storage::sha256_hex(b"png"),
                mime: "image/png".into(),
                bytes: 3,
            }],
            fonts: vec![],
            actions: vec![],
            warnings: vec![],
        }
    }

    #[test]
    fn a_stored_page_manifest_parses_for_the_sweep_and_reads_back() {
        let dir = tempfile::tempdir().unwrap();
        let layout = Drive9Config::new(dir.path()).layout();
        let p = page("Q3 <report>", "<h1>Q3</h1><img src=\"chart.png\">");
        let stored = store_page(
            &layout,
            "sp_x",
            &p,
            &[("chart.png".into(), b"png".to_vec())],
        )
        .unwrap();
        assert_eq!(stored.asset_count, 1);
        // gc.rs reads every file of the folder as a MerkleManifest.
        let path = layout.manifest_path("sp_x", &format!("page-{}", stored.manifest_hash));
        let parsed = MerkleManifest::deserialize(&std::fs::read_to_string(path).unwrap()).unwrap();
        let names: Vec<&str> = parsed.files.iter().map(|f| f.path.as_str()).collect();
        assert_eq!(names, vec!["assets/chart.png", "clean.json", "index.html"]);
        let live = vam_storage::uses_of_all_lists(&layout).unwrap().pieces;
        assert!(parsed
            .files
            .iter()
            .all(|f| f.chunks.iter().all(|c| live.contains(c))));

        let v = read_version(&layout, "sp_x", &stored.manifest_hash).unwrap();
        assert!(v.html.contains("<title>Q3 &lt;report&gt;</title>"));
        assert!(v.html.contains("<h1>Q3</h1>"));
        assert!(v.html.contains("lang=\"en\""));
        assert_eq!(v.clean["title"], "Q3 <report>");
        assert_eq!(v.assets.len(), 1);
        assert_eq!(v.assets[0].content_type, "image/png");
        let (bytes, ct) = read_asset(&layout, "sp_x", &stored.manifest_hash, "chart.png")
            .unwrap()
            .unwrap();
        assert_eq!((bytes.as_slice(), ct.as_str()), (&b"png"[..], "image/png"));
        assert!(
            read_asset(&layout, "sp_x", &stored.manifest_hash, "other.png")
                .unwrap()
                .is_none()
        );
        let store = SqliteWorkflowStore::in_memory().unwrap();
        delete_manifest(&store, &layout, "sp_x", &stored.manifest_hash);
        assert!(read_version(&layout, "sp_x", &stored.manifest_hash).is_err());
    }

    #[test]
    fn refusals_map_to_the_typed_answers() {
        let issue = |kind, msg: &str| PageIssue {
            kind,
            severity: vam_page::Severity::Error,
            file: "p.html".into(),
            line: 1,
            col: None,
            message: msg.into(),
            fix: "fix it".into(),
        };
        let missing = refusal(&[issue(
            IssueKind::AssetMissing,
            "`nope.png` is not in the workspace",
        )]);
        assert_eq!(missing, typed("asset_missing: nope.png"));
        let wrong = refusal(&[issue(IssueKind::AssetType, "`fake.png` is not PNG")]);
        assert_eq!(wrong, typed("asset_type: fake.png"));
        let other = refusal(&[issue(IssueKind::ScriptNotAllowed, "no scripts")]);
        assert!(other.text().starts_with("page_refused: "), "{other:?}");
    }

    // ---- run(): the whole call over a real turn commit --------------------------------------

    const SESSION: &str = "sess-page";
    const PNG: &[u8] = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR";

    struct Fixture {
        _dir: tempfile::TempDir,
        layout: Drive9Layout,
        store: SqliteWorkflowStore,
        round: u32,
        /// One run id per fixture: the publish rate is kept per run across the whole process.
        run: String,
        /// The Space (the sessions' workspace id) the commits belong to.
        space: String,
        /// Whether the next commit is of a step that has not ended, so no publish reads it.
        unfinished: bool,
    }

    fn fixture() -> Fixture {
        let mut f = fixture_unbound();
        f.bind_space("sp_one");
        f
    }

    /// A fixture whose session is not bound to a Space yet.
    fn fixture_unbound() -> Fixture {
        let dir = tempfile::tempdir().unwrap();
        let layout = Drive9Config::new(dir.path()).layout();
        let store = SqliteWorkflowStore::in_memory().unwrap();
        static NEXT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
        let run = format!(
            "urn:vam:run:local.vam.dev/acme/run-page-{}",
            NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
        );
        store
            .persist_run_spec(
                &run,
                r#"{"inputs":{"prompt":"go"}}"#,
                Some(SESSION),
                "urn:vam:agent:test",
                None,
                "User::\"tester\"",
            )
            .unwrap();
        Fixture {
            _dir: dir,
            layout,
            store,
            round: 0,
            run,
            space: String::new(),
            unfinished: false,
        }
    }

    impl Fixture {
        fn bind_space(&mut self, space: &str) {
            self.space = space.to_string();
            self.store
                .connection
                .lock()
                .unwrap()
                .execute(
                    "INSERT INTO sessions (session_id, desired_state, observed_state, vm_id,
                        workspace_id, storage_profile_id, created_at, updated_at)
                     VALUES (?1, 'RUNNING', 'RUNNING', 'vm', ?2, 'profile', 0, 0)",
                    rusqlite::params![SESSION, space],
                )
                .unwrap();
        }

        /// A complete turn commit that is a private image copy of the guest's disk holding
        /// `files` under `workspace/` (the microVM backend). Skipped when `mke2fs` is missing.
        fn commit_image(&mut self, files: &[(&str, &[u8])]) -> bool {
            self.commit_image_with_links(files, &[])
        }

        /// The folder `workspace/` with `files`, and a link for each `(path, to)` of `links`.
        fn tree(&self, files: &[(&str, &[u8])], links: &[(&str, &str)]) -> tempfile::TempDir {
            let src = tempfile::tempdir().unwrap();
            for (path, bytes) in files {
                let full = src.path().join("workspace").join(path);
                std::fs::create_dir_all(full.parent().unwrap()).unwrap();
                std::fs::write(full, bytes).unwrap();
            }
            std::fs::create_dir_all(src.path().join("workspace")).unwrap();
            for (path, to) in links {
                let full = src.path().join("workspace").join(path);
                std::fs::create_dir_all(full.parent().unwrap()).unwrap();
                std::os::unix::fs::symlink(to, full).unwrap();
            }
            src
        }

        fn commit_image_with_links(
            &mut self,
            files: &[(&str, &[u8])],
            links: &[(&str, &str)],
        ) -> bool {
            if std::process::Command::new("mke2fs")
                .arg("-V")
                .output()
                .map(|o| !(o.status.success() || !o.stderr.is_empty()))
                .unwrap_or(true)
            {
                eprintln!("skipping: mke2fs is not installed");
                return false;
            }
            self.round += 1;
            let src = self.tree(files, links);
            let copy = self.layout.session_turn_image_path(SESSION, self.round);
            std::fs::create_dir_all(copy.parent().unwrap()).unwrap();
            let out = std::process::Command::new("mke2fs")
                .args(["-q", "-F", "-O", "^has_journal", "-m", "0", "-d"])
                .arg(src.path())
                .arg(&copy)
                .arg("16M")
                .output()
                .unwrap();
            assert!(
                out.status.success(),
                "{}",
                String::from_utf8_lossy(&out.stderr)
            );
            let digest = "ab".repeat(32);
            let tail = format!("{:02x}", self.round).repeat(32);
            self.store
                .record_turn_commit_pending(&self.run, SESSION, self.round, 1, &digest, &tail)
                .unwrap();
            self.end_step(&crate::turn_commit::image_token(self.round), &tail, &digest);
            true
        }

        /// Gives the pending commit its copy, and ends its step unless it is `unfinished`.
        fn end_step(&self, copy: &str, tail: &str, digest: &str) {
            self.store
                .set_turn_commit_manifest(&self.run, self.round, copy)
                .unwrap();
            if !self.unfinished {
                self.store
                    .match_turn_commit_tail(&self.run, tail, 2, digest)
                    .unwrap();
            }
        }

        /// A turn commit of a real folder, as the process backend makes it.
        fn commit_tree(&mut self, files: &[(&str, &[u8])], links: &[(&str, &str)]) {
            self.round += 1;
            let src = self.tree(files, links);
            let manager =
                ManifestManager::new(self.layout.clone(), ChunkStore::new(self.layout.clone()));
            let manifest = manager
                .build_from_dir(&self.space, src.path(), None)
                .unwrap();
            let hash = manager.commit_manifest(&manifest).unwrap();
            let digest = "ab".repeat(32);
            let tail = format!("{:02x}", self.round).repeat(32);
            self.store
                .record_turn_commit_pending(&self.run, SESSION, self.round, 1, &digest, &tail)
                .unwrap();
            self.end_step(&hash, &tail, &digest);
        }

        /// A complete turn commit whose manifest holds `files` under `workspace/`.
        fn commit(&mut self, files: &[(&str, &[u8])]) {
            self.round += 1;
            let chunks = ChunkStore::new(self.layout.clone());
            let manager = ManifestManager::new(self.layout.clone(), chunks.clone());
            let mut manifest = MerkleManifest::new(self.space.clone(), None);
            for (path, bytes) in files {
                let hashes = chunk_bytes(bytes)
                    .iter()
                    .map(|c| chunks.put_chunk(c).unwrap())
                    .collect();
                manifest.files.push(ManifestFile {
                    path: format!("workspace/{path}"),
                    size_bytes: bytes.len() as u64,
                    mode_permissions: 0o100644,
                    chunks: hashes,
                });
            }
            let hash = manager.commit_manifest(&manifest).unwrap();
            let digest = "ab".repeat(32);
            let tail = format!("{:02x}", self.round).repeat(32);
            self.store
                .record_turn_commit_pending(&self.run, SESSION, self.round, 1, &digest, &tail)
                .unwrap();
            self.store
                .set_turn_commit_manifest(&self.run, self.round, &hash)
                .unwrap();
            self.store
                .match_turn_commit_tail(&self.run, &tail, 2, &digest)
                .unwrap();
        }

        async fn publish(&self, call: &str, a: Vec<(&str, Kind)>) -> Result<String, PublishError> {
            run(
                &self.store,
                self.layout.clone(),
                SESSION,
                &self.run,
                call,
                &args(&a),
                false,
            )
            .await
        }

        fn cards(&self) -> Vec<serde_json::Value> {
            self.store
                .read_outbox_for_run(&self.run, 0)
                .unwrap()
                .iter()
                .filter(|e| e.event_type == crate::events::TYPE_OUTBOX_CARD)
                .map(|e| {
                    serde_json::from_str::<serde_json::Value>(&e.payload).unwrap()["data"].clone()
                })
                .collect()
        }
    }

    mod in_line;
    mod small;

    const REPORT: &[u8] =
        b"<!doctype html><html lang=\"en\"><head><title>R</title></head><body><h1>R</h1><img alt=\"c\" src=\"chart.png\"></body></html>";

    #[tokio::test]
    async fn a_file_not_in_the_newest_commit_is_not_saved_and_stores_nothing() {
        let mut f = fixture();
        // No commit at all.
        let err = f.publish("c0", ok_args()).await.unwrap_err();
        assert!(err.text().starts_with("page_not_saved"), "{err:?}");
        // A commit without the file.
        f.commit(&[("other.txt", b"x")]);
        let err = f.publish("c1", ok_args()).await.unwrap_err();
        assert!(err.text().starts_with("page_not_saved"), "{err:?}");
        // The path names a folder: not a file.
        f.commit(&[("dir/a.html", REPORT)]);
        let mut a = ok_args();
        a[0] = ("path", s("dir"));
        let err = f.publish("c2", a).await.unwrap_err();
        assert!(
            err.text().starts_with("page_not_found_in_workspace"),
            "{err:?}"
        );
        // A copy whose manifest is gone cannot be read.
        f.commit(&[("report.html", REPORT)]);
        let hash = f
            .store
            .newest_complete_turn_commit_for_space("sp_one")
            .unwrap()
            .unwrap()
            .manifest_hash;
        std::fs::remove_file(f.layout.manifest_path("sp_one", &hash)).unwrap();
        let err = f.publish("c3", ok_args()).await.unwrap_err();
        assert!(err.text().starts_with("page_not_saved"), "{err:?}");
        assert!(f
            .store
            .list_pages("local", &Default::default(), 10)
            .unwrap()
            .is_empty());
    }

    #[tokio::test]
    async fn a_refused_page_and_a_bad_asset_store_nothing() {
        let mut f = fixture();
        f.commit(&[
            (
                "bad.html",
                b"<h1>x</h1><script src=\"https://e.example/a.js\"></script>",
            ),
            ("missing.html", b"<img alt=\"a\" src=\"nope.png\">"),
            ("fake.html", b"<img alt=\"a\" src=\"fake.png\">"),
            ("fake.png", b"this is text"),
        ]);
        let with = |path: &str| {
            let mut a = ok_args();
            a[0] = ("path", s(path));
            a
        };
        let e = f.publish("c1", with("bad.html")).await.unwrap_err();
        assert!(e.text().starts_with("page_refused: "), "{e:?}");
        let e = f.publish("c2", with("missing.html")).await.unwrap_err();
        assert_eq!(e.text(), "asset_missing: nope.png");
        let e = f.publish("c3", with("fake.html")).await.unwrap_err();
        assert_eq!(e.text(), "asset_type: fake.png");
        assert!(f
            .store
            .list_pages("local", &Default::default(), 10)
            .unwrap()
            .is_empty());
        assert!(f.cards().is_empty());
        let dir = f.layout.manifests_dir("sp_one");
        let pages = std::fs::read_dir(dir)
            .unwrap()
            .filter(|e| {
                e.as_ref()
                    .unwrap()
                    .file_name()
                    .to_string_lossy()
                    .starts_with("page-")
            })
            .count();
        assert_eq!(pages, 0);
    }

    #[tokio::test]
    async fn a_publish_stores_rows_a_manifest_a_receipt_line_and_one_card() {
        let mut f = fixture();
        f.commit(&[("report.html", REPORT), ("chart.png", PNG)]);
        let out = f.publish("call-1", ok_args()).await.unwrap();
        let out: Value = serde_json::from_str(&out).unwrap();
        assert_eq!(out["version"], 1);
        assert_eq!(out["kind"], "document");
        assert_eq!(out["title"], "Q3 report");
        let page_id = out["pageId"].as_str().unwrap().to_string();
        assert!(page_id.starts_with("pg_"));
        let v = f.store.get_page_version(&page_id, 1).unwrap().unwrap();
        assert_eq!(v.call_id, "call-1");
        assert_eq!(v.run_id, f.run);
        assert_eq!(v.asset_count, 1);
        assert!(v.source_manifest.is_some());
        let stored = read_version(&f.layout, "sp_one", &v.manifest_hash).unwrap();
        assert!(stored.html.contains("<h1>R</h1>"));
        assert_eq!(stored.assets[0].path, "chart.png");
        // Only the entry and the asset it names were read into the version (PG-R7).
        let m = load_manifest(&f.layout, "sp_one", &v.manifest_hash).unwrap();
        assert_eq!(m.files.len(), 3);
        // Receipt line (PG-R20) and the card event (PG-R21).
        let lines = receipt_lines(&f.store, &f.run);
        assert_eq!(lines[0]["pageId"], page_id.as_str());
        assert_eq!(lines[0]["version"], 1);
        assert_eq!(lines[0]["manifestHash"], v.manifest_hash.as_str());
        let cards = f.cards();
        assert_eq!(cards.len(), 1);
        assert_eq!(cards[0]["source"], "page");
        assert_eq!(cards[0]["pageId"], page_id.as_str());
        assert_eq!(cards[0]["kind"], "document");
        assert_eq!(cards[0]["card_id"], format!("page:{page_id}"));
        // `show: false` adds a version and no second card.
        let mut quiet = ok_args();
        quiet.push(("show", Kind::BoolValue(false)));
        let again: Value =
            serde_json::from_str(&f.publish("call-2", quiet).await.unwrap()).unwrap();
        assert_eq!(again["pageId"], page_id.as_str());
        assert_eq!(again["version"], 2);
        assert_eq!(f.cards().len(), 1);
    }

    // ---- kind app ----

    const APP_PAGE: &str = r#"root = Page("Counter", [Text(data.headline), Form("add", [Number("by", "By", required: true)]), Button("Fail", "fail")])"#;

    fn app_manifest() -> Value {
        json!({
            "v": 1, "format": "blocks/1", "page": "page.blocks",
            "handler": { "command": ["python3", "handler.py"], "timeoutSecs": 10 },
            "actions": {
                "add": { "askFirst": false, "input": { "by": { "type": "integer", "required": true } } },
                "fail": { "askFirst": false, "input": {} }
            },
            "snapshot": "data/snapshot.json", "dataFolder": "data/",
            "schema": { "type": "object", "properties": {
                "count": { "type": "integer" }, "headline": { "type": "string" } } }
        })
    }

    fn app_args() -> Vec<(&'static str, Kind)> {
        vec![
            ("path", s("apps/c/page.json")),
            ("kind", s("app")),
            ("title", s("Counter")),
        ]
    }

    async fn publish_app(
        manifest: &Value,
        page: &str,
        extra: &[(&str, &[u8])],
    ) -> (Fixture, Result<String, PublishError>) {
        let mut f = fixture();
        let manifest = manifest.to_string();
        let mut files: Vec<(&str, &[u8])> = vec![
            ("apps/c/page.json", manifest.as_bytes()),
            ("apps/c/page.blocks", page.as_bytes()),
            ("apps/c/handler.py", b"print('{}')"),
        ];
        files.extend_from_slice(extra);
        f.commit(&files);
        let out = f.publish("call-1", app_args()).await;
        (f, out)
    }

    fn text_of(r: Result<String, PublishError>) -> String {
        r.unwrap_err().text().to_string()
    }

    #[test]
    fn kind_app_needs_a_page_json_path_in_a_folder() {
        assert_eq!(parse_args(&args(&app_args())).unwrap().kind, "app");
        for bad in ["apps/c/page.blocks", "page.json"] {
            let mut v = app_args();
            v[0] = ("path", s(bad));
            let err = parse_args(&args(&v)).unwrap_err();
            assert!(
                matches!(&err, PublishError::Field(t) if t.contains("page.json")),
                "{bad}"
            );
        }
    }

    #[tokio::test]
    async fn app_manifest_a_good_app_is_published_and_pins_its_files_without_data_or_snapshot() {
        let (f, out) = publish_app(
            &app_manifest(),
            APP_PAGE,
            &[
                (
                    "apps/c/data/snapshot.json",
                    br#"{"count":1,"headline":"x"}"#,
                ),
                ("apps/c/data/rows.json", b"[]"),
                ("apps/c/lib/util.py", b"x = 1"),
                ("other/file.txt", b"not in the app"),
            ],
        )
        .await;
        let out: Value = serde_json::from_str(&out.unwrap()).unwrap();
        assert_eq!(out["kind"], "app");
        let v = f
            .store
            .page_versions_for_run(&f.run)
            .unwrap()
            .pop()
            .unwrap();
        let files = read_app_files(&f.layout, "sp_one", &v.manifest_hash).unwrap();
        let names: Vec<&str> = files.iter().map(|(p, _)| p.as_str()).collect();
        assert_eq!(
            names,
            ["handler.py", "lib/util.py", "page.blocks", "page.json"]
        );
    }

    #[tokio::test]
    async fn app_manifest_rule_breaks_are_manifest_invalid_with_a_pointer_and_store_nothing() {
        let mut bad = app_manifest();
        bad["v"] = json!(2);
        let (f, out) = publish_app(&bad, APP_PAGE, &[]).await;
        let text = text_of(out);
        assert!(text.starts_with("manifest_invalid: /v"), "{text}");
        assert!(f.store.page_versions_for_run(&f.run).unwrap().is_empty());

        let mut named = app_manifest();
        named["actions"]["Add!"] = json!({});
        let (_, out) = publish_app(&named, APP_PAGE, &[]).await;
        assert!(text_of(out).starts_with("manifest_invalid: /actions/Add!"));

        // Not JSON, and a missing Blocks file.
        let (_, out) = publish_app(&json!("x"), APP_PAGE, &[]).await;
        assert!(text_of(out).starts_with("manifest_invalid:"));
        let mut gone = app_manifest();
        gone["page"] = json!("missing.blocks");
        let (_, out) = publish_app(&gone, APP_PAGE, &[]).await;
        assert!(text_of(out).starts_with("manifest_invalid: /page"));
    }

    #[tokio::test]
    async fn app_manifest_effects_are_accepted_when_valid_and_refused_with_a_pointer() {
        // OA-R1: a valid effects entry publishes; OA-R5: a Form may name it.
        let mut m = app_manifest();
        m["effects"] = json!({ "mark_done": {
            "label": "Mark done",
            "tool": { "connection": "linear", "name": "save_issue" },
            "args": { "id": "{ticket}" },
            "values": { "ticket": { "type": "string", "required": true } }
        } });
        let page = r#"root = Page("Counter", [Text(data.headline), Form("add", [Number("by", "By", required: true)]), Button("Fail", "fail"), Form("mark_done", [Input("ticket", "Ticket", required: true)])])"#;
        let (f, out) = publish_app(&m, page, &[]).await;
        assert!(out.is_ok(), "{out:?}");
        assert_eq!(f.store.page_versions_for_run(&f.run).unwrap().len(), 1);

        // OA-R2: no label is manifest_invalid with a pointer, and nothing is stored.
        m["effects"]["mark_done"]
            .as_object_mut()
            .unwrap()
            .remove("label");
        let (f, out) = publish_app(&m, page, &[]).await;
        assert!(text_of(out).starts_with("manifest_invalid: /effects/mark_done/label"));
        assert!(f.store.page_versions_for_run(&f.run).unwrap().is_empty());
    }

    #[tokio::test]
    async fn app_manifest_action_names_are_checked_against_the_blocks_page() {
        let page = r#"root = Page("Counter", [Text(data.headline), Button("Remove", "remove")])"#;
        let (f, out) = publish_app(&app_manifest(), page, &[]).await;
        let text = text_of(out);
        assert!(text.starts_with("manifest_invalid:"), "{text}");
        assert!(text.contains("remove"), "{text}");
        assert!(f.store.page_versions_for_run(&f.run).unwrap().is_empty());
    }

    /// UA-R1 to UA-R4: the settings are checked at publish, after every other fault.
    #[tokio::test]
    async fn button_settings_are_checked_last_and_store_nothing() {
        let mut m = app_manifest();
        m["actions"]["add"]
            .as_object_mut()
            .unwrap()
            .remove("askFirst");
        m["actions"]["fail"]["description"] = json!("two\nlines");
        let page = r#"root = Page("Counter", [Text(data.headline), Form("add", [Number("by", "By", required: true)]), Button("Fail", "fail", confirm: "Sure?")])"#;
        let (f, out) = publish_app(&m, page, &[]).await;
        let text = text_of(out);
        assert!(
            text.starts_with(
                "manifest_invalid: /actions/add/askFirst: set askFirst to true or false on: add."
            ),
            "{text}"
        );
        assert_eq!(text.lines().count(), 3, "{text}");
        assert!(text.contains("set askFirst to true on: fail"), "{text}");
        assert!(text.contains("the description of fail"), "{text}");
        assert!(f.store.page_versions_for_run(&f.run).unwrap().is_empty());

        // The page's own fault, the schema and the print style are named before the settings.
        let (_, out) = publish_app(&m, r#"root = Page("T", [Text(data.nope)])"#, &[]).await;
        assert!(text_of(out).starts_with("page_refused:"));
        let mut print = m.clone();
        print["printCss"] = json!("gone.css");
        let (_, out) = publish_app(&print, page, &[]).await;
        assert!(text_of(out).starts_with("manifest_invalid: /printCss"));
        m.as_object_mut().unwrap().remove("schema");
        let (_, out) = publish_app(&m, page, &[]).await;
        assert!(text_of(out).starts_with("manifest_invalid: /schema"));
    }

    /// UA-R5: the names' warnings first, then the Blocks check's; at most 10 in the answer, all
    /// of them in the stored report, and no field when there are none.
    #[tokio::test]
    async fn an_apps_warnings_are_in_the_answer_and_the_report() {
        let (_, out) = publish_app(&app_manifest(), APP_PAGE, &[]).await;
        let answer: Value = serde_json::from_str(&out.unwrap()).unwrap();
        assert_eq!(answer["warnings"], json!([OLD_FORMAT_WARNING]), "{answer}");

        let mut m = app_manifest();
        for i in 0..9 {
            m["actions"][format!("extra{i}")] = json!({ "askFirst": false });
        }
        m["actions"]["delete_row"] = json!({ "askFirst": false });
        m["actions"]["pay"] = json!({ "askFirst": false });
        let (f, out) = publish_app(&m, APP_PAGE, &[]).await;
        let answer: Value = serde_json::from_str(&out.unwrap()).unwrap();
        let shown = answer["warnings"].as_array().unwrap();
        assert_eq!(shown.len(), 10);
        assert!(shown[0]
            .as_str()
            .unwrap()
            .starts_with("action delete_row has askFirst false"));
        assert!(shown[1]
            .as_str()
            .unwrap()
            .starts_with("action pay has askFirst false"));
        assert!(shown[2..9].iter().all(|w| w
            .as_str()
            .unwrap()
            .contains("is not used by any Form or Button")));
        assert_eq!(shown[9], OLD_FORMAT_WARNING);
        let v = f
            .store
            .page_versions_for_run(&f.run)
            .unwrap()
            .pop()
            .unwrap();
        let report: Vec<Value> = serde_json::from_str(&v.clean_report).unwrap();
        // Two names, eleven actions no button uses, and the older kind.
        assert_eq!(report.len(), 14);
        assert_eq!(report[13]["message"], OLD_FORMAT_WARNING);
        assert_eq!(report[0]["path"], "/actions/delete_row/askFirst");
        assert_eq!(report[0]["message"], shown[0]);
        assert_eq!(report[12].as_object().unwrap().len(), 2);
    }

    /// FA-R404: an app with a `page.json` is still published, and hears once, after all else, that
    /// its format goes away.
    #[tokio::test]
    async fn an_old_app_is_published_with_one_warning_that_its_format_goes_away() {
        let mut m = app_manifest();
        m["actions"]["pay"] = json!({ "askFirst": false });
        let (f, out) = publish_app(&m, APP_PAGE, &[]).await;
        let answer: Value = serde_json::from_str(&out.unwrap()).unwrap();
        assert_eq!(answer["version"], 1);
        let shown = answer["warnings"].as_array().unwrap();
        assert!(shown.len() > 1, "{answer}");
        assert_eq!(shown[shown.len() - 1], OLD_FORMAT_WARNING);
        assert_eq!(shown.iter().filter(|w| *w == OLD_FORMAT_WARNING).count(), 1);
        let v = f
            .store
            .page_versions_for_run(&f.run)
            .unwrap()
            .pop()
            .unwrap();
        let report: Vec<Value> = serde_json::from_str(&v.clean_report).unwrap();
        assert_eq!(
            report.last().unwrap(),
            &json!({ "path": "/format", "message": OLD_FORMAT_WARNING })
        );
    }

    /// AL-R262: what wastes the width comes first, and the app is published all the same.
    #[tokio::test]
    async fn an_apps_layout_warnings_come_first() {
        let mut m = app_manifest();
        m["actions"]["pay"] = json!({ "askFirst": false });
        let page = r#"root = Page("Counter", [add, all, notes, more, Button("Fail", "fail")])
add = Form("add", [Number("by", "By", required: true)])
all = Section("All", [List(data.rows, Text(item.a))])
notes = Section("Notes", [Text(data.headline)])
more = Card([Text("More")])
"#;
        m["schema"]["properties"]["rows"] = json!({ "type": "array", "items": {
            "type": "object", "properties": { "a": { "type": "string" } } } });
        let (f, out) = publish_app(&m, page, &[]).await;
        let answer: Value = serde_json::from_str(&out.unwrap()).unwrap();
        let shown = answer["warnings"].as_array().unwrap();
        let starts = |at: usize, with: &str| shown[at].as_str().unwrap().starts_with(with);
        assert!(
            starts(0, "The Page at page.blocks:1:8 has 4 boxes"),
            "{answer}"
        );
        assert!(
            starts(1, "The Form at page.blocks:2:7 stands before"),
            "{answer}"
        );
        assert!(starts(2, "action pay"), "{answer}");
        let v = f
            .store
            .page_versions_for_run(&f.run)
            .unwrap()
            .pop()
            .unwrap();
        let report: Value = serde_json::from_str(&v.clean_report).unwrap();
        assert_eq!(report[0], json!({ "path": "/layout", "message": shown[0] }));
    }

    /// AH-R310: the fit warning stands between the settings' and the Blocks check's.
    #[tokio::test]
    async fn an_apps_fit_warning_follows_its_settings_warnings() {
        let mut m = app_manifest();
        m["actions"]["pay"] = json!({ "askFirst": false });
        let page = format!(
            "{}, Html(\"\"\"<table><tr><td>1</td><td>2</td><td>3</td><td>4</td></tr></table>\"\"\")])",
            APP_PAGE.trim_end().strip_suffix("])").unwrap()
        );
        let (f, out) = publish_app(&m, &page, &[]).await;
        let answer: Value = serde_json::from_str(&out.unwrap()).unwrap();
        assert!(answer.get("size").is_none(), "no size was stated: {answer}");
        let shown = answer["warnings"].as_array().unwrap();
        let fit = "A table with 4 columns does not fit 2x1. Use 4x2, or show at most 3 columns.";
        assert!(shown[0].as_str().unwrap().starts_with("action pay"));
        assert_eq!(shown[1], fit);
        assert!(shown[2].as_str().unwrap().contains("is not used by any"));
        let v = f
            .store
            .page_versions_for_run(&f.run)
            .unwrap()
            .pop()
            .unwrap();
        let report: Value = serde_json::from_str(&v.clean_report).unwrap();
        assert_eq!(report[1], json!({ "path": "/size", "message": fit }));
    }

    /// `n` rows, and a page that shows `tables` of them with a question on each row.
    fn many(n: usize) -> String {
        let row = |i| json!({"id": i, "a": format!("Client {i}"), "b": "Waiting"});
        json!({ "rows": (0..n).map(row).collect::<Vec<_>>() }).to_string()
    }

    /// 60 rows of long text: 9 tables of them are over 512 KB with few elements, so quick to draw.
    fn long_rows() -> String {
        many(60).replace("Waiting", &"word ".repeat(200))
    }

    fn many_page(tables: usize, action: &str) -> String {
        let table = format!(
            "Table(data.rows, [Col(\"A\", item.a), Col(\"B\", item.b)], limit: 200{action})"
        );
        format!("root = Page(\"T\", [{}])\n", vec![table; tables].join(", "))
    }

    const ASKING: &str =
        r#", actions: [Button("Done", "add", values: {by: item.id}, confirm: "Are you sure?")]"#;

    fn many_manifest() -> Value {
        let mut m = app_manifest();
        m["actions"].as_object_mut().unwrap().remove("fail");
        m["actions"]["add"]["askFirst"] = json!(true);
        m["schema"] = json!({ "type": "object", "properties": { "rows": { "type": "array",
            "items": { "type": "object", "properties": { "id": { "type": "integer" },
                "a": { "type": "string" }, "b": { "type": "string" } } } } } });
        m
    }

    /// The number in the rows warning, checked against its whole text.
    fn rows_said(warning: &Value) -> usize {
        let text = warning.as_str().unwrap();
        let n = text.split("at most ").nth(1).unwrap();
        let n: usize = n.split(' ').next().unwrap().parse().unwrap();
        assert_eq!(text, format!("With today's data this page is too big. Each table and list shows at most {n} rows. Set a lower limit, or show totals."));
        n
    }

    /// AL-R113: after the layout (AL-R262) and size warnings, before the Blocks check's, and in the
    /// report as `/rows`.
    #[tokio::test]
    async fn an_app_hears_how_many_rows_it_shows_with_todays_data() {
        let mut m = many_manifest();
        m["actions"]["spare"] = json!({ "askFirst": false });
        let data = many(200);
        let snapshot: &[(&str, &[u8])] = &[("apps/c/data/snapshot.json", data.as_bytes())];
        let mut page = many_page(5, ASKING);
        page = page.replacen(
            "[Table",
            "[Html(\"\"\"<table><tr><td>1</td><td>2</td><td>3</td><td>4</td></tr></table>\"\"\"), Table",
            1,
        );
        let (f, out) = publish_app(&m, &page, snapshot).await;
        let answer: Value = serde_json::from_str(&out.unwrap()).unwrap();
        let shown = answer["warnings"].as_array().unwrap();
        let stack = "The Page at page.blocks:1:8 has 5 boxes under one another";
        assert!(shown[0].as_str().unwrap().starts_with(stack), "{answer}");
        assert!(
            shown[1].as_str().unwrap().contains("does not fit"),
            "{answer}"
        );
        let n = rows_said(&shown[2]);
        assert!((1..200).contains(&n));
        assert!(shown[3].as_str().unwrap().contains("is not used by any"));
        let v = f
            .store
            .page_versions_for_run(&f.run)
            .unwrap()
            .pop()
            .unwrap();
        let report: Value = serde_json::from_str(&v.clean_report).unwrap();
        assert_eq!(report[2], json!({ "path": "/rows", "message": shown[2] }));
        // It opens with that many.
        let drawn = AppData::Call(serde_json::from_str(&data).unwrap());
        let open = read_app_rendered(
            &f.layout,
            "sp_one",
            &v.manifest_hash,
            "apps/c/page.json",
            &drawn,
            None,
            &Default::default(),
        )
        .unwrap();
        assert!(open.html.contains(&format!("and {} more", 200 - n)));
        // With little data it hears nothing.
        let few = many(20);
        let (_, out) =
            publish_app(&m, &page, &[("apps/c/data/snapshot.json", few.as_bytes())]).await;
        assert!(!out.unwrap().contains("too big"));
    }

    /// AL-R113: neither a trial that fails nor one that is slow stops the publish.
    #[tokio::test]
    async fn a_failed_or_slow_trial_drawing_publishes_the_app() {
        let data = long_rows();
        let snapshot: &[(&str, &[u8])] = &[("apps/c/data/snapshot.json", data.as_bytes())];
        // The picture is no picture, so the page can't be drawn. Publishing an app never said so.
        let page = many_page(5, ASKING).replacen("[Table", "[Image(\"a.png\", \"x\"), Table", 1);
        let files = [snapshot[0], ("apps/c/a.png", b"not a picture".as_slice())];
        let (_, out) = publish_app(&many_manifest(), &page, &files).await;
        let answer: Value = serde_json::from_str(&out.unwrap()).unwrap();
        assert_eq!(answer["version"], 1);
        assert!(!answer.to_string().contains("too big"), "{answer}");

        let trial = || {
            let data: Value = serde_json::from_str(&data).unwrap();
            let opts = vam_spec::blocks::CheckOptions::new(vam_spec::blocks::Kind::App);
            let page = many_page(9, "");
            let checked =
                vam_spec::blocks::check(&page, Some(&many_manifest()), Some(&data), &opts);
            Trial {
                checked: checked.unwrap(),
                data,
                print: None,
                root: "apps/c/".into(),
            }
        };
        let said = data_warnings(trial(), HashMap::new(), CHECK_BUDGET).await;
        assert_eq!(said.len(), 1);
        let said = data_warnings(trial(), HashMap::new(), Duration::ZERO).await;
        assert!(said.is_empty());
    }

    /// AL-R113, AH-R308.
    #[tokio::test]
    async fn a_refresh_brings_no_rows_warning() {
        let mut f = fixture();
        let (page, data) = (many_page(9, ""), long_rows());
        f.commit(&[
            ("c/page.blocks", page.as_bytes()),
            ("c/snapshot.json", data.as_bytes()),
        ]);
        let answer = f.publish("c1", card_args("c/page.blocks")).await.unwrap();
        let answer: Value = serde_json::from_str(&answer).unwrap();
        let said = answer["warnings"].as_array().unwrap();
        rows_said(said.last().unwrap());
        let version = |n| {
            let id = answer["pageId"].as_str().unwrap();
            f.store.get_page_version(id, n).unwrap().unwrap()
        };
        let report: Value = serde_json::from_str(&version(1).clean_report).unwrap();
        let rows = said.len() - 1;
        assert_eq!(report["warnings"][rows]["path"], "/rows");
        assert_eq!(report["warnings"][rows]["message"], said[rows]);

        let source = format!("{}pin_1:k", crate::card_refresh::SOURCE_PREFIX);
        let changed = f.store.connection.lock().unwrap().execute(
            "UPDATE runs SET source = ?1 WHERE run_id = ?2",
            [&source, &f.run],
        );
        assert_eq!(changed.unwrap(), 1);
        let again = f.publish("c2", card_args("c/page.blocks")).await.unwrap();
        let again: Value = serde_json::from_str(&again).unwrap();
        assert_eq!(again["version"], 2);
        assert!(again.get("warnings").is_none(), "{again}");
        assert!(!version(2).clean_report.contains("/rows"));
    }

    /// A picture that only a cut row shows is stored with the card all the same.
    #[tokio::test]
    async fn a_card_that_is_too_big_keeps_every_picture_it_names() {
        let mut f = fixture();
        let page = many_page(9, "").replacen(
            "[Table",
            "[Html(\"\"\"<style>.a { background: url(back.png) }</style><IMG src=\"html.png\" alt=\"x\"><div class=\"a\">x</div>\"\"\"), List(data.rows, Column([Text(item.a), Image(\"late.png\", \"x\", when: item.id == 40)]), limit: 200), Table",
            1,
        );
        let data = long_rows();
        f.commit(&[
            ("c/page.blocks", page.as_bytes()),
            ("c/snapshot.json", data.as_bytes()),
            ("c/late.png", PNG),
            ("c/back.png", PNG),
            ("c/html.png", PNG),
        ]);
        let out = f.publish("c1", card_args("c/page.blocks")).await.unwrap();
        assert!(out.contains("this page is too big"), "{out}");
        let version = f
            .store
            .get_page_version(&page_id(&out), 1)
            .unwrap()
            .unwrap();
        let open = read_version(&f.layout, "sp_one", &version.manifest_hash).unwrap();
        for name in ["late.png", "back.png", "html.png"] {
            assert!(open.html.contains(name), "{name}");
        }
    }

    /// A picture that is missing is refused at publish, also when only a cut row shows it.
    #[tokio::test]
    async fn a_card_that_is_too_big_with_a_missing_picture_is_refused() {
        let mut f = fixture();
        let page = many_page(9, "").replacen(
            "[Table",
            "[List(data.rows, Column([Text(item.a), Image(\"gone.png\", \"x\", when: item.id == 40)]), limit: 200), Table",
            1,
        );
        let data = long_rows();
        f.commit(&[
            ("c/page.blocks", page.as_bytes()),
            ("c/snapshot.json", data.as_bytes()),
        ]);
        let out = f.publish("c1", card_args("c/page.blocks")).await;
        assert!(format!("{:?}", out.unwrap_err()).contains("gone.png"));
        // Nor one that is no picture.
        f.commit(&[
            ("c/page.blocks", page.as_bytes()),
            ("c/snapshot.json", data.as_bytes()),
            ("c/gone.png", b"not a picture".as_slice()),
        ]);
        let out = f.publish("c2", card_args("c/page.blocks")).await;
        assert!(format!("{:?}", out.unwrap_err()).contains("gone.png"));
    }

    /// UA-R6: a version published before the settings existed opens, and a copy keeps its marks.
    #[tokio::test]
    async fn an_unmarked_version_still_opens() {
        let (f, hash) = published_app().await;
        let mut old = app_manifest();
        old["actions"]["add"]
            .as_object_mut()
            .unwrap()
            .remove("askFirst");
        old["actions"]["fail"]["description"] = json!(3);
        let files = [("page.json".to_string(), old.to_string().into_bytes())];
        let hash = repin(&f, &hash, &files);
        assert!(draw(&f, &hash, &AppData::Head).is_ok());
        let pinned = read_app_file(&f.layout, "sp_one", &hash, "page.json")
            .unwrap()
            .unwrap();
        let app = crate::app_manifest::validate(&serde_json::from_slice(&pinned).unwrap()).unwrap();
        assert!(app.asks_first("add") && !app.asks_first("fail"));
        let copy = publish_copy(
            &f.store,
            &f.layout,
            &CopyRequest {
                template: &page_of(&f).await,
                manifest_hash: &hash,
                owner: "",
                space_id: "sp_copy",
            },
        )
        .unwrap();
        let row = f.store.get_page_version(&copy.page_id, 1).unwrap().unwrap();
        let copied = read_app_file(&f.layout, "sp_copy", &row.manifest_hash, "page.json").unwrap();
        assert_eq!(copied, Some(pinned));
    }

    #[tokio::test]
    async fn app_manifest_schema_or_snapshot() {
        let mut m = app_manifest();
        m.as_object_mut().unwrap().remove("schema");
        // Neither a schema nor a snapshot file in the commit: refused.
        let (_, out) = publish_app(&m, APP_PAGE, &[]).await;
        assert!(text_of(out).starts_with("manifest_invalid: /schema"));
        // A readable snapshot stands in for the schema.
        let (_, out) = publish_app(
            &m,
            APP_PAGE,
            &[(
                "apps/c/data/snapshot.json",
                br#"{"count":0,"headline":"h"}"#,
            )],
        )
        .await;
        out.unwrap();
        // A snapshot that is not JSON is refused.
        let (_, out) = publish_app(&m, APP_PAGE, &[("apps/c/data/snapshot.json", b"nope")]).await;
        assert!(text_of(out).starts_with("manifest_invalid: /snapshot"));
    }

    // ---- microVM read (PG-R35) --------------------------------------------------------------

    #[tokio::test]
    async fn a_page_read_only_list_on_an_image_reads_only_the_listed_files() {
        let mut f = fixture();
        let css: &[u8] = b"body{background:url(bg.png)}";
        let html: &[u8] = b"<!doctype html><html><head><title>R</title><link rel=\"stylesheet\" href=\"s.css\"></head><body><h1>R</h1><img alt=\"c\" src=\"chart.png\"></body></html>";
        if !f.commit_image(&[
            ("report.html", html),
            ("s.css", css),
            ("chart.png", PNG),
            ("bg.png", PNG),
            ("other.txt", b"never read"),
            ("secret/keys.txt", b"never read either"),
            ("big.bin", &vec![1u8; 100_000]),
        ]) {
            return;
        }
        let image = f.layout.session_turn_image_path(SESSION, f.round);
        let got = read_from_image(image, "report.html", clean_job("report.html"))
            .await
            .unwrap();
        let (page, read) = (got.value, got.files);
        let mut names: Vec<&str> = read.keys().map(String::as_str).collect();
        names.sort();
        // The entry, the style file it links, and the assets the page and the style file name.
        assert_eq!(names, vec!["bg.png", "chart.png", "report.html", "s.css"]);
        assert_eq!(page.assets.len(), 2);

        // The whole call over the image: stored, with the same files.
        let out = f
            .publish("c1", ok_args())
            .await
            .expect("published from the image copy");
        let out: Value = serde_json::from_str(&out).unwrap();
        let v = f
            .store
            .get_page_version(out["pageId"].as_str().unwrap(), 1)
            .unwrap()
            .unwrap();
        assert!(v.source_manifest.unwrap().starts_with("image:"));
        let m = load_manifest(&f.layout, "sp_one", &v.manifest_hash).unwrap();
        let mut stored: Vec<&str> = m.files.iter().map(|f| f.path.as_str()).collect();
        stored.sort();
        assert_eq!(
            stored,
            vec![
                "assets/bg.png",
                "assets/chart.png",
                "clean.json",
                "index.html"
            ]
        );
    }

    // ---- an app page drawn at open (AP-R35, PG-R47) ----

    /// A published app (no snapshot pinned) and the hash of its version.
    async fn published_app() -> (Fixture, String) {
        let manifest = app_manifest().to_string();
        let mut f = fixture();
        f.commit(&[
            ("apps/c/page.json", manifest.as_bytes()),
            ("apps/c/page.blocks", APP_PAGE.as_bytes()),
            ("apps/c/handler.py", b"print('{}')"),
        ]);
        let out = f.publish("call-1", app_args()).await.unwrap();
        let out: Value = serde_json::from_str(&out).unwrap();
        let v = f
            .store
            .get_page_version(out["pageId"].as_str().unwrap(), 1)
            .unwrap()
            .unwrap();
        (f, v.manifest_hash)
    }

    /// Pins `files` as an app version, unchecked. The hash of its manifest.
    fn store_version(f: &Fixture, files: &[(&str, &[u8])]) -> String {
        let chunks = ChunkStore::new(f.layout.clone());
        let mut version = MerkleManifest::new(f.space.clone(), None);
        for (path, bytes) in files {
            let hashes = chunk_bytes(bytes)
                .into_iter()
                .map(|c| chunks.put_chunk(&c).unwrap())
                .collect();
            version.files.push(ManifestFile {
                path: path.to_string(),
                size_bytes: bytes.len() as u64,
                mode_permissions: 0o100644,
                chunks: hashes,
            });
        }
        write_page_manifest(&f.layout, &f.space, &version).unwrap()
    }

    /// Writes the Space's workspace HEAD holding `files` (paths relative to the workspace).
    fn write_head(f: &Fixture, files: &[(&str, &[u8])]) {
        let chunks = ChunkStore::new(f.layout.clone());
        let mut head = MerkleManifest::new(f.space.clone(), None);
        for (path, bytes) in files {
            let hashes = chunk_bytes(bytes)
                .into_iter()
                .map(|c| chunks.put_chunk(&c).unwrap())
                .collect();
            head.files.push(ManifestFile {
                path: format!("workspace/{path}"),
                size_bytes: bytes.len() as u64,
                mode_permissions: 0o100644,
                chunks: hashes,
            });
        }
        let manager = ManifestManager::new(f.layout.clone(), chunks);
        let hash = manager.commit_manifest(&head).unwrap();
        manager.write_head(&f.space, &hash).unwrap();
    }

    fn draw(f: &Fixture, hash: &str, data: &AppData) -> Result<StoredVersion, DrawError> {
        read_app_rendered(
            &f.layout,
            &f.space,
            hash,
            "apps/c/page.json",
            data,
            None,
            &vam_spec::blocks::Theme::default(),
        )
    }

    /// UA-R51: the page check of a test (`vam-doc app-page`) and opening the app give one result.
    #[tokio::test]
    async fn the_page_check_of_a_test_gives_what_opening_the_app_gives() {
        use vam_doc::app_page::{draw as check, AppPageExport, AppPageRequest};
        let page = |image: &str| {
            format!(
                r#"root = Page("C", [Stat("Count", number(data.count)), Image("{image}", "Logo"), Button("Add", "add")])"#
            )
        };
        let manifest = json!({
            "v": 1, "format": "blocks/1", "page": "page.blocks",
            "handler": { "command": ["python3", "handler.py"] },
            "actions": { "add": { "input": {} } },
            "snapshot": "data/snapshot.json", "dataFolder": "data"
        });
        let good = json!({ "count": 1 });
        // A page, its data when opened, and whether it opens.
        for (image, bad_image, data, opens) in [
            ("logo.png", false, good.clone(), true),
            ("logo.png", false, json!({ "total": 1 }), false),
            ("logo.png", true, good.clone(), false),
            ("data/logo.png", false, good.clone(), false),
        ] {
            let f = fixture();
            let (program, manifest_text) = (page(image), manifest.to_string());
            let logo: &[u8] = if bad_image { b"not a picture" } else { PNG };
            let files: Vec<(&str, &[u8])> = vec![
                ("page.json", manifest_text.as_bytes()),
                ("page.blocks", program.as_bytes()),
                ("handler.py", b"print('{}')"),
                ("logo.png", logo),
            ];
            // Stored as a version directly: publishing would refuse the bad pages itself.
            let hash = store_version(&f, &files);
            let opened = draw(&f, &hash, &AppData::Call(data.clone()));

            let dir = tempfile::tempdir().unwrap();
            std::fs::create_dir(dir.path().join("data")).unwrap();
            std::fs::write(dir.path().join("data/logo.png"), PNG).unwrap();
            for (name, bytes) in &files {
                std::fs::write(dir.path().join(name), bytes).unwrap();
            }
            let tested = check(&AppPageRequest {
                app: None,
                dir: dir.path().to_string_lossy().into_owned(),
                files: files.iter().map(|(name, _)| name.to_string()).collect(),
                program: program.clone(),
                manifest: manifest.clone(),
                data: Some(data),
            });
            match opened {
                Ok(_) => assert_eq!(tested, AppPageExport::Ok),
                Err(e) => assert_eq!(tested, AppPageExport::Fault(e.to_string())),
            }
            assert_eq!(tested == AppPageExport::Ok, opens, "{image}: {tested:?}");
        }
    }

    /// AH-R312: `blocks.css` is in no stored file, so what was published before the small look has it.
    #[tokio::test]
    async fn an_existing_card_is_drawn_with_the_small_look() {
        const SMALL_LOOK: &str = "@media (width<=299.98px)";
        let (app, app_hash) = published_app().await;
        let mut card = fixture();
        card.commit(&[("c/page.blocks", b"root = Page(\"T\", [Stat(\"A\", 1)])\n")]);
        let out = card.publish("c1", card_args("c/page.blocks")).await;
        let out: Value = serde_json::from_str(&out.unwrap()).unwrap();
        let version = card
            .store
            .get_page_version(out["pageId"].as_str().unwrap(), 1)
            .unwrap()
            .unwrap();
        for (f, hash) in [(&app, &app_hash), (&card, &version.manifest_hash)] {
            let manifest = load_manifest(&f.layout, "sp_one", hash).unwrap();
            let chunks = ChunkStore::new(f.layout.clone());
            for file in &manifest.files {
                let bytes = read_file(&chunks, &manifest, &file.path).unwrap().unwrap();
                let text = String::from_utf8_lossy(&bytes);
                assert!(!text.contains(".vam-b-page"), "{}", file.path);
            }
        }
        let drawn_app = draw(&app, &app_hash, &AppData::Head).unwrap();
        let drawn_card = read_version(&card.layout, "sp_one", &version.manifest_hash).unwrap();
        for drawn in [drawn_app, drawn_card] {
            assert!(drawn.html.contains(SMALL_LOOK), "{}", drawn.html);
            assert!(drawn.clean["css"].as_str().unwrap().contains(SMALL_LOOK));
        }
    }

    /// AL-R200: what was published before gets the new look when it is drawn, with no new publish.
    #[tokio::test]
    async fn an_existing_app_is_drawn_with_the_new_look() {
        let (f, hash) = published_app().await;
        let manifest = load_manifest(&f.layout, "sp_one", &hash).unwrap();
        let chunks = ChunkStore::new(f.layout.clone());
        for file in &manifest.files {
            let bytes = read_file(&chunks, &manifest, &file.path).unwrap().unwrap();
            assert!(
                !String::from_utf8_lossy(&bytes).contains("--b-canvas"),
                "{}",
                file.path
            );
        }
        let drawn = draw(&f, &hash, &AppData::Head).unwrap();
        let css = drawn.clean["css"].as_str().unwrap();
        for look in [
            "background:var(--b-canvas)",
            "min-height:36px",
            "box-shadow:var(--b-shadow)",
        ] {
            assert!(css.contains(look), "{look}: {css}");
        }
        assert!(drawn.html.contains("--b-canvas"));
    }

    #[tokio::test]
    async fn an_app_page_draws_the_snapshot_at_the_workspace_head() {
        let (f, hash) = published_app().await;
        write_head(
            &f,
            &[(
                "apps/c/data/snapshot.json",
                br#"{"count":2,"headline":"Count is 2"}"#,
            )],
        );
        let page = draw(&f, &hash, &AppData::Head).unwrap();
        assert!(page.html.contains("Count is 2"), "{}", page.html);
        assert!(page.clean.get("body").is_some());
        // A newer commit shows its newer data.
        write_head(
            &f,
            &[(
                "apps/c/data/snapshot.json",
                br#"{"count":9,"headline":"Count is 9"}"#,
            )],
        );
        assert!(draw(&f, &hash, &AppData::Head)
            .unwrap()
            .html
            .contains("Count is 9"));
    }

    #[tokio::test]
    async fn a_call_state_is_drawn_over_the_head() {
        let (f, hash) = published_app().await;
        write_head(
            &f,
            &[(
                "apps/c/data/snapshot.json",
                br#"{"count":2,"headline":"Count is 2"}"#,
            )],
        );
        let live = AppData::Call(json!({ "count": 5, "headline": "Count is 5" }));
        let page = draw(&f, &hash, &live).unwrap();
        assert!(page.html.contains("Count is 5"));
        assert!(!page.html.contains("Count is 2"));
    }

    const PRINT: &str = "@page { size: A4 landscape }\n.vam-b-tablist { display: flex }";

    fn hash_of(f: &Fixture, out: &str) -> String {
        let out: Value = serde_json::from_str(out).unwrap();
        f.store
            .get_page_version(out["pageId"].as_str().unwrap(), 1)
            .unwrap()
            .unwrap()
            .manifest_hash
    }

    fn css_of(v: &StoredVersion) -> String {
        v.clean["css"].as_str().unwrap().to_string()
    }

    #[tokio::test]
    async fn an_app_carries_its_colour_only_while_the_company_allows_it() {
        let mut m = app_manifest();
        m["accent"] = json!("teal");
        let (f, out) = publish_app(&m, APP_PAGE, &[]).await;
        let hash = hash_of(&f, &out.unwrap());
        let drawn = |theme: &vam_spec::blocks::Theme| {
            let path = "apps/c/page.json";
            read_app_rendered(
                &f.layout,
                "sp_one",
                &hash,
                path,
                &AppData::Head,
                None,
                theme,
            )
            .unwrap()
            .clean
        };
        let mut theme = vam_spec::blocks::Theme::default();
        assert_eq!(drawn(&theme)["accent"], "teal");
        theme.accents = vec!["red".into()];
        assert!(drawn(&theme).get("accent").is_none());

        for wrong in [json!("Teal"), json!("turquoise"), json!(3)] {
            m["accent"] = wrong;
            let (f, out) = publish_app(&m, APP_PAGE, &[]).await;
            let text = text_of(out);
            assert!(text.starts_with("manifest_invalid: /accent"), "{text}");
            assert!(f.store.page_versions_for_run(&f.run).unwrap().is_empty());
        }
        // A version pinned before the field had a meaning still opens.
        let parsed = crate::app_manifest::validate(&m).unwrap();
        assert!(parsed.accent.is_err());
    }

    #[tokio::test]
    async fn print_css_of_an_app_is_pinned_and_drawn_after_the_default() {
        let mut m = app_manifest();
        m["printCss"] = json!("./style/print.css");
        let (f, out) = publish_app(
            &m,
            APP_PAGE,
            &[("apps/c/style/print.css", PRINT.as_bytes())],
        )
        .await;
        let hash = hash_of(&f, &out.unwrap());
        let css = css_of(&draw(&f, &hash, &AppData::Head).unwrap());
        assert!(css.contains("landscape"), "{css}");
        assert_eq!(css.matches("@media print").count(), 2);

        // Without the field the app has the default only.
        let (f, out) =
            publish_app(&app_manifest(), APP_PAGE, &[("apps/c/print.css", b"p {")]).await;
        let hash = hash_of(&f, &out.unwrap());
        let css = css_of(&draw(&f, &hash, &AppData::Head).unwrap());
        assert_eq!(css.matches("@media print").count(), 1);
    }

    #[tokio::test]
    async fn print_css_that_breaks_a_rule_is_refused_and_stores_nothing() {
        for (name, file, want) in [
            (
                json!("print.css"),
                None,
                "manifest_invalid: /printCss: print.css",
            ),
            (
                json!("print.txt"),
                Some("p {}"),
                "manifest_invalid: /printCss",
            ),
            (
                json!("../print.css"),
                Some("p {}"),
                "manifest_invalid: /printCss",
            ),
            (
                json!("data/print.css"),
                Some("p {}"),
                "manifest_invalid: /printCss",
            ),
            (json!(7), Some("p {}"), "manifest_invalid: /printCss"),
            (
                json!("./ print.css"),
                Some("p {}"),
                "manifest_invalid: /printCss",
            ),
            (
                json!("print.css?.css"),
                Some("p {}"),
                "manifest_invalid: /printCss",
            ),
            (
                json!("print.css"),
                Some("p { background: url(data/logo.png) }"),
                "page_refused: print.css:1:",
            ),
            (
                json!("print.css"),
                Some("p {}\n}"),
                "page_refused: print.css:2:",
            ),
            (
                json!("print.css"),
                Some("p { background: url(https://example.com/x.png) }"),
                "page_refused: print.css:1:",
            ),
        ] {
            let mut m = app_manifest();
            m["printCss"] = name.clone();
            let mut files: Vec<(&str, &[u8])> = file
                .iter()
                .map(|css| ("apps/c/print.css", css.as_bytes()))
                .collect();
            // There, but in the data folder, which a version does not pin.
            files.push(("apps/c/data/logo.png", b"\x89PNG\r\n\x1a\n"));
            let (f, out) = publish_app(&m, APP_PAGE, &files).await;
            let text = text_of(out);
            assert!(text.starts_with(want), "{name} gave {text}");
            assert!(f.store.page_versions_for_run(&f.run).unwrap().is_empty());
        }
    }

    /// Stores the version `hash` again with `files` put in or replaced, past the publish check.
    fn repin(f: &Fixture, hash: &str, files: &[(String, Vec<u8>)]) -> String {
        let chunks = ChunkStore::new(f.layout.clone());
        let mut manifest = load_manifest(&f.layout, &f.space, hash).unwrap();
        for (path, bytes) in files {
            manifest.files.retain(|m| m.path != *path);
            manifest.files.push(ManifestFile {
                path: path.clone(),
                size_bytes: bytes.len() as u64,
                mode_permissions: 0o100644,
                chunks: chunk_bytes(bytes)
                    .into_iter()
                    .map(|c| chunks.put_chunk(&c).unwrap())
                    .collect(),
            });
        }
        write_page_manifest(&f.layout, &f.space, &manifest).unwrap()
    }

    #[tokio::test]
    async fn a_print_style_never_stops_a_page_from_opening() {
        let mut m = app_manifest();
        m["printCss"] = json!("print.css");
        let (f, out) = publish_app(&m, APP_PAGE, &[("apps/c/print.css", PRINT.as_bytes())]).await;
        let good = hash_of(&f, &out.unwrap());
        let defaults_only = |hash: &str| {
            let drawn = draw(&f, hash, &AppData::Head).unwrap();
            assert_eq!(css_of(&drawn).matches("@media print").count(), 1);
            drawn
        };

        // The file itself is wrong.
        defaults_only(&repin(&f, &good, &[("print.css".into(), b"p {".to_vec())]));

        // The file is fine and so is the page, but together they name 50 images; the cap is 40.
        let mut files: Vec<(String, Vec<u8>)> = (0..50u8)
            .map(|n| {
                let png = [b"\x89PNG\r\n\x1a\n".as_slice(), &[n]].concat();
                (format!("i{n}.png"), png)
            })
            .collect();
        let images: Vec<String> = (0..25)
            .map(|n| format!(r#"Image("i{n}.png", "x")"#))
            .collect();
        let css: String = (25..50)
            .map(|n| format!(".a{n} {{ background: url(i{n}.png) }}\n"))
            .collect();
        files.push((
            "page.blocks".into(),
            format!(r#"root = Page("Counter", [{}])"#, images.join(", ")).into_bytes(),
        ));
        files.push(("print.css".into(), css.into_bytes()));
        let hash = repin(&f, &good, &files);
        assert_eq!(defaults_only(&hash).assets.len(), 25);
    }

    #[test]
    fn a_wrong_print_css_field_of_an_old_version_does_not_break_the_manifest() {
        // The field had no meaning before: a version pinned then may hold anything there.
        let mut m = app_manifest();
        m["printCss"] = json!(["old"]);
        let parsed = crate::app_manifest::validate(&m).unwrap();
        assert!(parsed.print_css.is_err());
    }

    #[test]
    fn a_live_session_picks_the_call_state_else_the_head() {
        let state = json!({ "count": 3 });
        assert_eq!(
            AppData::pick(true, Some(state.clone()), None),
            AppData::Call(state.clone())
        );
        assert_eq!(AppData::pick(false, Some(state), None), AppData::Head);
        assert_eq!(AppData::pick(true, None, None), AppData::Head);
    }

    // ---- why a page cannot open (AR-R4, AR-R6) ----

    fn stored_version(files: &[(&str, &[u8])]) -> (tempfile::TempDir, Drive9Layout, String) {
        let dir = tempfile::tempdir().unwrap();
        let layout = Drive9Config::new(dir.path()).layout();
        let files: Vec<(String, Vec<u8>)> = files
            .iter()
            .map(|(p, b)| (p.to_string(), b.to_vec()))
            .collect();
        let stored = store_files(&layout, "sp_r", &files, 0).unwrap();
        (dir, layout, stored.manifest_hash)
    }

    fn drop_chunk(layout: &Drive9Layout, space: &str, hash: &str, path: &str) {
        let manifest = load_manifest(layout, space, hash).unwrap();
        let file = manifest.files.iter().find(|f| f.path == path).unwrap();
        std::fs::remove_file(layout.chunk_path(&file.chunks[0])).unwrap();
    }

    const LINK_PAGE: &[u8] = br#"root = Page("P", [Link("Open", data.url)])"#;
    const BAD_URL: &[u8] = br#"{"url":"javascript:alert(1)"}"#;
    const IMAGE_PAGE: &[u8] = br#"root = Page("P", [Image("logo.png", "Logo")])"#;

    #[test]
    fn each_page_fault_gives_a_reason_app_and_card() {
        let manifest = app_manifest().to_string();
        let mut open = app_manifest();
        open["schema"] = json!({ "type": "object", "properties": { "url": { "type": "string" } } });
        let open = open.to_string();
        let app = |json: &[u8], page: &[u8], data: AppData| {
            let (_dir, layout, hash) =
                stored_version(&[("page.json", json), ("page.blocks", page)]);
            read_app_rendered(
                &layout,
                "sp_r",
                &hash,
                "apps/c/page.json",
                &data,
                None,
                &vam_spec::blocks::Theme::default(),
            )
        };
        let url: Value = serde_json::from_slice(BAD_URL).unwrap();
        let cases = [
            (app(b"nope", b"x", AppData::Head), "page.json: "),
            (app(b"{}", b"x", AppData::Head), "manifest_invalid: "),
            (app(manifest.as_bytes(), b"\xff", AppData::Head), "utf-8"),
            (
                app(
                    manifest.as_bytes(),
                    br#"root = Page("P", [Text(data.nope)])"#,
                    AppData::Head,
                ),
                "data has no field 'nope'",
            ),
            (
                app(open.as_bytes(), LINK_PAGE, AppData::Call(url)),
                "bad_url",
            ),
        ];
        for (got, want) in cases {
            match got {
                Err(DrawError::Page(reason)) => assert!(reason.contains(want), "{reason}"),
                other => panic!("{want}: {other:?}"),
            }
        }

        let card = |files: &[(&str, &[u8])]| {
            let (_dir, layout, hash) = stored_version(files);
            read_version(&layout, "sp_r", &hash)
        };
        let ok: &[u8] = br#"root = Page("P", [Text("Hi")])"#;
        let cases = [
            (card(&[("blocks/page.blocks", b"\xff")]), "utf-8"),
            (
                card(&[("blocks/page.blocks", br#"root = Nope("x")"#)]),
                "page.blocks:",
            ),
            (
                card(&[("blocks/page.blocks", ok), ("blocks/page.json", b"nope")]),
                "page.json: ",
            ),
            (
                card(&[
                    ("blocks/page.blocks", ok),
                    ("blocks/snapshot.json", b"nope"),
                ]),
                "snapshot.json: ",
            ),
            (
                card(&[
                    ("blocks/page.blocks", LINK_PAGE),
                    ("blocks/snapshot.json", BAD_URL),
                ]),
                "bad_url",
            ),
        ];
        for (got, want) in cases {
            match got {
                Err(DrawError::Page(reason)) => assert!(reason.contains(want), "{reason}"),
                other => panic!("{want}: {other:?}"),
            }
        }
    }

    fn is_storage(got: Result<StoredVersion, DrawError>) {
        assert!(matches!(got, Err(DrawError::Storage(_))), "{got:?}");
    }

    #[tokio::test]
    async fn a_missing_manifest_chunk_image_or_head_snapshot_chunk_gives_no_reason_and_no_path() {
        let theme = vam_spec::blocks::Theme::default();
        // A version manifest that is not there.
        let (_dir, layout, _) = stored_version(&[("blocks/page.blocks", IMAGE_PAGE)]);
        is_storage(read_version(&layout, "sp_r", &"0".repeat(64)));

        // A card: a stored file's chunk, a stored image's chunk, and an image that is not listed.
        let card: &[(&str, &[u8])] =
            &[("blocks/page.blocks", IMAGE_PAGE), ("assets/logo.png", PNG)];
        let (_dir, layout, hash) = stored_version(card);
        read_version(&layout, "sp_r", &hash).unwrap();
        drop_chunk(&layout, "sp_r", &hash, "assets/logo.png");
        is_storage(read_version(&layout, "sp_r", &hash));
        drop_chunk(&layout, "sp_r", &hash, "blocks/page.blocks");
        is_storage(read_version(&layout, "sp_r", &hash));
        let (_dir, layout, hash) = stored_version(&card[..1]);
        is_storage(read_version(&layout, "sp_r", &hash));

        // The same for an app.
        let manifest = app_manifest().to_string();
        let app: &[(&str, &[u8])] = &[
            ("page.json", manifest.as_bytes()),
            ("page.blocks", IMAGE_PAGE),
            ("logo.png", PNG),
        ];
        let draw_app = |layout: &Drive9Layout, hash: &str| {
            read_app_rendered(
                layout,
                "sp_r",
                hash,
                "apps/c/page.json",
                &AppData::Call(json!({})),
                None,
                &theme,
            )
        };
        let (_dir, layout, hash) = stored_version(app);
        draw_app(&layout, &hash).unwrap();
        drop_chunk(&layout, "sp_r", &hash, "logo.png");
        is_storage(draw_app(&layout, &hash));
        drop_chunk(&layout, "sp_r", &hash, "page.blocks");
        is_storage(draw_app(&layout, &hash));
        for files in [&app[..2], &app[..1], &app[1..]] {
            let (_dir, layout, hash) = stored_version(files);
            is_storage(draw_app(&layout, &hash));
        }

        // The workspace HEAD: a snapshot chunk, the manifest, and HEAD itself.
        let snapshot: &[u8] = br#"{"count":2,"headline":"Count is 2"}"#;
        let files: &[(&str, &[u8])] = &[("apps/c/data/snapshot.json", snapshot)];
        let head_of = |f: &Fixture| {
            ManifestManager::new(f.layout.clone(), ChunkStore::new(f.layout.clone()))
                .read_head(&f.space)
                .unwrap()
                .unwrap()
        };
        let (f, hash) = published_app().await;
        write_head(&f, files);
        let head = ManifestManager::new(f.layout.clone(), ChunkStore::new(f.layout.clone()))
            .get_manifest(&f.space, &head_of(&f))
            .unwrap();
        std::fs::remove_file(f.layout.chunk_path(&head.files[0].chunks[0])).unwrap();
        is_storage(draw(&f, &hash, &AppData::Head));
        write_head(&f, files);
        std::fs::remove_file(f.layout.manifest_path(&f.space, &head_of(&f))).unwrap();
        is_storage(draw(&f, &hash, &AppData::Head));
        std::fs::remove_file(f.layout.head_path(&f.space)).unwrap();
        std::fs::create_dir(f.layout.head_path(&f.space)).unwrap();
        is_storage(draw(&f, &hash, &AppData::Head));
    }

    /// AR-R6: absent or not JSON is still the empty state, which may then fail the check.
    #[tokio::test]
    async fn an_absent_or_not_json_head_snapshot_is_still_empty_data() {
        let (f, hash) = published_app().await;
        let empty = draw(&f, &hash, &AppData::Head).unwrap().html;
        write_head(&f, &[("apps/c/data/snapshot.json", b"nope")]);
        assert_eq!(draw(&f, &hash, &AppData::Head).unwrap().html, empty);
    }

    #[test]
    fn a_file_that_could_not_be_read_wins_over_a_good_drawing() {
        let (_dir, layout, hash) = stored_version(&[("logo.png", PNG)]);
        drop_chunk(&layout, "sp_r", &hash, "logo.png");
        let manifest = load_manifest(&layout, "sp_r", &hash).unwrap();
        let chunks = ChunkStore::new(layout.clone());
        let files = Listed::new(&chunks, &manifest);
        assert_eq!(files.read_listed("logo.png", 1024), Err(ReadError::Missing));
        assert!(matches!(files.settle(Ok(())), Err(DrawError::Storage(_))));
    }

    // ---- the snapshot kept at a session end (DF-R23 to DF-R25) ----

    const GOOD: &[u8] = br#"{"count":1,"headline":"Count is 1"}"#;

    /// HEAD of the fixture's Space holding the app's `page.json` and `snapshot` (when given);
    /// returns the HEAD hash.
    fn head_with(f: &Fixture, snapshot: Option<&[u8]>) -> String {
        let manifest = app_manifest().to_string();
        let mut files: Vec<(&str, &[u8])> = vec![("apps/c/page.json", manifest.as_bytes())];
        if let Some(bytes) = snapshot {
            files.push(("apps/c/data/snapshot.json", bytes));
        }
        // The app has a data set, so its data is what the history holds.
        let page = f.store.apps_in_space(&f.space).unwrap().remove(0).page_id;
        let data = snapshot.map_or(("other", &b""[..]), |bytes| ("snapshot.json", bytes));
        add_version(&f.layout, &page, &data_files(&[data]));
        write_head(f, &files);
        ManifestManager::new(f.layout.clone(), ChunkStore::new(f.layout.clone()))
            .read_head(&f.space)
            .unwrap()
            .unwrap()
    }

    fn refresh(f: &Fixture, head: &str, now: i64) -> usize {
        refresh_app_snapshots(&f.store, &f.layout, &f.space, head, now).unwrap()
    }

    async fn page_of(f: &Fixture) -> crate::pages::PageRow {
        f.store
            .list_pages(
                "",
                &crate::pages::PageFilter {
                    space_id: Some(&f.space),
                    kind: Some("app"),
                    after: None,
                },
                1,
            )
            .unwrap()
            .remove(0)
    }

    #[tokio::test]
    async fn app_snapshot_refresh_a_good_object_sets_both_fields() {
        let (f, _) = published_app().await;
        assert_eq!(page_of(&f).await.snapshot_manifest, None);
        assert_eq!(refresh(&f, &head_with(&f, Some(GOOD)), 111), 1);
        let page = page_of(&f).await;
        assert_eq!(
            serde_json::from_str::<Value>(page.snapshot_manifest.as_deref().unwrap()).unwrap(),
            serde_json::from_slice::<Value>(GOOD).unwrap()
        );
        assert_eq!(page.snapshot_at, Some(111));
    }

    #[tokio::test]
    async fn app_snapshot_refresh_a_bad_later_snapshot_keeps_the_last_good_one() {
        let (f, _) = published_app().await;
        refresh(&f, &head_with(&f, Some(GOOD)), 111);
        let over = format!(
            r#"{{"headline":"{}"}}"#,
            "x".repeat(crate::app_manifest::MAX_SNAPSHOT_BYTES)
        );
        let bad: Vec<Option<&[u8]>> = vec![
            None,
            Some(b"this is not json"),
            Some(b"[1,2]"),
            Some(b"\"text\""),
            Some(over.as_bytes()),
        ];
        for (i, snapshot) in bad.into_iter().enumerate() {
            let head = head_with(&f, snapshot);
            assert_eq!(refresh(&f, &head, 222 + i as i64), 0, "case {i}");
            let page = page_of(&f).await;
            assert_eq!(page.snapshot_at, Some(111), "case {i}");
            assert!(
                page.snapshot_manifest
                    .as_deref()
                    .unwrap()
                    .contains("Count is 1"),
                "case {i}"
            );
        }
        // A good one after the bad ones replaces it.
        refresh(
            &f,
            &head_with(&f, Some(br#"{"count":2,"headline":"Count is 2"}"#)),
            333,
        );
        let page = page_of(&f).await;
        assert_eq!(page.snapshot_at, Some(333));
        assert!(page.snapshot_manifest.unwrap().contains("Count is 2"));
    }

    #[tokio::test]
    async fn app_snapshot_stored_is_drawn_with_no_live_session_in_place_of_head() {
        let (f, hash) = published_app().await;
        write_head(&f, &[("apps/c/data/snapshot.json", b"not json")]);
        let stored = r#"{"count":1,"headline":"Count is 1"}"#;
        let data = AppData::pick(false, None, Some(stored));
        assert_eq!(data, AppData::Stored(serde_json::from_str(stored).unwrap()));
        assert!(draw(&f, &hash, &data).unwrap().html.contains("Count is 1"));
        // Unset (or unreadable) falls back to HEAD; a live session's call state still wins.
        assert_eq!(AppData::pick(false, None, None), AppData::Head);
        assert_eq!(AppData::pick(false, None, Some("{")), AppData::Head);
        let call = json!({"count": 5});
        assert_eq!(
            AppData::pick(true, Some(call.clone()), Some(stored)),
            AppData::Call(call)
        );
    }

    // ---- a template copy (DF-R26) ----

    /// AH-R306.
    #[tokio::test]
    async fn a_template_copy_takes_the_templates_size() {
        let (f, _) = published_app().await;
        let mut template = page_of(&f).await;
        for (space, size) in [("sp_a", WidgetSize::new(4, 2)), ("sp_b", None)] {
            template.size = size;
            let version = f
                .store
                .get_page_version(&template.page_id, template.current_version)
                .unwrap()
                .unwrap();
            let request = CopyRequest {
                template: &template,
                manifest_hash: &version.manifest_hash,
                owner: "",
                space_id: space,
            };
            publish_copy(&f.store, &f.layout, &request).unwrap();
            let copy = f.store.page_at(space, &template.path).unwrap().unwrap();
            assert_eq!(copy.size, size);
        }
    }

    #[tokio::test]
    async fn template_copy_starts_with_no_data_file_and_null_snapshot_fields() {
        let (f, _) = published_app().await;
        // A pin that wrongly holds the data folder and the snapshot, as an older publish might.
        let manifest = app_manifest().to_string();
        let files: Vec<(String, Vec<u8>)> = vec![
            ("page.json".into(), manifest.into_bytes()),
            ("page.blocks".into(), APP_PAGE.as_bytes().to_vec()),
            ("handler.py".into(), b"print('{}')".to_vec()),
            ("data/rows.txt".into(), b"1".to_vec()),
            ("data/snapshot.json".into(), GOOD.to_vec()),
        ];
        let stored = store_files(&f.layout, &f.space, &files, 0).unwrap();
        let mut template = page_of(&f).await;
        template.snapshot_manifest = Some("{\"count\":1}".into());
        let copy = publish_copy(
            &f.store,
            &f.layout,
            &CopyRequest {
                template: &template,
                manifest_hash: &stored.manifest_hash,
                owner: "",
                space_id: "sp_copy",
            },
        )
        .unwrap();
        let manager = ManifestManager::new(f.layout.clone(), ChunkStore::new(f.layout.clone()));
        let head = manager.read_head("sp_copy").unwrap().unwrap();
        let paths: Vec<String> = manager
            .get_manifest("sp_copy", &head)
            .unwrap()
            .files
            .into_iter()
            .map(|x| x.path)
            .collect();
        assert!(
            paths.contains(&"workspace/apps/c/page.json".to_string()),
            "{paths:?}"
        );
        assert!(
            !paths.iter().any(|p| p.contains("/data/")),
            "no data folder file is copied: {paths:?}"
        );
        let row = f.store.get_page_any_owner(&copy.page_id).unwrap().unwrap();
        assert_eq!(row.snapshot_manifest, None);
        assert_eq!(row.snapshot_at, None);
    }

    #[tokio::test]
    async fn a_template_copy_keeps_the_print_style() {
        let mut m = app_manifest();
        m["printCss"] = json!("print.css");
        let (f, out) = publish_app(&m, APP_PAGE, &[("apps/c/print.css", PRINT.as_bytes())]).await;
        let hash = hash_of(&f, &out.unwrap());
        let copy = publish_copy(
            &f.store,
            &f.layout,
            &CopyRequest {
                template: &page_of(&f).await,
                manifest_hash: &hash,
                owner: "",
                space_id: "sp_copy",
            },
        )
        .unwrap();
        let row = f.store.get_page_version(&copy.page_id, 1).unwrap().unwrap();
        let file = read_app_file(&f.layout, "sp_copy", &row.manifest_hash, "print.css").unwrap();
        assert_eq!(file.as_deref(), Some(PRINT.as_bytes()));
    }

    #[tokio::test]
    async fn an_app_page_with_no_data_draws_its_empty_state() {
        let (f, hash) = published_app().await;
        // No HEAD at all, then a HEAD without the snapshot file, then a snapshot that is not JSON.
        let page = draw(&f, &hash, &AppData::Head).unwrap();
        assert!(page.html.contains("Counter"), "{}", page.html);
        write_head(&f, &[("apps/c/handler.py", b"x")]);
        assert!(draw(&f, &hash, &AppData::Head).is_ok());
        write_head(&f, &[("apps/c/data/snapshot.json", b"not json")]);
        assert!(draw(&f, &hash, &AppData::Head).is_ok());
    }

    #[tokio::test]
    async fn an_app_render_that_cannot_complete_is_an_error_not_a_page() {
        let (f, hash) = published_app().await;
        assert!(draw(&f, &hash, &AppData::Head).is_ok());
        delete_manifest(&f.store, &f.layout, &f.space, &hash);
        // A version whose files are gone is an error, which the page GET answers as it does for a card.
        assert!(draw(&f, &hash, &AppData::Head).is_err());
    }

    /// The files of a good app, written into a microVM's image copy (the app's own folder is
    /// `apps/c/`; the snapshot, `data/` and files outside the folder stay out of the version).
    fn image_app_files<'a>(
        manifest: &'a str,
        extra: &[(&'a str, &'a [u8])],
    ) -> Vec<(&'a str, &'a [u8])> {
        let mut files: Vec<(&str, &[u8])> = vec![
            ("apps/c/page.json", manifest.as_bytes()),
            ("apps/c/page.blocks", APP_PAGE.as_bytes()),
            ("apps/c/handler.py", b"print('{}')"),
            (
                "apps/c/data/snapshot.json",
                br#"{"count":1,"headline":"x"}"#,
            ),
            ("apps/c/data/rows.json", b"[]"),
            ("apps/c/lib/util.py", b"x = 1"),
            ("other/file.txt", b"not in the app"),
            ("secret/keys.txt", b"never read"),
        ];
        files.extend_from_slice(extra);
        files
    }

    #[tokio::test]
    async fn an_app_on_an_image_pins_the_same_files_as_on_a_manifest() {
        let manifest = app_manifest().to_string();
        let mut f = fixture();
        if !f.commit_image(&image_app_files(&manifest, &[])) {
            return;
        }
        // The check reads page.json, the page and the snapshot, and pins the folder's files.
        let image = f.layout.session_turn_image_path(SESSION, f.round);
        let mut job = app_job("apps/c/page.json");
        job.app = true;
        let got = read_from_image(image, "apps/c/page.json", job)
            .await
            .unwrap();
        let mut read: Vec<&str> = got.files.keys().map(String::as_str).collect();
        read.sort();
        // Nothing outside the app folder, and not the data folder, is read.
        assert_eq!(
            read,
            vec![
                "apps/c/data/snapshot.json",
                "apps/c/handler.py",
                "apps/c/lib/util.py",
                "apps/c/page.blocks",
                "apps/c/page.json",
            ]
        );

        let out = f
            .publish("c1", app_args())
            .await
            .expect("an app published from the image copy");
        let out: Value = serde_json::from_str(&out).unwrap();
        assert_eq!(out["kind"], "app");
        let v = f
            .store
            .get_page_version(out["pageId"].as_str().unwrap(), 1)
            .unwrap()
            .unwrap();
        assert!(v.source_manifest.unwrap().starts_with("image:"));
        let files = read_app_files(&f.layout, "sp_one", &v.manifest_hash).unwrap();
        let names: Vec<&str> = files.iter().map(|(p, _)| p.as_str()).collect();
        assert_eq!(
            names,
            ["handler.py", "lib/util.py", "page.blocks", "page.json"]
        );
        // Lane 2's caps count every pinned file.
        assert_eq!(v.asset_count, 4);
    }

    /// An app written in one run and published in the next: the first run's session is over, so
    /// its image copies are gone and its work is in HEAD.
    #[tokio::test]
    async fn an_app_published_from_an_image_copy_is_listed() {
        let manifest = app_manifest().to_string();
        let mut f = fixture();
        let files = image_app_files(&manifest, &[]);
        assert!(f.commit_image(&files), "mke2fs is needed");
        std::fs::remove_dir_all(f.layout.session_dir(SESSION)).unwrap();
        write_head(&f, &files);
        let next = format!("{}-next", f.run);
        f.store
            .persist_run_spec(
                &next,
                r#"{"inputs":{"prompt":"publish it"}}"#,
                Some(SESSION),
                "urn:vam:agent:test",
                None,
                "User::\"tester\"",
            )
            .unwrap();
        // The run that made the copy misses it: something is wrong, and HEAD may be older.
        let err = f.publish("c0", app_args()).await.unwrap_err();
        assert!(err.text().starts_with("page_not_saved"), "{err:?}");

        f.run = next;
        let out = f.publish("c1", app_args()).await.expect("published");
        let out: Value = serde_json::from_str(&out).unwrap();
        let listed = f.store.app_pages_in_space(&f.space).unwrap();
        assert_eq!(listed.len(), 1);
        assert_eq!(out["pageId"], listed[0].0.as_str());
    }

    #[tokio::test]
    async fn an_app_on_an_image_that_breaks_the_rules_stores_nothing() {
        let mut bad = app_manifest();
        bad["v"] = json!(2);
        let bad = bad.to_string();
        let mut f = fixture();
        if !f.commit_image(&image_app_files(&bad, &[])) {
            return;
        }
        let text = f.publish("c1", app_args()).await.unwrap_err();
        assert!(text.text().starts_with("manifest_invalid: /v"), "{text:?}");
        // A page.json the image does not hold is not saved.
        let good = app_manifest().to_string();
        assert!(f.commit_image(&[("other/x.txt", good.as_bytes())]));
        let err = f.publish("c2", app_args()).await.unwrap_err();
        assert!(err.text().starts_with("page_not_saved"), "{err:?}");
        assert!(f.store.page_versions_for_run(&f.run).unwrap().is_empty());
    }

    #[tokio::test]
    async fn an_app_over_the_file_cap_is_too_large() {
        let manifest = app_manifest().to_string();
        let mut f = fixture();
        // 43 pinned files are over lane 2's cap of 40.
        let names: Vec<String> = (0..39).map(|i| format!("apps/c/lib/f{i}.py")).collect();
        let extra: Vec<(&str, &[u8])> = names.iter().map(|n| (n.as_str(), &b"x"[..])).collect();
        let mut files = image_app_files(&manifest, &extra);
        files.retain(|(p, _)| !p.starts_with("other") && !p.starts_with("secret"));
        f.commit(&files);
        let err = f.publish("c1", app_args()).await.unwrap_err();
        assert!(err.text().starts_with("too_large"), "{err:?}");
        assert!(f.store.page_versions_for_run(&f.run).unwrap().is_empty());
    }

    #[tokio::test]
    async fn a_page_on_an_image_that_cannot_be_published_is_not_saved_and_stores_nothing() {
        let mut f = fixture();
        // No copy on disk for the commit: the token names a file that is not there.
        f.commit_image(&[("other.txt", b"x")]);
        let image = f.layout.session_turn_image_path(SESSION, f.round);
        let hide = image.with_extension("gone");
        std::fs::rename(&image, &hide).unwrap();
        let err = f.publish("c0", ok_args()).await.unwrap_err();
        assert!(err.text().starts_with("page_not_saved"), "{err:?}");
        std::fs::rename(&hide, &image).unwrap();
        // The copy is there but not an image.
        std::fs::write(&image, b"not an ext4 image at all").unwrap();
        let err = f.publish("c1", ok_args()).await.unwrap_err();
        assert!(err.text().starts_with("page_not_saved"), "{err:?}");

        let mut f = fixture();
        if !f.commit_image(&[
            ("dir/a.html", REPORT),
            ("missing.html", b"<img alt=\"a\" src=\"nope.png\">"),
            ("fake.html", b"<img alt=\"a\" src=\"fake.png\">"),
            ("fake.png", b"this is text"),
        ]) {
            return;
        }
        let with = |path: &str| {
            let mut a = ok_args();
            a[0] = ("path", s(path));
            a
        };
        let e = f.publish("c2", with("absent.html")).await.unwrap_err();
        assert!(e.text().starts_with("page_not_saved"), "{e:?}");
        let e = f.publish("c3", with("dir")).await.unwrap_err();
        assert!(e.text().starts_with("page_not_found_in_workspace"), "{e:?}");
        let e = f.publish("c4", with("missing.html")).await.unwrap_err();
        assert_eq!(e.text(), "asset_missing: nope.png");
        let e = f.publish("c5", with("fake.html")).await.unwrap_err();
        assert_eq!(e.text(), "asset_type: fake.png");
        assert!(f
            .store
            .list_pages("local", &Default::default(), 10)
            .unwrap()
            .is_empty());
        assert!(f.cards().is_empty());
    }

    // ---- limits (PG-R6, PG-R12, PG-R14, PG-R18) ----------------------------------------------

    #[test]
    fn rate_ten_publishes_a_minute_per_run() {
        let rate = PublishRate::default();
        let t0 = Instant::now();
        for n in 0..10 {
            assert!(rate.allow("run-a", t0 + Duration::from_secs(n)), "call {n}");
        }
        // The 11th inside the minute is refused, and the refusal is not counted.
        assert!(!rate.allow("run-a", t0 + Duration::from_secs(30)));
        // Another run has its own count.
        assert!(rate.allow("run-b", t0 + Duration::from_secs(30)));
        // A minute after the first call, one slot is free again (not before).
        assert!(!rate.allow("run-a", t0 + Duration::from_secs(59)));
        assert!(rate.allow("run-a", t0 + Duration::from_secs(60)));
        assert!(!rate.allow("run-a", t0 + Duration::from_secs(60)));
    }

    #[tokio::test]
    async fn rate_the_eleventh_publish_in_a_minute_answers_rate_limited_and_stores_nothing() {
        let mut f = fixture();
        f.commit(&[("report.html", REPORT), ("chart.png", PNG)]);
        for n in 0..10 {
            f.publish(&format!("c{n}"), ok_args())
                .await
                .unwrap_or_else(|e| panic!("call {n}: {e:?}"));
        }
        let err = f.publish("c10", ok_args()).await.unwrap_err();
        assert!(err.text().starts_with("rate_limited"), "{err:?}");
        let page = f
            .store
            .list_pages("local", &Default::default(), 10)
            .unwrap()
            .remove(0);
        assert_eq!(page.current_version, 10);
        assert!(f
            .store
            .get_page_version(&page.page_id, 11)
            .unwrap()
            .is_none());
    }

    #[tokio::test]
    async fn caps_a_version_over_forty_assets_or_twenty_mib_is_too_large() {
        let mut f = fixture();
        let many: String = (0..41)
            .map(|n| format!("<img alt=\"a\" src=\"i{n}.png\">"))
            .collect();
        let big = {
            let mut b = PNG.to_vec();
            b.resize(4_900_000, 0);
            b
        };
        let heavy: String = (0..5)
            .map(|n| format!("<img alt=\"a\" src=\"b{n}.png\">"))
            .collect();
        let mut files: Vec<(String, Vec<u8>)> = vec![
            ("many.html".into(), many.into_bytes()),
            ("heavy.html".into(), heavy.into_bytes()),
        ];
        for n in 0..41 {
            files.push((format!("i{n}.png"), PNG.to_vec()));
        }
        for n in 0..5 {
            files.push((format!("b{n}.png"), big.clone()));
        }
        let refs: Vec<(&str, &[u8])> = files
            .iter()
            .map(|(p, b)| (p.as_str(), b.as_slice()))
            .collect();
        f.commit(&refs);
        let with = |path: &str| {
            let mut a = ok_args();
            a[0] = ("path", s(path));
            a
        };
        let e = f.publish("c1", with("many.html")).await.unwrap_err();
        assert!(e.text().starts_with("too_large"), "{e:?}");
        let e = f.publish("c2", with("heavy.html")).await.unwrap_err();
        assert!(e.text().starts_with("too_large"), "{e:?}");
        assert!(f
            .store
            .list_pages("local", &Default::default(), 10)
            .unwrap()
            .is_empty());
        // Exactly forty files fit.
        let forty: String = (0..40)
            .map(|n| format!("<img alt=\"a\" src=\"i{n}.png\">"))
            .collect();
        let mut files2: Vec<(String, Vec<u8>)> = vec![("forty.html".into(), forty.into_bytes())];
        for n in 0..40 {
            files2.push((format!("i{n}.png"), PNG.to_vec()));
        }
        let refs: Vec<(&str, &[u8])> = files2
            .iter()
            .map(|(p, b)| (p.as_str(), b.as_slice()))
            .collect();
        f.commit(&refs);
        let ok = f.publish("c3", with("forty.html")).await.unwrap();
        assert!(ok.contains("\"version\":1"), "{ok}");
    }

    #[tokio::test]
    async fn caps_a_space_holds_two_hundred_pages() {
        let mut f = fixture();
        f.commit(&[
            ("report.html", REPORT),
            ("chart.png", PNG),
            ("late.html", b"<h1>x</h1>"),
        ]);
        for n in 0..MAX_PAGES_PER_SPACE {
            f.store
                .publish_page_version(&NewVersion {
                    owner_user_id: "local",
                    space_id: "sp_one",
                    path: &format!("p{n}.html"),
                    kind: "document",
                    title: "T",
                    size: None,
                    refresh_note: None,
                    agent_urn: "",
                    agent_version: "",
                    thread_id: "",
                    manifest_hash: "h",
                    source_manifest: None,
                    run_id: "r",
                    call_id: "c",
                    bytes_total: 1,
                    asset_count: 0,
                    clean_report: "[]",
                    published_by: None,
                    made_from: None,
                })
                .unwrap();
        }
        // The 201st page is refused and nothing is stored for it.
        let e = f.publish("c1", ok_args()).await.unwrap_err();
        assert!(e.text().starts_with("too_large"), "{e:?}");
        assert_eq!(f.store.count_pages_in_space("sp_one").unwrap(), 200);
        let pages = std::fs::read_dir(f.layout.manifests_dir("sp_one"))
            .unwrap()
            .filter(|e| {
                e.as_ref()
                    .unwrap()
                    .file_name()
                    .to_string_lossy()
                    .starts_with("page-")
            })
            .count();
        assert_eq!(pages, 0);
        // A new version of a page already there is not a new page.
        let mut again = ok_args();
        again[0] = ("path", s("p7.html"));
        // (p7.html is not in the commit: refused as not saved, not as too_large.)
        let e = f.publish("c2", again).await.unwrap_err();
        assert!(e.text().starts_with("page_not_saved"), "{e:?}");
        // Another Space is not affected.
        assert_eq!(f.store.count_pages_in_space("sp_other").unwrap(), 0);
    }

    #[test]
    fn orphan_a_page_manifest_with_no_row_is_deleted_at_start() {
        let dir = tempfile::tempdir().unwrap();
        let layout = Drive9Config::new(dir.path()).layout();
        let store = SqliteWorkflowStore::in_memory().unwrap();
        let p = page("T", "<h1>T</h1>");
        let kept = store_page(
            &layout,
            "sp_a",
            &p,
            &[("chart.png".into(), b"png".to_vec())],
        )
        .unwrap();
        let orphan = store_page(
            &layout,
            "sp_a",
            &page("U", "<h1>U</h1>"),
            &[("chart.png".into(), b"png".to_vec())],
        )
        .unwrap();
        let other_space = store_page(
            &layout,
            "sp_b",
            &page("V", "<h1>V</h1>"),
            &[("chart.png".into(), b"png".to_vec())],
        )
        .unwrap();
        // One version row names `kept`; the other two manifests have no row.
        store
            .publish_page_version(&NewVersion {
                owner_user_id: "local",
                space_id: "sp_a",
                path: "r.html",
                kind: "document",
                title: "T",
                size: None,
                refresh_note: None,
                agent_urn: "",
                agent_version: "",
                thread_id: "",
                manifest_hash: &kept.manifest_hash,
                source_manifest: None,
                run_id: "r",
                call_id: "c",
                bytes_total: 1,
                asset_count: 1,
                clean_report: "[]",
                published_by: None,
                made_from: None,
            })
            .unwrap();
        // Files that are not page manifests are left alone.
        let turn = layout.manifest_path("sp_a", "abcdef");
        std::fs::write(&turn, b"{}").unwrap();
        let tmp = layout.manifests_dir("sp_a").join(".tmp-page-xyz");
        std::fs::write(&tmp, b"{}").unwrap();

        assert_eq!(sweep_orphan_manifests(&store, &layout), 2);
        assert!(read_version(&layout, "sp_a", &kept.manifest_hash).is_ok());
        assert!(read_version(&layout, "sp_a", &orphan.manifest_hash).is_err());
        assert!(read_version(&layout, "sp_b", &other_space.manifest_hash).is_err());
        assert!(turn.exists() && tmp.exists());
        // A second pass finds nothing more.
        assert_eq!(sweep_orphan_manifests(&store, &layout), 0);
    }

    #[tokio::test]
    async fn prune_past_twenty_versions_drops_the_oldest_row_and_its_manifest_file() {
        let mut f = fixture();
        let body = |n: usize| {
            format!("<!doctype html><html><head><title>R</title></head><body><h1>v{n}</h1></body></html>")
        };
        let mut hashes = Vec::new();
        for n in 1..=22 {
            f.commit(&[("report.html", body(n).as_bytes())]);
            publish_rate().forget(&f.run);
            let out: Value =
                serde_json::from_str(&f.publish(&format!("c{n}"), ok_args()).await.unwrap())
                    .unwrap();
            assert_eq!(out["version"], n);
            let page_id = out["pageId"].as_str().unwrap().to_string();
            hashes.push(
                f.store
                    .get_page_version(&page_id, n as i64)
                    .unwrap()
                    .unwrap()
                    .manifest_hash,
            );
        }
        let page = f
            .store
            .list_pages("local", &Default::default(), 10)
            .unwrap()
            .remove(0);
        let kept: Vec<i64> = f
            .store
            .list_page_versions(&page.page_id)
            .unwrap()
            .iter()
            .map(|v| v.version)
            .collect();
        assert_eq!(kept.len(), 20);
        assert_eq!((kept[0], kept[19]), (22, 3));
        // Versions 1 and 2 lost their rows and their manifest files; 3 and the newest kept both.
        for (n, hash) in hashes.iter().enumerate() {
            let there = read_version(&f.layout, "sp_one", hash).is_ok();
            assert_eq!(there, n >= 2, "version {}", n + 1);
        }
    }

    #[tokio::test]
    async fn owner_on_an_app_space_is_the_app_owner() {
        let mut f = fixture_unbound();
        let run_owner = f.store.run_owner_user_id(&f.run).unwrap();
        let app = f
            .store
            .create_shared_app_once(&run_owner, "k1", "App", "urn:vam:agent:test", "1.0.0")
            .unwrap();
        let (space, _) = f
            .store
            .get_or_create_app_space(&run_owner, &app.app_id, "ref-1", "s", true)
            .unwrap();
        f.bind_space(&space.space_id);
        f.commit(&[("report.html", REPORT), ("chart.png", PNG)]);
        let out: Value = serde_json::from_str(&f.publish("c1", ok_args()).await.unwrap()).unwrap();
        let page = f
            .store
            .get_page(&app.owner_user_id, out["pageId"].as_str().unwrap())
            .unwrap()
            .expect("the App owner reads the page");
        assert_eq!(page.owner_user_id, app.owner_user_id);
        assert_eq!(page.space_id, space.space_id);
    }

    // ---- Blocks cards (PG-R8, PG-R44, PG-R45, PG-R46) ----------------------------------------

    const CARD: &[u8] = b"root = Page(\"Sales\", [Text(data.headline)])\n";
    const SNAP: &[u8] = br#"{"headline":"Sales total 7407"}"#;

    fn card_args(path: &'static str) -> Vec<(&'static str, Kind)> {
        vec![
            ("path", s(path)),
            ("kind", s("card")),
            ("title", s("Sales")),
            ("size", s("m")),
        ]
    }

    fn page_id(out: &str) -> String {
        serde_json::from_str::<Value>(out).unwrap()["pageId"]
            .as_str()
            .unwrap()
            .to_string()
    }

    #[tokio::test]
    async fn blocks_a_card_stores_its_sources_and_no_html_and_the_get_renders_it() {
        let mut f = fixture();
        f.commit(&[
            ("cards/sales/page.blocks", CARD),
            ("cards/sales/snapshot.json", SNAP),
        ]);
        let out = f
            .publish("c1", card_args("cards/sales/page.blocks"))
            .await
            .unwrap();
        let v = f
            .store
            .get_page_version(&page_id(&out), 1)
            .unwrap()
            .unwrap();
        // Sources only: no index.html, no clean.json (PG-R45).
        let m = load_manifest(&f.layout, "sp_one", &v.manifest_hash).unwrap();
        let names: Vec<&str> = m.files.iter().map(|f| f.path.as_str()).collect();
        assert_eq!(names, vec!["blocks/page.blocks", "blocks/snapshot.json"]);
        // The catalog digest is kept in the clean report beside the warnings.
        let report: Value = serde_json::from_str(&v.clean_report).unwrap();
        assert_eq!(
            report["catalogDigest"].as_str().unwrap(),
            vam_spec::blocks::catalog_digest()
        );
        assert!(report["warnings"].is_array());
        // The GET draws it from the stored snapshot (PG-R46).
        let got = read_version(&f.layout, "sp_one", &v.manifest_hash).unwrap();
        assert!(got.html.contains("Sales total 7407"), "{}", got.html);
        assert_eq!(got.clean["format"], 1);
        assert_eq!(got.clean["title"], "Sales");
        // The card event names the page, kind and size (PG-R21).
        let cards = f.cards();
        assert_eq!(cards.len(), 1);
        assert_eq!(cards[0]["kind"], "card");
        assert_eq!(cards[0]["size"], "m");
    }

    /// AH-R306 to AH-R308, AH-R310.
    #[tokio::test]
    async fn a_card_keeps_its_size_and_hears_when_it_does_not_fit() {
        let mut f = fixture();
        let two: &[u8] = b"root = Page(\"T\", [Stat(\"A\", 1), Stat(\"B\", 2)])\n";
        let html: &[u8] = b"<!doctype html><html lang=\"en\"><head><title>T</title></head><body><p>x</p></body></html>";
        f.commit(&[("c/page.blocks", two), ("c/index.html", html)]);
        let args = |size: Option<&'static str>| {
            let mut args = card_args("c/page.blocks");
            args.pop();
            args.extend(size.map(|size| ("size", s(size))));
            args
        };
        let read = |out: Result<String, PublishError>| -> Value {
            serde_json::from_str(&out.unwrap()).unwrap()
        };
        let warning = json!(["2 main numbers do not fit 1x1. Use 2x1, or show one number."]);

        // None to keep: a card is 1 by 1.
        let answer = read(f.publish("c1", args(None)).await);
        assert_eq!(
            (&answer["size"], &answer["warnings"]),
            (&json!("1x1"), &warning)
        );
        let v = f
            .store
            .get_page_version(answer["pageId"].as_str().unwrap(), 1)
            .unwrap()
            .unwrap();
        let report: Value = serde_json::from_str(&v.clean_report).unwrap();
        assert_eq!(report["warnings"][0]["path"], "/size");
        assert_eq!(report["warnings"][0]["message"], warning[0]);
        assert_eq!(report["warnings"][1]["code"], "unchecked");

        let answer = read(f.publish("c2", args(Some("4x2"))).await);
        assert_eq!(answer["size"], "4x2");
        assert!(answer.get("warnings").is_none(), "{answer}");
        let answer = read(f.publish("c3", args(None)).await);
        assert_eq!(answer["size"], "4x2");
        assert_eq!(f.cards().last().unwrap()["size"], "l");

        // An old name is given back in the new form.
        let answer = read(f.publish("c4", args(Some("l"))).await);
        assert_eq!(answer["size"], "2x2");

        // A document has none.
        let document = vec![
            ("path", s("c/index.html")),
            ("kind", s("document")),
            ("title", s("T")),
        ];
        let answer = read(f.publish("c5", document).await);
        assert!(answer.get("size").is_none(), "{answer}");
    }

    #[tokio::test]
    async fn blocks_a_version_renders_from_its_own_snapshot() {
        let mut f = fixture();
        f.commit(&[
            ("cards/sales/page.blocks", CARD),
            ("cards/sales/snapshot.json", SNAP),
        ]);
        f.publish("c1", card_args("cards/sales/page.blocks"))
            .await
            .unwrap();
        f.commit(&[
            ("cards/sales/page.blocks", CARD),
            (
                "cards/sales/snapshot.json",
                br#"{"headline":"Sales total 9000"}"#,
            ),
        ]);
        let mut a = card_args("cards/sales/page.blocks");
        a.push(("show", Kind::BoolValue(false)));
        let out = f.publish("c2", a).await.unwrap();
        let id = page_id(&out);
        let one = f.store.get_page_version(&id, 1).unwrap().unwrap();
        let two = f.store.get_page_version(&id, 2).unwrap().unwrap();
        let h1 = read_version(&f.layout, "sp_one", &one.manifest_hash).unwrap();
        let h2 = read_version(&f.layout, "sp_one", &two.manifest_hash).unwrap();
        assert!(h1.html.contains("7407") && !h1.html.contains("9000"));
        assert!(h2.html.contains("9000"));
        assert_eq!(f.cards().len(), 1, "show false adds no second card");
    }

    #[tokio::test]
    async fn blocks_reads_only_the_listed_files() {
        let mut f = fixture();
        let page_json: &[u8] = br#"{"format":"blocks/1","snapshot":"data/s.json"}"#;
        let blocks: &[u8] =
            b"root = Page(\"T\", [Text(data.headline), Image(\"img/logo.png\", \"Logo\")])\n";
        f.commit(&[
            ("cards/a/page.blocks", blocks),
            ("cards/a/page.json", page_json),
            ("cards/a/data/s.json", SNAP),
            ("cards/a/snapshot.json", br#"{"headline":"not this one"}"#),
            ("cards/a/img/logo.png", PNG),
            ("cards/a/img/other.png", PNG),
            ("cards/a/notes.txt", b"never read"),
            ("secret.txt", b"never read"),
        ]);
        let commit = f
            .store
            .newest_complete_turn_commit_for_space("sp_one")
            .unwrap()
            .unwrap();
        let got = read_from_manifest(
            &f.layout,
            "sp_one",
            &commit.manifest_hash,
            TurnData::default(),
            "cards/a/page.blocks",
            blocks_job("cards/a/page.blocks"),
        )
        .await
        .unwrap();
        let mut names: Vec<&str> = got.files.keys().map(String::as_str).collect();
        names.sort();
        assert_eq!(
            names,
            vec![
                "cards/a/data/s.json",
                "cards/a/img/logo.png",
                "cards/a/page.blocks",
                "cards/a/page.json"
            ]
        );
        // Stored: the three sources and the one asset it names.
        let out = f
            .publish("c1", card_args("cards/a/page.blocks"))
            .await
            .unwrap();
        let v = f
            .store
            .get_page_version(&page_id(&out), 1)
            .unwrap()
            .unwrap();
        assert_eq!(v.asset_count, 1);
        let m = load_manifest(&f.layout, "sp_one", &v.manifest_hash).unwrap();
        let mut stored: Vec<&str> = m.files.iter().map(|f| f.path.as_str()).collect();
        stored.sort();
        assert_eq!(
            stored,
            vec![
                "assets/img/logo.png",
                "blocks/page.blocks",
                "blocks/page.json",
                "blocks/snapshot.json"
            ]
        );
        let got = read_version(&f.layout, "sp_one", &v.manifest_hash).unwrap();
        assert!(got.html.contains("Sales total 7407"));
        assert_eq!(got.assets[0].path, "img/logo.png");
        let (bytes, ct) = read_asset(&f.layout, "sp_one", &v.manifest_hash, "img/logo.png")
            .unwrap()
            .unwrap();
        assert_eq!((bytes.as_slice(), ct.as_str()), (PNG, "image/png"));
    }

    #[tokio::test]
    async fn blocks_a_refused_card_stores_nothing() {
        let mut f = fixture();
        f.commit(&[
            ("c/bad.blocks", b"root = Nope(\"x\")\n"),
            ("e/page.blocks", CARD),
            (
                "e/page.json",
                br#"{"format":"blocks/1","snapshot":"gone.json"}"#,
            ),
            (
                "d/missing.blocks",
                b"root = Page(\"T\", [Image(\"nope.png\", \"x\")])\n",
            ),
        ]);
        let e = f
            .publish("c1", card_args("c/bad.blocks"))
            .await
            .unwrap_err();
        assert!(e.text().starts_with("page_refused: "), "{e:?}");
        assert!(e.text().contains("unknown_component"), "{e:?}");
        // page.json names a snapshot that is not in the saved files.
        let e = f
            .publish("c2", card_args("e/page.blocks"))
            .await
            .unwrap_err();
        assert!(e.text().starts_with("page_refused: "), "{e:?}");
        assert!(e.text().contains("gone.json"), "{e:?}");
        let e = f
            .publish("c3", card_args("d/missing.blocks"))
            .await
            .unwrap_err();
        assert!(e.text().starts_with("page_refused: "), "{e:?}");
        assert!(f
            .store
            .list_pages("local", &Default::default(), 10)
            .unwrap()
            .is_empty());
        assert!(f.cards().is_empty());
        let pages = std::fs::read_dir(f.layout.manifests_dir("sp_one"))
            .unwrap()
            .filter(|e| {
                e.as_ref()
                    .unwrap()
                    .file_name()
                    .to_string_lossy()
                    .starts_with("page-")
            })
            .count();
        assert_eq!(pages, 0);
    }

    #[tokio::test]
    async fn blocks_a_card_with_no_snapshot_is_accepted_with_a_warning() {
        let mut f = fixture();
        f.commit(&[("c/page.blocks", b"root = Page(\"T\", [Text(\"hello\")])\n")]);
        let out = f.publish("c1", card_args("c/page.blocks")).await.unwrap();
        let v = f
            .store
            .get_page_version(&page_id(&out), 1)
            .unwrap()
            .unwrap();
        let report: Value = serde_json::from_str(&v.clean_report).unwrap();
        assert_eq!(report["warnings"][0]["code"], "unchecked");
        let got = read_version(&f.layout, "sp_one", &v.manifest_hash).unwrap();
        assert!(got.html.contains("hello"));
    }

    #[tokio::test]
    async fn blocks_reads_the_card_from_an_image_copy() {
        let mut f = fixture();
        let page_json: &[u8] = br#"{"format":"blocks/1","snapshot":"data/s.json"}"#;
        if !f.commit_image(&[
            ("cards/a/page.blocks", CARD),
            ("cards/a/page.json", page_json),
            ("cards/a/data/s.json", SNAP),
            ("cards/a/notes.txt", b"never read"),
        ]) {
            return;
        }
        let out = f
            .publish("c1", card_args("cards/a/page.blocks"))
            .await
            .expect("published from the image copy");
        let v = f
            .store
            .get_page_version(&page_id(&out), 1)
            .unwrap()
            .unwrap();
        let m = load_manifest(&f.layout, "sp_one", &v.manifest_hash).unwrap();
        let mut stored: Vec<&str> = m.files.iter().map(|f| f.path.as_str()).collect();
        stored.sort();
        assert_eq!(
            stored,
            vec![
                "blocks/page.blocks",
                "blocks/page.json",
                "blocks/snapshot.json"
            ]
        );
        let got = read_version(&f.layout, "sp_one", &v.manifest_hash).unwrap();
        assert!(got.html.contains("Sales total 7407"));
    }

    // ---- app data with a history of its own (DS-R204, DS-R243 to R248, DS-R253) ----

    use crate::app_data::CheckpointOutcome;
    use crate::data_sets::test_node::Node;
    use crate::data_sets::tests::{add_version, files as data_files, SPACE};
    use crate::data_sets::State;
    use crate::events::{TYPE_WORKSPACE_APP_DATA_MOVED, TYPE_WORKSPACE_APP_DATA_MOVE_FAILED};
    use crate::session_end::Disposition;

    /// A chat whose agent writes and publishes apps, on a node with real histories.
    struct Chat {
        node: Node,
        session: &'static str,
        run: String,
        round: u32,
    }

    impl Chat {
        fn new() -> Self {
            Self::on(Node::new(), SESSION)
        }

        fn on(node: Node, session: &'static str) -> Self {
            static NEXT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
            let n = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            let run = format!("urn:vam:run:local.vam.dev/acme/run-chat-{n}");
            node.start(session, Some(&run));
            Self {
                node,
                session,
                run,
                round: 0,
            }
        }

        fn write(&self, path: &str, bytes: &[u8]) {
            self.node.write(self.session, path, bytes);
        }

        fn write_app(&self, name: &str, data_folder: &str) {
            let mut manifest = app_manifest();
            manifest["dataFolder"] = json!(data_folder);
            manifest["snapshot"] = json!(format!("{data_folder}/snapshot.json"));
            let manifest = manifest.to_string();
            self.write(&format!("apps/{name}/page.json"), manifest.as_bytes());
            self.write(&format!("apps/{name}/page.blocks"), APP_PAGE.as_bytes());
            self.write(&format!("apps/{name}/handler.py"), b"print('{}')");
        }

        fn turn(&mut self) {
            self.round += 1;
            self.node.turn(self.session, &self.run, self.round);
        }

        /// Publishes the newest turn's app and answers its page id.
        async fn publish(&self, name: &str) -> Result<String, String> {
            let path = format!("apps/{name}/page.json");
            let list = args(&[
                ("path", s(&path)),
                ("kind", s("app")),
                ("title", s("Counter")),
            ]);
            let layout = self.node.wm.layout().clone();
            let call = format!("call-{}", self.round);
            let store = &self.node.store;
            let out = run(store, layout, self.session, &self.run, &call, &list, false).await;
            let out = out.map_err(|e| e.text().to_string())?;
            let out: Value = serde_json::from_str(&out).unwrap();
            Ok(out["pageId"].as_str().unwrap().to_string())
        }

        async fn turn_and_publish(&mut self, name: &str) -> String {
            self.turn();
            self.publish(name).await.unwrap()
        }

        async fn press(&self, page: &str) -> Option<CheckpointOutcome> {
            let run = Some(self.run.as_str());
            self.node.press(self.session, run, page, "press").await;
            self.node.outcome(self.session)
        }
    }

    fn page_row(node: &Node, page: &str) -> crate::pages::PageRow {
        let apps = node.store.apps_in_space(SPACE).unwrap();
        let owner = &apps
            .iter()
            .find(|a| a.page_id == page)
            .unwrap()
            .owner_user_id;
        node.store.get_page(owner, page).unwrap().unwrap()
    }

    fn one_file(name: &str, bytes: &[u8]) -> Vec<(String, Vec<u8>)> {
        vec![(name.to_string(), bytes.to_vec())]
    }

    #[tokio::test]
    async fn a_new_app_gets_version_1_from_its_own_sessions_commit() {
        let mut chat = Chat::new();
        chat.write_app("c", "data");
        chat.write("apps/c/data/rows", b"1");
        let page = chat.turn_and_publish("c").await;
        assert_eq!(chat.node.newest(&page), one_file("rows", b"1"));
        assert_eq!(chat.node.row(&page).unwrap().state, State::Safe);
        let moved = chat.node.events(&chat.run, TYPE_WORKSPACE_APP_DATA_MOVED);
        assert!(moved.is_empty(), "a new app has nothing to move");
        // The running session uses it at once (DS-R244): the next press is version 2.
        chat.write("apps/c/data/rows", b"2");
        let durable = CheckpointOutcome::Durable { version: 2 };
        assert_eq!(chat.press(&page).await, Some(durable));
        // A stop goes back to the turn and keeps the press.
        chat.node.end(SESSION, Disposition::Stopped);
        assert_eq!(chat.node.newest(&page), one_file("rows", b"2"));
        let head = chat.node.head();
        assert!(head.contains(&"apps/c/page.json".to_string()));
        assert!(!head.contains(&"apps/c/data/rows".to_string()), "{head:?}");
    }

    #[tokio::test]
    async fn another_sessions_older_commit_is_never_used() {
        // The first chat writes the app, takes a turn commit and ends with newer rows.
        let mut first = Chat::new();
        first.write_app("c", "data");
        first.write("apps/c/data/rows", b"old");
        first.turn();
        first.write("apps/c/data/rows", b"newer");
        first.node.end(SESSION, Disposition::Live);
        // The second one publishes it before its own first commit is complete.
        let second = Chat::on(first.node, "sess-second");
        let page = second.publish("c").await.unwrap();
        assert_eq!(second.node.newest(&page), one_file("rows", b"newer"));
    }

    #[tokio::test]
    async fn a_failed_data_set_never_fails_the_publish() {
        let mut chat = Chat::new();
        chat.write_app("c", "data");
        chat.write("apps/c/data/rows", b"1");
        chat.turn();
        // No history can be made: a file stands where the folder of histories should be.
        let dir = chat.node.wm.layout().data_sets_dir();
        std::fs::write(&dir, b"").unwrap();
        let page = chat.publish("c").await.unwrap();
        assert_eq!(chat.node.row(&page), None);
        let failed = chat
            .node
            .events(&chat.run, TYPE_WORKSPACE_APP_DATA_MOVE_FAILED);
        assert_eq!(failed.len(), 1);
        assert_eq!(failed[0]["pageId"], json!(page));
        // Its files stay in HEAD, and the next start moves them.
        chat.node.end(SESSION, Disposition::Live);
        let rows = "apps/c/data/rows".to_string();
        assert!(chat.node.head().contains(&rows));
        std::fs::remove_file(&dir).unwrap();
        chat.node.start("sess-next", None);
        assert_eq!(chat.node.newest(&page), one_file("rows", b"1"));
        assert!(!chat.node.head().contains(&rows));
    }

    #[tokio::test]
    async fn an_overlapping_data_folder_is_refused() {
        let mut chat = Chat::new();
        chat.write_app("a/b", "data");
        chat.write("apps/a/b/data/rows", b"1");
        chat.turn_and_publish("a/b").await;
        // The folder inside the other app's, the same one, and one around it.
        for (name, folder) in [("a/b/data/inner", "store"), ("a", "b/data"), ("a", "b")] {
            chat.write_app(name, folder);
            chat.write(&format!("apps/{name}/{folder}/rows"), b"2");
            chat.turn();
            let refused = chat.publish(name).await.unwrap_err();
            assert!(
                refused.starts_with("manifest_invalid: /dataFolder"),
                "{refused}"
            );
        }
        let sets = chat.node.store.data_sets_in_space(SPACE).unwrap();
        assert_eq!(sets.len(), 1);
        assert_eq!(chat.node.store.apps_in_space(SPACE).unwrap().len(), 1);
    }

    /// An app with one version of its data in `data`, and the agent has moved the folder.
    async fn renamed(new: &str) -> (Chat, String) {
        let mut chat = Chat::new();
        chat.write_app("c", "data");
        chat.write("apps/c/data/rows", b"1");
        let page = chat.turn_and_publish("c").await;
        let app = chat.node.tree(SESSION).join("apps/c");
        std::fs::rename(app.join("data"), app.join(new)).unwrap();
        chat.write_app("c", new);
        (chat, page)
    }

    #[tokio::test]
    async fn a_renamed_data_folder_keeps_the_history() {
        let (mut chat, page) = renamed("store").await;
        chat.write("apps/c/store/more", b"2");
        assert_eq!(chat.turn_and_publish("c").await, page);
        assert_eq!(chat.node.row(&page).unwrap().folder, "apps/c/store");
        assert_eq!(chat.node.held_set(SESSION, &page).folder, "apps/c/store");
        // The next save of the session is a further version of the same history.
        chat.node.end(SESSION, Disposition::Live);
        let want = [
            ("more".to_string(), b"2".to_vec()),
            ("rows".to_string(), b"1".to_vec()),
        ];
        assert_eq!(chat.node.newest(&page), want);
        assert_eq!(chat.node.versions(&page).len(), 2);
        let head = chat.node.head();
        assert!(
            head.iter()
                .all(|p| !p.contains("/store/") && !p.contains("/data/")),
            "{head:?}"
        );
        chat.node.start("sess-next", None);
        assert_eq!(
            chat.node.read("sess-next", "apps/c/store/rows").unwrap(),
            b"1"
        );
        assert_eq!(chat.node.read("sess-next", "apps/c/data/rows"), None);
    }

    #[tokio::test]
    async fn a_press_saved_before_a_rename_stays_the_newest() {
        let mut chat = Chat::new();
        chat.write_app("c", "data");
        chat.write("apps/c/data/rows", b"1");
        let page = chat.turn_and_publish("c").await;
        // The agent copies the folder, and a press changes the old one after that.
        chat.write_app("c", "store");
        chat.write("apps/c/store/rows", b"1");
        chat.turn();
        chat.write("apps/c/data/rows", b"pressed");
        let durable = CheckpointOutcome::Durable { version: 2 };
        assert_eq!(chat.press(&page).await, Some(durable));
        chat.publish("c").await.unwrap();
        assert_eq!(chat.node.newest(&page), one_file("rows", b"pressed"));
        assert_eq!(chat.node.row(&page).unwrap().folder, "apps/c/store");
        // A stop has nothing newer than the press, and the next start brings it to the new folder.
        chat.node.end(SESSION, Disposition::Stopped);
        assert_eq!(chat.node.newest(&page), one_file("rows", b"pressed"));
        chat.node.start("sess-next", None);
        let rows = chat.node.read("sess-next", "apps/c/store/rows");
        assert_eq!(rows.unwrap(), b"pressed");
    }

    #[tokio::test]
    async fn a_renamed_but_empty_data_folder_is_refused() {
        let (mut chat, page) = renamed("store").await;
        std::fs::remove_dir_all(chat.node.tree(SESSION).join("apps/c/store")).unwrap();
        chat.turn();
        let refused = chat.publish("c").await.unwrap_err();
        assert!(
            refused.starts_with("manifest_invalid: /dataFolder"),
            "{refused}"
        );
        assert_eq!(chat.node.row(&page).unwrap().folder, "apps/c/data");
        assert_eq!(chat.node.newest(&page), one_file("rows", b"1"));
    }

    #[tokio::test]
    async fn the_snapshot_is_checked_from_the_turns_data_copy() {
        let mut chat = Chat::new();
        chat.write_app("c", "data");
        chat.write("apps/c/data/snapshot.json", GOOD);
        chat.turn_and_publish("c").await;
        // The turn's own copy has a bad one, the live folder a good one again.
        chat.write("apps/c/data/snapshot.json", b"not json");
        chat.turn();
        chat.write("apps/c/data/snapshot.json", GOOD);
        let refused = chat.publish("c").await.unwrap_err();
        assert!(refused.contains("snapshot"), "{refused}");
        // And the other way round.
        chat.turn();
        chat.write("apps/c/data/snapshot.json", b"not json");
        chat.publish("c").await.unwrap();
    }

    #[tokio::test]
    async fn a_copy_has_its_own_empty_history() {
        let mut chat = Chat::new();
        chat.write_app("c", "data");
        chat.write("apps/c/data/rows", b"private");
        let page = chat.turn_and_publish("c").await;
        let layout = chat.node.wm.layout().clone();
        let version = chat.node.store.apps_in_space(SPACE).unwrap().remove(0);
        let template = page_row(&chat.node, &page);
        let copy = publish_copy(
            &chat.node.store,
            &layout,
            &CopyRequest {
                template: &template,
                manifest_hash: &version.manifest_hash,
                owner: "bob",
                space_id: "bob--ws",
            },
        )
        .unwrap();
        let own = chat.node.row(&copy.page_id).unwrap();
        assert_eq!(
            (own.space_id.as_str(), own.owner_user_id.as_str()),
            ("bob--ws", "bob")
        );
        assert_eq!(own.folder, "apps/c/data");
        assert_eq!(chat.node.newest(&copy.page_id), []);
        assert_eq!(chat.node.versions(&copy.page_id).len(), 1);
        assert_eq!(chat.node.newest(&page), one_file("rows", b"private"));
    }

    #[tokio::test]
    async fn the_picture_comes_from_the_newest_version() {
        let mut chat = Chat::new();
        chat.write_app("c", "data");
        chat.write("apps/c/data/snapshot.json", GOOD);
        let page = chat.turn_and_publish("c").await;
        let picture = || {
            let store = &chat.node.store;
            let row = page_row(&chat.node, &page);
            data_set_snapshot(store, chat.node.wm.layout(), &row).unwrap()
        };
        let count = |n: i64| {
            Ok(Some(
                json!({"count": n, "headline": format!("Count is {n}")}),
            ))
        };
        assert_eq!(picture(), count(1));
        // A version is there as soon as a press is saved, before any session ends.
        let two = br#"{"count":2,"headline":"Count is 2"}"#;
        chat.write("apps/c/data/snapshot.json", two);
        chat.press(&page).await;
        assert_eq!(picture(), count(2));
        // Going on with a bad one shows none, and the caller falls back to the last good one.
        let bad = data_files(&[("snapshot.json", b"[1]")]);
        add_version(chat.node.wm.layout(), &page, &bad);
        assert_eq!(picture(), Ok(None));
    }

    // ---- a look at older data (DS-R309 to R311) ----

    use crate::page_data::looking::{look, Look};

    fn looked(node: &Node, page: &str, number: u64) -> Look {
        let row = page_row(node, page);
        let version = node.store.get_page_version(page, row.current_version);
        let hash = version.unwrap().unwrap().manifest_hash;
        look(&node.store, node.wm.layout(), &row, &hash, number).unwrap()
    }

    fn drawn(node: &Node, page: &str, picture: &AppData) -> String {
        let row = page_row(node, page);
        let version = node.store.get_page_version(page, row.current_version);
        let hash = version.unwrap().unwrap().manifest_hash;
        let theme = vam_spec::blocks::Theme::default();
        let layout = node.wm.layout();
        read_app_rendered(
            layout,
            &row.space_id,
            &hash,
            &row.path,
            picture,
            None,
            &theme,
        )
        .unwrap()
        .html
    }

    /// The counter app, with these picture files as its versions.
    async fn counter(pictures: &[Option<&[u8]>]) -> (Chat, String) {
        let mut chat = Chat::new();
        chat.write_app("c", "data");
        let page = chat.turn_and_publish("c").await;
        for (n, picture) in pictures.iter().enumerate() {
            let n = n.to_string();
            let mut files = vec![("rows", n.as_bytes())];
            files.extend(picture.map(|bytes| ("snapshot.json", bytes)));
            add_version(chat.node.wm.layout(), &page, &data_files(&files));
        }
        (chat, page)
    }

    fn count_is(n: u32) -> Vec<u8> {
        json!({ "count": n, "headline": format!("Count is {n}") })
            .to_string()
            .into_bytes()
    }

    #[tokio::test]
    async fn a_look_draws_the_old_picture_and_stores_nothing() {
        let (one, two) = (count_is(1), count_is(2));
        let (chat, page) = counter(&[Some(&one), Some(&two)]).await;
        let node = &chat.node;
        let newest = node.versions(&page).into_iter().map(|v| v.0).max().unwrap();
        let state = || {
            let history = std::fs::read(node.history_path(&page)).unwrap();
            (
                page_row(node, &page),
                node.row(&page),
                node.versions(&page),
                history,
            )
        };
        let before = state();
        let old = looked(node, &page, newest - 1);
        assert_eq!(old.data["version"], json!(newest - 1));
        assert_eq!(old.data["hasPicture"], json!(true));
        assert!(drawn(node, &page, &old.picture).contains("Count is 1"));
        let now = looked(node, &page, newest);
        assert!(drawn(node, &page, &now.picture).contains("Count is 2"));
        assert_eq!(state(), before);
    }

    #[tokio::test]
    async fn a_look_never_shows_the_newest_answer() {
        let (one, two) = (count_is(1), count_is(2));
        let (chat, page) = counter(&[Some(&one), Some(&two)]).await;
        let node = &chat.node;
        // The chat's session is live, a press's answer and a picture are kept.
        let conn = node.store.connection.lock().unwrap();
        let answer = json!({ "httpStatus": 200, "body": { "status": "ok", "state":
            { "count": 9, "headline": "Count is 9" } } })
        .to_string();
        conn.execute(
            "INSERT INTO page_app_calls (call_id, page_id, version, space_id, user_id, action,
                kind, status, input_sha256, input_bytes, response_json, created_at)
             VALUES ('call_9', ?1, 1, ?2, 'u', 'add', 'app_call', 'ok', 'h', 2, ?3, ?4)",
            rusqlite::params![page, SPACE, answer, crate::catalog::unix_timestamp()],
        )
        .unwrap();
        let kept = String::from_utf8(count_is(8)).unwrap();
        let sql = "UPDATE pages SET snapshot_manifest = ?2 WHERE page_id = ?1";
        conn.execute(sql, [&page, &kept]).unwrap();
        drop(conn);
        assert_eq!(
            node.store.newest_call_state(&page, None).unwrap().unwrap()["count"],
            json!(9)
        );
        let newest = node.versions(&page).into_iter().map(|v| v.0).max().unwrap();
        for (number, count) in [(newest - 1, 1), (newest, 2)] {
            let html = drawn(node, &page, &looked(node, &page, number).picture);
            assert!(html.contains(&format!("Count is {count}")), "{html}");
            assert!(!html.contains("Count is 9") && !html.contains("Count is 8"));
        }
    }

    #[tokio::test]
    async fn a_version_without_a_picture_says_so() {
        let good = count_is(1);
        let long = format!(
            r#"{{"count":3,"headline":"{}"}}"#,
            "x".repeat(crate::app_manifest::MAX_SNAPSHOT_BYTES)
        );
        let pictures: [Option<&[u8]>; 6] = [
            Some(&good),
            None,
            Some(b"[1]"),
            Some(b"not json"),
            Some(long.as_bytes()),
            Some(&good),
        ];
        let (chat, page) = counter(&pictures).await;
        let node = &chat.node;
        let newest = node.versions(&page).into_iter().map(|v| v.0).max().unwrap();
        for number in newest - 4..newest {
            let look = looked(node, &page, number);
            assert_eq!(look.data["hasPicture"], json!(false), "version {number}");
            assert_eq!(look.picture, AppData::Nothing);
            assert!(!drawn(node, &page, &look.picture).contains("Count is"));
        }
        let look = looked(node, &page, newest);
        assert_eq!(look.data["hasPicture"], json!(true));
    }
}

#[cfg(test)]
mod offer_tests {
    use super::*;

    #[test]
    fn page_card_offers_follow_kind_and_schedule() {
        assert_eq!(page_card_offers("card", true), vec!["refresh_daily"]);
        assert!(page_card_offers("card", false).is_empty());
        for kind in ["document", "deck", "app"] {
            assert!(page_card_offers(kind, true).is_empty(), "{kind}");
        }
    }
}
