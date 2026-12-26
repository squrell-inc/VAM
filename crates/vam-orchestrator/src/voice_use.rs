//! What voice cost: one row per recording and per fix, and the limits per person that are counted
//! from the rows (VI-R11, VI-R12, VI-R17, VI-R202). The sound and the words are never here.

use rusqlite::{params, Connection, OptionalExtension};

use vam_inference::voice::wav;

use crate::error::OrchestratorError;
use crate::model_records::{ModelRow, UNIT_AUDIO_MINUTE};
use crate::spaces::add_column_if_missing;
use crate::workflow::SqliteWorkflowStore;

/// Recordings a person may send in [`MINUTE_SECONDS`].
pub const RECORDINGS_PER_MINUTE: i64 = 10;
/// Seconds of sound a person may send in one UTC day: 60 minutes.
pub const SECONDS_PER_DAY: i64 = 3_600;
/// Fixes a person may ask for in [`MINUTE_SECONDS`], and in one UTC day.
pub const FIXES_PER_MINUTE: i64 = 10;
pub const FIXES_PER_DAY: i64 = 300;
const MINUTE_SECONDS: i64 = 60;
const DAY_SECONDS: i64 = 86_400;

/// Tables of the voice setting (`node_voice.rs`) and of the calls. A database from before gets
/// both on its next start, with no setting: voice is off (VI-R18).
pub(crate) fn initialize_schema(connection: &Connection) -> Result<(), OrchestratorError> {
    connection.execute_batch(
        "
        CREATE TABLE IF NOT EXISTS node_voice (
            id INTEGER PRIMARY KEY CHECK (id = 1),
            enabled INTEGER NOT NULL,
            hear_model TEXT NOT NULL,
            hear_as TEXT NOT NULL,
            fix_model TEXT NOT NULL,
            updated_at INTEGER NOT NULL,
            updated_by TEXT NOT NULL
        );
        CREATE TABLE IF NOT EXISTS voice_use (
            id INTEGER PRIMARY KEY,
            user_id TEXT NOT NULL,
            at INTEGER NOT NULL,
            step TEXT NOT NULL CHECK (step IN ('hear', 'fix')),
            model_id TEXT NOT NULL,
            model TEXT NOT NULL,
            provider TEXT NOT NULL,
            seconds INTEGER NOT NULL DEFAULT 0,
            prompt_tokens INTEGER NOT NULL DEFAULT 0,
            completion_tokens INTEGER NOT NULL DEFAULT 0,
            cost_micro INTEGER NOT NULL DEFAULT 0,
            ok INTEGER NOT NULL DEFAULT 0
        );
        CREATE INDEX IF NOT EXISTS idx_voice_use_user_at ON voice_use(user_id, at);
        CREATE INDEX IF NOT EXISTS idx_voice_use_at ON voice_use(at);
        ",
    )?;
    add_column_if_missing(
        connection,
        "node_voice",
        "record_model",
        "record_model TEXT NOT NULL DEFAULT ''",
    )?;
    Ok(())
}

/// What [`SqliteWorkflowStore::begin_hearing`] answers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HearingStart {
    /// The call is counted; its row.
    Counted(i64),
    /// Ten recordings in the last minute.
    MinuteLimit { retry_after: u64 },
    /// Over the day's seconds with this one; `left` are the seconds still open today.
    DayLimit { left: i64, retry_after: u64 },
}

/// A counted live call: its row, and the most seconds it may last, which the row holds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LiveRow {
    pub row: i64,
    pub max_seconds: i64,
}

/// Why a live call may not begin, with the seconds to wait.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LiveLimit {
    Minute(u64),
    /// No second is left today.
    Day(u64),
}

/// What [`SqliteWorkflowStore::begin_fix`] answers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FixStart {
    /// The fix is counted; its row.
    Counted(i64),
    MinuteLimit {
        retry_after: u64,
    },
    DayLimit {
        retry_after: u64,
    },
}

/// The cost in micro-USD and whether the record priced the call: by the minute of sound, else by
/// the tokens the provider reported, else not at all (VI-R17). Rounded down.
pub fn cost_of(record: &ModelRow, seconds: i64, tokens: Option<(i64, i64)>) -> Option<i64> {
    if let Some(micro) = record.unit_price(UNIT_AUDIO_MINUTE) {
        return Some(whole(i128::from(seconds) * i128::from(micro) / 60));
    }
    token_cost(record, tokens)
}

