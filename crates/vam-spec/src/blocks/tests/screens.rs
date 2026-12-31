//! The check of an app with screens (full-apps FA-R243 to FA-R248, FA-R253).

use super::render::PNG;
use crate::app_ask::Column;
use crate::app_core::MAX_FAULTS;
use crate::app_files::{read, App, Files};
use crate::app_place;
use crate::blocks::{
    catalog, check_screen, render_at, share_look, CheckOptions, Checked, Kind, Theme,
};
use crate::small_app::{page_faults, page_json, warning_line};
use serde_json::{json, Value};
use std::collections::BTreeMap;
use vam_page::CleanPage;

const FRAME: &str = "root = Page(\"Club\", [menu, Text(data.club.line), screen])\n\
    menu = Nav([people, notes], icons: {people: \"home\", notes: \"calendar\"})\n";

const PEOPLE: &str = r#"route people(q: text = "", page: integer = 1) "People"
screen = Column([search, list, pages])
search = Form("go_people", [Input("q", "Name", value: data.here.q)], submit: "Search")
list = Table(data.people, [Col("Name", item.name)], actions: [Go("Open", person, id: item.id)], empty: "No one found")
pages = Pages(data.people)
"#;

const PERSON: &str = r#"route person(id: integer) "Person"
screen = Column([Back(), Text(data.person.name), rename, remove, find])
rename = Form("rename", [Input("name", "New name", required: true)], submit: "Rename person", values: {id: data.person.id})
remove = Button("Delete", "remove", values: {id: data.person.id}, confirm: "Delete this person?", tone: "danger")
find = Form("go_people", [Input("q", "Name")], submit: "Find")
"#;

const NOTES: &str = r#"route notes() "Notes"
screen = Column([Table(data.notes, [Col("Note", item.body)]), all, add, seed])
all = Go("All people", people)
add = Form("note_add", [Input("body", "Note", required: true)], submit: "Add note")
seed = Button("Add the first five", "seed")
"#;

fn club() -> Files {
    let files = [
        ("app.blocks", FRAME),
        ("screens/people.blocks", PEOPLE),
        ("screens/person.blocks", PERSON),
        ("screens/notes.blocks", NOTES),
        (
            "queries.sql",
            "-- name: club :one\nselect count(*) || ' members' as line from person;\n\n\
             -- name: people :page 2\nselect id, name from person\n\
             where instr(lower(name), lower(:q)) > 0 order by name, id;\n\n\
             -- name: person :one\nselect id, name from person where id = :id;\n\n\
             -- name: notes :many\nselect id, body from note order by id;\n",
        ),
        (
            "actions.sql",
            "-- name: seed :free\ninsert into person (name) values ('Ada');\n\n\
             -- name: rename (id: integer, name: text) :free\n\
             update person set name = :name where id = :id;\n\n\
             -- name: remove (id: integer) :ask\ndelete from person where id = :id;\n\n\
             -- name: note_add (body: text) :free\ninsert into note (body) values (:body);\n",
        ),
        (
            "tables.sql",
            "create table person (id integer primary key, name text not null);\n\
             create table note (id integer primary key, body text not null);\n",
        ),
    ];
    files
        .into_iter()
        .map(|(name, text)| (name.to_string(), text.to_string()))
        .collect()
}

fn columns() -> BTreeMap<String, Vec<Column>> {
    let of = |names: &[(&str, &str)]| {
        names
            .iter()
            .map(|(name, kind)| Column {
                name: name.to_string(),
                kind: kind.to_string(),
                note: None,
            })
            .collect()
    };
    let person = [("id", "INTEGER"), ("name", "TEXT")];
    BTreeMap::from([
        ("club".to_string(), of(&[("line", "TEXT")])),
        ("people".to_string(), of(&person)),
        ("person".to_string(), of(&person)),
        (
            "notes".to_string(),
            of(&[("id", "INTEGER"), ("body", "TEXT")]),
        ),
    ])
}

fn run(files: &Files) -> (App, Result<Checked, Vec<String>>) {
    let app = read(files).expect("the files are read");
    let made = page_json(&app, &columns(), 60);
    let checked = page_faults(files, &app, &made)
        .map_err(|faults| faults.iter().map(ToString::to_string).collect());
    (app, checked)
}

