//! The base image this node boots: what it holds, whether that is verified, and the install
//! and release check that refuses a skill whose `requiresRuntime` the base cannot meet
//! (workstream `machine-base`, MB-1.5 and MB-1.6).
//!
//! The base manifest is `<image>.base.json` beside the rootfs (`.ext4` replaced), or the file
//! named by `VAM_BASE_MANIFEST`. Its shape (written by `scripts/build-rootfs*.sh`):
//!
//! ```json
//! { "name": "vam/base:2", "version": "...", "digest": "sha256:<64 hex>",
//!   "runtimes": { "python": "3.13.5", "git": "2.47.3" } }
//! ```
//!
//! `digest` is the sha256 of the whole rootfs file. The golden `HashCache` hash is that same
//! value as bare lowercase hex, so the two are compared after dropping an optional `sha256:`
//! prefix and lowercasing ([`normalize_digest`]).
//!
//! On a VM node a missing, unreadable or mismatched manifest means no runtimes: the node
//! reports `verified: false` and every `requiresRuntime` is refused, while skills without one
//! are unaffected. A process node (E9 test nodes) reports the manifest it was given,
//! unverified, and its runtimes count as given.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{LazyLock, OnceLock, RwLock};

use serde::Deserialize;
use vam_spec::runtime_requirement::parse_requirement;
use vam_spec::v1::{NodeBase, NodeImage, NodeRuntime, SkillChannel, SkillManifest};

use crate::error::OrchestratorError;

/// The variable that overrides the manifest path.
pub const BASE_MANIFEST_VAR: &str = "VAM_BASE_MANIFEST";

#[derive(Debug, Deserialize)]
struct BaseManifestFile {
    #[serde(default)]
    name: String,
    #[serde(default)]
    version: String,
    #[serde(default)]
    digest: String,
    #[serde(default)]
    runtimes: BTreeMap<String, String>,
    /// The least machine the image boots with, from the recipe's `VM` line.
    #[serde(default)]
    vm: Option<VmFloorFile>,
}

#[derive(Debug, Clone, Copy, Default, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
struct VmFloorFile {
    min_vcpu: Option<usize>,
    min_memory_mib: Option<usize>,
}

/// `(min vCPU, min memory MiB)` of each held image that asks for more than the default size.
static FLOORS: LazyLock<RwLock<BTreeMap<String, ImageFloor>>> =
    LazyLock::new(|| RwLock::new(BTreeMap::new()));

/// `(min vCPU, min memory MiB)`.
pub type ImageFloor = (Option<usize>, Option<usize>);

/// The least machine a run of `image` may boot with, if the image asks for one.
pub fn image_floor(image: &str) -> ImageFloor {
    FLOORS
        .read()
        .unwrap_or_else(|e| e.into_inner())
        .get(image)
        .copied()
        .unwrap_or_default()
}

/// What this node knows about its base. `runtimes` is what the node vouches for: empty on a
/// VM node whose manifest is missing or does not match the image.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LoadedBase {
    pub name: String,
    pub version: String,
    pub digest: String,
    pub verified: bool,
    pub vm_node: bool,
    pub runtimes: BTreeMap<String, String>,
}

/// `sha256:ABC...` and `abc...` name the same digest.
pub fn normalize_digest(d: &str) -> String {
    d.trim()
        .strip_prefix("sha256:")
        .unwrap_or(d.trim())
        .to_ascii_lowercase()
}

/// `<rootfs with .ext4 replaced>.base.json`; `None` for an empty path (a process node).
pub fn sibling_manifest_path(rootfs: &Path) -> Option<PathBuf> {
    if rootfs.as_os_str().is_empty() {
        return None;
    }
    Some(rootfs.with_extension("base.json"))
}

fn unverified_empty(vm_node: bool) -> LoadedBase {
    LoadedBase {
        name: String::new(),
        version: String::new(),
        digest: String::new(),
        verified: false,
        vm_node,
        runtimes: BTreeMap::new(),
    }
}

/// Load the base manifest. `sha256_of_rootfs` is the golden `HashCache` hash (bare hex) and is
/// called only on a VM node whose manifest parsed. `None`: a process node with no manifest.
pub fn load(
    rootfs: &Path,
    manifest_override: Option<&Path>,
    vm_node: bool,
    sha256_of_rootfs: impl FnOnce(&Path) -> Result<String, OrchestratorError>,
) -> Option<LoadedBase> {
    let path = match manifest_override {
        Some(p) => p.to_path_buf(),
        None => sibling_manifest_path(rootfs)?,
    };
    let parsed = std::fs::read_to_string(&path)
        .map_err(|e| e.to_string())
        .and_then(|raw| {
            serde_json::from_str::<BaseManifestFile>(&raw).map_err(|e| format!("not valid: {e}"))
        });
    let file = match parsed {
        Ok(f) => f,
        Err(why) => {
            if vm_node || manifest_override.is_some() {
                tracing::warn!(
                    manifest = %path.display(),
                    "base manifest unusable ({why}); this node reports no runtimes. \
                     Build the image with scripts/build-rootfs.sh or set {BASE_MANIFEST_VAR}"
                );
            }
            return vm_node.then(|| unverified_empty(true));
        }
    };
    let mut base = LoadedBase {
        name: file.name,
        version: file.version,
        digest: file.digest,
        verified: false,
        vm_node,
        runtimes: file.runtimes,
    };
    if vm_node {
        let matches = sha256_of_rootfs(rootfs)
            .map(|have| have == normalize_digest(&base.digest))
            .unwrap_or(false);
        if matches {
            base.verified = true;
        } else {
            tracing::warn!(
                manifest = %path.display(),
                rootfs = %rootfs.display(),
                "base manifest digest does not match the rootfs this node boots; \
                 this node reports no runtimes"
            );
            base.runtimes.clear();
        }
    }
    Some(base)
}

static BASE: OnceLock<LoadedBase> = OnceLock::new();

/// Remember the base for the life of the process. A second call is ignored.
pub fn install(base: LoadedBase) {
    let _ = BASE.set(base);
}

/// Load from the environment (`VAM_BASE_MANIFEST`, `VAM_ROOTFS_PATH`) using the golden hash
/// cache, and install the result. Reads the rootfs in full on a cold cache: call from a
/// blocking context.
pub fn install_from_env(vm_node: bool) {
    let rootfs = crate::golden::resolve_rootfs_path();
    let over = std::env::var(BASE_MANIFEST_VAR)
        .ok()
        .filter(|v| !v.is_empty())
        .map(PathBuf::from);
    if let Some(base) = load(
        &rootfs,
        over.as_deref(),
        vm_node,
        crate::golden::file_sha256,
    ) {
        tracing::info!(
            base = %base.name,
            verified = base.verified,
            runtimes = base.runtimes.len(),
            "node base"
        );
        install(base);
    }
}

