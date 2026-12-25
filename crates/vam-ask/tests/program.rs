//! The program itself: its request comes from its input (agent-apps UA-R99), and the watchdog ends
//! a step that SQLite does not interrupt (UA-R85).

use std::io::Write;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use serde_json::{json, Value};

fn run(input: &str) -> (bool, String) {
    let mut child = Command::new(env!("CARGO_BIN_EXE_vam-ask"))
        .env_clear()
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(input.as_bytes())
        .unwrap();
    let out = child.wait_with_output().unwrap();
    (out.status.success(), String::from_utf8(out.stdout).unwrap())
}

fn question(folder: &std::path::Path, query: &str) -> String {
    json!({
        "app_folder": folder, "data_folder": "data", "file": null, "query": query,
        "notes": {}, "copy_folder": null, "limit_ms": 10_000,
    })
    .to_string()
}

#[test]
fn the_request_is_read_from_the_input() {
    let dir = tempfile::tempdir().unwrap();
    let folder = dir.path().canonicalize().unwrap();
    std::fs::create_dir(folder.join("data")).unwrap();
    rusqlite::Connection::open(folder.join("data/a.db"))
        .unwrap()
        .execute_batch("CREATE TABLE t (a); INSERT INTO t VALUES (5)")
        .unwrap();
    let (ok, out) = run(&question(&folder, "SELECT a, sqlite_version() FROM t"));
    assert!(ok);
    let answer: Value = serde_json::from_str(&out).unwrap();
    assert_eq!(answer["rows"]["rows"][0][0], 5);
    assert_eq!(
        answer["rows"]["rows"][0][1],
        rusqlite::version(),
        "the SQLite that vamd uses"
    );

    let (ok, out) = run("SELECT 1");
    assert!(!ok && out.is_empty());

    // Each `instr` is one step for SQLite and takes seconds; it looks at the clock after 1,000.
    let step = "instr(printf('%.*c', 900000, 'a'), printf('%.*c', 450000, 'a') || 'b')";
    let step = format!("SELECT {}", [step; 12].join(" + "));
    let started = Instant::now();
    let (ok, out) = run(&question(&folder, &step));
    assert!(ok);
    assert_eq!(out, r#"{"stopped":{"why":"too_slow"}}"#);
    assert!(started.elapsed() < Duration::from_secs(7));
}
