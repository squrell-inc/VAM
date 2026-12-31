//! The limits of a request (full-apps FA-R16), each at its edge and one over, and what holds when
//! they are met after a press is saved (FA-R15). SQLite's memory limit holds for a whole process,
//! so it is tried in tests/program.rs; the watchdog is tried in tests/watchdog.rs.

mod common;

use std::io::{Seek, SeekFrom, Write};
use std::path::Path;
use std::time::{Duration, Instant};

use common::{
    answer, db, error, faults, folder, look, look_ask, prepare_ask, press, press_ask, request,
    rows, state, TABLES,
};
use serde_json::{json, Value};
use vam_spec::app_core::{
    CoreAnswer, CoreAsk, MAX_ANSWER_BYTES, MAX_DATABASE_BYTES, MAX_QUESTION_ROWS, MAX_VALUE_BYTES,
};

/// Rows with the numbers from 1 to `n`; without end when there is none.
fn counting(n: Option<usize>) -> String {
    let end = n.map_or(String::new(), |n| format!(" where i < {n}"));
    format!("with recursive n(i) as (select 1 union all select i + 1 from n{end}) select i from n")
}

fn questions(all: &[(&str, &str, &str)]) -> String {
    all.iter()
        .map(|(name, many, sql)| format!("-- name: {name} :{many}\n{sql};\n"))
        .collect()
}

fn ask(queries: &str, ask: CoreAsk) -> CoreAnswer {
    answer(&request(&[("queries.sql", queries)], ask))
}

fn made() -> (tempfile::TempDir, std::path::PathBuf) {
    let (dir, folder) = folder();
    db(&folder, TABLES);
    (dir, folder)
}

fn titles(folder: &Path) -> usize {
    rows(folder, "select title from todo").len()
}

fn more(answer: &CoreAnswer) -> Vec<String> {
    answer.core.clone().unwrap_or_default().more
}

fn size(answer: &CoreAnswer) -> usize {
    serde_json::to_string(answer).unwrap().len()
}

#[test]
fn a_question_gives_200_rows_and_says_when_there_are_more() {
    assert_eq!(MAX_QUESTION_ROWS, 200);
    let (_dir, folder) = made();
    let queries = questions(&[
        ("at", "many", &counting(Some(200))),
        ("over", "many", &counting(Some(201))),
        ("one", "one", &counting(Some(201))),
        // It is not read past the row that says there are more.
        ("endless", "many", &counting(None)),
    ]);
    let got = ask(&queries, look_ask(&folder));
    let state = state(&got);
    for name in ["at", "over", "endless"] {
        let list = state[name].as_array().unwrap();
        assert_eq!(list.len(), 200, "{name}");
        assert_eq!(list[199], json!({"i": 200}));
    }
    assert_eq!(state["one"], json!({"i": 1}));
    assert_eq!(more(&got), ["over", "endless"]);
    // The same after a press.
    let got = ask(&queries, press_ask(&folder, "add", json!({"title": "a"})));
    assert!(got.ok, "{got:?}");
    assert_eq!(more(&got), ["over", "endless"]);
}

#[test]
fn a_check_reads_no_more_rows_than_a_look_would() {
    // Row `at` can't be computed.
    let fails_at = |at: usize| {
        let sql = format!(
            "with recursive n(i) as (select 1 union all select i + 1 from n) \
             select case when i = {at} then abs(-9223372036854775807 - 1) else i end as a from n"
        );
        questions(&[("q", "many", &sql)])
    };
    let check = |queries: &str| {
        answer(&request(
            &[("queries.sql", queries)],
            CoreAsk::Check { old: None },
        ))
    };
    assert!(faults(&check(&fails_at(201)))[0].contains("integer overflow"));
    let started = Instant::now();
    assert!(check(&fails_at(202)).ok);
    assert!(check(&questions(&[("q", "many", &counting(None))])).ok);
    assert!(started.elapsed() < Duration::from_secs(5));
}

/// A question of one row with a text of `n` times the character `code`.
fn text(n: usize, code: u32) -> String {
    format!("select printf('%.*c', {n}, char({code})) as v")
}

