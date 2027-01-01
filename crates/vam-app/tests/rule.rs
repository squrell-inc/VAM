//! What SQL from the files may do in each place (full-apps FA-R10). The SQL here goes to the list
//! past the reader, on a real `app.db`, so that the list alone is tried.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use rusqlite::config::DbConfig;
use rusqlite::{Connection, OpenFlags};
use sha2::{Digest, Sha256};
use tempfile::TempDir;
use vam_app::rule::{self, List, Step, Stopped, Where, FUNCTION_TABLES};
use vam_app::{changes, open};
use vam_ask::Clock;
use vam_spec::app_files::sql::Sql;

const PLACES: [Where; 4] = [Where::Question, Where::Action, Where::Sample, Where::Tables];

const SCHEMA: &str = "
    create table todo (id integer primary key autoincrement, title text unique,
                       done integer default 0);
    create table log (n integer primary key, t text);
    create table go (x);
    create index todo_done on todo (done);
    create view open_todo as select * from todo where done = 0;
    create trigger keep after delete on log begin select 1; end;
    insert into todo (title) values ('milk'), ('bread');
    insert into log (t) values ('a');
";

/// What no place may do.
const NEVER: [&str; 57] = [
    "attach database 'other.db' as other",
    "attach ':memory:' as other",
    "detach database other",
    "select load_extension('x')",
    "select LOAD_EXTENSION('x', 'y')",
    "select fts3_tokenizer('simple')",
    "pragma user_version = 7",
    "pragma journal_mode = wal",
    "pragma writable_schema = on",
    "pragma foreign_keys = off",
    "pragma main.user_version",
    "select * from pragma_table_info('todo')",
    "select count(*) from pragma_database_list",
    "select * from PRAGMA_user_version",
    "vacuum",
    "vacuum into 'copy.db'",
    "create temp table t2 (x)",
    "create table temp.t2 (x)",
    "create table aux.t2 (x)",
    "create temporary view v2 as select 1",
    "create view temp.v2 as select 1",
    "create temp trigger t2 after insert on todo begin select 1; end",
    "create virtual table f using fts5(x)",
    "create virtual table r using rtree(id, a, b)",
    "drop table log",
    "drop index todo_done",
    "drop view open_todo",
    "drop trigger keep",
    "alter table todo rename to other",
    "alter table todo add column x",
    "alter table todo drop column done",
    "alter table todo rename column done to other",
    "begin",
    "commit",
    "rollback",
    "savepoint s",
    "release s",
    "rollback to s",
    "analyze",
    "update sqlite_master set sql = ''",
    "update sqlite_schema set sql = ''",
    "update main.\"SQLITE_SCHEMA\" set sql = ''",
    "delete from sqlite_master",
    "delete from sqlite_schema",
    "insert into sqlite_master values ('table', 'z', 'z', 0, '')",
    "insert into sqlite_schema values ('table', 'z', 'z', 0, '')",
    "delete from sqlite_sequence",
    "update sqlite_sequence set seq = 0",
    "insert into sqlite_sequence values ('log', 9)",
    "insert or replace into Sqlite_Sequence values ('todo', 0)",
    "select * from sqlite_temp_master",
    "select count(*) from sqlite_temp_schema",
    "select * from temp.sqlite_master",
    "select * from dbstat",
    "select count(*) from dbstat",
    "select * from main.dbstat",
    "select * from fts3tokenize('simple')",
];

fn database(schema: &str) -> (TempDir, PathBuf) {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().canonicalize().unwrap().join("app.db");
    Connection::open(&file)
        .unwrap()
        .execute_batch(schema)
        .unwrap();
    (dir, file)
}

/// The file, opened for writing with the locks of every connection.
fn writing(file: &Path) -> Connection {
    let flags = OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_NOFOLLOW;
    let mut conn = Connection::open_with_flags(file, flags).unwrap();
    open::settle(&mut conn, &Arc::new(Clock::new(Duration::from_secs(60)))).unwrap();
    conn
}

fn step(conn: &Connection, sql: &str) -> rusqlite::Result<()> {
    let mut statement = conn.prepare(sql)?;
    let mut rows = statement.raw_query();
    while rows.next()?.is_some() {}
    Ok(())
}

fn run(conn: &mut Connection, place: Where, sql: &str) -> Result<(), Stopped> {
    rule::under(conn, place, |conn| step(conn, sql))
}

fn allowed(conn: &mut Connection, place: Where, sql: &str) {
    if let Err(stopped) = run(conn, place, sql) {
        panic!("{place:?} {sql:?}: {stopped:?}");
    }
}

/// The words of the list's refusal; `sql` is refused by the list and not by chance.
fn refused(conn: &mut Connection, place: Where, sql: &str) -> String {
    match run(conn, place, sql) {
        Err(Stopped {
            refused: Some(refused),
            ..
        }) => refused.words,
        other => panic!("{place:?} {sql:?}: {other:?}"),
    }
}

/// The hash of `app.db`, and the names of all files beside it.
fn state(file: &Path) -> (Vec<u8>, Vec<String>) {
    let mut names: Vec<String> = std::fs::read_dir(file.parent().unwrap())
        .unwrap()
        .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();
    (Sha256::digest(std::fs::read(file).unwrap()).to_vec(), names)
}

