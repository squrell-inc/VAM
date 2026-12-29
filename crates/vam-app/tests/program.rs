//! The program itself (full-apps FA-R6): one request on its input, one answer on its output.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use tempfile::TempDir;

const REFUSAL: &str = "vam-app reads one request from its input\n";
const LIMIT: usize = 2 * 1024 * 1024;

fn run(input: &[u8]) -> Output {
    let mut child = Command::new(env!("CARGO_BIN_EXE_vam-app"))
        .env_clear()
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    // It may stop reading before all of a long input is written.
    let _ = child.stdin.take().unwrap().write_all(input);
    child.wait_with_output().unwrap()
}

fn answer(request: &Value) -> Value {
    let out = run(request.to_string().as_bytes());
    assert!(out.status.success(), "{out:?}");
    assert!(out.stderr.is_empty(), "{out:?}");
    serde_json::from_slice(&out.stdout).unwrap()
}

/// A data folder with an `app.db` made by `sql`.
fn data(sql: &str) -> (TempDir, PathBuf) {
    let dir = tempfile::tempdir().unwrap();
    let folder = dir.path().canonicalize().unwrap();
    rusqlite::Connection::open(folder.join("app.db"))
        .unwrap()
        .execute_batch(sql)
        .unwrap();
    (dir, folder)
}

fn look(folder: &Path, queries: &str) -> Value {
    json!({
        "files": {
            "app.blocks": "",
            "queries.sql": queries,
            "actions.sql": "-- name: a :free\nselect 1",
            "tables.sql": "create table todo (x)",
        },
        "ask": {"kind": "look", "data_folder": folder},
        "limit_ms": 5_000,
    })
}

/// Every file of the folder, with the hash of its bytes.
fn files(folder: &Path) -> Vec<(String, Vec<u8>)> {
    let mut all: Vec<(String, Vec<u8>)> = std::fs::read_dir(folder)
        .unwrap()
        .map(|entry| {
            let entry = entry.unwrap();
            let bytes = std::fs::read(entry.path()).unwrap();
            (
                entry.file_name().to_string_lossy().into_owned(),
                Sha256::digest(bytes).to_vec(),
            )
        })
        .collect();
    all.sort();
    all
}

const TODO: &str = "create table todo (id integer primary key, title text, done integer);
                    insert into todo (title, done) values ('milk', 0), ('bread', 1);";

#[test]
fn a_look_answers_with_no_environment_and_changes_nothing() {
    let (_dir, folder) = data(TODO);
    let before = files(&folder);
    let got = answer(&look(
        &folder,
        "-- name: todos :many\nselect id, title from todo order by id;\n\
         -- name: first :one\nselect title, sqlite_version() as v from todo order by id;\n\
         -- name: none :one\nselect title from todo where id = 99;\n",
    ));
    assert_eq!(
        got,
        json!({"ok": true, "state": {
            "todos": [{"id": 1, "title": "milk"}, {"id": 2, "title": "bread"}],
            "first": {"title": "milk", "v": rusqlite::version()},
            "none": null,
        }})
    );
    assert_eq!(files(&folder), before);
}

#[test]
fn a_look_changes_nothing_even_when_the_question_asks_to() {
    let (_dir, folder) = data(TODO);
    let before = files(&folder);
    let got = answer(&look(
        &folder,
        "-- name: gone :many\ndelete from todo returning id",
    ));
    assert_eq!(got["ok"], false);
    assert_eq!(got["error"]["code"], "app_faults");
    assert_eq!(got.get("state"), None);
    assert_eq!(files(&folder), before);
}

#[test]
fn a_question_that_fails_is_named_and_no_data_is_given() {
    let (_dir, folder) = data(TODO);
    let got = answer(&look(
        &folder,
        "-- name: good :many\nselect * from todo;\n-- name: bad :many\n\nselect * from gone;",
    ));
    assert_eq!(got["error"]["code"], "app_faults");
    assert_eq!(got.get("state"), None);
    let fault = &got["core"]["faults"][0];
    assert_eq!(fault["place"], json!({"question": "bad"}));
    assert_eq!(fault["line"], 5);
    assert_eq!(fault["wrong"], "no such table: gone");
}

#[test]
fn what_can_not_be_looked_at_says_why() {
    let (_dir, folder) = data(TODO);
    std::fs::write(folder.join("app.db"), [7u8; 4096]).unwrap();
    let question = "-- name: a :one\nselect * from todo";
    assert_eq!(answer(&look(&folder, question))["error"]["code"], "damaged");
    let faulty = answer(&look(&folder, "select 1"));
    assert_eq!(faulty["error"]["code"], "app_faults");
    assert_eq!(faulty["core"]["faults"][0]["file"], "queries.sql");
}

#[test]
fn the_kinds_that_are_not_built_change_nothing_and_say_so() {
    let (_dir, folder) = data(TODO);
    let before = files(&folder);
    for ask in [
        json!({"kind": "prepare", "data_folder": folder}),
        json!({"kind": "press", "data_folder": folder, "action": "a", "values": {}}),
    ] {
        let mut request = look(&folder, "-- name: a :one\nselect 1");
        request["ask"] = ask;
        let got = answer(&request);
        assert_eq!(got["ok"], false);
        assert_eq!(got["error"]["code"], "refused");
    }
    assert_eq!(files(&folder), before);
}

#[test]
fn a_check_answers_the_columns_or_the_faults_and_opens_no_file() {
    let (_dir, folder) = data(TODO);
    let before = files(&folder);
    let mut request = look(&folder, "-- name: a :many\nselect x from todo");
    request["ask"] = json!({"kind": "check"});
    assert_eq!(
        answer(&request),
        json!({"ok": true, "core": {"columns": {"a": [{"name": "x", "type": ""}]}}})
    );
    request["files"]["queries.sql"] = json!("-- name: a :many\nselect y from todo");
    let got = answer(&request);
    assert_eq!(got["error"]["code"], "app_faults");
    assert_eq!(
        got["error"]["message"],
        "queries.sql, line 2, question a: no such column: y. Use a column that the table has."
    );
    assert_eq!(files(&folder), before);
}

#[test]
fn a_request_that_can_not_be_read_ends_with_code_2_and_a_fixed_line() {
    let (_dir, folder) = data(TODO);
    let good = look(&folder, "-- name: a :one\nselect 1 as a").to_string();
    let padded = |len: usize| {
        let mut input = good.clone().into_bytes();
        input.resize(len, b' ');
        input
    };
    assert!(run(&padded(LIMIT)).status.success());
    let relative = look(Path::new("data"), "-- name: a :one\nselect 1").to_string();
    for input in [
        b"secret words".to_vec(),
        Vec::new(),
        b"{}".to_vec(),
        relative.into_bytes(),
        padded(LIMIT + 1),
    ] {
        let out = run(&input);
        assert_eq!(out.status.code(), Some(2));
        assert!(out.stdout.is_empty());
        assert_eq!(String::from_utf8(out.stderr).unwrap(), REFUSAL);
    }
}
