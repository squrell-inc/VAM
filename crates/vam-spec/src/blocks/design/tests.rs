use std::collections::{BTreeMap, BTreeSet};

use serde_json::{json, Value};

use super::*;
use crate::app_core::Fault;
use crate::app_files::design::writable;
use crate::app_files::{read, Files};
use crate::app_manifest::DEFAULT_CALL_MAX_SECS;
use crate::app_place::At;
use crate::blocks::design;
use crate::blocks::{
    catalog, check, check_screen, render, render_at, CheckOptions, Checked, Kind, Theme,
};
use crate::small_app::{page_faults, page_json};

/// What no name of a piece leads to (VAM's messages and marks).
const VAMS: [&str; 7] = [
    ".vam-b-confirm",
    "data-vam-message",
    ".vam-b-message",
    ".vam-b-cancel",
    ".vam-b-more",
    ".vam-b-updated",
    "popover",
];

#[test]
fn every_piece_has_names_and_none_leads_to_a_message() {
    let pieces: BTreeSet<&str> = catalog()
        .unwrap()
        .components
        .iter()
        .map(|c| c.name.as_str())
        .collect();
    let named: BTreeSet<&str> = PIECES.keys().map(String::as_str).collect();
    assert_eq!(named, pieces);
    for (piece, entry) in PIECES.iter() {
        let parts = entry.get("parts").and_then(Value::as_object);
        let parts = parts.into_iter().flat_map(|p| p.values());
        for selector in entry.get("is").into_iter().chain(parts) {
            let selector = selector.as_str().unwrap();
            assert!(
                !VAMS.iter().any(|v| selector.starts_with(v)),
                "{piece}: {selector}"
            );
        }
    }
    assert_eq!(EFFECTS, vam_page::PART_EFFECTS);
}

fn files(app: &str, more: &[(&str, &str)]) -> Files {
    let mut files: Files = [
        ("app.blocks", app),
        (
            "queries.sql",
            "-- name: rows :many\nselect id, name, stage from t;\n",
        ),
        (
            "actions.sql",
            "-- name: add :free\ninsert into t (name) values ('a');\n",
        ),
        (
            "tables.sql",
            "create table t (id integer primary key, name text, stage text);\n",
        ),
    ]
    .into_iter()
    .chain(more.iter().copied())
    .map(|(n, t)| (n.to_string(), t.to_string()))
    .collect();
    files.retain(|_, text| !text.is_empty());
    files
}

fn data() -> Value {
    json!({"rows": [{"id": 1, "name": "Ada", "stage": "Won / lost"}]})
}

fn checked(files: &Files) -> Checked {
    let app = read(files).expect("the files are fine");
    let made = page_json(&app, &BTreeMap::new(), DEFAULT_CALL_MAX_SECS);
    page_faults(files, &app, &made).expect("the page is fine")
}

struct NoFiles;

impl vam_page::FileSource for NoFiles {
    fn read(&self, _: &str, _: usize) -> Result<Vec<u8>, vam_page::ReadError> {
        Err(vam_page::ReadError::Missing)
    }
}

fn body(checked: &Checked) -> String {
    render(checked, &data(), &Theme::default(), &NoFiles)
        .expect("drawn")
        .body
}

const APP: &str = "root = Page(\"T\", [list, deals, chip, note])\n\
    note = Text(\"n\", class: \"hot unused\")\n\
    chip = PersonCard(\"Ada\", class: \"mine\")\n\
    PersonCard(n) = Card([Heading(n, class: \"c-{n}\")])\n\
    list = List(data.rows, Badge(item.name, class: \"stage-{item.stage} vv-{item.name}\"))\n\
    deals = Table(data.rows, [Col(\"Last talk\", item.name), \
    Col(\"Last talk\", item.id, class: \"num\")])\n";