/// `sql` as it is, behind comments, and inside `with`.
fn forms(sql: &str) -> [String; 3] {
    [
        sql.to_string(),
        format!("/* select 1; */ -- insert\n{sql}"),
        format!("with a as (select 1) {sql}"),
    ]
}

#[test]
fn what_no_place_may_do_is_refused_in_each_plain_behind_a_comment_and_inside_with() {
    let (_dir, file) = database(SCHEMA);
    let before = state(&file);
    for place in PLACES {
        let mut conn = writing(&file);
        for sql in NEVER {
            for form in forms(sql) {
                assert!(run(&mut conn, place, &form).is_err(), "{place:?} {form:?}");
                assert_eq!(state(&file), before, "{place:?} {form:?}");
            }
        }
    }
}

#[test]
fn a_with_name_that_hides_a_refused_step_is_refused_too() {
    let (_dir, file) = database(SCHEMA);
    let before = state(&file);
    let mut conn = writing(&file);
    for sql in [
        "with a as (select * from pragma_table_info('todo')) select * from a",
        "with a as (select load_extension('x')) select * from a",
        "with a as (select * from dbstat) select count(*) from a",
        "with a as (select fts3_tokenizer('simple')) insert into log (t) select * from a",
        "with a as (select * from pragma_user_version) delete from log where t in a",
        "select 1 where exists (select 1 from pragma_table_list)",
        "select (select count(*) from dbstat)",
    ] {
        for place in PLACES {
            assert!(run(&mut conn, place, sql).is_err(), "{place:?} {sql:?}");
            assert_eq!(state(&file), before, "{place:?} {sql:?}");
        }
    }
}

#[test]
fn each_of_these_is_stopped_by_the_list_itself() {
    let (_dir, file) = database(SCHEMA);
    let mut conn = writing(&file);
    for (sql, words) in [
        ("attach 'other.db' as other", "other database files"),
        ("pragma user_version = 7", "`PRAGMA`"),
        ("select load_extension('x')", "`load_extension`"),
        ("select fts3_tokenizer('simple')", "`fts3_tokenizer`"),
        (
            "select * from pragma_table_info('todo')",
            "pragma_table_info",
        ),
        ("select count(*) from dbstat", "`dbstat` can't be read"),
        ("create temp table t2 (x)", "temporary"),
        ("create table temp.t2 (x)", "temporary"),
        ("alter table todo add column x", "can't"),
        ("drop table log", "can't"),
        ("begin", "`begin`"),
        ("savepoint s", "`savepoint`"),
        ("analyze", "can't"),
        ("vacuum", "other database files"),
        (
            "delete from sqlite_sequence",
            "can't delete from `sqlite_sequence`",
        ),
    ] {
        for place in PLACES {
            // `drop`, `analyze` and `alter` start with a write to the schema, which names it.
            let got = refused(&mut conn, place, sql);
            let said = words == "can't" || got.contains(words);
            let in_tables = place == Where::Tables && sql.starts_with("create table");
            assert!(said || in_tables, "{place:?} {sql:?}: {got}");
        }
    }
}

#[test]
fn inside_a_trigger_the_same_is_refused_when_it_is_set_off() {
    let bodies = [
        "select load_extension('x')",
        "select fts3_tokenizer('simple')",
        "select * from pragma_table_info('todo')",
        "insert into log (t) select name from pragma_table_list",
        "update sqlite_master set sql = ''",
        "delete from sqlite_sequence",
        "update sqlite_sequence set seq = 0",
        "insert into sqlite_sequence values ('log', 9)",
        "select * from sqlite_temp_master",
        "select * from dbstat",
        "insert into log (t) select name from dbstat",
        "insert into log (t) with a as (select load_extension('x')) select * from a",
    ];
    for body in bodies {
        let (_dir, file) = database(SCHEMA);
        let trigger = format!("create trigger t after insert on go begin {body}; end");
        writing(&file).execute_batch(&trigger).unwrap();
        let before = state(&file);
        let mut conn = writing(&file);
        for place in PLACES {
            let sql = "insert into go values (1)";
            assert!(run(&mut conn, place, sql).is_err(), "{place:?} {body:?}");
            assert_eq!(state(&file), before, "{place:?} {body:?}");
        }
    }
    // What can't be in the body of a trigger is refused when the trigger is made.
    let (_dir, file) = database(SCHEMA);
    let before = state(&file);
    let mut conn = writing(&file);
    for body in [
        "pragma user_version = 7",
        "attach 'other.db' as other",
        "vacuum",
        "drop table log",
        "alter table todo add column x",
        "commit",
        "savepoint s",
        "create temp table t2 (x)",
        "insert into temp.t2 values (1)",
    ] {
        let trigger = format!("create trigger t after insert on go begin {body}; end");
        assert!(run(&mut conn, Where::Tables, &trigger).is_err(), "{body:?}");
        assert_eq!(state(&file), before, "{body:?}");
    }
}

