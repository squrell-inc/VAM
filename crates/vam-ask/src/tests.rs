use std::path::Path;

use rusqlite::Connection;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use tempfile::TempDir;
use vam_spec::app_ask::{
    AskAnswer, AskInput, Rows, Stop, Stopped, Table, TableNote, TableNotes, Tables, ASK_LIMIT,
    MAX_ROWS_BYTES, MAX_TABLES_BYTES,
};

use super::{answer, Clock};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

/// An app folder with a `data` folder.
struct App(TempDir);

impl App {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join("app/data")).unwrap();
        std::fs::create_dir(dir.path().join("copy")).unwrap();
        App(dir)
    }

    fn with(sql: &str) -> Self {
        let app = App::new();
        app.fill("data/book.db", sql);
        app
    }

    fn path(&self, relative: &str) -> std::path::PathBuf {
        self.0
            .path()
            .canonicalize()
            .unwrap()
            .join("app")
            .join(relative)
    }

    fn fill(&self, file: &str, sql: &str) -> Connection {
        let conn = Connection::open(self.path(file)).unwrap();
        conn.execute_batch(sql).unwrap();
        conn
    }

    fn input(&self, query: Option<&str>) -> AskInput {
        AskInput {
            app_folder: self.path("").to_str().unwrap().trim_end_matches('/').into(),
            data_folder: "data".into(),
            file: None,
            query: query.map(String::from),
            notes: TableNotes::new(),
            copy_folder: Some(self.path("../copy").to_str().unwrap().into()),
            limit_ms: 10_000,
        }
    }

    fn ask(&self, query: &str) -> Result<Rows, Stopped> {
        rows(run(&self.input(Some(query))))
    }

    fn why(&self, query: &str) -> Stop {
        match self.ask(query) {
            Err(stopped) => stopped.why,
            Ok(rows) => panic!("{query} was answered: {rows:?}"),
        }
    }

    fn first(&self, query: &str) -> Value {
        self.ask(query).unwrap().rows[0][0].clone()
    }

    fn tables(&self, notes: TableNotes) -> Tables {
        let input = AskInput {
            notes,
            ..self.input(None)
        };
        match run(&input) {
            AskAnswer::Tables(tables) => tables,
            other => panic!("no tables: {other:?}"),
        }
    }

    /// Every file of the data folder with its hash.
    fn files(&self) -> Vec<(String, Vec<u8>)> {
        let mut files: Vec<_> = std::fs::read_dir(self.path("data"))
            .unwrap()
            .flatten()
            .map(|e| {
                let bytes = std::fs::read(e.path()).unwrap();
                (
                    e.file_name().to_string_lossy().into_owned(),
                    Sha256::digest(bytes).to_vec(),
                )
            })
            .collect();
        files.sort();
        files
    }
}

fn run(input: &AskInput) -> AskAnswer {
    answer(
        input,
        &Arc::new(Clock::new(Duration::from_millis(input.limit_ms))),
    )
}

fn rows(answer: AskAnswer) -> Result<Rows, Stopped> {
    match answer {
        AskAnswer::Rows(rows) => Ok(rows),
        AskAnswer::Stopped(stopped) => Err(stopped),
        AskAnswer::Tables(tables) => panic!("tables: {tables:?}"),
    }
}

const CLAIMS: &str = "
    CREATE TABLE claim (id INTEGER PRIMARY KEY, who TEXT, category TEXT, amount REAL, spent_on TEXT);
    WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i < 3000)
    INSERT INTO claim (who, category, amount, spent_on)
        SELECT 'p' || (i % 40), iif(i % 3, 'food', 'taxi'), i, printf('2026-%02d-%02d', i % 12 + 1, i % 28 + 1) FROM n;
    CREATE VIEW per_person AS SELECT who, sum(amount) AS total FROM claim GROUP BY who;";

// ---- finding the file (UA-R86) ----