/// The cost by the tokens the provider reported; a fix is never priced by the minute (VI-R211).
fn token_cost(record: &ModelRow, tokens: Option<(i64, i64)>) -> Option<i64> {
    let (input, output) = tokens?;
    if record.price_input_micro == 0 && record.price_output_micro == 0 {
        return None;
    }
    let cost = (i128::from(input) * i128::from(record.price_input_micro)
        + i128::from(output) * i128::from(record.price_output_micro))
        / 1_000_000;
    Some(whole(cost))
}

/// `n`, or the largest `i64` when it does not fit.
fn whole(n: i128) -> i64 {
    i64::try_from(n).unwrap_or(i64::MAX)
}

/// Seconds until this person has room for one more call of `step` in the minute; `None` when there
/// is room now.
fn minute_wait(
    connection: &Connection,
    user_id: &str,
    step: &str,
    limit: i64,
    now: i64,
) -> Result<Option<u64>, OrchestratorError> {
    // The last call that fills the window: when it leaves, there is room again.
    let filling: Option<i64> = connection
        .query_row(
            "SELECT at FROM voice_use WHERE user_id = ?1 AND step = ?2 AND at > ?3
             ORDER BY at DESC LIMIT 1 OFFSET ?4",
            params![user_id, step, now - MINUTE_SECONDS, limit - 1],
            |row| row.get(0),
        )
        .optional()?;
    Ok(filling.map(|at| wait(at + MINUTE_SECONDS, now, MINUTE_SECONDS)))
}

fn wait(until: i64, now: i64, longest: i64) -> u64 {
    // At least a second, and never past the window when the clock was set back.
    (until - now).clamp(1, longest) as u64
}

/// The seconds of the day that are used, without the rows `uncounted`, and the seconds until the
/// next day.
fn day_use(
    connection: &Connection,
    user_id: &str,
    now: i64,
    uncounted: [Option<i64>; 2],
) -> Result<(i64, u64), OrchestratorError> {
    let today = now - now.rem_euclid(DAY_SECONDS);
    let used = connection.query_row(
        "SELECT IFNULL(SUM(seconds), 0) FROM voice_use
         WHERE user_id = ?1 AND step = 'hear' AND at >= ?2 AND id IS NOT ?3 AND id IS NOT ?4",
        params![user_id, today, uncounted[0], uncounted[1]],
        |row| row.get(0),
    )?;
    Ok((used, wait(today + DAY_SECONDS, now, DAY_SECONDS)))
}

fn insert_hearing(
    connection: &Connection,
    user_id: &str,
    record: &ModelRow,
    seconds: i64,
    now: i64,
) -> Result<i64, OrchestratorError> {
    connection.execute(
        "INSERT INTO voice_use (user_id, at, step, model_id, model, provider, seconds)
         VALUES (?1, ?2, 'hear', ?3, ?4, ?5, ?6)",
        params![
            user_id,
            now,
            record.id,
            record.model_name,
            record.provider,
            seconds
        ],
    )?;
    Ok(connection.last_insert_rowid())
}

impl SqliteWorkflowStore {
    /// Checks both limits and counts the call, in one step under the database lock, before the
    /// provider is called: two calls at once can't share the last place, and a restart keeps the
    /// count (VI-R12). A refused call leaves no row. The rows `uncounted` are left out of the day
    /// (VI-R420).
    pub fn begin_hearing(
        &self,
        user_id: &str,
        record: &ModelRow,
        seconds: i64,
        now: i64,
        uncounted: [Option<i64>; 2],
    ) -> Result<HearingStart, OrchestratorError> {
        let connection = self
            .connection
            .lock()
            .map_err(|_| OrchestratorError::StorageUnavailable)?;
        let full = minute_wait(&connection, user_id, "hear", RECORDINGS_PER_MINUTE, now)?;
        if let Some(retry_after) = full {
            return Ok(HearingStart::MinuteLimit { retry_after });
        }
        let (used, retry_after) = day_use(&connection, user_id, now, uncounted)?;
        if used + seconds > SECONDS_PER_DAY {
            return Ok(HearingStart::DayLimit {
                left: (SECONDS_PER_DAY - used).max(0),
                retry_after,
            });
        }
        let row = insert_hearing(&connection, user_id, record, seconds, now)?;
        Ok(HearingStart::Counted(row))
    }

