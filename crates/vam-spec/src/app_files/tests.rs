use super::*;
use crate::app_core::{MAX_FAULTS, MAX_WRONG_CHARS};
use serde_json::json;

const TODO_SCREEN: &str = "<screen title=\"To-do\">\n</screen>\n";
const TODO_QUERIES: &str = "\
-- name: todos :many
select id, title, due, done from todo order by done, due;

-- name: left :one
select count(*) as n from todo where done = 0;
";
const TODO_ACTIONS: &str = "\
-- name: add (title: text, due: date = null) :free \"Added {title} ✓\"
-- Adds one thing to do, with a date if it has one.
insert into todo (title, due) values (:title, :due);

-- name: done (id: integer) :free \"Done\"
update todo set done = 1 where id = :id;

-- name: clear :ask
delete from todo where done = 1;
";
const TODO_TABLES: &str = "\
-- Things to do — one row each.
create table if not exists todo (
  id integer primary key,
  title text not null, -- what to do, é
  due date,            -- YYYY-MM-DD
  done integer not null default 0 -- 1 when done
);
";
const TODO_SAMPLE: &str = "insert into todo (title) values ('Milk 🥛');\n";

fn todo() -> Files {
    [
        (SCREEN, TODO_SCREEN),
        (QUERIES, TODO_QUERIES),
        (ACTIONS, TODO_ACTIONS),
        (TABLES, TODO_TABLES),
        (SAMPLE, TODO_SAMPLE),
    ]
    .into_iter()
    .map(|(name, text)| (name.to_string(), text.to_string()))
    .collect()
}

/// The to-do app with one file replaced.
fn with(file: &str, text: &str) -> Files {
    let mut files = todo();
    files.insert(file.to_string(), text.to_string());
    files
}

fn good(file: &str, text: &str) -> App {
    match read(&with(file, text)) {
        Ok(app) => app,
        Err(faults) => panic!("{text:?}: {faults:?}"),
    }
}

fn faults(file: &str, text: &str) -> Vec<Fault> {
    match read(&with(file, text)) {
        Ok(_) => panic!("{text:?} was accepted"),
        Err(faults) => faults,
    }
}

/// The one fault of `text` as the file `file`, as one sentence.
fn one(file: &str, text: &str) -> String {
    let faults = faults(file, text);
    assert_eq!(faults.len(), 1, "{text:?}: {faults:?}");
    faults[0].to_string()
}

fn says(file: &str, text: &str, parts: &[&str]) {
    let said = one(file, text);
    for part in parts {
        assert!(said.contains(part), "{text:?}: {said:?} lacks {part:?}");
    }
}

/// An action `a` with this after its name, and one statement.
fn action_of(header: &str, sql: &str) -> Action {
    good(ACTIONS, &format!("-- name: a {header}\n{sql}"))
        .actions
        .remove(0)
}

#[test]
fn the_to_do_app_is_read() {
    let app = read(&todo()).unwrap();
    let got: Vec<(&str, bool, u32)> = app
        .questions
        .iter()
        .map(|q| (q.name.as_str(), q.many, q.sql.line))
        .collect();
    assert_eq!(got, [("todos", true, 2), ("left", false, 5)]);
    let add = &app.actions[0];
    assert_eq!(add.name, "add");
    assert_eq!(add.mark, Mark::Free);
    assert_eq!(add.message.as_deref(), Some("Added {title} ✓"));
    assert_eq!(
        add.description.as_deref(),
        Some("Adds one thing to do, with a date if it has one.")
    );
    assert_eq!(add.statements[0].line, 3);
    assert_eq!(add.values[1].kind, ValueKind::Date);
    assert_eq!(add.values[1].default, Some(Value::Null));
    assert_eq!(app.actions[2].mark, Mark::Ask);
    assert_eq!(app.actions[2].message, None);
    assert_eq!(app.actions[2].description, None);
    assert_eq!(app.tables.len(), 1);
    assert_eq!(app.tables[0].line, 2);
    assert_eq!(app.sample.len(), 1);
    let note = &app.notes["todo"];
    assert_eq!(note.note.as_deref(), Some("Things to do — one row each."));
    let columns: Vec<(&str, &str)> = note
        .columns
        .iter()
        .map(|(c, n)| (c.as_str(), n.as_str()))
        .collect();
    assert_eq!(
        columns,
        [
            ("done", "1 when done"),
            ("due", "YYYY-MM-DD"),
            ("title", "what to do, é")
        ]
    );
}

#[test]
fn line_ends_of_windows_give_the_same_app_and_the_same_lines() {
    let windows: Files = todo()
        .into_iter()
        .map(|(name, text)| (name, text.replace('\n', "\r\n")))
        .collect();
    let (app, unix) = (read(&windows).unwrap(), read(&todo()).unwrap());
    assert_eq!(app.notes, unix.notes);
    assert_eq!(app.actions[0].description, unix.actions[0].description);
    assert_eq!(app.actions[0].statements, unix.actions[0].statements);
    assert_eq!(app.questions, unix.questions);
    let text = "-- name: a :free\r\ninsert into todo (title)\r\nvalues\r\n  ('a',\r\n   :x);\r\n";
    assert_eq!(faults(ACTIONS, text)[0].line, Some(5));
    let text = "-- name: a :free\r\nselect 'x\r\ny';\r\n\r\ndrop\r\ntable todo;";
    assert_eq!(faults(ACTIONS, text)[0].line, Some(5));
}

