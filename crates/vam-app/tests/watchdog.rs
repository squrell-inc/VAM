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
