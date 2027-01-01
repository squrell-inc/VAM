use crate::error::OrchestratorError;
use crate::timing::{mark_shared, merge_shared, set_kernel_shared, SharedPhaseTimer};
use crate::workflow::SqliteWorkflowStore;
use std::sync::Arc;
use tokio::sync::{mpsc, oneshot};

/// Lease generation a golden-restored guest is fenced to; the session row is stamped to match.
const RESTORE_LEASE_GENERATION: i64 = 2;
use vam_core::CidAllocator;
use vam_network::{
    KernelNetAdapter, LinuxKernelNetAdapter, MockKernelAdapter, NetResourcePool, NetworkMode,
    TapLeaseOutcome,
};

use crate::VmmFactory;

#[derive(Debug, Clone, Copy, serde::Serialize, serde::Deserialize, PartialEq, Eq)]
pub enum SnapshotKind {
    Cold,
    Warm,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct SnapshotMetadata {
    pub snapshot_id: String,
    pub session_id: String,
    pub workspace_id: String,
    pub parent_snapshot_id: Option<String>,
    pub kind: SnapshotKind,
    pub drive9_manifest_hash: String,
    pub guest_cid: Option<u32>,
    pub tap_name: Option<String>,
    pub netns: Option<String>,
    pub fc_version: Option<String>,
    pub created_at: i64,
}

fn release_session_cid(cid_allocator: &CidAllocator, cid: u32, allocated: bool) {
    if allocated {
        cid_allocator.release(cid);
    }
}

/// A handle on the running VMM `pid` of session VM `vm_id`, built by the
/// configured factory (so a process-guest node never reaches Firecracker code)
/// and then adopted. An adopted Firecracker VMM keeps the node's jailer setting: a
/// jailed VM's teardown also removes its jail directory.
pub(crate) fn adopted_vmm(
    vmm_factory: &VmmFactory,
    vm_id: &str,
    cid: u32,
    pid: u32,
) -> Box<dyn vam_core::Vmm> {
    let mut vmm = vmm_factory(vm_id, cid);
    vmm.adopt(pid);
    vmm
}

/// [`adopted_vmm`] for a handle that only acts on the VM (pause, resume, snapshot): it is
/// detached, so dropping it never stops the VM it acted on.
pub(crate) fn acting_vmm(
    vmm_factory: &VmmFactory,
    vm_id: &str,
    cid: u32,
    pid: u32,
) -> Box<dyn vam_core::Vmm> {
    let mut vmm = adopted_vmm(vmm_factory, vm_id, cid, pid);
    vmm.detach();
    vmm
}

/// Kills the Firecracker process of a session whose guest never registered and
/// removes the files it left in `/tmp`. Without this a failed boot leaves a
/// running VM that nothing tracks.
fn kill_unregistered_vmm(vmm_factory: &VmmFactory, vm_id: &str, cid: u32, pid: u32) {
    let result = adopted_vmm(vmm_factory, vm_id, cid, pid).shutdown();
    if let Err(e) = result {
        eprintln!(
            "[orchestrator] failed to stop VMM pid {} for unregistered session VM '{}': {}",
            pid, vm_id, e
        );
    }
}

fn remove_session_vsock_sockets(vsock_uds_path: &std::path::Path) {
    for port in [52u32, 53, 54, 55] {
        let _ = std::fs::remove_file(format!("{}_{port}", vsock_uds_path.display()));
    }
}

/// Binds the four per-session host vsock listeners (ports 52 to 55).
async fn bind_host_listeners(
    vsock_uds_path: &std::path::Path,
) -> std::io::Result<[vam_vsock::HostListener; 4]> {
    Ok([
        vam_vsock::HostListener::bind(vsock_uds_path, 52).await?,
        vam_vsock::HostListener::bind(vsock_uds_path, 53).await?,
        vam_vsock::HostListener::bind(vsock_uds_path, 54).await?,
        vam_vsock::HostListener::bind(vsock_uds_path, 55).await?,
    ])
}

fn mint_session_ca(
    session_id: &str,
) -> Result<Arc<vam_network::tls_ca::SessionCa>, OrchestratorError> {
    vam_network::tls_ca::SessionCa::mint(session_id)
        .map(Arc::new)
        .map_err(|err| OrchestratorError::Core(format!("failed to mint session CA: {err}")))
}

/// A run's snapshot that passed its checks: decrypted and ready to load (SU-R6, SU-R16).
struct SuspendedBoot {
    /// The run the snapshot's row belongs to: the resumed run itself for a parked snapshot, the
    /// thread's last run for a between-runs one.
    run_id: String,
    /// The run whose session boots from it, and whose receipt carries the lines.
    receipt_run: String,
    prepared: crate::suspend::Prepared,
    /// The folder holding the decrypted memory, state and disk files, in the session's own
    /// folder (the disk is renamed out of it into the session's image path).
    mem_dir: std::path::PathBuf,
    rootfs: std::path::PathBuf,
    /// The store the snapshot's row is in, for the drop guard below.
    store: Arc<SqliteWorkflowStore>,
    /// The drive9 root the snapshot's folder is under, for the drop guard below.
    drive9_root: std::path::PathBuf,
    /// Set once the boot used the snapshot ([`finish_suspended_resume`]) or gave it up
    /// ([`abandon_suspended_boot`]).
    settled: std::sync::atomic::AtomicBool,
    /// The session that boots from it.
    session_id: String,
    /// Set when the kept disk is the run's own parked one and its guide has other rules for
    /// apps than this session was given (FA-R207).
    older_rules: Option<crate::app_rules::OlderRules>,
    /// What `app-data.json` said about the session's own image, while the kept disk is in its
    /// place.
    fresh_app_data: std::sync::Mutex<Option<vam_storage::app_data_state::HeldData>>,
}

impl SuspendedBoot {
    /// Puts the kept disk in the place of the session's image, and its versions of the apps' data
    /// in the place of the fresh ones (DS-R241).
    fn place_disk(&self, image: &std::path::Path) -> Result<Option<std::path::PathBuf>, String> {
        let layout = vam_storage::Drive9Layout::new(self.drive9_root.clone());
        let fresh = crate::data_sets::sleeping::take_over(
            &layout,
            &self.session_id,
            self.prepared.row.app_data.as_deref(),
        )
        .map_err(|reason| format!("app-data.json of the kept disk: {}", reason.as_str()))?;
        *self
            .fresh_app_data
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(fresh);
        self.note_kept_rules()
            .and_then(|()| place_kept_disk(&self.prepared.disk, image))
            .inspect_err(|_| {
                self.put_app_data_back();
                self.note_fresh_rules();
            })
    }

    /// Before an older guide becomes the session's: notes its rules, so that the machine is not
    /// kept for a run that gets other ones, and keeps its image out of the templates, which are
    /// keyed by the host's newer skills.
    fn note_kept_rules(&self) -> Result<(), String> {
        let Some(older) = &self.older_rules else {
            return Ok(());
        };
        let layout = vam_storage::Drive9Layout::new(self.drive9_root.clone());
        std::fs::write(layout.no_template_path(&self.session_id), "")
            .map_err(|e| format!("no-template mark: {e}"))?;
        self.store
            .set_noted_app_rules(&self.session_id, older.kept.as_deref())
            .map_err(|e| format!("rules of the kept disk: {e}"))
    }

    /// The session's own image is back: what [`Self::note_kept_rules`] did is undone.
    fn note_fresh_rules(&self) {
        let Some(older) = &self.older_rules else {
            return;
        };
        let layout = vam_storage::Drive9Layout::new(self.drive9_root.clone());
        // On a failure the session stays as for the kept disk, which only costs a cold start.
        let noted = self
            .store
            .set_noted_app_rules(&self.session_id, older.fresh.as_deref());
        match noted {
            Ok(()) => {
                let _ = std::fs::remove_file(layout.no_template_path(&self.session_id));
            }
            Err(e) => tracing::warn!(session = %self.session_id, "rules not noted again: {e}"),
        }
    }

    fn put_app_data_back(&self) {
        let fresh = self
            .fresh_app_data
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .take();
        let Some(fresh) = fresh else { return };
        let layout = vam_storage::Drive9Layout::new(self.drive9_root.clone());
        let written =
            vam_storage::app_data_state::write_held_data(&layout, &self.session_id, &fresh);
        if let Err(e) = written {
            // Saves of this session are then refused as `version_moved`, never put over newer data.
            tracing::error!(session = %self.session_id, "app-data.json not put back: {e}");
        }
    }

    fn settle(&self) {
        self.settled
            .store(true, std::sync::atomic::Ordering::SeqCst);
    }
}

/// The row is `RESUMING` from [`prepare_suspended_boot`] on. A boot that ends before it uses or
/// gives up the snapshot (no free slot, a listener that does not bind, any early return) must not
/// leave the claim behind: the decrypted files go, and so do the snapshot and its row (SU-R8), so
/// neither a later start nor the thread's next write finds a stuck claim.
impl Drop for SuspendedBoot {
    fn drop(&mut self) {
        if *self.settled.get_mut() {
            return;
        }
        let _ = std::fs::remove_dir_all(&self.mem_dir);
        if let Err(e) = crate::suspend::delete(&self.store, &self.drive9_root, &self.run_id) {
            tracing::warn!(
                "[suspend] could not delete the snapshot of run '{}': {e}",
                self.run_id
            );
        }
        let why = crate::suspend::Refusal::BootFailed;
        tracing::info!(
            "[suspend] run '{}' boots the old way: suspend fell back: {why}",
            self.receipt_run
        );
        crate::suspend::add_note_logged(
            &self.store,
            &self.receipt_run,
            &crate::suspend::note_fell_back(&why),
        );
    }
}

/// Where a new session's VM is restored from.
enum RestoreSource {
    Suspended(Box<SuspendedBoot>),
    Golden(Box<crate::golden::GoldenRestoreCandidate>),
    /// A paused VM of the warm pool, loaded ahead of time under this session's id (SU-R32).
    Pool(Box<crate::warm_pool::PoolClaim>),
}

impl RestoreSource {
    /// The `session.booted` value of this source.
    fn boot_path(&self) -> &'static str {
        match self {
            RestoreSource::Suspended(_) => "suspended",
            RestoreSource::Golden(_) => "restore",
            RestoreSource::Pool(_) => "warm-pool",
        }
    }
}

/// A claimed pooled VM whose stop was not confirmed (SU-R33): the session does not boot under
/// the VM's id or on its slot while the VM may still run.
fn pool_vm_not_gone() -> OrchestratorError {
    OrchestratorError::Core(
        "the claimed pooled VM is still there after its stop; the session does not boot under its id"
            .to_string(),
    )
}

/// The lease generation a restored guest is reseeded with. A golden or pooled VM has no identity
/// and gets [`RESTORE_LEASE_GENERATION`]. A run's own snapshot (a parked run, or the machine the
/// thread's last run kept) holds a guest that already fenced the generations it was given and
/// never lowers them, so it gets one above the highest recorded for the snapshot's run.
fn restore_lease_generation(store: &SqliteWorkflowStore, source: &RestoreSource) -> i64 {
    match source {
        RestoreSource::Suspended(boot) => {
            crate::suspend::retained_lease_generation(store, &boot.run_id)
                .map_or(RESTORE_LEASE_GENERATION, |last| {
                    last.saturating_add(1).max(RESTORE_LEASE_GENERATION)
                })
        }
        RestoreSource::Golden(_) | RestoreSource::Pool(_) => RESTORE_LEASE_GENERATION,
    }
}

/// Records a restored VMM (pid, start time and the session's slot) and lets go of its handle.
fn record_restored_vmm(
    mut vmm: Box<dyn vam_core::Vmm>,
    store: &SqliteWorkflowStore,
    session_id: &str,
    slot: u32,
) -> Result<(), OrchestratorError> {
    let pid = vmm
        .get_pid()
        .ok_or_else(|| OrchestratorError::Core("restore: missing VMM pid".into()))?;
    let start_time = vmm_start_time(pid)?;
    // RR-R3: the row keeps the host slot; the guest runs the CID baked into its snapshot.
    store.record_vmm(session_id, pid, start_time, slot)?;
    vmm.detach();
    Ok(())
}

/// SU-R21: the thread's between-runs snapshot for the new run `run_id` on `workspace_id`, when
/// there is one that is not being written or resumed already (a second run starting at once finds
/// it claimed and boots as today).
fn follow_up_snapshot(
    store: &SqliteWorkflowStore,
    run_id: &str,
    workspace_id: &str,
) -> Option<(crate::suspend::SuspendRow, String)> {
    let (spec_json, _, agent) = store.get_run_spec_context(run_id).ok()?;
    let spec =
        vam_spec::encoding::json_to_proto::<vam_spec::v1::RunSpec>("vam.v1.RunSpec", &spec_json?)
            .ok()?;
    let thread_ref = if spec.thread_id.is_empty() {
        crate::run_context::extract_thread_ref(&spec).ok()?
    } else {
        spec.thread_id.clone()
    };
    let row = crate::suspend::between_runs_row(store, workspace_id, &thread_ref)
        .ok()
        .flatten()?;
    (row.state == crate::suspend::State::Suspended).then(|| (row, agent.unwrap_or_default()))
}

/// SU-R6, SU-R8, SU-R16: the checks and the decryption of the run's snapshot, for the session that
/// resumes the run. `None` when the run has no snapshot or its snapshot cannot be used; an
/// unusable one is deleted and the receipt says why (`suspend fell back: <reason>`), and the
/// session boots as it does today.
///
/// A session of a new run (`new_run`) that has no snapshot of its own looks for its thread's
/// between-runs snapshot instead (SU-R21, SU-R22): the same checks, plus the same agent and the
/// same workspace, and the snapshot is claimed before it is decrypted.
#[allow(clippy::too_many_arguments)] // one boot's inputs; a params struct would only rename them
async fn prepare_suspended_boot(
    store: &Arc<SqliteWorkflowStore>,
    workspace_manager: &Arc<vam_storage::WorkspaceManager>,
    session_id: &str,
    workspace_id: &str,
    rootfs: &std::path::Path,
    vcpu: u8,
    mem_mib: usize,
    new_run: bool,
) -> Option<SuspendedBoot> {
    let receipt_run = store.find_run_id_for_session(session_id).ok().flatten()?;
    let (run_id, between_runs) = if matches!(crate::suspend::get(store, &receipt_run), Ok(Some(_)))
    {
        (receipt_run.clone(), None)
    } else if new_run {
        let (row, agent) = follow_up_snapshot(store, &receipt_run, workspace_id)?;
        (row.run_id.clone(), Some((row, agent)))
    } else {
        return None;
    };
    let root = drive9_root();
    let fall_back = |why: crate::suspend::Refusal| {
        tracing::info!("[suspend] run '{receipt_run}' boots the old way: suspend fell back: {why}");
        drop_snapshot(store, &run_id);
        crate::suspend::add_note_logged(store, &receipt_run, &crate::suspend::note_fell_back(&why));
        None
    };
    if let Some((row, agent)) = &between_runs {
        if let Err(why) = crate::suspend::check_follow_up(row, workspace_id, agent) {
            return fall_back(why);
        }
        if let Err(why) = crate::suspend::check_kept_skills(store, &row.run_id, session_id) {
            return fall_back(why);
        }
    }
    // No master key: the snapshot files cannot be read.
    let Some(config) = store.suspend_config() else {
        return fall_back(crate::suspend::Refusal::CannotDecrypt);
    };
    let golden_key = {
        let rootfs = rootfs.to_path_buf();
        tokio::task::spawn_blocking(move || crate::golden::golden_key_for(&rootfs, vcpu, mem_mib))
            .await
    };
    let Ok(Ok(golden_key)) = golden_key else {
        return fall_back(crate::suspend::Refusal::GoldenKeyChanged);
    };
    let head = workspace_manager
        .head(workspace_id)
        .ok()
        .flatten()
        .unwrap_or_default();
    let mem_dir = workspace_manager
        .layout()
        .session_dir(session_id)
        .join(crate::suspend::RESUME_MEMORY_DIR);
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0);
    let prepared = {
        let (store, run, memory_dir) = (store.clone(), run_id.clone(), mem_dir.clone());
        let workspace = workspace_id.to_string();
        let root = root.clone();
        tokio::task::spawn_blocking(move || {
            crate::suspend::prepare_resume(
                &store,
                &config.master_key,
                &root,
                &run,
                crate::suspend::ResumeChecks {
                    golden_key: &golden_key,
                    workspace_head: &head,
                    workspace_id: &workspace,
                    now,
                },
                &memory_dir,
            )
        })
        .await
    };
    match prepared {
        Ok(Ok(Some(prepared))) => Some(SuspendedBoot {
            // A between-runs machine passed `check_kept_skills`: its rules are this session's.
            older_rules: between_runs
                .is_none()
                .then(|| crate::app_rules::older_rules(store, &run_id, session_id))
                .flatten(),
            run_id: run_id.clone(),
            receipt_run: receipt_run.clone(),
            prepared,
            mem_dir,
            rootfs: rootfs.to_path_buf(),
            store: store.clone(),
            drive9_root: root.clone(),
            settled: std::sync::atomic::AtomicBool::new(false),
            session_id: session_id.to_string(),
            fresh_app_data: std::sync::Mutex::new(None),
        }),
        Ok(Ok(None)) => None,
        // Another run claimed the thread's snapshot first: it is theirs, and this run boots as
        // it does today (SU-R21).
        Ok(Err(crate::suspend::Refusal::NotReady(_))) if between_runs.is_some() => None,
        Ok(Err(why)) => {
            let _ = std::fs::remove_dir_all(&mem_dir);
            fall_back(why)
        }
        Err(_) => {
            let _ = std::fs::remove_dir_all(&mem_dir);
            fall_back(crate::suspend::Refusal::CannotDecrypt)
        }
    }
}

/// Puts the decrypted disk image where the new session's own image is: the session's image goes
/// aside (returned), the decrypted disk is renamed over it (same filesystem: the resume folder is
/// in the session's folder, so it is not copied).
/// Nothing is left half done on an error.
fn place_kept_disk(
    kept: &std::path::Path,
    image: &std::path::Path,
) -> Result<Option<std::path::PathBuf>, String> {
    let aside = image.with_extension("fresh");
    let moved_aside = if image.exists() {
        std::fs::rename(image, &aside).map_err(|e| format!("session image aside: {e}"))?;
        true
    } else {
        false
    };
    if let Err(e) = std::fs::rename(kept, image) {
        if moved_aside {
            let _ = std::fs::rename(&aside, image);
        }
        return Err(format!("kept disk into place: {e}"));
    }
    Ok(moved_aside.then_some(aside))
}

/// SU-R8: a snapshot that did not boot the session. Puts the session's own image back, deletes
/// the decrypted files (memory, state and any disk not yet placed), the snapshot and its row, and
/// leaves the receipt line.
/// `placed` is `Some(aside)` when the kept disk was moved in place of the session's image.
fn abandon_suspended_boot(
    store: &SqliteWorkflowStore,
    boot: &SuspendedBoot,
    placed: Option<Option<&std::path::Path>>,
    image: &std::path::Path,
    why: &crate::suspend::Refusal,
) {
    boot.settle();
    boot.put_app_data_back();
    if let Some(aside) = placed {
        let _ = std::fs::remove_file(image);
        let back = aside.map_or(Ok(()), |aside| std::fs::rename(aside, image));
        match back {
            Ok(()) => boot.note_fresh_rules(),
            Err(e) => tracing::error!("[suspend] could not put the session image back: {e}"),
        }
    }
    let _ = std::fs::remove_dir_all(&boot.mem_dir);
    drop_snapshot(store, &boot.run_id);
    tracing::info!(
        "[suspend] run '{}' resumes the old way: suspend fell back: {why}",
        boot.receipt_run
    );
    crate::suspend::add_note_logged(
        store,
        &boot.receipt_run,
        &crate::suspend::note_fell_back(why),
    );
}

/// SU-R9: the run is on its own machine. The snapshot files and row go, the session's unused
/// image and any decrypted leftover with them, and the receipt line says so.
fn finish_suspended_resume(
    store: &SqliteWorkflowStore,
    boot: &SuspendedBoot,
    fresh_image_aside: Option<&std::path::Path>,
) {
    boot.settle();
    if let Some(aside) = fresh_image_aside {
        let _ = std::fs::remove_file(aside);
    }
    let _ = std::fs::remove_dir_all(&boot.mem_dir);
    drop_snapshot(store, &boot.run_id);
    crate::suspend::add_note_logged(
        store,
        &boot.receipt_run,
        &crate::suspend::note_resumed(boot.prepared.age_secs),
    );
    tracing::info!(
        "[suspend] run '{}' resumed from its snapshot (age {} s)",
        boot.receipt_run,
        boot.prepared.age_secs
    );
}

/// Directory that holds per-snapshot state. `VAM_SNAPSHOT_ROOT` overrides the
/// production default `/var/lib/vam/snapshots`, so tests can run as a non-root user.
pub(crate) fn snapshot_root() -> std::path::PathBuf {
    match std::env::var("VAM_SNAPSHOT_ROOT") {
        Ok(val) => std::path::PathBuf::from(val),
        Err(_) => std::path::PathBuf::from("/var/lib/vam/snapshots"),
    }
}

pub(crate) fn drive9_root() -> std::path::PathBuf {
    if let Ok(val) = std::env::var("VAM_DRIVE9_ROOT") {
        return std::path::PathBuf::from(val);
    }
    let default_path = std::path::PathBuf::from("/var/lib/vam/drive9");
    // `||` short-circuits: create_dir_all runs only when the path is missing, as before.
    if default_path.exists() || std::fs::create_dir_all(&default_path).is_ok() {
        default_path
    } else {
        let fallback = std::path::PathBuf::from("/tmp/vam/drive9");
        let _ = std::fs::create_dir_all(&fallback);
        fallback
    }
}

/// Opens the hoisted Drive9 stack and catalog cache for the manager loop.
pub fn drive9_runtime() -> Result<
    (
        Arc<vam_storage::WorkspaceManager>,
        Arc<crate::session::ToolCatalogCache>,
    ),
    OrchestratorError,
> {
    Ok((
        open_drive9_stack()?,
        Arc::new(crate::session::ToolCatalogCache::new()),
    ))
}

/// [`drive9_runtime`] with an explicit Drive9 backend. Only process-guest
/// vamd passes `Directory`; every other caller uses [`drive9_runtime`].
#[cfg(feature = "process-guest")]
pub fn drive9_runtime_with(
    backend: vam_storage::Drive9Backend,
) -> Result<
    (
        Arc<vam_storage::WorkspaceManager>,
        Arc<crate::session::ToolCatalogCache>,
    ),
    OrchestratorError,
> {
    let manager = vam_storage::open_workspace_manager_with(&drive9_root(), backend)
        .map(Arc::new)
        .map_err(|e| OrchestratorError::Core(format!("Failed to init Drive9 stack: {}", e)))?;
    Ok((manager, Arc::new(crate::session::ToolCatalogCache::new())))
}

/// Hoists network capability probing and the TAP pool at daemon startup.
pub fn net_pool_for_runtime() -> Arc<NetResourcePool> {
    Arc::new(NetResourcePool::new(
        vam_network::NetworkCapabilities::probe(),
    ))
}

fn open_drive9_stack() -> Result<Arc<vam_storage::WorkspaceManager>, OrchestratorError> {
    vam_storage::open_workspace_manager(&drive9_root())
        .map(Arc::new)
        .map_err(|e| OrchestratorError::Core(format!("Failed to init Drive9 stack: {}", e)))
}

/// Opens a hoisted Drive9 workspace manager for tests (uses explicit root, not env).
pub fn open_drive9_stack_at(
    drive9_root: &std::path::Path,
) -> Result<Arc<vam_storage::WorkspaceManager>, OrchestratorError> {
    vam_storage::open_workspace_manager(drive9_root)
        .map(Arc::new)
        .map_err(|e| OrchestratorError::Core(format!("Failed to init Drive9 stack: {}", e)))
}

/// Where example seeds come from: `VAMD_EXAMPLES_DIR` (or its older name `VAM_EXAMPLES_DIR`).
/// Unset: the dev tree's `examples/` when run under cargo (`CARGO_MANIFEST_DIR` is set only by
/// cargo, so a deployed node has none), else no seeds.
fn examples_base_dir() -> Option<std::path::PathBuf> {
    for name in ["VAMD_EXAMPLES_DIR", "VAM_EXAMPLES_DIR"] {
        if let Some(val) = std::env::var_os(name).filter(|v| !v.is_empty()) {
            return Some(std::path::PathBuf::from(val));
        }
    }
    let manifest = std::env::var_os("CARGO_MANIFEST_DIR")?;
    let dev = std::path::PathBuf::from(manifest).join("../../examples");
    dev.is_dir().then_some(dev)
}

/// The Space's label as the host reads it for seeding: a workspace is stored under its `sp_…`
/// id, which says nothing about its content, so the seed follows the label the Space was
/// created with (the owner of the session holds the Space). A workspace id that is no Space
/// (tests, sessions made before a Space) is its own label.
pub(crate) fn seed_label(
    store: &crate::workflow::SqliteWorkflowStore,
    session_id: &str,
    workspace_id: &str,
) -> String {
    store
        .session_owner_user_id(session_id)
        .ok()
        .and_then(|owner| store.get_space(&owner, workspace_id).ok())
        .map(|space| space.label)
        .unwrap_or_else(|| workspace_id.to_string())
}

