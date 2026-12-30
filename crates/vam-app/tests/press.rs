//! A press (full-apps FA-R14, FA-R15): all of an action or nothing, and then the questions.

mod common;

use common::{
    answer, db, error, files, folder, names, press, press_ask, request, rows, state, wal_with_rows,
    ACTIONS, TABLES,
};
use serde_json::{json, Value};
use std::path::Path;
use vam_spec::app_core::{CoreAnswer, CoreAsk};

/// A second table that the trials write to, with its rules.
const RULED: &str = "\
create table todo (
  id integer primary key,
  title text not null unique,
  done integer not null default 0 check (done in (0, 1))
);
create table list (id integer primary key);
create table item (list integer references list(id));
create table late (list integer references list(id) deferrable initially deferred);
create trigger stop before insert on todo when new.title = 'stop'
begin select raise(rollback, 'no more today'); end;
create trigger no before insert on todo when new.title = 'no'
begin select raise(abort, 'that is not a title.'); end;
";

fn titles(folder: &Path) -> Vec<Value> {
    rows(folder, "select title from todo order by id")
        .into_iter()
        .map(|mut row| row.remove(0))
        .collect()
}

/// Presses an action of these statements on a new folder that has one row.
fn attempt(statements: &str) -> (tempfile::TempDir, std::path::PathBuf, CoreAnswer) {
    let (dir, folder) = folder();
    db(&folder, RULED);
    db(&folder, "insert into todo (title) values ('old')");
    let actions = format!("-- name: go :free \"Done\"\n{statements}");
    let got = press(
        &folder,
        &[("tables.sql", RULED), ("actions.sql", &actions)],
        "go",
        json!({}),
    );
    (dir, folder, got)
}

#[test]
fn a_press_saves_and_answers_with_its_message_and_the_data() {
    let actions = "-- name: add (title: text) :free \"Added {title}\"\n\
                   insert into todo (title) values (:title);\n\
                   update todo set done = 1 where title = :title;\n\
                   select * from todo;\n\
                   delete from todo where title = 'none' returning id;\n";
    let (_dir, folder) = folder();
    // The first press makes the tables.
    let got = press(
        &folder,
        &[("actions.sql", actions)],
        "add",
        json!({"title": "milk"}),
    );
    assert_eq!(got.result.as_ref().unwrap().message, "Added milk");
    assert_eq!(state(&got), json!({"todos": [{"id": 1, "title": "milk"}]}));
    assert_eq!((got.error, got.core), (None, None));
    assert_eq!(rows(&folder, "select done from todo"), [[json!(1)]]);
    assert_eq!(names(&folder), ["app.db"]);
}

#[test]
fn a_press_without_a_message_has_an_empty_one() {
    let (_dir, folder) = folder();
    let got = press(&folder, &[], "add", json!({"title": "milk"}));
    assert_eq!(got.result.unwrap().message, "");
}

#[test]
fn a_press_leaves_wal_mode_first_and_keeps_the_rows() {
    let (_dir, folder) = folder();
    wal_with_rows(
        &folder,
        &format!("{TABLES}insert into todo (title) values ('old');"),
    );
    assert!(press(&folder, &[], "add", json!({"title": "new"})).ok);
    assert_eq!(names(&folder), ["app.db"]);
    assert_eq!(titles(&folder), [json!("old"), json!("new")]);
}

#[test]
fn what_can_not_run_makes_and_repairs_nothing() {
    let cases = [
        (
            "app_faults",
            "add",
            json!({"title": "x"}),
            "-- name: add :free\ndrop table todo",
        ),
        ("refused", "ad", json!({"title": "x"}), ACTIONS),
        ("refused", "add", json!({}), ACTIONS),
        ("refused", "add", json!({"title": 5}), ACTIONS),
        ("refused", "add", json!({"title": "x", "more": 1}), ACTIONS),
    ];
    for (code, action, values, actions) in cases {
        let (_dir, empty) = folder();
        let got = press(&empty, &[("actions.sql", actions)], action, values.clone());
        assert_eq!(error(&got).0, code, "{got:?}");
        assert!(names(&empty).is_empty());

        let (_dir, unrepaired) = folder();
        wal_with_rows(&unrepaired, TABLES);
        let before = files(&unrepaired);
        let got = press(&unrepaired, &[("actions.sql", actions)], action, values);
        assert_eq!(error(&got).0, code, "{got:?}");
        assert_eq!(files(&unrepaired), before);
    }
}

