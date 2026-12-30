//! A trial (full-apps FA-R70): all that a prepare does, on a private copy of the data. The data
//! of the app is only read, so after each trial the folder is byte for byte as it was.

mod common;

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use common::{
    answer, db, error, files, folder, names, needs, prepare_ask, request, rows, trial_ask,
    wal_with_rows, TABLES,
};
use serde_json::json;
use tempfile::TempDir;
use vam_spec::app_core::{CoreAnswer, CoreAsk, CoreRequest, Needs};

const DUE: &str = "alter table todo add column due text;";
const FILL: &str = "update todo set due = 'soon';";
const ADDED: [&str; 2] = ["changes/001-due.sql", "changes/002-fill.sql"];
const TWO: [(&str, &str); 2] = [(ADDED[0], DUE), (ADDED[1], FILL)];

/// A data folder with two rows, and an empty folder for the copy.
struct Data {
    _dirs: (TempDir, TempDir),
    folder: PathBuf,
    copy: PathBuf,
}

fn empty() -> Data {
    let ((dir, folder), (other, copy)) = (folder(), folder());
    Data {
        _dirs: (dir, other),
        folder,
        copy,
    }
}

fn made() -> Data {
    let data = empty();
    db(
        &data.folder,
        &format!("{TABLES}insert into todo (title) values ('milk'), ('bread');"),
    );
    data
}

/// The answer of a trial of the app with `own` files, after which the data is as it was.
fn tried(data: &Data, own: &[(&str, &str)]) -> CoreAnswer {
    unchanged(&data.folder, &request(own, asked(data)))
}

fn asked(data: &Data) -> CoreAsk {
    trial_ask(&data.folder, &data.copy)
}

fn unchanged(folder: &Path, request: &CoreRequest) -> CoreAnswer {
    let before = files(folder);
    let got = answer(request);
    assert_eq!(files(folder), before, "{got:?}");
    got
}

/// The change files that an answer says passed.
fn ran(answer: &CoreAnswer) -> Vec<&str> {
    let core = answer.core.as_ref();
    core.map(|core| core.changes.iter().map(String::as_str).collect())
        .unwrap_or_default()
}

/// A trial that works gives the files that ran and no data.
fn passed(answer: &CoreAnswer, changes: &[&str]) {
    assert!(answer.ok && answer.error.is_none(), "{answer:?}");
    assert_eq!(answer.state, None);
    assert_eq!(ran(answer), changes, "{answer:?}");
}

fn copied(data: &Data, sql: &str) -> Vec<Vec<serde_json::Value>> {
    let conn = rusqlite::Connection::open(data.copy.join("copy.db")).unwrap();
    let mut statement = conn.prepare(sql).unwrap();
    let columns = statement.column_count();
    let rows = statement.query_map([], |row| {
        (0..columns)
            .map(|i| row.get_ref(i).map(vam_ask::lock::json_value))
            .collect()
    });
    rows.unwrap().map(Result::unwrap).collect()
}

#[test]
fn a_trial_runs_the_changes_on_a_copy() {
    let data = made();
    let queries = (
        "queries.sql",
        "-- name: todos :many\nselect title, due from todo",
    );
    let got = tried(&data, &[TWO[0], TWO[1], queries]);
    passed(&got, &ADDED);
    assert_eq!(copied(&data, "pragma user_version"), [[json!(2)]]);
    assert_eq!(
        copied(&data, "select title, due from todo order by id"),
        [
            [json!("milk"), json!("soon")],
            [json!("bread"), json!("soon")]
        ]
    );

    // Nothing is missing: the questions run, on a copy too.
    let got = tried(&data, &[]);
    passed(&got, &[]);
    assert_eq!(copied(&data, "pragma user_version"), [[json!(0)]]);
}

