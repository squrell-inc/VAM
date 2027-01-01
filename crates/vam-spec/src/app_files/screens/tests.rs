use crate::blocks::parse;
use serde_json::json;

use super::super::{is_app_file, is_change_file, read, App, Files};
use super::*;
use crate::app_core::Fault;

fn files(list: &[(&str, &str)]) -> Files {
    list.iter()
        .map(|(name, text)| (name.to_string(), text.to_string()))
        .collect()
}

fn club() -> Files {
    files(&[
        (
            "app.blocks",
            "root = Page(\"Club\", [menu, Text(data.club.line), screen])\n\
             entries = [people, notes]\n\
             menu = Nav(entries, icons: {people: \"home\"})\n",
        ),
        (
            "screens/people.blocks",
            "# the list\nroute people(q: text = \"\", page: integer = 1) \"Members\"\n\
             screen = Table(data.people, [Col(\"Name\", item.name)], empty: \"{data.here.q}\")\n",
        ),
        (
            "screens/person.blocks",
            "route person(id: integer)\nscreen = Column([Heading(\"{data.person.name}\")])\n",
        ),
        (
            "screens/notes.blocks",
            "route notes()\nscreen = Table(data.notes, [Col(\"Note\", item.body)])\n",
        ),
        (
            "queries.sql",
            "-- name: club :one\nselect count(*) as line from person;\n",
        ),
        (
            "queries/people.sql",
            "-- name: people :page 2\nselect id, name from person where name = :q order by id;\n\
             -- name: person :one\nselect name from person where id = :id;\n",
        ),
        (
            "queries/notes.sql",
            "-- name: notes :many\nselect body from note;\n",
        ),
        (
            "actions/notes.sql",
            "-- name: note_add (body: text) :free\ninsert into note (body) values (:body);\n",
        ),
        (
            "tables.sql",
            "-- one row per member\n-- moves: person.name a > b\ncreate table person (id integer, name text);\n\
             create table note (body text); -- moves: note.body \"a b\" > c | d, c > d\n",
        ),
    ])
}

fn with(file: &str, text: &str) -> Files {
    let mut files = club();
    files.insert(file.to_string(), text.to_string());
    files
}

fn said(files: &Files) -> Vec<String> {
    match read(files) {
        Ok(app) => panic!("accepted: {app:?}"),
        Err(faults) => faults.iter().map(Fault::to_string).collect(),
    }
}

fn has(files: &Files, words: &[&str]) {
    let said = said(files);
    assert!(
        said.iter()
            .any(|line| words.iter().all(|w| line.contains(w))),
        "{words:?} not in {said:#?}"
    );
}

fn good(files: &Files) -> App {
    read(files).unwrap_or_else(|faults| panic!("{faults:#?}"))
}

#[test]
fn an_app_with_screens_is_read() {
    let app = good(&club());
    assert_eq!(app.first.as_deref(), Some("people"));
    assert_eq!(app.frame, ["club"]);
    let screens: Vec<_> = app
        .screens
        .iter()
        .map(|s| (s.name.as_str(), s.title.as_str(), s.in_menu))
        .collect();
    assert_eq!(
        screens,
        [
            ("notes", "Notes", true),
            ("people", "Members", true),
            ("person", "Person", false)
        ]
    );
    assert_eq!(app.screens[1].questions, ["people"]);
    assert_eq!(app.screens[2].questions, ["person"]);
    let names: Vec<_> = app
        .questions
        .iter()
        .map(|q| (q.name.as_str(), q.file.as_str(), q.many, q.page))
        .collect();
    assert_eq!(
        names,
        [
            ("club", "queries.sql", false, None),
            ("notes", "queries/notes.sql", true, None),
            ("people", "queries/people.sql", true, Some(2)),
            ("person", "queries/people.sql", false, None),
        ]
    );
    assert_eq!(app.actions[0].file, "actions/notes.sql");
    assert!(app.warnings.is_empty(), "{:?}", app.warnings);
    // The moves are rules, and no note of the table.
    assert_eq!(app.steps.len(), 2);
    assert_eq!(app.steps[1].allowed[0].0, "a b");
    assert_eq!(app.steps[1].allowed[0].1, ["c", "d"]);
    assert_eq!(
        app.notes["person"].note.as_deref(),
        Some("one row per member")
    );
    assert!(app.notes["person"].columns.is_empty() && !app.notes.contains_key("note"));
}

#[test]
fn an_app_without_screens_keeps_its_own_faults() {
    let mut files = club();
    files.retain(|name, _| !name.starts_with("screens/"));
    has(&files, &["a name and `:many` or `:one`"]);
    has(&files, &["only an action takes values"]);
}