fn to_proto(base: &LoadedBase) -> NodeBase {
    NodeBase {
        name: base.name.clone(),
        version: base.version.clone(),
        digest: base.digest.clone(),
        verified: base.verified,
        runtimes: base
            .runtimes
            .iter()
            .map(|(name, version)| NodeRuntime {
                name: name.clone(),
                version: version.clone(),
            })
            .collect(),
    }
}

/// `GET /v1/node` `status.base`; `None` when the node has no base manifest.
pub fn report() -> Option<NodeBase> {
    BASE.get().map(to_proto)
}

/// The variable that names the directory of extra images this node holds.
pub const IMAGES_DIR_VAR: &str = "VAMD_IMAGES_DIR";
/// Where `vam node init --image` puts them when the variable is unset.
pub const DEFAULT_IMAGES_DIR: &str = "/var/lib/vam/images";

/// Where a held image stands: the node hashes a VM image off the startup path.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ImageState {
    Verifying,
    Ready,
    Unverified,
}

impl ImageState {
    fn as_str(self) -> &'static str {
        match self {
            Self::Verifying => "verifying",
            Self::Ready => "ready",
            Self::Unverified => "unverified",
        }
    }
}

#[derive(Debug, Clone)]
struct HeldImage {
    base: LoadedBase,
    state: ImageState,
    /// The rootfs file, for an image found as a folder (what a golden bake boots).
    rootfs: Option<PathBuf>,
}

/// The images beside the default one. Written at startup and by the verify threads.
static IMAGES: LazyLock<RwLock<Vec<HeldImage>>> = LazyLock::new(|| RwLock::new(Vec::new()));

/// What a held image is, found in the images directory: a subdirectory with `rootfs.ext4` and
/// `rootfs.base.json` (a VM image), or a bare `*.json` manifest (a process node's fixture).
struct Found {
    rootfs: Option<PathBuf>,
    manifest: PathBuf,
}

fn find_images(dir: &Path) -> Vec<Found> {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut found = Vec::new();
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            let rootfs = path.join("rootfs.ext4");
            if rootfs.is_file() {
                found.push(Found {
                    manifest: path.join("rootfs.base.json"),
                    rootfs: Some(rootfs),
                });
            }
        } else if path.extension().is_some_and(|e| e == "json") {
            found.push(Found {
                rootfs: None,
                manifest: path,
            });
        }
    }
    found.sort_by(|a, b| a.manifest.cmp(&b.manifest));
    found
}

fn read_manifest(path: &Path) -> Option<BaseManifestFile> {
    let raw = std::fs::read_to_string(path).ok()?;
    serde_json::from_str(&raw)
        .ok()
        .filter(|m: &BaseManifestFile| !m.name.is_empty())
}

/// Read the held images. Nothing here reads a rootfs: a VM image is listed `verifying` and
/// the returned list names the ones that still need hashing (`(slot, rootfs)`).
fn scan_images(dir: &Path, vm_node: bool) -> (Vec<HeldImage>, Vec<(usize, PathBuf)>) {
    let mut held = Vec::new();
    let mut to_hash = Vec::new();
    for f in find_images(dir) {
        let Some(m) = read_manifest(&f.manifest) else {
            tracing::warn!(manifest = %f.manifest.display(), "image manifest unusable; skipped");
            continue;
        };
        if let Some(vm) = m.vm {
            FLOORS
                .write()
                .unwrap_or_else(|e| e.into_inner())
                .insert(m.name.clone(), (vm.min_vcpu, vm.min_memory_mib));
        }
        let mut base = LoadedBase {
            name: m.name,
            version: m.version,
            digest: m.digest,
            verified: false,
            vm_node,
            runtimes: m.runtimes,
        };
        let state = match (&f.rootfs, vm_node) {
            (Some(rootfs), true) => {
                to_hash.push((held.len(), rootfs.clone()));
                ImageState::Verifying
            }
            (None, true) => {
                // A manifest with no image beside it: nothing to vouch for.
                base.runtimes.clear();
                ImageState::Unverified
            }
            // A process node reports the manifest it was given, its runtimes as given.
            (_, false) => ImageState::Ready,
        };
        held.push(HeldImage {
            base,
            state,
            rootfs: f.rootfs.clone(),
        });
    }
    (held, to_hash)
}

/// The names of the images on this machine by their manifests, without reading an image. `None`
/// when there are none on a process node, which then runs every agent.
pub fn names_on_disk(vm_node: bool) -> Option<Vec<String>> {
    let over = std::env::var(BASE_MANIFEST_VAR)
        .ok()
        .filter(|v| !v.is_empty())
        .map(PathBuf::from);
    let rootfs = crate::golden::resolve_rootfs_path();
    let default = over.or_else(|| sibling_manifest_path(&rootfs));
    let extra = find_images(&images_dir()).into_iter().map(|f| f.manifest);
    let manifests = default.into_iter().chain(extra);
    let names: Vec<String> = manifests
        .filter_map(|path| Some(read_manifest(&path)?.name))
        .collect();
    (vm_node || !names.is_empty()).then_some(names)
}

/// `VAMD_IMAGES_DIR`, or the default when unset.
pub fn images_dir() -> PathBuf {
    std::env::var(IMAGES_DIR_VAR)
        .ok()
        .filter(|v| !v.is_empty())
        .map_or_else(|| PathBuf::from(DEFAULT_IMAGES_DIR), PathBuf::from)
}

/// Install the held images from `VAMD_IMAGES_DIR` (default `/var/lib/vam/images`). Returns at
/// once: a VM image is hashed on its own thread and its runtimes appear when it verifies, so a
/// large image never delays the node's start.
pub fn install_images_from_env(vm_node: bool) {
    let dir = images_dir();
    let (held, to_hash) = scan_images(&dir, vm_node);
    if held.is_empty() {
        return;
    }
    tracing::info!(dir = %dir.display(), images = held.len(), "node images");
    *IMAGES.write().unwrap_or_else(|e| e.into_inner()) = held;
    if to_hash.is_empty() {
        return;
    }
    let spawned = std::thread::Builder::new()
        .name("image-verify".to_string())
        .spawn(move || {
            for (_slot, rootfs) in to_hash {
                let have = crate::golden::file_sha256(&rootfs);
                let mut images = IMAGES.write().unwrap_or_else(|e| e.into_inner());
                // Find the image by the file that was hashed, not by its position: a later
                // scan (a freshly built image) can reorder the list while this thread hashes.
                let Some(image) = images
                    .iter_mut()
                    .find(|i| i.rootfs.as_deref() == Some(rootfs.as_path()))
                else {
                    continue;
                };
                let ok = have
                    .as_ref()
                    .map(|h| *h == normalize_digest(&image.base.digest))
                    .unwrap_or(false);
                if ok {
                    image.base.verified = true;
                    image.state = ImageState::Ready;
                } else {
                    tracing::warn!(
                        image = %image.base.name,
                        rootfs = %rootfs.display(),
                        "image manifest digest does not match its rootfs; reporting no runtimes"
                    );
                    image.base.runtimes.clear();
                    image.state = ImageState::Unverified;
                }
            }
        });
    if let Err(e) = spawned {
        tracing::warn!("image verify thread did not start: {e}");
    }
}

