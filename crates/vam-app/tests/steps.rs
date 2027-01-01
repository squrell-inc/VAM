//! Allowed steps (full-apps FA-R263 to FA-R265): the rule of a `-- moves:` line has no way
//! around it.

mod common;

use common::{answer, db, error, faults, folder, look_ask, press, request, rows, state};
use serde_json::{json, Value};
use std::path::PathBuf;
use vam_spec::app_core::{CoreAnswer, CoreAsk};

const SENTENCE: &str =
    "stage can't change like this. Allowed: Lead to Offer or Lost, Offer to Won or Lost.";
const DEAL: &str = "\
-- moves: deal.stage Lead > Offer | Lost, Offer > Won | Lost
create table deal (id integer primary key, title text unique, stage text);
create table log (id integer primary key, note text);
";
const QUERIES: &str = "-- name: deals :many\nselect id, title, stage from deal order by id;\n";

/// A folder with two deals, `a` as Lead and `b` as Offer, on these tables.
fn deals(tables: &str) -> (tempfile::TempDir, PathBuf) {
    let (dir, folder) = folder();
    db(&folder, tables);
    db(
        &folder,
        "insert into deal (id, title, stage) values (1, 'a', 'Lead'), (2, 'b', 'Offer')",
    );
    (dir, folder)
}

fn go(folder: &std::path::Path, tables: &str, statements: &str) -> CoreAnswer {
    let actions = format!("-- name: go :free \"Done\"\n{statements};");
    let own = [
        ("tables.sql", tables),
        ("queries.sql", QUERIES),
        ("actions.sql", actions.as_str()),
    ];
    press(folder, &own, "go", json!({}))
}

fn stages(folder: &std::path::Path) -> Vec<Value> {
    rows(folder, "select stage from deal order by id")
        .into_iter()
        .map(|mut row| row.remove(0))
        .collect()
}

/// The press of `statements` on `tables` is refused as a step, and nothing of it is saved.
#[track_caller]
fn stopped(tables: &str, statements: &str) {
    let (_dir, folder) = deals(tables);
    let all = format!("insert into log (note) values ('x');\n{statements}");
    let got = go(&folder, tables, &all);
    assert_eq!(error(&got), ("step_not_allowed", SENTENCE), "{statements}");
    assert_eq!(stages(&folder), ["Lead", "Offer"], "{statements}");
    assert!(rows(&folder, "select * from log").is_empty());
}

#[track_caller]
fn saved(tables: &str, statements: &str, want: [&str; 2]) {
    let (_dir, folder) = deals(tables);
    let got = go(&folder, tables, statements);
    assert!(got.ok, "{statements}: {got:?}");
    assert_eq!(stages(&folder), want, "{statements}");
}

#[test]
fn only_a_listed_step_or_no_change_is_saved() {
    saved(
        DEAL,
        "update deal set stage = 'Offer' where id = 1",
        ["Offer", "Offer"],
    );
    saved(DEAL, "update deal set stage = stage", ["Lead", "Offer"]);
    saved(DEAL, "update deal set stage = 'Lost'", ["Lost", "Lost"]);
    for stage in [
        "'Won'",
        "null",
        "''",
        "'offer'",
        "'Offer '",
        "5",
        "x'4f66666572'",
    ] {
        stopped(
            DEAL,
            &format!("update deal set stage = {stage} where id = 1"),
        );
    }
    // One wrong row of many saves none.
    stopped(DEAL, "update deal set stage = 'Won'");
    // A later statement can't undo what an earlier one broke.
    stopped(
        DEAL,
        "update deal set stage = 'Won' where id = 1;\nupdate deal set stage = 'Lead'",
    );
    // From a value that has no step.
    stopped(
        DEAL,
        "insert into deal (title, stage) values ('c', 'Won');\nupdate deal set stage = 'Lead'",
    );
    // A new row may start with any value, and a row may be deleted and added again.
    saved(
        DEAL,
        "delete from deal where id = 1;\ninsert into deal values (1, 'a', 'Won')",
        ["Won", "Offer"],
    );
}