    /// As [`Self::begin_hearing`] for a live call, whose length nobody knows yet: its row holds the
    /// most seconds it may last until [`Self::end_live`] (VI-R407).
    pub fn begin_live(
        &self,
        user_id: &str,
        record: &ModelRow,
        now: i64,
    ) -> Result<Result<LiveRow, LiveLimit>, OrchestratorError> {
        let connection = self
            .connection
            .lock()
            .map_err(|_| OrchestratorError::StorageUnavailable)?;
        let full = minute_wait(&connection, user_id, "hear", RECORDINGS_PER_MINUTE, now)?;
        if let Some(retry_after) = full {
            return Ok(Err(LiveLimit::Minute(retry_after)));
        }
        let (used, retry_after) = day_use(&connection, user_id, now, [None; 2])?;
        let max_seconds = (SECONDS_PER_DAY - used).min(wav::MAX_SECONDS.into());
        if max_seconds <= 0 {
            return Ok(Err(LiveLimit::Day(retry_after)));
        }
        let row = insert_hearing(&connection, user_id, record, max_seconds, now)?;
        Ok(Ok(LiveRow { row, max_seconds }))
    }

    /// Gives a live call its real `seconds` (VI-R416). With `ok` it is in the usage report, with
    /// its tokens and its cost.
    pub fn end_live(
        &self,
        row: i64,
        record: &ModelRow,
        seconds: i64,
        tokens: Option<(i64, i64)>,
        ok: bool,
    ) -> Result<(), OrchestratorError> {
        self.connection
            .lock()
            .map_err(|_| OrchestratorError::StorageUnavailable)?
            .execute(
                "UPDATE voice_use SET seconds = ?2 WHERE id = ?1",
                params![row, seconds],
            )?;
        if ok {
            self.finish_hearing(row, record, seconds, tokens)?;
        }
        Ok(())
    }

    /// Marks a call as answered, with its tokens and its cost. A call the record can't price has
    /// cost 0 and an empty record id.
    pub fn finish_hearing(
        &self,
        row: i64,
        record: &ModelRow,
        seconds: i64,
        tokens: Option<(i64, i64)>,
    ) -> Result<(), OrchestratorError> {
        self.finish_call(row, record, cost_of(record, seconds, tokens), tokens)
    }

    /// Checks both limits of fixes and counts this one, in one step under the database lock, before
    /// anything else is done for it (VI-R202). Recordings and fixes never count for each other.
    pub fn begin_fix(
        &self,
        user_id: &str,
        record: &ModelRow,
        now: i64,
    ) -> Result<FixStart, OrchestratorError> {
        let connection = self
            .connection
            .lock()
            .map_err(|_| OrchestratorError::StorageUnavailable)?;
        if let Some(retry_after) = minute_wait(&connection, user_id, "fix", FIXES_PER_MINUTE, now)?
        {
            return Ok(FixStart::MinuteLimit { retry_after });
        }
        let today = now - now.rem_euclid(DAY_SECONDS);
        let used: i64 = connection.query_row(
            "SELECT COUNT(*) FROM voice_use WHERE user_id = ?1 AND step = 'fix' AND at >= ?2",
            params![user_id, today],
            |row| row.get(0),
        )?;
        if used >= FIXES_PER_DAY {
            return Ok(FixStart::DayLimit {
                retry_after: wait(today + DAY_SECONDS, now, DAY_SECONDS),
            });
        }
        connection.execute(
            "INSERT INTO voice_use (user_id, at, step, model_id, model, provider)
             VALUES (?1, ?2, 'fix', ?3, ?4, ?5)",
            params![user_id, now, record.id, record.model_name, record.provider],
        )?;
        Ok(FixStart::Counted(connection.last_insert_rowid()))
    }

    /// Marks a fix as answered, with its tokens and what they cost.
    pub fn finish_fix(
        &self,
        row: i64,
        record: &ModelRow,
        tokens: Option<(i64, i64)>,
    ) -> Result<(), OrchestratorError> {
        self.finish_call(row, record, token_cost(record, tokens), tokens)
    }

