//! SQLite's errors as faults (full-apps FA-R4): the file and line, what is wrong, and a fix.

mod common;

use common::{answer, faults, request, TABLES};
use vam_spec::app_core::CoreAsk;

/// The one fault of a check of the app with these files in place of its own.
fn fault(files: &[(&str, &str)]) -> String {
    let got = faults(&answer(&request(files, CoreAsk::Check { old: None })));
    assert_eq!(got.len(), 1, "{got:?}");
    got[0].clone()
}

/// The fault of one question, without where it is.
fn question(select: &str) -> String {
    let queries = format!("-- name: q :many\n{select}");
    let got = fault(&[("queries.sql", &queries)]);
    let (at, said) = got.split_once(": ").unwrap();
    assert!(at.starts_with("queries.sql, line "), "{got}");
    said.to_string()
}

#[test]
fn a_wrong_table_has_a_near_name() {
    assert_eq!(
        question("select title from todoo"),
        "no such table: todoo. Did you mean todo?"
    );
    assert_eq!(
        question("select title from zzz"),
        "no such table: zzz. Use a table that tables.sql makes."
    );
}

#[test]
fn a_wrong_column_has_a_near_name() {
    assert_eq!(
        question("select titel from todo"),
        "no such column: titel. Did you mean title?"
    );
    assert_eq!(
        question("select t.titel from todo t"),
        "no such column: t.titel. Did you mean title?"
    );
    assert_eq!(
        question("select todo.zzz from todo"),
        "no such column: todo.zzz. Use a column that the table has."
    );
}

/// SQLite gives no position for this one. The line is the one where the statement says the name.
#[test]
fn a_wrong_column_of_an_insert_is_named_as_in_the_spec() {
    let actions = "-- name: add (title: text) :free\n\
                   -- Adds one.\n\
                   insert into todo\n  (titel) values (:title);";
    assert_eq!(
        fault(&[("actions.sql", actions)]),
        "actions.sql, line 4, action add: table todo has no column named titel. Did you mean title?"
    );
}

#[test]
fn a_wrong_column_of_an_update_has_its_line_and_a_near_name() {
    let actions = "-- name: a :free\nupdate todo\n\nset doen = 1;";
    assert_eq!(
        fault(&[("actions.sql", actions)]),
        "actions.sql, line 4, action a: no such column: doen. Did you mean done?"
    );
}

#[test]
fn a_wrong_value_keeps_sqlites_words() {
    for (statement, said) in [
        (
            "insert into todo (title) values (1, 2);",
            "2 values for 1 columns. Give one value for each column.",
        ),
        (
            "insert into todo values (1);",
            "table todo has 3 columns but 1 values were supplied. Give one value for each column.",
        ),
    ] {
        let actions = format!("-- name: a :free\n{statement}");
        assert_eq!(
            fault(&[("actions.sql", &actions)]),
            format!("actions.sql, line 2, action a: {said}")
        );
    }
    let said = question("select id from todo where title = \"milk\"");
    assert!(said.starts_with("no such column: \"milk\""), "{said}");
    assert!(said.contains("Write a text in single quotes."), "{said}");
}

#[test]
fn a_wrong_function_or_call_keeps_sqlites_words() {
    assert_eq!(
        question("select uper(title) as t from todo"),
        "no such function: uper. Use a function that SQLite has."
    );
    assert_eq!(
        question("select substr(title) as t from todo"),
        "wrong number of arguments to function substr(). Give the function the arguments that it \
         takes."
    );
}

#[test]
fn a_syntax_error_has_the_line_where_sqlite_stopped() {
    let queries = "-- name: q :many\nselect title\nform todo;";
    assert_eq!(
        fault(&[("queries.sql", queries)]),
        "queries.sql, line 3, question q: near \"todo\": syntax error. Check the SQL at this place \
         and before it."
    );
}

#[test]
fn an_error_without_a_position_has_the_line_of_its_statement() {
    let queries = "-- name: q :many\n\nselect title from todo\nwhere";
    assert_eq!(
        fault(&[("queries.sql", queries)]),
        "queries.sql, line 3, question q: incomplete input. Check the SQL at this place and before \
         it."
    );
}

#[test]
fn a_broken_view_points_at_the_view_in_tables_sql() {
    let tables = format!("{TABLES}create view open as\nselect titel from todo;");
    let queries = "-- name: q :many\nselect * from open;";
    assert_eq!(
        fault(&[("tables.sql", &tables), ("queries.sql", queries)]),
        "tables.sql, line 7, question q: no such column: titel. Did you mean title?"
    );
}

