//! Requests for the tests: a small to-do app with one or more files of its own, and data folders.

// Each test file uses a part of this.
#![allow(dead_code)]

use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::Arc;

use serde_json::Value;
use tempfile::TempDir;
use vam_app::Run;
use vam_spec::app_core::{CoreAnswer, CoreAsk, CoreRequest, Needs};

pub const TABLES: &str = "\
create table todo (
  id integer primary key,
  title text not null,
  done integer not null default 0 check (done in (0, 1))
);
";
pub const QUERIES: &str = "-- name: todos :many\nselect id, title from todo order by id;\n";
pub const ACTIONS: &str = "\
-- name: add (title: text) :free
insert into todo (title) values (:title);
";

/// The to-do app with these files in place of its own.
pub fn request(files: &[(&str, &str)], ask: CoreAsk) -> CoreRequest {
    let own = [
        ("app.blocks", ""),
        ("queries.sql", QUERIES),
        ("actions.sql", ACTIONS),
        ("tables.sql", TABLES),
    ];
    CoreRequest {
        files: own
            .iter()
            .chain(files)
            .map(|(name, text)| (name.to_string(), text.to_string()))
            .collect(),
        ask,
        limit_ms: 30_000,
        no_values: false,
    }
}

pub fn answer(request: &CoreRequest) -> CoreAnswer {
    let run = Arc::new(Run::new(vam_app::time_limit(request)));
    vam_app::answer(request, &run)
}

/// The faults of an answer, each as one sentence.
pub fn faults(answer: &CoreAnswer) -> Vec<String> {
    assert!(!answer.ok, "{answer:?}");
    assert_eq!(answer.state, None);
    let error = answer.error.as_ref().unwrap();
    assert_eq!(error.code, "app_faults", "{answer:?}");
    let faults = &answer.core.as_ref().unwrap().faults;
    assert_eq!(error.message, faults[0].to_string());
    faults.iter().map(ToString::to_string).collect()
}

/// A data folder of its own. Its path goes through no link, as `vam-app` asks.
pub fn folder() -> (TempDir, PathBuf) {
    let dir = tempfile::tempdir().unwrap();
    let folder = dir.path().canonicalize().unwrap();
    (dir, folder)
}

/// Runs `sql` on the `app.db` of `folder`, which it makes when there is none.
pub fn db(folder: &Path, sql: &str) {
    rusqlite::Connection::open(folder.join("app.db"))
        .unwrap()
        .execute_batch(sql)
        .unwrap();
}

/// The rows that `sql` gives on the `app.db` of `folder`, each as a list.
pub fn rows(folder: &Path, sql: &str) -> Vec<Vec<Value>> {
    let conn = rusqlite::Connection::open(folder.join("app.db")).unwrap();
    let mut statement = conn.prepare(sql).unwrap();
    let columns = statement.column_count();
    let mut rows = statement.raw_query();
    let mut all = Vec::new();
    while let Some(row) = rows.next().unwrap() {
        all.push(
            (0..columns)
                .map(|i| vam_ask::lock::json_value(row.get_ref(i).unwrap()))
                .collect(),
        );
    }
    all
}

/// All that the database of `folder` holds: its number, its schema and every row.
pub fn data(folder: &Path) -> Vec<Vec<Value>> {
    let mut all = rows(folder, "pragma user_version");
    all.extend(rows(
        folder,
        "select type, name, tbl_name, rootpage, sql from sqlite_schema order by name",
    ));
    for table in rows(
        folder,
        "select name from sqlite_schema where type = 'table' order by name",
    ) {
        let name = table[0].as_str().unwrap();
        all.push(table.clone());
        all.extend(rows(
            folder,
            &format!("select rowid, * from \"{name}\" order by rowid"),
        ));
    }
    all
}

/// All that a folder holds: each name, with the bytes of a file or where a link points.
pub fn files(folder: &Path) -> Vec<(String, Vec<u8>)> {
    let mut all: Vec<(String, Vec<u8>)> = std::fs::read_dir(folder)
        .unwrap()
        .map(|entry| {
            let path = entry.unwrap().path();
            let meta = path.symlink_metadata().unwrap();
            let held = if meta.is_symlink() {
                let to = std::fs::read_link(&path).unwrap();
                format!("link to {}", to.display()).into_bytes()
            } else if meta.is_dir() {
                b"a folder".to_vec()
            } else {
                std::fs::read(&path).unwrap()
            };
            let name = path.file_name().unwrap().to_string_lossy().into_owned();
            (name, held)
        })
        .collect();
    all.sort();
    all
}

