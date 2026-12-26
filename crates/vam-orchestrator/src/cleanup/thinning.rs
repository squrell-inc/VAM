//! Which versions of a history may go because of their age (DS-R401 to R404, R414, R416).
//!
//! A version goes only when the table of DS-R21 lets it go at today's date and also with the age
//! VAM has counted itself. A version recorded while the date can't be trusted keeps its place for
//! 30 counted days, and never makes an older one count as "not the last of its hour".

use std::collections::{BTreeMap, BTreeSet};

use rusqlite::{params, Connection, Row};

use super::clock::{Counted, DAY_MS, HOUR_MS};

pub(super) const SCHEMA: &str = "
    -- What each pass saw of each history: a version's counted age starts at the first row that
    -- has its number. The rowid gives the order.
    CREATE TABLE IF NOT EXISTS cleanup_passes (
        data_set_id TEXT NOT NULL,
        counted_ms INTEGER NOT NULL,
        highest INTEGER NOT NULL,
        highest_at_ms INTEGER NOT NULL,
        jumps INTEGER NOT NULL,
        -- 1: the versions first seen here have a recorded hour and day that can't be trusted.
        untrusted INTEGER NOT NULL
    );
    CREATE INDEX IF NOT EXISTS idx_cleanup_passes_set ON cleanup_passes(data_set_id);
";

/// What a pass noted about a history.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Note {
    pub counted_ms: i64,
    pub highest: u64,
    /// The time recorded with that version. It tells a history that was replaced.
    pub highest_at_ms: i64,
    pub jumps: i64,
    pub untrusted: bool,
}

/// A version's number and recorded time.
pub(super) type Stamp = (u64, i64);

/// The notes of a history, oldest first, after this pass has added its own: those of another
/// history with the same name are dropped, and so are those that no version needs any more.
pub(super) fn add_note(notes: &[Note], versions: &[Stamp], counted: Counted) -> Vec<Note> {
    let at: BTreeMap<u64, i64> = versions.iter().copied().collect();
    let Some((&highest, &highest_at_ms)) = at.last_key_value() else {
        return Vec::new();
    };
    let replaced = notes.iter().any(|note| {
        note.highest > highest
            || at
                .get(&note.highest)
                .is_some_and(|&at| at != note.highest_at_ms)
    });
    let mut notes = match replaced {
        true => Vec::new(),
        false => notes.to_vec(),
    };
    let mut latest = i64::MIN;
    let mut in_order = true;
    for &at in at.values() {
        in_order &= at >= latest;
        latest = latest.max(at);
    }
    let untrusted = !in_order || notes.last().is_none_or(|last| last.jumps != counted.jumps);
    notes.push(Note {
        counted_ms: counted.ms,
        highest,
        highest_at_ms,
        jumps: counted.jumps,
        untrusted,
    });
    let last = notes.len() - 1;
    let mut below = 0;
    let mut needed = Vec::new();
    for (n, note) in notes.iter().enumerate() {
        let first_seen_here = at.keys().any(|&v| v > below && v <= note.highest);
        if first_seen_here || n == last {
            needed.push(*note);
        }
        below = below.max(note.highest);
    }
    needed
}

/// The versions that may go because of their age. `notes` has this pass's own.
pub(super) fn may_go(
    notes: &[Note],
    versions: &[Stamp],
    counted: Counted,
    date_ms: i64,
) -> BTreeSet<u64> {
    let note_of = |n: u64| notes.iter().find(|note| note.highest >= n);
    let trusted = |n: u64| note_of(n).is_some_and(|note| !note.untrusted);
    // Between two jumps of the clock. The same recorded day on both sides of one may be two days.
    let stretch = |n: u64| note_of(n).map(|note| note.jumps);
    let last_of = |span: i64| {
        let mut last: BTreeMap<(Option<i64>, i64), u64> = BTreeMap::new();
        for &(n, at) in versions.iter().filter(|v| trusted(v.0)) {
            let of = (stretch(n), at.div_euclid(span));
            let slot = last.entry(of).or_insert(n);
            *slot = n.max(*slot);
        }
        last
    };
    let (hours, days) = (last_of(HOUR_MS), last_of(DAY_MS));
    let newest = versions.iter().map(|v| v.0).max();
    versions
        .iter()
        .filter(|&&(n, at)| {
            // Without a note it is new. Every caller has added one.
            let age = note_of(n).map_or(0, |note| counted.ms - note.counted_ms);
            if Some(n) == newest || (!trusted(n) && age <= 30 * DAY_MS) {
                return false;
            }
            let is_last = |of: &BTreeMap<(Option<i64>, i64), u64>, span: i64| {
                of.get(&(stretch(n), at.div_euclid(span)))
                    .is_none_or(|&last| last <= n)
            };
            let kept_at = |age: i64| {
                age <= DAY_MS
                    || (age <= 7 * DAY_MS && is_last(&hours, HOUR_MS))
                    || (age <= 30 * DAY_MS && is_last(&days, DAY_MS))
            };
            !kept_at(age) && !kept_at(date_ms.saturating_sub(at))
        })
        .map(|v| v.0)
        .collect()
}

