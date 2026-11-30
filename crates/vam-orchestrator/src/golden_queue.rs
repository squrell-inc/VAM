//! The background bake queue for the other images a node holds (VAM image I1a, W5).
//!
//! The default image bakes at startup, before "Ready", as it always did. Every other image the
//! node holds (`VAMD_IMAGES_DIR`) is baked here, one at a time, after "Ready": a throwaway VM
//! with no network device, at the default size. For now runs boot only the default image, so a
//! bake is a warm cache and the proof that a new image boots; choosing an image per agent is I2.
//!
//! The queue never bakes while the node is at its session cap, keeps the golden directory under
//! `VAMD_GOLDEN_MAX_BYTES`, and never evicts the default image's key or a key it is baking.
//! A failed bake is not retried until the next node start. `VAMD_GOLDEN_BACKGROUND=off` turns
//! the queue off.

use std::collections::{HashMap, HashSet};
use std::future::Future;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::{Arc, LazyLock, RwLock};
use std::time::Duration;

use crate::error::OrchestratorError;
use crate::golden;
use crate::node_base::BakeCandidate;
use crate::VmmFactory;

/// `VAMD_GOLDEN_MAX_BYTES`: the disk the golden snapshots may use, in allocated bytes.
pub const BUDGET_ENV: &str = "VAMD_GOLDEN_MAX_BYTES";
/// 8 GiB: about 14 snapshots at today's 512 MiB VM size.
pub const DEFAULT_BUDGET_BYTES: u64 = 8 * 1024 * 1024 * 1024;
/// `VAMD_GOLDEN_BACKGROUND=off` stops the queue.
pub const BACKGROUND_ENV: &str = "VAMD_GOLDEN_BACKGROUND";
/// The node's session cap (`GET /v1/node` `maxSessions`). A bake waits while the node is at it.
pub const SESSION_CAP: usize = 64;

/// What one more snapshot is expected to take: the VM's memory plus the disk and state files.
fn estimate_bytes() -> u64 {
    (golden::GOLDEN_MEM_MIB as u64 + 64) * 1024 * 1024
}

/// Where an image's golden snapshot stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GoldenState {
    Queued,
    Baking,
    Baked,
    Failed,
    /// A snapshot that was there was removed to make room under the budget.
    Evicted,
    /// A snapshot would not fit under the budget, even after removing everything removable.
    OverBudget,
}

impl GoldenState {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Queued => "queued",
            Self::Baking => "baking",
            Self::Baked => "baked",
            Self::Failed => "failed",
            Self::Evicted => "evicted",
            Self::OverBudget => "over_budget",
        }
    }
}

/// Image name to state. Written by the queue, read by `GET /v1/node`.
static STATES: LazyLock<RwLock<HashMap<String, GoldenState>>> =
    LazyLock::new(|| RwLock::new(HashMap::new()));

fn set_state(name: &str, state: GoldenState) {
    STATES
        .write()
        .unwrap_or_else(|e| e.into_inner())
        .insert(name.to_string(), state);
}

/// The state of `name`'s golden snapshot, or `None` when the node bakes none for it.
pub fn state_of(name: &str) -> Option<String> {
    STATES
        .read()
        .unwrap_or_else(|e| e.into_inner())
        .get(name)
        .map(|s| s.as_str().to_string())
}

/// `VAMD_GOLDEN_MAX_BYTES` when it is a positive integer, else the default.
pub fn max_bytes_from(value: Option<&str>) -> u64 {
    value
        .and_then(|v| v.trim().parse::<u64>().ok())
        .filter(|n| *n > 0)
        .unwrap_or(DEFAULT_BUDGET_BYTES)
}

/// False for `off`, `0`, `false` or `no`.
pub fn background_enabled(value: Option<&str>) -> bool {
    !matches!(
        value.map(|v| v.trim().to_ascii_lowercase()).as_deref(),
        Some("off" | "0" | "false" | "no")
    )
}

