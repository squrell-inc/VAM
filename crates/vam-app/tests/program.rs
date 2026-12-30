//! The program itself (full-apps FA-R6): one request on its input, one answer on its output.

use std::io::Write;
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Output, Stdio};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use tempfile::TempDir;

const REFUSAL: &str = "vam-app reads one request from its input\n";
const LIMIT: usize = 2 * 1024 * 1024;

const PROGRAM: &str = env!("CARGO_BIN_EXE_vam-app");

/// The program, started with no environment and given `input`.
fn start(mut program: Command, input: &[u8]) -> Child {
    let mut child = program
        .env_clear()
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    // It may stop reading before all of a long input is written.
    let _ = child.stdin.take().unwrap().write_all(input);
    child
}

fn run(input: &[u8]) -> Output {
    start(Command::new(PROGRAM), input)
        .wait_with_output()
        .unwrap()
}

/// The answer of a program that has read its request.
fn answered(child: Child) -> Value {
    let out = child.wait_with_output().unwrap();
    assert!(out.status.success(), "{out:?}");
    assert!(out.stderr.is_empty(), "{out:?}");
    serde_json::from_slice(&out.stdout).unwrap()
}

fn answer(request: &Value) -> Value {
    answered(start(Command::new(PROGRAM), request.to_string().as_bytes()))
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
        "-- name: gone :many\nwith w as (select 1) delete from todo returning id",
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
    let mut trial = look(&folder, "-- name: a :one\nselect 1");
    trial["ask"] = json!({"kind": "trial", "data_folder": folder, "copy_folder": "copy"});
    for input in [
        b"secret words".to_vec(),
        Vec::new(),
        b"{}".to_vec(),
        relative.into_bytes(),
        trial.to_string().into_bytes(),
        padded(LIMIT + 1),
    ] {
        let out = run(&input);
        assert_eq!(out.status.code(), Some(2));
        assert!(out.stdout.is_empty());
        assert_eq!(String::from_utf8(out.stderr).unwrap(), REFUSAL);
    }
}

/// A request to the to-do app.
fn todo(ask: Value) -> Value {
    json!({
        "files": {
            "app.blocks": "",
            "queries.sql": "-- name: todos :many\nselect title from todo order by id",
            "actions.sql": "-- name: add (title: text) :free \"Added {title}\"\n\
                            insert into todo (title) values (:title)",
            "tables.sql": "create table todo (id integer primary key, title text)",
        },
        "ask": ask,
        "limit_ms": 5_000,
    })
}

fn add(folder: &Path, title: &str) -> Value {
    todo(
        json!({"kind": "press", "data_folder": folder, "action": "add",
                "values": {"title": title}}),
    )
}

#[test]
fn a_press_and_a_prepare_answer_with_the_data() {
    let dir = tempfile::tempdir().unwrap();
    let folder = dir.path().canonicalize().unwrap();
    assert_eq!(
        answer(&add(&folder, "milk")),
        json!({"ok": true, "result": {"message": "Added milk"},
               "state": {"todos": [{"title": "milk"}]}})
    );
    for kind in ["prepare", "look"] {
        assert_eq!(
            answer(&todo(json!({"kind": kind, "data_folder": folder}))),
            json!({"ok": true, "state": {"todos": [{"title": "milk"}]}})
        );
    }
}

#[test]
fn a_prepare_or_a_press_without_its_data_folder_ends_with_code_2() {
    let dir = tempfile::tempdir().unwrap();
    let gone = dir.path().canonicalize().unwrap().join("gone");
    for request in [
        todo(json!({"kind": "prepare", "data_folder": gone})),
        add(&gone, "milk"),
    ] {
        let out = run(request.to_string().as_bytes());
        assert_eq!(out.status.code(), Some(2));
        assert!(out.stdout.is_empty());
        assert_eq!(String::from_utf8(out.stderr).unwrap(), REFUSAL);
        assert!(!gone.exists());
    }
}