fn runtimes_to_proto(b: &LoadedBase) -> Vec<NodeRuntime> {
    b.runtimes
        .iter()
        .map(|(name, version)| NodeRuntime {
            name: name.clone(),
            version: version.clone(),
        })
        .collect()
}

fn image_to_proto(b: &LoadedBase, state: ImageState, default: bool) -> NodeImage {
    NodeImage {
        name: b.name.clone(),
        version: b.version.clone(),
        digest: b.digest.clone(),
        verified: b.verified,
        runtimes: runtimes_to_proto(b),
        default,
        state: state.as_str().to_string(),
        error: String::new(),
        golden: crate::golden_queue::state_of(&b.name).unwrap_or_default(),
    }
}

/// An extra image whose digest is the default's is the default, not a second image.
fn is_default_digest(default: &LoadedBase, other: &LoadedBase) -> bool {
    !default.digest.is_empty()
        && normalize_digest(&default.digest) == normalize_digest(&other.digest)
}

fn images_of(default: Option<&LoadedBase>, extra: &[HeldImage]) -> Vec<NodeImage> {
    let mut out = Vec::new();
    if let Some(d) = default {
        let state = if d.vm_node && !d.verified {
            ImageState::Unverified
        } else {
            ImageState::Ready
        };
        out.push(image_to_proto(d, state, true));
    }
    for e in extra {
        if default.is_some_and(|d| is_default_digest(d, &e.base)) {
            continue;
        }
        out.push(image_to_proto(&e.base, e.state, false));
    }
    out
}

/// An extra image the golden queue may bake.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BakeCandidate {
    pub name: String,
    pub rootfs: PathBuf,
    /// Bare lowercase sha256 of the rootfs, as in a snapshot's `key.json`.
    pub rootfs_hash: String,
}

/// The images the golden queue works through: `(still_verifying, candidates)`. A candidate is a
/// verified folder image that is not the default image under another name.
pub fn bake_candidates() -> (bool, Vec<BakeCandidate>) {
    let extra = IMAGES.read().unwrap_or_else(|e| e.into_inner());
    let verifying = extra.iter().any(|i| i.state == ImageState::Verifying);
    let default = BASE.get();
    let out = extra
        .iter()
        .filter(|i| i.state == ImageState::Ready && i.base.verified)
        .filter(|i| !default.is_some_and(|d| is_default_digest(d, &i.base)))
        .filter_map(|i| {
            Some(BakeCandidate {
                name: i.base.name.clone(),
                rootfs: i.rootfs.clone()?,
                rootfs_hash: normalize_digest(&i.base.digest),
            })
        })
        .collect();
    (verifying, out)
}

/// The rootfs hashes of every image this node holds, the default included. A snapshot whose
/// rootfs is not in this set is a leftover and goes first when the disk budget is tight.
pub fn held_rootfs_hashes() -> std::collections::HashSet<String> {
    let extra = IMAGES.read().unwrap_or_else(|e| e.into_inner());
    extra
        .iter()
        .map(|i| normalize_digest(&i.base.digest))
        .chain(BASE.get().map(|b| normalize_digest(&b.digest)))
        .collect()
}

/// An image the node is building from a listing, or failed to: it has no rootfs to hold yet, so
/// it is reported by name and state only (`building`, `failed`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BuildStatus {
    pub name: String,
    pub version: String,
    pub state: &'static str,
    /// Why the build failed (empty unless `state` is `failed`).
    pub error: String,
}

static BUILDS: LazyLock<RwLock<Vec<BuildStatus>>> = LazyLock::new(|| RwLock::new(Vec::new()));

/// Records that `name` is `queued`, `building` or `failed`, replacing any earlier record of it.
pub fn set_build_state(name: &str, version: &str, state: &'static str) {
    set_build_record(name, version, state, "");
}

/// Records that the build of `name` failed and why. The reason is cut to a line a status can carry.
pub fn set_build_failed(name: &str, version: &str, error: &str) {
    let error: String = error.chars().take(600).collect();
    set_build_record(name, version, "failed", &error);
}

fn set_build_record(name: &str, version: &str, state: &'static str, error: &str) {
    let mut b = BUILDS.write().unwrap_or_else(|e| e.into_inner());
    b.retain(|x| x.name != name);
    b.push(BuildStatus {
        name: name.into(),
        version: version.into(),
        state,
        error: error.into(),
    });
}

/// Forgets the build record of `name` (it was admitted and is now a held image).
pub fn clear_build_state(name: &str) {
    BUILDS
        .write()
        .unwrap_or_else(|e| e.into_inner())
        .retain(|x| x.name != name);
}

/// `GET /v1/node` `status.images`: the default image first, then each held image, then the
/// images being built or that failed to build.
pub fn report_images() -> Vec<NodeImage> {
    let extra = IMAGES.read().unwrap_or_else(|e| e.into_inner());
    let mut out = images_of(BASE.get(), &extra);
    let builds = BUILDS.read().unwrap_or_else(|e| e.into_inner());
    for b in builds.iter() {
        if out.iter().any(|i| i.name == b.name) {
            continue;
        }
        out.push(NodeImage {
            name: b.name.clone(),
            version: b.version.clone(),
            state: b.state.to_string(),
            error: b.error.clone(),
            ..Default::default()
        });
    }
    out
}

/// A sentence for a refusal that names every image the node holds and what each has, so the
/// author sees what to ask for. Empty when the node holds only its default image.
fn held_images_note(default: Option<&LoadedBase>, extra: &[HeldImage]) -> String {
    let images = images_of(default, extra);
    if images.len() < 2 {
        return String::new();
    }
    let listed: Vec<String> = images
        .iter()
        .map(|i| {
            let runtimes: Vec<String> = i
                .runtimes
                .iter()
                .map(|r| format!("{} {}", r.name, r.version))
                .collect();
            let has = if runtimes.is_empty() {
                "no runtimes reported".to_string()
            } else {
                runtimes.join(", ")
            };
            let tag = if i.default {
                " (the default; every run boots it)"
            } else {
                ""
            };
            format!("{}{tag}: {has}", i.name)
        })
        .collect();
    format!(". This node holds: {}", listed.join("; "))
}

fn held_note_for(base: Option<&LoadedBase>) -> String {
    // The note is about the node's real images; a check against an explicit base in a test has
    // none installed.
    let extra = IMAGES.read().unwrap_or_else(|e| e.into_inner());
    if BASE.get().is_none() || base.is_none() {
        return String::new();
    }
    held_images_note(base, &extra)
}

fn short_digest(d: &str) -> String {
    normalize_digest(d).chars().take(12).collect()
}

fn base_label(base: &LoadedBase) -> String {
    format!("{} (sha256:{})", base.name, short_digest(&base.digest))
}

