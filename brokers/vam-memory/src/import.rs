//! `vam-memory-broker import` (bench builds only, MBM-R2 to MBM-R5): load a benchmark's turns,
//! each with its own date, into one empty bench tenant.
//!
//! This is operator tooling for a test node, never part of a release. Order of the function
//! [`import_turns`], so that every refusal comes before the first write and a tenant that holds
//! memory is never touched:
//!
//! 1. the tenant id (`valid_tenant`);
//! 2. the whole file is read and checked (a bad line is named by number, never quoted);
//! 3. the state lock (a running broker holds it);
//! 4. the tenant database, opened read only, holds no event;
//! 5. one transaction per turn through [`Store::import_turn`].
//!
//! Only `tenants/<tenant>.db` is written, plus the state directory's lock file. `may`/`must_not`
//! and the secret check do not apply here: the checks of MBM-R4 are the whole list.

use std::collections::HashMap;
use std::fmt;
use std::io::{BufRead, BufReader, Read};
use std::path::Path;
use std::sync::Arc;

use chrono::{DateTime, Utc};
use rusqlite::{Connection, OpenFlags};

use crate::clock::TestClock;
use crate::error::MemoryError;
use crate::rules::Rules;
use crate::state::StateLock;
use crate::store::{fmt_ts, tenant_db_path, valid_tenant, Store, EPISODE_CAP};

/// A turn is at most this many characters (MBM-R4): the benchmark adapters split longer ones.
pub const MAX_TURN_CHARS: usize = 500;
/// A user or agent id is at most this many bytes.
pub const MAX_ID_BYTES: usize = 256;
/// A line is at most this many bytes (500 chars of 4 bytes, two ids, keys and JSON escapes).
pub const MAX_LINE_BYTES: usize = 16 * 1024;
/// A file holds at most this many turns.
pub const MAX_TURNS: usize = 1_000_000;

/// Why an import was refused or failed. Messages name a line number and a fixed reason, never the
/// text of the file.
#[derive(Debug, thiserror::Error)]
pub enum ImportError {
    #[error("line {line}: {reason}")]
    BadLine { line: usize, reason: &'static str },
    #[error("line {line}: scope would hold more than the cap of {cap} episodes")]
    ScopeOverCap { line: usize, cap: u32 },
    #[error("the turns file holds no turns")]
    EmptyFile,
    #[error("the turns file holds more than {MAX_TURNS} turns (line {line})")]
    TooManyTurns { line: usize },
    #[error("tenant `{tenant}` already holds memory; import needs an empty tenant")]
    TenantHasMemory { tenant: String },
    #[error(transparent)]
    Memory(#[from] MemoryError),
}

/// What an import wrote.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ImportCounts {
    pub turns: usize,
    pub scopes: usize,
}

impl fmt::Display for ImportCounts {
    /// The only output: counts, never text.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "imported {} turns into {} scopes",
            self.turns, self.scopes
        )
    }
}

/// One checked line.
struct Turn {
    user: String,
    agent: String,
    text: String,
    /// `said_at` as the store writes times (UTC, milliseconds).
    valid_from: String,
}

fn bad(line: usize, reason: &'static str) -> ImportError {
    ImportError::BadLine { line, reason }
}

