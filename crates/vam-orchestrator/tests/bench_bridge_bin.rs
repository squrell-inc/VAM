//! BB1: runs the real `vamd` binary against the bench-bridge gate.
//!
//! Built without the `bench-bridge` feature, vamd must refuse `VAMD_BENCH_MCP_URL` (any value)
//! before preflight, init, state or listener. Built with it, vamd accepts only a loopback `http`
//! URL and says it is a bench node.

use std::path::Path;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

fn vamd(dir: &Path, args: &[&str], envs: &[(&str, &str)]) -> Command {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_vamd"));
    cmd.env_clear()
        .env("PATH", std::env::var("PATH").unwrap_or_default())
        .env("HOME", dir)
        .env("RUST_LOG", "info")
        .env("VAMD_DB_PATH", dir.join("state/vamd.db"))
        .env("VAMD_SPOOL_DIR", dir.join("spool"))
        .env("VAMD_OTLP_ENABLED", "0")
        .env("VAMD_LISTEN", "127.0.0.1:0")
        .env("VAMD_TELEMETRY_LISTEN", "127.0.0.1:0")
        .current_dir(dir)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    for (k, v) in envs {
        cmd.env(k, v);
    }
    cmd
}

/// Runs vamd until it exits or `limit` passes (then it is killed). Returns (exit code, stdout,
/// stderr); the code is `None` when vamd was still running.
fn run_for(mut cmd: Command, limit: Duration) -> (Option<i32>, String, String) {
    let mut child = cmd.spawn().expect("spawn vamd");
    let start = Instant::now();
    let code = loop {
        if let Some(status) = child.try_wait().expect("try_wait") {
            break status.code();
        }
        if start.elapsed() > limit {
            let _ = child.kill();
            break None;
        }
        std::thread::sleep(Duration::from_millis(50));
    };
    let out = child.wait_with_output().expect("output");
    (
        code,
        String::from_utf8_lossy(&out.stdout).into_owned(),
        String::from_utf8_lossy(&out.stderr).into_owned(),
    )
}

#[cfg(not(feature = "bench-bridge"))]
mod default_build {
    use super::*;

    const REFUSAL: &str = "vamd: VAMD_BENCH_MCP_URL is set, but the bench bridge is not compiled into this vamd (a test-only build option)";

    /// BB-R3.
    #[test]
    fn a_default_vamd_refuses_the_bench_setting() {
        for args in [&[][..], &["--preflight"][..], &["--init"][..]] {
            for value in ["http://127.0.0.1:8765/mcp", ""] {
                let d = tempfile::tempdir().unwrap();
                let (code, out, err) = run_for(
                    vamd(d.path(), args, &[("VAMD_BENCH_MCP_URL", value)]),
                    Duration::from_secs(20),
                );
                assert_eq!(code, Some(1), "{args:?} {value:?}\n{out}\n{err}");
                assert_eq!(err, format!("{REFUSAL}\n"), "{args:?} {value:?}");
                assert!(out.is_empty(), "{args:?}: printed {out}");
                assert!(
                    !d.path().join("state").exists(),
                    "{args:?}: state was opened before the refusal"
                );
            }
        }
    }

    /// `--version` opens nothing, so it stays as it is.
    #[test]
    fn version_still_answers_with_the_setting() {
        let d = tempfile::tempdir().unwrap();
        let (code, out, _) = run_for(
            vamd(d.path(), &["--version"], &[("VAMD_BENCH_MCP_URL", "x")]),
            Duration::from_secs(20),
        );
        assert_eq!(code, Some(0));
        assert!(out.starts_with("vamd"), "{out}");
    }
}

#[cfg(feature = "bench-bridge")]
mod bench_build {
    use super::*;

    const USAGE: &str =
        "vamd: VAMD_BENCH_MCP_URL must be a loopback http URL such as http://127.0.0.1:PORT/mcp";

    /// BB-R4.
    #[test]
    fn a_bench_vamd_refuses_a_non_loopback_url() {
        for value in [
            "",
            "https://127.0.0.1:8765/mcp",
            "http://localhost:8765/mcp",
            "http://10.1.2.3:8765/mcp",
            "http://127.0.0.1/mcp",
        ] {
            for args in [&[][..], &["--preflight"][..]] {
                let d = tempfile::tempdir().unwrap();
                let (code, out, err) = run_for(
                    vamd(d.path(), args, &[("VAMD_BENCH_MCP_URL", value)]),
                    Duration::from_secs(20),
                );
                assert_eq!(code, Some(1), "{value:?} {args:?}\n{out}\n{err}");
                assert_eq!(err, format!("{USAGE}\n"), "{value:?} {args:?}");
                assert!(
                    !d.path().join("state").exists(),
                    "{value:?}: state was opened before the refusal"
                );
            }
        }
    }

    /// BB-R5: the banner with the setting, and no word of the bridge without it.
    #[test]
    fn a_bench_vamd_says_it_is_a_bench_node() {
        let banner = "BENCH BRIDGE MODE: https://bench-bridge.invalid/mcp is served by http://127.0.0.1:8765/mcp; test node only";
        let d = tempfile::tempdir().unwrap();
        let (_, out, err) = run_for(
            vamd(
                d.path(),
                &[],
                &[("VAMD_BENCH_MCP_URL", "http://127.0.0.1:8765/mcp")],
            ),
            Duration::from_secs(8),
        );
        let logs = format!("{out}\n{err}");
        assert!(!logs.contains("must be a loopback"), "{logs}");
        assert_eq!(logs.matches(banner).count(), 1, "banner once in:\n{logs}");

        let d = tempfile::tempdir().unwrap();
        let (_, out, err) = run_for(vamd(d.path(), &[], &[]), Duration::from_secs(8));
        let logs = format!("{out}\n{err}");
        assert!(!logs.contains("BENCH BRIDGE"), "{logs}");
        assert!(!logs.contains("bench-bridge.invalid"), "{logs}");
    }
}