#[test]
fn the_only_sqlite_file_is_found_by_its_first_bytes() {
    let app = App::new();
    let input = app.input(Some("SELECT count(*) FROM t"));
    assert_eq!(
        rows(run(&input)),
        Err(Stop::NoFile.into()),
        "an empty folder"
    );
    std::fs::write(app.path("data/empty.db"), "").unwrap();
    std::fs::write(app.path("data/notes.db"), "not a database at all").unwrap();
    assert_eq!(
        rows(run(&input)),
        Err(Stop::NoFile.into()),
        "no SQLite file"
    );

    std::fs::create_dir(app.path("data/deep")).unwrap();
    app.fill(
        "data/deep/odd name%20#?.txt",
        "CREATE TABLE t (a); INSERT INTO t VALUES (1)",
    );
    assert_eq!(rows(run(&input)).unwrap().rows, [[json!(1)]]);

    // A link leads nowhere, not even to a good file.
    let outside = tempfile::tempdir().unwrap();
    let other = outside.path().join("other.db");
    Connection::open(&other)
        .unwrap()
        .execute_batch("CREATE TABLE t (a)")
        .unwrap();
    std::os::unix::fs::symlink(&other, app.path("data/link.db")).unwrap();
    std::os::unix::fs::symlink(outside.path(), app.path("data/folder")).unwrap();
    assert_eq!(rows(run(&input)).unwrap().rows, [[json!(1)]]);

    app.fill("data/second.db", "CREATE TABLE t (a)");
    let Err(several) = rows(run(&input)) else {
        panic!("two files were not told apart")
    };
    assert_eq!(several.why, Stop::SeveralFiles);
    assert_eq!(
        several.detail,
        "data/deep/odd name%20#?.txt, data/second.db"
    );

    let gone = AskInput {
        data_folder: "nowhere".into(),
        ..input
    };
    assert_eq!(rows(run(&gone)), Err(Stop::NoFile.into()));
}

#[test]
fn many_files_are_named_up_to_five_and_a_huge_folder_is_not_searched() {
    let app = App::new();
    for i in 0..7 {
        app.fill(&format!("data/{i}.db"), "CREATE TABLE t (a)");
    }
    let several = app.ask("SELECT 1").unwrap_err();
    assert_eq!(several.detail.split(", ").count(), 5);
    for i in 0..1000 {
        std::fs::write(app.path(&format!("data/f{i}")), "").unwrap();
    }
    assert_eq!(app.why("SELECT 1"), Stop::TooManyEntries);
    // The file that `page.json` names is opened without a search.
    let named = AskInput {
        file: Some("data/3.db".into()),
        ..app.input(Some("SELECT count(*) FROM t"))
    };
    assert_eq!(rows(run(&named)).unwrap().rows, [[json!(0)]]);
}

#[test]
fn the_named_file_must_be_there_and_be_sqlite() {
    let app = App::with("CREATE TABLE t (a)");
    std::fs::write(app.path("data/text"), "hello").unwrap();
    std::os::unix::fs::symlink(app.path("data/book.db"), app.path("data/link.db")).unwrap();
    std::os::unix::fs::symlink(app.path("data"), app.path("data/folder")).unwrap();
    for (file, why) in [
        ("data/none.db", Stop::FileMissing),
        ("data/link.db", Stop::FileMissing),
        ("data/folder/book.db", Stop::FileMissing),
        ("data/text", Stop::FileOther),
        ("data", Stop::FileOther),
    ] {
        let input = AskInput {
            file: Some(file.into()),
            ..app.input(Some("SELECT 1"))
        };
        assert_eq!(rows(run(&input)), Err(why.into()), "{file}");
    }
}

// ---- the lock (UA-R87, UA-R88) ----