#[test]
fn an_unknown_action_gives_a_near_name() {
    let (_dir, folder) = folder();
    let message = |name: &str| {
        let got = press(&folder, &[], name, json!({}));
        error(&got).1.to_string()
    };
    assert_eq!(
        message("ad"),
        "there is no action `ad`. Did you mean add? Nothing was changed."
    );
    assert_eq!(
        message("something"),
        "there is no action `something`. Nothing was changed."
    );
    assert!(message(&"add".repeat(1000)).len() < 150);
}

#[test]
fn a_bad_value_is_named() {
    let (_dir, folder) = folder();
    let got = press(&folder, &[], "add", json!({}));
    assert_eq!(
        error(&got),
        (
            "refused",
            "value `title`: this field is required. Nothing was changed."
        )
    );
}

#[test]
fn a_statement_that_fails_undoes_the_whole_action() {
    let first = "insert into todo (title) values ('first');";
    let last = "insert into todo (title) values ('last');";
    for (statement, words) in [
        (
            "insert into todo (title) values ('old')",
            "UNIQUE constraint failed: todo.title",
        ),
        (
            "insert into todo (title) values (null)",
            "NOT NULL constraint failed: todo.title",
        ),
        (
            "update todo set done = 2",
            "CHECK constraint failed: done in (0, 1)",
        ),
        (
            "insert into item values (99)",
            "FOREIGN KEY constraint failed",
        ),
        // It fails at the commit, and the transaction stays open.
        (
            "insert into late values (99)",
            "FOREIGN KEY constraint failed",
        ),
        (
            "insert into todo (title) values ('no')",
            "that is not a title.",
        ),
        // These two end the transaction: a later statement would be kept.
        ("insert into todo (title) values ('stop')", "no more today"),
        (
            "insert or rollback into todo (title) values ('old')",
            "UNIQUE constraint failed: todo.title",
        ),
        (
            "delete from sqlite_schema",
            "table sqlite_master may not be modified",
        ),
        (
            "insert into todo (titel) values ('x')",
            "table todo has no column named titel",
        ),
        (
            "insert into todo (title) values (zeroblob(2000000))",
            "string or blob too big",
        ),
    ] {
        let (_dir, folder, got) = attempt(&format!("{first}\n{statement};\n{last}"));
        let (code, message) = error(&got);
        assert_eq!(code, "refused", "{statement}: {message}");
        let stop = if words.ends_with('.') { "" } else { "." };
        assert_eq!(message, format!("{words}{stop} Nothing was changed."));
        assert_eq!(titles(&folder), [json!("old")], "{statement}");
        assert!(rows(&folder, "select * from item union all select * from late").is_empty());
        assert_eq!(names(&folder), ["app.db"]);
    }
}

#[test]
fn an_action_that_never_ends_is_stopped_and_nothing_is_kept() {
    let (_dir, folder) = folder();
    db(&folder, TABLES);
    let actions = "-- name: go :free\n\
                   insert into todo (title) values ('first');\n\
                   with recursive n(i) as (select 1 union all select i + 1 from n)\n\
                   select count(*) from n;\n";
    let mut request = request(
        &[("actions.sql", actions)],
        press_ask(&folder, "go", json!({})),
    );
    request.limit_ms = 100;
    let got = common::answer(&request);
    assert_eq!(error(&got).0, "too_slow", "{got:?}");
    assert!(titles(&folder).is_empty());
}

