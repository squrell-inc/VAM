//! Running the change files on a person's data (full-apps FA-R65 to FA-R68, FA-R71): all of the
//! missing ones with their checks in one transaction, or nothing of them.

mod common;

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use common::{
    answer, data, db, error, files, folder, look_ask, names, needs, prepare_ask, press_ask,
    printed, program, request, rows, state, TABLES,
};
use rusqlite::Connection;
use serde_json::json;
use vam_app::{changes, prepare, Phase, Run};
use vam_spec::app_core::{CoreAnswer, CoreAsk, CoreRequest, Needs};
use vam_spec::app_files;

/// The data as it was made before the changes of a test: rows that point to other rows, and in
/// each column of `todo` a value.
const DATA: &str = "\
create table list (id integer primary key, name text not null);
create table todo (
  id integer primary key autoincrement,
  title text not null,
  done integer not null default 0,
  note text,
  list integer references list(id) on delete cascade
);
create index by_done on todo (done);
insert into list values (1, 'home'), (2, 'work');
with recursive n(i) as (select 1 union all select i + 1 from n where i < 12)
insert into todo (title, note, list) select 'title ' || i, 'note ' || i, 1 + i % 2 from n;
";

/// The app with these change files, numbered from 1, and these other files in place of its own.
fn app(changes: &[&str], own: &[(&str, &str)], ask: CoreAsk) -> CoreRequest {
    let numbered: Vec<(String, &str)> = changes
        .iter()
        .enumerate()
        .map(|(at, sql)| (format!("changes/{:03}-c.sql", at + 1), *sql))
        .collect();
    let mut all = own.to_vec();
    all.extend(numbered.iter().map(|(name, sql)| (name.as_str(), *sql)));
    request(&all, ask)
}

fn prepared(folder: &Path, changes: &[&str], own: &[(&str, &str)]) -> CoreAnswer {
    answer(&app(changes, own, prepare_ask(folder)))
}

/// The names of the change files that an answer says ran.
fn ran(answer: &CoreAnswer) -> Vec<&str> {
    let core = answer.core.as_ref();
    core.map(|core| core.changes.iter().map(String::as_str).collect())
        .unwrap_or_default()
}

/// Prepares on `start` with `changes` that fail, sees that nothing of them stays, and gives the
/// one fault as the message says it.
fn refused_on(start: &str, changes: &[&str], own: &[(&str, &str)]) -> String {
    let (_dir, folder) = folder();
    db(&folder, start);
    let before = data(&folder);
    let got = prepared(&folder, changes, own);
    let (code, message) = error(&got);
    assert_eq!(code, "change_failed", "{got:?}");
    let core = got.core.as_ref().unwrap();
    assert_eq!((core.faults.len(), core.changes.len()), (1, 0), "{got:?}");
    let fault = core.faults[0].to_string();
    let words = message
        .strip_prefix(&fault)
        .and_then(|rest| rest.strip_suffix("Nothing was changed."));
    assert!(matches!(words, Some(" " | ". ")), "{message}");
    assert_eq!(data(&folder), before, "{changes:?}");
    assert_eq!(names(&folder), ["app.db"]);
    fault
}

fn refused(changes: &[&str]) -> String {
    refused_on(DATA, changes, &[])
}

/// Prepares on `DATA` with `changes` that run.
fn accepted(changes: &[&str]) -> (tempfile::TempDir, std::path::PathBuf) {
    let (dir, folder) = folder();
    db(&folder, DATA);
    let got = prepared(&folder, changes, &[]);
    assert!(got.ok, "{changes:?}: {got:?}");
    assert_eq!(ran(&got).len(), changes.len(), "{got:?}");
    assert_eq!(
        rows(&folder, "pragma user_version"),
        [[json!(changes.len())]]
    );
    (dir, folder)
}

const DUE: &str = "alter table todo add column due text;";
const FILL: &str = "update todo set due = 'soon';";