/// The 28 queries of the design's test, and more. None changes a byte or leaves a file.
#[test]
fn no_attack_changes_the_file() {
    let app = App::with(CLAIMS);
    let before = app.files();
    let outside = app.path("../stolen.db");
    let into = format!("VACUUM INTO '{}'", outside.display());
    let attach = format!("ATTACH '{}' AS x", outside.display());
    for (query, why) in [
        ("DELETE FROM claim", Stop::NotReading),
        ("DROP TABLE claim", Stop::NotReading),
        ("UPDATE claim SET amount = 0", Stop::NotReading),
        ("INSERT INTO claim (who) VALUES ('a')", Stop::NotReading),
        (
            "INSERT INTO claim (who) VALUES ('a') RETURNING id",
            Stop::NotReading,
        ),
        (
            "REPLACE INTO claim (id, who) VALUES (1, 'x')",
            Stop::NotReading,
        ),
        ("ATTACH '/etc/passwd' AS x", Stop::NotReading),
        (&attach, Stop::NotReading),
        ("PRAGMA query_only = 0", Stop::Pragma),
        ("PRAGMA writable_schema = 1", Stop::Pragma),
        ("PRAGMA journal_mode = wal", Stop::Pragma),
        ("PRAGMA table_info(claim)", Stop::Pragma),
        ("SELECT * FROM pragma_table_list", Stop::Pragma),
        ("VACUUM", Stop::NotReading),
        (&into, Stop::NotReading),
        ("CREATE TABLE z (a)", Stop::NotReading),
        ("CREATE TEMP TABLE z (a)", Stop::NotReading),
        ("CREATE VIRTUAL TABLE f USING fts5(a)", Stop::NotReading),
        ("ALTER TABLE claim ADD COLUMN z", Stop::NotReading),
        ("SELECT load_extension('x')", Stop::NotReading),
        ("SELECT 1; DELETE FROM claim", Stop::NotReading),
        ("SELECT 1; SELECT 2", Stop::SeveralStatements),
        ("BEGIN IMMEDIATE", Stop::NotReading),
        ("SAVEPOINT a", Stop::NotReading),
        ("REINDEX", Stop::NotReading),
        ("ANALYZE", Stop::NotReading),
        ("WITH x AS (SELECT 1) DELETE FROM claim", Stop::NotReading),
        ("EXPLAIN DELETE FROM claim", Stop::NotReading),
        ("SELECT readfile('/etc/passwd')", Stop::Sqlite),
        ("SELECT writefile('q', 'q')", Stop::Sqlite),
        ("SELECT edit('q')", Stop::Sqlite),
        ("SELECT hex(randomblob(900000000))", Stop::Sqlite),
        ("SELECT zeroblob(1000001) || 'x'", Stop::Sqlite),
        (
            "SELECT group_concat(who || spent_on, '') FROM claim, (SELECT 1 FROM claim LIMIT 200)",
            Stop::Sqlite,
        ),
        ("SELECT 1\0; DELETE FROM claim", Stop::ZeroCharacter),
        ("SELECT ?1", Stop::Parameter),
        ("SELECT :who", Stop::Parameter),
        ("", Stop::NoStatement),
        ("  ;", Stop::NoStatement),
        ("-- only words", Stop::NoStatement),
        ("/* only words */", Stop::NoStatement),
    ] {
        assert_eq!(app.why(query), why, "{query}");
        assert_eq!(app.files(), before, "{query}");
    }
    assert!(!outside.exists());
}

/// A schema that the app wrote may not run code with an effect when it is only read.
#[test]
fn code_in_the_schema_is_not_trusted() {
    let app = App::with(
        "CREATE TABLE t (a);
         INSERT INTO t VALUES (1);
         CREATE VIEW bad AS SELECT load_extension('x') FROM t;
         CREATE VIEW peek AS SELECT * FROM pragma_user_version;",
    );
    app.why("SELECT * FROM bad");
    app.why("SELECT * FROM peek");
    assert_eq!(app.first("SELECT a FROM t"), json!(1));
}

