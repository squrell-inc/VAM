//! SPIKE ONLY (phase 5b, AD-5b.3 to AD-5b.5). Never merged: the spike PR stays open.
//!
//! Kills a guest while a SQLite write loop runs in the data folder and checks what
//! a stop would keep: HEAD composed as the session's start HEAD (no turn commit is
//! taken here) plus the newest acknowledged data checkpoint of the folder HEAD
//! names. The guest side is `scripts/spike/ad-writer.py` driven by
//! `vam_runtime::ad_spike`.
//!
//! Env (all optional):
//! - `KILLS`    kills in this job (default 10). The workflow gives each shard `KILLS/2`.
//! - `MODE`     `journal` or `wal` (default `wal`).
//! - `SHARD`    shard number, mixed into the seed (default 0).
//! - `SEED`     base seed (default 1). The seed goes in the PR body.
//! - `BACKEND`  `ext4` (Firecracker, needs KVM) or `directory` (process guest, no KVM).
//! - `FALLBACK` `1` measures the design's fallback: a reflink copy of the image per call.
//! - `RUNS`     timing runs per size (default 20).
//! - `AD_OUT_DIR` where `ad-5b-kills.jsonl` and `ad-5b-timing.json` go (default `target/ad-spike`).
//!
//! Tests: `ad_kill_harness` (AD-R1, R2, R6), `ad_manifest_edit` (AD-R7),
//! `ad_timing` (AD-R3, R4, R5). With `BACKEND=directory` they are AD-R8 and need
//! `--features process-guest` and `VAMD_PROCESS_GUEST_BIN` (the guest built with
//! `--features process-guest`).
#![allow(dead_code)]

use std::collections::BTreeSet;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use serde_json::json;
use vam_core::CidAllocator;
use vam_network::NetResourcePool;
use vam_orchestrator::manager::{run_manager_loop, SessionManager};
use vam_orchestrator::secrets::SecretsVault;
use vam_orchestrator::workflow::SqliteWorkflowStore;
use vam_orchestrator::VmmFactory;
use vam_spec::v1::{ExecutionLease, ResourceId};
use vam_storage::{MerkleManifest, WorkspaceManager};

const WRITER: &str = include_str!("../../../scripts/spike/ad-writer.py");
const DATA_DIR: &str = "data/notes";
const SECOND_DIR: &str = "data/second";

fn env_or(name: &str, default: &str) -> String {
    std::env::var(name)
        .ok()
        .filter(|v| !v.is_empty())
        .unwrap_or_else(|| default.to_string())
}

fn env_u64(name: &str, default: u64) -> u64 {
    env_or(name, &default.to_string())
        .parse()
        .unwrap_or_else(|_| panic!("{name} must be a number"))
}