/// The club with `old` of `file` written as `new`.
fn with(file: &str, old: &str, new: &str) -> Files {
    let mut files = club();
    let text = files[file].clone();
    assert!(text.contains(old), "{file} has no {old}");
    files.insert(file.into(), text.replacen(old, new, 1));
    files
}

fn faults(files: &Files) -> Vec<String> {
    run(files).1.expect_err("faults")
}

fn warnings(files: &Files) -> Vec<String> {
    let checked = run(files).1.expect("no fault");
    checked.warnings.iter().map(warning_line).collect()
}

#[track_caller]
fn one_fault(files: &Files, start: &str, part: &str) {
    let faults = faults(files);
    assert!(
        faults.len() == 1 && faults[0].starts_with(start) && faults[0].contains(part),
        "one fault `{start}` with `{part}`: {faults:#?}"
    );
}

#[test]
fn the_club_passes_without_a_warning() {
    assert_eq!(warnings(&club()), [""; 0]);
    let checked = run(&club()).1.unwrap();
    assert_eq!(checked.actions, ["note_add", "remove", "rename", "seed"]);
    assert_eq!(checked.asking_actions, ["remove"]);
}

/// FA-R247, FA-R253: the two faults of the scenario come together.
#[test]
fn a_wrong_move_names_its_file_line_and_what_the_route_takes() {
    let mut files = with("screens/people.blocks", "id: item.id", "ident: item.id");
    files.insert(
        "screens/notes.blocks".into(),
        NOTES.replace("people)", "peple)"),
    );
    let faults = faults(&files);
    assert_eq!(faults.len(), 3, "{faults:#?}");
    assert!(
        faults[0].starts_with("screens/notes.blocks, line 3: "),
        "{faults:#?}"
    );
    assert!(faults[0].contains("people"), "{faults:#?}");
    for fault in &faults[1..] {
        assert!(
            fault.starts_with("screens/people.blocks, line 4: "),
            "{faults:#?}"
        );
        assert!(fault.contains("It takes: id"), "{faults:#?}");
    }
}

#[test]
fn each_wrong_move_is_a_fault() {
    let p = "screens/people.blocks";
    let at = "screens/people.blocks, line ";
    one_fault(&with(p, "id: item.id", "id: \"x\""), at, "is integer");
    one_fault(
        &with(p, "id: item.id", "id: data.club.line"),
        at,
        "data.club.line is string",
    );
    one_fault(
        &with(p, "\"go_people\"", "\"go_poeple\""),
        at,
        "no screen named 'poeple'",
    );
    one_fault(
        &with(p, "Input(\"q\",", "Input(\"query\","),
        at,
        "no value `query`",
    );
    one_fault(
        &with(
            p,
            "Input(\"q\", \"Name\", value: data.here.q)",
            "Number(\"q\", \"Name\")",
        ),
        at,
        "Number sends number",
    );
    one_fault(
        &with(p, "submit: \"Search\"", "confirm: \"Sure?\""),
        at,
        "has no `confirm`",
    );
    one_fault(
        &with(p, "submit: \"Search\"", "tone: \"danger\""),
        at,
        "has no `tone`",
    );
    one_fault(
        &with(p, "Pages(data.people)", "Pages(data.notes)"),
        at,
        "`:page`",
    );
    one_fault(
        &with(
            "screens/person.blocks",
            "[Input(\"q\", \"Name\")]",
            "[Input(\"page\", \"P\")]",
        ),
        "screens/person.blocks, line 5: ",
        "Input sends string",
    );
    // A move is no press: a Button can't name it.
    one_fault(
        &with(
            p,
            "pages = Pages(data.people)",
            "pages = Button(\"b\", \"go_notes\")",
        ),
        at,
        "go_notes",
    );
}

#[test]
fn a_value_without_default_must_be_given() {
    let files = with("screens/notes.blocks", "people)", "person)");
    one_fault(
        &files,
        "screens/notes.blocks, line 3: ",
        "needs the value `id`",
    );
}

