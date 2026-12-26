//! Time that no date can change (DS-R400 to R404).
//!
//! Counted time adds up what the computer's running clock shows and nothing else, so a wrong date
//! makes nothing old. The date is only watched: when it and counted time move apart, `jumps` goes
//! up, and the thinning no longer trusts the hours and days recorded since.

use rusqlite::{params, Connection, Error as Sql, OptionalExtension};

use crate::error::OrchestratorError;
use crate::workflow::SqliteWorkflowStore;

pub const HOUR_MS: i64 = 60 * 60 * 1000;
pub const DAY_MS: i64 = 24 * HOUR_MS;
/// How far the date may move against counted time before it counts as a jump.
const DRIFT_MS: i64 = 5 * 60 * 1000;

pub(super) const SCHEMA: &str = "
    -- One row: the time VAM has counted itself. It never looks at the date to count.
    CREATE TABLE IF NOT EXISTS cleanup_clock (
        id INTEGER PRIMARY KEY CHECK (id = 1),
        counted_ms INTEGER NOT NULL,
        -- The last reading.
        boot_id TEXT NOT NULL,
        running_ms INTEGER NOT NULL,
        date_ms INTEGER NOT NULL,
        -- The smallest and largest distance between the date and counted time since the last jump.
        nearest_ms INTEGER NOT NULL,
        farthest_ms INTEGER NOT NULL,
        -- Goes up at every jump of the date and every restart of the computer.
        jumps INTEGER NOT NULL,
        -- Finished passes, and the counted time of the last one.
        passes INTEGER NOT NULL DEFAULT 0,
        last_pass_ms INTEGER
    );
";

/// One look at the computer's clocks.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Reading {
    /// A new one after every restart of the computer.
    pub boot_id: String,
    /// Milliseconds since then. Setting the date doesn't change it.
    pub running_ms: i64,
    /// UTC, milliseconds.
    pub date_ms: i64,
}

pub trait Clocks: Send + Sync {
    /// `None` when the running clock can't be read.
    fn read(&self) -> Option<Reading>;
}

/// The computer's own clocks.
pub struct SystemClocks;

impl Clocks for SystemClocks {
    fn read(&self) -> Option<Reading> {
        #[cfg(target_os = "linux")]
        let (clock, boot_id) = (
            libc::CLOCK_BOOTTIME,
            std::fs::read_to_string("/proc/sys/kernel/random/boot_id").ok()?,
        );
        // No machines run on another system. A restart shows there as a clock that went back.
        #[cfg(not(target_os = "linux"))]
        let (clock, boot_id) = (libc::CLOCK_MONOTONIC, String::from("unknown"));
        let mut time = libc::timespec {
            tv_sec: 0,
            tv_nsec: 0,
        };
        // SAFETY: `time` is a valid timespec that the call fills in.
        if unsafe { libc::clock_gettime(clock, &mut time) } != 0 {
            return None;
        }
        #[allow(clippy::unnecessary_cast)] // the fields have other widths on other systems
        let running_ms = time.tv_sec as i64 * 1000 + time.tv_nsec as i64 / 1_000_000;
        Some(Reading {
            boot_id: boot_id.trim().to_string(),
            running_ms,
            date_ms: crate::data_sets::now_ms(),
        })
    }
}

/// The counted time now.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Counted {
    pub ms: i64,
    pub jumps: i64,
    /// When the last finished pass was, in counted time.
    pub last_pass_ms: Option<i64>,
}

impl Counted {
    /// Whether 24 counted hours have gone by since the last finished pass (DS-R406).
    pub fn pass_is_due(&self) -> bool {
        self.last_pass_ms
            .is_none_or(|last| self.ms - last >= DAY_MS)
    }
}

struct Row {
    counted_ms: i64,
    boot_id: String,
    running_ms: i64,
    nearest_ms: i64,
    farthest_ms: i64,
    jumps: i64,
    last_pass_ms: Option<i64>,
}

/// The row. `None` when it is missing or holds what VAM never writes. A database that can't be
/// read at all is an error.
fn row(conn: &Connection) -> rusqlite::Result<Option<Row>> {
    let read = conn
        .query_row(
            "SELECT counted_ms, boot_id, running_ms, nearest_ms, farthest_ms, jumps, last_pass_ms
             FROM cleanup_clock WHERE id = 1",
            [],
            |r| {
                Ok(Row {
                    counted_ms: r.get(0)?,
                    boot_id: r.get(1)?,
                    running_ms: r.get(2)?,
                    nearest_ms: r.get(3)?,
                    farthest_ms: r.get(4)?,
                    jumps: r.get(5)?,
                    last_pass_ms: r.get(6)?,
                })
            },
        )
        .optional();
    match read {
        Err(Sql::InvalidColumnType(..) | Sql::FromSqlConversionFailure(..)) => Ok(None),
        Ok(Some(row)) if row.counted_ms < 0 || row.last_pass_ms > Some(row.counted_ms) => Ok(None),
        read => read,
    }
}