/// The example seed directory for a Space label.
pub(crate) fn resolve_seed_dir(label: &str) -> Option<std::path::PathBuf> {
    let workspace_id = label;
    if workspace_id.contains('/') || workspace_id.contains("..") {
        return None;
    }
    let examples_base = examples_base_dir()?;
    let direct = examples_base.join(workspace_id);
    let suffixed = examples_base.join(format!("{}-assistant", workspace_id));
    if direct.is_dir() {
        Some(direct)
    } else if suffixed.is_dir() {
        Some(suffixed)
    } else if workspace_id == "assistant" || workspace_id.starts_with("assistant") {
        Some(examples_base.join("bun-assistant"))
    } else if workspace_id.starts_with("sqlite") {
        Some(examples_base.join("sqlite-assistant"))
    } else if workspace_id.starts_with("jira") {
        Some(examples_base.join("jira-assistant"))
    } else {
        None
    }
}

/// Sentinel principal used only when identity cannot be established.
/// Builtins-only Cedar permits any principal, so this never synthesizes a workspace URN.
pub const UNRESOLVED_AGENT_URN: &str = "urn:vam:agent:unresolved";

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AgentIdentity {
    Resolved(String),
    Unresolved,
}

impl AgentIdentity {
    pub fn principal_urn(&self) -> &str {
        match self {
            Self::Resolved(urn) => urn.as_str(),
            Self::Unresolved => UNRESOLVED_AGENT_URN,
        }
    }

    pub fn as_resolved(&self) -> Option<&str> {
        match self {
            Self::Resolved(urn) => Some(urn.as_str()),
            Self::Unresolved => None,
        }
    }
}

fn exact_seed_dir(label: &str) -> Option<std::path::PathBuf> {
    let workspace_id = label;
    if workspace_id.contains('/') || workspace_id.contains("..") {
        return None;
    }
    let dir = examples_base_dir()?.join(workspace_id);
    if dir.is_dir() {
        Some(dir)
    } else {
        None
    }
}

fn agent_urn_from_agent_json(seed_dir: &std::path::Path) -> Option<String> {
    let content = std::fs::read_to_string(seed_dir.join("agent.json")).ok()?;
    let val: serde_json::Value = serde_json::from_str(&content).ok()?;
    val.get("resourceId")
        .or_else(|| val.get("resource_id"))
        .and_then(|r| r.get("urn"))
        .and_then(|u| u.as_str())
        .filter(|u| !u.is_empty())
        .map(str::to_string)
}

/// Resolve the agent principal: run binding first, then exact-name seed `agent.json`.
/// Does not synthesize a workspace-id URN and does not use `resolve_seed_dir` heuristics.
pub(crate) fn resolve_agent_identity(
    store: &crate::workflow::SqliteWorkflowStore,
    session_id: &str,
    workspace_id: &str,
) -> Result<AgentIdentity, OrchestratorError> {
    if let Some(urn) = store.find_agent_urn_for_session(session_id)? {
        if !urn.is_empty() {
            return Ok(AgentIdentity::Resolved(urn));
        }
    }
    // A machine in an app's own place has no agent, and no file is read to find one (TA-R12).
    if store.is_app_place(workspace_id)? {
        return Ok(AgentIdentity::Unresolved);
    }
    if let Some(dir) = exact_seed_dir(&seed_label(store, session_id, workspace_id)) {
        if let Some(urn) = agent_urn_from_agent_json(&dir) {
            return Ok(AgentIdentity::Resolved(urn));
        }
    }
    Ok(AgentIdentity::Unresolved)
}

/// The agent a session's brokers enforce, failing closed for a run's session.
///
/// A session that belongs to a run takes its agent only from that run's
/// recorded `agent_urn`. If the run has none, this is an error: the session
/// must not start, and it never falls back to the builtins-only policy or to a
/// seed directory (which could name a different agent). Only a session with no
/// run (`POST /sessions`, snapshot restore) uses [`resolve_agent_identity`].
pub(crate) fn resolve_session_identity(
    store: &crate::workflow::SqliteWorkflowStore,
    session_id: &str,
    workspace_id: &str,
) -> Result<AgentIdentity, OrchestratorError> {
    match store.run_binding_for_session(session_id)? {
        Some((run_id, agent_urn)) => match agent_urn.filter(|urn| !urn.is_empty()) {
            Some(urn) => Ok(AgentIdentity::Resolved(urn)),
            None => Err(OrchestratorError::CorruptState(format!(
                "session '{session_id}' belongs to run '{run_id}' but the run records no agent; \
                 refusing to start the session (a run's session never runs without its agent's policy)"
            ))),
        },
        None => resolve_agent_identity(store, session_id, workspace_id),
    }
}

/// Restores workspace HEAD from the latest snapshot only when HEAD is missing (crash recovery).
fn restore_head_from_snapshot_if_missing_at(
    store: &SqliteWorkflowStore,
    workspace_id: &str,
    drive9_root_path: &std::path::Path,
) -> Result<(), OrchestratorError> {
    let drive9_config = vam_storage::Drive9Config::new(drive9_root_path);
    let layout = drive9_config.layout();
    let chunk_store = vam_storage::ChunkStore::new(layout.clone());
    let manifest_manager = vam_storage::ManifestManager::new(layout.clone(), chunk_store.clone());

    if manifest_manager
        .read_head(workspace_id)
        .map_err(|e| OrchestratorError::Core(e.to_string()))?
        .is_some()
    {
        return Ok(());
    }

    let Some(snapshot) = store.find_latest_snapshot_for_workspace(workspace_id)? else {
        return Ok(());
    };

    let head = without_moved_data(
        store,
        &manifest_manager,
        workspace_id,
        &snapshot.drive9_manifest_hash,
    )?;
    manifest_manager
        .write_head(workspace_id, &head)
        .map_err(|e| OrchestratorError::Core(format!("restore HEAD failed: {}", e)))?;
    // The snapshot may be older than the move of its apps' data (DS-R235).
    crate::data_sets::moving::Mover::new(store, &layout)
        .finish_cuts(workspace_id)
        .map_err(|reason| {
            OrchestratorError::Core(format!(
                "restore HEAD failed: app data not left out: {}",
                reason.as_str()
            ))
        })?;
    eprintln!(
        "[orchestrator] restored workspace '{}' HEAD from snapshot {} (manifest {})",
        workspace_id, snapshot.snapshot_id, snapshot.drive9_manifest_hash
    );
    Ok(())
}

/// The list to restore HEAD from: `hash`, or, when it is from before an app moved out of the
/// workspace, one without that app's data (team-apps TA-R17). Made before HEAD names anything, so
/// that no stop leaves a HEAD with the data.
fn without_moved_data(
    store: &SqliteWorkflowStore,
    manifests: &vam_storage::ManifestManager,
    workspace_id: &str,
    hash: &str,
) -> Result<String, OrchestratorError> {
    let moved = store.moved_data_folders(workspace_id)?;
    if moved.is_empty() {
        return Ok(hash.to_string());
    }
    let failed =
        |e: vam_storage::Drive9Error| OrchestratorError::Core(format!("restore HEAD failed: {e}"));
    let mut list = manifests.get_manifest(workspace_id, hash).map_err(failed)?;
    let moved = moved.into_iter();
    let old = moved.filter(|(_, at)| list.made_not_after(*at));
    let folders: Vec<String> = old.map(|(folder, _)| folder).collect();
    if !list.leave_out(&folders) {
        return Ok(hash.to_string());
    }
    manifests.commit_manifest(&list).map_err(failed)
}

fn restore_head_from_snapshot_if_missing(
    store: &SqliteWorkflowStore,
    workspace_id: &str,
) -> Result<(), OrchestratorError> {
    restore_head_from_snapshot_if_missing_at(store, workspace_id, &drive9_root())
}

/// Records a Cold snapshot from an already-committed HEAD manifest (no live-disk extract).
pub fn record_workspace_snapshot(
    store: &SqliteWorkflowStore,
    session_id: &str,
    workspace_id: &str,
    snapshot_id: &str,
    manifest_hash: &str,
    guest_cid: Option<u32>,
    tap_name: Option<String>,
) -> Result<SnapshotMetadata, OrchestratorError> {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0);

    let meta = SnapshotMetadata {
        snapshot_id: snapshot_id.to_string(),
        session_id: session_id.to_string(),
        workspace_id: workspace_id.to_string(),
        parent_snapshot_id: None,
        kind: SnapshotKind::Cold,
        drive9_manifest_hash: manifest_hash.to_string(),
        guest_cid,
        tap_name,
        netns: None,
        fc_version: Some("v1.5.0".to_string()),
        created_at: now,
    };

    store.record_snapshot(&meta)?;
    Ok(meta)
}

fn discard_workspace_lease(
    workspace_manager: &vam_storage::WorkspaceManager,
    session_id: &str,
    workspace_id: &str,
) {
    if let Err(e) = workspace_manager.discard(session_id, workspace_id) {
        eprintln!(
            "[orchestrator] failed to discard workspace '{}' for session '{}': {:?}",
            workspace_id, session_id, e
        );
        let _ = vam_storage::release_workspace_lock(
            workspace_manager.layout(),
            workspace_id,
            Some(session_id),
        );
    }
}

/// The mock VMM's sentinel pid (`vam_core::MockVmm`). Trusted only in this crate's own tests and
/// in the tests that build it with `test-support`: in production a real process can have pid
/// 12345, and it is checked like any other.
pub(crate) fn is_mock_pid(pid: u32) -> bool {
    cfg!(any(test, feature = "test-support")) && pid == 12345
}

/// The start time of the VMM process `pid` (the mock's fixed one for its sentinel pid).
pub(crate) fn vmm_start_time(pid: u32) -> Result<u64, OrchestratorError> {
    if is_mock_pid(pid) {
        Ok(123456789)
    } else {
        crate::reconcile::get_process_start_time(pid)
    }
}

/// After a VMM `shutdown` that returned `Ok`: whether the process `pid` (started at `start_time`)
/// is confirmed gone. Gone, a zombie, or a pid that now names another process all count. A VMM
/// that is still there (Firecracker gives up waiting after its SIGKILL and still returns `Ok`) is
/// not confirmed, and its resources must not be reused.
pub(crate) fn vmm_exit_confirmed(vmm: &dyn vam_core::Vmm, pid: u32, start_time: u64) -> bool {
    if vmm.process_exited(pid) {
        return true;
    }
    match probe_vmm_start_time(pid) {
        VmmStartTime::Is(now) => now != start_time,
        VmmStartTime::Gone => true,
        // Alive by `process_exited`, and its start time unreadable: unknown, so not confirmed.
        VmmStartTime::Unreadable => false,
    }
}

/// What reading a VMM pid's start time found.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum VmmStartTime {
    /// The pid names a process started at this time.
    Is(u64),
    /// No process has the pid (`/proc/<pid>` does not exist).
    Gone,
    /// The process may be there, but its start time could not be read: whether it is the VMM is
    /// unknown, so it is neither signalled nor taken for gone.
    Unreadable,
}

/// [`vmm_start_time`], telling a pid that is gone from one whose start time could not be read.
pub(crate) fn probe_vmm_start_time(pid: u32) -> VmmStartTime {
    match vmm_start_time(pid) {
        Ok(start_time) => VmmStartTime::Is(start_time),
        Err(_) => match std::fs::symlink_metadata(format!("/proc/{pid}")) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => VmmStartTime::Gone,
            _ => VmmStartTime::Unreadable,
        },
    }
}

fn session_vm_is_live(session: &crate::session::SessionRecord) -> bool {
    let Some(pid) = session.vmm_pid else {
        return false;
    };
    if is_mock_pid(pid) {
        return true;
    }
    match crate::reconcile::get_process_start_time(pid) {
        Ok(st) => session.vmm_start_time == Some(st),
        Err(_) => false,
    }
}

/// The guest is still inside the keep-warm window.
///
/// A parked session is `Terminated` even when the mock VMM pid is still the
/// sentinel `12345`, so observed state is checked before the process.
pub(crate) fn session_is_warm(session: &crate::session::SessionRecord) -> bool {
    matches!(
        session.observed_state,
        crate::session::ObservedState::Running | crate::session::ObservedState::Paused
    ) && session_vm_is_live(session)
}

fn reclaim_stale_workspace_lock(
    store: &SqliteWorkflowStore,
    workspace_id: &str,
    new_session_id: &str,
) {
    let layout = vam_storage::Drive9Layout::new(drive9_root());
    reclaim_stale_workspace_lock_at(store, &layout, workspace_id, new_session_id);
}

pub(crate) fn reclaim_stale_workspace_lock_at(
    store: &SqliteWorkflowStore,
    layout: &vam_storage::Drive9Layout,
    workspace_id: &str,
    new_session_id: &str,
) {
    let Ok(Some(holder)) = vam_storage::read_workspace_lock_holder(layout, workspace_id) else {
        return;
    };
    if holder == new_session_id {
        return;
    }
    // The daily job, going back or a delete works there (DS-R260, DS-R321). After a crash of vamd
    // nothing does, and the lock goes.
    if crate::data_sets::daily::is_lock_holder(&holder) && store.space_moves.is_moving(workspace_id)
    {
        return;
    }
    // A stopped session's tree is settled by its run's finalizer; its lock is
    // not stale until then.
    if store.session_ends.settle_pending(&holder) {
        return;
    }
    let should_reclaim = match store.load_session(&holder) {
        Ok(session) => {
            let terminal = matches!(
                session.observed_state,
                crate::session::ObservedState::Terminated
                    | crate::session::ObservedState::Failed
                    | crate::session::ObservedState::Terminating
            );
            terminal || !session_vm_is_live(&session)
        }
        Err(_) => true,
    };
    if should_reclaim {
        let _ = vam_storage::release_workspace_lock(layout, workspace_id, Some(&holder));
        eprintln!(
            "[orchestrator] reclaimed stale workspace lock on '{}' from session '{}'",
            workspace_id, holder
        );
    }
}

/// Drive9 layout the session manager uses for workspace write locks.
///
/// Callers that release locks outside the manager (for example the expiry
/// sweeper) should use this so they hit the same root as `drive9_runtime()`.
pub fn drive9_layout() -> vam_storage::Drive9Layout {
    vam_storage::Drive9Layout::new(drive9_root())
}

/// Expire stale HITL approvals and tear down the sessions they parked.
///
/// For each approval the store moves to `EXPIRED`:
/// - terminates its session (idempotent: an already-terminated session is `Ok`)
/// - if termination succeeded, releases the session's workspace write lock
///   (only if that session still holds it). A failed termination keeps the lock.
///
/// Expiry does not finalize the run: no trajectory, attestation, or evidence pack.
/// Errors on one approval are logged and do not stop the rest of the sweep.
/// Returns how many approvals were expired in this pass, so a second pass
/// over the same rows returns `0`.
pub async fn sweep_expired_approvals(
    store: &SqliteWorkflowStore,
    manager: &SessionManager,
    layout: &vam_storage::Drive9Layout,
) -> Result<usize, OrchestratorError> {
    let expired = store.expire_stale_approvals()?;
    let count = expired.len();
    // Expiry runs no finalizer, so the receipt is issued once the sessions are down.
    let mut run_ids: Vec<String> = Vec::new();
    for approval in expired {
        // An outside action's approval: the action is denied, and the session it waited in
        // (an app session, or a person's live run) is left alone (OA-R31).
        if crate::outside_action_confirm::is_outside_action_approval(store, &approval.request_id) {
            crate::outside_action_confirm::after_approval_expired(store, &approval.request_id);
            continue;
        }
        run_ids.push(approval.run_id.clone());
        let Some(session_id) = approval.session_id else {
            continue;
        };
        if let Err(e) = manager.terminate_session(session_id.clone()).await {
            // Keep the write lock when the VM may still be running: releasing it
            // would let another session write while this one is alive. The lock
            // is reclaimed later once the session is terminal or its VM is dead.
            tracing::error!(
                "[orchestrator] expiry: failed to terminate session '{}' for approval '{}', keeping workspace lock: {}",
                session_id,
                approval.request_id,
                e
            );
            continue;
        }
        if let Some(workspace_id) = approval.workspace_id {
            if let Err(e) =
                vam_storage::release_workspace_lock(layout, &workspace_id, Some(&session_id))
            {
                tracing::error!(
                    "[orchestrator] expiry: failed to release workspace '{}' lock held by session '{}': {}",
                    workspace_id,
                    session_id,
                    e
                );
            }
        }
    }
    for run_id in run_ids {
        crate::receipt::issue_receipt_logged(store, &run_id, None);
    }
    Ok(count)
}

/// Fail runs whose active time has reached `RunSpec.max_duration`.
///
/// For each run the store has already marked `FAILED` and dropped its
/// workspace reservation. This pass terminates a still-warm VM and releases
/// that session's workspace write lock. Parked time does not count, so a
/// `PAUSED` run is not selected. A second pass returns `0`.
pub async fn sweep_active_duration(
    store: &SqliteWorkflowStore,
    manager: &SessionManager,
    layout: &vam_storage::Drive9Layout,
) -> Result<usize, OrchestratorError> {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0);
    let expired = store.expire_over_active_budget(now)?;
    let count = expired.len();
    let run_ids: Vec<String> = expired.iter().map(|r| r.run_id.clone()).collect();
    for run in expired {
        let Some(session_id) = run.session_id else {
            continue;
        };
        if let Err(e) = manager.terminate_session(session_id.clone()).await {
            tracing::error!(
                "[orchestrator] active duration: failed to terminate session '{}' for run '{}', keeping workspace lock: {}",
                session_id,
                run.run_id,
                e
            );
            continue;
        }
        if let Some(workspace_id) = run.workspace_id {
            if let Err(e) =
                vam_storage::release_workspace_lock(layout, &workspace_id, Some(&session_id))
            {
                tracing::error!(
                    "[orchestrator] active duration: failed to release workspace '{}' lock held by session '{}': {}",
                    workspace_id,
                    session_id,
                    e
                );
            }
        }
    }
    for run_id in run_ids {
        crate::receipt::issue_receipt_logged(store, &run_id, None);
    }
    Ok(count)
}

/// Park paused runs whose keep-warm window elapsed with no decision.
///
/// For each due run:
/// - shuts the guest down gracefully (`Shutdown` flushes Drive9) and terminates
///   the session, via [`SessionManager::terminate_session`]
/// - releases that session's workspace write lock
/// - inserts a workspace reservation so `CreateRun` cannot take the workspace
///
/// The run stays `PAUSED`. A failed termination keeps the lock and does not
/// reserve, so the next pass retries. A second pass over an already parked
/// run returns `0`.
///
/// This is the park with suspend off. [`sweep_keep_warm_with`] adds the suspend path.
pub async fn sweep_keep_warm(
    store: &SqliteWorkflowStore,
    manager: &SessionManager,
    layout: &vam_storage::Drive9Layout,
) -> Result<usize, OrchestratorError> {
    sweep_keep_warm_with(store, manager, layout, None).await
}

/// [`sweep_keep_warm`], with `suspend` (SU1): when it is `Some` and its switch is on, each due
/// run that is eligible ([`crate::suspend::check_eligible`]) has its VM saved to disk instead of
/// shut down (SU-R2); every other run, and every failed write (SU-R14), parks as above.
/// `None`, or a switch that is off, is exactly the park above.
pub async fn sweep_keep_warm_with(
    store: &SqliteWorkflowStore,
    manager: &SessionManager,
    layout: &vam_storage::Drive9Layout,
    suspend: Option<&crate::suspend::ParkConfig>,
) -> Result<usize, OrchestratorError> {
    let suspend = suspend.filter(|park| park.settings.enabled);
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0);
    let due = store.runs_due_to_park(now)?;
    let mut parked = 0usize;
    for candidate in due {
        let session = match store.load_session(&candidate.session_id) {
            Ok(session) => session,
            Err(e) => {
                tracing::error!(
                    "[orchestrator] keep-warm: session '{}' for run '{}' could not be loaded: {}",
                    candidate.session_id,
                    candidate.run_id,
                    e
                );
                continue;
            }
        };
        let terminal = matches!(
            session.observed_state,
            crate::session::ObservedState::Terminated | crate::session::ObservedState::Failed
        );
        // The parked session's recorder is of no use now: a resume boots a new
        // session with a new recorder.
        if terminal {
            store.remove_thread_recorder(&candidate.session_id);
        }
        let mut written = None;
        // The run's `WRITING` row is held through the old teardown below (a park that went the
        // old way with the suspend switch on): a decision waits for it instead of resuming into
        // the VM being taken down. Deleted once the teardown is over.
        let mut claimed = false;
        if !terminal {
            if let Some(park) = suspend {
                match suspend_write(store, manager, park, &candidate, &session, now).await {
                    Ok(ParkWrite::Written(snapshot)) => written = Some(snapshot),
                    Ok(ParkWrite::OldWay { claimed: held }) => claimed = held,
                    Err(Decided) => continue,
                }
            }
            // A written snapshot took the VM down already (no guest Shutdown).
            if written.is_none() {
                if let Err(e) = manager
                    .terminate_session(candidate.session_id.clone())
                    .await
                {
                    // The VM may still be running. Leave the write lock in place
                    // and retry on the next pass. Do not reserve yet: a live
                    // session is already rejected as AgentRunning. A held park row
                    // stays too: no decision resumes into, or boots beside, a VM
                    // whose teardown did not finish.
                    tracing::error!(
                        "[orchestrator] keep-warm: failed to terminate session '{}' for run '{}', keeping workspace lock: {}",
                        candidate.session_id,
                        candidate.run_id,
                        e
                    );
                    continue;
                }
            }
            store.remove_thread_recorder(&candidate.session_id);
            if let Err(e) = vam_storage::release_workspace_lock(
                layout,
                &candidate.workspace_id,
                Some(&candidate.session_id),
            ) {
                tracing::error!(
                    "[orchestrator] keep-warm: failed to release workspace '{}' lock held by session '{}': {}",
                    candidate.workspace_id,
                    candidate.session_id,
                    e
                );
            }
            // The old teardown is over: a decision may go on (from a fresh VM).
            if claimed {
                drop_snapshot(store, &candidate.run_id);
            }
        }

        let reservation = match store.workspace_reservation(&candidate.workspace_id) {
            Ok(r) => r,
            Err(e) => {
                // No plaintext memory may outlive this pass under a WRITING row.
                if written.is_some() {
                    drop_snapshot(store, &candidate.run_id);
                }
                return Err(e);
            }
        };
        match reservation {
            Some(existing) if existing.run_id == candidate.run_id => {
                if let (Some(park), Some(snapshot)) = (suspend, written) {
                    suspend_finish(store, park, &candidate.run_id, snapshot).await;
                }
                store.clear_keep_warm(&candidate.run_id)?;
                continue;
            }
            Some(existing) => {
                tracing::error!(
                    "[orchestrator] keep-warm: workspace '{}' is reserved by run '{}', not replacing it for '{}'",
                    candidate.workspace_id,
                    existing.run_id,
                    candidate.run_id
                );
                if written.is_some() {
                    // The run's workspace is not held for it, so no snapshot of it is kept.
                    drop_snapshot(store, &candidate.run_id);
                }
                continue;
            }
            None => {}
        }

        if let Err(e) = store.reserve_workspace(
            &candidate.workspace_id,
            &candidate.run_id,
            candidate.reservation_expires_at,
        ) {
            if written.is_some() {
                drop_snapshot(store, &candidate.run_id);
            }
            return Err(e);
        }
        // Encrypt and seal the snapshot last: the run is parked either way, so a failure here
        // only costs the snapshot (SU-R14).
        if let (Some(park), Some(snapshot)) = (suspend, written) {
            suspend_finish(store, park, &candidate.run_id, snapshot).await;
        }
        store.clear_keep_warm(&candidate.run_id)?;
        parked += 1;
    }
    Ok(parked)
}

/// This node runs process guests (the `process-guest` test mode), not microVMs.
fn process_guest_node() -> bool {
    #[cfg(feature = "process-guest")]
    {
        crate::process_mode::is_active()
    }
    #[cfg(not(feature = "process-guest"))]
    {
        false
    }
}

/// What [`suspend_write`] leaves for [`suspend_finish`].
struct WrittenSnapshot {
    workspace_head: String,
    /// The memory file is a `Diff` snapshot (sealed only with its holes, SU-R28).
    diff: bool,
}

/// Deletes the run's snapshot row and folder, and logs when that fails.
fn drop_snapshot(store: &SqliteWorkflowStore, run_id: &str) {
    if let Err(e) = crate::suspend::delete(store, &drive9_root(), run_id) {
        tracing::warn!("[suspend] could not delete the snapshot of run '{run_id}': {e}");
    }
}

