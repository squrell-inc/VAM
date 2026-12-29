//! The cutter of the shared reader cuts where SQLite cuts (full-apps FA-R3).

use rusqlite::fallible_iterator::FallibleIterator;
use rusqlite::{Batch, Connection};
use vam_spec::app_files::sql::{cut, tokens, Kind};

const SCHEMA: &str = "create table t (\"a;b\" text, c integer);
                      create table log (n integer);
                      insert into t values ('x', 1);";

fn database() -> Connection {
    let conn = Connection::open_in_memory().unwrap();
    conn.execute_batch(SCHEMA).unwrap();
    conn
}

/// Runs one prepared statement: the first value of each row.
fn step(mut statement: rusqlite::Statement<'_>) -> Vec<String> {
    let mut rows = statement.raw_query();
    let mut got = Vec::new();
    while let Some(row) = rows.next().unwrap() {
        got.push(format!("{:?}", row.get_ref(0).unwrap()));
    }
    got
}

/// What the statements left in the schema, the texts of the triggers too.
fn schema(conn: &Connection) -> Vec<String> {
    conn.prepare("select sql from sqlite_schema order by name")
        .unwrap()
        .query_map([], |row| row.get(0))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap()
}

#[test]
fn tricky_texts_are_cut_where_sqlite_cuts_them() {
    for source in [
        "select ';'; select 'a'';b';",
        "select 1 -- ; select 9\n; select 2",
        "select 1 /* ; select 9 */; select 2",
        "select \"a;b\" from t; select [a;b] from t; select `a;b` from t",
        "create trigger g after update on t begin
           insert into log select case when new.c > 1 then 2 else 3 end;
           insert into log values (';end;'); -- end;
         end;
         update t set c = 5; select n from log",
        "create temp trigger g after insert on t when case new.c when 1 then 1 end
         begin delete from log; /* ; */ end; select 2",
        ";;select 1;;  ",
    ] {
        let by_sqlite = database();
        let mut batch = Batch::new(&by_sqlite, source);
        let mut wanted = Vec::new();
        while let Some(statement) = batch.next().unwrap() {
            wanted.push(step(statement));
        }
        let by_cutter = database();
        let got: Vec<Vec<String>> = cut(source, false)
            .unwrap()
            .into_iter()
            .flat_map(|part| part.statements)
            .map(|sql| step(by_cutter.prepare(&sql.text).unwrap()))
            .collect();
        assert_eq!(got, wanted, "{source:?}");
        assert_eq!(schema(&by_cutter), schema(&by_sqlite), "{source:?}");
    }
}

#[test]
fn an_unclosed_text_is_refused_by_both() {
    for source in ["select 'a", "select \"a", "select [a", "select `a"] {
        assert!(database().prepare(source).is_err(), "{source:?}");
        assert!(cut(source, false).is_err(), "{source:?}");
    }
}

#[test]
fn an_unclosed_comment_is_refused_by_the_reader_though_sqlite_takes_it() {
    let source = "select 1 /* ; select 2";
    assert!(database().prepare(source).is_ok());
    assert!(cut(source, false).is_err());
}

/// The second half of the same: what SQLite takes as a parameter is a parameter of the reader, as
/// written.
#[test]
fn a_parameter_of_sqlite_is_a_parameter_of_the_cutter() {
    for param in [
        "?",
        "?1",
        ":x",
        "@x",
        "$x",
        "#x",
        ":x(1)",
        ":x(;)",
        "$x('--/*)",
        ":x::y",
        ":x::",
        "$::x",
        "#::x",
        "@x::::(a)",
        ":a$b",
        ":é",
    ] {
        let sql = format!("select {param} ");
        let conn = database();
        let statement = conn.prepare(&sql).expect(&sql);
        assert_eq!(statement.parameter_count(), 1, "{sql:?}");
        let by_sqlite = statement.parameter_name(1).unwrap_or("?");
        let by_cutter: Vec<&str> = tokens(&sql)
            .unwrap()
            .into_iter()
            .filter(|token| token.kind == Kind::Param)
            .map(|token| token.text)
            .collect();
        assert_eq!(by_cutter, [by_sqlite], "{sql:?}");
    }
}