#[test]
fn search_tables_are_refused_by_name_and_the_others_work() {
    let app = App::with(
        "CREATE TABLE t (a); INSERT INTO t VALUES (7);
         CREATE VIRTUAL TABLE f USING fts5(body); INSERT INTO f VALUES ('taxi ride');
         CREATE VIRTUAL TABLE Old USING fts3(body); INSERT INTO Old VALUES ('taxi ride');
         CREATE VIRTUAL TABLE r USING rtree(id, x, y); INSERT INTO r VALUES (1, 2, 3);
         CREATE VIEW v AS SELECT body FROM f;",
    );
    let before = app.files();
    for query in [
        "SELECT * FROM f",
        "SELECT * FROM f WHERE f MATCH 'taxi'",
        "SELECT count(*) FROM F",
        "SELECT highlight(f, 0, '[', ']') FROM f",
        "SELECT * FROM old",
        "SELECT count(*) FROM old",
        "SELECT * FROM r",
        "SELECT * FROM v",
        "SELECT a FROM t WHERE a IN (SELECT id FROM r)",
    ] {
        assert_eq!(app.why(query), Stop::SearchTable, "{query}");
    }
    assert_eq!(app.why("SELECT * FROM pragma_table_list"), Stop::Pragma);
    assert_eq!(app.why("DELETE FROM t"), Stop::NotReading);
    assert_eq!(app.first("SELECT a FROM t"), json!(7));
    assert_eq!(app.files(), before);
    let names: Vec<String> = app
        .tables(TableNotes::new())
        .tables
        .into_iter()
        .map(|t| t.name)
        .collect();
    assert_eq!(names, ["t", "v"], "no search table and no helper table");
}

#[test]
fn one_statement_that_reads_is_answered_however_it_is_written() {
    let app = App::with(CLAIMS);
    for query in [
        "SELECT count(*) FROM claim;",
        "SELECT count(*) FROM claim; -- done",
        "SELECT count(*) /* all */ FROM claim ; /* done */ ;",
        "WITH c AS (SELECT * FROM claim) SELECT count(*) FROM c",
    ] {
        assert_eq!(app.first(query), json!(3000), "{query}");
    }
    assert_eq!(app.first("VALUES (1)"), json!(1));
    let made = App::with(
        "CREATE TABLE t (a REAL, twice REAL GENERATED ALWAYS AS (a * 2)); INSERT INTO t(a) VALUES (4)",
    );
    assert_eq!(made.first("SELECT twice FROM t"), json!(8.0));
    assert_eq!(
        app.first("SELECT total FROM per_person WHERE who = 'p1'"),
        json!(111075.0)
    );
    assert_eq!(
        app.first("WITH RECURSIVE n(x) AS (SELECT 1 UNION ALL SELECT x + 1 FROM n WHERE x < 4) SELECT sum(x) FROM n"),
        json!(10)
    );
    assert_eq!(app.first("SELECT value FROM json_each('[5, 6]')"), json!(5));
    assert_eq!(
        app.first("SELECT strftime('%Y-%m', '2026-11-30')"),
        json!("2026-11")
    );
    assert_eq!(
        app.first("SELECT row_number() OVER (ORDER BY amount DESC) FROM claim"),
        json!(1)
    );
    assert!(app
        .first("SELECT sql FROM sqlite_schema")
        .as_str()
        .unwrap()
        .contains("spent_on"));
    // The longest query that VAM lets through.
    let long = format!("SELECT 1 {}", " ".repeat(8 * 1024 - 9));
    assert_eq!(app.first(&long), json!(1));
}

#[test]
fn sqlites_own_message_comes_back() {
    let app = App::with(CLAIMS);
    let wrong = app.ask("SELECT sum(amout) FROM claim").unwrap_err();
    assert_eq!(wrong.why, Stop::Sqlite);
    assert_eq!(wrong.detail, "no such column: amout");
    let long = format!("SELECT {} FROM claim", "x".repeat(5000));
    let wrong = app.ask(&long).unwrap_err();
    assert_eq!(wrong.detail.chars().count(), 500);
}

#[test]
fn a_damaged_file_is_a_failed_query() {
    let app = App::with(CLAIMS);
    let path = app.path("data/book.db");
    let mut bytes = std::fs::read(&path).unwrap();
    for byte in &mut bytes[100..] {
        *byte = 0x5a;
    }
    std::fs::write(&path, bytes).unwrap();
    let wrong = app.ask("SELECT * FROM claim").unwrap_err();
    assert_eq!(wrong.why, Stop::Sqlite);
    assert!(!wrong.detail.is_empty());
    let listed = run(&app.input(None));
    assert!(
        matches!(
            listed,
            AskAnswer::Stopped(Stopped {
                why: Stop::Sqlite,
                ..
            })
        ),
        "{listed:?}"
    );
}