/// The SU-R5 checks, then the snapshot's `WRITING` row and folder: the part of a park (SU-R2) and
/// of a run's end (SU-R18) that comes before the VM is touched. `expires_at` is the row's expiry;
/// `between_runs` names the thread for a between-runs snapshot and is `None` for a parked one.
pub(crate) async fn open_snapshot_write(
    store: &SqliteWorkflowStore,
    park: &crate::suspend::ParkConfig,
    run_id: &str,
    session: &crate::session::SessionRecord,
    expires_at: i64,
    between_runs: Option<crate::suspend::BetweenRuns<'_>>,
    now: i64,
) -> Result<(std::path::PathBuf, bool), crate::suspend::Skip> {
    let origin = match store.session_origin(&session.session_id) {
        Ok(origin) => origin,
        Err(e) => {
            return Err(crate::suspend::Skip::Unavailable(format!(
                "session origin unreadable: {e}"
            )))
        }
    };
    let image = match store.session_image(&session.session_id) {
        Ok(image) => image,
        Err(e) => {
            return Err(crate::suspend::Skip::Unavailable(format!(
                "session image unreadable: {e}"
            )))
        }
    };
    let (rootfs, vcpu, mem_mib) = match &image {
        Some(i) => match crate::node_base::rootfs_of(&i.image) {
            Ok(path) => (
                path.unwrap_or_else(crate::golden::resolve_rootfs_path),
                i.vcpu,
                i.mem_mib,
            ),
            Err(e) => {
                return Err(crate::suspend::Skip::Unavailable(format!(
                    "image unavailable: {e}"
                )))
            }
        },
        None => (
            crate::golden::resolve_rootfs_path(),
            crate::golden::GOLDEN_VCPU,
            crate::golden::GOLDEN_MEM_MIB,
        ),
    };
    let root = drive9_root();
    let disk_len = std::fs::metadata(
        vam_storage::Drive9Layout::new(&root).session_image_path(&session.session_id),
    )
    .map(|m| m.len());
    let node_bytes = match crate::suspend::total_bytes(store) {
        Ok(bytes) => bytes,
        Err(e) => {
            return Err(crate::suspend::Skip::Unavailable(format!(
                "snapshot rows unreadable: {e}"
            )))
        }
    };
    let facts = crate::suspend::ParkFacts {
        process_mode: process_guest_node(),
        origin: &origin,
        storage_profile: &session.storage_profile_id,
        // No code marks a background process or worker yet (design/long-work.md is design only;
        // today only an undecided approval parks, and nothing keeps one from parking). When the
        // guest reports one, this is where it is read.
        background_work: false,
        node_bytes,
        estimate_bytes: (mem_mib as u64)
            .saturating_mul(1024 * 1024)
            .saturating_add(disk_len.as_ref().copied().unwrap_or(0)),
    };
    crate::suspend::check_eligible(&park.settings, &facts)?;
    if let Err(e) = disk_len {
        return Err(crate::suspend::Skip::Unavailable(format!(
            "session disk image missing: {e}"
        )));
    }

    // The node's golden key for the session's image and size (SU-R6 compares it at resume).
    let golden_key = {
        let rootfs = rootfs.clone();
        match tokio::task::spawn_blocking(move || {
            crate::golden::golden_key_for(&rootfs, vcpu, mem_mib)
        })
        .await
        {
            Ok(Ok(key)) => key,
            Ok(Err(e)) => {
                return Err(crate::suspend::Skip::Unavailable(format!(
                    "no golden key for the image: {e}"
                )))
            }
            Err(_) => {
                return Err(crate::suspend::Skip::Unavailable(
                    "golden key task failed".to_string(),
                ))
            }
        }
    };

    let vm_size = crate::suspend::vm_size_text(vcpu, mem_mib);
    let is_park = between_runs.is_none();
    let new_snapshot = crate::suspend::NewSnapshot {
        run_id,
        between_runs,
        golden_key: &golden_key,
        // Known only after the settle; recorded by `suspend_finish` (a park) or the run's
        // end (between runs).
        workspace_head: "",
        vm_size: &vm_size,
        expires_at,
    };
    // A park's row is written only while the run still waits on its approval on this session:
    // a decision that came during the checks above resumes into the VM, which is left alone.
    let opened = if is_park {
        crate::suspend::begin_park_write(store, &root, &new_snapshot, now, &session.session_id)
    } else {
        crate::suspend::begin_write(store, &root, &new_snapshot, now)
    };
    match opened {
        Ok(dir) => {
            // SU-R27: a session loaded from a golden snapshot with tracking on is saved as a
            // diff against it; the row says so. Any other session writes a full snapshot.
            let Some(base) = store.dirty_tracking_base(&session.session_id) else {
                return Ok((dir, false));
            };
            if let Err(e) = crate::suspend::record_diff_base(store, run_id, &base) {
                tracing::warn!(
                    "[suspend] run '{run_id}' keeps no snapshot: could not record its diff base: {e}"
                );
                drop_snapshot(store, run_id);
                return Err(crate::suspend::Skip::Unavailable(
                    "the snapshot could not be opened".to_string(),
                ));
            }
            Ok((dir, true))
        }
        Err(OrchestratorError::InvalidState { expected, .. })
            if expected == crate::suspend::PARK_NOT_DUE =>
        {
            Err(crate::suspend::Skip::Decided)
        }
        Err(e) => {
            tracing::warn!("[suspend] run '{run_id}' keeps no snapshot: could not open one: {e}");
            Err(crate::suspend::Skip::Unavailable(
                "the snapshot could not be opened".to_string(),
            ))
        }
    }
}

/// What the suspend half of a park leaves for the sweeper.
enum ParkWrite {
    /// The snapshot is written and the VM is down.
    Written(WrittenSnapshot),
    /// The run parks the old way: the VM is still there, or already gone, for the old park to
    /// finish. `claimed` when the run's `WRITING` row is held as the park-in-progress marker
    /// ([`crate::suspend::begin_park_claim`]): the sweeper deletes it once the old teardown is
    /// over. Without it (the marker could not be written) the park is exactly today's.
    OldWay { claimed: bool },
}

/// Holds the park-in-progress marker for a park that goes the old way (see [`ParkWrite`]). A
/// decision that came first leaves the VM alone (`Err`). A row the run already has (a previous
/// pass whose teardown did not finish) is the marker when it is still `WRITING`. Any other
/// failure parks exactly the old way, with no marker.
fn claim_old_park(
    store: &SqliteWorkflowStore,
    candidate: &crate::workflow::ParkCandidate,
    now: i64,
) -> Result<bool, Decided> {
    let run_id = &candidate.run_id;
    match crate::suspend::begin_park_claim(
        store,
        &drive9_root(),
        run_id,
        &candidate.session_id,
        now,
    ) {
        Ok(_) => Ok(true),
        Err(OrchestratorError::InvalidState { expected, .. })
            if expected == crate::suspend::PARK_NOT_DUE =>
        {
            tracing::info!("[suspend] run '{run_id}' was decided before its old park; not parked");
            Err(Decided)
        }
        // The marker a previous pass left when its teardown did not finish. Any other row the
        // run has is left as it is, and the park is today's.
        Err(OrchestratorError::Conflict(_))
            if matches!(
                crate::suspend::get(store, run_id),
                Ok(Some(row)) if crate::suspend::is_park_marker(&row)
            ) =>
        {
            Ok(true)
        }
        Err(e) => {
            tracing::warn!("[suspend] run '{run_id}' parks the old way with no park marker: {e}");
            Ok(false)
        }
    }
}

/// The suspend half of a park (SU-R2): decide eligibility, then write the snapshot and take the
/// VM down. [`ParkWrite::OldWay`] means the run parks the old way: it was not eligible (the
/// reason is logged at info level, SU-R5) or the write failed (partial files deleted, SU-R14). In
/// both cases the run's `WRITING` row is the park-in-progress marker through the old teardown.
async fn suspend_write(
    store: &SqliteWorkflowStore,
    manager: &SessionManager,
    park: &crate::suspend::ParkConfig,
    candidate: &crate::workflow::ParkCandidate,
    session: &crate::session::SessionRecord,
    now: i64,
) -> Result<ParkWrite, Decided> {
    let run_id = &candidate.run_id;
    let reservation_expires_at =
        (candidate.reservation_expires_at != i64::MAX).then_some(candidate.reservation_expires_at);
    let (dir, diff) = match open_snapshot_write(
        store,
        park,
        run_id,
        session,
        park.settings.expires_at(now, reservation_expires_at),
        None,
        now,
    )
    .await
    {
        Ok(opened) => opened,
        Err(crate::suspend::Skip::Decided) => {
            tracing::info!("[suspend] run '{run_id}' was decided while its park began; not parked");
            return Err(Decided);
        }
        Err(reason) => {
            // The same approval check as a snapshot's row, before the old teardown: a decision
            // that came during the checks above resumes into the VM, which is left alone.
            let claimed = claim_old_park(store, candidate, now)?;
            tracing::info!("[suspend] run '{run_id}' parks the old way: suspend skipped: {reason}");
            // The receipt of the run says so once it is issued (SU-R5).
            crate::suspend::add_note_logged(store, run_id, &crate::suspend::note_skipped(&reason));
            return Ok(ParkWrite::OldWay { claimed });
        }
    };
    match manager
        .suspend_session(session.session_id.clone(), dir, diff)
        .await
    {
        Ok(workspace_head) => Ok(ParkWrite::Written(WrittenSnapshot {
            workspace_head,
            diff,
        })),
        Err(e) => {
            tracing::warn!(
                "[suspend] run '{run_id}' parks the old way: the snapshot write failed: {e}"
            );
            // The partial files go now; the row stays `WRITING`, as the park-in-progress marker,
            // until the old teardown of the VM is over, so a decision never finds the run without
            // it while the VM goes down. A row that cannot be kept goes: today's park.
            let claimed = match crate::suspend::into_park_marker(store, &drive9_root(), run_id) {
                Ok(true) => true,
                Ok(false) => false,
                Err(e) => {
                    tracing::warn!(
                        "[suspend] run '{run_id}' parks the old way with no park marker: {e}"
                    );
                    drop_snapshot(store, run_id);
                    false
                }
            };
            crate::suspend::add_note_logged(
                store,
                run_id,
                &crate::suspend::note_skipped(&crate::suspend::Skip::Unavailable(
                    "the snapshot write failed".to_string(),
                )),
            );
            Ok(ParkWrite::OldWay { claimed })
        }
    }
}

/// The approval of a park candidate was decided before its park began: the decision resumes
/// the run on its VM, and this pass neither snapshots nor shuts it down.
struct Decided;

/// The end of a snapshot write, after the workspace is reserved: records HEAD, encrypts the
/// memory file, records the size and marks the row `SUSPENDED`. A failure deletes the snapshot
/// and leaves the run parked the old way (SU-R14).
async fn suspend_finish(
    store: &SqliteWorkflowStore,
    park: &crate::suspend::ParkConfig,
    run_id: &str,
    snapshot: WrittenSnapshot,
) {
    let dir = crate::suspend::snapshot_dir(&drive9_root(), run_id);
    let key = park.master_key;
    let owned_run = run_id.to_string();
    let diff = snapshot.diff;
    let encrypted = tokio::task::spawn_blocking(move || {
        crate::suspend::seal_snapshot(&key, &owned_run, &dir, diff)
    })
    .await
    .map_err(|_| OrchestratorError::Core("Tokio task panic".to_string()))
    .and_then(|r| r);
    let sealed = encrypted.and_then(|bytes| {
        if !crate::suspend::record_head(store, run_id, &snapshot.workspace_head)? {
            return Err(OrchestratorError::Core(
                "the snapshot row went away while it was written".to_string(),
            ));
        }
        if crate::suspend::mark_suspended(store, run_id, bytes)? {
            Ok(())
        } else {
            Err(OrchestratorError::Core(
                "the snapshot row is not WRITING".to_string(),
            ))
        }
    });
    match sealed {
        Ok(()) => tracing::info!("[suspend] run '{run_id}' suspended"),
        Err(e) => {
            tracing::warn!(
                "[suspend] run '{run_id}' parks the old way: sealing the snapshot failed: {e}"
            );
            drop_snapshot(store, run_id);
            crate::suspend::add_note_logged(
                store,
                run_id,
                &crate::suspend::note_skipped(&crate::suspend::Skip::Unavailable(
                    "sealing the snapshot failed".to_string(),
                )),
            );
        }
    }
}

struct WorkspaceLeaseGuard {
    workspace_manager: Arc<vam_storage::WorkspaceManager>,
    session_id: String,
    workspace_id: String,
    keep: bool,
}

impl WorkspaceLeaseGuard {
    fn new(
        workspace_manager: Arc<vam_storage::WorkspaceManager>,
        session_id: String,
        workspace_id: String,
    ) -> Self {
        Self {
            workspace_manager,
            session_id,
            workspace_id,
            keep: false,
        }
    }
}

impl Drop for WorkspaceLeaseGuard {
    fn drop(&mut self) {
        if !self.keep {
            discard_workspace_lease(
                self.workspace_manager.as_ref(),
                &self.session_id,
                &self.workspace_id,
            );
        }
    }
}

/// How far a terminate goes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TerminateMode {
    /// Tear down the VM and settle the workspace (commit, or keep on failure).
    Full,
    /// Tear down the VM and leave the tree and the workspace lock: a stop
    /// request, whose run's finalizer settles the workspace after it has
    /// written the end of the task (see `session_end`).
    VmOnly,
    /// A suspend park (SU-R2): the VM is already paused and snapshotted, so it is killed with
    /// no guest `Shutdown`, and the workspace is settled at the last complete turn commit as a
    /// stop does. Only [`handle_suspend_session`] uses it.
    Suspend,
    /// A run's end that keeps its machine (SU-R18): the VM is paused and snapshotted, so it is
    /// killed with no guest `Shutdown`, and the tree is left to the run's finalizer, as for
    /// [`TerminateMode::VmOnly`].
    SuspendEnd,
}

/// Why a run's end could not keep its machine (SU-R18, SU-R25). On each the VM was resumed and
/// nothing of the write is left in the session's place: the run ends as today.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RunEndWriteError {
    /// The workspace image holds something the run's newest turn commit does not.
    FilesChanged,
    /// The user's stop of the run was recorded while the write was running.
    Stopped,
    /// Anything else (pause, read, snapshot or disk failed).
    Failed(String),
}

pub enum ManagerCommand {
    CreateSession {
        session_id: String,
        idempotency_key: Option<String>,
        vm_id: String,
        workspace_id: String,
        storage_profile_id: String,
        timer: Option<SharedPhaseTimer>,
        /// A pooled VM the run claimed (SU-R32); `None` for every other session.
        pool_claim: Option<crate::warm_pool::PoolClaim>,
        reply: oneshot::Sender<Result<(), OrchestratorError>>,
    },
    TerminateSession {
        session_id: String,
        mode: TerminateMode,
        reply: oneshot::Sender<Result<(), OrchestratorError>>,
    },
    PrepareEnd {
        session_id: String,
        disposition: crate::session_end::Disposition,
        reply: oneshot::Sender<Result<crate::session_end::PreparedSummary, OrchestratorError>>,
    },
    /// The user's stop of a run parked on an approval whose VM is gone: the end is
    /// written on the host, no VM is booted (AR-3.7).
    EndParked {
        end: crate::session_end::ParkedEnd,
        reply: oneshot::Sender<Result<crate::session_end::SettleOutcome, OrchestratorError>>,
    },
    CreateSnapshot {
        session_id: String,
        snapshot_id: String,
        kind: SnapshotKind,
        reply: oneshot::Sender<Result<SnapshotMetadata, OrchestratorError>>,
    },
    RestoreSession {
        snapshot_id: String,
        new_session_id: String,
        reply: oneshot::Sender<Result<(), OrchestratorError>>,
    },
    /// Suspend park (SU-R2): save the VM into `dir`, kill it and settle the workspace. The
    /// reply is the workspace HEAD after the settle.
    SuspendSession {
        session_id: String,
        dir: std::path::PathBuf,
        /// Write a `Diff` snapshot (SU-R27).
        diff: bool,
        reply: oneshot::Sender<Result<String, OrchestratorError>>,
    },
    /// A run's end that keeps its machine (SU-R18): pause, compare, snapshot into `dir` and seal
    /// it with `key`; the VM is left paused on `Ok`, which carries the size of what was kept.
    SuspendRunEnd {
        session_id: String,
        run_id: String,
        dir: std::path::PathBuf,
        key: [u8; 32],
        /// Write a `Diff` snapshot (SU-R27).
        diff: bool,
        reply: oneshot::Sender<Result<u64, RunEndWriteError>>,
    },
    PauseSession {
        session_id: String,
        reply: oneshot::Sender<Result<(), OrchestratorError>>,
    },
    ResumeSession {
        session_id: String,
        reply: oneshot::Sender<Result<(), OrchestratorError>>,
    },
}

/// The way from a store back to its manager, for a host tool that has to start a machine
/// (team-apps TA-R104, TA-R105). Weak both ways: it keeps neither the manager's loop nor the
/// store alive.
pub(crate) struct ManagerLink {
    cmd_tx: mpsc::WeakSender<ManagerCommand>,
    cid_allocator: Arc<CidAllocator>,
    store: std::sync::Weak<SqliteWorkflowStore>,
}

impl SqliteWorkflowStore {
    /// This store, shared, and its manager. `None` where no manager runs.
    pub(crate) fn machines(&self) -> Option<(Arc<SqliteWorkflowStore>, SessionManager)> {
        let link = self
            .manager_link
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let link = link.as_ref()?;
        let store = link.store.upgrade()?;
        let manager = SessionManager {
            cmd_tx: link.cmd_tx.upgrade()?,
            cid_allocator: link.cid_allocator.clone(),
            space_moves: store.space_moves.clone(),
            store: store.clone(),
        };
        Some((store, manager))
    }
}

#[derive(Clone)]
pub struct SessionManager {
    cmd_tx: mpsc::Sender<ManagerCommand>,
    cid_allocator: Arc<CidAllocator>,
    space_moves: Arc<crate::data_sets::daily::SpaceMoves>,
    store: Arc<SqliteWorkflowStore>,
}

impl SessionManager {
    pub fn new(
        store: Arc<SqliteWorkflowStore>,
        cid_allocator: Arc<CidAllocator>,
        _vmm_factory: VmmFactory,
    ) -> (Self, mpsc::Receiver<ManagerCommand>) {
        let (cmd_tx, cmd_rx) = mpsc::channel(100);
        *store
            .manager_link
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(ManagerLink {
            cmd_tx: cmd_tx.downgrade(),
            cid_allocator: cid_allocator.clone(),
            store: Arc::downgrade(&store),
        });
        (
            Self {
                space_moves: store.space_moves.clone(),
                cmd_tx,
                cid_allocator,
                store,
            },
            cmd_rx,
        )
    }

    /// Whether this node keeps a warm pool.
    pub fn has_warm_pool(&self) -> bool {
        crate::warm_pool::pool_for(&self.cid_allocator).is_some()
    }

    /// Takes one pooled VM of golden key `key` for a run about to start (SU-R32), atomically.
    /// The run then uses [`PoolClaim::session_id`](crate::warm_pool::PoolClaim) and passes the
    /// claim to [`Self::create_session_with_claim`].
    pub fn claim_pooled_vm(&self, key: &str) -> Option<crate::warm_pool::PoolClaim> {
        crate::warm_pool::pool_for(&self.cid_allocator)?.claim(key)
    }

    pub async fn create_session(
        &self,
        session_id: String,
        idempotency_key: Option<String>,
        vm_id: String,
        workspace_id: String,
        storage_profile_id: String,
        timer: Option<SharedPhaseTimer>,
    ) -> Result<(), OrchestratorError> {
        self.create_session_with_claim(
            session_id,
            idempotency_key,
            vm_id,
            workspace_id,
            storage_profile_id,
            timer,
            None,
        )
        .await
    }

    /// [`Self::create_session`] for a run that claimed a pooled VM: `session_id` is the claim's.
    /// The claim is used when the session's golden key is the VM's; otherwise, or when the claim
    /// fails, the VM is stopped and the session boots as it would without a pool (SU-R33).
    #[allow(clippy::too_many_arguments)] // the create call's inputs plus the claim
    pub async fn create_session_with_claim(
        &self,
        session_id: String,
        idempotency_key: Option<String>,
        vm_id: String,
        workspace_id: String,
        storage_profile_id: String,
        timer: Option<SharedPhaseTimer>,
        pool_claim: Option<crate::warm_pool::PoolClaim>,
    ) -> Result<(), OrchestratorError> {
        // Waits here and not in the manager's loop, which starts the machines of all Spaces
        // (DS-R260).
        let _start = self.space_moves.begin_start(&workspace_id).await;
        let (reply, rx) = oneshot::channel();
        self.cmd_tx
            .send(ManagerCommand::CreateSession {
                session_id,
                idempotency_key,
                vm_id,
                workspace_id,
                storage_profile_id,
                timer,
                pool_claim,
                reply,
            })
            .await
            .map_err(|_| OrchestratorError::Core("SessionManager channel closed".to_string()))?;
        rx.await.map_err(|_| {
            OrchestratorError::Core("SessionManager reply channel closed".to_string())
        })?
    }

    pub async fn terminate_session(&self, session_id: String) -> Result<(), OrchestratorError> {
        self.terminate_session_with(session_id, TerminateMode::Full)
            .await
    }

    /// Takes the VM down for a stop request and leaves the workspace to the
    /// run's finalizer ([`TerminateMode::VmOnly`]).
    pub async fn stop_session_vm(&self, session_id: String) -> Result<(), OrchestratorError> {
        self.terminate_session_with(session_id, TerminateMode::VmOnly)
            .await
    }

    /// [`Self::stop_session_vm`] for a VM that [`Self::suspend_run_end`] paused and snapshotted:
    /// no guest `Shutdown` is sent (the guest is paused, and its state is in the snapshot).
    pub async fn kill_suspended_vm(&self, session_id: String) -> Result<(), OrchestratorError> {
        self.terminate_session_with(session_id, TerminateMode::SuspendEnd)
            .await
    }

    async fn terminate_session_with(
        &self,
        session_id: String,
        mode: TerminateMode,
    ) -> Result<(), OrchestratorError> {
        let (reply, rx) = oneshot::channel();
        self.cmd_tx
            .send(ManagerCommand::TerminateSession {
                session_id,
                mode,
                reply,
            })
            .await
            .map_err(|_| OrchestratorError::Core("SessionManager channel closed".to_string()))?;
        rx.await.map_err(|_| {
            OrchestratorError::Core("SessionManager reply channel closed".to_string())
        })?
    }

    /// First phase of a run's end: fixes the files the end commit holds, with
    /// the VM already down, and keeps the plan for the settle that follows
    /// (see `session_end`). The summary is what the finalizer writes into the
    /// conversation before the files are composed into HEAD.
    pub async fn prepare_session_end(
        &self,
        session_id: String,
        disposition: crate::session_end::Disposition,
    ) -> Result<crate::session_end::PreparedSummary, OrchestratorError> {
        let (reply, rx) = oneshot::channel();
        self.cmd_tx
            .send(ManagerCommand::PrepareEnd {
                session_id,
                disposition,
                reply,
            })
            .await
            .map_err(|_| OrchestratorError::Core("SessionManager channel closed".to_string()))?;
        rx.await.map_err(|_| {
            OrchestratorError::Core("SessionManager reply channel closed".to_string())
        })?
    }

    /// Ends a run parked on an approval on the host, with no VM
    /// ([`crate::session_end::end_parked_on_host`]).
    pub async fn end_parked_on_host(
        &self,
        end: crate::session_end::ParkedEnd,
    ) -> Result<crate::session_end::SettleOutcome, OrchestratorError> {
        let (reply, rx) = oneshot::channel();
        self.cmd_tx
            .send(ManagerCommand::EndParked { end, reply })
            .await
            .map_err(|_| OrchestratorError::Core("SessionManager channel closed".to_string()))?;
        rx.await.map_err(|_| {
            OrchestratorError::Core("SessionManager reply channel closed".to_string())
        })?
    }

    pub async fn create_snapshot(
        &self,
        session_id: String,
        snapshot_id: String,
        kind: SnapshotKind,
    ) -> Result<SnapshotMetadata, OrchestratorError> {
        let (reply, rx) = oneshot::channel();
        self.cmd_tx
            .send(ManagerCommand::CreateSnapshot {
                session_id,
                snapshot_id,
                kind,
                reply,
            })
            .await
            .map_err(|_| OrchestratorError::Core("SessionManager channel closed".to_string()))?;
        rx.await.map_err(|_| {
            OrchestratorError::Core("SessionManager reply channel closed".to_string())
        })?
    }

    pub async fn restore_session(
        &self,
        snapshot_id: String,
        new_session_id: String,
    ) -> Result<(), OrchestratorError> {
        // As in `create_session_with_claim`. A snapshot that can't be read is refused below.
        let _start = match self.store.load_snapshot_meta(&snapshot_id) {
            Ok(meta) => Some(self.space_moves.begin_start(&meta.workspace_id).await),
            Err(_) => None,
        };
        let (reply, rx) = oneshot::channel();
        self.cmd_tx
            .send(ManagerCommand::RestoreSession {
                snapshot_id,
                new_session_id,
                reply,
            })
            .await
            .map_err(|_| OrchestratorError::Core("SessionManager channel closed".to_string()))?;
        rx.await.map_err(|_| {
            OrchestratorError::Core("SessionManager reply channel closed".to_string())
        })?
    }

    /// Saves the parked session's VM into the snapshot folder `dir` and takes it down (SU-R2):
    /// pause, `create_snapshot` (`vm_state.bin`, `vm_mem.bin`), the session's disk image moved to
    /// `dir/disk.ext4`, the VMM killed with no guest `Shutdown`, the workspace settled at the last
    /// complete turn commit. Returns the workspace HEAD after the settle. On an error nothing of
    /// the write is left in the session's place (the disk image is back, a paused VM is resumed);
    /// the caller deletes `dir` and parks the old way.
    pub async fn suspend_session(
        &self,
        session_id: String,
        dir: std::path::PathBuf,
        diff: bool,
    ) -> Result<String, OrchestratorError> {
        let (reply, rx) = oneshot::channel();
        self.cmd_tx
            .send(ManagerCommand::SuspendSession {
                session_id,
                dir,
                diff,
                reply,
            })
            .await
            .map_err(|_| OrchestratorError::Core("SessionManager channel closed".to_string()))?;
        rx.await.map_err(|_| {
            OrchestratorError::Core("SessionManager reply channel closed".to_string())
        })?
    }

