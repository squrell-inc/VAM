//! The warm pool (SU4, spec `runtime-suspend/4-warm-pool.md`): a few VMs of the node's default
//! golden snapshot, loaded and kept paused ahead of time.
//!
//! About 100 ms of a golden restore is spawning the VMM, staging the files and loading the
//! snapshot, none of which depends on the run. A pooled VM has done exactly those steps under a
//! session id made ahead of time (`sess-run-pool-...`), onto that session's vsock path, with a
//! slot of its own and a lease on its golden key. It has no workspace drive patched in, no
//! identity, and it is never resumed or reseeded. Off unless `VAMD_WARM_POOL` is above 0.
//!
//! This file fills and drains the pool (SU-R31, R34) and hands a VM to a run (SU-R32): a run
//! started through `POST /v1/runs` takes one with [`WarmPool::claim`], uses its session id, and
//! the create path patches the run's drive into it, resumes and reseeds it. A [`PoolClaim`] kills
//! the VM when it is dropped unused, so no early return leaves a VM and a slot behind.
//!
//! **Ownership of the VMM.** A pooled VM runs as its own process. Once it is loaded the pool
//! detaches its handle and drops it, keeping only the pid, so dropping a handle never kills a
//! pooled VM by accident. Before that point the handle is not detached, so a failed fill stops
//! its half-made VM when it is dropped. The pool stops a VM only on purpose, through
//! [`manager::adopted_vmm`](crate::manager) and `shutdown`.
//!
//! **Left-overs.** The pool writes the ids, pids and start times of its VMs to
//! `<drive9 root>/warm-pool.json`. A pooled VM has no session row, so reconciliation never sees
//! it; at vamd start [`cleanup_left_over`] reads that file and stops what it names (checking
//! the pid's start time first, so a reused pid is never signalled), then removes the file.
//! Pool ids are made fresh each time and never reused.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock};

use serde::{Deserialize, Serialize};
use vam_core::CidAllocator;

use crate::error::OrchestratorError;
use crate::golden::{self, GoldenLease};
use crate::manager::VmmStartTime;
use crate::VmmFactory;

const ENV_POOL: &str = "VAMD_WARM_POOL";
const STATE_FILE: &str = "warm-pool.json";
/// Session ids of pooled VMs start with this, so a pool VM is told from a run's.
pub const POOL_ID_PREFIX: &str = "sess-run-pool-";

/// The configured pool size: `VAMD_WARM_POOL` as a whole number, 0 (off) when unset or invalid.
pub fn target_from_env() -> usize {
    parse_target(std::env::var(ENV_POOL).ok().as_deref())
}

fn parse_target(raw: Option<&str>) -> usize {
    match raw.map(str::trim) {
        None | Some("") => 0,
        Some(raw) => raw.parse::<u32>().map(|n| n as usize).unwrap_or_else(|_| {
            tracing::warn!("[pool] {ENV_POOL}={raw:?} is not a whole number; the pool is off");
            0
        }),
    }
}

/// `<drive9 root>/warm-pool.json`.
pub fn state_file(drive9_root: &Path) -> PathBuf {
    drive9_root.join(STATE_FILE)
}

/// One pooled VM: loaded, paused, nothing of a run in it.
pub struct PooledVm {
    /// The session id the claiming run will use (`sess-run-pool-...`).
    pub session_id: String,
    pub vm_id: String,
    /// The allocator slot the VM holds.
    pub slot: u32,
    pub pid: u32,
    /// The pid's start time, read when the VM was loaded: the pid is signalled only while it
    /// still names this process (never a reused pid).
    pub start_time: u64,
    /// The golden key it was loaded from.
    pub golden_key: String,
    /// The golden memory file it mapped, read before the load (SU-R35). `None` when unreadable.
    pub golden_identity: Option<String>,
    /// Whether it was loaded with dirty-page tracking.
    pub track_dirty_pages: bool,
    /// Holds the golden snapshot against eviction while the VM maps it.
    pub lease: GoldenLease,
    pub created_at: std::time::Instant,
}

/// A pooled VM taken for a run (SU-R32). Whoever holds it owns the VM, its slot and its lease;
/// dropped unused it stops the VM, so a run that fails before it boots leaves nothing behind.
pub struct PoolClaim {
    pool: Arc<WarmPool>,
    vm: Option<PooledVm>,
    /// The session took the slot over: stopping the VM leaves the slot to the session.
    slot_with_session: bool,
    /// The session row names the VMM: its teardown owns the process from here.
    recorded: bool,
}

impl PoolClaim {
    /// The session id of the pooled VM, which the run uses.
    pub fn session_id(&self) -> &str {
        self.vm.as_ref().map_or("", |v| v.session_id.as_str())
    }

    /// The claimed VM, unless it was stopped already.
    pub fn vm(&self) -> Option<&PooledVm> {
        self.vm.as_ref()
    }