#[test]
fn names_are_used_once_over_all_files() {
    let files = with("queries/more.sql", "-- name: club :one\nselect 1;\n");
    has(
        &files,
        &["queries/more.sql, line 1", "first in queries.sql, line 1"],
    );
    let files = with(
        "actions.sql",
        "-- name: note_add :free\ndelete from note;\n",
    );
    has(
        &files,
        &["actions/notes.sql", "first in actions.sql, line 1"],
    );
}

#[test]
fn a_kind_needs_a_file_and_folder_names_are_checked() {
    let mut files = club();
    files.retain(|name, _| !name.starts_with("actions/"));
    has(&files, &["actions.sql: the file is missing"]);
    for name in ["screens/A.blocks", "queries/a-b.sql", "actions/x/y.sql"] {
        assert!(!is_app_file(name));
        has(&with(name, ""), &[name, "not the name of a file"]);
    }
    assert!(is_change_file("changes/001-a.sql"));
    assert!(!is_change_file("screens/people.blocks") && !is_change_file("queries.sql"));
}

#[test]
fn each_wrong_route_says_what_is_wrong() {
    let cases = [
        ("screen = Column([])", "not the route"),
        ("route other()\nscreen = Column([])", "called `other`"),
        (
            "route person(id: integer)\nroute person()\n",
            "second route",
        ),
        ("route person(menu: text)\n", "kept free"),
        ("route person(when: date)\n", "kept free"),
        ("route person(span: integer)\n", "kept free"),
        ("route person(id: integer = null)\n", "is null"),
        ("route person(id: integer) Title\n", "not expected"),
        (
            "route person(id: integer)\nscreen = (",
            "screens/person.blocks, line 2",
        ),
    ];
    for (text, words) in cases {
        has(&with("screens/person.blocks", text), &[words]);
    }
    has(
        &with("screens/here.blocks", "route here()\n"),
        &["can't be called `here`"],
    );
}

#[test]
fn values_and_pages_of_questions_fit_their_screens() {
    let query = |text: &str| with("queries/notes.sql", &format!("-- name: notes {text};\n"));
    has(
        &query(":many\nselect :x"),
        &["`:x`", "`notes`", "no value `x`"],
    );
    has(&query(":page\nselect 1"), &["`:page` needs a number"]);
    has(&query(":page 0\nselect 1"), &["`:page` needs a number"]);
    has(&query(":page 201\nselect 1"), &["`:page` needs a number"]);
    has(
        &query(":page 5\nselect 1 order by 1"),
        &["page: integer = 1"],
    );
    has(
        &with("queries.sql", "-- name: club :one\nselect :q;\n"),
        &["a question of the frame takes none"],
    );
    // Two screens with another type, and two paged questions in one screen.
    let mut files = with(
        "screens/notes.blocks",
        "route notes(q: integer = 1)\nscreen = Column([Text(data.people)])\n",
    );
    has(&files, &["`q` is integer", "and string"]);
    files = with(
        "screens/people.blocks",
        "route people(q: text = \"\", page: integer = 1)\n\
         screen = Column([Text(data.people), Text(data.notes)])\n",
    );
    files.insert(
        "queries/notes.sql".into(),
        "-- name: notes :page 3\nselect 1 order by 1;\n".into(),
    );
    has(&files, &["two questions with `:page`"]);
}

#[test]
fn an_unused_question_and_a_page_without_order_warn() {
    let app = good(&with(
        "queries/notes.sql",
        "-- name: notes :many\nselect body from note;\n-- name: lone :many\nselect 1;\n",
    ));
    assert_eq!(app.warnings.len(), 1);
    assert!(app.warnings[0].to_string().contains("no screen uses"));
    let app = good(&with(
        "queries/people.sql",
        "-- name: people :page 2\nselect name from person where name = :q;\n\
         -- name: person :one\nselect name from person where id = :id;\n",
    ));
    assert!(app.warnings[0].to_string().contains("no `order by`"));
}

#[test]
fn questions_are_found_wherever_a_page_names_them() {
    let program = parse(
        "a = Column([Text(\"{{data.no}} {data.one} {money(data.two.x)}\"), \
         Table(data.three, [Col(\"c\", item.x, when: data.four.n > 0)])], k: {m: data.five})\n\
         b = Text(data.here.q)\n",
    )
    .unwrap();
    assert_eq!(
        questions_of(&program),
        ["one", "two", "three", "four", "five"]
    );
}