/// The length of the text that makes the answer exactly as large as it may be, or a little less,
/// and how much is left.
fn fitting(answer_of: impl Fn(usize) -> CoreAnswer, code: u32) -> (usize, usize) {
    let one = serde_json::to_string(&char::from_u32(code).unwrap().to_string())
        .unwrap()
        .len()
        - 2;
    let empty = size(&answer_of(1)) - one;
    let room = MAX_ANSWER_BYTES - empty;
    (room / one, room % one)
}

#[test]
fn an_answer_holds_256_kb_of_the_json_that_is_printed() {
    assert_eq!(MAX_ANSWER_BYTES, 256 * 1024);
    let (_dir, folder) = made();
    // A plain letter, a quote that is written in 2 bytes, and a control character in 6.
    for code in ['a', '"', '\u{1}'].map(u32::from) {
        let of = |n| {
            let queries = questions(&[("big", "one", &text(n, code))]);
            ask(&queries, look_ask(&folder))
        };
        let (n, left) = fitting(of, code);
        let got = of(n);
        assert!(got.ok, "{got:?}");
        assert_eq!(size(&got) + left, MAX_ANSWER_BYTES);
        let got = of(n + 1);
        assert_eq!(
            error(&got),
            (
                "too_much_data",
                "queries.sql, line 2, question big: the answer is more than 256 KB, and this \
                 question gives the most of it. For this question choose fewer columns."
            )
        );
        assert_eq!(got.core, None);
    }
}

#[test]
fn all_questions_count_together_and_the_largest_is_named() {
    let (_dir, folder) = made();
    // Neither is too much alone; `second` is the larger one.
    let small = text(100_000, 'a'.into());
    let large = text(170_000, 'a'.into());
    let queries = questions(&[
        ("first", "one", &small),
        ("second", "one", &large),
        ("third", "one", &small),
    ]);
    for asked in [look_ask(&folder), prepare_ask(&folder)] {
        let got = ask(&queries, asked);
        let (code, message) = error(&got);
        assert_eq!(code, "too_much_data");
        assert!(message.contains("question second"), "{message}");
    }
    // 200 rows of 100 KB are not kept, and the largest of the questions after it is still found.
    let rows = counting(Some(200)).replace(
        "select i from n",
        "select printf('%.*c', 100000, 'a') as v from n",
    );
    let queries = questions(&[("huge", "many", &rows), ("small", "one", "select 1 as a")]);
    let got = ask(&queries, look_ask(&folder));
    let (code, message) = error(&got);
    assert_eq!(code, "too_much_data", "{message}");
    assert!(message.contains("question huge"), "{message}");
}

#[test]
fn a_press_whose_data_is_too_much_stays_saved() {
    let (_dir, folder) = made();
    let actions = "-- name: add (title: text) :free \"Added {title}\"\n\
                   insert into todo (title) values (:title);\n";
    let of = |n: usize| {
        let queries = questions(&[("big", "one", &text(n, 'a'.into()))]);
        answer(&request(
            &[("queries.sql", &queries), ("actions.sql", actions)],
            press_ask(&folder, "add", json!({"title": "milk"})),
        ))
    };
    let (n, left) = fitting(of, 'a'.into());
    let got = of(n);
    assert_eq!(size(&got) + left, MAX_ANSWER_BYTES);
    assert!(got.state.is_some(), "{got:?}");

    let before = titles(&folder);
    let got = of(n + 1);
    assert!(
        got.ok && got.state.is_none() && got.error.is_none(),
        "{got:?}"
    );
    assert_eq!(got.result.as_ref().unwrap().message, "Added milk");
    let fault = &got.core.as_ref().unwrap().faults[0];
    assert!(fault
        .to_string()
        .contains("question big: the answer is more than 256 KB"));
    assert_eq!(titles(&folder), before + 1);
}

#[test]
fn the_columns_of_a_check_count_too() {
    let tables = format!(
        "create table todo (title text, \"{}\" text);",
        "a".repeat(2000)
    );
    let queries: String = (0..200)
        .map(|i| format!("-- name: q{i} :one\nselect * from todo;\n"))
        .collect();
    let request = request(
        &[("tables.sql", &tables), ("queries.sql", &queries)],
        CoreAsk::Check { old: None },
    );
    let got = answer(&request);
    let (code, message) = error(&got);
    assert_eq!(code, "too_much_data");
    assert!(message.contains("choose fewer columns"), "{message}");
}

