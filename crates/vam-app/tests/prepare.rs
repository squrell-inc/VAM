//! A prepare (full-apps FA-R12, FA-R13): the tables are made once, all or none of them.

mod common;

use common::{db, error, faults, files, folder, names, prepare, press, rows, state, TABLES};
use serde_json::json;

fn tables(folder: &std::path::Path) -> Vec<String> {
    rows(folder, "select name from sqlite_schema order by name")
        .into_iter()
        .map(|row| row[0].as_str().unwrap().to_string())
        .collect()
}

#[test]
fn a_prepare_makes_the_tables_and_answers_like_a_look() {
    for start in [None, Some(""), Some("pragma user_version = 7")] {
        let (_dir, folder) = folder();
        match start {
            Some("") => std::fs::write(folder.join("app.db"), "").unwrap(),
            Some(sql) => db(&folder, sql),
            None => {}
        }
        let sample = [("sample.sql", "insert into todo (title) values ('sample');")];
        assert_eq!(state(&prepare(&folder, &sample)), json!({"todos": []}));
        assert_eq!(tables(&folder), ["todo"]);
        assert_eq!(rows(&folder, "pragma user_version"), [[json!(0)]]);
        assert_eq!(names(&folder), ["app.db"]);
    }
}

#[test]
fn tables_sql_does_not_run_again_on_a_file_that_has_tables() {
    let (_dir, folder) = folder();
    assert!(prepare(&folder, &[]).ok);
    db(
        &folder,
        "insert into todo (title) values ('milk'); pragma user_version = 7;",
    );
    let before = files(&folder);
    let more = format!("{TABLES}create table later (v);");
    for own in [vec![], vec![("tables.sql", more.as_str())]] {
        assert_eq!(
            state(&prepare(&folder, &own)),
            json!({"todos": [{"id": 1, "title": "milk"}]})
        );
    }
    assert_eq!(files(&folder), before);
}

#[test]
fn when_one_statement_of_tables_sql_fails_nothing_of_it_stays() {
    let bad =
        format!("{TABLES}create table again (v);\ncreate table again (w);\ncreate table z (v);");
    for start in [None, Some("pragma user_version = 7")] {
        let (_dir, folder) = folder();
        if let Some(sql) = start {
            db(&folder, sql);
        }
        let got = prepare(&folder, &[("tables.sql", &bad)]);
        let (code, message) = error(&got);
        assert_eq!(code, "refused");
        assert_eq!(message, "table again already exists. Nothing was changed.");
        assert!(tables(&folder).is_empty());
        let version = if start.is_some() { 7 } else { 0 };
        assert_eq!(rows(&folder, "pragma user_version"), [[json!(version)]]);
        assert_eq!(names(&folder), ["app.db"]);
    }
}

#[test]
fn a_view_that_is_in_the_way_stays_as_it_is() {
    let (_dir, folder) = folder();
    db(&folder, "create view todo as select 1 as id");
    let before = files(&folder);
    assert_eq!(error(&prepare(&folder, &[])).0, "refused");
    assert_eq!(files(&folder), before);
}

#[test]
fn a_prepare_that_can_not_leave_wal_mode_is_busy_and_makes_nothing() {
    let (_dir, folder) = folder();
    db(&folder, "pragma journal_mode = wal");
    let other = rusqlite::Connection::open(folder.join("app.db")).unwrap();
    other.execute_batch("select * from sqlite_schema").unwrap();
    let got = prepare(&folder, &[]);
    assert_eq!(error(&got), ("busy", "database is locked"));
    assert!(tables(&folder).is_empty());
}

#[test]
fn tables_sql_that_ends_with_no_table_keeps_nothing() {
    let files = [
        ("queries.sql", "-- name: q :many\nselect a from t"),
        ("actions.sql", "-- name: a :free\nselect 1"),
        (
            "tables.sql",
            "create view t as select 1 as a;\ncreate table if not exists t (x);",
        ),
    ];
    let words = "tables.sql: make at least one table. Write a `create table`.";
    let (_dir, folder) = folder();
    for got in [
        prepare(&folder, &files),
        press(&folder, &files, "a", serde_json::json!({})),
    ] {
        assert_eq!(faults(&got), [words]);
        assert_eq!(
            rows(&folder, "select name from sqlite_schema"),
            Vec::<Vec<serde_json::Value>>::new()
        );
        assert_eq!(rows(&folder, "pragma user_version"), [[0]]);
    }
}