    /// The session now owns the VM's slot and frees it itself.
    pub fn hand_slot_to_session(&mut self) {
        self.slot_with_session = true;
    }

    /// The session row records the VMM's pid; dropping the claim no longer stops the VM.
    pub fn mark_recorded(&mut self) {
        self.recorded = true;
    }

    /// The pool the VM came from.
    pub fn pool(&self) -> &Arc<WarmPool> {
        &self.pool
    }

    /// Takes the VM out of the claim and returns the job that stops it (blocking: a VMM
    /// shutdown can wait seconds). Run it on a blocking thread, and await it where the stop must
    /// finish first. Its slot is freed unless the session took it over; the lease goes with the
    /// VM, so both are freed exactly once. `None` when the VM is already gone. The job returns
    /// whether the VM's exit is confirmed: when it is not, nothing may boot under its id or on
    /// its slot (see [`WarmPool::kill`]).
    pub fn stopper(&mut self, why: &str) -> Option<StopJob> {
        let vm = self.vm.take()?;
        let pool = self.pool.clone();
        let why = why.to_string();
        let free_slot = !self.slot_with_session;
        Some(Box::new(move || pool.kill_vm(vm, &why, free_slot)))
    }

    /// Stops the VM without blocking the caller: the stop runs on a blocking thread, and the
    /// pool refills afterwards.
    pub fn stop(&mut self, why: &str) {
        if let Some(job) = self.stopper(why) {
            let pool = self.pool.clone();
            run_detached(move || {
                let _ = job();
                pool.tick();
            });
        }
    }
}

/// A blocking stop of one pooled VM (see [`PoolClaim::stopper`]); `true` when its exit is
/// confirmed.
pub type StopJob = Box<dyn FnOnce() -> bool + Send + 'static>;

/// Runs `job` off the caller's thread: on the runtime's blocking pool inside a runtime, else on
/// a plain thread.
fn run_detached(job: impl FnOnce() + Send + 'static) {
    if let Ok(runtime) = tokio::runtime::Handle::try_current() {
        runtime.spawn_blocking(job);
    } else {
        std::thread::spawn(job);
    }
}

impl Drop for PoolClaim {
    fn drop(&mut self) {
        if !self.recorded {
            self.stop("a claim was dropped unused");
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct StateRow {
    session_id: String,
    vm_id: String,
    slot: u32,
    pid: u32,
    start_time: u64,
}

/// The pool of one node. Built once at start; shared by the sweeper and the create path.
pub struct WarmPool {
    entries: Mutex<Vec<PooledVm>>,
    /// Serialises fills and reconciles so two ticks never overfill.
    tick_lock: Mutex<()>,
    target: AtomicUsize,
    allocator: Arc<CidAllocator>,
    vmm_factory: VmmFactory,
    drive9_root: PathBuf,
    /// Loads with dirty-page tracking (`VAMD_SUSPEND` on).
    track_dirty_pages: bool,
    counter: AtomicU64,
    /// Serialises the state file's writes.
    state_lock: Mutex<()>,
    /// Pooled VMs whose stop was not confirmed (the process was still there after `shutdown`, or
    /// its start time was unreadable): their slots stay allocated, their leases held and their
    /// rows in the state file, so the next start's [`cleanup_left_over`] tries again. VMs an
    /// earlier vamd left that are still there ([`WarmPool::adopt_left_over`]) are here too, with
    /// no lease (the golden key they mapped is not recorded).
    unconfirmed: Mutex<Vec<(StateRow, Option<GoldenLease>)>>,
    /// When a session last needed a pooled VM's slot (unix seconds); the pool does not refill
    /// for a while after, so a full node does not keep trading pooled VMs for slots.
    slot_wanted_at: AtomicU64,
}

/// How long after a session needed a slot the pool stays below its size.
const REFILL_PAUSE_SECS: u64 = 300;

fn unix_secs() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// Pools by the allocator they draw slots from, so the create path (which holds the allocator)
/// finds the node's pool without a new argument.
fn registry() -> &'static Mutex<HashMap<usize, Arc<WarmPool>>> {
    static REG: OnceLock<Mutex<HashMap<usize, Arc<WarmPool>>>> = OnceLock::new();
    REG.get_or_init(|| Mutex::new(HashMap::new()))
}

fn registry_key(allocator: &Arc<CidAllocator>) -> usize {
    Arc::as_ptr(allocator) as usize
}

/// The pool that draws slots from `allocator`, when one is on.
pub fn pool_for(allocator: &Arc<CidAllocator>) -> Option<Arc<WarmPool>> {
    lock(registry()).get(&registry_key(allocator)).cloned()
}

/// Frees one pooled slot for a session that found the allocator full (SU-R34): kills exactly one
/// pooled VM and returns whether one was there. Blocking.
pub fn free_one_slot(allocator: &Arc<CidAllocator>) -> bool {
    pool_for(allocator).is_some_and(|pool| {
        pool.slot_wanted_at.store(unix_secs(), Ordering::SeqCst);
        pool.drain_one("a session needs a slot")
    })
}

/// The start time of `pid`, telling a pid that is gone from one whose start time cannot be read
/// (unknown: never signalled, and never taken for gone). The mock's sentinel pid has a fixed one,
/// in tests only ([`crate::manager::is_mock_pid`]).
fn start_time_of(pid: u32) -> VmmStartTime {
    crate::manager::probe_vmm_start_time(pid)
}

/// Whether the pooled VM recorded with (`pid`, `start_time`) is still that process.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Liveness {
    /// The pid still names the VM: it is stopped through it.
    Ours,
    /// Gone, or the pid names another process now: only its files are cleaned.
    NotOurs,
    /// The start time could not be read: the VM may still run. It is not signalled, and its
    /// slot, lease and record are kept as for a stop that was not confirmed.
    Unknown,
}

fn liveness(pid: u32, start_time: u64) -> Liveness {
    if start_time == 0 {
        return Liveness::NotOurs;
    }
    match start_time_of(pid) {
        VmmStartTime::Is(now) if now == start_time => Liveness::Ours,
        VmmStartTime::Is(_) | VmmStartTime::Gone => Liveness::NotOurs,
        VmmStartTime::Unreadable => Liveness::Unknown,
    }
}

impl WarmPool {
    /// A pool of up to `target` VMs on `drive9_root`'s default snapshot, registered for
    /// [`pool_for`]. Nothing runs until [`WarmPool::tick`].
    pub fn start(
        allocator: Arc<CidAllocator>,
        vmm_factory: VmmFactory,
        drive9_root: PathBuf,
        target: usize,
        track_dirty_pages: bool,
    ) -> Arc<Self> {
        let pool = Arc::new(Self {
            entries: Mutex::new(Vec::new()),
            tick_lock: Mutex::new(()),
            target: AtomicUsize::new(target),
            allocator: allocator.clone(),
            vmm_factory,
            drive9_root,
            track_dirty_pages,
            counter: AtomicU64::new(0),
            state_lock: Mutex::new(()),
            unconfirmed: Mutex::new(Vec::new()),
            slot_wanted_at: AtomicU64::new(0),
        });
        lock(registry()).insert(registry_key(&allocator), pool.clone());
        pool
    }