/// The names in a folder.
pub fn names(folder: &Path) -> Vec<String> {
    files(folder).into_iter().map(|(name, _)| name).collect()
}

fn at(folder: &Path) -> String {
    folder.to_string_lossy().into_owned()
}

pub fn look_ask(folder: &Path) -> CoreAsk {
    CoreAsk::Look {
        data_folder: at(folder),
        at: None,
    }
}

pub fn prepare_ask(folder: &Path) -> CoreAsk {
    CoreAsk::Prepare {
        data_folder: at(folder),
        at: None,
    }
}

/// A trial on the data of `folder`, which may copy into `copy`.
pub fn trial_ask(folder: &Path, copy: &Path) -> CoreAsk {
    CoreAsk::Trial {
        data_folder: at(folder),
        copy_folder: at(copy),
        at: None,
    }
}

/// A press of `action` with `values`, which is a JSON object.
pub fn press_ask(folder: &Path, action: &str, values: Value) -> CoreAsk {
    CoreAsk::Press {
        data_folder: at(folder),
        action: action.to_string(),
        values: values.as_object().unwrap().clone(),
        by: None,
        at: None,
        person: None,
    }
}

pub fn look(folder: &Path, own: &[(&str, &str)]) -> CoreAnswer {
    answer(&request(own, look_ask(folder)))
}

pub fn prepare(folder: &Path, own: &[(&str, &str)]) -> CoreAnswer {
    answer(&request(own, prepare_ask(folder)))
}

pub fn press(folder: &Path, own: &[(&str, &str)], action: &str, values: Value) -> CoreAnswer {
    answer(&request(own, press_ask(folder, action, values)))
}

/// The data of an answer that worked.
pub fn state(answer: &CoreAnswer) -> Value {
    assert!(answer.ok, "{answer:?}");
    Value::Object(answer.state.clone().unwrap())
}

/// The code and words of an answer that did not work, which has no data.
pub fn error(answer: &CoreAnswer) -> (&str, &str) {
    assert!(!answer.ok, "{answer:?}");
    assert_eq!(answer.state, None);
    assert_eq!(answer.result, None);
    let error = answer.error.as_ref().unwrap();
    (&error.code, &error.message)
}

/// What a look says it would have to do first.
pub fn needs(answer: &CoreAnswer) -> Needs {
    assert_eq!(error(answer).0, "needs_prepare", "{answer:?}");
    answer.core.as_ref().unwrap().needs.unwrap()
}

/// A database that is in WAL mode, with its `-wal` file and the rows in it, copied into `folder`
/// while the connection that wrote them is open.
pub fn wal_with_rows(folder: &Path, sql: &str) {
    let (_dir, source) = self::folder();
    let conn = rusqlite::Connection::open(source.join("app.db")).unwrap();
    conn.execute_batch("PRAGMA journal_mode = WAL; PRAGMA wal_autocheckpoint = 0;")
        .unwrap();
    conn.execute_batch(sql).unwrap();
    for name in ["app.db", "app.db-wal"] {
        std::fs::copy(source.join(name), folder.join(name)).unwrap();
    }
}

/// The program, started with no environment and given `request`.
pub fn program(request: &CoreRequest) -> Child {
    let mut child = Command::new(env!("CARGO_BIN_EXE_vam-app"))
        .env_clear()
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let input = serde_json::to_vec(request).unwrap();
    child.stdin.take().unwrap().write_all(&input).unwrap();
    child
}

/// The answer of a program that ends well and says nothing on its error output.
pub fn printed(child: Child) -> CoreAnswer {
    let out = child.wait_with_output().unwrap();
    assert!(out.status.success(), "{out:?}");
    assert!(out.stderr.is_empty(), "{out:?}");
    // One answer and no more: a second one would not parse.
    serde_json::from_slice(&out.stdout).unwrap()
}