#[test]
fn eight_at_once_make_the_tables_once() {
    // The last time they also have to leave WAL mode, which SQLite does not wait for by itself.
    for (press, wal) in [(false, false), (true, false), (false, true), (true, true)] {
        let dir = tempfile::tempdir().unwrap();
        let folder = dir.path().canonicalize().unwrap();
        if wal {
            rusqlite::Connection::open(folder.join("app.db"))
                .unwrap()
                .execute_batch("pragma journal_mode = wal")
                .unwrap();
        }
        let request = if press {
            add(&folder, "milk")
        } else {
            todo(json!({"kind": "prepare", "data_folder": folder}))
        };
        let all: Vec<Child> = (0..8)
            .map(|_| start(Command::new(PROGRAM), request.to_string().as_bytes()))
            .collect();
        for child in all {
            let got = answered(child);
            assert_eq!(got["ok"], true, "{got}");
        }
        let got = answer(&todo(json!({"kind": "look", "data_folder": folder})));
        let rows = got["state"]["todos"].as_array().unwrap().len();
        assert_eq!(rows, if press { 8 } else { 0 });
    }
}

#[test]
fn a_press_that_can_not_commit_saves_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let folder = dir.path().canonicalize().unwrap();
    assert_eq!(answer(&add(&folder, "milk"))["ok"], true);
    // A reader keeps the commit waiting.
    let reader = rusqlite::Connection::open(folder.join("app.db")).unwrap();
    reader.execute_batch("begin; select * from todo;").unwrap();
    let got = answer(&add(&folder, "bread"));
    assert_eq!(got["error"]["code"], "busy", "{got}");
    reader.execute_batch("rollback").unwrap();
    let got = answer(&todo(json!({"kind": "look", "data_folder": folder})));
    assert_eq!(got["state"]["todos"], json!([{"title": "milk"}]));
}

/// SQLite's memory limit holds for the whole process, so this runs the program.
#[test]
fn too_much_memory_refuses_an_action_and_is_a_fault_of_a_question() {
    let dir = tempfile::tempdir().unwrap();
    let folder = dir.path().canonicalize().unwrap();
    // More rows of 900 KB than fit in 64 MiB, sorted before the first one is given.
    let sort = "with recursive n(i) as (select 1 union all select i + 1 from n where i < 100) \
                select i, randomblob(900000) as b from n order by b";
    let mut request = add(&folder, "milk");
    request["files"]["actions.sql"] = json!(format!(
        "-- name: add (title: text) :free\ninsert into todo (title) values (:title);\n{sort};"
    ));
    let got = answer(&request);
    assert_eq!(got["error"]["code"], "refused", "{got}");
    assert_eq!(
        got["error"]["message"],
        "out of memory. Nothing was changed."
    );

    let mut request = todo(json!({"kind": "prepare", "data_folder": folder}));
    request["files"]["queries.sql"] = json!(format!("-- name: todos :many\n{sort}"));
    let got = answer(&request);
    assert_eq!(got["error"]["code"], "app_faults", "{got}");
    assert_eq!(got["core"]["faults"][0]["wrong"], "out of memory");
    let got = answer(&todo(json!({"kind": "look", "data_folder": folder})));
    assert_eq!(got["state"]["todos"], json!([]));
}