#[test]
fn a_question_only_reads() {
    let (_dir, file) = database(SCHEMA);
    let before = state(&file);
    let mut conn = writing(&file);
    for sql in [
        "select * from todo",
        "select count(*) from todo",
        "select * from open_todo join log on log.n = open_todo.id",
        "values (1), (2)",
        "with recursive c(n) as (select 1 union all select n + 1 from c where n < 5) \
         select sum(n) from c",
        "select upper(title), date('now'), random() from todo where title like 'm%'",
        "select value from json_each('[1,2]')",
        "select key from json_tree('{\"a\":1}')",
        "select value from jsonb_each('[1]') union select value from jsonb_tree('[2]')",
        "select count(*) from json_each('[1,2]')",
        "select name from sqlite_schema",
        "select seq from sqlite_sequence",
    ] {
        allowed(&mut conn, Where::Question, sql);
    }
    for sql in [
        "insert into todo (title) values ('x')",
        "replace into todo (title) values ('milk')",
        "update todo set done = 1",
        "delete from todo returning id",
        "with a as (select 1) delete from todo",
        "with a as (select 1) insert into todo (title) values ('x')",
        "insert into go values (1)",
        "create table t2 (x)",
        "create index i2 on todo (title)",
        "create view v2 as select 1",
        "create trigger t2 after insert on todo begin select 1; end",
        "reindex",
    ] {
        refused(&mut conn, Where::Question, sql);
    }
    // SQLite refuses this one before it asks the list.
    assert!(run(&mut conn, Where::Question, "delete from open_todo").is_err());
    assert_eq!(state(&file), before);
}

#[test]
fn an_action_writes_rows_of_the_app_and_nothing_else() {
    let (_dir, file) = database(SCHEMA);
    let mut conn = writing(&file);
    for sql in [
        "insert into todo (title) values ('eggs')",
        "replace into todo (title) values ('milk')",
        "insert into todo (title) values ('eggs') on conflict (title) do update set done = 1",
        "update todo set done = 1 where title = 'eggs' returning id",
        "with a as (select 1) delete from todo where title = 'bread'",
        "insert into log (t) select title from todo",
        "delete from log",
        "select count(*) from todo",
    ] {
        allowed(&mut conn, Where::Action, sql);
    }
    let before = state(&file);
    for sql in [
        "create table t2 (x)",
        "create table t2 as select * from todo",
        "create index i2 on todo (title)",
        "create view v2 as select 1",
        "create trigger t2 after insert on todo begin select 1; end",
        "reindex",
    ] {
        refused(&mut conn, Where::Action, sql);
    }
    assert_eq!(state(&file), before);
}