fn count(conn: &mut Connection, seen: &Reading) -> rusqlite::Result<Counted> {
    let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
    let counted = match row(&tx)? {
        Some(last) => {
            let same_boot = last.boot_id == seen.boot_id;
            let gone = match same_boot {
                true => (seen.running_ms.saturating_sub(last.running_ms)).max(0),
                false => 0,
            };
            let ms = last.counted_ms.saturating_add(gone);
            let apart = seen.date_ms.saturating_sub(ms);
            let nearest = last.nearest_ms.min(apart);
            let farthest = last.farthest_ms.max(apart);
            let went_back = seen.running_ms < last.running_ms;
            let jumped = !same_boot || went_back || farthest.saturating_sub(nearest) > DRIFT_MS;
            let (nearest, farthest) = match jumped {
                true => (apart, apart),
                false => (nearest, farthest),
            };
            let jumps = last.jumps + i64::from(jumped);
            tx.execute(
                "UPDATE cleanup_clock SET counted_ms = ?1, boot_id = ?2, running_ms = ?3,
                    date_ms = ?4, nearest_ms = ?5, farthest_ms = ?6, jumps = ?7 WHERE id = 1",
                params![
                    ms,
                    seen.boot_id,
                    seen.running_ms,
                    seen.date_ms,
                    nearest,
                    farthest,
                    jumps
                ],
            )?;
            Counted {
                ms,
                jumps,
                last_pass_ms: last.last_pass_ms,
            }
        }
        // Everything is as young as can be: only then nothing goes too early (DS-R404).
        None => {
            tx.execute("DELETE FROM cleanup_clock", [])?;
            tx.execute("DELETE FROM cleanup_passes", [])?;
            tx.execute(
                "UPDATE cleanup_items SET first_seen_ms = 0, unused_since_ms = NULL",
                [],
            )?;
            tx.execute(
                "INSERT INTO cleanup_clock (id, counted_ms, boot_id, running_ms, date_ms,
                    nearest_ms, farthest_ms, jumps)
                 VALUES (1, 0, ?1, ?2, ?3, ?3, ?3, 0)",
                params![seen.boot_id, seen.running_ms, seen.date_ms],
            )?;
            Counted {
                ms: 0,
                jumps: 0,
                last_pass_ms: None,
            }
        }
    };
    tx.commit()?;
    Ok(counted)
}

impl SqliteWorkflowStore {
    /// Reads the clocks and adds what has gone by since the last reading (DS-R400). `None` when
    /// the running clock can't be read: nothing is added, and nothing may be judged by time.
    pub fn count_time(&self, clocks: &dyn Clocks) -> Result<Option<Counted>, OrchestratorError> {
        let Some(seen) = clocks.read() else {
            return Ok(None);
        };
        let mut conn = self.pages_conn()?;
        Ok(Some(count(&mut conn, &seen)?))
    }