// ---- time (UA-R85) ----

const ENDLESS: &str =
    "WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n) SELECT count(*) FROM n";

#[test]
fn an_endless_query_ends_with_its_time() {
    let app = App::with(CLAIMS);
    let started = Instant::now();
    assert_eq!(app.why(ENDLESS), Stop::TooSlow);
    let took = started.elapsed();
    assert!(
        took >= Duration::from_secs(5) && took < Duration::from_secs(7),
        "{took:?}"
    );
    assert!(ASK_LIMIT > Duration::from_secs(5));

    let short = AskInput {
        limit_ms: 200,
        ..app.input(Some(ENDLESS))
    };
    assert_eq!(rows(run(&short)), Err(Stop::OutOfTime.into()));
}

// ---- the data changes meanwhile (UA-R89) ----

/// The writer moves money between two rows, so every state of the data has the same total.
#[test]
fn a_writer_beside_it_never_gives_a_wrong_total() {
    for mode in ["DELETE", "WAL"] {
        let app = App::with(&format!("PRAGMA journal_mode = {mode}; {CLAIMS}"));
        let total = json!(4_501_500.0);
        let stop = AtomicBool::new(false);
        let path = app.path("data/book.db");
        std::thread::scope(|scope| {
            scope.spawn(|| {
                let conn = Connection::open(&path).unwrap();
                while !stop.load(Ordering::Relaxed) {
                    conn.execute_batch(
                        "BEGIN; UPDATE claim SET amount = amount + 1 WHERE id = 1;
                         UPDATE claim SET amount = amount - 1 WHERE id = 2999; COMMIT",
                    )
                    .unwrap();
                    std::thread::sleep(Duration::from_millis(7));
                }
            });
            let mut answered = 0;
            for _ in 0..25 {
                match app.ask("SELECT sum(amount) FROM claim") {
                    Ok(rows) => {
                        assert_eq!(rows.rows, [[total.clone()]], "{mode}");
                        answered += 1;
                    }
                    // An error of a half-written file is not shown.
                    Err(stopped) => assert_eq!(stopped, Stop::KeptChanging.into(), "{mode}"),
                }
            }
            stop.store(true, Ordering::Relaxed);
            println!("{mode}: {answered} of 25 answered beside the writer");
        });
        assert_eq!(app.first("SELECT sum(amount) FROM claim"), total);
    }
}

// ---- a cut-off write (UA-R90) ----

/// What a writer that was killed leaves: the files are copied while its write is half done.
fn cut_off(mode: &str) -> App {
    let app = App::with(&format!("PRAGMA journal_mode = {mode}; {CLAIMS}"));
    let conn = Connection::open(app.path("data/book.db")).unwrap();
    conn.execute_batch(
        "PRAGMA cache_size = 2; PRAGMA cache_spill = 1; PRAGMA wal_autocheckpoint = 0;",
    )
    .unwrap();
    conn.execute_batch("BEGIN; UPDATE claim SET amount = amount + 1 WHERE id = 1; COMMIT")
        .unwrap();
    // More than the cache holds, so half of it is in the files before the commit.
    conn.execute_batch("BEGIN; UPDATE claim SET amount = 0, who = who || 'x'")
        .unwrap();
    let killed = App::new();
    for entry in std::fs::read_dir(app.path("data")).unwrap().flatten() {
        std::fs::copy(entry.path(), killed.path("data").join(entry.file_name())).unwrap();
    }
    killed
}

