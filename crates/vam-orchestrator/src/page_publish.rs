//! The `page_publish` host built-in agent tool (design `pages-artifacts-dashboard.md` section 4).
//!
//! The agent names a file it wrote in its workspace. vamd reads it from the newest complete turn
//! commit of the Space (never the live files), checks it with the lane 1 cleaner, writes one page
//! manifest (`index.html`, `clean.json` and the assets, as chunks in the shared content store)
//! and then the `pages` and `page_versions` rows, and posts an `outbox.card` event unless `show`
//! is false. Run, owner, Space and agent come from the leased run, never from the arguments.
//!
//! Blocks cards (kind `card`) wait for the Blocks compiler: until then `card` answers
//! `kind_not_supported`. Caps beyond the cleaner's own and the publish rate are the next wave's.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use serde_json::{json, Value};
use vam_page::{CleanOptions, CleanPage, FileSource, IssueKind, PageIssue, ReadError};
use vam_storage::{
    chunk_bytes, normalize_workspace_file_path, ChunkStore, Drive9Layout, ManifestFile,
    ManifestManager, MerkleManifest,
};

use crate::page_clean::{run_guarded, PageCheckError, CHECK_BUDGET};
use crate::pages::NewVersion;
use crate::session::ToolCatalogEntry;
use crate::workflow::SqliteWorkflowStore;

pub const TOOL: &str = "page_publish";
pub const MAX_TITLE_CHARS: usize = 120;
pub const MAX_REFRESH_CHARS: usize = 1000;
/// Prefix of a page manifest's file name in the Space's manifest folder.
pub const MANIFEST_PREFIX: &str = "page-";
const INDEX_FILE: &str = "index.html";
const CLEAN_FILE: &str = "clean.json";
const ASSET_DIR: &str = "assets/";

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
    }
}

/// Why a call did not publish.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PublishError {
    /// A bad argument: a tool error naming the field.
    Field(String),
    /// A typed answer (`page_not_saved`, `page_refused: ...`): the tool result text.
    Typed(String),
}

impl PublishError {
    pub fn text(&self) -> &str {
        match self {
            PublishError::Field(t) | PublishError::Typed(t) => t,
        }
    }
}