fn out_dir() -> PathBuf {
    let dir = PathBuf::from(env_or("AD_OUT_DIR", "target/ad-spike"));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// splitmix64: the seeded source of the kill delays.
fn splitmix(state: &mut u64) -> u64 {
    *state = state.wrapping_add(0x9E37_79B9_7F4A_7C15);
    let mut z = *state;
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    z ^ (z >> 31)
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Backend {
    Ext4,
    Directory,
}

impl Backend {
    fn from_env() -> Self {
        match env_or("BACKEND", "ext4").as_str() {
            "ext4" => Backend::Ext4,
            "directory" => Backend::Directory,
            other => panic!("BACKEND must be ext4 or directory, got {other}"),
        }
    }
    fn name(self) -> &'static str {
        match self {
            Backend::Ext4 => "ext4",
            Backend::Directory => "directory",
        }
    }
}

struct Node {
    store: Arc<SqliteWorkflowStore>,
    manager: SessionManager,
    workspaces: Arc<WorkspaceManager>,
    backend: Backend,
    _loop: tokio::task::JoinHandle<()>,
    _root: tempfile::TempDir,
}

fn lane_path(name: &str) -> PathBuf {
    match std::env::var(name) {
        Ok(v) if !v.is_empty() => PathBuf::from(v),
        _ => panic!("{name} is not set; run via scripts/e2e/firecracker-assets.sh --env-file"),
    }
}

fn vmm_factory(backend: Backend, #[allow(unused)] root: &Path) -> VmmFactory {
    match backend {
        #[cfg(target_os = "linux")]
        Backend::Ext4 => {
            let firecracker_bin = lane_path("VAMD_FIRECRACKER_BIN");
            let jailer_bin = lane_path("VAMD_JAILER_BIN");
            Arc::new(move |id, cid| {
                Box::new(vam_core::FirecrackerVmm::new(
                    id.to_string(),
                    firecracker_bin.clone(),
                    jailer_bin.clone(),
                    false,
                    cid,
                ))
            })
        }
        #[cfg(feature = "process-guest")]
        Backend::Directory => {
            let mode = vam_orchestrator::process_mode::ProcessMode {
                guest_bin: lane_path("VAMD_PROCESS_GUEST_BIN"),
                state_root: root.join("process-state"),
                connector_endpoints: Default::default(),
                marketplace_urls: Default::default(),
            };
            std::fs::create_dir_all(&mode.state_root).unwrap();
            vam_orchestrator::process_mode::vmm_factory(&mode)
        }
        #[allow(unreachable_patterns)]
        other => panic!("backend {other:?} is not built into this test binary"),
    }
}

async fn start_node(backend: Backend) -> Node {
    let _ = vam_orchestrator::signing::install(vam_orchestrator::signing::NodeKeys::ephemeral());
    let root = tempfile::tempdir().unwrap();
    std::env::set_var("VAM_DRIVE9_ROOT", root.path().join("drive9"));
    std::env::set_var("VAM_SNAPSHOT_ROOT", root.path().join("snapshots"));
    std::fs::create_dir_all(root.path().join("drive9")).unwrap();
    std::fs::create_dir_all(root.path().join("snapshots")).unwrap();
    let store = Arc::new(SqliteWorkflowStore::in_memory().unwrap());
    let cids = Arc::new(CidAllocator::default());
    let factory = vmm_factory(backend, root.path());
    let (manager, cmd_rx) = SessionManager::new(store.clone(), cids.clone(), factory.clone());
    let (workspaces, catalog) = match backend {
        Backend::Ext4 => vam_orchestrator::manager::drive9_runtime().unwrap(),
        #[cfg(feature = "process-guest")]
        Backend::Directory => {
            vam_orchestrator::manager::drive9_runtime_with(vam_storage::Drive9Backend::Directory)
                .unwrap()
        }
        #[allow(unreachable_patterns)]
        _ => panic!("backend not built into this test binary"),
    };
    let handle = tokio::spawn(run_manager_loop(
        store.clone(),
        SecretsVault::for_tests(store.clone()),
        cids,
        factory,
        workspaces.clone(),
        catalog,
        Arc::new(NetResourcePool::for_tests()),
        cmd_rx,
        vam_telemetry::TelemetryCapture::default(),
    ));
    Node {
        store,
        manager,
        workspaces,
        backend,
        _loop: handle,
        _root: root,
    }
}

fn lease_for(label: &str) -> ExecutionLease {
    ExecutionLease {
        run_id: Some(ResourceId {
            urn: format!("urn:vam:run:local.vam.dev/acme/ad-{label}"),
        }),
        step_id: format!("ad-step-{label}"),
        attempt_id: Some(ResourceId {
            urn: format!("urn:vam:attempt:local.vam.dev/acme/ad-attempt-{label}"),
        }),
        lease_id: Some(ResourceId {
            urn: format!("urn:vam:lease:local.vam.dev/acme/ad-lease-{label}"),
        }),
        lifecycle_generation: 1,
        fencing_token: vec![1],
        expires_at: Some(prost_types::Timestamp {
            seconds: 4_102_444_800,
            nanos: 0,
        }),
        idempotency_key: format!("ad-idemp-{label}"),
    }
}

/// Seeds the workspace HEAD: the app manifest naming the data folder, the
/// writer script, a placeholder in the folder, and `pad_mib` of filler outside it
/// (so the session image is big enough for a large data folder).
fn seed_head(node: &Node, workspace_id: &str, pad_mib: u64) {
    let put = |rel: &str, bytes: &[u8]| {
        node.workspaces
            .spike_put_head_file(workspace_id, rel, bytes)
            .unwrap();
    };
    put(
        "apps/notes/app.json",
        format!(r#"{{"data": {{"dir": "{DATA_DIR}"}}}}"#).as_bytes(),
    );
    put("scripts/ad-writer.py", WRITER.as_bytes());
    put(&format!("{DATA_DIR}/.keep"), b"");
    let block = vec![0u8; 16 * 1024 * 1024];
    for i in 0..pad_mib.div_ceil(16) {
        put(&format!("pad/p{i}.bin"), &block);
    }
}

/// Where the guest sees the workspace.
fn guest_root(node: &Node, session_id: &str) -> PathBuf {
    match node.backend {
        Backend::Ext4 => PathBuf::from("/mnt/drive9"),
        Backend::Directory => node
            .workspaces
            .layout()
            .session_dir(session_id)
            .join("materialized"),
    }
}

fn writer_prompt(root: &Path, mode: &str, rows: u32, fill_mb: u32, r7: bool) -> String {
    format!(
        "ad-spike-writer:{}:{}:{mode}:{rows}:{fill_mb}{}",
        root.join("scripts/ad-writer.py").display(),
        root.join(DATA_DIR).join("app.db").display(),
        if r7 { ":r7" } else { "" }
    )
}

struct Started {
    session_id: String,
    vm_id: String,
    workspace_id: String,
    pid: u32,
    task: tokio::task::JoinHandle<Result<vam_spec::v1::TaskOutcome, String>>,
}

/// One writer run: what the guest does and how big its image must be.
struct Spec<'a> {
    label: &'a str,
    mode: &'a str,
    rows: u32,
    fill_mb: u32,
    pad_mib: u64,
    r7: bool,
    timeout_secs: u64,
}

async fn start_run(node: &Node, spec: Spec<'_>) -> Started {
    let Spec {
        label,
        mode,
        rows,
        fill_mb,
        pad_mib,
        r7,
        timeout_secs,
    } = spec;
    // URN segments are lowercase. The nonce keeps ids unique across test
    // processes on one host: a guest left by an earlier, failed process must
    // not answer this one's VMM socket.
    let label = &format!("{}-{}", label.to_lowercase(), run_nonce());
    let workspace_id = format!("ad-ws-{label}");
    let session_id = format!("ad-sess-{label}");
    let vm_id = format!("ad-vm-{label}");
    seed_head(node, &workspace_id, pad_mib);
    node.manager
        .create_session(
            session_id.clone(),
            None,
            vm_id.clone(),
            workspace_id.clone(),
            "default".to_string(),
            None,
        )
        .await
        .expect("create_session");
    let run_urn = format!("urn:vam:run:local.vam.dev/acme/ad-{label}");
    node.store
        .create_run(&ResourceId {
            urn: run_urn.clone(),
        })
        .unwrap();
    node.store
        .set_run_session_id(&run_urn, &session_id)
        .unwrap();
    let record = node.store.load_session(&session_id).unwrap();
    let pid = record.vmm_pid.expect("a running guest has a pid");
    let prompt = writer_prompt(&guest_root(node, &session_id), mode, rows, fill_mb, r7);
    let uds = PathBuf::from(format!("/tmp/vam-vsock-{vm_id}.socket"));
    let lease = lease_for(label);
    let task = tokio::spawn(async move {
        vam_orchestrator::driver::run_task_on_guest(uds, &lease, &prompt, None, timeout_secs).await
    });
    Started {
        session_id,
        vm_id,
        workspace_id,
        pid,
        task,
    }
}

/// Six hex digits, fixed for this test process.
fn run_nonce() -> &'static str {
    static NONCE: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    NONCE.get_or_init(|| {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.subsec_nanos())
            .unwrap_or(0);
        format!(
            "{:06x}",
            (nanos ^ std::process::id().rotate_left(12)) & 0xff_ffff
        )
    })
}