#[test]
fn go_stands_where_a_button_may() {
    let files = with(
        "screens/notes.blocks",
        "all = Go(\"All people\", people)",
        "all = Menu([Go(\"All\", people, icon: \"home\", quiet: true)])",
    );
    assert_eq!(warnings(&files), [""; 0]);
}

#[test]
fn the_frame_shows_the_screen_once_and_not_in_a_list() {
    let f = "app.blocks";
    one_fault(&with(f, ", screen]", "]"), "app.blocks: ", "0 times");
    one_fault(
        &with(f, ", screen]", ", screen, screen]"),
        "app.blocks, line 1: ",
        "2 times",
    );
    for inside in ["Dialog(\"d\", [screen])", "List(data.notes, screen)"] {
        one_fault(
            &with(f, ", screen]", &format!(", {inside}]")),
            "app.blocks, line 1: ",
            "can't stand",
        );
    }
}

#[test]
fn the_frame_has_one_nav_of_screens() {
    let f = "app.blocks";
    let nav = "Nav([people, notes], icons: {people: \"home\", notes: \"calendar\"})";
    let at = "app.blocks, line 2: ";
    one_fault(&with(f, "[menu, ", "["), "app.blocks: ", "has no menu");
    one_fault(
        &with(f, nav, "Nav([people, peple])"),
        at,
        "no screen named 'peple'",
    );
    one_fault(&with(f, nav, "Nav([person])"), at, "has no default");
    one_fault(&with(f, nav, "Nav([people, people])"), at, "twice");
    one_fault(&with(f, nav, "Nav([])"), at, "1 to 8");
    one_fault(
        &with(f, "notes: \"calendar\"", "person: \"user\""),
        at,
        "no screen of the menu",
    );
    one_fault(&with(f, "\"calendar\"", "\"no-such\""), at, "no-such");
    one_fault(
        &with(f, nav, "Nav([Screen(\"A\", [Text(\"a\")])])"),
        at,
        "route people()",
    );
    one_fault(
        &with(f, "[menu, ", "[menu, Nav([notes]), "),
        "app.blocks, line 1: ",
        "one Nav",
    );
    one_fault(&with(f, "[menu, ", "[Card([menu]), "), at, "Row or Column");
    one_fault(
        &with("screens/notes.blocks", "all, add", "Nav([notes]), all, add"),
        "screens/notes.blocks, line 2: ",
        "not in a screen",
    );
    for ok in [
        with(f, "[menu, ", "[Row([menu]), "),
        with(f, "[menu, ", "[Column([menu]), "),
        with(
            f,
            nav,
            "Nav(list, counts: {notes: 3})\nlist = [people, notes]",
        ),
    ] {
        let found = run(&ok).1;
        assert!(found.is_ok(), "{:?}", found.err());
    }
}

#[test]
fn here_holds_the_values_of_the_open_route_only() {
    one_fault(
        &with(
            "screens/notes.blocks",
            "all, add",
            "Text(data.here.q), all, add",
        ),
        "screens/notes.blocks, line 2: ",
        "no field 'q'",
    );
    one_fault(
        &with("app.blocks", "data.club.line", "data.here.q"),
        "app.blocks, line 1: ",
        "value of one screen",
    );
    assert_eq!(
        warnings(&with("app.blocks", "data.club.line", "data.here.screen")),
        ["app.blocks: actions.sql action 'none' is not used"; 0]
    );
}

#[test]
fn a_fault_of_the_frame_comes_once_and_at_most_twenty_of_all_screens() {
    one_fault(
        &with("app.blocks", "data.club.line", "data.club.lin"),
        "app.blocks, line 1: ",
        "lin",
    );
    let mut files = club();
    for (name, text) in [
        ("screens/people.blocks", PEOPLE),
        ("screens/notes.blocks", NOTES),
    ] {
        let many: Vec<String> = (0..15)
            .map(|i| format!("x{i} = Text(data.no{i})"))
            .collect();
        let names: Vec<String> = (0..15).map(|i| format!("x{i}")).collect();
        let text = text.replace(
            "screen = Column([",
            &format!("screen = Column([{}, ", names.join(", ")),
        );
        files.insert(name.into(), format!("{text}{}\n", many.join("\n")));
    }
    let faults = faults(&files);
    assert_eq!(faults.len(), MAX_FAULTS);
    assert!(faults[0].starts_with("screens/notes.blocks"), "{faults:#?}");
    assert!(
        faults[19].starts_with("screens/people.blocks"),
        "{faults:#?}"
    );
}