pub(super) fn read_notes(conn: &Connection, id: &str) -> rusqlite::Result<Vec<Note>> {
    let mut stmt = conn.prepare(
        "SELECT counted_ms, highest, highest_at_ms, jumps, untrusted FROM cleanup_passes
         WHERE data_set_id = ?1 ORDER BY rowid",
    )?;
    let notes = stmt.query_map([id], note)?;
    notes.collect()
}

fn note(r: &Row<'_>) -> rusqlite::Result<Note> {
    let highest: i64 = r.get(1)?;
    Ok(Note {
        counted_ms: r.get(0)?,
        highest: u64::try_from(highest)
            .map_err(|_| rusqlite::Error::IntegralValueOutOfRange(1, highest))?,
        highest_at_ms: r.get(2)?,
        jumps: r.get(3)?,
        untrusted: r.get(4)?,
    })
}

pub(super) fn write_notes(conn: &mut Connection, id: &str, notes: &[Note]) -> rusqlite::Result<()> {
    let tx = conn.transaction()?;
    tx.execute("DELETE FROM cleanup_passes WHERE data_set_id = ?1", [id])?;
    for note in notes {
        tx.execute(
            "INSERT INTO cleanup_passes
                (data_set_id, counted_ms, highest, highest_at_ms, jumps, untrusted)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            params![
                id,
                note.counted_ms,
                i64::try_from(note.highest).unwrap_or(i64::MAX),
                note.highest_at_ms,
                note.jumps,
                note.untrusted
            ],
        )?;
    }
    tx.commit()
}

#[cfg(test)]
mod tests {
    use super::*;

    const START: i64 = 1_798_070_400_000;

    /// A history with a clock, for as many passes as a test likes.
    #[derive(Clone)]
    struct Sim {
        true_ms: i64,
        counted: Counted,
        date_off: i64,
        next: u64,
        /// Number, recorded time, true time.
        versions: Vec<(u64, i64, i64)>,
        notes: Vec<Note>,
    }

    impl Sim {
        fn new() -> Self {
            let counted = Counted {
                ms: 0,
                jumps: 0,
                last_pass_ms: None,
            };
            Self {
                true_ms: START,
                counted,
                date_off: 0,
                next: 1,
                versions: Vec::new(),
                notes: Vec::new(),
            }
        }

        fn date(&self) -> i64 {
            self.true_ms + self.date_off
        }

        fn go(&mut self, ms: i64) {
            self.true_ms += ms;
            self.counted.ms += ms;
        }

        fn set_date(&mut self, by: i64) {
            self.date_off += by;
            self.counted.jumps += 1;
        }

        fn off(&mut self, ms: i64) {
            self.true_ms += ms;
            self.counted.jumps += 1;
        }

        fn save(&mut self) -> u64 {
            self.versions.push((self.next, self.date(), self.true_ms));
            self.next += 1;
            self.next - 1
        }

        fn stamps(&self) -> Vec<Stamp> {
            self.versions.iter().map(|v| (v.0, v.1)).collect()
        }

        fn pass(&mut self) -> BTreeSet<u64> {
            self.notes = add_note(&self.notes, &self.stamps(), self.counted);
            let gone = may_go(&self.notes, &self.stamps(), self.counted, self.date());
            self.versions.retain(|v| !gone.contains(&v.0));
            gone
        }

        fn numbers(&self) -> Vec<u64> {
            self.versions.iter().map(|v| v.0).collect()
        }
    }

    #[test]
    fn a_version_is_as_old_as_the_first_note_that_saw_it() {
        let mut sim = Sim::new();
        sim.save();
        sim.pass();
        sim.go(DAY_MS);
        sim.save();
        sim.pass();
        sim.go(DAY_MS);
        sim.pass();
        let first_seen = |n: u64| {
            let mut notes = sim.notes.iter();
            notes.find(|note| note.highest >= n).unwrap().counted_ms
        };
        assert_eq!((first_seen(1), first_seen(2)), (0, DAY_MS));
        // Notes that no version needs don't pile up.
        for _ in 0..10 {
            sim.go(DAY_MS);
            sim.pass();
        }
        assert_eq!(sim.notes.len(), 3);
    }

    #[test]
    fn a_version_no_pass_has_seen_is_new() {
        let counted = Counted {
            ms: 100 * DAY_MS,
            jumps: 0,
            last_pass_ms: None,
        };
        let old = [(1, START - 90 * DAY_MS), (2, START)];
        assert!(may_go(&[], &old, counted, START).is_empty());
        let notes = add_note(&[], &old, counted);
        assert!(may_go(&notes, &old, counted, START).is_empty());
    }