#[test]
fn a_sample_row_that_sets_off_an_updating_trigger_works() {
    let (_dir, file) = database(SCHEMA);
    let mut conn = writing(&file);
    conn.execute_batch(
        "create trigger count after insert on go begin
           update todo set done = done + 1;
           delete from log;
           insert into log (t) values ('seen');
         end;",
    )
    .unwrap();
    allowed(&mut conn, Where::Sample, "insert into go values (1)");
    allowed(
        &mut conn,
        Where::Sample,
        "with a as (select 2) insert into go select * from a",
    );
    let got: (i64, String) = conn
        .query_row(
            "select sum(done), (select t from log) from todo",
            [],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .unwrap();
    assert_eq!(got, (4, "seen".to_string()));
}

#[test]
fn sample_sql_only_inserts_outside_a_trigger() {
    let (_dir, file) = database(SCHEMA);
    let before = state(&file);
    let mut conn = writing(&file);
    for sql in [
        "update todo set done = 1",
        "delete from todo",
        "with a as (select 1) delete from todo",
        "with a as (select 1) update todo set done = 1",
        "insert into todo (title) values ('milk') on conflict (title) do update set done = 1",
        "create table t2 (x)",
        "create view v2 as select 1",
    ] {
        refused(&mut conn, Where::Sample, sql);
    }
    assert_eq!(state(&file), before);
}

/// SQLite reports the delete of a foreign key as if the statement did it itself.
#[test]
fn a_sample_row_that_replaces_and_so_deletes_by_a_foreign_key_is_refused() {
    let (_dir, file) = database(
        "create table list (id integer primary key);
         create table item (list references list on delete cascade);
         insert into list values (1);
         insert into item values (1);",
    );
    let before = state(&file);
    let mut conn = writing(&file);
    let sql = "insert or replace into list values (1)";
    refused(&mut conn, Where::Sample, sql);
    assert_eq!(state(&file), before);
    allowed(&mut conn, Where::Action, sql);
}

#[test]
fn tables_sql_makes_tables_indexes_views_and_triggers_and_writes_no_row() {
    let (_dir, file) = database("");
    let mut conn = writing(&file);
    for sql in [
        "create table t (id integer primary key autoincrement, u text unique, \
         n integer check (abs(n) >= 0), g integer generated always as (abs(n)) stored, \
         d text default \"abc\")",
        "create table if not exists t (x)",
        "create table w (a text primary key, b references t) without rowid",
        "create table s (a integer) strict",
        "create index i on t (n)",
        "create index if not exists i on t (n)",
        "create unique index j on t (lower(u)) where n > 0",
        "create view v as select * from t",
        "create trigger g after insert on t begin update s set a = 1; end",
        "create trigger h instead of insert on v begin insert into t (u) values (new.u); end",
    ] {
        allowed(&mut conn, Where::Tables, sql);
    }
    let before = state(&file);
    for sql in [
        "insert into t (u) values ('x')",
        "replace into t (u) values ('x')",
        "update t set n = 1",
        "delete from t",
        "insert into v (u) values ('x')",
        "drop table t",
    ] {
        assert!(run(&mut conn, Where::Tables, sql).is_err(), "{sql:?}");
        assert_eq!(state(&file), before, "{sql:?}");
    }
}

/// SQLite asks the list about no row of `create table ... as`, so the reader refuses it by its
/// words (FA-R5).
#[test]
fn the_list_can_not_see_the_rows_of_create_table_as() {
    let (_dir, file) = database("");
    let mut conn = writing(&file);
    allowed(&mut conn, Where::Tables, "create table c as select 1 as a");
    let files = [
        ("app.blocks", ""),
        ("queries.sql", "-- name: q :one\nselect 1 as a"),
        ("actions.sql", "-- name: a :free\nselect 1"),
        ("tables.sql", "create table c as select 1 as a"),
    ];
    let files = files.map(|(name, text)| (name.to_string(), text.to_string()));
    let faults = vam_spec::app_files::read(&files.into()).unwrap_err();
    assert!(faults[0].wrong.contains("brings rows"), "{faults:?}");
}

#[test]
fn a_function_that_is_refused_is_refused_where_the_schema_calls_it_too() {
    let (_dir, file) = database("create table t (x text)");
    let before = state(&file);
    let mut conn = writing(&file);
    for function in ["load_extension(x)", "fts3_tokenizer(x)"] {
        for sql in [
            format!("create table a (x text check ({function} is null))"),
            format!("create table a (x text, y generated always as ({function}))"),
            format!(
                "create table a (x text default ({}))",
                function.replace('x', "'s'")
            ),
            format!("create index i on t ({function})"),
        ] {
            assert!(run(&mut conn, Where::Tables, &sql).is_err(), "{sql:?}");
            assert_eq!(state(&file), before, "{sql:?}");
        }
    }
}

/// An `app.db` that was made by hand: its schema calls what the list refuses.
#[test]
fn a_schema_that_an_app_db_brings_along_is_not_trusted() {
    let given = "insert into t values ('12345678')";
    for (schema, sql) in [
        (
            "create table t (x text check (fts3_tokenizer(x) is null))",
            given,
        ),
        (
            "create table t (x text, y generated always as (fts3_tokenizer(x)) stored)",
            given,
        ),
        (
            "create table t (x text default (load_extension('s')))",
            "insert into t default values",
        ),
        (
            "create table t (x text); create index i on t (fts3_tokenizer(x))",
            given,
        ),
        (
            "create table t (x text);
             create trigger g after insert on t begin select fts3_tokenizer('simple'); end",
            given,
        ),
        (
            "create table t (x text);
             create trigger g after insert on t begin select * from pragma_table_list; end",
            given,
        ),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().canonicalize().unwrap().join("app.db");
        let made = Connection::open(&file).unwrap().execute_batch(schema);
        // SQLite itself keeps some of them out of a schema.
        if let Err(e) = made {
            assert!(e.to_string().contains("unsafe use of"), "{schema:?}: {e}");
            continue;
        }
        let before = state(&file);
        let mut conn = writing(&file);
        assert!(run(&mut conn, Where::Action, sql).is_err(), "{schema:?}");
        assert_eq!(state(&file), before, "{schema:?}");
    }
}

/// The text of the schema is written past SQLite's own guard, as a script could do it.
#[test]
fn a_call_that_was_written_into_the_schema_by_force_is_not_run() {
    let call = "fts3_tokenizer(x)";
    for (name, text) in [
        (
            "t",
            format!("CREATE TABLE t (x text check ({call} is null))"),
        ),
        (
            "t",
            format!("CREATE TABLE t (x text, y generated always as ({call}) stored)"),
        ),
        ("i", format!("CREATE INDEX i ON t ({call})")),
        ("i", "CREATE INDEX i ON t (load_extension(x))".to_string()),
    ] {
        let (_dir, file) = database("create table t (x text); create index i on t (x)");
        let force = Connection::open(&file).unwrap();
        force.execute_batch("pragma writable_schema = on").unwrap();
        force
            .execute(
                "update sqlite_master set sql = ?1 where name = ?2",
                [&text, name],
            )
            .unwrap();
        drop(force);
        let before = state(&file);
        let mut conn = writing(&file);
        let sql = "insert into t (x) values ('12345678')";
        let got = run(&mut conn, Where::Action, sql).expect_err(&text);
        assert!(got.error.to_string().contains("unsafe use of"), "{got:?}");
        assert_eq!(state(&file), before, "{text}");
    }
}

#[test]
fn a_view_of_what_is_refused_can_not_be_read() {
    let (_dir, file) = database(
        "create table t (x);
         create view a as select * from pragma_table_info('t');
         create view b as select * from dbstat;
         create view c as select fts3_tokenizer('simple') as f;",
    );
    let before = state(&file);
    let mut conn = writing(&file);
    for place in PLACES {
        for view in ["a", "b", "c"] {
            let sql = format!("select * from {view}");
            assert!(run(&mut conn, place, &sql).is_err(), "{place:?} {view}");
            let sql = format!("select count(*) from {view}");
            assert!(run(&mut conn, place, &sql).is_err(), "{place:?} {view}");
        }
    }
    assert_eq!(state(&file), before);
}

#[test]
fn virtual_tables_of_the_file_and_their_helper_tables_stay_as_they_are() {
    let (_dir, file) = database(
        "create virtual table words using fts5(w);
         create virtual table boxes using rtree(id, a, b);
         create view through as select * from words;
         insert into words values ('milk');",
    );
    let before = state(&file);
    let mut conn = writing(&file);
    for place in PLACES {
        for sql in [
            "select * from words",
            "select count(*) from WORDS",
            "select * from words where words match 'milk'",
            "select * from through",
            "select * from boxes",
            "insert into words values ('x')",
            "insert into words (words) values ('optimize')",
            "delete from words",
            "insert into boxes values (1, 1, 2)",
            "delete from words_content",
            "insert into words_data values (99, x'00')",
            "update words_config set v = 0",
            "insert into boxes_node values (9, x'00')",
            "select rtreecheck('boxes')",
        ] {
            assert!(run(&mut conn, place, sql).is_err(), "{place:?} {sql:?}");
            assert_eq!(state(&file), before, "{place:?} {sql:?}");
        }
    }
}

/// Every virtual table that SQLite has by itself. A newer SQLite with one more is caught here.
#[test]
fn the_only_virtual_tables_of_sqlite_that_can_be_read_are_the_json_functions() {
    let (_dir, file) = database("create table t (x)");
    let mut conn = writing(&file);
    let names = |conn: &Connection, sql: &str| -> Vec<String> {
        let mut statement = conn.prepare(sql).unwrap();
        let rows = statement.query_map([], |row| row.get(0)).unwrap();
        rows.collect::<Result<_, _>>().unwrap()
    };
    let mut all = names(&conn, "select name from pragma_module_list");
    // These appear only once they are used.
    let pragmas = names(&conn, "select 'pragma_' || name from pragma_pragma_list");
    all.extend(pragmas);
    assert!(all.len() > 40, "{all:?}");
    for name in all {
        if FUNCTION_TABLES.contains(&name.as_str()) {
            continue;
        }
        for sql in [
            format!("select * from \"{name}\""),
            format!("select count(*) from \"{name}\""),
        ] {
            assert!(run(&mut conn, Where::Question, &sql).is_err(), "{sql}");
        }
    }
    for function in FUNCTION_TABLES {
        allowed(
            &mut conn,
            Where::Question,
            &format!("select * from {function}('[1]')"),
        );
    }
}

#[test]
fn a_table_of_the_app_with_the_name_of_a_virtual_table_is_its_own() {
    let (_dir, file) = database("create table rtree (x); create table dbstat (x)");
    let mut conn = writing(&file);
    for table in ["rtree", "dbstat"] {
        allowed(
            &mut conn,
            Where::Action,
            &format!("insert into {table} values (1)"),
        );
        allowed(
            &mut conn,
            Where::Question,
            &format!("select x from {table}"),
        );
        allowed(&mut conn, Where::Action, &format!("delete from {table}"));
    }
}

/// The functions that SQLite keeps out of a schema. A newer SQLite with one more is caught here,
/// and someone has to look at it. `sqlite_log` writes to a log that nothing here reads.
#[test]
fn the_functions_that_sqlite_keeps_out_of_a_schema_are_these() {
    let conn = Connection::open_in_memory().unwrap();
    let mut statement = conn
        .prepare(
            "select distinct name from pragma_function_list where flags & 0x80000 order by name",
        )
        .unwrap();
    let got: Vec<String> = statement
        .query_map([], |row| row.get(0))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();
    assert_eq!(got, ["fts3_tokenizer", "load_extension", "sqlite_log"]);
}

#[test]
fn extensions_and_direct_writes_to_the_schema_are_locked_without_the_list_too() {
    let (_dir, file) = database(SCHEMA);
    let before = state(&file);
    let conn = writing(&file);
    for sql in [
        "select load_extension('x')",
        "update sqlite_master set sql = ''",
        "delete from sqlite_schema",
        "attach ':memory:' as other",
    ] {
        assert!(step(&conn, sql).is_err(), "{sql:?}");
    }
    conn.execute_batch("pragma writable_schema = on").unwrap();
    assert!(step(&conn, "delete from sqlite_schema").is_err());
    assert_eq!(state(&file), before);
}

/// Why the list names it: with a bound value, as an action's values are, SQLite gives an address
/// of the program's memory.
#[test]
fn fts3_tokenizer_would_give_an_address_for_a_bound_value() {
    let (_dir, file) = database("create table t (x)");
    let mut conn = writing(&file);
    let sql = "select length(fts3_tokenizer(?1))";
    let bytes: i64 = conn.query_row(sql, ["simple"], |row| row.get(0)).unwrap();
    assert_eq!(bytes, 8);
    let got = rule::under(&mut conn, Where::Action, |conn| {
        conn.query_row(sql, ["simple"], |row| row.get::<_, i64>(0))
    });
    assert!(got.unwrap_err().refused.is_some());
}

#[test]
fn foreign_keys_count() {
    let (_dir, file) = database(
        "create table list (id integer primary key); create table item (list references list)",
    );
    let before = state(&file);
    let mut conn = writing(&file);
    let got = run(&mut conn, Where::Action, "insert into item values (7)").unwrap_err();
    assert!(got.error.to_string().contains("FOREIGN KEY"), "{got:?}");
    assert_eq!(state(&file), before);
}

#[test]
fn double_quotes_are_a_name_and_never_a_text_but_in_a_default() {
    let (_dir, file) = database("");
    let mut conn = writing(&file);
    let text_default = "create table t (a text default \"abc\", b)";
    allowed(&mut conn, Where::Tables, text_default);
    for (place, sql) in [
        (Where::Question, "select \"abc\""),
        (Where::Question, "select * from t where a = \"abc\""),
        (Where::Action, "insert into t (b) values (\"abc\")"),
        (Where::Tables, "create table u (a check (a <> \"abc\"))"),
        (Where::Tables, "create index i on t (\"abc\")"),
    ] {
        assert!(run(&mut conn, place, sql).is_err(), "{sql:?}");
    }
    allowed(&mut conn, Where::Action, "insert into t (b) values (1)");
    let got: String = conn
        .query_row("select a from t", [], |row| row.get(0))
        .unwrap();
    assert_eq!(got, "abc");
}

#[test]
fn the_list_is_on_only_while_it_is_asked_for() {
    let (_dir, file) = database(SCHEMA);
    let mut conn = writing(&file);
    refused(&mut conn, Where::Question, "pragma user_version");
    conn.execute_batch("pragma user_version = 3; begin; rollback")
        .unwrap();
}

/// A `create` that does nothing, as its table is there already, takes nothing off the list.
#[test]
fn a_batch_keeps_a_virtual_table_of_the_file_on_the_list() {
    let (_dir, file) = database("create virtual table words using fts5(w)");
    let mut conn = writing(&file);
    let mut list = rule::List::default();
    for sql in [
        "create table if not exists words (x)",
        "create table dbstat (x)",
    ] {
        list.under(&mut conn, Where::Tables, |conn| step(conn, sql))
            .unwrap();
    }
    for (place, sql) in [
        (Where::Question, "select * from words"),
        (Where::Action, "delete from words"),
    ] {
        let got = list.under(&mut conn, place, |conn| step(conn, sql));
        assert!(got.is_err(), "{sql:?}");
    }
    list.under(&mut conn, Where::Question, |conn| {
        step(conn, "select x from dbstat")
    })
    .unwrap();
}

/// `pragma_` starts SQLite's functions, but a table or view of the app is its own also so (FA-R10).
#[test]
fn a_table_or_view_of_the_app_whose_name_starts_with_pragma_is_its_own() {
    let (_dir, file) = database(
        "create table Pragma_X (x); create view pragma_v as select x from pragma_x;
         create table other (x);",
    );
    let mut conn = writing(&file);
    allowed(&mut conn, Where::Action, "insert into pragma_x values (1)");
    allowed(&mut conn, Where::Action, "update PRAGMA_X set x = x + 1");
    for sql in [
        "select x from pragma_x",
        "select x from main.pragma_v",
        "select count(*) from pragma_x",
    ] {
        allowed(&mut conn, Where::Question, sql);
    }
    allowed(&mut conn, Where::Action, "delete from pragma_x where x = 2");
    allowed(&mut conn, Where::Tables, "create table pragma_new (x)");
    let mut list = rule::List::default();
    for (place, sql) in [
        (Where::Tables, "create table pragma_y (x)"),
        (
            Where::Tables,
            "create view pragma_w as select x from pragma_y",
        ),
        (Where::Question, "select x from pragma_w"),
    ] {
        list.under(&mut conn, place, |conn| step(conn, sql))
            .unwrap_or_else(|e| panic!("{sql:?}: {e:?}"));
    }
}

/// The functions stay refused beside such tables, and a table that takes a function's own name
/// does not open it: through `temp.` SQLite would read the function and not the table.
#[test]
fn a_pragma_function_stays_refused_beside_a_table_of_a_similar_name() {
    let (_dir, file) = database(
        "create table pragma_x (x); create table pragma_table_info (name);
         create table pragma_table_info_2 (x);",
    );
    let mut conn = writing(&file);
    for place in PLACES {
        for sql in [
            "select * from pragma_table_info('pragma_x')",
            "select * from temp.pragma_table_info('pragma_x')",
            "select * from temp.pragma_table_info",
            "select name from main.pragma_table_info",
            "select count(*) from pragma_table_info",
            "select * from pragma_table_list",
            "select * from pragma_user_version",
            "select * from temp.pragma_x",
        ] {
            assert!(run(&mut conn, place, sql).is_err(), "{place:?} {sql:?}");
        }
    }
    // Also where it is only prepared, as a check prepares an action.
    for sql in [
        "select * from temp.pragma_table_info('pragma_x')",
        "select * from temp.pragma_table_info",
    ] {
        let got = rule::under(&mut conn, Where::Action, |conn| conn.prepare(sql).map(drop));
        assert!(got.is_err(), "{sql:?}");
    }
}

/// What a change file finds: rows, a trigger on `log`, numbers of an `analyze`, a column and a
/// named check that can go, and a virtual table as an agent's script could leave it.
const CHANGED: &str = "
    create table limits (x integer, constraint small check (x < 9));
    create table extra (a, b);
    create virtual table words using fts5(w);
    insert into words values ('milk');
    analyze;
";

fn changed_database() -> (TempDir, PathBuf) {
    database(&format!("{SCHEMA}{CHANGED}"))
}

/// The file as a change file finds it: with foreign keys off.
fn changing(file: &Path) -> Connection {
    let conn = writing(file);
    conn.set_db_config(DbConfig::SQLITE_DBCONFIG_ENABLE_FKEY, false)
        .unwrap();
    conn
}

fn change(conn: &mut Connection, list: &mut List, sql: &str) -> Result<(), Stopped> {
    let sql = Sql {
        text: sql.to_string(),
        line: 1,
    };
    changes::apply(conn, list, &sql)
}

/// `sql` as it is, and behind comments that name other first words.
fn with_comments(sql: &str) -> [String; 2] {
    [
        sql.to_string(),
        format!("/* drop table log; */ -- insert\n{sql}"),
    ]
}

#[test]
fn a_change_file_creates_alters_drops_and_writes_rows_plain_and_behind_a_comment() {
    for sql in [
        "create table t2 (a integer primary key autoincrement, b)",
        "create index by_title on todo (title, done)",
        "create unique index one_t on log (t)",
        "create view v as select title from todo",
        "create trigger g after insert on log begin delete from go; end",
        "alter table todo rename to task",
        "alter table todo rename column done to finished",
        "alter table todo add column note text",
        "alter table todo add column n integer not null default 1 check (n > 0)",
        "alter table todo add column next integer generated always as (done + 1) not null",
        "alter table todo add column owner integer references log",
        "alter table todo add check (done < 9)",
        "alter table todo add constraint low check (done < 9)",
        "alter table todo alter column done set not null",
        "alter table todo alter column done drop not null",
        "alter table limits drop constraint small",
        "alter table extra drop column b",
        "alter table extra rename to sequence",
        "drop table todo",
        "drop table log",
        "drop table if exists nope",
        "drop index todo_done",
        "drop view open_todo",
        "drop trigger keep",
        "drop trigger if exists nope",
        "insert into log (t) values ('b')",
        "replace into log (n, t) values (1, 'b')",
        "insert into todo (title) values ('milk') on conflict (title) do update set done = 1",
        "update todo set done = 1",
        "delete from log",
        "with a as (select 'x') insert into log (t) select * from a",
        "with a as (select t from log) delete from log where t in a",
    ] {
        for form in with_comments(sql) {
            let (_dir, file) = changed_database();
            let mut conn = changing(&file);
            if let Err(stopped) = change(&mut conn, &mut List::default(), &form) {
                panic!("{form:?}: {stopped:?}");
            }
        }
    }
}

/// A column with the name of a database: SQLite puts it where the list finds a database's name.
#[test]
fn a_column_named_as_a_database_can_be_dropped() {
    for name in ["temp", "main", "x"] {
        let (_dir, file) = database(&format!("create table t (a, {name} text)"));
        let mut conn = changing(&file);
        let sql = format!("alter table t drop column {name}");
        change(&mut conn, &mut List::default(), &sql).unwrap_or_else(|e| panic!("{sql}: {e:?}"));
    }
}

/// A new `check` is tried on the rows, so it can fail on them: the list lets SQLite look.
#[test]
fn a_new_column_with_a_check_is_tried_on_the_rows() {
    let (_dir, file) = changed_database();
    let before = state(&file);
    let mut conn = changing(&file);
    for (sql, words) in [
        (
            "alter table todo add column m integer default 0 check (m > 0)",
            "CHECK constraint failed",
        ),
        (
            "alter table todo add column m integer as (nullif(done, 0)) not null",
            "NOT NULL constraint failed",
        ),
    ] {
        let got = change(&mut conn, &mut List::default(), sql).unwrap_err();
        assert_eq!(got.refused, None, "{sql:?}");
        assert!(got.error.to_string().contains(words), "{sql:?}: {got:?}");
        assert_eq!(state(&file), before, "{sql:?}");
    }
}

/// What FA-R10 refuses, a change file is refused too. Only dropping and altering are new.
/// `create table ... as` is not here: the list can not see its rows, and the reader refuses it.
#[test]
fn a_change_file_is_refused_what_no_place_may_do() {
    let (_dir, file) = changed_database();
    let before = state(&file);
    let mut conn = changing(&file);
    let never = NEVER
        .iter()
        .copied()
        .filter(|sql| !sql.starts_with("drop ") && !sql.starts_with("alter "));
    for sql in never.chain([
        // Virtual tables, and the tables that hold their data.
        "create virtual table f2 using fts5(x)",
        "select * from words",
        "insert into words values ('x')",
        "delete from words",
        "insert into words_content values (9, 'z')",
        "drop table words",
        "drop table words_content",
        "alter table words rename to w2",
        "alter table words add column z",
        "alter table words rename column w to z",
        "alter table words drop column w",
        "alter table words_content add column z",
        "alter table words_content rename to z",
        // SQLite's own tables.
        "drop table sqlite_sequence",
        "drop table sqlite_stat1",
        "drop table sqlite_master",
        "alter table sqlite_sequence add column z",
        "alter table sqlite_master rename to z",
        // Calls, also where the schema would keep them.
        "alter table todo add column x check (load_extension('y') is null)",
        "alter table todo add check (load_extension(title) is null)",
        "alter table todo add column x default (load_extension('y'))",
        "alter table todo add column x default (fts3_tokenizer('simple'))",
        "create index i9 on todo (fts3_tokenizer(title))",
        "create index i8 on todo (load_extension(title))",
        "alter table todo add check (title in pragma_quick_check)",
        "insert into log (t) values (:x)",
    ]) {
        for form in with_comments(sql) {
            let got = change(&mut conn, &mut List::default(), &form);
            assert!(got.is_err(), "{form:?}");
            assert_eq!(state(&file), before, "{form:?}");
        }
    }
}

/// Also under the list of each step, and not only of the one that the first word picks.
#[test]
fn no_step_of_a_change_reaches_outside_the_tables() {
    let (_dir, file) = changed_database();
    let before = state(&file);
    for step_of in [Step::Create, Step::Alter, Step::Drop, Step::Rows] {
        let mut conn = changing(&file);
        for sql in [
            "attach ':memory:' as other",
            "detach database other",
            "select load_extension('x')",
            "select fts3_tokenizer('simple')",
            "pragma user_version = 7",
            "pragma writable_schema = on",
            "pragma foreign_keys = on",
            "pragma quick_check",
            "pragma quick_check('todo')",
            "select * from pragma_quick_check",
            "select * from pragma_table_info('todo')",
            "select * from dbstat",
            "vacuum",
            "create virtual table f using fts5(x)",
            "drop table words",
            "alter table words rename to w2",
            "create temp table t2 (x)",
            "begin",
            "commit",
            "savepoint s",
            "analyze",
        ] {
            let got = run(&mut conn, Where::Change(step_of), sql);
            assert!(got.is_err(), "{step_of:?} {sql:?}");
            assert_eq!(state(&file), before, "{step_of:?} {sql:?}");
        }
    }
}

#[test]
fn a_refusal_in_a_change_file_says_what_it_was() {
    let (_dir, file) = changed_database();
    let mut conn = changing(&file);
    for (sql, words) in [
        ("alter table words rename to w2", "can't alter `words`"),
        (
            "alter table extra add column c unique",
            "can't be added as `unique`",
        ),
        (
            "alter table extra add column c primary key",
            "or `primary key`",
        ),
        ("drop table words", "virtual tables are not allowed"),
        ("drop table sqlite_stat1", "can't drop `sqlite_stat1`"),
        (
            "delete from sqlite_sequence",
            "a change file can't delete from `sqlite_sequence`",
        ),
        ("pragma user_version = 1", "`PRAGMA`"),
        ("attach ':memory:' as o", "other database files"),
        ("insert into log (t) values (:x)", "`:x` is read as a value"),
    ] {
        let got = change(&mut conn, &mut List::default(), sql).unwrap_err();
        let Some(refused) = &got.refused else {
            panic!("{sql:?}: {got:?}");
        };
        assert!(refused.words.contains(words), "{sql:?}: {refused:?}");
    }
}

/// The trigger is made as a change file can, and set off by a change of rows.
#[test]
fn a_trigger_that_a_change_sets_off_is_refused_the_same() {
    for body in [
        "select load_extension('x')",
        "select fts3_tokenizer('simple')",
        "select * from pragma_table_list",
        "select * from pragma_quick_check('log')",
        "select * from dbstat",
        "insert into words values ('x')",
        "delete from words",
        "delete from sqlite_sequence",
        "update sqlite_sequence set seq = 0",
    ] {
        let (_dir, file) = changed_database();
        let mut conn = changing(&file);
        let mut list = List::default();
        let trigger = format!("create trigger g after insert on log begin {body}; end");
        if let Err(stopped) = change(&mut conn, &mut list, &trigger) {
            // SQLite itself keeps some of them out of a trigger.
            let words = stopped.error.to_string();
            assert!(words.contains("unsafe use of"), "{body:?}: {words}");
            continue;
        }
        let before = state(&file);
        let got = change(&mut conn, &mut list, "insert into log (t) values ('z')");
        assert!(got.is_err(), "{body:?}");
        assert_eq!(state(&file), before, "{body:?}");
    }
    // What a trigger may do for an action, it may do for a change.
    let (_dir, file) = changed_database();
    let mut conn = changing(&file);
    let mut list = List::default();
    for sql in [
        "create trigger g after insert on log begin
           insert into go values (new.n); update todo set done = 1; delete from go; end",
        "insert into log (t) values ('z')",
    ] {
        change(&mut conn, &mut list, sql).unwrap_or_else(|e| panic!("{sql:?}: {e:?}"));
    }
}

#[test]
fn a_table_made_anew_keeps_the_rows_that_point_to_it_with_on_delete_cascade() {
    let (_dir, file) = database(
        "create table list (id integer primary key, name text);
         create table item (list integer references list on delete cascade);
         insert into list values (1, 'a');
         insert into item values (1), (1), (1);",
    );
    let mut conn = changing(&file);
    let mut list = List::default();
    for sql in [
        "create table list_new (id integer primary key, name text not null)",
        "insert into list_new select * from list",
        "drop table list",
        "alter table list_new rename to list",
    ] {
        change(&mut conn, &mut list, sql).unwrap_or_else(|e| panic!("{sql:?}: {e:?}"));
    }
    let count = "select count(*) from item join list on list.id = item.list";
    let kept: i64 = conn.query_row(count, [], |row| row.get(0)).unwrap();
    assert_eq!(kept, 3);
}

/// After an `alter` or a `drop` what the list knows of the file is read anew: a name is another,
/// and SQLite gives the number of a row that went to the next one.
#[test]
fn the_list_knows_the_tables_again_after_a_rename_and_after_a_drop() {
    let (_dir, file) = database("create table log (t)");
    let mut conn = changing(&file);
    let mut list = List::default();
    for sql in [
        "create table a (x)",
        "alter table a rename to pragma_z",
        "insert into log select x from pragma_z",
        "drop table pragma_z",
        "create table pragma_w (x)",
        "insert into log select x from pragma_w",
    ] {
        change(&mut conn, &mut list, sql).unwrap_or_else(|e| panic!("{sql:?}: {e:?}"));
    }
}