#[test]
fn a_value_holds_1_mb() {
    assert_eq!(MAX_VALUE_BYTES, 1_000_000);
    let (_dir, folder) = made();
    let of = |n: usize| {
        let sql = format!("select length(zeroblob({n})) as n");
        ask(&questions(&[("q", "one", &sql)]), look_ask(&folder))
    };
    assert_eq!(state(&of(1_000_000)), json!({"q": {"n": 1_000_000}}));
    let fault = &faults(&of(1_000_001))[0];
    assert!(fault.contains("string or blob too big"), "{fault}");
    // A value of a press too.
    let got = press(&folder, &[], "add", json!({"title": "a".repeat(1_000_001)}));
    assert_eq!(
        error(&got),
        ("refused", "string or blob too big. Nothing was changed.")
    );
    assert!(press(&folder, &[], "add", json!({"title": "a".repeat(100_000)})).ok);
}

#[test]
fn each_kind_of_request_has_its_time_or_less_if_it_says_so() {
    let data_folder = "/d".to_string();
    let press = CoreAsk::Press {
        person: None,
        data_folder: data_folder.clone(),
        action: "a".into(),
        values: serde_json::Map::new(),
        by: None,
        at: None,
    };
    let look = CoreAsk::Look {
        data_folder: data_folder.clone(),
        at: None,
    };
    let prepare = CoreAsk::Prepare {
        data_folder,
        at: None,
    };
    for (asked, most) in [
        (CoreAsk::Check { old: None }, 10_000),
        (press, 10_000),
        (look, 5_000),
        (prepare, 10_000),
    ] {
        for (says, has) in [(most - 1, most - 1), (most, most), (most + 1, most), (0, 0)] {
            let mut request = request(&[], asked.clone());
            request.limit_ms = says;
            assert_eq!(vam_app::time_limit(&request), Duration::from_millis(has));
        }
    }
}

/// The answer for a request that may take 100 ms.
fn hurried(own: &[(&str, &str)], asked: CoreAsk) -> CoreAnswer {
    let mut request = request(own, asked);
    request.limit_ms = 100;
    let started = Instant::now();
    let got = answer(&request);
    assert!(started.elapsed() < Duration::from_secs(3), "{got:?}");
    got
}

fn endless() -> String {
    format!("select count(*) as n from ({})", counting(None))
}

#[test]
fn a_question_without_end_is_stopped() {
    let (_dir, folder) = made();
    let queries = questions(&[("q", "one", &endless())]);
    let own = [("queries.sql", queries.as_str())];
    for asked in [
        look_ask(&folder),
        prepare_ask(&folder),
        CoreAsk::Check { old: None },
    ] {
        let got = hurried(&own, asked);
        assert_eq!(error(&got), ("too_slow", "it took longer than it may"));
        assert_eq!(got.core, None);
    }
}

#[test]
fn a_question_that_runs_out_of_time_after_a_press_does_not_undo_it() {
    let (_dir, folder) = made();
    let queries = questions(&[
        ("fine", "one", "select 1 as a"),
        ("slow", "one", &endless()),
    ]);
    let got = hurried(
        &[("queries.sql", &queries)],
        press_ask(&folder, "add", json!({"title": "milk"})),
    );
    assert!(
        got.ok && got.state.is_none() && got.error.is_none(),
        "{got:?}"
    );
    assert_eq!(
        got.core.unwrap().faults[0].to_string(),
        "queries.sql, line 4, question slow: the time was over before this question was done. \
         Make the questions do less work."
    );
    assert_eq!(titles(&folder), 1);
}

#[test]
fn another_writer_is_waited_for_a_second() {
    let (_dir, folder) = made();
    let writer = rusqlite::Connection::open(folder.join("app.db")).unwrap();
    writer.execute_batch("begin immediate").unwrap();
    let release = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(300));
        writer.execute_batch("rollback").unwrap();
    });
    assert!(press(&folder, &[], "add", json!({"title": "milk"})).ok);
    release.join().unwrap();
}

