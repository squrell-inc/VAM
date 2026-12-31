//! An app with screens (full-apps FA-R249 to FA-R261): what a place asks for, its pages, a record
//! that is gone, and the picture of the first screen that is saved.

mod common;

use std::path::Path;

use common::{
    answer, db, error, folder, look_ask, names, prepare_ask, press_ask, request, rows, state,
    trial_ask,
};
use serde_json::{json, Value};
use vam_spec::app_core::{CoreAnswer, CoreAsk, CorePart, PageOf};
use vam_spec::app_place::At;

const APP: &str = "\
root = Page(\"Club\", [menu, Text(\"{data.club.total} members\"), screen])
menu = Nav([people, notes])
";
const PEOPLE: &str = "\
route people(q: text = \"\", page: integer = 1) \"People\"
screen = Table(data.people, [Col(\"Name\", item.name)])
";
const PERSON: &str = "\
route person(id: integer)
screen = Column([Heading(\"{data.person.name}\")])
";
const NOTES: &str = "route notes()\nscreen = Table(data.notes, [Col(\"Note\", item.body)])\n";
const QUERIES: &str = "\
-- name: club :one
select count(*) as total from person;
-- name: people :page 2
select id, name from person where :q = '' or name = :q order by id;
-- name: person :one
select name from person where id = :id;
-- name: notes :many
select body from note order by rowid;
";
const ACTIONS: &str = "\
-- name: join (name: text) :free \"Added {name}\"
insert into person (name) values (:name);
-- name: leave (id: integer) :ask \"Deleted\"
delete from person where id = :id;
";
const TABLES: &str = "\
create table person (id integer primary key, name text);
create table note (body text);
";

fn club<'a>(own: &[(&'a str, &'a str)]) -> Vec<(&'a str, &'a str)> {
    let mut files = vec![
        ("app.blocks", APP),
        ("screens/people.blocks", PEOPLE),
        ("screens/person.blocks", PERSON),
        ("screens/notes.blocks", NOTES),
        ("queries.sql", QUERIES),
        ("actions.sql", ACTIONS),
        ("tables.sql", TABLES),
    ];
    for (name, text) in own {
        match files.iter_mut().find(|(known, _)| known == name) {
            Some(file) => file.1 = text,
            None => files.push((name, text)),
        }
    }
    files
}

fn at(screen: &str, values: Value) -> At {
    At {
        screen: screen.to_string(),
        values: values.as_object().unwrap().clone(),
        menu: None,
        back: false,
    }
}

fn placed(mut ask: CoreAsk, place: At) -> CoreAsk {
    match &mut ask {
        CoreAsk::Look { at, .. }
        | CoreAsk::Prepare { at, .. }
        | CoreAsk::Trial { at, .. }
        | CoreAsk::Press { at, .. } => *at = Some(place),
        _ => panic!("no place for {ask:?}"),
    }
    ask
}

fn run(own: &[(&str, &str)], ask: CoreAsk) -> CoreAnswer {
    answer(&request(&club(own), ask))
}

fn look_at(folder: &Path, own: &[(&str, &str)], screen: &str, values: Value) -> CoreAnswer {
    run(own, placed(look_ask(folder), at(screen, values)))
}

fn press_at(folder: &Path, action: &str, values: Value, place: At) -> CoreAnswer {
    run(&[], placed(press_ask(folder, action, values), place))
}

fn core(answer: &CoreAnswer) -> &CorePart {
    answer.core.as_ref().unwrap()
}

/// A data folder with these people.
fn members(people: &[&str]) -> (tempfile::TempDir, std::path::PathBuf) {
    let (dir, folder) = folder();
    db(&folder, TABLES);
    for name in people {
        let name = name.replace('\'', "''");
        db(
            &folder,
            &format!("insert into person (name) values ('{name}')"),
        );
    }
    (dir, folder)
}

fn named(list: &[(i64, &str)]) -> Value {
    list.iter()
        .map(|(id, name)| json!({"id": id, "name": name}))
        .collect()
}

#[test]
fn a_look_asks_only_the_questions_of_its_screen_and_the_frame() {
    let (_dir, folder) = members(&["ann"]);
    // It would fail if it ran.
    let queries = QUERIES.replace(
        "select body from note order by rowid",
        "select json('x') as body",
    );
    let got = run(&[("queries.sql", &queries)], look_ask(&folder));
    assert_eq!(
        state(&got),
        json!({"club": {"total": 1}, "people": named(&[(1, "ann")])})
    );
    let part = core(&got);
    let shown = part.at.as_ref().unwrap();
    assert_eq!(shown.screen, "people");
    assert_eq!(
        Value::Object(shown.values.clone()),
        json!({"q": "", "page": 1})
    );
    assert_eq!(shown.menu.as_deref(), Some("people"));
    assert_eq!((part.old_picture, &part.picture), (false, &None));
}

#[test]
fn each_value_is_bound_with_its_type_and_never_read_as_sql() {
    let (_dir, folder) = members(&["ann", "100% O'Neil"]);
    for (q, found) in [
        ("100% O'Neil", named(&[(2, "100% O'Neil")])),
        ("%", named(&[])),
        ("' or 1=1 --", named(&[])),
        ("ann'; drop table person; --", named(&[])),
    ] {
        let got = look_at(&folder, &[], "people", json!({ "q": q }));
        assert_eq!(state(&got)["people"], found, "{q}");
    }
    assert_eq!(rows(&folder, "select count(*) from person"), [[json!(2)]]);

    let types = "route types(t: text = \"a\", i: integer, n: number, d: date, b: boolean)\n\
                 screen = Text(data.types.t)\n";
    let queries = format!(
        "{QUERIES}-- name: types :one\nselect :t as t, :i as i, typeof(:n) as n, :d as d, \
         typeof(:b) as b, :b as on_off;\n"
    );
    let own = [("screens/types.blocks", types), ("queries.sql", &queries)];
    let values = json!({"t": null, "i": "7", "n": 2, "d": "2026-01-31", "b": true});
    let got = look_at(&folder, &own, "types", values);
    // A null is a value that was left out.
    assert_eq!(
        state(&got)["types"],
        json!({"t": "a", "i": 7, "n": "real", "d": "2026-01-31", "b": "integer", "on_off": 1})
    );
}

#[test]
fn a_place_that_the_files_do_not_know_is_refused_before_anything_is_opened() {
    let (_dir, folder) = folder();
    let menu = At {
        menu: Some("person".into()),
        ..at("people", json!({}))
    };
    for (place, words) in [
        (at("nobody", json!({})), "there is no screen `nobody`"),
        (at("person", json!({})), "value `id`"),
        (at("person", json!({"id": null})), "value `id`"),
        (at("people", json!({"x": 1})), "value `x`"),
        (at("people", json!({"page": "two"})), "value `page`"),
        (menu, "`person` is not a screen in the menu"),
    ] {
        for ask in [
            prepare_ask(&folder),
            press_ask(&folder, "join", json!({"name": "bo"})),
        ] {
            let got = run(&[], placed(ask, place.clone()));
            let (code, message) = error(&got);
            assert_eq!(code, "refused", "{message}");
            assert!(message.contains(words), "{message}");
        }
    }
    assert!(names(&folder).is_empty());
    let plain = answer(&request(
        &[],
        placed(look_ask(&folder), at("people", json!({}))),
    ));
    assert_eq!(
        error(&plain).1,
        "this app has no screens. Nothing was changed."
    );
}

#[test]
fn a_long_list_comes_page_by_page() {
    let page = |page, last, total| PageOf { page, last, total };
    let people = ["a", "b", "c", "d", "e"];
    for (count, asked, expected, shown) in [
        (0, 1, page(1, 1, 0), vec![]),
        (0, 999, page(1, 1, 0), vec![]),
        (2, 1, page(1, 1, 2), vec![1, 2]),
        (3, 1, page(1, 2, 3), vec![1, 2]),
        (3, 2, page(2, 2, 3), vec![3]),
        (5, 0, page(1, 3, 5), vec![1, 2]),
        (5, -4, page(1, 3, 5), vec![1, 2]),
        (5, 999, page(3, 3, 5), vec![5]),
        (5, i64::MAX, page(3, 3, 5), vec![5]),
    ] {
        let (_dir, folder) = members(&people[..count]);
        let got = look_at(&folder, &[], "people", json!({ "page": asked }));
        let ids: Vec<i64> = state(&got)["people"]
            .as_array()
            .unwrap()
            .iter()
            .map(|row| row["id"].as_i64().unwrap())
            .collect();
        assert_eq!(ids, shown, "{count} rows, page {asked}");
        let part = core(&got);
        assert_eq!(part.pages["people"], expected, "{count} rows, page {asked}");
        assert_eq!(part.at.as_ref().unwrap().values["page"], expected.page);
        assert!(part.more.is_empty());
    }
    // The question's own limit and order count.
    let (_dir, folder) = members(&people);
    let queries = QUERIES.replace("order by id;", "order by id desc limit 3;");
    let got = look_at(
        &folder,
        &[("queries.sql", &queries)],
        "people",
        json!({"page": 2}),
    );
    assert_eq!(state(&got)["people"], named(&[(3, "c")]));
    assert_eq!(core(&got).pages["people"], page(2, 2, 3));
}

#[test]
fn a_record_that_is_not_there_is_said_to_be_gone() {
    let (_dir, folder) = members(&["ann"]);
    let got = look_at(&folder, &[], "person", json!({"id": 9}));
    assert_eq!(error(&got), ("not_there", "This is no longer here."));
    assert!(got.core.is_none(), "{got:?}");
    let got = run(
        &[],
        placed(prepare_ask(&folder), at("person", json!({"id": 9}))),
    );
    assert_eq!(error(&got), ("not_there", "This is no longer here."));
    assert_eq!(
        core(&got).picture.as_ref().unwrap()["people"],
        named(&[(1, "ann")])
    );
    // With a default, or a question that counts, nothing is gone.
    let person = PERSON.replace("id: integer", "id: integer = 0");
    let got = look_at(
        &folder,
        &[("screens/person.blocks", &person)],
        "person",
        json!({}),
    );
    assert_eq!(state(&got)["person"], Value::Null);
    let queries = QUERIES.replace(
        "select name from person where id = :id",
        "select count(*) as name from person where id = :id",
    );
    let got = look_at(
        &folder,
        &[("queries.sql", &queries)],
        "person",
        json!({"id": 9}),
    );
    assert_eq!(state(&got)["person"], json!({"name": 0}));
}

#[test]
fn deleting_the_open_record_keeps_the_message_and_saves_the_first_screen() {
    let (_dir, folder) = members(&["ann", "bo"]);
    let got = press_at(
        &folder,
        "leave",
        json!({"id": 1}),
        at("person", json!({"id": 1})),
    );
    assert!(
        got.ok && got.state.is_none() && got.error.is_none(),
        "{got:?}"
    );
    assert_eq!(got.result.as_ref().unwrap().message, "Deleted");
    let part = core(&got);
    assert!(part.gone && !part.old_picture && part.at.is_none() && part.faults.is_empty());
    assert_eq!(
        Value::Object(part.picture.clone().unwrap()),
        json!({
            "club": {"total": 1},
            "people": named(&[(2, "bo")]),
            "_pages": {"people": {"page": 1, "last": 1, "total": 1}},
        })
    );
}

#[test]
fn the_picture_is_the_first_screen_and_only_from_another_place() {
    let (_dir, folder) = members(&["ann"]);
    let join = json!({"name": "bo"});
    // At the first screen with its defaults the data is the picture itself.
    let got = press_at(&folder, "join", join.clone(), at("people", json!({})));
    assert!(state(&got)["people"].is_array());
    assert_eq!(
        (core(&got).picture.clone(), core(&got).old_picture),
        (None, false)
    );
    // A page that is past the end of one page comes back to it.
    let got = run(
        &[],
        placed(prepare_ask(&folder), at("people", json!({"page": 9}))),
    );
    assert_eq!(core(&got).at.as_ref().unwrap().values["page"], 1);
    assert_eq!(
        (core(&got).picture.clone(), core(&got).old_picture),
        (None, false)
    );

    let got = press_at(&folder, "join", join, at("people", json!({"q": "ann"})));
    assert_eq!(state(&got)["people"], named(&[(1, "ann")]));
    let part = core(&got);
    assert!(!part.old_picture);
    let picture = part.picture.as_ref().unwrap();
    assert_eq!(picture["club"], json!({"total": 3}));
    assert_eq!(picture["_pages"]["people"]["total"], 3);
    assert!(picture.get("_more").is_none() && picture.get("person").is_none());

    // A trial gives none of the place's data.
    let (_copy, copy) = common::folder();
    let got = run(
        &[],
        placed(trial_ask(&folder, &copy), at("notes", json!({}))),
    );
    assert!(got.ok && got.state.is_none(), "{got:?}");
    assert!(core(&got).pages.is_empty() && core(&got).picture.is_some());
    // A look saves nothing, so it has none.
    let got = look_at(&folder, &[], "notes", json!({}));
    assert_eq!(
        (core(&got).picture.clone(), core(&got).old_picture),
        (None, true)
    );
}

#[test]
fn a_prepare_that_ran_changes_has_the_picture_too() {
    let (_dir, folder) = members(&["ann"]);
    let tables = TABLES.replace("body text", "body text, at text");
    let own = [
        ("tables.sql", tables.as_str()),
        (
            "changes/001-at.sql",
            "alter table note add column at text;\n",
        ),
    ];
    let got = run(
        &own,
        placed(prepare_ask(&folder), at("person", json!({"id": 9}))),
    );
    assert!(got.ok && got.state.is_none(), "{got:?}");
    let part = core(&got);
    assert!(part.gone && part.picture.is_some(), "{got:?}");
    assert_eq!(part.changes, ["changes/001-at.sql"]);
}

#[test]
fn a_first_screen_that_fails_or_is_too_large_leaves_the_old_picture() {
    for people in [
        // Fails once there are two.
        "select id, json(case when (select count(*) from person) > 1 then 'x' else '1' end) as \
         name from person where :q = '' or name = :q order by id",
        // Over 256 KB once there are two.
        "select id, hex(zeroblob(case when (select count(*) from person) > 1 then 100000 else 1 \
         end)) as name from person where :q = '' or name = :q order by id",
    ] {
        let (_dir, folder) = members(&["ann"]);
        let queries = QUERIES.replace(
            "select id, name from person where :q = '' or name = :q order by id",
            people,
        );
        let ask = press_ask(&folder, "join", json!({"name": "bo"}));
        let got = run(
            &[("queries.sql", &queries)],
            placed(ask, at("notes", json!({}))),
        );
        assert_eq!(state(&got)["notes"], json!([]));
        assert_eq!(got.result.as_ref().unwrap().message, "Added bo");
        let part = core(&got);
        assert!(part.old_picture && part.picture.is_none(), "{people}");
    }
}

#[test]
fn a_place_that_fails_after_a_press_still_saves_the_first_screen() {
    let (_dir, folder) = members(&["ann"]);
    let queries = QUERIES.replace(
        "select body from note order by rowid",
        "select json('x') as body",
    );
    let ask = press_ask(&folder, "join", json!({"name": "bo"}));
    let got = run(
        &[("queries.sql", &queries)],
        placed(ask, at("notes", json!({}))),
    );
    assert!(got.ok && got.state.is_none(), "{got:?}");
    assert_eq!(core(&got).faults.len(), 1);
    assert!(core(&got).picture.is_some() && !core(&got).old_picture);
}

#[test]
fn a_check_runs_each_question_with_the_values_of_every_screen_that_uses_it() {
    let check = |own: &[(&str, &str)]| run(own, CoreAsk::Check { old: None });
    assert!(check(&[]).ok);
    // Without a default: nothing, zero, today or false, each with its type.
    let types = "route types(t: text, i: integer, n: number, d: date, b: boolean)\n\
                 screen = Text(data.types.v)\n";
    let queries = format!(
        "{QUERIES}-- name: types :one\nselect case when :t = '' and :i = 0 and typeof(:n) = \
         'real' and :n = 0 and :d = date('now') and :b = 0 then 1 else json('x') end as v;\n"
    );
    let got = check(&[("screens/types.blocks", types), ("queries.sql", &queries)]);
    assert!(got.ok, "{got:?}");

    // It fails with the value of the third screen only.
    let screen = |name: &str, value: &str| {
        format!("route {name}(v: text = \"{value}\")\nscreen = Text(data.shared.v)\n")
    };
    let (first, second, third) = (screen("a1", "1"), screen("a2", "2"), screen("a3", "x"));
    let queries = format!("{QUERIES}-- name: shared :page 5\nselect json(:v) as v order by 1;\n");
    let own = [
        (
            "screens/a1.blocks",
            first.replace("v: text", "page: integer = 1, v: text"),
        ),
        (
            "screens/a2.blocks",
            second.replace("v: text", "page: integer = 1, v: text"),
        ),
        (
            "screens/a3.blocks",
            third.replace("v: text", "page: integer = 1, v: text"),
        ),
    ];
    let mut own: Vec<(&str, &str)> = own.iter().map(|(n, t)| (*n, t.as_str())).collect();
    own.push(("queries.sql", &queries));
    let got = check(&own);
    let faults = common::faults(&got);
    assert_eq!(faults.len(), 1, "{faults:?}");
    assert!(
        faults[0].contains("question shared: malformed JSON"),
        "{faults:?}"
    );
}

/// Logic meets screens: a press of an action in JavaScript answers with its place, and what
/// screens would give logic, route values and `app.go`, is refused until it is built.
#[test]
fn logic_in_an_app_with_screens_gets_nothing_of_a_screen_yet() {
    let (_dir, folder) = members(&["ann"]);
    let logic = "// name: add (name: text) :free \"Added {name}\"\n\
                 function add({ name }) { app.run('insert into person (name) values (:n)', { n: name }) }\n\
                 // name: move () :free\n\
                 function move() { app.run(\"insert into note values ('x')\"); app.go('notes') }\n";
    let own = [("logic/a.js", logic)];
    let press = |action: &str, values: Value| {
        let ask = press_ask(&folder, action, values);
        run(&own, placed(ask, at("people", json!({"q": "bo"}))))
    };
    let got = press("add", json!({"name": "bo"}));
    assert_eq!(state(&got)["people"], named(&[(2, "bo")]));
    assert_eq!(core(&got).at.as_ref().unwrap().screen, "people");

    let got = press("move", json!({}));
    assert_eq!(error(&got).0, "refused", "{got:?}");
    assert!(rows(&folder, "select * from note").is_empty());

    let reading = "// name: total (q: text) :read\nfunction total({ q }) { return q }\n";
    let got = run(&[("logic/r.js", reading)], CoreAsk::Check { old: None });
    let (code, message) = error(&got);
    assert_eq!(code, "app_faults");
    assert!(
        message.contains("can't take the values of a screen yet"),
        "{message}"
    );
}

#[test]
fn a_press_of_logic_answers_at_its_place_as_one_of_sql_does() {
    let (_dir, folder) = members(&["ann", "bob"]);
    let file = "// name: enrol (name: text) :free \"{name} enrolled\"\n\
                function enrol({ name }) {\n\
                  app.run('insert into person (name) values (:name)', { name });\n\
                }\n";
    let own = [("logic/people.js", file)];
    let ask = placed(
        press_ask(&folder, "enrol", json!({"name": "cy"})),
        at("person", json!({"id": 3})),
    );
    let got = run(&own, ask);
    assert!(got.ok, "{got:?}");
    assert_eq!(state(&got)["person"], json!({"name": "cy"}));
    let part = core(&got);
    assert_eq!(part.at.as_ref().unwrap().screen, "person");
    // Another place than the first, so the picture of the first screen goes with it.
    let picture = part.picture.as_ref().unwrap();
    assert_eq!(picture["club"], json!({"total": 3}));
    assert!(picture.get("person").is_none(), "{picture:?}");
}