#[test]
fn a_file_that_an_app_does_not_have_is_refused_by_name() {
    for (name, wrong, fix) in [
        ("data/app.db", "VAM makes it", "Leave it out"),
        ("data", "VAM makes it", "Leave it out"),
        ("page.json", "VAM makes it", "Leave it out"),
        (
            "changes/001.sql",
            "not the name of a change file",
            "changes/001-",
        ),
        (
            "logic/A.js",
            "not the name of a file of logic",
            "logic/people.js",
        ),
        ("query.sql", "no file of this name", "queries.sql?"),
        ("Tables.sql", "no file of this name", "tables.sql?"),
        ("x", "no file of this name", "Remove it."),
    ] {
        says(name, "", &[name, wrong, fix]);
    }
}

#[test]
fn a_missing_file_is_named_and_only_the_sample_may_be_left_out() {
    for name in NAMES {
        let mut files = todo();
        files.remove(name);
        match read(&files) {
            Ok(app) => {
                assert_eq!(name, SAMPLE);
                assert!(app.sample.is_empty());
            }
            Err(faults) => {
                assert_eq!(faults.len(), 1, "{faults:?}");
                assert_eq!(
                    faults[0].to_string(),
                    format!("{name}: the file is missing. Add {name}.")
                );
            }
        }
    }
    assert_eq!(read(&Files::new()).unwrap_err().len(), 4);
}

#[test]
fn all_files_together_hold_at_most_256_kb() {
    let rest: usize = todo().values().map(String::len).sum::<usize>() - TODO_SCREEN.len();
    let most = "x".repeat(MAX_APP_BYTES - rest);
    good(SCREEN, &most);
    says(
        SCREEN,
        &format!("{most}x"),
        &["app.blocks", "262145 bytes", "262144"],
    );
}

#[test]
fn a_question_is_a_name_many_or_one_and_one_statement() {
    for header in [
        "-- name: a :many",
        "--name:a :one",
        "  --  NAME :  a_1   :one",
    ] {
        good(QUERIES, &format!("{header}\nselect 1;"));
    }
    for header in [
        "a",
        "a :all",
        "a :one :many",
        "a (x: text) :one",
        "a(x: text) :one",
        "A :one",
        "1a :one",
        "a-b :one",
        ":many",
        "",
    ] {
        says(
            QUERIES,
            &format!("-- name: {header}\nselect 1"),
            &["queries.sql, line 1", "name"],
        );
    }
    let long = "a".repeat(40);
    good(QUERIES, &format!("-- name: {long} :one\nselect 1"));
    says(
        QUERIES,
        &format!("-- name: {long}a :one\nselect 1"),
        &["is not a name"],
    );
    for (text, line, wrong) in [
        ("-- name: a :one\n", 1, "there is no statement"),
        ("-- name: a :one\nselect 1;\nselect 2", 3, "more than one"),
        (
            "-- name: a :one\nselect 1\n-- name: a :one\nselect 2",
            3,
            "used twice",
        ),
        ("select 1", 1, "has no name"),
        ("", 0, "there is no question"),
        ("-- nothing\n", 0, "there is no question"),
        ("-- name: here :one\nselect 1", 1, "`here` is kept free"),
        ("-- name: a :one\nselect 'x", 2, "not closed"),
    ] {
        let faults = faults(QUERIES, text);
        assert_eq!(faults.len(), 1, "{text:?}: {faults:?}");
        assert_eq!(faults[0].line.unwrap_or(0), line, "{text:?}");
        assert!(faults[0].wrong.contains(wrong), "{text:?}: {faults:?}");
    }
    // Only an action keeps `back` and `go_...`.
    good(
        QUERIES,
        "-- name: back :one\nselect 1\n-- name: go_x :one\nselect 1",
    );
    for param in [":x", "?", "?1", "@x", "$x"] {
        let said = one(QUERIES, &format!("-- name: a :one\nselect\n {param}"));
        assert!(
            said.starts_with("queries.sql, line 3, question a:"),
            "{said}"
        );
        assert!(said.contains(&format!("`{param}`")), "{said}");
    }
    good(
        QUERIES,
        "-- name: a :one\nselect ':x' as \"?\" -- @y /* $z */",
    );
}

#[test]
fn an_action_takes_values_one_mark_a_message_and_a_description() {
    let bare = action_of(":free", "select 1");
    assert!(bare.values.is_empty() && bare.message.is_none());
    assert_eq!(action_of("() :ask", "select 1").mark, Mark::Ask);
    // TA-R170: the third mark, each pair of marks, and the faults that name all three.
    assert_eq!(action_of("() :approvers", "select 1").mark, Mark::Approvers);
    for pair in [
        ":free :approvers",
        ":approvers :ask",
        ":approvers :approvers",
    ] {
        says(
            ACTIONS,
            &format!("-- name: a {pair}\nselect 1"),
            &["more than one mark", "`:approvers`"],
        );
    }
    says(
        ACTIONS,
        "-- name: a\nselect 1",
        &["no mark", "`:approvers`"],
    );
    says(ACTIONS, "-- name: a :now\nselect 1", &["`:approvers`"]);
    let two = good(
        ACTIONS,
        "-- name: a :free\nselect 1;\nselect 2;\n-- name: b :free\nselect 1",
    );
    assert_eq!(two.actions[0].statements.len(), 2);

    says(ACTIONS, "-- name: a\nselect 1", &["no mark"]);
    says(ACTIONS, "-- name: a \"Hi\" :free\nselect 1", &["no mark"]);
    says(
        ACTIONS,
        "-- name: a :free :ask\nselect 1",
        &["more than one mark"],
    );
    says(ACTIONS, "-- name: a :free :free\nselect 1", &["more than"]);
    says(ACTIONS, "-- name: a :now\nselect 1", &["`:now`", ":ask"]);
    says(ACTIONS, "-- name: a :free x\nselect 1", &["`x`"]);
    says(ACTIONS, "-- name: a :free \"x\" y\nselect 1", &["`y`"]);
    says(ACTIONS, "-- name: a :free\n", &["there is no statement"]);
    says(ACTIONS, "", &["there is no action"]);
    says(ACTIONS, "delete from todo", &["has no name"]);
    says(
        ACTIONS,
        "-- name: a :free\nselect 1\n-- name: a :free\nselect 1",
        &["line 3", "action a", "used twice"],
    );
    for name in ["back", "go_", "go_home"] {
        says(
            ACTIONS,
            &format!("-- name: {name} :free\nselect 1"),
            &["kept free"],
        );
    }
    good(
        ACTIONS,
        "-- name: here :free\nselect 1\n-- name: backup :free\nselect 1\n\
         -- name: go :free\nselect 1",
    );
}