    pub fn target(&self) -> usize {
        self.target.load(Ordering::SeqCst)
    }

    pub fn set_target(&self, target: usize) {
        self.target.store(target, Ordering::SeqCst);
    }

    /// How many VMs are pooled now.
    pub fn len(&self) -> usize {
        lock(&self.entries).len()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// The session ids pooled now.
    pub fn session_ids(&self) -> Vec<String> {
        lock(&self.entries)
            .iter()
            .map(|e| e.session_id.clone())
            .collect()
    }

    /// One pass: drain what no longer fits (the default key changed, the memory file changed,
    /// the target is lower), then fill up to the target. Blocking; run it on a blocking thread.
    /// Never fails: a failed fill is logged and tried again on the next pass.
    pub fn tick(&self) {
        let _tick = lock(&self.tick_lock);
        let candidate = golden::default_golden_key()
            .filter(|key| golden::golden_ready(&self.drive9_root, key))
            .and_then(|_| golden::resolve_pool_candidate(&self.drive9_root).ok());
        self.drain_stale(candidate.as_ref());
        let target = self.target();
        while self.len() > target {
            if !self.drain_one("the pool size is lower") {
                break;
            }
        }
        if let Some(candidate) = candidate {
            if let Err(e) = self.fill(&candidate, target) {
                eprintln!("[pool] fill failed: {e}");
            }
        }
    }

    /// Kills every pooled VM whose key or memory file is not the current default snapshot's
    /// (`candidate` is `None` when there is no ready default snapshot: all of them go).
    fn drain_stale(&self, candidate: Option<&golden::GoldenRestoreCandidate>) {
        let stale: Vec<PooledVm> = {
            let mut entries = lock(&self.entries);
            let (keep, stale): (Vec<_>, Vec<_>) = std::mem::take(&mut *entries)
                .into_iter()
                .partition(|e| match candidate {
                    Some(c) => {
                        e.golden_key == c.meta.key
                            && e.golden_identity == golden::memory_identity(&c.paths)
                    }
                    None => false,
                });
            *entries = keep;
            stale
        };
        if stale.is_empty() {
            return;
        }
        for vm in stale {
            self.kill(vm, "the golden snapshot changed");
        }
        self.write_state();
    }

    fn fill(
        &self,
        candidate: &golden::GoldenRestoreCandidate,
        target: usize,
    ) -> Result<(), OrchestratorError> {
        while self.len() < target {
            // A session needed a slot lately: leave the slots to sessions for a while.
            let wanted = self.slot_wanted_at.load(Ordering::SeqCst);
            if wanted != 0 && unix_secs().saturating_sub(wanted) < REFILL_PAUSE_SECS {
                return Ok(());
            }
            let vm = self.fill_one(candidate)?;
            lock(&self.entries).push(vm);
            self.write_state();
        }
        Ok(())
    }

    /// Makes one pooled VM: slot, id, spawn, stage, load paused, lease. Nothing is patched,
    /// resumed or reseeded.
    fn fill_one(
        &self,
        candidate: &golden::GoldenRestoreCandidate,
    ) -> Result<PooledVm, OrchestratorError> {
        let slot = self
            .allocator
            .allocate()
            .map_err(|e| OrchestratorError::Core(format!("slot allocation: {e}")))?;
        let session_id = format!(
            "{POOL_ID_PREFIX}{}-{}",
            crate::api::uuid_like(),
            self.counter.fetch_add(1, Ordering::SeqCst)
        );
        let vm_id = format!("vm-{session_id}");
        match self.load_one(candidate, slot, &session_id, &vm_id) {
            Ok(vm) => Ok(vm),
            Err(e) => {
                self.allocator.release(slot);
                Err(e)
            }
        }
    }

    fn load_one(
        &self,
        candidate: &golden::GoldenRestoreCandidate,
        slot: u32,
        session_id: &str,
        vm_id: &str,
    ) -> Result<PooledVm, OrchestratorError> {
        let vsock = vam_core::jail::vsock_uds_path(vm_id);
        // Read before the load, as a golden restore does (SU-R29, R35).
        let golden_identity = golden::memory_identity(&candidate.paths);
        let disk_len = std::fs::metadata(&candidate.paths.companion_disk)
            .map_err(|e| OrchestratorError::Core(format!("pool golden disk: {e}")))?
            .len();
        let lease = golden::lease(&candidate.meta.key);
        // The handle is not detached yet: if anything below fails, dropping it stops the VMM.
        let mut vmm = (self.vmm_factory)(vm_id, candidate.guest_cid);
        let mut steps = Vec::new();
        let loaded = golden::load_paused_from_golden(
            vmm.as_mut(),
            &golden::SnapshotFiles {
                mem: &candidate.paths.vm_mem,
                state: &candidate.paths.vm_state,
                rootfs: &candidate.rootfs,
                recorded_disk_len: disk_len,
            },
            &vsock,
            self.track_dirty_pages,
            &mut steps,
        );
        let pid = match loaded {
            Ok(()) => vmm.get_pid(),
            Err(e) => {
                let _ = vmm.shutdown();
                let _ = std::fs::remove_file(&vsock);
                return Err(e);
            }
        };
        let Some(pid) = pid else {
            let _ = vmm.shutdown();
            return Err(OrchestratorError::Core("pool: missing VMM pid".into()));
        };
        // Without its start time the pid could never be signalled safely: no VM is pooled then.
        let start_time = match start_time_of(pid) {
            VmmStartTime::Is(start_time) => start_time,
            VmmStartTime::Gone | VmmStartTime::Unreadable => 0,
        };
        if start_time == 0 {
            let _ = vmm.shutdown();
            let _ = std::fs::remove_file(&vsock);
            return Err(OrchestratorError::Core(
                "pool: the VMM's start time is unreadable".into(),
            ));
        }
        // From here the VM is the pool's; only `kill` stops it.
        vmm.detach();
        drop(vmm);
        Ok(PooledVm {
            session_id: session_id.to_string(),
            vm_id: vm_id.to_string(),
            slot,
            pid,
            start_time,
            golden_key: candidate.meta.key.clone(),
            golden_identity,
            track_dirty_pages: self.track_dirty_pages,
            lease,
            created_at: std::time::Instant::now(),
        })
    }

    /// Takes one pooled VM out of the pool. The caller owns it: its slot and lease go with it.
    pub fn take(&self) -> Option<PooledVm> {
        let vm = lock(&self.entries).pop();
        if vm.is_some() {
            self.write_state();
        }
        vm
    }

    /// Takes one pooled VM of golden key `key` for a run, atomically: two runs never get the
    /// same VM. `None` when none of that key is ready (SU-R32).
    pub fn claim(self: &Arc<Self>, key: &str) -> Option<PoolClaim> {
        let vm = {
            let mut entries = lock(&self.entries);
            let at = entries.iter().rposition(|e| e.golden_key == key)?;
            entries.remove(at)
        };
        self.write_state();
        Some(PoolClaim {
            pool: self.clone(),
            vm: Some(vm),
            slot_with_session: false,
            recorded: false,
        })
    }

    /// Stops one pooled VM and frees its slot and lease. Returns whether one was there. Blocking.
    /// The state file keeps naming the VM until its stop is over, so a vamd that exits meanwhile
    /// leaves the record for the next start's cleanup.
    pub fn drain_one(&self, why: &str) -> bool {
        let Some(vm) = lock(&self.entries).pop() else {
            return false;
        };
        self.kill(vm, why);
        self.write_state();
        true
    }

    /// Stops every pooled VM and turns the pool off (vamd shutdown). Blocking.
    pub fn drain_all(&self, why: &str) {
        let _tick = lock(&self.tick_lock);
        self.set_target(0);
        while self.drain_one(why) {}
        lock(registry()).remove(&registry_key(&self.allocator));
        // A VM whose stop was not confirmed stays named for the next start's cleanup.
        self.write_state();
    }

    /// Stops a pooled VM and frees its slot and lease. Returns whether its exit is confirmed.
    ///
    /// The pid is signalled only while its start time is the one read at the fill; a VM already
    /// gone (or a pid that names another process now) only has its files cleaned. A VM still
    /// there after its `shutdown` is not confirmed: its slot stays allocated, its lease held and
    /// its row in the state file (for the next start's cleanup), and it is logged.
    pub fn kill(&self, vm: PooledVm, why: &str) -> bool {
        self.kill_vm(vm, why, true)
    }

    /// [`Self::kill`], leaving the slot to its new owner when `free_slot` is false (a session
    /// that took the slot over and boots again on it).
    fn kill_vm(&self, vm: PooledVm, why: &str, free_slot: bool) -> bool {
        eprintln!("[pool] draining {}: {why}", vm.session_id);
        let mut vmm = crate::manager::adopted_vmm(&self.vmm_factory, &vm.vm_id, vm.slot, vm.pid);
        let confirmed = match liveness(vm.pid, vm.start_time) {
            Liveness::Ours => {
                if let Err(e) = vmm.shutdown() {
                    eprintln!("[pool] could not stop {}: {e}", vm.vm_id);
                }
                crate::manager::vmm_exit_confirmed(vmm.as_ref(), vm.pid, vm.start_time)
            }
            Liveness::NotOurs => {
                // Gone, or the pid is someone else's now: never signal it, only clean its files.
                vmm.cleanup_after_exit();
                true
            }
            // Unknown: never signalled, and kept as a stop that is not confirmed.
            Liveness::Unknown => false,
        };
        // Stopped once, on purpose: the handle's drop must not signal the pid again.
        vmm.detach();
        if !confirmed {
            eprintln!(
                "[pool] WARNING: {} (pid {}) is still there after its shutdown; its slot stays \
                 allocated and its record stays for the next start's cleanup",
                vm.vm_id, vm.pid
            );
            let row = StateRow {
                session_id: vm.session_id,
                vm_id: vm.vm_id,
                slot: vm.slot,
                pid: vm.pid,
                start_time: vm.start_time,
            };
            lock(&self.unconfirmed).push((row, Some(vm.lease)));
            self.write_state();
            return false;
        }
        let _ = std::fs::remove_file(vam_core::jail::vsock_uds_path(&vm.vm_id));
        if free_slot {
            self.allocator.release(vm.slot);
        }
        // `vm.lease` drops here, releasing the golden snapshot.
        true
    }

    /// How many pooled VMs were stopped without a confirmed exit (their slots stay allocated).
    pub fn unconfirmed_stops(&self) -> usize {
        lock(&self.unconfirmed).len()
    }

    /// Takes over the VMs an earlier vamd left whose exit [`cleanup_left_over`] could not confirm
    /// (their slots are reserved already, [`LeftOver::reserve_slots`]): this pool's state file
    /// keeps naming them, so a write of its own never drops their records before their exit is
    /// confirmed by a later start.
    pub fn adopt_left_over(&self, left_over: &LeftOver) {
        if left_over.kept.is_empty() {
            return;
        }
        lock(&self.unconfirmed).extend(left_over.kept.iter().map(|row| (row.clone(), None)));
        self.write_state();
    }

    /// Fills the pool again in the background (after a claim). A pass in progress makes this one
    /// wait for it, so two never overfill.
    pub fn refill_in_background(self: &Arc<Self>) {
        let pool = self.clone();
        if let Ok(runtime) = tokio::runtime::Handle::try_current() {
            runtime.spawn_blocking(move || pool.tick());
        } else {
            std::thread::spawn(move || pool.tick());
        }
    }

    /// Writes the ids, pids and start times of the pooled VMs, for the next start's cleanup.
    fn write_state(&self) {
        let _state = lock(&self.state_lock);
        let mut rows: Vec<StateRow> = lock(&self.entries)
            .iter()
            .map(|e| StateRow {
                session_id: e.session_id.clone(),
                vm_id: e.vm_id.clone(),
                slot: e.slot,
                pid: e.pid,
                start_time: e.start_time,
            })
            .collect();
        rows.extend(lock(&self.unconfirmed).iter().map(|(row, _)| row.clone()));
        let path = state_file(&self.drive9_root);
        if rows.is_empty() {
            let _ = std::fs::remove_file(&path);
            return;
        }
        let tmp = path.with_extension("json.tmp");
        let written = serde_json::to_vec(&rows)
            .map_err(|e| e.to_string())
            .and_then(|bytes| std::fs::write(&tmp, bytes).map_err(|e| e.to_string()))
            .and_then(|_| std::fs::rename(&tmp, &path).map_err(|e| e.to_string()));
        if let Err(e) = written {
            eprintln!("[pool] could not write {}: {e}", path.display());
        }
    }
}

/// What [`cleanup_left_over`] found.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct LeftOver {
    /// VMs stopped, their exit confirmed.
    pub stopped: usize,
    /// VMs already gone (or whose pid names another process now): only their files went.
    pub gone: usize,
    /// VMs still there after their shutdown, or whose start time could not be read: their rows
    /// stay in the file for the next start.
    pub still_running: usize,
    /// The rows of the `still_running` VMs.
    kept: Vec<StateRow>,
}

impl LeftOver {
    /// How many VMs the file named.
    pub fn named(&self) -> usize {
        self.stopped + self.gone + self.still_running
    }