fn id_field(
    obj: &serde_json::Map<String, serde_json::Value>,
    key: &str,
    line: usize,
    reasons: [&'static str; 3],
) -> Result<String, ImportError> {
    let s = match obj.get(key) {
        Some(serde_json::Value::String(s)) => s,
        _ => return Err(bad(line, reasons[0])),
    };
    if s.is_empty() || s.len() > MAX_ID_BYTES {
        return Err(bad(line, reasons[1]));
    }
    if s.chars().any(char::is_control) {
        return Err(bad(line, reasons[2]));
    }
    Ok(s.clone())
}

fn parse_line(raw: &str, line: usize) -> Result<Turn, ImportError> {
    if raw.len() > MAX_LINE_BYTES {
        return Err(bad(line, "line is too long"));
    }
    let value: serde_json::Value =
        serde_json::from_str(raw).map_err(|_| bad(line, "not valid JSON"))?;
    let serde_json::Value::Object(obj) = value else {
        return Err(bad(line, "not a JSON object"));
    };
    let user = id_field(
        &obj,
        "user",
        line,
        [
            "`user` is missing or not a string",
            "`user` is empty or over 256 bytes",
            "`user` holds a control character",
        ],
    )?;
    let agent = id_field(
        &obj,
        "agent",
        line,
        [
            "`agent` is missing or not a string",
            "`agent` is empty or over 256 bytes",
            "`agent` holds a control character",
        ],
    )?;
    let text = match obj.get("text") {
        Some(serde_json::Value::String(s)) => s,
        _ => return Err(bad(line, "`text` is missing or not a string")),
    };
    if text.trim().is_empty() {
        return Err(bad(line, "`text` is empty"));
    }
    if text.chars().count() > MAX_TURN_CHARS {
        return Err(bad(line, "`text` is over 500 characters"));
    }
    let said_at = match obj.get("said_at") {
        Some(serde_json::Value::String(s)) => s,
        _ => return Err(bad(line, "`said_at` is missing or not a string")),
    };
    let said_at = DateTime::parse_from_rfc3339(said_at)
        .map_err(|_| bad(line, "`said_at` is not an RFC 3339 time"))?;
    Ok(Turn {
        user,
        agent,
        text: text.clone(),
        valid_from: fmt_ts(said_at.with_timezone(&Utc)),
    })
}

/// Read and check the whole file. Returns the turns in file order, or the first bad line.
fn read_turns(path: &Path, cap: u32) -> Result<Vec<Turn>, ImportError> {
    let file = std::fs::File::open(path).map_err(|e| MemoryError::io(path, e))?;
    let mut turns = Vec::new();
    let mut per_scope: HashMap<(String, String), u32> = HashMap::new();
    // Read with a limit so a file with no newline cannot fill memory before the length check.
    let mut reader = BufReader::new(file);
    let mut buf = Vec::new();
    let mut line = 0usize;
    loop {
        buf.clear();
        let n = reader
            .by_ref()
            .take(MAX_LINE_BYTES as u64 + 2)
            .read_until(b'\n', &mut buf)
            .map_err(|e| MemoryError::io(path, e))?;
        if n == 0 {
            break;
        }
        line += 1;
        if buf.last() == Some(&b'\n') {
            buf.pop();
            if buf.last() == Some(&b'\r') {
                buf.pop();
            }
        } else if buf.len() > MAX_LINE_BYTES {
            return Err(bad(line, "line is too long"));
        }
        let raw = std::str::from_utf8(&buf).map_err(|_| bad(line, "not valid UTF-8"))?;
        let turn = parse_line(raw, line)?;
        if turns.len() >= MAX_TURNS {
            return Err(ImportError::TooManyTurns { line });
        }
        let count = per_scope
            .entry((turn.user.clone(), turn.agent.clone()))
            .or_insert(0);
        *count += 1;
        if *count > cap {
            return Err(ImportError::ScopeOverCap { line, cap });
        }
        turns.push(turn);
    }
    if turns.is_empty() {
        return Err(ImportError::EmptyFile);
    }
    Ok(turns)
}

/// Does the tenant's database already hold any event? Opened read only, so a tenant with memory
/// is not even migrated. A missing file, or one with no `events` table, is empty.
fn tenant_has_events(state_dir: &Path, tenant: &str) -> Result<bool, ImportError> {
    let path = tenant_db_path(state_dir, tenant);
    if !path.exists() {
        return Ok(false);
    }
    let conn = Connection::open_with_flags(&path, OpenFlags::SQLITE_OPEN_READ_ONLY)
        .map_err(MemoryError::from)?;
    let has_table: bool = conn
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = 'events')",
            [],
            |r| r.get(0),
        )
        .map_err(MemoryError::from)?;
    if !has_table {
        return Ok(false);
    }
    let any: bool = conn
        .query_row("SELECT EXISTS(SELECT 1 FROM events)", [], |r| r.get(0))
        .map_err(MemoryError::from)?;
    Ok(any)
}

