//! The watchdog and the commit (full-apps FA-R17), tried on the program itself: when the time is
//! over it answers, also when SQLite does not come back, and what it says about a press is what
//! the file says.

mod common;

use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use common::{
    db, error, folder, look, look_ask, names, prepare, press_ask, printed, program, request, rows,
    state, TABLES,
};
use serde_json::json;
use vam_spec::app_core::{CoreAnswer, CoreAsk, CoreRequest, Needs};

/// One step for SQLite that takes minutes, so it never looks at the clock.
const SLOW: &str = "select printf('%.*c', 900000, 'a') \
                    like '%' || printf('%.*c', 49000, 'a') || 'b' as v";
const TOO_SLOW: (&str, &str) = ("too_slow", "it took longer than it may");

fn within(own: &[(&str, &str)], ask: CoreAsk, limit_ms: u64) -> CoreRequest {
    let mut request = request(own, ask);
    request.limit_ms = limit_ms;
    request
}

/// The answer of the program, which must come long before the statement would end.
fn answered(request: &CoreRequest) -> CoreAnswer {
    let started = Instant::now();
    let got = printed(program(request));
    assert!(started.elapsed() < Duration::from_secs(5), "{got:?}");
    got
}

fn titles(folder: &Path) -> Vec<String> {
    rows(folder, "select title from todo order by id")
        .into_iter()
        .map(|row| row[0].as_str().unwrap().to_string())
        .collect()
}

#[test]
fn a_slow_like_is_ended_by_the_watchdog() {
    let (_dir, folder) = folder();
    db(&folder, TABLES);
    let queries = format!("-- name: todos :one\n{SLOW};");
    let actions =
        format!("-- name: add :free\ninsert into todo (title) values ('milk');\n{SLOW};\n");
    for (own, asked) in [
        (("queries.sql", &queries), look_ask(&folder)),
        (("queries.sql", &queries), CoreAsk::Check { old: None }),
        (
            ("actions.sql", &actions),
            press_ask(&folder, "add", json!({})),
        ),
    ] {
        // The check runs the action's statements only to prepare them.
        let got = answered(&within(&[(own.0, own.1)], asked, 100));
        assert_eq!(error(&got), TOO_SLOW);
        assert_eq!(got.core, None);
    }
    assert!(titles(&folder).is_empty());
}

#[test]
fn a_question_that_the_watchdog_ends_after_a_press_is_named_and_the_row_is_there() {
    let (_dir, folder) = folder();
    let queries = format!("-- name: fine :one\nselect 1 as a;\n-- name: slow :one\n{SLOW};\n");
    let actions = "-- name: add (title: text) :free \"Added {title}\"\n\
                   insert into todo (title) values (:title);\n";
    let got = answered(&within(
        &[("queries.sql", &queries), ("actions.sql", actions)],
        press_ask(&folder, "add", json!({"title": "milk"})),
        100,
    ));
    assert!(
        got.ok && got.state.is_none() && got.error.is_none(),
        "{got:?}"
    );
    assert_eq!(got.result.unwrap().message, "Added milk");
    assert_eq!(
        got.core.unwrap().faults[0].to_string(),
        "queries.sql, line 4, question slow: the time was over before this question was done. \
         Make the questions do less work."
    );
    assert_eq!(titles(&folder), ["milk"]);
}

#[test]
fn the_next_look_after_a_cut_off_press_asks_for_a_repair() {
    let (_dir, folder) = folder();
    db(&folder, &format!("{TABLES}create table bulk (b blob);"));
    db(&folder, "insert into todo (title) values ('old')");
    // More than SQLite's cache holds, so a part of it is in the file before the commit.
    let blob = "insert into bulk values (zeroblob(900000));\n".repeat(6);
    let actions =
        format!("-- name: add :free\ninsert into todo (title) values ('new');\n{blob}{SLOW};\n");
    let got = answered(&within(
        &[("actions.sql", &actions)],
        press_ask(&folder, "add", json!({})),
        500,
    ));
    assert_eq!(error(&got), TOO_SLOW);
    assert_eq!(names(&folder), ["app.db", "app.db-journal"]);

    assert_eq!(common::needs(&look(&folder, &[])), Needs::Repair);
    assert_eq!(
        state(&prepare(&folder, &[])),
        json!({"todos": [{"id": 1, "title": "old"}]})
    );
    assert!(rows(&folder, "select 1 from bulk").is_empty());
    assert_eq!(rows(&folder, "pragma integrity_check"), [[json!("ok")]]);
    assert_eq!(names(&folder), ["app.db"]);
}