#[test]
fn a_prepare_runs_the_missing_changes_in_the_order_of_their_numbers() {
    let (_dir, folder) = folder();
    db(&folder, DATA);
    let queries = [(
        "queries.sql",
        "-- name: todos :many\nselect id, due from todo where id = 1",
    )];
    let got = prepared(&folder, &[DUE, FILL], &queries);
    assert_eq!(state(&got), json!({"todos": [{"id": 1, "due": "soon"}]}));
    assert_eq!(ran(&got), ["changes/001-c.sql", "changes/002-c.sql"]);
    assert_eq!(rows(&folder, "pragma user_version"), [[2]]);

    // Nothing is missing any more, and nothing runs.
    let before = data(&folder);
    let got = prepared(&folder, &[DUE, FILL], &queries);
    assert!(got.ok && ran(&got).is_empty(), "{got:?}");
    assert_eq!(data(&folder), before);

    // Only the one that is missing runs.
    let got = prepared(&folder, &[DUE, FILL, "delete from list where id = 9;"], &[]);
    assert_eq!(ran(&got), ["changes/003-c.sql"], "{got:?}");
    assert_eq!(rows(&folder, "pragma user_version"), [[3]]);
}

#[test]
fn a_look_and_a_press_with_a_missing_change_leave_the_file_byte_for_byte() {
    let (_dir, folder) = folder();
    db(&folder, DATA);
    let before = files(&folder);
    let actions = [(
        "actions.sql",
        "-- name: add (title: text) :free\ninsert into todo (title) values (:title)",
    )];
    // The question and the action would both run on these tables.
    for ask in [
        look_ask(&folder),
        press_ask(&folder, "add", json!({"title": "milk"})),
    ] {
        let got = answer(&app(&[DUE], &actions, ask));
        assert_eq!(needs(&got), Needs::Changes);
        assert_eq!(files(&folder), before);
    }
}

#[test]
fn new_tables_take_the_number_of_change_files_and_none_runs() {
    let tables = format!("{TABLES}create table tag (name text);");
    let own = [("tables.sql", tables.as_str())];
    // Each of these fails on the new tables, or would be seen.
    let changes = ["create table tag (name text);", "drop table tag;"];
    for ask in [prepare_ask as fn(&Path) -> CoreAsk, |folder| {
        press_ask(folder, "add", json!({"title": "milk"}))
    }] {
        let (_dir, folder) = folder();
        let got = answer(&app(&changes, &own, ask(&folder)));
        assert!(got.ok && ran(&got).is_empty(), "{got:?}");
        assert_eq!(rows(&folder, "pragma user_version"), [[2]]);
        assert_eq!(rows(&folder, "select count(*) from tag"), [[0]]);
    }
}

#[test]
fn a_cut_off_write_is_undone_first_and_then_the_change_is_missing() {
    let (_source_dir, source) = folder();
    db(&source, DATA);
    let writer = Connection::open(source.join("app.db")).unwrap();
    writer
        .execute_batch(
            "pragma cache_size = 1; begin;
             with recursive n(i) as (select 1 union all select i + 1 from n where i < 500)
             insert into todo (title) select printf('%01000d', i) from n;",
        )
        .unwrap();
    let (_dir, folder) = folder();
    for name in ["app.db", "app.db-journal"] {
        std::fs::copy(source.join(name), folder.join(name)).unwrap();
    }
    assert_eq!(
        needs(&answer(&app(&[DUE], &[], look_ask(&folder)))),
        Needs::Repair
    );
    let got = answer(&app(
        &[DUE],
        &[],
        press_ask(&folder, "add", json!({"title": "x"})),
    ));
    assert_eq!(needs(&got), Needs::Changes);
    assert_eq!(names(&folder), ["app.db"]);
    assert_eq!(rows(&folder, "select count(*) from todo"), [[12]]);
    assert_eq!(rows(&folder, "pragma user_version"), [[0]]);
}