    fn finish_call(
        &self,
        row: i64,
        record: &ModelRow,
        cost: Option<i64>,
        tokens: Option<(i64, i64)>,
    ) -> Result<(), OrchestratorError> {
        let (input, output) = tokens.unwrap_or_default();
        let connection = self
            .connection
            .lock()
            .map_err(|_| OrchestratorError::StorageUnavailable)?;
        connection.execute(
            "UPDATE voice_use SET ok = 1, prompt_tokens = ?2, completion_tokens = ?3,
                    cost_micro = ?4, model_id = ?5 WHERE id = ?1",
            params![
                row,
                input,
                output,
                cost.unwrap_or(0),
                if cost.is_some() { &record.id } else { "" },
            ],
        )?;
        Ok(())
    }

    /// Gives the seconds of a failed call back to the day, when the provider surely did not
    /// charge. The call still counts for the minute.
    pub fn free_hearing(&self, row: i64) -> Result<(), OrchestratorError> {
        let connection = self
            .connection
            .lock()
            .map_err(|_| OrchestratorError::StorageUnavailable)?;
        connection.execute(
            "UPDATE voice_use SET seconds = 0 WHERE id = ?1",
            params![row],
        )?;
        Ok(())
    }

    /// Seconds and cost of the answered calls on the last 30 UTC days, today included.
    pub fn voice_last_30_days(&self, now: i64) -> Result<(i64, i64), OrchestratorError> {
        let from = now - now.rem_euclid(DAY_SECONDS) - 29 * DAY_SECONDS;
        let connection = self
            .connection
            .lock()
            .map_err(|_| OrchestratorError::StorageUnavailable)?;
        Ok(connection.query_row(
            "SELECT IFNULL(SUM(CASE step WHEN 'hear' THEN seconds ELSE 0 END), 0),
                    IFNULL(SUM(cost_micro), 0)
             FROM voice_use WHERE ok = 1 AND at >= ?1",
            params![from],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model_records::UnitPrice;
    use std::sync::Arc;

    /// 2026-12-24 00:00 UTC.
    const DAY: i64 = 1_798_070_400;

    fn ears(minute: Option<i64>, input: i64, output: i64) -> ModelRow {
        let mut row = ModelRow::from_builtin(&vam_inference::ModelCatalogEntry::default());
        row.id = "ears".into();
        row.model_name = "acme/ears".into();
        row.provider = "openai".into();
        row.price_input_micro = input;
        row.price_output_micro = output;
        row.unit_prices = minute
            .map(|micro| UnitPrice {
                unit: UNIT_AUDIO_MINUTE.into(),
                micro,
            })
            .into_iter()
            .collect();
        row
    }

    fn store() -> SqliteWorkflowStore {
        SqliteWorkflowStore::in_memory().unwrap()
    }

    fn begin(store: &SqliteWorkflowStore, user: &str, seconds: i64, now: i64) -> HearingStart {
        store
            .begin_hearing(user, &ears(None, 0, 0), seconds, now, [None; 2])
            .unwrap()
    }

    fn counted(start: HearingStart) -> i64 {
        match start {
            HearingStart::Counted(row) => row,
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn an_eleventh_recording_waits_for_the_first_to_leave_the_window() {
        let store = store();
        let noon = DAY + 43_200;
        for i in 0..10 {
            counted(begin(&store, "ada", 1, noon + i));
        }
        assert_eq!(
            begin(&store, "ada", 1, noon + 20),
            HearingStart::MinuteLimit { retry_after: 40 }
        );
        // The first is exactly 60 seconds old: one place, and only one.
        counted(begin(&store, "ada", 1, noon + 60));
        assert_eq!(
            begin(&store, "ada", 1, noon + 60),
            HearingStart::MinuteLimit { retry_after: 1 }
        );
        counted(begin(&store, "bob", 1, noon + 60));
    }

    #[test]
    fn the_day_limit_counts_seconds_and_starts_again_at_midnight_utc() {
        let store = store();
        for i in 0..11 {
            counted(begin(&store, "ada", 300, DAY + i * 100));
        }
        // 3,300 used. 301 is over, 300 is exactly the rest.
        let late = DAY + 80_000;
        assert_eq!(
            begin(&store, "ada", 301, late),
            HearingStart::DayLimit {
                left: 300,
                retry_after: 6_400
            }
        );
        counted(begin(&store, "ada", 300, late));
        assert_eq!(
            begin(&store, "ada", 1, DAY + DAY_SECONDS - 1),
            HearingStart::DayLimit {
                left: 0,
                retry_after: 1
            }
        );
        counted(begin(&store, "bob", 300, late));
        counted(begin(&store, "ada", 300, DAY + DAY_SECONDS));
    }

    #[test]
    fn two_calls_at_once_cannot_share_the_last_place() {
        let dir = tempfile::tempdir().unwrap();
        let store = Arc::new(SqliteWorkflowStore::open(dir.path().join("vam.db")).unwrap());
        for _ in 0..9 {
            counted(begin(&store, "ada", 1, DAY));
        }
        let gate = Arc::new(std::sync::Barrier::new(8));
        let starts: Vec<HearingStart> = (0..8)
            .map(|_| {
                let (store, gate) = (store.clone(), gate.clone());
                std::thread::spawn(move || {
                    gate.wait();
                    begin(&store, "ada", 1, DAY)
                })
            })
            .collect::<Vec<_>>()
            .into_iter()
            .map(|t| t.join().unwrap())
            .collect();
        let passed = starts
            .iter()
            .filter(|s| matches!(s, HearingStart::Counted(_)))
            .count();
        assert_eq!(passed, 1, "{starts:?}");
    }

    #[test]
    fn the_count_survives_a_restart() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("vam.db");
        {
            let store = SqliteWorkflowStore::open(&path).unwrap();
            for _ in 0..10 {
                counted(begin(&store, "ada", 300, DAY));
            }
        }
        let store = SqliteWorkflowStore::open(&path).unwrap();
        assert!(matches!(
            begin(&store, "ada", 1, DAY + 1),
            HearingStart::MinuteLimit { .. }
        ));
        counted(begin(&store, "ada", 300, DAY + 100));
        counted(begin(&store, "ada", 300, DAY + 100));
        assert!(matches!(
            begin(&store, "ada", 1, DAY + 100),
            HearingStart::DayLimit { left: 0, .. }
        ));
    }

    #[test]
    fn a_refused_provider_call_gives_the_seconds_back() {
        let store = store();
        for i in 0..12 {
            let row = counted(begin(&store, "ada", 300, DAY + i * 100));
            if i == 0 {
                store.free_hearing(row).unwrap();
            }
        }
        // 11 x 300 are kept, the freed ones can be used again.
        let now = DAY + 5_000;
        counted(begin(&store, "ada", 300, now));
        assert!(matches!(
            begin(&store, "ada", 1, now),
            HearingStart::DayLimit { left: 0, .. }
        ));
        // A freed call keeps its place in the minute.
        for _ in 0..10 {
            let row = counted(begin(&store, "bob", 1, now));
            store.free_hearing(row).unwrap();
        }
        assert!(matches!(
            begin(&store, "bob", 1, now),
            HearingStart::MinuteLimit { .. }
        ));
        assert_eq!(store.voice_last_30_days(now).unwrap(), (0, 0));
    }

    fn live(
        store: &SqliteWorkflowStore,
        record: &ModelRow,
        now: i64,
    ) -> Result<LiveRow, LiveLimit> {
        store.begin_live("ada", record, now).unwrap()
    }

    #[test]
    fn a_live_connection_holds_its_most_seconds_and_gives_back_the_rest() {
        let store = store();
        let record = ears(None, 0, 0);
        let LiveRow { row, max_seconds } = live(&store, &record, DAY).unwrap();
        assert_eq!(max_seconds, 300);
        // 3,300 are left while it is open, 3,588 once it ended after 12 seconds.
        let refused = |left| HearingStart::DayLimit {
            left,
            retry_after: 86_300,
        };
        assert_eq!(begin(&store, "ada", 3_301, DAY + 100), refused(3_300));
        store.end_live(row, &record, 12, None, true).unwrap();
        assert_eq!(begin(&store, "ada", 3_589, DAY + 100), refused(3_588));
        // A row that is left out of the day counts for the minute all the same.
        let again = |seconds| {
            let start = store.begin_hearing("ada", &record, seconds, DAY + 50, [None, Some(row)]);
            start.unwrap()
        };
        counted(again(3_600));
        for _ in 0..8 {
            counted(again(0));
        }
        assert_eq!(again(0), HearingStart::MinuteLimit { retry_after: 10 });
    }

    #[test]
    fn the_last_40_seconds_of_the_day_are_the_limit() {
        let store = store();
        let record = ears(None, 0, 0);
        counted(begin(&store, "ada", 3_560, DAY));
        let LiveRow { row, max_seconds } = live(&store, &record, DAY + 1).unwrap();
        assert_eq!(max_seconds, 40);
        let used_up = Err(LiveLimit::Day(86_398));
        assert_eq!(live(&store, &record, DAY + 2), used_up);
        store.end_live(row, &record, 40, None, true).unwrap();
        assert_eq!(live(&store, &record, DAY + 2), used_up);
        for _ in 0..8 {
            counted(begin(&store, "ada", 0, DAY + 2));
        }
        let minute = Err(LiveLimit::Minute(58));
        assert_eq!(live(&store, &record, DAY + 2), minute);
    }

    #[test]
    fn each_live_ending_is_counted_right() {
        let by_minute = ears(Some(6_000), 0, 0);
        let by_token = ears(None, 1_000_000, 2_000_000);
        for (record, seconds, tokens, ok, want) in [
            // (seconds, prompt tokens, completion tokens, cost, ok)
            (&by_minute, 12, None, true, (12, 0, 0, 1_200, 1)),
            (&by_token, 12, Some((7, 2)), true, (12, 7, 2, 11, 1)),
            // Cancelled: no tokens came, so a price by the token gives none.
            (&by_token, 12, None, true, (12, 0, 0, 0, 1)),
            // The provider failed, after some sound and before any.
            (&by_minute, 5, None, false, (5, 0, 0, 0, 0)),
            (&by_minute, 0, None, false, (0, 0, 0, 0, 0)),
        ] {
            let store = store();
            let row = live(&store, record, DAY).unwrap().row;
            store.end_live(row, record, seconds, tokens, ok).unwrap();
            let connection = store.connection.lock().unwrap();
            let got: (i64, i64, i64, i64, i64) = connection
                .query_row(
                    "SELECT seconds, prompt_tokens, completion_tokens, cost_micro, ok
                     FROM voice_use WHERE id = ?1",
                    params![row],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
                )
                .unwrap();
            assert_eq!(got, want);
        }
    }

    #[test]
    fn cost_is_by_the_minute_else_by_token_else_unpriced() {
        let tokens = Some((1_500_000, 10));
        for (record, seconds, tokens, want) in [
            // 12 s x 6,402 / 60 = 1,280.4
            (ears(Some(6_402), 9, 9), 12, tokens, Some(1_280)),
            (ears(Some(6_402), 0, 0), 60, None, Some(6_402)),
            (ears(Some(1), 0, 0), 1, None, Some(0)),
            // 1.5 M x 3 / 1 M + 10 x 50,000 / 1 M = 4.5 + 0.5
            (ears(None, 3, 50_000), 12, tokens, Some(5)),
            (ears(None, 3, 0), 12, tokens, Some(4)),
            (ears(None, 0, 50_000), 12, tokens, Some(0)),
            (ears(None, 3, 50_000), 12, None, None),
            (ears(None, 0, 0), 12, tokens, None),
            (
                ears(None, 10_000_000_000, 0),
                1,
                Some((i64::MAX, 0)),
                Some(i64::MAX),
            ),
        ] {
            assert_eq!(cost_of(&record, seconds, tokens), want, "{record:?}");
        }
        // The row: a priced call keeps the record id, an unpriced one has none.
        let store = store();
        for record in [ears(Some(6_402), 0, 0), ears(None, 0, 0)] {
            let row = counted(
                store
                    .begin_hearing("ada", &record, 12, DAY, [None; 2])
                    .unwrap(),
            );
            store
                .finish_hearing(row, &record, 12, Some((7, 8)))
                .unwrap();
        }
        let connection = store.connection.lock().unwrap();
        let rows: Vec<(String, i64, i64, i64, i64)> = connection
            .prepare(
                "SELECT model_id, prompt_tokens, completion_tokens, cost_micro, ok
                 FROM voice_use ORDER BY id",
            )
            .unwrap()
            .query_map([], |r| {
                Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?))
            })
            .unwrap()
            .map(Result::unwrap)
            .collect();
        assert_eq!(
            rows,
            [("ears".into(), 7, 8, 1_280, 1), (String::new(), 7, 8, 0, 1)]
        );
    }

    fn fix(store: &SqliteWorkflowStore, user: &str, now: i64) -> FixStart {
        store.begin_fix(user, &ears(None, 0, 0), now).unwrap()
    }

    #[test]
    fn the_301st_fix_waits_for_midnight_utc() {
        let store = store();
        for i in 0..300 {
            assert!(matches!(
                fix(&store, "ada", DAY + i * 10),
                FixStart::Counted(_)
            ));
        }
        let now = DAY + 80_000;
        assert_eq!(
            fix(&store, "ada", now),
            FixStart::DayLimit { retry_after: 6_400 }
        );
        assert!(matches!(fix(&store, "bob", now), FixStart::Counted(_)));
        // Recordings are counted apart.
        counted(begin(&store, "ada", 300, now));
        assert!(matches!(
            fix(&store, "ada", DAY + DAY_SECONDS),
            FixStart::Counted(_)
        ));
    }

    #[test]
    fn fixes_and_recordings_do_not_share_a_minute() {
        let store = store();
        for _ in 0..10 {
            assert!(matches!(fix(&store, "ada", DAY), FixStart::Counted(_)));
        }
        assert_eq!(
            fix(&store, "ada", DAY + 20),
            FixStart::MinuteLimit { retry_after: 40 }
        );
        for _ in 0..10 {
            counted(begin(&store, "ada", 1, DAY + 20));
        }
        assert!(matches!(
            begin(&store, "ada", 1, DAY + 20),
            HearingStart::MinuteLimit { .. }
        ));
        assert!(matches!(fix(&store, "ada", DAY + 60), FixStart::Counted(_)));
    }

    #[test]
    fn two_fixes_at_once_cannot_share_the_last_place() {
        let store = Arc::new(store());
        for _ in 0..9 {
            fix(&store, "ada", DAY);
        }
        let gate = Arc::new(std::sync::Barrier::new(8));
        let threads: Vec<_> = (0..8)
            .map(|_| {
                let (store, gate) = (store.clone(), gate.clone());
                std::thread::spawn(move || {
                    gate.wait();
                    matches!(fix(&store, "ada", DAY), FixStart::Counted(_))
                })
            })
            .collect();
        let passed = threads.into_iter().map(|t| t.join().unwrap());
        assert_eq!(passed.filter(|counted| *counted).count(), 1);
    }

    #[test]
    fn a_fix_is_never_priced_by_the_minute() {
        let store = store();
        // A price per minute alone prices nothing; with token prices, those count.
        for (record, tokens, cost) in [
            (ears(Some(6_402), 0, 0), Some((1_000_000, 10)), 0),
            (ears(Some(6_402), 3, 50_000), Some((1_500_000, 10)), 5),
            (ears(None, 3, 50_000), None, 0),
        ] {
            let FixStart::Counted(row) = store.begin_fix("ada", &record, DAY).unwrap() else {
                panic!("refused");
            };
            store.finish_fix(row, &record, tokens).unwrap();
            let connection = store.connection.lock().unwrap();
            let got: (String, i64, i64, i64, String) = connection
                .query_row(
                    "SELECT step, seconds, ok, cost_micro, model_id FROM voice_use WHERE id = ?1",
                    [row],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
                )
                .unwrap();
            let id = if cost > 0 { "ears" } else { "" };
            assert_eq!(got, ("fix".into(), 0, 1, cost, id.into()));
        }
    }

    #[test]
    fn the_last_30_days_include_today() {
        let store = store();
        let record = ears(Some(60), 0, 0);
        for at in [DAY - 29 * DAY_SECONDS - 1, DAY - 29 * DAY_SECONDS, DAY] {
            let row = counted(
                store
                    .begin_hearing("ada", &record, 10, at, [None; 2])
                    .unwrap(),
            );
            store.finish_hearing(row, &record, 10, None).unwrap();
        }
        assert_eq!(store.voice_last_30_days(DAY + 50).unwrap(), (20, 20));
    }

    #[test]
    fn an_older_database_starts_with_voice_off() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("vam.db");
        {
            let store = SqliteWorkflowStore::open(&path).unwrap();
            let connection = store.connection.lock().unwrap();
            connection
                .execute_batch(
                    "DROP TABLE node_voice; DROP TABLE voice_use;
                     ALTER TABLE models DROP COLUMN unit_prices;",
                )
                .unwrap();
        }
        let store = SqliteWorkflowStore::open(&path).unwrap();
        assert_eq!(
            store.node_voice().unwrap(),
            crate::node_voice::VoiceSetting::default()
        );
        assert!(!store.node_voice().unwrap().enabled);
        counted(begin(&store, "ada", 1, DAY));
        assert!(store
            .effective_models()
            .unwrap()
            .iter()
            .all(|r| r.unit_prices.is_empty()));
    }
}