#[test]
fn a_cut_off_write_and_rows_in_a_wal_file_are_repaired_on_the_copy() {
    // A write that was cut off: its journal is beside a file that holds a part of it.
    let source = made();
    let writer = rusqlite::Connection::open(source.folder.join("app.db")).unwrap();
    writer
        .execute_batch(
            "pragma cache_size = 1; begin;
             with recursive n(i) as (select 1 union all select i + 1 from n where i < 500)
             insert into todo (title) select printf('%01000d', i) from n;",
        )
        .unwrap();
    let data = empty();
    for name in ["app.db", "app.db-journal"] {
        std::fs::copy(source.folder.join(name), data.folder.join(name)).unwrap();
    }
    passed(&tried(&data, &TWO), &ADDED);
    assert_eq!(
        copied(&data, "select count(*), count(due) from todo"),
        [[json!(2), json!(2)]]
    );
    assert_eq!(names(&data.folder), ["app.db", "app.db-journal"]);

    // Rows that are only in the `-wal` file.
    let data = empty();
    wal_with_rows(
        &data.folder,
        &format!("{TABLES}insert into todo (title) values ('tea');"),
    );
    passed(&tried(&data, &TWO), &ADDED);
    assert_eq!(
        copied(&data, "select title, due from todo"),
        [[json!("tea"), json!("soon")]]
    );
    assert_eq!(names(&data.folder), ["app.db", "app.db-wal"]);
}

#[test]
fn what_fails_a_prepare_fails_a_trial_the_same_way() {
    let data = made();
    for (change, said) in [
        (
            "alter table todo drop column title;",
            "column title of table todo has 2 values and would lose them",
        ),
        (
            "delete from todo where title = 'milk';",
            "table todo has 2 rows and would lose 1 of them",
        ),
        (
            "update todo set done = 7;",
            "CHECK constraint failed: done in (0, 1)",
        ),
        (
            "alter table todo rename column title to name;",
            "no such column: title",
        ),
    ] {
        let got = tried(&data, &[("changes/001-c.sql", change)]);
        let (code, message) = error(&got);
        assert_eq!(code, "change_failed", "{got:?}");
        assert!(message.contains(said), "{message}");
        assert!(message.ends_with(" Nothing was changed."), "{message}");
        let core = got.core.as_ref().unwrap();
        assert_eq!((core.faults.len(), core.changes.len()), (1, 0), "{got:?}");
    }
}

#[test]
fn a_question_that_fails_after_the_changes_is_an_app_fault_with_the_files_that_ran() {
    let data = made();
    // It can be prepared, and fails when it runs.
    let bad = (
        "queries.sql",
        "-- name: todos :many\nselect json(title) as t from todo",
    );
    let large = (
        "queries.sql",
        "-- name: todos :many\nselect printf('%.*c', 300000, due) as v from todo",
    );
    for (queries, code, said) in [
        (bad, "app_faults", "question todos: malformed JSON"),
        (large, "too_much_data", "more than 256 KB"),
    ] {
        let got = tried(&data, &[TWO[0], TWO[1], queries]);
        let (got_code, message) = error(&got);
        assert_eq!(got_code, code, "{got:?}");
        assert!(message.contains(said), "{message}");
        assert_eq!(ran(&got), ADDED, "{got:?}");
    }
    // Without a missing change no file is named.
    let got = tried(&data, &[bad]);
    assert_eq!(error(&got).0, "app_faults");
    assert_eq!(ran(&got), [""; 0]);
}

/// A trial of an app that has 2000 ms, and the time that it took.
fn hurried(data: &Data, own: &[(&str, &str)]) -> (CoreAnswer, Duration) {
    let mut request = request(own, asked(data));
    request.limit_ms = 2_000;
    let started = Instant::now();
    let got = unchanged(&data.folder, &request);
    (got, started.elapsed())
}

#[test]
fn a_change_that_is_too_slow_and_a_question_that_is_are_told_apart() {
    const COUNT: &str = "with recursive n(i) as (select 1 union all select i + 1 from n)";
    let data = made();
    // The changes may take half of the time.
    let change = format!("{COUNT} update todo set done = (select count(*) from n);");
    let (got, took) = hurried(&data, &[TWO[0], ("changes/002-slow.sql", &change)]);
    assert_eq!(error(&got).0, "too_slow", "{got:?}");
    assert_eq!(got.core, None);
    assert!(took >= Duration::from_millis(1_000) && took < Duration::from_millis(1_800));

    // And a question the rest of it.
    let question = format!("-- name: todos :one\n{COUNT} select count(*) as n from n");
    for (own, changes) in [
        (
            vec![TWO[0], TWO[1], ("queries.sql", &*question)],
            &ADDED[..],
        ),
        (vec![("queries.sql", &*question)], &[]),
    ] {
        let (got, took) = hurried(&data, &own);
        assert_eq!(error(&got).0, "too_slow", "{got:?}");
        assert_eq!(ran(&got), changes, "{got:?}");
        assert!(took >= Duration::from_millis(2_000), "{took:?}");
    }
}

