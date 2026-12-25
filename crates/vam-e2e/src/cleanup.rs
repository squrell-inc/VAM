//! The steps for the clean-up of old app data: `clean-up-after` makes the node believe it was on
//! for some more days and waits for its next pass, and `node-files-lack` looks for a text in all
//! the node's files.
//!
//! This module is a child of `engine`; the shared runner files only register the steps.

use super::{Engine, Fail};
use crate::scenario::Class;
use rusqlite::{Connection, OptionalExtension};
use serde::Deserialize;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

/// `clean-up-after: { days: N }`
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CleanUpAfter {
    pub days: u32,
}

/// `node-files-lack: { text, present }`
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NodeFilesLack {
    pub text: String,
    /// The text must be there: shows, before a delete, that the search can find it.
    #[serde(default)]
    pub present: bool,
}

/// The first pass starts some seconds after vamd does.
const PASS_WAIT: Duration = Duration::from_secs(90);

/// How many passes the node has finished. `None` when it has never counted time.
fn passes(db: &Path) -> rusqlite::Result<Option<i64>> {
    let conn = Connection::open(db)?;
    conn.busy_timeout(Duration::from_secs(5))?;
    let sql = "SELECT passes FROM cleanup_clock WHERE id = 1";
    conn.query_row(sql, [], |r| r.get(0)).optional()
}

fn add_days(db: &Path, days: u32) -> rusqlite::Result<usize> {
    let conn = Connection::open(db)?;
    conn.busy_timeout(Duration::from_secs(5))?;
    conn.execute(
        "UPDATE cleanup_clock SET counted_ms = counted_ms + ?1 WHERE id = 1",
        [i64::from(days) * 24 * 60 * 60 * 1000],
    )
}

/// Every file at or below `path`.
fn files_below(path: &Path, found: &mut Vec<PathBuf>) {
    match std::fs::read_dir(path) {
        Ok(entries) => {
            for entry in entries.flatten() {
                files_below(&entry.path(), found);
            }
        }
        Err(_) if path.is_file() => found.push(path.to_path_buf()),
        Err(_) => {}
    }
}

/// Whether a file holds `text`, read in parts because disk images are large.
fn holds(path: &Path, text: &[u8]) -> std::io::Result<bool> {
    let mut file = std::fs::File::open(path)?;
    let mut part = vec![0; 1 << 20];
    let mut kept = 0;
    loop {
        let read = file.read(&mut part[kept..])?;
        if read == 0 {
            return Ok(false);
        }
        let have = kept + read;
        if part[..have].windows(text.len()).any(|w| w == text) {
            return Ok(true);
        }
        // The text may stand across two parts.
        kept = have.min(text.len() - 1);
        part.copy_within(have - kept..have, 0);
    }
}

/// The node's files that hold `text`: its database, and all below its storage and snapshot
/// folders. The records of runs (`spool/`) don't count: they stay when app data is deleted.
fn files_with(state: &Path, text: &str) -> Vec<PathBuf> {
    let mut files = Vec::new();
    for name in [
        "vamd.db",
        "vamd.db-wal",
        "vamd.db-journal",
        "drive9",
        "snap",
    ] {
        files_below(&state.join(name), &mut files);
    }
    files.retain(|path| holds(path, text.as_bytes()).unwrap_or(false));
    files
}

impl Engine {
    fn state_of_node(&self, want: &str) -> Result<PathBuf, Fail> {
        self.vamd
            .state_dir()
            .ok_or_else(|| Fail::new(Class::Env, want, "this node has no state folder of its own"))
    }