#[test]
fn the_wait_to_leave_wal_mode_ends_with_the_time() {
    let (_dir, folder) = folder();
    db(&folder, "pragma journal_mode = wal");
    let other = rusqlite::Connection::open(folder.join("app.db")).unwrap();
    other.execute_batch("select * from sqlite_schema").unwrap();
    let started = Instant::now();
    let got = hurried(&[], prepare_ask(&folder));
    assert_eq!(error(&got).0, "too_slow", "{got:?}");
    assert!(started.elapsed() < Duration::from_millis(900));
}

const BLOBS: &str = "create table blob (id integer primary key, b blob);";
/// The pages that `app.db` may have; SQLite's pages have 4096 bytes.
const MOST_PAGES: u64 = MAX_DATABASE_BYTES / 4096;

/// An `app.db` of `pages` pages that takes no room on the disk: SQLite goes by the number of
/// pages in the header, and puts new ones after them.
fn grown(folder: &Path, pages: u64) {
    db(folder, BLOBS);
    db(folder, "insert into blob (b) values ('old'), ('older')");
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .open(folder.join("app.db"))
        .unwrap();
    file.set_len(pages * 4096).unwrap();
    // The number of pages, at byte 28 of the header.
    file.seek(SeekFrom::Start(28)).unwrap();
    file.write_all(&u32::try_from(pages).unwrap().to_be_bytes())
        .unwrap();
}

/// A press of the app that keeps blobs: `add` takes one new page of the file.
fn blob(folder: &Path, action: &str) -> CoreAnswer {
    let own = [
        ("tables.sql", BLOBS),
        (
            "queries.sql",
            "-- name: n :one\nselect count(*) as n from blob",
        ),
        (
            "actions.sql",
            "-- name: add :free\ninsert into blob (b) values (zeroblob(8000));\n\
             -- name: drop :free\ndelete from blob where id = 1;",
        ),
    ];
    press(folder, &own, action, json!({}))
}

fn bytes(folder: &Path) -> u64 {
    std::fs::metadata(folder.join("app.db")).unwrap().len()
}

fn count(answer: &CoreAnswer) -> Value {
    state(answer)["n"]["n"].clone()
}

#[test]
fn app_db_grows_to_255_mib_and_not_a_page_further() {
    assert_eq!(MAX_DATABASE_BYTES, 255 * 1024 * 1024);
    let (_dir, folder) = folder();
    grown(&folder, MOST_PAGES - 1);
    assert_eq!(count(&blob(&folder, "add")), json!(3));
    assert_eq!(bytes(&folder), MAX_DATABASE_BYTES);
    let got = blob(&folder, "add");
    assert_eq!(
        error(&got),
        ("refused", "database or disk is full. Nothing was changed.")
    );
    assert_eq!(bytes(&folder), MAX_DATABASE_BYTES);
    assert_eq!(count(&blob(&folder, "drop")), json!(2));
}

#[test]
fn an_app_db_that_is_over_its_limit_can_be_read_and_emptied_but_does_not_grow() {
    let (_dir, folder) = folder();
    grown(&folder, MOST_PAGES + 8);
    let size = bytes(&folder);
    let queries = [
        ("tables.sql", BLOBS),
        (
            "queries.sql",
            "-- name: n :one\nselect count(*) as n from blob",
        ),
    ];
    assert_eq!(count(&look(&folder, &queries)), json!(2));
    let got = blob(&folder, "add");
    assert_eq!(
        error(&got),
        ("refused", "database or disk is full. Nothing was changed.")
    );
    assert_eq!(count(&blob(&folder, "drop")), json!(1));
    assert_eq!(bytes(&folder), size);
}

/// What the list may read is worked out once for a batch, not before each statement. What is left
/// grows with the square of the tables too, but it is SQLite's own: this many took some 7 s
/// with the schema read before each, and take 1 s without.
#[test]
fn many_tables_are_checked_in_a_short_time() {
    let tables: String = (0..3_000)
        .map(|i| format!("create table t{i:05}(x);\n"))
        .collect();
    let started = Instant::now();
    let got = answer(&request(
        &[
            ("queries.sql", "-- name: q :one\nselect x from t00000"),
            ("actions.sql", "-- name: a :free\ndelete from t00000"),
            ("tables.sql", &tables),
        ],
        CoreAsk::Check { old: None },
    ));
    assert!(got.ok, "{got:?}");
    let took = started.elapsed();
    assert!(took < Duration::from_secs(4), "{took:?}");
}