#[test]
fn the_route_line_is_left_empty() {
    assert_eq!(screen_source("# a\nroute x()\ny = 1\n"), "# a\n\ny = 1\n");
    assert_eq!(screen_source("y = 1"), "y = 1");
}

#[test]
fn wrong_moves_lines_are_faults() {
    let cases = [
        (
            "person.name a > b\n-- moves: person.name b > c",
            "second line",
        ),
        ("person.name a > b | b", "written twice"),
        ("person.name a b > c", "a step is"),
        ("person a > b", "not `table.column`"),
        ("person.name \"a > b", "quote"),
    ];
    for (line, words) in cases {
        let tables = format!(
            "-- moves: {line}\ncreate table person (name text);\ncreate table note (body text);\n"
        );
        has(&with("tables.sql", &tables), &["tables.sql", words]);
    }
}

#[test]
fn an_app_holds_so_many_files_screens_and_actions() {
    let mut many = club();
    let screens = (0..38).map(|i| {
        (
            format!("screens/s{i:02}.blocks"),
            format!("route s{i:02}()\n"),
        )
    });
    many.extend(screens);
    has(&many, &["at most 40 screens"]);
    let mut many = club();
    many.extend((0..92).map(|i| {
        (
            format!("queries/q{i:02}.sql"),
            format!("-- name: q{i:02} :one\nselect 1;\n"),
        )
    }));
    has(&many, &["at most 100 files"]);
    let actions: String = (0..64)
        .map(|i| format!("-- name: a{i} :free\ndelete from note;\n"))
        .collect();
    has(&with("actions.sql", &actions), &["at most 64 actions"]);
    let actions: String = (0..63)
        .map(|i| format!("-- name: a{i} :free\ndelete from note;\n"))
        .collect();
    good(&with("actions.sql", &actions));
}

#[test]
fn page_json_pins_the_screens() {
    let app = good(&club());
    let made = crate::small_app::page_json(&app, &Default::default(), 10);
    assert_eq!(made["first"], json!("people"));
    assert_eq!(
        made["screens"]["person"],
        json!({"title": "Person", "menu": false,
               "values": {"id": {"type": "integer", "required": true}}})
    );
    let at = crate::app_place::first(&made).unwrap();
    assert_eq!(at.menu.as_deref(), Some("people"));
    crate::app_manifest::validate(&made, 30).unwrap();
}

/// An app with its own `page.json` keeps 32 actions (FA-R241).
#[test]
fn an_old_app_keeps_32_actions() {
    let page = |n: usize| {
        let actions: serde_json::Map<String, serde_json::Value> =
            (0..n).map(|i| (format!("a{i}"), json!({}))).collect();
        json!({"v": 1, "format": "blocks/1", "page": "p.blocks",
               "handler": {"command": ["python3", "h.py"]}, "actions": actions})
    };
    crate::app_manifest::validate(&page(32), 30).unwrap();
    assert!(crate::app_manifest::validate(&page(33), 30).is_err());
}

#[test]
fn lists_that_name_each_other_are_gone_into_once() {
    let many = |name: &str| vec![name; 200].join(", ");
    let frame = format!("root = Stack([Nav(a)])\na = [{}, people]\n", many("a"));
    let program = parse(&frame).expect("parses");
    let screens = HashSet::from(["people"]);
    assert_eq!(menu(&program, &screens), ["people"]);
}

#[test]
fn a_long_chain_of_operators_is_refused_and_not_walked() {
    let chain = format!("root = {}1\n", "1+".repeat(20_000));
    let mut faults = Faults::default();
    assert!(program("screens/a.blocks", &chain, &mut faults).is_none());
    assert!(faults.listed()[0].wrong.contains("too many operators"));
    assert!(parse_inner(&format!("{}1", "1+".repeat(20_000))).is_err());
    assert!(parse(&format!("root = {}1\nnext = 1+1\n", "1+".repeat(96))).is_ok());
}

#[test]
fn a_file_over_the_page_limit_is_not_parsed() {
    let long = format!("# {}\n", "x".repeat(MAX_APP_SOURCE_BYTES));
    let mut faults = Faults::default();
    assert!(program("screens/a.blocks", &long, &mut faults).is_none());
    assert!(faults.listed()[0].wrong.contains("over 65536 bytes"));
}

#[test]
fn a_route_takes_no_list() {
    let files = with(
        "screens/many.blocks",
        "route many(rows: list(what: text))\nscreen = Column([Text(data.club)])\n",
    );
    has(&files, &["screens/many.blocks", "`rows` is a list"]);
}