#[test]
fn an_update_by_any_way_is_held() {
    stopped(
        DEAL,
        "insert into deal (id, title, stage) values (1, 'z', 'x') \
         on conflict (id) do update set stage = 'Won'",
    );
    for clause in ["or ignore", "or fail", "or abort", "or rollback"] {
        stopped(
            DEAL,
            &format!("update {clause} deal set stage = 'Won' where id = 1"),
        );
    }
    // By a trigger of the app, also one on the table itself, and under `or ignore`.
    let after = format!(
        "{DEAL}create trigger t after insert on log begin \
         update deal set stage = 'Won' where id = 1; end;\n\
         create trigger u after update of title on deal begin \
         update deal set stage = 'Won' where id = old.id; end;\n"
    );
    stopped(&after, "insert or ignore into log (note) values ('y')");
    stopped(&after, "update deal set title = 'c' where id = 1");
    // By a trigger of a view.
    let view = format!(
        "{DEAL}create view v as select * from deal;\n\
         create trigger t instead of update on v begin \
         update deal set stage = new.stage where id = old.id; end;\n"
    );
    stopped(&view, "update v set stage = 'Won' where id = 1");
    // A column that changes without being named: the number of the row.
    let numbered = "-- moves: deal.id 1 > 3\n\
                    create table deal (id integer primary key, title text unique, stage text);\n\
                    create table log (id integer primary key, note text);\n";
    let (_dir, folder) = deals(numbered);
    let got = go(&folder, numbered, "update deal set rowid = 9 where id = 1");
    assert_eq!(
        error(&got),
        (
            "step_not_allowed",
            "id can't change like this. Allowed: 1 to 3."
        )
    );
    assert!(go(&folder, numbered, "update deal set rowid = 3 where id = 1").ok);
}

#[test]
fn a_foreign_key_that_changes_the_column_is_held() {
    for (clause, statement) in [
        (
            "on update cascade",
            "update stage set name = 'Won' where name = 'Lead'",
        ),
        (
            "on update set null",
            "update stage set name = 'Away' where name = 'Lead'",
        ),
        (
            "on delete set null",
            "delete from stage where name = 'Lead'",
        ),
        (
            "on delete set null",
            "insert or replace into stage values ('Lead')",
        ),
    ] {
        let tables = format!(
            "-- moves: deal.stage Lead > Offer | Lost, Offer > Won | Lost\n\
             create table stage (name text primary key);\n\
             create table deal (id integer primary key, title text unique, \
             stage text references stage (name) {clause});\n\
             create table log (id integer primary key, note text);\n\
             create trigger seed before insert on deal begin \
             insert or ignore into stage values (new.stage); end;\n"
        );
        let (_dir, folder) = folder();
        db(&folder, &tables);
        db(
            &folder,
            "insert into deal (id, title, stage) values (1, 'a', 'Lead'), (2, 'b', 'Offer')",
        );
        let got = go(&folder, &tables, statement);
        // A `replace` on a table that leads to the ruled one by a key alone: the rule holds.
        assert_eq!(error(&got), ("step_not_allowed", SENTENCE), "{statement}");
        assert_eq!(stages(&folder), ["Lead", "Offer"], "{statement}");
    }
}

#[test]
fn numbers_quoted_values_and_collations_are_compared_exactly() {
    let tables = "-- moves: deal.stage 1 > 2, 2 > \"In the end\"\n\
                  create table deal (id integer primary key, title text, stage);\n";
    for kind in ["integer", "real", "", "text"] {
        let tables = tables.replace("title text, stage", &format!("title text, stage {kind}"));
        let (_dir, folder) = folder();
        db(&folder, &tables);
        db(&folder, "insert into deal values (1, 'a', 1)");
        let got = go(&folder, &tables, "update deal set stage = 2");
        assert!(got.ok, "{kind}: {got:?}");
        assert!(
            go(&folder, &tables, "update deal set stage = 'In the end'").ok,
            "{kind}"
        );
        let back = go(&folder, &tables, "update deal set stage = 0");
        assert_eq!(error(&back).0, "step_not_allowed", "{kind}");
    }
    // A collation of the column does not make another value the same one.
    let nocase = DEAL.replace("stage text", "stage text collate nocase");
    stopped(&nocase, "update deal set stage = 'LEAD' where id = 1");
}

