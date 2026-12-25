// Env-var serialisation lock is deliberately held for the whole test (process-global env); not a deadlock risk.
#![allow(clippy::await_holding_lock)]
use axum::body::Body;
use axum::http::Request;
use std::sync::atomic::AtomicBool;
use std::sync::Arc;
use tokio::net::UnixStream;
use tower::ServiceExt;
use vam_core::{CidAllocator, MockVmm};
use vam_network::{NetResourcePool, NetworkMode};
use vam_orchestrator::api::auth::ControlPlanePdp;
use vam_orchestrator::api::{self, AppState};
use vam_orchestrator::error::AttemptKey;
use vam_orchestrator::keys::{mint_api_key_secret, BOOTSTRAP_SCOPES};
use vam_orchestrator::manager::{
    drive9_runtime, run_manager_loop, sweep_active_duration, sweep_expired_approvals,
    sweep_keep_warm, SessionManager,
};
use vam_orchestrator::reconcile::run_startup_reconciliation;
use vam_orchestrator::secrets::SecretsVault;
use vam_orchestrator::session::{DesiredState, ObservedState};
use vam_orchestrator::workflow::SqliteWorkflowStore;
use vam_orchestrator::{VmmFactory, LOCAL_USER_ID};

/// Env vars such as `VAM_DRIVE9_ROOT`, `VAM_SNAPSHOT_RESTORE` and the kernel and
/// rootfs paths are process-wide, and several tests here set them. Every test in
/// this file holds this lock so one test's settings never leak into another's
/// session, which would cause handshake timeouts.
static HERMETIC_ENV_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// How many `ExecuteTask` calls `serve_resume_guest` has answered (reset by the test that counts).
static RESUME_TASKS_RUN: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

/// What `serve_resume_guest` does with a `ResumeFromSnapshot` (the reseed of a restored guest).
/// 0 answers accepted, 1 holds the connection open without answering (a guest that never comes up).
static RESEED_MODE: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(0);

/// How many reseeds `serve_resume_guest` answered or held (reset by the test that counts).
static RESEEDS_SEEN: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

/// Points drive9 and snapshot state at a fresh tempdir for one test. The
/// production default is root-owned `/var/lib/vam`, which a non-root CI runner
/// cannot create, so these tests must never fall through to it.
fn isolate_state() -> tempfile::TempDir {
    let dir = tempfile::tempdir().expect("state tempdir");
    // Sessions spawned in-process skip vamd's startup, which is what installs the node
    // keys. Production stays fail-closed; the tests install throwaway in-memory keys
    // (a process-wide one-shot, so later calls are no-ops).
    let _ = vam_orchestrator::signing::install(vam_orchestrator::signing::NodeKeys::ephemeral());
    let drive9 = dir.path().join("drive9");
    let snapshots = dir.path().join("snapshots");
    // Create the roots up front, as `drive9_root()` does for the default path.
    std::fs::create_dir_all(&drive9).expect("drive9 root");
    std::fs::create_dir_all(&snapshots).expect("snapshot root");
    std::env::set_var("VAM_DRIVE9_ROOT", &drive9);
    std::env::set_var("VAM_SNAPSHOT_ROOT", &snapshots);
    dir
}

#[test]
fn test_sqlite_session_crud() {
    let _env = HERMETIC_ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let _state = isolate_state();
    let store = SqliteWorkflowStore::in_memory().unwrap();
    let session_id = "session-123";
    let vm_id = "vm-123";

    // Create session
    assert!(store
        .create_session(session_id, None, vm_id, "workspace-1", "profile-1")
        .is_ok());

    // Check initial state
    let record = store.load_session(session_id).unwrap();
    assert_eq!(record.session_id, session_id);
    assert_eq!(record.vm_id, vm_id);
    assert_eq!(record.desired_state, DesiredState::Created);
    assert_eq!(record.observed_state, ObservedState::Creating);
    assert_eq!(record.vmm_pid, None);
    assert_eq!(record.vmm_start_time, None);
    assert_eq!(record.guest_cid, None);

    // Update observed state
    store
        .update_observed_state(session_id, ObservedState::Booting)
        .unwrap();
    let record = store.load_session(session_id).unwrap();
    assert_eq!(record.observed_state, ObservedState::Booting);

    // Update desired state
    store
        .update_desired_state(session_id, DesiredState::Running)
        .unwrap();
    let record = store.load_session(session_id).unwrap();
    assert_eq!(record.desired_state, DesiredState::Running);

    // Record VMM
    store.record_vmm(session_id, 456, 1234567, 33).unwrap();
    let record = store.load_session(session_id).unwrap();
    assert_eq!(record.vmm_pid, Some(456));
    assert_eq!(record.vmm_start_time, Some(1234567));
    assert_eq!(record.guest_cid, Some(33));

    // Check loading all sessions
    let all = store.load_all_sessions().unwrap();
    assert_eq!(all.len(), 1);
    assert_eq!(all[0].session_id, session_id);
}

#[test]
fn test_reconciliation_logic() {
    let _env = HERMETIC_ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let _state = isolate_state();
    let store = SqliteWorkflowStore::in_memory().unwrap();
    let cid_allocator = CidAllocator::default();

    // Session 1: Running VMM with correct start-time -> should be adopted
    assert!(store
        .create_session("sess-1", None, "vm-1", "ws-1", "prof-1")
        .is_ok());
    store
        .update_observed_state("sess-1", ObservedState::Booting)
        .unwrap();
    store.record_vmm("sess-1", 101, 11111, 3).unwrap();
    store
        .update_observed_state("sess-1", ObservedState::Running)
        .unwrap();

    // Session 2: Running VMM but process is dead -> should be repaired to Failed
    assert!(store
        .create_session("sess-2", None, "vm-2", "ws-1", "prof-1")
        .is_ok());
    store
        .update_observed_state("sess-2", ObservedState::Booting)
        .unwrap();
    store.record_vmm("sess-2", 102, 22222, 4).unwrap();
    store
        .update_observed_state("sess-2", ObservedState::Running)
        .unwrap();

    // Session 3: Creating but no PID -> should be repaired to Failed (as dead)
    assert!(store
        .create_session("sess-3", None, "vm-3", "ws-1", "prof-1")
        .is_ok());
    store
        .update_observed_state("sess-3", ObservedState::Creating)
        .unwrap();

    // Mock running process PIDs and start times
    // 101 is active and correct
    // 105 is an untracked orphan firecracker process
    let mock_pids = vec![(101_u32, 11111_u64), (105_u32, 55555_u64)];

    let report = run_startup_reconciliation(&store, &cid_allocator, Some(mock_pids), None).unwrap();

    assert_eq!(report.adopted_sessions, 1);
    assert_eq!(report.reaped_orphans, 1); // 105 reaped
    assert_eq!(report.repaired_transitions, 2); // sess-2 and sess-3 repaired

    // Verifying states in DB
    let s1 = store.load_session("sess-1").unwrap();
    let s2 = store.load_session("sess-2").unwrap();
    let s3 = store.load_session("sess-3").unwrap();

    assert_eq!(s1.observed_state, ObservedState::Running);
    assert_eq!(s2.observed_state, ObservedState::Failed);
    assert_eq!(s3.observed_state, ObservedState::Failed);
}