#[test]
fn a_page_gets_only_the_classes_that_the_css_uses() {
    let plain = body(&checked(&files(APP, &[])));
    let one = [("design/app.css", ".hot { width: auto }")];
    let styled = body(&checked(&files(APP, &one)));
    assert_eq!(styled.replace(" hot\"", "\""), plain);
    assert_ne!(styled, plain);
}

#[test]
fn every_name_stands_on_its_piece() {
    let css = ".deals .list .note .chip .PersonCard .mine .c-ada .hot .stage-won---lost \
        .vv-ada .last-talk .num .Col .Stat { width: auto }";
    let drawn = body(&checked(&files(APP, &[("design/app.css", css)])));
    for class in [
        "class=\"vam-b-tablewrap deals\"",
        "class=\"vam-b-listwrap list\"",
        "class=\"vam-b-text note hot\"",
        "class=\"vam-b-card chip PersonCard mine\"",
        "c-ada\"",
        "stage-won---lost vv-ada\"",
        "vam-b-al-start last-talk Col\"",
        "vam-b-al-start last-talk Col num\"",
    ] {
        assert!(drawn.contains(class), "{class}: {drawn}");
    }
}

#[test]
fn a_value_from_the_data_makes_no_name_of_vam() {
    let app = "root = Page(\"T\", [List(data.rows, Text(\"x\", class: \"ok-{item.id}\"))])\n";
    let css = [("design/app.css", ".ok-1 { width: auto }")];
    assert!(body(&checked(&files(app, &css))).contains("ok-1\""));
    // Whatever the CSS names and the data holds, no name of VAM is written for an app.
    assert!(!writable("vam-b-confirm") && !writable("VAM-b-page") && !writable("a b"));
}

#[test]
fn class_is_for_apps_made_of_files_only() {
    let card = "root = Page(\"T\", [Text(\"a\", class: \"hot\")])\n";
    let failed = check(card, None, None, &CheckOptions::new(Kind::Card)).unwrap_err();
    assert!(failed.to_text().contains("has no prop 'class'"));
    let faults = |app: &str| {
        let files = files(app, &[]);
        let app = read(&files).expect("the files are fine");
        let made = page_json(&app, &BTreeMap::new(), DEFAULT_CALL_MAX_SECS);
        let found = page_faults(&files, &app, &made).unwrap_err();
        found.iter().map(ToString::to_string).collect::<Vec<_>>()
    };
    for wrong in [
        "\"Hot\"",
        "\"vam-b-page\"",
        "\"at-x\"",
        "\"fx-spin\"",
        "data.rows",
    ] {
        let found = faults(&format!(
            "root = Page(\"T\", [Text(\"a\", class: {wrong})])\n"
        ));
        assert_eq!(found.len(), 1, "{wrong}: {found:?}");
        assert!(found[0].starts_with("app.blocks, line 1"), "{found:?}");
    }
}

#[test]
fn what_is_known_is_exact_names_and_fixed_starts() {
    let part = "<b class=\"bar stage-{{ n }}{% if n %} on{% endif %}\">{{ n }}</b>";
    let files = files(APP, &[]);
    let app = read(&files).unwrap();
    let mut known = Known::of(&files, &app);
    known.html(part);
    for name in [
        "deals",
        "list",
        "note",
        "chip",
        "PersonCard",
        "Table",
        "Stat-value",
        "last-talk",
        "hot",
        "mine",
        "num",
        "stage-lead",
        "vv-x",
        "c-Ada",
        "bar",
        "on",
        "fx-rise",
    ] {
        assert!(known.has(name), "{name}: {known:?}");
    }
    for name in ["poeple_table", "vam-b-page", "Stat-nothing", "at-people"] {
        assert!(!known.has(name), "{name}");
    }
}

const FRAME: &str = "root = Page(\"T\", [Nav([people, notes]), screen], class: \"frame\")\n";
const PEOPLE: &str = "route people() \"People\"\nscreen = Column([Table(data.rows, \
    [Col(\"Name\", item.name)]), Go(\"Notes\", notes, class: \"hot\"), Back(class: \"hot\")])\n";