    /// Reserves in `allocator` the slots of the VMs whose exit is not confirmed, before any
    /// session is admitted: no session boots on the slot of a VM that may still run. Returns how
    /// many were reserved; a slot already held is logged and left as it is.
    pub fn reserve_slots(&self, allocator: &CidAllocator) -> usize {
        let mut reserved = 0;
        for row in &self.kept {
            match allocator.reserve(row.slot) {
                Ok(()) => reserved += 1,
                Err(e) => eprintln!(
                    "[pool] WARNING: slot {} of left-over {} not reserved: {e}",
                    row.slot, row.vm_id
                ),
            }
        }
        reserved
    }
}

/// At vamd start: stops the pooled VMs an earlier process left (the file names them), cleans their
/// jails, and removes the file. A pid whose start time no longer matches is not signalled; only
/// the files of that VM go. A VM still there after its shutdown keeps its row (the file is
/// rewritten with only those rows), so a later start tries again. Blocking.
pub fn cleanup_left_over(drive9_root: &Path, vmm_factory: &VmmFactory) -> LeftOver {
    let path = state_file(drive9_root);
    let mut found = LeftOver::default();
    let Ok(raw) = std::fs::read(&path) else {
        return found;
    };
    let rows: Vec<StateRow> = match serde_json::from_slice(&raw) {
        Ok(rows) => rows,
        Err(e) => {
            eprintln!(
                "[pool] WARNING: {} is unreadable ({e}); removing it. Pooled VMs it named, if any, \
                 are not stopped",
                path.display()
            );
            let _ = std::fs::remove_file(&path);
            return found;
        }
    };
    let mut kept = Vec::new();
    for row in rows {
        let mut vmm = crate::manager::adopted_vmm(vmm_factory, &row.vm_id, row.slot, row.pid);
        let alive = liveness(row.pid, row.start_time);
        if alive == Liveness::Unknown {
            // The VM may still run: never signalled, never taken for gone.
            eprintln!(
                "[pool] WARNING: left-over {} (pid {}): its start time is unreadable; its record stays",
                row.vm_id, row.pid
            );
            found.still_running += 1;
            vmm.detach();
            kept.push(row);
            continue;
        }
        if alive == Liveness::Ours {
            eprintln!("[pool] stopping left-over {}", row.session_id);
            if let Err(e) = vmm.shutdown() {
                eprintln!("[pool] could not stop {}: {e}", row.vm_id);
            }
            if crate::manager::vmm_exit_confirmed(vmm.as_ref(), row.pid, row.start_time) {
                found.stopped += 1;
            } else {
                eprintln!(
                    "[pool] WARNING: left-over {} (pid {}) is still there after its shutdown; \
                     its record stays",
                    row.vm_id, row.pid
                );
                found.still_running += 1;
                vmm.detach();
                kept.push(row);
                continue;
            }
        } else {
            // Gone, or the pid is someone else's now: never signal it.
            vmm.cleanup_after_exit();
            found.gone += 1;
        }
        // The drop of an adopted handle signals its pid: never for a pid that is someone else's,
        // and never twice.
        vmm.detach();
        let _ = std::fs::remove_file(vam_core::jail::vsock_uds_path(&row.vm_id));
    }
    found.kept = kept.clone();
    if kept.is_empty() {
        let _ = std::fs::remove_file(&path);
    } else {
        let tmp = path.with_extension("json.tmp");
        let written = serde_json::to_vec(&kept)
            .map_err(|e| e.to_string())
            .and_then(|bytes| std::fs::write(&tmp, bytes).map_err(|e| e.to_string()))
            .and_then(|_| std::fs::rename(&tmp, &path).map_err(|e| e.to_string()));
        if let Err(e) = written {
            eprintln!("[pool] could not write {}: {e}", path.display());
        }
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;
    use vam_core::MockVmm;

    #[test]
    fn target_reads_whole_numbers_only() {
        for (raw, want) in [("3", 3), (" 2 ", 2), ("0", 0), ("-1", 0), ("x", 0), ("", 0)] {
            assert_eq!(parse_target(Some(raw)), want, "{raw:?}");
        }
        assert_eq!(parse_target(None), 0);
    }

    #[test]
    fn left_over_vms_are_stopped_and_the_file_removed() {
        let dir = tempfile::tempdir().unwrap();
        let history = Arc::new(Mutex::new(Vec::new()));
        let factory: VmmFactory = {
            let h = history.clone();
            Arc::new(move |_, _| Box::new(MockVmm::with_shared_history(h.clone())))
        };
        let rows = vec![StateRow {
            session_id: format!("{POOL_ID_PREFIX}old"),
            vm_id: format!("vm-{POOL_ID_PREFIX}old"),
            slot: 7,
            pid: 12345,
            start_time: 123456789,
        }];
        std::fs::write(state_file(dir.path()), serde_json::to_vec(&rows).unwrap()).unwrap();
        let found = cleanup_left_over(dir.path(), &factory);
        assert_eq!((found.stopped, found.named()), (1, 1), "{found:?}");
        let hist = history.lock().unwrap().clone();
        assert!(hist.contains(&"adopt:12345".to_string()), "{hist:?}");
        assert!(hist.contains(&"shutdown".to_string()), "{hist:?}");
        assert!(!state_file(dir.path()).exists());
        assert_eq!(cleanup_left_over(dir.path(), &factory).named(), 0);
    }

    #[test]
    fn a_reused_pid_is_not_signalled() {
        let dir = tempfile::tempdir().unwrap();
        let history = Arc::new(Mutex::new(Vec::new()));
        let factory: VmmFactory = {
            let h = history.clone();
            Arc::new(move |_, _| Box::new(MockVmm::with_shared_history(h.clone())))
        };
        let rows = vec![StateRow {
            session_id: format!("{POOL_ID_PREFIX}old"),
            vm_id: format!("vm-{POOL_ID_PREFIX}old"),
            slot: 7,
            pid: 12345,
            start_time: 42,
        }];
        std::fs::write(state_file(dir.path()), serde_json::to_vec(&rows).unwrap()).unwrap();
        let found = cleanup_left_over(dir.path(), &factory);
        assert_eq!((found.gone, found.named()), (1, 1), "{found:?}");
        let hist = history.lock().unwrap().clone();
        assert!(!hist.contains(&"shutdown".to_string()), "{hist:?}");
        assert!(hist.contains(&"cleanup_after_exit".to_string()), "{hist:?}");
        // The handle is detached, so its drop (a real VMM's shutdown) never signals that pid.
        assert_eq!(hist.last().map(String::as_str), Some("detach"), "{hist:?}");
    }

    fn mock_factory(history: &Arc<Mutex<Vec<String>>>, alive_after_shutdown: bool) -> VmmFactory {
        let h = history.clone();
        Arc::new(move |_, _| {
            let mut vmm = MockVmm::with_shared_history(h.clone());
            vmm.alive_after_shutdown = alive_after_shutdown;
            Box::new(vmm)
        })
    }

    /// A left-over VM still there after its shutdown is reported apart from the stopped ones,
    /// and its row stays in the file for the next start.
    #[test]
    fn a_left_over_vm_that_does_not_exit_keeps_its_record() {
        let dir = tempfile::tempdir().unwrap();
        let history = Arc::new(Mutex::new(Vec::new()));
        let factory = mock_factory(&history, true);
        let rows = vec![StateRow {
            session_id: format!("{POOL_ID_PREFIX}stuck"),
            vm_id: format!("vm-{POOL_ID_PREFIX}stuck"),
            slot: 7,
            pid: 12345,
            start_time: 123456789,
        }];
        std::fs::write(state_file(dir.path()), serde_json::to_vec(&rows).unwrap()).unwrap();
        let found = cleanup_left_over(dir.path(), &factory);
        assert_eq!(
            found,
            LeftOver {
                stopped: 0,
                gone: 0,
                still_running: 1,
                kept: rows.clone(),
            }
        );
        let kept: Vec<StateRow> =
            serde_json::from_slice(&std::fs::read(state_file(dir.path())).unwrap()).unwrap();
        assert_eq!(kept.len(), 1);
        assert_eq!(kept[0].pid, 12345);

        // Its slot is reserved before any session is admitted, and a pool started afterwards
        // keeps naming it: its own writes of the state file never drop the record.
        let allocator = Arc::new(CidAllocator::new(3, 10));
        assert_eq!(found.reserve_slots(&allocator), 1);
        assert!(allocator.is_allocated(7));
        let pool = WarmPool::start(
            allocator.clone(),
            mock_factory(&history, false),
            dir.path().to_path_buf(),
            0,
            false,
        );
        pool.adopt_left_over(&found);
        assert_eq!(pool.unconfirmed_stops(), 1);
        pool.drain_all("vamd shutdown");
        let kept: Vec<StateRow> =
            serde_json::from_slice(&std::fs::read(state_file(dir.path())).unwrap()).unwrap();
        assert_eq!(
            kept, rows,
            "the left-over record stays until its exit is confirmed"
        );
        assert!(allocator.is_allocated(7), "its slot stays reserved");
    }

    /// A pid with no process is gone (its VM's files are cleaned, nothing signalled); only an
    /// unreadable start time is unknown.
    #[test]
    fn a_missing_pid_is_gone_not_unknown() {
        assert_eq!(start_time_of(4_000_000_000), VmmStartTime::Gone);
        assert_eq!(liveness(4_000_000_000, 99), Liveness::NotOurs);
        assert_eq!(liveness(12345, 0), Liveness::NotOurs);
        assert_eq!(liveness(12345, 123456789), Liveness::Ours);
    }

    fn pooled(pool: &WarmPool, name: &str, start_time: u64) -> PooledVm {
        let slot = pool.allocator.allocate().unwrap();
        PooledVm {
            session_id: format!("{POOL_ID_PREFIX}{name}"),
            vm_id: format!("vm-{POOL_ID_PREFIX}{name}"),
            slot,
            pid: 12345,
            start_time,
            golden_key: "gk".to_string(),
            golden_identity: None,
            track_dirty_pages: false,
            lease: golden::lease("gk"),
            created_at: std::time::Instant::now(),
        }
    }

    /// A pooled VM still there after its shutdown keeps its slot and its record; one whose stop
    /// is confirmed frees its slot.
    #[test]
    fn a_pooled_vm_whose_exit_is_not_confirmed_keeps_its_slot() {
        let dir = tempfile::tempdir().unwrap();
        let history = Arc::new(Mutex::new(Vec::new()));
        let allocator = Arc::new(CidAllocator::new(100, 110));
        let stuck = WarmPool::start(
            allocator.clone(),
            mock_factory(&history, true),
            dir.path().to_path_buf(),
            0,
            false,
        );
        let vm = pooled(&stuck, "stuck", 123456789);
        let slot = vm.slot;
        assert!(!stuck.kill(vm, "test"));
        assert!(allocator.is_allocated(slot), "the slot stays allocated");
        assert_eq!(stuck.unconfirmed_stops(), 1);
        let rows: Vec<StateRow> =
            serde_json::from_slice(&std::fs::read(state_file(dir.path())).unwrap()).unwrap();
        assert_eq!(rows.len(), 1, "the record stays for the next start");
        stuck.drain_all("test");
        assert!(
            state_file(dir.path()).exists(),
            "drain keeps the unconfirmed record"
        );

        let dir = tempfile::tempdir().unwrap();
        let allocator = Arc::new(CidAllocator::new(100, 110));
        let pool = WarmPool::start(
            allocator.clone(),
            mock_factory(&history, false),
            dir.path().to_path_buf(),
            0,
            false,
        );
        let vm = pooled(&pool, "ok", 123456789);
        let slot = vm.slot;
        assert!(pool.kill(vm, "test"));
        assert!(!allocator.is_allocated(slot));
        assert_eq!(pool.unconfirmed_stops(), 0);
    }

    /// A live drain or a failed claim never signals a pid whose start time is not the one read at
    /// the fill (the VM exited and the pid was reused): only its files are cleaned.
    #[test]
    fn a_pooled_vm_with_another_start_time_is_not_signalled() {
        let dir = tempfile::tempdir().unwrap();
        let history = Arc::new(Mutex::new(Vec::new()));
        let allocator = Arc::new(CidAllocator::new(100, 110));
        let pool = WarmPool::start(
            allocator.clone(),
            mock_factory(&history, false),
            dir.path().to_path_buf(),
            0,
            false,
        );
        let vm = pooled(&pool, "reused", 42);
        let slot = vm.slot;
        assert!(pool.kill(vm, "test"));
        let hist = history.lock().unwrap().clone();
        assert!(!hist.contains(&"shutdown".to_string()), "{hist:?}");
        assert!(hist.contains(&"cleanup_after_exit".to_string()), "{hist:?}");
        assert!(!allocator.is_allocated(slot));
    }
}
