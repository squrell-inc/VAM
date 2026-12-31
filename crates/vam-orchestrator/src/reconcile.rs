use crate::error::OrchestratorError;
use crate::session::ObservedState;
use crate::workflow::SqliteWorkflowStore;
use std::fs;
use std::path::Path;
use vam_core::CidAllocator;

/// A session that is gone but still holds its workspace lock over a tree on
/// disk: a crash (or a restart) caught it before its work was committed. The
/// lock is kept, and the tree settled by [`crate::session_end::settle_dead_trees`]
/// once the workspace manager is open. Nothing is abandoned.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeadTree {
    pub session_id: String,
    pub workspace_id: String,
    /// The VMM the session had, and its start time as recorded: the settle waits
    /// for it to be gone while the start time still matches, so a dying VMM is
    /// not still writing the image it is about to read.
    pub vmm_pid: Option<u32>,
    pub vmm_start_time: Option<u64>,
}

#[derive(Debug, Clone)]
pub struct ReconciliationReport {
    pub adopted_sessions: usize,
    pub reaped_orphans: usize,
    pub repaired_transitions: usize,
    pub freed_cids: Vec<u32>,
    pub duration_ms: u128,
    pub dead_trees: Vec<DeadTree>,
}

impl ReconciliationReport {
    pub fn to_json(&self) -> String {
        format!(
            "{{\"event\": \"vamd.reconciliation.completed\", \"summary\": {{\"adopted_sessions\": {}, \"reaped_orphans\": {}, \"repaired_transitions\": {}, \"freed_cids\": {:?}, \"duration_ms\": {}}}}}",
            self.adopted_sessions, self.reaped_orphans, self.repaired_transitions, self.freed_cids, self.duration_ms
        )
    }
}

/// Safe parser for field 22 (starttime) from /proc/<pid>/stat.
/// It correctly handles process names (comm, field 2) containing spaces or parentheses.
pub fn get_process_start_time(pid: u32) -> Result<u64, OrchestratorError> {
    let stat_path = format!("/proc/{}/stat", pid);
    let content = fs::read_to_string(&stat_path).map_err(|e| {
        if e.kind() == std::io::ErrorKind::NotFound {
            OrchestratorError::Core(format!("PID {} not found", pid))
        } else {
            OrchestratorError::Core(format!("Failed to read {}: {}", stat_path, e))
        }
    })?;

    // Find the last ')' to safely bypass the (comm) field which may contain spaces or parens.
    let last_paren = content.rfind(')').ok_or_else(|| {
        OrchestratorError::CorruptState(format!("Invalid stat file format for PID {}", pid))
    })?;

    let rest = &content[last_paren + 1..];
    let fields: Vec<&str> = rest.split_whitespace().collect();

    // Field 22 is starttime. Since we skipped pid (1) and comm (2), the remaining fields
    // start with field 3 (state) at index 0. Therefore, field 22 is at index 19 (22 - 3).
    let start_time_str = fields.get(19).ok_or_else(|| {
        OrchestratorError::CorruptState(format!("Could not find starttime field for PID {}", pid))
    })?;

    let start_time = start_time_str.parse::<u64>().map_err(|e| {
        OrchestratorError::CorruptState(format!(
            "Failed to parse starttime '{}' for PID {}: {}",
            start_time_str, pid, e
        ))
    })?;

    Ok(start_time)
}

/// Whether the process `pid` that started at `started` still runs. One that has exited and only
/// waits to be reaped does not. `true` when that can't be read.
pub(crate) fn process_runs(pid: u32, started: u64) -> bool {
    if crate::manager::is_mock_pid(pid) {
        return true;
    }
    let stat = match fs::read_to_string(format!("/proc/{pid}/stat")) {
        Ok(stat) => stat,
        Err(e) => return e.kind() != std::io::ErrorKind::NotFound,
    };
    // After the name, which may hold spaces: the state (field 3), then the start time (field 22).
    let Some((_, rest)) = stat.rsplit_once(')') else {
        return true;
    };
    let mut fields = rest.split_whitespace();
    let exited = matches!(fields.next(), Some("Z" | "X"));
    let other = fields
        .nth(18)
        .and_then(|v| v.parse::<u64>().ok())
        .is_some_and(|now| now != started);
    !(exited || other)
}