#[test]
fn an_app_has_at_most_64_actions_and_an_action_32_values() {
    let actions = |n: usize| -> String {
        (0..n)
            .map(|i| format!("-- name: a{i} :free\nselect 1;\n"))
            .collect()
    };
    good(ACTIONS, &actions(64));
    says(ACTIONS, &actions(65), &["line 129", "at most 64 actions"]);

    let values = |n: usize| {
        let declared: Vec<String> = (0..n).map(|i| format!("v{i}: text")).collect();
        let used: Vec<String> = (0..n).map(|i| format!(":v{i}")).collect();
        format!(
            "-- name: a ({}) :free\nselect {}",
            declared.join(", "),
            used.join(", ")
        )
    };
    good(ACTIONS, &values(32));
    says(ACTIONS, &values(33), &["at most 32 values"]);
}

#[test]
fn a_default_is_json_of_exactly_the_declared_type() {
    for (kind, text, value) in [
        ("text", "\"a, b) :free\"", json!("a, b) :free")),
        ("text", "\"\"", json!("")),
        ("text", "\"say \\\"hi\\\"\"", json!("say \"hi\"")),
        ("integer", "-5", json!(-5)),
        ("integer", "9223372036854775807", json!(i64::MAX)),
        ("number", "5", json!(5)),
        ("number", "2.5e3", json!(2500.0)),
        ("date", "\"2024-02-29\"", json!("2024-02-29")),
        ("boolean", "false", json!(false)),
        ("text", "null", Value::Null),
        ("integer", "null", Value::Null),
    ] {
        for header in [
            format!("(x: {kind} = {text}) :free"),
            format!("(x:{kind}={text},y: text) :free"),
        ] {
            let sql = if header.contains("y:") {
                "select :x, :y"
            } else {
                "select :x"
            };
            let action = action_of(&header, sql);
            assert_eq!(action.values[0].default, Some(value.clone()), "{header}");
        }
    }
    for (kind, text, wrong) in [
        ("text", "5", "a text"),
        ("text", "abc", "not JSON"),
        ("text", "'a'", "not JSON"),
        ("text", "\"a", "not JSON"),
        ("integer", "\"5\"", "a whole number"),
        ("integer", "5.0", "a whole number"),
        ("integer", "1e3", "a whole number"),
        ("integer", "9223372036854775808", "a whole number"),
        ("number", "\"1\"", "a number"),
        ("number", "1e999", "not JSON"),
        ("number", "NaN", "not JSON"),
        ("date", "\"2026-02-29\"", "a date that exists"),
        ("date", "\"2026-13-01\"", "a date that exists"),
        ("date", "\"1 May\"", "a date that exists"),
        ("date", "20260101", "a date that exists"),
        ("boolean", "1", "true or false"),
        ("boolean", "\"true\"", "true or false"),
        ("text", "[1]", "a text"),
        ("text", "", "not JSON"),
    ] {
        says(
            ACTIONS,
            &format!("-- name: a (x: {kind} = {text}) :free\nselect :x"),
            &["default of `x`", wrong],
        );
    }
}

#[test]
fn a_value_has_a_name_and_one_of_five_types() {
    for kind in ["text", "integer", "number", "date", "boolean"] {
        action_of(&format!("(x: {kind}) :free"), "select :x");
    }
    for (kind, near) in [
        ("int", "Did you mean integer?"),
        ("Date", "Did you mean date?"),
        ("bool", "Did you mean boolean?"),
        ("blob", "Use text, integer, number, date or boolean."),
    ] {
        says(
            ACTIONS,
            &format!("-- name: a (x: {kind}) :free\nselect :x"),
            &["is not a type", near],
        );
    }
    for header in [
        "(x) :free",
        "(x text) :free",
        "(x: text y: text) :free",
        "(x: text :free",
        "(x: text,) :free",
        "(X: text) :free",
        "(x: text, x: date) :free",
        "(,) :free",
        "(",
    ] {
        let faults = faults(ACTIONS, &format!("-- name: a {header}\nselect :x"));
        assert_eq!(faults.len(), 1, "{header}: {faults:?}");
        assert_eq!(faults[0].place, Some(Place::Action("a".to_string())));
    }
}

#[test]
fn the_message_and_description_are_one_short_line() {
    let quoted = action_of(":free \"A \\\"b\\\" {not one} {}\"", "select 1");
    assert_eq!(quoted.message.as_deref(), Some("A \"b\" {not one} {}"));
    let most = "é".repeat(200);
    let action = action_of(
        &format!(":free \"{most}\""),
        &format!("-- {most}\nselect 1"),
    );
    assert_eq!(action.description.as_deref(), Some(most.as_str()));
    for message in ["", "  ", "a\\nb", &format!("{most}x")] {
        says(
            ACTIONS,
            &format!("-- name: a :free \"{message}\"\nselect 1"),
            &["message is not one line"],
        );
    }
    says(
        ACTIONS,
        "-- name: a :free \"x\nselect 1",
        &["not a JSON text"],
    );
    says(
        ACTIONS,
        &format!("-- name: a :free\n-- {most}x\nselect 1"),
        &["line 2", "description"],
    );
    // Only the line right under the header, and only a comment of its own.
    for text in [
        "\n-- late\nselect 1",
        "--\nselect 1",
        "select 1 -- beside",
        "/* a */ -- b\nselect 1",
    ] {
        assert_eq!(action_of(":free", text).description, None, "{text:?}");
    }
    says(
        ACTIONS,
        "-- name: a (title: text) :free \"Added {titel}\"\nselect :title",
        &["`{titel}`", "Did you mean {title}?"],
    );
}

