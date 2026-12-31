//! The steps for the clean-up of old app data: `clean-up-after` makes the node believe it was on
//! for some more days and waits for its next pass, `node-files-lack` looks for a text in all the
//! node's files, `broker-files-lack` does so in a service's state folder, `space-of-app` makes a personal Space one of a shared App,
//! and `place-of-app` reads the id of an app's own place, which no answer shows.
//!
//! This module is a child of `engine`; the shared runner files only register the steps.

use super::{Engine, Fail};
use crate::scenario::Class;
use rusqlite::{Connection, OptionalExtension};
use serde::Deserialize;
use sha2::{Digest, Sha256};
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

/// `broker-files-lack: { broker, text, present, within }`
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BrokerFilesLack {
    /// The id the broker is registered under, such as `vam.memory`.
    pub broker: String,
    pub text: String,
    /// The text must be there: shows, before a removal, that the search can find it.
    #[serde(default)]
    pub present: bool,
    /// How long to wait for it, such as `120s`. Without it the files are read once.
    pub within: Option<String>,
}

/// `space-of-app: { space, app, ref }`
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SpaceOfApp {
    pub space: String,
    /// Alias of the `app` piece.
    pub app: String,
    #[serde(rename = "ref")]
    pub ref_: String,
}

/// `place-of-app: { page, as }`
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PlaceOfApp {
    /// The page id of the app, such as `"{{pg}}"`.
    pub page: String,
    /// The place's `spaceId` is kept under this name, used as `{{<as>}}`.
    #[serde(rename = "as")]
    pub as_: String,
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

/// Makes `space` the Space of `(app, raw_ref)`, as `POST /v1/apps/{id}/spaces` would have. False
/// when there is no such Space.
fn put_space_in_app(db: &Path, space: &str, app: &str, raw_ref: &str) -> rusqlite::Result<bool> {
    let mut conn = Connection::open(db)?;
    conn.busy_timeout(Duration::from_secs(5))?;
    let tx = conn.transaction()?;
    let key = format!("app:{app}:{:x}", Sha256::digest(raw_ref.as_bytes()));
    let sql = "UPDATE spaces SET app_id = ?2 WHERE space_id = ?1";
    let found = tx.execute(sql, [space, app])? == 1;
    tx.execute(
        "UPDATE runs SET app_id = ?2 WHERE space_id = ?1",
        [space, app],
    )?;
    tx.execute(
        "INSERT INTO space_create_keys (owner_user_id, idempotency_key, space_id)
         SELECT owner_user_id, ?2, space_id FROM spaces WHERE space_id = ?1",
        [space, &key],
    )?;
    tx.commit()?;
    Ok(found)
}

/// The `space_id` of the Space that is `page`'s own place. None when no Space is; an error when
/// the node's database has no such column.
fn place_of(db: &Path, page: &str) -> rusqlite::Result<Option<String>> {
    let conn = Connection::open(db)?;
    conn.busy_timeout(Duration::from_secs(5))?;
    let sql = "SELECT space_id FROM spaces WHERE app_place_of = ?1";
    conn.query_row(sql, [page], |r| r.get(0)).optional()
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
    pub(super) fn state_of_node(&self, want: &str) -> Result<PathBuf, Fail> {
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

    /// A run of a shared App can't publish a page since App switches exist (AS-R22), but Spaces
    /// from before hold published apps. This makes one: stops vamd, puts a personal Space in the
    /// App, starts vamd.
    pub(super) fn space_of_app(&mut self, step: &SpaceOfApp) -> Result<(), Fail> {
        let space = self.expand_draft_urns(&step.space, false)?;
        let app = self.expand_draft_urns(&format!("{{{{app:{}}}}}", step.app), false)?;
        let want = format!("Space {space} belongs to App {app}");
        let env = |found: String| Fail::new(Class::Env, want.as_str(), found);
        let db = self.state_of_node(&want)?.join("vamd.db");
        self.vamd.stop();
        let found = put_space_in_app(&db, &space, &app, &step.ref_)
            .map_err(|e| env(format!("the rows were not written: {e}")))?;
        if !found {
            return Err(env("there is no such Space".into()));
        }
        self.vamd.start().map_err(env)?;
        self.wait_healthy()
    }

    pub(super) fn place_of_app(&mut self, step: &PlaceOfApp) -> Result<(), Fail> {
        let page = self.expand_draft_urns(&step.page, false)?;
        let want = format!("app {page} has a place of its own");
        let db = self.state_of_node(&want)?.join("vamd.db");
        let product = |found: String| Fail::new(Class::Product, want.as_str(), found);
        let place = place_of(&db, &page)
            .map_err(|e| product(format!("the place can't be read: {e}")))?
            .ok_or_else(|| product("no Space is its place".into()))?;
        self.ctx.cli_vars.insert(step.as_.clone(), place);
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
        Err(Fail::new(Class::Product, want, names_below(&state, &found)))
    }

    /// Reads every file in the broker's state folder, whatever its name, until none (or, with
    /// `present`, one) holds the text.
    pub(super) fn broker_files_lack(&mut self, step: &BrokerFilesLack) -> Result<(), Fail> {
        let want = match step.present {
            true => format!("a file of broker `{}` holds `{}`", step.broker, step.text),
            false => format!("no file of broker `{}` holds `{}`", step.broker, step.text),
        };
        let within = match &step.within {
            Some(text) => crate::engine::parse_duration(text)
                .ok_or_else(|| Fail::new(Class::Scenario, want.as_str(), "no such `within`"))?,
            None => Duration::ZERO,
        };
        let state = self.broker_state(&step.broker)?;
        let started = Instant::now();
        loop {
            let found = files_below_with(&state, &step.text);
            if found.is_empty() != step.present {
                return Ok(());
            }
            if started.elapsed() >= within {
                return Err(Fail::new(Class::Product, want, names_below(&state, &found)));
            }
            std::thread::sleep(Duration::from_millis(500));
        }
    }
}

fn files_below_with(dir: &Path, text: &str) -> Vec<PathBuf> {
    let mut files = Vec::new();
    files_below(dir, &mut files);
    files.retain(|path| holds(path, text.as_bytes()).unwrap_or(false));
    files
}

fn names_below(dir: &Path, found: &[PathBuf]) -> String {
    if found.is_empty() {
        return "none does".to_string();
    }
    let name = |p: &PathBuf| p.strip_prefix(dir).unwrap_or(p).display().to_string();
    found.iter().map(name).collect::<Vec<_>>().join(", ")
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
        let text = "broker-files-lack: { broker: vam.memory, text: abc, within: 120s }";
        let step: Step = serde_yaml::from_str(text).unwrap();
        assert!(matches!(
            step,
            Step::BrokerFilesLack(BrokerFilesLack { present: false, .. })
        ));
        let text = "space-of-app: { space: sp_1, app: shop, ref: customer-1 }";
        let step: Step = serde_yaml::from_str(text).unwrap();
        assert!(matches!(step, Step::SpaceOfApp(s) if s.ref_ == "customer-1"));
        let step: Step = serde_yaml::from_str("place-of-app: { page: pg_1, as: place }").unwrap();
        assert!(matches!(step, Step::PlaceOfApp(p) if p.page == "pg_1" && p.as_ == "place"));
        let unknown = "place-of-app: { page: pg_1, as: place, space: sp_1 }";
        assert!(serde_yaml::from_str::<Step>(unknown).is_err());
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
    fn every_file_of_a_broker_is_searched() {
        let dir = tempfile::tempdir().unwrap();
        let state = dir.path();
        std::fs::create_dir_all(state.join("tenants")).unwrap();
        std::fs::write(state.join("tenants/t.db"), b"hay").unwrap();
        std::fs::write(state.join("tenants/t.db-journal"), b"a needle").unwrap();
        let found = files_below_with(state, "needle");
        assert_eq!(names_below(state, &found), "tenants/t.db-journal");
        assert_eq!(
            names_below(state, &files_below_with(state, "nail")),
            "none does"
        );
    }

    #[test]
    fn the_place_of_an_app_is_read() {
        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join("vamd.db");
        let conn = Connection::open(&db).unwrap();
        conn.execute_batch("CREATE TABLE spaces (space_id TEXT);")
            .unwrap();
        let no_column = place_of(&db, "pg_1").unwrap_err();
        assert!(no_column.to_string().contains("app_place_of"));
        conn.execute_batch(
            "ALTER TABLE spaces ADD COLUMN app_place_of TEXT;
             INSERT INTO spaces VALUES ('sp_old', NULL), ('sp_place', 'pg_1');",
        )
        .unwrap();
        assert_eq!(place_of(&db, "pg_1").unwrap().as_deref(), Some("sp_place"));
        assert_eq!(place_of(&db, "pg_2").unwrap(), None);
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