/// A connection that reads `app.db` and so keeps every commit waiting.
fn reader(folder: &Path) -> rusqlite::Connection {
    let reader = rusqlite::Connection::open(folder.join("app.db")).unwrap();
    reader
        .execute_batch("begin; select * from sqlite_schema;")
        .unwrap();
    reader
}

#[test]
fn a_commit_that_has_begun_is_waited_for_and_the_press_is_told_as_saved() {
    let (_dir, folder) = folder();
    db(&folder, TABLES);
    // The question can't end, so only the watchdog can answer.
    let queries = format!("-- name: slow :one\n{SLOW};");
    let actions = "-- name: add :free \"Added\"\ninsert into todo (title) values ('milk');";
    let held = reader(&folder);
    let mut child = program(&within(
        &[("queries.sql", &queries), ("actions.sql", actions)],
        press_ask(&folder, "add", json!({})),
        0,
    ));
    // The time was over after a quarter of a second, and the commit still waits.
    std::thread::sleep(Duration::from_millis(600));
    assert!(child.try_wait().unwrap().is_none());
    held.execute_batch("rollback").unwrap();
    let got = printed(child);
    assert!(got.ok && got.state.is_none(), "{got:?}");
    assert_eq!(got.result.unwrap().message, "Added");
    let fault = got.core.unwrap().faults[0].to_string();
    assert!(
        fault.contains("question slow: the time was over"),
        "{fault}"
    );
    assert_eq!(titles(&folder), ["milk"]);
}

#[test]
fn a_commit_that_fails_after_the_time_saves_nothing_and_says_so() {
    let (_dir, folder) = folder();
    db(&folder, TABLES);
    let held = reader(&folder);
    let got = printed(program(&within(
        &[],
        press_ask(&folder, "add", json!({"title": "milk"})),
        0,
    )));
    // The reader stays past the second that the commit waits. The watchdog, which waits for the
    // commit, answers; the program itself would say `busy`.
    assert!(["too_slow", "busy"].contains(&error(&got).0), "{got:?}");
    held.execute_batch("rollback").unwrap();
    assert!(titles(&folder).is_empty());
}

#[test]
fn a_prepare_that_is_cut_off_at_its_commit_leaves_all_tables() {
    let (_dir, folder) = folder();
    db(&folder, "pragma user_version = 3");
    let held = reader(&folder);
    let mut child = program(&within(&[], common::prepare_ask(&folder), 0));
    std::thread::sleep(Duration::from_millis(600));
    assert!(child.try_wait().unwrap().is_none());
    held.execute_batch("rollback").unwrap();
    // The commit is waited for. Then the time is over, unless the program was done first.
    let got = printed(child);
    assert!(got.ok || error(&got) == TOO_SLOW, "{got:?}");
    assert_eq!(state(&look(&folder, &[])), json!({"todos": []}));
}

const DUE: (&str, &str) = (
    "changes/001-due.sql",
    "alter table todo add column due text;",
);
/// The same one step, in a change.
const SLOW_CHANGE: (&str, &str) = (
    "changes/002-slow.sql",
    "insert into todo (title) select printf('%.*c', 900000, 'a') \
     like '%' || printf('%.*c', 49000, 'a') || 'b';",
);

fn number(folder: &Path) -> i64 {
    rows(folder, "pragma user_version")[0][0].as_i64().unwrap()
}

/// The names of the change files that an answer says ran.
fn ran(answer: &CoreAnswer) -> Vec<&str> {
    let core = answer.core.as_ref();
    core.map(|core| core.changes.iter().map(String::as_str).collect())
        .unwrap_or_default()
}

/// Runs the program with `limit_ms` on tables with one row, and says when its answer came.
fn timed(
    own: &[(&str, &str)],
    ask: impl Fn(&Path) -> CoreAsk,
    limit_ms: u64,
) -> (CoreAnswer, Duration, i64) {
    let (_dir, folder) = folder();
    db(
        &folder,
        &format!("{TABLES}insert into todo (title) values ('a')"),
    );
    let request = within(own, ask(&folder), limit_ms);
    let started = Instant::now();
    let got = printed(program(&request));
    (got, started.elapsed(), number(&folder))
}