const NOTES: &str = "route notes() \"Notes\"\nscreen = Column([Text(data.rows.0.name)])\n";

#[test]
fn the_open_screen_is_a_class_of_the_page() {
    let screens = [
        ("screens/people.blocks", PEOPLE),
        ("screens/notes.blocks", NOTES),
        (
            "design/app.css",
            ".at-people .frame .hot .screen { width: auto }",
        ),
    ];
    let files = files(FRAME, &screens);
    let app = read(&files).expect("the files are fine");
    let made = page_json(&app, &BTreeMap::new(), DEFAULT_CALL_MAX_SECS);
    let opts = CheckOptions {
        app: Some(&app),
        ..CheckOptions::new(Kind::App)
    };
    let text = files["screens/people.blocks"].as_str();
    let (checked, _) = check_screen(FRAME, text, "people", &made, &opts);
    let at = At {
        screen: "people".into(),
        menu: Some("people".into()),
        back: false,
        values: Default::default(),
    };
    let checked = checked.expect("the screen is fine");
    let page = render_at(&checked, &data(), Some(&at), &Theme::default(), &NoFiles).unwrap();
    for class in [
        "vam-b-page at-people frame\"",
        "vam-b-column screen ",
        "hot vam-b-go\"",
    ] {
        assert!(page.body.contains(class), "{class}: {}", page.body);
    }
}

fn design_of(css: &str, more: &[(&str, &str)]) -> Result<Option<design::Checked>, Vec<Fault>> {
    let mut extra = vec![("design/app.css", css)];
    extra.extend_from_slice(more);
    let files = files(APP, &extra);
    let app = read(&files).expect("the files are fine");
    design::check(&files, &app)
}

#[test]
fn the_classes_of_a_design_are_those_of_each_file_read_alone() {
    let css = "@import \"open.css\";\n.after { width: 1px }";
    let files = files(
        APP,
        &[
            ("design/app.css", css),
            ("design/open.css", ".open { width: 1px"),
        ],
    );
    let app = read(&files).unwrap();
    let used: Vec<String> = design::used(Some(&app)).into_iter().collect();
    assert_eq!(used, ["after", "open"]);
}

#[test]
fn a_design_of_every_piece_and_part_name_passes() {
    let mut css = String::new();
    for (piece, entry) in PIECES.iter() {
        css.push_str(&format!(".{piece} {{ width: auto }}\n"));
        let parts = entry.get("parts").and_then(Value::as_object);
        for part in parts.into_iter().flat_map(|p| p.keys()) {
            css.push_str(&format!(".{piece}-{part} p {{ width: auto }}\n"));
        }
    }
    let written = design_of(&css, &[])
        .unwrap()
        .unwrap()
        .design
        .css(vam_page::Motion::Full);
    assert!(written.contains("[data-block=Card]:not("), "{written}");
    assert!(written.contains(".vam-b-stat-value p:not("), "{written}");
    assert!(written.contains(".Page:not("), "{written}");
}

#[test]
fn a_design_gives_its_faults_by_file_and_line_with_a_near_name() {
    let faults = design_of(
        "@import \"cards.css\";",
        &[("design/cards.css", "\n.deal { width: auto }")],
    )
    .unwrap_err();
    assert_eq!(faults.len(), 1);
    assert_eq!(faults[0].file, "design/cards.css");
    assert_eq!(faults[0].line, Some(2));
    assert!(faults[0].fix.contains("deals"), "{faults:?}");
    let pair = ".deals { color: var(--h-quiet); background: var(--h-main) }";
    let warnings = design_of(pair, &[]).unwrap().unwrap().warnings;
    assert!(warnings[0].wrong.contains("quiet"), "{warnings:?}");
    let files = files(APP, &[]);
    assert_eq!(design::check(&files, &read(&files).unwrap()), Ok(None));
}

