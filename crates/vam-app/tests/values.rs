//! The values of a press (full-apps FA-R8, and the way back of FA-R9).

mod common;

use common::{db, error, folder, press, state};
use serde_json::{json, Value};
use tempfile::TempDir;
use vam_spec::app_core::CoreAnswer;

const TABLES: &str = "create table v (t, i, n, d, b);";
const QUERIES: &str = "\
-- name: rows :many
select t, i, n, d, b,
  typeof(t) || ' ' || typeof(i) || ' ' || typeof(n) || ' ' || typeof(d) || ' ' || typeof(b) as kinds
from v;
";
const ACTIONS: &str = "\
-- name: put (t: text = \"a, (b)\", i: integer = 7, n: number = 2, d: date = \"2026-01-31\", b: boolean = true) :free \"t={t} i={i} n={n} d={d} b={b}\"
insert into v values (:t, :i, :n, :d, :b);
-- name: none (t: text = null, i: integer = null, n: number = null, d: date = null, b: boolean = null) :free \"[{t}{i}{n}{d}{b}]\"
insert into v values (:t, :i, :n, :d, :b);
-- name: need (t: text, i: integer, n: number, d: date, b: boolean) :free
insert into v values (:t, :i, :n, :d, :b);
-- name: half (n: number) :free
insert into v (n) values (:n / 2);
";

/// A press on a folder of its own.
fn put(action: &str, values: Value) -> (TempDir, CoreAnswer) {
    let (dir, folder) = folder();
    db(&folder, TABLES);
    let files = [
        ("tables.sql", TABLES),
        ("queries.sql", QUERIES),
        ("actions.sql", ACTIONS),
    ];
    let got = press(&folder, &files, action, values);
    (dir, got)
}

/// The one row that a press made, and its message.
fn made(action: &str, values: Value) -> (Value, String) {
    let (_dir, got) = put(action, values);
    let row = state(&got)["rows"][0].clone();
    (row, got.result.unwrap().message)
}

#[test]
fn each_type_reaches_sqlite_as_its_own() {
    let (row, message) = made(
        "put",
        json!({"t": "milk", "i": 5, "n": 5, "d": "2024-02-29", "b": false}),
    );
    assert_eq!(
        row,
        json!({"t": "milk", "i": 5, "n": 5.0, "d": "2024-02-29", "b": 0,
               "kinds": "text integer real text integer"})
    );
    assert_eq!(message, "t=milk i=5 n=5 d=2024-02-29 b=false");
}

#[test]
fn a_value_that_is_sent_as_text_becomes_its_type_and_shows_as_sent() {
    let (row, message) = made("put", json!({"i": "007", "n": "2.50", "b": "true"}));
    assert_eq!(
        (&row["i"], &row["n"], &row["b"]),
        (&json!(7), &json!(2.5), &json!(1))
    );
    assert_eq!(message, "t=a, (b) i=007 n=2.50 d=2026-01-31 b=true");
    // A JSON number with no fraction stays as it was written.
    let (row, message) = made("put", json!({"i": 5.0, "n": 5.0}));
    assert_eq!(row["i"], json!(5));
    assert!(message.contains("i=5.0 n=5.0"), "{message}");
}

#[test]
fn a_number_is_always_a_real_one() {
    let (row, _) = made("half", json!({"n": 5}));
    assert_eq!(row["n"], json!(2.5));
    let (row, _) = made("half", json!({"n": "5"}));
    assert_eq!(row["n"], json!(2.5));
}

#[test]
fn a_whole_number_holds_64_bits_and_comes_back_from_text() {
    for whole in [
        i64::MIN,
        -9_007_199_254_740_993,
        9_007_199_254_740_993,
        i64::MAX,
    ] {
        for sent in [json!(whole), json!(whole.to_string())] {
            let (row, message) = made("put", json!({"i": sent}));
            assert_eq!(row["i"], json!(whole));
            assert!(message.contains(&format!("i={whole} ")), "{message}");
        }
    }
    let sent: Value = serde_json::from_str(
        "[9223372036854775808, 18446744073709551615, 18446744073709551616, \
          -9223372036854775809, \"9223372036854775808\", 1.5, \"1.5\", \"x\", true]",
    )
    .unwrap();
    for bad in sent.as_array().unwrap() {
        let (_dir, got) = put("put", json!({ "i": bad }));
        let (code, message) = error(&got);
        assert_eq!(code, "refused", "{bad}");
        assert!(message.starts_with("value `i`: "), "{message}");
    }
    let (_dir, got) = put("put", json!({"i": 9_223_372_036_854_775_808_u64}));
    assert_eq!(
        error(&got).1,
        "value `i`: does not fit 64 bits. Nothing was changed."
    );
}