#[test]
fn a_question_that_fails_after_a_press_does_not_undo_it() {
    for (question, wrong) in [
        (
            "select abs(-9223372036854775807 - 1) as a from todo",
            "integer overflow",
        ),
        (
            "select zeroblob(2000000) as a from todo",
            "string or blob too big",
        ),
        (
            "select title, title from todo",
            "two columns are named `title`",
        ),
        ("select * from gone", "no such table: gone"),
    ] {
        let (_dir, folder) = folder();
        let queries =
            format!("-- name: fine :many\nselect 1 as a;\n-- name: bad :many\n{question};");
        let actions = "-- name: add :free \"Added\"\ninsert into todo (title) values ('milk');";
        let got = press(
            &folder,
            &[("queries.sql", &queries), ("actions.sql", actions)],
            "add",
            json!({}),
        );
        assert!(got.ok, "{got:?}");
        assert_eq!(got.result.as_ref().unwrap().message, "Added");
        assert_eq!((&got.state, &got.error), (&None, &None));
        let faults = got.core.unwrap().faults;
        assert_eq!(faults.len(), 1);
        let fault = faults[0].to_string();
        assert!(
            fault.starts_with("queries.sql, line 4, question bad: "),
            "{fault}"
        );
        assert!(fault.contains(wrong), "{fault}");
        assert_eq!(titles(&folder), [json!("milk")]);
    }
}

#[test]
fn a_question_can_not_write_after_a_press() {
    let (_dir, folder) = folder();
    let queries = [(
        "queries.sql",
        "-- name: gone :many\nwith w as (select 1) delete from todo returning id",
    )];
    let got = press(&folder, &queries, "add", json!({"title": "milk"}));
    assert!(got.ok && got.state.is_none(), "{got:?}");
    let fault = got.core.unwrap().faults[0].to_string();
    assert!(fault.contains("can't delete from `todo`"), "{fault}");
    assert_eq!(titles(&folder), [json!("milk")]);
}

#[test]
fn a_press_waits_for_no_writer_longer_than_it_may() {
    let (_dir, folder) = folder();
    db(&folder, TABLES);
    let writer = rusqlite::Connection::open(folder.join("app.db")).unwrap();
    writer.execute_batch("begin immediate").unwrap();
    let started = std::time::Instant::now();
    let got = press(&folder, &[], "add", json!({"title": "milk"}));
    let waited = started.elapsed();
    assert_eq!(error(&got), ("busy", "database is locked"));
    // It waits for its second (FA-R16), and gives up long before its own time of 10 s is over.
    assert!(
        waited >= std::time::Duration::from_millis(900)
            && waited < std::time::Duration::from_secs(3),
        "{waited:?}"
    );
    writer.execute_batch("rollback").unwrap();
    assert!(titles(&folder).is_empty());
}

/// TA-R179, TA-R180: `:person` is what the host says and nothing else, and only text.
#[test]
fn a_press_fills_in_who_pressed() {
    let (_dir, folder) = folder();
    let own = [(
        "actions.sql",
        "-- name: add :free\ninsert into todo (title) values (:person);\n",
    )];
    let mut ask = press_ask(&folder, "add", json!({}));
    let name = "Robert'); drop table todo;-- (rob)";
    if let CoreAsk::Press { person, .. } = &mut ask {
        *person = Some(name.to_string());
    }
    let got = answer(&request(&own, ask));
    assert!(got.ok, "{got:?}");
    assert_eq!(titles(&folder), [json!(name)]);
    // Without the name nothing is saved, and never a null.
    let without = press(&folder, &own, "add", json!({}));
    assert!(!without.ok, "{without:?}");
    // A value of this name is not one of the action's.
    let sent = press(&folder, &own, "add", json!({"person": "Somebody"}));
    assert_eq!(error(&sent).0, "refused");
    assert_eq!(titles(&folder), [json!(name)]);
}