/// The action says `title` too, so only SQLite can tell that the mistake is in the trigger.
#[test]
fn a_broken_trigger_is_found_when_the_action_has_the_same_name() {
    let tables = format!(
        "{TABLES}create table log (entry text);\n\
         create trigger t after insert on todo begin\n\
         insert into log (title) values (new.title);\nend;"
    );
    let got = fault(&[("tables.sql", &tables)]);
    assert!(
        got.starts_with("tables.sql, line 8, action add: table log has no column named title."),
        "{got}"
    );
}

#[test]
fn the_words_of_a_fault_are_at_most_500_characters() {
    let long = "x".repeat(900);
    let queries = format!("-- name: q :many\nselect {long}");
    let got = answer(&request(
        &[("queries.sql", &queries)],
        CoreAsk::Check { old: None },
    ));
    assert_eq!(got.core.unwrap().faults[0].wrong.chars().count(), 500);
}

#[test]
fn of_21_faults_the_first_20_are_listed() {
    let queries: String = (1..=21)
        .map(|i| format!("-- name: q{i} :many\nselect c{i} from todo;\n"))
        .collect();
    let got = faults(&answer(&request(
        &[("queries.sql", &queries)],
        CoreAsk::Check { old: None },
    )));
    assert_eq!(got.len(), 20);
    assert!(got[0].starts_with("queries.sql, line 2, question q1: no such column: c1."));
    assert!(got[19].starts_with("queries.sql, line 40, question q20: "));
}

#[test]
fn a_wrong_function_or_table_in_a_trigger_points_at_the_trigger() {
    for (body, said) in [
        (
            "update todo set title = uper(new.title);",
            "no such function: uper.",
        ),
        (
            "insert into gone (x) values (new.title);",
            "no such table: main.gone.",
        ),
        (
            "update todo set done = 1 where new.titel = 1;",
            "no such column: new.titel. Did you mean title?",
        ),
    ] {
        let tables =
            format!("{TABLES}create trigger t after insert on todo begin\n\n\n  {body}\nend;");
        let got = fault(&[("tables.sql", &tables)]);
        assert!(
            got.starts_with(&format!("tables.sql, line 9, action add: {said}")),
            "{got}"
        );
    }
}

/// Only the faults that are listed are worked out: each is looked into the tables for a near name.
#[test]
fn an_app_with_thousands_of_faults_is_checked_in_a_short_time() {
    let tables: String = (0..1_000)
        .map(|i| format!("create table t{i:04}(c{i:04});\n"))
        .collect();
    let failing = "insert into t0000 (c0009x) values (1);\n".repeat(3_000);
    let actions = format!("-- name: a :free\n{failing}");
    let queries: String = (0..1_000)
        .map(|i| format!("-- name: q{i:04} :one\nselect d{i:04} from t0000;\n"))
        .collect();
    let started = std::time::Instant::now();
    let got = faults(&answer(&request(
        &[
            ("tables.sql", &tables),
            ("actions.sql", &actions),
            ("queries.sql", &queries),
        ],
        CoreAsk::Check { old: None },
    )));
    let took = started.elapsed();
    assert_eq!(got.len(), 20);
    for (i, fault) in got.iter().enumerate() {
        let at = format!("actions.sql, line {}, action a: ", i + 2);
        assert!(fault.starts_with(&at), "{fault}");
    }
    assert!(took < std::time::Duration::from_secs(5), "{took:?}");
}

/// The faults come by file and line, also when those of an earlier file are found last: the rows
/// of `sample.sql` are added after it, and a trigger is in `tables.sql`.
#[test]
fn the_20_faults_that_are_listed_are_the_first_by_file_and_line() {
    let mut tables = TABLES.to_string();
    tables.push_str("create trigger g after delete on todo begin select uper(old.title); end;\n");
    let queries: String = (1..=12)
        .map(|i| format!("-- name: q{i} :many\nselect json(title) as j{i} from todo;\n"))
        .collect();
    let sample = format!(
        "insert into todo (title) values ('not json');\n{}",
        "insert into todo (title) values (null);\n".repeat(30)
    );
    let got = faults(&answer(&request(
        &[
            ("tables.sql", &tables),
            ("queries.sql", &queries),
            ("actions.sql", "-- name: a :free\ndelete from todo;\n"),
            ("sample.sql", &sample),
        ],
        CoreAsk::Check { old: None },
    )));
    let files: Vec<&str> = got.iter().map(|f| f.split_once(',').unwrap().0).collect();
    // The one of the action points into tables.sql, so it comes last of all and is not listed.
    let wanted = [vec!["queries.sql"; 12], vec!["sample.sql"; 8]].concat();
    assert_eq!(files, wanted, "{got:#?}");
}