#[test]
fn names_of_the_frame_and_of_a_screen_are_apart() {
    let files = with("screens/notes.blocks", "all, add", "menu, all, add");
    one_fault(
        &files,
        "screens/notes.blocks, line 2: ",
        "no statement named 'menu'",
    );
}

/// FA-R245
#[test]
fn a_screen_that_nothing_leads_to_is_warned_about() {
    let files = with(
        "screens/people.blocks",
        "actions: [Go(\"Open\", person, id: item.id)], ",
        "",
    );
    assert_eq!(
        warnings(&files),
        ["screens/person.blocks, line 1: no menu entry, Go or form leads to the screen `person` \
          from the first screen. Add a Go to it, or remove the file"]
    );
}

#[test]
fn an_app_without_screens_has_none_of_it() {
    let mut files = club();
    files.retain(|name, _| !name.starts_with("screens/"));
    files.insert(
        "queries.sql".into(),
        "-- name: notes :many\nselect id, body from note;\n".into(),
    );
    for (screen, part) in [
        (
            "root = Page(\"S\", [Go(\"a\", people)])",
            "no component 'Go'",
        ),
        ("root = Page(\"S\", [Back()])", "no component 'Back'"),
        (
            "root = Page(\"S\", [Text(data.here.back)])",
            "no field 'here'",
        ),
        (
            "root = Page(\"S\", [Nav([people])])",
            "no statement named 'people'",
        ),
        (
            "root = Page(\"S\", [screen])",
            "no statement named 'screen'",
        ),
    ] {
        files.insert("app.blocks".into(), format!("{screen}\n"));
        let faults = faults(&files);
        assert!(
            faults.iter().any(|f| f.contains(part)),
            "{screen}: {faults:#?}"
        );
        assert!(
            faults
                .iter()
                .all(|f| !f.contains("Go(") && !f.contains("Back,")),
            "{faults:#?}"
        );
    }
    let nav = catalog().unwrap().component("Nav").unwrap().signature();
    assert_eq!(nav, "Nav(screens)");
}

/// The place that `sent` names, drawn with the data.
fn drawn_at(files: &Files, sent: Value, data: Value) -> CleanPage {
    let app = read(files).unwrap();
    let manifest = page_json(&app, &columns(), 30);
    let at = app_place::check(&manifest, &sent).unwrap();
    let screen = &files[&format!("screens/{}.blocks", at.screen)];
    let opts = CheckOptions {
        kind: Kind::App,
        files: None,
        app: Some(&app),
        stored: false,
    };
    let checked = check_screen(&files["app.blocks"], screen, &at.screen, &manifest, &opts)
        .0
        .unwrap_or_else(|f| panic!("{:?}", f.issues));
    render_at(
        &checked,
        &data,
        Some(&at),
        &Theme::default(),
        &super::render::Files::default(),
    )
    .unwrap_or_else(|i| panic!("{i:?}"))
}

fn people_data(page: u32, last: u32) -> Value {
    json!({
        "club": {"line": "2 members"},
        "people": [{"id": 1, "name": "Ada"}, {"id": null, "name": "Bo"}],
        "_pages": {"people": {"page": page, "last": last, "total": 5}},
    })
}

