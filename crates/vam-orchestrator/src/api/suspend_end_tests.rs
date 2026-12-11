//! A run's end that keeps its machine (SU2: SU-R17..R19, R25), through `finalize_run_session`
//! with a mock VMM and a real ext4 workspace image (skipped where `mke2fs` or `debugfs` is
//! missing). Each test builds its own node under a temp folder.

use super::*;
use crate::turn_commit::{image_token, ImageTurnCommitter, TurnCommitRequest, TurnCommitter};
use std::sync::Mutex;
use vam_core::{CidAllocator, MockVmm};
use vam_network::NetResourcePool;

const RUN: &str = "urn:vam:run:local.vam.dev/acme/run-end";
const AGENT: &str = "urn:vam:agent:local.vam.dev/acme/end";
const SESSION: &str = "sess-end";
const WORKSPACE: &str = "ws-end";
const KEY: [u8; 32] = [9u8; 32];
const MEMORY: &[u8] = b"GUEST-RAM-END-MARKER-0123456789-0123456789";

fn have_tools() -> bool {
    ["mke2fs", "debugfs"].iter().all(|t| {
        std::process::Command::new(t)
            .arg("-V")
            .output()
            .map(|o| o.status.success() || !o.stderr.is_empty())
            .unwrap_or(false)
    })
}

macro_rules! need_tools {
    () => {
        if !have_tools() {
            eprintln!("skipping: mke2fs or debugfs is not installed");
            return;
        }
    };
}

/// What a test sets before the run ends.
#[derive(Clone)]
struct Setup {
    /// `(VAMD_SUSPEND, VAMD_SUSPEND_BETWEEN_RUNS, max bytes)`; `None` leaves the node with no config.
    config: Option<(bool, bool, u64)>,
    profile: &'static str,
    /// Called inside the VMM's `create_snapshot`.
    during_write: bool,
}

impl Setup {
    fn on() -> Self {
        Self {
            config: Some((true, true, u64::MAX)),
            profile: "default",
            during_write: false,
        }
    }
}

struct Rig {
    _env: std::sync::MutexGuard<'static, ()>,
    dir: tempfile::TempDir,
    store: Arc<SqliteWorkflowStore>,
    wm: Arc<vam_storage::WorkspaceManager>,
    manager: SessionManager,
    history: Arc<Mutex<Vec<String>>>,
    handle: tokio::task::JoinHandle<()>,
}

fn rig(setup: &Setup) -> Rig {
    let env = crate::skill_packages::DRIVE9_ENV_LOCK
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    let _ = crate::signing::install(crate::signing::NodeKeys::ephemeral());
    let dir = tempfile::tempdir().expect("dir");
    let root = dir.path().join("drive9");
    std::env::set_var("VAM_DRIVE9_ROOT", &root);
    // The golden key hashes the kernel and rootfs the node would boot.
    let (kernel, rootfs) = (dir.path().join("vmlinux"), dir.path().join("rootfs.ext4"));
    std::fs::write(&kernel, b"kernel").expect("kernel");
    std::fs::write(&rootfs, b"rootfs").expect("rootfs");
    std::env::set_var("VAM_KERNEL_PATH", &kernel);
    std::env::set_var("VAM_ROOTFS_PATH", &rootfs);

    let store = Arc::new(SqliteWorkflowStore::in_memory().expect("store"));
    store.initialize_catalog_schema().expect("catalog");
    if let Some((enabled, between_runs, max_bytes)) = setup.config {
        store.set_suspend_config(crate::suspend::ParkConfig {
            settings: crate::suspend::Settings {
                enabled,
                between_runs,
                ttl_secs: 3_600,
                max_bytes,
            },
            master_key: KEY,
        });
    }
    let (wm, catalog_cache) = crate::manager::drive9_runtime().expect("drive9");

    store
        .create_session(SESSION, None, "vm-end", WORKSPACE, setup.profile)
        .expect("session");
    store
        .update_observed_state(SESSION, crate::session::ObservedState::Booting)
        .expect("booting");
    store.record_vmm(SESSION, 12345, 22222, 4).expect("vmm");
    store
        .update_observed_state(SESSION, crate::session::ObservedState::Running)
        .expect("running");
    store
        .persist_run_spec(RUN, "{}", Some(SESSION), AGENT, None, "User::\"tester\"")
        .expect("run");
    store
        .record_run_head_before(RUN, SESSION, "head-0", "fh0")
        .expect("head before");
    store.update_run_state(RUN, "RUNNING").expect("running run");
    store.session_ends.track(SESSION);

    let history: Arc<Mutex<Vec<String>>> = Default::default();
    let (shared, during_write, hook_store) = (history.clone(), setup.during_write, store.clone());
    let factory: crate::VmmFactory = Arc::new(move |_vm, _cid| {
        let mut vmm = MockVmm::with_shared_history(shared.clone());
        vmm.snapshot_files = Some((MEMORY.to_vec(), b"VM-STATE-END".to_vec()));
        if during_write {
            let store = hook_store.clone();
            vmm.on_snapshot = Some(Arc::new(move || {
                store.session_ends.record_run_stop(RUN);
            }));
        }
        Box::new(vmm)
    });
    let cid_allocator = Arc::new(CidAllocator::default());
    let (manager, rx) = SessionManager::new(store.clone(), cid_allocator.clone(), factory.clone());
    let handle = tokio::spawn(crate::manager::run_manager_loop(
        store.clone(),
        crate::secrets::SecretsVault::for_tests(store.clone()),
        cid_allocator,
        factory,
        wm.clone(),
        catalog_cache,
        Arc::new(NetResourcePool::for_tests()),
        rx,
        vam_telemetry::TelemetryCapture::default(),
    ));
    let rig = Rig {
        _env: env,
        dir,
        store,
        wm,
        manager,
        history,
        handle,
    };
    // The workspace the session runs on: its image and tree.
    rig.wm
        .materialize(
            SESSION,
            WORKSPACE,
            &vam_storage::StorageProfile::new("t".into(), 8 * 1024 * 1024),
            None,
            None,
            None,
        )
        .expect("materialize");
    rig
}