    /// The first half of a run's end that keeps its machine (SU-R18): pauses the VM, reads the
    /// live workspace from the paused image and compares it with the run's newest complete turn
    /// commit (taken with the guest frozen, so what it holds is flushed); only when the two match
    /// writes the snapshot (`vm_state.bin`, `vm_mem.bin`), links the session's disk image as
    /// `dir/disk.ext4` and seals the three files with `key` (SU-R16). Returns the folder's size.
    /// The VM stays paused on `Ok`, for [`Self::kill_suspended_vm`]; on an error it is resumed
    /// and no file of the write is left. A stop of the run recorded meanwhile ends the write
    /// with [`RunEndWriteError::Stopped`] (SU-R25).
    pub async fn suspend_run_end(
        &self,
        session_id: String,
        run_id: String,
        dir: std::path::PathBuf,
        key: [u8; 32],
        diff: bool,
    ) -> Result<u64, RunEndWriteError> {
        let (reply, rx) = oneshot::channel();
        let closed = || RunEndWriteError::Failed("SessionManager channel closed".to_string());
        self.cmd_tx
            .send(ManagerCommand::SuspendRunEnd {
                session_id,
                run_id,
                dir,
                key,
                diff,
                reply,
            })
            .await
            .map_err(|_| closed())?;
        rx.await.map_err(|_| closed())?
    }

    pub async fn pause_session(&self, session_id: String) -> Result<(), OrchestratorError> {
        let (reply, rx) = oneshot::channel();
        self.cmd_tx
            .send(ManagerCommand::PauseSession { session_id, reply })
            .await
            .map_err(|_| OrchestratorError::Core("SessionManager channel closed".to_string()))?;
        rx.await.map_err(|_| {
            OrchestratorError::Core("SessionManager reply channel closed".to_string())
        })?
    }

    pub async fn resume_session(&self, session_id: String) -> Result<(), OrchestratorError> {
        let (reply, rx) = oneshot::channel();
        self.cmd_tx
            .send(ManagerCommand::ResumeSession { session_id, reply })
            .await
            .map_err(|_| OrchestratorError::Core("SessionManager channel closed".to_string()))?;
        rx.await.map_err(|_| {
            OrchestratorError::Core("SessionManager reply channel closed".to_string())
        })?
    }
}

#[allow(clippy::too_many_arguments)] // flat parameter list is the established call shape; a params struct would change callers
pub async fn run_manager_loop(
    store: Arc<SqliteWorkflowStore>,
    vault: Arc<crate::secrets::SecretsVault>,
    cid_allocator: Arc<CidAllocator>,
    vmm_factory: VmmFactory,
    workspace_manager: Arc<vam_storage::WorkspaceManager>,
    catalog_cache: Arc<crate::session::ToolCatalogCache>,
    net_pool: Arc<NetResourcePool>,
    mut rx: mpsc::Receiver<ManagerCommand>,
    telemetry_capture: vam_telemetry::TelemetryCapture,
) {
    crate::data_sets::starting::bind(&store, &workspace_manager);
    while let Some(cmd) = rx.recv().await {
        match cmd {
            ManagerCommand::CreateSession {
                session_id,
                idempotency_key,
                vm_id,
                workspace_id,
                storage_profile_id,
                timer,
                pool_claim,
                reply,
            } => {
                let res = handle_create_session(
                    store.clone(),
                    vault.clone(),
                    cid_allocator.clone(),
                    vmm_factory.clone(),
                    workspace_manager.clone(),
                    catalog_cache.clone(),
                    net_pool.clone(),
                    session_id,
                    idempotency_key,
                    vm_id,
                    workspace_id,
                    storage_profile_id,
                    timer,
                    telemetry_capture,
                    pool_claim,
                )
                .await;
                let _ = reply.send(res);
            }
            ManagerCommand::TerminateSession {
                session_id,
                mode,
                reply,
            } => {
                let res = handle_terminate_session(
                    store.clone(),
                    cid_allocator.clone(),
                    vmm_factory.clone(),
                    workspace_manager.clone(),
                    net_pool.clone(),
                    session_id,
                    mode,
                )
                .await;
                let _ = reply.send(res);
            }
            ManagerCommand::PrepareEnd {
                session_id,
                disposition,
                reply,
            } => {
                let res = handle_prepare_end(
                    store.clone(),
                    workspace_manager.clone(),
                    session_id,
                    disposition,
                )
                .await;
                let _ = reply.send(res);
            }
            ManagerCommand::EndParked { end, reply } => {
                let res =
                    crate::session_end::end_parked_on_host(&store, &workspace_manager, end).await;
                let _ = reply.send(res);
            }
            ManagerCommand::CreateSnapshot {
                session_id,
                snapshot_id,
                kind,
                reply,
            } => {
                let res = handle_create_snapshot(
                    store.clone(),
                    cid_allocator.clone(),
                    vmm_factory.clone(),
                    workspace_manager.clone(),
                    session_id,
                    snapshot_id,
                    kind,
                )
                .await;
                let _ = reply.send(res);
            }
            ManagerCommand::RestoreSession {
                snapshot_id,
                new_session_id,
                reply,
            } => {
                let res = handle_restore_session(
                    store.clone(),
                    vault.clone(),
                    cid_allocator.clone(),
                    vmm_factory.clone(),
                    workspace_manager.clone(),
                    catalog_cache.clone(),
                    net_pool.clone(),
                    snapshot_id,
                    new_session_id,
                    telemetry_capture,
                )
                .await;
                let _ = reply.send(res);
            }
            ManagerCommand::SuspendSession {
                session_id,
                dir,
                diff,
                reply,
            } => {
                let res = handle_suspend_session(
                    store.clone(),
                    cid_allocator.clone(),
                    vmm_factory.clone(),
                    workspace_manager.clone(),
                    net_pool.clone(),
                    session_id,
                    dir,
                    diff,
                )
                .await;
                let _ = reply.send(res);
            }
            ManagerCommand::SuspendRunEnd {
                session_id,
                run_id,
                dir,
                key,
                diff,
                reply,
            } => {
                let res = handle_suspend_run_end(
                    store.clone(),
                    vmm_factory.clone(),
                    workspace_manager.clone(),
                    session_id,
                    run_id,
                    dir,
                    key,
                    diff,
                )
                .await;
                let _ = reply.send(res);
            }
            ManagerCommand::PauseSession { session_id, reply } => {
                let res =
                    handle_pause_session(store.clone(), vmm_factory.clone(), session_id).await;
                let _ = reply.send(res);
            }
            ManagerCommand::ResumeSession { session_id, reply } => {
                let res =
                    handle_resume_session(store.clone(), vmm_factory.clone(), session_id).await;
                let _ = reply.send(res);
            }
        }
    }
}

/// Writes the connector files of the session's skills into the staged catalog tree
/// ([`crate::skill_connector_file::write_connector_files`]); on an error the session is settled
/// `Failed` before the error is returned, as the other pre-boot failures are, so the row does not
/// stay `Creating` until reconciliation.
fn stage_connector_files(
    store: &SqliteWorkflowStore,
    session_id: &str,
    catalog_root: &std::path::Path,
    skill_urns: &[String],
    seed_dir: Option<&std::path::Path>,
) -> Result<usize, OrchestratorError> {
    crate::skill_connector_file::write_connector_files(store, catalog_root, skill_urns, seed_dir)
        .inspect_err(|err| {
            eprintln!("[orchestrator] session {session_id}: connector files not staged: {err}");
            let _ = store.update_observed_state(session_id, crate::session::ObservedState::Failed);
        })
}