/// Refuse a skill whose `requiresRuntime` the node's base cannot meet. A skill without one is
/// never affected. Uses the installed base; see [`check_against`].
pub fn check_requires_runtime(manifest: &SkillManifest) -> Result<(), OrchestratorError> {
    check_any_image(|base| check_against(base, manifest))
}

#[cfg(test)]
thread_local! {
    /// The images that this test's node holds, in place of the process-wide ones.
    static TEST_HELD: std::cell::RefCell<Option<Vec<LoadedBase>>> =
        const { std::cell::RefCell::new(None) };
}

/// The node of this test, on this thread, holds one image with this name.
#[cfg(test)]
pub(crate) fn hold_for_test(name: &str) {
    let base = LoadedBase {
        name: name.into(),
        ..unverified_empty(true)
    };
    TEST_HELD.set(Some(vec![base]));
}

/// Every image the node holds: the default first, then each extra that is not the default.
fn held_bases() -> Vec<LoadedBase> {
    #[cfg(test)]
    if let Some(held) = TEST_HELD.with_borrow(Clone::clone) {
        return held;
    }
    let extra = IMAGES.read().unwrap_or_else(|e| e.into_inner());
    let default = BASE.get();
    default
        .cloned()
        .into_iter()
        .chain(
            extra
                .iter()
                .filter(|e| !default.is_some_and(|d| is_default_digest(d, &e.base)))
                .map(|e| e.base.clone()),
        )
        .collect()
}

/// A skill is accepted when any image the node holds meets it (design 3.1: the agent's own image
/// is checked when the agent is released). With one image or none this is the plain check; when
/// none passes, the refusal is the default image's, which names every held image.
fn check_any_image(
    check: impl Fn(Option<&LoadedBase>) -> Result<(), OrchestratorError>,
) -> Result<(), OrchestratorError> {
    let held = held_bases();
    if held.len() < 2 {
        return check(BASE.get());
    }
    let mut first = None;
    for base in &held {
        match check(Some(base)) {
            Ok(()) => return Ok(()),
            Err(e) => {
                first.get_or_insert(e);
            }
        }
    }
    match first {
        Some(e) => Err(e),
        None => check(BASE.get()),
    }
}

/// The image an agent release writes in when the author named none: the node's `vam/base`
/// image, as a short ref. `None` when the node holds no such image (a node booted on a custom
/// default keeps the version without an image, which boots the node's legacy default).
pub fn standard_base_ref() -> Option<vam_spec::v1::ResourceRef> {
    held_bases()
        .iter()
        .find(|b| b.name.starts_with("vam/base:"))
        .and_then(|b| vam_spec::image_ref::short_to_ref(&b.name).ok())
}

/// The node's own image, for a machine without an agent (team-apps TA-R12): the standard base,
/// as a newly released agent gets it, else the image the node boots by default. Never the
/// recorded legacy default, which is for agent versions released before images. `None` when the
/// node holds no images at all.
pub(crate) fn own_image_ref() -> Option<vam_spec::v1::ResourceRef> {
    standard_base_ref().or_else(|| {
        held_bases()
            .first()
            .and_then(|b| vam_spec::image_ref::short_to_ref(&b.name).ok())
    })
}

/// The image a run of `agent` boots, as a held image's short name (`vam/node:1`).
///
/// An agent version names one in `image_ref`; a version released before images names none and
/// boots the node's legacy default image (the default itself when none was recorded). `None`
/// when the node holds no images at all (no base manifest), so there is nothing to pick. An
/// image the node does not hold is refused, naming what it does hold: a run never falls back to
/// another machine.
pub fn resolve_run_image(
    store: &crate::SqliteWorkflowStore,
    agent: &vam_spec::v1::AgentSpec,
) -> Result<Option<String>, OrchestratorError> {
    let held = held_bases();
    if held.is_empty() {
        return Ok(None);
    }
    let wanted = match agent.image_ref.as_ref() {
        Some(r) => vam_spec::image_ref::ref_to_short(r).ok_or_else(|| {
            OrchestratorError::InvalidContract("the agent's imageRef is not an image ref".into())
        })?,
        None => match store.legacy_default_image()? {
            Some(name) => name,
            None => held[0].name.clone(),
        },
    };
    if held.iter().any(|b| b.name == wanted) {
        return Ok(Some(wanted));
    }
    let names: Vec<&str> = held.iter().map(|b| b.name.as_str()).collect();
    Err(OrchestratorError::Conflict(format!(
        "this agent runs on image {wanted}, which this node no longer holds (it holds: {}); \
         release the agent with an imageRef this node holds, or ask the operator to install {wanted}",
        names.join(", ")
    )))
}

/// The rootfs file of a held image that is an extra found as a folder. `None` for the default
/// image and for an image known only by its manifest (a process node): the caller boots the
/// node's default rootfs path then. `Err` when the node does not hold `name`.
pub fn rootfs_of(name: &str) -> Result<Option<PathBuf>, OrchestratorError> {
    let held = held_bases();
    if !held.iter().any(|b| b.name == name) {
        return Err(OrchestratorError::Conflict(format!(
            "image {name} is not held by this node"
        )));
    }
    if BASE.get().is_some_and(|b| b.name == name) {
        return Ok(None);
    }
    let extra = IMAGES.read().unwrap_or_else(|e| e.into_inner());
    Ok(extra
        .iter()
        .find(|e| e.base.name == name)
        .and_then(|e| e.rootfs.clone()))
}

/// Warnings for a release that drops an agent to the standard base. A version released before
/// images has no `imageRef` and boots the node's legacy default image; if the new version names
/// the standard base (or the release wrote it in) and that is not the legacy default, the
/// author is told which `imageRef` keeps the old machine.
pub fn image_drop_warnings(
    store: &crate::SqliteWorkflowStore,
    previous: Option<&vam_spec::v1::AgentSpec>,
    released: &vam_spec::v1::AgentSpec,
) -> Vec<String> {
    let Some(previous) = previous else {
        return Vec::new();
    };
    if previous.image_ref.is_some() {
        return Vec::new();
    }
    let Some(legacy) = store.legacy_default_image().ok().flatten() else {
        return Vec::new();
    };
    let now = released
        .image_ref
        .as_ref()
        .and_then(vam_spec::image_ref::ref_to_short);
    if legacy.starts_with("vam/base:") || now.as_deref() == Some(legacy.as_str()) {
        return Vec::new();
    }
    let boots = now.unwrap_or_else(|| "the standard base".to_string());
    vec![format!(
        "this version boots {boots}; the previous version named no image and ran on this \
         node's old default image {legacy}. Set imageRef to \"{legacy}\" to keep that machine"
    )]
}