impl Rig {
    fn root(&self) -> std::path::PathBuf {
        self.dir.path().join("drive9")
    }

    /// The guest writes `body` to `guest_path` in the session image (as a running guest would).
    fn guest_write(&self, guest_path: &str, body: &[u8]) {
        let image = self.wm.layout().session_image_path(SESSION);
        let host = self.dir.path().join("guest-src");
        std::fs::write(&host, body).expect("src");
        if let Some((parent, _)) = guest_path.rsplit_once('/') {
            let mut cur = String::new();
            for part in parent.split('/') {
                cur = format!("{cur}/{part}");
                let _ = std::process::Command::new("debugfs")
                    .args(["-w", "-R", &format!("mkdir {cur}")])
                    .arg(&image)
                    .output();
            }
        }
        let _ = std::process::Command::new("debugfs")
            .args(["-w", "-R", &format!("rm {guest_path}")])
            .arg(&image)
            .output();
        let out = std::process::Command::new("debugfs")
            .args([
                "-w",
                "-R",
                &format!("write {} {guest_path}", host.display()),
            ])
            .arg(&image)
            .output()
            .expect("debugfs");
        assert!(out.status.success(), "{:?}", out.stderr);
    }

    /// The commit a round takes: the host copy of the image, then the two halves recorded.
    fn take_turn(&self, round: u32) {
        let committer = ImageTurnCommitter::new(self.wm.clone(), self.store.clone());
        let handle = committer
            .snapshot(&TurnCommitRequest {
                workspace_id: WORKSPACE.into(),
                session_id: SESSION.into(),
                run_id: RUN.into(),
                round,
                messages_digest: "ab".repeat(32),
                wrote_files: true,
            })
            .expect("snapshot");
        assert_eq!(handle.0, image_token(round));
        let tail = format!("{round:02x}").repeat(32);
        self.store
            .record_turn_commit_pending(RUN, SESSION, round, round as u64, &"cd".repeat(32), &tail)
            .expect("pending");
        self.store
            .set_turn_commit_manifest(RUN, round, &handle.0)
            .expect("token");
        self.store
            .match_turn_commit_tail(RUN, &tail, round as u64 + 1, &"bb".repeat(32))
            .expect("boundary");
    }

    async fn end(&self, succeeded: bool) {
        // The result is staged until the finalizer publishes it, as for a dispatched run.
        self.store.defer_run_result(RUN);
        self.store
            .complete_run_with_result(
                RUN,
                if succeeded { "SUCCEEDED" } else { "FAILED" },
                r#"{"answer":"done"}"#,
            )
            .expect("result");
        finalize_run_session(
            &self.manager,
            &self.store,
            RUN,
            SESSION,
            WORKSPACE,
            "main",
            "goal",
            "mock-model",
            &DispatchOutcome {
                answer: "done".into(),
                succeeded,
                paused: false,
                interrupted: false,
                spend_micro: None,
            },
        )
        .await;
    }