    pub(super) fn note_finished_pass(&self, counted_ms: i64) -> Result<(), OrchestratorError> {
        self.pages_conn()?.execute(
            "UPDATE cleanup_clock SET passes = passes + 1, last_pass_ms = ?1 WHERE id = 1",
            [counted_ms],
        )?;
        Ok(())
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use std::sync::Mutex;

    use super::*;

    /// Clocks that a test sets.
    pub(crate) struct TestClocks(pub Mutex<Option<Reading>>);

    impl TestClocks {
        pub fn new() -> Self {
            Self(Mutex::new(Some(Reading {
                boot_id: "boot-1".into(),
                running_ms: 1000,
                date_ms: 1_798_070_400_000,
            })))
        }

        fn change(&self, change: impl FnOnce(&mut Reading)) {
            change(self.0.lock().unwrap().as_mut().unwrap());
        }

        /// Time goes by.
        pub fn go(&self, ms: i64) {
            self.change(|r| {
                r.running_ms += ms;
                r.date_ms += ms;
            });
        }

        /// Someone sets the date.
        pub fn set_date(&self, by_ms: i64) {
            self.change(|r| r.date_ms += by_ms);
        }

        /// The computer is off for a while.
        pub fn restart(&self, off_ms: i64) {
            self.change(|r| {
                r.boot_id.push('+');
                r.running_ms = 500;
                r.date_ms += off_ms;
            });
        }

        pub fn date(&self) -> i64 {
            self.0.lock().unwrap().as_ref().unwrap().date_ms
        }
    }

    impl Clocks for TestClocks {
        fn read(&self) -> Option<Reading> {
            self.0.lock().unwrap().clone()
        }
    }

    fn count(store: &SqliteWorkflowStore, clocks: &TestClocks) -> Counted {
        store.count_time(clocks).unwrap().unwrap()
    }

    #[test]
    fn setting_the_date_never_changes_counted_time() {
        let (store, clocks) = (SqliteWorkflowStore::in_memory().unwrap(), TestClocks::new());
        assert_eq!(count(&store, &clocks).ms, 0);
        clocks.go(60_000);
        clocks.set_date(10 * 365 * DAY_MS);
        let ahead = count(&store, &clocks);
        assert_eq!((ahead.ms, ahead.jumps), (60_000, 1));
        clocks.set_date(-20 * 365 * DAY_MS);
        clocks.go(60_000);
        let back = count(&store, &clocks);
        assert_eq!((back.ms, back.jumps), (120_000, 2));
        // A small correction is no jump, and many small ones are.
        for (n, jumps) in [(1, 2), (2, 2), (3, 3)] {
            clocks.set_date(2 * 60_000);
            assert_eq!(count(&store, &clocks).jumps, jumps, "{n}");
        }
    }

    #[test]
    fn a_new_boot_adds_nothing() {
        let (store, clocks) = (SqliteWorkflowStore::in_memory().unwrap(), TestClocks::new());
        count(&store, &clocks);
        clocks.go(60_000);
        count(&store, &clocks);
        clocks.restart(90 * DAY_MS);
        let after = count(&store, &clocks);
        assert_eq!((after.ms, after.jumps), (60_000, 1));
        clocks.go(1000);
        assert_eq!(count(&store, &clocks).ms, 61_000);
        // A clock that went back adds nothing either, nor one that can't be read.
        clocks.change(|r| r.running_ms -= 900);
        assert_eq!(count(&store, &clocks).ms, 61_000);
        let seen = clocks.0.lock().unwrap().take();
        assert_eq!(store.count_time(&clocks).unwrap(), None);
        *clocks.0.lock().unwrap() = seen;
        assert_eq!(count(&store, &clocks).ms, 61_000);
    }

    #[test]
    fn a_vamd_restart_keeps_counting() {
        let dir = tempfile::tempdir().unwrap();
        let clocks = TestClocks::new();
        let open = || SqliteWorkflowStore::open(dir.path().join("vam.db")).unwrap();
        count(&open(), &clocks);
        clocks.go(3 * HOUR_MS);
        let after = count(&open(), &clocks);
        assert_eq!((after.ms, after.jumps), (3 * HOUR_MS, 0));
    }

    #[test]
    fn a_lost_clock_row_starts_from_zero() {
        for lose in [
            "DELETE FROM cleanup_clock",
            "UPDATE cleanup_clock SET counted_ms = 'x'",
            "UPDATE cleanup_clock SET counted_ms = -5",
        ] {
            let (store, clocks) = (SqliteWorkflowStore::in_memory().unwrap(), TestClocks::new());
            count(&store, &clocks);
            clocks.go(40 * DAY_MS);
            count(&store, &clocks);
            {
                let conn = store.pages_conn().unwrap();
                conn.execute_batch(
                    "INSERT INTO cleanup_passes VALUES ('p', 5, 3, 1, 0, 0);
                     INSERT INTO cleanup_items (kind, space_id, name, mark_id, first_seen_ms)
                     VALUES ('piece', '', 'x', 0, 7);",
                )
                .unwrap();
                conn.execute_batch(lose).unwrap();
            }
            assert_eq!(count(&store, &clocks).ms, 0, "{lose}");
            let conn = store.pages_conn().unwrap();
            let left: (i64, i64) = conn
                .query_row(
                    "SELECT (SELECT COUNT(*) FROM cleanup_passes),
                            (SELECT first_seen_ms FROM cleanup_items)",
                    [],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
                .unwrap();
            assert_eq!(left, (0, 0), "{lose}");
        }
    }

    #[test]
    fn the_computers_clocks_can_be_read() {
        let first = SystemClocks.read().unwrap();
        let second = SystemClocks.read().unwrap();
        assert_eq!(first.boot_id, second.boot_id);
        assert!(second.running_ms >= first.running_ms && first.running_ms > 0);
    }
}