/// Neither stream holds a value, a row or a text of the files that the answer is not about
/// (FA-R6). The error output of a request that is answered is empty, which `answered` sees.
#[test]
fn no_stream_holds_what_the_answer_is_not_about() {
    const ROW: &str = "row-4711";
    const VALUE: &str = "value-4711";
    const TEXT: &str = "text-4711";
    let dir = tempfile::tempdir().unwrap();
    let folder = dir.path().canonicalize().unwrap();
    assert_eq!(answer(&add(&folder, ROW))["ok"], true);
    let shown = |request: &Value| {
        let mut request = request.clone();
        // A comment in a file is never part of an answer.
        request["files"]["app.blocks"] = json!(TEXT);
        request["files"]["actions.sql"] = json!(format!(
            "-- name: add (title: text) :free\n\
             insert into todo (title) values (:title) /* {TEXT} */"
        ));
        let out = run(request.to_string().as_bytes());
        assert!(out.status.success() && out.stderr.is_empty(), "{out:?}");
        let answer = String::from_utf8(out.stdout).unwrap();
        assert!(!answer.contains(TEXT), "{answer}");
        answer
    };
    let press = |values: Value| {
        todo(json!({"kind": "press", "data_folder": folder, "action": "add", "values": values}))
    };
    let without = |request: &Value, code: &str| {
        let got = shown(request);
        assert!(got.contains(code), "{got}");
        assert!(!got.contains(ROW) && !got.contains(VALUE), "{got}");
    };

    let mut request = todo(json!({"kind": "check"}));
    request["files"]["sample.sql"] = json!(format!("insert into todo (title) values ('{VALUE}')"));
    without(&request, "columns");
    without(&press(json!({"title": [VALUE]})), "refused");
    without(&press(json!({"title": VALUE, "more": VALUE})), "refused");
    // No part of the data when a later question fails, or when it is all too much.
    let mut request = todo(json!({"kind": "look", "data_folder": folder}));
    for (second, code) in [
        ("select * from gone", "app_faults"),
        ("select printf('%.*c', 300000, 'a') as v", "too_much_data"),
    ] {
        request["files"]["queries.sql"] = json!(format!(
            "-- name: todos :many\nselect title from todo;\n-- name: b :one\n{second};"
        ));
        without(&request, code);
    }
    // A value that a rule of the tables refuses is not said back.
    let mut request = press(json!({"title": VALUE}));
    request["files"]["tables.sql"] = json!("create table todo (title text unique)");
    let other = tempfile::tempdir().unwrap();
    request["ask"]["data_folder"] = json!(other.path().canonicalize().unwrap());
    assert!(answered(start(Command::new(PROGRAM), request.to_string().as_bytes()))["ok"] == true);
    let got = answer(&request);
    assert_eq!(
        got["error"]["message"],
        "UNIQUE constraint failed: todo.title. Nothing was changed."
    );
    assert!(!got.to_string().contains(VALUE), "{got}");

    let out = run(format!("{{\"{VALUE}\": 1}}").as_bytes());
    assert_eq!(out.status.code(), Some(2));
    assert!(out.stdout.is_empty());
    assert_eq!(String::from_utf8(out.stderr).unwrap(), REFUSAL);
}

/// A sort that stays under the memory limit works, and after a saved press one that is over it
/// takes nothing back.
#[test]
fn a_question_that_needs_too_much_memory_after_a_press_does_not_undo_it() {
    let dir = tempfile::tempdir().unwrap();
    let folder = dir.path().canonicalize().unwrap();
    let sort = |rows: u32| {
        format!(
            "-- name: todos :many\nwith recursive n(i) as (select 1 union all select i + 1 from n \
             where i < {rows}) select i, length(b) as b from \
             (select i, randomblob(900000) as b from n order by b)"
        )
    };
    let mut request = add(&folder, "milk");
    request["files"]["queries.sql"] = json!(sort(30));
    let got = answer(&request);
    assert_eq!(got["state"]["todos"].as_array().unwrap().len(), 30, "{got}");
    request["files"]["queries.sql"] = json!(sort(100));
    let got = answer(&request);
    assert_eq!(got["ok"], true, "{got}");
    assert_eq!(got.get("state"), None);
    assert_eq!(got["core"]["faults"][0]["wrong"], "out of memory");
    let got = answer(&todo(json!({"kind": "look", "data_folder": folder})));
    assert_eq!(got["state"]["todos"].as_array().unwrap().len(), 2);
}

/// Logic needs no more of the process than SQL does (FA-R285): the program runs it with no
/// environment and says nothing on its error output, also when it is stopped.
#[test]
fn a_press_runs_logic_and_stops_it_when_it_does_not_end() {
    let dir = tempfile::tempdir().unwrap();
    let folder = dir.path().canonicalize().unwrap();
    let press = |title: &str| {
        let mut request = add(&folder, title);
        request["files"]["actions.sql"] = json!("-- name: clear :free\ndelete from todo");
        request["files"]["logic/add.js"] = json!(
            "// name: add (title: text) :free \"Added {title}\"\n\
             function add({ title }) {\n\
               app.run('insert into todo (title) values (:title)', { title });\n\
               if (title === 'loop') for (;;) {}\n\
               if (title === 'no') app.stop('No');\n\
               if (title === 'who') return app.by + ' ' + new Date(0).getUTCFullYear() + app.today.length;\n\
             }"
        );
        request["ask"]["by"] = json!("person");
        answer(&request)
    };
    assert_eq!(press("milk")["result"]["message"], "Added milk");
    assert_eq!(press("who")["result"]["message"], "person 197010");
    assert_eq!(
        press("no")["error"],
        json!({"code": "stopped", "message": "No"})
    );
    let started = Instant::now();
    assert_eq!(press("loop")["error"]["code"], "too_slow");
    assert!(started.elapsed() < Duration::from_secs(4));
    let got = answer(&todo(json!({"kind": "look", "data_folder": folder})));
    assert_eq!(
        got["state"]["todos"],
        json!([{"title": "milk"}, {"title": "who"}])
    );
}