#[allow(clippy::too_many_arguments)] // flat parameter list is the established call shape; a params struct would change callers
async fn handle_create_session(
    store: Arc<SqliteWorkflowStore>,
    vault: Arc<crate::secrets::SecretsVault>,
    cid_allocator: Arc<CidAllocator>,
    vmm_factory: VmmFactory,
    workspace_manager: Arc<vam_storage::WorkspaceManager>,
    catalog_cache: Arc<crate::session::ToolCatalogCache>,
    net_pool: Arc<NetResourcePool>,
    session_id: String,
    idempotency_key: Option<String>,
    vm_id: String,
    workspace_id: String,
    storage_profile_id: String,
    timer: Option<SharedPhaseTimer>,
    telemetry_capture: vam_telemetry::TelemetryCapture,
    mut pool_claim: Option<crate::warm_pool::PoolClaim>,
) -> Result<(), OrchestratorError> {
    let boot_start_instant = std::time::Instant::now();
    // 1. Commit row to DB first (CREATING state). Satisfies O05 (durable before physical).
    let store_clone = store.clone();
    let session_id_clone = session_id.clone();
    let idempotency_key_clone = idempotency_key.clone();
    let vm_id_for_db = vm_id.clone();
    let vm_id_for_config = vm_id.clone();
    let workspace_id_clone = workspace_id.clone();
    let storage_profile_id_clone = storage_profile_id.clone();

    let maybe_existing = tokio::task::spawn_blocking(move || {
        store_clone.create_session(
            &session_id_clone,
            idempotency_key_clone.as_deref(),
            &vm_id_for_db,
            &workspace_id_clone,
            &storage_profile_id_clone,
        )
    })
    .await
    .map_err(|_| OrchestratorError::Core("Tokio task panic".to_string()))??;

    mark_shared(&timer, "sqlite_create_session");

    if let Some(existing) = maybe_existing {
        if !matches!(
            existing.observed_state,
            crate::session::ObservedState::Creating | crate::session::ObservedState::Booting
        ) {
            return Ok(());
        }
    }

    // Preflight before any CID, TAP or VM exists: a run's session whose agent
    // cannot be resolved fails closed here. `spawn_session_brokers` resolves
    // again and is the authoritative gate.
    if let Err(err) = resolve_session_identity(&store, &session_id, &workspace_id) {
        eprintln!("[orchestrator] session {session_id} refused: {err}");
        let _ = store.update_observed_state(&session_id, crate::session::ObservedState::Failed);
        return Err(err);
    }

    // A machine in an app's own place gets nothing of the owner's workspaces, so no files of the
    // owner's connectors (team-apps, "Safety").
    let in_place = store.is_app_place(&workspace_id)?;

    reclaim_stale_workspace_lock(&store, &workspace_id, &session_id);
    let mut workspace_lease = WorkspaceLeaseGuard::new(
        workspace_manager.clone(),
        session_id.clone(),
        workspace_id.clone(),
    );

    // Crash recovery: restore HEAD from snapshot only when HEAD is missing.
    if let Err(e) = restore_head_from_snapshot_if_missing(&store, &workspace_id) {
        eprintln!(
            "[orchestrator] workspace '{}' HEAD restore skipped: {}",
            workspace_id, e
        );
    }

    // Drive9 materialization and ext4 image build
    let workspace_id_clone2 = workspace_id.clone();
    let session_id_clone2 = session_id.clone();
    let storage_profile_id_clone2 = storage_profile_id.clone();
    let timer_materialize = timer.clone();
    let workspace_manager_materialize = workspace_manager.clone();
    let store_app_data = store.clone();
    let seed_label = seed_label(&store, &session_id, &workspace_id);
    let seed_dir_for_materialize = resolve_seed_dir(&seed_label);

    // The company's rules for apps (FA-R204), read once, so both places that write the guide give
    // the same text (FA-R207).
    let app_rules = crate::app_rules::noted_for_session(&store, &session_id);

    // Which skill each folder holds: a company's key works only through some skills (KT-R427).
    let mut staged_skills = std::collections::HashMap::new();
    let catalog_skills = {
        let session_dir = workspace_manager.layout().session_dir(&session_id);
        let overlay_root = session_dir.join("catalog-skills");
        std::fs::create_dir_all(&overlay_root).map_err(OrchestratorError::Io)?;
        let mcp_session_owner = store
            .session_secret_principal(&session_id)
            .unwrap_or_else(|_| crate::users::LOCAL_USER_ID.to_string());
        // Write synthetic `hosted-<broker>` skills before Drive9 image build so the
        // guest catalog can `load_skill` them (seed_hsp after materialize is host-only).
        let web_enabled = crate::web_admission::session_web_enabled(&store, &session_id, None);
        crate::hsp_store::seed_hsp_skills(&overlay_root, &store, web_enabled)?;
        crate::pages_skill::seed_or_log(&overlay_root, &app_rules);
        if !in_place {
            crate::mcp_registry::seed_mcp_skills(
                &overlay_root,
                &store,
                &session_id,
                &mcp_session_owner,
            )?;
        }

        if let Some(agent_urn) = store.find_agent_urn_for_session(&session_id)? {
            let session_owner = store
                .session_owner_user_id(&session_id)
                .unwrap_or_else(|_| crate::users::LOCAL_USER_ID.to_string());
            let run_spec = store
                .find_run_id_for_session(&session_id)?
                .and_then(|run_id| store.get_run_spec_context(&run_id).ok())
                .and_then(|(json, _, _)| json)
                .and_then(|json| {
                    vam_spec::encoding::json_to_proto::<vam_spec::v1::RunSpec>(
                        "vam.v1.RunSpec",
                        &json,
                    )
                    .ok()
                });

            let mut agent = match &run_spec {
                Some(spec) => crate::catalog_resolve::load_admitted_agent(
                    &store,
                    spec,
                    &agent_urn,
                    &session_owner,
                    false,
                )?,
                None => store
                    .get_agent_admitted(&agent_urn, &session_owner, false)
                    .or_else(|_| store.get_agent(&agent_urn))?,
            };
            if let Some(spec) = &run_spec {
                crate::catalog_resolve::overlay_resolved_refs(&mut agent, spec);
            }
            if !agent.skill_refs.is_empty() {
                // Same owner and mode the run recorded its pins with.
                let (resolve_owner, resolve_mode) = match &run_spec {
                    Some(spec) => {
                        let context = crate::catalog_resolve::run_resolve_context(
                            &store,
                            spec,
                            &session_owner,
                        );
                        crate::catalog_resolve::require_no_draft_pins(spec, context.1)?;
                        context
                    }
                    None => (
                        session_owner.clone(),
                        crate::catalog_resolve::ResolveMode::Release,
                    ),
                };
                crate::skill_package_resolve::resolve_agent_skill_refs(
                    &store,
                    &agent,
                    &session_dir,
                    seed_dir_for_materialize.as_deref(),
                    &resolve_owner,
                    resolve_mode,
                )?;
                staged_skills =
                    crate::skill_package_resolve::staged_skills(&agent, |urn, version| {
                        crate::skill_package_resolve::has_package(&store, urn, version)
                    });
                // A skill that needs a company-address connector learns its host from a file
                // next to its manifest (CN-6.5). It must be written here, into the staged tree
                // `materialize` builds the guest's skills drive from, not after it. The names
                // come from the agent's skill URNs.
                let skill_urns: Vec<String> = agent
                    .skill_refs
                    .iter()
                    .filter_map(|r| r.resource_id.as_ref().map(|id| id.urn.clone()))
                    .collect();
                stage_connector_files(
                    &store,
                    &session_id,
                    &overlay_root,
                    &skill_urns,
                    seed_dir_for_materialize.as_deref(),
                )?;
            }
        }

        if overlay_root
            .read_dir()
            .map(|mut entries| entries.next().is_some())
            .unwrap_or(false)
        {
            Some(overlay_root)
        } else {
            None
        }
    };

    // The guest todo file starts as the run's own thread board (HH-R25, HH-R26).
    let todo_seed = {
        let scope = crate::task_board::seed_scope(&store, &session_id);
        crate::task_board::todo_seed(&store, &session_id, &scope)
    };

    let drive9_image_path =
        tokio::task::spawn_blocking(move || -> Result<std::path::PathBuf, OrchestratorError> {
            let quota = if storage_profile_id_clone2 == "default" {
                1024 * 1024 * 1024 // 1 GiB
            } else {
                512 * 1024 * 1024 // 512 MiB
            };

            let profile =
                vam_storage::StorageProfile::new(storage_profile_id_clone2.clone(), quota);
            let seed_dir = resolve_seed_dir(&seed_label);

            let app_data = crate::data_sets::saving::DataSession {
                store: &store_app_data,
                wm: &workspace_manager_materialize,
                space_id: &workspace_id_clone2,
                session_id: &session_id_clone2,
            };
            // From here to the end of the session the workspace is this session's.
            workspace_manager_materialize
                .acquire_lock(&workspace_id_clone2, &session_id_clone2)
                .map_err(|e| {
                    OrchestratorError::Core(format!("Workspace materialization failed: {e}"))
                })?;
            app_data.move_before_start()?;

            let mut materialize_steps = Vec::new();
            let timing_sink = Some(&mut materialize_steps as &mut Vec<(&'static str, u128)>);
            let _session_dir = workspace_manager_materialize
                .materialize_seeded(
                    &session_id_clone2,
                    &workspace_id_clone2,
                    &profile,
                    seed_dir.as_deref(),
                    catalog_skills.as_deref(),
                    todo_seed.as_deref(),
                    timing_sink,
                )
                .map_err(|e| {
                    OrchestratorError::Core(format!("Workspace materialization failed: {}", e))
                })?;

            merge_shared(&timer_materialize, materialize_steps);

            app_data.put_in(quota)?;
            crate::app_place::make_app_folder(
                &store_app_data,
                &workspace_manager_materialize,
                &workspace_id_clone2,
                &session_id_clone2,
            )?;
            match crate::app_data::refused_folders(
                &workspace_manager_materialize,
                &workspace_id_clone2,
            ) {
                Ok(refused) => {
                    crate::app_data::emit_refused(&store_app_data, &session_id_clone2, &refused)
                }
                Err(e) => tracing::warn!(
                    session = %session_id_clone2,
                    "refused app data folders not looked for at session start: {e}"
                ),
            }

            Ok(workspace_manager_materialize
                .layout()
                .session_image_path(&session_id_clone2))
        })
        .await
        .map_err(|_| OrchestratorError::Core("Tokio task panic".to_string()))
        .and_then(|r| r);

    mark_shared(&timer, "spawn_blocking_materialize");

    let drive9_image_path = match drive9_image_path {
        Ok(p) => p,
        Err(e) => {
            let _ = store.update_observed_state(&session_id, crate::session::ObservedState::Failed);
            return Err(e);
        }
    };

    // Seed host-authoritative tool catalog (builtins + materialized skills).
    {
        let store_catalog = store.clone();
        let session_id_catalog = session_id.clone();
        let catalog_cache_seed = catalog_cache.clone();
        let workspace_manager_catalog = workspace_manager.clone();
        let mcp_owner_catalog = store
            .session_secret_principal(&session_id)
            .unwrap_or_else(|_| crate::users::LOCAL_USER_ID.to_string());
        let catalog_seed = tokio::task::spawn_blocking(move || -> Result<(), OrchestratorError> {
            let layout = workspace_manager_catalog.layout();
            let skills_dir = layout
                .session_dir(&session_id_catalog)
                .join("materialized/skills");
            // Seed synthetic HSP skills before digest/parse so guest scan_catalog can list them.
            let web_enabled = crate::web_admission::session_web_enabled(
                &store_catalog,
                &session_id_catalog,
                None,
            );
            // The directory backend sealed `skills/` read-only at materialize: unseal it just
            // for these rewrites (a non-root vamd gets EACCES otherwise; root does not).
            let mcp_plan = vam_storage::with_skills_writable(&skills_dir, || {
                crate::hsp_store::seed_hsp_skills(&skills_dir, &store_catalog, web_enabled)?;
                crate::pages_skill::seed_or_log(&skills_dir, &app_rules);
                if in_place {
                    return Ok(Vec::new());
                }
                crate::mcp_registry::seed_mcp_skills(
                    &skills_dir,
                    &store_catalog,
                    &session_id_catalog,
                    &mcp_owner_catalog,
                )
            })?;
            let skills_digest = vam_storage::skills_digest_from_dir(&skills_dir);
            // `post_message` and `show` join the builtins, so a skill or MCP tool of the
            // same name fails closed in the merge.
            let mut builtins = crate::session::builtin_tool_catalog();
            crate::session::gate_image_tools(&mut builtins, &store_catalog, &session_id_catalog);
            crate::session::gate_find_tools(&mut builtins, &store_catalog, &session_id_catalog);
            crate::session::gate_triage(&mut builtins, &store_catalog, &session_id_catalog);
            // `read_threads`: only for a person's run in a thread a person or a schedule
            // started; kept like the outbox tools unless a rule names it.
            crate::session::gate_read_threads(&mut builtins, &store_catalog, &session_id_catalog);
            builtins.extend(crate::outbox::catalog_entries());
            // In the catalog only for an agent with an explicit allow rule (a same-name skill tool fails closed); a permission
            // rule on `builtin:notifications_list` decides whether it is offered.
            if crate::notifications_tool::session_opted_in(&store_catalog, &session_id_catalog)
                .unwrap_or(false)
            {
                builtins.push(crate::notifications_tool::catalog_entry());
            }
            // `memory`: read-only, decided like any built-in (a deny rule or `default: deny`
            // leaves it out of the agent's tools); the entrypoint names the kinds on offer.
            builtins.push(crate::memory_tool::catalog_entry());
            // `note_gap` (GN4): read-only, kept like the outbox tools unless a rule names it;
            // the run's harness switch `tools.noteGap` decides whether the guest offers it.
            builtins.push(crate::gap_notes::note_gap_catalog_entry());
            // `page_publish`: decided like any built-in (a rule on `builtin:page_publish`).
            builtins.push(crate::page_publish::catalog_entry());
            // `background_start`: decided like any built-in (a rule on `builtin:background_start`,
            // a deny rule or `default: deny` leaves it out); it always asks first (BG-R5).
            builtins.push(crate::background::catalog_entry());
            // `use_app`: decided like any built-in, and only in the owner's own workspace.
            crate::session::gate_use_app(&mut builtins, &store_catalog, &session_id_catalog);
            // `pin_app`: only for the person's own assistant with a rule for exactly this tool.
            crate::session::gate_pin_app(&mut builtins, &store_catalog, &session_id_catalog);
            // `open_thread`: only for an agent with a rule for exactly this tool, in a run the
            // person or their schedule started, or the report of a hand-off.
            crate::session::gate_open_thread(&mut builtins, &store_catalog, &session_id_catalog);
            // `delegate_run`: only for an agent whose policy names `builtin:delegate_run` with
            // allow or ask (owner decision 3), whatever the run's source.
            if crate::delegation::session_opted_in(&store_catalog, &session_id_catalog)
                .unwrap_or(false)
            {
                builtins.push(crate::delegation::catalog_entry());
            }
            // `ask_person`: only for an agent whose policy names `builtin:ask_person` with
            // exactly `ask` (an allow, a default or a wildcard never offers it).
            if crate::ask_person::session_opted_in(&store_catalog, &session_id_catalog)
                .unwrap_or(false)
            {
                builtins.push(crate::ask_person::catalog_entry());
            }
            // `request_reply` / `request_decline`: each only for an agent whose policy names its
            // own `builtin:` target with exactly `ask`.
            for tool in [
                crate::request_reply::Tool::Reply,
                crate::request_reply::Tool::Decline,
            ] {
                if crate::request_reply::session_opted_in(&store_catalog, &session_id_catalog, tool)
                    .unwrap_or(false)
                {
                    builtins.push(crate::request_reply::catalog_entry(tool));
                }
            }
            // Hosted tools come from the SQLite overlay; filter skill-seeded hosted:
            // entries to avoid merge collisions with list_hsp_catalog_entries.
            let skills: Vec<_> = catalog_cache_seed
                .skills_for_digest(&skills_digest, &skills_dir)
                .into_iter()
                .filter(|entry| !entry.entrypoint.starts_with("hosted:"))
                .collect();
            let hosted = store_catalog.list_hsp_catalog_entries(web_enabled)?;
            let mut catalog = crate::session::merge_tool_catalog(builtins, skills, hosted)?;
            if let Some(run_id) = store_catalog.find_run_id_for_session(&session_id_catalog)? {
                let bound = store_catalog.get_playbook_run(&run_id)?.is_some();
                // A run that offers playbooks gets the step tools too: they stay
                // inert (the host refuses them) until `start_playbook` binds one.
                let offers = !bound
                    && !crate::playbook_activation::run_attached(&store_catalog, &run_id)
                        .is_empty();
                if offers {
                    catalog.push(crate::session::ToolCatalogEntry {
                        tool_name: crate::playbook_activation::START_PLAYBOOK_TOOL.to_string(),
                        command: "host".to_string(),
                        entrypoint: crate::playbook_activation::START_PLAYBOOK_TOOL.to_string(),
                        digest: vam_spec::validation::host_tool_digest(
                            crate::playbook_activation::START_PLAYBOOK_TOOL,
                        ),
                        side_effect: vam_spec::v1::SideEffectClass::MutableLocal as i32,
                        skill_name: String::new(),
                        approval_required: false,
                        brings_outside_words: false,
                    });
                }
                if bound || offers {
                    for tool_name in ["step_complete", "run_step", "check_playbook_finish"] {
                        let side_effect = if tool_name == "check_playbook_finish" {
                            vam_spec::v1::SideEffectClass::ReadOnly as i32
                        } else {
                            vam_spec::v1::SideEffectClass::MutableLocal as i32
                        };
                        catalog.push(crate::session::ToolCatalogEntry {
                            tool_name: tool_name.to_string(),
                            command: "host".to_string(),
                            entrypoint: tool_name.to_string(),
                            digest: vam_spec::validation::host_tool_digest(tool_name),
                            side_effect,
                            skill_name: String::new(),
                            approval_required: false,
                            brings_outside_words: false,
                        });
                    }
                }
            }
            store_catalog.record_tool_catalog(&session_id_catalog, &catalog)?;
            // What each skill tool declared it may reach through a connection, as of this boot.
            // The skills' cards, checked once for this session (a run reads only these).
            crate::skill_cards::seed_session(&session_id_catalog, &skills_dir);
            // A templated shape host stays templated in the session's record: it is filled with the
            // node's company address when each call's window opens (`connection_egress::record_intent`,
            // CN-6.4), so a run that waits for the member to connect, or for the admin to enter the
            // address, and then resumes in this session is judged against the address as it is then.
            let found = crate::connection_egress::shapes_by_folder(&skills_dir);
            let shapes: Vec<_> = found.iter().map(|(_, row)| row.clone()).collect();
            store_catalog.record_tool_egress(&session_id_catalog, &shapes)?;
            store_catalog.record_tool_skills(&session_id_catalog, &found, &staged_skills)?;
            // Guest tool name -> permission target, kept for the life of the
            // session and stamped on approvals (AX-5.3b).
            crate::session_targets::assemble_session_targets(
                &store_catalog,
                &session_id_catalog,
                &catalog,
                &mcp_plan,
            )
        })
        .await
        .map_err(|_| OrchestratorError::Core("Tokio task panic".to_string()))?;
        if let Err(e) = catalog_seed {
            let _ = store.update_observed_state(&session_id, crate::session::ObservedState::Failed);
            return Err(e);
        }
    }
    mark_shared(&timer, "spawn_blocking_tool_catalog");

    // The image and VM size this run asked for (VAM image I2). A session with no row boots the
    // node's default image at the default size, as before. An image the node no longer holds
    // fails the run here: it never falls back to another machine.
    let run_image = store.session_image(&session_id).ok().flatten();
    let (run_rootfs, run_vcpu, run_mem_mib) = match &run_image {
        Some(i) => match crate::node_base::rootfs_of(&i.image) {
            Ok(path) => (
                path.unwrap_or_else(crate::golden::resolve_rootfs_path),
                i.vcpu,
                i.mem_mib,
            ),
            Err(e) => {
                let _ =
                    store.update_observed_state(&session_id, crate::session::ObservedState::Failed);
                return Err(e);
            }
        },
        None => (
            crate::golden::resolve_rootfs_path(),
            crate::golden::GOLDEN_VCPU,
            crate::golden::GOLDEN_MEM_MIB,
        ),
    };
    // The run's own snapshot first, when it has one and it is usable (SU-R6, SU-R8).
    let suspended_boot = prepare_suspended_boot(
        &store,
        &workspace_manager,
        &session_id,
        &workspace_id,
        &run_rootfs,
        run_vcpu,
        run_mem_mib,
        // A fresh run's session (the start path names its key `run-session-…`) may boot on its
        // thread's kept machine; a resumed one never does.
        idempotency_key
            .as_deref()
            .is_some_and(|key| key.starts_with("run-session-")),
    )
    .await;
    let golden_candidate = match crate::golden::resolve_restore_candidate_for(
        &drive9_root(),
        &storage_profile_id,
        &drive9_image_path,
        &run_rootfs,
        run_vcpu,
        run_mem_mib,
    ) {
        Ok(candidate) => {
            eprintln!(
                "[orchestrator] session '{}' boot path: golden (key {})",
                session_id, candidate.meta.key
            );
            Some(candidate)
        }
        Err(reason) => {
            eprintln!(
                "[orchestrator] session '{}' boot path: cold ({})",
                session_id, reason
            );
            None
        }
    };

    // 2. Allocate the session's slot (RR-R1). Every session, golden or cold, takes a
    // free CID from the allocator; it keys `sessions.guest_cid` (UNIQUE among live
    // rows) and the TAP subnet. A golden-restored guest keeps the CID baked into the
    // snapshot inside the VM: the host never reaches a guest by CID (each VM has its
    // own vsock socket, loaded with `vsock_override`), so many restores can run at once.
    // Hold the snapshot against eviction until the restore is done.
    let golden_lease = golden_candidate
        .as_ref()
        .map(|g| crate::golden::lease(&g.meta.key));
    // A pooled VM the run claimed (SU-R32) is used when this session boots from the golden
    // snapshot the VM was loaded from. Any other case stops it before anything else boots under
    // the same id (SU-R33): a session that resumes its own snapshot, boots cold, or needs another
    // golden key.
    let pool_refill = pool_claim.as_ref().map(|claim| claim.pool().clone());
    let unusable = pool_claim
        .as_ref()
        .and_then(|claim| match (&golden_candidate, claim.vm()) {
            _ if suspended_boot.is_some() => Some("the run resumes from a snapshot".to_string()),
            (_, None) => Some("the pooled VM is gone".to_string()),
            (_, Some(vm)) if vm.session_id != session_id => {
                Some("the claim is for another session".to_string())
            }
            (None, _) => Some("the run does not boot from a golden snapshot".to_string()),
            (Some(golden), Some(vm)) if golden.meta.key != vm.golden_key => {
                Some("the run needs another golden snapshot".to_string())
            }
            _ => None,
        });
    if let Some(reason) = unusable {
        if let Some(mut claim) = pool_claim.take() {
            eprintln!("[pool] claim fell back: {reason}");
            let confirmed = match claim.stopper(&format!("claim fell back: {reason}")) {
                Some(job) => tokio::task::spawn_blocking(job)
                    .await
                    .map_err(|_| OrchestratorError::Core("Tokio task panic".to_string()))?,
                None => true,
            };
            if let Some(pool) = &pool_refill {
                pool.refill_in_background();
            }
            if !confirmed {
                let _ =
                    store.update_observed_state(&session_id, crate::session::ObservedState::Failed);
                return Err(pool_vm_not_gone());
            }
        }
    }
    let allocated = if let Some(claim) = pool_claim.as_mut() {
        // The pooled VM's slot is the session's: no second one is taken.
        let slot = claim.vm().map(|vm| vm.slot);
        claim.hand_slot_to_session();
        slot.ok_or_else(|| vam_core::VamCoreError::InvalidConfig("pooled VM is gone".into()))
    } else {
        match cid_allocator.allocate() {
            Ok(cid) => Ok(cid),
            Err(first) => {
                // SU-R34: a node with no free slot gives up one pooled VM, then tries once more.
                let a = cid_allocator.clone();
                let freed = crate::warm_pool::pool_for(&cid_allocator).is_some()
                    && tokio::task::spawn_blocking(move || crate::warm_pool::free_one_slot(&a))
                        .await
                        .unwrap_or(false);
                if freed {
                    cid_allocator.allocate()
                } else {
                    Err(first)
                }
            }
        }
    };
    let cid = allocated.map_err(|e| {
        let _ = store.update_observed_state(&session_id, crate::session::ObservedState::Failed);
        OrchestratorError::Core(format!("CID allocation failed: {}", e))
    })?;
    let cid_allocated = true;

    // --- Network Plane Setup (Milestone N11) ---
    let network_mode = net_pool.default_mode();
    let lease_outcome = net_pool.lease(network_mode);

    if network_mode == NetworkMode::RestrictedDirect {
        if lease_outcome == TapLeaseOutcome::NotProvisioned {
            release_session_cid(&cid_allocator, cid, cid_allocated);
            let _ = store.update_observed_state(&session_id, crate::session::ObservedState::Failed);
            return Err(OrchestratorError::Core(
                "Restricted Direct network requires TAP pool provisioning (not yet available)"
                    .to_string(),
            ));
        }

        let caps = net_pool.capabilities();
        let use_mock_net = vm_id.contains("mock")
            || session_id.contains("mock")
            || std::env::var("VAM_MOCK_NET").is_ok()
            || !caps.has_tc
            || !caps.has_ip_route2;

        // 1. IPAM Lease Allocation via Cid mapping
        let subnet_index = cid - 3;
        let (_gateway_ipv4, guest_ipv4) = vam_network::calculate_ipv4_addresses(subnet_index)
            .map_err(|e| {
                release_session_cid(&cid_allocator, cid, cid_allocated);
                let _ =
                    store.update_observed_state(&session_id, crate::session::ObservedState::Failed);
                OrchestratorError::Core(e.to_string())
            })?;

        let tap_device_name = vam_network::generate_tap_name(&session_id);

        // Save TAP device name to sqlite row
        let store_clone_tap = store.clone();
        let session_id_clone_tap = session_id.clone();
        let tap_device_name_clone = tap_device_name.clone();
        tokio::task::spawn_blocking(move || {
            store_clone_tap.record_tap_device(&session_id_clone_tap, &tap_device_name_clone)
        })
        .await
        .map_err(|_| OrchestratorError::Core("Tokio task panic".to_string()))??;

        // 2. Provision network namespaces and interfaces
        let adapter: Arc<dyn KernelNetAdapter> = if use_mock_net {
            Arc::new(MockKernelAdapter::new())
        } else {
            Arc::new(LinuxKernelNetAdapter::new())
        };

        let netns_name = format!("ns_{}", &session_id[..std::cmp::min(10, session_id.len())]);

        // Create netns
        adapter.create_netns(&netns_name).await.map_err(|e| {
            release_session_cid(&cid_allocator, cid, cid_allocated);
            let _ = store.update_observed_state(&session_id, crate::session::ObservedState::Failed);
            OrchestratorError::Core(format!("Failed to create netns: {}", e))
        })?;
        mark_shared(&timer, "net_create_netns");

        // Create TAP
        if let Err(e) = adapter.create_tap(&tap_device_name).await {
            let _ = adapter.delete_netns(&netns_name).await;
            release_session_cid(&cid_allocator, cid, cid_allocated);
            let _ = store.update_observed_state(&session_id, crate::session::ObservedState::Failed);
            return Err(OrchestratorError::Core(format!(
                "Failed to create TAP device: {}",
                e
            )));
        }
        mark_shared(&timer, "net_create_tap");

        // Move TAP to netns
        if let Err(e) = adapter
            .move_interface_to_netns(&tap_device_name, &netns_name)
            .await
        {
            let _ = adapter.delete_netns(&netns_name).await;
            release_session_cid(&cid_allocator, cid, cid_allocated);
            let _ = store.update_observed_state(&session_id, crate::session::ObservedState::Failed);
            return Err(OrchestratorError::Core(format!(
                "Failed to move TAP to netns: {}",
                e
            )));
        }
        mark_shared(&timer, "net_move_tap_to_netns");

        // Assign IP
        let ip_with_prefix = format!("{}/30", guest_ipv4);
        if let Err(e) = adapter
            .assign_ip(&tap_device_name, &ip_with_prefix, Some(&netns_name))
            .await
        {
            let _ = adapter.delete_netns(&netns_name).await;
            release_session_cid(&cid_allocator, cid, cid_allocated);
            let _ = store.update_observed_state(&session_id, crate::session::ObservedState::Failed);
            return Err(OrchestratorError::Core(format!(
                "Failed to assign IP to TAP: {}",
                e
            )));
        }
        mark_shared(&timer, "net_assign_ip");

        // Set TAP up
        if let Err(e) = adapter
            .set_interface_up(&tap_device_name, Some(&netns_name))
            .await
        {
            let _ = adapter.delete_netns(&netns_name).await;
            release_session_cid(&cid_allocator, cid, cid_allocated);
            let _ = store.update_observed_state(&session_id, crate::session::ObservedState::Failed);
            return Err(OrchestratorError::Core(format!(
                "Failed to set TAP up: {}",
                e
            )));
        }
        mark_shared(&timer, "net_set_tap_up");

        // Apply TC bandwidth shaping
        if let Err(e) = adapter
            .apply_tc_shaping(
                &tap_device_name,
                Some(10_000_000),
                Some(10_000_000),
                Some(&netns_name),
            )
            .await
        {
            let _ = adapter.delete_netns(&netns_name).await;
            release_session_cid(&cid_allocator, cid, cid_allocated);
            let _ = store.update_observed_state(&session_id, crate::session::ObservedState::Failed);
            return Err(OrchestratorError::Core(format!(
                "Failed to apply tc shaping: {}",
                e
            )));
        }
        mark_shared(&timer, "net_apply_tc_shaping");
    } else {
        debug_assert_eq!(lease_outcome, TapLeaseOutcome::Skipped);
    }

    // 3. Setup host vsock listeners BEFORE booting the VM!
    let vsock_uds_path = vam_core::jail::vsock_uds_path(&vm_id);

    let mut host_listener = match vam_vsock::HostListener::bind(&vsock_uds_path, 52).await {
        Ok(l) => l,
        Err(e) => {
            release_session_cid(&cid_allocator, cid, cid_allocated);
            let _ = store.update_observed_state(&session_id, crate::session::ObservedState::Failed);
            return Err(OrchestratorError::Core(format!(
                "Failed to bind host vsock listener: {}",
                e
            )));
        }
    };
    mark_shared(&timer, "vsock_bind_52");

    let mut host_listener_53 = match vam_vsock::HostListener::bind(&vsock_uds_path, 53).await {
        Ok(l) => l,
        Err(e) => {
            release_session_cid(&cid_allocator, cid, cid_allocated);
            let _ = store.update_observed_state(&session_id, crate::session::ObservedState::Failed);
            return Err(OrchestratorError::Core(format!(
                "Failed to bind host port 53 vsock listener: {}",
                e
            )));
        }
    };
    mark_shared(&timer, "vsock_bind_53");

    let mut host_listener_54 = match vam_vsock::HostListener::bind(&vsock_uds_path, 54).await {
        Ok(l) => l,
        Err(e) => {
            remove_session_vsock_sockets(&vsock_uds_path);
            release_session_cid(&cid_allocator, cid, cid_allocated);
            let _ = store.update_observed_state(&session_id, crate::session::ObservedState::Failed);
            return Err(OrchestratorError::Core(format!(
                "Failed to bind host port 54 vsock listener: {}",
                e
            )));
        }
    };
    mark_shared(&timer, "vsock_bind_54");

    let mut host_listener_55 = match vam_vsock::HostListener::bind(&vsock_uds_path, 55).await {
        Ok(l) => l,
        Err(e) => {
            remove_session_vsock_sockets(&vsock_uds_path);
            release_session_cid(&cid_allocator, cid, cid_allocated);
            let _ = store.update_observed_state(&session_id, crate::session::ObservedState::Failed);
            return Err(OrchestratorError::Core(format!(
                "Failed to bind host port 55 vsock listener: {}",
                e
            )));
        }
    };
    mark_shared(&timer, "vsock_bind_55");

    // Minted after restore (a golden snapshot cannot carry a per-session key)
    // and before guest reseed. Cold boot mints later if restore did not.
    let mut minted_ca: Option<Arc<vam_network::tls_ca::SessionCa>> = None;

    // Transition observed state to BOOTING
    let store_clone = store.clone();
    let session_id_clone = session_id.clone();
    tokio::task::spawn_blocking(move || {
        store_clone.update_observed_state(&session_id_clone, crate::session::ObservedState::Booting)
    })
    .await
    .map_err(|_| OrchestratorError::Core("Tokio task panic".to_string()))??;

    // Restore sources, tried in this order: the run's own snapshot when it has a usable one
    // (SU-R6), then the golden snapshot. A source that fails kills its VM, rebinds the host
    // listeners and hands over to the next; with none left the session boots cold. A run that
    // never suspended has no first source, so it boots as before.
    let mut suspended_left = suspended_boot;
    let mut golden_left = golden_candidate.clone();
    // SU-R26: a golden restore tracks the pages the guest dirties only when suspend is on, so the
    // park can save a diff; with the switch off the load is as it always was.
    let track_dirty_pages = store
        .suspend_config()
        .is_some_and(|config| config.settings.enabled);
    let mut golden_lease = golden_lease;
    loop {
        let mut source = if let Some(boot) = suspended_left.take() {
            RestoreSource::Suspended(Box::new(boot))
        } else if let Some(claim) = pool_claim.take() {
            RestoreSource::Pool(Box::new(claim))
        } else if let Some(golden) = golden_left.take() {
            RestoreSource::Golden(Box::new(golden))
        } else {
            break;
        };
        let boot_path = source.boot_path();
        // A suspended restore moves the session's own image aside and the kept disk in its
        // place; a failed one puts them back (`abandon_suspended_boot`).
        let mut kept_disk_placed = false;
        let mut fresh_image_aside: Option<std::path::PathBuf> = None;
        let mut refusal_override: Option<crate::suspend::Refusal> = None;
        let vm_id_restore = vm_id.clone();
        let session_id_restore = session_id.clone();
        let store_restore = store.clone();
        let timer_restore = timer.clone();
        let drive9_clone = drive9_image_path.clone();
        let vsock_clone = vsock_uds_path.clone();
        let vmm_factory_restore = vmm_factory.clone();
        let slot = cid;
        // Which golden memory file the load is about to map (SU-R29): read before the load and
        // compared after, so a re-bake in between never names the wrong base.
        let golden_identity_before = match &source {
            RestoreSource::Golden(golden) if track_dirty_pages => {
                crate::golden::memory_identity(&golden.paths)
            }
            _ => None,
        };
        let restore_res: Result<(), OrchestratorError> = match &mut source {
            RestoreSource::Golden(golden) => {
                let golden_clone = (**golden).clone();
                let lease = golden_lease.take();
                tokio::task::spawn_blocking(move || -> Result<(), OrchestratorError> {
                    let _lease = lease;
                    let mut vmm = vmm_factory_restore(&vm_id_restore, golden_clone.guest_cid);
                    crate::golden::restore_from_golden(
                        vmm.as_mut(),
                        &golden_clone,
                        &drive9_clone,
                        &vsock_clone,
                        timer_restore,
                        track_dirty_pages,
                    )?;
                    record_restored_vmm(vmm, &store_restore, &session_id_restore, slot)
                })
                .await
                .map_err(|_| OrchestratorError::Core("Tokio task panic".to_string()))
                .and_then(|r| r)
            }
            RestoreSource::Pool(claim) => {
                // SU-R32: the VM is loaded and paused already. Check it still maps the golden
                // memory file it was loaded from when its pages are tracked (SU-R35), then patch
                // the run's drive in and resume.
                let claimed = claim.vm().map(|vm| {
                    (
                        vm.vm_id.clone(),
                        vm.pid,
                        vm.track_dirty_pages,
                        vm.golden_identity.clone(),
                    )
                });
                let golden_now = golden_candidate
                    .as_ref()
                    .and_then(|g| crate::golden::memory_identity(&g.paths));
                let timer_pool = timer.clone();
                tokio::task::spawn_blocking(move || -> Result<(), OrchestratorError> {
                    let (pooled_vm_id, pid, tracked, identity) = claimed
                        .ok_or_else(|| OrchestratorError::Core("pooled VM is gone".to_string()))?;
                    if tracked && (identity.is_none() || identity != golden_now) {
                        return Err(OrchestratorError::Core(
                            "the golden memory file changed since the pooled VM loaded it"
                                .to_string(),
                        ));
                    }
                    let mut vmm = acting_vmm(&vmm_factory_restore, &pooled_vm_id, slot, pid);
                    let mut steps: Vec<(&'static str, u128)> = Vec::new();
                    let t = std::time::Instant::now();
                    vmm.patch_data_drive_path("data0", &drive9_clone)
                        .map_err(|e| OrchestratorError::Core(format!("claim patch drive: {e}")))?;
                    steps.push(("snapshot_patch_drive", t.elapsed().as_micros()));
                    // The session's listeners were bound after the pool loaded this VM: link
                    // them into its jail before the guest runs and dials them.
                    vmm.link_vsock_listeners()
                        .map_err(|e| OrchestratorError::Core(format!("claim vsock links: {e}")))?;
                    let t = std::time::Instant::now();
                    vmm.resume()
                        .map_err(|e| OrchestratorError::Core(format!("claim resume: {e}")))?;
                    steps.push(("snapshot_resume", t.elapsed().as_micros()));
                    merge_shared(&timer_pool, steps);
                    // The row names the VMM the pool started: pause, snapshot and stop reach
                    // it through adopted handles, as for a golden restore.
                    let start_time = vmm_start_time(pid)?;
                    store_restore.record_vmm(&session_id_restore, pid, start_time, slot)?;
                    Ok(())
                })
                .await
                .map_err(|_| OrchestratorError::Core("Tokio task panic".to_string()))
                .and_then(|r| r)
                .inspect(|_| claim.mark_recorded())
            }
            RestoreSource::Suspended(boot) => {
                // The kept disk becomes the session's data drive, unchanged; the image
                // `materialize` built goes aside until the restore has worked.
                match boot.place_disk(&drive9_image_path) {
                    Err(e) => {
                        eprintln!("[orchestrator] session '{session_id}' suspended resume: {e}");
                        refusal_override = Some(crate::suspend::Refusal::DiskNotPlaced);
                        Err(OrchestratorError::Core(e))
                    }
                    Ok(aside) => {
                        kept_disk_placed = true;
                        fresh_image_aside = aside;
                        let rootfs = boot.rootfs.clone();
                        let (mem, state) =
                            (boot.prepared.memory.clone(), boot.prepared.state.clone());
                        let res = tokio::task::spawn_blocking(
                            move || -> Result<(), OrchestratorError> {
                                let mut vmm = vmm_factory_restore(&vm_id_restore, slot);
                                crate::golden::restore_suspended_files(
                                    vmm.as_mut(),
                                    &mem,
                                    &state,
                                    &rootfs,
                                    &drive9_clone,
                                    &vsock_clone,
                                    timer_restore,
                                )?;
                                record_restored_vmm(vmm, &store_restore, &session_id_restore, slot)
                            },
                        )
                        .await
                        .map_err(|_| OrchestratorError::Core("Tokio task panic".to_string()))
                        .and_then(|r| r);
                        // The decrypted memory and state are not needed once the VMM loaded
                        // them (the disk was renamed into the image path above).
                        let _ = std::fs::remove_dir_all(&boot.mem_dir);
                        res
                    }
                }
            }
        };

        // A pooled VM whose claim failed (patch, resume or the identity check) is stopped now,
        // its jail and sockets with it, and this session boots under the same id as it would
        // without a pool (SU-R33). Its slot stays with the session.
        let restore_res = match (restore_res, &mut source) {
            (Err(e), RestoreSource::Pool(claim)) => {
                eprintln!("[pool] claim fell back: {e}");
                // The stop finishes before the golden restore reuses this vm id; it runs on a
                // blocking thread, never on the manager's async task.
                let confirmed = match claim.stopper("claim fell back") {
                    Some(job) => tokio::task::spawn_blocking(job).await.unwrap_or(false),
                    None => true,
                };
                claim.pool().refill_in_background();
                if !confirmed {
                    // Nothing boots under the id of a VM that may still run; the slot stays
                    // allocated with it.
                    remove_session_vsock_sockets(&vsock_uds_path);
                    let _ = store
                        .update_observed_state(&session_id, crate::session::ObservedState::Failed);
                    return Err(pool_vm_not_gone());
                }
                Err(e)
            }
            (res, _) => res,
        };

        // Why this source did not boot the session, when it did not.
        let failed: Option<crate::suspend::Refusal> = match restore_res {
            Ok(()) => {
                match mint_session_ca(&session_id) {
                    Ok(ca) => minted_ca = Some(ca),
                    Err(err) => {
                        remove_session_vsock_sockets(&vsock_uds_path);
                        release_session_cid(&cid_allocator, cid, cid_allocated);
                        let _ = store.update_observed_state(
                            &session_id,
                            crate::session::ObservedState::Failed,
                        );
                        return Err(err);
                    }
                }
                let reseed_generation = restore_lease_generation(&store, &source);
                let reseed_result =
                    crate::driver::reseed_guest_after_snapshot(&vsock_uds_path, reseed_generation)
                        .await;
                if reseed_result.is_ok() {
                    mark_shared(&timer, "snapshot_reseed");
                    // The guest fenced its lease generation to the reseed value, so
                    // the session row must carry it or the first lease is stale.
                    store.assign_lifecycle_generation(&session_id, reseed_generation)?;
                    let Some(session_ca) = minted_ca.clone() else {
                        remove_session_vsock_sockets(&vsock_uds_path);
                        release_session_cid(&cid_allocator, cid, cid_allocated);
                        let _ = store.update_observed_state(
                            &session_id,
                            crate::session::ObservedState::Failed,
                        );
                        return Err(OrchestratorError::Core(
                            "session CA missing after mint".into(),
                        ));
                    };
                    crate::brokers::spawn_session_brokers(
                        store.clone(),
                        vault.clone(),
                        workspace_manager.clone(),
                        session_id.clone(),
                        workspace_id.clone(),
                        timer.clone(),
                        host_listener,
                        host_listener_53,
                        host_listener_54,
                        host_listener_55,
                        telemetry_capture,
                        session_ca,
                    )
                    .await?;
                    crate::metrics_scrape::spawn_session_metrics_scrape(
                        session_id.clone(),
                        vm_id.clone(),
                    );
                    let store_clone = store.clone();
                    let session_id_clone = session_id.clone();
                    tokio::task::spawn_blocking(move || {
                        store_clone.update_observed_state(
                            &session_id_clone,
                            crate::session::ObservedState::Running,
                        )?;
                        crate::events::append_session_booted(
                            &store_clone,
                            &session_id_clone,
                            boot_path,
                        );
                        Ok::<(), OrchestratorError>(())
                    })
                    .await
                    .map_err(|_| OrchestratorError::Core("Tokio task panic".to_string()))??;
                    match &source {
                        RestoreSource::Golden(golden) => {
                            if track_dirty_pages {
                                // Remembered only now that the session runs on this load.
                                // The key and which memory file of it the load mapped (SU-R29).
                                let after = crate::golden::memory_identity(&golden.paths);
                                match (&golden_identity_before, after) {
                                    (Some(before), Some(after)) if *before == after => {
                                        store.note_dirty_tracking(
                                            &session_id,
                                            &crate::suspend::diff_base_text(
                                                &golden.meta.key,
                                                before,
                                            ),
                                        );
                                    }
                                    _ => tracing::warn!(
                                        "[suspend] session '{session_id}': the golden memory file \
                                         changed or could not be read around its load; it will \
                                         park as a full snapshot"
                                    ),
                                }
                            }
                            let elapsed_ms = boot_start_instant.elapsed().as_millis() as u64;
                            let _ = vam_telemetry::report_slo_observation(
                                vam_telemetry::SloTier::Restore,
                                elapsed_ms,
                                &session_id,
                            );
                        }
                        RestoreSource::Pool(claim) => {
                            // SU-R35: the identity was checked against the one read before the
                            // pooled load (so it is the file the VM maps); remember the base.
                            if let (Some(vm), Some(golden)) = (claim.vm(), &golden_candidate) {
                                if vm.track_dirty_pages {
                                    if let Some(identity) = &vm.golden_identity {
                                        store.note_dirty_tracking(
                                            &session_id,
                                            &crate::suspend::diff_base_text(
                                                &golden.meta.key,
                                                identity,
                                            ),
                                        );
                                    }
                                }
                            }
                            let elapsed_ms = boot_start_instant.elapsed().as_millis() as u64;
                            let _ = vam_telemetry::report_slo_observation(
                                vam_telemetry::SloTier::Restore,
                                elapsed_ms,
                                &session_id,
                            );
                            // One replacement, in the background (SU-R32).
                            claim.pool().refill_in_background();
                        }
                        RestoreSource::Suspended(boot) => {
                            // SU-R9: the run is on its own machine; the snapshot has done its
                            // work and goes, the session's unused image with it.
                            finish_suspended_resume(&store, boot, fresh_image_aside.as_deref());
                        }
                    }
                    workspace_lease.keep = true;
                    return Ok(());
                }
                let reseed_err = reseed_result
                    .err()
                    .unwrap_or_else(|| "unknown error".to_string());
                eprintln!(
                    "[orchestrator] snapshot reseed failed for session '{}': {} — falling back",
                    session_id, reseed_err
                );
                // Kill the restored VM before anything else boots (SU-R8). A pooled VM is
                // stopped through its pid, and its slot stays with this session.
                if let RestoreSource::Pool(claim) = &mut source {
                    eprintln!("[pool] claim fell back: guest reseed: {reseed_err}");
                    let confirmed =
                        match claim.stopper("claim fell back: the guest was not reseeded") {
                            Some(job) => tokio::task::spawn_blocking(job).await.unwrap_or(false),
                            None => true,
                        };
                    claim.pool().refill_in_background();
                    if !confirmed {
                        remove_session_vsock_sockets(&vsock_uds_path);
                        let _ = store.update_observed_state(
                            &session_id,
                            crate::session::ObservedState::Failed,
                        );
                        return Err(pool_vm_not_gone());
                    }
                } else {
                    let mut vmm = vmm_factory.clone()(&vm_id, cid);
                    let _ = vmm.shutdown();
                }
                match &source {
                    RestoreSource::Pool(_) => None,
                    RestoreSource::Golden(_) => {
                        eprintln!(
                            "[orchestrator] session '{}' boot path: cold (restore failed: guest reseed: {})",
                            session_id, reseed_err
                        );
                        None
                    }
                    RestoreSource::Suspended(_) => Some(crate::suspend::Refusal::ReseedFailed {
                        timed_out: reseed_err.contains("Timed out"),
                    }),
                }
            }
            Err(e) => match &source {
                RestoreSource::Pool(_) => None,
                RestoreSource::Golden(_) => {
                    eprintln!(
                        "[orchestrator] golden restore failed for session '{}': {} — cold boot fallback",
                        session_id, e
                    );
                    eprintln!(
                        "[orchestrator] session '{}' boot path: cold (restore failed: {})",
                        session_id, e
                    );
                    None
                }
                RestoreSource::Suspended(_) => {
                    tracing::warn!(
                        "[suspend] suspended restore failed for session '{}': {}",
                        session_id,
                        e
                    );
                    // The VMM may be half up: kill it before anything else boots.
                    let mut vmm = vmm_factory.clone()(&vm_id, cid);
                    let _ = vmm.shutdown();
                    Some(
                        refusal_override
                            .take()
                            .unwrap_or(crate::suspend::Refusal::LoadFailed),
                    )
                }
            },
        };

        if let (RestoreSource::Suspended(boot), Some(why)) = (&source, failed) {
            abandon_suspended_boot(
                &store,
                boot,
                kept_disk_placed.then_some(fresh_image_aside.as_deref()),
                &drive9_image_path,
                &why,
            );
        }

        // Only a failed restore reaches this point. Tearing the restored VMM down
        // deleted every `<uds>_<port>` file, including the sockets our host
        // listeners are bound to, so the next boot would find no host to
        // register with. Drop the stale listeners first: their Drop removes the
        // socket file, which would otherwise be the new one.
        drop(host_listener);
        drop(host_listener_53);
        drop(host_listener_54);
        drop(host_listener_55);
        match bind_host_listeners(&vsock_uds_path).await {
            Ok([l52, l53, l54, l55]) => {
                host_listener = l52;
                host_listener_53 = l53;
                host_listener_54 = l54;
                host_listener_55 = l55;
            }
            Err(e) => {
                remove_session_vsock_sockets(&vsock_uds_path);
                release_session_cid(&cid_allocator, cid, cid_allocated);
                let _ =
                    store.update_observed_state(&session_id, crate::session::ObservedState::Failed);
                return Err(OrchestratorError::Core(format!(
                    "Failed to rebind host vsock listeners after restore failure: {}",
                    e
                )));
            }
        }
    }

    // 4. Construct and start VMM (cold boot)
    let mut vmm = vmm_factory(&vm_id, cid);
    let store_clone = store.clone();
    let session_id_clone = session_id.clone();
    let timer_vmm = timer.clone();

    let (cold_rootfs, cold_vcpu, cold_mem_mib) = (run_rootfs.clone(), run_vcpu, run_mem_mib);
    let start_res =
        tokio::task::spawn_blocking(move || -> Result<(u32, u64), OrchestratorError> {
            let vmm_t = std::time::Instant::now();
            vmm.spawn()
                .map_err(|e| OrchestratorError::Core(format!("VMM spawn failed: {}", e)))?;

            // Past this point the Firecracker process exists. If any step fails it
            // must not outlive the session that never came up.
            let started = (|| -> Result<(u32, u64), OrchestratorError> {
                let kernel_path = resolve_guest_kernel_path();
                set_kernel_shared(&timer_vmm, &kernel_path);
                let rootfs_path = cold_rootfs;
                let log_path =
                    std::env::temp_dir().join(format!("vam-fc-log-{}.log", vm_id_for_config));
                let metrics_path =
                    crate::metrics_scrape::firecracker_metrics_path(&vm_id_for_config);

                let config = vam_core::MicroVmConfigBuilder::new()
                    .with_kernel(kernel_path)
                    .with_rootfs(rootfs_path)
                    .with_limits(cold_vcpu, cold_mem_mib)
                    .with_guest_cid(cid)
                    .with_boot_arg(&format!(
                        "instance_id={} cid={} clocksource=kvm-clock",
                        vm_id_for_config, cid
                    ))
                    .with_data_drive(drive9_image_path)
                    .with_log_path(log_path)
                    .with_metrics_path(metrics_path)
                    .build()
                    .map_err(|e| {
                        OrchestratorError::Core(format!("Config builder failed: {}", e))
                    })?;

                let mut vmm_steps = Vec::new();
                let mut vmm_sink = Some(&mut vmm_steps as &mut Vec<(&'static str, u128)>);
                vmm.configure_hardware(&config, vmm_sink.as_deref_mut())
                    .map_err(|e| OrchestratorError::Core(format!("VMM configure failed: {}", e)))?;
                vmm.start_instance(vmm_sink)
                    .map_err(|e| OrchestratorError::Core(format!("VMM start failed: {}", e)))?;
                merge_shared(&timer_vmm, vmm_steps);
                if timer_vmm.is_some() {
                    let coarse_us = vmm_t.elapsed().as_micros();
                    merge_shared(&timer_vmm, vec![("vmm_spawn_configure_start", coarse_us)]);
                }

                let pid = vmm
                    .get_pid()
                    .ok_or_else(|| OrchestratorError::Core("Failed to get VMM PID".to_string()))?;

                // Parse start_time from /proc/<pid>/stat (the mock's sentinel pid only in tests).
                let start_time = vmm_start_time(pid)?;

                // Record VMM pid, start_time, cid in SQLite
                store_clone.record_vmm(&session_id_clone, pid, start_time, cid)?;

                // Detach handle so dropping it doesn't kill VM!
                vmm.detach();

                Ok((pid, start_time))
            })();
            if started.is_err() {
                let _ = vmm.shutdown();
            }
            started
        })
        .await
        .map_err(|_| OrchestratorError::Core("Tokio task panic".to_string()))?;

    let (vmm_pid, _start_time) = match start_res {
        Ok(p) => p,
        Err(e) => {
            remove_session_vsock_sockets(&vsock_uds_path);
            release_session_cid(&cid_allocator, cid, cid_allocated);
            let _ = store.update_observed_state(&session_id, crate::session::ObservedState::Failed);
            return Err(e);
        }
    };

    // 5. Await guest registration handshake with 10s timeout
    let challenge_registry = vam_vsock::ChallengeRegistry::new();
    let verifier = vam_vsock::DevChallengeOnlyVerifier;

    let reg_future = async {
        let stream = host_listener
            .accept()
            .await
            .map_err(|e| OrchestratorError::Core(format!("Accept failed: {}", e)))?;
        vam_vsock::handle_registration_handshake(
            stream,
            &vm_id,
            cid,
            &challenge_registry,
            &verifier,
        )
        .await
        .map_err(|e| OrchestratorError::Core(format!("Handshake failed: {}", e)))
    };

    match tokio::time::timeout(std::time::Duration::from_secs(10), reg_future).await {
        Ok(Ok(_)) => {
            mark_shared(&timer, "registration_handshake_wait");
            let session_ca = if let Some(ca) = minted_ca.clone() {
                ca
            } else {
                match mint_session_ca(&session_id) {
                    Ok(ca) => ca,
                    Err(err) => {
                        remove_session_vsock_sockets(&vsock_uds_path);
                        release_session_cid(&cid_allocator, cid, cid_allocated);
                        let _ = store.update_observed_state(
                            &session_id,
                            crate::session::ObservedState::Failed,
                        );
                        return Err(err);
                    }
                }
            };
            crate::brokers::spawn_session_brokers(
                store.clone(),
                vault.clone(),
                workspace_manager.clone(),
                session_id.clone(),
                workspace_id.clone(),
                timer.clone(),
                host_listener,
                host_listener_53,
                host_listener_54,
                host_listener_55,
                telemetry_capture,
                session_ca,
            )
            .await?;
            crate::metrics_scrape::spawn_session_metrics_scrape(session_id.clone(), vm_id.clone());
            let store_clone = store.clone();
            let session_id_clone = session_id.clone();
            tokio::task::spawn_blocking(move || {
                store_clone.update_observed_state(
                    &session_id_clone,
                    crate::session::ObservedState::Running,
                )?;
                crate::events::append_session_booted(&store_clone, &session_id_clone, "cold");
                Ok::<(), OrchestratorError>(())
            })
            .await
            .map_err(|_| OrchestratorError::Core("Tokio task panic".to_string()))??;
            let elapsed_ms = boot_start_instant.elapsed().as_millis() as u64;
            let _ = vam_telemetry::report_slo_observation(
                vam_telemetry::SloTier::Cold,
                elapsed_ms,
                &session_id,
            );
            workspace_lease.keep = true;
            Ok(())
        }
        Ok(Err(e)) => {
            kill_unregistered_vmm(&vmm_factory, &vm_id, cid, vmm_pid);
            remove_session_vsock_sockets(&vsock_uds_path);
            release_session_cid(&cid_allocator, cid, cid_allocated);
            let _ = store.update_observed_state(&session_id, crate::session::ObservedState::Failed);
            Err(OrchestratorError::Core(format!(
                "Guest registration handshake failed: {}",
                e
            )))
        }
        Err(_) => {
            kill_unregistered_vmm(&vmm_factory, &vm_id, cid, vmm_pid);
            remove_session_vsock_sockets(&vsock_uds_path);
            release_session_cid(&cid_allocator, cid, cid_allocated);
            let _ = store.update_observed_state(&session_id, crate::session::ObservedState::Failed);
            Err(OrchestratorError::Core(
                "Guest registration handshake timed out".to_string(),
            ))
        }
    }
}

/// Settles a session's workspace and reports the outcome. A stop request is
/// settled by rolling back to the last complete turn commit; every other end
/// commits the live tree. A failed commit keeps the tree (never discards).
///
/// `guest_gone`: the machine was already dead when the end began (its VMM gone, or its guest
/// unreachable). An app session (no run) that ended that way is settled like a dead tree at
/// restart: the live tree is committed with each data folder replaced by its newest checkpoint
/// (DF-R15/DF-R16, option B, approved by Roshan 2026-12-09).
pub(crate) fn settle_and_report(
    store: &SqliteWorkflowStore,
    workspace_manager: &vam_storage::WorkspaceManager,
    session_id: &str,
    workspace_id: &str,
    guest_gone: bool,
) {
    settle_and_report_as(
        store,
        workspace_manager,
        session_id,
        workspace_id,
        guest_gone,
        false,
    );
}

/// [`settle_and_report`], with `as_stopped` to settle at the last complete turn commit as a stop
/// does (a suspend park, SU-R2), and the outcome returned.
pub(crate) fn settle_and_report_as(
    store: &SqliteWorkflowStore,
    workspace_manager: &vam_storage::WorkspaceManager,
    session_id: &str,
    workspace_id: &str,
    guest_gone: bool,
    as_stopped: bool,
) -> crate::session_end::SettleOutcome {
    let disposition = if as_stopped || store.session_ends.stop_requested(session_id) {
        crate::session_end::Disposition::Stopped
    } else {
        crate::session_end::Disposition::Live
    };
    if guest_gone {
        store.session_ends.mark_guest_gone(session_id);
    }
    let dead_app_plan = (guest_gone && disposition == crate::session_end::Disposition::Live)
        .then(|| {
            crate::session_end::plan_dead_app_session(
                store,
                workspace_manager,
                session_id,
                workspace_id,
            )
        })
        .flatten();
    let outcome = match dead_app_plan {
        Some(plan) => crate::session_end::settle_with_plan(
            store,
            workspace_manager,
            session_id,
            workspace_id,
            disposition,
            Some(plan),
            false,
        ),
        None => crate::session_end::settle_workspace(
            store,
            workspace_manager,
            session_id,
            workspace_id,
            disposition,
        ),
    };
    match &outcome {
        crate::session_end::SettleOutcome::Committed(hash) => println!(
            "[orchestrator] Committed workspace '{}' for session '{}' -> manifest {}",
            workspace_id, session_id, hash
        ),
        crate::session_end::SettleOutcome::Kept { kept_id, .. } => eprintln!(
            "[orchestrator] workspace '{}' commit failed for session '{}'; tree kept as '{}'",
            workspace_id, session_id, kept_id
        ),
        crate::session_end::SettleOutcome::KeepFailed { .. } => eprintln!(
            "[orchestrator] workspace '{}' commit failed for session '{}' and the tree could not be moved; it stays under sessions/",
            workspace_id, session_id
        ),
        crate::session_end::SettleOutcome::NoTree => {}
    }
    store.session_ends.finish_settle(session_id);
    outcome
}

/// Fixes the files of a session's end commit (see
/// [`SessionManager::prepare_session_end`]). A stop reads no live files: it takes
/// the last complete turn commit (a microVM's is read from its private copy now).
async fn handle_prepare_end(
    store: Arc<SqliteWorkflowStore>,
    workspace_manager: Arc<vam_storage::WorkspaceManager>,
    session_id: String,
    disposition: crate::session_end::Disposition,
) -> Result<crate::session_end::PreparedSummary, OrchestratorError> {
    let session = store.load_session(&session_id)?;
    let workspace_id = session.workspace_id.clone();
    tokio::task::spawn_blocking(move || {
        let (plan, summary) = crate::session_end::plan_end(
            &store,
            &workspace_manager,
            &session_id,
            &workspace_id,
            disposition,
            true,
        )
        .map_err(|e| {
            OrchestratorError::Core(crate::session_end::scrub_host_paths(
                &e.to_string(),
                &workspace_manager,
            ))
        })?;
        store.session_ends.set_plan(&session_id, plan);
        Ok(summary)
    })
    .await
    .map_err(|_| OrchestratorError::Core("Tokio task panic".to_string()))?
}

async fn handle_terminate_session(
    store: Arc<SqliteWorkflowStore>,
    cid_allocator: Arc<CidAllocator>,
    vmm_factory: VmmFactory,
    workspace_manager: Arc<vam_storage::WorkspaceManager>,
    net_pool: Arc<NetResourcePool>,
    session_id: String,
    mode: TerminateMode,
) -> Result<(), OrchestratorError> {
    terminate_session_inner(
        store,
        cid_allocator,
        vmm_factory,
        workspace_manager,
        net_pool,
        session_id,
        mode,
    )
    .await
    .map(|_| ())
}

/// The teardown behind every terminate. Returns how the workspace was settled when this call
/// settled it (`Full` and `Suspend`), `None` otherwise.
async fn terminate_session_inner(
    store: Arc<SqliteWorkflowStore>,
    cid_allocator: Arc<CidAllocator>,
    vmm_factory: VmmFactory,
    workspace_manager: Arc<vam_storage::WorkspaceManager>,
    net_pool: Arc<NetResourcePool>,
    session_id: String,
    mode: TerminateMode,
) -> Result<Option<crate::session_end::SettleOutcome>, OrchestratorError> {
    crate::metrics_scrape::stop_session_metrics_scrape(&session_id);

    let store_clone = store.clone();
    let session_id_clone = session_id.clone();

    let load_res = tokio::task::spawn_blocking(
        move || -> Result<crate::session::SessionRecord, OrchestratorError> {
            let s = store_clone.load_session(&session_id_clone)?;
            if s.observed_state == crate::session::ObservedState::Terminated {
                return Ok(s);
            }
            store_clone.update_observed_state(
                &session_id_clone,
                crate::session::ObservedState::Terminating,
            )?;
            store_clone.load_session(&session_id_clone)
        },
    )
    .await
    .map_err(|_| OrchestratorError::Core("Tokio task panic".to_string()))??;

    if load_res.observed_state == crate::session::ObservedState::Terminated {
        // A stop request took the VM down and left the tree for the run's
        // finalizer; this (full) terminate is that finalizer's call.
        if mode == TerminateMode::Full && store.session_ends.settle_pending(&session_id) {
            let store_clone = store.clone();
            let workspace_manager = workspace_manager.clone();
            let workspace_id = load_res.workspace_id.clone();
            let session_for_settle = session_id.clone();
            tokio::task::spawn_blocking(move || {
                settle_and_report(
                    &store_clone,
                    &workspace_manager,
                    &session_for_settle,
                    &workspace_id,
                    false,
                )
            })
            .await
            .map_err(|_| OrchestratorError::Core("Tokio task panic".to_string()))?;
        }
        return Ok(None);
    }

    let pid = load_res.vmm_pid;
    let start_time = load_res.vmm_start_time;
    let cid = load_res.guest_cid;
    let vm_id = load_res.vm_id.clone();
    let workspace_id = load_res.workspace_id.clone();
    let tap_device = load_res.tap_device.clone();

    // A machine whose VMM is already gone is dead; a live one whose guest does not answer the
    // shutdown is too (a guest crash with the VMM still up).
    let mut guest_gone = load_res.vmm_pid.is_some() && !session_vm_is_live(&load_res);
    // Graceful guest shutdown: flush Drive9 before killing Firecracker. A suspend park has paused
    // the guest and kept its disk as it is, so it sends none (SU-R2).
    if !matches!(mode, TerminateMode::Suspend | TerminateMode::SuspendEnd)
        && session_vm_is_live(&load_res)
    {
        let vsock_path = vam_core::jail::vsock_uds_path(&vm_id);
        if let Err(e) = crate::driver::request_guest_shutdown(&vsock_path, 1).await {
            guest_gone = true;
            eprintln!(
                "[orchestrator] guest Shutdown RPC failed for session '{}': {} (proceeding with VMM kill)",
                session_id, e
            );
        } else {
            eprintln!(
                "[orchestrator] guest Shutdown RPC accepted for session '{}'",
                session_id
            );
        }
    }

    if guest_gone {
        // A run's end is planned after this call, by its finalizer.
        store.session_ends.mark_guest_gone(&session_id);
    }

    let store_clone = store.clone();
    let session_id_clone = session_id.clone();
    let vm_id_for_shutdown = vm_id.clone();
    let vm_id_for_net = vm_id.clone();
    let workspace_manager_shutdown = workspace_manager.clone();
    let net_pool_shutdown = net_pool.clone();

    // A suspend teardown confirms the VMM's exit before anything is released (SU-R2, SU-R18). So
    // does every later teardown of a session whose suspend teardown could not confirm it: the
    // fallback's `Full` or `VmOnly` stop keeps the CID and the workspace until the exit is
    // confirmed, and fails otherwise. Sessions that never had such a suspend attempt are torn
    // down as before.
    let confirm_exit = matches!(mode, TerminateMode::Suspend | TerminateMode::SuspendEnd)
        || store.session_ends.exit_unconfirmed(&session_id);

    let settled = tokio::task::spawn_blocking(move || -> Result<Option<crate::session_end::SettleOutcome>, OrchestratorError> {
        if let (Some(p), Some(st)) = (pid, start_time) {
            let is_mock = is_mock_pid(p);

            let safe_to_kill = if is_mock {
                true
            } else if confirm_exit {
                // A teardown that must confirm the exit: a pid that is gone or names another
                // process now is the VMM's confirmed exit (never signalled); one whose start
                // time cannot be read is not, and nothing is released.
                match probe_vmm_start_time(p) {
                    VmmStartTime::Is(current_st) => current_st == st,
                    VmmStartTime::Gone => false,
                    VmmStartTime::Unreadable => {
                        store_clone.session_ends.mark_exit_unconfirmed(&session_id_clone);
                        return Err(OrchestratorError::Core(format!(
                            "the start time of VMM pid {p} is unreadable; its exit is not confirmed"
                        )));
                    }
                }
            } else {
                match crate::reconcile::get_process_start_time(p) {
                    Ok(current_st) => {
                        if current_st != st {
                            return Err(OrchestratorError::Core(format!(
                                "PID reuse hazard detected! Expected start time {}, found {} for PID {}",
                                st, current_st, p
                            )));
                        }
                        true
                    }
                    Err(_) => {
                        // Already dead, proceed to cleanup
                        false
                    }
                }
            };

            if safe_to_kill {
                let mut vmm = adopted_vmm(&vmm_factory, &vm_id_for_shutdown, cid.unwrap_or(3), p);
                vmm.shutdown()
                    .map_err(|e| OrchestratorError::Core(format!("VMM shutdown failed: {}", e)))?;
                // A snapshot is kept only once the VMM it was taken from is confirmed gone: a
                // shutdown can return `Ok` with the process still there. Nothing is released
                // and the session is not marked terminated, so the caller falls back; the mark
                // makes the fallback's own teardown confirm the exit as well.
                if confirm_exit {
                    if !vmm_exit_confirmed(vmm.as_ref(), p, st) {
                        store_clone.session_ends.mark_exit_unconfirmed(&session_id_clone);
                        return Err(OrchestratorError::Core(format!(
                            "VMM pid {p} is still there after its shutdown; its exit is not confirmed"
                        )));
                    }
                    store_clone.session_ends.clear_exit_unconfirmed(&session_id_clone);
                }
            } else {
                // Gone (or its pid names another process now): its exit is confirmed.
                store_clone.session_ends.clear_exit_unconfirmed(&session_id_clone);
                // The VMM already exited: no signal (its pid may be reused), but
                // a process guest still leaves files behind (state dir, base socket).
                adopted_vmm(&vmm_factory, &vm_id_for_shutdown, cid.unwrap_or(3), p)
                    .cleanup_after_exit();
            }
        }

        let vsock_base = vam_core::jail::vsock_uds_path(&vm_id_for_shutdown);
        remove_session_vsock_sockets(&vsock_base);

        if let Some(c) = cid {
            cid_allocator.release(c);
        }

        // --- Network Plane Teardown (Milestone N11) ---
        if tap_device.is_some() {
            let caps = net_pool_shutdown.capabilities();
            let use_mock_net = vm_id_for_net.contains("mock")
                || session_id_clone.contains("mock")
                || std::env::var("VAM_MOCK_NET").is_ok()
                || !caps.has_tc
                || !caps.has_ip_route2;
            let netns_name = format!(
                "ns_{}",
                &session_id_clone[..std::cmp::min(10, session_id_clone.len())]
            );

            let adapter: std::sync::Arc<dyn KernelNetAdapter> = if use_mock_net {
                std::sync::Arc::new(MockKernelAdapter::new())
            } else {
                std::sync::Arc::new(LinuxKernelNetAdapter::new())
            };

            if let Ok(handle) = tokio::runtime::Handle::try_current() {
                handle.block_on(async {
                    let _ = adapter.delete_netns(&netns_name).await;
                });
            }
        }

        // Settle the Drive9 workspace: commit it (a stop rolls back to the last
        // complete turn commit), or keep the tree if the commit fails. A stop
        // request leaves this to the run's finalizer, which has not yet written
        // the end of the task (see `session_end`).
        let settled = if mode == TerminateMode::Full || mode == TerminateMode::Suspend {
            Some(settle_and_report_as(
                &store_clone,
                &workspace_manager_shutdown,
                &session_id_clone,
                &workspace_id,
                guest_gone,
                mode == TerminateMode::Suspend,
            ))
        } else {
            None
        };

        store_clone.update_desired_state(&session_id_clone, crate::session::DesiredState::Terminated)?;
        store_clone.update_observed_state(&session_id_clone, crate::session::ObservedState::Terminated)?;

        Ok(settled)
    })
    .await
    .map_err(|_| OrchestratorError::Core("Tokio task panic".to_string()))??;

    store.clear_session_ca(&session_id);
    Ok(settled)
}

async fn handle_create_snapshot(
    store: Arc<SqliteWorkflowStore>,
    _cid_allocator: Arc<CidAllocator>,
    _vmm_factory: VmmFactory,
    workspace_manager: Arc<vam_storage::WorkspaceManager>,
    session_id: String,
    snapshot_id: String,
    kind: SnapshotKind,
) -> Result<SnapshotMetadata, OrchestratorError> {
    let session_record = store.load_session(&session_id)?;
    let workspace_id = session_record.workspace_id.clone();

    // A recorded snapshot keeps its folder. This loop runs one command at a time, so no other
    // snapshot can take the id between here and the insert below.
    match store.load_snapshot_meta(&snapshot_id) {
        Ok(_) => {
            return Err(OrchestratorError::Conflict(
                "snapshotId is already in use".into(),
            ))
        }
        Err(OrchestratorError::NotFound(_)) => {}
        Err(e) => return Err(e),
    }

    let snap_dir = snapshot_root().join(&snapshot_id);
    std::fs::create_dir_all(&snap_dir)?;

    let layout = workspace_manager.layout();

    // Warm snapshot: copy session disk image to snapshot directory
    if kind == SnapshotKind::Warm {
        let session_img = layout.session_image_path(&session_id);
        let snap_disk = snap_dir.join("disk.ext4");
        if session_img.exists() {
            vam_storage::copy_sparse(&session_img, &snap_disk)?;
        }
    }

    // Commit workspace to get manifest hash without releasing lock
    let manifest_hash = workspace_manager
        .commit(&session_id, &workspace_id)
        .map_err(|e| {
            OrchestratorError::Core(format!("Snapshot workspace commit failed: {:?}", e))
        })?;

    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0);

    let meta = SnapshotMetadata {
        snapshot_id: snapshot_id.clone(),
        session_id: session_id.clone(),
        workspace_id: workspace_id.clone(),
        parent_snapshot_id: None,
        kind,
        drive9_manifest_hash: manifest_hash.clone(),
        guest_cid: session_record.guest_cid,
        tap_name: session_record.tap_device,
        netns: None,
        fc_version: Some("v1.5.0".to_string()),
        created_at: now,
    };

    let meta_path = snap_dir.join("meta.json");
    let meta_json =
        serde_json::to_string_pretty(&meta).map_err(|e| OrchestratorError::Core(e.to_string()))?;
    std::fs::write(&meta_path, meta_json)?;

    store.record_snapshot(&meta)?;

    Ok(meta)
}

#[allow(clippy::too_many_arguments)] // flat parameter list is the established call shape; a params struct would change callers
async fn handle_restore_session(
    store: Arc<SqliteWorkflowStore>,
    vault: Arc<crate::secrets::SecretsVault>,
    cid_allocator: Arc<CidAllocator>,
    vmm_factory: VmmFactory,
    workspace_manager: Arc<vam_storage::WorkspaceManager>,
    catalog_cache: Arc<crate::session::ToolCatalogCache>,
    net_pool: Arc<NetResourcePool>,
    snapshot_id: String,
    new_session_id: String,
    telemetry_capture: vam_telemetry::TelemetryCapture,
) -> Result<(), OrchestratorError> {
    let meta = store.load_snapshot_meta(&snapshot_id)?;

    let vm_id = format!("vm-{}", new_session_id);
    let storage_profile_id = "default".to_string();

    handle_create_session(
        store,
        vault,
        cid_allocator,
        vmm_factory,
        workspace_manager,
        catalog_cache,
        net_pool,
        new_session_id,
        None,
        vm_id,
        meta.workspace_id,
        storage_profile_id,
        None,
        telemetry_capture,
        None,
    )
    .await
}

/// Resumes a VM a failed suspend write left paused, so the old park's guest `Shutdown` reaches
/// it. Best effort: a VMM that is gone (a jailed `create_snapshot` kills it) has nothing to resume.
fn resume_after_failed_suspend(vmm_factory: &VmmFactory, vm_id: &str, cid: u32, pid: u32) {
    let mut vmm = adopted_vmm(vmm_factory, vm_id, cid, pid);
    if let Err(e) = vmm.resume() {
        tracing::debug!("[suspend] VM '{vm_id}' not resumed after a failed write: {e}");
    }
    // The old park still has to reach this VM: dropping the handle must not stop it.
    vmm.detach();
}

/// The VM part of a suspend park (SU-R2): pause, snapshot, keep the session's disk image, kill
/// the VMM with no guest `Shutdown`, settle the workspace at the last complete turn commit.
/// Returns the workspace HEAD after the settle. On an error the disk image is back in its place
/// and a paused VM is resumed, so the old park can finish the job.
#[allow(clippy::too_many_arguments)] // flat parameter list is the established call shape
async fn handle_suspend_session(
    store: Arc<SqliteWorkflowStore>,
    cid_allocator: Arc<CidAllocator>,
    vmm_factory: VmmFactory,
    workspace_manager: Arc<vam_storage::WorkspaceManager>,
    net_pool: Arc<NetResourcePool>,
    session_id: String,
    dir: std::path::PathBuf,
    diff: bool,
) -> Result<String, OrchestratorError> {
    let record = store.load_session(&session_id)?;
    if !session_is_warm(&record) {
        return Err(OrchestratorError::InvalidState {
            expected: "a running VM",
            actual: record.observed_state.as_str().to_string(),
        });
    }
    let (Some(pid), Some(cid)) = (record.vmm_pid, record.guest_cid) else {
        return Err(OrchestratorError::Core(format!(
            "session '{session_id}' has no VMM to suspend"
        )));
    };
    let vm_id = record.vm_id.clone();
    let workspace_id = record.workspace_id.clone();
    let mem_path = dir.join(crate::suspend::MEMORY_FILE);
    let state_path = dir.join(crate::suspend::STATE_FILE);

    // 1. Pause, then write the full snapshot.
    // Firecracker resets its dirty-page bitmap on every snapshot, so once one is attempted a later
    // snapshot of this session is no longer a diff of the golden base: it must be Full.
    store.forget_dirty_tracking(&session_id);
    let factory = vmm_factory.clone();
    let (vm_for_snapshot, mem_for_snapshot, state_for_snapshot) =
        (vm_id.clone(), mem_path.clone(), state_path.clone());
    tokio::task::spawn_blocking(move || -> Result<(), OrchestratorError> {
        let mut vmm = adopted_vmm(&factory, &vm_for_snapshot, cid, pid);
        // This handle only pauses and snapshots. The kill below (or the old park after a failed
        // write) ends the VM, never this handle's drop.
        vmm.detach();
        vmm.pause()
            .map_err(|e| OrchestratorError::Core(format!("suspend pause failed: {e}")))?;
        let written = vmm
            .create_snapshot(&mem_for_snapshot, &state_for_snapshot, diff)
            .map_err(|e| OrchestratorError::Core(format!("suspend snapshot failed: {e}")))
            .and_then(|()| {
                if mem_for_snapshot.is_file() && state_for_snapshot.is_file() {
                    Ok(())
                } else {
                    Err(OrchestratorError::Core(
                        "suspend snapshot failed: the VMM wrote no memory or state file"
                            .to_string(),
                    ))
                }
            });
        if written.is_err() {
            resume_after_failed_suspend(&factory, &vm_for_snapshot, cid, pid);
        }
        written
    })
    .await
    .map_err(|_| OrchestratorError::Core("Tokio task panic".to_string()))??;

    // 2. Keep the session's own disk image, unchanged, in the snapshot folder: a hard link (a copy
    // where none can be made), as the run-end path does. The session's own name stays until the
    // settle reclaims the session's folder, so a settle that fails keeps the image in the
    // workspace recovery tree, and deleting the failed snapshot never removes it.
    let image = workspace_manager.layout().session_image_path(&session_id);
    let kept_disk = dir.join(crate::suspend::DISK_FILE);
    let linked = std::fs::hard_link(&image, &kept_disk).or_else(|link_error| {
        tracing::debug!("[suspend] no hard link for the disk image ({link_error}); copying it");
        vam_storage::copy_sparse(&image, &kept_disk).map(|_| ())
    });
    if let Err(e) = linked {
        let _ = std::fs::remove_file(&kept_disk);
        resume_after_failed_suspend(&vmm_factory, &vm_id, cid, pid);
        return Err(OrchestratorError::Core(format!(
            "suspend could not keep the session disk image: {e}"
        )));
    }
    // The session's image never moved: a failed write only drops the snapshot's own name.
    let put_disk_back = || {
        let _ = std::fs::remove_file(&kept_disk);
    };

    // 3. Kill the VMM with no guest Shutdown; settle at the last complete turn commit.
    let settled = match terminate_session_inner(
        store,
        cid_allocator,
        vmm_factory.clone(),
        workspace_manager.clone(),
        net_pool,
        session_id.clone(),
        TerminateMode::Suspend,
    )
    .await
    {
        Ok(settled) => settled,
        Err(e) => {
            put_disk_back();
            resume_after_failed_suspend(&vmm_factory, &vm_id, cid, pid);
            return Err(e);
        }
    };
    match settled {
        Some(
            crate::session_end::SettleOutcome::Kept { .. }
            | crate::session_end::SettleOutcome::KeepFailed { .. },
        ) => {
            put_disk_back();
            return Err(OrchestratorError::Core(format!(
                "workspace '{workspace_id}' did not commit at the park"
            )));
        }
        Some(crate::session_end::SettleOutcome::Committed(_))
        | Some(crate::session_end::SettleOutcome::NoTree)
        | None => {}
    }
    // A workspace that was never committed has no HEAD: recorded as the empty string.
    Ok(workspace_manager
        .head(&workspace_id)
        .map_err(|e| OrchestratorError::Core(format!("suspend could not read HEAD: {e:?}")))?
        .unwrap_or_default())
}

/// The files hash the run's newest complete turn commit holds, or (a run with no complete
/// commit) the one HEAD holds: what a stop would roll back to ([`crate::turn_commit::resolve_stop_base_round`]).
fn committed_files_hash(
    store: &SqliteWorkflowStore,
    workspaces: &vam_storage::WorkspaceManager,
    run_id: &str,
    session_id: &str,
    workspace_id: &str,
) -> Result<String, vam_storage::Drive9Error> {
    match crate::turn_commit::resolve_stop_base_round(
        store,
        workspaces,
        run_id,
        session_id,
        workspace_id,
    )? {
        Some((manifest, _round)) => workspaces.manifest_files_hash(workspace_id, &manifest),
        None => Ok(workspaces
            .head_manifest(workspace_id)?
            .map(|head| head.files_hash())
            .unwrap_or_else(vam_storage::MerkleManifest::empty_files_hash)),
    }
}

/// Whether the data folders of a paused machine are what its versions hold, after saving what the
/// newest turn commit has (DS-R242). Data that can't be saved ends the run the old way, which
/// tries again and keeps the files.
fn app_data_may_sleep(
    store: &SqliteWorkflowStore,
    wm: &vam_storage::WorkspaceManager,
    run_id: &str,
    session_id: &str,
    workspace_id: &str,
) -> bool {
    use crate::data_sets::saving::{DataSession, Why};
    let newest = match store.last_complete_turn_commit(run_id, session_id) {
        Ok(newest) => newest.map(|commit| vam_storage::app_data_state::LastSave {
            run: run_id.to_string(),
            round: commit.round,
        }),
        Err(_) => return false,
    };
    let session = DataSession {
        store,
        wm,
        space_id: workspace_id,
        session_id,
    };
    let why = Why {
        cause: vam_storage::Cause::AgentEdit,
        who: run_id.to_string(),
        press: None,
    };
    session
        .ready_to_sleep(newest, &why)
        .unwrap_or_else(|reason| {
            let reason = reason.as_str();
            tracing::warn!(session = session_id, reason, "app data not ready to sleep");
            false
        })
}

/// The VM part of a run's end that keeps its machine (SU-R18, SU-R25). See
/// [`SessionManager::suspend_run_end`].
#[allow(clippy::too_many_arguments)] // flat parameter list is the established call shape
async fn handle_suspend_run_end(
    store: Arc<SqliteWorkflowStore>,
    vmm_factory: VmmFactory,
    workspace_manager: Arc<vam_storage::WorkspaceManager>,
    session_id: String,
    run_id: String,
    dir: std::path::PathBuf,
    key: [u8; 32],
    diff: bool,
) -> Result<u64, RunEndWriteError> {
    let failed = |what: String| RunEndWriteError::Failed(what);
    let record = store
        .load_session(&session_id)
        .map_err(|e| failed(e.to_string()))?;
    if !session_is_warm(&record) {
        return Err(failed(format!(
            "session '{session_id}' is {}, not a running VM",
            record.observed_state.as_str()
        )));
    }
    let (Some(pid), Some(cid)) = (record.vmm_pid, record.guest_cid) else {
        return Err(failed(format!(
            "session '{session_id}' has no VMM to suspend"
        )));
    };
    let vm_id = record.vm_id.clone();
    let workspace_id = record.workspace_id.clone();
    let resume = || resume_after_failed_suspend(&vmm_factory, &vm_id, cid, pid);

    // 1. Pause: from here the guest writes nothing.
    let factory = vmm_factory.clone();
    let vm_for_pause = vm_id.clone();
    let paused = tokio::task::spawn_blocking(move || {
        acting_vmm(&factory, &vm_for_pause, cid, pid)
            .pause()
            .map_err(|e| format!("suspend pause failed: {e}"))
    })
    .await
    .map_err(|_| failed("Tokio task panic".to_string()))?;
    if let Err(e) = paused {
        resume();
        return Err(failed(e));
    }

    // 2. The live files must be what the newest turn commit holds.
    let (wm, db, run, session, workspace) = (
        workspace_manager.clone(),
        store.clone(),
        run_id.clone(),
        session_id.clone(),
        workspace_id.clone(),
    );
    let compared = tokio::task::spawn_blocking(move || {
        let live = wm.live_files_hash(&session, &workspace)?;
        let committed = committed_files_hash(&db, &wm, &run, &session, &workspace)?;
        Ok::<bool, vam_storage::Drive9Error>(
            live == committed && app_data_may_sleep(&db, &wm, &run, &session, &workspace),
        )
    })
    .await;
    match compared {
        Ok(Ok(true)) => {}
        Ok(Ok(false)) => {
            resume();
            return Err(RunEndWriteError::FilesChanged);
        }
        Ok(Err(e)) => {
            resume();
            return Err(failed(format!("the live files could not be compared: {e}")));
        }
        Err(_) => {
            resume();
            return Err(failed("Tokio task panic".to_string()));
        }
    }

    // 3. The snapshot of the paused VM.
    // Firecracker resets its dirty-page bitmap on every snapshot: if this run end falls back and
    // the session keeps running, its next snapshot must be Full, not a diff of the golden base.
    store.forget_dirty_tracking(&session_id);
    let mem_path = dir.join(crate::suspend::MEMORY_FILE);
    let state_path = dir.join(crate::suspend::STATE_FILE);
    let factory = vmm_factory.clone();
    let (vm_for_snapshot, mem_for_snapshot, state_for_snapshot) =
        (vm_id.clone(), mem_path, state_path);
    let written = tokio::task::spawn_blocking(move || -> Result<(), String> {
        acting_vmm(&factory, &vm_for_snapshot, cid, pid)
            .create_snapshot(&mem_for_snapshot, &state_for_snapshot, diff)
            .map_err(|e| format!("suspend snapshot failed: {e}"))?;
        if mem_for_snapshot.is_file() && state_for_snapshot.is_file() {
            Ok(())
        } else {
            Err("suspend snapshot failed: the VMM wrote no memory or state file".to_string())
        }
    })
    .await
    .map_err(|_| failed("Tokio task panic".to_string()))?;
    if let Err(e) = written {
        resume();
        return Err(failed(e));
    }

    // 4. The session's disk image, as it is, beside the snapshot. It stays where it is as well:
    // the end reads it to settle the workspace (the sealed copy then replaces this link).
    let image = workspace_manager.layout().session_image_path(&session_id);
    let kept_disk = dir.join(crate::suspend::DISK_FILE);
    let linked = std::fs::hard_link(&image, &kept_disk).or_else(|link_error| {
        tracing::debug!("[suspend] no hard link for the disk image ({link_error}); copying it");
        vam_storage::copy_sparse(&image, &kept_disk).map(|_| ())
    });
    if let Err(e) = linked {
        let _ = std::fs::remove_file(&kept_disk);
        resume();
        return Err(failed(format!(
            "suspend could not keep the disk image: {e}"
        )));
    }

    // 5. Seal the three files; the plain ones go (a failure leaves none of them).
    let (owned_run, owned_dir) = (run_id.clone(), dir.clone());
    let sealed = tokio::task::spawn_blocking(move || {
        crate::suspend::seal_snapshot(&key, &owned_run, &owned_dir, diff)
    })
    .await;
    let bytes = match sealed {
        Ok(Ok(bytes)) => bytes,
        Ok(Err(e)) => {
            resume();
            return Err(failed(format!("sealing the snapshot failed: {e}")));
        }
        Err(_) => {
            let _ = std::fs::remove_file(&kept_disk);
            resume();
            return Err(failed("Tokio task panic".to_string()));
        }
    };

    // 6. A stop that came while the snapshot was written wins (SU-R25): nothing is kept.
    if store.session_ends.run_stop_recorded(&run_id) {
        for role in crate::suspend::FileRole::ALL {
            let _ = std::fs::remove_file(dir.join(role.sealed_name()));
            let _ = std::fs::remove_file(dir.join(role.plain_name()));
        }
        resume();
        return Err(RunEndWriteError::Stopped);
    }
    Ok(bytes)
}

async fn handle_pause_session(
    store: Arc<SqliteWorkflowStore>,
    vmm_factory: VmmFactory,
    session_id: String,
) -> Result<(), OrchestratorError> {
    let record = store.load_session(&session_id)?;
    if record.observed_state == crate::session::ObservedState::Paused {
        return Ok(());
    }
    if record.observed_state != crate::session::ObservedState::Running {
        return Err(OrchestratorError::InvalidState {
            expected: "RUNNING",
            actual: record.observed_state.as_str().to_string(),
        });
    }

    store.update_desired_state(&session_id, crate::session::DesiredState::Paused)?;

    if let (Some(pid), Some(start_time), Some(cid)) =
        (record.vmm_pid, record.vmm_start_time, record.guest_cid)
    {
        let vm_id = record.vm_id.clone();
        tokio::task::spawn_blocking(move || -> Result<(), OrchestratorError> {
            let mut vmm = adopted_vmm(&vmm_factory, &vm_id, cid, pid);
            // The VM lives on: the handle's drop must not stop it.
            vmm.detach();
            let _ = start_time;
            vmm.pause()
                .map_err(|e| OrchestratorError::Core(format!("VMM pause failed: {}", e)))
        })
        .await
        .map_err(|_| OrchestratorError::Core("Tokio task panic".to_string()))??;
    }

    store.update_observed_state(&session_id, crate::session::ObservedState::Paused)?;
    Ok(())
}

async fn handle_resume_session(
    store: Arc<SqliteWorkflowStore>,
    vmm_factory: VmmFactory,
    session_id: String,
) -> Result<(), OrchestratorError> {
    let record = store.load_session(&session_id)?;
    if record.observed_state == crate::session::ObservedState::Running {
        return Ok(());
    }
    if record.observed_state != crate::session::ObservedState::Paused {
        return Err(OrchestratorError::InvalidState {
            expected: "PAUSED",
            actual: record.observed_state.as_str().to_string(),
        });
    }

    store.update_desired_state(&session_id, crate::session::DesiredState::Running)?;

    if let (Some(pid), Some(start_time), Some(cid)) =
        (record.vmm_pid, record.vmm_start_time, record.guest_cid)
    {
        let vm_id = record.vm_id.clone();
        tokio::task::spawn_blocking(move || -> Result<(), OrchestratorError> {
            let mut vmm = adopted_vmm(&vmm_factory, &vm_id, cid, pid);
            // The VM lives on: the handle's drop must not stop it.
            vmm.detach();
            let _ = start_time;
            vmm.resume()
                .map_err(|e| OrchestratorError::Core(format!("VMM resume failed: {}", e)))
        })
        .await
        .map_err(|_| OrchestratorError::Core("Tokio task panic".to_string()))??;
    }

    store.update_observed_state(&session_id, crate::session::ObservedState::Running)?;
    Ok(())
}

pub fn resolve_guest_kernel_path() -> std::path::PathBuf {
    crate::golden::resolve_guest_kernel_path()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::workflow::SqliteWorkflowStore;

    /// A boot that ends after its snapshot was claimed (`RESUMING`) but before it used or gave
    /// up the snapshot (no free slot, say) leaves no claim: the decrypted files, the snapshot and
    /// its row go.
    #[test]
    fn a_boot_that_ends_early_releases_its_snapshot_claim() {
        let dir = tempfile::tempdir().unwrap();
        let store = Arc::new(SqliteWorkflowStore::in_memory().unwrap());
        crate::suspend::begin_write(
            &store,
            dir.path(),
            &crate::suspend::NewSnapshot {
                run_id: "run-y",
                between_runs: None,
                golden_key: "k",
                workspace_head: "",
                vm_size: "2x512",
                expires_at: i64::MAX,
            },
            0,
        )
        .unwrap();
        crate::suspend::record_app_data(
            &store,
            "run-y",
            &vam_storage::app_data_state::HeldData::default(),
        )
        .unwrap();
        assert!(crate::suspend::mark_suspended(&store, "run-y", 1).unwrap());
        assert!(crate::suspend::mark_resuming(&store, "run-y").unwrap());
        let row = crate::suspend::get(&store, "run-y").unwrap().expect("row");
        let mem_dir = dir.path().join("session/resume");
        std::fs::create_dir_all(&mem_dir).unwrap();
        std::fs::write(mem_dir.join("vm_mem.bin"), b"plain").unwrap();
        let boot = SuspendedBoot {
            run_id: "run-y".to_string(),
            receipt_run: "run-y".to_string(),
            prepared: crate::suspend::Prepared {
                row,
                memory: mem_dir.join("vm_mem.bin"),
                state: mem_dir.join("vm_state.bin"),
                disk: mem_dir.join("disk.ext4"),
                age_secs: 1,
            },
            mem_dir: mem_dir.clone(),
            rootfs: dir.path().join("rootfs.ext4"),
            store: store.clone(),
            drive9_root: dir.path().to_path_buf(),
            settled: std::sync::atomic::AtomicBool::new(false),
            session_id: "s-new".to_string(),
            fresh_app_data: Default::default(),
            older_rules: None,
        };
        // A sealed file in the snapshot's own folder, under the fixture's root.
        let snapshot = crate::suspend::snapshot_dir(dir.path(), "run-y");
        let sealed = snapshot.join(crate::suspend::FileRole::Memory.sealed_name());
        std::fs::write(&sealed, b"sealed").unwrap();
        drop(boot);
        assert_eq!(crate::suspend::get(&store, "run-y").unwrap(), None);
        assert!(!mem_dir.exists(), "no decrypted file is left");
        assert!(!sealed.exists(), "the sealed snapshot file is removed");
        assert!(!snapshot.exists(), "the snapshot folder is removed");
    }

    #[test]
    fn a_woken_session_holds_the_versions_of_its_own_disk() {
        use crate::data_sets::test_node::Node;
        let (node, page) = Node::with_bills(&[("a.txt", b"one")]);
        node.start("s-old", Some("run-1"));
        node.write("s-old", "apps/bills/data/a.txt", b"two");
        node.turn("s-old", "run-1", 1);
        assert!(app_data_may_sleep(
            &node.store,
            &node.wm,
            "run-1",
            "s-old",
            crate::data_sets::tests::SPACE
        ));
        let slept = node.held("s-old");
        assert_eq!(
            slept.get(&page).unwrap().last_save,
            Some(Node::at("run-1", 1))
        );
        node.close("s-old");
        node.wm
            .release_lock(crate::data_sets::tests::SPACE, "s-old")
            .unwrap();
        node.start("s-new", Some("run-2"));
        let fresh = node.held("s-new");
        assert_ne!(fresh, slept);

        let root = node.root.path().join("drive9");
        crate::suspend::begin_write(
            &node.store,
            &root,
            &crate::suspend::NewSnapshot {
                run_id: "run-1",
                between_runs: None,
                golden_key: "k",
                workspace_head: "",
                vm_size: "2x512",
                expires_at: i64::MAX,
            },
            0,
        )
        .unwrap();
        crate::suspend::record_app_data(&node.store, "run-1", &slept).unwrap();
        let files = node.root.path().join("resume");
        std::fs::create_dir_all(&files).unwrap();
        let boot = SuspendedBoot {
            run_id: "run-1".to_string(),
            receipt_run: "run-2".to_string(),
            prepared: crate::suspend::Prepared {
                row: crate::suspend::get(&node.store, "run-1").unwrap().unwrap(),
                memory: files.join("vm_mem.bin"),
                state: files.join("vm_state.bin"),
                disk: files.join("disk.ext4"),
                age_secs: 1,
            },
            mem_dir: files.join("mem"),
            rootfs: files.join("rootfs.ext4"),
            store: node.lab.store.clone(),
            drive9_root: root,
            settled: std::sync::atomic::AtomicBool::new(false),
            session_id: "s-new".to_string(),
            fresh_app_data: Default::default(),
            older_rules: None,
        };
        let image = files.join("session.ext4");
        std::fs::write(&image, b"fresh").unwrap();

        // No kept disk: the session keeps its own image and what that image holds.
        assert!(boot.place_disk(&image).is_err());
        assert_eq!(node.held("s-new"), fresh);

        std::fs::write(&boot.prepared.disk, b"kept").unwrap();
        let aside = boot.place_disk(&image).unwrap().unwrap();
        assert_eq!(node.held("s-new"), slept);

        // A machine that does not wake after all gives the image and its versions back.
        abandon_suspended_boot(
            &node.store,
            &boot,
            Some(Some(aside.as_path())),
            &image,
            &crate::suspend::Refusal::LoadFailed,
        );
        assert_eq!(std::fs::read(&image).unwrap(), b"fresh");
        assert_eq!(node.held("s-new"), fresh);
    }

    #[test]
    fn a_data_only_change_is_saved_and_does_not_block_the_sleep() {
        use crate::data_sets::{test_node::Node, tests::SPACE};
        let (node, page) = Node::with_bills(&[("a.txt", b"one")]);
        node.start("s-1", Some("run-1"));
        let same_files = || {
            let live = node.wm.live_files_hash("s-1", SPACE).unwrap();
            live == committed_files_hash(&node.store, &node.wm, "run-1", "s-1", SPACE).unwrap()
        };
        let may_sleep = || app_data_may_sleep(&node.store, &node.wm, "run-1", "s-1", SPACE);
        node.turn("s-1", "run-1", 1);
        assert!(same_files() && may_sleep());
        assert_eq!(node.versions(&page).len(), 1, "nothing to save");

        // The agent changed only app data, and its turn has it.
        node.write("s-1", "apps/bills/data/a.txt", b"two");
        node.turn("s-1", "run-1", 2);
        assert!(same_files() && may_sleep());
        assert_eq!(node.newest(&page), [("a.txt".into(), b"two".to_vec())]);
        assert_eq!(node.versions(&page).len(), 2);
        assert_eq!(node.held_set("s-1", &page).version, Some(2));

        // A change after the last turn may not be written out yet: no sleep, and no version.
        node.write("s-1", "apps/bills/data/a.txt", b"three");
        assert!(same_files(), "the data folder is left out of both");
        assert!(!may_sleep());
        assert_eq!(node.versions(&page).len(), 2);
        node.write("s-1", "notes.md", b"changed");
        assert!(!same_files(), "an ordinary file still counts");
    }

    #[test]
    fn a_suspended_run_that_wakes_under_other_rules_notes_what_its_disk_has() {
        let dir = tempfile::tempdir().unwrap();
        let store = Arc::new(SqliteWorkflowStore::in_memory().unwrap());
        for session in ["s-parked", "s-new"] {
            store
                .create_session(session, None, session, session, "storage-default")
                .unwrap();
        }
        store
            .persist_run_spec_with_owner("run-1", "{}", Some("s-parked"), "a", None, "", "")
            .unwrap();
        // A run that waits on an approval on the session it is parked on.
        store
            .connection
            .lock()
            .unwrap()
            .execute_batch(
                "PRAGMA foreign_keys = OFF;
                 UPDATE runs SET state = 'PAUSED' WHERE run_id = 'run-1';
                 INSERT INTO approvals (request_id, run_id, step_id, attempt_id,
                    checkpoint_digest, continuation_generation, published, session_id)
                 VALUES ('a-1', 'run-1', 's', 't', 'c', 0, 1, 's-parked')",
            )
            .unwrap();
        crate::suspend::begin_park_write(
            &store,
            dir.path(),
            &crate::suspend::NewSnapshot {
                run_id: "run-1",
                between_runs: None,
                golden_key: "k",
                workspace_head: "",
                vm_size: "2x512",
                expires_at: i64::MAX,
            },
            0,
            "s-parked",
        )
        .unwrap();
        crate::suspend::record_app_data(
            &store,
            "run-1",
            &vam_storage::app_data_state::HeldData::default(),
        )
        .unwrap();
        let note = |session: &str, rules: &str| store.note_app_rules(session, rules).unwrap();
        let noted = |session: &str| store.noted_app_rules(session).unwrap();
        let older = || crate::app_rules::older_rules(&store, "run-1", "s-new");

        note("s-parked", "Euros only.");
        note("s-new", "Euros only.");
        assert!(older().is_none(), "the usual case");
        // A parked session that can't be told counts as other rules.
        assert_eq!(
            crate::app_rules::older_rules(&store, "run-none", "s-new")
                .and_then(|o| o.kept)
                .as_deref(),
            Some("unknown")
        );

        note("s-new", "Rupees only.");
        let (kept, fresh) = (noted("s-parked"), noted("s-new"));
        let layout = vam_storage::Drive9Layout::new(dir.path().to_path_buf());
        std::fs::create_dir_all(layout.session_dir("s-new")).unwrap();
        let mark = layout.no_template_path("s-new");
        let image = dir.path().join("session.ext4");
        std::fs::write(&image, b"fresh").unwrap();
        let boot = SuspendedBoot {
            run_id: "run-1".to_string(),
            receipt_run: "run-1".to_string(),
            prepared: crate::suspend::Prepared {
                row: crate::suspend::get(&store, "run-1").unwrap().unwrap(),
                memory: dir.path().join("vm_mem.bin"),
                state: dir.path().join("vm_state.bin"),
                disk: dir.path().join("disk.ext4"),
                age_secs: 1,
            },
            mem_dir: dir.path().join("mem"),
            rootfs: dir.path().join("rootfs.ext4"),
            store: store.clone(),
            drive9_root: dir.path().to_path_buf(),
            settled: std::sync::atomic::AtomicBool::new(false),
            session_id: "s-new".to_string(),
            fresh_app_data: Default::default(),
            older_rules: older(),
        };
        // No disk to place: the session's own image stays, and so does what is noted for it.
        assert!(boot.place_disk(&image).is_err());
        assert_eq!((noted("s-new"), mark.exists()), (fresh.clone(), false));

        std::fs::write(&boot.prepared.disk, b"kept").unwrap();
        let aside = boot.place_disk(&image).unwrap().unwrap();
        assert_eq!((noted("s-new"), mark.exists()), (kept, true));

        // The restore fails: the fresh image goes back, with today's rules.
        abandon_suspended_boot(
            &store,
            &boot,
            Some(Some(aside.as_path())),
            &image,
            &crate::suspend::Refusal::LoadFailed,
        );
        assert_eq!((noted("s-new"), mark.exists()), (fresh, false));
    }

    #[test]
    fn the_kept_disk_replaces_the_session_image_and_a_failure_puts_it_back() {
        let dir = tempfile::tempdir().unwrap();
        let kept = dir.path().join("kept.ext4");
        let image = dir.path().join("session.ext4");
        std::fs::write(&kept, b"the parked machine's disk").unwrap();
        std::fs::write(&image, b"the image materialize built").unwrap();

        // The kept disk is moved, not copied or changed; the session's own image waits aside.
        let aside = place_kept_disk(&kept, &image)
            .unwrap()
            .expect("image aside");
        assert_eq!(std::fs::read(&image).unwrap(), b"the parked machine's disk");
        assert_eq!(
            std::fs::read(&aside).unwrap(),
            b"the image materialize built"
        );
        assert!(!kept.exists());

        // A restore that failed puts the session's image back and leaves nothing of the disk.
        let store = Arc::new(SqliteWorkflowStore::in_memory().unwrap());
        let boot = SuspendedBoot {
            run_id: "run-x".to_string(),
            receipt_run: "run-x".to_string(),
            prepared: crate::suspend::Prepared {
                row: crate::suspend::SuspendRow {
                    run_id: "run-x".to_string(),
                    state: crate::suspend::State::Resuming,
                    kind: crate::suspend::Kind::Parked,
                    thread_ref: String::new(),
                    agent_id: String::new(),
                    workspace_id: String::new(),
                    person_id: String::new(),
                    golden_key: "k".to_string(),
                    workspace_head: String::new(),
                    vm_size: "2x512".to_string(),
                    dir: String::new(),
                    bytes: 0,
                    expires_at: 0,
                    created_at: 0,
                    diff_base: None,
                    app_data: None,
                },
                memory: dir.path().join("mem/vm_mem.bin"),
                state: dir.path().join("vm_state.bin"),
                disk: kept.clone(),
                age_secs: 5,
            },
            mem_dir: dir.path().join("mem"),
            rootfs: dir.path().join("rootfs.ext4"),
            store: store.clone(),
            drive9_root: dir.path().to_path_buf(),
            settled: std::sync::atomic::AtomicBool::new(false),
            session_id: "s-new".to_string(),
            fresh_app_data: Default::default(),
            older_rules: None,
        };
        std::fs::create_dir_all(&boot.mem_dir).unwrap();
        std::fs::write(&boot.prepared.memory, b"plain").unwrap();
        abandon_suspended_boot(
            &store,
            &boot,
            Some(Some(aside.as_path())),
            &image,
            &crate::suspend::Refusal::LoadFailed,
        );
        assert_eq!(
            std::fs::read(&image).unwrap(),
            b"the image materialize built"
        );
        assert!(!aside.exists() && !kept.exists() && !boot.mem_dir.exists());
        assert_eq!(
            crate::suspend::notes(&store, "run-x").unwrap(),
            vec!["suspend fell back: the VMM could not load the snapshot".to_string()]
        );

        // No image of the session's own (never built): the kept disk still goes in place.
        let lone = dir.path().join("lone.ext4");
        let kept_again = dir.path().join("kept-again.ext4");
        std::fs::write(&kept_again, b"d").unwrap();
        assert_eq!(place_kept_disk(&kept_again, &lone).unwrap(), None);
        assert!(lone.exists());
        // A kept disk that is not there is an error and leaves the image as it was.
        let err = place_kept_disk(&dir.path().join("gone.ext4"), &image);
        assert!(err.is_err());
        assert_eq!(
            std::fs::read(&image).unwrap(),
            b"the image materialize built"
        );
    }

    #[tokio::test]
    async fn host_listeners_rebind_after_vmm_teardown_removed_their_sockets() {
        let dir = tempfile::tempdir().unwrap();
        let uds = dir.path().join("vam-vsock-vm-x.socket");
        let sockets = |uds: &std::path::Path| {
            [52u32, 53, 54, 55].map(|p| std::path::PathBuf::from(format!("{}_{p}", uds.display())))
        };

        let stale = bind_host_listeners(&uds).await.unwrap();
        // Firecracker teardown deletes every `<uds>_<port>` file.
        remove_session_vsock_sockets(&uds);
        assert!(sockets(&uds).iter().all(|p| !p.exists()));

        drop(stale);
        let fresh = bind_host_listeners(&uds).await.unwrap();
        assert!(sockets(&uds).iter().all(|p| p.exists()));
        drop(fresh);
    }

    #[test]
    fn a_session_whose_connector_files_cannot_be_staged_is_settled_failed() {
        let store = SqliteWorkflowStore::in_memory().unwrap();
        store
            .create_session("sess-cf", None, "vm-cf", "ws-cf", "default")
            .unwrap();
        let root = tempfile::tempdir().unwrap();
        // A skill ref that is not a skill URN: staging refuses it.
        let err = stage_connector_files(
            &store,
            "sess-cf",
            root.path(),
            &["not-a-skill-urn".to_string()],
            None,
        );
        assert!(err.is_err());
        assert_eq!(
            store.load_session("sess-cf").unwrap().observed_state,
            crate::session::ObservedState::Failed
        );
    }

    #[test]
    fn test_resolve_guest_kernel_path_fallback() {
        let path = resolve_guest_kernel_path();
        // Should resolve to existing 5.10.211 in /var/lib/vam/kernels/ or candidate fallback
        println!("Resolved guest kernel path: {:?}", path);
        assert!(!path.as_os_str().is_empty());
    }

    fn snapshot_meta(workspace_id: &str, manifest_hash: &str) -> SnapshotMetadata {
        SnapshotMetadata {
            snapshot_id: "snap-test".to_string(),
            session_id: "sess-old".to_string(),
            workspace_id: workspace_id.to_string(),
            parent_snapshot_id: None,
            kind: SnapshotKind::Cold,
            drive9_manifest_hash: manifest_hash.to_string(),
            guest_cid: None,
            tap_name: None,
            netns: None,
            fc_version: None,
            created_at: 1,
        }
    }

    fn recording_factory() -> (VmmFactory, Arc<std::sync::Mutex<Vec<String>>>) {
        let history = Arc::new(std::sync::Mutex::new(Vec::new()));
        let h = history.clone();
        let factory: VmmFactory =
            Arc::new(move |_, _| Box::new(vam_core::MockVmm::with_shared_history(h.clone())));
        (factory, history)
    }

    #[test]
    fn unregistered_vmm_is_stopped_through_the_factory() {
        let (factory, history) = recording_factory();
        kill_unregistered_vmm(&factory, "vm-x", 7, 4242);
        assert_eq!(*history.lock().unwrap(), vec!["adopt:4242", "shutdown"]);
    }

    #[tokio::test]
    async fn pause_and_resume_go_through_the_factory_with_the_stored_pid() {
        let store = Arc::new(SqliteWorkflowStore::in_memory().expect("store"));
        store
            .create_session("sess-pr", None, "vm-pr", "ws-pr", "default")
            .expect("session");
        store
            .update_observed_state("sess-pr", crate::session::ObservedState::Booting)
            .expect("booting");
        store.record_vmm("sess-pr", 4242, 1, 9).expect("pid");
        store
            .update_observed_state("sess-pr", crate::session::ObservedState::Running)
            .expect("running");
        let (factory, history) = recording_factory();
        handle_pause_session(store.clone(), factory.clone(), "sess-pr".into())
            .await
            .expect("pause");
        handle_resume_session(store.clone(), factory, "sess-pr".into())
            .await
            .expect("resume");
        assert_eq!(
            *history.lock().unwrap(),
            vec![
                "adopt:4242",
                "detach",
                "pause",
                "adopt:4242",
                "detach",
                "resume"
            ]
        );
    }

    #[test]
    fn terminated_mock_vmm_is_not_warm() {
        let store = SqliteWorkflowStore::in_memory().expect("store");
        store
            .create_session("sess-warm", None, "vm-warm", "ws-warm", "default")
            .expect("session");
        store
            .update_observed_state("sess-warm", crate::session::ObservedState::Booting)
            .expect("booting");
        store.record_vmm("sess-warm", 12345, 1, 3).expect("pid");
        store
            .update_observed_state("sess-warm", crate::session::ObservedState::Running)
            .expect("running");
        let running = store.load_session("sess-warm").expect("load");
        assert!(session_is_warm(&running));
        store
            .assign_lifecycle_generation("sess-warm", 2)
            .expect("generation");
        assert_eq!(
            store
                .load_session("sess-warm")
                .unwrap()
                .lifecycle_generation,
            2
        );

        store
            .update_observed_state("sess-warm", crate::session::ObservedState::Terminated)
            .expect("terminated");
        let parked = store.load_session("sess-warm").expect("load");
        assert!(
            !session_is_warm(&parked),
            "a parked session is cold even when the mock VMM pid is still live"
        );
    }

    #[test]
    fn resolve_session_agent_urn_prefers_run_binding() {
        let store = SqliteWorkflowStore::in_memory().expect("store");
        store
            .persist_run_spec(
                "run-1",
                "{}",
                Some("sess-test1"),
                "urn:vam:agent:examples.local/vam/jira-assistant",
                None,
                "test",
            )
            .expect("persist");
        let identity = resolve_agent_identity(&store, "sess-test1", "test1").expect("resolve");
        assert_eq!(
            identity,
            AgentIdentity::Resolved("urn:vam:agent:examples.local/vam/jira-assistant".to_string())
        );
    }

    #[test]
    fn resolve_agent_identity_does_not_synthesize_workspace_urn() {
        let store = SqliteWorkflowStore::in_memory().expect("store");
        let identity = resolve_agent_identity(&store, "sess-missing", "test1").expect("resolve");
        assert_eq!(identity, AgentIdentity::Unresolved);
        assert_ne!(
            identity.principal_urn(),
            "urn:vam:agent:test1",
            "must not synthesize a workspace-id URN"
        );
    }

    #[test]
    fn resolve_seed_dir_follows_the_space_label() {
        assert!(resolve_seed_dir("assistant")
            .expect("label seed")
            .ends_with("bun-assistant"));
        assert!(resolve_seed_dir("sqlite-assistant")
            .expect("sqlite label")
            .ends_with("sqlite-assistant"));
        assert!(resolve_seed_dir("a/b").is_none());
    }

    #[test]
    fn resolve_agent_identity_exact_seed_name_reads_agent_json() {
        let store = SqliteWorkflowStore::in_memory().expect("store");
        let identity =
            resolve_agent_identity(&store, "sess-missing", "jira-assistant").expect("resolve");
        assert_eq!(
            identity,
            AgentIdentity::Resolved("urn:vam:agent:local.vam.dev/vam/jira-assistant".to_string())
        );
    }

    #[test]
    fn run_bound_session_resolves_only_the_runs_agent() {
        let store = SqliteWorkflowStore::in_memory().expect("store");
        store
            .persist_run_spec(
                "run-bound",
                "{}",
                Some("sess-bound"),
                "urn:vam:agent:local.vam.dev/acme/the-agent",
                None,
                "test",
            )
            .expect("persist");
        // The workspace names a different seed agent: the run still wins.
        let identity =
            resolve_session_identity(&store, "sess-bound", "jira-assistant").expect("resolve");
        assert_eq!(
            identity,
            AgentIdentity::Resolved("urn:vam:agent:local.vam.dev/acme/the-agent".to_string())
        );
    }

    #[test]
    fn run_bound_session_without_an_agent_fails_closed() {
        for agent in ["", "unset"] {
            let store = SqliteWorkflowStore::in_memory().expect("store");
            store
                .persist_run_spec(
                    "run-noagent",
                    "{}",
                    Some("sess-noagent"),
                    agent,
                    None,
                    "test",
                )
                .expect("persist");
            if agent == "unset" {
                store
                    .connection
                    .lock()
                    .expect("lock")
                    .execute(
                        "UPDATE runs SET agent_urn = NULL WHERE run_id = 'run-noagent'",
                        [],
                    )
                    .expect("null agent");
            }
            // An exact seed workspace must not rescue it: no seed fallback.
            let err = resolve_session_identity(&store, "sess-noagent", "jira-assistant")
                .expect_err("a run-bound session with no agent must not resolve");
            let text = err.to_string();
            assert!(text.contains("run-noagent"), "{text}");
            assert!(text.contains("refusing to start"), "{text}");
        }
    }

    #[test]
    fn session_with_no_run_keeps_the_seed_and_builtins_fallback() {
        let store = SqliteWorkflowStore::in_memory().expect("store");
        assert_eq!(
            resolve_session_identity(&store, "sess-bare", "jira-assistant").expect("seed"),
            AgentIdentity::Resolved("urn:vam:agent:local.vam.dev/vam/jira-assistant".to_string())
        );
        assert_eq!(
            resolve_session_identity(&store, "sess-bare", "operator--nothing").expect("bare"),
            AgentIdentity::Unresolved
        );
    }

    #[test]
    fn resolve_agent_identity_ignores_starts_with_heuristics() {
        let store = SqliteWorkflowStore::in_memory().expect("store");
        let identity = resolve_agent_identity(&store, "sess-missing", "jira").expect("resolve");
        assert_eq!(
            identity,
            AgentIdentity::Unresolved,
            "prefix heuristics belong to resolve_seed_dir, not identity"
        );
    }

    #[test]
    fn boot_does_not_overwrite_existing_head() {
        let dir = tempfile::tempdir().unwrap();
        let store = SqliteWorkflowStore::in_memory().expect("store should initialize");
        let layout = vam_storage::Drive9Layout::new(dir.path());
        let chunk_store = vam_storage::ChunkStore::new(layout.clone());
        let manifest_manager =
            vam_storage::ManifestManager::new(layout.clone(), chunk_store.clone());

        let head_hash = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
        let snap_hash = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
        manifest_manager.write_head("ws-1", head_hash).unwrap();
        store
            .record_snapshot(&snapshot_meta("ws-1", snap_hash))
            .unwrap();

        restore_head_from_snapshot_if_missing_at(&store, "ws-1", dir.path()).unwrap();
        assert_eq!(
            manifest_manager.read_head("ws-1").unwrap().as_deref(),
            Some(head_hash)
        );
    }

    #[test]
    fn boot_restores_head_from_snapshot_when_missing() {
        let dir = tempfile::tempdir().unwrap();
        let store = SqliteWorkflowStore::in_memory().expect("store should initialize");
        let layout = vam_storage::Drive9Layout::new(dir.path());
        let chunk_store = vam_storage::ChunkStore::new(layout.clone());
        let manifest_manager =
            vam_storage::ManifestManager::new(layout.clone(), chunk_store.clone());

        let snap_hash = "cccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccc";
        store
            .record_snapshot(&snapshot_meta("ws-2", snap_hash))
            .unwrap();

        restore_head_from_snapshot_if_missing_at(&store, "ws-2", dir.path()).unwrap();
        assert_eq!(
            manifest_manager.read_head("ws-2").unwrap().as_deref(),
            Some(snap_hash)
        );
    }

    /// Team-apps TA-R17: a snapshot from before an app moved out gives HEAD without the app's
    /// data, and one from after keeps what an agent wrote under the old name.
    #[test]
    fn a_snapshot_from_before_a_move_is_restored_without_the_apps_data() {
        const AT: i64 = 2_000;
        let dir = tempfile::tempdir().unwrap();
        let store = SqliteWorkflowStore::in_memory().expect("store should initialize");
        let layout = vam_storage::Drive9Layout::new(dir.path());
        let chunks = vam_storage::ChunkStore::new(layout.clone());
        let manifests = vam_storage::ManifestManager::new(layout.clone(), chunks.clone());
        for (space, at, data) in [
            ("ws-before", AT - 5, false),
            ("ws-same", AT, false),
            ("ws-after", AT + 5, true),
        ] {
            let link = crate::app_place::Link {
                space_id: space.to_string(),
                path: "apps/bills".to_string(),
                page_id: format!("pg-{space}"),
                base_version: 1,
                made_at: AT,
            };
            crate::app_place::add_link_in(&store.spaces_conn().unwrap(), &link).unwrap();
            let mut list = vam_storage::MerkleManifest::new(space.to_string(), None);
            list.created_at = at.to_string();
            for path in ["workspace/apps/bills/data/a", "workspace/notes.md"] {
                list.files.push(vam_storage::ManifestFile {
                    path: path.to_string(),
                    size_bytes: 1,
                    mode_permissions: 0o100_644,
                    chunks: vec![chunks.put_chunk(b"x").unwrap()],
                });
            }
            let hash = manifests.commit_manifest(&list).unwrap();
            let mut meta = snapshot_meta(space, &hash);
            meta.snapshot_id = format!("snap-{space}");
            store.record_snapshot(&meta).unwrap();

            restore_head_from_snapshot_if_missing_at(&store, space, dir.path()).unwrap();
            let head = manifests.read_head(space).unwrap().unwrap();
            let head = manifests.get_manifest(space, &head).unwrap();
            let paths: Vec<&str> = head.files.iter().map(|f| f.path.as_str()).collect();
            assert_eq!(
                paths.contains(&"workspace/apps/bills/data/a"),
                data,
                "{space}"
            );
            assert!(paths.contains(&"workspace/notes.md"), "{space}");
        }
    }

    #[test]
    fn record_workspace_snapshot_uses_committed_hash() {
        let store = SqliteWorkflowStore::in_memory().expect("store should initialize");
        let manifest_hash = "dddddddddddddddddddddddddddddddddddddddddddddddddddddddddddddddd";
        let meta = record_workspace_snapshot(
            &store,
            "sess-1",
            "ws-3",
            "snap-post-commit",
            manifest_hash,
            Some(5),
            None,
        )
        .unwrap();
        assert_eq!(meta.drive9_manifest_hash, manifest_hash);
        assert_eq!(meta.kind, SnapshotKind::Cold);
        let latest = store
            .find_latest_snapshot_for_workspace("ws-3")
            .unwrap()
            .expect("snapshot should be recorded");
        assert_eq!(latest.drive9_manifest_hash, manifest_hash);
    }

    fn terminated_holder(store: &SqliteWorkflowStore, root: &std::path::Path, session: &str) {
        store
            .create_session(session, None, "vm-x", "ws-lock", "prof")
            .unwrap();
        store
            .update_observed_state(session, crate::session::ObservedState::Terminated)
            .unwrap();
        let lock = root.join("workspaces/ws-lock");
        std::fs::create_dir_all(&lock).unwrap();
        std::fs::write(lock.join("write.lock"), session).unwrap();
    }

    #[test]
    fn a_dead_holders_lock_is_reclaimed_but_not_while_its_stop_awaits_settlement() {
        let root = tempfile::tempdir().unwrap();
        let layout = vam_storage::Drive9Layout::new(root.path());
        let store = SqliteWorkflowStore::in_memory().unwrap();
        terminated_holder(&store, root.path(), "sess-stopped");

        // A stop took the VM down; its tree has not been settled.
        store.session_ends.track("sess-stopped");
        assert!(store.session_ends.begin_stop("sess-stopped"));
        reclaim_stale_workspace_lock_at(&store, &layout, "ws-lock", "sess-new");
        assert_eq!(
            vam_storage::read_workspace_lock_holder(&layout, "ws-lock").unwrap(),
            Some("sess-stopped".to_string()),
            "the lock stays until the finalizer has settled the tree"
        );

        // Settled: now it is stale like any other dead holder's.
        store.session_ends.finish_settle("sess-stopped");
        reclaim_stale_workspace_lock_at(&store, &layout, "ws-lock", "sess-new");
        assert_eq!(
            vam_storage::read_workspace_lock_holder(&layout, "ws-lock").unwrap(),
            None
        );
    }
}