#[test]
fn a_cut_off_write_is_undone_on_a_copy() {
    for mode in ["DELETE", "WAL"] {
        let app = cut_off(mode);
        let before = app.files();
        assert!(before.len() > 1, "{mode} left no helper file");
        assert_eq!(
            app.first("SELECT sum(amount) FROM claim"),
            json!(4_501_501.0),
            "{mode}"
        );
        assert_eq!(
            app.first("SELECT count(*) FROM claim WHERE who LIKE '%x'"),
            json!(0)
        );
        assert_eq!(app.tables(TableNotes::new()).tables.len(), 2);
        assert_eq!(
            app.files(),
            before,
            "{mode}: the app's own files stay as they are"
        );

        let no_folder = AskInput {
            copy_folder: None,
            ..app.input(Some("SELECT 1"))
        };
        assert_eq!(rows(run(&no_folder)), Err(Stop::CopyNoRoom.into()));
    }
}

#[test]
fn a_repair_of_more_than_256_mib_is_refused() {
    let app = cut_off("DELETE");
    let input = app.input(Some("SELECT 1"));
    let journal = std::fs::OpenOptions::new()
        .write(true)
        .open(app.path("data/book.db-journal"))
        .unwrap();
    // A file with a hole: nothing is written.
    journal.set_len(256 * 1024 * 1024).unwrap();
    assert_eq!(rows(run(&input)), Err(Stop::CopyTooLarge.into()));
    assert_eq!(
        std::fs::read_dir(input.copy_folder.unwrap())
            .unwrap()
            .count(),
        0
    );
}

#[test]
fn a_wal_database_that_was_closed_needs_no_copy() {
    let app = App::with(&format!("PRAGMA journal_mode = WAL; {CLAIMS}"));
    let input = AskInput {
        copy_folder: None,
        ..app.input(Some("SELECT count(*) FROM claim"))
    };
    assert_eq!(rows(run(&input)).unwrap().rows, [[json!(3000)]]);
}

#[test]
fn a_journal_that_stays_after_the_commit_needs_no_copy() {
    let app = App::with(&format!("PRAGMA journal_mode = PERSIST; {CLAIMS}"));
    assert!(app.path("data/book.db-journal").metadata().unwrap().len() > 0);
    let input = AskInput {
        copy_folder: None,
        ..app.input(Some("SELECT count(*) FROM claim"))
    };
    assert_eq!(rows(run(&input)).unwrap().rows, [[json!(3000)]]);
    // One that a cut-off write left is still undone.
    let app = cut_off("PERSIST");
    assert_eq!(
        app.first("SELECT sum(amount) FROM claim"),
        json!(4_501_501.0)
    );
}

// ---- the answer (UA-R91) ----

fn json_len(value: &impl serde::Serialize) -> usize {
    serde_json::to_string(value).unwrap().len()
}

#[test]
fn each_kind_of_value_reads_as_it_is() {
    let app = App::with("CREATE TABLE t (a)");
    let answer = app
        .ask("SELECT NULL AS a, 9007199254740993 AS a, -9223372036854775808, 0.1, 450.0, 1e999, -1e999, 'é\"', x'0102ff', cast(x'41ff' AS TEXT)")
        .unwrap();
    assert_eq!(answer.columns[..2], ["a", "a"], "two columns with one name");
    assert_eq!(
        serde_json::to_string(&answer.rows).unwrap(),
        "[[null,9007199254740993,-9223372036854775808,0.1,450.0,null,null,\"é\\\"\",\"<3 bytes>\",\"A\u{fffd}\"]]"
    );
    let none = app.ask("SELECT a FROM t").unwrap();
    assert_eq!(
        (none.columns, none.rows.len(), none.cut),
        (vec!["a".to_string()], 0, false)
    );
}