#[test]
fn test_reconciliation_releases_locks_for_dead_sessions() {
    let _env = HERMETIC_ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let _state = isolate_state();
    let store = SqliteWorkflowStore::in_memory().unwrap();
    let cid_allocator = CidAllocator::default();

    assert!(store
        .create_session("sess-1", None, "vm-1", "ws-live", "prof-1")
        .is_ok());
    store
        .update_observed_state("sess-1", ObservedState::Booting)
        .unwrap();
    store.record_vmm("sess-1", 101, 11111, 3).unwrap();
    store
        .update_observed_state("sess-1", ObservedState::Running)
        .unwrap();

    assert!(store
        .create_session("sess-2", None, "vm-2", "ws-dead", "prof-1")
        .is_ok());
    store
        .update_observed_state("sess-2", ObservedState::Booting)
        .unwrap();
    store.record_vmm("sess-2", 102, 22222, 4).unwrap();
    store
        .update_observed_state("sess-2", ObservedState::Running)
        .unwrap();

    let drive9 = std::env::temp_dir().join(format!("vam-reconcile-lock-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&drive9);
    std::fs::create_dir_all(drive9.join("workspaces/ws-live")).unwrap();
    std::fs::create_dir_all(drive9.join("workspaces/ws-dead")).unwrap();
    std::fs::write(drive9.join("workspaces/ws-live/write.lock"), "sess-1").unwrap();
    std::fs::write(drive9.join("workspaces/ws-dead/write.lock"), "sess-2").unwrap();

    let mock_pids = vec![(101_u32, 11111_u64)];
    let report = run_startup_reconciliation(
        &store,
        &cid_allocator,
        Some(mock_pids),
        Some(drive9.as_path()),
    )
    .unwrap();
    assert_eq!(report.adopted_sessions, 1);
    assert_eq!(report.repaired_transitions, 1);

    assert_eq!(
        std::fs::read_to_string(drive9.join("workspaces/ws-live/write.lock")).unwrap(),
        "sess-1"
    );
    assert!(!drive9.join("workspaces/ws-dead/write.lock").exists());

    let _ = std::fs::remove_dir_all(&drive9);
}

/// PB-1.9: a parked run is rows in the store and has no VM.
/// Reopening the database is a `vamd` restart. Reconciliation must adopt a
/// live VM, repair a dead one, and leave the parked run's checkpoint,
/// metering, reservation, and pending decision intact. A leftover pid that
/// matches the parked session is not adopted, and repairing another session
/// on the same workspace does not clear the reservation.
#[test]
fn parked_run_survives_vamd_restart_and_reconcile() {
    let _env = HERMETIC_ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let _state = isolate_state();
    use vam_spec::v1::{
        ArtifactRef, Digest, ExecutionLease, ResourceId, TaskOutcome, TaskOutcomeState,
    };

    let dir = tempfile::tempdir().expect("tempdir");
    let db_path = dir.path().join("workflow.db");
    let drive9 = dir.path().join("drive9");
    let run_id = "urn:vam:run:local.vam.dev/acme/run-parked-restart";
    let approval_id = "urn:vam:hitl:local.vam.dev/acme/approval-parked-restart";
    let parked_workspace = "ws-parked-restart";
    let checkpoint_bytes = format!(
        r#"{{"schema_version":1,"run_id":"{run_id}","lifecycle_generation":1,"marker":"parked-restart"}}"#
    )
    .into_bytes();
    let checkpoint_digest = format!(
        "{:x}",
        <sha2::Sha256 as sha2::Digest>::digest(&checkpoint_bytes)
    );

    let reservation_created_at;
    {
        let store = SqliteWorkflowStore::open(&db_path).expect("open");

        store
            .create_session("sess-live", None, "vm-live", "ws-live", "prof-1")
            .unwrap();
        store
            .update_observed_state("sess-live", ObservedState::Booting)
            .unwrap();
        store.record_vmm("sess-live", 201, 11111, 3).unwrap();
        store
            .update_observed_state("sess-live", ObservedState::Running)
            .unwrap();

        store
            .create_session("sess-dead", None, "vm-dead", "ws-dead", "prof-1")
            .unwrap();
        store
            .update_observed_state("sess-dead", ObservedState::Booting)
            .unwrap();
        store.record_vmm("sess-dead", 202, 22222, 4).unwrap();
        store
            .update_observed_state("sess-dead", ObservedState::Running)
            .unwrap();

        store
            .create_session("sess-parked", None, "vm-parked", parked_workspace, "prof-1")
            .unwrap();
        store
            .update_observed_state("sess-parked", ObservedState::Booting)
            .unwrap();
        store.record_vmm("sess-parked", 12345, 33333, 5).unwrap();
        store
            .update_observed_state("sess-parked", ObservedState::Running)
            .unwrap();
        store
            .update_observed_state("sess-parked", ObservedState::Terminated)
            .unwrap();

        // A second, non-terminal session on the reserved workspace. Repairing
        // it must not clear the parked run's reservation.
        store
            .create_session("sess-stray", None, "vm-stray", parked_workspace, "prof-1")
            .unwrap();

        store
            .persist_run_spec(
                run_id,
                r#"{"inputs":{"prompt":"finish after approval"},"maxDuration":"30s"}"#,
                Some("sess-parked"),
                "urn:vam:agent:test",
                None,
                "User::\"local\"",
            )
            .unwrap();
        store
            .put_run_checkpoint(run_id, 1, &checkpoint_digest, &checkpoint_bytes)
            .unwrap();

        let budget = vam_inference::SessionBudget::new(None);
        budget
            .record_usage(6, 4, 1_000_000, 1_000_000)
            .expect("usage");
        store.apply_run_metering(run_id, &budget).unwrap();
        store.apply_run_metering(run_id, &budget).unwrap();

        let lease = ExecutionLease {
            run_id: Some(ResourceId {
                urn: run_id.to_string(),
            }),
            step_id: "step-1".to_string(),
            attempt_id: Some(ResourceId {
                urn: "urn:vam:attempt:local.vam.dev/acme/attempt-parked-restart".to_string(),
            }),
            lease_id: Some(ResourceId {
                urn: "urn:vam:lease:local.vam.dev/acme/lease-parked-restart".to_string(),
            }),
            lifecycle_generation: 1,
            fencing_token: vec![1],
            expires_at: Some(prost_types::Timestamp {
                seconds: 4_102_444_800,
                nanos: 0,
            }),
            idempotency_key: "idempotency-parked-restart".to_string(),
        };
        let key = AttemptKey {
            run_id: run_id.to_string(),
            step_id: "step-1".to_string(),
            attempt_id: lease.attempt_id.as_ref().unwrap().urn.clone(),
        };
        let approval = ResourceId {
            urn: approval_id.to_string(),
        };
        let artifact = ArtifactRef {
            artifact_id: Some(ResourceId {
                urn: "urn:vam:artifact:local.vam.dev/acme/checkpoint-parked-restart".to_string(),
            }),
            digest: Some(Digest {
                algorithm: 1,
                hex_hash: checkpoint_digest.clone(),
            }),
            media_type: "application/json".to_string(),
            size_bytes: checkpoint_bytes.len() as i64,
            uri: "memory://checkpoint".to_string(),
        };
        store.issue_lease(&lease).unwrap();
        store
            .register_hitl_suspend(
                &key,
                "sess-parked",
                &approval,
                "jira_transition_issue",
                r#"{"issue_key":"CGA-1"}"#,
                "digest-parked-restart",
                Some(4_102_444_800),
            )
            .unwrap();
        store
            .record_outcome(&TaskOutcome {
                lease: Some(lease),
                state: TaskOutcomeState::Suspended as i32,
                continuation: Some(artifact.clone()),
                ..Default::default()
            })
            .unwrap();
        store
            .create_approval(&key, &approval, &artifact, 1)
            .unwrap();
        store.update_run_state(run_id, "PAUSED").unwrap();
        store
            .reserve_workspace(parked_workspace, run_id, 4_102_444_800)
            .unwrap();
        store.clear_keep_warm(run_id).unwrap();
        reservation_created_at = store
            .workspace_reservation(parked_workspace)
            .unwrap()
            .expect("reservation before restart")
            .created_at;

        std::fs::create_dir_all(drive9.join("workspaces/ws-live")).unwrap();
        std::fs::create_dir_all(drive9.join("workspaces/ws-dead")).unwrap();
        std::fs::create_dir_all(drive9.join("workspaces").join(parked_workspace)).unwrap();
        std::fs::write(drive9.join("workspaces/ws-live/write.lock"), "sess-live").unwrap();
        std::fs::write(drive9.join("workspaces/ws-dead/write.lock"), "sess-dead").unwrap();
        std::fs::write(
            drive9
                .join("workspaces")
                .join(parked_workspace)
                .join("write.lock"),
            "sess-parked",
        )
        .unwrap();
    }

    let store = SqliteWorkflowStore::open(&db_path).expect("reopen after restart");
    let cid_allocator = CidAllocator::default();
    // 201 is the live VM. 12345 is the parked session's old pid with a matching
    // start time: it must be reaped as an orphan, not adopted.
    let report = run_startup_reconciliation(
        &store,
        &cid_allocator,
        Some(vec![(201, 11111), (12345, 33333)]),
        Some(drive9.as_path()),
    )
    .unwrap();

    assert_eq!(report.adopted_sessions, 1);
    assert_eq!(report.reaped_orphans, 1);
    assert_eq!(report.repaired_transitions, 2);
    assert_eq!(report.freed_cids, vec![4]);
    assert!(cid_allocator.is_allocated(3));
    assert!(!cid_allocator.is_allocated(4));
    assert!(!cid_allocator.is_allocated(5));

    assert_eq!(
        store.load_session("sess-live").unwrap().observed_state,
        ObservedState::Running
    );
    assert_eq!(
        store.load_session("sess-dead").unwrap().observed_state,
        ObservedState::Failed
    );
    assert_eq!(
        store.load_session("sess-parked").unwrap().observed_state,
        ObservedState::Terminated,
        "a parked session is not adopted or repaired"
    );
    assert_eq!(
        store.load_session("sess-stray").unwrap().observed_state,
        ObservedState::Failed
    );

    assert_eq!(
        std::fs::read_to_string(drive9.join("workspaces/ws-live/write.lock")).unwrap(),
        "sess-live"
    );
    assert!(!drive9.join("workspaces/ws-dead/write.lock").exists());
    assert!(
        !drive9
            .join("workspaces")
            .join(parked_workspace)
            .join("write.lock")
            .exists(),
        "a stale write.lock is not the parked reservation"
    );

    assert_eq!(store.get_run_state(run_id).unwrap(), "PAUSED");
    let reservation = store
        .workspace_reservation(parked_workspace)
        .unwrap()
        .expect("reservation survives restart and reconcile");
    assert_eq!(reservation.run_id, run_id);
    assert_eq!(reservation.expires_at, 4_102_444_800);
    assert_eq!(reservation.created_at, reservation_created_at);
    assert!(store.keep_warm_deadline(run_id).unwrap().is_none());

    let checkpoint = store
        .latest_run_checkpoint(run_id)
        .unwrap()
        .expect("checkpoint");
    assert_eq!(checkpoint.lifecycle_generation, 1);
    assert_eq!(checkpoint.digest, checkpoint_digest);
    assert_eq!(checkpoint.bytes, checkpoint_bytes);

    let metering = store.get_run_metering(run_id).unwrap().expect("metering");
    assert_eq!(metering.iteration, 2);
    assert_eq!(metering.spend_micro, 10);
    assert_eq!(metering.token_count, 10);
    assert_eq!(metering.prompt_tokens, 6);
    assert_eq!(metering.completion_tokens, 4);

    let pending = store
        .list_published_approvals()
        .unwrap()
        .into_iter()
        .find(|approval| approval.request_id == approval_id)
        .expect("pending decision");
    assert!(pending.decision.is_none());
    assert!(pending.published);
    assert_eq!(pending.tool_name, "jira_transition_issue");
    assert_eq!(pending.requested_args_json, r#"{"issue_key":"CGA-1"}"#);
    assert_eq!(pending.run_id, run_id);
    let stored = store.get_approval(approval_id).unwrap();
    assert!(stored.decision.is_none());
    assert_eq!(stored.decision_revision, pending.decision_revision);
}

#[tokio::test]
async fn test_session_manager_lifecycle_with_handshake() {
    let _env = HERMETIC_ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let _state = isolate_state();
    let store = Arc::new(SqliteWorkflowStore::in_memory().unwrap());
    let cid_allocator = Arc::new(CidAllocator::default());
    let session_id = "session-test";
    let vm_id = "vm-test";

    let vmm_factory: VmmFactory = Arc::new(|_vm_id, _guest_cid| Box::new(MockVmm::new()));

    let (manager, cmd_rx) =
        SessionManager::new(store.clone(), cid_allocator.clone(), vmm_factory.clone());

    let (workspace_manager, catalog_cache) =
        drive9_runtime().expect("drive9 runtime should initialize");

    let net_pool = Arc::new(NetResourcePool::for_tests());

    // Spawn the command manager loop
    let manager_handle = tokio::spawn(run_manager_loop(
        store.clone(),
        SecretsVault::for_tests(store.clone()),
        cid_allocator.clone(),
        vmm_factory.clone(),
        workspace_manager,
        catalog_cache,
        net_pool,
        cmd_rx,
        vam_telemetry::TelemetryCapture::default(),
    ));

    // Setup vsock uds socket path (mimics the one in manager.rs)
    let vsock_uds_path = format!("/tmp/vam-vsock-{}.socket", vm_id);
    let vsock_uds_path_with_port = format!("{}_52", vsock_uds_path);
    let _ = std::fs::remove_file(&vsock_uds_path_with_port);

    // Spawn guest handshake task in background
    let vsock_uds_path_clone = vsock_uds_path_with_port.clone();
    let vm_id_clone = vm_id.to_string();
    tokio::spawn(async move {
        // Wait for the socket file to be created by manager.rs binding
        let mut stream = None;
        for _ in 0..100 {
            if let Ok(s) = UnixStream::connect(&vsock_uds_path_clone).await {
                stream = Some(s);
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }

        let stream = stream.expect("Mock guest failed to connect to vsock UDS socket");

        // Complete the handshake
        vam_vsock::run_guest_registration(stream, &vm_id_clone, 3)
            .await
            .unwrap();
    });

    // Request creation of session!
    manager
        .create_session(
            session_id.to_string(),
            None,
            vm_id.to_string(),
            "workspace-1".to_string(),
            "profile-1".to_string(),
            None,
        )
        .await
        .unwrap();

    // Verify that session is now RUNNING!
    let record = store.load_session(session_id).unwrap();
    assert_eq!(record.observed_state, ObservedState::Running);
    assert_eq!(record.vmm_pid, Some(12345)); // MockVmm default pid
    assert_eq!(
        record.tap_device, None,
        "default brokered sessions must not record a TAP device"
    );

    // Request termination of session!
    manager
        .terminate_session(session_id.to_string())
        .await
        .unwrap();

    // Verify that session is now TERMINATED!
    let record = store.load_session(session_id).unwrap();
    assert_eq!(record.observed_state, ObservedState::Terminated);

    // Cleanup socket
    let _ = std::fs::remove_file(&vsock_uds_path_with_port);

    // Drop and stop manager
    drop(manager);
    manager_handle.await.unwrap();
}

/// AR-2.6: a stop request takes the VM down and leaves the tree and the
/// workspace lock to the run's finalizer; the finalizer's full terminate then
/// settles the workspace once, and a repeat is a no-op.
#[tokio::test]
async fn a_stop_takes_the_vm_down_and_the_full_terminate_settles_the_workspace_once() {
    let _env = HERMETIC_ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let _state = isolate_state();
    let store = Arc::new(SqliteWorkflowStore::in_memory().unwrap());
    let cid_allocator = Arc::new(CidAllocator::default());
    let session_id = "session-stop";
    let vm_id = "vm-stop";
    let workspace_id = "workspace-stop";

    let vmm_factory: VmmFactory = Arc::new(|_vm_id, _guest_cid| Box::new(MockVmm::new()));
    let (manager, cmd_rx) =
        SessionManager::new(store.clone(), cid_allocator.clone(), vmm_factory.clone());
    let (workspace_manager, catalog_cache) =
        drive9_runtime().expect("drive9 runtime should initialize");
    let net_pool = Arc::new(NetResourcePool::for_tests());
    let manager_handle = tokio::spawn(run_manager_loop(
        store.clone(),
        SecretsVault::for_tests(store.clone()),
        cid_allocator.clone(),
        vmm_factory.clone(),
        workspace_manager,
        catalog_cache,
        net_pool,
        cmd_rx,
        vam_telemetry::TelemetryCapture::default(),
    ));

    let vsock_uds_path_with_port = format!("/tmp/vam-vsock-{}.socket_52", vm_id);
    let _ = std::fs::remove_file(&vsock_uds_path_with_port);
    let socket = vsock_uds_path_with_port.clone();
    tokio::spawn(async move {
        let mut stream = None;
        for _ in 0..100 {
            if let Ok(s) = UnixStream::connect(&socket).await {
                stream = Some(s);
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
        let stream = stream.expect("mock guest connects");
        vam_vsock::run_guest_registration(stream, "vm-stop", 3)
            .await
            .unwrap();
    });
    manager
        .create_session(
            session_id.to_string(),
            None,
            vm_id.to_string(),
            workspace_id.to_string(),
            "profile-1".to_string(),
            None,
        )
        .await
        .unwrap();

    let layout = vam_orchestrator::manager::drive9_layout();
    assert_eq!(
        vam_storage::read_workspace_lock_holder(&layout, workspace_id).unwrap(),
        Some(session_id.to_string())
    );

    // The run is dispatched and a stop is requested.
    store.session_ends.track(session_id);
    assert!(store.session_ends.begin_stop(session_id));
    manager
        .stop_session_vm(session_id.to_string())
        .await
        .unwrap();

    // The VM is down; the tree and the lock wait for the finalizer.
    let record = store.load_session(session_id).unwrap();
    assert_eq!(record.observed_state, ObservedState::Terminated);
    assert_eq!(
        vam_storage::read_workspace_lock_holder(&layout, workspace_id).unwrap(),
        Some(session_id.to_string()),
        "the lock is held until the workspace is settled"
    );
    assert!(layout.session_dir(session_id).exists());
    assert!(store.session_ends.settle_pending(session_id));
    assert!(
        !store
            .session_ends
            .wait_settled(session_id, std::time::Duration::from_millis(50))
            .await,
        "nothing settled yet"
    );

    // The finalizer's terminate settles it.
    manager
        .terminate_session(session_id.to_string())
        .await
        .unwrap();
    assert!(!store.session_ends.settle_pending(session_id));
    assert!(
        store
            .session_ends
            .wait_settled(session_id, std::time::Duration::from_secs(1))
            .await
    );
    assert_eq!(
        vam_storage::read_workspace_lock_holder(&layout, workspace_id).unwrap(),
        None
    );
    let head = vam_storage::ManifestManager::new(
        layout.clone(),
        vam_storage::ChunkStore::new(layout.clone()),
    )
    .read_head(workspace_id)
    .unwrap();
    assert!(head.is_some(), "the workspace was committed");

    // A repeat is a no-op, and a stop of a finished session changes nothing.
    manager
        .terminate_session(session_id.to_string())
        .await
        .unwrap();
    manager
        .stop_session_vm(session_id.to_string())
        .await
        .unwrap();
    assert_eq!(
        store.load_session(session_id).unwrap().observed_state,
        ObservedState::Terminated
    );
    assert!(store.kept_for_session(session_id).unwrap().is_none());

    let _ = std::fs::remove_file(&vsock_uds_path_with_port);
    drop(manager);
    manager_handle.await.unwrap();
}

/// PB-1.1: an expired HITL approval terminates the session it parked
/// and releases that session's workspace write lock. A second sweep is a no-op.
#[tokio::test]
async fn test_expired_approval_terminates_session_and_releases_lock() {
    let _env = HERMETIC_ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let _state = isolate_state();
    use vam_spec::v1::{
        ArtifactRef, Digest, ExecutionLease, ResourceId, TaskOutcome, TaskOutcomeState,
    };

    let store = Arc::new(SqliteWorkflowStore::in_memory().unwrap());
    let cid_allocator = Arc::new(CidAllocator::default());
    let vmm_factory: VmmFactory = Arc::new(|_vm_id, _guest_cid| Box::new(MockVmm::new()));

    let session_id = "sess-expiry";
    let vm_id = "vm-expiry";
    let workspace_id = "ws-expiry";

    // Live session (mock pid 12345) holding its workspace write lock.
    store
        .create_session(session_id, None, vm_id, workspace_id, "prof-1")
        .unwrap();
    store
        .update_observed_state(session_id, ObservedState::Booting)
        .unwrap();
    store.record_vmm(session_id, 12345, 11111, 3).unwrap();
    store
        .update_observed_state(session_id, ObservedState::Running)
        .unwrap();

    let drive9 = std::env::temp_dir().join(format!("vam-expiry-sweep-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&drive9);
    std::fs::create_dir_all(drive9.join("workspaces").join(workspace_id)).unwrap();
    std::fs::write(
        drive9
            .join("workspaces")
            .join(workspace_id)
            .join("write.lock"),
        session_id,
    )
    .unwrap();
    let layout = vam_storage::Drive9Layout::new(drive9.clone());
    assert_eq!(
        vam_storage::read_workspace_lock_holder(&layout, workspace_id).unwrap(),
        Some(session_id.to_string())
    );

    // Approval parked on that session, with an expiry already in the past.
    let run = ResourceId {
        urn: "urn:vam:run:local.vam.dev/acme/run-expiry".to_string(),
    };
    let attempt = ResourceId {
        urn: "urn:vam:attempt:local.vam.dev/acme/attempt-expiry".to_string(),
    };
    let lease = ExecutionLease {
        run_id: Some(run.clone()),
        step_id: "step-1".to_string(),
        attempt_id: Some(attempt.clone()),
        lease_id: Some(ResourceId {
            urn: "urn:vam:lease:local.vam.dev/acme/lease-expiry".to_string(),
        }),
        lifecycle_generation: 1,
        fencing_token: vec![1],
        expires_at: Some(prost_types::Timestamp {
            seconds: 4_102_444_800,
            nanos: 0,
        }),
        idempotency_key: "idempotency-expiry".to_string(),
    };
    let key = AttemptKey {
        run_id: run.urn.clone(),
        step_id: "step-1".to_string(),
        attempt_id: attempt.urn.clone(),
    };
    let approval = ResourceId {
        urn: "urn:vam:hitl:local.vam.dev/acme/approval-expiry".to_string(),
    };
    let checkpoint = ArtifactRef {
        artifact_id: Some(ResourceId {
            urn: "urn:vam:artifact:local.vam.dev/acme/checkpoint-expiry".to_string(),
        }),
        digest: Some(Digest {
            algorithm: 1,
            hex_hash: "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
                .to_string(),
        }),
        media_type: "application/octet-stream".to_string(),
        size_bytes: 0,
        uri: "memory://checkpoint".to_string(),
    };
    store.create_run(&run).unwrap();
    store.issue_lease(&lease).unwrap();
    store
        .register_hitl_suspend(
            &key,
            session_id,
            &approval,
            "jira_create_issue",
            r#"{"title":"issue"}"#,
            "abc123",
            Some(1), // expires_at: 1970, long past
        )
        .unwrap();
    store
        .record_outcome(&TaskOutcome {
            lease: Some(lease.clone()),
            state: TaskOutcomeState::Suspended as i32,
            output: None,
            output_artifacts: Vec::new(),
            continuation: Some(checkpoint.clone()),
            evidence: None,
            observed_usage: None,
            error: None,
        })
        .unwrap();
    store
        .create_approval(&key, &approval, &checkpoint, 1)
        .unwrap();
    // Still inside the keep-warm window, and a reservation is already held.
    // Expiry must drop both while the VM is warm.
    store
        .schedule_keep_warm(&run.urn, unix_now() + 600)
        .unwrap();
    store
        .reserve_workspace(workspace_id, &run.urn, unix_now() + 3_600)
        .unwrap();

    // Real session manager loop, as in the lifecycle test above.
    let (manager, cmd_rx) =
        SessionManager::new(store.clone(), cid_allocator.clone(), vmm_factory.clone());
    let (workspace_manager, catalog_cache) =
        drive9_runtime().expect("drive9 runtime should initialize");
    let net_pool = Arc::new(NetResourcePool::for_tests());
    let manager_handle = tokio::spawn(run_manager_loop(
        store.clone(),
        SecretsVault::for_tests(store.clone()),
        cid_allocator.clone(),
        vmm_factory.clone(),
        workspace_manager,
        catalog_cache,
        net_pool,
        cmd_rx,
        vam_telemetry::TelemetryCapture::default(),
    ));

    // First sweep: expires the approval, terminates the session, frees the lock.
    let swept = sweep_expired_approvals(&store, &manager, &layout)
        .await
        .unwrap();
    assert_eq!(swept, 1);

    let record = store.load_session(session_id).unwrap();
    assert_eq!(record.observed_state, ObservedState::Terminated);
    assert_eq!(
        vam_storage::read_workspace_lock_holder(&layout, workspace_id).unwrap(),
        None,
        "expiry must release the workspace write lock"
    );
    assert_eq!(
        store
            .get_approval(&approval.urn)
            .unwrap()
            .decision
            .as_deref(),
        Some("EXPIRED")
    );
    assert!(
        store.workspace_reservation(workspace_id).unwrap().is_none(),
        "expiry must release the workspace reservation"
    );
    assert_eq!(
        store.keep_warm_deadline(&run.urn).unwrap(),
        None,
        "expiry must clear the keep-warm deadline"
    );

    // Second sweep: nothing left to expire, session stays terminated.
    let swept_again = sweep_expired_approvals(&store, &manager, &layout)
        .await
        .unwrap();
    assert_eq!(swept_again, 0);
    assert_eq!(
        store.load_session(session_id).unwrap().observed_state,
        ObservedState::Terminated
    );

    let _ = std::fs::remove_dir_all(&drive9);
    drop(manager);
    manager_handle.await.unwrap();
}

/// A run that has used its active `max_duration` loses the warm VM
/// and the workspace reservation. A second pass is a no-op.
#[tokio::test]
async fn test_active_duration_terminates_warm_vm_and_releases_reservation() {
    let _env = HERMETIC_ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let _state = isolate_state();
    let store = Arc::new(SqliteWorkflowStore::in_memory().unwrap());
    let cid_allocator = Arc::new(CidAllocator::default());
    let vmm_factory: VmmFactory = Arc::new(|_vm_id, _guest_cid| Box::new(MockVmm::new()));

    let session_id = "sess-duration";
    let vm_id = "vm-duration";
    let workspace_id = "ws-duration";
    let run_id = "urn:vam:run:local.vam.dev/acme/run-duration";

    store
        .create_session(session_id, None, vm_id, workspace_id, "prof-1")
        .unwrap();
    store
        .update_observed_state(session_id, ObservedState::Booting)
        .unwrap();
    store.record_vmm(session_id, 12345, 11111, 3).unwrap();
    store
        .update_observed_state(session_id, ObservedState::Running)
        .unwrap();

    let drive9 = std::env::temp_dir().join(format!(
        "vam-duration-sweep-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0)
    ));
    let _ = std::fs::remove_dir_all(&drive9);
    std::fs::create_dir_all(drive9.join("workspaces").join(workspace_id)).unwrap();
    std::fs::write(
        drive9
            .join("workspaces")
            .join(workspace_id)
            .join("write.lock"),
        session_id,
    )
    .unwrap();
    let layout = vam_storage::Drive9Layout::new(drive9.clone());

    store
        .persist_run_spec(
            run_id,
            r#"{"maxDuration":"30s"}"#,
            Some(session_id),
            "urn:vam:agent:test",
            None,
            "User::\"tester\"",
        )
        .unwrap();
    let now = unix_now();
    store.begin_active_segment(run_id, now - 100).unwrap();
    store
        .reserve_workspace(workspace_id, run_id, now + 3_600)
        .unwrap();
    store.schedule_keep_warm(run_id, now + 600).unwrap();

    let (manager, cmd_rx) =
        SessionManager::new(store.clone(), cid_allocator.clone(), vmm_factory.clone());
    let (workspace_manager, catalog_cache) =
        drive9_runtime().expect("drive9 runtime should initialize");
    let net_pool = Arc::new(NetResourcePool::for_tests());
    let manager_handle = tokio::spawn(run_manager_loop(
        store.clone(),
        SecretsVault::for_tests(store.clone()),
        cid_allocator,
        vmm_factory,
        workspace_manager,
        catalog_cache,
        net_pool,
        cmd_rx,
        vam_telemetry::TelemetryCapture::default(),
    ));

    let swept = sweep_active_duration(&store, &manager, &layout)
        .await
        .unwrap();
    assert_eq!(swept, 1);
    assert_eq!(
        store.load_session(session_id).unwrap().observed_state,
        ObservedState::Terminated
    );
    assert_eq!(
        vam_storage::read_workspace_lock_holder(&layout, workspace_id).unwrap(),
        None
    );
    assert!(store.workspace_reservation(workspace_id).unwrap().is_none());
    assert_eq!(store.keep_warm_deadline(run_id).unwrap(), None);
    assert_eq!(store.get_run_state(run_id).unwrap(), "FAILED");

    let swept_again = sweep_active_duration(&store, &manager, &layout)
        .await
        .unwrap();
    assert_eq!(swept_again, 0);

    let _ = std::fs::remove_dir_all(&drive9);
    drop(manager);
    manager_handle.await.unwrap();
}

/// After keep-warm with no decision, the host flushes the guest (via terminate),
/// ends the session, and holds the workspace for the parked run.
#[tokio::test]
async fn test_keep_warm_parks_run_and_reserves_workspace() {
    let _env = HERMETIC_ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let _state = isolate_state();
    use vam_spec::v1::{
        ArtifactRef, Digest, ExecutionLease, ResourceId, TaskOutcome, TaskOutcomeState,
    };

    let store = Arc::new(SqliteWorkflowStore::in_memory().unwrap());
    let cid_allocator = Arc::new(CidAllocator::default());
    let vmm_factory: VmmFactory = Arc::new(|_vm_id, _guest_cid| Box::new(MockVmm::new()));

    let session_id = "sess-park";
    let vm_id = "vm-park";
    let workspace_id = "ws-park";
    let run_urn = "urn:vam:run:local.vam.dev/acme/run-park";

    store
        .create_session(session_id, None, vm_id, workspace_id, "prof-1")
        .unwrap();
    store
        .update_observed_state(session_id, ObservedState::Booting)
        .unwrap();
    store.record_vmm(session_id, 12345, 22222, 4).unwrap();
    store
        .update_observed_state(session_id, ObservedState::Running)
        .unwrap();

    let drive9 = std::env::temp_dir().join(format!("vam-park-sweep-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&drive9);
    std::fs::create_dir_all(drive9.join("workspaces").join(workspace_id)).unwrap();
    std::fs::write(
        drive9
            .join("workspaces")
            .join(workspace_id)
            .join("write.lock"),
        session_id,
    )
    .unwrap();
    let layout = vam_storage::Drive9Layout::new(drive9.clone());

    let run = ResourceId {
        urn: run_urn.to_string(),
    };
    let attempt = ResourceId {
        urn: "urn:vam:attempt:local.vam.dev/acme/attempt-park".to_string(),
    };
    let lease = ExecutionLease {
        run_id: Some(run.clone()),
        step_id: "step-1".to_string(),
        attempt_id: Some(attempt.clone()),
        lease_id: Some(ResourceId {
            urn: "urn:vam:lease:local.vam.dev/acme/lease-park".to_string(),
        }),
        lifecycle_generation: 1,
        fencing_token: vec![1],
        expires_at: Some(prost_types::Timestamp {
            seconds: 4_102_444_800,
            nanos: 0,
        }),
        idempotency_key: "idempotency-park".to_string(),
    };
    let key = AttemptKey {
        run_id: run.urn.clone(),
        step_id: "step-1".to_string(),
        attempt_id: attempt.urn.clone(),
    };
    let approval = ResourceId {
        urn: "urn:vam:hitl:local.vam.dev/acme/approval-park".to_string(),
    };
    let checkpoint = ArtifactRef {
        artifact_id: Some(ResourceId {
            urn: "urn:vam:artifact:local.vam.dev/acme/checkpoint-park".to_string(),
        }),
        digest: Some(Digest {
            algorithm: 1,
            hex_hash: "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
                .to_string(),
        }),
        media_type: "application/octet-stream".to_string(),
        size_bytes: 0,
        uri: "memory://checkpoint".to_string(),
    };
    store.create_run(&run).unwrap();
    store.issue_lease(&lease).unwrap();
    store
        .register_hitl_suspend(
            &key,
            session_id,
            &approval,
            "jira_create_issue",
            r#"{"title":"issue"}"#,
            "abc123",
            Some(4_102_444_800),
        )
        .unwrap();
    store
        .record_outcome(&TaskOutcome {
            lease: Some(lease.clone()),
            state: TaskOutcomeState::Suspended as i32,
            output: None,
            output_artifacts: Vec::new(),
            continuation: Some(checkpoint.clone()),
            evidence: None,
            observed_usage: None,
            error: None,
        })
        .unwrap();
    store
        .create_approval(&key, &approval, &checkpoint, 1)
        .unwrap();
    store.update_run_state(run_urn, "PAUSED").unwrap();
    // Deadline already passed: the sweep must not sleep for the 5 minute default.
    store.schedule_keep_warm(run_urn, 1).unwrap();

    let (manager, cmd_rx) =
        SessionManager::new(store.clone(), cid_allocator.clone(), vmm_factory.clone());
    let (workspace_manager, catalog_cache) =
        drive9_runtime().expect("drive9 runtime should initialize");
    let net_pool = Arc::new(NetResourcePool::for_tests());
    let manager_handle = tokio::spawn(run_manager_loop(
        store.clone(),
        SecretsVault::for_tests(store.clone()),
        cid_allocator.clone(),
        vmm_factory.clone(),
        workspace_manager,
        catalog_cache,
        net_pool,
        cmd_rx,
        vam_telemetry::TelemetryCapture::default(),
    ));

    store.register_thread_recorder(
        session_id,
        Arc::new(
            vam_orchestrator::thread_recorder::ThreadRecorder::with_resolver(
                session_id.to_string(),
                std::env::temp_dir().join("vam-parked-recorder"),
                Arc::new(|| Err("no scope".to_string())),
            ),
        ),
    );
    let parked = sweep_keep_warm(&store, &manager, &layout).await.unwrap();
    assert_eq!(parked, 1);
    assert!(
        store.thread_recorder(session_id).is_none(),
        "a parked session's recorder is dropped with the session"
    );

    let record = store.load_session(session_id).unwrap();
    assert_eq!(record.observed_state, ObservedState::Terminated);
    assert_eq!(
        vam_storage::read_workspace_lock_holder(&layout, workspace_id).unwrap(),
        None,
        "park releases the session write lock after the guest shutdown"
    );
    assert_eq!(store.get_run_state(run_urn).unwrap(), "PAUSED");
    let reservation = store
        .workspace_reservation(workspace_id)
        .unwrap()
        .expect("workspace stays reserved for the parked run");
    assert_eq!(reservation.run_id, run_urn);
    assert_eq!(reservation.expires_at, 4_102_444_800);
    assert!(store.keep_warm_deadline(run_urn).unwrap().is_none());

    let parked_again = sweep_keep_warm(&store, &manager, &layout).await.unwrap();
    assert_eq!(parked_again, 0);
    assert_eq!(
        store
            .workspace_reservation(workspace_id)
            .unwrap()
            .expect("reservation survives a second sweep")
            .run_id,
        run_urn
    );

    let _ = std::fs::remove_dir_all(&drive9);
    drop(manager);
    manager_handle.await.unwrap();
}

#[tokio::test]
async fn test_restricted_direct_fails_without_tap_pool() {
    let _env = HERMETIC_ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let _state = isolate_state();
    let store = Arc::new(SqliteWorkflowStore::in_memory().unwrap());
    let cid_allocator = Arc::new(CidAllocator::default());
    let session_id = "session-rd-fail";
    let vm_id = "vm-rd-fail";

    let vmm_factory: VmmFactory = Arc::new(|_vm_id, _guest_cid| Box::new(MockVmm::new()));

    let (manager, cmd_rx) =
        SessionManager::new(store.clone(), cid_allocator.clone(), vmm_factory.clone());

    let (workspace_manager, catalog_cache) =
        drive9_runtime().expect("drive9 runtime should initialize");

    let net_pool =
        Arc::new(NetResourcePool::for_tests().with_default_mode(NetworkMode::RestrictedDirect));

    let manager_handle = tokio::spawn(run_manager_loop(
        store.clone(),
        SecretsVault::for_tests(store.clone()),
        cid_allocator.clone(),
        vmm_factory.clone(),
        workspace_manager,
        catalog_cache,
        net_pool,
        cmd_rx,
        vam_telemetry::TelemetryCapture::default(),
    ));

    let err = manager
        .create_session(
            session_id.to_string(),
            None,
            vm_id.to_string(),
            "workspace-1".to_string(),
            "profile-1".to_string(),
            None,
        )
        .await
        .expect_err("Restricted Direct should fail when TAP pool is empty");

    assert!(
        err.to_string().contains("TAP pool provisioning"),
        "unexpected error: {}",
        err
    );

    let record = store.load_session(session_id).unwrap();
    assert_eq!(record.observed_state, ObservedState::Failed);
    assert_eq!(record.tap_device, None);

    drop(manager);
    manager_handle.await.unwrap();
}

fn install_fake_golden_snapshot(drive9_root: &std::path::Path) {
    install_fake_golden_snapshot_of(drive9_root, "test-rootfs.ext4", b"test-rootfs-bytes");
}

/// [`install_fake_golden_snapshot`] for an image of its own: another rootfs is another key.
fn install_fake_golden_snapshot_of(
    drive9_root: &std::path::Path,
    rootfs_name: &str,
    rootfs_bytes: &[u8],
) {
    std::fs::create_dir_all(drive9_root).expect("drive9 root");
    let kernel = drive9_root.join("test-vmlinux");
    let rootfs = drive9_root.join(rootfs_name);
    std::fs::write(&kernel, b"test-kernel-bytes").expect("kernel stub");
    std::fs::write(&rootfs, rootfs_bytes).expect("rootfs stub");
    std::env::set_var("VAM_KERNEL_PATH", &kernel);
    std::env::set_var("VAM_ROOTFS_PATH", &rootfs);

    let key = vam_orchestrator::golden::compute_golden_key(
        &kernel,
        &rootfs,
        vam_orchestrator::golden::GOLDEN_VCPU,
        vam_orchestrator::golden::GOLDEN_MEM_MIB,
    )
    .expect("golden key");
    let paths = vam_orchestrator::golden::golden_paths_for_key(
        &vam_orchestrator::golden::golden_root(drive9_root),
        &key,
    );
    std::fs::create_dir_all(&paths.dir).expect("golden dir");
    std::fs::write(&paths.vm_state, b"fake-state").expect("vm state");
    std::fs::write(&paths.vm_mem, b"fake-mem").expect("vm mem");
    let companion = std::fs::File::create(&paths.companion_disk).expect("companion");
    companion
        .set_len(vam_orchestrator::golden::GOLDEN_DISK_BYTES)
        .expect("companion size");
    let meta = vam_orchestrator::golden::GoldenKeyMeta {
        key: key.clone(),
        kernel_hash: "test-kernel-hash".into(),
        rootfs_hash: "test-rootfs-hash".into(),
        vcpu_count: vam_orchestrator::golden::GOLDEN_VCPU,
        mem_mib: vam_orchestrator::golden::GOLDEN_MEM_MIB,
        guest_cid: vam_orchestrator::golden::GOLDEN_GUEST_CID,
    };
    std::fs::write(
        &paths.key_json,
        serde_json::to_string(&meta).expect("key json"),
    )
    .expect("write key");
}

async fn mock_vsock_guest_for_restore(vsock_base: String) {
    let _ = std::fs::remove_file(&vsock_base);
    let listener = tokio::net::UnixListener::bind(&vsock_base).expect("bind mux uds");
    serve_restore_guest(listener).await;
}

/// The guest side of one reseed on `listener`.
async fn serve_restore_guest(listener: tokio::net::UnixListener) {
    use prost::Message;
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
    use vam_spec::v1::{ResumeFromSnapshotRequest, ResumeFromSnapshotResponse, VsockEnvelope};
    use vam_vsock::frame::{Frame, FrameType};

    let (mut stream, _) = listener.accept().await.expect("mux accept");

    let mut reader = BufReader::new(&mut stream);
    let mut connect_line = String::new();
    reader
        .read_line(&mut connect_line)
        .await
        .expect("connect line");
    assert!(connect_line.starts_with("CONNECT 52"));
    stream.write_all(b"OK 52\n").await.expect("connect ok");
    stream.flush().await.expect("flush ok");

    let frame = Frame::read_from(&mut stream).await.expect("reseed frame");
    assert_eq!(frame.frame_type, FrameType::ControlGrpc);
    let env = VsockEnvelope::decode(&*frame.payload).expect("reseed env");
    assert_eq!(env.method, "ResumeFromSnapshot");
    let _req = ResumeFromSnapshotRequest::decode(&*env.payload).expect("reseed req");

    let response = ResumeFromSnapshotResponse { accepted: true };
    let mut resp_payload = Vec::new();
    response.encode(&mut resp_payload).unwrap();
    let env_out = VsockEnvelope {
        method: "ResumeFromSnapshotResponse".to_string(),
        correlation_id: env.correlation_id,
        payload: resp_payload,
        error: None,
        trace_context: None,
    };
    let mut env_payload = Vec::new();
    env_out.encode(&mut env_payload).unwrap();
    let frame_out = Frame {
        frame_type: FrameType::ControlGrpc,
        correlation_id: env.correlation_id,
        payload: bytes::Bytes::from(env_payload),
    };
    frame_out.write_to(&mut stream).await.expect("reseed reply");
}

#[tokio::test]
async fn test_golden_restore_skips_registration_handshake() {
    let _env = HERMETIC_ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let _state = isolate_state();
    // The golden snapshot is ~1.6 GB. Keep the guard alive for the whole test so
    // the directory is removed at the end, not left behind in the temp dir.
    let drive9_guard = tempfile::tempdir().expect("drive9 temp");
    let drive9 = drive9_guard.path().to_path_buf();
    std::env::set_var("VAM_DRIVE9_ROOT", &drive9);
    std::env::set_var("VAM_SNAPSHOT_RESTORE", "1");
    // Default sessions get content-sized images; restore must not need the 1 GiB geometry.
    std::env::remove_var("VAM_GOLDEN_GEOMETRY");
    std::env::set_var("VAM_TIMING", "1");
    install_fake_golden_snapshot(&drive9);

    let store = Arc::new(SqliteWorkflowStore::in_memory().unwrap());
    let cid_allocator = Arc::new(CidAllocator::default());
    let session_id = "session-golden-restore";
    let vm_id = "vm-golden-restore";
    let workspace_id = "workspace-golden-restore";

    let history = Arc::new(std::sync::Mutex::new(Vec::new()));
    let vmm_factory: VmmFactory = {
        let hist = history.clone();
        Arc::new(move |_, _| Box::new(MockVmm::with_shared_history(hist.clone())))
    };

    let (manager, cmd_rx) =
        SessionManager::new(store.clone(), cid_allocator.clone(), vmm_factory.clone());
    let (workspace_manager, catalog_cache) = drive9_runtime().expect("drive9");
    let net_pool = Arc::new(NetResourcePool::for_tests());
    let manager_handle = tokio::spawn(run_manager_loop(
        store.clone(),
        SecretsVault::for_tests(store.clone()),
        cid_allocator.clone(),
        vmm_factory,
        workspace_manager,
        catalog_cache,
        net_pool,
        cmd_rx,
        vam_telemetry::TelemetryCapture::default(),
    ));

    let vsock_uds_path = format!("/tmp/vam-vsock-{}.socket", vm_id);
    let _ = std::fs::remove_file(format!("{}_52", vsock_uds_path));
    let _ = std::fs::remove_file(format!("{}_53", vsock_uds_path));
    let _ = std::fs::remove_file(format!("{}_54", vsock_uds_path));
    let _ = std::fs::remove_file(format!("{}_55", vsock_uds_path));
    tokio::spawn(mock_vsock_guest_for_restore(vsock_uds_path.clone()));

    let timer = vam_orchestrator::timing::PhaseTimer::shared(
        "run-golden".into(),
        session_id.into(),
        workspace_id.into(),
    );

    manager
        .create_session(
            session_id.to_string(),
            None,
            vm_id.to_string(),
            workspace_id.to_string(),
            "default".to_string(),
            Some(timer.clone()),
        )
        .await
        .unwrap();

    let record = store.load_session(session_id).unwrap();
    assert_eq!(record.observed_state, ObservedState::Running);

    let hist = history.lock().unwrap().clone();
    assert!(hist.iter().any(|h| h.starts_with("load_snapshot:")));
    assert!(hist.iter().any(|h| h.starts_with("patch_data_drive:")));
    assert!(hist
        .iter()
        .any(|h| h.starts_with("load_snapshot_vsock_override:")));
    assert!(!hist.iter().any(|h| h == "configure_hardware"));

    // The session image restored onto the baked drive is content-sized, not 1 GiB.
    let patched = hist
        .iter()
        .find_map(|h| h.strip_prefix("patch_data_drive:data0:"))
        .expect("patch_data_drive entry");
    let image_len = std::fs::metadata(patched).expect("session image").len();
    assert!(
        image_len > 0 && image_len < vam_orchestrator::golden::GOLDEN_DISK_BYTES,
        "expected a content-sized session image, got {} bytes",
        image_len
    );

    let step_names = timer.lock().unwrap().step_labels();
    assert!(step_names.contains(&"snapshot_reseed"));
    assert!(!step_names.contains(&"registration_handshake_wait"));

    drop(manager);
    manager_handle.await.unwrap();
    let _ = std::fs::remove_dir_all(&drive9);
}

/// Starts a hermetic manager on a fake golden snapshot; the factory hands out `MockVmm`s that
/// share `history`, failing `load_snapshot` when `fail_restore` is set.
fn golden_manager(
    store: Arc<SqliteWorkflowStore>,
    cid_allocator: Arc<CidAllocator>,
    history: Arc<std::sync::Mutex<Vec<String>>>,
    fail_restore: bool,
    fail_cold: bool,
) -> (SessionManager, tokio::task::JoinHandle<()>) {
    // `sessions.vmm_pid` is unique among live rows, so the second VMM needs a pid of its
    // own; the test process is a real pid whose start time the manager can read.
    let made = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let vmm_factory: VmmFactory = Arc::new(move |_, _| {
        let mut vmm = MockVmm::with_shared_history(history.clone());
        if made.fetch_add(1, std::sync::atomic::Ordering::SeqCst) > 0 {
            vmm.pid = Some(std::process::id());
        }
        if fail_restore {
            vmm.load_snapshot_error = Some("simulated restore failure".to_string());
        }
        if fail_cold {
            vmm.configure_error = Some("simulated boot failure".to_string());
        }
        Box::new(vmm)
    });
    let (manager, cmd_rx) =
        SessionManager::new(store.clone(), cid_allocator.clone(), vmm_factory.clone());
    let (workspace_manager, catalog_cache) = drive9_runtime().expect("drive9");
    let handle = tokio::spawn(run_manager_loop(
        store.clone(),
        SecretsVault::for_tests(store),
        cid_allocator,
        vmm_factory,
        workspace_manager,
        catalog_cache,
        Arc::new(NetResourcePool::for_tests()),
        cmd_rx,
        vam_telemetry::TelemetryCapture::default(),
    ));
    (manager, handle)
}

/// RR-R1, RR-R2, RR-R3, RR-R5: a second session started while a golden-restored one is
/// still running restores too, on its own slot, and each is reseeded before Running.
#[tokio::test]
async fn two_golden_restores_run_at_once() {
    let _env = HERMETIC_ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let _state = isolate_state();
    let drive9_guard = tempfile::tempdir().expect("drive9 temp");
    let drive9 = drive9_guard.path().to_path_buf();
    std::env::set_var("VAM_DRIVE9_ROOT", &drive9);
    std::env::set_var("VAM_SNAPSHOT_RESTORE", "1");
    std::env::remove_var("VAM_GOLDEN_GEOMETRY");
    std::env::set_var("VAM_TIMING", "1");
    install_fake_golden_snapshot(&drive9);

    let store = Arc::new(SqliteWorkflowStore::in_memory().unwrap());
    let cid_allocator = Arc::new(CidAllocator::default());
    let history = Arc::new(std::sync::Mutex::new(Vec::new()));
    let (manager, manager_handle) = golden_manager(
        store.clone(),
        cid_allocator.clone(),
        history.clone(),
        false,
        false,
    );

    let mut cids = Vec::new();
    for n in ["a", "b"] {
        let session_id = format!("session-rr-{n}");
        let vm_id = format!("vm-rr-{n}");
        let vsock_uds_path = format!("/tmp/vam-vsock-{}.socket", vm_id);
        for port in 52..=55 {
            let _ = std::fs::remove_file(format!("{}_{port}", vsock_uds_path));
        }
        tokio::spawn(mock_vsock_guest_for_restore(vsock_uds_path));
        let timer = vam_orchestrator::timing::PhaseTimer::shared(
            format!("run-rr-{n}"),
            session_id.clone(),
            format!("workspace-rr-{n}"),
        );
        manager
            .create_session(
                session_id.clone(),
                None,
                vm_id,
                format!("workspace-rr-{n}"),
                "default".to_string(),
                Some(timer.clone()),
            )
            .await
            .unwrap();
        // Session a stays Running while b starts: nothing terminates it.
        let record = store.load_session(&session_id).unwrap();
        assert_eq!(
            record.observed_state,
            ObservedState::Running,
            "{session_id}"
        );
        let steps = timer.lock().unwrap().step_labels();
        assert!(
            steps.contains(&"snapshot_reseed"),
            "{session_id} not reseeded"
        );
        cids.push(record.guest_cid.expect("slot recorded"));
    }

    let hist = history.lock().unwrap().clone();
    assert_eq!(
        hist.iter()
            .filter(|h| h.starts_with("load_snapshot:"))
            .count(),
        2,
        "both sessions restore: {hist:?}"
    );
    assert!(
        !hist.iter().any(|h| h == "configure_hardware"),
        "no cold boot"
    );
    assert_ne!(cids[0], cids[1], "each live session has its own slot");
    assert!(cids.iter().all(|c| cid_allocator.is_allocated(*c)));

    drop(manager);
    manager_handle.await.unwrap();
}

/// SU-R26: a golden restore loads with `track_dirty_pages` only while `VAMD_SUSPEND` is on; with
/// it off the load is exactly as before. A suspended resume never tracks.
#[tokio::test]
async fn golden_restore_tracks_dirty_pages_only_with_suspend_on() {
    let _env = HERMETIC_ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let _state = isolate_state();
    let drive9_guard = tempfile::tempdir().expect("drive9 temp");
    let drive9 = drive9_guard.path().to_path_buf();
    std::env::set_var("VAM_DRIVE9_ROOT", &drive9);
    std::env::set_var("VAM_SNAPSHOT_RESTORE", "1");
    std::env::remove_var("VAM_GOLDEN_GEOMETRY");
    install_fake_golden_snapshot(&drive9);
    let golden_key = vam_orchestrator::golden::default_golden_key().expect("golden key");

    // (label, the node's suspend config, whether the load tracks)
    let cases = [
        ("no-config", None, false),
        (
            "switch-off",
            Some(suspend_config(false, 86_400, u64::MAX)),
            false,
        ),
        (
            "switch-on",
            Some(suspend_config(true, 86_400, u64::MAX)),
            true,
        ),
    ];
    for (label, config, tracks) in cases {
        let store = Arc::new(SqliteWorkflowStore::in_memory().unwrap());
        if let Some(config) = config {
            store.set_suspend_config(config);
        }
        let history = Arc::new(std::sync::Mutex::new(Vec::new()));
        let (manager, manager_handle) = golden_manager(
            store.clone(),
            Arc::new(CidAllocator::default()),
            history.clone(),
            false,
            false,
        );
        let session_id = format!("session-track-{label}");
        let vm_id = format!("vm-track-{label}");
        let vsock_uds_path = format!("/tmp/vam-vsock-{vm_id}.socket");
        for port in 52..=55 {
            let _ = std::fs::remove_file(format!("{vsock_uds_path}_{port}"));
        }
        tokio::spawn(mock_vsock_guest_for_restore(vsock_uds_path));
        manager
            .create_session(
                session_id.clone(),
                None,
                vm_id,
                format!("workspace-track-{label}"),
                "default".to_string(),
                None,
            )
            .await
            .unwrap();
        assert_eq!(
            store.load_session(&session_id).unwrap().observed_state,
            ObservedState::Running,
            "{label}"
        );
        let hist = history.lock().unwrap().clone();
        assert_eq!(
            hist.iter()
                .filter(|h| h.starts_with("load_snapshot:"))
                .count(),
            1,
            "{label}: a golden restore: {hist:?}"
        );
        assert_eq!(
            hist.iter().any(|h| h == "load_snapshot_track_dirty_pages"),
            tracks,
            "{label}: {hist:?}"
        );
        // The session remembers which golden snapshot it loaded with tracking, and which memory
        // file of it (SU-R29).
        let golden_paths = vam_orchestrator::golden::golden_paths_for_key(
            &vam_orchestrator::golden::golden_root(&drive9),
            &golden_key,
        );
        let identity = vam_orchestrator::golden::memory_identity(&golden_paths).unwrap();
        assert_eq!(
            store.dirty_tracking_base(&session_id),
            tracks.then(|| vam_orchestrator::suspend::diff_base_text(&golden_key, &identity)),
            "{label}"
        );
        drop(manager);
        manager_handle.await.unwrap();
    }
}

/// RR-R4: a failed restore boots cold on the slot it already took; no second slot.
#[tokio::test]
async fn failed_restore_boots_cold_on_the_same_slot() {
    let _env = HERMETIC_ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let _state = isolate_state();
    let drive9_guard = tempfile::tempdir().expect("drive9 temp");
    let drive9 = drive9_guard.path().to_path_buf();
    std::env::set_var("VAM_DRIVE9_ROOT", &drive9);
    std::env::set_var("VAM_SNAPSHOT_RESTORE", "1");
    std::env::remove_var("VAM_GOLDEN_GEOMETRY");
    install_fake_golden_snapshot(&drive9);

    let store = Arc::new(SqliteWorkflowStore::in_memory().unwrap());
    let cid_allocator = Arc::new(CidAllocator::default());
    let history = Arc::new(std::sync::Mutex::new(Vec::new()));
    let (manager, manager_handle) = golden_manager(
        store.clone(),
        cid_allocator.clone(),
        history.clone(),
        true,
        false,
    );

    let session_id = "session-rr-fail";
    let vm_id = "vm-rr-fail";
    let vsock_uds_path_with_port = format!("/tmp/vam-vsock-{}.socket_52", vm_id);
    let _ = std::fs::remove_file(&vsock_uds_path_with_port);
    // The restore fallback replaces the host listeners, so a connection made before that
    // can be dropped: keep trying until one registration goes through.
    let guest = tokio::spawn(async move {
        for _ in 0..500 {
            if let Ok(stream) = UnixStream::connect(&vsock_uds_path_with_port).await {
                if vam_vsock::run_guest_registration(stream, "vm-rr-fail", 3)
                    .await
                    .is_ok()
                {
                    return;
                }
            }
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
        panic!("guest never registered");
    });

    manager
        .create_session(
            session_id.to_string(),
            None,
            vm_id.to_string(),
            "workspace-rr-fail".to_string(),
            "default".to_string(),
            None,
        )
        .await
        .unwrap();

    let record = store.load_session(session_id).unwrap();
    assert_eq!(record.observed_state, ObservedState::Running);
    let hist = history.lock().unwrap().clone();
    assert!(
        hist.iter().any(|h| h.starts_with("load_snapshot:")),
        "restore tried"
    );
    assert!(
        hist.iter().any(|h| h == "configure_hardware"),
        "then cold boot"
    );
    let slot = record.guest_cid.expect("slot recorded");
    assert!(cid_allocator.is_allocated(slot));
    // A fresh allocator hands out its lowest free CID first: the slot is 3 and no
    // second slot (4) was taken for the cold boot.
    assert_eq!(slot, 3, "the first slot");
    assert!(!cid_allocator.is_allocated(4), "no second slot taken");
    guest.await.expect("guest registered");

    drop(manager);
    manager_handle.await.unwrap();
}

/// RR-R4: when the restore fails and the cold boot fails too, the slot is released.
#[tokio::test]
async fn failed_restore_and_failed_cold_boot_release_the_slot() {
    let _env = HERMETIC_ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let _state = isolate_state();
    let drive9_guard = tempfile::tempdir().expect("drive9 temp");
    let drive9 = drive9_guard.path().to_path_buf();
    std::env::set_var("VAM_DRIVE9_ROOT", &drive9);
    std::env::set_var("VAM_SNAPSHOT_RESTORE", "1");
    std::env::remove_var("VAM_GOLDEN_GEOMETRY");
    install_fake_golden_snapshot(&drive9);

    let store = Arc::new(SqliteWorkflowStore::in_memory().unwrap());
    let cid_allocator = Arc::new(CidAllocator::default());
    let history = Arc::new(std::sync::Mutex::new(Vec::new()));
    let (manager, manager_handle) = golden_manager(
        store.clone(),
        cid_allocator.clone(),
        history.clone(),
        true,
        true,
    );

    let result = manager
        .create_session(
            "session-rr-fail-both".to_string(),
            None,
            "vm-rr-fail-both".to_string(),
            "workspace-rr-fail-both".to_string(),
            "default".to_string(),
            None,
        )
        .await;
    assert!(result.is_err(), "both boots failed");
    let hist = history.lock().unwrap().clone();
    assert!(
        hist.iter().any(|h| h.starts_with("load_snapshot:")),
        "restore tried"
    );
    assert!(
        hist.iter().any(|h| h == "configure_hardware"),
        "cold boot tried"
    );
    assert!(!cid_allocator.is_allocated(3), "slot released");
    assert!(!cid_allocator.is_allocated(4), "no other slot held");

    drop(manager);
    manager_handle.await.unwrap();
}

#[tokio::test]
async fn test_geometry_mismatch_falls_back_to_cold_boot() {
    let _env = HERMETIC_ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let _state = isolate_state();
    let drive9 = std::env::temp_dir().join(format!("vam-golden-mismatch-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&drive9);
    std::env::set_var("VAM_DRIVE9_ROOT", &drive9);
    std::env::set_var("VAM_SNAPSHOT_RESTORE", "1");
    install_fake_golden_snapshot(&drive9);

    let store = Arc::new(SqliteWorkflowStore::in_memory().unwrap());
    let cid_allocator = Arc::new(CidAllocator::default());
    let session_id = "session-geom-mismatch";
    let vm_id = "vm-geom-mismatch";
    let workspace_id = "workspace-geom-mismatch";

    let history = Arc::new(std::sync::Mutex::new(Vec::new()));
    let vmm_factory: VmmFactory = {
        let hist = history.clone();
        Arc::new(move |_, _| Box::new(MockVmm::with_shared_history(hist.clone())))
    };

    let (manager, cmd_rx) =
        SessionManager::new(store.clone(), cid_allocator.clone(), vmm_factory.clone());
    let (workspace_manager, catalog_cache) = drive9_runtime().expect("drive9");
    let net_pool = Arc::new(NetResourcePool::for_tests());
    let manager_handle = tokio::spawn(run_manager_loop(
        store.clone(),
        SecretsVault::for_tests(store.clone()),
        cid_allocator,
        vmm_factory,
        workspace_manager,
        catalog_cache,
        net_pool,
        cmd_rx,
        vam_telemetry::TelemetryCapture::default(),
    ));

    let vsock_uds_path = format!("/tmp/vam-vsock-{}.socket", vm_id);
    let vsock_uds_path_with_port = format!("{}_52", vsock_uds_path);
    let _ = std::fs::remove_file(&vsock_uds_path_with_port);
    let vm_id_clone = vm_id.to_string();
    tokio::spawn(async move {
        let mut stream = None;
        for _ in 0..100 {
            if let Ok(s) = UnixStream::connect(&vsock_uds_path_with_port).await {
                stream = Some(s);
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
        let stream = stream.expect("handshake connect");
        vam_vsock::run_guest_registration(stream, &vm_id_clone, 3)
            .await
            .expect("registration");
    });

    manager
        .create_session(
            session_id.to_string(),
            None,
            vm_id.to_string(),
            workspace_id.to_string(),
            "small".to_string(),
            None,
        )
        .await
        .unwrap();

    let hist = history.lock().unwrap().clone();
    assert!(hist.iter().any(|h| h == "configure_hardware"));
    assert!(!hist.iter().any(|h| h.starts_with("load_snapshot:")));

    drop(manager);
    manager_handle.await.unwrap();
    let _ = std::fs::remove_dir_all(&drive9);
}

/// Guest stand-in for the Firecracker vsock mux. Accepts `CONNECT 52`, records
/// the resume `ExecuteTask`, and answers `Shutdown` so park and finalize do
/// not wait out the dial timeout.
async fn serve_resume_guest(
    vm_id: String,
    seen: Arc<std::sync::Mutex<Option<vam_spec::v1::ExecuteTaskRequest>>>,
) {
    use prost::Message;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::UnixListener;
    use vam_spec::v1::{
        ExecuteTaskRequest, ExecuteTaskResponse, ShutdownResponse, TaskOutcome, TaskOutcomeState,
        VsockEnvelope,
    };
    use vam_vsock::frame::{Frame, FrameType};

    let path = format!("/tmp/vam-vsock-{vm_id}.socket");
    let _ = std::fs::remove_file(&path);
    let listener = match UnixListener::bind(&path) {
        Ok(listener) => listener,
        Err(error) => {
            eprintln!("resume mux bind {path} failed: {error}");
            return;
        }
    };
    loop {
        let Ok((mut stream, _)) = listener.accept().await else {
            break;
        };
        let mut line = Vec::new();
        let mut byte = [0u8; 1];
        let mut connect_ok = false;
        while stream.read_exact(&mut byte).await.is_ok() {
            line.push(byte[0]);
            if byte[0] == b'\n' {
                connect_ok = true;
                break;
            }
            if line.len() > 64 {
                break;
            }
        }
        if !connect_ok || !String::from_utf8_lossy(&line).starts_with("CONNECT ") {
            continue;
        }
        if stream.write_all(b"OK 52\n").await.is_err() {
            continue;
        }
        let _ = stream.flush().await;
        let frame = match Frame::read_from(&mut stream).await {
            Ok(frame) => frame,
            Err(_) => continue,
        };
        if frame.frame_type != FrameType::ControlGrpc {
            continue;
        }
        let Ok(env) = VsockEnvelope::decode(&*frame.payload) else {
            continue;
        };
        let (method, payload) = if env.method == "ExecuteTask" {
            let Ok(req) = ExecuteTaskRequest::decode(&*env.payload) else {
                continue;
            };
            if let Ok(mut slot) = seen.lock() {
                *slot = Some(req.clone());
            }
            RESUME_TASKS_RUN.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            let outcome = TaskOutcome {
                lease: req.lease.clone(),
                state: TaskOutcomeState::Succeeded as i32,
                output: Some(prost_types::Struct {
                    fields: [(
                        "answer".to_string(),
                        prost_types::Value {
                            kind: Some(prost_types::value::Kind::StringValue(
                                "resumed".to_string(),
                            )),
                        },
                    )]
                    .into_iter()
                    .collect(),
                }),
                output_artifacts: Vec::new(),
                continuation: None,
                evidence: None,
                observed_usage: None,
                error: None,
            };
            let response = ExecuteTaskResponse {
                outcome: Some(outcome),
                resource_usage: None,
            };
            let mut encoded = Vec::new();
            if response.encode(&mut encoded).is_err() {
                continue;
            }
            ("ExecuteTaskResponse".to_string(), encoded)
        } else if env.method == "ResumeFromSnapshot" {
            RESEEDS_SEEN.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            if RESEED_MODE.load(std::sync::atomic::Ordering::SeqCst) == 1 {
                // Never answers: the host's reseed times out. The connection stays open
                // meanwhile, off this loop, so a later dial is still served.
                tokio::spawn(async move {
                    tokio::time::sleep(std::time::Duration::from_secs(4)).await;
                    drop(stream);
                });
                continue;
            }
            let response = vam_spec::v1::ResumeFromSnapshotResponse { accepted: true };
            let mut encoded = Vec::new();
            if response.encode(&mut encoded).is_err() {
                continue;
            }
            ("ResumeFromSnapshotResponse".to_string(), encoded)
        } else if env.method == "Shutdown" {
            let response = ShutdownResponse { accepted: true };
            let mut encoded = Vec::new();
            if response.encode(&mut encoded).is_err() {
                continue;
            }
            ("ShutdownResponse".to_string(), encoded)
        } else {
            continue;
        };
        let env_out = VsockEnvelope {
            method,
            correlation_id: env.correlation_id,
            payload,
            error: None,
            trace_context: None,
        };
        let mut env_payload = Vec::new();
        if env_out.encode(&mut env_payload).is_err() {
            continue;
        }
        let frame_out = Frame {
            frame_type: FrameType::ControlGrpc,
            correlation_id: env.correlation_id,
            payload: bytes::Bytes::from(env_payload),
        };
        let _ = frame_out.write_to(&mut stream).await;
    }
}

async fn register_booting_guest(vm_id: String) {
    let path = format!("/tmp/vam-vsock-{vm_id}.socket_52");
    let mut stream = None;
    for _ in 0..200 {
        if let Ok(connected) = UnixStream::connect(&path).await {
            stream = Some(connected);
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(25)).await;
    }
    let Some(stream) = stream else {
        return;
    };
    let _ = vam_vsock::run_guest_registration(stream, &vm_id, 3).await;
}

fn unix_now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|elapsed| elapsed.as_secs() as i64)
        .unwrap_or(0)
}

struct PausedHitl {
    store: Arc<SqliteWorkflowStore>,
    session_id: String,
    vm_id: String,
    workspace_id: String,
    run_id: String,
    approval_id: String,
    marker: String,
    args_digest: String,
}

fn seed_paused_hitl(label: &str) -> PausedHitl {
    seed_paused_with(
        label,
        Arc::new(SqliteWorkflowStore::in_memory().unwrap()),
        false,
    )
}

/// A run parked on an `ask_user` question (AR-3.10) in `store`.
fn seed_paused_question(label: &str, store: Arc<SqliteWorkflowStore>) -> PausedHitl {
    seed_paused_with(label, store, true)
}

fn seed_paused_with(label: &str, store: Arc<SqliteWorkflowStore>, question: bool) -> PausedHitl {
    seed_paused_session(label, store, question, SessionKind::Run("default"))
}

/// Who started the parked run's session, for `seed_paused_session`.
#[derive(Clone, Copy)]
enum SessionKind {
    /// A run session on this storage profile.
    Run(&'static str),
    /// An App session (`origin = 'app'`, profile `default`).
    App,
}

fn seed_paused_session(
    label: &str,
    store: Arc<SqliteWorkflowStore>,
    question: bool,
    kind: SessionKind,
) -> PausedHitl {
    use vam_spec::v1::{
        ArtifactRef, Digest, ExecutionLease, ResourceId, TaskOutcome, TaskOutcomeState,
    };

    let session_id = format!("sess-{label}");
    let vm_id = format!("vm-{label}");
    let workspace_id = format!("ws-{label}");
    let run_id = format!("urn:vam:run:local.vam.dev/acme/run-{label}");
    let approval_id = format!("urn:vam:hitl:local.vam.dev/acme/approval-{label}");
    let marker = format!("checkpoint-{label}");
    let args_digest = format!("digest-{label}");
    // A resumed session is tied to the run before it boots, so the run's agent
    // is loaded like a fresh run's: it must be in the catalog.
    store
        .put_agent(&vam_spec::v1::AgentSpec {
            resource_id: Some(ResourceId {
                urn: "urn:vam:agent:local.vam.dev/acme/test".to_string(),
            }),
            display_name: "Test agent".to_string(),
            role: "Tester".to_string(),
            instruction_source: Some(
                vam_spec::v1::agent_spec::InstructionSource::SystemInstructions(
                    "Finish when asked.".to_string(),
                ),
            ),
            allow_any_playbook: true,
            ..Default::default()
        })
        .unwrap();

    match kind {
        SessionKind::Run(profile) => {
            store
                .create_session(&session_id, None, &vm_id, &workspace_id, profile)
                .unwrap();
        }
        SessionKind::App => {
            store
                .create_app_session(&session_id, "idem-app", &vm_id, &workspace_id, "local", 100)
                .unwrap();
        }
    }
    store
        .update_observed_state(&session_id, ObservedState::Booting)
        .unwrap();
    store.record_vmm(&session_id, 12345, 22222, 4).unwrap();
    store
        .update_observed_state(&session_id, ObservedState::Running)
        .unwrap();

    let checkpoint_bytes = format!(
        r#"{{"schema_version":1,"run_id":"{run_id}","lifecycle_generation":1,"marker":"{marker}"}}"#
    )
    .into_bytes();
    let checkpoint_digest = format!(
        "{:x}",
        <sha2::Sha256 as sha2::Digest>::digest(&checkpoint_bytes)
    );
    store
        .persist_run_spec(
            &run_id,
            r#"{"inputs":{"prompt":"finish after approval"},"maxDuration":"30s"}"#,
            Some(&session_id),
            "urn:vam:agent:local.vam.dev/acme/test",
            None,
            "User::\"local\"",
        )
        .unwrap();
    store
        .put_run_checkpoint(&run_id, 1, &checkpoint_digest, &checkpoint_bytes)
        .unwrap();

    let lease = ExecutionLease {
        run_id: Some(ResourceId {
            urn: run_id.clone(),
        }),
        step_id: "step-1".to_string(),
        attempt_id: Some(ResourceId {
            urn: format!("urn:vam:attempt:local.vam.dev/acme/attempt-{label}"),
        }),
        lease_id: Some(ResourceId {
            urn: format!("urn:vam:lease:local.vam.dev/acme/lease-{label}"),
        }),
        lifecycle_generation: 1,
        fencing_token: vec![1],
        expires_at: Some(prost_types::Timestamp {
            seconds: 4_102_444_800,
            nanos: 0,
        }),
        idempotency_key: format!("idempotency-{label}"),
    };
    let key = AttemptKey {
        run_id: run_id.clone(),
        step_id: "step-1".to_string(),
        attempt_id: lease.attempt_id.as_ref().unwrap().urn.clone(),
    };
    let approval = ResourceId {
        urn: approval_id.clone(),
    };
    let artifact = ArtifactRef {
        artifact_id: Some(ResourceId {
            urn: format!("urn:vam:artifact:local.vam.dev/acme/checkpoint-{label}"),
        }),
        digest: Some(Digest {
            algorithm: 1,
            hex_hash: "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
                .to_string(),
        }),
        media_type: "application/octet-stream".to_string(),
        size_bytes: checkpoint_bytes.len() as i64,
        uri: "memory://checkpoint".to_string(),
    };
    store.issue_lease(&lease).unwrap();
    if question {
        let data = serde_json::json!({"question": "Which name should I use?", "choices": ["Ada", "Grace"]});
        let custom = vam_orchestrator::hitl::question_approval("vam.question", &data).unwrap();
        store
            .register_hitl_suspend_custom(
                &key,
                &session_id,
                &approval,
                "ask_user",
                &serde_json::json!({"jig": "vam.question", "data": data}).to_string(),
                &args_digest,
                Some(4_102_444_800),
                Some(&custom),
            )
            .unwrap();
    } else {
        store
            .register_hitl_suspend(
                &key,
                &session_id,
                &approval,
                "jira_create_issue",
                r#"{"title":"issue"}"#,
                &args_digest,
                Some(4_102_444_800),
            )
            .unwrap();
    }
    store
        .record_outcome(&TaskOutcome {
            lease: Some(lease),
            state: TaskOutcomeState::Suspended as i32,
            output: None,
            output_artifacts: Vec::new(),
            continuation: Some(artifact.clone()),
            evidence: None,
            observed_usage: None,
            error: None,
        })
        .unwrap();
    store
        .create_approval(&key, &approval, &artifact, 1)
        .unwrap();
    store.update_run_state(&run_id, "PAUSED").unwrap();

    PausedHitl {
        store,
        session_id,
        vm_id,
        workspace_id,
        run_id,
        approval_id,
        marker,
        args_digest,
    }
}

fn decide_paused(wait: &PausedHitl) -> vam_orchestrator::ApprovalRecord {
    use vam_spec::v1::ResourceId;
    wait.store
        .decide_approval(
            &ResourceId {
                urn: wait.approval_id.clone(),
            },
            &ResourceId {
                urn: format!("urn:vam:token:local.vam.dev/acme/token-{}", wait.session_id),
            },
            "APPROVED",
            "User::\"local\"",
            vam_orchestrator::LOCAL_USER_ID,
            None,
            None,
            None,
            None,
        )
        .expect("decision")
}

fn spawn_manager(
    store: Arc<SqliteWorkflowStore>,
    vmm_factory: VmmFactory,
) -> (SessionManager, tokio::task::JoinHandle<()>) {
    let cid_allocator = Arc::new(CidAllocator::default());
    let (manager, cmd_rx) =
        SessionManager::new(store.clone(), cid_allocator.clone(), vmm_factory.clone());
    let (workspace_manager, catalog_cache) = drive9_runtime().expect("drive9");
    let net_pool = Arc::new(NetResourcePool::for_tests());
    let manager_handle = tokio::spawn(run_manager_loop(
        store.clone(),
        SecretsVault::for_tests(store),
        cid_allocator,
        vmm_factory,
        workspace_manager,
        catalog_cache,
        net_pool,
        cmd_rx,
        vam_telemetry::TelemetryCapture::default(),
    ));
    (manager, manager_handle)
}

fn struct_string(value: &prost_types::Struct, key: &str) -> Option<String> {
    match value.fields.get(key).and_then(|field| field.kind.as_ref()) {
        Some(prost_types::value::Kind::StringValue(text)) => Some(text.clone()),
        _ => None,
    }
}

fn struct_bool(value: &prost_types::Struct, key: &str) -> Option<bool> {
    match value.fields.get(key).and_then(|field| field.kind.as_ref()) {
        Some(prost_types::value::Kind::BoolValue(flag)) => Some(*flag),
        _ => None,
    }
}

async fn park_after_keep_warm(wait: &PausedHitl, manager: &SessionManager) {
    let drive9 = std::env::temp_dir().join(format!(
        "vam-resume-park-{}-{}",
        wait.workspace_id,
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&drive9);
    std::fs::create_dir_all(drive9.join("workspaces").join(&wait.workspace_id)).unwrap();
    std::fs::write(
        drive9
            .join("workspaces")
            .join(&wait.workspace_id)
            .join("write.lock"),
        &wait.session_id,
    )
    .unwrap();
    let layout = vam_storage::Drive9Layout::new(drive9.clone());
    // Simulated clock: the keep-warm window closed 24h before this decision.
    wait.store
        .schedule_keep_warm(&wait.run_id, unix_now() - 86_400)
        .unwrap();
    let parked = sweep_keep_warm(wait.store.as_ref(), manager, &layout)
        .await
        .unwrap();
    assert_eq!(parked, 1);
    assert_eq!(
        wait.store
            .load_session(&wait.session_id)
            .unwrap()
            .observed_state,
        ObservedState::Terminated
    );
    let _ = std::fs::remove_dir_all(&drive9);
}

/// Watch for the cold-boot session, complete its registration, and serve the
/// resume task on its vsock mux.
fn watch_cold_boot(
    store: Arc<SqliteWorkflowStore>,
    original_session: String,
    seen: Arc<std::sync::Mutex<Option<vam_spec::v1::ExecuteTaskRequest>>>,
) -> tokio::task::JoinHandle<()> {
    tokio::spawn(async move {
        // The host listeners are bound again when a restore fails and the session boots cold:
        // a guest registers with each socket it finds, so one that was replaced is dialled again.
        // Keyed by inode and change time: a socket bound again after a failed restore can get
        // the inode number the old one just freed.
        let mut registered: std::collections::HashMap<String, (u64, i64, i64)> =
            std::collections::HashMap::new();
        let mut served = std::collections::HashSet::new();
        // Long enough for a reseed timeout plus the fall-back boot on a loaded runner; the
        // caller aborts the watcher once the resume returns.
        for _ in 0..3000 {
            let sessions = store.load_all_sessions().unwrap_or_default();
            for session in sessions {
                if session.session_id == original_session {
                    continue;
                }
                let sock = format!("/tmp/vam-vsock-{}.socket_52", session.vm_id);
                if let Ok(meta) = std::fs::metadata(&sock) {
                    use std::os::unix::fs::MetadataExt;
                    let identity = (meta.ino(), meta.ctime(), meta.ctime_nsec());
                    if registered.get(&session.vm_id) != Some(&identity) {
                        registered.insert(session.vm_id.clone(), identity);
                        tokio::spawn(register_booting_guest(session.vm_id.clone()));
                    }
                }
                if !served.contains(&session.vm_id) {
                    served.insert(session.vm_id.clone());
                    tokio::spawn(serve_resume_guest(session.vm_id.clone(), seen.clone()));
                }
            }
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
    })
}

#[tokio::test]
async fn test_warm_hitl_decision_resumes_in_place() {
    let _env = HERMETIC_ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let _state = isolate_state();
    let wait = seed_paused_hitl("warm-resume");
    let seen = Arc::new(std::sync::Mutex::new(None));
    let guest = tokio::spawn(serve_resume_guest(wait.vm_id.clone(), seen.clone()));
    let vmm_factory: VmmFactory = Arc::new(|_, _| Box::new(MockVmm::new()));
    let (manager, manager_handle) = spawn_manager(wait.store.clone(), vmm_factory);
    let record = decide_paused(&wait);

    vam_orchestrator::api::resume_after_hitl_decision(manager.clone(), wait.store.clone(), record)
        .await
        .expect("warm resume");

    assert_eq!(wait.store.get_run_state(&wait.run_id).unwrap(), "SUCCEEDED");
    let sessions = wait.store.load_all_sessions().unwrap();
    assert_eq!(sessions.len(), 1, "warm resume must not boot a second VM");
    assert_eq!(sessions[0].session_id, wait.session_id);
    assert!(sessions[0].lifecycle_generation > 1);

    let request = seen.lock().unwrap().clone().expect("resume task");
    let inputs = request.inputs.expect("resume inputs");
    assert_eq!(struct_bool(&inputs, "hitl_resume"), Some(true));
    assert_eq!(
        struct_string(&inputs, "approved_tool").as_deref(),
        Some("jira_create_issue")
    );
    assert!(struct_string(&inputs, "hitl_continuation").is_none());
    let stored = wait
        .store
        .latest_run_checkpoint(&wait.run_id)
        .unwrap()
        .expect("checkpoint");
    assert!(stored
        .bytes
        .windows(wait.marker.len())
        .any(|window| window == wait.marker.as_bytes()));
    assert_eq!(
        struct_string(&inputs, "hitl_continuation_digest").as_deref(),
        Some(stored.digest.as_str())
    );
    assert_eq!(
        struct_string(&inputs, "hitl_continuation_generation").as_deref(),
        Some("1")
    );
    assert_eq!(
        request
            .lease
            .as_ref()
            .map(|lease| lease.lifecycle_generation),
        Some(sessions[0].lifecycle_generation)
    );

    guest.abort();
    drop(manager);
    manager_handle.await.unwrap();
    let _ = std::fs::remove_file(format!("/tmp/vam-vsock-{}.socket", wait.vm_id));
}

/// A second wait of the parked run: a question, pending beside the tool call (its own attempt).
fn add_pending_question(wait: &PausedHitl) -> String {
    use vam_spec::v1::{
        ArtifactRef, Digest, ExecutionLease, ResourceId, TaskOutcome, TaskOutcomeState,
    };
    let label = wait.session_id.trim_start_matches("sess-");
    let approval_id = format!("urn:vam:hitl:local.vam.dev/acme/question-{label}");
    let lease = ExecutionLease {
        run_id: Some(ResourceId {
            urn: wait.run_id.clone(),
        }),
        step_id: "step-q".to_string(),
        attempt_id: Some(ResourceId {
            urn: format!("urn:vam:attempt:local.vam.dev/acme/attempt-q-{label}"),
        }),
        lease_id: Some(ResourceId {
            urn: format!("urn:vam:lease:local.vam.dev/acme/lease-q-{label}"),
        }),
        lifecycle_generation: 1,
        fencing_token: vec![1],
        expires_at: Some(prost_types::Timestamp {
            seconds: 4_102_444_800,
            nanos: 0,
        }),
        idempotency_key: format!("idempotency-q-{label}"),
    };
    let key = AttemptKey {
        run_id: wait.run_id.clone(),
        step_id: "step-q".to_string(),
        attempt_id: lease.attempt_id.as_ref().unwrap().urn.clone(),
    };
    let artifact = ArtifactRef {
        artifact_id: Some(ResourceId {
            urn: format!("urn:vam:artifact:local.vam.dev/acme/checkpoint-q-{label}"),
        }),
        digest: Some(Digest {
            algorithm: 1,
            hex_hash: "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
                .to_string(),
        }),
        media_type: "application/octet-stream".to_string(),
        size_bytes: 1,
        uri: "memory://checkpoint".to_string(),
    };
    wait.store.issue_lease(&lease).unwrap();
    let data =
        serde_json::json!({"question": "Which name should I use?", "choices": ["Ada", "Grace"]});
    let custom = vam_orchestrator::hitl::question_approval("vam.question", &data).unwrap();
    wait.store
        .register_hitl_suspend_custom(
            &key,
            &wait.session_id,
            &ResourceId {
                urn: approval_id.clone(),
            },
            "ask_user",
            &serde_json::json!({"jig": "vam.question", "data": data}).to_string(),
            "digest-question",
            Some(4_102_444_800),
            Some(&custom),
        )
        .unwrap();
    wait.store
        .record_outcome(&TaskOutcome {
            lease: Some(lease),
            state: TaskOutcomeState::Suspended as i32,
            output: None,
            output_artifacts: Vec::new(),
            continuation: Some(artifact.clone()),
            evidence: None,
            observed_usage: None,
            error: None,
        })
        .unwrap();
    wait.store
        .create_approval(
            &key,
            &ResourceId {
                urn: approval_id.clone(),
            },
            &artifact,
            1,
        )
        .unwrap();
    approval_id
}

/// Two decisions on the one parked, kept-alive run (a tool call approved, a question answered)
/// race to resume it. The session runs one task: the resume the first claim owns, which is told
/// both decisions. The lease it runs under is above the parked task's, and the host accepts the
/// task's outcome under it.
#[tokio::test]
async fn test_two_decisions_on_a_warm_session_resume_it_once() {
    let _env = HERMETIC_ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let _state = isolate_state();
    let wait = seed_paused_hitl("warm-twice");
    let question_id = add_pending_question(&wait);
    let seen = Arc::new(std::sync::Mutex::new(None));
    RESUME_TASKS_RUN.store(0, std::sync::atomic::Ordering::SeqCst);
    let guest = tokio::spawn(serve_resume_guest(wait.vm_id.clone(), seen.clone()));
    let vmm_factory: VmmFactory = Arc::new(|_, _| Box::new(MockVmm::new()));
    let (manager, manager_handle) = spawn_manager(wait.store.clone(), vmm_factory);

    let approved = decide_paused(&wait);
    let answered = wait
        .store
        .decide_approval(
            &vam_spec::v1::ResourceId {
                urn: question_id.clone(),
            },
            &vam_spec::v1::ResourceId {
                urn: format!(
                    "urn:vam:token:local.vam.dev/acme/answer-{}",
                    wait.session_id
                ),
            },
            "SUBMITTED",
            "User::\"local\"",
            LOCAL_USER_ID,
            None,
            None,
            None,
            Some(r#"{"answer":"Ada"}"#),
        )
        .expect("answer");
    // Each decision resumes the run, at the same moment.
    let (first, second) = tokio::join!(
        vam_orchestrator::api::resume_after_hitl_decision(
            manager.clone(),
            wait.store.clone(),
            approved,
        ),
        vam_orchestrator::api::resume_after_hitl_decision(
            manager.clone(),
            wait.store.clone(),
            answered,
        ),
    );
    first.expect("first resume");
    second.expect("second resume is a no-op, not a failure");

    assert_eq!(
        RESUME_TASKS_RUN.load(std::sync::atomic::Ordering::SeqCst),
        1,
        "the kept-alive session runs one task for two decisions"
    );
    assert_eq!(wait.store.get_run_state(&wait.run_id).unwrap(), "SUCCEEDED");
    let sessions = wait.store.load_all_sessions().unwrap();
    assert_eq!(sessions.len(), 1, "no second VM");
    // The parked task ran under generation 1; the resume runs under 2, and the host accepted its
    // outcome under that lease (the run succeeded).
    assert_eq!(sessions[0].lifecycle_generation, 2);
    let request = seen.lock().unwrap().clone().expect("resume task");
    assert_eq!(
        request.lease.as_ref().map(|l| l.lifecycle_generation),
        Some(2)
    );
    // The one task is told both decisions: whichever owns the resume, the other is in its inputs.
    let inputs = request.inputs.expect("resume inputs");
    let text = format!("{inputs:?}");
    assert!(
        text.contains("jira_create_issue"),
        "the tool call's decision reaches the task: {text}"
    );
    assert!(
        text.contains("Ada"),
        "the question's answer reaches the task: {text}"
    );
    // Both decisions count as told, and the event says what the resume carried.
    let events = wait.store.read_outbox_for_run(&wait.run_id, 0).unwrap();
    let carried: Vec<_> = events
        .iter()
        .filter(|e| e.event_type == vam_orchestrator::events::TYPE_RESUME_DECISIONS)
        .collect();
    assert_eq!(carried.len(), 1, "one event for the one resume");
    assert!(carried[0].payload.contains(&question_id));
    assert!(carried[0].payload.contains(&wait.approval_id));

    guest.abort();
    drop(manager);
    manager_handle.await.unwrap();
    let _ = std::fs::remove_file(format!("/tmp/vam-vsock-{}.socket", wait.vm_id));
}

#[tokio::test]
async fn test_decision_after_one_day_resumes_on_a_new_vm() {
    let _env = HERMETIC_ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let _state = isolate_state();
    let wait = seed_paused_hitl("cold-24h");
    let shutdown = Arc::new(std::sync::Mutex::new(None));
    let park_guest = tokio::spawn(serve_resume_guest(wait.vm_id.clone(), shutdown));
    let vmm_factory: VmmFactory = Arc::new(|_, _| Box::new(MockVmm::new()));
    let (manager, manager_handle) = spawn_manager(wait.store.clone(), vmm_factory);
    park_after_keep_warm(&wait, &manager).await;
    park_guest.abort();

    let seen = Arc::new(std::sync::Mutex::new(None));
    let watcher = watch_cold_boot(wait.store.clone(), wait.session_id.clone(), seen.clone());
    let record = decide_paused(&wait);
    assert!(
        record.continuation_generation > 1,
        "the decision bumps the continuation generation"
    );

    vam_orchestrator::api::resume_after_hitl_decision(manager.clone(), wait.store.clone(), record)
        .await
        .expect("cold resume");

    assert_eq!(wait.store.get_run_state(&wait.run_id).unwrap(), "SUCCEEDED");
    assert!(
        wait.store
            .workspace_reservation(&wait.workspace_id)
            .unwrap()
            .is_none(),
        "a completed resume releases the park reservation"
    );
    let sessions = wait.store.load_all_sessions().unwrap();
    let resumed = sessions
        .iter()
        .find(|session| session.session_id != wait.session_id)
        .expect("new session");
    assert!(resumed.lifecycle_generation > 1);
    // The resumed session belongs to the run and resolves the run's agent and
    // owner (its brokers read exactly these at boot).
    assert_eq!(
        wait.store
            .find_run_id_for_session(&resumed.session_id)
            .unwrap()
            .as_deref(),
        Some(wait.run_id.as_str())
    );
    assert_eq!(
        wait.store
            .find_agent_urn_for_session(&resumed.session_id)
            .unwrap()
            .as_deref(),
        Some("urn:vam:agent:local.vam.dev/acme/test")
    );
    assert_eq!(
        wait.store
            .session_owner_user_id(&resumed.session_id)
            .unwrap(),
        wait.store.run_owner_user_id(&wait.run_id).unwrap()
    );
    assert_eq!(
        wait.store
            .load_session(&wait.session_id)
            .unwrap()
            .observed_state,
        ObservedState::Terminated
    );
    assert!(
        wait.store
            .has_hitl_grant(&resumed.session_id, "jira_create_issue", &wait.args_digest),
        "the approval grant follows the new VM"
    );

    let request = seen
        .lock()
        .unwrap()
        .clone()
        .expect("resume task on the new VM");
    let inputs = request.inputs.expect("resume inputs");
    assert_eq!(struct_bool(&inputs, "hitl_resume"), Some(true));
    assert_eq!(
        struct_string(&inputs, "approved_tool").as_deref(),
        Some("jira_create_issue")
    );
    assert!(struct_string(&inputs, "hitl_continuation").is_none());
    let stored = wait
        .store
        .latest_run_checkpoint(&wait.run_id)
        .unwrap()
        .expect("host checkpoint");
    assert!(stored
        .bytes
        .windows(wait.marker.len())
        .any(|window| window == wait.marker.as_bytes()));
    assert!(stored
        .bytes
        .windows(wait.run_id.len())
        .any(|window| window == wait.run_id.as_bytes()));
    assert_eq!(
        struct_string(&inputs, "hitl_continuation_digest").as_deref(),
        Some(stored.digest.as_str())
    );
    assert_eq!(
        struct_string(&inputs, "hitl_continuation_generation").as_deref(),
        Some("1")
    );
    assert_eq!(
        request.lease.expect("lease").lifecycle_generation,
        resumed.lifecycle_generation
    );

    watcher.abort();
    drop(manager);
    manager_handle.await.unwrap();
}

/// A session that belongs to a run whose agent cannot be resolved is refused
/// before any VM exists. It never starts under the builtins-only fallback.
#[tokio::test]
async fn test_run_bound_session_without_an_agent_is_refused_before_any_vm() {
    let _env = HERMETIC_ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let _state = isolate_state();
    let store = Arc::new(SqliteWorkflowStore::in_memory().unwrap());
    store
        .persist_run_spec(
            "urn:vam:run:local.vam.dev/acme/run-noagent",
            "{}",
            Some("sess-noagent"),
            "",
            None,
            "User::\"local\"",
        )
        .unwrap();
    let history = Arc::new(std::sync::Mutex::new(Vec::new()));
    let vmm_factory: VmmFactory = {
        let hist = history.clone();
        Arc::new(move |_, _| Box::new(MockVmm::with_shared_history(hist.clone())))
    };
    let (manager, manager_handle) = spawn_manager(store.clone(), vmm_factory);

    let err = manager
        .create_session(
            "sess-noagent".to_string(),
            None,
            "vm-noagent".to_string(),
            "ws-noagent".to_string(),
            "default".to_string(),
            None,
        )
        .await
        .expect_err("a run's session without an agent must be refused");
    assert!(err.to_string().contains("refusing to start"), "{err}");
    assert!(
        history.lock().unwrap().is_empty(),
        "no VM may start for a refused session"
    );
    assert_eq!(
        store.load_session("sess-noagent").unwrap().observed_state,
        ObservedState::Failed
    );

    drop(manager);
    manager_handle.await.unwrap();
}

/// Pause notification (`vam.v1.hitl.paused` plus `on_paused`) leaves the
/// approval listed. A required hook FAIL does not cancel the wait. Warm and
/// cold sessions both stay decidable for the existing resume path.
#[tokio::test]
async fn on_paused_notifies_and_parked_runs_stay_decidable() {
    let _env = HERMETIC_ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let _state = isolate_state();
    use std::time::Duration;
    use vam_orchestrator::hsp::{HspClient, HspEndpoint};
    use vam_orchestrator::hsp_echo::{
        spawn_scripted_hook_unix, ScriptedHookBehavior, ScriptedHookBroker,
    };
    use vam_orchestrator::hsp_hooks::notify_run_paused;
    use vam_orchestrator::hsp_registry::HspRegistry;
    use vam_spec::v1::{
        CapabilityManifest, HookParticipation, HookPhase, RegisterRequest, ToolExport,
    };

    let dir = tempfile::tempdir().unwrap();
    let sock = dir.path().join("on-paused.sock");
    let tool = Arc::new(std::sync::Mutex::new(None));
    let mut broker = ScriptedHookBroker::default().with_on_paused(ScriptedHookBehavior::Fail);
    broker.last_paused_tool = tool.clone();
    let (_path, _handle) = spawn_scripted_hook_unix(sock.clone(), broker).unwrap();

    let manifest = CapabilityManifest {
        broker_id: "pager".to_string(),
        trust_tier: 2,
        hooks: vec![HookParticipation {
            phase: HookPhase::OnPaused as i32,
            required: true,
        }],
        tools: vec![ToolExport {
            tool_name: "echo.ping".to_string(),
            side_effect: 0,
            required_secrets: vec![],
            destination_policy: Default::default(),
            effect: None,
        }],
        ..Default::default()
    };

    async fn admit(
        store: &SqliteWorkflowStore,
        sock: &std::path::Path,
        manifest: &CapabilityManifest,
    ) {
        store.upsert_hsp_broker_approval(manifest).unwrap();
        let mut client = HspClient::connect_with_timeout(
            HspEndpoint::Unix(sock.to_path_buf()),
            Duration::from_secs(2),
        )
        .await
        .unwrap();
        HspRegistry::new(store)
            .register_admitted(
                &mut client,
                RegisterRequest {
                    broker_id: manifest.broker_id.clone(),
                    broker_version: "pb-1.8".to_string(),
                    manifest: Some(manifest.clone()),
                },
            )
            .await
            .unwrap();
    }

    let wait = seed_paused_hitl("notify-warm");
    admit(wait.store.as_ref(), &sock, &manifest).await;
    let noted = notify_run_paused(wait.store.as_ref(), &wait.run_id, &wait.session_id)
        .await
        .unwrap();
    assert!(noted.aborted, "required on_paused FAIL is reported");
    let events = wait.store.read_outbox_for_run(&wait.run_id, 0).unwrap();
    assert!(
        events
            .iter()
            .any(|event| event.event_type == "vam.v1.hitl.paused"),
        "pause still emits vam.v1.hitl.paused"
    );
    assert!(
        events.iter().any(|event| {
            event.event_type == "vam.v1.hsp.hook.failed" && event.payload.contains("on_paused")
        }),
        "on_paused failure is audited, got {events:?}"
    );
    assert_eq!(tool.lock().unwrap().as_deref(), Some("jira_create_issue"));
    assert!(
        wait.store
            .list_published_approvals()
            .unwrap()
            .iter()
            .any(|row| row.run_id == wait.run_id && row.tool_name == "jira_create_issue"),
        "the parked run stays listed for vam approve"
    );
    let record = decide_paused(&wait);
    assert_eq!(record.tool_name, "jira_create_issue");
    assert_eq!(record.session_id, wait.session_id);
    assert_eq!(
        wait.store
            .load_session(&wait.session_id)
            .unwrap()
            .observed_state,
        ObservedState::Running,
        "a warm wait is still in place for resume"
    );

    let cold = seed_paused_hitl("notify-cold");
    admit(cold.store.as_ref(), &sock, &manifest).await;
    let shutdown = Arc::new(std::sync::Mutex::new(None));
    let park_guest = tokio::spawn(serve_resume_guest(cold.vm_id.clone(), shutdown));
    let vmm_factory: VmmFactory = Arc::new(|_, _| Box::new(MockVmm::new()));
    let (manager, manager_handle) = spawn_manager(cold.store.clone(), vmm_factory);
    park_after_keep_warm(&cold, &manager).await;
    park_guest.abort();
    let noted = notify_run_paused(cold.store.as_ref(), &cold.run_id, &cold.session_id)
        .await
        .unwrap();
    assert!(noted.aborted);
    assert_eq!(
        cold.store
            .load_session(&cold.session_id)
            .unwrap()
            .observed_state,
        ObservedState::Terminated,
        "keep-warm park shuts the VM down"
    );
    assert!(
        cold.store
            .list_published_approvals()
            .unwrap()
            .iter()
            .any(|row| row.run_id == cold.run_id),
        "a cold parked run is still listed"
    );
    let record = decide_paused(&cold);
    assert_eq!(record.run_id, cold.run_id);
    assert_eq!(record.session_id, cold.session_id);
    assert!(
        record.continuation_generation > 1,
        "deciding a cold park still bumps the continuation generation"
    );

    drop(manager);
    manager_handle.await.unwrap();
}

#[tokio::test]
async fn test_cold_resume_boot_failure_fails_the_run() {
    let _env = HERMETIC_ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let _state = isolate_state();
    let wait = seed_paused_hitl("boot-fail");
    let shutdown = Arc::new(std::sync::Mutex::new(None));
    let park_guest = tokio::spawn(serve_resume_guest(wait.vm_id.clone(), shutdown));
    let vmm_factory: VmmFactory = Arc::new(|_, _| {
        let mut vmm = MockVmm::new();
        vmm.configure_error = Some("simulated boot failure".to_string());
        Box::new(vmm)
    });
    let (manager, manager_handle) = spawn_manager(wait.store.clone(), vmm_factory);
    park_after_keep_warm(&wait, &manager).await;
    park_guest.abort();

    let record = decide_paused(&wait);
    let error = vam_orchestrator::api::resume_after_hitl_decision(
        manager.clone(),
        wait.store.clone(),
        record,
    )
    .await
    .expect_err("boot must fail");
    let message = error.to_string();
    assert!(
        message.contains("simulated boot failure"),
        "unexpected error: {message}"
    );
    assert_eq!(wait.store.get_run_state(&wait.run_id).unwrap(), "FAILED");
    assert!(
        wait.store
            .workspace_reservation(&wait.workspace_id)
            .unwrap()
            .is_none(),
        "boot failure must not leave the workspace reserved"
    );
    assert!(wait
        .store
        .keep_warm_deadline(&wait.run_id)
        .unwrap()
        .is_none());
    let hung = wait
        .store
        .load_all_sessions()
        .unwrap()
        .into_iter()
        .any(|session| {
            session.workspace_id == wait.workspace_id
                && matches!(
                    session.observed_state,
                    ObservedState::Running | ObservedState::Booting | ObservedState::Paused
                )
        });
    assert!(!hung, "boot failure must not leave a live parked VM");

    drop(manager);
    manager_handle.await.unwrap();
}

/// Pins `pinned.example` at the local echo server and `denied.example` at a
/// public address so the deny is the allowlist, not the protected IP set.
struct Port55Resolver {
    echo: std::net::SocketAddr,
}

impl vam_network::HostResolver for Port55Resolver {
    fn lookup(&self, host: &str, port: u16) -> std::io::Result<Vec<std::net::SocketAddr>> {
        let ip = match host {
            "pinned.example" => self.echo.ip(),
            "denied.example" => std::net::IpAddr::V4(std::net::Ipv4Addr::new(8, 8, 8, 8)),
            _ => {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::NotFound,
                    format!("unresolved {host}"),
                ));
            }
        };
        Ok(vec![std::net::SocketAddr::new(ip, port)])
    }
}

struct ResetEgressOverride;

impl Drop for ResetEgressOverride {
    fn drop(&mut self) {
        vam_orchestrator::brokers::set_egress_test_override(None);
    }
}

fn assert_data_dir_has_no_private_key(root: &std::path::Path) {
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let entries = match std::fs::read_dir(&dir) {
            Ok(entries) => entries,
            Err(_) => continue,
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                stack.push(path);
                continue;
            }
            let bytes = std::fs::read(&path).unwrap_or_default();
            let text = String::from_utf8_lossy(&bytes);
            assert!(
                !text.contains("PRIVATE KEY"),
                "private key material written to {}",
                path.display()
            );
        }
    }
}

async fn read_proxy_head(stream: &mut UnixStream) -> String {
    use tokio::io::AsyncReadExt;
    let mut buf = Vec::new();
    let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(5);
    while !buf.windows(4).any(|window| window == b"\r\n\r\n") {
        if tokio::time::Instant::now() >= deadline {
            panic!(
                "timed out reading proxy response: {}",
                String::from_utf8_lossy(&buf)
            );
        }
        let mut tmp = [0u8; 1024];
        let n = tokio::time::timeout_at(deadline, stream.read(&mut tmp))
            .await
            .expect("proxy response timeout")
            .expect("proxy response read");
        assert!(n > 0, "proxy closed before a response");
        buf.extend_from_slice(&tmp[..n]);
    }
    String::from_utf8_lossy(&buf).into_owned()
}

fn decode_egress_decided(payload: &str) -> vam_spec::v1::EgressDecidedPayload {
    use prost::Message;
    let event: vam_spec::v1::VamCloudEvent =
        vam_spec::encoding::json_to_proto("vam.v1.VamCloudEvent", payload)
            .expect("egress event json");
    let data = event.data.expect("egress event data");
    vam_spec::v1::EgressDecidedPayload::decode(data.value.as_slice()).expect("egress payload")
}

fn pem_fingerprint(pem: &str) -> String {
    use sha2::{Digest, Sha256};
    format!("{:x}", Sha256::digest(pem.as_bytes()))
}

/// E8-1.5: port 55 exists for a mock-guest session, passthrough tunnels bytes,
/// a denied host is 403 with an `egress_decided` DENY on the real port, and
/// two sessions do not share a CA or write the private key.
#[tokio::test]
async fn port_55_passthrough_deny_and_distinct_cas() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;
    use vam_orchestrator::brokers::{set_egress_test_override, EgressTestOverride};
    use vam_orchestrator::secrets::SecretKind;

    let _env = HERMETIC_ENV_LOCK
        .lock()
        .unwrap_or_else(|err| err.into_inner());
    let state = isolate_state();
    let _reset = ResetEgressOverride;

    let echo = TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0))
        .await
        .expect("echo listener");
    let echo_addr = echo.local_addr().expect("echo addr");
    assert_ne!(
        echo_addr.port(),
        443,
        "ephemeral port must stay passthrough"
    );
    tokio::spawn(async move {
        loop {
            let Ok((sock, _)) = echo.accept().await else {
                break;
            };
            tokio::spawn(async move {
                let (mut reader, mut writer) = tokio::io::split(sock);
                let _ = tokio::io::copy(&mut reader, &mut writer).await;
            });
        }
    });

    set_egress_test_override(Some(EgressTestOverride {
        resolver: Arc::new(Port55Resolver { echo: echo_addr }),
        exempt_ip_deny: true,
        allowed_ports: vec![vam_spec::v1::AllowedPortRange {
            from_port: u32::from(echo_addr.port()),
            to_port: u32::from(echo_addr.port()),
            protocol: "tcp".to_string(),
        }],
    }));

    let store = Arc::new(SqliteWorkflowStore::in_memory().unwrap());
    let vault = SecretsVault::for_tests(store.clone());
    vault
        .put_secret(
            "pinned/token",
            "not-a-real-secret",
            SecretKind::Egress,
            &["pinned.example".to_string()],
            None,
        )
        .unwrap();

    let cid_allocator = Arc::new(CidAllocator::default());
    let vmm_factory: VmmFactory = Arc::new(|_vm_id, _guest_cid| Box::new(MockVmm::new()));
    let (manager, cmd_rx) =
        SessionManager::new(store.clone(), cid_allocator.clone(), vmm_factory.clone());
    let (workspace_manager, catalog_cache) = drive9_runtime().expect("drive9");
    let net_pool = Arc::new(NetResourcePool::for_tests());
    let manager_handle = tokio::spawn(run_manager_loop(
        store.clone(),
        vault,
        cid_allocator,
        vmm_factory,
        workspace_manager,
        catalog_cache,
        net_pool,
        cmd_rx,
        vam_telemetry::TelemetryCapture::default(),
    ));

    async fn boot(manager: &SessionManager, session_id: &str, vm_id: &str, workspace_id: &str) {
        let socket = format!("/tmp/vam-vsock-{vm_id}.socket_52");
        let vm = vm_id.to_string();
        tokio::spawn(async move {
            let mut stream = None;
            for _ in 0..100 {
                if let Ok(connected) = UnixStream::connect(&socket).await {
                    stream = Some(connected);
                    break;
                }
                tokio::time::sleep(std::time::Duration::from_millis(20)).await;
            }
            let stream = stream.expect("mock guest failed to connect");
            vam_vsock::run_guest_registration(stream, &vm, 3)
                .await
                .unwrap();
        });
        manager
            .create_session(
                session_id.to_string(),
                None,
                vm_id.to_string(),
                workspace_id.to_string(),
                "profile-1".to_string(),
                None,
            )
            .await
            .unwrap();
    }

    let session_a = "session-e8-a";
    let vm_a = "vm-e8-proxy-a";
    boot(&manager, session_a, vm_a, "ws-e8-a").await;
    let socket_55 = format!("/tmp/vam-vsock-{vm_a}.socket_55");
    assert!(
        std::path::Path::new(&socket_55).exists(),
        "port 55 socket must exist after boot"
    );

    let mut client = UnixStream::connect(&socket_55)
        .await
        .expect("connect port 55");
    let request = format!(
        "CONNECT pinned.example:{} HTTP/1.1\r\nHost: pinned.example:{}\r\n\r\n",
        echo_addr.port(),
        echo_addr.port()
    );
    client.write_all(request.as_bytes()).await.unwrap();
    let established = read_proxy_head(&mut client).await;
    assert!(
        established.starts_with("HTTP/1.1 200"),
        "passthrough CONNECT should tunnel, got {established}"
    );
    client.write_all(b"ping-e8").await.unwrap();
    let mut echoed = [0u8; 7];
    tokio::time::timeout(
        std::time::Duration::from_secs(5),
        client.read_exact(&mut echoed),
    )
    .await
    .expect("echo timeout")
    .expect("echo read");
    assert_eq!(&echoed, b"ping-e8");
    drop(client);

    let mut denied = UnixStream::connect(&socket_55).await.expect("deny connect");
    let deny_request = format!(
        "CONNECT denied.example:{} HTTP/1.1\r\nHost: denied.example:{}\r\n\r\n",
        echo_addr.port(),
        echo_addr.port()
    );
    denied.write_all(deny_request.as_bytes()).await.unwrap();
    let denied_head = read_proxy_head(&mut denied).await;
    assert!(
        denied_head.starts_with("HTTP/1.1 403"),
        "denied host must be 403, got {denied_head}"
    );
    drop(denied);

    let events = store.read_outbox(0).unwrap();
    let denies: Vec<_> = events
        .iter()
        .filter(|event| {
            event.run_id == session_a
                && event.event_type == vam_orchestrator::events::TYPE_EGRESS_DECIDED
        })
        .map(|event| decode_egress_decided(&event.payload))
        .filter(|event| event.disposition == "DENY")
        .collect();
    assert!(
        denies.iter().any(|event| {
            event.domain == "denied.example" && event.port == u32::from(echo_addr.port())
        }),
        "DENY event must carry the real port, got {denies:?}"
    );

    let pem_a = store.session_ca_pem(session_a).expect("session A CA");
    assert!(!pem_a.contains("PRIVATE KEY"));
    assert!(pem_a.contains("BEGIN CERTIFICATE"));
    assert_data_dir_has_no_private_key(state.path());

    // MockVmm reports one pid, and sessions.vmm_pid is unique, so the second
    // session starts after the first has released that pid.
    manager
        .terminate_session(session_a.to_string())
        .await
        .unwrap();
    assert!(
        !std::path::Path::new(&socket_55).exists(),
        "port 55 socket must be removed on teardown"
    );
    assert!(store.session_ca_pem(session_a).is_none());

    let session_b = "session-e8-b";
    let vm_b = "vm-e8-proxy-b";
    boot(&manager, session_b, vm_b, "ws-e8-b").await;
    let pem_b = store.session_ca_pem(session_b).expect("session B CA");
    assert!(!pem_b.contains("PRIVATE KEY"));
    assert_ne!(pem_a, pem_b);
    assert_ne!(pem_fingerprint(&pem_a), pem_fingerprint(&pem_b));
    assert_data_dir_has_no_private_key(state.path());

    manager
        .terminate_session(session_b.to_string())
        .await
        .unwrap();
    assert!(!std::path::Path::new(&format!("/tmp/vam-vsock-{vm_b}.socket_55")).exists());
    assert!(store.session_ca_pem(session_b).is_none());

    drop(manager);
    manager_handle.await.unwrap();
}

fn budget_http_app(store: Arc<SqliteWorkflowStore>) -> axum::Router {
    let vault = SecretsVault::for_tests(store.clone());
    let cid_allocator = Arc::new(CidAllocator::default());
    let vmm_factory: VmmFactory = Arc::new(|_vm_id, _guest_cid| Box::new(MockVmm::new()));
    let (manager, _cmd_rx) = SessionManager::new(store.clone(), cid_allocator, vmm_factory);
    api::router(AppState {
        store,
        vault,
        manager,
        pdp: Arc::new(ControlPlanePdp::new().expect("pdp")),
        listen_addr: "127.0.0.1:0".to_string(),
        draining: Arc::new(AtomicBool::new(false)),
        ready: Arc::new(AtomicBool::new(true)),
        e2e_mock_scripts: false,
    })
}

fn budget_store() -> (Arc<SqliteWorkflowStore>, String) {
    let store = Arc::new(SqliteWorkflowStore::in_memory().expect("store"));
    store.initialize_catalog_schema().expect("catalog schema");
    let secret = mint_api_key_secret();
    let scopes: Vec<String> = BOOTSTRAP_SCOPES
        .iter()
        .map(|scope| (*scope).to_string())
        .collect();
    store
        .create_api_key("test-key", "test", &secret, "User::\"tester\"", &scopes)
        .expect("api key");
    (store, secret)
}

fn budget_agent(
    urn: &str,
    policy: Option<vam_spec::v1::ReasoningPolicy>,
) -> vam_spec::v1::AgentSpec {
    use vam_spec::v1::agent_spec::InstructionSource;
    vam_spec::v1::AgentSpec {
        resource_id: Some(vam_spec::v1::ResourceId {
            urn: urn.to_string(),
        }),
        display_name: "Budget Agent".to_string(),
        role: "assistant".to_string(),
        instruction_source: Some(InstructionSource::SystemInstructions(
            "Do the task.".to_string(),
        )),
        reasoning_policy: policy,
        allow_any_playbook: true,
        ..Default::default()
    }
}

fn reasoning_policy(iterations: i32, timeout_secs: Option<i64>) -> vam_spec::v1::ReasoningPolicy {
    vam_spec::v1::ReasoningPolicy {
        max_iterations: iterations,
        step_timeout: timeout_secs.map(|seconds| prost_types::Duration { seconds, nanos: 0 }),
        termination: 0,
    }
}

fn strict_budget_playbook() -> vam_spec::v1::PlaybookSpec {
    use prost_types::value::Kind;
    use prost_types::{ListValue, Struct, Value};

    fn text(value: &str) -> Value {
        Value {
            kind: Some(Kind::StringValue(value.to_string())),
        }
    }
    fn object(fields: Vec<(&str, Value)>) -> Value {
        Value {
            kind: Some(Kind::StructValue(Struct {
                fields: fields
                    .into_iter()
                    .map(|(key, value)| (key.to_string(), value))
                    .collect(),
            })),
        }
    }

    vam_spec::v1::PlaybookSpec {
        activation: Some(vam_spec::v1::PlaybookActivation::asking(
            "Use when the request matches this test playbook.",
        )),
        resource_id: Some(vam_spec::v1::ResourceId {
            urn: "urn:vam:playbook:local.vam.dev/acme/budget-strict".to_string(),
        }),
        display_name: "Strict".to_string(),
        description: "Playbook with a strict input schema".to_string(),
        input_schema: Some(Struct {
            fields: [
                ("type".to_string(), text("object")),
                (
                    "additionalProperties".to_string(),
                    Value {
                        kind: Some(Kind::BoolValue(false)),
                    },
                ),
                (
                    "required".to_string(),
                    Value {
                        kind: Some(Kind::ListValue(ListValue {
                            values: vec![text("invoice_url")],
                        })),
                    },
                ),
                (
                    "properties".to_string(),
                    object(vec![(
                        "invoice_url",
                        object(vec![("type", text("string"))]),
                    )]),
                ),
            ]
            .into_iter()
            .collect(),
        }),
        steps: vec![vam_spec::v1::PlaybookStep {
            id: "s1".to_string(),
            description: "step".to_string(),
            instruction: "Do the step.".to_string(),
            mode: vam_spec::v1::StepMode::Agentic as i32,
            ..Default::default()
        }],
        ..Default::default()
    }
}

fn stored_budgets(store: &SqliteWorkflowStore, run_id: &str) -> (String, String, i64) {
    let (spec_json, _, _) = store.get_run_spec_context(run_id).expect("spec row");
    let spec: vam_spec::v1::RunSpec = vam_spec::encoding::json_to_proto(
        "vam.v1.RunSpec",
        spec_json.as_deref().expect("spec json"),
    )
    .unwrap_or_else(|err| panic!("decode {run_id}: {err}"));
    let inputs = spec.inputs.expect("inputs");
    let iterations = match inputs
        .fields
        .get("max_iterations")
        .and_then(|value| value.kind.as_ref())
    {
        Some(prost_types::value::Kind::StringValue(text)) => text.clone(),
        other => panic!("max_iterations string on {run_id}, got {other:?}"),
    };
    let step = match inputs
        .fields
        .get("step_timeout_secs")
        .and_then(|value| value.kind.as_ref())
    {
        Some(prost_types::value::Kind::StringValue(text)) => text.clone(),
        other => panic!("step_timeout_secs string on {run_id}, got {other:?}"),
    };
    (
        iterations,
        step,
        spec.max_duration.expect("max_duration").seconds,
    )
}

async fn post_budget_run(
    store: &Arc<SqliteWorkflowStore>,
    app: &axum::Router,
    secret: &str,
    body: &serde_json::Value,
) -> String {
    // Each run is on a Space of its own (a label names none), made here and named by id.
    let mut body = body.clone();
    let label = body["spec"]["workspaceRefUri"]
        .as_str()
        .unwrap_or("volume://budget")
        .trim_start_matches("volume://")
        .to_string();
    let space = store
        .create_space(LOCAL_USER_ID, None, &label, "run", None)
        .expect("space");
    body["spec"]["spaceId"] = serde_json::json!(space.space_id);
    let body = &body;
    let idem = body["spec"]["idempotencyKey"]
        .as_str()
        .expect("idempotency key");
    let response = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/v1/runs")
                .header("authorization", format!("Bearer {secret}"))
                .header("Idempotency-Key", idem)
                .header("content-type", "application/json")
                .body(Body::from(body.to_string()))
                .unwrap(),
        )
        .await
        .expect("create run");
    let status = response.status();
    let text = String::from_utf8(
        axum::body::to_bytes(response.into_body(), usize::MAX)
            .await
            .expect("body")
            .to_vec(),
    )
    .expect("utf-8");
    assert!(status.is_success(), "{status} {text}");
    body["spec"]["runId"]["urn"]
        .as_str()
        .expect("run id")
        .to_string()
}

fn catalog_run_body(
    run_id: &str,
    workspace: &str,
    agent_urn: &str,
    inputs: serde_json::Value,
) -> serde_json::Value {
    serde_json::json!({
        "spec": {
            "runId": {"urn": run_id},
            "agentRef": {"resourceId": {"urn": agent_urn}},
            "inputs": inputs,
            "workspaceRefUri": format!("volume://{workspace}"),
            "idempotencyKey": workspace
        }
    })
}

/// create_run stores the same resolved budgets for every run kind.
#[tokio::test]
async fn create_run_stores_default_budgets_for_every_run_kind() {
    let _env = HERMETIC_ENV_LOCK
        .lock()
        .unwrap_or_else(|err| err.into_inner());
    let _state = isolate_state();
    let (store, secret) = budget_store();
    let agent_urn = "urn:vam:agent:local.vam.dev/acme/budget-default";
    store
        .put_agent_with_owner(&budget_agent(agent_urn, None), LOCAL_USER_ID)
        .expect("publish agent");
    store
        .put_playbook_with_owner(&strict_budget_playbook(), LOCAL_USER_ID)
        .expect("publish playbook");
    let app = budget_http_app(store.clone());

    let plain = post_budget_run(
        &store,
        &app,
        &secret,
        &catalog_run_body(
            "urn:vam:run:local.vam.dev/acme/budget-plain",
            "budget-plain",
            agent_urn,
            serde_json::json!({"prompt": "hello"}),
        ),
    )
    .await;
    let mut playbook = catalog_run_body(
        "urn:vam:run:local.vam.dev/acme/budget-playbook",
        "budget-playbook",
        agent_urn,
        serde_json::json!({
            "prompt": "hello",
            "invoice_url": "https://example.com/invoice.pdf"
        }),
    );
    playbook["spec"]["playbookRef"] = serde_json::json!({
        "resourceId": {"urn": "urn:vam:playbook:local.vam.dev/acme/budget-strict"}
    });
    let playbook_run = post_budget_run(&store, &app, &secret, &playbook).await;
    // A saved draft agent run by reference (the run route takes no inline agent).
    let draft_urn = "urn:vam:agent:local.vam.dev/acme/budget-inline";
    store
        .publish_agent_draft_with_owner(&budget_agent(draft_urn, None), LOCAL_USER_ID)
        .expect("save draft agent");
    let inline = serde_json::json!({
        "spec": {
            "runId": {"urn": "urn:vam:run:local.vam.dev/acme/budget-inline"},
            "agentRef": {
                "resourceId": {"urn": draft_urn},
                "version": {"major": 1, "minor": 0, "patch": 0, "prerelease": "draft"}
            },
            "inputs": {"prompt": "hello"},
            "workspaceRefUri": "volume://budget-inline",
            "idempotencyKey": "budget-inline"
        }
    });
    let inline_run = post_budget_run(&store, &app, &secret, &inline).await;

    for run_id in [plain, playbook_run, inline_run] {
        assert_eq!(
            stored_budgets(&store, &run_id),
            ("50".to_string(), "300".to_string(), 1_800),
            "{run_id}"
        );
    }
}

/// Agent policy, the hard cap, a lowering caller, and maxDuration.
#[tokio::test]
async fn create_run_applies_agent_policy_caller_cap_and_duration() {
    let _env = HERMETIC_ENV_LOCK
        .lock()
        .unwrap_or_else(|err| err.into_inner());
    let _state = isolate_state();
    let (store, secret) = budget_store();
    let default_urn = "urn:vam:agent:local.vam.dev/acme/budget-default";
    let eight_urn = "urn:vam:agent:local.vam.dev/acme/budget-eight";
    let cap_urn = "urn:vam:agent:local.vam.dev/acme/budget-cap";
    store
        .put_agent_with_owner(&budget_agent(default_urn, None), LOCAL_USER_ID)
        .expect("default agent");
    store
        .put_agent_with_owner(
            &budget_agent(eight_urn, Some(reasoning_policy(8, Some(60)))),
            LOCAL_USER_ID,
        )
        .expect("policy agent");
    store
        .put_agent_with_owner(
            &budget_agent(cap_urn, Some(reasoning_policy(500, None))),
            LOCAL_USER_ID,
        )
        .expect("capped agent");
    let app = budget_http_app(store.clone());

    let policy_run = post_budget_run(
        &store,
        &app,
        &secret,
        &catalog_run_body(
            "urn:vam:run:local.vam.dev/acme/budget-policy",
            "budget-policy",
            eight_urn,
            serde_json::json!({"prompt": "hello"}),
        ),
    )
    .await;
    assert_eq!(
        stored_budgets(&store, &policy_run),
        ("8".to_string(), "60".to_string(), 1_800)
    );

    let capped_run = post_budget_run(
        &store,
        &app,
        &secret,
        &catalog_run_body(
            "urn:vam:run:local.vam.dev/acme/budget-capped",
            "budget-capped",
            cap_urn,
            serde_json::json!({"prompt": "hello"}),
        ),
    )
    .await;
    assert_eq!(
        stored_budgets(&store, &capped_run),
        ("200".to_string(), "300".to_string(), 1_800)
    );

    let lowered = post_budget_run(
        &store,
        &app,
        &secret,
        &catalog_run_body(
            "urn:vam:run:local.vam.dev/acme/budget-lower",
            "budget-lower",
            default_urn,
            serde_json::json!({"prompt": "hello", "max_iterations": "15"}),
        ),
    )
    .await;
    assert_eq!(stored_budgets(&store, &lowered).0, "15");

    let raised = post_budget_run(
        &store,
        &app,
        &secret,
        &catalog_run_body(
            "urn:vam:run:local.vam.dev/acme/budget-raise",
            "budget-raise",
            default_urn,
            serde_json::json!({"prompt": "hello", "max_iterations": "99"}),
        ),
    )
    .await;
    assert_eq!(stored_budgets(&store, &raised).0, "50");

    let mut kept = catalog_run_body(
        "urn:vam:run:local.vam.dev/acme/budget-duration",
        "budget-duration",
        default_urn,
        serde_json::json!({"prompt": "hello"}),
    );
    kept["spec"]["maxDuration"] = serde_json::json!("600s");
    let duration_run = post_budget_run(&store, &app, &secret, &kept).await;
    assert_eq!(stored_budgets(&store, &duration_run).2, 600);
}

/// AR-3.10: vamd restarts while a question is pending on a cold-parked run. The
/// owner then answers: a wrong answer is refused and the question stays open, a
/// valid one resumes the task on a new VM with the answer as `ask_user`'s result.
#[tokio::test]
async fn a_question_pending_across_a_vamd_restart_resumes_with_the_answer() {
    let _env = HERMETIC_ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let state = isolate_state();
    let db_path = state.path().join("question-restart.db");
    let first = Arc::new(SqliteWorkflowStore::open(&db_path).expect("open"));
    let wait = seed_paused_question("question-restart", first.clone());

    // The run parks cold (the keep-warm window closed), then vamd goes away.
    let park_seen = Arc::new(std::sync::Mutex::new(None));
    let park_guest = tokio::spawn(serve_resume_guest(wait.vm_id.clone(), park_seen));
    let vmm_factory: VmmFactory = Arc::new(|_, _| Box::new(MockVmm::new()));
    let (manager, manager_handle) = spawn_manager(wait.store.clone(), vmm_factory.clone());
    park_after_keep_warm(&wait, &manager).await;
    park_guest.abort();
    drop(manager);
    manager_handle.await.unwrap();
    drop(wait);
    drop(first);

    // vamd restarts: a new store on the same file, a new manager.
    let store = Arc::new(SqliteWorkflowStore::open(&db_path).expect("reopen after restart"));
    let wait = PausedHitl {
        store: store.clone(),
        session_id: "sess-question-restart".to_string(),
        vm_id: "vm-question-restart".to_string(),
        workspace_id: "ws-question-restart".to_string(),
        run_id: "urn:vam:run:local.vam.dev/acme/run-question-restart".to_string(),
        approval_id: "urn:vam:hitl:local.vam.dev/acme/approval-question-restart".to_string(),
        marker: "checkpoint-question-restart".to_string(),
        args_digest: "digest-question-restart".to_string(),
    };
    let (manager, manager_handle) = spawn_manager(store.clone(), vmm_factory);
    assert_eq!(store.get_run_state(&wait.run_id).unwrap(), "PAUSED");
    assert_eq!(
        store.pending_approval_kind(&wait.run_id).as_deref(),
        Some("question"),
        "the question survived the restart"
    );

    let decide = |response: Option<&str>| {
        store.decide_approval(
            &vam_spec::v1::ResourceId {
                urn: wait.approval_id.clone(),
            },
            &vam_spec::v1::ResourceId {
                urn: "urn:vam:token:local.vam.dev/acme/token-question".to_string(),
            },
            "SUBMITTED",
            "User::\"local\"",
            vam_orchestrator::LOCAL_USER_ID,
            None,
            None,
            None,
            response,
        )
    };
    // Not one of the offered choices, and too large: both refused, still pending.
    assert!(decide(Some(r#"{"answer":"Linus"}"#)).is_err());
    let huge = format!(r#"{{"answer":"{}"}}"#, "x".repeat(20 * 1024));
    assert!(decide(Some(&huge)).is_err());
    assert!(store
        .get_approval(&wait.approval_id)
        .unwrap()
        .decision
        .is_none());
    assert_eq!(store.get_run_state(&wait.run_id).unwrap(), "PAUSED");

    let seen = Arc::new(std::sync::Mutex::new(None));
    let watcher = watch_cold_boot(store.clone(), wait.session_id.clone(), seen.clone());
    let record = decide(Some(r#"{"answer":"Ada"}"#)).expect("valid answer");
    // The entry claims the parked run itself (decide_as claims before it spawns the resume).
    vam_orchestrator::api::resume_after_hitl_decision(manager.clone(), store.clone(), record)
        .await
        .expect("cold resume after a restart");

    assert_eq!(store.get_run_state(&wait.run_id).unwrap(), "SUCCEEDED");
    let request = seen
        .lock()
        .unwrap()
        .clone()
        .expect("resume task on the new VM");
    let inputs = request.inputs.expect("resume inputs");
    assert_eq!(struct_bool(&inputs, "hitl_resume"), Some(true));
    assert_eq!(
        struct_string(&inputs, "approved_tool").as_deref(),
        Some("ask_user")
    );
    let answer = match inputs
        .fields
        .get("hitl_answer")
        .and_then(|v| v.kind.as_ref())
    {
        Some(prost_types::value::Kind::StructValue(answer)) => answer.clone(),
        other => panic!("hitl_answer missing: {other:?}"),
    };
    assert_eq!(struct_string(&answer, "answer").as_deref(), Some("Ada"));
    // No grant follows the answer to the new VM.
    let resumed = store
        .load_all_sessions()
        .unwrap()
        .into_iter()
        .find(|s| s.session_id != wait.session_id)
        .expect("new session");
    assert!(!store.has_hitl_grant(&resumed.session_id, "ask_user", &wait.args_digest));

    watcher.abort();
    drop(manager);
    manager_handle.await.unwrap();
}

// ---- suspend at park (SU1, SU-R1, R2, R4, R5, R14) ----

const SUSPEND_MARKER: &[u8] = b"GUEST-RAM-MARKER-7f3a9c-0123456789";
const SUSPEND_DISK: &[u8] = b"the session's own data disk image";
const SUSPEND_STATE: &[u8] = b"VM-STATE-MARKER-5d1e82-0123456789";

/// A parked run, its VM (mock), its disk image and a keep-warm window that has ended.
struct SuspendRig {
    _state: tempfile::TempDir,
    wait: PausedHitl,
    drive9: std::path::PathBuf,
    layout: vam_storage::Drive9Layout,
    manager: SessionManager,
    handle: tokio::task::JoinHandle<()>,
    history: Arc<std::sync::Mutex<Vec<String>>>,
    memory: Vec<u8>,
}

const SUSPEND_KEY: [u8; 32] = [7u8; 32];

fn suspend_config(
    enabled: bool,
    ttl_secs: i64,
    max_bytes: u64,
) -> vam_orchestrator::suspend::ParkConfig {
    vam_orchestrator::suspend::ParkConfig {
        settings: vam_orchestrator::suspend::Settings {
            enabled,
            between_runs: false,
            ttl_secs,
            max_bytes,
        },
        master_key: SUSPEND_KEY,
    }
}

fn suspend_rig(
    wait: PausedHitl,
    state: tempfile::TempDir,
    snapshot_error: Option<&str>,
) -> SuspendRig {
    suspend_rig_with(wait, state, snapshot_error, None)
}

/// [`suspend_rig`], and a VMM whose `load_snapshot` fails with `load_error`.
fn suspend_rig_with(
    wait: PausedHitl,
    state: tempfile::TempDir,
    snapshot_error: Option<&str>,
    load_error: Option<&str>,
) -> SuspendRig {
    suspend_rig_full(wait, state, snapshot_error, load_error, 0)
}

/// [`suspend_rig_with`], and VMMs still there after their shutdown: the first
/// `unconfirmed_stops` shutdowns leave the process looking alive (`usize::MAX`: every one).
fn suspend_rig_full(
    wait: PausedHitl,
    state: tempfile::TempDir,
    snapshot_error: Option<&str>,
    load_error: Option<&str>,
    unconfirmed_stops: usize,
) -> SuspendRig {
    let drive9 = state.path().join("drive9");
    // The golden key hashes the kernel and rootfs the node would boot.
    let kernel = state.path().join("vmlinux");
    let rootfs = state.path().join("rootfs.ext4");
    std::fs::write(&kernel, b"kernel").unwrap();
    std::fs::write(&rootfs, b"rootfs").unwrap();
    std::env::set_var("VAM_KERNEL_PATH", &kernel);
    std::env::set_var("VAM_ROOTFS_PATH", &rootfs);

    let workspace = drive9.join("workspaces").join(&wait.workspace_id);
    std::fs::create_dir_all(&workspace).unwrap();
    std::fs::write(workspace.join("write.lock"), &wait.session_id).unwrap();
    std::fs::write(workspace.join("HEAD"), "head-before-park").unwrap();
    let layout = vam_storage::Drive9Layout::new(drive9.clone());
    let image = layout.session_image_path(&wait.session_id);
    std::fs::create_dir_all(image.parent().unwrap()).unwrap();
    std::fs::write(&image, SUSPEND_DISK).unwrap();
    wait.store
        .schedule_keep_warm(&wait.run_id, unix_now() - 10)
        .unwrap();

    let mut memory = Vec::new();
    while memory.len() < 4096 {
        memory.extend_from_slice(SUSPEND_MARKER);
    }
    let history: Arc<std::sync::Mutex<Vec<String>>> = Default::default();
    let (shared, ram, failure, load_failure) = (
        history.clone(),
        memory.clone(),
        snapshot_error.map(str::to_string),
        load_error.map(str::to_string),
    );
    let vmm_factory: VmmFactory = Arc::new(move |_vm_id, _guest_cid| {
        let mut vmm = MockVmm::with_shared_history(shared.clone());
        vmm.snapshot_files = Some((ram.clone(), SUSPEND_STATE.to_vec()));
        vmm.snapshot_error = failure.clone();
        vmm.load_snapshot_error = load_failure.clone();
        // A handle is made just before the shutdown it does: the shutdowns already recorded
        // tell which one this is.
        let stops_before = shared
            .lock()
            .unwrap()
            .iter()
            .filter(|a| *a == "shutdown")
            .count();
        vmm.alive_after_shutdown = stops_before < unconfirmed_stops;
        Box::new(vmm)
    });
    let (manager, handle) = spawn_manager(wait.store.clone(), vmm_factory);
    SuspendRig {
        _state: state,
        wait,
        drive9,
        layout,
        manager,
        handle,
        history,
        memory,
    }
}

impl SuspendRig {
    async fn sweep(&self, park: Option<&vam_orchestrator::suspend::ParkConfig>) -> usize {
        vam_orchestrator::manager::sweep_keep_warm_with(
            self.wait.store.as_ref(),
            &self.manager,
            &self.layout,
            park,
        )
        .await
        .unwrap()
    }

    fn history(&self) -> Vec<String> {
        self.history.lock().unwrap().clone()
    }

    fn suspend_folders(&self) -> Vec<std::path::PathBuf> {
        match std::fs::read_dir(self.drive9.join("suspend")) {
            Ok(entries) => entries.map(|e| e.unwrap().path()).collect(),
            Err(_) => Vec::new(),
        }
    }

    /// The run parked as it does with suspend off: VM shut down, workspace reserved, and
    /// nothing of a snapshot is left.
    fn assert_parked_the_old_way(&self, parked: usize) {
        let store = &self.wait.store;
        assert_eq!(parked, 1);
        assert_eq!(
            store
                .load_session(&self.wait.session_id)
                .unwrap()
                .observed_state,
            ObservedState::Terminated
        );
        assert_eq!(
            store
                .workspace_reservation(&self.wait.workspace_id)
                .unwrap()
                .expect("workspace stays reserved")
                .run_id,
            self.wait.run_id
        );
        assert!(store
            .keep_warm_deadline(&self.wait.run_id)
            .unwrap()
            .is_none());
        assert_eq!(
            vam_orchestrator::suspend::get(store, &self.wait.run_id).unwrap(),
            None,
            "no run_suspend row"
        );
        assert!(
            self.suspend_folders().is_empty(),
            "no snapshot folder: {:?}",
            self.suspend_folders()
        );
        let history = self.history();
        assert!(
            history.iter().any(|a| a == "shutdown"),
            "the old park shuts the VM down: {history:?}"
        );
    }

    async fn finish(self) {
        drop(self.manager);
        self.handle.await.unwrap();
    }
}

#[tokio::test]
async fn suspend_off_parks_as_today() {
    let _env = HERMETIC_ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let state = isolate_state();
    // `VAMD_SUSPEND` unset or 0: no snapshot, whichever way the sweep is called.
    let plain = suspend_rig(seed_paused_hitl("suspend-off-plain"), state, None);
    let parked = vam_orchestrator::manager::sweep_keep_warm(
        plain.wait.store.as_ref(),
        &plain.manager,
        &plain.layout,
    )
    .await
    .unwrap();
    plain.assert_parked_the_old_way(parked);
    assert!(
        !plain
            .history()
            .iter()
            .any(|a| a.starts_with("create_snapshot")),
        "{:?}",
        plain.history()
    );
    assert!(!plain.drive9.join("suspend").exists());
    plain.finish().await;

    let state = isolate_state();
    let switched_off = suspend_config(false, 86_400, u64::MAX);
    let off = suspend_rig(seed_paused_hitl("suspend-off-config"), state, None);
    let parked = off.sweep(Some(&switched_off)).await;
    off.assert_parked_the_old_way(parked);
    assert!(
        !off.history()
            .iter()
            .any(|a| a == "pause" || a.starts_with("create_snapshot")),
        "{:?}",
        off.history()
    );
    assert!(!off.drive9.join("suspend").exists());
    off.finish().await;
}

#[tokio::test]
async fn keep_warm_end_writes_a_snapshot() {
    use vam_orchestrator::suspend;
    let _env = HERMETIC_ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let state = isolate_state();
    let rig = suspend_rig(seed_paused_hitl("suspend-on"), state, None);
    let store = rig.wait.store.clone();
    let run = rig.wait.run_id.clone();
    let before = unix_now();
    let parked = rig
        .sweep(Some(&suspend_config(true, 86_400, u64::MAX)))
        .await;
    assert_eq!(parked, 1);

    // Order: pause, then create_snapshot, then the VMM is killed; never a resume.
    let history = rig.history();
    let at = |what: &str| history.iter().position(|a| a.starts_with(what));
    let (pause, snapshot, kill) = (at("pause"), at("create_snapshot"), at("shutdown"));
    assert!(
        pause.is_some() && snapshot.is_some() && kill.is_some(),
        "{history:?}"
    );
    assert!(pause < snapshot && snapshot < kill, "{history:?}");
    assert!(at("resume").is_none(), "{history:?}");
    assert_eq!(
        history
            .iter()
            .filter(|a| a.starts_with("create_snapshot"))
            .count(),
        1,
        "{history:?}"
    );

    // The row.
    let row = suspend::get(&store, &run)
        .unwrap()
        .expect("a run_suspend row");
    assert_eq!(row.state, suspend::State::Suspended);
    let rootfs = vam_orchestrator::golden::resolve_rootfs_path();
    assert_eq!(
        row.golden_key,
        vam_orchestrator::golden::golden_key_for(
            &rootfs,
            vam_orchestrator::golden::GOLDEN_VCPU,
            vam_orchestrator::golden::GOLDEN_MEM_MIB
        )
        .unwrap()
    );
    assert_eq!(row.workspace_head, "head-before-park");
    assert_eq!(row.vm_size, "2x512");
    let dir = suspend::snapshot_dir(&rig.drive9, &run);
    assert_eq!(row.dir, dir.to_string_lossy());
    assert_eq!(row.bytes as u64, suspend::dir_bytes(&dir).unwrap());
    assert!(row.bytes > 0);
    // min(park time + TTL, reservation expiry): the TTL is sooner than the approval's expiry.
    assert!(
        (before + 86_400..=unix_now() + 86_400).contains(&row.expires_at),
        "{}",
        row.expires_at
    );

    // The files: state, memory and the session's own disk, all sealed; no plaintext (SU-R16).
    assert!(
        !rig.layout.session_image_path(&rig.wait.session_id).exists(),
        "the image moved, it was not copied"
    );
    assert_eq!(
        sealed_names(&dir),
        vec![
            suspend::DISK_ENC_FILE.to_string(),
            suspend::MEMORY_ENC_FILE.to_string(),
            suspend::STATE_ENC_FILE.to_string(),
        ],
        "only the sealed files are left"
    );
    let round_trip = rig.drive9.join("round-trip");
    for (role, expected) in [
        (suspend::FileRole::Memory, rig.memory.as_slice()),
        (suspend::FileRole::State, SUSPEND_STATE),
        (suspend::FileRole::Disk, SUSPEND_DISK),
    ] {
        suspend::decrypt_snapshot_file(
            &SUSPEND_KEY,
            &run,
            role,
            &dir.join(role.sealed_name()),
            &round_trip,
        )
        .unwrap();
        assert_eq!(std::fs::read(&round_trip).unwrap(), expected, "{role:?}");
        std::fs::remove_file(&round_trip).unwrap();
    }

    // The run is parked as today: VM gone, lock released, workspace reserved.
    assert_eq!(
        store
            .load_session(&rig.wait.session_id)
            .unwrap()
            .observed_state,
        ObservedState::Terminated
    );
    assert_eq!(
        vam_storage::read_workspace_lock_holder(&rig.layout, &rig.wait.workspace_id).unwrap(),
        None
    );
    let reservation = store
        .workspace_reservation(&rig.wait.workspace_id)
        .unwrap()
        .expect("workspace reserved");
    assert_eq!(reservation.run_id, run);
    assert!(store.keep_warm_deadline(&run).unwrap().is_none());

    // One snapshot per run: a second write is refused and leaves the one folder.
    let again = suspend::begin_write(
        &store,
        &rig.drive9,
        &suspend::NewSnapshot {
            run_id: &run,
            between_runs: None,
            golden_key: "k",
            workspace_head: "h",
            vm_size: "2x512",
            expires_at: unix_now() + 60,
        },
        unix_now(),
    );
    assert!(again.is_err());
    assert_eq!(rig.suspend_folders(), vec![dir.clone()]);
    assert_eq!(
        suspend::get(&store, &run).unwrap().unwrap().state,
        suspend::State::Suspended
    );
    // A second pass finds nothing to park.
    assert_eq!(
        rig.sweep(Some(&suspend_config(true, 86_400, u64::MAX)))
            .await,
        0
    );
    assert_eq!(rig.suspend_folders(), vec![dir]);
    rig.finish().await;
}

/// SU-R27: a session restored from a golden snapshot with tracking on parks as a `Diff` against
/// that golden key (recorded on the row); a cold-booted one parks `Full`, with no base.
#[tokio::test]
async fn a_golden_session_parks_as_a_diff() {
    use vam_orchestrator::suspend;
    let _env = HERMETIC_ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());

    // Restored from golden with tracking on: a diff.
    let state = isolate_state();
    let rig = suspend_rig(seed_paused_hitl("suspend-diff"), state, None);
    let store = rig.wait.store.clone();
    let run = rig.wait.run_id.clone();
    store.note_dirty_tracking(&rig.wait.session_id, "golden-key-of-the-load");
    let parked = rig
        .sweep(Some(&suspend_config(true, 86_400, u64::MAX)))
        .await;
    assert_eq!(parked, 1);
    let history = rig.history();
    assert_eq!(
        history
            .iter()
            .filter(|a| a.starts_with("create_snapshot:"))
            .count(),
        1,
        "{history:?}"
    );
    assert!(
        history.iter().any(|a| a == "create_snapshot_diff"),
        "a Diff snapshot: {history:?}"
    );
    let row = suspend::get(&store, &run).unwrap().expect("row");
    assert_eq!(row.state, suspend::State::Suspended);
    assert_eq!(row.diff_base.as_deref(), Some("golden-key-of-the-load"));
    // Firecracker resets its dirty bitmap on a snapshot, so once one is taken the session is no
    // longer a diff of the golden base: any later snapshot of it is Full.
    assert_eq!(store.dirty_tracking_base(&rig.wait.session_id), None);
    // `bytes` is what the sealed files hold on disk, which is what the node cap counts.
    let dir = suspend::snapshot_dir(&rig.drive9, &run);
    assert_eq!(row.bytes as u64, suspend::dir_bytes(&dir).unwrap());
    assert_eq!(suspend::total_bytes(&store).unwrap(), row.bytes as u64);
    rig.finish().await;

    // Cold-booted (nothing noted for the session): a full snapshot, no base.
    let state = isolate_state();
    let rig = suspend_rig(seed_paused_hitl("suspend-full"), state, None);
    let store = rig.wait.store.clone();
    let run = rig.wait.run_id.clone();
    assert_eq!(store.dirty_tracking_base(&rig.wait.session_id), None);
    let parked = rig
        .sweep(Some(&suspend_config(true, 86_400, u64::MAX)))
        .await;
    assert_eq!(parked, 1);
    let history = rig.history();
    assert_eq!(
        history
            .iter()
            .filter(|a| a.starts_with("create_snapshot:"))
            .count(),
        1,
        "{history:?}"
    );
    assert!(
        !history.iter().any(|a| a == "create_snapshot_diff"),
        "a Full snapshot: {history:?}"
    );
    let row = suspend::get(&store, &run).unwrap().expect("row");
    assert_eq!(row.state, suspend::State::Suspended);
    assert_eq!(row.diff_base, None);
    rig.finish().await;
}

#[tokio::test]
async fn snapshot_state_and_disk_are_encrypted_at_rest() {
    use vam_orchestrator::suspend::{self, FileRole};
    let _env = HERMETIC_ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let state = isolate_state();
    let rig = suspend_rig(seed_paused_hitl("suspend-at-rest"), state, None);
    let run = rig.wait.run_id.clone();
    let parked = rig
        .sweep(Some(&suspend_config(true, 86_400, u64::MAX)))
        .await;
    assert_eq!(parked, 1);
    let dir = suspend::snapshot_dir(&rig.drive9, &run);

    // SU-R16: once the row is SUSPENDED the folder holds the three sealed files and nothing else.
    assert_eq!(
        suspend::get(&rig.wait.store, &run).unwrap().unwrap().state,
        suspend::State::Suspended
    );
    assert_eq!(
        sealed_names(&dir),
        vec![
            "disk.ext4.enc".to_string(),
            "vm_mem.bin.enc".to_string(),
            "vm_state.bin.enc".to_string(),
        ]
    );
    // The markers of the memory, state and disk are in none of the ciphertexts.
    for (role, marker) in [
        (FileRole::Memory, SUSPEND_MARKER),
        (FileRole::State, SUSPEND_STATE),
        (FileRole::Disk, SUSPEND_DISK),
    ] {
        let sealed = std::fs::read(dir.join(role.sealed_name())).unwrap();
        assert!(sealed.len() > marker.len(), "{role:?}");
        assert!(
            !sealed.windows(marker.len()).any(|w| w == marker),
            "{role:?}: plaintext in the sealed file"
        );
    }

    // A sealed file renamed to another role fails to decrypt.
    let out = rig.drive9.join("out");
    for role in FileRole::ALL {
        for other in FileRole::ALL.into_iter().filter(|o| *o != role) {
            assert!(
                suspend::decrypt_snapshot_file(
                    &SUSPEND_KEY,
                    &run,
                    other,
                    &dir.join(role.sealed_name()),
                    &out,
                )
                .is_err(),
                "{role:?} sealed file opened as {other:?}"
            );
            assert!(!out.exists());
        }
    }

    // A sealed file copied from another run fails to decrypt.
    let other_run = rig.drive9.join("other-run");
    std::fs::create_dir(&other_run).unwrap();
    std::fs::write(other_run.join(suspend::STATE_FILE), SUSPEND_STATE).unwrap();
    std::fs::write(other_run.join(suspend::MEMORY_FILE), &rig.memory).unwrap();
    std::fs::write(other_run.join(suspend::DISK_FILE), SUSPEND_DISK).unwrap();
    suspend::seal_snapshot(&SUSPEND_KEY, "some-other-run", &other_run, false).unwrap();
    for role in FileRole::ALL {
        assert!(
            suspend::decrypt_snapshot_file(
                &SUSPEND_KEY,
                &run,
                role,
                &other_run.join(role.sealed_name()),
                &out,
            )
            .is_err(),
            "{role:?} from another run opened"
        );
        // Control: the same file opens under the run it was sealed for.
        suspend::decrypt_snapshot_file(
            &SUSPEND_KEY,
            "some-other-run",
            role,
            &other_run.join(role.sealed_name()),
            &out,
        )
        .unwrap();
        std::fs::remove_file(&out).unwrap();
    }
    rig.finish().await;
}

#[tokio::test]
async fn suspend_expiry_is_never_past_the_reservation() {
    use vam_orchestrator::suspend;
    let _env = HERMETIC_ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let state = isolate_state();
    let rig = suspend_rig(seed_paused_hitl("suspend-clamp"), state, None);
    // A TTL far past the approval's expiry (the reservation's, 2100-01-01).
    let parked = rig
        .sweep(Some(&suspend_config(true, 1_000_000_000_000, u64::MAX)))
        .await;
    assert_eq!(parked, 1);
    let row = suspend::get(&rig.wait.store, &rig.wait.run_id)
        .unwrap()
        .unwrap();
    assert_eq!(row.state, suspend::State::Suspended);
    assert_eq!(row.expires_at, 4_102_444_800);
    rig.finish().await;
}

#[tokio::test]
async fn ineligible_runs_park_the_old_way() {
    let _env = HERMETIC_ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    // (label, session kind, node limit): each is one SU-R5 reason. Process mode and a running
    // background process or worker cannot be built here (process mode is a process-wide
    // one-shot of a cargo feature; nothing in the node records background work yet), so
    // `suspend::tests::each_ineligible_reason_is_named` covers them on the check itself.
    let cases: [(&str, SessionKind, u64, &str); 3] = [
        (
            "app-session",
            SessionKind::App,
            u64::MAX,
            "suspend skipped: app session",
        ),
        (
            "storage-profile",
            SessionKind::Run("prof-1"),
            u64::MAX,
            "suspend skipped: storage profile prof-1 (only default suspends)",
        ),
        // The memory alone (512 MiB) is more than the node may hold.
        (
            "node-limit",
            SessionKind::Run("default"),
            100 * 1024 * 1024,
            "suspend skipped: node snapshot limit (VAMD_SUSPEND_MAX_BYTES 104857600;",
        ),
    ];
    for (label, kind, max_bytes, receipt_line) in cases {
        let state = isolate_state();
        let wait = seed_paused_session(
            &format!("suspend-skip-{label}"),
            Arc::new(SqliteWorkflowStore::in_memory().unwrap()),
            false,
            kind,
        );
        let rig = suspend_rig(wait, state, None);
        let parked = rig
            .sweep(Some(&suspend_config(true, 86_400, max_bytes)))
            .await;
        rig.assert_parked_the_old_way(parked);
        let history = rig.history();
        assert!(
            !history
                .iter()
                .any(|a| a == "pause" || a.starts_with("create_snapshot")),
            "{label}: the VM is not touched before the old park: {history:?}"
        );
        // The receipt of the run says why it was not suspended (SU-R5). The seeded HEAD names no
        // commit; the receipt reads the thread log at HEAD, so the run has none.
        let _ = std::fs::remove_file(
            rig.drive9
                .join("workspaces")
                .join(&rig.wait.workspace_id)
                .join("HEAD"),
        );
        let lines = receipt_suspend_lines(&rig.wait.store, &rig.wait.run_id);
        assert_eq!(lines.len(), 1, "{label}: {lines:?}");
        assert!(
            lines[0].starts_with(receipt_line),
            "{label}: {lines:?} should start with {receipt_line}"
        );
        rig.finish().await;
    }
}

#[tokio::test]
async fn failed_write_parks_the_old_way() {
    let _env = HERMETIC_ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let state = isolate_state();
    let rig = suspend_rig(
        seed_paused_hitl("suspend-fail"),
        state,
        Some("no space left on device"),
    );
    let parked = rig
        .sweep(Some(&suspend_config(true, 86_400, u64::MAX)))
        .await;
    rig.assert_parked_the_old_way(parked);
    let history = rig.history();
    let at = |what: &str| history.iter().position(|a| a.starts_with(what));
    // The VM was paused for the write, then resumed so the old park's flush can reach it, then
    // shut down as today.
    assert!(at("pause") < at("create_snapshot"), "{history:?}");
    assert!(at("create_snapshot") < at("resume"), "{history:?}");
    assert!(at("resume") < at("shutdown"), "{history:?}");
    // The partial folder and the row are gone, and the disk image never left its place.
    assert_eq!(
        vam_orchestrator::suspend::get(&rig.wait.store, &rig.wait.run_id).unwrap(),
        None
    );
    assert_eq!(
        vam_orchestrator::suspend::total_bytes(&rig.wait.store).unwrap(),
        0
    );
    rig.finish().await;
}

/// A suspend park whose VMM is still there after its shutdown (Firecracker returns `Ok` when its
/// SIGKILL wait runs out) keeps no snapshot: the exit is not confirmed, so the row is never marked
/// `SUSPENDED`. The old park's teardown that follows must confirm the exit too: here it cannot,
/// so the session is not terminated, keeps its CID, and the run is not parked; the run's `WRITING`
/// row stays as the park-in-progress marker, so no decision resumes into, or boots beside, that VM.
#[tokio::test]
async fn a_park_whose_vmm_exit_is_not_confirmed_keeps_no_snapshot() {
    let _env = HERMETIC_ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let state = isolate_state();
    let rig = suspend_rig_full(
        seed_paused_hitl("suspend-stuck"),
        state,
        None,
        None,
        usize::MAX,
    );
    // The mock's own start time, so the pid still names the VMM after its shutdown.
    rig.wait
        .store
        .record_vmm(&rig.wait.session_id, 12345, 123456789, 4)
        .unwrap();
    let parked = rig
        .sweep(Some(&suspend_config(true, 86_400, u64::MAX)))
        .await;
    assert_eq!(parked, 0, "a VM not confirmed down is not parked");
    let history = rig.history();
    assert!(
        history.iter().any(|a| a.starts_with("create_snapshot:")),
        "{history:?}"
    );
    assert!(
        history.iter().filter(|a| *a == "shutdown").count() >= 2,
        "the suspend teardown, then the old park's: {history:?}"
    );
    let session = rig.wait.store.load_session(&rig.wait.session_id).unwrap();
    assert!(
        !matches!(
            session.observed_state,
            ObservedState::Terminated | ObservedState::Failed
        ),
        "the session is not terminal: {:?}",
        session.observed_state
    );
    assert_eq!(session.guest_cid, Some(4), "the session keeps its CID");
    let row = vam_orchestrator::suspend::get(&rig.wait.store, &rig.wait.run_id)
        .unwrap()
        .expect("the park-in-progress marker stays");
    assert_eq!(row.state, vam_orchestrator::suspend::State::Writing);
    assert_eq!(
        vam_orchestrator::suspend::total_bytes(&rig.wait.store).unwrap(),
        0
    );
    assert!(
        rig.suspend_folders()
            .iter()
            .all(|dir| std::fs::read_dir(dir)
                .map(|mut d| d.next().is_none())
                .unwrap_or(true)),
        "no partial snapshot file is left"
    );
    assert!(rig
        .wait
        .store
        .keep_warm_deadline(&rig.wait.run_id)
        .unwrap()
        .is_some());
    rig.finish().await;
}

/// The suspend teardown cannot confirm the VMM's exit, and the old park's teardown that follows
/// can: the run parks the old way, with no snapshot and no row left.
#[tokio::test]
async fn a_park_whose_fallback_stop_is_confirmed_parks_the_old_way() {
    let _env = HERMETIC_ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let state = isolate_state();
    let rig = suspend_rig_full(seed_paused_hitl("suspend-stuck-once"), state, None, None, 1);
    rig.wait
        .store
        .record_vmm(&rig.wait.session_id, 12345, 123456789, 4)
        .unwrap();
    let parked = rig
        .sweep(Some(&suspend_config(true, 86_400, u64::MAX)))
        .await;
    rig.assert_parked_the_old_way(parked);
    let history = rig.history();
    assert!(
        history.iter().filter(|a| *a == "shutdown").count() >= 2,
        "the suspend teardown, then the old park's: {history:?}"
    );
    assert_eq!(
        vam_orchestrator::suspend::total_bytes(&rig.wait.store).unwrap(),
        0
    );
    rig.finish().await;
}

/// The park's snapshot row is written only while the run still waits on its approval: a decision
/// recorded first (during the park's checks) makes the row refused, so the decision never finds
/// the VM paused under it, and the sweeper leaves that VM alone.
#[tokio::test]
async fn a_decision_before_the_park_row_is_never_paused_under() {
    use vam_orchestrator::suspend;
    let _env = HERMETIC_ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let state = isolate_state();
    let rig = suspend_rig(seed_paused_hitl("suspend-decided"), state, None);
    let store = rig.wait.store.clone();
    let run = rig.wait.run_id.clone();
    let key = node_golden_key();
    let snapshot = suspend::NewSnapshot {
        run_id: &run,
        between_runs: None,
        golden_key: &key,
        workspace_head: "",
        vm_size: "2x512",
        expires_at: unix_now() + 3_600,
    };
    // Still undecided: the row is written.
    suspend::begin_park_write(
        &store,
        &rig.drive9,
        &snapshot,
        unix_now(),
        &rig.wait.session_id,
    )
    .expect("an undecided park opens its row");
    suspend::delete(&store, &rig.drive9, &run).unwrap();

    // Decided first: the row is refused and nothing is left.
    let _ = decide_paused(&rig.wait);
    let refused = suspend::begin_park_write(
        &store,
        &rig.drive9,
        &snapshot,
        unix_now(),
        &rig.wait.session_id,
    )
    .expect_err("a decided park writes no row");
    assert!(
        matches!(
            refused,
            vam_orchestrator::OrchestratorError::InvalidState { expected, .. }
                if expected == suspend::PARK_NOT_DUE
        ),
        "{refused:?}"
    );
    assert_eq!(suspend::get(&store, &run).unwrap(), None);
    rig.finish().await;
}

/// A park that goes the old way with the suspend switch on (a skipped write, such as a golden key
/// that could not be read, or a failed one) holds the same claim as a snapshot write before its
/// teardown: a `WRITING` marker row written only while the approval is undecided, which a decision
/// waits for. A decision that came first gets no marker (the VM is left alone to it).
#[tokio::test]
async fn an_old_way_park_holds_a_marker_a_decision_waits_for() {
    use vam_orchestrator::suspend;
    let _env = HERMETIC_ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let state = isolate_state();
    let rig = suspend_rig(seed_paused_hitl("suspend-marker"), state, None);
    let store = rig.wait.store.clone();
    let run = rig.wait.run_id.clone();

    // A skipped write's marker.
    suspend::begin_park_claim(&store, &rig.drive9, &run, &rig.wait.session_id, unix_now())
        .expect("an undecided park holds its marker");
    let row = suspend::get(&store, &run).unwrap().expect("marker");
    assert!(suspend::is_park_marker(&row), "{row:?}");
    assert_eq!(
        suspend::wait_for_park_write(&store, &run, std::time::Duration::from_millis(100)).await,
        Err(()),
        "a decision waits while the marker is held"
    );
    suspend::delete(&store, &rig.drive9, &run).unwrap();

    // A failed write's row becomes the marker, with no partial file left.
    let key = node_golden_key();
    let dir = suspend::begin_park_write(
        &store,
        &rig.drive9,
        &suspend::NewSnapshot {
            run_id: &run,
            between_runs: None,
            golden_key: &key,
            workspace_head: "",
            vm_size: "2x512",
            expires_at: unix_now() + 3_600,
        },
        unix_now(),
        &rig.wait.session_id,
    )
    .unwrap();
    std::fs::write(dir.join(suspend::MEMORY_FILE), b"partial").unwrap();
    assert!(suspend::into_park_marker(&store, &rig.drive9, &run).unwrap());
    assert!(!dir.exists(), "the partial snapshot files go");
    let row = suspend::get(&store, &run).unwrap().expect("marker");
    assert!(suspend::is_park_marker(&row), "{row:?}");
    suspend::delete(&store, &rig.drive9, &run).unwrap();

    // Decided first: no marker, and nothing is left.
    let _ = decide_paused(&rig.wait);
    let refused =
        suspend::begin_park_claim(&store, &rig.drive9, &run, &rig.wait.session_id, unix_now())
            .expect_err("a decided park holds no marker");
    assert!(
        matches!(
            refused,
            vam_orchestrator::OrchestratorError::InvalidState { expected, .. }
                if expected == suspend::PARK_NOT_DUE
        ),
        "{refused:?}"
    );
    assert_eq!(suspend::get(&store, &run).unwrap(), None);
    rig.finish().await;
}

#[tokio::test]
async fn a_run_with_a_snapshot_row_parks_the_old_way() {
    use vam_orchestrator::suspend;
    let _env = HERMETIC_ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let state = isolate_state();
    let rig = suspend_rig(seed_paused_hitl("suspend-twice"), state, None);
    // A row (and folder) already exists for the run: one snapshot per run, so the write is
    // refused and the run parks the old way; the existing row is left as it was.
    let existing = suspend::begin_write(
        &rig.wait.store,
        &rig.drive9,
        &suspend::NewSnapshot {
            run_id: &rig.wait.run_id,
            between_runs: None,
            golden_key: "k",
            workspace_head: "h",
            vm_size: "2x512",
            expires_at: unix_now() + 3_600,
        },
        unix_now(),
    )
    .unwrap();
    let parked = rig
        .sweep(Some(&suspend_config(true, 86_400, u64::MAX)))
        .await;
    assert_eq!(parked, 1);
    assert_eq!(
        rig.wait
            .store
            .load_session(&rig.wait.session_id)
            .unwrap()
            .observed_state,
        ObservedState::Terminated
    );
    assert!(!rig
        .history()
        .iter()
        .any(|a| a.starts_with("create_snapshot")));
    assert_eq!(rig.suspend_folders(), vec![existing]);
    rig.finish().await;
}

// ---- resume from a suspended snapshot (SU1, SU-R6 to R9) ----

/// The node's golden key for the default image at the default size, as the park records it.
fn node_golden_key() -> String {
    vam_orchestrator::golden::golden_key_for(
        &vam_orchestrator::golden::resolve_rootfs_path(),
        vam_orchestrator::golden::GOLDEN_VCPU,
        vam_orchestrator::golden::GOLDEN_MEM_MIB,
    )
    .unwrap()
}

/// The run's `session.booted` boot paths, in order.
fn boot_paths(store: &SqliteWorkflowStore, run_id: &str) -> Vec<String> {
    store
        .read_outbox_for_run(run_id, 0)
        .unwrap()
        .into_iter()
        .filter(|e| e.event_type == "vam.v1.session.booted")
        .map(|e| {
            let compact = e.payload.replace([' ', '\n'], "");
            ["suspended", "restore", "cold"]
                .into_iter()
                .find(|p| compact.contains(&format!("\"bootPath\":\"{p}\"")))
                .unwrap_or("?")
                .to_string()
        })
        .collect()
}

/// The sorted file names in a snapshot folder.
fn sealed_names(dir: &std::path::Path) -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(dir)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();
    names
}

/// The `suspend` lines of the run's receipt, as the receipt builder renders them.
fn receipt_suspend_lines(store: &SqliteWorkflowStore, run_id: &str) -> Vec<String> {
    let input = vam_orchestrator::receipt::gather(store, run_id, None).unwrap();
    let (receipt, _) = vam_orchestrator::receipt::build(&input).unwrap();
    receipt["suspend"]["lines"]
        .as_array()
        .map(|lines| {
            lines
                .iter()
                .map(|l| l.as_str().unwrap().to_string())
                .collect()
        })
        .unwrap_or_default()
}

impl SuspendRig {
    /// Writes a snapshot of the parked run by hand, as the park leaves it, with the given row
    /// values and a memory file encrypted under `key`. The run is parked the old way first
    /// (VM down, workspace reserved), so a test controls what is wrong with the snapshot.
    async fn park_with_snapshot(
        &self,
        golden_key: &str,
        head: &str,
        expires_at: i64,
        key: &[u8; 32],
    ) -> std::path::PathBuf {
        self.park_with_snapshot_as(golden_key, head, expires_at, key, None)
            .await
    }

    /// [`Self::park_with_snapshot`], the row marked as a diff of `diff_base` when given.
    async fn park_with_snapshot_as(
        &self,
        golden_key: &str,
        head: &str,
        expires_at: i64,
        key: &[u8; 32],
        diff_base: Option<&str>,
    ) -> std::path::PathBuf {
        use vam_orchestrator::suspend;
        let parked = self.sweep(None).await;
        self.assert_parked_the_old_way(parked);
        let store = &self.wait.store;
        let run = &self.wait.run_id;
        let dir = suspend::begin_write(
            store,
            &self.drive9,
            &suspend::NewSnapshot {
                run_id: run,
                between_runs: None,
                golden_key,
                workspace_head: head,
                vm_size: "2x512",
                expires_at,
            },
            unix_now() - 30,
        )
        .unwrap();
        if let Some(base) = diff_base {
            assert!(suspend::record_diff_base(store, run, base).unwrap());
        }
        std::fs::write(dir.join(suspend::STATE_FILE), SUSPEND_STATE).unwrap();
        if diff_base.is_some() {
            // A diff memory file is sparse (SU-R28): a hole, then the dirty bytes.
            use std::os::unix::fs::FileExt;
            let file = std::fs::File::create(dir.join(suspend::MEMORY_FILE)).unwrap();
            let hole = 1024 * 1024;
            file.set_len(hole + self.memory.len() as u64).unwrap();
            file.write_all_at(&self.memory, hole).unwrap();
        } else {
            std::fs::write(dir.join(suspend::MEMORY_FILE), &self.memory).unwrap();
        }
        std::fs::write(dir.join(suspend::DISK_FILE), SUSPEND_DISK).unwrap();
        let bytes = suspend::seal_snapshot(key, run, &dir, diff_base.is_some()).unwrap();
        suspend::record_app_data(
            store,
            run,
            &vam_storage::app_data_state::HeldData::default(),
        )
        .unwrap();
        assert!(suspend::mark_suspended(store, run, bytes).unwrap());
        dir
    }

    /// The decision arrives: resumes the run as the API does and returns the resume task the
    /// new VM's guest saw.
    async fn decide(&self) -> Option<vam_spec::v1::ExecuteTaskRequest> {
        let seen = Arc::new(std::sync::Mutex::new(None));
        let watcher = watch_cold_boot(
            self.wait.store.clone(),
            self.wait.session_id.clone(),
            seen.clone(),
        );
        let record = decide_paused(&self.wait);
        vam_orchestrator::api::resume_after_hitl_decision(
            self.manager.clone(),
            self.wait.store.clone(),
            record,
        )
        .await
        .expect("resume");
        watcher.abort();
        let request = seen.lock().unwrap().clone();
        request
    }

    /// The session the decision booted.
    fn resumed_session(&self) -> vam_orchestrator::session::SessionRecord {
        self.wait
            .store
            .load_all_sessions()
            .unwrap()
            .into_iter()
            .find(|s| s.session_id != self.wait.session_id)
            .expect("the decision booted a new session")
    }

    fn assert_no_snapshot_left(&self) {
        assert_eq!(
            vam_orchestrator::suspend::get(&self.wait.store, &self.wait.run_id).unwrap(),
            None,
            "the row is gone"
        );
        assert!(
            self.suspend_folders().is_empty(),
            "no snapshot folder: {:?}",
            self.suspend_folders()
        );
    }
}

#[tokio::test]
async fn suspend_resume_loads_snapshot() {
    use vam_orchestrator::suspend;
    let _env = HERMETIC_ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let state = isolate_state();
    RESEED_MODE.store(0, std::sync::atomic::Ordering::SeqCst);
    RESEEDS_SEEN.store(0, std::sync::atomic::Ordering::SeqCst);
    let rig = suspend_rig(seed_paused_hitl("suspend-resume"), state, None);
    let store = rig.wait.store.clone();
    let run = rig.wait.run_id.clone();
    std::fs::remove_file(
        rig.drive9
            .join("workspaces")
            .join(&rig.wait.workspace_id)
            .join("HEAD"),
    )
    .unwrap();
    store.set_suspend_config(suspend_config(true, 86_400, u64::MAX));
    // The parked session's disk is a real image, as the guest left it: the host reads it back
    // when the resumed run ends.
    let parked_image = rig.layout.session_image_path(&rig.wait.session_id);
    std::fs::remove_file(&parked_image).unwrap();
    let (workspace_manager, _) = drive9_runtime().expect("drive9");
    workspace_manager
        .materialize(
            &rig.wait.session_id,
            &rig.wait.workspace_id,
            &vam_storage::StorageProfile::new("default".to_string(), 1024 * 1024 * 1024),
            None,
            None,
            None,
        )
        .unwrap();

    // The keep-warm window ends with suspend on: the snapshot is written.
    let parked = rig
        .sweep(Some(&suspend_config(true, 86_400, u64::MAX)))
        .await;
    assert_eq!(parked, 1);
    let row = suspend::get(&store, &run).unwrap().expect("a snapshot");
    assert_eq!(row.state, suspend::State::Suspended);
    // The park settled the workspace at its last commit: that HEAD is what the resume compares.
    assert_eq!(
        Some(row.workspace_head.clone()),
        workspace_manager.head(&rig.wait.workspace_id).unwrap()
    );
    assert!(!row.workspace_head.is_empty());
    assert_eq!(
        sealed_names(&suspend::snapshot_dir(&rig.drive9, &run)).len(),
        3,
        "memory, state and disk, all sealed"
    );

    let request = rig
        .decide()
        .await
        .expect("the resume task reached the guest");

    // The run went on from its host checkpoint, as it does today.
    assert_eq!(store.get_run_state(&run).unwrap(), "SUCCEEDED");
    let inputs = request.inputs.expect("resume inputs");
    assert_eq!(struct_bool(&inputs, "hitl_resume"), Some(true));
    assert_eq!(
        struct_string(&inputs, "approved_tool").as_deref(),
        Some("jira_create_issue")
    );

    // The new session loaded the snapshot onto its own vsock path, with the kept disk as its
    // data drive, and was reseeded before the task.
    let resumed = rig.resumed_session();
    assert_eq!(
        RESEEDS_SEEN.load(std::sync::atomic::Ordering::SeqCst),
        1,
        "one reseed"
    );
    let history = rig.history();
    let at = |what: String| history.iter().position(|a| a.starts_with(&what));
    let memory_file = rig
        .layout
        .session_dir(&resumed.session_id)
        .join("suspend-resume")
        .join(suspend::MEMORY_FILE);
    let load = at(format!("load_snapshot:{}:", memory_file.display()))
        .unwrap_or_else(|| panic!("no load_snapshot of the decrypted memory: {history:?}"));
    let state_file = rig
        .layout
        .session_dir(&resumed.session_id)
        .join("suspend-resume")
        .join(suspend::STATE_FILE);
    assert!(
        history[load].contains(&state_file.display().to_string()),
        "{history:?}"
    );
    let override_path = format!("/tmp/vam-vsock-{}.socket", resumed.vm_id);
    assert!(
        history
            .iter()
            .any(|a| *a == format!("load_snapshot_vsock_override:{override_path}")),
        "the new session's own vsock path: {history:?}"
    );
    // The kept disk is staged as the session drive the snapshot records: no drive patch.
    let image = rig.layout.session_image_path(&resumed.session_id);
    let stage = at("stage_suspended_restore:".to_string())
        .unwrap_or_else(|| panic!("no suspended staging: {history:?}"));
    assert!(
        history[stage].ends_with(&format!(":{}", image.display())),
        "{history:?}"
    );
    assert!(stage < load, "{history:?}");
    assert!(
        at("patch_data_drive:".to_string()).is_none(),
        "no drive patch: {history:?}"
    );
    assert!(
        history.iter().skip(load).any(|a| a == "resume"),
        "resumed after the load: {history:?}"
    );
    assert!(
        at("configure_hardware".to_string()).is_none(),
        "no cold boot: {history:?}"
    );
    // The kept disk image went to the new session's image path unchanged
    // (`manager::tests::the_kept_disk_replaces_the_session_image_and_a_failure_puts_it_back`).
    // The session holds a slot of the allocator, like any session.
    assert!(resumed.guest_cid.is_some(), "{resumed:?}");
    assert_eq!(boot_paths(&store, &run), vec!["suspended".to_string()]);

    // The snapshot is gone: files, row and the decrypted memory.
    rig.assert_no_snapshot_left();
    assert!(!memory_file.exists());
    assert!(!memory_file.parent().unwrap().exists());

    // The receipt says so (SU-R9), with the snapshot's age.
    let lines = receipt_suspend_lines(&store, &run);
    assert_eq!(lines.len(), 1, "{lines:?}");
    assert!(
        lines[0].starts_with("resumed from suspend (snapshot age "),
        "{lines:?}"
    );
    rig.finish().await;
}

#[tokio::test]
async fn resume_falls_back_on_each_reason() {
    use vam_orchestrator::suspend;
    let _env = HERMETIC_ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    // (label, what is wrong, the reason the receipt gives)
    #[derive(Clone, Copy)]
    enum Wrong {
        GoldenKey,
        MasterKey,
        Head,
        FileMissing,
        Expired,
        Load,
        Reseed,
    }
    let cases = [
        (
            "golden-key",
            Wrong::GoldenKey,
            "suspend fell back: the node's image, kernel or VM size changed since the park (golden key differs)",
        ),
        (
            "master-key",
            Wrong::MasterKey,
            "suspend fell back: a snapshot file could not be decrypted (node key changed, file damaged or swapped)",
        ),
        (
            "head",
            Wrong::Head,
            "suspend fell back: the workspace moved since the park (HEAD differs)",
        ),
        (
            "file",
            Wrong::FileMissing,
            "suspend fell back: snapshot file missing (vm_state.bin.enc)",
        ),
        (
            "expired",
            Wrong::Expired,
            "suspend fell back: the snapshot expired",
        ),
        (
            "load",
            Wrong::Load,
            "suspend fell back: the VMM could not load the snapshot",
        ),
        (
            "reseed",
            Wrong::Reseed,
            "suspend fell back: the restored guest did not answer the reseed within the boot timeout",
        ),
    ];
    for (label, wrong, receipt_line) in cases {
        let state = isolate_state();
        RESEED_MODE.store(
            u8::from(matches!(wrong, Wrong::Reseed)),
            std::sync::atomic::Ordering::SeqCst,
        );
        if matches!(wrong, Wrong::Reseed) {
            std::env::set_var("VAM_RESEED_TIMEOUT_SECS", "1");
        }
        let load_error = matches!(wrong, Wrong::Load).then_some("bad snapshot");
        let rig = suspend_rig_with(
            seed_paused_hitl(&format!("suspend-fall-{label}")),
            state,
            None,
            load_error,
        );
        std::fs::remove_file(
            rig.drive9
                .join("workspaces")
                .join(&rig.wait.workspace_id)
                .join("HEAD"),
        )
        .unwrap();
        let store = rig.wait.store.clone();
        let run = rig.wait.run_id.clone();
        store.set_suspend_config(suspend_config(true, 86_400, u64::MAX));
        let key = if matches!(wrong, Wrong::MasterKey) {
            [9u8; 32]
        } else {
            SUSPEND_KEY
        };
        let golden_key = if matches!(wrong, Wrong::GoldenKey) {
            "stale-golden-key".to_string()
        } else {
            node_golden_key()
        };
        let head = if matches!(wrong, Wrong::Head) {
            "head-after-the-park"
        } else {
            ""
        };
        let expires_at = if matches!(wrong, Wrong::Expired) {
            unix_now() - 1
        } else {
            unix_now() + 3_600
        };
        let dir = rig
            .park_with_snapshot(&golden_key, head, expires_at, &key)
            .await;
        if matches!(wrong, Wrong::FileMissing) {
            std::fs::remove_file(dir.join(suspend::STATE_ENC_FILE)).unwrap();
        }

        let request = rig.decide().await;

        // Every reason: today's resume. The run succeeds on a fresh machine, the snapshot is
        // gone, and the receipt says why.
        assert!(request.is_some(), "{label}: the resume task still ran");
        assert_eq!(store.get_run_state(&run).unwrap(), "SUCCEEDED", "{label}");
        assert_eq!(
            boot_paths(&store, &run),
            vec!["cold".to_string()],
            "{label}: boots as today"
        );
        rig.assert_no_snapshot_left();
        let resumed = rig.resumed_session();
        assert!(
            std::fs::metadata(rig.layout.session_image_path(&resumed.session_id))
                .map(|m| m.len() != SUSPEND_DISK.len() as u64)
                .unwrap_or(true),
            "{label}: the session's own image is back, not the kept disk"
        );
        assert!(
            !rig.layout
                .session_dir(&resumed.session_id)
                .join("suspend-resume")
                .exists(),
            "{label}: no decrypted memory left"
        );
        assert_eq!(
            receipt_suspend_lines(&store, &run),
            vec![receipt_line.to_string()],
            "{label}"
        );
        let history = rig.history();
        match wrong {
            Wrong::Load => assert!(
                history.iter().any(|a| a.starts_with("load_snapshot:")),
                "{label}: {history:?}"
            ),
            Wrong::Reseed => {
                // The VM is killed before the fresh one boots.
                let load = history.iter().position(|a| a.starts_with("load_snapshot:"));
                let kill = load.and_then(|at| {
                    history[at..]
                        .iter()
                        .position(|a| a == "shutdown")
                        .map(|k| k + at)
                });
                let boot = history.iter().position(|a| a == "configure_hardware");
                assert!(
                    load.is_some() && kill.is_some() && kill < boot,
                    "{label}: kill before the fresh boot: {history:?}"
                );
            }
            Wrong::GoldenKey
            | Wrong::MasterKey
            | Wrong::Head
            | Wrong::FileMissing
            | Wrong::Expired => assert!(
                !history.iter().any(|a| a.starts_with("load_snapshot:")),
                "{label}: nothing was loaded: {history:?}"
            ),
        }
        rig.finish().await;
        std::env::remove_var("VAM_RESEED_TIMEOUT_SECS");
    }
    RESEED_MODE.store(0, std::sync::atomic::Ordering::SeqCst);
}

/// SU-R29: a diff row whose golden base is no longer on the node never loads: the resume falls
/// back with `the golden base is gone`, and nothing is loaded.
#[tokio::test]
async fn diff_resume_falls_back_when_the_golden_base_is_gone() {
    let _env = HERMETIC_ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let state = isolate_state();
    RESEED_MODE.store(0, std::sync::atomic::Ordering::SeqCst);
    let rig = suspend_rig(seed_paused_hitl("suspend-diff-fallback"), state, None);
    std::fs::remove_file(
        rig.drive9
            .join("workspaces")
            .join(&rig.wait.workspace_id)
            .join("HEAD"),
    )
    .unwrap();
    let store = rig.wait.store.clone();
    let run = rig.wait.run_id.clone();
    store.set_suspend_config(suspend_config(true, 86_400, u64::MAX));
    rig.park_with_snapshot_as(
        &node_golden_key(),
        "",
        unix_now() + 3_600,
        &SUSPEND_KEY,
        // No golden snapshot of this key was ever baked under the test node's drive9 root.
        Some(&vam_orchestrator::suspend::diff_base_text(
            &node_golden_key(),
            "4096-1.2",
        )),
    )
    .await;

    let request = rig.decide().await;

    assert!(request.is_some(), "the resume task still ran");
    assert_eq!(store.get_run_state(&run).unwrap(), "SUCCEEDED");
    assert_eq!(boot_paths(&store, &run), vec!["cold".to_string()]);
    rig.assert_no_snapshot_left();
    assert_eq!(
        receipt_suspend_lines(&store, &run),
        vec!["suspend fell back: the golden base is gone".to_string()]
    );
    assert!(
        !rig.history()
            .iter()
            .any(|a| a.starts_with("load_snapshot:")),
        "a diff memory file is never loaded without its base: {:?}",
        rig.history()
    );
    rig.finish().await;
}

#[tokio::test]
async fn swapped_snapshot_files_fall_back() {
    use vam_orchestrator::suspend;
    let _env = HERMETIC_ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let state = isolate_state();
    RESEED_MODE.store(0, std::sync::atomic::Ordering::SeqCst);
    let rig = suspend_rig(seed_paused_hitl("suspend-swapped"), state, None);
    std::fs::remove_file(
        rig.drive9
            .join("workspaces")
            .join(&rig.wait.workspace_id)
            .join("HEAD"),
    )
    .unwrap();
    let store = rig.wait.store.clone();
    let run = rig.wait.run_id.clone();
    store.set_suspend_config(suspend_config(true, 86_400, u64::MAX));
    let dir = rig
        .park_with_snapshot(&node_golden_key(), "", unix_now() + 3_600, &SUSPEND_KEY)
        .await;
    // The state and memory files trade names: each is a valid sealed file, under the wrong role.
    let (mem, state_file) = (
        dir.join(suspend::MEMORY_ENC_FILE),
        dir.join(suspend::STATE_ENC_FILE),
    );
    let aside = dir.join("swap");
    std::fs::rename(&mem, &aside).unwrap();
    std::fs::rename(&state_file, &mem).unwrap();
    std::fs::rename(&aside, &state_file).unwrap();

    let request = rig.decide().await;

    // Today's resume on a fresh machine; nothing was loaded; the snapshot and every decrypted
    // file are gone; the receipt says why.
    assert!(request.is_some(), "the resume task still ran");
    assert_eq!(store.get_run_state(&run).unwrap(), "SUCCEEDED");
    assert_eq!(boot_paths(&store, &run), vec!["cold".to_string()]);
    rig.assert_no_snapshot_left();
    let history = rig.history();
    assert!(
        !history.iter().any(|a| a.starts_with("load_snapshot:")),
        "{history:?}"
    );
    let resumed = rig.resumed_session();
    assert!(!rig
        .layout
        .session_dir(&resumed.session_id)
        .join("suspend-resume")
        .exists());
    let lines = receipt_suspend_lines(&store, &run);
    assert_eq!(lines.len(), 1, "{lines:?}");
    assert!(
        lines[0].starts_with("suspend fell back: a snapshot file could not be decrypted"),
        "{lines:?}"
    );
    rig.finish().await;
}

#[tokio::test]
async fn a_decision_during_the_park_write_never_resumes_into_the_paused_vm() {
    use vam_orchestrator::suspend;
    let _env = HERMETIC_ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let state = isolate_state();
    RESEED_MODE.store(0, std::sync::atomic::Ordering::SeqCst);
    let rig = suspend_rig(seed_paused_hitl("suspend-race"), state, None);
    std::fs::remove_file(
        rig.drive9
            .join("workspaces")
            .join(&rig.wait.workspace_id)
            .join("HEAD"),
    )
    .unwrap();
    let store = rig.wait.store.clone();
    let run = rig.wait.run_id.clone();
    store.set_suspend_config(suspend_config(true, 86_400, u64::MAX));

    // The sweeper is mid-write: the row is WRITING and the VM (still `Running` in the store, as
    // it is until the write ends) is paused for its snapshot.
    suspend::begin_write(
        &store,
        &rig.drive9,
        &suspend::NewSnapshot {
            run_id: &run,
            between_runs: None,
            golden_key: &node_golden_key(),
            workspace_head: "",
            vm_size: "2x512",
            expires_at: unix_now() + 3_600,
        },
        unix_now(),
    )
    .unwrap();

    // The decision arrives. No guest answers at the parked VM's socket: a resume into it would
    // fail the run at once. It must wait instead.
    let seen = Arc::new(std::sync::Mutex::new(None));
    let watcher = watch_cold_boot(store.clone(), rig.wait.session_id.clone(), seen.clone());
    let record = decide_paused(&rig.wait);
    let deciding = tokio::spawn({
        let (manager, store) = (rig.manager.clone(), store.clone());
        async move { vam_orchestrator::api::resume_after_hitl_decision(manager, store, record).await }
    });
    tokio::time::sleep(std::time::Duration::from_millis(500)).await;
    assert!(!deciding.is_finished(), "the decision waits for the park");
    assert!(seen.lock().unwrap().is_none());
    assert_eq!(store.load_all_sessions().unwrap().len(), 1, "no VM booted");
    assert_ne!(store.get_run_state(&run).unwrap(), "FAILED");

    // The write fails and the old park finishes: row gone, VM shut down, lock released,
    // workspace reserved. The decision then resumes on a fresh VM.
    suspend::delete(&store, &rig.drive9, &run).unwrap();
    rig.manager
        .terminate_session(rig.wait.session_id.clone())
        .await
        .unwrap();
    vam_storage::release_workspace_lock(
        &rig.layout,
        &rig.wait.workspace_id,
        Some(&rig.wait.session_id),
    )
    .unwrap();
    store
        .reserve_workspace(&rig.wait.workspace_id, &run, 4_102_444_800)
        .unwrap();
    tokio::time::timeout(std::time::Duration::from_secs(30), deciding)
        .await
        .expect("the decision goes on once the park is over")
        .unwrap()
        .expect("resume");
    watcher.abort();
    assert_eq!(store.get_run_state(&run).unwrap(), "SUCCEEDED");
    assert_eq!(boot_paths(&store, &run), vec!["cold".to_string()]);
    assert!(seen.lock().unwrap().is_some());
    rig.finish().await;
}

#[tokio::test]
async fn wait_for_park_write_ends_with_the_write() {
    use vam_orchestrator::suspend;
    let store = Arc::new(SqliteWorkflowStore::in_memory().unwrap());
    let root = tempfile::tempdir().unwrap();
    let wait = |limit_ms| {
        let store = store.clone();
        async move {
            suspend::wait_for_park_write(
                &store,
                "run-w",
                std::time::Duration::from_millis(limit_ms),
            )
            .await
        }
    };
    // No snapshot: nothing to wait for.
    assert_eq!(wait(100).await, Ok(false));
    suspend::begin_write(
        &store,
        root.path(),
        &suspend::NewSnapshot {
            run_id: "run-w",
            between_runs: None,
            golden_key: "k",
            workspace_head: "h",
            vm_size: "2x512",
            expires_at: unix_now() + 60,
        },
        unix_now(),
    )
    .unwrap();
    // Still writing at the limit.
    assert_eq!(wait(120).await, Err(()));
    // The write ends while the decision waits.
    let ender = {
        let store = store.clone();
        tokio::spawn(async move {
            tokio::time::sleep(std::time::Duration::from_millis(150)).await;
            suspend::record_app_data(
                &store,
                "run-w",
                &vam_storage::app_data_state::HeldData::default(),
            )
            .unwrap();
            suspend::mark_suspended(&store, "run-w", 1).unwrap();
        })
    };
    assert_eq!(wait(5_000).await, Ok(true));
    ender.await.unwrap();
    // A kept snapshot is not a write in progress.
    assert_eq!(wait(100).await, Ok(false));
}

// ---- suspend between runs: the follow-up run (SU2, SU-R21, R22) ----

/// The thread the ended run and the follow-up share.
const FOLLOW_UP_THREAD: &str = "main";
const FOLLOW_UP_AGENT: &str = "urn:vam:agent:local.vam.dev/acme/test";

/// A follow-up run's ids.
struct FollowUp {
    run_id: String,
    session_id: String,
    vm_id: String,
}

impl SuspendRig {
    /// The thread's last run is over: its session is down, its workspace released, and the
    /// workspace has no HEAD file (so the HEAD a follow-up compares is empty).
    async fn end_the_last_run(&self) {
        let parked = self.sweep(None).await;
        self.assert_parked_the_old_way(parked);
        self.wait
            .store
            .release_run_reservation(&self.wait.run_id)
            .unwrap();
        std::fs::remove_file(
            self.drive9
                .join("workspaces")
                .join(&self.wait.workspace_id)
                .join("HEAD"),
        )
        .unwrap();
    }

    /// The between-runs snapshot the thread's last run left, as its end writes it, with the
    /// given row values and files sealed under `key`.
    fn keep_between_runs(
        &self,
        owner: vam_orchestrator::suspend::BetweenRuns<'_>,
        golden_key: &str,
        head: &str,
        expires_at: i64,
        key: &[u8; 32],
    ) -> std::path::PathBuf {
        use vam_orchestrator::suspend;
        let store = &self.wait.store;
        let run = "urn:vam:run:local.vam.dev/acme/run-previous";
        let dir = suspend::begin_write(
            store,
            &self.drive9,
            &suspend::NewSnapshot {
                run_id: run,
                between_runs: Some(owner),
                golden_key,
                workspace_head: head,
                vm_size: "2x512",
                expires_at,
            },
            unix_now() - 30,
        )
        .unwrap();
        std::fs::write(dir.join(suspend::STATE_FILE), SUSPEND_STATE).unwrap();
        std::fs::write(dir.join(suspend::MEMORY_FILE), &self.memory).unwrap();
        std::fs::write(dir.join(suspend::DISK_FILE), SUSPEND_DISK).unwrap();
        let bytes = suspend::seal_snapshot(key, run, &dir, false).unwrap();
        suspend::record_app_data(
            store,
            run,
            &vam_storage::app_data_state::HeldData::default(),
        )
        .unwrap();
        assert!(suspend::mark_suspended(store, run, bytes).unwrap());
        dir
    }

    fn owner<'a>(
        &'a self,
        agent: &'a str,
        workspace: &'a str,
    ) -> vam_orchestrator::suspend::BetweenRuns<'a> {
        vam_orchestrator::suspend::BetweenRuns {
            thread_ref: FOLLOW_UP_THREAD,
            agent_id: agent,
            workspace_id: workspace,
            person_id: "local",
        }
    }

    /// A new run in the thread, with its own session id (the session row is made by the boot).
    fn new_run(&self, label: &str) -> FollowUp {
        let run_id = format!("urn:vam:run:local.vam.dev/acme/run-follow-{label}");
        let session_id = format!("sess-follow-{label}");
        let spec = format!(
            r#"{{"inputs":{{"prompt":"follow up"}},"threadId":"{FOLLOW_UP_THREAD}","threadRef":"{FOLLOW_UP_THREAD}","spaceId":"{}","maxDuration":"30s"}}"#,
            self.wait.workspace_id
        );
        self.wait
            .store
            .persist_run_spec(
                &run_id,
                &spec,
                Some(&session_id),
                FOLLOW_UP_AGENT,
                None,
                "User::\"local\"",
            )
            .unwrap();
        FollowUp {
            vm_id: format!("vm-follow-{label}"),
            run_id,
            session_id,
        }
    }

    /// The session row of a new run, made before the boot and given a moment for the guest
    /// watcher to serve its mux (the restore dials it as soon as the VMM has loaded).
    async fn open_session(&self, run: &FollowUp) {
        self.wait
            .store
            .create_session(
                &run.session_id,
                Some(&format!("run-session-{}", run.session_id)),
                &run.vm_id,
                &self.wait.workspace_id,
                "default",
            )
            .unwrap();
        tokio::time::sleep(std::time::Duration::from_millis(200)).await;
    }

    /// Boots the new run's session as run start does (its key is `run-session-…`).
    async fn boot(&self, manager: &SessionManager, run: &FollowUp) {
        manager
            .create_session(
                run.session_id.clone(),
                Some(format!("run-session-{}", run.session_id)),
                run.vm_id.clone(),
                self.wait.workspace_id.clone(),
                "default".to_string(),
                None,
            )
            .await
            .expect("the follow-up session boots");
    }

    fn follow_up_watcher(&self) -> tokio::task::JoinHandle<()> {
        watch_cold_boot(
            self.wait.store.clone(),
            self.wait.session_id.clone(),
            Arc::new(std::sync::Mutex::new(None)),
        )
    }

    fn assert_the_threads_snapshot_is_gone(&self) {
        use vam_orchestrator::suspend;
        assert_eq!(
            suspend::between_runs_row(&self.wait.store, &self.wait.workspace_id, FOLLOW_UP_THREAD)
                .unwrap(),
            None,
            "the row is gone"
        );
        assert!(
            self.suspend_folders().is_empty(),
            "no snapshot folder: {:?}",
            self.suspend_folders()
        );
    }
}

#[tokio::test]
async fn follow_up_boots_from_the_threads_snapshot() {
    use vam_orchestrator::suspend;
    let _env = HERMETIC_ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let state = isolate_state();
    RESEED_MODE.store(0, std::sync::atomic::Ordering::SeqCst);
    RESEEDS_SEEN.store(0, std::sync::atomic::Ordering::SeqCst);
    let rig = suspend_rig(seed_paused_hitl("follow-up"), state, None);
    let store = rig.wait.store.clone();
    store.set_suspend_config(suspend_config(true, 86_400, u64::MAX));
    rig.end_the_last_run().await;
    // The ended run holds an approval grant on its own session.
    decide_paused(&rig.wait);
    let workspace = rig.wait.workspace_id.clone();
    rig.keep_between_runs(
        rig.owner(FOLLOW_UP_AGENT, &workspace),
        &node_golden_key(),
        "",
        unix_now() + 3_600,
        &SUSPEND_KEY,
    );
    let run = rig.new_run("a");

    let watcher = rig.follow_up_watcher();
    rig.open_session(&run).await;
    rig.boot(&rig.manager, &run).await;
    watcher.abort();

    // The new run's session loaded the thread's snapshot on its own vsock path, with the kept
    // disk as its data drive, and was reseeded: a boot from the snapshot, not a cold boot.
    assert_eq!(
        boot_paths(&store, &run.run_id),
        vec!["suspended".to_string()]
    );
    assert_eq!(RESEEDS_SEEN.load(std::sync::atomic::Ordering::SeqCst), 1);
    let history = rig.history();
    let at = |what: String| history.iter().position(|a| a.starts_with(&what));
    let memory_file = rig
        .layout
        .session_dir(&run.session_id)
        .join("suspend-resume")
        .join(suspend::MEMORY_FILE);
    let load = at(format!("load_snapshot:{}:", memory_file.display()))
        .unwrap_or_else(|| panic!("no load_snapshot of the decrypted memory: {history:?}"));
    assert!(
        history.iter().any(|a| *a
            == format!(
                "load_snapshot_vsock_override:/tmp/vam-vsock-{}.socket",
                run.vm_id
            )),
        "the new session's own vsock path: {history:?}"
    );
    let image = rig.layout.session_image_path(&run.session_id);
    let stage = at("stage_suspended_restore:".to_string())
        .unwrap_or_else(|| panic!("no suspended staging: {history:?}"));
    assert!(
        history[stage].ends_with(&format!(":{}", image.display())),
        "{history:?}"
    );
    assert!(stage < load, "{history:?}");
    assert!(at("patch_data_drive:".to_string()).is_none(), "{history:?}");
    assert!(
        at("configure_hardware".to_string()).is_none(),
        "{history:?}"
    );

    // The reseed carries the new session's identity: its own lease generation, and none of the
    // ended run's grants.
    let booted = store.load_session(&run.session_id).unwrap();
    assert_eq!(booted.lifecycle_generation, 2);
    assert_eq!(booted.observed_state, ObservedState::Running);
    assert!(store.has_hitl_grant(
        &rig.wait.session_id,
        "jira_create_issue",
        &rig.wait.args_digest
    ));
    assert!(
        !store.has_hitl_grant(&run.session_id, "jira_create_issue", &rig.wait.args_digest),
        "an old grant is refused on the new session"
    );
    assert_eq!(
        store
            .find_run_id_for_session(&run.session_id)
            .unwrap()
            .as_deref(),
        Some(run.run_id.as_str())
    );

    // The snapshot is gone, and so is every decrypted file; the new run's receipt says so.
    rig.assert_the_threads_snapshot_is_gone();
    assert!(!memory_file.exists() && !memory_file.parent().unwrap().exists());
    let lines = suspend::notes(&store, &run.run_id).unwrap();
    assert_eq!(lines.len(), 1, "{lines:?}");
    assert!(
        lines[0].starts_with("resumed from suspend (snapshot age "),
        "{lines:?}"
    );
    assert!(suspend::notes(&store, &rig.wait.run_id).unwrap().is_empty());
    rig.finish().await;
}

#[tokio::test]
async fn two_runs_at_once_claim_one_snapshot() {
    use vam_orchestrator::suspend;
    let _env = HERMETIC_ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let state = isolate_state();
    RESEED_MODE.store(0, std::sync::atomic::Ordering::SeqCst);
    RESEEDS_SEEN.store(0, std::sync::atomic::Ordering::SeqCst);
    let rig = suspend_rig(seed_paused_hitl("follow-claim"), state, None);
    let store = rig.wait.store.clone();
    store.set_suspend_config(suspend_config(true, 86_400, u64::MAX));
    rig.end_the_last_run().await;
    let workspace = rig.wait.workspace_id.clone();
    let dir = rig.keep_between_runs(
        rig.owner(FOLLOW_UP_AGENT, &workspace),
        &node_golden_key(),
        "",
        unix_now() + 3_600,
        &SUSPEND_KEY,
    );
    let previous = suspend::between_runs_row(&store, &workspace, FOLLOW_UP_THREAD)
        .unwrap()
        .expect("the thread's snapshot");

    // Two runs reach the claim at the same instant: one wins, the other is told it is held.
    let golden_key = node_golden_key();
    let barrier = Arc::new(std::sync::Barrier::new(2));
    let racers: Vec<_> = (0..2)
        .map(|n| {
            let (store, barrier, run, golden_key, drive9) = (
                store.clone(),
                barrier.clone(),
                previous.run_id.clone(),
                golden_key.clone(),
                rig.drive9.clone(),
            );
            let resume_dir = rig.drive9.join(format!("claim-{n}"));
            std::thread::spawn(move || {
                barrier.wait();
                suspend::prepare_resume(
                    &store,
                    &SUSPEND_KEY,
                    &drive9,
                    &run,
                    suspend::ResumeChecks {
                        golden_key: &golden_key,
                        workspace_head: "",
                        workspace_id: "ws-suspend",
                        now: unix_now(),
                    },
                    &resume_dir,
                )
            })
        })
        .collect();
    let results: Vec<_> = racers.into_iter().map(|r| r.join().unwrap()).collect();
    let won = results.iter().filter(|r| matches!(r, Ok(Some(_)))).count();
    let lost = results
        .iter()
        .filter(|r| matches!(r, Err(suspend::Refusal::NotReady(_))))
        .count();
    assert_eq!((won, lost), (1, 1), "{results:?}");
    for n in 0..2 {
        let _ = std::fs::remove_dir_all(rig.drive9.join(format!("claim-{n}")));
    }
    assert_eq!(
        suspend::between_runs_row(&store, &workspace, FOLLOW_UP_THREAD)
            .unwrap()
            .map(|r| r.state),
        Some(suspend::State::Resuming)
    );

    // A run that starts while the first holds the claim boots as today: no load, no fall-back
    // line, and the claim and its files are left to the run that holds them.
    let run = rig.new_run("late");
    let watcher = rig.follow_up_watcher();
    rig.open_session(&run).await;
    rig.boot(&rig.manager, &run).await;
    watcher.abort();
    assert_eq!(boot_paths(&store, &run.run_id), vec!["cold".to_string()]);
    assert!(suspend::notes(&store, &run.run_id).unwrap().is_empty());
    assert_eq!(RESEEDS_SEEN.load(std::sync::atomic::Ordering::SeqCst), 0);
    assert!(!rig
        .history()
        .iter()
        .any(|a| a.starts_with("load_snapshot:")));
    assert!(dir.exists());
    assert_eq!(
        suspend::between_runs_row(&store, &workspace, FOLLOW_UP_THREAD)
            .unwrap()
            .map(|r| r.state),
        Some(suspend::State::Resuming)
    );
    rig.finish().await;
}

#[tokio::test]
async fn between_runs_falls_back_on_each_reason() {
    use vam_orchestrator::suspend;
    let _env = HERMETIC_ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    #[derive(Clone, Copy)]
    enum Wrong {
        GoldenKey,
        MasterKey,
        Head,
        FileMissing,
        Expired,
        Load,
        Reseed,
        Agent,
    }
    let cases = [
        (
            "golden-key",
            Wrong::GoldenKey,
            "suspend fell back: the node's image, kernel or VM size changed since the park (golden key differs)",
        ),
        (
            "master-key",
            Wrong::MasterKey,
            "suspend fell back: a snapshot file could not be decrypted (node key changed, file damaged or swapped)",
        ),
        (
            "head",
            Wrong::Head,
            "suspend fell back: the workspace moved since the park (HEAD differs)",
        ),
        (
            "file",
            Wrong::FileMissing,
            "suspend fell back: snapshot file missing (vm_state.bin.enc)",
        ),
        (
            "expired",
            Wrong::Expired,
            "suspend fell back: the snapshot expired",
        ),
        (
            "load",
            Wrong::Load,
            "suspend fell back: the VMM could not load the snapshot",
        ),
        (
            "reseed",
            Wrong::Reseed,
            "suspend fell back: the restored guest did not answer the reseed within the boot timeout",
        ),
        (
            "agent",
            Wrong::Agent,
            "suspend fell back: the snapshot was kept by a different agent",
        ),
    ];
    for (label, wrong, receipt_line) in cases {
        let state = isolate_state();
        RESEED_MODE.store(
            u8::from(matches!(wrong, Wrong::Reseed)),
            std::sync::atomic::Ordering::SeqCst,
        );
        if matches!(wrong, Wrong::Reseed) {
            std::env::set_var("VAM_RESEED_TIMEOUT_SECS", "1");
        }
        let load_error = matches!(wrong, Wrong::Load).then_some("bad snapshot");
        let rig = suspend_rig_with(
            seed_paused_hitl(&format!("follow-fall-{label}")),
            state,
            None,
            load_error,
        );
        let store = rig.wait.store.clone();
        store.set_suspend_config(suspend_config(true, 86_400, u64::MAX));
        rig.end_the_last_run().await;
        let key = if matches!(wrong, Wrong::MasterKey) {
            [9u8; 32]
        } else {
            SUSPEND_KEY
        };
        let golden_key = if matches!(wrong, Wrong::GoldenKey) {
            "stale-golden-key".to_string()
        } else {
            node_golden_key()
        };
        let head = if matches!(wrong, Wrong::Head) {
            "head-after-another-run"
        } else {
            ""
        };
        let expires_at = if matches!(wrong, Wrong::Expired) {
            unix_now() - 1
        } else {
            unix_now() + 3_600
        };
        let agent = if matches!(wrong, Wrong::Agent) {
            "urn:vam:agent:local.vam.dev/acme/other"
        } else {
            FOLLOW_UP_AGENT
        };
        let workspace = rig.wait.workspace_id.clone();
        let dir = rig.keep_between_runs(
            rig.owner(agent, &workspace),
            &golden_key,
            head,
            expires_at,
            &key,
        );
        if matches!(wrong, Wrong::FileMissing) {
            std::fs::remove_file(dir.join(suspend::STATE_ENC_FILE)).unwrap();
        }
        let run = rig.new_run("a");

        let watcher = rig.follow_up_watcher();
        rig.boot(&rig.manager, &run).await;
        watcher.abort();

        // Every reason: today's boot on a fresh machine, the snapshot gone, the receipt says why.
        assert_eq!(
            boot_paths(&store, &run.run_id),
            vec!["cold".to_string()],
            "{label}"
        );
        rig.assert_the_threads_snapshot_is_gone();
        assert!(
            std::fs::metadata(rig.layout.session_image_path(&run.session_id))
                .map(|m| m.len() != SUSPEND_DISK.len() as u64)
                .unwrap_or(true),
            "{label}: the session's own image is back, not the kept disk"
        );
        assert!(
            !rig.layout
                .session_dir(&run.session_id)
                .join("suspend-resume")
                .exists(),
            "{label}: no decrypted memory left"
        );
        assert_eq!(
            suspend::notes(&store, &run.run_id).unwrap(),
            vec![receipt_line.to_string()],
            "{label}"
        );
        let history = rig.history();
        match wrong {
            Wrong::Load => assert!(
                history.iter().any(|a| a.starts_with("load_snapshot:")),
                "{label}: {history:?}"
            ),
            Wrong::Reseed => {
                let load = history.iter().position(|a| a.starts_with("load_snapshot:"));
                let kill = load.and_then(|at| {
                    history[at..]
                        .iter()
                        .position(|a| a == "shutdown")
                        .map(|k| k + at)
                });
                let boot = history.iter().position(|a| a == "configure_hardware");
                assert!(
                    load.is_some() && kill.is_some() && kill < boot,
                    "{label}: kill before the fresh boot: {history:?}"
                );
            }
            _ => assert!(
                !history.iter().any(|a| a.starts_with("load_snapshot:")),
                "{label}: nothing was loaded: {history:?}"
            ),
        }
        rig.finish().await;
        std::env::remove_var("VAM_RESEED_TIMEOUT_SECS");
    }
    RESEED_MODE.store(0, std::sync::atomic::Ordering::SeqCst);
}

// ---- SU4: the warm pool (SU-R31, R34) ----

/// A pool VMM factory whose VMMs share `history`.
fn pool_factory(history: Arc<std::sync::Mutex<Vec<String>>>) -> VmmFactory {
    Arc::new(move |_, _| Box::new(MockVmm::with_shared_history(history.clone())))
}

fn count_of(history: &Arc<std::sync::Mutex<Vec<String>>>, entry: &str) -> usize {
    history
        .lock()
        .unwrap()
        .iter()
        .filter(|h| h.as_str() == entry)
        .count()
}

/// SU-R31: the pool brings itself up to N VMs, each spawned, staged and loaded paused under its
/// own `sess-run-pool-` id and slot, with nothing patched, resumed or reseeded.
#[tokio::test]
async fn the_pool_fills_paused_vms_without_identity() {
    let _env = HERMETIC_ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let _state = isolate_state();
    let drive9_guard = tempfile::tempdir().expect("drive9 temp");
    let drive9 = drive9_guard.path().to_path_buf();
    std::env::set_var("VAM_DRIVE9_ROOT", &drive9);
    std::env::set_var("VAM_SNAPSHOT_RESTORE", "1");
    install_fake_golden_snapshot(&drive9);
    let key = vam_orchestrator::golden::default_golden_key().expect("golden key");

    let allocator = Arc::new(CidAllocator::default());
    let history = Arc::new(std::sync::Mutex::new(Vec::new()));
    let pool = vam_orchestrator::warm_pool::WarmPool::start(
        allocator.clone(),
        pool_factory(history.clone()),
        drive9.clone(),
        2,
        true,
    );
    let pool_tick = pool.clone();
    tokio::task::spawn_blocking(move || pool_tick.tick())
        .await
        .unwrap();

    assert_eq!(pool.len(), 2);
    assert_eq!(count_of(&history, "spawn"), 2);
    {
        let hist = history.lock().unwrap();
        let loads = hist
            .iter()
            .filter(|h| h.starts_with("load_snapshot:"))
            .count();
        assert_eq!(loads, 2, "{hist:?}");
        let overrides = hist
            .iter()
            .filter(|h| h.starts_with("load_snapshot_vsock_override:"))
            .count();
        assert_eq!(overrides, 2, "{hist:?}");
        // Suspend is on for this pool: loaded with dirty-page tracking.
        assert_eq!(
            hist.iter()
                .filter(|h| *h == "load_snapshot_track_dirty_pages")
                .count(),
            2
        );
        for forbidden in [
            "patch_data_drive",
            "resume",
            "shutdown",
            "configure_hardware",
        ] {
            assert!(
                !hist.iter().any(|h| h.starts_with(forbidden)),
                "{forbidden} in {hist:?}"
            );
        }
        // Each VMM handle is detached once loaded, so dropping it cannot stop the VM.
        assert_eq!(hist.iter().filter(|h| *h == "detach").count(), 2);
    }
    let ids = pool.session_ids();
    assert!(ids
        .iter()
        .all(|id| id.starts_with(vam_orchestrator::warm_pool::POOL_ID_PREFIX)));
    assert_ne!(ids[0], ids[1]);
    // Two slots are held, and the golden snapshot is leased.
    assert_eq!(allocator.allocate().unwrap(), 5);
    assert!(vam_orchestrator::golden::leased_keys().contains(&key));
    // No session rows: the pool never touched a store.
    assert!(vam_orchestrator::warm_pool::state_file(&drive9).exists());

    // A second pass has nothing to add.
    let pool_tick = pool.clone();
    tokio::task::spawn_blocking(move || pool_tick.tick())
        .await
        .unwrap();
    assert_eq!(count_of(&history, "spawn"), 2);

    // Shutdown kills both and frees the slots and the lease.
    let pool_drain = pool.clone();
    tokio::task::spawn_blocking(move || pool_drain.drain_all("test"))
        .await
        .unwrap();
    assert_eq!(count_of(&history, "shutdown"), 2);
    assert!(pool.is_empty());
    assert!(!vam_orchestrator::golden::leased_keys().contains(&key));
    assert_eq!(allocator.allocate().unwrap(), 3);
    assert!(!vam_orchestrator::warm_pool::state_file(&drive9).exists());
}

/// SU-R31: with `VAMD_WARM_POOL` unset or 0 nothing is pooled, and a session boots as before.
#[tokio::test]
async fn no_pool_when_the_switch_is_off() {
    let _env = HERMETIC_ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let _state = isolate_state();
    let drive9_guard = tempfile::tempdir().expect("drive9 temp");
    let drive9 = drive9_guard.path().to_path_buf();
    std::env::set_var("VAM_DRIVE9_ROOT", &drive9);
    std::env::set_var("VAM_SNAPSHOT_RESTORE", "1");
    install_fake_golden_snapshot(&drive9);

    std::env::remove_var("VAMD_WARM_POOL");
    assert_eq!(vam_orchestrator::warm_pool::target_from_env(), 0);
    std::env::set_var("VAMD_WARM_POOL", "0");
    assert_eq!(vam_orchestrator::warm_pool::target_from_env(), 0);
    std::env::remove_var("VAMD_WARM_POOL");

    // A pool of 0 spawns nothing, and the allocator has no pool to ask for a slot.
    let allocator = Arc::new(CidAllocator::default());
    assert!(vam_orchestrator::warm_pool::pool_for(&allocator).is_none());
    let history = Arc::new(std::sync::Mutex::new(Vec::new()));
    let pool = vam_orchestrator::warm_pool::WarmPool::start(
        allocator.clone(),
        pool_factory(history.clone()),
        drive9.clone(),
        0,
        false,
    );
    let pool_tick = pool.clone();
    tokio::task::spawn_blocking(move || pool_tick.tick())
        .await
        .unwrap();
    assert!(pool.is_empty());
    assert!(history.lock().unwrap().is_empty());
    assert!(!vam_orchestrator::warm_pool::state_file(&drive9).exists());
    let pool_drain = pool.clone();
    tokio::task::spawn_blocking(move || pool_drain.drain_all("test"))
        .await
        .unwrap();
    assert!(vam_orchestrator::warm_pool::pool_for(&allocator).is_none());
}

/// SU-R34: a new default golden key drains every pooled VM (slots and leases freed), and the pool
/// fills again from the new snapshot once it is ready. A lower target drains only the extras.
#[tokio::test]
async fn the_pool_drains_on_a_new_golden_key() {
    let _env = HERMETIC_ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let _state = isolate_state();
    let drive9_guard = tempfile::tempdir().expect("drive9 temp");
    let drive9 = drive9_guard.path().to_path_buf();
    std::env::set_var("VAM_DRIVE9_ROOT", &drive9);
    std::env::set_var("VAM_SNAPSHOT_RESTORE", "1");
    install_fake_golden_snapshot(&drive9);
    let old_key = vam_orchestrator::golden::default_golden_key().expect("golden key");

    let allocator = Arc::new(CidAllocator::default());
    let history = Arc::new(std::sync::Mutex::new(Vec::new()));
    let pool = vam_orchestrator::warm_pool::WarmPool::start(
        allocator.clone(),
        pool_factory(history.clone()),
        drive9.clone(),
        3,
        false,
    );
    let tick = |pool: Arc<vam_orchestrator::warm_pool::WarmPool>| async move {
        tokio::task::spawn_blocking(move || pool.tick())
            .await
            .unwrap()
    };
    tick(pool.clone()).await;
    assert_eq!(pool.len(), 3);

    // A lower N drains only the extras.
    pool.set_target(2);
    tick(pool.clone()).await;
    assert_eq!(pool.len(), 2);
    assert_eq!(count_of(&history, "shutdown"), 1);

    // A re-bake of another image: the default key moves and its snapshot is not ready yet.
    let new_rootfs = drive9.join("test-rootfs-new.ext4");
    std::fs::write(&new_rootfs, b"another-rootfs").unwrap();
    std::env::set_var("VAM_ROOTFS_PATH", &new_rootfs);
    let new_key = vam_orchestrator::golden::default_golden_key().expect("new key");
    assert_ne!(new_key, old_key);
    tick(pool.clone()).await;
    assert!(pool.is_empty());
    assert_eq!(count_of(&history, "shutdown"), 3);
    assert!(!vam_orchestrator::golden::leased_keys().contains(&old_key));
    assert_eq!(allocator.allocate().unwrap(), 3, "the slots are free");
    allocator.release(3);
    assert!(!vam_orchestrator::warm_pool::state_file(&drive9).exists());

    // Once the new snapshot is ready the pool fills from it.
    install_fake_golden_snapshot_of(&drive9, "test-rootfs-new.ext4", b"another-rootfs");
    tick(pool.clone()).await;
    assert_eq!(pool.len(), 2);
    assert!(vam_orchestrator::golden::leased_keys().contains(&new_key));
    assert!(!vam_orchestrator::golden::leased_keys().contains(&old_key));

    let pool_drain = pool.clone();
    tokio::task::spawn_blocking(move || pool_drain.drain_all("test"))
        .await
        .unwrap();
}

/// SU-R34: a session that finds the node full takes exactly one pooled VM's slot and boots.
#[tokio::test]
async fn a_session_takes_a_pool_slot_when_the_node_is_full() {
    let _env = HERMETIC_ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let _state = isolate_state();
    let drive9_guard = tempfile::tempdir().expect("drive9 temp");
    let drive9 = drive9_guard.path().to_path_buf();
    std::env::set_var("VAM_DRIVE9_ROOT", &drive9);
    std::env::set_var("VAM_SNAPSHOT_RESTORE", "1");
    std::env::remove_var("VAM_GOLDEN_GEOMETRY");
    install_fake_golden_snapshot(&drive9);

    // A node of two slots, both held by the pool.
    let allocator = Arc::new(CidAllocator::new(3, 4));
    let pool_history = Arc::new(std::sync::Mutex::new(Vec::new()));
    let pool = vam_orchestrator::warm_pool::WarmPool::start(
        allocator.clone(),
        pool_factory(pool_history.clone()),
        drive9.clone(),
        2,
        false,
    );
    let pool_tick = pool.clone();
    tokio::task::spawn_blocking(move || pool_tick.tick())
        .await
        .unwrap();
    assert_eq!(pool.len(), 2);
    assert!(allocator.allocate().is_err(), "the node is full");

    let store = Arc::new(SqliteWorkflowStore::in_memory().unwrap());
    let session_history = Arc::new(std::sync::Mutex::new(Vec::new()));
    let (manager, manager_handle) = golden_manager(
        store.clone(),
        allocator.clone(),
        session_history.clone(),
        false,
        false,
    );
    let vm_id = "vm-pool-full";
    let vsock_uds_path = format!("/tmp/vam-vsock-{vm_id}.socket");
    for port in 52..=55 {
        let _ = std::fs::remove_file(format!("{vsock_uds_path}_{port}"));
    }
    tokio::spawn(mock_vsock_guest_for_restore(vsock_uds_path));
    manager
        .create_session(
            "session-pool-full".into(),
            None,
            vm_id.into(),
            "workspace-pool-full".into(),
            "default".into(),
            None,
        )
        .await
        .unwrap();
    assert_eq!(
        store
            .load_session("session-pool-full")
            .unwrap()
            .observed_state,
        ObservedState::Running
    );
    // Exactly one pooled VM went; the other stays.
    assert_eq!(pool.len(), 1);
    assert_eq!(count_of(&pool_history, "shutdown"), 1);

    drop(manager);
    manager_handle.await.unwrap();
    let pool_drain = pool.clone();
    tokio::task::spawn_blocking(move || pool_drain.drain_all("test"))
        .await
        .unwrap();
}

// ---- SU4: a run claims a pooled VM (SU-R32, R33, R35) ----

/// A manager over `allocator` whose factory hands out `MockVmm`s sharing `history`. The first
/// handle made fails `patch_data_drive_path` when `patch_fails` is set (the claim's); the
/// first is pid 12345 and each later one the test process's pid, as `golden_manager` does.
fn claim_manager(
    store: Arc<SqliteWorkflowStore>,
    allocator: Arc<CidAllocator>,
    history: Arc<std::sync::Mutex<Vec<String>>>,
    patch_fails: bool,
) -> (SessionManager, tokio::task::JoinHandle<()>) {
    claim_manager_with_guest(store, allocator, history, patch_fails, None)
}

/// [`claim_manager`] whose golden restores bind a guest on `guest_vm_id`'s mux socket when they
/// load the snapshot.
fn claim_manager_with_guest(
    store: Arc<SqliteWorkflowStore>,
    allocator: Arc<CidAllocator>,
    history: Arc<std::sync::Mutex<Vec<String>>>,
    patch_fails: bool,
    guest_vm_id: Option<Arc<std::sync::Mutex<String>>>,
) -> (SessionManager, tokio::task::JoinHandle<()>) {
    claim_manager_with_faults(store, allocator, history, patch_fails, false, guest_vm_id)
}

/// [`claim_manager_with_guest`] where the claim's handle can also fail `resume`.
fn claim_manager_with_faults(
    store: Arc<SqliteWorkflowStore>,
    allocator: Arc<CidAllocator>,
    history: Arc<std::sync::Mutex<Vec<String>>>,
    patch_fails: bool,
    resume_fails: bool,
    guest_vm_id: Option<Arc<std::sync::Mutex<String>>>,
) -> (SessionManager, tokio::task::JoinHandle<()>) {
    let made = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let vmm_factory: VmmFactory = Arc::new(move |_, _| {
        let mut vmm = MockVmm::with_shared_history(history.clone());
        let nth = made.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        if nth > 0 {
            vmm.pid = Some(std::process::id());
        }
        if patch_fails && nth == 0 {
            vmm.patch_drive_error = Some("simulated patch failure".to_string());
        }
        if resume_fails && nth == 0 {
            vmm.resume_error = Some("simulated resume failure".to_string());
        }
        if let (Some(vm_id), true) = (guest_vm_id.clone(), nth > 0) {
            let handle = tokio::runtime::Handle::current();
            vmm.on_load = Some(Arc::new(move || {
                let path = format!("/tmp/vam-vsock-{}.socket", vm_id.lock().unwrap());
                let _ = std::fs::remove_file(&path);
                let listener = std::os::unix::net::UnixListener::bind(&path).expect("bind mux");
                listener.set_nonblocking(true).unwrap();
                handle.spawn(async move {
                    serve_restore_guest(tokio::net::UnixListener::from_std(listener).unwrap()).await
                });
            }));
        }
        Box::new(vmm)
    });
    let (manager, cmd_rx) =
        SessionManager::new(store.clone(), allocator.clone(), vmm_factory.clone());
    let (workspace_manager, catalog_cache) = drive9_runtime().expect("drive9");
    let handle = tokio::spawn(run_manager_loop(
        store.clone(),
        SecretsVault::for_tests(store),
        allocator,
        vmm_factory,
        workspace_manager,
        catalog_cache,
        Arc::new(NetResourcePool::for_tests()),
        cmd_rx,
        vam_telemetry::TelemetryCapture::default(),
    ));
    (manager, handle)
}

/// A pool factory whose first VM is pid 12345 and later ones the test process's pid, so claimed
/// sessions can each record a pid of their own.
fn distinct_pid_pool_factory(history: Arc<std::sync::Mutex<Vec<String>>>) -> VmmFactory {
    let made = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    Arc::new(move |_, _| {
        let mut vmm = MockVmm::with_shared_history(history.clone());
        if made.fetch_add(1, std::sync::atomic::Ordering::SeqCst) > 0 {
            vmm.pid = Some(std::process::id());
        }
        Box::new(vmm)
    })
}

/// The `session.booted` paths recorded for `session_id`.
fn session_boot_paths(store: &SqliteWorkflowStore, session_id: &str) -> Vec<String> {
    store
        .read_outbox_for_run(session_id, 0)
        .unwrap()
        .into_iter()
        .filter(|e| e.event_type == "vam.v1.session.booted")
        .map(|e| {
            let compact = e.payload.replace([' ', '\n'], "");
            ["suspended", "restore", "warm-pool", "cold"]
                .into_iter()
                .find(|p| compact.contains(&format!("\"bootPath\":\"{p}\"")))
                .unwrap_or("?")
                .to_string()
        })
        .collect()
}

async fn wait_for_pool(pool: &Arc<vam_orchestrator::warm_pool::WarmPool>, len: usize) {
    for _ in 0..200 {
        if pool.len() == len {
            return;
        }
        tokio::time::sleep(std::time::Duration::from_millis(25)).await;
    }
    panic!("the pool never reached {len} VMs (has {})", pool.len());
}

/// Binds a mock guest on the vsock mux of `vm_id`, as the pooled or restored guest.
fn spawn_guest_for(vm_id: &str) {
    let path = format!("/tmp/vam-vsock-{vm_id}.socket");
    for port in 52..=55 {
        let _ = std::fs::remove_file(format!("{path}_{port}"));
    }
    tokio::spawn(mock_vsock_guest_for_restore(path));
}

/// One run's claim and boot, as `POST /v1/runs` does it: take a pooled VM of the default key (its
/// session id becomes the run's), else a fresh id, then create the session.
async fn start_claiming_run(
    manager: &SessionManager,
    store: &SqliteWorkflowStore,
    key: &str,
    label: &str,
) -> String {
    let claim = manager.claim_pooled_vm(key);
    let session_id = match &claim {
        Some(claim) => claim.session_id().to_string(),
        None => format!("sess-run-{label}"),
    };
    let vm_id = format!("vm-{session_id}");
    spawn_guest_for(&vm_id);
    store
        .create_session_with_owner(
            &session_id,
            Some(&format!("run-session-{label}")),
            &vm_id,
            &format!("workspace-{label}"),
            "default",
            "local",
        )
        .ok();
    manager
        .create_session_with_claim(
            session_id.clone(),
            Some(format!("run-session-{label}")),
            vm_id,
            format!("workspace-{label}"),
            "default".to_string(),
            None,
            claim,
        )
        .await
        .unwrap();
    session_id
}

/// SU-R32: with two pooled VMs two runs at once take one each; with one, the second takes none
/// and restores from the golden snapshot. A claim patches and resumes the pooled VM (no second
/// spawn or load for that session), boots with `warm-pool`, records the VMM's pid and slot, and
/// the pool fills a replacement.
#[tokio::test]
async fn two_runs_at_once_take_two_pool_vms_or_one_and_a_restore() {
    let _env = HERMETIC_ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let _state = isolate_state();
    let drive9_guard = tempfile::tempdir().expect("drive9 temp");
    let drive9 = drive9_guard.path().to_path_buf();
    std::env::set_var("VAM_DRIVE9_ROOT", &drive9);
    std::env::set_var("VAM_SNAPSHOT_RESTORE", "1");
    std::env::remove_var("VAM_GOLDEN_GEOMETRY");
    install_fake_golden_snapshot(&drive9);
    let key = vam_orchestrator::golden::default_golden_key().expect("golden key");

    for (pooled, claims, restores) in [(2usize, 2usize, 0usize), (1, 1, 1)] {
        let allocator = Arc::new(CidAllocator::default());
        let pool_history = Arc::new(std::sync::Mutex::new(Vec::new()));
        let pool = vam_orchestrator::warm_pool::WarmPool::start(
            allocator.clone(),
            distinct_pid_pool_factory(pool_history.clone()),
            drive9.clone(),
            pooled,
            false,
        );
        let tick = pool.clone();
        tokio::task::spawn_blocking(move || tick.tick())
            .await
            .unwrap();
        assert_eq!(pool.len(), pooled);
        let pooled_ids = pool.session_ids();
        let spawns_before = count_of(&pool_history, "spawn");

        let store = Arc::new(SqliteWorkflowStore::in_memory().unwrap());
        let history = Arc::new(std::sync::Mutex::new(Vec::new()));
        let (manager, manager_handle) =
            claim_manager(store.clone(), allocator.clone(), history.clone(), false);

        // Both runs take their claim at once: exactly `claims` get a pooled VM, never the same.
        let (a, b) = tokio::join!(async { manager.claim_pooled_vm(&key) }, async {
            manager.claim_pooled_vm(&key)
        });
        let taken: Vec<_> = [a, b].into_iter().flatten().collect();
        assert_eq!(taken.len(), claims, "{pooled} pooled");
        let mut ids: Vec<String> = taken.iter().map(|c| c.session_id().to_string()).collect();
        ids.sort();
        ids.dedup();
        assert_eq!(ids.len(), claims, "the claims are distinct pooled VMs");
        assert!(ids.iter().all(|id| pooled_ids.contains(id)));
        let slots: Vec<u32> = taken.iter().map(|c| c.vm().unwrap().slot).collect();

        let mut sessions = Vec::new();
        let mut claims_iter = taken.into_iter();
        for n in 0..2 {
            let claim = claims_iter.next();
            let session_id = match &claim {
                Some(c) => c.session_id().to_string(),
                None => format!("sess-run-restore-{pooled}-{n}"),
            };
            let vm_id = format!("vm-{session_id}");
            spawn_guest_for(&vm_id);
            manager
                .create_session_with_claim(
                    session_id.clone(),
                    None,
                    vm_id,
                    format!("workspace-claim-{pooled}-{n}"),
                    "default".to_string(),
                    None,
                    claim,
                )
                .await
                .unwrap();
            sessions.push(session_id);
        }

        let mut warm = 0;
        let mut restored = 0;
        for session_id in &sessions {
            let record = store.load_session(session_id).unwrap();
            assert_eq!(record.observed_state, ObservedState::Running);
            let paths = session_boot_paths(&store, session_id);
            if paths == ["warm-pool"] {
                warm += 1;
                // The session runs on the pooled VM's slot and pid.
                assert!(slots.contains(&record.guest_cid.expect("slot recorded")));
                assert!(pooled_ids.contains(session_id));
            } else {
                assert_eq!(paths, ["restore"], "{session_id}");
                restored += 1;
            }
        }
        assert_eq!((warm, restored), (claims, restores));

        {
            let hist = history.lock().unwrap();
            // The claims patched and resumed; the pooled VMs were not spawned or loaded again.
            assert_eq!(
                hist.iter()
                    .filter(|h| h.starts_with("patch_data_drive:"))
                    .count(),
                claims + restores,
                "{hist:?}"
            );
            assert_eq!(
                hist.iter().filter(|h| *h == "resume").count(),
                claims + restores
            );
            assert_eq!(
                hist.iter()
                    .filter(|h| h.starts_with("load_snapshot:"))
                    .count(),
                restores,
                "only a restore loads: {hist:?}"
            );
            assert_eq!(hist.iter().filter(|h| *h == "spawn").count(), restores);
            // Each claim links the session's listeners into the pooled VM's jail.
            assert_eq!(
                hist.iter().filter(|h| *h == "link_vsock_listeners").count(),
                claims,
                "{hist:?}"
            );
            assert!(
                hist.iter().any(|h| h.starts_with("adopt:")),
                "the claim acts on the pooled VMM through an adopted handle: {hist:?}"
            );
        }

        // One replacement per claim, in the background.
        wait_for_pool(&pool, pooled).await;
        assert_eq!(count_of(&pool_history, "spawn"), spawns_before + claims);

        drop(manager);
        manager_handle.await.unwrap();
        let pool_drain = pool.clone();
        tokio::task::spawn_blocking(move || pool_drain.drain_all("test"))
            .await
            .unwrap();
    }
}

/// SU-R33: a claim whose patch fails kills the pooled VM and boots the same session under the
/// same id by today's golden restore; the run does not fail.
#[tokio::test]
async fn a_failed_claim_boots_as_today() {
    let _env = HERMETIC_ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let _state = isolate_state();
    let drive9_guard = tempfile::tempdir().expect("drive9 temp");
    let drive9 = drive9_guard.path().to_path_buf();
    std::env::set_var("VAM_DRIVE9_ROOT", &drive9);
    std::env::set_var("VAM_SNAPSHOT_RESTORE", "1");
    std::env::remove_var("VAM_GOLDEN_GEOMETRY");
    install_fake_golden_snapshot(&drive9);
    let key = vam_orchestrator::golden::default_golden_key().expect("golden key");

    let allocator = Arc::new(CidAllocator::default());
    let pool_history = Arc::new(std::sync::Mutex::new(Vec::new()));
    let pool = vam_orchestrator::warm_pool::WarmPool::start(
        allocator.clone(),
        pool_factory(pool_history.clone()),
        drive9.clone(),
        1,
        false,
    );
    let tick = pool.clone();
    tokio::task::spawn_blocking(move || tick.tick())
        .await
        .unwrap();
    assert_eq!(pool.len(), 1);

    let store = Arc::new(SqliteWorkflowStore::in_memory().unwrap());
    let history = Arc::new(std::sync::Mutex::new(Vec::new()));
    let guest_vm = Arc::new(std::sync::Mutex::new(String::new()));
    let (manager, manager_handle) = claim_manager_with_guest(
        store.clone(),
        allocator.clone(),
        history.clone(),
        true,
        Some(guest_vm.clone()),
    );
    let claim = manager.claim_pooled_vm(&key).expect("a pooled VM");
    let session_id = claim.session_id().to_string();
    let pooled_slot = claim.vm().unwrap().slot;
    let vm_id = format!("vm-{session_id}");
    // The pooled VM is killed with its socket, so the guest of the restore that follows binds
    // when that restore loads the snapshot.
    *guest_vm.lock().unwrap() = vm_id.clone();
    manager
        .create_session_with_claim(
            session_id.clone(),
            None,
            vm_id,
            "workspace-failed-claim".into(),
            "default".into(),
            None,
            Some(claim),
        )
        .await
        .expect("the run does not fail because of the pool");

    let record = store.load_session(&session_id).unwrap();
    assert_eq!(record.observed_state, ObservedState::Running);
    assert_eq!(session_boot_paths(&store, &session_id), ["restore"]);
    // The pooled VM was killed (its slot stays with the session), and the session loaded the
    // golden snapshot itself.
    assert_eq!(count_of(&pool_history, "shutdown"), 1);
    assert_eq!(record.guest_cid, Some(pooled_slot));
    assert!(allocator.is_allocated(pooled_slot));
    {
        let hist = history.lock().unwrap();
        assert!(hist.iter().any(|h| h.starts_with("patch_data_drive:")));
        assert_eq!(
            hist.iter()
                .filter(|h| h.starts_with("load_snapshot:"))
                .count(),
            1,
            "the restore after the failed claim: {hist:?}"
        );
    }
    // The pool filled a replacement on a slot of its own.
    wait_for_pool(&pool, 1).await;
    assert!(!pool.session_ids().contains(&session_id));

    drop(manager);
    manager_handle.await.unwrap();
    let pool_drain = pool.clone();
    tokio::task::spawn_blocking(move || pool_drain.drain_all("test"))
        .await
        .unwrap();
}

/// Starts a one-VM pool over a fake golden snapshot; the rest of a claim test builds on it.
async fn one_vm_pool(
    drive9: &std::path::Path,
) -> (
    Arc<CidAllocator>,
    Arc<vam_orchestrator::warm_pool::WarmPool>,
    Arc<std::sync::Mutex<Vec<String>>>,
    String,
) {
    std::env::set_var("VAM_DRIVE9_ROOT", drive9);
    std::env::set_var("VAM_SNAPSHOT_RESTORE", "1");
    std::env::remove_var("VAM_GOLDEN_GEOMETRY");
    install_fake_golden_snapshot(drive9);
    let key = vam_orchestrator::golden::default_golden_key().expect("golden key");
    let allocator = Arc::new(CidAllocator::default());
    let pool_history = Arc::new(std::sync::Mutex::new(Vec::new()));
    let pool = vam_orchestrator::warm_pool::WarmPool::start(
        allocator.clone(),
        pool_factory(pool_history.clone()),
        drive9.to_path_buf(),
        1,
        false,
    );
    let tick = pool.clone();
    tokio::task::spawn_blocking(move || tick.tick())
        .await
        .unwrap();
    assert_eq!(pool.len(), 1);
    (allocator, pool, pool_history, key)
}

/// SU-R33: a claim dropped unused (a run that failed before it booted) stops its VM once, off
/// the async worker, and frees the slot and the golden lease once; the pool then refills.
#[tokio::test]
async fn a_claim_dropped_unused_frees_its_slot_and_lease_once() {
    let _env = HERMETIC_ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let _state = isolate_state();
    let drive9_guard = tempfile::tempdir().expect("drive9 temp");
    let (allocator, pool, pool_history, key) = one_vm_pool(drive9_guard.path()).await;
    let store = Arc::new(SqliteWorkflowStore::in_memory().unwrap());
    let history = Arc::new(std::sync::Mutex::new(Vec::new()));
    let (manager, manager_handle) = claim_manager(store, allocator.clone(), history, false);

    let claim = manager.claim_pooled_vm(&key).expect("a pooled VM");
    let slot = claim.vm().unwrap().slot;
    assert!(allocator.is_allocated(slot));
    assert!(vam_orchestrator::golden::leased_keys().contains(&key));
    // No replacement while the drop is observed.
    pool.set_target(0);
    drop(claim);

    for _ in 0..200 {
        if !allocator.is_allocated(slot) {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(25)).await;
    }
    assert!(!allocator.is_allocated(slot), "the slot is freed");
    assert!(
        !vam_orchestrator::golden::leased_keys().contains(&key),
        "the lease is released"
    );
    tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    assert_eq!(count_of(&pool_history, "shutdown"), 1, "stopped once");
    assert!(pool.is_empty());

    drop(manager);
    manager_handle.await.unwrap();
    let pool_drain = pool.clone();
    tokio::task::spawn_blocking(move || pool_drain.drain_all("test"))
        .await
        .unwrap();
}

/// SU-R33: a claim whose resume fails kills the pooled VM and boots the same session by today's
/// golden restore.
#[tokio::test]
async fn a_claim_whose_resume_fails_boots_as_today() {
    let _env = HERMETIC_ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let _state = isolate_state();
    let drive9_guard = tempfile::tempdir().expect("drive9 temp");
    let (allocator, pool, pool_history, key) = one_vm_pool(drive9_guard.path()).await;
    let store = Arc::new(SqliteWorkflowStore::in_memory().unwrap());
    let history = Arc::new(std::sync::Mutex::new(Vec::new()));
    let guest_vm = Arc::new(std::sync::Mutex::new(String::new()));
    let (manager, manager_handle) = claim_manager_with_faults(
        store.clone(),
        allocator.clone(),
        history.clone(),
        false,
        true,
        Some(guest_vm.clone()),
    );
    let claim = manager.claim_pooled_vm(&key).expect("a pooled VM");
    let session_id = claim.session_id().to_string();
    let pooled_slot = claim.vm().unwrap().slot;
    let vm_id = format!("vm-{session_id}");
    *guest_vm.lock().unwrap() = vm_id.clone();
    manager
        .create_session_with_claim(
            session_id.clone(),
            None,
            vm_id,
            "workspace-resume-fails".into(),
            "default".into(),
            None,
            Some(claim),
        )
        .await
        .expect("the run does not fail because of the pool");

    let record = store.load_session(&session_id).unwrap();
    assert_eq!(record.observed_state, ObservedState::Running);
    assert_eq!(session_boot_paths(&store, &session_id), ["restore"]);
    assert_eq!(count_of(&pool_history, "shutdown"), 1);
    assert_eq!(record.guest_cid, Some(pooled_slot));
    assert!(allocator.is_allocated(pooled_slot));
    {
        let hist = history.lock().unwrap();
        assert!(hist.iter().any(|h| h == "resume"));
        assert_eq!(
            hist.iter()
                .filter(|h| h.starts_with("load_snapshot:"))
                .count(),
            1,
            "{hist:?}"
        );
    }
    wait_for_pool(&pool, 1).await;
    assert!(!pool.session_ids().contains(&session_id));

    drop(manager);
    manager_handle.await.unwrap();
    let pool_drain = pool.clone();
    tokio::task::spawn_blocking(move || pool_drain.drain_all("test"))
        .await
        .unwrap();
}

/// SU-R33: a claim whose guest is not reseeded (nothing answers on the pooled VM's socket) kills
/// the pooled VM and boots the same session by today's golden restore.
#[tokio::test]
async fn a_claim_whose_reseed_fails_boots_as_today() {
    let _env = HERMETIC_ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let _state = isolate_state();
    let drive9_guard = tempfile::tempdir().expect("drive9 temp");
    let (allocator, pool, pool_history, key) = one_vm_pool(drive9_guard.path()).await;
    let store = Arc::new(SqliteWorkflowStore::in_memory().unwrap());
    let history = Arc::new(std::sync::Mutex::new(Vec::new()));
    let guest_vm = Arc::new(std::sync::Mutex::new(String::new()));
    let (manager, manager_handle) = claim_manager_with_guest(
        store.clone(),
        allocator.clone(),
        history.clone(),
        false,
        Some(guest_vm.clone()),
    );
    let claim = manager.claim_pooled_vm(&key).expect("a pooled VM");
    let session_id = claim.session_id().to_string();
    let vm_id = format!("vm-{session_id}");
    // No guest is bound for the claim: its reseed fails. The restore that follows binds its own
    // guest when it loads the snapshot.
    let _ = std::fs::remove_file(format!("/tmp/vam-vsock-{vm_id}.socket"));
    *guest_vm.lock().unwrap() = vm_id.clone();
    manager
        .create_session_with_claim(
            session_id.clone(),
            None,
            vm_id,
            "workspace-reseed-fails".into(),
            "default".into(),
            None,
            Some(claim),
        )
        .await
        .expect("the run does not fail because of the pool");

    let record = store.load_session(&session_id).unwrap();
    assert_eq!(record.observed_state, ObservedState::Running);
    assert_eq!(session_boot_paths(&store, &session_id), ["restore"]);
    assert_eq!(count_of(&pool_history, "shutdown"), 1);
    {
        let hist = history.lock().unwrap();
        assert!(hist.iter().any(|h| h == "resume"), "{hist:?}");
        assert_eq!(
            hist.iter()
                .filter(|h| h.starts_with("load_snapshot:"))
                .count(),
            1,
            "{hist:?}"
        );
    }
    wait_for_pool(&pool, 1).await;

    drop(manager);
    manager_handle.await.unwrap();
    let pool_drain = pool.clone();
    tokio::task::spawn_blocking(move || pool_drain.drain_all("test"))
        .await
        .unwrap();
}

/// SU-R35: a pooled VM loaded with dirty-page tracking, claimed with suspend on, remembers the
/// golden key and memory file it mapped, so the session parks as a diff. When the memory file is
/// not the one the VM loaded, the claim falls back and the session restores as today.
#[tokio::test]
async fn a_pool_vm_claimed_with_suspend_on_parks_as_a_diff() {
    let _env = HERMETIC_ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let _state = isolate_state();
    let drive9_guard = tempfile::tempdir().expect("drive9 temp");
    let drive9 = drive9_guard.path().to_path_buf();
    std::env::set_var("VAM_DRIVE9_ROOT", &drive9);
    std::env::set_var("VAM_SNAPSHOT_RESTORE", "1");
    std::env::remove_var("VAM_GOLDEN_GEOMETRY");
    install_fake_golden_snapshot(&drive9);
    let key = vam_orchestrator::golden::default_golden_key().expect("golden key");
    let golden_paths = vam_orchestrator::golden::golden_paths_for_key(
        &vam_orchestrator::golden::golden_root(&drive9),
        &key,
    );

    let allocator = Arc::new(CidAllocator::default());
    let pool_history = Arc::new(std::sync::Mutex::new(Vec::new()));
    let pool = vam_orchestrator::warm_pool::WarmPool::start(
        allocator.clone(),
        pool_factory(pool_history.clone()),
        drive9.clone(),
        1,
        true,
    );
    let tick = pool.clone();
    tokio::task::spawn_blocking(move || tick.tick())
        .await
        .unwrap();
    assert_eq!(
        count_of(&pool_history, "load_snapshot_track_dirty_pages"),
        1
    );
    let identity = vam_orchestrator::golden::memory_identity(&golden_paths).unwrap();

    let store = Arc::new(SqliteWorkflowStore::in_memory().unwrap());
    store.set_suspend_config(suspend_config(true, 86_400, u64::MAX));
    let history = Arc::new(std::sync::Mutex::new(Vec::new()));
    let guest_vm = Arc::new(std::sync::Mutex::new(String::new()));
    let (manager, manager_handle) = claim_manager_with_guest(
        store.clone(),
        allocator.clone(),
        history.clone(),
        false,
        Some(guest_vm.clone()),
    );
    *guest_vm.lock().unwrap() = format!("vm-{}", pool.session_ids()[0]);

    // The identity still matches: warm-pool boot, remembered as a diff base.
    let session_id = start_claiming_run(&manager, &store, &key, "diff-match").await;
    assert_eq!(session_boot_paths(&store, &session_id), ["warm-pool"]);
    assert_eq!(
        store.dirty_tracking_base(&session_id),
        Some(vam_orchestrator::suspend::diff_base_text(&key, &identity))
    );
    wait_for_pool(&pool, 1).await;

    // The memory file changed since the pooled VM loaded it (a re-bake): the claim falls back.
    std::fs::write(&golden_paths.vm_mem, b"a different memory file, re-baked").unwrap();
    let new_identity = vam_orchestrator::golden::memory_identity(&golden_paths).unwrap();
    assert_ne!(new_identity, identity);
    let shutdowns = count_of(&pool_history, "shutdown");
    *guest_vm.lock().unwrap() = format!("vm-{}", pool.session_ids()[0]);
    let session_id = start_claiming_run(&manager, &store, &key, "diff-changed").await;
    assert_eq!(session_boot_paths(&store, &session_id), ["restore"]);
    assert_eq!(count_of(&pool_history, "shutdown"), shutdowns + 1);
    // The restore that followed tracked the new file, as SU3 does.
    assert_eq!(
        store.dirty_tracking_base(&session_id),
        Some(vam_orchestrator::suspend::diff_base_text(
            &key,
            &new_identity
        ))
    );

    drop(manager);
    manager_handle.await.unwrap();
    let pool_drain = pool.clone();
    tokio::task::spawn_blocking(move || pool_drain.drain_all("test"))
        .await
        .unwrap();
}