#[test]
fn a_value_is_declared_and_used() {
    action_of("(x: text) :free \"{x}\"", "select 1");
    action_of("(x: text) :free", "select 1; select :x");
    says(
        ACTIONS,
        "-- name: a (title: text) :free\nselect\n :titel",
        &[
            "actions.sql, line 3, action a",
            "`:titel`",
            "Did you mean :title?",
        ],
    );
    says(ACTIONS, "-- name: a :free\nselect :x, :x", &["Declare `x`"]);
    for param in ["?", "?1", "@x", "$x"] {
        says(
            ACTIONS,
            &format!("-- name: a (x: text) :free\nselect {param}"),
            &[param, "Write `:name`"],
        );
    }
    says(
        ACTIONS,
        "-- name: a (x: text, y: text) :free\nselect :x, ':y' -- :y",
        &["line 1", "`y` is declared but not used"],
    );
}

/// SQLite reads more as a parameter than `:x`, `@x` and `$x`, also with a suffix. Each is refused,
/// in every file.
#[test]
fn everything_that_sqlite_reads_as_a_parameter_is_refused_in_every_file() {
    for param in [
        "#x",
        "#1",
        ":x(1)",
        ":x(;)",
        ":x::y",
        ":x::",
        "@x(a)",
        "$x(--)",
        "$::x",
        "#::x",
        ":é",
        "\u{feff}$x",
        ":x(",
        ":x(1",
    ] {
        // A byte order mark that starts a token is white space.
        let token = param.trim_start_matches('\u{feff}');
        for (file, text) in [
            (QUERIES, format!("-- name: q :one\nselect {param} as a")),
            (
                ACTIONS,
                format!("-- name: a (x: text) :free\nselect :x, {param}"),
            ),
            (TABLES, format!("create table t (x default ({param} ))")),
            (
                SAMPLE,
                format!("insert into todo (title) values ({param} )"),
            ),
        ] {
            let got = faults(file, &text);
            assert!(
                got.iter().any(|fault| fault.wrong.contains(token)),
                "{file} {param:?}: {got:?}"
            );
        }
    }
}

#[test]
fn each_file_allows_its_first_words() {
    let file_of = |file: &str, sql: &str| match file {
        QUERIES => format!("-- name: q :one\n{sql}"),
        ACTIONS => format!("-- name: a :free\n{sql}"),
        TABLES => format!("{sql};\ncreate table kept (x)"),
        _ => sql.to_string(),
    };
    let words = [
        "select 1",
        "with a as (select 1) select * from a",
        "values (1)",
        "insert into todo default values",
        "replace into todo default values",
        "update todo set done = 1",
        "delete from todo",
        "create table t (x)",
        "create index i on todo (due)",
        "create unique index i on todo (due)",
        "create view v as select 1",
        "create trigger g after insert on todo begin select 1; end",
        "drop table todo",
        "alter table todo add x",
        "pragma user_version",
        "attach 'x' as x",
        "vacuum",
        "reindex",
        "explain select 1",
        "begin",
        "commit",
        "savepoint s",
    ];
    for (file, allowed) in [
        (QUERIES, &words[..3]),
        (ACTIONS, &words[..7]),
        (SAMPLE, &["insert", "with"][..]),
        (TABLES, &words[7..12]),
    ] {
        for sql in words {
            let is_allowed = if file == SAMPLE {
                sql.starts_with("insert") || sql.starts_with("with")
            } else {
                allowed.contains(&sql)
            };
            let upper = sql.to_uppercase();
            for text in [
                sql.to_string(),
                upper,
                format!("/* select */ -- insert create table\n{sql}"),
            ] {
                let got = read(&with(file, &file_of(file, &text)));
                assert_eq!(got.is_ok(), is_allowed, "{file}: {text:?}: {got:?}");
            }
        }
        // A quoted word, or one inside a comment, is not the first word.
        for sql in [
            "\"select\" 1",
            "'insert' into todo default values",
            "[create] table t (x)",
            "`with` a",
            "(select 1)",
            "-- select\ndrop table todo",
            "/* insert */ drop table todo",
            "selec\u{a0}t 1",
        ] {
            let faults = faults(file, &file_of(file, sql));
            assert!(
                faults[0].wrong.contains("can't start with"),
                "{file}: {sql:?}: {faults:?}"
            );
        }
    }
}