/// Import the turns file into `tenant` under `state_dir`. `now` is the recorded time of every
/// row; each turn's valid-from is its own `said_at`. See the module doc for the order of checks.
pub fn import_turns(
    state_dir: &Path,
    tenant: &str,
    turns_path: &Path,
    rules: &Rules,
    now: DateTime<Utc>,
) -> Result<ImportCounts, ImportError> {
    if !valid_tenant(tenant) {
        return Err(MemoryError::BadTenant.into());
    }
    let turns = read_turns(turns_path, EPISODE_CAP)?;
    // Held to the end: a running broker on this directory makes this fail with `Locked`.
    let lock = StateLock::open(state_dir)?;
    if tenant_has_events(lock.dir(), tenant)? {
        return Err(ImportError::TenantHasMemory {
            tenant: tenant.to_string(),
        });
    }
    let store = Store::open(
        lock.dir(),
        Arc::new(TestClock::new(now)),
        rules.retention_days_unused,
    )?;
    // Bench data on a test node: a crash leaves a tenant the next import refuses, and the
    // operator starts again from an empty directory. Skipping the per-turn sync keeps a
    // 250,000-turn import in minutes.
    store.with_conn(tenant, |c| {
        c.pragma_update(None, "synchronous", "OFF")?;
        Ok(())
    })?;
    let mut scopes: HashMap<(&str, &str), ()> = HashMap::new();
    for t in &turns {
        store.import_turn(tenant, &t.user, &t.agent, &t.text, &t.valid_from)?;
        scopes.insert((&t.user, &t.agent), ());
    }
    tracing::info!(tenant, turns = turns.len(), "bench turns imported");
    Ok(ImportCounts {
        turns: turns.len(),
        scopes: scopes.len(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gate::Caller;
    use crate::recall::{recall, RecallCall};
    use crate::store::Scope;
    use chrono::Duration;
    use serde_json::json;
    use std::path::PathBuf;

    fn now() -> DateTime<Utc> {
        "2026-12-01T10:00:00Z".parse().unwrap()
    }

    fn line(user: &str, text: &str, said_at: &str) -> String {
        json!({"user": user, "agent": "urn:vam:bench:memory", "text": text, "said_at": said_at})
            .to_string()
    }

    fn write(dir: &Path, lines: &[String]) -> PathBuf {
        let p = dir.join("turns.jsonl");
        std::fs::write(&p, lines.join("\n") + "\n").unwrap();
        p
    }

    fn rules() -> Rules {
        Rules::default()
    }

    fn sample(dir: &Path) -> PathBuf {
        write(
            dir,
            &[
                line(
                    "u1",
                    "Caroline: I adopted a dog named Biscuit",
                    "2023-05-08T13:56:00Z",
                ),
                line("u1", "Melanie: that is lovely news", "2023-05-08T13:56:01Z"),
                line(
                    "u2",
                    "user: I moved to Lisbon last spring",
                    "2024-01-02T08:00:00+02:00",
                ),
            ],
        )
    }

    fn open(state: &Path, at: DateTime<Utc>) -> (Store, TestClock) {
        let clock = TestClock::new(at);
        (
            Store::open(state, Arc::new(clock.clone()), 90).unwrap(),
            clock,
        )
    }

    fn caller(user: &str) -> Caller {
        Caller {
            tenant: "bench".into(),
            user: user.into(),
            agent: "urn:vam:bench:memory".into(),
            ..Caller::default()
        }
    }

    fn scope(user: &str) -> Scope {
        Scope::Personal {
            user_id: user.into(),
            agent_urn: "urn:vam:bench:memory".into(),
        }
    }

    fn files_under(dir: &Path) -> Vec<String> {
        let mut out = Vec::new();
        for e in walk(dir) {
            out.push(e.strip_prefix(dir).unwrap().display().to_string());
        }
        out.sort();
        out
    }

    fn walk(dir: &Path) -> Vec<PathBuf> {
        let mut out = Vec::new();
        for e in std::fs::read_dir(dir).unwrap().flatten() {
            let p = e.path();
            if p.is_dir() {
                out.extend(walk(&p));
            } else {
                out.push(p);
            }
        }
        out
    }

    #[test]
    fn turns_become_facts_with_their_own_dates() {
        let d = tempfile::tempdir().unwrap();
        let state = d.path().join("state");
        let file = sample(d.path());
        let counts = import_turns(&state, "bench", &file, &rules(), now()).unwrap();
        assert_eq!(
            counts,
            ImportCounts {
                turns: 3,
                scopes: 2
            }
        );
        let (s, _) = open(&state, now());
        let u1 = s.search("bench", &scope("u1"), "dog Biscuit", 5).unwrap();
        assert_eq!(u1.len(), 1);
        let f = &u1[0];
        assert_eq!(f.valid_from, "2023-05-08T13:56:00.000Z");
        assert_eq!(f.recorded, "2026-12-01T10:00:00.000Z");
        assert_eq!(
            (f.category.as_str(), f.lobe.as_str()),
            ("episode", "episode")
        );
        assert_eq!(f.source, "import");
        assert!(!f.pinned);
        // An offset is converted to UTC.
        let u2 = s.search("bench", &scope("u2"), "Lisbon", 5).unwrap();
        assert_eq!(u2[0].valid_from, "2024-01-02T06:00:00.000Z");
        // The FTS row and the text row exist (a hit proves the first; the second is read here).
        let n: i64 = s
            .with_conn("bench", |c| {
                Ok(c.query_row("SELECT COUNT(*) FROM fact_texts", [], |r| r.get(0))?)
            })
            .unwrap();
        assert_eq!(n, 3);
        // The event carries its own valid-from and the import time as recorded.
        let ev = s.events("bench").unwrap();
        assert_eq!(ev.len(), 3);
        assert_eq!(ev[0].kind, "added");
        assert_eq!(ev[0].valid_from, "2023-05-08T13:56:00.000Z");
        assert_eq!(ev[0].recorded, "2026-12-01T10:00:00.000Z");
        let detail: serde_json::Value =
            serde_json::from_str(ev[0].detail.as_deref().unwrap()).unwrap();
        assert_eq!(detail["source"], "import");
        assert_eq!(detail["lobe"], "episode");
    }

    #[test]
    fn the_event_holds_no_text() {
        let d = tempfile::tempdir().unwrap();
        let state = d.path().join("state");
        let file = sample(d.path());
        import_turns(&state, "bench", &file, &rules(), now()).unwrap();
        let (s, _) = open(&state, now());
        for e in s.events("bench").unwrap() {
            let dump = format!("{e:?}");
            for word in ["Biscuit", "lovely", "Lisbon", "adopted"] {
                assert!(!dump.contains(word), "{dump}");
            }
            let sha = e.text_sha256.expect("added events carry a hash");
            assert_eq!(sha.len(), 64);
        }
        let first = &s.events("bench").unwrap()[0];
        assert_eq!(
            first.text_sha256.as_deref(),
            Some(crate::store::sha256_hex("Caroline: I adopted a dog named Biscuit").as_str())
        );
    }

    #[test]
    fn output_has_counts_only() {
        let d = tempfile::tempdir().unwrap();
        let file = sample(d.path());
        let counts = import_turns(&d.path().join("s"), "bench", &file, &rules(), now()).unwrap();
        assert_eq!(counts.to_string(), "imported 3 turns into 2 scopes");
        // A refusal names the line and a fixed reason, never the text of the line.
        let bad = write(d.path(), &[line("u1", "a secret sentence", "not a time")]);
        let msg = import_turns(&d.path().join("s2"), "bench", &bad, &rules(), now())
            .unwrap_err()
            .to_string();
        assert!(msg.starts_with("line 1: "), "{msg}");
        assert!(!msg.contains("secret"), "{msg}");
        let junk = d.path().join("junk.jsonl");
        std::fs::write(&junk, "private words, not json\n").unwrap();
        let msg = import_turns(&d.path().join("s3"), "bench", &junk, &rules(), now())
            .unwrap_err()
            .to_string();
        assert!(!msg.contains("private"), "{msg}");
    }

    #[test]
    fn a_tenant_with_memory_is_refused() {
        let d = tempfile::tempdir().unwrap();
        let state = d.path().join("state");
        let file = sample(d.path());
        // A tenant that already holds an event, saved the normal way.
        {
            let (s, _) = open(&state, now());
            s.save_fact(
                "bench",
                &crate::store::tests_support::new_fact("kept fact", false),
            )
            .unwrap();
        }
        let db = tenant_db_path(&state, "bench");
        let before = std::fs::read(&db).unwrap();
        let err = import_turns(&state, "bench", &file, &rules(), now()).unwrap_err();
        assert!(matches!(err, ImportError::TenantHasMemory { .. }), "{err}");
        // Not touched: same bytes, no new rows.
        assert_eq!(std::fs::read(&db).unwrap(), before);
        // A second import into an imported tenant is refused too.
        let state2 = d.path().join("state2");
        import_turns(&state2, "bench", &file, &rules(), now()).unwrap();
        let err = import_turns(&state2, "bench", &file, &rules(), now()).unwrap_err();
        assert!(matches!(err, ImportError::TenantHasMemory { .. }), "{err}");
    }

    #[test]
    fn another_tenant_is_never_touched() {
        let d = tempfile::tempdir().unwrap();
        let state = d.path().join("state");
        let file = sample(d.path());
        {
            let (s, _) = open(&state, now());
            s.save_fact(
                "acme",
                &crate::store::tests_support::new_fact("acme fact", false),
            )
            .unwrap();
        }
        let acme = tenant_db_path(&state, "acme");
        let before = std::fs::read(&acme).unwrap();
        import_turns(&state, "bench", &file, &rules(), now()).unwrap();
        assert_eq!(std::fs::read(&acme).unwrap(), before);
        assert_eq!(
            files_under(&state),
            vec!["tenants/acme.db", "tenants/bench.db", "vam-memory.lock"]
        );
        let (s, _) = open(&state, now());
        assert_eq!(s.events("acme").unwrap().len(), 1);
    }

    #[test]
    fn a_running_broker_blocks_import() {
        let d = tempfile::tempdir().unwrap();
        let state = d.path().join("state");
        let file = sample(d.path());
        let held = StateLock::open(&state).unwrap();
        let err = import_turns(&state, "bench", &file, &rules(), now()).unwrap_err();
        assert!(
            matches!(err, ImportError::Memory(MemoryError::Locked { .. })),
            "{err}"
        );
        assert!(!tenant_db_path(&state, "bench").exists());
        drop(held);
        import_turns(&state, "bench", &file, &rules(), now()).unwrap();
    }

    #[test]
    fn a_bad_line_is_named_and_nothing_is_written() {
        let d = tempfile::tempdir().unwrap();
        let ok = line("u1", "fine", "2023-05-08T13:56:00Z");
        let cases: Vec<(&str, String)> = vec![
            ("not json", "{oops".to_string()),
            ("not an object", "[1,2]".to_string()),
            (
                "missing user",
                json!({"agent":"a","text":"t","said_at":"2023-05-08T13:56:00Z"}).to_string(),
            ),
            (
                "missing agent",
                json!({"user":"u","text":"t","said_at":"2023-05-08T13:56:00Z"}).to_string(),
            ),
            (
                "missing text",
                json!({"user":"u","agent":"a","said_at":"2023-05-08T13:56:00Z"}).to_string(),
            ),
            (
                "missing said_at",
                json!({"user":"u","agent":"a","text":"t"}).to_string(),
            ),
            ("bad time", line("u", "t", "2023-05-08 13:56")),
            ("empty text", line("u", "  ", "2023-05-08T13:56:00Z")),
            ("empty user", line("", "t", "2023-05-08T13:56:00Z")),
            (
                "long user",
                line(&"u".repeat(257), "t", "2023-05-08T13:56:00Z"),
            ),
            ("control char", line("u\nv", "t", "2023-05-08T13:56:00Z")),
            (
                "non string",
                json!({"user":1,"agent":"a","text":"t","said_at":"2023-05-08T13:56:00Z"})
                    .to_string(),
            ),
        ];
        for (name, bad) in cases {
            let state = d.path().join(format!("s-{}", name.replace(' ', "-")));
            let file = write(d.path(), &[ok.clone(), ok.clone(), bad, ok.clone()]);
            let err = import_turns(&state, "bench", &file, &rules(), now()).unwrap_err();
            assert!(
                matches!(err, ImportError::BadLine { line: 3, .. }),
                "{name}: {err}"
            );
            // The first two lines were fine, yet nothing was written: no tenant file at all.
            assert!(!tenant_db_path(&state, "bench").exists(), "{name}");
        }
        // The first bad line wins when there are several.
        let file = write(d.path(), &[ok.clone(), "{oops".into(), line("u", " ", "x")]);
        let err =
            import_turns(&d.path().join("s-first"), "bench", &file, &rules(), now()).unwrap_err();
        assert!(matches!(err, ImportError::BadLine { line: 2, .. }), "{err}");
        // A bad tenant id is refused before the file is read.
        let err =
            import_turns(&d.path().join("s-t"), "../evil", &file, &rules(), now()).unwrap_err();
        assert!(
            matches!(err, ImportError::Memory(MemoryError::BadTenant)),
            "{err}"
        );
        assert!(!d.path().join("s-t").exists());
        // An empty file and a missing one are refused.
        let empty = d.path().join("empty.jsonl");
        std::fs::write(&empty, "").unwrap();
        assert!(matches!(
            import_turns(&d.path().join("s-e"), "bench", &empty, &rules(), now()).unwrap_err(),
            ImportError::EmptyFile
        ));
        assert!(import_turns(
            &d.path().join("s-m"),
            "bench",
            &d.path().join("nope"),
            &rules(),
            now()
        )
        .is_err());
    }

    #[test]
    fn text_over_500_chars_is_refused() {
        let d = tempfile::tempdir().unwrap();
        // Chars, not bytes: 500 two-byte chars pass, 501 do not.
        let ok = write(
            d.path(),
            &[line("u", &"é".repeat(500), "2023-05-08T13:56:00Z")],
        );
        import_turns(&d.path().join("s1"), "bench", &ok, &rules(), now()).unwrap();
        let over = write(
            d.path(),
            &[
                line("u", "fine", "2023-05-08T13:56:00Z"),
                line("u", &"x".repeat(501), "2023-05-08T13:56:00Z"),
            ],
        );
        let state = d.path().join("s2");
        let err = import_turns(&state, "bench", &over, &rules(), now()).unwrap_err();
        assert!(matches!(err, ImportError::BadLine { line: 2, .. }), "{err}");
        assert!(!tenant_db_path(&state, "bench").exists());
    }

    #[test]
    fn the_import_cap_is_the_episode_cap() {
        // The cap is 20000 live episodes per scope key (MEI-R13), whatever `max_facts.personal` says.
        assert_eq!(EPISODE_CAP, 20000);
        let d = tempfile::tempdir().unwrap();
        let mut lines: Vec<String> = (0..EPISODE_CAP)
            .map(|i| line("u1", &format!("turn {i}"), "2023-05-08T13:56:00Z"))
            .collect();
        // Another scope has room of its own.
        lines.push(line("u2", "other", "2023-05-08T13:56:00Z"));
        let ok = write(d.path(), &lines);
        let turns = read_turns(&ok, EPISODE_CAP).unwrap();
        assert_eq!(turns.len(), EPISODE_CAP as usize + 1);
        lines.insert(
            EPISODE_CAP as usize,
            line("u1", "one too many", "2023-05-08T13:56:00Z"),
        );
        let over = write(d.path(), &lines);
        let mut r = rules();
        r.max_facts.personal = 3;
        let state = d.path().join("s2");
        let err = import_turns(&state, "bench", &over, &r, now()).unwrap_err();
        assert!(
            matches!(
                err,
                ImportError::ScopeOverCap {
                    line: 20001,
                    cap: 20000
                }
            ),
            "{err}"
        );
        assert!(!tenant_db_path(&state, "bench").exists());
        // A small `max_facts.personal` does not limit an import any more.
        let small = write(
            d.path(),
            &(0..5)
                .map(|i| line("u1", &format!("t {i}"), "2023-05-08T13:56:00Z"))
                .collect::<Vec<_>>(),
        );
        let counts = import_turns(&d.path().join("s3"), "bench", &small, &r, now()).unwrap();
        assert_eq!(counts.turns, 5);
    }

    #[test]
    fn rebuild_keeps_imported_dates() {
        let d = tempfile::tempdir().unwrap();
        let state = d.path().join("state");
        let file = sample(d.path());
        import_turns(&state, "bench", &file, &rules(), now()).unwrap();
        let snap = |s: &Store| {
            s.with_conn("bench", |c| {
                let mut st = c.prepare(
                    "SELECT id, scope_key, text, category, lobe, source, valid_from, recorded \
                     FROM facts ORDER BY id",
                )?;
                let rows = st
                    .query_map([], |r| {
                        (0..8)
                            .map(|i| r.get::<_, String>(i))
                            .collect::<rusqlite::Result<Vec<_>>>()
                    })?
                    .collect::<Result<Vec<_>, _>>()?;
                Ok(rows)
            })
            .unwrap()
        };
        let (s, _) = open(&state, now());
        let before = snap(&s);
        assert_eq!(before.len(), 3);
        drop(s);
        crate::rebuild::rebuild(&state, now() + Duration::days(1)).unwrap();
        let (s, _) = open(&state, now() + Duration::days(1));
        assert_eq!(snap(&s), before);
        assert!(before.iter().all(|r| r[5] == "import"));
        // Today's recall finds them, with the turn's own date.
        let args = json!({"scope": "personal", "query": "dog Biscuit"});
        let got = recall(
            &s,
            &rules(),
            &RecallCall {
                caller: &caller("u1"),
                args: &args,
            },
        )
        .unwrap();
        assert_eq!(got["facts"].as_array().unwrap().len(), 1);
        assert_eq!(got["facts"][0]["date"], "2023-05-08");
    }

    #[test]
    fn imported_episodes_are_not_retired_on_recall() {
        let d = tempfile::tempdir().unwrap();
        let state = d.path().join("state");
        let file = sample(d.path());
        // Dates three years before the import: valid-from is old, recorded is not.
        import_turns(&state, "bench", &file, &rules(), now()).unwrap();
        let (s, clock) = open(&state, now() + Duration::days(60));
        let args = json!({"scope": "personal", "query": "dog Biscuit"});
        let ask = |s: &Store| {
            recall(
                s,
                &rules(),
                &RecallCall {
                    caller: &caller("u1"),
                    args: &args,
                },
            )
            .unwrap()
        };
        assert_eq!(ask(&s)["facts"].as_array().unwrap().len(), 1);
        assert!(s.retire_unused("bench", &scope("u1")).unwrap().is_empty());
        // Recall refreshes last_used, so a later recall within the retention of that still finds it.
        clock.advance(Duration::days(80));
        assert_eq!(ask(&s)["facts"].as_array().unwrap().len(), 1);
        // An episode never retires as unused (MEI-R13), read or not: u2's was never recalled.
        clock.advance(Duration::days(100));
        assert!(s.retire_unused("bench", &scope("u2")).unwrap().is_empty());
    }
}
