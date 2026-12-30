//! What only shows when something happens between two statements (full-apps FA-R12 to FA-R14):
//! a process that is killed, another one that gets in first, and a full disk. A trace on every
//! connection that this process opens tells when a statement starts and ends, so nothing here
//! waits for a time.

mod common;

use std::cell::RefCell;
use std::os::unix::process::ExitStatusExt;
use std::path::Path;
use std::process::Command;
use std::sync::Once;

use common::{
    answer, data, db, error, files, folder, look, names, prepare, prepare_ask, press_ask, request,
    rows, state, TABLES,
};
use rusqlite::auto_extension::{init_auto_extension, register_auto_extension};
use rusqlite::trace::{TraceEvent, TraceEventCodes};
use rusqlite::{ffi, Connection};
use serde_json::{json, Value};
use vam_spec::app_core::{CoreAsk, CoreRequest, Needs};

/// What the next connections of this thread get.
#[derive(Clone, Default)]
struct Hook {
    /// Run when a connection is opened.
    pragmas: String,
    /// The process dies when this many statements have ended; 0 for never. Each one is printed.
    die_after: Option<usize>,
    /// Run with another connection before the next `BEGIN IMMEDIATE` of the file.
    first: Option<(std::path::PathBuf, String)>,
}

thread_local! {
    static HOOK: RefCell<Option<Hook>> = const { RefCell::new(None) };
}

fn opened(mut conn: Connection) -> rusqlite::Result<()> {
    let Some(mut hook) = HOOK.with(|hook| hook.borrow().clone()) else {
        return Ok(());
    };
    conn.execute_batch(&hook.pragmas)?;
    let mut ended = 0;
    conn.trace_v2(
        TraceEventCodes::SQLITE_TRACE_STMT | TraceEventCodes::SQLITE_TRACE_PROFILE,
        Some(move |event: TraceEvent<'_>| match event {
            TraceEvent::Stmt(_, sql) => {
                if sql == "BEGIN IMMEDIATE" {
                    if let Some((file, first)) = hook.first.take() {
                        // The other connection gets no hook of its own.
                        HOOK.with(|hook| hook.take());
                        Connection::open(file)
                            .unwrap()
                            .execute_batch(&first)
                            .unwrap();
                    }
                }
            }
            TraceEvent::Profile(statement, _) => {
                let Some(die_after) = hook.die_after else {
                    return;
                };
                ended += 1;
                eprintln!("ENDED {}", statement.sql().replace('\n', " "));
                if ended == die_after {
                    // SAFETY: a plain system call, which ends the process at once.
                    unsafe { libc::kill(libc::getpid(), libc::SIGKILL) };
                }
            }
            _ => {}
        }),
    )
}

unsafe extern "C" fn extension(
    conn: *mut ffi::sqlite3,
    message: *mut *mut std::ffi::c_char,
    _: *const ffi::sqlite3_api_routines,
) -> std::ffi::c_int {
    // SAFETY: SQLite calls this with a connection that is open.
    unsafe { init_auto_extension(conn, message, opened) }
}

/// Puts `hook` on the connections that this thread opens from here on.
fn hooked(hook: Hook) {
    static ONCE: Once = Once::new();
    // SAFETY: registered once, and the function neither opens nor closes the connection.
    ONCE.call_once(|| unsafe { register_auto_extension(extension) }.unwrap());
    HOOK.with(|held| *held.borrow_mut() = Some(hook));
}

fn unhooked() {
    HOOK.with(|held| held.take());
}

const REQUEST: &str = "VAM_APP_TEST_REQUEST";
const DIE_AFTER: &str = "VAM_APP_TEST_DIE_AFTER";

/// Not a test of its own: the process that the kill tests start and kill. SQLite's cache is made
/// small, so that a transaction writes to the file before it ends, as a large one does.
#[test]
fn the_process_that_is_killed() {
    let Ok(request) = std::env::var(REQUEST) else {
        return;
    };
    let request: CoreRequest = serde_json::from_str(&request).unwrap();
    let die_after = std::env::var(DIE_AFTER).unwrap().parse().unwrap();
    hooked(Hook {
        pragmas: "PRAGMA cache_size = 1".to_string(),
        die_after: Some(die_after),
        first: None,
    });
    let got = answer(&request);
    assert!(got.ok, "{got:?}");
}

/// Runs `request` in a process of its own, which is killed after `die_after` statements. Gives the
/// statements that ended.
fn run_and_kill(request: &CoreRequest, die_after: usize) -> Vec<String> {
    let out = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "the_process_that_is_killed", "--nocapture"])
        .env(REQUEST, serde_json::to_string(request).unwrap())
        .env(DIE_AFTER, die_after.to_string())
        .output()
        .unwrap();
    if die_after == 0 {
        assert!(out.status.success(), "{out:?}");
    } else {
        assert_eq!(out.status.signal(), Some(libc::SIGKILL), "{out:?}");
    }
    String::from_utf8_lossy(&out.stderr)
        .lines()
        .filter_map(|line| line.strip_prefix("ENDED ").map(str::to_string))
        .collect()
}