/// Agent release (called while the draft is frozen): the image the agent names must be held by
/// this node and must meet the `requiresRuntime` and interpreters of every skill it pins. An
/// agent that names none gets the standard base written in, so the released version always says
/// which machine it boots. An extending agent with no image of its own inherits its parent's at
/// merge time and is left alone.
pub fn seal_agent_image(
    store: &crate::SqliteWorkflowStore,
    agent: &mut vam_spec::v1::AgentSpec,
    owner_user_id: &str,
) -> Result<(), OrchestratorError> {
    let urn = agent
        .resource_id
        .as_ref()
        .map(|r| r.urn.clone())
        .unwrap_or_default();
    let Some(image_ref) = agent.image_ref.clone() else {
        if agent.extends.is_none() {
            agent.image_ref = standard_base_ref();
        }
        return Ok(());
    };
    let held = held_bases();
    let short = vam_spec::image_ref::ref_to_short(&image_ref).ok_or_else(|| {
        OrchestratorError::InvalidContract(format!("agent {urn}: imageRef is not an image ref"))
    })?;
    let Some(image) = held.iter().find(|b| b.name == short) else {
        let names: Vec<&str> = held.iter().map(|b| b.name.as_str()).collect();
        let have = if names.is_empty() {
            "this node reports no images".to_string()
        } else {
            format!("this node holds: {}", names.join(", "))
        };
        return Err(OrchestratorError::InvalidContract(format!(
            "agent {urn} names image {short}, which this node does not hold; {have}. Set imageRef to one of them"
        )));
    };
    let skills = agent
        .skill_refs
        .iter()
        .chain(
            agent
                .overlay
                .iter()
                .filter_map(|o| o.skills.as_ref())
                .flat_map(|s| s.add.iter()),
        )
        .collect::<Vec<_>>();
    for skill in skills {
        let skill_urn = skill
            .resource_id
            .as_ref()
            .map(|r| r.urn.as_str())
            .unwrap_or("");
        let manifest = match store.get_skill_manifest_any(
            skill_urn,
            skill.version.as_ref(),
            owner_user_id,
            false,
        ) {
            Ok(m) => m,
            Err(OrchestratorError::NotFound(_)) => continue,
            Err(e) => return Err(e),
        };
        check_against(Some(image), &manifest).map_err(|e| match e {
            OrchestratorError::InvalidContract(msg) => OrchestratorError::InvalidContract(format!(
                "agent {urn} runs on image {short}: {msg}. Set imageRef to an image that has it"
            )),
            other => other,
        })?;
    }
    Ok(())
}

/// The check against an explicit base (`None`: the node has no base manifest).
pub fn check_against(
    base: Option<&LoadedBase>,
    manifest: &SkillManifest,
) -> Result<(), OrchestratorError> {
    if manifest.requires_runtime.is_empty() {
        return check_interpreters(base, manifest);
    }
    let urn = manifest
        .resource_id
        .as_ref()
        .map(|r| r.urn.as_str())
        .unwrap_or_default();
    let refuse = |msg: String| Err(OrchestratorError::InvalidContract(msg));
    let mut needs: Vec<(&String, &String)> = manifest.requires_runtime.iter().collect();
    needs.sort();
    for (runtime, raw) in needs {
        let shown = if raw.trim().is_empty() {
            "*"
        } else {
            raw.trim()
        };
        let lead = format!("skill {urn} needs {runtime} {shown}");
        let Some(base) = base else {
            return refuse(format!("{lead}; this node reports no base image"));
        };
        if base.vm_node && !base.verified {
            let name = if base.name.is_empty() {
                "its base".to_string()
            } else {
                format!("base {}", base_label(base))
            };
            return refuse(format!(
                "{lead}; this node's {name} is unverified, so it reports no runtimes"
            ));
        }
        let requirement = parse_requirement(raw)
            .map_err(|e| OrchestratorError::InvalidContract(format!("skill {urn}: {e}")))?;
        match base.runtimes.get(runtime) {
            None => {
                return refuse(format!(
                    "{lead}; this node's base {} has no {runtime}{}",
                    base_label(base),
                    held_note_for(Some(base))
                ))
            }
            Some(have) if !requirement.satisfied_by(have) => {
                return refuse(format!(
                    "{lead}; {} has {runtime} {have}{}",
                    base.name,
                    held_note_for(Some(base))
                ))
            }
            Some(_) => {}
        }
    }
    check_interpreters(base, manifest)
}

/// The base runtime a `localExec` command needs, under the name the base manifest lists it
/// (`scripts/build-rootfs.sh`). These are the interpreters the guest resolves by bare name
/// (`vam-runtime/src/exec.rs`); an absolute path is matched by its file name. Anything else
/// (`/bin/sh`, a binary shipped in the skill) is not a known interpreter and is not checked.
fn interpreter_runtime(command: &str) -> Option<&'static str> {
    match command.rsplit('/').next().unwrap_or(command) {
        "python" | "python3" => Some("python"),
        "bun" => Some("bun"),
        "node" => Some("node"),
        _ => None,
    }
}

/// Refuse a skill with a `localExec` tool whose interpreter the node's base does not have, so
/// it fails at install or release and not at run time (launch audit S3). The standard base has
/// python and bun, the minimal base bun only, and no base has node.
///
/// Only a base the node vouches for is held to this: a verified VM base, or the manifest a
/// process node was given. With no base manifest, or an unverified one, the node does not know
/// what its image holds, so the skill is admitted as before; this keeps nodes booting an image
/// built before base manifests existed working. `requiresRuntime` is stricter (it refuses
/// there) because the author asked for it explicitly.
fn check_interpreters(
    base: Option<&LoadedBase>,
    manifest: &SkillManifest,
) -> Result<(), OrchestratorError> {
    use vam_spec::v1::tool_spec::ExecutionProvider;
    let Some(base) = base else {
        return Ok(());
    };
    if base.vm_node && !base.verified {
        return Ok(());
    }
    let urn = manifest
        .resource_id
        .as_ref()
        .map(|r| r.urn.as_str())
        .unwrap_or_default();
    for tool in &manifest.tools {
        let Some(ExecutionProvider::LocalExec(local)) = &tool.execution_provider else {
            continue;
        };
        let command = local.command.trim();
        let Some(runtime) = interpreter_runtime(command) else {
            continue;
        };
        if !base.runtimes.contains_key(runtime) {
            let has = if base.runtimes.is_empty() {
                "none".to_string()
            } else {
                base.runtimes.keys().cloned().collect::<Vec<_>>().join(", ")
            };
            return Err(OrchestratorError::InvalidContract(format!(
                "skill {urn} tool {} runs {command}; this node's base {} has no {runtime} \
                 (it has: {has}). Use an interpreter the base has, or run the node on a base \
                 that has {runtime}{}",
                tool.name,
                base_label(base),
                held_note_for(Some(base))
            )));
        }
    }
    Ok(())
}

/// Release check for a skill package: the owner's draft, read from the store. A missing draft
/// passes here; the release reports it.
pub fn check_draft_package(
    store: &crate::SqliteWorkflowStore,
    urn: &str,
    owner_user_id: &str,
) -> Result<(), OrchestratorError> {
    check_any_image(|base| check_draft_package_against(base, store, urn, owner_user_id))
}

