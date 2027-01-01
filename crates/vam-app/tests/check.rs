//! A check (full-apps FA-R7): what SQLite says about an app before it has data.

mod common;

use std::io::Write;
use std::process::{Command, Stdio};
use std::time::Duration;

use common::{answer, faults, request, TABLES};
use rusqlite::Connection;
use serde_json::{json, Value};
use vam_app::check;
use vam_app::compare::differences;
use vam_spec::app_core::{CoreAnswer, CoreAsk, OldTables, TRIED_NAMES_ONLY};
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
            let run = vam_app::Run::new(Duration::from_secs(10));
            let Ok(Err(failed)) = check::check(&app, None, &run) else {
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

/// A check of an app that is published again: `old` are the published tables, `published` how
/// many change files that version has, `changes` all change files now, and `new` the new tables.
fn republished(old: &str, published: u32, changes: &[&str], new: &str) -> CoreAnswer {
    let names: Vec<String> = (1..=changes.len())
        .map(|i| format!("changes/{i:03}-c.sql"))
        .collect();
    let mut files = vec![
        ("tables.sql", new),
        ("queries.sql", "-- name: q :many\nselect 1 as a;"),
        ("actions.sql", "-- name: none :free\nselect 1;"),
    ];
    files.extend(
        names
            .iter()
            .map(String::as_str)
            .zip(changes.iter().copied()),
    );
    let old = Some(OldTables {
        tables: old.to_string(),
        changes: published,
    });
    answer(&request(&files, CoreAsk::Check { old }))
}

const OLD: &str = "create table todo (id integer primary key, title text, done integer);";

/// The old tables, the change files, and new tables that are the same as what they give.
#[test]
fn old_tables_and_change_files_that_give_the_new_tables_pass() {
    let cases: &[(&str, &[&str], &str)] = &[
        // A new column, also before a table's own check.
        (
            OLD,
            &["alter table todo add column due text;"],
            "create table todo (id integer primary key, title text, done integer, due text);",
        ),
        (
            "create table t (a, b, check (a < b));",
            &["alter table t add column c default 'x';"],
            "create table t (a, b, c default 'x', check (a < b));",
        ),
        // Renames, with what names them.
        (
            "create table todo (id integer primary key, title text);
             create index by_title on todo (title);
             create view v as select title from todo;
             create table n (todo integer references todo);",
            &["alter table todo rename to task;
               alter table task rename column title to name;"],
            "create table task (id integer primary key, name text);
             create index by_title on task (name);
             create view v as select name from task;
             create table n (todo integer references task);",
        ),
        // A dropped column.
        (
            OLD,
            &["alter table todo drop column done;"],
            "create table todo (id integer primary key, title text);",
        ),
        // Constraints.
        (
            "create table t (a, b constraint low check (b < 9), c not null);",
            &["alter table t drop constraint low;
               alter table t alter column a set not null;
               alter table t alter column c drop not null;
               alter table t add check (a <> 'x');"],
            "create table t (a not null, b, c, check (a <> 'x'));",
        ),
        // A table made anew while others point to it, with its view made again.
        (
            "create table list (id integer primary key, name text);
             create table item (list integer references list on delete cascade);
             create view names as select name from list;",
            &[
                "drop view names;
               create table list_new (id integer primary key, name text not null);
               insert into list_new select id, name from list;
               drop table list;
               alter table list_new rename to list;
               create view names as select name from list;",
            ],
            "create table list (id integer primary key, name text not null);
             create table item (list integer references list on delete cascade);
             create view names as select name from list;",
        ),
        // Comments, spaces, quotes around names, the case of words and the order of the tables.
        (
            "CREATE TABLE Todo (Id INTEGER, \"title\" TEXT, s DEFAULT \"Open\"); create table b (x);",
            &[],
            "create table if not exists b(x);
             -- the list
             create table [todo] (`id` integer, /* its name */ title   text, s default 'Open');",
        ),
        // Rows alone change no table.
        (
            OLD,
            &["insert into todo (title) values ('a'); update todo set done = 1;"],
            OLD,
        ),
    ];
    for (old, changes, new) in cases {
        let got = republished(old, 0, changes, new);
        assert!(got.ok, "{new}: {got:?}");
    }
}

/// What the change files forgot, or did otherwise, is named with both sides.
#[test]
fn a_difference_between_the_new_tables_and_the_changes_is_a_fault() {
    let column = "alter table todo add column due text;";
    let due = "create table todo (id integer primary key, title text, done integer, due text";
    let cases: &[(&str, &str, String, &str)] = &[
        (
            OLD,
            column,
            format!("{due} check (due <> ''));"),
            "table todo is not the same: tables.sql has `... , due text check (due <> ...`",
        ),
        (
            OLD,
            column,
            format!("{due} collate nocase);"),
            "tables.sql has `... , due text collate nocase)`, and the change files give `... , due text)`",
        ),
        (
            OLD,
            column,
            format!("{due}); create index by_due on todo (due);"),
            "index by_due is in tables.sql, and the change files don't make it",
        ),
        (
            OLD,
            "create table todo_old (x);",
            OLD.to_string(),
            "table todo_old is left by the change files, and is not in tables.sql",
        ),
        (
            OLD,
            "alter table todo add column n int;",
            "create table todo (id integer primary key, title text, done integer, n integer);"
                .to_string(),
            "tables.sql has `... integer, n integer)`, and the change files give `... integer, n int)`",
        ),
        (
            "create table t (s default \"Open\");",
            "",
            "create table t (s default \"open\");".to_string(),
            "tables.sql has `... (s default \"open\")`",
        ),
        (
            "create table t (s check (s in ('a')));",
            "",
            "create table t (s check (s in ('A')));".to_string(),
            "tables.sql has `... s in ('A')",
        ),
        (
            "create table t (a); create view v as select a from t;",
            "",
            "create table t (a); create view v as select a from t where a = 1;".to_string(),
            "view v is not the same",
        ),
        (
            "create table t (a); create trigger g after insert on t begin delete from t; end;",
            "",
            "create table t (a); create trigger g after delete on t begin delete from t; end;"
                .to_string(),
            "trigger g is not the same",
        ),
        (
            OLD,
            "",
            "create table todo (id integer primary key, title text);".to_string(),
            "Make both the same, with a new file in changes/ or in tables.sql.",
        ),
    ];
    for (old, change, new, words) in cases {
        let changes: &[&str] = if change.is_empty() { &[] } else { &[change] };
        let got = faults(&republished(old, 0, changes, new));
        assert_eq!(got.len(), 1, "{new}: {got:?}");
        assert!(got[0].starts_with("tables.sql: "), "{}", got[0]);
        assert!(got[0].contains(words), "{}", got[0]);
    }
}

#[test]
fn a_column_in_the_middle_is_told_to_move_to_the_end() {
    let changes = &["alter table todo add column due text;"];
    for new in [
        "create table todo (id integer primary key, due text, title text, done integer);",
        "create table todo (due text, id integer primary key, title text, done integer);",
    ] {
        let got = faults(&republished(OLD, 0, changes, new));
        assert_eq!(got.len(), 1, "{got:?}");
        assert!(
            got[0].ends_with(
                " move `due` to the end of table todo in tables.sql: \
                 a new column always comes last"
            ),
            "{}",
            got[0]
        );
    }
    // Not when more than the place differs.
    let new = "create table todo (id integer primary key, due int, title text, done integer);";
    let got = faults(&republished(OLD, 0, changes, new));
    assert!(got[0].ends_with("or in tables.sql."), "{}", got[0]);
}

#[test]
fn a_check_runs_only_the_change_files_that_are_not_published() {
    let new = "create table todo (id integer primary key, title text, done integer, a, b);";
    let old = "create table todo (id integer primary key, title text, done integer, a);";
    let changes = &[
        "alter table todo add column a;",
        "alter table todo add column b;",
    ];
    let got = republished(old, 1, changes, new);
    assert!(got.ok, "{got:?}");
    // Without a published version nothing runs and nothing is compared.
    let files = [("changes/001-c.sql", "drop table nope;")];
    let got = check(&files);
    assert!(got.ok, "{got:?}");
}

#[test]
fn a_change_that_fails_is_a_fault_with_its_line_and_nothing_after_it_is_said() {
    let changes = &[
        "alter table todo add column a;\nalter table nope add column b;\nalter table nope2 add c;",
        "alter table todo add column d;",
    ];
    let got = faults(&republished(OLD, 0, changes, OLD));
    assert_eq!(
        got,
        ["changes/001-c.sql, line 2: no such table: nope. \
          Use a table that is there when this statement runs."]
        .map(str::to_string)
        .to_vec(),
    );
    for (change, words) in [
        (
            "\ndelete from sqlite_sequence;",
            "changes/001-c.sql, line 2: ",
        ),
        (
            "create table n (a integer primary key autoincrement);\n\
             insert into sqlite_sequence values ('n', 9);",
            "changes/001-c.sql, line 2: a change file can't insert into `sqlite_sequence`",
        ),
        (
            "alter table todo add column x check (load_extension(title) is null);",
            "changes/001-c.sql, line 1: error in table todo after add column: \
             unsafe use of load_extension()",
        ),
    ] {
        let got = faults(&republished(OLD, 0, &[change], OLD));
        assert_eq!(got.len(), 1, "{change}: {got:?}");
        assert!(got[0].starts_with(words), "{change}: {}", got[0]);
    }
}

/// With foreign keys on, the old table could not be dropped while rows point to it.
#[test]
fn a_check_runs_the_changes_with_foreign_keys_off() {
    let tables = "create table list (id integer primary key);
                  create table item (list integer references list);";
    let changes = &["insert into list values (1);
        insert into item values (1);
        create table list_new (id integer primary key);
        insert into list_new select id from list;
        drop table list;
        alter table list_new rename to list;"];
    let got = republished(tables, 0, changes, tables);
    assert!(got.ok, "{got:?}");
}

#[test]
fn a_fault_of_a_change_is_listed_beside_those_of_the_questions() {
    let files = [
        ("changes/001-c.sql", "alter table todo add column a;"),
        ("queries.sql", "-- name: q :many\nselect nope from todo;"),
    ];
    let old = Some(OldTables {
        tables: TABLES.to_string(),
        changes: 0,
    });
    let got = faults(&answer(&request(&files, CoreAsk::Check { old })));
    let starts: Vec<&str> = got.iter().map(|f| f.split(':').next().unwrap()).collect();
    assert_eq!(starts, ["queries.sql, line 2, question q", "tables.sql"]);
}

/// What SQLite itself reads as a text after `default`, the comparison reads as one too.
#[test]
fn the_case_counts_in_the_defaults_that_sqlite_reads_as_a_text() {
    let tables = |written: &str| {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(&format!(
            "create table p (id integer primary key); create table t (i integer, s {written});"
        ))
        .unwrap();
        conn
    };
    // What SQLite puts into a new row.
    let value = |written: &str| -> String {
        let conn = tables(written);
        conn.execute_batch("insert into t (i) values (1)").unwrap();
        conn.query_row("select typeof(s) || ' ' || quote(s) from t", [], |row| {
            row.get(0)
        })
        .unwrap()
    };
    let same = |one: &str, other: &str| {
        differences(&tables(one), &tables(other))
            .unwrap()
            .is_empty()
    };

    // Each word stands in the new row as it is written.
    for (written, word) in [
        ("default Open", "Open"),
        ("default [Open]", "Open"),
        ("default `Open`", "Open"),
        ("default \"Open\"", "Open"),
        ("default /* a */ Key", "Key"),
        ("default \"Null\"", "Null"),
        ("default [True]", "True"),
    ] {
        assert_eq!(value(written), format!("text '{word}'"), "{written}");
        assert!(!same(written, &written.to_lowercase()), "{written}");
        assert!(same(written, written), "{written}");
    }
    // These are SQLite's own, so their case does not count.
    for written in [
        "default NULL",
        "default TRUE",
        "default False",
        "default CURRENT_DATE",
        "default Current_Time",
        "default CURRENT_TIMESTAMP",
        "default X'12'",
        "default 0X1F",
        "default 1E5",
    ] {
        let got = value(written);
        assert!(!got.to_lowercase().contains("'current"), "{written}: {got}");
        assert!(same(written, &written.to_lowercase()), "{written}");
    }
    // Here `default` is what a foreign key does, and the next word is another rule.
    for written in [
        "references p on delete set default NOT NULL",
        "references p on update set default DEFERRABLE INITIALLY DEFERRED",
    ] {
        assert!(same(written, &written.to_lowercase()), "{written}");
    }
}

/// FA-R322: what a publish fills the HTML parts with: the empty tables, then the first 20 rows.
#[test]
fn an_app_with_an_html_part_gets_the_data_of_its_questions() {
    let part = (
        "parts/list.html",
        "<!-- Rows(rows) -->\n<p>{{ rows|length }}</p>\n",
    );
    let queries = (
        "queries.sql",
        "-- name: todos :many\nselect title from todo order by id;\n\
         -- name: left :one\nselect count(*) as n from todo;\n",
    );
    let many: Vec<String> = (0..30)
        .map(|i| format!("insert into todo (title) values ('t{i}');"))
        .collect();
    let many = many.join("\n");
    let got = check(&[part, queries, ("sample.sql", &many)]);
    assert!(got.ok, "{got:?}");
    let tried = &got.core.as_ref().unwrap().tried;
    assert_eq!(tried.len(), 2, "{tried:?}");
    assert_eq!(tried[0]["todos"], json!([]));
    assert_eq!(tried[0]["left"], json!({"n": 0}));
    assert_eq!(tried[1]["todos"].as_array().unwrap().len(), 20);
    assert_eq!(tried[1]["left"], json!({"n": 30}));

    let without = check(&[queries]);
    assert!(without.core.as_ref().unwrap().tried.is_empty());

    // Rows beyond the first 20 take no room, and long rows are kept as far as they fit.
    for (length, least, most) in [(600, 20, 20), (10_000, 3, 5)] {
        let many = format!(
            "with recursive n(i) as (select 1 union all select i + 1 from n where i < 100) \
             insert into todo (title) select printf('%.{length}c', 'x') from n;\n"
        );
        let got = check(&[part, queries, ("sample.sql", &many)]);
        assert!(got.ok, "{got:?}");
        let tried = &got.core.as_ref().unwrap().tried;
        let kept = tried[1]["todos"].as_array().unwrap().len();
        assert!((least..=most).contains(&kept), "{length}: {kept}");
    }
}

/// FA-R322: a record's question finds no row with the stand-in for its `id`, so it is tried once
/// more with a row made from its columns, and a misspelled hole has a name to miss.
#[test]
fn a_question_that_finds_no_row_is_tried_with_one_made_from_its_columns() {
    let files = [
        (
            "app.blocks",
            "root = Page(\"T\", [Nav([person]), screen])\n",
        ),
        (
            "screens/person.blocks",
            "route person(id: integer) \"Person\"\nscreen = Column([One(data.one)])\n",
        ),
        ("parts/one.html", "<!-- One(r) -->\n<p>{{ r.titel }}</p>\n"),
        (
            "queries.sql",
            "-- name: one :one\nselect title, done from todo where id = :id;\n",
        ),
        (
            "sample.sql",
            "insert into todo (id, title) values (7, 'x');\n",
        ),
    ];
    let got = check(&files);
    assert!(got.ok, "{got:?}");
    let tried = &got.core.as_ref().unwrap().tried;
    assert_eq!(tried.len(), 3, "{tried:?}");
    assert_eq!(tried[0]["one"], Value::Null);
    assert_eq!(tried[1]["one"], Value::Null);
    let made = tried[2]["one"].as_object().unwrap();
    // The order of the keys depends on serde_json's features, which differ between builds.
    let mut names: Vec<_> = made.keys().collect();
    names.sort();
    assert_eq!(names, ["done", "title"]);
    assert!(made.values().all(|v| !v.is_null()), "{made:?}");
    assert!(tried[2].contains_key(TRIED_NAMES_ONLY));
}
