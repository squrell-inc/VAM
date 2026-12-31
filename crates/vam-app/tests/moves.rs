//! Logic and screens together (full-apps FA-R289 to FA-R293): where `app.go` goes, which reading
//! logic runs at a place, the route's values that it gets, and what the check runs it with.

mod common;

use std::path::{Path, PathBuf};

use common::{answer, db, error, faults, folder, look_ask, press_ask, request, rows, state};
use serde_json::{json, Value};
use vam_spec::app_core::{CoreAnswer, CoreAsk, CorePart};
use vam_spec::app_place::At;

const APP: &str = "\
root = Page(\"Club\", [menu, screen])
menu = Nav([people, outlook])
";
const PEOPLE: &str =
    "route people() \"People\"\nscreen = Table(data.people, [Col(\"Name\", item.name)])\n";
const PERSON: &str = "route person(id: integer)\nscreen = Text(data.person.name)\n";
const OUTLOOK: &str = "route outlook(months: integer = 3)\nscreen = Text(data.outlook.line)\n";
const QUERIES: &str = "\
-- name: people :many
select id, name from person order by id;
-- name: person :one
select name from person where id = :id;
";
const ACTIONS: &str = "-- name: clear :free\ndelete from person;\n";
const TABLES: &str = "create table person (id integer primary key, name text);\n";
const LOGIC: &str = "\
// name: join (name: text) :free \"{name} added\"
function join({ name }) {
  const id = app.run('insert into person (name) values (:name)', { name });
  app.go('people');
  app.go('person', { id });
}
// name: outlook (months: integer) :read
function outlook({ months }) {
  return { line: typeof months + ' ' + months + ' for the ' + app.by };
}
";

fn club<'a>(own: &[(&'a str, &'a str)]) -> Vec<(&'a str, &'a str)> {
    let mut files = vec![
        ("app.blocks", APP),
        ("screens/people.blocks", PEOPLE),
        ("screens/person.blocks", PERSON),
        ("screens/outlook.blocks", OUTLOOK),
        ("queries.sql", QUERIES),
        ("actions.sql", ACTIONS),
        ("tables.sql", TABLES),
        ("logic/a.js", LOGIC),
    ];
    for (name, text) in own {
        match files.iter_mut().find(|(known, _)| known == name) {
            Some(file) => file.1 = text,
            None => files.push((name, text)),
        }
    }
    files
}

fn run(own: &[(&str, &str)], ask: CoreAsk) -> CoreAnswer {
    answer(&request(&club(own), ask))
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
        CoreAsk::Look { at, .. } | CoreAsk::Press { at, .. } => *at = Some(place),
        _ => panic!("no place for {ask:?}"),
    }
    ask
}

fn core(answer: &CoreAnswer) -> &CorePart {
    answer.core.as_ref().unwrap()
}

/// A data folder with Ann.
fn data() -> (tempfile::TempDir, PathBuf) {
    let (dir, folder) = folder();
    db(&folder, TABLES);
    db(&folder, "insert into person (name) values ('ann')");
    (dir, folder)
}

fn people(folder: &Path) -> usize {
    rows(folder, "select name from person").len()
}

fn shown(answer: &CoreAnswer) -> (&str, Value, Option<&str>, bool) {
    let at = core(answer).at.as_ref().unwrap();
    let values = Value::Object(at.values.clone());
    (&at.screen, values, at.menu.as_deref(), at.back)
}

#[test]
fn app_go_names_the_place_after_the_press() {
    let (_dir, folder) = data();
    let press = press_ask(&folder, "join", json!({"name": "bo"}));
    let got = run(&[], placed(press, at("people", json!({}))));
    assert_eq!(got.result.as_ref().unwrap().message, "bo added");
    // The menu of the place that was sent stays, and there is a way back.
    assert_eq!(
        shown(&got),
        ("person", json!({"id": 2}), Some("people"), true)
    );
    assert_eq!(state(&got), json!({"person": {"name": "bo"}}));
    let part = core(&got);
    assert!(part.went && !part.old_picture);
    assert_eq!(
        part.picture.as_ref().unwrap()["people"][1]["name"],
        json!("bo")
    );

    // Without `at`, both are as for a place that is sent without them.
    let got = run(&[], press_ask(&folder, "join", json!({"name": "cy"})));
    assert_eq!(shown(&got), ("person", json!({"id": 3}), None, false));

    // The same screen is no way back; a press without `app.go` is not moved.
    let stays = "// name: join (name: text) :free\n\
                 function join({ name }) { if (name === 'stay') app.go('people') }\n\
                 // name: outlook (months: integer) :read\n\
                 function outlook() { return {} }\n";
    let stays = [("logic/a.js", stays)];
    for (name, went) in [("stay", true), ("x", false)] {
        let press = press_ask(&folder, "join", json!({ "name": name }));
        let got = run(&stays, placed(press, at("people", json!({}))));
        assert_eq!(
            shown(&got),
            ("people", json!({}), Some("people"), false),
            "{got:?}"
        );
        assert_eq!(core(&got).went, went);
    }
}