fn check_draft_package_against(
    base: Option<&LoadedBase>,
    store: &crate::SqliteWorkflowStore,
    urn: &str,
    owner_user_id: &str,
) -> Result<(), OrchestratorError> {
    match store.get_skill_package_for_query_visible(
        urn,
        None,
        SkillChannel::Draft,
        owner_user_id,
        false,
    ) {
        Ok(record) => match record.spec.as_ref() {
            Some(manifest) => check_against(base, manifest),
            None => Ok(()),
        },
        Err(OrchestratorError::NotFound(_)) => Ok(()),
        Err(e) => Err(e),
    }
}

/// Release check for a catalog skill (`PUT /v1/skills`): the owner's draft, read from the store.
pub fn check_draft_skill(
    store: &crate::SqliteWorkflowStore,
    urn: &str,
    owner_user_id: &str,
) -> Result<(), OrchestratorError> {
    check_any_image(|base| check_draft_skill_against(base, store, urn, owner_user_id))
}

fn check_draft_skill_against(
    base: Option<&LoadedBase>,
    store: &crate::SqliteWorkflowStore,
    urn: &str,
    owner_user_id: &str,
) -> Result<(), OrchestratorError> {
    match store.get_skill_visible(urn, owner_user_id) {
        Ok(manifest) => check_against(base, &manifest),
        Err(OrchestratorError::NotFound(_)) => Ok(()),
        Err(e) => Err(e),
    }
}

#[cfg(test)]
mod node_base_tests {
    use super::*;
    use vam_spec::v1::ResourceId;

    const HEX: &str = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";