#[test]
fn an_app_of_its_own_raise_stays_refused_and_nothing_is_stored() {
    let tables = format!(
        "{DEAL}create trigger no before update on deal when new.title = 'no' \
         begin select raise(abort, '{}'); end;\n",
        SENTENCE.replace('\'', "''")
    );
    let (_dir, folder) = deals(&tables);
    let got = go(
        &folder,
        &tables,
        "update deal set title = 'no' where id = 1",
    );
    assert_eq!(error(&got).0, "refused", "{got:?}");

    let schema = "select type, name, sql from sqlite_schema order by name";
    let before = rows(&folder, schema);
    let got = go(
        &folder,
        &tables,
        "update deal set stage = 'Offer' where id = 1",
    );
    assert_eq!(state(&got)["deals"][0]["stage"], "Offer");
    assert_eq!(rows(&folder, schema), before);
    // The line changes without a change file.
    let other = tables.replace("Offer > Won | Lost", "Offer > Won | Lost, Won > Lead");
    db(&folder, "update deal set stage = 'Won' where id = 1");
    assert!(
        !go(
            &folder,
            &tables,
            "update deal set stage = 'Lead' where id = 1"
        )
        .ok
    );
    assert!(
        go(
            &folder,
            &other,
            "update deal set stage = 'Lead' where id = 1"
        )
        .ok
    );
    // A look holds nothing.
    assert!(
        answer(&request(
            &[("tables.sql", &tables), ("queries.sql", QUERIES)],
            look_ask(&folder)
        ))
        .ok
    );
}

/// What goes around the rule in the data's own tables stops a press, whatever the files say.
#[test]
fn data_that_goes_around_the_rule_takes_no_press() {
    for (extra, words) in [
        (
            "create trigger t before update of title on deal begin \
             update deal set stage = 'Lost' where id = old.id; end;",
            "before an update of deal",
        ),
        (
            "create trigger t after insert on log begin \
             replace into deal values (1, 'a', 'Won'); end;",
            "`replace` goes around",
        ),
    ] {
        let (_dir, folder) = deals(DEAL);
        db(&folder, extra);
        let got = go(&folder, DEAL, "update deal set title = 'c' where id = 1");
        let (code, message) = error(&got);
        assert_eq!(code, "refused");
        assert!(message.contains(words), "{message}");
        assert_eq!(stages(&folder), ["Lead", "Offer"]);
    }
    // A column that the data does not have, as after a rename: nothing is held, so nothing runs.
    let (_dir, folder) = deals(DEAL);
    db(&folder, "alter table deal rename column stage to phase");
    let got = go(&folder, DEAL, "update deal set phase = 'Won'");
    assert_eq!(error(&got).0, "refused", "{got:?}");
    assert_eq!(
        rows(&folder, "select phase from deal"),
        [[json!("Lead")], [json!("Offer")]]
    );
}

fn check(tables: &str, statements: &str) -> CoreAnswer {
    let actions = format!("-- name: go :free\n{statements};");
    let own = [
        ("tables.sql", tables),
        ("queries.sql", QUERIES),
        ("actions.sql", actions.as_str()),
    ];
    answer(&request(&own, CoreAsk::Check { old: None }))
}