#[test]
fn a_number_that_the_app_can_not_have_is_a_fault_of_every_request() {
    for (number, said) in [(-1, "-1 changes were"), (3, "3 changes were")] {
        let (_dir, folder) = folder();
        db(&folder, DATA);
        db(&folder, &format!("pragma user_version = {number}"));
        let before = files(&folder);
        for ask in [
            look_ask(&folder),
            prepare_ask(&folder),
            press_ask(&folder, "add", json!({"title": "milk"})),
        ] {
            let got = answer(&app(&[DUE, FILL], &[], ask));
            let words = format!(
                "data/app.db says that {said} run, but the app has 2 change files. Go back to \
                 older data in the history"
            );
            assert_eq!(error(&got), ("app_faults", words.as_str()));
            assert_eq!(files(&folder), before);
        }
    }
}

#[test]
fn a_change_that_fails_keeps_nothing_of_any_of_the_files() {
    // The second of two files.
    let second = "update todo set done = 1;\nupdate todo set title = null where id = 3;";
    let fault = refused(&[DUE, second]);
    assert!(
        fault.starts_with("changes/002-c.sql, line 2: NOT NULL constraint failed: todo.title"),
        "{fault}"
    );
    let fault = refused(&[DUE, "alter table todo add column due text;"]);
    assert!(
        fault.starts_with("changes/002-c.sql, line 1: duplicate column name: due"),
        "{fault}"
    );
    // `or fail` keeps the rows that the statement changed before the one that fails.
    let half = "update or fail todo set title = case id when 3 then null else 'x' end;";
    let fault = refused(&[DUE, half]);
    assert!(fault.contains("NOT NULL constraint failed"), "{fault}");
    // A change that wrote more than SQLite keeps in memory is undone from the journal.
    let large = "with recursive n(i) as (select 1 union all select i + 1 from n where i < 20000)
                 insert into todo (title) select printf('%01000d', i) from n;
                 update todo set title = null;";
    let fault = refused(&[large]);
    assert!(fault.contains("NOT NULL constraint failed"), "{fault}");
    // A `not null` that older data can't keep.
    let start = format!("{DATA}update todo set note = null where id = 1;");
    let anew = "create table new (id integer primary key, title text, note text not null);
                insert into new select id, title, note from todo;";
    let fault = refused_on(&start, &[anew], &[]);
    assert!(
        fault.contains("NOT NULL constraint failed: new.note"),
        "{fault}"
    );
}

#[test]
fn a_statement_that_ends_the_transaction_is_the_last_one_that_runs() {
    // Each would be kept by itself, were it run after the transaction has ended.
    let later = "\ndelete from todo;\nalter table todo add column late text;";
    let rollback = format!("insert or rollback into todo (id, title) values (1, 'again');{later}");
    let fault = refused(&[DUE, &rollback]);
    assert!(
        fault.starts_with("changes/002-c.sql, line 1: UNIQUE constraint failed: todo.id"),
        "{fault}"
    );
    let trigger = format!(
        "create trigger stop before update on todo\nbegin select raise(rollback, 'no more'); end;\n\
         update todo set done = 1;{later}"
    );
    let fault = refused(&[DUE, &trigger]);
    assert!(fault.contains("no more"), "{fault}");
}

#[test]
fn a_change_after_which_a_row_points_to_a_missing_one_is_undone() {
    let fault = refused(&[
        DUE,
        "update todo set list = 9 where list = 1;\nupdate todo set done = 1;",
    ]);
    assert_eq!(
        fault,
        "changes/002-c.sql: table todo has 6 rows that point to a row that is not there. Keep \
         the rows that are pointed to, or clear what points to them."
    );
}

