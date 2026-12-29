//! A check (full-apps FA-R7): what SQLite says about an app before it has data.

mod common;

use std::io::Write;
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::time::Duration;

use common::{answer, faults, request};
use serde_json::{json, Value};
use vam_app::check;
use vam_ask::Clock;
use vam_spec::app_core::{CoreAnswer, CoreAsk};
use vam_spec::app_files::App;

fn check(files: &[(&str, &str)]) -> CoreAnswer {
    answer(&request(files, CoreAsk::Check { old: None }))
}

/// The one fault of a check.
fn fault(files: &[(&str, &str)]) -> String {
    let got = faults(&check(files));
    assert_eq!(got.len(), 1, "{got:?}");
    got[0].clone()
}

fn columns(got: &CoreAnswer) -> Value {
    assert!(got.ok, "{got:?}");
    assert_eq!(got.state, None);
    serde_json::to_value(&got.core.as_ref().unwrap().columns).unwrap()
}

#[test]
fn a_check_with_no_rows_gives_each_column_with_its_declared_type() {
    let got = check(&[(
        "queries.sql",
        "-- name: todos :many\nselect id, title, done from todo;\n\
         -- name: left :one\nselect count(*) as n from todo where done = 0;\n",
    )]);
    assert_eq!(
        columns(&got),
        json!({
            "todos": [
                {"name": "id", "type": "INTEGER"},
                {"name": "title", "type": "TEXT"},
                {"name": "done", "type": "INTEGER"},
            ],
            "left": [{"name": "n", "type": ""}],
        })
    );
}

#[test]
fn a_check_finds_a_bad_column_name_without_any_row() {
    for (select, wrong) in [
        (
            "select count(*) from todo",
            "`count(*)` is not a name for a column",
        ),
        (
            "select id, title as id from todo",
            "two columns are named `id`",
        ),
        (
            "select title as \"the title\" from todo",
            "`the title` is not a name",
        ),
        ("select 1 as \"\"", "`` is not a name"),
        ("select 1 as é", "`é` is not a name"),
    ] {
        let queries = format!("-- name: q :many\n{select}");
        let got = fault(&[("queries.sql", &queries)]);
        assert!(
            got.starts_with("queries.sql, line 2, question q: "),
            "{got}"
        );
        assert!(got.contains(wrong), "{got}");
        assert!(got.contains("Add `as total`"), "{got}");
    }
}

#[test]
fn every_part_of_an_app_is_checked_and_all_faults_are_listed() {
    let got = faults(&check(&[
        (
            "queries.sql",
            "-- name: a :many\nselect nope from todo;\n-- name: b :one\nselect count(*) from todo;",
        ),
        (
            "actions.sql",
            "-- name: x :free\ndelete from todos;\n\
             -- name: y :free\nupdate todo set done = 1;\nupdate todo set nope = 1;",
        ),
    ]));
    let starts: Vec<&str> = got.iter().map(|f| f.split(':').next().unwrap()).collect();
    assert_eq!(
        starts,
        [
            "actions.sql, line 2, action x",
            "actions.sql, line 5, action y",
            "queries.sql, line 2, question a",
            "queries.sql, line 4, question b",
        ]
    );
}

#[test]
fn a_fault_of_the_tables_is_said_alone_without_what_follows_from_it() {
    let got = fault(&[(
        "tables.sql",
        "create table todo (id integer primary key, title text, done integer);\n\
         create index by_day on todo (day);",
    )]);
    assert!(
        got.starts_with("tables.sql, line 2: no such column: day."),
        "{got}"
    );
}

#[test]
fn a_check_runs_the_questions_again_with_the_sample_rows() {
    // Without a row `json` is never called.
    let queries = "-- name: q :many\nselect json(title) as j from todo;\n";
    assert!(check(&[("queries.sql", queries)]).ok);
    let sample = "insert into todo (title) values ('[1]');";
    assert!(check(&[("queries.sql", queries), ("sample.sql", sample)]).ok);
    let got = fault(&[
        ("queries.sql", queries),
        (
            "sample.sql",
            "insert into todo (title) values ('not json');",
        ),
    ]);
    assert!(
        got.starts_with("queries.sql, line 2, question q: malformed JSON."),
        "{got}"
    );
}

