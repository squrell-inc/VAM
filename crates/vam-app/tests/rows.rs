//! The rows of a question (full-apps FA-R9).

mod common;

use common::{answer, faults, request};
use serde_json::{json, Value};
use tempfile::TempDir;
use vam_spec::app_core::{CoreAnswer, CoreAsk};

/// A look at an `app.db` with these rows.
fn look(rows: &str, queries: &str) -> (TempDir, CoreAnswer) {
    let dir = tempfile::tempdir().unwrap();
    let folder = dir.path().canonicalize().unwrap();
    rusqlite::Connection::open(folder.join("app.db"))
        .unwrap()
        .execute_batch(rows)
        .unwrap();
    let ask = CoreAsk::Look {
        data_folder: folder.to_string_lossy().into_owned(),
        at: None,
    };
    let got = answer(&request(&[("queries.sql", queries)], ask));
    (dir, got)
}

fn state(got: CoreAnswer) -> Value {
    assert!(got.ok, "{got:?}");
    Value::Object(got.state.unwrap())
}

#[test]
fn each_kind_of_value_reads_as_json() {
    let (_dir, got) = look(
        "create table t (v)",
        "-- name: v :one\nselect 'é \"x\"' as text, -5 as whole, 2.5 as half, null as none, \
         9e999 as huge, -9e999 as tiny, x'00ff' as blob, x'' as empty, 1 = 1 as yes;",
    );
    assert_eq!(
        state(got),
        json!({"v": {
            "text": "é \"x\"", "whole": -5, "half": 2.5, "none": null, "huge": null,
            "tiny": null, "blob": "<2 bytes>", "empty": "<0 bytes>", "yes": 1,
        }})
    );
}

#[test]
fn one_does_not_step_past_its_first_row() {
    let (_dir, got) = look(
        "create table s (t); insert into s values ('1'), ('oops');",
        "-- name: first :one\nselect json(t) as j from s;\n",
    );
    assert_eq!(state(got), json!({"first": {"j": "1"}}));
}

#[test]
fn a_whole_number_beyond_2_to_the_53_comes_out_exact() {
    let (_dir, got) = look(
        "create table t (v integer); insert into t values (9007199254740993);",
        "-- name: v :one\nselect v, -9223372036854775808 as low, 9223372036854775807 as high \
         from t;",
    );
    let text = serde_json::to_string(&got).unwrap();
    for exact in [
        "9007199254740993",
        "-9223372036854775808",
        "9223372036854775807",
    ] {
        assert!(text.contains(exact), "{text}");
    }
}

#[test]
fn many_is_a_list_and_one_is_the_first_row_or_null() {
    let (_dir, got) = look(
        "create table t (v); insert into t values (1), (2);",
        "-- name: all :many\nselect v from t order by v;\n\
         -- name: first :one\nselect v from t order by v;\n\
         -- name: empty :many\nselect v from t where v > 5;\n\
         -- name: nothing :one\nselect v from t where v > 5;\n",
    );
    assert_eq!(
        state(got),
        json!({"all": [{"v": 1}, {"v": 2}], "first": {"v": 1}, "empty": [], "nothing": null})
    );
}

#[test]
fn a_bad_column_name_is_a_fault_in_a_look_too_with_no_part_of_the_data() {
    for (select, wrong) in [
        ("select count(*) from t", "`count(*)`"),
        (
            "select a.v as id, a.v as id from t a",
            "two columns are named `id`",
        ),
        // A page reads only ASCII names.
        ("select v as titre_é from t", "`titre_é` is not a name"),
        ("select v as \"名\" from t", "`名` is not a name"),
    ] {
        let queries =
            format!("-- name: good :many\nselect v from t;\n-- name: bad :one\n{select};");
        let (_dir, got) = look("create table t (v)", &queries);
        let got = faults(&got);
        assert_eq!(got.len(), 1);
        assert!(
            got[0].starts_with("queries.sql, line 4, question bad: "),
            "{got:?}"
        );
        assert!(got[0].contains(wrong), "{got:?}");
        assert!(got[0].contains("`as total`"), "{got:?}");
    }
}

#[test]
fn two_names_that_differ_only_in_case_are_two_names() {
    let (_dir, got) = look(
        "create table t (v)",
        "-- name: v :one\nselect 1 as a, 2 as A, 3 as _9;",
    );
    assert_eq!(state(got), json!({"v": {"a": 1, "A": 2, "_9": 3}}));
}

#[test]
fn a_look_holds_to_the_list_for_questions_and_names_a_near_column() {
    let (_dir, got) = look(
        "create table todo (title)",
        "-- name: q :many\nselect * from pragma_table_info('todo')",
    );
    let got = faults(&got);
    assert!(
        got[0].contains("`pragma_table_info` can't be read"),
        "{got:?}"
    );
    let (_dir, got) = look(
        "create table todo (title)",
        "-- name: q :many\nselect titel from todo",
    );
    assert_eq!(
        faults(&got),
        ["queries.sql, line 2, question q: no such column: titel. Did you mean title?"]
    );
}