pub fn scan_proc_for_firecracker_pids() -> Vec<u32> {
    let mut pids = Vec::new();
    if let Ok(entries) = fs::read_dir("/proc") {
        for entry in entries.flatten() {
            if let Ok(file_type) = entry.file_type() {
                if file_type.is_dir() {
                    let name = entry.file_name();
                    let name_str = name.to_string_lossy();
                    if let Ok(pid) = name_str.parse::<u32>() {
                        let comm_path = format!("/proc/{}/comm", pid);
                        if let Ok(comm) = fs::read_to_string(comm_path) {
                            let comm_trimmed = comm.trim();
                            if comm_trimmed == "firecracker" || comm_trimmed == "jailer" {
                                pids.push(pid);
                            }
                        }
                    }
                }
            }
        }
    }
    pids
}

/// Adopt live microVMs, reap orphans, and repair dead sessions on `vamd` startup.
///
/// A parked run is rows in the store: no VM, so there is nothing to adopt.
/// Repairing a dead session and releasing its Drive9 `write.lock` must not
/// drop or replace that run's workspace reservation.
pub fn run_startup_reconciliation(
    store: &SqliteWorkflowStore,
    cid_allocator: &CidAllocator,
    mock_pids: Option<Vec<(u32, u64)>>,
    drive9_root: Option<&Path>,
) -> Result<ReconciliationReport, OrchestratorError> {
    let start_time = std::time::Instant::now();

    // Page app calls still `running` were cut short by the stop: no call of this process can be
    // running yet. They become `failed` and keep their key, so a retry replays the answer
    // (AP-R34).
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0);
    // A stored-call refresh's host session cut short by the stop: its rows go, nothing resumes
    // and the next trigger tries again (SR-R29).
    match crate::host_session::purge_leftovers(store) {
        Ok(0) => {}
        Ok(n) => {
            tracing::info!("[reconcile] {n} host session row set(s) of a stopped refresh dropped")
        }
        Err(e) => tracing::warn!("[reconcile] host session leftovers not dropped: {e}"),
    }
    let failed_calls = store.fail_running_app_calls(now)?;
    if failed_calls > 0 {
        tracing::warn!("[reconcile] {failed_calls} app call(s) running at the stop set failed");
    }

    // Before any request is served (team-apps TA-R54).
    store.raise_every_change_no()?;

    let mut adopted_sessions = 0;
    let mut reaped_orphans = 0;
    let mut repaired_transitions = 0;
    let mut freed_cids = Vec::new();

    // Parked runs have no VM. Snapshot reservations so this pass can prove it
    // did not drop or replace them while repairing other sessions.
    let reservations_before = store.list_workspace_reservations()?;

    // 1. Gather running process CIDs and start-times from /proc (or mock)
    let mut running_procs = std::collections::HashMap::new();
    if let Some(mock) = mock_pids {
        for (pid, st) in mock {
            running_procs.insert(pid, st);
        }
    } else {
        for pid in scan_proc_for_firecracker_pids() {
            if let Ok(st) = get_process_start_time(pid) {
                running_procs.insert(pid, st);
            }
        }
    }

    // 2. Load all sessions from SQL
    let sessions = store.load_all_sessions()?;
    let mut adopted_pids = std::collections::HashSet::new();

    // 3. Adopt matching sessions
    for session in &sessions {
        // Terminal sessions are not adopted. A parked run's session is
        // Terminated and has no VM, even when its old pid still appears in
        // the process list.
        if session.observed_state == ObservedState::Terminated
            || session.observed_state == ObservedState::Failed
        {
            continue;
        }

        if let Some(vmm_pid) = session.vmm_pid {
            if let Some(&actual_st) = running_procs.get(&vmm_pid) {
                if Some(actual_st) == session.vmm_start_time {
                    // Start-time matches! Adopt the process.
                    if let Some(cid) = session.guest_cid {
                        // Rehydrate CID allocator
                        let _ = cid_allocator.reserve(cid);
                    }
                    adopted_sessions += 1;
                    adopted_pids.insert(vmm_pid);
                }
            }
        }
    }

    // 4. Reap unadopted Orphans (running processes that don't belong to any active session)
    for (pid, _) in running_procs {
        if !adopted_pids.contains(&pid) {
            // Reaping orphan! (Bypass mock PID 12345 in tests)
            if pid != 12345 {
                #[cfg(unix)]
                {
                    unsafe { libc::kill(pid as i32, 9) };
                }
            }
            reaped_orphans += 1;
        }
    }

    // 5. Repair non-terminal sessions whose processes are dead
    for session in &sessions {
        if session.observed_state == ObservedState::Terminated
            || session.observed_state == ObservedState::Failed
        {
            continue;
        }

        let is_running_or_booting = session.observed_state == ObservedState::Running
            || session.observed_state == ObservedState::Booting
            || session.observed_state == ObservedState::Creating;

        if is_running_or_booting {
            let has_living_pid = session
                .vmm_pid
                .map(|p| adopted_pids.contains(&p))
                .unwrap_or(false);
            if !has_living_pid {
                // Dead process! Repair.
                store.update_observed_state(&session.session_id, ObservedState::Failed)?;
                if let Some(cid) = session.guest_cid {
                    freed_cids.push(cid);
                    cid_allocator.release(cid);
                }
                repaired_transitions += 1;
            }
        }
    }

    // A site an org admin allowed for one task does not outlive its session or run: drop the
    // allows of dead sessions and close the rows of ended tasks (GN-R65).
    match store.sweep_task_allows(now) {
        Ok(0) => {}
        Ok(n) => tracing::info!("[reconcile] {n} task-only site allow(s) or row(s) dropped"),
        Err(e) => tracing::warn!("[reconcile] task-only allows not swept: {e}"),
    }

    // 6. Drop Drive9 write locks held by sessions that were not adopted.
    // A stale write.lock must not block a later run. This does not release a
    // parked run's row in run_reservations; that reservation still blocks
    // CreateRun until resume, cancel, or expiry.
    //
    // A lock over a session tree that is still on disk is not stale: the
    // session died before its work was committed. Its lock stays and the tree
    // is handed back to be settled (committed, or kept), never dropped.
    let mut dead_trees = Vec::new();
    if let Some(root) = drive9_root {
        let layout = vam_storage::Drive9Layout::new(root);
        // On the empty stand-in database everything would look like an orphan (DS-R407).
        if !store.is_degraded() {
            // Page manifests are written before their rows: drop any a crash left without one.
            crate::page_publish::sweep_orphan_manifests(store, &layout);
            // A background copy's files are written before its rows: drop any tree a crash left.
            crate::background::sweep_orphan_copies(store, &layout);
        }
        for session in &sessions {
            let keep_lock = session
                .vmm_pid
                .map(|pid| adopted_pids.contains(&pid))
                .unwrap_or(false);
            if !keep_lock {
                let holds_lock = matches!(
                    vam_storage::read_workspace_lock_holder(&layout, &session.workspace_id),
                    Ok(Some(ref holder)) if holder == &session.session_id
                );
                let has_tree = layout
                    .session_dir(&session.session_id)
                    .join("materialized")
                    .is_dir();
                if holds_lock && has_tree {
                    dead_trees.push(DeadTree {
                        session_id: session.session_id.clone(),
                        workspace_id: session.workspace_id.clone(),
                        vmm_pid: session.vmm_pid,
                        vmm_start_time: session.vmm_start_time,
                    });
                    continue;
                }
                let _ = vam_storage::release_workspace_lock(
                    &layout,
                    &session.workspace_id,
                    Some(&session.session_id),
                );
            }
        }
    }

    let reservations_after = store.list_workspace_reservations()?;
    if reservations_before != reservations_after {
        return Err(OrchestratorError::CorruptState(
            "startup reconciliation changed workspace reservations for a parked run".into(),
        ));
    }

    let duration_ms = start_time.elapsed().as_millis();

    Ok(ReconciliationReport {
        adopted_sessions,
        reaped_orphans,
        repaired_transitions,
        freed_cids,
        duration_ms,
        dead_trees,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dead_session(
        store: &SqliteWorkflowStore,
        root: &std::path::Path,
        id: &str,
        ws: &str,
        pid: u32,
    ) {
        store
            .create_session(id, None, &format!("vm-{id}"), ws, "prof")
            .unwrap();
        store
            .update_observed_state(id, ObservedState::Booting)
            .unwrap();
        store.record_vmm(id, pid, 1, 3 + pid).unwrap();
        store
            .update_observed_state(id, ObservedState::Running)
            .unwrap();
        let dir = root.join("workspaces").join(ws);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("write.lock"), id).unwrap();
    }

    #[test]
    fn app_calls_running_at_the_stop_are_failed_by_startup_reconciliation() {
        let store = SqliteWorkflowStore::in_memory().unwrap();
        let begun = store
            .begin_app_call(&crate::page_calls::NewCall {
                page_id: "pg_1",
                version: 1,
                space_id: "sp_1",
                user_id: "u",
                action: "slow",
                key: Some("k"),
                input_sha256: "h",
                input_bytes: 2,
                agent_run: None,
            })
            .unwrap();
        let crate::page_calls::Begun::New { call_id } = begun else {
            panic!("a new row");
        };
        run_startup_reconciliation(&store, &CidAllocator::default(), Some(vec![]), None).unwrap();
        let row = store.app_call(&call_id).unwrap().unwrap();
        assert_eq!(row.status, "failed");
        assert_eq!(row.error_code.as_deref(), Some("machine_unavailable"));
        assert_eq!(row.reply().unwrap().http_status, 503);
        assert_eq!(row.idempotency_key.as_deref(), Some("k"));
    }

    /// DS-R407: the empty stand-in database knows no page and no copy.
    #[test]
    fn no_sweep_runs_on_the_fallback_store() {
        let root = tempfile::tempdir().unwrap();
        let layout = vam_storage::Drive9Layout::new(root.path());
        let list = layout.manifest_path("alice--ws", &format!("page-{}", "ab".repeat(32)));
        std::fs::create_dir_all(list.parent().unwrap()).unwrap();
        std::fs::write(&list, "{}").unwrap();
        let copy = crate::spaces::mint_id(crate::spaces::SPACE_PREFIX);
        crate::background::mark_copy_tree(&layout, &copy).unwrap();
        for degraded in [true, false] {
            let store = SqliteWorkflowStore::in_memory().unwrap();
            if degraded {
                store.set_degraded();
            }
            let cids = CidAllocator::default();
            run_startup_reconciliation(&store, &cids, Some(vec![]), Some(root.path())).unwrap();
            assert_eq!(list.exists(), degraded);
            assert_eq!(layout.workspace_dir(&copy).exists(), degraded);
        }
    }

    #[test]
    fn startup_drops_allows_of_dead_sessions() {
        let root = tempfile::tempdir().unwrap();
        let store = SqliteWorkflowStore::in_memory().unwrap();
        // One live session (adopted below) and one dead one.
        dead_session(&store, root.path(), "dead", "ws-1", 4001);
        store
            .update_observed_state("dead", ObservedState::Terminating)
            .unwrap();
        store
            .update_observed_state("dead", ObservedState::Terminated)
            .unwrap();
        store
            .create_session("live", None, "vm-live", "ws-2", "prof")
            .unwrap();
        {
            let c = store.connection.lock().unwrap();
            for sess in ["dead", "live", "missing"] {
                c.execute(
                    "INSERT INTO session_egress_allows VALUES (?1, 'a.vendor.com', 'admin', 1)",
                    [sess],
                )
                .unwrap();
            }
            // A pending task row of a session that is gone.
            c.execute(
                "INSERT INTO change_proposals (proposal_id, run_id, session_id, change, target, state,
                    requester_user_id, routed_to, created_at, scope)
                 VALUES ('p1', 'run-x', 'missing', 'ALLOW_HOST', 'a.vendor.com', 'pending', 'u1',
                         'org_admin', 1, 'task')",
                [],
            )
            .unwrap();
        }
        run_startup_reconciliation(&store, &CidAllocator::default(), Some(vec![]), None).unwrap();
        assert!(!store.session_has_task_allow("dead", "a.vendor.com"));
        assert!(!store.session_has_task_allow("missing", "a.vendor.com"));
        let row = store.get_change_row("p1").unwrap().unwrap();
        assert_eq!(row.state, "failed");
        assert_eq!(
            row.decision_reason,
            crate::change_proposal::TASK_ENDED_REASON
        );
    }

    #[test]
    fn a_dead_session_over_an_unsettled_tree_keeps_its_lock_and_is_handed_back() {
        let root = tempfile::tempdir().unwrap();
        let store = SqliteWorkflowStore::in_memory().unwrap();
        let cids = CidAllocator::default();
        dead_session(&store, root.path(), "sess-tree", "ws-tree", 4_000_001);
        dead_session(&store, root.path(), "sess-bare", "ws-bare", 4_000_002);
        std::fs::create_dir_all(
            root.path()
                .join("sessions/sess-tree/materialized/workspace"),
        )
        .unwrap();
        std::fs::write(
            root.path()
                .join("sessions/sess-tree/materialized/workspace/work.txt"),
            b"unsaved",
        )
        .unwrap();

        let report =
            run_startup_reconciliation(&store, &cids, Some(vec![]), Some(root.path())).unwrap();

        assert_eq!(
            report.dead_trees,
            vec![DeadTree {
                session_id: "sess-tree".into(),
                workspace_id: "ws-tree".into(),
                vmm_pid: Some(4_000_001),
                vmm_start_time: Some(1),
            }]
        );
        let layout = vam_storage::Drive9Layout::new(root.path());
        assert_eq!(
            vam_storage::read_workspace_lock_holder(&layout, "ws-tree").unwrap(),
            Some("sess-tree".to_string()),
            "the lock stays until the tree is settled"
        );
        assert_eq!(
            vam_storage::read_workspace_lock_holder(&layout, "ws-bare").unwrap(),
            None,
            "a dead session with no tree frees its workspace as before"
        );
        // The tree is untouched.
        assert!(root
            .path()
            .join("sessions/sess-tree/materialized/workspace/work.txt")
            .exists());
        assert_eq!(
            store.load_session("sess-tree").unwrap().observed_state,
            ObservedState::Failed
        );
    }

    #[test]
    fn a_lock_held_by_someone_else_is_not_a_dead_tree() {
        let root = tempfile::tempdir().unwrap();
        let store = SqliteWorkflowStore::in_memory().unwrap();
        let cids = CidAllocator::default();
        dead_session(&store, root.path(), "sess-old", "ws-x", 4_000_003);
        // A newer session holds the lock; the old tree is not its to settle.
        std::fs::write(root.path().join("workspaces/ws-x/write.lock"), "sess-new").unwrap();
        std::fs::create_dir_all(root.path().join("sessions/sess-old/materialized")).unwrap();
        let report =
            run_startup_reconciliation(&store, &cids, Some(vec![]), Some(root.path())).unwrap();
        assert!(report.dead_trees.is_empty());
    }

    #[test]
    fn test_parse_own_start_time() {
        #[cfg(target_os = "linux")]
        {
            let pid = std::process::id();
            let start_time =
                get_process_start_time(pid).expect("Should successfully parse own start time");
            assert!(start_time > 0);
        }
        #[cfg(not(target_os = "linux"))]
        {
            let pid = std::process::id();
            let _ = get_process_start_time(pid);
        }
    }
}