    fn write_manifest(dir: &Path, name: &str, digest: &str) -> PathBuf {
        let p = dir.join(name);
        std::fs::write(
            &p,
            format!(
                r#"{{"name":"vam/base:2","version":"2.0.0","digest":"{digest}",
                    "runtimes":{{"python":"3.13.5","git":"2.47.3"}}}}"#
            ),
        )
        .expect("write");
        p
    }

    fn no_hash(_: &Path) -> Result<String, OrchestratorError> {
        Err(OrchestratorError::Core("not called".into()))
    }

    #[test]
    fn manifest_beside_the_image() {
        let dir = tempfile::tempdir().expect("dir");
        let rootfs = dir.path().join("rootfs.ext4");
        write_manifest(dir.path(), "rootfs.base.json", &format!("sha256:{HEX}"));
        let base = load(&rootfs, None, true, |_| Ok(HEX.to_string())).expect("base");
        assert!(base.verified && base.vm_node);
        assert_eq!(base.name, "vam/base:2");
        assert_eq!(base.runtimes["python"], "3.13.5");
        assert_eq!(
            sibling_manifest_path(&rootfs).expect("p"),
            dir.path().join("rootfs.base.json")
        );
    }

    #[test]
    fn a_manifest_with_tools_still_reads() {
        // harness-hardening HH-R50: build-rootfs.sh adds `tools`; vamd ignores it.
        let dir = tempfile::tempdir().expect("dir");
        let rootfs = dir.path().join("rootfs.ext4");
        std::fs::write(
            dir.path().join("rootfs.base.json"),
            format!(
                r#"{{"name": "vam/base:2", "version": "2", "digest": "sha256:{HEX}",
                "runtimes": {{"python": "3.13.5"}},
                "tools": {{"vamDoc": "sha256:{HEX}", "vamDocRender": "", "pdfium": "", "vamAsk": "", "vamApp": ""}}}}"#
            ),
        )
        .expect("write");
        let base = load(&rootfs, None, true, |_| Ok(HEX.to_string())).expect("base");
        assert!(base.verified);
        assert_eq!(base.name, "vam/base:2");
        assert_eq!(base.runtimes["python"], "3.13.5");
    }

    #[test]
    fn override_variable_path_wins() {
        let dir = tempfile::tempdir().expect("dir");
        let rootfs = dir.path().join("rootfs.ext4");
        write_manifest(dir.path(), "rootfs.base.json", "sha256:other");
        let over = write_manifest(dir.path(), "elsewhere.json", HEX);
        let base = load(&rootfs, Some(&over), true, |_| Ok(HEX.to_string())).expect("base");
        assert!(base.verified);
    }

    #[test]
    fn digest_forms_compare_equal() {
        assert_eq!(
            normalize_digest(&format!("sha256:{}", HEX.to_uppercase())),
            HEX
        );
        assert_eq!(normalize_digest(HEX), HEX);
        let dir = tempfile::tempdir().expect("dir");
        let rootfs = dir.path().join("r.ext4");
        let over = write_manifest(
            dir.path(),
            "m.json",
            &format!("sha256:{}", HEX.to_uppercase()),
        );
        let base = load(&rootfs, Some(&over), true, |_| Ok(HEX.to_string())).expect("base");
        assert!(base.verified);
    }

    #[test]
    fn the_hash_cache_form_is_a_bare_sha256_of_the_whole_file() {
        // golden's HashCache hashes the whole file and formats it with `{:x}`.
        use sha2::{Digest, Sha256};
        let dir = tempfile::tempdir().expect("dir");
        let img = dir.path().join("rootfs.ext4");
        std::fs::write(&img, b"not really ext4").expect("write");
        let expect = format!("{:x}", Sha256::digest(b"not really ext4"));
        let got = crate::golden::file_sha256(&img).expect("hash");
        assert_eq!(got, expect);
        assert_eq!(got.len(), 64);
        write_manifest(dir.path(), "rootfs.base.json", &format!("sha256:{expect}"));
        let base = load(&img, None, true, crate::golden::file_sha256).expect("base");
        assert!(base.verified);
    }

    #[test]
    fn digest_mismatch_means_no_runtimes() {
        let dir = tempfile::tempdir().expect("dir");
        let rootfs = dir.path().join("rootfs.ext4");
        write_manifest(dir.path(), "rootfs.base.json", &format!("sha256:{HEX}"));
        let base = load(&rootfs, None, true, |_| Ok("f".repeat(64))).expect("base");
        assert!(!base.verified);
        assert!(base.runtimes.is_empty());
        assert_eq!(base.name, "vam/base:2");
    }

    #[test]
    fn missing_or_broken_file_on_a_vm_node_means_no_runtimes() {
        let dir = tempfile::tempdir().expect("dir");
        let rootfs = dir.path().join("rootfs.ext4");
        let base = load(&rootfs, None, true, no_hash).expect("vm node always reports");
        assert!(!base.verified && base.runtimes.is_empty() && base.name.is_empty());
        std::fs::write(dir.path().join("rootfs.base.json"), "{ nope").expect("write");
        let base = load(&rootfs, None, true, no_hash).expect("base");
        assert!(!base.verified && base.runtimes.is_empty());
    }

    #[test]
    fn process_node_reports_the_manifest_it_was_given() {
        let dir = tempfile::tempdir().expect("dir");
        let over = write_manifest(dir.path(), "m.json", "sha256:fixture-not-a-real-digest");
        let base = load(Path::new(""), Some(&over), false, no_hash).expect("base");
        assert!(!base.verified && !base.vm_node);
        assert_eq!(base.runtimes["python"], "3.13.5");
        assert!(load(Path::new(""), None, false, no_hash).is_none());
        let proto = to_proto(&base);
        assert_eq!(proto.name, "vam/base:2");
        assert_eq!(proto.runtimes.len(), 2);
    }

    fn skill(reqs: &[(&str, &str)]) -> SkillManifest {
        SkillManifest {
            resource_id: Some(ResourceId {
                urn: "urn:vam:skill:hub.vam.dev/acme/s".into(),
            }),
            requires_runtime: reqs
                .iter()
                .map(|(k, v)| (k.to_string(), v.to_string()))
                .collect(),
            ..Default::default()
        }
    }

    fn base(vm_node: bool, verified: bool) -> LoadedBase {
        LoadedBase {
            name: "vam/base:2".into(),
            version: "2.0.0".into(),
            digest: format!("sha256:{HEX}"),
            verified,
            vm_node,
            runtimes: [("python", "3.13.5"), ("git", "2.47.3")]
                .iter()
                .map(|(k, v)| (k.to_string(), v.to_string()))
                .collect(),
        }
    }

    #[test]
    fn requires_runtime_missing_runtime_is_named() {
        let err = check_against(Some(&base(true, true)), &skill(&[("java", ">=21")]))
            .expect_err("refused")
            .to_string();
        assert!(
            err.contains("urn:vam:skill:hub.vam.dev/acme/s needs java >=21"),
            "{err}"
        );
        assert!(
            err.contains("vam/base:2 (sha256:0123456789ab) has no java"),
            "{err}"
        );
    }

    #[test]
    fn requires_runtime_version_too_old() {
        let err = check_against(Some(&base(true, true)), &skill(&[("python", ">=3.14")]))
            .expect_err("refused")
            .to_string();
        assert!(
            err.contains("needs python >=3.14; vam/base:2 has python 3.13.5"),
            "{err}"
        );
    }

    #[test]
    fn requires_runtime_satisfied_and_no_field() {
        let b = base(true, true);
        check_against(Some(&b), &skill(&[("python", ">=3.11"), ("git", "*")])).expect("ok");
        check_against(Some(&b), &skill(&[("python", "=3.13")])).expect("ok");
        check_against(Some(&b), &skill(&[])).expect("no field is never affected");
        check_against(None, &skill(&[])).expect("no base, no field");
        let bare = unverified_empty(true);
        check_against(Some(&bare), &skill(&[])).expect("unverified base, no field");
    }

    #[test]
    fn requires_runtime_unverified_vm_base_refuses_any_requirement() {
        let mut b = base(true, false);
        b.runtimes.clear();
        let err = check_against(Some(&b), &skill(&[("git", "*")]))
            .expect_err("refused")
            .to_string();
        assert!(err.contains("unverified"), "{err}");
        let err = check_against(Some(&unverified_empty(true)), &skill(&[("git", "*")]))
            .expect_err("refused")
            .to_string();
        assert!(err.contains("unverified"), "{err}");
    }

    #[test]
    fn requires_runtime_process_node_counts_the_manifest_as_given() {
        check_against(Some(&base(false, false)), &skill(&[("python", ">=3.11")])).expect("ok");
        assert!(check_against(Some(&base(false, false)), &skill(&[("java", ">=21")])).is_err());
    }

    fn skill_running(command: &str) -> SkillManifest {
        let mut s = skill(&[]);
        s.tools = vec![vam_spec::v1::ToolSpec {
            name: "probe".into(),
            execution_provider: Some(vam_spec::v1::tool_spec::ExecutionProvider::LocalExec(
                vam_spec::v1::LocalExecSpec {
                    command: command.into(),
                    entrypoint: "./probe.py".into(),
                    ..Default::default()
                },
            )),
            ..Default::default()
        }];
        s
    }

    #[test]
    fn local_exec_interpreter_the_base_lacks_is_refused() {
        // The test base has python and git, no bun or node.
        let b = base(true, true);
        for command in ["bun", "node", "/usr/local/bin/bun"] {
            let err = check_against(Some(&b), &skill_running(command))
                .expect_err(command)
                .to_string();
            assert!(err.contains(&format!("tool probe runs {command}")), "{err}");
            assert!(err.contains("(it has: git, python)"), "{err}");
        }
        check_against(Some(&b), &skill_running("python3")).expect("python3 is on the base");
        check_against(Some(&b), &skill_running("/bin/sh")).expect("not a known interpreter");
        // A process node holds skills to the manifest it was given.
        assert!(check_against(Some(&base(false, false)), &skill_running("bun")).is_err());
    }

    #[test]
    fn local_exec_minimal_base_has_bun_only() {
        let mut minimal = base(true, true);
        minimal.name = "vam/base:1".into();
        minimal.runtimes = [("bun".to_string(), "1.4.4".to_string())].into();
        check_against(Some(&minimal), &skill_running("bun")).expect("bun");
        let err = check_against(Some(&minimal), &skill_running("python3"))
            .expect_err("no python on the minimal base")
            .to_string();
        assert!(err.contains("has no python (it has: bun)"), "{err}");
    }

    #[test]
    fn local_exec_is_not_checked_without_a_base_the_node_vouches_for() {
        check_against(None, &skill_running("bun")).expect("no manifest: as before");
        check_against(Some(&unverified_empty(true)), &skill_running("python3"))
            .expect("unverified VM base: as before");
    }

    #[test]
    fn requires_runtime_no_base_at_all_refuses() {
        let err = check_against(None, &skill(&[("python", "*")]))
            .expect_err("refused")
            .to_string();
        assert!(err.contains("no base image"), "{err}");
    }

    #[test]
    fn requires_runtime_a_draft_admitted_before_the_check_is_refused_at_release() {
        let store = crate::SqliteWorkflowStore::in_memory().expect("store");
        store.initialize_catalog_schema().expect("schema");
        let mut draft = skill(&[("java", ">=21")]);
        draft.version = Some(vam_spec::v1::Version {
            major: 1,
            ..Default::default()
        });
        draft.description = "needs java".into();
        let owner = crate::users::LOCAL_USER_ID;
        store
            .publish_skill_draft_with_owner(&draft, owner)
            .expect("draft stored without the check");
        let urn = "urn:vam:skill:hub.vam.dev/acme/s";
        let err = check_draft_skill_against(Some(&base(true, true)), &store, urn, owner)
            .expect_err("refused at release")
            .to_string();
        assert!(err.contains("has no java"), "{err}");
        // A node whose base has java passes, and a missing draft is left to the release.
        let mut with_java = base(true, true);
        with_java.runtimes.insert("java".into(), "21.0.2".into());
        check_draft_skill_against(Some(&with_java), &store, urn, owner).expect("ok");
        check_draft_skill_against(
            Some(&base(true, true)),
            &store,
            "urn:vam:skill:hub.vam.dev/acme/none",
            owner,
        )
        .expect("no draft is the release's error");
        check_draft_package_against(Some(&base(true, true)), &store, urn, owner)
            .expect("no package draft");
    }

    #[test]
    fn a_build_in_progress_is_reported_until_cleared() {
        set_build_state("zz/test-build:1", "1.0.0", "building");
        let r = report_images();
        let b = r
            .iter()
            .find(|i| i.name == "zz/test-build:1")
            .expect("listed");
        assert_eq!(b.state, "building");
        set_build_state("zz/test-build:1", "1.0.0", "failed");
        assert_eq!(
            report_images()
                .iter()
                .filter(|i| i.name == "zz/test-build:1")
                .count(),
            1
        );
        clear_build_state("zz/test-build:1");
        assert!(!report_images().iter().any(|i| i.name == "zz/test-build:1"));
    }

    fn held(name: &str, digest: &str, runtimes: &[(&str, &str)], state: ImageState) -> HeldImage {
        HeldImage {
            base: LoadedBase {
                name: name.to_string(),
                version: "1".to_string(),
                digest: digest.to_string(),
                verified: state == ImageState::Ready,
                vm_node: true,
                runtimes: runtimes
                    .iter()
                    .map(|(k, v)| (k.to_string(), v.to_string()))
                    .collect(),
            },
            state,
            rootfs: None,
        }
    }

    #[test]
    fn a_process_node_reports_each_manifest_in_the_images_dir() {
        let dir = tempfile::tempdir().expect("dir");
        std::fs::write(
            dir.path().join("vam-node-1.json"),
            r#"{"name":"vam/node:1","version":"1","digest":"sha256:aa","runtimes":{"node":"24.1.0"}}"#,
        )
        .expect("write");
        std::fs::write(dir.path().join("broken.json"), "not json").expect("write");
        let (held, to_hash) = scan_images(dir.path(), false);
        assert_eq!(held.len(), 1);
        assert!(to_hash.is_empty());
        assert_eq!(held[0].state, ImageState::Ready);
        assert_eq!(held[0].base.runtimes["node"], "24.1.0");
    }

    #[test]
    fn a_vm_image_is_listed_verifying_and_queued_for_hashing() {
        let dir = tempfile::tempdir().expect("dir");
        let img = dir.path().join("vam-python@1");
        std::fs::create_dir(&img).expect("dir");
        std::fs::write(img.join("rootfs.ext4"), b"x").expect("write");
        std::fs::write(
            img.join("rootfs.base.json"),
            r#"{"name":"vam/python:1","version":"1","digest":"sha256:bb","runtimes":{"python":"3.13.5"}}"#,
        )
        .expect("write");
        // A manifest with no image beside it is unverified and reports no runtimes.
        std::fs::write(
            dir.path().join("lonely.json"),
            r#"{"name":"vam/node:1","version":"1","digest":"sha256:cc","runtimes":{"node":"24"}}"#,
        )
        .expect("write");
        let (held, to_hash) = scan_images(dir.path(), true);
        assert_eq!(held.len(), 2);
        assert_eq!(to_hash.len(), 1);
        let python = held
            .iter()
            .find(|h| h.base.name == "vam/python:1")
            .expect("py");
        assert_eq!(python.state, ImageState::Verifying);
        let node = held
            .iter()
            .find(|h| h.base.name == "vam/node:1")
            .expect("node");
        assert_eq!(node.state, ImageState::Unverified);
        assert!(node.base.runtimes.is_empty());
    }

    #[test]
    fn the_default_comes_first_and_an_image_with_its_digest_is_not_listed_twice() {
        let default = held(
            "vam/base:2",
            HEX,
            &[("python", "3.13.5")],
            ImageState::Ready,
        )
        .base;
        let extra = vec![
            held(
                "vam/base:2-copy",
                &format!("sha256:{HEX}"),
                &[],
                ImageState::Ready,
            ),
            held(
                "vam/node:1",
                "sha256:dd",
                &[("node", "24.1.0")],
                ImageState::Ready,
            ),
        ];
        let images = images_of(Some(&default), &extra);
        let names: Vec<&str> = images.iter().map(|i| i.name.as_str()).collect();
        assert_eq!(names, ["vam/base:2", "vam/node:1"]);
        assert!(images[0].default && !images[1].default);
    }

    #[test]
    fn the_refusal_note_names_every_image_and_stays_empty_for_one() {
        let default = held(
            "vam/base:2",
            HEX,
            &[("python", "3.13.5")],
            ImageState::Ready,
        )
        .base;
        assert_eq!(held_images_note(Some(&default), &[]), "");
        let extra = vec![held(
            "vam/node:1",
            "sha256:dd",
            &[("node", "24.1.0")],
            ImageState::Ready,
        )];
        let note = held_images_note(Some(&default), &extra);
        assert!(note.contains("vam/base:2 (the default; every run boots it): python 3.13.5"));
        assert!(note.contains("vam/node:1: node 24.1.0"));
    }
}