#[test]
fn only_some_things_can_be_created_and_no_table_brings_rows() {
    for sql in [
        "create table as_ (\"as\" text, b text generated always as (1), c as (2)) strict",
        "create table if not exists main.t (x default 'as') without rowid",
        "create table \"as\" (x)",
        "create /* temp */ table t (x)",
    ] {
        good(TABLES, sql);
    }
    for sql in [
        "create temp table t (x)",
        "create temporary table t (x)",
        "create/**/TEMP/**/table t (x)",
        "create temp view v as select 1",
        "create temp trigger g after insert on todo begin select 1; end",
        "create virtual table t using fts5 (x)",
        "create \"table\" t (x)",
        "create unique table t (x)",
        "create",
    ] {
        let faults = faults(TABLES, &format!("create table k (x);\n{sql}"));
        assert_eq!(faults.len(), 1, "{sql:?}: {faults:?}");
        assert!(faults[0].wrong.contains("not allowed"), "{faults:?}");
        assert_eq!(faults[0].line, Some(2));
    }
    for sql in [
        "create table t as select 1",
        "create table t (a) as select 1",
        "create table t as (select 1)",
        "create table if not exists main.t AS select 1",
        "create table \"t\" /* ( */ as -- )\n select 1",
        "create table t/**/as/**/with a as (select 1) select * from a",
        "create table 't'as values (1)",
    ] {
        says(TABLES, sql, &["tables.sql, line 1", "brings rows"]);
    }
}

#[test]
fn tables_sql_makes_a_table() {
    for sql in ["", "-- nothing", "create view v as select 1"] {
        assert_eq!(
            one(TABLES, sql),
            "tables.sql: make at least one table. Write a `create table`."
        );
    }
}

#[test]
fn tables_and_sample_take_no_values_and_a_name_line_there_is_a_comment() {
    says(
        TABLES,
        "create table t (x default\n :a)",
        &["line 2", "`:a`"],
    );
    says(SAMPLE, "insert into todo (title) values (?)", &["`?`"]);
    let app = good(
        TABLES,
        "-- name: the person\ncreate table t (\n x -- name: of it\n)\n-- name: a\n;",
    );
    assert_eq!(app.notes["t"].note.as_deref(), Some("name: the person"));
    assert_eq!(app.notes["t"].columns["x"], "name: of it");
    good(SAMPLE, "insert into todo (title)\n-- name: a\nvalues ('x')");
}

#[test]
fn a_note_belongs_to_a_table_a_column_or_neither() {
    let app = good(
        TABLES,
        "-- gone, after it comes a blank line\n\n\
         -- The claims\n--   of a person.\n-- ----------\n\
         CREATE TABLE IF NOT EXISTS main.\"claim\" ( -- of no column\n\
           [id] integer primary key, `who` text, -- the person\n\
           amount number -- in rupees\n\
             check (amount > 0 and\n\
                    amount < 10), -- below ten\n\
           total number default (coalesce(1,\n 2)), -- a sum\n\
           primary key (id), -- of no column\n\
           unique (who) -- nor this\n\
         ); -- nor this\n\
         -- A view of it\n\
         create view v as select 1, -- not noted\n 2;\n\
         -- of an index, so of nothing\n\
         create index i on claim (who); -- nothing\n\
         /* not a note */\n\
         create table bare (x); create table two (y) -- of y\n\
         ;\n\
         -- lost\n\
         /* between */\n\
         create table far (z)",
    );
    let notes = &app.notes;
    assert_eq!(notes.keys().collect::<Vec<_>>(), ["claim", "two", "v"]);
    assert_eq!(
        notes["claim"].note.as_deref(),
        Some("The claims of a person.")
    );
    let columns: Vec<(&str, &str)> = notes["claim"]
        .columns
        .iter()
        .map(|(c, n)| (c.as_str(), n.as_str()))
        .collect();
    assert_eq!(
        columns,
        [
            ("amount", "in rupees below ten"),
            ("total", "a sum"),
            ("who", "the person")
        ]
    );
    assert_eq!(notes["v"].note.as_deref(), Some("A view of it"));
    assert_eq!(notes["two"].note, None);
    assert_eq!(notes["two"].columns["y"], "of y");
}

#[test]
fn a_note_keeps_the_limits_of_page_json() {
    let most = "n".repeat(200);
    good(TABLES, &format!("-- {most}\ncreate table t (x) -- {most}"));
    says(
        TABLES,
        &format!("-- {most}\n-- more\ncreate table t (x)"),
        &["line 3", "note on `t`"],
    );
    says(
        TABLES,
        &format!("create table t (\n x -- {most}x\n)"),
        &["line 2", "note on `t.x`"],
    );
    let tables: String = (10..41)
        .map(|i| format!("-- {}\ncreate table t{i} (x);\n", "n".repeat(197)))
        .collect();
    // 31 names of 3 and notes of 197 bytes: more than the most for all notes.
    says(TABLES, &tables, &["6200 bytes together", "6144"]);
}

#[test]
fn at_most_20_faults_come_by_file_and_line_with_short_words() {
    let bad: String = (0..21)
        .map(|i| format!("-- name: q{i} :one\ndrop table t;\n"))
        .collect();
    let mut files = with(QUERIES, &bad);
    files.insert("query.sql".into(), String::new());
    files.insert(ACTIONS.into(), "-- name: a\nselect 1".into());
    let got = read(&files).unwrap_err();
    assert_eq!(got.len(), MAX_FAULTS);
    assert_eq!(got[0].file, ACTIONS);
    let lines: Vec<u32> = got[1..].iter().filter_map(|f| f.line).collect();
    assert_eq!(lines, (1..=19).map(|i| i * 2).collect::<Vec<_>>());

    let long = "é".repeat(2_000);
    let faults = faults(ACTIONS, &format!("-- name: a (x: {long}) :free\nselect :x"));
    assert_eq!(faults[0].wrong.chars().count(), MAX_WRONG_CHARS);
}