    #[test]
    fn a_date_ten_years_ahead_removes_nothing_too_early() {
        let mut sim = Sim::new();
        for _ in 0..5 {
            sim.save();
            sim.go(HOUR_MS / 10);
        }
        sim.pass();
        sim.set_date(3650 * DAY_MS);
        for day in 1..=30 {
            sim.go(DAY_MS);
            assert!(sim.pass().is_empty(), "day {day}");
        }
        sim.go(DAY_MS);
        assert_eq!(sim.pass(), BTreeSet::from([1, 2, 3, 4]));
    }

    #[test]
    fn a_date_in_the_past_removes_nothing() {
        let mut sim = Sim::new();
        for _ in 0..5 {
            sim.save();
            sim.go(HOUR_MS / 10);
        }
        sim.pass();
        sim.set_date(-3650 * DAY_MS);
        for _ in 0..60 {
            sim.go(DAY_MS);
            assert!(sim.pass().is_empty());
        }
    }

    #[test]
    fn versions_stamped_in_1970_are_kept_their_full_time() {
        let mut sim = Sim::new();
        sim.pass();
        sim.set_date(-START);
        for _ in 0..4 {
            sim.save();
            sim.go(1000);
        }
        sim.set_date(START);
        sim.save();
        for day in 0..=30 {
            assert!(sim.pass().is_empty(), "day {day}");
            sim.go(DAY_MS);
        }
        assert_eq!(sim.pass(), BTreeSet::from([1, 2, 3, 4]));
    }

    #[test]
    fn with_a_right_clock_the_table_of_ds_r21_is_reached_in_31_passes() {
        let mut sim = Sim::new();
        sim.save();
        sim.pass();
        let mut all = vec![(1, START)];
        for quarter in 0..4 * 24 * 70 {
            sim.go(HOUR_MS / 4);
            let n = sim.save();
            all.push((n, sim.date()));
            if quarter % (4 * 24) == 4 * 24 - 1 {
                sim.pass();
            }
        }
        // A version is counted from the pass that first saw it, so it goes up to a day later than
        // the table says, and the next pass a day after that.
        let kept = vam_storage::kept_versions(&all, sim.date());
        let have: BTreeSet<u64> = sim.numbers().into_iter().collect();
        assert!(have.is_superset(&kept));
        let late = vam_storage::kept_versions(&all, sim.date() - DAY_MS);
        for n in have.difference(&kept) {
            assert!(late.contains(n), "{n}");
        }
        assert!(have.len() < 4 * 48 + 24 * 7 + 31, "{}", have.len());
    }

    #[test]
    fn versions_from_a_day_with_a_clock_jump_are_never_merged_by_hour_or_day() {
        let mut sim = Sim::new();
        sim.save();
        sim.pass();
        sim.go(HOUR_MS);
        sim.set_date(HOUR_MS);
        for _ in 0..3 {
            sim.save();
            sim.go(60_000);
        }
        for _ in 0..30 {
            sim.pass();
            sim.go(DAY_MS);
            assert_eq!(sim.numbers()[..4], [1, 2, 3, 4]);
            sim.save();
        }
        sim.go(DAY_MS);
        assert_eq!(
            sim.pass().into_iter().take(4).collect::<Vec<_>>(),
            [1, 2, 3, 4]
        );
    }

    #[test]
    fn a_jump_that_was_corrected_before_the_pass_still_counts() {
        let mut sim = Sim::new();
        sim.save();
        sim.pass();
        sim.set_date(-DAY_MS / 2);
        sim.save();
        sim.set_date(DAY_MS / 2);
        sim.save();
        // The passes in between could not handle this history: it has no note of them.
        sim.go(3 * DAY_MS);
        sim.save();
        for _ in 0..10 {
            sim.pass();
            sim.go(DAY_MS);
        }
        assert_eq!(sim.numbers(), [1, 2, 3, 4]);
    }

    #[test]
    fn a_version_with_a_wrong_time_never_pushes_out_an_older_one() {
        let mut sim = Sim::new();
        sim.save();
        sim.pass();
        sim.go(DAY_MS);
        // Recorded in the same hour as version 1, with no jump that VAM noticed.
        sim.versions.push((2, START + 60_000, sim.true_ms));
        sim.versions.push((3, START + 30_000, sim.true_ms));
        sim.next = 4;
        for _ in 0..20 {
            sim.pass();
            sim.go(DAY_MS);
        }
        assert_eq!(sim.numbers(), [1, 2, 3]);
    }