/// Root may write anywhere, so then the program runs as `nobody`, from a copy that it can reach.
#[test]
fn a_folder_without_the_right_to_write_can_be_looked_at_and_stays_as_it_is() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    let folder = root.join("data");
    std::fs::create_dir(&folder).unwrap();
    rusqlite::Connection::open(folder.join("app.db"))
        .unwrap()
        .execute_batch("create table todo (id integer primary key, title text)")
        .unwrap();
    let allow = |path: &Path, mode| {
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode)).unwrap();
    };
    allow(&root, 0o755);
    allow(&folder.join("app.db"), 0o444);
    allow(&folder, 0o555);
    let as_root = std::fs::metadata("/proc/self").unwrap().uid() == 0;
    let program = if as_root {
        let copy = root.join("vam-app");
        // Copied by another process: a child that another test starts takes along every file
        // that this process has open for writing, and then the copy is "Text file busy".
        let copied = Command::new("cp").arg(PROGRAM).arg(&copy).status();
        assert!(copied.unwrap().success());
        allow(&copy, 0o755);
        copy
    } else {
        PathBuf::from(PROGRAM)
    };
    let ask = |request: Value| {
        let mut command = Command::new(&program);
        if as_root {
            command.uid(65534).gid(65534);
        }
        answered(start(command, request.to_string().as_bytes()))
    };
    let before = files(&folder);
    let got = ask(todo(json!({"kind": "look", "data_folder": folder})));
    assert_eq!(got, json!({"ok": true, "state": {"todos": []}}));
    let got = ask(add(&folder, "milk"));
    assert_eq!(got["error"]["code"], "refused", "{got}");
    assert_eq!(files(&folder), before);
    allow(&folder, 0o755);
}

/// The message is filled only as far as it is kept (FA-R8). Filled whole, this one would be
/// 125 MB, more than the program has under the 256 MiB of its process (RA-R10).
#[test]
fn a_large_value_that_the_message_uses_often_stays_within_the_memory() {
    let dir = tempfile::tempdir().unwrap();
    let folder = dir.path().canonicalize().unwrap();
    let mut request = add(&folder, "milk");
    request["files"]["actions.sql"] = json!(format!(
        "-- name: add (title: text, a: text) :free \"{}\"\n\
         insert into todo (title) values (:title);",
        "{a}".repeat(66)
    ));
    request["ask"]["values"]["a"] = json!("é".repeat(950_000));
    let mut limited = Command::new("sh");
    limited.args(["-c", "ulimit -v 262144 && exec \"$0\"", PROGRAM]);
    let input = serde_json::to_vec(&request).unwrap();
    let got = answered(start(limited, &input));
    assert_eq!(got["result"]["message"], json!("é".repeat(200)), "{got}");
}

/// The to-do app with these change files, asked to prepare.
fn change(folder: &Path, changes: &[&str]) -> Value {
    let mut request = todo(json!({"kind": "prepare", "data_folder": folder}));
    for (at, sql) in changes.iter().enumerate() {
        request["files"][format!("changes/{:03}-c.sql", at + 1)] = json!(sql);
    }
    request
}

/// What the file holds: its number, its columns and how many rows have a value in the last one.
fn held(folder: &Path) -> (i64, i64, i64) {
    let conn = rusqlite::Connection::open(folder.join("app.db")).unwrap();
    let number = |sql: &str| conn.query_row(sql, [], |row| row.get(0)).unwrap();
    let columns = number("select count(*) from pragma_table_info('todo')");
    let filled = if columns == 3 {
        number("select count(due) from todo")
    } else {
        0
    };
    (number("pragma user_version"), columns, filled)
}

const ROWS: i64 = 20_000;
/// A table of 20,000 rows.
fn many() -> (TempDir, PathBuf) {
    data(&format!(
        "create table todo (id integer primary key, title text);
         with recursive n(i) as (select 1 union all select i + 1 from n where i < {ROWS})
         insert into todo (title) select printf('%0200d', i) from n;"
    ))
}