    fn history(&self) -> Vec<String> {
        self.history.lock().map(|h| h.clone()).unwrap_or_default()
    }

    fn did(&self, what: &str) -> bool {
        self.history().iter().any(|a| a.starts_with(what))
    }

    fn notes(&self) -> Vec<String> {
        crate::suspend::notes(&self.store, RUN).expect("notes")
    }

    fn folders(&self) -> Vec<std::path::PathBuf> {
        match std::fs::read_dir(self.root().join("suspend")) {
            Ok(entries) => entries.flatten().map(|e| e.path()).collect(),
            Err(_) => Vec::new(),
        }
    }

    fn head_files(&self) -> std::collections::BTreeMap<String, Vec<u8>> {
        let layout = self.wm.layout().clone();
        let chunks = vam_storage::ChunkStore::new(layout.clone());
        let manifests = vam_storage::ManifestManager::new(layout, chunks.clone());
        let head = manifests
            .read_head(WORKSPACE)
            .expect("head")
            .expect("some head");
        manifests
            .get_manifest(WORKSPACE, &head)
            .expect("manifest")
            .files
            .iter()
            .map(|f| {
                let mut bytes = Vec::new();
                for c in &f.chunks {
                    bytes.extend(chunks.get_chunk(c).expect("chunk"));
                }
                (f.path.clone(), bytes)
            })
            .collect()
    }

    /// The run ended as it does without suspend: the VM was shut down (never snapshotted),
    /// nothing of a snapshot is left and the workspace was settled.
    fn assert_ended_as_today(&self) {
        assert!(!self.did("create_snapshot"), "{:?}", self.history());
        assert!(self.did("shutdown"), "{:?}", self.history());
        assert_eq!(crate::suspend::get(&self.store, RUN).expect("get"), None);
        assert!(self.folders().is_empty(), "{:?}", self.folders());
        let heads = self.store.run_workspace_heads(RUN).expect("heads");
        assert!(heads.and_then(|h| h.head_after).is_some(), "settled");
        assert_eq!(
            self.store.get_run_state(RUN).expect("state"),
            "SUCCEEDED",
            "the run still ends as it did"
        );
    }

    async fn finish(self) {
        drop(self.manager);
        let _ = self.handle.await;
    }
}

#[tokio::test]
async fn between_runs_off_ends_as_today() {
    need_tools!();
    // SU-R17: no node config, either switch off: no snapshot, no note, the old shutdown.
    for config in [
        None,
        Some((true, false, u64::MAX)),
        Some((false, true, u64::MAX)),
    ] {
        let rig = rig(&Setup {
            config,
            ..Setup::on()
        });
        rig.guest_write("workspace/note.txt", b"kiwi");
        rig.take_turn(1);
        rig.end(true).await;
        rig.assert_ended_as_today();
        assert_eq!(rig.notes(), Vec::<String>::new(), "{config:?}");
        assert_eq!(rig.head_files()["workspace/note.txt"], b"kiwi");
        rig.finish().await;
    }
}