/// What a look said after a kill.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Looked {
    Data,
    Tables,
    Repair,
}

/// A look after a kill: it leaves the folder as the kill did.
fn look_after(folder: &Path, own: &[(&str, &str)]) -> Looked {
    let before = files(folder);
    let got = look(folder, own);
    assert_eq!(files(folder), before, "{got:?}");
    if got.ok {
        return Looked::Data;
    }
    match common::needs(&got) {
        Needs::Tables => Looked::Tables,
        Needs::Repair => Looked::Repair,
        Needs::Changes => panic!("the app has no change files"),
    }
}

/// Many tables and other things, so that a small cache has to write before the commit.
fn large_tables() -> String {
    let mut sql = TABLES.to_string();
    for i in 0..30 {
        sql += &format!("create table t{i} (v text unique);\n");
    }
    sql += "create index by_title on todo (title);\n\
            create view open as select * from todo where done = 0;\n\
            create trigger keep before delete on todo begin select 1; end;\n";
    sql
}

#[test]
fn a_start_that_is_killed_after_any_statement_leaves_all_tables_or_none() {
    let tables = large_tables();
    let own = [("tables.sql", tables.as_str())];
    let count = |folder: &Path| {
        rows(folder, "select count(*) from sqlite_schema")[0][0]
            .as_u64()
            .unwrap()
    };
    let (_dir, whole) = folder();
    let ended = run_and_kill(&request(&own, prepare_ask(&whole)), 0);
    let all = count(&whole);
    let commit = 1 + ended.iter().position(|sql| sql == "COMMIT").unwrap();

    let mut seen = Vec::new();
    for die_after in 1..=ended.len() {
        let (_dir, folder) = folder();
        run_and_kill(&request(&own, prepare_ask(&folder)), die_after);
        let looked = look_after(&folder, &own);
        assert_eq!(looked == Looked::Data, die_after >= commit, "{die_after}");
        seen.push(looked);

        assert_eq!(state(&prepare(&folder, &own)), json!({"todos": []}));
        assert_eq!(count(&folder), all, "{die_after}");
        assert_eq!(rows(&folder, "pragma user_version"), [[json!(0)]]);
        assert_eq!(rows(&folder, "pragma integrity_check"), [[json!("ok")]]);
        assert_eq!(names(&folder), ["app.db"]);
    }
    // Some kills cut a write off in the middle, and some came before anything was written.
    assert!(seen.contains(&Looked::Repair), "{seen:?}");
    assert!(seen.contains(&Looked::Tables), "{seen:?}");
}

/// An action of two statements that change the row which is there and add 300.
const BULK: &str = "\
-- name: bulk :free
with recursive n(i) as (select 1 union all select i + 1 from n where i < 300)
insert into todo (title) select printf('%01000d', i) from n;
update todo set done = 1;
";

/// The rows and how many are done: before the press, or after all of it.
fn counted(folder: &Path) -> Value {
    json!(rows(folder, "select count(*), sum(done) from todo"))
}

#[test]
fn a_press_that_is_killed_after_any_statement_keeps_all_of_it_or_nothing() {
    let own = [("actions.sql", BULK)];
    let start = |folder: &Path| {
        db(
            folder,
            &format!("{TABLES}insert into todo (title) values ('a')"),
        )
    };
    let (_dir, whole) = folder();
    start(&whole);
    let ended = run_and_kill(&request(&own, press_ask(&whole, "bulk", json!({}))), 0);
    let commit = 1 + ended.iter().position(|sql| sql == "COMMIT").unwrap();
    let (before, after) = (json!([[1, 0]]), json!([[301, 301]]));
    assert_eq!(counted(&whole), after);

    let mut seen = Vec::new();
    for die_after in 1..=ended.len() {
        let (_dir, folder) = folder();
        start(&folder);
        run_and_kill(
            &request(&own, press_ask(&folder, "bulk", json!({}))),
            die_after,
        );
        // A look of the to-do app asks for at most the rows that are there; here only its answer
        // to the file counts.
        seen.push(look_after(&folder, &own));

        assert!(prepare(&folder, &own).ok);
        let expected = if die_after >= commit { &after } else { &before };
        assert_eq!(&counted(&folder), expected, "{die_after}");
        assert_eq!(rows(&folder, "pragma integrity_check"), [[json!("ok")]]);
        assert_eq!(names(&folder), ["app.db"]);
    }
    assert!(seen.contains(&Looked::Repair), "{seen:?}");
}

#[test]
fn a_first_press_that_is_killed_leaves_no_half_of_anything() {
    let own = [("actions.sql", BULK)];
    let (_dir, whole) = folder();
    let ended = run_and_kill(&request(&own, press_ask(&whole, "bulk", json!({}))), 0);
    for die_after in 1..=ended.len() {
        let (_dir, folder) = folder();
        run_and_kill(
            &request(&own, press_ask(&folder, "bulk", json!({}))),
            die_after,
        );
        look_after(&folder, &own);
        assert!(prepare(&folder, &own).ok);
        let got = counted(&folder);
        assert!(
            got == json!([[0, null]]) || got == json!([[300, 300]]),
            "{die_after}: {got}"
        );
    }
}