#[test]
fn a_sample_row_that_breaks_a_rule_is_named_with_its_line() {
    let got = fault(&[(
        "sample.sql",
        "insert into todo (title) values ('a');\n\
         insert into todo (title, done) values ('b', 7);",
    )]);
    assert_eq!(
        got,
        "sample.sql, line 2: CHECK constraint failed: done in (0, 1). Change the row, so that it \
         keeps the rules of tables.sql."
    );
}

#[test]
fn a_sample_statement_that_does_not_only_insert_is_refused() {
    let got = fault(&[("sample.sql", "with a as (select 1)\ndelete from todo;")]);
    assert_eq!(
        got,
        "sample.sql, line 2: sample.sql can't delete from `todo`. Remove it."
    );
}

#[test]
fn a_sample_row_that_sets_off_an_updating_trigger_passes() {
    let tables = format!(
        "{}create trigger t after insert on todo begin update todo set done = 1; end;",
        common::TABLES
    );
    let sample = "insert into todo (title) values ('a');";
    let got = check(&[("tables.sql", &tables), ("sample.sql", sample)]);
    assert!(got.ok, "{got:?}");
}

#[test]
fn an_action_whose_trigger_is_wrong_points_at_the_trigger() {
    let tables = format!(
        "{}create trigger t after insert on todo begin\n  \
         update todo set doone = 1;\nend;",
        common::TABLES
    );
    assert_eq!(
        fault(&[("tables.sql", &tables)]),
        "tables.sql, line 7, action add: no such column: doone. Did you mean done?"
    );
}

#[test]
fn an_action_whose_trigger_does_what_is_refused_points_at_the_trigger() {
    for (body, wrong) in [
        (
            "delete from sqlite_sequence;",
            "an action can't delete from `sqlite_sequence`",
        ),
        (
            "select load_extension('x');",
            "`load_extension` is not allowed",
        ),
    ] {
        // `autoincrement` makes `sqlite_sequence`.
        let tables = format!(
            "{}create table n (i integer primary key autoincrement);\n\
             create trigger t after insert on todo begin\n  {body}\nend;",
            common::TABLES
        );
        let got = fault(&[("tables.sql", &tables)]);
        assert!(got.starts_with("tables.sql, line 8, action add: "), "{got}");
        assert!(got.contains(wrong), "{got}");
    }
}

/// SQLite asks the list about the pragma itself only when the statement runs, and a check only
/// prepares an action.
#[test]
fn a_pragma_function_is_refused_in_an_action_that_is_only_prepared() {
    let got = fault(&[(
        "actions.sql",
        "-- name: a :free\ninsert into todo (title)\nselect name from pragma_table_list;",
    )]);
    assert_eq!(
        got,
        "actions.sql, line 3, action a: `pragma_table_list` can't be read. Remove it."
    );
}

#[test]
fn a_trigger_without_end_is_found_by_sqlite() {
    let tables = format!(
        "{}create trigger t after insert on todo begin\n  update todo set done = 1;\n\
         create table more (x);",
        common::TABLES
    );
    let got = fault(&[("tables.sql", &tables)]);
    assert!(
        got.starts_with("tables.sql, line 8: near \"create\": syntax error."),
        "{got}"
    );
    assert!(got.contains("`end`"), "{got}");
}

#[test]
fn a_check_that_runs_out_of_time_is_too_slow() {
    let endless =
        "-- name: q :one\nwith recursive c(n) as (select 1 union all select n + 1 from c) \
                   select sum(n) as s from c;";
    let mut request = request(&[("queries.sql", endless)], CoreAsk::Check { old: None });
    request.limit_ms = 100;
    let got = answer(&request);
    assert_eq!(got.error.unwrap().code, "too_slow");
    assert_eq!(got.core, None);
}