const DUE: &str = "alter table todo add column due text;";

/// The program is killed at moments all over its run and past it. What it leaves is the
/// data before all changes or after all of them, and the next prepare gets to the end.
#[test]
fn a_prepare_that_is_killed_at_random_moments_runs_all_changes_or_none() {
    const KILLS: u32 = 60;
    let changes = [DUE, "update todo set due = title;"];
    let (before, after) = ((0, 2, 0), (2, 3, ROWS));
    let (_dir, whole) = many();
    let started = Instant::now();
    assert_eq!(answer(&change(&whole, &changes))["ok"], true);
    let took = started.elapsed();
    assert_eq!(held(&whole), after);

    let (mut undone, mut done) = (0, 0);
    for i in 0..KILLS {
        let (_dir, folder) = many();
        let request = change(&folder, &changes).to_string();
        let mut child = start(Command::new(PROGRAM), request.as_bytes());
        let jitter = SystemTime::now().duration_since(UNIX_EPOCH).unwrap();
        let part = f64::from(i) + f64::from(jitter.subsec_nanos() % 1000) / 1000.0;
        // Most of them inside the run, and the last far past it, also on a busy machine.
        std::thread::sleep(took.mul_f64(4.0 * (part / f64::from(KILLS)).powi(2)));
        let _ = child.kill();
        child.wait().unwrap();
        // This connection may write, so it first undoes a write that was cut off.
        match held(&folder) {
            got if got == before => undone += 1,
            got => {
                assert_eq!(got, after, "{i}");
                done += 1;
            }
        }
        assert_eq!(answer(&change(&folder, &changes))["ok"], true);
        assert_eq!(held(&folder), after);
    }
    // Without both the test would prove nothing.
    assert!(
        undone > 0 && done > 0,
        "{undone} before and {done} after, {took:?}"
    );
}

#[test]
fn eight_prepares_at_once_run_the_changes_once() {
    let (_dir, folder) = data("create table todo (id integer primary key, title text)");
    let changes = [DUE, "insert into todo (title) values ('ran');"];
    let request = change(&folder, &changes).to_string();
    let all: Vec<Child> = (0..8)
        .map(|_| start(Command::new(PROGRAM), request.as_bytes()))
        .collect();
    let mut ran = 0;
    for child in all {
        let got = answered(child);
        // One that comes while another writes may have to give up.
        assert!(got["ok"] == true || got["error"]["code"] == "busy", "{got}");
        ran += usize::from(!got["core"]["changes"].is_null());
    }
    assert_eq!(ran, 1);
    let conn = rusqlite::Connection::open(folder.join("app.db")).unwrap();
    let count = "select count(*), (select * from pragma_user_version) from todo";
    let got: (i64, i64) = conn
        .query_row(count, [], |row| Ok((row.get(0)?, row.get(1)?)))
        .unwrap();
    assert_eq!(got, (1, 2));
}

/// 90 MB of data, which is more than SQLite may keep in memory, in a process of 256 MiB (RA-R10).
/// A change to every row runs, and one that needs all of it in memory fails and changes nothing.
#[test]
fn changes_of_large_data_stay_within_the_memory() {
    let (_dir, folder) = data(
        "create table todo (id integer primary key, title text);
         with recursive n(i) as (select 1 union all select i + 1 from n where i < 100)
         insert into todo (title) select printf('%.*c', 900000, 'a') || i from n;",
    );
    let limited = |changes: &[&str]| {
        let mut command = Command::new("sh");
        command.args(["-c", "ulimit -v 262144 && exec \"$0\"", PROGRAM]);
        let mut request = change(&folder, changes);
        request["files"]["queries.sql"] =
            json!("-- name: todos :one\nselect count(*) as n from todo");
        request["limit_ms"] = json!(10_000);
        answered(start(command, request.to_string().as_bytes()))
    };
    let all = "update todo set title = title || 'b';";
    let got = limited(&[all]);
    assert_eq!(got["state"]["todos"]["n"], 100, "{got}");
    let got = limited(&[all, "create index by_title on todo (title);"]);
    assert_eq!(got["error"]["code"], "change_failed", "{got}");
    let message = got["error"]["message"].as_str().unwrap();
    assert!(message.contains("out of memory"), "{message}");
    assert_eq!(held(&folder), (1, 2, 0));
}