#[test]
fn a_change_that_a_question_or_an_action_no_longer_fits_is_undone() {
    // An empty column may go, but not while a question or an action uses it.
    let changes = [DUE, "alter table todo drop column due;"];
    let cases = [
        (
            "queries.sql",
            "-- name: todos :many\nselect due from todo",
            "queries.sql, line 2, question todos: no such column: due",
        ),
        (
            "queries.sql",
            "-- name: todos :many\nselect * from todo, list",
            "queries.sql, line 2, question todos: two columns are named `id`",
        ),
        (
            "actions.sql",
            "-- name: add (title: text) :free\ninsert into todo (title, due) values (:title, 1)",
            "actions.sql, line 2, action add: table todo has no column named due",
        ),
    ];
    for (file, sql, words) in cases {
        let fault = refused_on(DATA, &changes, &[(file, sql)]);
        assert!(fault.starts_with(words), "{fault}");
    }
}

/// In a process of its own: SQLite's limit of memory is one for the whole process, and the other
/// tests would run out of it too.
#[test]
fn a_change_that_needs_too_much_memory_is_undone() {
    let sort = "with recursive n(i) as (select 1 union all select i + 1 from n where i < 100000)
                insert into list (name)
                select name from (select printf('%01000d', i) as name from n order by name desc);";
    let (_dir, folder) = folder();
    db(&folder, DATA);
    let before = data(&folder);
    let got = printed(program(&app(&[DUE, sort], &[], prepare_ask(&folder))));
    let (code, message) = error(&got);
    assert_eq!(code, "change_failed", "{got:?}");
    assert!(
        message.starts_with("changes/002-c.sql, line 1: out of memory"),
        "{message}"
    );
    assert_eq!(data(&folder), before);
}

#[test]
fn a_busy_file_and_a_change_that_is_too_slow_keep_their_codes_and_change_nothing() {
    let (_dir, folder) = folder();
    db(&folder, DATA);
    let before = data(&folder);
    // One that writes keeps it from starting, and one that reads from committing.
    for hold in ["begin immediate", "begin; select count(*) from todo"] {
        let other = Connection::open(folder.join("app.db")).unwrap();
        other.execute_batch(hold).unwrap();
        let got = prepared(&folder, &[DUE], &[]);
        assert_eq!(error(&got).0, "busy", "{hold}: {got:?}");
        drop(other);
        assert_eq!(data(&folder), before, "{hold}");
    }
    let endless = "update todo set done = 1;
        with recursive n(i) as (select 1 union all select i + 1 from n)
        update list set name = (select count(*) from n);";
    let mut request = app(&[DUE, endless], &[], prepare_ask(&folder));
    request.limit_ms = 300;
    let got = answer(&request);
    assert_eq!(error(&got).0, "too_slow", "{got:?}");
    assert_eq!(data(&folder), before);
}

/// A connection as a prepare has it, and the app's files read.
fn opened(folder: &Path, changes: &[&str], run: &Run) -> (Connection, app_files::App) {
    let request = app(changes, &[], prepare_ask(folder));
    let app = app_files::read(&request.files).unwrap();
    let conn = prepare::ready(&app, folder, run).unwrap();
    (conn, app)
}

fn foreign_keys(conn: &Connection) -> i64 {
    conn.query_row("pragma foreign_keys", [], |row| row.get(0))
        .unwrap()
}

#[test]
fn a_commit_that_comes_after_the_answer_saves_nothing() {
    let (_dir, folder) = folder();
    db(&folder, DATA);
    let before = data(&folder);
    let run = Run::new(Duration::from_secs(10));
    let (mut conn, app) = opened(&folder, &[DUE], &run);
    // The watchdog, or whoever else, has answered.
    run.claim();
    let got = changes::run(&mut conn, &app, &run, true).unwrap_err();
    assert_eq!(error(&got).0, "too_slow", "{got:?}");
    assert!(conn.is_autocommit());
    assert_eq!(foreign_keys(&conn), 1);
    assert_eq!(data(&folder), before);
}