#[tokio::test]
async fn run_end_writes_a_between_runs_snapshot() {
    need_tools!();
    let rig = rig(&Setup::on());
    rig.guest_write("workspace/note.txt", b"kiwi");
    rig.take_turn(1);
    let before = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0);
    rig.end(true).await;

    // Pause, snapshot, then the VMM is killed; never a resume.
    let history = rig.history();
    let at = |what: &str| history.iter().position(|a| a.starts_with(what));
    let (pause, snapshot, kill) = (at("pause"), at("create_snapshot"), at("shutdown"));
    assert!(pause < snapshot && snapshot < kill, "{history:?}");
    assert!(pause.is_some() && at("resume").is_none(), "{history:?}");

    // The row (SU-R20).
    let row = crate::suspend::get(&rig.store, RUN)
        .expect("get")
        .expect("a run_suspend row");
    assert_eq!(row.kind, crate::suspend::Kind::BetweenRuns);
    assert_eq!(row.state, crate::suspend::State::Suspended);
    assert_eq!(row.thread_ref, "main");
    assert_eq!(row.agent_id, AGENT);
    assert_eq!(row.workspace_id, WORKSPACE);
    assert_eq!(
        row.person_id,
        rig.store.run_owner_user_id(RUN).expect("owner")
    );
    let head_after = rig
        .store
        .run_workspace_heads(RUN)
        .expect("heads")
        .and_then(|h| h.head_after)
        .expect("head after");
    assert_eq!(row.workspace_head, head_after);
    assert_eq!(
        rig.wm.head(WORKSPACE).expect("head").as_deref(),
        Some(head_after.as_str())
    );
    assert!(
        (before + 3_600..=before + 3_600 + 120).contains(&row.expires_at),
        "end + TTL: {}",
        row.expires_at
    );
    let dir = crate::suspend::snapshot_dir(&rig.root(), RUN);
    assert_eq!(row.dir, dir.to_string_lossy());
    assert!(row.bytes > 0 && row.bytes as u64 == crate::suspend::dir_bytes(&dir).expect("size"));

    // Sealed, nothing in plain; the memory file decrypts to what the VMM wrote (SU-R16).
    let mut names: Vec<String> = std::fs::read_dir(&dir)
        .expect("dir")
        .flatten()
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();
    assert_eq!(
        names,
        vec![
            crate::suspend::DISK_ENC_FILE.to_string(),
            crate::suspend::MEMORY_ENC_FILE.to_string(),
            crate::suspend::STATE_ENC_FILE.to_string(),
        ]
    );
    let plain = rig.dir.path().join("memory-out");
    crate::suspend::decrypt_snapshot_file(
        &KEY,
        RUN,
        crate::suspend::FileRole::Memory,
        &dir.join(crate::suspend::MEMORY_ENC_FILE),
        &plain,
    )
    .expect("decrypt");
    assert_eq!(std::fs::read(&plain).expect("plain"), MEMORY);

    // The end was a normal live end: HEAD holds the files, the result and receipt are published,
    // and the receipt says the machine was kept (SU-R19).
    assert_eq!(rig.head_files()["workspace/note.txt"], b"kiwi");
    assert_eq!(rig.store.get_run_state(RUN).expect("state"), "SUCCEEDED");
    assert_eq!(
        rig.notes(),
        vec![crate::suspend::NOTE_KEPT_FOR_NEXT_RUN.to_string()]
    );
    let receipt = rig
        .store
        .run_receipt(RUN)
        .expect("receipt")
        .expect("issued");
    assert!(receipt.document.contains("suspended for the next run"));
    // The run's end did not remove it (SU-R20).
    crate::suspend::sweep(&rig.store, &rig.root(), row.created_at).expect("sweep");
    assert!(crate::suspend::get(&rig.store, RUN).expect("get").is_some());
    rig.finish().await;
}

#[tokio::test]
async fn a_write_after_the_last_commit_ends_as_today() {
    need_tools!();
    let rig = rig(&Setup::on());
    rig.guest_write("workspace/note.txt", b"kiwi");
    rig.take_turn(1);
    // Written after the newest commit, and never committed.
    rig.guest_write("workspace/late.txt", b"after the commit");
    rig.end(true).await;

    let history = rig.history();
    let at = |what: &str| history.iter().position(|a| a.starts_with(what));
    assert!(
        at("pause") < at("resume") && at("resume") < at("shutdown"),
        "{history:?}"
    );
    rig.assert_ended_as_today();
    assert_eq!(
        rig.notes(),
        vec!["suspend skipped: files changed after the last commit".to_string()]
    );
    // No file lost: the guest's shutdown flushed it into the live end.
    let files = rig.head_files();
    assert_eq!(files["workspace/note.txt"], b"kiwi");
    assert_eq!(files["workspace/late.txt"], b"after the commit");
    rig.finish().await;
}