/// Whether an answer came when a time of `ms` was over, and not much later.
fn at(took: Duration, ms: u64, later: u64) -> bool {
    took >= Duration::from_millis(ms) && took < Duration::from_millis(ms + later)
}

/// A prepare has 10 s only when a change is missing (full-apps FA-R69). The long step is one in
/// which SQLite does not look at the clock, so only the watchdog ends it.
#[test]
fn a_prepare_stops_at_5_s_without_a_missing_change_and_at_10_s_with_one() {
    let queries = format!("-- name: todos :one\n{SLOW};");
    let slow = ("queries.sql", queries.as_str());
    let prepare = |own: &[(&str, &str)], limit_ms| timed(own, common::prepare_ask, limit_ms);
    std::thread::scope(|scope| {
        // Without a missing change it stops at 5 s, also under a node's maximum of 6 s.
        for limit_ms in [30_000, 6_000] {
            scope.spawn(move || {
                let (got, took, _) = prepare(&[slow], limit_ms);
                assert_eq!(error(&got), TOO_SLOW);
                assert!(at(took, 5_000, 900), "{took:?}");
            });
        }
        // With one it has 10 s, or the 6 s of the node, and what ran is told as saved.
        for (limit_ms, ms) in [(30_000, 10_000), (6_000, 6_000)] {
            scope.spawn(move || {
                let (got, took, number) = prepare(&[slow, DUE], limit_ms);
                assert!(got.ok && got.state.is_none(), "{got:?}");
                assert_eq!(ran(&got), [DUE.0]);
                assert_eq!(number, 1);
                assert!(at(took, ms, 2_000), "{took:?}");
            });
        }
        // A change that is too slow is not.
        scope.spawn(move || {
            let (got, took, number) = prepare(&[DUE, SLOW_CHANGE], 30_000);
            assert_eq!(error(&got), TOO_SLOW);
            assert_eq!((got.core, number), (None, 0));
            assert!(at(took, 10_000, 2_000), "{took:?}");
        });
    });
}

/// A trial of 4 s gives its changes 2 s, and its questions the rest (full-apps FA-R69, FA-R70).
#[test]
fn a_long_step_ends_a_trial_at_half_its_time_in_a_change_and_at_its_end_in_a_question() {
    let queries = format!("-- name: todos :one\n{SLOW};");
    let slow = ("queries.sql", queries.as_str());
    let trial = |own: &[(&str, &str)]| {
        let (_dir, copy) = folder();
        timed(own, |data| common::trial_ask(data, &copy), 4_000)
    };
    std::thread::scope(|scope| {
        scope.spawn(move || {
            let (got, took, number) = trial(&[DUE, SLOW_CHANGE]);
            assert_eq!(error(&got), TOO_SLOW);
            assert_eq!((got.core, number), (None, 0));
            assert!(at(took, 2_000, 1_500), "{took:?}");
        });
        // The files that passed are told beside a question that is too slow.
        for changes in [&[DUE][..], &[]] {
            scope.spawn(move || {
                let mut own = vec![slow];
                own.extend_from_slice(changes);
                let (got, took, number) = trial(&own);
                assert_eq!(error(&got), TOO_SLOW);
                let names: Vec<&str> = changes.iter().map(|change| change.0).collect();
                assert_eq!(ran(&got), names, "{got:?}");
                assert_eq!(number, 0);
                assert!(at(took, 4_000, 1_500), "{took:?}");
            });
        }
    });
}

#[test]
fn a_commit_of_changes_is_waited_for_and_one_that_fails_after_the_time_saves_nothing() {
    let queries = format!("-- name: todos :one\n{SLOW};");
    let slow = ("queries.sql", queries.as_str());
    for released in [true, false] {
        let (_dir, folder) = folder();
        db(&folder, TABLES);
        let held = reader(&folder);
        let mut child = program(&within(&[slow, DUE], common::prepare_ask(&folder), 0));
        if released {
            // The time was over after a quarter of a second, and the commit still waits.
            std::thread::sleep(Duration::from_millis(600));
            assert!(child.try_wait().unwrap().is_none());
            held.execute_batch("rollback").unwrap();
        }
        let got = printed(child);
        if released {
            assert!(got.ok && got.state.is_none(), "{got:?}");
            assert_eq!(ran(&got), [DUE.0]);
            assert_eq!(number(&folder), 1);
        } else {
            assert!(["too_slow", "busy"].contains(&error(&got).0), "{got:?}");
            held.execute_batch("rollback").unwrap();
            assert_eq!(number(&folder), 0);
        }
    }
}

