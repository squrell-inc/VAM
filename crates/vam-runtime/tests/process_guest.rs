//! The real `vam-runtime` binary built with `process-guest`, run as a host
//! child process. Compiled only with the feature (test-only build).
#![cfg(all(feature = "process-guest", unix))]

use prost::Message;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use vam_spec::v1::{
    ResumeFromSnapshotRequest, RunAppHandlerRequest, RunAppHandlerResponse, ShutdownRequest,
    VsockEnvelope,
};
use vam_vsock::frame::{Frame, FrameType};
use vam_vsock::{
    handle_registration_handshake, host_dial, host_ping, ChallengeRegistry,
    DevChallengeOnlyVerifier, HostListener,
};

const INSTANCE: &str = "urn:vam:agent:process-guest-test";

fn guest(envs: &[(&str, &str)]) -> Command {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_vam-runtime"));
    cmd.env_clear()
        .env("PATH", "/usr/bin:/bin")
        .envs(envs.iter().copied())
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    cmd
}

fn wait_exit(child: &mut Child, within: Duration) -> Option<i32> {
    let start = Instant::now();
    while start.elapsed() < within {
        if let Ok(Some(status)) = child.try_wait() {
            return status.code();
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    let _ = child.kill();
    None
}

#[test]
fn refuses_to_start_without_its_transport_variable() {
    let mut child = guest(&[]).spawn().unwrap();
    assert_eq!(wait_exit(&mut child, Duration::from_secs(10)), Some(2));
}

#[test]
fn refuses_a_missing_directory_and_a_wildcard_egress_address() {
    let dir = tempfile::tempdir().unwrap();
    let base = dir.path().join("gone/vsock.socket");
    let mut child = guest(&[
        ("VAM_GUEST_VSOCK_UDS", base.to_str().unwrap()),
        ("VAM_INSTANCE_ID", INSTANCE),
        ("VAM_GUEST_CID", "42"),
    ])
    .spawn()
    .unwrap();
    assert_eq!(wait_exit(&mut child, Duration::from_secs(10)), Some(2));

    let base = dir.path().join("vsock.socket");
    let sock = dir.path().join("egress.sock");
    let mut child = guest(&[
        ("VAM_GUEST_VSOCK_UDS", base.to_str().unwrap()),
        ("VAM_INSTANCE_ID", INSTANCE),
        ("VAM_GUEST_CID", "42"),
        ("VAM_EGRESS_PROXY_SOCK", sock.to_str().unwrap()),
        ("VAM_EGRESS_PROXY_ADDR", "0.0.0.0:3128"),
    ])
    .spawn()
    .unwrap();
    assert_eq!(wait_exit(&mut child, Duration::from_secs(10)), Some(2));
    assert!(!base.exists(), "a refused guest binds nothing");
}

async fn rpc(
    base: &std::path::Path,
    method: &str,
    payload: Vec<u8>,
) -> Result<VsockEnvelope, String> {
    let mut stream = host_dial(base, 52).await.map_err(|e| e.to_string())?;
    let env = VsockEnvelope {
        method: method.to_string(),
        correlation_id: 9,
        payload,
        error: None,
        trace_context: None,
    };
    let frame = Frame {
        frame_type: FrameType::ControlGrpc,
        correlation_id: 9,
        payload: env.encode_to_vec().into(),
    };
    frame
        .write_to(&mut stream)
        .await
        .map_err(|e| e.to_string())?;
    let mut resp = Frame::read_from(&mut stream)
        .await
        .map_err(|e| e.to_string())?;
    // A response over one frame arrives as `Stdout` chunks of the envelope.
    if resp.frame_type == FrameType::Stdout {
        let mut whole = vam_vsock::frame::MessageReassembler::new(1 << 20);
        loop {
            if let Some(bytes) = whole.handle_frame(&resp).map_err(|e| e.to_string())? {
                resp.payload = bytes;
                break;
            }
            resp = Frame::read_from(&mut stream)
                .await
                .map_err(|e| e.to_string())?;
        }
    }
    let _ = stream.shutdown().await;
    let mut sink = Vec::new();
    let _ = stream.read_to_end(&mut sink).await;
    VsockEnvelope::decode(&*resp.payload).map_err(|e| e.to_string())
}

#[tokio::test]
async fn registers_over_uds_answers_rpcs_and_exits_on_shutdown() {
    let dir = tempfile::tempdir().unwrap();
    let base = dir.path().join("vam-vsock-test.socket");
    let host_listener = HostListener::bind(&base, 52).await.unwrap();

    let mut child = guest(&[
        ("VAM_GUEST_VSOCK_UDS", base.to_str().unwrap()),
        ("VAM_INSTANCE_ID", INSTANCE),
        ("VAM_GUEST_CID", "42"),
        ("VAM_WORKSPACE_ROOT", dir.path().to_str().unwrap()),
    ])
    .spawn()
    .unwrap();

    let reg = tokio::time::timeout(Duration::from_secs(10), host_listener.accept())
        .await
        .expect("guest dialed <base>_52")
        .unwrap();
    handle_registration_handshake(
        reg,
        INSTANCE,
        42,
        &ChallengeRegistry::new(),
        &DevChallengeOnlyVerifier,
    )
    .await
    .unwrap();

    // Host to guest through <base> with CONNECT 52, the Firecracker layout.
    let stream = host_dial(&base, 52).await.unwrap();
    host_ping(stream, 1, INSTANCE, Duration::from_secs(2))
        .await
        .unwrap();

    // Snapshot restore (mounts, entropy, clock) does not exist in this build.
    let resp = rpc(
        &base,
        "ResumeFromSnapshot",
        ResumeFromSnapshotRequest {
            entropy: vec![0; 256],
            ..Default::default()
        }
        .encode_to_vec(),
    )
    .await
    .unwrap();
    assert_eq!(resp.error.map(|e| e.code), Some(12), "UNIMPLEMENTED");

    // RunAppHandler through the real dispatcher: a handler's state lands in the snapshot, or
    // (kernel without Landlock ABI 4) the call is refused as UNAVAILABLE and nothing runs.
    let app = dir.path().join("app");
    std::fs::create_dir(&app).unwrap();
    let resp = rpc(
        &base,
        "RunAppHandler",
        RunAppHandlerRequest {
            argv: ["sh", "-c", r#"echo '{"ok":true,"state":{"n":1}}'"#]
                .map(String::from)
                .to_vec(),
            cwd: app.to_str().unwrap().to_string(),
            timeout: Some(prost_types::Duration {
                seconds: 10,
                nanos: 0,
            }),
            snapshot_path: "snapshot.json".to_string(),
            ..Default::default()
        }
        .encode_to_vec(),
    )
    .await
    .unwrap();
    assert_eq!(resp.method, "RunAppHandlerResponse");
    let resp_available = resp.error.is_none();
    if let Some(err) = resp.error {
        assert_eq!(err.code, 14, "{}", err.message);
        assert!(err.message.starts_with("machine_unavailable"));
        assert!(!app.join("snapshot.json").exists());
    } else {
        let r = RunAppHandlerResponse::decode(&*resp.payload).unwrap();
        assert_eq!(r.exit_code, 0);
        assert!(r.snapshot_written, "{}", r.snapshot_error);
        let written = std::fs::read(app.join("snapshot.json")).unwrap();
        assert_eq!(
            serde_json::from_slice::<serde_json::Value>(&written).unwrap(),
            serde_json::json!({"n": 1})
        );
    }

    // Output up to 256 KiB comes back whole (a chunked stream: it is over one frame); more is
    // cut at the cap and flagged.
    if resp_available {
        for (bytes, want_len, truncated) in [(262_144, 262_144, false), (300_000, 262_144, true)] {
            let resp = rpc(
                &base,
                "RunAppHandler",
                RunAppHandlerRequest {
                    argv: [
                        "sh".to_string(),
                        "-c".to_string(),
                        format!("head -c {bytes} /dev/zero | tr '\\0' 'b'"),
                    ]
                    .to_vec(),
                    cwd: app.to_str().unwrap().to_string(),
                    timeout: Some(prost_types::Duration {
                        seconds: 10,
                        nanos: 0,
                    }),
                    max_output_bytes: 256 * 1024,
                    ..Default::default()
                }
                .encode_to_vec(),
            )
            .await
            .unwrap();
            assert!(resp.error.is_none(), "{:?}", resp.error);
            let r = RunAppHandlerResponse::decode(&*resp.payload).unwrap();
            assert_eq!(r.stdout.len(), want_len);
            assert_eq!(r.stdout_truncated, truncated);
        }
    }

    let shutdown = ShutdownRequest {
        reason: "test".to_string(),
        grace_period: Some(prost_types::Duration {
            seconds: 0,
            nanos: 0,
        }),
    };
    let resp = rpc(&base, "Shutdown", shutdown.encode_to_vec())
        .await
        .unwrap();
    assert!(resp.error.is_none());
    assert_eq!(wait_exit(&mut child, Duration::from_secs(10)), Some(0));
    assert!(!base.exists(), "the guest removes its own socket on exit");
}