/// Every cut through every file, plain and with something that opens and is not closed.
#[test]
fn no_part_of_an_app_makes_the_reader_panic() {
    let pieces = [
        "", "'", "\"", "`", "[", "/*", "--", "(", ")", "{", ";", ":", "=", ",", "é", "\0",
        "\u{feff}", "\r\n",
    ];
    for name in NAMES {
        let text = &todo()[name];
        for at in (0..=text.len()).filter(|at| text.is_char_boundary(*at)) {
            let (before, after) = text.split_at(at);
            for piece in pieces {
                let _ = read(&with(name, &format!("{before}{piece}")));
                let _ = read(&with(name, &format!("{before}{piece}{after}")));
            }
            let _ = read(&with(name, after));
        }
    }
    for text in [
        "-- name:",
        "--name:é",
        "-- name: a",
        "-- name: a (",
        "-- name: a (x:",
        "-- name: a (x: text =",
        "-- name: a :free \"",
        "",
        "\u{feff}",
    ] {
        for name in NAMES {
            let _ = read(&with(name, text));
        }
    }
}

/// Large texts of the kind that makes a careless reader slow.
#[test]
fn a_large_app_is_read_in_a_short_time() {
    let fill = |unit: &str| unit.repeat((MAX_APP_BYTES - 1_000) / unit.len());
    let header = "-- name: a (x: text) :free\n";
    let started = std::time::Instant::now();
    for (file, text) in [
        (ACTIONS, fill("-- name: a :free\nselect 1;\n")),
        (ACTIONS, fill("-- name: a\n")),
        (ACTIONS, format!("{header}{}", fill("select :y;\n"))),
        (ACTIONS, format!("{header}select {}", fill(":yy,"))),
        (ACTIONS, format!("-- name: a ({}", fill("x: text,"))),
        (ACTIONS, format!("-- name: a :free \"{}\"", fill("{"))),
        (TABLES, format!("create table t ({}x)", fill("("))),
        (TABLES, format!("create table t ({}x)", fill("x,\n"))),
        (TABLES, format!("create table t (x\n{})", fill("+1 -- n\n"))),
        (TABLES, format!("{}create table t (x)", fill("-- n\n"))),
        (TABLES, fill("-- n\ncreate table t (x);\n")),
        (TABLES, fill("-- n\n/**/x;\n")),
        (SCREEN, fill("x")),
        (QUERIES, fill("-- name: a :one\n")),
    ] {
        let _ = read(&with(file, &text));
    }
    assert!(started.elapsed().as_secs() < 60);
}

/// vamd reads the files with no limit of time, so no files may make the reader take long: each of
/// these is the worst of its kind that 256 KB hold, and is read in 2 s also without optimisation.
#[test]
fn the_worst_files_are_read_in_2_s() {
    const ROOM: usize = MAX_APP_BYTES - 1_000;
    // As many `unit(i)` as fit.
    fn many(room: usize, unit: impl Fn(usize) -> String) -> String {
        let mut all = String::new();
        for i in 0.. {
            let next = unit(i);
            if all.len() + next.len() > room {
                break;
            }
            all.push_str(&next);
        }
        all
    }
    // 32 values with long names, each near to the unknown ones.
    let declared = many(1_200, |i| format!("{}{i:02}: text, ", "v".repeat(30)));
    let declared = declared.trim_end_matches(", ");
    let unknown = many(ROOM - 2_000, |i| format!(":{}{i:05},\n", "v".repeat(70)));
    let long = "n".repeat(ROOM / 2);
    let cases = [
        (
            "unknown values, each with a near name",
            with(
                ACTIONS,
                &format!("-- name: a ({declared}) :free\nselect {unknown}1"),
            ),
        ),
        ("many unknown files", {
            let mut files = todo();
            for i in 0..30_000 {
                files.insert(format!("{}{i:05}.sql", "queries".repeat(9)), String::new());
            }
            files
        }),
        (
            "a long table name with many noted columns",
            with(
                TABLES,
                &format!(
                    "create table {long} (\n{}x)",
                    many(ROOM / 2 - 100, |i| format!("c{i}, -- n\n"))
                ),
            ),
        ),
        (
            "a long table name with many columns",
            with(
                TABLES,
                &format!(
                    "create table {long} ({}x)",
                    many(ROOM / 2 - 100, |_| "a,".into())
                ),
            ),
        ),
        (
            "a long table name with many long notes",
            with(
                TABLES,
                &format!(
                    "create table {long} (\n{}x)",
                    many(ROOM / 2 - 100, |i| format!("c{i}, --{}\n", "n".repeat(201)))
                ),
            ),
        ),
        (
            "many faults in one file",
            with(
                ACTIONS,
                &many(ROOM, |i| format!("-- name: a{i} :free\ndrop;\n")),
            ),
        ),
        (
            "many wrong types",
            with(
                ACTIONS,
                &many(ROOM, |i| format!("-- name: a{i} (x: txt) :free\n")),
            ),
        ),
        (
            "parameters with long suffixes",
            with(TABLES, &many(ROOM, |_| "a(".into())),
        ),
        (
            "many starts of a parameter",
            with(TABLES, &many(ROOM, |_| "$a(".into())),
        ),
        (
            "a run of colons",
            with(TABLES, &format!("create table t (x){}", ":".repeat(ROOM))),
        ),
        (
            "many comments under a name",
            with(
                TABLES,
                &format!("{}create table t (x)", many(ROOM, |_| "-- n\n;\n".into())),
            ),
        ),
    ];
    let mut slow = Vec::new();
    for (case, files) in cases {
        let started = std::time::Instant::now();
        let got = read(&files);
        let took = started.elapsed();
        // Files that are too large are not read at all.
        let faults = got.err().unwrap_or_default();
        let too_large = |f: &Fault| f.wrong.contains("together, at most 262144");
        assert!(!faults.iter().any(too_large), "{case}");
        println!("{case}: {took:?}");
        if took.as_secs_f64() >= 2.0 {
            slow.push(format!("{case}: {took:?}"));
        }
    }
    assert!(slow.is_empty(), "{slow:#?}");
}