const PREPARES: usize = 200;

/// As [`TIMED`], in a change: it writes 1.8 MB, so that its commit takes a while, and has one
/// step that takes as long as `n` says.
fn timed_change(n: u64) -> String {
    format!(
        "insert into bulk (id, b) values (1, randomblob(900000));
         insert into bulk (id, b) values (2, randomblob(900000));
         update todo set done = instr(printf('%.*c', {n}, 'a'), printf('%.*c', {n} / 2, 'a') || 'b');"
    )
}

/// As the presses below: it says "saved" only of changes that the file holds, and `too_slow`
/// only of a file that nothing was changed in.
#[test]
fn prepares_of_changes_that_end_around_the_commit_say_what_the_file_holds() {
    let saved = AtomicUsize::new(0);
    let cut = AtomicUsize::new(0);
    let by_watchdog = AtomicUsize::new(0);
    std::thread::scope(|scope| {
        for _ in 0..WORKERS {
            let (saved, cut, by_watchdog) = (&saved, &cut, &by_watchdog);
            scope.spawn(move || {
                let mut n = 100_000.0_f64;
                let mut step = 1.3;
                for i in 0..PREPARES / WORKERS {
                    let (_dir, folder) = folder();
                    db(
                        &folder,
                        &format!(
                            "{TABLES}create table bulk (id integer primary key, b blob);
                             insert into todo (title) values ('a');"
                        ),
                    );
                    let change = timed_change(n as u64);
                    let got = printed(program(&within(
                        &[("changes/001-bulk.sql", &change)],
                        common::prepare_ask(&folder),
                        0,
                    )));
                    // This connection may write, so it first undoes a write that was cut off.
                    let there = (
                        number(&folder),
                        rows(&folder, "select count(*) from bulk")[0][0]
                            .as_i64()
                            .unwrap(),
                    );
                    if got.ok {
                        assert_eq!(there, (1, 2), "{i}: {got:?}");
                        assert_eq!(ran(&got), ["changes/001-bulk.sql"]);
                        saved.fetch_add(1, Ordering::Relaxed);
                        by_watchdog.fetch_add(usize::from(got.state.is_none()), Ordering::Relaxed);
                        n *= step;
                    } else {
                        assert_eq!(error(&got), TOO_SLOW, "{i}");
                        assert_eq!(there, (0, 0), "{i}: {got:?}");
                        cut.fetch_add(1, Ordering::Relaxed);
                        step = 1.02;
                        n /= step;
                    }
                    n = n.clamp(1_000.0, 900_000.0);
                }
            });
        }
    });
    let (saved, cut) = (saved.into_inner(), cut.into_inner());
    println!(
        "{saved} changes saved, {} of them answered by the watchdog, and {cut} cut off",
        by_watchdog.into_inner()
    );
    assert_eq!(saved + cut, PREPARES);
    // Without both the test would prove nothing.
    assert!(saved >= 20 && cut >= 20, "{saved} saved, {cut} cut off");
}

const PRESSES: usize = 400;
const WORKERS: usize = 4;

/// Each press writes 1.8 MB, so that its commit takes a while, and before that has one step that
/// takes as long as `n` says and in which SQLite does not look at the clock.
const TIMED: &str = "\
-- name: add (title: text, n: integer) :free \"Added {title}\"
insert into todo (title) values (:title);
insert or replace into bulk (id, b) values (1, randomblob(900000));
insert or replace into bulk (id, b) values (2, randomblob(900000));
select instr(printf('%.*c', :n, 'a'), printf('%.*c', :n / 2, 'a') || 'b');
";