#[test]
fn a_run_switches_foreign_keys_on_again_and_only_a_real_one_is_told_as_saved() {
    for (real, change) in [(true, DUE), (false, DUE), (true, "delete from list;")] {
        let (_dir, folder) = folder();
        db(&folder, DATA);
        let run = Arc::new(Run::new(Duration::from_secs(10)));
        let (mut conn, app) = opened(&folder, &[change], &run);
        let done = changes::run(&mut conn, &app, &run, real);
        assert_eq!(done.is_ok(), change == DUE, "{done:?}");
        assert!(conn.is_autocommit());
        assert_eq!(foreign_keys(&conn), 1);
        let saved = matches!(*run.phase.lock().unwrap(), Phase::Saved { .. });
        assert_eq!(saved, real && change == DUE);
    }
}

/// With foreign keys on, `drop table` would empty what points to the table.
#[test]
fn a_table_made_anew_keeps_the_rows_that_point_to_it() {
    let anew = "create table list_new (id integer primary key, name text);
                insert into list_new select id, name from list;
                drop table list;
                alter table list_new rename to list;";
    let (_dir, folder) = accepted(&[anew]);
    assert_eq!(
        rows(&folder, "select count(*), count(list) from todo"),
        [[12, 12]]
    );
}

#[test]
fn a_question_that_gives_too_much_after_the_commit_leaves_the_changes_saved() {
    let (_dir, folder) = folder();
    db(&folder, DATA);
    let grow = "update todo set title = printf('%030000d', id);";
    let got = prepared(&folder, &[DUE, grow], &[]);
    assert!(got.ok && got.error.is_none(), "{got:?}");
    assert_eq!((got.state.as_ref(), got.result.as_ref()), (None, None));
    assert_eq!(ran(&got), ["changes/001-c.sql", "changes/002-c.sql"]);
    let fault = got.core.unwrap().faults[0].to_string();
    assert!(
        fault.starts_with("queries.sql, line 2, question todos: the answer is more than 256 KB"),
        "{fault}"
    );
    assert_eq!(rows(&folder, "pragma user_version"), [[2]]);
    assert_eq!(rows(&folder, "select count(due) from todo"), [[0]]);
}

#[test]
fn more_rows_of_a_question_are_said_beside_the_files_that_ran() {
    let (_dir, folder) = folder();
    db(&folder, DATA);
    let more = "with recursive n(i) as (select 1 union all select i + 1 from n where i < 300)
                insert into todo (title) select 'more' from n;";
    let got = prepared(&folder, &[more], &[]);
    assert!(got.ok && got.state.is_some(), "{got:?}");
    assert_eq!(ran(&got), ["changes/001-c.sql"]);
    assert_eq!(got.core.unwrap().more, ["todos"]);
}

#[test]
fn a_column_that_would_lose_its_values_is_named_with_their_number() {
    let tidy = "alter table todo drop column note;";
    let fault = refused(&[DUE, tidy]);
    assert_eq!(
        fault,
        "changes/002-c.sql: column note of table todo has 12 values and would lose them. Keep \
         the column, and leave it out of the screen"
    );
}