#[test]
fn the_check_refuses_true_and_false_on_a_column_of_0_and_1() {
    for kind in ["boolean", "integer"] {
        let tables = |line: &str| {
            format!("{line}\n{DEAL}create table job (id integer primary key, done {kind});\n")
        };
        let found = faults(&check(
            &tables("-- moves: job.done false > true"),
            "select 1",
        ));
        assert!(
            found[0].starts_with("tables.sql, line 1") && found[0].contains("holds 0 and 1"),
            "{found:?}"
        );
        assert!(check(&tables("-- moves: job.done 0 > 1"), "select 1").ok);
    }
}

#[test]
fn the_check_refuses_every_replace_and_what_a_line_names_wrongly() {
    assert!(check(DEAL, "insert or replace into log values (1, 'x')").ok);
    assert!(check(DEAL, "update deal set title = replace(title, 'a', 'b')").ok);
    for statement in [
        "replace into deal values (1, 'a', 'Won')",
        "insert or replace into deal values (1, 'a', 'Won')",
        "INSERT /* x */ OR REPLACE INTO main.\"Deal\" values (1, 'a', 'Won')",
        "with x as (select 1) replace into [deal] (id) select * from x",
        "update or replace deal set title = 'a'",
    ] {
        let found = faults(&check(DEAL, statement));
        assert!(
            found[0].starts_with("actions.sql, line 2, action go: `replace` goes around"),
            "{statement}: {found:?}"
        );
    }
    // Its `or replace` holds for the triggers that it sets off, however far.
    let led = format!(
        "{DEAL}create table other (x);\n\
         create trigger t after insert on log begin insert into other values (1); end;\n\
         create trigger u after insert on other begin insert into deal (id) values (1); end;\n"
    );
    let found = faults(&check(&led, "insert or replace into log values (1, 'x')"));
    assert!(found[0].contains("`replace` goes around"), "{found:?}");

    for (extra, words) in [
        (
            "create trigger t after insert on log begin\n\
             insert or replace into deal (id) values (1); end;",
            "tables.sql, line 5: `replace` goes around",
        ),
        (
            "create trigger t before update on deal begin\n\
             delete from log; end;",
            "tables.sql, line 5: a trigger before an update of deal writes rows",
        ),
        (
            "create trigger t update of title on deal begin\n\
             update deal set stage = 'Lost'; end;",
            "tables.sql, line 5: a trigger before an update of deal writes rows",
        ),
    ] {
        let tables = format!("{DEAL}{extra}\n");
        let found = faults(&check(&tables, "update deal set title = 'c'"));
        assert!(found[0].starts_with(words), "{found:?}");
    }
    let quiet = format!(
        "{DEAL}create trigger t before update on deal when new.title = '' \
         begin select raise(abort, 'a title'); end;\n"
    );
    assert!(check(&quiet, "update deal set title = 'c'").ok);

    let conflict = DEAL.replace("title text unique", "title text unique on conflict replace");
    let found = faults(&check(&conflict, "update deal set title = 'c'"));
    assert!(
        found[0].starts_with("tables.sql, line 2: `replace` goes"),
        "{found:?}"
    );

    for (line, words) in [
        (
            "deals.stage a > b",
            "there is no table `deals`. Did you mean deal?",
        ),
        (
            "deal.stge a > b",
            "table deal has no column `stge`. Did you mean stage?",
        ),
        ("deal.rowid 1 > 2", "table deal has no column `rowid`"),
        (
            "deal.stage a > b\n-- moves: Deal.Stage b > a",
            "there is a second line",
        ),
        ("deal.stage a > b | b", "the step `a > b` is written twice"),
    ] {
        let tables = format!("-- moves: {line}\n{DEAL}").replace(
            "-- moves: deal.stage Lead > Offer | Lost, Offer > Won | Lost\n",
            "",
        );
        let found = faults(&check(&tables, "update deal set title = 'c'"));
        assert!(found[0].contains(words), "{line}: {found:?}");
    }
    let made = "-- moves: deal.up a > b\n\
                create table deal (id integer primary key, title text, stage text, \
                up text as (upper(stage)));\n";
    let found = faults(&check(made, "update deal set title = 'c'"));
    assert!(
        found[0].contains("worked out from other columns"),
        "{found:?}"
    );
}