#[test]
fn a_trial_without_tables_asks_for_them_and_copies_nothing() {
    let data = empty();
    let gone = data.folder.join("gone");
    let ask = trial_ask(&gone, &data.copy);
    assert_eq!(needs(&answer(&request(&TWO, ask))), Needs::Tables);
    assert!(!gone.exists());
    // No file, then one of 0 bytes.
    for bytes in [None, Some("")] {
        if let Some(bytes) = bytes {
            std::fs::write(data.folder.join("app.db"), bytes).unwrap();
        }
        assert_eq!(needs(&tried(&data, &TWO)), Needs::Tables);
        assert_eq!(names(&data.copy), [""; 0]);
    }
    // A database with no table: the trial makes none, also not on its copy.
    db(&data.folder, "pragma user_version = 3");
    assert_eq!(needs(&tried(&data, &TWO)), Needs::Tables);
    assert!(copied(&data, "select name from sqlite_schema").is_empty());
}

#[test]
fn a_wrong_number_and_a_damaged_file_are_said_as_on_the_data() {
    let data = made();
    db(&data.folder, "pragma user_version = 3");
    let got = tried(&data, &TWO);
    assert_eq!(
        error(&got),
        (
            "app_faults",
            "data/app.db says that 3 changes were run, but the app has 2 change files. Go back to \
             older data in the history"
        )
    );
    std::fs::write(data.folder.join("app.db"), [7u8; 4096]).unwrap();
    assert_eq!(error(&tried(&data, &TWO)).0, "damaged");
    // A link is not followed, and not copied.
    std::fs::rename(data.folder.join("app.db"), data.folder.join("other")).unwrap();
    std::os::unix::fs::symlink("other", data.folder.join("app.db")).unwrap();
    assert_eq!(error(&tried(&data, &TWO)).0, "damaged");
}

#[test]
fn a_writer_beside_the_data_makes_a_trial_busy() {
    let data = made();
    let file = data.folder.join("app.db");
    // Large enough that the writer comes while it is copied.
    let writer = std::fs::OpenOptions::new().append(true).open(&file);
    let mut writer = writer.unwrap();
    writer.set_len(32 << 20).unwrap();
    let (writes, done) = (AtomicBool::new(false), AtomicBool::new(false));
    let got = std::thread::scope(|scope| {
        scope.spawn(|| {
            use std::io::Write;
            while !done.load(Ordering::Relaxed) {
                writer.write_all(b"x").unwrap();
                writes.store(true, Ordering::Relaxed);
                std::thread::sleep(Duration::from_micros(100));
            }
        });
        while !writes.load(Ordering::Relaxed) {
            std::thread::yield_now();
        }
        let got = answer(&request(&TWO, asked(&data)));
        done.store(true, Ordering::Relaxed);
        got
    });
    assert_eq!(error(&got).0, "busy", "{got:?}");
}

#[test]
fn data_over_256_mib_and_no_folder_to_copy_into_are_no_room() {
    let words = |megabytes| {
        format!(
            "this machine has no room to try the change on a copy of the app's data \
             ({megabytes} MB). Nothing was changed."
        )
    };
    let no_room = |data: &Data, ask: CoreAsk, megabytes| {
        let got = answer(&request(&TWO, ask));
        assert_eq!(error(&got), ("change_failed", &*words(megabytes)));
        // It is no fault of the app's files.
        assert_eq!(got.core, None);
        assert_eq!(names(&data.copy), [""; 0]);
    };
    let data = made();
    let without = CoreAsk::Trial {
        data_folder: data.folder.to_string_lossy().into_owned(),
        copy_folder: String::new(),
        at: None,
    };
    no_room(&data, without, 1);
    // One byte more than may be copied, with the helper file, which takes no room on the disk.
    let journal = std::fs::File::create(data.folder.join("app.db-journal")).unwrap();
    let database = std::fs::metadata(data.folder.join("app.db")).unwrap().len();
    journal.set_len((256 << 20) - database + 1).unwrap();
    no_room(&data, asked(&data), 257);
    assert_eq!(rows(&data.folder, "pragma user_version"), [[json!(0)]]);
}