#[test]
fn a_value_of_the_wrong_type_is_refused() {
    for (name, bad) in [
        ("t", json!(1)),
        ("t", json!(["a"])),
        ("n", json!("x")),
        ("n", json!("inf")),
        ("n", json!("NaN")),
        ("n", json!(true)),
        ("d", json!("2026-02-29")),
        ("d", json!("31.01.2026")),
        ("d", json!(20260131)),
        ("b", json!("yes")),
        ("b", json!(1)),
        ("x", json!(1)),
    ] {
        let (_dir, got) = put("put", json!({ name: bad }));
        let (code, message) = error(&got);
        assert_eq!(code, "refused", "{name} {bad}");
        assert!(
            message.starts_with(&format!("value `{name}`: ")),
            "{message}"
        );
    }
}

#[test]
fn a_missing_a_null_and_a_blank_value_get_the_default() {
    let defaults = json!({"t": "a, (b)", "i": 7, "n": 2.0, "d": "2026-01-31", "b": 1,
                          "kinds": "text integer real text integer"});
    let message = "t=a, (b) i=7 n=2 d=2026-01-31 b=true";
    for sent in [
        json!({}),
        json!({"t": null, "i": null, "n": null, "d": null, "b": null}),
        json!({"i": "", "n": " ", "d": "", "b": "  "}),
    ] {
        assert_eq!(made("put", sent), (defaults.clone(), message.to_string()));
    }
    // A blank text is a text.
    let (row, message) = made("put", json!({"t": ""}));
    assert_eq!(row["t"], json!(""));
    assert!(message.starts_with("t= i=7 "), "{message}");
}

#[test]
fn null_reaches_sqlite_as_null_and_shows_as_nothing() {
    let (row, message) = made("none", json!({}));
    assert_eq!(row["kinds"], json!("null null null null null"));
    assert_eq!(message, "[]");
}

#[test]
fn a_value_without_a_default_is_required() {
    let all = json!({"t": "a", "i": 1, "n": 1, "d": "2026-01-01", "b": true});
    assert!(put("need", all.clone()).1.ok);
    for name in ["t", "i", "n", "d", "b"] {
        for gone in [None, Some(json!(null))] {
            let mut sent = all.as_object().unwrap().clone();
            match gone {
                Some(null) => sent.insert(name.to_string(), null),
                None => sent.remove(name),
            };
            let (_dir, got) = put("need", Value::Object(sent));
            assert_eq!(
                error(&got).1,
                format!("value `{name}`: this field is required. Nothing was changed.")
            );
        }
    }
}

#[test]
fn braces_inside_a_value_stay_and_the_message_is_cut() {
    let text = "{i} and {t}'); drop table v; --";
    let (row, message) = made("put", json!({ "t": text }));
    assert_eq!(row["t"], json!(text));
    assert!(message.starts_with(&format!("t={text} i=7 ")), "{message}");
    let (_, message) = made("put", json!({"t": "é".repeat(500)}));
    assert_eq!(message, format!("t={}", "é".repeat(198)));
}

const BOOK: &str = "\
-- name: book (lines: list(what: text, amount: number = 0, done: boolean = false) = null) :free \"{lines} lines\"
insert into v (t, n, b) select value ->> 'what', value ->> 'amount', value ->> 'done' from json_each(:lines);
";

fn book(values: Value) -> (TempDir, CoreAnswer) {
    let (dir, folder) = folder();
    db(&folder, TABLES);
    let files = [
        ("tables.sql", TABLES),
        ("queries.sql", QUERIES),
        ("actions.sql", BOOK),
    ];
    let got = press(&folder, &files, "book", values);
    (dir, got)
}

#[test]
fn a_list_reaches_sql_with_the_defaults_of_each_row() {
    let (_dir, got) = book(json!({"lines": [{"what": "a \"b\"", "amount": 5}, {"what": "c"}]}));
    let rows = state(&got)["rows"].clone();
    assert_eq!(rows[0]["t"], "a \"b\"");
    assert_eq!(rows[0]["n"], 5.0);
    assert_eq!(rows[1]["n"], 0.0);
    assert_eq!(rows[1]["b"], 0);
    assert_eq!(got.result.unwrap().message, "2 lines");

    for values in [json!({}), json!({"lines": []})] {
        let (_dir, got) = book(values);
        assert_eq!(state(&got)["rows"], json!([]));
        assert_eq!(got.result.unwrap().message, "0 lines");
    }

    let (_dir, got) = book(json!({"lines": [{"what": "a"}, {"what": "b", "amount": "x"}]}));
    let words = error(&got).1;
    assert!(words.contains("row 2, amount: must be a number"), "{words}");
}