#[test]
fn the_values_of_an_action_become_fields_for_the_input_check() {
    let action = action_of(
        "(title: text, due: date = null) :free",
        "select :title, :due",
    );
    assert_eq!(
        action.input_fields(),
        json!({
            "title": {"type": "string", "required": true},
            "due": {"type": "date", "required": false},
        })
    );
}

#[test]
fn a_comment_that_is_not_closed_is_a_fault_with_its_line() {
    for file in [QUERIES, ACTIONS, TABLES, SAMPLE] {
        let text = todo()[file].clone() + "\n/* no end";
        let line = u32::try_from(text.lines().count()).unwrap();
        let got = faults(file, &text);
        assert_eq!(got[0].file, file);
        assert_eq!(got[0].line, Some(line), "{file}: {got:?}");
        assert_eq!(got[0].wrong, "the comment that starts here is not closed");
    }
}

/// The to-do app with these change files.
fn changed(changes: &[(&str, &str)]) -> Files {
    let mut files = todo();
    for (name, text) in changes {
        files.insert(name.to_string(), text.to_string());
    }
    files
}

fn said(files: &Files) -> Vec<String> {
    let faults = read(files).expect_err("accepted");
    faults.iter().map(ToString::to_string).collect()
}

const DUE: &str = "alter table todo add due2 text;\n";

#[test]
fn change_files_are_read_in_the_order_of_their_numbers() {
    assert!(read(&todo()).unwrap().changes.is_empty());
    let longest = format!("changes/002-{}.sql", "a".repeat(40));
    let app = read(&changed(&[
        (&longest, "delete from todo;\nupdate todo set done = 0;"),
        ("changes/001-due-date.sql", DUE),
    ]))
    .unwrap();
    let read: Vec<(&str, usize)> = app
        .changes
        .iter()
        .map(|change| (change.file.as_str(), change.statements.len()))
        .collect();
    assert_eq!(
        read,
        [("changes/001-due-date.sql", 1), (longest.as_str(), 2)]
    );
    assert!(is_app_file("changes/999-0.sql") && is_app_file("sample.sql"));
}

#[test]
fn a_change_file_has_a_number_and_a_short_name() {
    let long = format!("changes/002-{}.sql", "a".repeat(41));
    for name in [
        "changes/1-x.sql",
        "changes/0002-x.sql",
        "changes/000-x.sql",
        "changes/002.sql",
        "changes/002-.sql",
        "changes/002-X.sql",
        "changes/002-a_b.sql",
        "changes/002-a.SQL",
        "changes/002-a.txt",
        "changes/old/002-a.sql",
        "changes",
        long.as_str(),
    ] {
        assert!(!is_app_file(name), "{name}");
        assert_eq!(
            said(&changed(&[("changes/001-a.sql", DUE), (name, DUE)])),
            [format!(
                "{name}: not the name of a change file. Name it like changes/002-due-date.sql: \
                 three digits, then 1 to 40 of a-z, 0-9 and -."
            )]
        );
    }
}

#[test]
fn change_numbers_have_no_gap_and_each_comes_once() {
    assert_eq!(
        said(&changed(&[
            ("changes/001-a.sql", DUE),
            ("changes/003-c.sql", DUE),
            ("changes/004-d.sql", DUE),
        ])),
        [
            "changes/003-c.sql: there is no file with the number 002 before it. \
          Rename it to changes/002-c.sql."
        ]
    );
    assert_eq!(
        said(&changed(&[("changes/002-b.sql", DUE)])),
        [
            "changes/002-b.sql: there is no file with the number 001 before it. \
          Rename it to changes/001-b.sql."
        ]
    );
    assert_eq!(
        said(&changed(&[
            ("changes/001-a.sql", DUE),
            ("changes/001-b.sql", DUE),
        ])),
        ["changes/001-b.sql: the number 001 is used twice. Rename it to changes/002-b.sql."]
    );
}

#[test]
fn up_to_999_change_files_are_read() {
    let mut files = todo();
    for n in 1..=999 {
        files.insert(format!("changes/{n:03}-a.sql"), "delete from todo;".into());
    }
    assert_eq!(read(&files).unwrap().changes.len(), 999);
}

#[test]
fn change_files_count_in_the_256_kb() {
    let rest: usize = todo().values().map(String::len).sum();
    let head = "delete from todo; --";
    let most = format!("{head}{}", "x".repeat(MAX_APP_BYTES - rest - head.len()));
    let file = "changes/001-a.sql";
    assert!(read(&changed(&[(file, &most)])).is_ok());
    let over = said(&changed(&[(file, &format!("{most}x"))]));
    assert_eq!(over.len(), 1, "{over:?}");
    assert!(
        over[0].starts_with("changes/001-a.sql: the files are 262145 bytes"),
        "{over:?}"
    );
}

#[test]
fn a_change_file_allows_its_first_words() {
    let file = "changes/001-a.sql";
    let read_one = |sql: &str| read(&changed(&[(file, sql)]));
    for sql in [
        "create table t (x)",
        "create index i on todo (due)",
        "create unique index i on todo (due)",
        "create view v as select 1",
        "create trigger g after insert on todo begin delete from todo; end",
        "alter table todo add x",
        "drop table todo",
        "drop index i",
        "drop view if exists v",
        "drop trigger g",
        "insert into todo default values",
        "replace into todo default values",
        "update todo set done = 1",
        "delete from todo",
        "with a as (select 1) delete from todo",
    ] {
        for text in [
            sql.to_string(),
            sql.to_uppercase(),
            format!("/* select */ -- pragma\n{sql}"),
        ] {
            assert!(read_one(&text).is_ok(), "{text:?}");
        }
    }
    for sql in [
        "select 1",
        "values (1)",
        "pragma foreign_keys = off",
        "begin",
        "commit",
        "rollback",
        "savepoint s",
        "attach 'x' as x",
        "detach x",
        "vacuum",
        "reindex",
        "analyze",
        "explain delete from todo",
        "create table t as select 1",
        "create temp table t (x)",
        "create virtual table t using fts5 (x)",
        "alter view v",
        "alter",
        "drop",
        "drop database x",
        "drop \"table\" todo",
        "\"delete\" from todo",
    ] {
        for text in [sql.to_string(), format!("-- drop table\n{sql}")] {
            let text = format!("delete from todo;\n{text}");
            let faults = read_one(&text).expect_err(&text);
            assert_eq!(faults.len(), 1, "{text:?}: {faults:?}");
            assert_eq!(faults[0].file, file);
            assert!(faults[0].line >= Some(2), "{faults:?}");
        }
    }
}