/// FA-R244, FA-R246, FA-R248
#[test]
fn a_screen_draws_its_menu_moves_and_pages() {
    let page = drawn_at(
        &club(),
        json!({"screen": "people", "values": {"q": "a", "page": 2}}),
        people_data(2, 3),
    );
    let body = &page.body;
    assert!(body.contains("vam-b-shell") && !body.contains("data-vam-go"));
    for part in [
        r#"data-vam-action="go_people" name="menu" value="people""#,
        r#"data-vam-action="go_notes" name="menu" value="notes""#,
        r#"data-vam-action="go_person""#,
        r#"name="id" value="1""#,
        r#"name="id" value="""#,
        "Page 2 of 3",
        r#"name="page" value="1""#,
        r#"name="page" value="3""#,
        r#"name="q" value="a""#,
    ] {
        assert!(body.contains(part), "{part}: {body}");
    }
    assert_eq!(body.matches("aria-current").count(), 1);
    assert!(page.css.contains(".vam-b-pages") && page.css.contains("[data-vam-widget]"));
    if std::env::var("UPDATE_GOLDEN").is_ok_and(|v| v == "1") {
        std::fs::write(golden(), pretty(&page)).unwrap();
    }
    assert_eq!(std::fs::read_to_string(golden()).unwrap(), pretty(&page));

    // The ends have one button, and one page none.
    let first = drawn_at(&club(), json!({"screen": "people"}), people_data(1, 3));
    assert!(first.body.contains(">Next<") && !first.body.contains(">Back<"));
    let last = drawn_at(&club(), json!({"screen": "people"}), people_data(3, 3));
    assert!(!last.body.contains(">Next<") && last.body.contains(">Back<"));
    let one = drawn_at(&club(), json!({"screen": "people"}), people_data(1, 1));
    assert!(!one.body.contains("vam-b-pages"));
}

fn golden() -> std::path::PathBuf {
    super::blocks_dir().join("golden/app-screens.page.json")
}

fn pretty(page: &CleanPage) -> String {
    serde_json::to_string_pretty(page).unwrap() + "\n"
}