pub type BakeFuture = Pin<Box<dyn Future<Output = Result<String, OrchestratorError>> + Send>>;

/// What one pass over the candidates needs. Closures stand in for the VMM and the node so
/// that the queue's rules can be tested without either.
pub struct Ctx<'a> {
    pub drive9_root: &'a Path,
    pub max_bytes: u64,
    /// What one more snapshot is expected to take.
    pub estimate_bytes: u64,
    pub default_key: Option<String>,
    pub held_rootfs_hashes: HashSet<String>,
    /// The golden key of a rootfs at the default size.
    pub key_of: &'a (dyn Fn(&Path) -> Result<String, OrchestratorError> + Sync),
    /// Boots the image and snapshots it; returns the key.
    pub bake: &'a (dyn Fn(PathBuf) -> BakeFuture + Sync),
    /// True while the node is at its session cap.
    pub busy: &'a (dyn Fn() -> bool + Sync),
    /// How long to wait between looks at `busy`.
    pub poll: Duration,
}

/// Works through `candidates` in order, one at a time.
pub async fn process(ctx: &Ctx<'_>, candidates: &[BakeCandidate]) {
    let golden_base = golden::golden_root(ctx.drive9_root);
    for c in candidates {
        set_state(&c.name, GoldenState::Queued);
    }
    // Which image each key this pass knows belongs to, so an eviction can say whose it was.
    let mut owner: HashMap<String, String> = HashMap::new();
    for c in candidates {
        while (ctx.busy)() {
            tokio::time::sleep(ctx.poll).await;
        }
        let key = match (ctx.key_of)(&c.rootfs) {
            Ok(k) => k,
            Err(e) => {
                tracing::warn!(image = %c.name, "golden bake skipped, no key: {e}");
                set_state(&c.name, GoldenState::Failed);
                continue;
            }
        };
        owner.insert(key.clone(), c.name.clone());
        if golden::golden_ready(ctx.drive9_root, &key) {
            set_state(&c.name, GoldenState::Baked);
            continue;
        }
        let mut keep: HashSet<String> = ctx.default_key.iter().cloned().collect();
        keep.extend(golden::leased_keys());
        keep.extend(pinned_keys());
        keep.insert(key.clone());
        let room = ctx.max_bytes.saturating_sub(ctx.estimate_bytes);
        let report =
            golden::evict_golden_to_budget(&golden_base, room, &keep, &ctx.held_rootfs_hashes);
        mark_evicted(&owner, &report.removed);
        if report.bytes_after > room {
            tracing::warn!(
                image = %c.name,
                used = report.bytes_after,
                budget = ctx.max_bytes,
                "golden snapshot does not fit under the budget; not baked"
            );
            set_state(&c.name, GoldenState::OverBudget);
            continue;
        }
        set_state(&c.name, GoldenState::Baking);
        match (ctx.bake)(c.rootfs.clone()).await {
            Ok(_) => {
                tracing::info!(image = %c.name, key = %key, "golden snapshot baked");
                set_state(&c.name, GoldenState::Baked);
            }
            Err(e) => {
                tracing::warn!(image = %c.name, "golden bake failed: {e}");
                set_state(&c.name, GoldenState::Failed);
            }
        }
        let report = golden::evict_golden_to_budget(
            &golden_base,
            ctx.max_bytes,
            &keep,
            &ctx.held_rootfs_hashes,
        );
        mark_evicted(&owner, &report.removed);
    }
}

// ---- Snapshots a run asks for (VAM image I2) ----
//
// A run picks its image and VM size, so the snapshot it wants may not be the default image at
// the default size. `want` asks the queue to bake one: at agent release, and when a run finds
// none (its first run boots cold, never waits, and the next one restores). A key a want names is
// pinned: eviction removes it last of all, and when pinned keys alone fill the budget the bake is
// reported `over_budget` and not retried, instead of thrashing.