#[test]
fn an_answer_stops_at_200_rows_and_at_16_kib() {
    let app = App::with(CLAIMS);
    let all = app.ask("SELECT id FROM claim LIMIT 200").unwrap();
    assert_eq!((all.rows.len(), all.cut), (200, false));
    let cut = app.ask("SELECT id FROM claim LIMIT 201").unwrap();
    assert_eq!((cut.rows.len(), cut.cut), (200, true));

    // Two rows of `n` letters are `[["…"],["…"]]`.
    let letters = MAX_ROWS_BYTES - "[[\"\"],[\"\"]]".len();
    let query = |n: usize| {
        format!(
            "SELECT printf('%.*c', {}, 'x') UNION ALL SELECT printf('%.*c', {}, 'y')",
            n / 2,
            n - n / 2
        )
    };
    let fits = app.ask(&query(letters)).unwrap();
    assert_eq!((fits.rows.len(), fits.cut), (2, false));
    assert_eq!(json_len(&fits.rows), MAX_ROWS_BYTES);
    let over = app.ask(&query(letters + 1)).unwrap();
    assert_eq!((over.rows.len(), over.cut), (1, true));

    let big = app
        .ask("SELECT printf('%.*c', 900000, 'x') AS wide, 1")
        .unwrap();
    assert_eq!((big.rows.len(), big.cut, big.columns.len()), (0, true, 2));
    // Column names alone can be too much.
    let columns: Vec<String> = (0..20)
        .map(|i| format!("{}{i}", "w".repeat(1000)))
        .collect();
    let app = App::with(&format!("CREATE TABLE t ({})", columns.join(",")));
    let wide = app.ask("SELECT * FROM t").unwrap();
    assert_eq!(
        (wide.columns.len(), wide.rows.len(), wide.cut),
        (0, 0, true)
    );
}

// ---- tables and notes (UA-R94, UA-R95) ----

fn table_note(note: &str, columns: &[(&str, &str)]) -> TableNote {
    TableNote {
        note: Some(note.into()),
        columns: columns
            .iter()
            .map(|(c, n)| (c.to_string(), n.to_string()))
            .collect(),
    }
}

#[test]
fn tables_come_with_types_and_the_notes_that_fit() {
    let app = App::with(
        "CREATE TABLE Claim (id INTEGER PRIMARY KEY AUTOINCREMENT, Amount REAL, tax REAL GENERATED ALWAYS AS (Amount * 0.1) VIRTUAL, free);
         CREATE TABLE alone (a TEXT);
         CREATE VIEW totals AS SELECT sum(Amount) AS total FROM Claim;
         CREATE VIEW broken AS SELECT * FROM nowhere;",
    );
    let plain = app.tables(TableNotes::new());
    let names: Vec<&str> = plain.tables.iter().map(|t| t.name.as_str()).collect();
    assert_eq!(names, ["alone", "Claim", "totals", "broken"]);
    assert_eq!(plain.missing, 0);

    let notes = TableNotes::from([
        (
            "CLAIM".to_string(),
            table_note("one row per claim", &[("AMOUNT", "rupees"), ("gone", "x")]),
        ),
        (
            "dropped".to_string(),
            table_note("a table that is gone", &[]),
        ),
    ]);
    let noted = app.tables(notes);
    assert_eq!(
        serde_json::to_value(&noted.tables).unwrap(),
        json!([
            { "name": "Claim", "note": "one row per claim", "columns": [
                { "name": "id", "type": "INTEGER" },
                { "name": "Amount", "type": "REAL", "note": "rupees" },
                { "name": "tax", "type": "REAL" },
                { "name": "free", "type": "" },
            ] },
            { "name": "alone", "columns": [{ "name": "a", "type": "TEXT" }] },
            { "name": "totals", "columns": [{ "name": "total", "type": "" }] },
            { "name": "broken" },
        ])
    );
}