    /// Stops vamd, adds the days to the time it counted, starts it and waits until it has finished
    /// another pass.
    pub(super) fn clean_up_after(&mut self, step: &CleanUpAfter) -> Result<(), Fail> {
        let want = format!("a clean-up pass {} days later", step.days);
        let env = |found: String| Fail::new(Class::Env, want.as_str(), found);
        let product = |found: &str| Fail::new(Class::Product, want.as_str(), found);
        let db = self.state_of_node(&want)?.join("vamd.db");
        self.vamd.stop();
        let before = passes(&db)
            .map_err(|e| product(&format!("the counted time can't be read: {e}")))?
            .ok_or_else(|| product("the node has counted no time"))?;
        add_days(&db, step.days).map_err(|e| env(format!("the days were not added: {e}")))?;
        self.vamd.start().map_err(env)?;
        self.wait_healthy()?;
        let started = Instant::now();
        while passes(&db).ok().flatten().is_none_or(|n| n <= before) {
            if started.elapsed() > PASS_WAIT {
                return Err(product("no pass was finished"));
            }
            std::thread::sleep(Duration::from_millis(250));
        }
        Ok(())
    }

    pub(super) fn node_files_lack(&mut self, step: &NodeFilesLack) -> Result<(), Fail> {
        let want = match step.present {
            true => format!("a file of the node holds `{}`", step.text),
            false => format!("no file of the node holds `{}`", step.text),
        };
        let state = self.state_of_node(&want)?;
        let found = files_with(&state, &step.text);
        if found.is_empty() != step.present {
            return Ok(());
        }
        let names: Vec<String> = found
            .iter()
            .map(|p| p.strip_prefix(&state).unwrap_or(p).display().to_string())
            .collect();
        let found = match names.is_empty() {
            true => "none does".to_string(),
            false => names.join(", "),
        };
        Err(Fail::new(Class::Product, want, found))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scenario::Step;

    #[test]
    fn the_steps_are_read() {
        let step: Step = serde_yaml::from_str("clean-up-after: { days: 31 }").unwrap();
        assert!(matches!(
            step,
            Step::CleanUpAfter(CleanUpAfter { days: 31 })
        ));
        let step: Step = serde_yaml::from_str("node-files-lack: { text: abc }").unwrap();
        assert!(matches!(
            step,
            Step::NodeFilesLack(NodeFilesLack { present: false, .. })
        ));
    }

    #[test]
    fn a_text_is_found_wherever_it_stands() {
        let dir = tempfile::tempdir().unwrap();
        let state = dir.path();
        std::fs::create_dir_all(state.join("drive9/chunks/ab")).unwrap();
        std::fs::create_dir_all(state.join("spool")).unwrap();
        // Across the end of the first part.
        let mut big = vec![0; (1 << 20) - 3];
        big.extend(b"needle");
        std::fs::write(state.join("drive9/chunks/ab/abc"), big).unwrap();
        std::fs::write(state.join("spool/log"), b"needle").unwrap();
        std::fs::write(state.join("vamd.db"), b"hay").unwrap();
        let found = files_with(state, "needle");
        assert_eq!(found, [state.join("drive9/chunks/ab/abc")]);
        std::fs::write(state.join("vamd.db"), b"a needle").unwrap();
        assert_eq!(files_with(state, "needle").len(), 2);
        assert!(files_with(state, "nail").is_empty());
    }

    #[test]
    fn days_are_added_to_the_counted_time() {
        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join("vamd.db");
        let conn = Connection::open(&db).unwrap();
        conn.execute_batch(
            "CREATE TABLE cleanup_clock (id INTEGER PRIMARY KEY, counted_ms INTEGER, passes INTEGER);",
        )
        .unwrap();
        assert_eq!(passes(&db).unwrap(), None);
        conn.execute_batch("INSERT INTO cleanup_clock VALUES (1, 5, 2)")
            .unwrap();
        assert_eq!(passes(&db).unwrap(), Some(2));
        assert_eq!(add_days(&db, 2).unwrap(), 1);
        let sql = "SELECT counted_ms FROM cleanup_clock";
        let counted: i64 = conn.query_row(sql, [], |r| r.get(0)).unwrap();
        assert_eq!(counted, 5 + 2 * 86_400_000);
    }
}