/// A snapshot to bake: an image the node holds, at a VM size.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Want {
    pub name: String,
    pub vcpu: u8,
    pub mem_mib: usize,
}

impl Want {
    /// The key `GET /v1/node` and the state map use: the plain image name at the default size.
    pub fn label(&self) -> String {
        if self.vcpu == golden::GOLDEN_VCPU && self.mem_mib == golden::GOLDEN_MEM_MIB {
            self.name.clone()
        } else {
            format!("{}@{}x{}", self.name, self.vcpu, self.mem_mib)
        }
    }
}

static WANTS: LazyLock<std::sync::Mutex<Vec<Want>>> =
    LazyLock::new(|| std::sync::Mutex::new(Vec::new()));
static WANT_SIGNAL: LazyLock<tokio::sync::Notify> = LazyLock::new(tokio::sync::Notify::new);
static PINNED: LazyLock<std::sync::Mutex<HashSet<String>>> =
    LazyLock::new(|| std::sync::Mutex::new(HashSet::new()));

/// Keys a want has named since this node started.
pub fn pinned_keys() -> HashSet<String> {
    PINNED.lock().unwrap_or_else(|e| e.into_inner()).clone()
}

/// Ask the queue to bake this snapshot in the background. Cheap and safe to call on every run:
/// a want already waiting is not added twice.
pub fn want(name: &str, vcpu: u8, mem_mib: usize) {
    let w = Want {
        name: name.to_string(),
        vcpu,
        mem_mib,
    };
    let mut wants = WANTS.lock().unwrap_or_else(|e| e.into_inner());
    if !wants.contains(&w) {
        wants.push(w);
        WANT_SIGNAL.notify_one();
    }
}

fn take_wants() -> Vec<Want> {
    std::mem::take(&mut *WANTS.lock().unwrap_or_else(|e| e.into_inner()))
}

/// What one pass over wants needs; closures stand in for the node and the VMM in tests.
pub struct WantCtx<'a> {
    pub drive9_root: &'a Path,
    pub max_bytes: u64,
    pub default_key: Option<String>,
    pub held_rootfs_hashes: HashSet<String>,
    /// The golden key of an image at a size.
    pub key_of: &'a (dyn Fn(&Want) -> Result<String, OrchestratorError> + Sync),
    pub bake: &'a (dyn Fn(Want) -> BakeFuture + Sync),
    pub busy: &'a (dyn Fn() -> bool + Sync),
    pub poll: Duration,
}

/// Bakes each wanted snapshot that is missing, one at a time.
pub async fn process_wants(ctx: &WantCtx<'_>, wants: &[Want]) {
    let golden_base = golden::golden_root(ctx.drive9_root);
    for w in wants {
        while (ctx.busy)() {
            tokio::time::sleep(ctx.poll).await;
        }
        let key = match (ctx.key_of)(w) {
            Ok(k) => k,
            Err(e) => {
                tracing::warn!(image = %w.label(), "golden bake skipped, no key: {e}");
                set_state(&w.label(), GoldenState::Failed);
                continue;
            }
        };
        PINNED
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(key.clone());
        if golden::golden_ready(ctx.drive9_root, &key) {
            set_state(&w.label(), GoldenState::Baked);
            continue;
        }
        let mut keep: HashSet<String> = ctx.default_key.iter().cloned().collect();
        keep.extend(golden::leased_keys());
        keep.extend(pinned_keys());
        let estimate = (w.mem_mib as u64 + 64) * 1024 * 1024;
        let room = ctx.max_bytes.saturating_sub(estimate);
        let report =
            golden::evict_golden_to_budget(&golden_base, room, &keep, &ctx.held_rootfs_hashes);
        if report.bytes_after > room {
            tracing::warn!(
                image = %w.label(),
                used = report.bytes_after,
                budget = ctx.max_bytes,
                "pinned golden snapshots fill the budget; not baked"
            );
            set_state(&w.label(), GoldenState::OverBudget);
            continue;
        }
        set_state(&w.label(), GoldenState::Baking);
        match (ctx.bake)(w.clone()).await {
            Ok(_) => {
                tracing::info!(image = %w.label(), key = %key, "golden snapshot baked");
                set_state(&w.label(), GoldenState::Baked);
            }
            Err(e) => {
                tracing::warn!(image = %w.label(), "golden bake failed: {e}");
                set_state(&w.label(), GoldenState::Failed);
            }
        }
    }
}