fn joining(body: &str) -> String {
    format!(
        "// name: join (name: text) :free\nfunction join({{ name }}) {{\n  \
         app.run('insert into person (name) values (:name)', {{ name }});\n  {body}\n}}\n\
         // name: outlook (months: integer) :read\nfunction outlook() {{ return {{}} }}\n"
    )
}

#[test]
fn a_wrong_call_of_app_go_is_an_error_of_the_logic() {
    for (call, words) in [
        ("app.go('nobody')", "there is no screen `nobody`"),
        ("app.go('person')", "value `id`"),
        ("app.go('person', { id: 'two' })", "value `id`"),
        ("app.go('person', { id: null })", "value `id`"),
        ("app.go('person', { id: 1, x: 2 })", "value `x`"),
        ("app.go('person', { id: 1e30 })", "value `id`"),
        ("app.go('person', [1])", "are an object"),
        ("app.go(1)", "app.go takes the name of a screen"),
        ("app.go('outlook', { months: 'a'.repeat(20000) })", "16 KB"),
    ] {
        let (_dir, folder) = data();
        let logic = joining(call);
        let own = [("logic/a.js", logic.as_str())];
        let got = run(&own, press_ask(&folder, "join", json!({"name": "bo"})));
        let (code, message) = error(&got);
        assert_eq!(code, "refused", "{call}: {message}");
        assert!(message.starts_with("logic/a.js, line 4: "), "{message}");
        assert!(message.contains(words), "{call}: {message}");
        assert_eq!(people(&folder), 1, "{call}");
    }

    // One that is caught changes nothing of what was named before.
    let (_dir, folder) = data();
    let logic = joining("app.go('person', { id: 1 }); try { app.go('nobody') } catch (e) {}");
    let own = [("logic/a.js", logic.as_str())];
    let got = run(&own, press_ask(&folder, "join", json!({"name": "bo"})));
    assert_eq!(shown(&got).0, "person", "{got:?}");
    assert_eq!(people(&folder), 2);
}

#[test]
fn a_record_that_app_go_names_and_that_is_not_there_is_gone() {
    let (_dir, folder) = data();
    let logic = joining("app.go('person', { id: 99 })");
    let own = [("logic/a.js", logic.as_str())];
    let press = press_ask(&folder, "join", json!({"name": "bo"}));
    let got = run(&own, placed(press, at("people", json!({}))));
    assert!(got.ok && got.state.is_none(), "{got:?}");
    assert!(core(&got).gone && core(&got).at.is_none());
    assert_eq!(people(&folder), 2);
}

#[test]
fn reading_logic_has_no_app_go() {
    let logic = LOGIC.replace("return { line:", "app.go('people');\n  return { line:");
    let (_dir, folder) = data();
    let own = [("logic/a.js", logic.as_str())];
    let got = run(
        &own,
        placed(look_ask(&folder), at("outlook", json!({"months": 1}))),
    );
    let said = faults(&got)[0].clone();
    assert!(
        said.contains("reading logic only reads: it can't use app.go"),
        "{said}"
    );
}

#[test]
fn reading_logic_gets_the_values_of_the_route() {
    let (_dir, folder) = data();
    for (values, line) in [
        (json!({}), "number 3 for the screen"),
        (json!({"months": "6"}), "number 6 for the screen"),
    ] {
        let got = run(&[], placed(look_ask(&folder), at("outlook", values)));
        assert_eq!(state(&got), json!({"outlook": {"line": line}}));
    }

    let types = "route types(t: text = \"a\", i: integer, n: number, d: date, b: boolean)\n\
                 screen = Text(data.types.seen)\n";
    let reading = "// name: types (b: boolean, t: text, n: number, d: date) :read\n\
                   function types(v) { return { seen: JSON.stringify(v) } }\n";
    let own = [("screens/types.blocks", types), ("logic/t.js", reading)];
    let values = json!({"i": 1, "n": "2.5", "d": "2026-01-31", "b": true});
    let got = run(&own, placed(look_ask(&folder), at("types", values)));
    let seen = state(&got)["types"]["seen"].clone();
    let seen: Value = serde_json::from_str(seen.as_str().unwrap()).unwrap();
    // Only what it takes.
    assert_eq!(
        seen,
        json!({"b": true, "t": "a", "n": 2.5, "d": "2026-01-31"})
    );
}