fn sigkill(pid: u32) {
    // SAFETY: plain signal to a process this test started through the manager.
    unsafe {
        libc::kill(pid as i32, libc::SIGKILL);
        libc::kill(-(pid as i32), libc::SIGKILL);
    }
}

async fn wait_gone(pid: u32) {
    let end = Instant::now() + Duration::from_secs(10);
    while Instant::now() < end {
        let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).unwrap_or_default();
        // Gone, or a zombie nobody has reaped yet.
        if stat.is_empty()
            || stat
                .rsplit(')')
                .next()
                .unwrap_or("")
                .trim()
                .starts_with('Z')
        {
            return;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

/// What a read of the data folder showed.
#[derive(Debug, Default)]
struct Check {
    read_err: Option<String>,
    integrity_ok: bool,
    ids: BTreeSet<i64>,
    files: Vec<String>,
}

/// Writes the folder's files from the manifest into a temp dir and opens the db.
fn check_manifest(ws: &WorkspaceManager, manifest: &MerkleManifest, dir: &str) -> Check {
    let tmp = tempfile::tempdir().unwrap();
    let mut check = Check::default();
    let prefix = format!("{dir}/");
    for file in manifest
        .files
        .iter()
        .filter(|f| f.path.starts_with(&prefix))
    {
        check.files.push(file.path.clone());
        let dest = tmp.path().join(&file.path);
        std::fs::create_dir_all(dest.parent().unwrap()).unwrap();
        match ws.read_manifest_file(file) {
            Ok(bytes) => std::fs::write(&dest, bytes).unwrap(),
            Err(e) => {
                check.read_err = Some(e.to_string());
                return check;
            }
        }
    }
    let db = tmp.path().join(dir).join("app.db");
    if !db.exists() {
        // Nothing was captured: no db, no acked write can be missing from it.
        check.integrity_ok = true;
        return check;
    }
    match rusqlite::Connection::open(&db) {
        Ok(con) => {
            let ok: Result<String, _> = con.query_row("PRAGMA integrity_check", [], |r| r.get(0));
            check.integrity_ok = matches!(ok.as_deref(), Ok("ok"));
            if let Ok(mut stmt) = con.prepare("SELECT id FROM t WHERE id > 0") {
                if let Ok(rows) = stmt.query_map([], |r| r.get::<_, i64>(0)) {
                    check.ids = rows.flatten().collect();
                }
            }
        }
        Err(e) => check.read_err = Some(e.to_string()),
    }
    check
}

/// A kill, composed and checked. Returns the JSON line and whether it passed.
async fn kill_and_check(
    node: &Node,
    s: &Started,
    delay_ms: u64,
    until_ack: Option<usize>,
    meta: serde_json::Value,
) -> (serde_json::Value, bool) {
    match until_ack {
        Some(n) => {
            let end = Instant::now() + Duration::from_secs(120);
            while node.workspaces.data_checkpoint_acks(&s.session_id).len() < n
                && Instant::now() < end
            {
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
        }
        None => tokio::time::sleep(Duration::from_millis(delay_ms)).await,
    }
    sigkill(s.pid);
    wait_gone(s.pid).await;
    s.task.abort();

    let acks = node.workspaces.data_checkpoint_acks(&s.session_id);
    let acked: BTreeSet<i64> = acks.iter().map(|(id, _)| *id as i64).collect();
    // The folders come from HEAD at session start (HEAD has not moved).
    let dirs = node.workspaces.head_data_dirs(&s.workspace_id).unwrap();
    let composed =
        node.workspaces
            .compose_with_data_checkpoint(&s.session_id, &s.workspace_id, None, &dirs);
    let mut line = meta;
    line["backend"] = json!(node.backend.name());
    line["delay_ms"] = json!(delay_ms);
    line["acks"] = json!(acks.len());
    line["last_ack"] = json!(acks.last().map(|a| a.0));
    line["dirs"] = json!(dirs);
    let pass;
    match composed {
        Err(e) => {
            line["compose_err"] = json!(e.to_string());
            pass = false;
        }
        Ok(manifest) => {
            let kept = check_manifest(&node.workspaces, &manifest, DATA_DIR);
            let missing: Vec<_> = acked.difference(&kept.ids).copied().collect();
            line["integrity_ok"] = json!(kept.integrity_ok);
            line["missing_acked"] = json!(missing.len());
            line["read_err"] = json!(kept.read_err);
            // AD-R7: a folder the guest named later must not be kept.
            let second = manifest
                .files
                .iter()
                .filter(|f| f.path.starts_with(&format!("{SECOND_DIR}/")))
                .count();
            line["second_dir_files_kept"] = json!(second);
            pass =
                kept.read_err.is_none() && kept.integrity_ok && missing.is_empty() && second == 0;
        }
    }
    // AD-R6: the same folder read from the live, unfrozen image.
    let live = node
        .workspaces
        .read_live_data_dirs(&s.session_id, &s.workspace_id, &dirs);
    match live {
        Err(e) => {
            line["live"] = json!({"read_err": e.to_string(), "failed": true});
        }
        Ok(manifest) => {
            let c = check_manifest(&node.workspaces, &manifest, DATA_DIR);
            let missing = acked.difference(&c.ids).count();
            let max_live = c.ids.iter().next_back().copied().unwrap_or(0);
            let max_ack = acked.iter().next_back().copied().unwrap_or(0);
            line["live"] = json!({
                "read_err": c.read_err,
                "integrity_ok": c.integrity_ok,
                "missing_acked": missing,
                "failed": c.read_err.is_some() || !c.integrity_ok || missing > 0,
            });
            // Which part of the loop the kill hit: rows past the last ack mean it
            // fell between a commit and its acknowledgement (mid-commit or frozen).
            line["phase"] = json!(if acks.is_empty() {
                "before_first_ack"
            } else if max_live > max_ack {
                "rows_past_last_ack"
            } else {
                "at_last_ack"
            });
        }
    }
    line["pass"] = json!(pass);
    let _ = node.manager.terminate_session(s.session_id.clone()).await;
    (line, pass)
}

fn append_line(file: &str, line: &serde_json::Value) {
    let mut f = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(out_dir().join(file))
        .unwrap();
    writeln!(f, "{line}").unwrap();
}

fn step_summary(text: &str) {
    println!("{text}");
    if let Ok(path) = std::env::var("GITHUB_STEP_SUMMARY") {
        if let Ok(mut f) = std::fs::OpenOptions::new().append(true).open(path) {
            let _ = writeln!(f, "{text}");
        }
    }
}

/// AD-R1, AD-R2, AD-R6 (and AD-R8 on the directory backend): random kills.
#[tokio::test]
#[ignore = "needs KVM (BACKEND=ext4) or a process guest: spike workflow"]
async fn ad_kill_harness() {
    let backend = Backend::from_env();
    let kills = env_u64("KILLS", 10);
    let mode = env_or("MODE", "wal");
    let shard = env_u64("SHARD", 0);
    let seed = env_u64("SEED", 1);
    let fallback = env_or("FALLBACK", "0") == "1";
    std::env::set_var("VAM_AD_SPIKE_FALLBACK", if fallback { "1" } else { "0" });
    let node = start_node(backend).await;
    let (mut passed, mut live_failed, mut with_ack, mut phases) = (
        0u64,
        0u64,
        0u64,
        std::collections::BTreeMap::<String, u64>::new(),
    );
    let mut rng = seed ^ shard.wrapping_mul(0xA5A5_5A5A_1234_5678);
    for i in 0..kills {
        // 0.2 to 5 s into the loop, uniform.
        let delay_ms = 200 + splitmix(&mut rng) % 4800;
        let label = format!("{mode}-{shard}-{i}");
        let s = start_run(
            &node,
            Spec {
                label: &label,
                mode: &mode,
                rows: 100_000,
                fill_mb: 0,
                pad_mib: 0,
                r7: false,
                timeout_secs: 600,
            },
        )
        .await;
        let meta =
            json!({"mode": mode, "shard": shard, "seed": seed, "i": i, "fallback": fallback});
        let (line, pass) = kill_and_check(&node, &s, delay_ms, None, meta).await;
        append_line("ad-5b-kills.jsonl", &line);
        passed += pass as u64;
        live_failed += (line["live"]["failed"] == true) as u64;
        with_ack += (line["acks"].as_u64().unwrap_or(0) > 0) as u64;
        *phases
            .entry(line["phase"].as_str().unwrap_or("unknown").to_string())
            .or_default() += 1;
        if !pass {
            eprintln!("FAILED RUN {line}");
        }
    }
    step_summary(&format!(
        "### AD kill harness: backend={} mode={mode} shard={shard} seed={seed} fallback={fallback}\n\n\
         | kills | composed HEAD passed (AD-R1, R2) | runs with an ack | live image failed (AD-R6) |\n|---|---|---|---|\n\
         | {kills} | {passed} | {with_ack} | {live_failed} |\n\nPhases hit: {phases:?}\n",
        backend.name()
    ));
    assert_eq!(
        passed, kills,
        "a composed HEAD failed; see ad-5b-kills.jsonl"
    );
}

/// AD-R7 (and AD-R8 on the directory backend): the guest names a second folder.
#[tokio::test]
#[ignore = "needs KVM (BACKEND=ext4) or a process guest: spike workflow"]
async fn ad_manifest_edit() {
    let backend = Backend::from_env();
    let mode = env_or("MODE", "wal");
    let node = start_node(backend).await;
    let s = start_run(
        &node,
        Spec {
            label: &format!("r7-{mode}"),
            mode: &mode,
            rows: 100_000,
            fill_mb: 0,
            pad_mib: 0,
            r7: true,
            timeout_secs: 600,
        },
    )
    .await;
    let meta = json!({"case": "AD-R7", "mode": mode});
    // The edit lands at row 3, before checkpoint 3: kill after the 5th ack.
    let (line, pass) = kill_and_check(&node, &s, 0, Some(5), meta).await;
    append_line("ad-5b-kills.jsonl", &line);
    step_summary(&format!(
        "### AD-R7 manifest edit: backend={} pass={pass}\n\n`{line}`\n",
        backend.name()
    ));
    assert!(pass, "{line}");
    assert_eq!(
        line["dirs"],
        json!([DATA_DIR]),
        "only HEAD's folder is kept"
    );
}

fn median(sorted: &[f64]) -> f64 {
    sorted[sorted.len() / 2]
}

/// AD-R3, AD-R4 (and AD-R5 with FALLBACK=1): freeze plus subtree read.
#[tokio::test]
#[ignore = "needs KVM (BACKEND=ext4) or a process guest: spike workflow"]
async fn ad_timing() {
    let backend = Backend::from_env();
    let runs = env_u64("RUNS", 20) as u32;
    let fallback = env_or("FALLBACK", "0") == "1";
    std::env::set_var("VAM_AD_SPIKE_FALLBACK", if fallback { "1" } else { "0" });
    let node = start_node(backend).await;
    let mut report = serde_json::Map::new();
    let mut all_pass = true;
    for (name, fill_mb, pad_mib, limit_ms) in [
        ("10MB", 10u32, 0u64, 150.0f64),
        ("256MiB", 256, 384, 5000.0),
    ] {
        let label = format!("timing-{name}-{}", if fallback { "fb" } else { "main" });
        let s = start_run(
            &node,
            Spec {
                label: &label,
                mode: "wal",
                rows: runs,
                fill_mb,
                pad_mib,
                r7: false,
                timeout_secs: 1800,
            },
        )
        .await;
        let outcome = s.task.await.unwrap().expect("the writer task ends");
        // End the guest before any assert, so a failure leaves no VM behind.
        let _ = node.manager.terminate_session(s.session_id.clone()).await;
        let micros: Vec<f64> = outcome
            .output
            .as_ref()
            .and_then(|o| o.fields.get("checkpoint_micros"))
            .and_then(|v| match &v.kind {
                Some(prost_types::value::Kind::StringValue(t)) => Some(t.clone()),
                _ => None,
            })
            .map(|t| {
                t.trim_matches(|c| c == '[' || c == ']')
                    .split(',')
                    .filter_map(|n| n.trim().parse::<f64>().ok())
                    .map(|us| us / 1000.0)
                    .collect()
            })
            .unwrap_or_default();
        assert!(
            micros.len() as u32 >= runs,
            "{name}: only {} checkpoints timed (state {}, error {:?}, output {:?})",
            micros.len(),
            outcome.state,
            outcome.error,
            outcome.output
        );
        let mut sorted = micros.clone();
        sorted.sort_by(|a, b| a.partial_cmp(b).unwrap());
        let (med, slowest) = (median(&sorted), *sorted.last().unwrap());
        let pass = slowest < limit_ms;
        all_pass &= pass;
        report.insert(
            name.to_string(),
            json!({"runs": micros.len(), "median_ms": med, "slowest_ms": slowest,
                   "limit_ms": limit_ms, "pass": pass, "all_ms": micros}),
        );
    }
    let report =
        json!({"backend": backend.name(), "fallback": fallback, "sizes": report, "pass": all_pass});
    std::fs::write(out_dir().join("ad-5b-timing.json"), report.to_string()).unwrap();
    step_summary(&format!(
        "### AD timing: backend={} fallback={fallback}\n\n```json\n{report}\n```\n",
        backend.name()
    ));
    // Timing reports pass or fail; the criterion is judged in the PR body, so a
    // slow run does not fail the job.
}