fn mark_evicted(owner: &HashMap<String, String>, removed: &[String]) {
    for key in removed {
        if let Some(name) = owner.get(key) {
            set_state(name, GoldenState::Evicted);
        }
    }
}

/// Starts after "Ready". Records the default image's state, waits for the other images to
/// finish verifying, then bakes each, then serves `want`s for as long as the node runs. Returns
/// at once when snapshots or background bakes are off.
pub async fn run(
    vmm_factory: VmmFactory,
    drive9_root: PathBuf,
    busy: Arc<dyn Fn() -> bool + Send + Sync>,
) {
    if !golden::snapshot_restore_enabled() {
        return;
    }
    let default_key = golden::default_golden_key();
    if let (Some(base), Some(key)) = (crate::node_base::report(), &default_key) {
        if golden::golden_ready(&drive9_root, key) {
            set_state(&base.name, GoldenState::Baked);
        }
    }
    if !background_enabled(std::env::var(BACKGROUND_ENV).ok().as_deref()) {
        tracing::info!("background golden bakes are off ({BACKGROUND_ENV})");
        return;
    }
    // Hashing a large image takes a while, off the startup path.
    let mut waited = Duration::ZERO;
    let candidates = loop {
        let (verifying, candidates) = crate::node_base::bake_candidates();
        if !verifying || waited >= Duration::from_secs(3600) {
            break candidates;
        }
        tokio::time::sleep(Duration::from_secs(2)).await;
        waited += Duration::from_secs(2);
    };
    let budget = max_bytes_from(std::env::var(BUDGET_ENV).ok().as_deref());
    if !candidates.is_empty() {
        let key_of = |rootfs: &Path| {
            golden::golden_key_for(rootfs, golden::GOLDEN_VCPU, golden::GOLDEN_MEM_MIB)
        };
        let bake_root = drive9_root.clone();
        let bake_factory = vmm_factory.clone();
        let bake = move |rootfs: PathBuf| -> BakeFuture {
            let factory = bake_factory.clone();
            let root = bake_root.clone();
            Box::pin(async move {
                golden::bake_golden_for(
                    factory,
                    &root,
                    &rootfs,
                    golden::GOLDEN_VCPU,
                    golden::GOLDEN_MEM_MIB,
                )
                .await
            })
        };
        let busy_fn = {
            let busy = busy.clone();
            move || busy()
        };
        let ctx = Ctx {
            drive9_root: &drive9_root,
            max_bytes: budget,
            estimate_bytes: estimate_bytes(),
            default_key: default_key.clone(),
            held_rootfs_hashes: crate::node_base::held_rootfs_hashes(),
            key_of: &key_of,
            bake: &bake,
            busy: &busy_fn,
            poll: Duration::from_secs(5),
        };
        process(&ctx, &candidates).await;
    }
    // Then serve wants for as long as the node runs.
    loop {
        let _ = tokio::time::timeout(Duration::from_secs(30), WANT_SIGNAL.notified()).await;
        let wants = take_wants();
        if wants.is_empty() {
            continue;
        }
        let key_of = |w: &Want| -> Result<String, OrchestratorError> {
            let rootfs =
                crate::node_base::rootfs_of(&w.name)?.unwrap_or_else(golden::resolve_rootfs_path);
            golden::golden_key_for(&rootfs, w.vcpu, w.mem_mib)
        };
        let bake_root = drive9_root.clone();
        let bake_factory = vmm_factory.clone();
        let bake = move |w: Want| -> BakeFuture {
            let factory = bake_factory.clone();
            let root = bake_root.clone();
            Box::pin(async move {
                let rootfs = crate::node_base::rootfs_of(&w.name)?
                    .unwrap_or_else(golden::resolve_rootfs_path);
                golden::bake_golden_for(factory, &root, &rootfs, w.vcpu, w.mem_mib).await
            })
        };
        let busy_fn = {
            let busy = busy.clone();
            move || busy()
        };
        let ctx = WantCtx {
            drive9_root: &drive9_root,
            max_bytes: budget,
            default_key: default_key.clone(),
            held_rootfs_hashes: crate::node_base::held_rootfs_hashes(),
            key_of: &key_of,
            bake: &bake,
            busy: &busy_fn,
            poll: Duration::from_secs(5),
        };
        process_wants(&ctx, &wants).await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    fn candidate(name: &str, root: &Path) -> BakeCandidate {
        BakeCandidate {
            name: name.to_string(),
            rootfs: root.join(format!("{name}.ext4")),
            rootfs_hash: format!("hash-{name}"),
        }
    }

    /// A complete snapshot directory for `key`, `kib` KiB of real data.
    fn write_snapshot(drive9: &Path, key: &str, rootfs_hash: &str, kib: usize) {
        let dir = golden::golden_root(drive9).join(key);
        std::fs::create_dir_all(&dir).unwrap();
        for f in ["vm_state.bin", "vm_mem.bin", "disk.ext4"] {
            std::fs::write(dir.join(f), vec![7u8; kib * 1024 / 3]).unwrap();
        }
        let meta = golden::GoldenKeyMeta {
            key: key.to_string(),
            kernel_hash: "k".into(),
            rootfs_hash: rootfs_hash.to_string(),
            vcpu_count: 2,
            mem_mib: 512,
            guest_cid: 3,
        };
        std::fs::write(dir.join("key.json"), serde_json::to_string(&meta).unwrap()).unwrap();
    }

    struct Rig {
        dir: tempfile::TempDir,
        baked: Arc<std::sync::Mutex<Vec<String>>>,
    }

    fn rig() -> Rig {
        Rig {
            dir: tempfile::tempdir().unwrap(),
            baked: Arc::new(std::sync::Mutex::new(Vec::new())),
        }
    }

    /// Runs the queue with a baker that writes a `kib` KiB snapshot and fails for any rootfs
    /// whose name contains "bad".
    async fn run_queue(
        rig: &Rig,
        names: &[&str],
        max_bytes: u64,
        estimate: u64,
        default_key: Option<&str>,
        busy: &(dyn Fn() -> bool + Sync),
    ) {
        let root = rig.dir.path().to_path_buf();
        let key_of = |p: &Path| -> Result<String, OrchestratorError> {
            Ok(format!("key-{}", p.file_stem().unwrap().to_string_lossy()))
        };
        let baked = rig.baked.clone();
        let bake_root = root.clone();
        let bake = move |rootfs: PathBuf| -> BakeFuture {
            let baked = baked.clone();
            let root = bake_root.clone();
            Box::pin(async move {
                let stem = rootfs.file_stem().unwrap().to_string_lossy().to_string();
                if stem.contains("bad") {
                    return Err(OrchestratorError::Core("boom".into()));
                }
                baked.lock().unwrap().push(stem.clone());
                write_snapshot(&root, &format!("key-{stem}"), &format!("hash-{stem}"), 300);
                Ok(format!("key-{stem}"))
            })
        };
        let candidates: Vec<BakeCandidate> =
            names.iter().map(|n| candidate(n, rig.dir.path())).collect();
        let held: HashSet<String> = names.iter().map(|n| format!("hash-{n}")).collect();
        let ctx = Ctx {
            drive9_root: &root,
            max_bytes,
            estimate_bytes: estimate,
            default_key: default_key.map(str::to_string),
            held_rootfs_hashes: held,
            key_of: &key_of,
            bake: &bake,
            busy,
            poll: Duration::from_millis(1),
        };
        process(&ctx, &candidates).await;
    }

    #[test]
    fn the_budget_and_the_off_switch_read_their_variables() {
        assert_eq!(max_bytes_from(None), DEFAULT_BUDGET_BYTES);
        assert_eq!(max_bytes_from(Some("1048576")), 1_048_576);
        assert_eq!(max_bytes_from(Some("0")), DEFAULT_BUDGET_BYTES);
        assert_eq!(max_bytes_from(Some("lots")), DEFAULT_BUDGET_BYTES);
        assert!(background_enabled(None));
        assert!(background_enabled(Some("on")));
        for off in ["off", "OFF", "0", "false", "no"] {
            assert!(!background_enabled(Some(off)), "{off}");
        }
    }

    #[tokio::test]
    async fn images_bake_one_at_a_time_in_order_and_show_baked() {
        let rig = rig();
        run_queue(&rig, &["q1-a", "q1-b"], 1 << 30, 1 << 20, None, &|| false).await;
        assert_eq!(*rig.baked.lock().unwrap(), ["q1-a", "q1-b"]);
        assert_eq!(state_of("q1-a").as_deref(), Some("baked"));
        assert_eq!(state_of("q1-b").as_deref(), Some("baked"));
    }

    #[tokio::test]
    async fn a_failed_bake_shows_failed_and_the_next_image_still_bakes() {
        let rig = rig();
        run_queue(&rig, &["q2-bad", "q2-ok"], 1 << 30, 1 << 20, None, &|| {
            false
        })
        .await;
        assert_eq!(state_of("q2-bad").as_deref(), Some("failed"));
        assert_eq!(state_of("q2-ok").as_deref(), Some("baked"));
        assert_eq!(*rig.baked.lock().unwrap(), ["q2-ok"]);
    }

    #[tokio::test]
    async fn a_bake_waits_while_the_node_is_at_its_cap() {
        let rig = rig();
        let looks = AtomicUsize::new(0);
        let busy = || looks.fetch_add(1, Ordering::SeqCst) < 3;
        run_queue(&rig, &["q3-a"], 1 << 30, 1 << 20, None, &busy).await;
        assert!(looks.load(Ordering::SeqCst) >= 4);
        assert_eq!(state_of("q3-a").as_deref(), Some("baked"));
    }

    #[tokio::test]
    async fn an_image_that_cannot_fit_is_over_budget_and_the_default_key_stays() {
        let rig = rig();
        // The default's snapshot alone uses the whole budget.
        write_snapshot(rig.dir.path(), "default-key", "hash-default", 300);
        let used = golden::golden_bytes(&golden::golden_root(rig.dir.path()));
        run_queue(&rig, &["q4-a"], used, 1 << 20, Some("default-key"), &|| {
            false
        })
        .await;
        assert_eq!(state_of("q4-a").as_deref(), Some("over_budget"));
        assert!(rig.baked.lock().unwrap().is_empty());
        assert!(golden::golden_ready(rig.dir.path(), "default-key"));
    }

    #[tokio::test]
    async fn making_room_removes_leftovers_first_and_marks_an_evicted_image() {
        let rig = rig();
        write_snapshot(rig.dir.path(), "default-key", "hash-default", 300);
        // A leftover of a rootfs the node no longer holds.
        write_snapshot(rig.dir.path(), "leftover", "hash-gone", 300);
        let one = golden::golden_bytes(&golden::golden_root(rig.dir.path())) / 2;
        // Room for the default and one more snapshot only.
        run_queue(
            &rig,
            &["q5-a"],
            one * 2 + one / 2,
            one / 2,
            Some("default-key"),
            &|| false,
        )
        .await;
        assert_eq!(state_of("q5-a").as_deref(), Some("baked"));
        assert!(!golden::golden_ready(rig.dir.path(), "leftover"));
        assert!(golden::golden_ready(rig.dir.path(), "default-key"));
    }

    async fn run_wants(rig: &Rig, wants: &[Want], max_bytes: u64, default_key: Option<&str>) {
        let root = rig.dir.path().to_path_buf();
        let key_of = |w: &Want| -> Result<String, OrchestratorError> {
            Ok(format!(
                "wkey-{}-{}x{}",
                w.name.replace('/', "_"),
                w.vcpu,
                w.mem_mib
            ))
        };
        let baked = rig.baked.clone();
        let bake_root = root.clone();
        let bake = move |w: Want| -> BakeFuture {
            let baked = baked.clone();
            let root = bake_root.clone();
            Box::pin(async move {
                let key = format!("wkey-{}-{}x{}", w.name.replace('/', "_"), w.vcpu, w.mem_mib);
                baked.lock().unwrap().push(key.clone());
                write_snapshot(&root, &key, &format!("hash-{}", w.name), 300);
                Ok(key)
            })
        };
        let held: HashSet<String> = wants.iter().map(|w| format!("hash-{}", w.name)).collect();
        let ctx = WantCtx {
            drive9_root: &root,
            max_bytes,
            default_key: default_key.map(str::to_string),
            held_rootfs_hashes: held,
            key_of: &key_of,
            bake: &bake,
            busy: &|| false,
            poll: Duration::from_millis(1),
        };
        process_wants(&ctx, wants).await;
    }

    #[tokio::test]
    async fn a_wanted_size_bakes_once_and_shows_under_its_own_label() {
        let rig = rig();
        let w = Want {
            name: "w1/img".into(),
            vcpu: 2,
            mem_mib: 1024,
        };
        run_wants(&rig, &[w.clone(), w.clone()], 1 << 30, None).await;
        assert_eq!(rig.baked.lock().unwrap().len(), 1);
        assert_eq!(state_of("w1/img@2x1024").as_deref(), Some("baked"));
        assert_eq!(w.label(), "w1/img@2x1024");
        let d = Want {
            name: "w1/img".into(),
            vcpu: golden::GOLDEN_VCPU,
            mem_mib: golden::GOLDEN_MEM_MIB,
        };
        assert_eq!(d.label(), "w1/img");
    }

    #[tokio::test]
    async fn a_leased_snapshot_survives_a_bake_that_needs_room() {
        let rig = rig();
        write_snapshot(rig.dir.path(), "leased-key", "hash-w2-old", 300);
        let _lease = golden::lease("leased-key");
        let one = golden::golden_bytes(&golden::golden_root(rig.dir.path()));
        // Room for the leased snapshot and one more, nothing else.
        let w = Want {
            name: "w2/new".into(),
            vcpu: 2,
            mem_mib: 512,
        };
        run_wants(&rig, &[w], one + (576 << 20), None).await;
        assert!(golden::golden_ready(rig.dir.path(), "leased-key"));
    }

    #[tokio::test]
    async fn pinned_snapshots_that_fill_the_budget_report_over_budget_and_are_kept() {
        let rig = rig();
        let a = Want {
            name: "w3/a".into(),
            vcpu: 2,
            mem_mib: 512,
        };
        let b = Want {
            name: "w3/b".into(),
            vcpu: 2,
            mem_mib: 512,
        };
        // The budget holds one snapshot: the first want bakes, the second finds it pinned.
        let one_snapshot = 3 * (300 * 1024 / 3) as u64 + (576u64 << 20);
        run_wants(&rig, std::slice::from_ref(&a), one_snapshot, None).await;
        run_wants(&rig, std::slice::from_ref(&b), one_snapshot, None).await;
        assert_eq!(state_of("w3/a").as_deref(), Some("baked"));
        assert_eq!(state_of("w3/b").as_deref(), Some("over_budget"));
        assert!(golden::golden_ready(rig.dir.path(), "wkey-w3_a-2x512"));
    }
}