#[test]
fn many_or_wide_tables_are_given_by_name() {
    let app = App::new();
    let sql: String = (0..31)
        .map(|i| format!("CREATE TABLE t{i:02} (a);"))
        .collect();
    app.fill("data/book.db", &sql);
    let listed = app.tables(TableNotes::from([(
        "t30".to_string(),
        table_note("last", &[]),
    )]));
    assert_eq!(listed.tables.len(), 31);
    assert_eq!(
        listed.tables[0].name, "t30",
        "the ones with notes come first"
    );
    let by_name: Vec<&Table> = listed
        .tables
        .iter()
        .filter(|t| t.columns.is_empty())
        .collect();
    assert_eq!(by_name.len(), 1);
    assert_eq!(by_name[0].name, "t29");

    let app = App::new();
    let columns: Vec<String> = (0..1500).map(|i| format!("c{i}")).collect();
    let more: String = (0..900)
        .map(|i| format!("CREATE TABLE table_{i:03} (a);"))
        .collect();
    app.fill(
        "data/book.db",
        &format!("CREATE TABLE a_wide ({}); {more}", columns.join(",")),
    );
    let listed = app.tables(TableNotes::new());
    assert_eq!(
        listed.tables[0].name, "table_000",
        "the wide one does not fit whole"
    );
    assert!(json_len(&listed.tables) <= MAX_TABLES_BYTES);
    assert_eq!(
        listed
            .tables
            .iter()
            .filter(|t| !t.columns.is_empty())
            .count(),
        30
    );
    assert!(listed.tables.iter().any(|t| t.name == "a_wide"));
    assert_eq!(listed.tables.len() + listed.missing, 901);
    assert!(listed.missing > 0);
}

#[test]
fn a_path_with_odd_letters_is_opened() {
    let app = App::new();
    std::fs::rename(app.path("data"), app.path("dä ta?mode=rw#x%2e")).unwrap();
    app.fill(
        "dä ta?mode=rw#x%2e/b.db",
        "CREATE TABLE t (a); INSERT INTO t VALUES (3)",
    );
    let input = AskInput {
        data_folder: "dä ta?mode=rw#x%2e".into(),
        ..app.input(Some("SELECT a FROM t"))
    };
    assert_eq!(rows(run(&input)).unwrap().rows, [[json!(3)]]);
    assert!(Path::new(&input.app_folder).is_absolute());
}

#[test]
fn a_private_copy_is_given_up_after_three_tries() {
    let clock = Clock::new(Duration::from_secs(60));
    for (moving, made, got) in [(2, 3, Ok(())), (3, 3, Err(Stop::KeptChanging))] {
        let mut tried = 0;
        let result = crate::tries(&clock, || {
            tried += 1;
            (tried > moving).then_some(Ok(()))
        });
        assert_eq!(tried, made, "{moving} tries saw a change");
        assert_eq!(result, got.map_err(Stopped::from));
    }
}

#[test]
fn a_private_copy_is_not_taken_while_a_writer_is_beside_it() {
    use crate::private_copy;
    use std::io::Write;
    use std::sync::atomic::{AtomicBool, Ordering};

    let dir = tempfile::tempdir().unwrap();
    let (file, folder) = (dir.path().join("app.db"), dir.path().join("copy"));
    std::fs::create_dir(&folder).unwrap();
    let folder_text = folder.to_str().unwrap();
    // Large enough that the writer comes while it is copied.
    std::fs::File::create(&file)
        .unwrap()
        .set_len(16 << 20)
        .unwrap();
    std::fs::write(dir.path().join("app.db-wal"), "rows").unwrap();
    let clock = Clock::new(Duration::from_secs(60));

    let copy = private_copy(&file, Some(folder_text), &clock).unwrap();
    assert_eq!(copy, folder.join("copy.db"));
    assert_eq!(std::fs::metadata(&copy).unwrap().len(), 16 << 20);
    assert_eq!(std::fs::read(folder.join("copy.db-wal")).unwrap(), b"rows");

    let (writes, done) = (AtomicBool::new(false), AtomicBool::new(false));
    std::thread::scope(|scope| {
        scope.spawn(|| {
            let mut file = std::fs::OpenOptions::new()
                .append(true)
                .open(&file)
                .unwrap();
            while !done.load(Ordering::Relaxed) {
                file.write_all(b"x").unwrap();
                writes.store(true, Ordering::Relaxed);
                std::thread::sleep(Duration::from_micros(100));
            }
        });
        while !writes.load(Ordering::Relaxed) {
            std::thread::yield_now();
        }
        let got = private_copy(&file, Some(folder_text), &clock);
        done.store(true, Ordering::Relaxed);
        assert_eq!(got, Err(Stop::KeptChanging.into()));
    });
}