#[test]
fn only_a_box_with_nothing_to_press_can_leave_the_flow() {
    let parts = [
        (
            "parts/deco_bar.html",
            "<!-- DecoBar(n) -->\n<div class=\"wrap\"><span class=\"dot\">{{ n }}</span>\
             <a class=\"go\" href=\"https://example.com\"><i class=\"in-link\">x</i></a></div>",
        ),
        (
            "parts/loop_bar.html",
            "<!-- LoopBar(n) -->\n{% if n %}<span class=\"loose\">{{ n }}</span>{% endif %}\
             <a class=\"other\" href=\"https://example.com\">x</a>",
        ),
    ];
    let files = files(APP, &parts);
    let app = read(&files).unwrap();
    let known = Known::of(&files, &app);
    assert!(known.movable("dot"), "{known:?}");
    for class in [
        "wrap",
        "go",
        "in-link",
        "loose",
        "other",
        "deals",
        "hot",
        "Page",
        "Stat-value",
    ] {
        assert!(!known.movable(class), "{class}");
    }
}

/// The app of [`APP`] with one `Html` block and a design.
fn with_html(style: &str) -> Files {
    let app = format!(
        "root = Page(\"T\", [list, Html(\"\"\"<p>x</p><style>{style}</style>\"\"\")])\n\
         list = List(data.rows, Text(item.name))\n"
    );
    files(&app, &[("design/app.css", ".list { width: 100% }")])
}

#[test]
fn an_app_with_a_design_takes_no_property_from_an_html_block() {
    let property = "@property --w { syntax: '*'; inherits: false }";
    let refused = with_html(property);
    let app = read(&refused).expect("the files are fine");
    let made = page_json(&app, &BTreeMap::new(), DEFAULT_CALL_MAX_SECS);
    let found = page_faults(&refused, &app, &made).expect_err("refused");
    let said: Vec<String> = found.iter().map(ToString::to_string).collect();
    assert!(said.iter().any(|f| f.contains("@property --w")), "{said:?}");
    checked(&with_html("p { margin: 0 }"));
}

#[test]
fn a_page_with_a_design_gives_vams_messages_and_marks_their_own_letters() {
    let files = with_html("p { margin: 0 }");
    let app = read(&files).expect("the files are fine");
    let mut with = checked(&files);
    let css = |checked: &Checked| {
        render(checked, &data(), &Theme::default(), &NoFiles)
            .expect("drawn")
            .css
    };
    with.design = None;
    let plain = css(&with);
    with.design = design::check(&files, &app).expect("fine").map(|c| c.design);
    let designed = css(&with);
    for mark in ["[data-vam-message]", ".vam-b-more", ".vam-b-updated"] {
        let rule = |css: &str| {
            css.split('}').any(|rule| {
                let (head, body) = rule.split_once('{').unwrap_or_default();
                head.contains(mark)
                    && !head.contains(":not(")
                    && body.contains("text-indent:0!important")
            })
        };
        assert!(rule(&designed), "{mark}: {designed}");
        assert!(!rule(&plain), "{mark}: {plain}");
    }
}

/// FA-R336: a drawing checks the stored design again.
#[test]
fn a_stored_design_that_no_longer_passes_is_left_out() {
    let mut files = crate::app_files::Files::new();
    files.insert("app.blocks".into(), "root = Page(\"A\", [])".into());
    files.insert(
        "design/app.css".into(),
        ".Page { color: var(--h-ink); }".into(),
    );
    let shown = super::Shown::of(&files);
    assert!(shown.design.is_some() && shown.left_out.is_none());

    files.insert("design/app.css".into(), ".Page { color: red; }".into());
    let shown = super::Shown::of(&files);
    assert!(shown.design.is_none() && shown.app.design.is_none());
    assert_eq!(
        shown.left_out.map(|f| f.file),
        Some("design/app.css".into())
    );
}