#[tokio::test]
async fn only_clean_ends_are_suspended() {
    need_tools!();
    // A run that failed.
    let failed = rig(&Setup::on());
    failed.guest_write("workspace/note.txt", b"kiwi");
    failed.take_turn(1);
    failed.end(false).await;
    assert!(!failed.did("create_snapshot") && !failed.did("pause"));
    assert_eq!(crate::suspend::get(&failed.store, RUN).expect("get"), None);
    assert!(failed.folders().is_empty());
    assert_eq!(failed.notes(), Vec::<String>::new());
    failed.finish().await;

    // A stop recorded before the end.
    let stopped = rig(&Setup::on());
    stopped.guest_write("workspace/note.txt", b"kiwi");
    stopped.take_turn(1);
    stopped.store.session_ends.record_run_stop(RUN);
    stopped.end(true).await;
    assert!(!stopped.did("create_snapshot") && !stopped.did("pause"));
    assert_eq!(crate::suspend::get(&stopped.store, RUN).expect("get"), None);
    assert!(stopped.folders().is_empty());
    assert_eq!(stopped.notes(), Vec::<String>::new());
    stopped.finish().await;

    // The run took as many turn commits as a run may.
    let limit = rig(&Setup::on());
    limit.guest_write("workspace/note.txt", b"kiwi");
    for round in 1..=crate::turn_commit::MAX_TURN_COMMITS_PER_RUN {
        let tail = format!("{round:08x}").repeat(8);
        limit
            .store
            .record_turn_commit_pending(RUN, SESSION, round, round as u64, &"cd".repeat(32), &tail)
            .expect("pending");
    }
    limit.end(true).await;
    assert!(!limit.did("create_snapshot") && !limit.did("pause"));
    assert_eq!(
        limit.notes(),
        vec!["suspend skipped: commit limit reached".to_string()]
    );
    assert!(limit.folders().is_empty());
    limit.finish().await;

    // A round that wrote files but has no complete commit.
    let no_commit = rig(&Setup::on());
    no_commit.guest_write("workspace/note.txt", b"kiwi");
    no_commit
        .store
        .record_turn_commit_pending(RUN, SESSION, 1, 1, &"cd".repeat(32), &"01".repeat(32))
        .expect("pending");
    no_commit.end(true).await;
    assert!(!no_commit.did("create_snapshot"));
    assert!(no_commit.did("resume"));
    assert_eq!(
        no_commit.notes(),
        vec!["suspend skipped: files changed after the last commit".to_string()]
    );
    assert_eq!(no_commit.head_files()["workspace/note.txt"], b"kiwi");
    no_commit.finish().await;

    // The SU-R5 reasons.
    let profile = rig(&Setup {
        profile: "prof-1",
        ..Setup::on()
    });
    profile.guest_write("workspace/note.txt", b"kiwi");
    profile.take_turn(1);
    profile.end(true).await;
    assert!(!profile.did("create_snapshot") && !profile.did("pause"));
    assert_eq!(
        profile.notes(),
        vec!["suspend skipped: storage profile prof-1 (only default suspends)".to_string()]
    );
    profile.finish().await;

    let full = rig(&Setup {
        config: Some((true, true, 1024)),
        ..Setup::on()
    });
    full.guest_write("workspace/note.txt", b"kiwi");
    full.take_turn(1);
    full.end(true).await;
    assert!(!full.did("create_snapshot") && !full.did("pause"));
    let notes = full.notes();
    assert_eq!(notes.len(), 1, "{notes:?}");
    assert!(
        notes[0].starts_with("suspend skipped: node snapshot limit (VAMD_SUSPEND_MAX_BYTES 1024;"),
        "{notes:?}"
    );
    assert!(full.folders().is_empty());
    full.finish().await;
}

#[tokio::test]
async fn stop_during_the_end_write_keeps_no_snapshot() {
    need_tools!();
    // The stop is recorded inside the VMM's `create_snapshot`: while the end is writing.
    let rig = rig(&Setup {
        during_write: true,
        ..Setup::on()
    });
    rig.guest_write("workspace/note.txt", b"kiwi");
    rig.take_turn(1);
    rig.end(true).await;

    let history = rig.history();
    let at = |what: &str| history.iter().position(|a| a.starts_with(what));
    assert!(
        at("pause") < at("create_snapshot")
            && at("create_snapshot") < at("resume")
            && at("resume") < at("shutdown"),
        "{history:?}"
    );
    assert_eq!(crate::suspend::get(&rig.store, RUN).expect("get"), None);
    assert!(rig.folders().is_empty(), "{:?}", rig.folders());
    assert_eq!(rig.notes(), Vec::<String>::new());
    // The end went on as it always does: the workspace holds the files.
    assert!(rig
        .store
        .run_workspace_heads(RUN)
        .expect("heads")
        .and_then(|h| h.head_after)
        .is_some());
    assert_eq!(rig.head_files()["workspace/note.txt"], b"kiwi");
    rig.finish().await;
}