/// A press of the function `go` of `logic/a.js` on `tables`.
fn call(folder: &std::path::Path, tables: &str, body: &str) -> CoreAnswer {
    let logic = format!("// name: go () :free \"Done\"\nfunction go() {{\n{body}\n}}\n");
    let own = [
        ("tables.sql", tables),
        ("queries.sql", QUERIES),
        ("logic/a.js", logic.as_str()),
    ];
    press(folder, &own, "go", json!({}))
}

#[test]
fn a_step_of_logic_is_held() {
    let (_dir, folder) = deals(DEAL);
    let won = "app.run(\"insert into log (note) values ('x')\");\n\
               app.run(\"update deal set stage = 'Won' where id = 1\");";
    let got = call(&folder, DEAL, won);
    assert_eq!(error(&got), ("step_not_allowed", SENTENCE));
    assert_eq!(stages(&folder), ["Lead", "Offer"]);
    assert!(rows(&folder, "select * from log").is_empty());

    // Caught, the press still ends and nothing of it is saved (FA-R263).
    let caught = "app.run(\"insert into log (note) values ('x')\");\n\
                  try { app.run(\"update deal set stage = 'Won'\") } catch (e) {}\n\
                  try { app.run(\"insert into log (note) values ('y')\") } catch (e) {}\n\
                  return 'ok';";
    let got = call(&folder, DEAL, caught);
    assert_eq!(error(&got), ("step_not_allowed", SENTENCE));
    assert_eq!(stages(&folder), ["Lead", "Offer"]);
    assert!(rows(&folder, "select * from log").is_empty());

    assert!(
        call(
            &folder,
            DEAL,
            "app.run(\"update deal set stage = 'Offer' where id = 1\")"
        )
        .ok
    );
    assert_eq!(stages(&folder), ["Offer", "Offer"]);
}

#[test]
fn replace_of_logic_is_refused_on_a_table_with_steps() {
    // `log` leads to the ruled table by a trigger.
    let led = format!(
        "{DEAL}create trigger t after insert on log begin \
         insert or ignore into deal (id, title) values (1, 'z'); end;\n"
    );
    for statement in [
        "replace into deal values (1, 'a', 'Won')",
        "insert or replace into deal values (1, 'a', 'Won')",
        "INSERT /* x */ OR REPLACE INTO main.\"Deal\" values (1, 'a', 'Won')",
        "with x as (select 1) replace into [deal] (id) select * from x",
        "update or replace deal set title = 'b' where id = 1",
        "insert or replace into log values (1, 'x')",
    ] {
        let (_dir, folder) = deals(&led);
        let got = call(&folder, &led, &format!("app.run(`{statement}`);"));
        let (code, message) = error(&got);
        assert_eq!(code, "refused", "{statement}: {message}");
        assert!(
            message.contains("`replace` goes around the allowed steps of deal"),
            "{statement}: {message}"
        );
        assert_eq!(stages(&folder), ["Lead", "Offer"], "{statement}");
        assert_eq!(rows(&folder, "select title from deal")[0], [json!("a")]);
    }
    // Elsewhere it stays allowed.
    let (_dir, folder) = deals(DEAL);
    let got = call(
        &folder,
        DEAL,
        "app.run(\"replace into log values (1, 'x')\");",
    );
    assert!(got.ok, "{got:?}");
}

#[test]
fn data_that_goes_around_the_rule_takes_no_press_of_logic() {
    let (_dir, folder) = deals(DEAL);
    db(
        &folder,
        "create trigger t after insert on log begin \
         replace into deal values (1, 'a', 'Won'); end;",
    );
    let got = call(
        &folder,
        DEAL,
        "app.run(\"insert into log (note) values ('y')\")",
    );
    let (code, message) = error(&got);
    assert_eq!(code, "refused");
    assert!(message.contains("`replace` goes around"), "{message}");
    assert!(rows(&folder, "select * from log").is_empty());
}