    #[test]
    fn the_same_day_before_and_after_a_jump_is_two_days() {
        let mut sim = Sim::new();
        sim.pass();
        sim.save();
        sim.pass();
        sim.go(DAY_MS);
        sim.set_date(-DAY_MS);
        sim.pass();
        // A pass without a jump since the last one: this version is trusted too.
        sim.go(HOUR_MS / 2);
        sim.save();
        sim.pass();
        for day in 0..29 {
            assert!(sim.pass().is_empty(), "day {day}");
            sim.go(DAY_MS);
        }
        assert_eq!(sim.numbers(), [1, 2]);
    }

    #[test]
    fn a_clock_that_restarts_at_the_same_time_every_day_merges_nothing() {
        let mut sim = Sim::new();
        sim.pass();
        for day in 0..25 {
            // The computer has no battery: every morning is the same morning.
            sim.off(10 * HOUR_MS);
            sim.date_off = START - sim.true_ms;
            for _ in 0..3 {
                sim.go(60_000);
                sim.save();
            }
            sim.go(14 * HOUR_MS);
            assert!(sim.pass().is_empty(), "day {day}");
        }
        assert_eq!(sim.versions.len(), 75);
    }

    #[test]
    fn notes_ahead_of_the_history_are_dropped() {
        let counted = |ms| Counted {
            ms,
            jumps: 0,
            last_pass_ms: None,
        };
        let notes = add_note(&[], &[(7, START)], counted(5));
        let notes = add_note(&notes, &[(3, START)], counted(9));
        assert_eq!(notes.len(), 1);
        assert_eq!((notes[0].counted_ms, notes[0].highest), (9, 3));
        assert!(notes[0].untrusted);
    }

    #[test]
    fn notes_of_a_replaced_history_are_dropped() {
        let counted = |ms| Counted {
            ms,
            jumps: 0,
            last_pass_ms: None,
        };
        let notes = add_note(&[], &[(3, START)], counted(5));
        let notes = add_note(&notes, &[(3, START + 1), (4, START + 2)], counted(9));
        assert_eq!(notes.iter().map(|n| n.counted_ms).collect::<Vec<_>>(), [9]);
    }

    fn random(seed: &mut u64, below: u64) -> u64 {
        *seed ^= *seed << 13;
        *seed ^= *seed >> 7;
        *seed ^= *seed << 17;
        (*seed >> 11) % below
    }

    /// No version goes before the table allows it by its true age, whatever the date does.
    #[test]
    fn a_thousand_histories_with_a_wild_clock_lose_nothing_early() {
        let seed = std::env::var("VAM_CLEANUP_SEED").ok();
        let seed = seed.map_or_else(
            || crate::data_sets::now_ms() as u64 | 1,
            |s| s.parse().unwrap(),
        );
        println!("VAM_CLEANUP_SEED={seed}");
        let mut rng = seed;
        let mut removed = 0;
        for history in 0..1000 {
            let mut sim = Sim::new();
            let mut all: BTreeMap<u64, i64> = BTreeMap::new();
            let wild = history % 4 != 0;
            for _ in 0..60 + random(&mut rng, 200) {
                let some_ms = |rng: &mut u64| {
                    let span =
                        [HOUR_MS / 6, HOUR_MS, 8 * HOUR_MS, 2 * DAY_MS][random(rng, 4) as usize];
                    1 + random(rng, span as u64) as i64
                };
                sim.go(some_ms(&mut rng));
                match random(&mut rng, 20) {
                    0 if wild => {
                        let by = some_ms(&mut rng) * (1 + random(&mut rng, 2000) as i64);
                        sim.set_date(if random(&mut rng, 2) == 0 { by } else { -by });
                    }
                    1 if wild => sim.set_date(-sim.date_off),
                    2 if wild => sim.off(some_ms(&mut rng) * 20),
                    // One reading in five minutes is close enough to be no jump.
                    3 => sim.date_off += random(&mut rng, 60_000) as i64,
                    4..=8 => {
                        let gone = sim.pass();
                        removed += gone.len();
                        for n in gone {
                            let age = sim.true_ms - all[&n];
                            let next = all.range(n + 1..).next().map(|v| v.1 - all[&n]);
                            let next = next.expect("the newest never goes");
                            // Two of one recorded hour or day are at most that far apart.
                            let slack = 60 * 60_000;
                            let fine = age > 30 * DAY_MS
                                || (age > 7 * DAY_MS && next <= DAY_MS + slack)
                                || (age > DAY_MS && next <= HOUR_MS + slack);
                            assert!(
                                fine,
                                "seed {seed}, history {history}: version {n} went at {age} ms, \
                                 the next one came after {next} ms"
                            );
                        }
                    }
                    _ => {
                        let n = sim.save();
                        all.insert(n, sim.true_ms);
                    }
                }
            }
        }
        assert!(removed > 1000, "the passes removed only {removed}");
    }
}