#[cfg(test)]
mod image_drop_tests {
    use super::*;
    use vam_spec::image_ref::short_to_ref;
    use vam_spec::v1::AgentSpec;

    fn agent(image: Option<&str>) -> AgentSpec {
        AgentSpec {
            image_ref: image.map(|i| short_to_ref(i).unwrap()),
            ..Default::default()
        }
    }

    #[test]
    fn dropping_from_the_legacy_default_to_the_base_warns_once() {
        let store = crate::SqliteWorkflowStore::in_memory().expect("store");
        store.initialize_operator_allowed_models_schema().unwrap();
        store.record_legacy_default_image("vam/node:1").unwrap();
        let w = image_drop_warnings(&store, Some(&agent(None)), &agent(Some("vam/base:2")));
        assert_eq!(w.len(), 1);
        assert!(
            w[0].contains("vam/node:1") && w[0].contains("vam/base:2"),
            "{w:?}"
        );
        // The new version keeps the old machine: no warning.
        assert!(
            image_drop_warnings(&store, Some(&agent(None)), &agent(Some("vam/node:1"))).is_empty()
        );
        // The previous version already named an image, and a first release has no previous.
        assert!(image_drop_warnings(
            &store,
            Some(&agent(Some("vam/base:2"))),
            &agent(Some("vam/base:2"))
        )
        .is_empty());
        assert!(image_drop_warnings(&store, None, &agent(Some("vam/base:2"))).is_empty());
    }

    #[test]
    fn a_node_whose_default_was_the_base_never_warns() {
        let store = crate::SqliteWorkflowStore::in_memory().expect("store");
        store.initialize_operator_allowed_models_schema().unwrap();
        store.record_legacy_default_image("vam/base:2").unwrap();
        assert!(
            image_drop_warnings(&store, Some(&agent(None)), &agent(Some("vam/base:2"))).is_empty()
        );
    }
}