#[test]
fn a_check_touches_no_file() {
    let dir = tempfile::tempdir().unwrap();
    let mut child = Command::new(env!("CARGO_BIN_EXE_vam-app"))
        .env_clear()
        .current_dir(dir.path())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let asked = request(
        &[("sample.sql", "insert into todo (title) values ('a');")],
        CoreAsk::Check { old: None },
    );
    let mut input = child.stdin.take().unwrap();
    input
        .write_all(&serde_json::to_vec(&asked).unwrap())
        .unwrap();
    drop(input);
    let out = child.wait_with_output().unwrap();
    assert!(out.status.success() && out.stderr.is_empty(), "{out:?}");
    let got: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(got["ok"], true, "{got}");
    assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 0);
}

/// A view with the table's name makes `create table if not exists` do nothing, and the reader
/// can't see that: it is SQLite that knows whether there is a table (FA-R2).
const NO_TABLE: [(&str, &str); 3] = [
    ("queries.sql", "-- name: q :many\nselect a from t"),
    ("actions.sql", "-- name: a :free\nselect 1"),
    (
        "tables.sql",
        "create view t as select 1 as a;\ncreate table if not exists t (x);",
    ),
];

#[test]
fn a_check_refuses_tables_sql_that_ends_with_no_table() {
    assert_eq!(
        fault(&NO_TABLE),
        "tables.sql: make at least one table. Write a `create table`."
    );
}

/// Puts other SQL in the place of one statement of an app that was read.
type Put = fn(&mut App, String);

/// The second lock of the parameters: should the reader miss one, a check does not. SQLite would
/// bind it as null, or a press would be refused.
#[test]
fn a_parameter_that_the_reader_did_not_find_is_a_fault_of_a_check() {
    let sample = [("sample.sql", "insert into todo (title) values ('a');")];
    let read =
        vam_spec::app_files::read(&request(&sample, CoreAsk::Check { old: None }).files).unwrap();
    let cases: [(&str, Put, &str); 3] = [
        (
            "queries.sql, line 2, question todos: ",
            |app, sql| app.questions[0].sql.text = sql,
            "select :title as title",
        ),
        (
            "actions.sql, line 2, action add: ",
            |app, sql| app.actions[0].statements[0].text = sql,
            "insert into todo (title) values (:titel)",
        ),
        (
            "sample.sql, line 1: ",
            |app, sql| app.sample[0].text = sql,
            "insert into todo (title) values (:title)",
        ),
    ];
    for (place, change, sql) in cases {
        for sql in [
            sql.to_string(),
            sql.replace(":titel", "?").replace(":title", "?"),
        ] {
            let mut app = read.clone();
            change(&mut app, sql.clone());
            let clock = Arc::new(Clock::new(Duration::from_secs(10)));
            let Ok(Err(failed)) = check::check(&app, &clock) else {
                panic!("{sql:?} passed");
            };
            let got: Vec<String> = failed.iter().map(ToString::to_string).collect();
            assert!(!got.is_empty(), "{sql:?}");
            for fault in &got {
                assert!(fault.starts_with(place), "{fault}");
                assert!(fault.contains("is read as a value"), "{fault}");
            }
        }
    }
}

/// The list is worked out once for a batch, and again where a `create` changes it: a table of the
/// app with the name of one of SQLite's virtual tables is its own from the statement after.
#[test]
fn a_table_that_takes_the_name_of_a_virtual_table_is_its_own_at_once() {
    let got = check(&[
        (
            "tables.sql",
            "create table todo (title text);
             create table dbstat (x);
             create index i on dbstat (x);
             create view v as select x from dbstat;
             create table rtree (y);
             create view w as select y from rtree;",
        ),
        (
            "queries.sql",
            "-- name: q :many\nselect x from v union select y from w",
        ),
        ("sample.sql", "insert into dbstat values (1);"),
    ]);
    assert!(got.ok, "{got:?}");
}