#[test]
fn only_the_reading_logic_that_a_place_names_runs_at_it() {
    let (_dir, folder) = data();
    // It fails at every run.
    let logic = LOGIC.replace(
        "return { line:",
        "throw new Error('broken');\n  return { line:",
    );
    let own = [("logic/a.js", logic.as_str())];
    let got = run(&own, look_ask(&folder));
    assert_eq!(
        state(&got),
        json!({"people": [{"id": 1, "name": "ann"}]}),
        "{got:?}"
    );
    let got = run(&own, placed(look_ask(&folder), at("outlook", json!({}))));
    assert!(
        faults(&got)[0].contains("question outlook: broken"),
        "{got:?}"
    );
    // A press there is saved, and says so.
    let press = press_ask(&folder, "clear", json!({}));
    let got = run(&own, placed(press, at("outlook", json!({}))));
    assert!(got.ok && got.state.is_none(), "{got:?}");
    assert!(core(&got).faults[0].to_string().contains("broken"));
    assert_eq!(people(&folder), 0);

    // What the frame names runs at every place.
    let frame = "root = Page(\"Club\", [menu, Text(data.count.line), screen])\n\
                 menu = Nav([people, outlook])\n";
    let count = "// name: count :read\nfunction count() { return { line: 'n' } }\n";
    let own = [("app.blocks", frame), ("logic/c.js", count)];
    let got = run(&own, look_ask(&folder));
    assert_eq!(state(&got)["count"], json!({"line": "n"}));
}

#[test]
fn a_first_screen_whose_reading_logic_fails_leaves_the_old_picture() {
    let (_dir, folder) = data();
    let first = "route people()\nscreen = Text(data.summary.line)\n";
    let summary = "// name: summary :read\nfunction summary() { throw new Error('broken') }\n";
    let own = [("screens/people.blocks", first), ("logic/s.js", summary)];
    let press = press_ask(&folder, "join", json!({"name": "bo"}));
    let got = run(&own, placed(press, at("people", json!({}))));
    assert!(got.ok, "{got:?}");
    assert_eq!(shown(&got).0, "person");
    assert_eq!(state(&got), json!({"person": {"name": "bo"}}));
    assert!(core(&got).old_picture && core(&got).picture.is_none());
}

fn check(own: &[(&str, &str)]) -> CoreAnswer {
    run(own, CoreAsk::Check { old: None })
}

#[test]
fn a_check_runs_reading_logic_with_the_values_of_each_screen() {
    let one = "route one(n: integer, x: number, t: text, b: boolean, d: date, m: integer = 3)\n\
               screen = Text(data.checks.line)\n";
    let two = "route two(n: integer = 7, x: number, t: text, b: boolean, d: date, m: integer)\n\
               screen = Text(data.checks.line)\n";
    let reading = "\
// name: checks (n: integer, x: number, t: text, b: boolean, d: date, m: integer) :read
function checks(v) {
  const stand = v.x === 0 && v.t === '' && v.b === false && v.d === app.today;
  if (!stand || (v.n !== 0 && v.n !== 7) || (v.m !== 3 && v.m !== 0)) {
    throw new Error(JSON.stringify(v));
  }
  return { line: 'ok', [v.n === 7 ? 'second' : 'first']: 1 };
}
";
    let sample = "insert into person (name) values ('ann');\n";
    let own = [
        ("screens/one.blocks", one),
        ("screens/two.blocks", two),
        ("logic/c.js", reading),
        ("sample.sql", sample),
    ];
    let got = check(&own);
    assert!(got.ok, "{got:?}");
    // The shape has what each screen's run gave.
    let shape = &core(&got).shapes["checks"]["properties"];
    assert!(
        shape.get("first").is_some() && shape.get("second").is_some(),
        "{shape}"
    );

    // One that fails with the values of one screen only is told once.
    let failing = reading.replace("(v.m !== 3 && v.m !== 0)", "v.m === 0");
    let own = [
        ("screens/one.blocks", one),
        ("screens/two.blocks", two),
        ("logic/c.js", failing.as_str()),
        ("sample.sql", sample),
    ];
    let got = check(&own);
    let said = faults(&got);
    assert_eq!(said.len(), 1, "{said:?}");
    assert!(said[0].contains("question checks: "), "{said:?}");
}

#[test]
fn a_check_finds_a_mistake_in_a_second_file_and_one_of_empty_tables_only() {
    let second = "// name: later :free\nfunction later() {\n  return (;\n}\n";
    let got = check(&[("logic/b.js", second)]);
    let said = faults(&got);
    assert!(said[0].starts_with("logic/b.js, line 3: "), "{said:?}");

    let logic = LOGIC.replace(
        "return { line:",
        "const first = app.one('select name from person');\n  return { line: first.name +",
    );
    let sample = "insert into person (name) values ('ann');\n";
    let got = check(&[("logic/a.js", &logic), ("sample.sql", sample)]);
    let said = faults(&got);
    assert!(
        said[0].starts_with("logic/a.js, line 10, question outlook: "),
        "{said:?}"
    );
}