/// The watchdog ends a press a quarter of a second after it started. Each worker makes the next
/// press slower after one that was saved and faster after one that was cut off, so they end around
/// the commit whatever the speed of the machine.
#[test]
fn four_hundred_presses_that_end_around_the_commit_say_what_the_file_holds() {
    let saved = AtomicUsize::new(0);
    let cut = AtomicUsize::new(0);
    let by_watchdog = AtomicUsize::new(0);
    std::thread::scope(|scope| {
        for worker in 0..WORKERS {
            let (saved, cut, by_watchdog) = (&saved, &cut, &by_watchdog);
            scope.spawn(move || {
                let (_dir, folder) = folder();
                db(
                    &folder,
                    &format!("{TABLES}create table bulk (id integer primary key, b blob);"),
                );
                let mut n = 100_000.0_f64;
                // Large steps until the first press that is cut off, then small ones.
                let mut step = 1.3;
                for i in 0..PRESSES / WORKERS {
                    let title = format!("{worker}-{i}");
                    let got = printed(program(&within(
                        &[("actions.sql", TIMED)],
                        press_ask(&folder, "add", json!({"title": title, "n": n as u64})),
                        0,
                    )));
                    // This connection may write, so it first undoes a write that was cut off.
                    let there = rows(
                        &folder,
                        &format!("select count(*) from todo where title = '{title}'"),
                    );
                    if got.ok {
                        assert_eq!(there, [[json!(1)]], "{title}: {got:?}");
                        assert_eq!(got.result.unwrap().message, format!("Added {title}"));
                        saved.fetch_add(1, Ordering::Relaxed);
                        // Only the watchdog answers a saved press without the data here.
                        by_watchdog.fetch_add(usize::from(got.state.is_none()), Ordering::Relaxed);
                        n *= step;
                    } else {
                        assert_eq!(error(&got), TOO_SLOW, "{title}");
                        assert_eq!(there, [[json!(0)]], "{title}: {got:?}");
                        cut.fetch_add(1, Ordering::Relaxed);
                        step = 1.02;
                        n /= step;
                    }
                    n = n.clamp(1_000.0, 900_000.0);
                }
            });
        }
    });
    let (saved, cut) = (saved.into_inner(), cut.into_inner());
    println!(
        "{saved} presses saved, {} of them answered by the watchdog, and {cut} cut off",
        by_watchdog.into_inner()
    );
    assert_eq!(saved + cut, PRESSES);
    // Without both the test would prove nothing.
    assert!(saved >= 40 && cut >= 40, "{saved} saved, {cut} cut off");
}

/// The answer of a press at another screen whose first screen is `first`, and what the program
/// said on its error output.
fn pressed_at_another_screen(folder: &Path, first: &str) -> (CoreAnswer, String) {
    let queries = format!("-- name: first :one\n{first};\n-- name: other :one\nselect 2 as v;\n");
    let mut ask = press_ask(folder, "add", json!({}));
    if let CoreAsk::Press { at, .. } = &mut ask {
        *at = Some(vam_spec::app_place::At {
            screen: "second".into(),
            values: Default::default(),
            menu: None,
            back: false,
        });
    }
    let request = within(
        &[
            ("app.blocks", "menu = Nav([first, second])\n"),
            (
                "screens/first.blocks",
                "route first()\nx = Text(data.first.v)\n",
            ),
            (
                "screens/second.blocks",
                "route second()\nx = Text(data.other.v)\n",
            ),
            ("queries.sql", &queries),
            (
                "actions.sql",
                "-- name: add :free \"Added\"\ninsert into todo (title) values ('milk');",
            ),
        ],
        ask,
        2000,
    );
    let out = program(&request).wait_with_output().unwrap();
    assert!(out.status.success(), "{out:?}");
    let got = serde_json::from_slice(&out.stdout).unwrap();
    (got, String::from_utf8(out.stderr).unwrap())
}

#[test]
fn a_late_or_failed_picture_costs_only_the_picture() {
    // The watchdog ends the first, SQLite's look at the clock the second, and the third fails.
    for first in [
        SLOW,
        "with recursive n(i) as (select 1 union all select i + 1 from n) select count(*) as v from n",
        "select json(title) as v from todo",
    ] {
        let (_dir, folder) = folder();
        db(&folder, TABLES);
        let (got, said) = pressed_at_another_screen(&folder, first);
        assert!(got.ok && got.error.is_none(), "{got:?}");
        assert_eq!(state(&got), json!({"other": {"v": 2}}), "{first}");
        assert_eq!(got.result.unwrap().message, "Added");
        let part = got.core.unwrap();
        assert!(part.old_picture && part.picture.is_none(), "{first}");
        assert!(part.faults.is_empty(), "{first}");
        assert_eq!(said, format!("{}\n", vam_app::place::NO_PICTURE));
        assert_eq!(titles(&folder), ["milk"]);
    }
}