#[test]
fn a_change_file_takes_no_value_and_needs_a_statement() {
    let file = "changes/001-a.sql";
    assert_eq!(
        said(&changed(&[(
            file,
            "delete from todo\nwhere title = :title;"
        )])),
        [
            "changes/001-a.sql, line 2: `:title` is a value, and only an action takes values. \
          Write the text or number itself."
        ]
    );
    for text in ["", "-- only a note\n/* and one more */\n;"] {
        assert_eq!(
            said(&changed(&[(file, text)])),
            ["changes/001-a.sql, line 1: there is no statement. Write the SQL of the change."]
        );
    }
    let open = said(&changed(&[(file, "delete from todo;\n'x")]));
    assert_eq!(open.len(), 1, "{open:?}");
    assert!(
        open[0].starts_with("changes/001-a.sql, line 2:"),
        "{open:?}"
    );
}

#[test]
fn published_tables_are_cut_and_compared_without_comments() {
    let old = "create table t (a text); -- old\ncreate temp table u (x)";
    let cut: Vec<String> = cut_tables(old).into_iter().map(|sql| sql.text).collect();
    assert_eq!(cut.len(), 2, "not judged again: {cut:?}");
    for same in [
        "create table t (a text);create temp table u (x);",
        "/* new */ create  table t\n(a text);\n\ncreate temp table u (x) -- end",
    ] {
        assert!(same_statements(old, same), "{same}");
    }
    for other in [
        "create table t (a text)",
        "create table t (a integer); create temp table u (x)",
        "create table t (A text); create temp table u (x)",
        "create temp table u (x); create table t (a text)",
        "create table t ('a' text); create temp table u (x)",
        "create table t (a text) '",
    ] {
        assert!(!same_statements(old, other), "{other}");
    }
}

mod logic;

#[test]
fn a_value_may_be_a_list_of_rows() {
    let action = action_of(
        "(lines: list(what: text, amount: number = 0), more: list(on: date) = null) :free \"{lines}\"",
        "select :lines, :more",
    );
    assert_eq!(action.values[0].kind, ValueKind::List);
    assert_eq!(
        action.input_fields(),
        json!({
            "lines": {"type": "list", "required": true, "maxItems": 200, "fields": {
                "what": {"type": "string", "required": true},
                "amount": {"type": "number", "required": false},
            }},
            "more": {"type": "list", "required": false, "maxItems": 200, "fields": {
                "on": {"type": "date", "required": true},
            }},
        })
    );
    let seventeen: Vec<String> = (0..17).map(|i| format!("f{i}: text")).collect();
    for (value, words) in [
        (format!("list({})", seventeen.join(", ")), "at most 16"),
        ("list(a: list(b: text))".to_string(), "inside a list"),
        ("list()".to_string(), "has no fields"),
        ("list".to_string(), "what a row holds"),
        ("list(a: text) = []".to_string(), "is not null"),
    ] {
        let text = format!("-- name: put (l: {value}) :free\nselect :l;\n");
        says(ACTIONS, &text, &[words]);
    }
}

/// TA-R179, TA-R180: `:person` is an action's and needs no declaration; nothing else may name it.
#[test]
fn person_is_who_pressed_and_only_an_action_has_it() {
    good(ACTIONS, "-- name: a :free\nselect :person");
    good(
        ACTIONS,
        "-- name: a (x: text) :approvers\nselect :x, :person, :person",
    );
    for (file, text, line, wrong) in [
        (
            ACTIONS,
            "-- name: a (person: text) :free\nselect :person",
            1,
            "kept free",
        ),
        (
            ACTIONS,
            "-- name: a (person: text) :free\nselect 1",
            1,
            "kept free",
        ),
        (
            ACTIONS,
            "-- name: a :free \"By {person}\"\nselect :person",
            1,
            "not a value",
        ),
        (
            QUERIES,
            "-- name: a :one\nselect :person as p",
            2,
            "only for a button",
        ),
        (
            TABLES,
            "create table t (x default (:person))",
            1,
            "only for a button",
        ),
        (
            SAMPLE,
            "insert into todo (title) values (:person)",
            1,
            "only for a button",
        ),
    ] {
        let faults = faults(file, text);
        assert_eq!(faults.len(), 1, "{text:?}: {faults:?}");
        assert_eq!(faults[0].file, file, "{text:?}");
        assert_eq!(faults[0].line, Some(line), "{text:?}");
        assert!(faults[0].wrong.contains(wrong), "{text:?}: {faults:?}");
    }
    let change = one("changes/001-a.sql", "update todo set title = :person");
    assert!(change.contains("only for a button"), "{change}");
    for other in [":Person", "@person", "$person"] {
        let said = one(ACTIONS, &format!("-- name: a :free\nselect {other}"));
        assert!(said.contains(&format!("`{other}`")), "{said}");
    }
}