fn typed(text: impl Into<String>) -> PublishError {
    PublishError::Typed(text.into())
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
    pub size: Option<String>,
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

/// Checks the arguments (PG-R1, PG-R3 to PG-R5, PG-R33, PG-R34). Field errors name the field.
pub fn parse_args(args: &prost_types::Struct) -> Result<Args, PublishError> {
    use prost_types::value::Kind as K;
    let title = string_arg(args, "title")?
        .ok_or_else(|| field("page_publish: title is required, 1 to 120 characters"))?;
    let n = title.trim().chars().count();
    if n == 0 || title.chars().count() > MAX_TITLE_CHARS {
        return Err(field("page_publish: title must be 1 to 120 characters"));
    }
    let size = string_arg(args, "size")?;
    if let Some(size) = &size {
        if !matches!(size.as_str(), "s" | "m" | "l") {
            return Err(field("page_publish: size must be s, m or l"));
        }
    }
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
        .ok_or_else(|| field("page_publish: kind is required: document or deck"))?;
    // `card` waits for the Blocks compiler.
    if !matches!(kind.as_str(), "document" | "deck" | "app") {
        return Err(typed(format!(
            "kind_not_supported: kind `{kind}` cannot be published yet; use document, deck or app"
        )));
    }
    if size.is_some() && kind != "card" {
        return Err(field("page_publish: size is only for kind card"));
    }
    let raw = string_arg(args, "path")?.ok_or_else(|| field("page_publish: path is required"))?;
    let path = normalize_entry_path(&raw)?;
    if kind == "app" {
        // For kind app the path names the app folder's `page.json` (AP-R1), in a folder of its own.
        let (dir, name) = path.rsplit_once('/').unwrap_or(("", path.as_str()));
        if name != crate::app_manifest::MANIFEST_FILE || dir.is_empty() {
            return Err(field(
                "page_publish: for kind app, path must name page.json inside the app folder, such as apps/counter/page.json",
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
fn normalize_entry_path(raw: &str) -> Result<String, PublishError> {
    let not_found = || {
        typed(format!(
            "page_not_found_in_workspace: `{raw}` is not a file in the workspace"
        ))
    };
    let trimmed = raw.trim().trim_start_matches("./");
    let rel = trimmed
        .strip_prefix("/workspace/")
        .or_else(|| trimmed.strip_prefix("workspace/"))
        .unwrap_or(trimmed);
    if rel.is_empty() || rel.starts_with('/') {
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
    read: Arc<Mutex<HashMap<String, Vec<u8>>>>,
}

impl FileSource for CommitFiles {
    fn read(&self, path: &str, max_bytes: usize) -> Result<Vec<u8>, ReadError> {
        let Ok(full) = normalize_workspace_file_path(&format!("workspace/{path}")) else {
            return Err(ReadError::Missing);
        };
        let Some(file) = self.manifest.files.iter().find(|f| f.path == full) else {
            return Err(ReadError::Missing);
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

/// Turns the cleaner's refusal into the typed answer (PG-R10, PG-R11). An asset the commit does
/// not hold is `asset_missing: <path>`, one whose magic bytes are off the list `asset_type:
/// <path>`; anything else is `page_refused: <every issue>`.
fn refusal(issues: &[PageIssue]) -> PublishError {
    let named = |issue: &PageIssue| -> Option<String> {
        let start = issue.message.find('`')? + 1;
        let end = start + issue.message[start..].find('`')?;
        Some(issue.message[start..end].to_string())
    };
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

fn manifest_file_name(hash: &str) -> String {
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
    put(INDEX_FILE.to_string(), index_html(page).as_bytes())?;
    let clean = serde_json::to_vec(page).map_err(|e| e.to_string())?;
    put(CLEAN_FILE.to_string(), &clean)?;
    for (path, bytes) in asset_bytes {
        put(format!("{ASSET_DIR}{path}"), bytes)?;
    }
    manifest.files.sort_by(|a, b| a.path.cmp(&b.path));
    let hash = write_page_manifest(layout, space_id, &manifest)?;
    Ok(Stored {
        manifest_hash: hash,
        bytes_total: manifest.files.iter().map(|f| f.size_bytes as i64).sum(),
        asset_count: asset_bytes.len() as i64,
    })
}

// ---- kind app (AP-R1 to AP-R6) ------------------------------------------------------------

/// A [`FileSource`] whose paths are relative to the app folder.
struct AppFolder<'a> {
    files: &'a CommitFiles,
    root: String,
}

impl FileSource for AppFolder<'_> {
    fn read(&self, path: &str, max_bytes: usize) -> Result<Vec<u8>, ReadError> {
        self.files.read(&format!("{}{path}", self.root), max_bytes)
    }
}

/// What a checked app folder hands the store.
struct PreparedApp {
    /// Paths relative to the app folder, bytes.
    pinned: Vec<(String, Vec<u8>)>,
    warnings: Vec<Value>,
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

/// Reads `page.json`, the Blocks page and the snapshot from the commit, checks them
/// (AP-R1 to AP-R5) and picks the files to pin (AP-R6): the app folder's files, leaving out the
/// `dataFolder` and the `snapshot` file.
fn prepare_app(entry: &str, files: &CommitFiles) -> Result<PreparedApp, PublishError> {
    use crate::app_manifest as am;
    let root = entry
        .rsplit_once('/')
        .map(|(dir, _)| format!("{dir}/"))
        .unwrap_or_default();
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

    let program = folder.read(&manifest.page, 1024 * 1024).map_err(|e| {
        invalid_at(
            "/page",
            format!("{}: {}", manifest.page, read_error_text(&e)),
        )
    })?;
    let program = String::from_utf8(program)
        .map_err(|_| invalid_at("/page", format!("{} is not UTF-8 text", manifest.page)))?;

    // A declared snapshot that is not in the commit is the same as none (the app may start empty).
    let snapshot: Option<Value> =
        match &manifest.snapshot {
            None => None,
            Some(name) => match folder.read(name, am::MAX_SNAPSHOT_BYTES) {
                Ok(bytes) => Some(serde_json::from_slice(&bytes).map_err(|e| {
                    invalid_at("/snapshot", format!("{name} is not valid JSON ({e})"))
                })?),
                Err(ReadError::Missing) => None,
                Err(e) => {
                    return Err(invalid_at(
                        "/snapshot",
                        format!("{name}: {}", read_error_text(&e)),
                    ))
                }
            },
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
    let warnings = checked
        .warnings
        .iter()
        .map(|w| json!({ "path": w.path, "message": w.message }))
        .collect();

    // Pin the app folder (every file counts against the version cap).
    let skip_dir = manifest.data_folder.as_ref().map(|d| format!("{d}/"));
    let full_root = format!("workspace/{root}");
    let mut chosen: Vec<(String, u64)> = Vec::new();
    for f in &files.manifest.files {
        let Some(rel) = f.path.strip_prefix(&full_root) else {
            continue;
        };
        if rel.is_empty()
            || manifest.snapshot.as_deref() == Some(rel)
            || skip_dir.as_deref().is_some_and(|d| rel.starts_with(d))
        {
            continue;
        }
        chosen.push((rel.to_string(), f.size_bytes));
    }
    let total: u64 = chosen.iter().map(|(_, n)| n).sum();
    if total > am::MAX_PINNED_BYTES {
        return Err(typed(format!(
            "page_refused: the app folder's files are {total} bytes; the limit is {}",
            am::MAX_PINNED_BYTES
        )));
    }
    let mut pinned = Vec::new();
    for (rel, size) in chosen {
        let bytes = folder
            .read(&rel, size as usize)
            .map_err(|e| typed(format!("page_not_saved: `{rel}`: {}", read_error_text(&e))))?;
        pinned.push((rel, bytes));
    }
    Ok(PreparedApp { pinned, warnings })
}

async fn run_guarded_app<T, F>(job: F) -> Result<T, PublishError>
where
    T: Send + 'static,
    F: FnOnce() -> Result<T, PublishError> + Send + 'static,
{
    match tokio::time::timeout(CHECK_BUDGET * 5, tokio::task::spawn_blocking(job)).await {
        Ok(Ok(result)) => result,
        _ => Err(typed("page_refused: the app could not be checked in time")),
    }
}

/// Writes an app version's files as chunks and then the page manifest (no `index.html`).
pub fn store_files(
    layout: &Drive9Layout,
    space_id: &str,
    files: &[(String, Vec<u8>)],
) -> Result<Stored, String> {
    let chunks = ChunkStore::new(layout.clone());
    let mut manifest = MerkleManifest::new(space_id.to_string(), None);
    for (path, bytes) in files {
        let mut hashes = Vec::new();
        for payload in chunk_bytes(bytes) {
            hashes.push(chunks.put_chunk(&payload).map_err(|e| e.to_string())?);
        }
        manifest.files.push(ManifestFile {
            path: path.clone(),
            size_bytes: bytes.len() as u64,
            mode_permissions: 0o100644,
            chunks: hashes,
        });
    }
    manifest.files.sort_by(|a, b| a.path.cmp(&b.path));
    write_page_manifest(layout, space_id, &manifest).map(|hash| Stored {
        manifest_hash: hash,
        bytes_total: manifest.files.iter().map(|f| f.size_bytes as i64).sum(),
        asset_count: 0,
    })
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
    let unreadable = || typed("page_not_saved: the run could not be read");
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
    Ok(RunContext {
        owner,
        space_id,
        thread_id,
        agent_urn: agent_urn.filter(|u| !u.is_empty()).unwrap_or(spec_urn),
        agent_version,
    })
}

/// Runs one call: `Ok` is the tool result text (`{"pageId","version","kind","title"}`).
pub async fn run(
    store: &SqliteWorkflowStore,
    layout: Drive9Layout,
    session_id: &str,
    run_id: &str,
    call_id: &str,
    args: &prost_types::Struct,
) -> Result<String, PublishError> {
    let args = parse_args(args)?;
    let ctx = run_context(store, session_id, run_id)?;

    // The newest complete commit of the Space (PG-R2).
    let commit = store
        .newest_complete_turn_commit_for_space(&ctx.space_id)
        .map_err(|_| typed("page_not_saved: the saved files could not be read"))?
        .ok_or_else(|| {
            typed(format!(
                "page_not_saved: `{}` is not saved yet; publish in a later step",
                args.path
            ))
        })?;
    if crate::turn_commit::parse_image_token(&commit.manifest_hash).is_some() {
        return Err(typed(
            "page_not_saved: the saved copy of this workspace cannot be read here",
        ));
    }
    let manifest = {
        let manager = ManifestManager::new(layout.clone(), ChunkStore::new(layout.clone()));
        let (space, hash) = (ctx.space_id.clone(), commit.manifest_hash.clone());
        tokio::task::spawn_blocking(move || manager.get_manifest(&space, &hash))
            .await
            .map_err(|_| typed("page_not_saved: the saved files could not be read"))?
            .map_err(|e| {
                typed(format!(
                    "page_not_saved: the saved copy cannot be read ({e})"
                ))
            })?
    };
    let entry_full = format!("workspace/{}", args.path);
    if !manifest.files.iter().any(|f| f.path == entry_full) {
        let is_dir = manifest
            .files
            .iter()
            .any(|f| f.path.starts_with(&format!("{entry_full}/")));
        return Err(if is_dir {
            typed(format!(
                "page_not_found_in_workspace: `{}` is not a file",
                args.path
            ))
        } else {
            typed(format!(
                "page_not_saved: `{}` is not in the newest saved step; publish in a later step",
                args.path
            ))
        });
    }

    // Lane 1's cleaner reads only the entry and the files it names (PG-R7, PG-R9).
    let read: Arc<Mutex<HashMap<String, Vec<u8>>>> = Arc::default();
    let files = CommitFiles {
        store: ChunkStore::new(layout.clone()),
        manifest: Arc::new(manifest),
        read: read.clone(),
    };
    if args.kind == "app" {
        let prepared = {
            let path = args.path.clone();
            run_guarded_app(move || prepare_app(&path, &files)).await?
        };
        let (layout2, space) = (layout.clone(), ctx.space_id.clone());
        let pinned = prepared.pinned;
        let stored = tokio::task::spawn_blocking(move || store_files(&layout2, &space, &pinned))
            .await
            .map_err(|_| typed("page_not_saved: the page could not be stored"))?
            .map_err(|e| {
                typed(format!(
                    "page_not_saved: the page could not be stored ({e})"
                ))
            })?;
        return finish(
            store,
            run_id,
            call_id,
            &args,
            &ctx,
            &commit.manifest_hash,
            &stored,
            &prepared.warnings,
        );
    }
    let entry = args.path.clone();
    let page = match run_guarded(CHECK_BUDGET, move || {
        vam_page::clean(&entry, &files, &CleanOptions::default())
    })
    .await
    {
        Ok(page) => page,
        Err(PageCheckError::Invalid(issues)) => return Err(refusal(&issues)),
        Err(e @ PageCheckError::Failed) => return Err(typed(e.to_string())),
    };

    let root = args
        .path
        .rsplit_once('/')
        .map(|(dir, _)| format!("{dir}/"))
        .unwrap_or_default();
    let asset_bytes: Vec<(String, Vec<u8>)> = {
        let read = read
            .lock()
            .map_err(|_| typed("page_refused: the page files could not be read"))?;
        let mut out = Vec::new();
        for asset in &page.assets {
            let bytes = read
                .get(&format!("{root}{}", asset.path))
                .ok_or_else(|| typed(format!("asset_missing: {}", asset.path)))?;
            out.push((asset.path.clone(), bytes.clone()));
        }
        out
    };

    let stored = {
        let (layout, space, page) = (layout.clone(), ctx.space_id.clone(), page.clone());
        tokio::task::spawn_blocking(move || store_page(&layout, &space, &page, &asset_bytes))
            .await
            .map_err(|_| typed("page_not_saved: the page could not be stored"))?
            .map_err(|e| {
                typed(format!(
                    "page_not_saved: the page could not be stored ({e})"
                ))
            })?
    };

    finish(
        store,
        run_id,
        call_id,
        &args,
        &ctx,
        &commit.manifest_hash,
        &stored,
        &page.warnings,
    )
}

/// Records the version and posts the card: the last step of every kind.
#[allow(clippy::too_many_arguments)]
fn finish<W: serde::Serialize>(
    store: &SqliteWorkflowStore,
    run_id: &str,
    call_id: &str,
    args: &Args,
    ctx: &RunContext,
    source_manifest: &str,
    stored: &Stored,
    warnings: &W,
) -> Result<String, PublishError> {
    let clean_report = serde_json::to_string(warnings).unwrap_or_else(|_| "[]".into());
    let size = (args.kind == "card").then(|| args.size.clone().unwrap_or_else(|| "s".into()));
    let published = store
        .publish_page_version(&NewVersion {
            owner_user_id: &ctx.owner,
            space_id: &ctx.space_id,
            path: &args.path,
            kind: &args.kind,
            title: &args.title,
            size: size.as_deref(),
            refresh_note: args.refresh.as_deref(),
            agent_urn: &ctx.agent_urn,
            agent_version: &ctx.agent_version,
            thread_id: &ctx.thread_id,
            manifest_hash: &stored.manifest_hash,
            source_manifest: Some(source_manifest),
            run_id,
            call_id,
            bytes_total: stored.bytes_total,
            asset_count: stored.asset_count,
            clean_report: &clean_report,
        })
        .map_err(|_| typed("page_not_saved: the page could not be recorded"))?;

    if args.show {
        append_page_card(
            store,
            run_id,
            &published.page_id,
            published.version,
            &args.kind,
            &args.title,
            size.as_deref(),
        );
    }
    Ok(json!({
        "pageId": published.page_id,
        "version": published.version,
        "kind": args.kind,
        "title": args.title,
    })
    .to_string())
}

/// The `outbox.card` event of a published page (PG-R21): the host's own card, so a republish in
/// the same run replaces it where it stands (`card_id`).
pub fn append_page_card(
    store: &SqliteWorkflowStore,
    run_id: &str,
    page_id: &str,
    version: i64,
    kind: &str,
    title: &str,
    size: Option<&str>,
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
            "size": size,
            "card_id": format!("page:{page_id}"),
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
            json!({
                "callId": v.call_id,
                "pageId": v.page_id,
                "version": v.version,
                "manifestHash": v.manifest_hash,
            })
        })
        .collect()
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

/// A stored version read back from its page manifest.
#[derive(Debug, Clone)]
pub struct StoredVersion {
    pub html: String,
    pub clean: Value,
    pub assets: Vec<AssetMeta>,
}

fn load_manifest(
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

/// Reads a version's html, clean page and asset list from the content store (no VM, PG-R23).
pub fn read_version(
    layout: &Drive9Layout,
    space_id: &str,
    manifest_hash: &str,
) -> Result<StoredVersion, String> {
    let manifest = load_manifest(layout, space_id, manifest_hash)?;
    let chunks = ChunkStore::new(layout.clone());
    let html = read_file(&chunks, &manifest, INDEX_FILE)?.ok_or("index.html missing")?;
    let clean_bytes = read_file(&chunks, &manifest, CLEAN_FILE)?.ok_or("clean.json missing")?;
    let clean: Value = serde_json::from_slice(&clean_bytes).map_err(|e| e.to_string())?;
    let assets = clean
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
        .unwrap_or_default();
    Ok(StoredVersion {
        html: String::from_utf8_lossy(&html).into_owned(),
        clean,
        assets,
    })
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

/// Removes a version's page manifest file. Chunks stay for the content sweep.
pub fn delete_manifest(layout: &Drive9Layout, space_id: &str, manifest_hash: &str) {
    let path = layout.manifest_path(space_id, &manifest_file_name(manifest_hash));
    if let Err(e) = std::fs::remove_file(&path) {
        if e.kind() != std::io::ErrorKind::NotFound {
            tracing::warn!("page manifest {manifest_hash} not removed: {e}");
        }
    }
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
    fn unknown_kinds_are_not_supported_and_card_waits() {
        for kind in ["nope", "card"] {
            let mut v = ok_args();
            v[1] = ("kind", s(kind));
            let err = parse_args(&args(&v)).unwrap_err();
            assert!(
                matches!(&err, PublishError::Typed(t) if t.starts_with("kind_not_supported")),
                "{kind}: {err:?}"
            );
        }
        let mut v = ok_args();
        v[1] = ("kind", s("deck"));
        assert_eq!(parse_args(&args(&v)).unwrap().kind, "deck");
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
        check(vec![("size", s("m"))], None, "size");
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
        let live = vam_storage::collect_referenced_chunk_hashes(&layout).unwrap();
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
        delete_manifest(&layout, "sp_x", &stored.manifest_hash);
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

    const RUN: &str = "urn:vam:run:local.vam.dev/acme/run-page";
    const SESSION: &str = "sess-page";
    const PNG: &[u8] = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR";

    struct Fixture {
        _dir: tempfile::TempDir,
        layout: Drive9Layout,
        store: SqliteWorkflowStore,
        round: u32,
    }

    fn fixture() -> Fixture {
        let dir = tempfile::tempdir().unwrap();
        let layout = Drive9Config::new(dir.path()).layout();
        let store = SqliteWorkflowStore::in_memory().unwrap();
        store
            .persist_run_spec(
                RUN,
                r#"{"inputs":{"prompt":"go"}}"#,
                Some(SESSION),
                "urn:vam:agent:test",
                None,
                "User::\"tester\"",
            )
            .unwrap();
        store
            .connection
            .lock()
            .unwrap()
            .execute(
                "INSERT INTO sessions (session_id, desired_state, observed_state, vm_id,
                    workspace_id, storage_profile_id, created_at, updated_at)
                 VALUES (?1, 'RUNNING', 'RUNNING', 'vm', 'sp_one', 'profile', 0, 0)",
                [SESSION],
            )
            .unwrap();
        Fixture {
            _dir: dir,
            layout,
            store,
            round: 0,
        }
    }

    impl Fixture {
        /// A complete turn commit whose manifest holds `files` under `workspace/`.
        fn commit(&mut self, files: &[(&str, &[u8])]) {
            self.round += 1;
            let chunks = ChunkStore::new(self.layout.clone());
            let manager = ManifestManager::new(self.layout.clone(), chunks.clone());
            let mut manifest = MerkleManifest::new("sp_one".into(), None);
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
                .record_turn_commit_pending(RUN, SESSION, self.round, 1, &digest, &tail)
                .unwrap();
            self.store
                .set_turn_commit_manifest(RUN, self.round, &hash)
                .unwrap();
            self.store
                .match_turn_commit_tail(RUN, &tail, 2, &digest)
                .unwrap();
        }

        async fn publish(&self, call: &str, a: Vec<(&str, Kind)>) -> Result<String, PublishError> {
            run(
                &self.store,
                self.layout.clone(),
                SESSION,
                RUN,
                call,
                &args(&a),
            )
            .await
        }

        fn cards(&self) -> Vec<serde_json::Value> {
            self.store
                .read_outbox_for_run(RUN, 0)
                .unwrap()
                .iter()
                .filter(|e| e.event_type == crate::events::TYPE_OUTBOX_CARD)
                .map(|e| {
                    serde_json::from_str::<serde_json::Value>(&e.payload).unwrap()["data"].clone()
                })
                .collect()
        }
    }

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
        assert_eq!(v.run_id, RUN);
        assert_eq!(v.asset_count, 1);
        assert!(v.source_manifest.is_some());
        let stored = read_version(&f.layout, "sp_one", &v.manifest_hash).unwrap();
        assert!(stored.html.contains("<h1>R</h1>"));
        assert_eq!(stored.assets[0].path, "chart.png");
        // Only the entry and the asset it names were read into the version (PG-R7).
        let m = load_manifest(&f.layout, "sp_one", &v.manifest_hash).unwrap();
        assert_eq!(m.files.len(), 3);
        // Receipt line (PG-R20) and the card event (PG-R21).
        let lines = receipt_lines(&f.store, RUN);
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
                "add": { "input": { "by": { "type": "integer", "required": true } } },
                "fail": { "input": {} }
            },
            "snapshot": "snapshot.json", "dataFolder": "data/",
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
                ("apps/c/snapshot.json", br#"{"count":1,"headline":"x"}"#),
                ("apps/c/data/rows.json", b"[]"),
                ("apps/c/lib/util.py", b"x = 1"),
                ("other/file.txt", b"not in the app"),
            ],
        )
        .await;
        let out: Value = serde_json::from_str(&out.unwrap()).unwrap();
        assert_eq!(out["kind"], "app");
        let v = f.store.page_versions_for_run(RUN).unwrap().pop().unwrap();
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
        assert!(f.store.page_versions_for_run(RUN).unwrap().is_empty());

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
    async fn app_manifest_effects_are_not_supported() {
        let mut m = app_manifest();
        m["effects"] = json!({ "send": { "input": {} } });
        let (f, out) = publish_app(&m, APP_PAGE, &[]).await;
        assert!(text_of(out).starts_with("effects_not_supported"));
        assert!(f.store.page_versions_for_run(RUN).unwrap().is_empty());
    }

    #[tokio::test]
    async fn app_manifest_action_names_are_checked_against_the_blocks_page() {
        let page = r#"root = Page("Counter", [Text(data.headline), Button("Remove", "remove")])"#;
        let (f, out) = publish_app(&app_manifest(), page, &[]).await;
        let text = text_of(out);
        assert!(text.starts_with("manifest_invalid:"), "{text}");
        assert!(text.contains("remove"), "{text}");
        assert!(f.store.page_versions_for_run(RUN).unwrap().is_empty());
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
            &[("apps/c/snapshot.json", br#"{"count":0,"headline":"h"}"#)],
        )
        .await;
        out.unwrap();
        // A snapshot that is not JSON is refused.
        let (_, out) = publish_app(&m, APP_PAGE, &[("apps/c/snapshot.json", b"nope")]).await;
        assert!(text_of(out).starts_with("manifest_invalid: /snapshot"));
    }
}