/// A data folder that goes through a link, at its end or before it.
#[test]
fn a_data_folder_that_is_a_link_is_refused_as_a_prepare_refuses_it() {
    let data = made();
    let links = folder();
    let link = links.1.join("data");
    std::os::unix::fs::symlink(&data.folder, &link).unwrap();
    let above = links.1.join("above");
    std::os::unix::fs::symlink(data.folder.parent().unwrap(), &above).unwrap();
    let under = above.join(data.folder.file_name().unwrap());
    for folder in [&link, &under] {
        let prepared = unchanged(&data.folder, &request(&TWO, prepare_ask(folder)));
        assert_eq!(error(&prepared).0, "refused", "{prepared:?}");
        let got = unchanged(&data.folder, &request(&TWO, trial_ask(folder, &data.copy)));
        assert_eq!(got, prepared);
        assert_eq!(names(&data.copy), [""; 0]);
    }
    // Also when there is nothing in it yet.
    let empty = empty();
    let link = links.1.join("empty");
    std::os::unix::fs::symlink(&empty.folder, &link).unwrap();
    let got = answer(&request(&TWO, trial_ask(&link, &empty.copy)));
    assert_eq!(got, answer(&request(&TWO, prepare_ask(&link))));
    assert_eq!(names(&empty.folder), [""; 0]);
}

/// Makes rows of 200 KB each.
fn grows(rows: u32) -> String {
    format!(
        "with recursive n(i) as (select 1 union all select i + 1 from n where i < {rows})
         insert into todo (title) select printf('%.*c', 200000, 'x') from n;"
    )
}

/// SQLite says the same when the database passes its own size limit (FA-R16): that is a fault of
/// the change.
#[test]
fn a_change_that_passes_the_size_limit_of_the_database_is_a_failed_change() {
    let data = made();
    let got = tried(&data, &[("changes/001-c.sql", &grows(1_500))]);
    assert_eq!(
        error(&got),
        (
            "change_failed",
            "changes/001-c.sql, line 1: database or disk is full. Change this statement. \
             Nothing was changed."
        )
    );
    assert_eq!(got.core.as_ref().unwrap().faults.len(), 1, "{got:?}");
}

/// A small disk of its own for the copy, in namespaces of the program's own.
#[cfg(target_os = "linux")]
fn on_a_small_disk(copy: &Path) -> std::process::Command {
    let mut command = std::process::Command::new("unshare");
    command.args(["-rm", "sh", "-c"]);
    command.arg("mount -t tmpfs -o size=4m none \"$1\" && shift && exec \"$@\"");
    command.arg("sh").arg(copy);
    command
}

#[cfg(target_os = "linux")]
#[test]
fn a_disk_that_fills_while_the_changes_run_is_no_room() {
    use std::process::Stdio;

    let data = made();
    // Some systems let no user make namespaces.
    let can = on_a_small_disk(&data.copy).arg("true").output();
    if !can.as_ref().is_ok_and(|out| out.status.success()) {
        eprintln!("not run: no small disk can be made here: {can:?}");
        return;
    }
    let before = files(&data.folder);
    let mut child = on_a_small_disk(&data.copy)
        .arg(env!("CARGO_BIN_EXE_vam-app"))
        .env_clear()
        .env("PATH", "/usr/bin:/bin:/usr/sbin:/sbin")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let change = grows(40);
    let request = request(&[("changes/001-c.sql", &change)], asked(&data));
    let input = serde_json::to_vec(&request).unwrap();
    std::io::Write::write_all(&mut child.stdin.take().unwrap(), &input).unwrap();
    let got = common::printed(child);
    assert_eq!(
        error(&got),
        (
            "change_failed",
            "this machine has no room to try the change on a copy of the app's data (1 MB). \
             Nothing was changed."
        )
    );
    assert_eq!(got.core, None);
    assert_eq!(files(&data.folder), before);
}