/// FA-R244, FA-R246: `Back` shows only when there is a way back, and one entry is no menu.
#[test]
fn back_and_a_menu_of_one() {
    let data = json!({"club": {"line": "x"}, "person": {"id": 2, "name": "Bo"}});
    let sent = json!({"screen": "person", "values": {"id": 2}, "menu": "people", "back": true});
    let page = drawn_at(&club(), sent, data.clone());
    assert!(page.body.contains(r#"data-vam-action="back""#));
    assert!(page.body.contains("aria-current"));
    let page = drawn_at(
        &club(),
        json!({"screen": "person", "values": {"id": 2}}),
        data,
    );
    assert!(!page.body.contains(r#"data-vam-action="back""#));
    assert!(!page.body.contains("aria-current"));

    let mut files = club();
    files.insert(
        "app.blocks".into(),
        FRAME
            .replace("[people, notes]", "[people]")
            .replace(", notes: \"calendar\"", ""),
    );
    let page = drawn_at(&files, json!({"screen": "people"}), people_data(1, 1));
    assert!(!page.body.contains("vam-b-shell") && !page.body.contains("name=\"menu\""));
}

/// FA-R262, AL-R104: every piece with those of screens stays small.
#[test]
fn the_style_with_screens_stays_small() {
    let mut files = club();
    files.insert(
        "app.blocks".into(),
        "root = Page(\"T\", [menu, screen, Card([Stat(\"a\", 1), Badge(\"a\"), Progress(1), Icon(\"home\"), Banner(\"a\"), Avatar(\"Ada\"), KeyValue(\"a\", 1)], title: \"c\"), Tabs([Tab(\"a\", [Grid([Text(\"a\", span: 2)])])]), Section(\"s\", [Row([Link(\"a\", \"https://example.com/\")])]), Dialog(\"Open\", [Text(\"a\")]), Menu([Button(\"Go\", \"seed\")])])\nmenu = Nav([people, notes], counts: {people: 3})\n"
            .into(),
    );
    let page = drawn_at(&files, json!({"screen": "people"}), people_data(1, 2));
    assert!(page.css.len() <= 32 * 1024, "{}", page.css.len());
}

/// A route value may be called `label`, and `Go` sends it.
#[test]
fn go_sends_a_value_called_label() {
    let mut files = with(
        "screens/person.blocks",
        "route person(id: integer)",
        r#"route person(id: integer, label: text = "")"#,
    );
    let people =
        files["screens/people.blocks"].replace("id: item.id", "id: item.id, label: item.name");
    files.insert("screens/people.blocks".into(), people);
    let page = drawn_at(&files, json!({"screen": "people"}), people_data(1, 1));
    assert!(
        page.body.contains(r#"name="label" value="Ada""#),
        "{}",
        page.body
    );
    assert!(page.body.contains(">Open<"), "{}", page.body);
}

/// FA-R320 on a screen: an `:ask` action without a `confirm` is still asked first.
#[test]
fn an_ask_action_on_a_screen_is_asked_first() {
    let files = with(
        "screens/person.blocks",
        r#", confirm: "Delete this person?", tone: "danger""#,
        "",
    );
    let page = drawn_at(
        &files,
        json!({"screen": "person", "values": {"id": 1}}),
        json!({"club": {"line": "1 member"}, "person": {"id": 1, "name": "Ada"}}),
    );
    let question = r#"<p class="vam-b-confirm-text">Are you sure?</p>"#;
    assert!(page.body.contains(question), "{}", page.body);
}

/// FA-R267: screens that use different pieces have one look, whatever the data is.
#[test]
fn every_screen_has_the_same_look() {
    let mut files = club();
    files.insert(
        "screens/notes.blocks".into(),
        r#"route notes() "Notes"
screen = Column([chart, card, pop, logo, shown, add])
chart = BarChart(data.notes, "body", ["id"])
card = Card([Stat("a", 1), Badge("a"), Progress(1), Banner("a"), Avatar("Ada")], title: "c")
pop = Dialog("Open", [KeyValue("a", 1)])
logo = Image("img/logo.png", "Logo")
shown = Html("<style>p { font-family: Georgia }</style><p>x</p>", when: data.notes)
add = Form("note_add", [Input("body", "Note", required: true)], submit: "Add note")
"#
        .into(),
    );
    let app = read(&files).unwrap();
    let manifest = page_json(&app, &columns(), 30);
    let mut assets = super::render::Files::default();
    assets.0.insert("img/logo.png".into(), PNG.to_vec());
    let opts = CheckOptions {
        kind: Kind::App,
        files: Some(&assets),
        app: Some(&app),
        stored: false,
    };
    let checked = |name: &str| {
        let screen = &files[&format!("screens/{name}.blocks")];
        check_screen(&files["app.blocks"], screen, name, &manifest, &opts)
            .0
            .unwrap_or_else(|f| panic!("{:?}", f.issues))
    };
    let names = ["people", "person", "notes"];
    let drawn = |name: &str, data: Value| {
        let sent = match name {
            "person" => json!({"screen": name, "values": {"id": 1}}),
            _ => json!({"screen": name}),
        };
        let at = app_place::check(&manifest, &sent).unwrap();
        let mut open = checked(name);
        let all = names.iter().map(|n| (n.to_string(), checked(n)));
        share_look(&mut open, all.collect());
        render_at(&open, &data, Some(&at), &Theme::default(), &assets)
            .unwrap_or_else(|i| panic!("{i:?}"))
    };
    let look = |p: &CleanPage| {
        let assets = format!("{:?}", p.assets);
        let lang = p.lang.clone();
        (
            p.css.clone(),
            p.actions.clone(),
            assets,
            p.fonts.clone(),
            lang,
            p.format,
        )
    };
    let empty = json!({"club": {"line": "x"}, "person": {"id": 1, "name": "A"}});
    let mut full = people_data(1, 2);
    full["person"] = empty["person"].clone();
    full["notes"] = json!([{"id": 1, "body": "a"}]);
    let first = drawn("people", full.clone());
    assert!(first.css.len() <= 32 * 1024, "{}", first.css.len());
    for piece in [".vam-b-pages", ".vam-b-card", ".vam-b-html-1"] {
        assert!(first.css.contains(piece), "{piece}");
    }
    assert_eq!(
        first.actions,
        [
            "back",
            "go_notes",
            "go_people",
            "go_person",
            "note_add",
            "remove",
            "rename"
        ]
    );
    assert_eq!(first.assets.len(), 1);
    assert_eq!(first.fonts, ["Georgia"]);
    for name in names {
        for data in [empty.clone(), full.clone()] {
            let page = drawn(name, data);
            assert_eq!(look(&page), look(&first), "{name}");
            for action in page.body.split("data-vam-action=\"").skip(1) {
                let action = action.split('"').next().unwrap_or_default();
                assert!(first.actions.iter().any(|a| a == action), "{action}");
            }
        }
    }
    // A widget's drawing has its own screen's look alone.
    let at = app_place::check(&manifest, &json!({"screen": "people"})).unwrap();
    let own = render_at(
        &checked("people"),
        &full,
        Some(&at),
        &Theme::default(),
        &assets,
    )
    .unwrap();
    assert!(!own.css.contains(".vam-b-card") && own.assets.is_empty());
}

/// FA-R267: screens whose styles are over the cap only together publish, with a warning that
/// says what is over.
#[test]
fn screens_too_big_together_warn() {
    let mut files = club();
    for name in ["ea", "eb", "ec"] {
        let text = format!("route {name}() \"{name}\"\nscreen = Column([Text(\"x\")])\n");
        files.insert(format!("screens/{name}.blocks"), text);
    }
    for name in ["people", "person", "notes", "ea", "eb", "ec"] {
        let file = format!("screens/{name}.blocks");
        let (mut names, mut more) = (String::new(), String::new());
        for i in 0..20 {
            let rules: String = (0..40)
                .map(|r| format!("p.{name}{i}x{r}{{color:red;margin:1px}}"))
                .collect();
            names += &format!("{name}{i}, ");
            more += &format!("\n{name}{i} = Html(\"<style>{rules}</style><p>x</p>\")");
        }
        let text = files[&file].replacen("Column([", &format!("Column([{names}"), 1) + &more + "\n";
        files.insert(file, text);
    }
    let app = read(&files).unwrap();
    let manifest = page_json(&app, &columns(), 30);
    let checked =
        crate::small_app::page_faults(&files, &app, &manifest).unwrap_or_else(|f| panic!("{f:?}"));
    let said = crate::small_app::look_line(&checked).expect("a warning");
    assert!(said.contains("too-large") || said.contains("CSS"), "{said}");
    let plain = club();
    let app = read(&plain).unwrap();
    let checked = crate::small_app::page_faults(&plain, &app, &page_json(&app, &columns(), 30))
        .unwrap_or_else(|f| panic!("{f:?}"));
    assert_eq!(crate::small_app::look_line(&checked), None);
}

/// FA-R267 with FA14: each screen of a designed app sends the same style, with the design and
/// the effects and house names that only some screen uses. A design names no font (FA-R333).
#[test]
fn every_screen_of_a_designed_app_has_the_same_look() {
    let mut files = club();
    files.insert(
        "screens/notes.blocks".into(),
        "route notes() \"Notes\"\nscreen = Column([note])\nnote = Text(\"hi\", class: \"hero fx-rise\")\n"
            .into(),
    );
    files.insert(
        "screens/more.blocks".into(),
        "route more() \"More\"\nscreen = Column([Text(\"x\")])\n".into(),
    );
    files.insert(
        "design/app.css".into(),
        ".hero { color: var(--h-ink) }".into(),
    );
    let app = read(&files).unwrap();
    let manifest = page_json(&app, &columns(), 30);
    let design = crate::blocks::design::check(&files, &app)
        .unwrap()
        .expect("a design")
        .design;
    let opts = CheckOptions {
        kind: Kind::App,
        files: None,
        app: Some(&app),
        stored: false,
    };
    let checked = |name: &str| {
        let screen = &files[&format!("screens/{name}.blocks")];
        let mut checked = check_screen(&files["app.blocks"], screen, name, &manifest, &opts)
            .0
            .unwrap_or_else(|f| panic!("{:?}", f.issues));
        checked.design = Some(design.clone());
        checked
    };
    let names = ["more", "notes"];
    let drawn = |name: &str| {
        let at = app_place::check(&manifest, &json!({ "screen": name })).unwrap();
        let mut open = checked(name);
        let all = names.iter().map(|n| (n.to_string(), checked(n)));
        share_look(&mut open, all.collect());
        render_at(
            &open,
            &json!({"club": {"line": "x"}}),
            Some(&at),
            &Theme::default(),
            &super::render::Files::default(),
        )
        .unwrap_or_else(|i| panic!("{i:?}"))
    };
    let (more, notes) = (drawn("more"), drawn("notes"));
    assert_eq!(more.css, notes.css);
    assert_eq!(more.fonts, notes.fonts);
    for part in [".hero", ".fx-rise", "--h-ink:", ".vam-b-confirm"] {
        assert!(more.css.contains(part), "{part}: {}", more.css);
    }
}