#[test]
fn a_sample_that_is_killed_after_any_statement_leaves_all_of_it_or_no_table() {
    let tables = large_tables();
    let own = [
        ("tables.sql", tables.as_str()),
        ("sample.sql", "insert into todo (title) values ('milk');"),
    ];
    let sample = |folder: &Path| {
        let data_folder = folder.to_string_lossy().into_owned();
        request(&own, CoreAsk::Sample { data_folder })
    };
    let (_dir, whole) = folder();
    let ended = run_and_kill(&sample(&whole), 0);
    let commit = 1 + ended.iter().position(|sql| sql == "COMMIT").unwrap();
    for die_after in 1..=ended.len() {
        let (_dir, folder) = folder();
        run_and_kill(&sample(&folder), die_after);
        // Opening it undoes a write that was cut off.
        let tables = rows(
            &folder,
            "select count(*) from sqlite_schema where type = 'table'",
        );
        if die_after < commit {
            assert_eq!(tables, [[json!(0)]], "{die_after}");
        } else {
            let titles = rows(&folder, "select title from todo");
            assert_eq!(titles, [[json!("milk")]], "{die_after}");
        }
    }
}

#[test]
fn of_two_starts_the_second_finds_the_tables_that_the_first_made_meanwhile() {
    for press in [false, true] {
        let (_dir, folder) = folder();
        // Between the first look for tables and the lock, another start makes them. `tables.sql`
        // has no `if not exists`, so running it again would fail.
        hooked(Hook {
            first: Some((
                folder.join("app.db"),
                format!("{TABLES}insert into todo (title) values ('first')"),
            )),
            ..Hook::default()
        });
        let got = if press {
            common::press(&folder, &[], "add", json!({"title": "second"}))
        } else {
            prepare(&folder, &[])
        };
        unhooked();
        let titles = state(&got)["todos"].as_array().unwrap().len();
        assert_eq!(titles, if press { 2 } else { 1 });
    }
}

#[test]
fn a_full_disk_refuses_the_tables_and_an_action_and_keeps_nothing() {
    // SQLite says the same for a full disk as for a file that may not grow.
    let full = |pages| Hook {
        pragmas: format!("PRAGMA max_page_count = {pages}"),
        ..Hook::default()
    };
    let tables = large_tables();
    let (_dir, empty) = folder();
    hooked(full(5));
    let got = prepare(&empty, &[("tables.sql", &tables)]);
    unhooked();
    assert_eq!(
        error(&got),
        ("refused", "database or disk is full. Nothing was changed.")
    );
    assert!(rows(&empty, "select * from sqlite_schema").is_empty());

    let (_dir, small) = folder();
    db(&small, TABLES);
    hooked(full(20));
    let got = common::press(&small, &[("actions.sql", BULK)], "bulk", json!({}));
    unhooked();
    assert_eq!(
        error(&got),
        ("refused", "database or disk is full. Nothing was changed.")
    );
    assert_eq!(counted(&small), json!([[0, null]]));
    assert_eq!(names(&small), ["app.db"]);
}

const DUE: (&str, &str) = (
    "changes/001-due.sql",
    "alter table todo add column due text;",
);

#[test]
fn a_full_disk_fails_a_change_and_keeps_nothing_of_it() {
    let (_dir, folder) = folder();
    db(
        &folder,
        &format!("{TABLES}insert into todo (title) values ('a')"),
    );
    let before = data(&folder);
    let grow = (
        "changes/002-grow.sql",
        "with recursive n(i) as (select 1 union all select i + 1 from n where i < 300)
         insert into todo (title) select printf('%01000d', i) from n;",
    );
    hooked(Hook {
        pragmas: "PRAGMA max_page_count = 20".to_string(),
        ..Hook::default()
    });
    let got = prepare(&folder, &[DUE, grow]);
    unhooked();
    assert_eq!(
        error(&got),
        (
            "change_failed",
            "changes/002-grow.sql, line 1: database or disk is full. Change this statement. \
             Nothing was changed."
        )
    );
    assert_eq!(data(&folder), before);
    assert_eq!(names(&folder), ["app.db"]);
}

#[test]
fn of_two_prepares_the_second_finds_the_changes_that_the_first_ran_meanwhile() {
    let (_dir, folder) = folder();
    db(&folder, TABLES);
    // Between its first look at the number and the lock, another prepare runs the change. Running
    // it again would fail.
    hooked(Hook {
        first: Some((
            folder.join("app.db"),
            format!("{}; pragma user_version = 1", DUE.1.trim_end_matches(';')),
        )),
        ..Hook::default()
    });
    let got = prepare(&folder, &[DUE]);
    unhooked();
    assert_eq!(state(&got), json!({"todos": []}));
    assert_eq!(got.core, None);
    assert_eq!(rows(&folder, "pragma user_version"), [[json!(1)]]);
}