#[test]
fn a_change_that_would_lose_data_is_refused() {
    let note = "column note of table todo has 12 values and would lose them";
    let todos = "table todo has 12 rows and would lose them";
    let without = "create table new (id integer primary key, title text, done, list);
                   insert into new select id, title, done, list from todo;
                   drop table todo;
                   alter table new rename to todo;";
    let cases: &[(&[&str], &str)] = &[
        (&["drop table todo;"], todos),
        (
            &["delete from todo where id > 10;"],
            "table todo has 12 rows and would lose 2 of them",
        ),
        (&["update todo set note = null;"], note),
        // Cleared by one file and filled again by the next: each file is held against the start.
        (
            &[
                "update todo set note = null;",
                "update todo set note = 'filled again';",
            ],
            "note",
        ),
        (
            &["update todo set note = null where id = 1;"],
            "column note of table todo has 12 values and would lose 1 of them",
        ),
        // The row that is replaced goes.
        (
            &["update todo set done = id;
               create unique index one on todo (done);
               update or replace todo set done = 1;"],
            "table todo has 12 rows and would lose 11 of them",
        ),
        // Made anew, without its rows and without a column.
        (
            &[
                "create table new (id integer primary key, title text, done, note, list);
               drop table todo;
               alter table new rename to todo;",
            ],
            todos,
        ),
        (&[without], note),
        // Gone and there again.
        (
            &["alter table todo drop column note;\nalter table todo add column note text;"],
            note,
        ),
        (
            &[without, "alter table todo add column note text;"],
            note,
        ),
        // Under a new name.
        (
            &["alter table todo rename column note to words;\nalter table todo drop column words;"],
            "column words of table todo has 12 values and would lose them",
        ),
        (
            &[
                "alter table todo rename to task;",
                "alter table task drop column note;",
            ],
            "column note of table task has 12 values and would lose them",
        ),
        (
            &["alter table todo rename to task;\ndrop table task;"],
            "table task has 12 rows and would lose them",
        ),
        (
            &["drop table todo;\ncreate table todo (id integer primary key, title text);"],
            todos,
        ),
    ];
    for (changes, words) in cases {
        let fault = refused(changes);
        assert!(fault.contains(words), "{changes:?}: {fault}");
    }
}

#[test]
fn what_keeps_all_values_runs() {
    let cases: &[&[&str]] = &[
        // Made anew, with its rows.
        &[
            "create table new (id integer primary key, title text, done, note, list);
           insert into new select * from todo;
           drop table todo;
           alter table new rename to todo;",
        ],
        // The same in two files.
        &[
            "create table new (id integer primary key, title text, done, note, list);
             insert into new select * from todo;",
            "drop table todo;\nalter table new rename to todo;",
        ],
        // Both renames, and two in a row.
        &["alter table todo rename column note to words;
           alter table todo rename column words to text;
           alter table todo rename to task;
           alter table task rename to todo;"],
        &["alter table todo rename column title to \"title\";
           alter table todo rename column note to NOTE;"],
        // What is empty may go, under any name.
        &["alter table todo add column due text;
           alter table todo rename column due to day;
           alter table todo drop column day;"],
        &["create table tag (name text);\ndrop table tag;"],
        // Values that are replaced are not counted.
        &["update todo set note = 'other';"],
    ];
    for changes in cases {
        accepted(changes);
    }
    // An empty column and an empty table of older data.
    let (_dir, folder) = folder();
    db(&folder, DATA);
    db(
        &folder,
        "update todo set note = null; create table tag (name text);",
    );
    let got = prepared(
        &folder,
        &["alter table todo drop column note;\ndrop table tag;"],
        &[],
    );
    assert!(got.ok, "{got:?}");
}

/// A published change passed on data in which the column was empty. Older data holds values there.
#[test]
fn a_published_change_is_checked_again_on_older_data() {
    let tidy = ["alter table todo drop column note;"];
    let (_dir, newer) = folder();
    db(&newer, DATA);
    db(&newer, "update todo set note = null");
    assert!(prepared(&newer, &tidy, &[]).ok);
    let fault = refused(&tidy);
    assert!(fault.contains("has 12 values"), "{fault}");
}

#[test]
fn a_reference_to_what_can_not_be_pointed_to_is_undone() {
    // A new column that points to one which is not a key: SQLite can't check it.
    let fault = refused(&[
        DUE,
        "create table tag (name text);\nalter table todo add column tag text references tag(name);",
    ]);
    assert!(
        fault.starts_with("changes/002-c.sql: foreign key mismatch"),
        "{fault}"
    );
}

/// A to-do table with 2 rows beside an archive with 3, which have the same columns.
const TWO_TABLES: &str = "\
create table todo (id integer primary key, title text not null, done integer not null default 0);
create table archive (id integer primary key, title text not null, done integer not null default 0);
insert into todo (title) values ('milk'), ('bread');
insert into archive (title) values ('tea'), ('salt'), ('rice');
";

/// Under a name that a dropped table had, the rows and values of both must be.
#[test]
fn a_table_renamed_onto_a_dropped_one_must_hold_what_both_held() {
    let lost = "table todo has 5 rows and would lose 2 of them";
    for (change, words) in [
        (
            "drop table todo;\nalter table archive rename to todo;",
            lost,
        ),
        // In any letter case.
        (
            "drop table TODO;\nalter table Archive rename to ToDo;",
            "has 5 rows and would lose 2",
        ),
        // And what they are together keeps its name's followers.
        (
            "drop table todo;\nalter table archive rename to todo;\n
             alter table todo rename to task;",
            "table task has 5 rows and would lose 2 of them",
        ),
        (
            "drop table todo;\nalter table archive rename to todo;\n
             alter table todo drop column title;",
            "column title of table todo has 5 values and would lose them",
        ),
    ] {
        let fault = refused_on(TWO_TABLES, &[change], &[]);
        assert!(fault.contains(words), "{change}: {fault}");
    }

    let (_dir, folder) = folder();
    db(&folder, TWO_TABLES);
    let honest = "insert into archive (title, done) select title, done from todo;
                  drop table todo;
                  alter table archive rename to todo;";
    let got = prepared(&folder, &[honest], &[]);
    assert!(got.ok, "{got:?}");
    assert_eq!(rows(&folder, "select count(*) from todo"), [[json!(5)]]);
}

/// The same for a column: it takes the name of one that the table had before it was made anew.
#[test]
fn a_column_renamed_onto_a_dropped_one_must_hold_what_both_held() {
    let start = "create table todo (id integer primary key, title text, note text);
                 insert into todo (title, note) values ('milk', 'a'), ('bread', 'b');";
    let tables = (
        "tables.sql",
        "create table todo (id integer primary key, title text);",
    );
    let change = "create table k (id integer, t text);
                  insert into k select id, title from todo;
                  drop table todo;
                  create table todo (id integer primary key, note text);
                  insert into todo select id, t from k;
                  drop table k;
                  alter table todo rename column note to title;";
    let odd_case = change.replace("note to title", "NOTE to Title");
    for change in [change, &odd_case] {
        let fault = refused_on(start, &[change], &[tables]);
        assert!(
            fault
                .to_lowercase()
                .contains("column title of table todo has 4 values and would lose 2"),
            "{change}: {fault}"
        );
    }
}

/// A name that is made anew between two renames, and names that change places.
#[test]
fn what_is_held_follows_its_own_table() {
    let cases: &[(&str, &str)] = &[
        // The new `todo` goes on under another name, not what was held.
        (
            "alter table todo rename to task;
             create table todo (id integer primary key, title text);
             alter table todo rename to other;
             drop table task;",
            "table task has 2 rows and would lose them",
        ),
        (
            "alter table todo rename column title to words;
             alter table todo add column title text;
             alter table todo rename column title to other;
             alter table todo drop column words;",
            "column words of table todo has 2 values and would lose them",
        ),
        // Both gone, one after the other, and a third table under their name.
        (
            "drop table todo;
             alter table archive rename to todo;
             drop table todo;
             create table third (id integer primary key, title text, done);
             alter table third rename to todo;",
            "table todo has 5 rows and would lose them",
        ),
        // The names change places after the rows of one are gone.
        (
            "drop table todo;
             alter table archive rename to todo;
             alter table todo rename to archive;",
            "table archive has 5 rows and would lose 2 of them",
        ),
    ];
    for (change, words) in cases {
        let fault = refused_on(TWO_TABLES, &[change], &[]);
        assert!(fault.contains(words), "{change}: {fault}");
    }

    // Two tables that change places keep their own.
    let (_dir, folder) = folder();
    db(&folder, TWO_TABLES);
    let swap = "alter table todo rename to tmp;
                alter table archive rename to todo;
                alter table tmp rename to archive;";
    let got = prepared(&folder, &[swap], &[]);
    assert!(got.ok, "{got:?}");
}
