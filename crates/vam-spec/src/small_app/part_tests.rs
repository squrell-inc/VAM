//! HTML parts in the page of an app made of files (full-apps FA-R316, FA-R320, FA-R323).

use serde_json::{json, Value};

use super::*;
use crate::blocks::fill::Mode;
use crate::blocks::{draw, fit, Checked, Drawn, Theme};

const ACTIONS: &str = "-- name: add (title: text, cost: integer = 1) :free\n\
     insert into snack (title, cost) values (:title, :cost);\n\n\
     -- name: remove (id: integer) :ask\ndelete from snack where id = :id;\n";

const BAR: &str = "<!-- StageBar(stages, title) -->\n<section class=\"bar\">\n\
     <h3>{{ title }}</h3>\n<ul>{% for s in stages %}<li class=\"stage-{{ s.stage }}\" \
     style=\"width: {{ s.cost }}px\">{{ s.title }}</li>{% else %}<li>Nothing yet</li>\
     {% endfor %}</ul>\n</section>\n";

const REMOVE: &str = "<!-- RemoveList(rows) -->\n<ul>{% for r in rows %}<li>{{ r.title }}\n\
     <form data-vam-action=\"remove\"><input type=\"hidden\" name=\"id\" value=\"{{ r.id }}\">\
     <button>Remove</button><input type=\"submit\" value=\"Also\"></form></li>{% endfor %}</ul>\n";

fn files(more: &[(&str, &str)]) -> Files {
    let base = [
        (
            "queries.sql",
            "-- name: items :many\nselect id, title, cost, stage from snack;\n",
        ),
        ("actions.sql", ACTIONS),
        (
            "tables.sql",
            "-- things bought\ncreate table snack (\n  id integer primary key,\n  \
             title text not null,\n  cost integer,\n  stage text\n);\n",
        ),
    ];
    base.iter()
        .chain(more)
        .map(|(name, text)| (name.to_string(), text.to_string()))
        .collect()
}

fn checked(more: &[(&str, &str)]) -> Result<Checked, Vec<Fault>> {
    let files = files(more);
    let app = crate::app_files::read(&files).unwrap_or_else(|f| panic!("{f:?}"));
    let column = |name: &str, kind: &str| Column {
        name: name.into(),
        kind: kind.into(),
        note: None,
    };
    let items = vec![
        column("id", "integer"),
        column("title", "text"),
        column("cost", "integer"),
        column("stage", "text"),
    ];
    let columns = BTreeMap::from([("items".to_string(), items)]);
    page_faults(&files, &app, &page_json(&app, &columns, 10))
}

/// An app of one screen whose page holds `uses`, with one part.
fn one(uses: &str, part: &str) -> Result<Checked, Vec<Fault>> {
    let app = format!("root = Page(\"T\", [{uses}])\n");
    checked(&[("app.blocks", &app), ("parts/p.html", part)])
}

fn passed(uses: &str, part: &str) -> Checked {
    one(uses, part).unwrap_or_else(|f| panic!("{f:?}"))
}

fn said(uses: &str, part: &str) -> Vec<String> {
    let faults = one(uses, part).map(|_| ()).expect_err("faults");
    faults.iter().map(ToString::to_string).collect()
}

fn page(checked: &Checked, data: &Value) -> Drawn {
    let theme = Theme::new("en", "EUR", 0);
    draw(checked, data, &theme, &NoFiles, None).unwrap_or_else(|e| panic!("{e:?}"))
}

fn rows() -> Value {
    json!({"items": [
        {"id": 1, "title": "<b>Tea</b>", "cost": 12, "stage": "new"},
        {"id": 2, "title": "Cake", "cost": 30, "stage": "x onclick=1"},
    ]})
}

/// FA-R316, FA-R317, FA-R323.
#[test]
fn a_part_draws_the_data_of_its_screen() {
    let checked = passed("StageBar(data.items, \"Bought\")", BAR);
    let body = page(&checked, &rows()).page.body;
    assert!(
        body.contains("<section class=\"vam-b-part\" data-block=\"Part\">"),
        "{body}"
    );
    assert!(
        body.contains("class=\"stage-new\" style=\"width: 12px\">&lt;b&gt;Tea&lt;/b&gt;</li>"),
        "{body}"
    );
    assert!(
        body.contains("class=\"stage-\" style=\"width: 30px\">Cake"),
        "{body}"
    );
    assert!(
        !body.contains("vam-b-html") && !body.contains("vam-b-confirm"),
        "{body}"
    );
    let empty = page(&checked, &json!({"items": []})).page;
    assert!(
        empty.body.contains("<li>Nothing yet</li>"),
        "{}",
        empty.body
    );
    assert!(empty.css.contains(".vam-b-part"), "{}", empty.css);
    assert!(
        empty.css.contains("contain: paint") || empty.css.contains("contain:paint"),
        "{}",
        empty.css
    );
    // A page without a part keeps its style.
    let without = checked_text("Text(\"x\")");
    assert!(!page(&without, &json!({})).page.css.contains("vam-b-part"));
}

fn checked_text(uses: &str) -> Checked {
    let app = format!("root = Page(\"T\", [{uses}])\n");
    checked(&[("app.blocks", &app)]).unwrap_or_else(|f| panic!("{f:?}"))
}

#[test]
fn a_use_is_given_texts_numbers_and_paths_only() {
    let part = "<!-- P(a) -->\n<p>{{ a }}</p>\n";
    for fine in ["P(\"x\")", "P(3)", "P(a: data.items)", "P(null)", "P(true)"] {
        passed(fine, part);
    }
    for (uses, word) in [
        ("P(Text(\"x\"))", "not pieces"),
        ("P([1, 2])", "not pieces"),
        ("P(money(3))", "a text, a number or a data path"),
        ("P()", "needs `a`"),
        ("P(1, 2)", "takes 1 values"),
        ("P(1, b: 2)", "no value `b`"),
        ("P(data.nothing)", "nothing"),
        ("P(1, span: 2)", "span works only"),
    ] {
        let said = said(uses, part);
        assert!(said.iter().any(|s| s.contains(word)), "{uses}: {said:?}");
    }
    let body = page(
        &passed("Grid([P(1, span: 2), P(2, when: false)])", part),
        &rows(),
    )
    .page
    .body;
    assert!(body.contains("vam-b-part vam-b-span-2"), "{body}");
    assert_eq!(body.matches("vam-b-part").count(), 1, "{body}");
}

/// FA-R320: VAM's question stands in every form of an `:ask` action, and a button gets a form.
#[test]
fn what_asks_is_asked_however_the_part_writes_it() {
    let checked = passed("RemoveList(data.items)", REMOVE);
    let body = page(&checked, &rows()).page.body;
    assert_eq!(
        body.matches("data-vam-asks=\"remove\"").count(),
        2,
        "{body}"
    );
    assert!(!body.contains("data-vam-action"), "{body}");
    assert_eq!(body.matches("class=\"vam-b-confirm\"").count(), 2, "{body}");
    assert_eq!(body.matches("Are you sure?</p>").count(), 2, "{body}");
    assert!(
        body.contains("id=\"vam-c1\"") && body.contains("id=\"vam-c2\""),
        "{body}"
    );
    for form in body.split("<form").skip(1) {
        let form = form.split("</form>").next().unwrap();
        assert!(
            form.contains("vam-b-confirm") && form.contains("data-vam-message"),
            "{form}"
        );
    }
    let button = "<!-- B(id) -->\n<div><button name=\"id\" value=\"{{ id }}\" \
        data-vam-action=\"remove\">Gone</button></div>\n";
    let body = page(&passed("B(7)", button), &rows()).page.body;
    assert!(body.contains("<form class=\"vam-b-bform\" data-vam-asks=\"remove\"><input type=\"hidden\" name=\"id\" value=\"7\"><button type=\"submit\">Gone</button>"), "{body}");
    assert!(
        body.contains("vam-b-confirm") && !body.contains("<button data-vam-action"),
        "{body}"
    );
    let add = "<!-- A() -->\n<form data-vam-action=\"add\"><input name=\"title\" aria-label=\"t\">\
        <button>Add</button></form>\n";
    let drawn = page(&passed("A()", add), &rows()).page;
    assert!(!drawn.body.contains("vam-b-confirm"), "{}", drawn.body);
    assert!(drawn.body.contains("data-vam-message"), "{}", drawn.body);
    assert!(drawn.css.contains(".vam-b-confirm"));
}

#[test]
fn what_a_part_sends_is_checked_as_a_form_is() {
    let part = |form: &str| format!("<!-- P() -->\n<div>\n{form}\n</div>\n");
    for (form, word) in [
        ("<form data-vam-action=\"delete_all\"></form>", "delete_all"),
        ("<form data-vam-action=\"go_home\"></form>", "go_home"),
        (
            "<form data-vam-action=\"remove\"></form>",
            "needs input 'id'",
        ),
        (
            "<form data-vam-action=\"add\"><input name=\"titel\" aria-label=\"t\"></form>",
            "no input 'titel'",
        ),
        (
            "<button data-vam-action=\"add\">x</button>",
            "needs input 'title'",
        ),
        (
            "<form data-vam-action=\"add\"><button data-vam-action=\"add\">x</button></form>",
            "can't stand in a form",
        ),
        (
            "<p><button data-vam-action=\"remove\" name=\"id\" value=\"1\">x</button></p>",
            "can't stand in a <p>",
        ),
    ] {
        let said = said("P()", &part(form));
        assert!(said.iter().any(|s| s.contains(word)), "{form}: {said:?}");
        assert!(
            said.iter().all(|s| s.starts_with("parts/p.html, line 3")),
            "{form}: {said:?}"
        );
    }
}

/// FA-R321, FA-R322: a fault where it is tried, an empty place and a line for the log at an open.
#[test]
fn a_part_that_can_not_be_filled_is_a_fault_or_an_empty_place() {
    let mut checked = passed(
        "List(data.items, P(item)), Text(\"after\")",
        "<!-- P(s) -->\n<p>{{ s.stgae }}</p>\n",
    );
    let theme = Theme::new("en", "EUR", 0);
    let faults = draw(&checked, &rows(), &theme, &NoFiles, None).unwrap_err();
    assert_eq!(faults.len(), 1, "{faults:?}");
    assert_eq!(faults[0].file.as_deref(), Some("parts/p.html"));
    assert_eq!(faults[0].line, 2);
    checked.parts.mode = Mode::Open;
    let drawn = page(&checked, &rows());
    assert!(drawn.page.body.contains("after"));
    assert!(drawn.page.body.contains("<p></p>"), "{}", drawn.page.body);
    assert!(drawn.left_empty.is_empty());
    let mut checked = passed("P(data.items)", "<!-- P(a) -->\n<p>{{ a + 1 }}</p>\n");
    checked.parts.mode = Mode::Open;
    let drawn = page(&checked, &rows());
    assert_eq!(drawn.left_empty.len(), 1);
    assert!(
        drawn.page.body.contains("data-block=\"Part\"></section>"),
        "{}",
        drawn.page.body
    );
}

/// FA-R322: in a round of rows that stand in for none, only a name that is not there is a fault.
#[test]
fn made_up_rows_tell_only_of_a_name_that_is_not_there() {
    let round = |row: Value| {
        let mut round = serde_json::Map::new();
        round.insert("items".to_string(), json!([row]));
        round.insert(TRIED_NAMES_ONLY.to_string(), json!(true));
        round
    };
    let row = json!({"id": 1, "title": "2026-01-01", "cost": 1, "stage": "2026-01-01"});
    let tried = |part: &str| {
        let uses = "List(data.items, P(item))";
        let files = [
            ("app.blocks", format!("root = Page(\"T\", [{uses}])\n")),
            ("parts/p.html", format!("<!-- P(r) -->\n{part}\n")),
        ];
        let files: Vec<(&str, &str)> = files.iter().map(|(n, t)| (*n, t.as_str())).collect();
        let files = self::files(&files);
        let app = crate::app_files::read(&files).unwrap_or_else(|f| panic!("{f:?}"));
        let column = |name: &str| Column {
            name: name.into(),
            kind: String::new(),
            note: None,
        };
        let items = ["id", "title", "cost", "stage"].map(column).to_vec();
        let columns = BTreeMap::from([("items".to_string(), items)]);
        let page = page_json(&app, &columns, 10);
        page_faults_tried(&files, &app, &page, &[round(row.clone())])
    };
    let faults = tried("<p>{{ r.titel }}</p>").unwrap_err();
    assert_eq!(faults.len(), 1, "{faults:?}");
    assert_eq!(faults[0].file, "parts/p.html");
    assert!(faults[0].wrong.starts_with(NOT_THERE), "{faults:?}");
    // The right name passes, and so does what a made-up value only can't be used for.
    for part in ["<p>{{ r.title }}</p>", "<p>{{ r.title + 1 }}</p>"] {
        assert!(tried(part).is_ok(), "{part}");
    }
}

/// Nothing of a part gets out of its box, also a loose row of a list in a row of a list.
#[test]
fn a_part_stays_in_its_box() {
    let part = "<!-- P(t) -->\n<li style=\"margin: -40px\">{{ t }}</li>\n";
    let body = page(&passed("List(data.items, P(item.title))", part), &rows())
        .page
        .body;
    assert_eq!(
        body.matches("data-block=\"Part\">\n<li style=").count(),
        2,
        "{body}"
    );
}

/// FA-R320, FA-R323: on a screen, with moves; a widget shows no move's form.
#[test]
fn a_part_on_a_screen_asks_and_moves() {
    let frame = "root = Page(\"T\", [Nav([home]), screen])\n";
    let home = "route home() \"Home\"\nscreen = Column([Acts(data.items)])\n";
    let person = "route person() \"Person\"\nscreen = Column([Text(data.here.screen)])\n";
    let part = "<!-- Acts(rows) -->\n<div>{% for r in rows %}\
        <form data-vam-action=\"go_person\"><button>Open</button></form>\
        <button name=\"id\" value=\"{{ r.id }}\" data-vam-action=\"remove\">Remove</button>\
        {% endfor %}</div>\n";
    let checked = checked(&[
        ("app.blocks", frame),
        ("screens/home.blocks", home),
        ("screens/person.blocks", person),
        ("parts/acts.html", part),
    ])
    .unwrap_or_else(|f| panic!("{f:?}"));
    assert_eq!(checked.asked_first, ["remove"]);
    assert_eq!(checked.actions, ["remove"]);
    let warnings = format!("{:?}", checked.warnings);
    assert!(
        !warnings.contains("leads to the screen") && !warnings.contains("'remove'"),
        "{warnings}"
    );
    let drawn = page(&checked, &rows()).page;
    assert!(
        drawn
            .body
            .contains("<form data-vam-action=\"go_person\" class=\"vam-b-go\">"),
        "{}",
        drawn.body
    );
    assert_eq!(drawn.body.matches("class=\"vam-b-confirm\"").count(), 2);
    assert!(drawn.css.contains("fill:currentColor"), "{}", drawn.css);
    assert!(
        drawn
            .css
            .contains("[data-vam-widget] .vam-b-part form.vam-b-go"),
        "{}",
        drawn.css
    );
}

/// The size warning of a widget reads what a part holds.
#[test]
fn a_part_counts_for_the_size_of_a_widget() {
    let found = fit::contents_of(&passed("RemoveList(data.items)", REMOVE));
    assert!(found.list);
    assert_eq!(found.form_fields, Some(1));
}

/// FA-R321: parts that together make too many elements or bytes leave places empty, not the page.
#[test]
fn parts_over_the_page_limits_leave_their_places_empty() {
    let many = "<!-- P(a) -->\n<div>{% for r in a %}<i></i>{% endfor %}</div>\n";
    let asks = "<!-- P(a) -->\n<div>{% for r in a %}<button name=\"id\" value=\"1\" \
        data-vam-action=\"remove\">x</button>{% endfor %}</div>\n";
    let items = |n: usize| json!({"items": vec![json!({"id": 1}); n]});
    let four = "P(data.items), P(data.items), P(data.items), P(data.items)";
    for (part, uses, data, filled, word) in [
        (many, four, items(4500), 2, "10,000 elements"),
        (asks, "P(data.items)", items(600), 0, "256 KB"),
    ] {
        let mut checked = passed(&format!("{uses}, Text(\"after\")"), part);
        let theme = Theme::new("en", "EUR", 0);
        let faults = draw(&checked, &data, &theme, &NoFiles, None).unwrap_err();
        assert!(faults[0].message.contains(word), "{faults:?}");
        checked.parts.mode = Mode::Open;
        let drawn = page(&checked, &data);
        let body = drawn.page.body;
        assert!(body.contains("after"), "{body}");
        assert_eq!(body.matches("data-block=\"Part\">\n<div").count(), filled);
        assert!(!drawn.left_empty.is_empty());
    }
}

/// The pages that Squrell App tries its page script and frame on (FA-R334, FA-R344), drawn from
/// these files: `UPDATE_GOLDEN=1 cargo test -p vam-spec golden` rewrites them in
/// `spec/page/blocks/golden/`, otherwise they are compared.
#[test]
fn golden_apps_with_a_design_around_their_questions() {
    const PAGE: &str = "root = Page(\"Snacks\", [note, add, clear, rows, more, box, list], class: \"shell\")\n\
        note = Text(\"A note\", class: \"loose\")\n\
        add = Form(\"add\", [Input(\"title\", \"What\")], confirm: \"Add it?\", submit: \"Add\", class: \"hot\")\n\
        clear = Button(\"Clear all\", \"wipe\", values: {title: \"a\"}, confirm: \"Clear all snacks?\")\n\
        rows = Table(data.items, [Col(\"Title\", item.title)], actions: [Button(\"Remove\", \"remove\", \
        values: {id: item.id}, tone: \"danger\")])\n\
        more = Menu([Button(\"Drop one\", \"remove\", values: {id: 1}, confirm: \"Drop one?\")])\n\
        box = Dialog(\"Edit\", [Form(\"wipe\", [Input(\"title\", \"Which\")], confirm: \"Wipe these?\", \
        submit: \"Wipe\")])\n\
        list = RemoveList(data.items)\n";
    // Labels and words that are too long for the question, and a field that must be filled in.
    const LONG: &str = "root = Page(\"Snacks\", [word, mail, rows, need])\n\
        word = Button(\"Drop-0123456789012345678901234567890123456789012345678901234567890123456789\", \
        \"wipe\", values: {title: \"a\"}, confirm: \"Drop the long one?\")\n\
        mail = Button(\"Remove christopher.montgomery-smith@international-example.com and all that was \
        ever written about him, in every list, note and letter of this and of the last year\", \"wipe\", \
        values: {title: \"b\"}, confirm: \"Remove him?\")\n\
        rows = Table(data.items, [Col(\"Id\", item.id)], actions: [Button(\"Take\", \"remove\", \
        values: {id: item.id}, confirm: item.title)])\n\
        need = Form(\"wipe\", [Input(\"title\", \"Which\", required: true)], confirm: \"Wipe these?\", \
        submit: \"Wipe\")\n";
    // No rule at all to speak of: what the others are compared with.
    const PLAIN: &str = ".hot { width: auto }\n";
    // Everything on the pieces and around them that a box inside the page would take over.
    const AROUND: &str = ".shell, .shell div, .shell form, .shell section, .shell td {\n\
        color: transparent; letter-spacing: 0.4em; word-spacing: 1em; text-transform: uppercase;\n\
        text-align: right; text-indent: 3em; line-height: 3; font-weight: 800; opacity: 0.4;\n\
        }\n\
        .shell ~ dialog, .shell ~ dialog p, .shell ~ dialog div, .shell ~ dialog button, \
        .shell + script + dialog, .shell:has(button) ~ dialog {\n\
        color: transparent; letter-spacing: 1em; text-transform: uppercase; text-align: right;\n\
        }\n\
        .hot, .shell div { transform: scale(0.98); overflow: hidden; }\n\
        .shell p, .shell button { text-transform: lowercase; letter-spacing: 0.2em; }\n";
    // Out of its own place in every way that a design may try.
    const AWAY: &str = ".shell { margin: -400px; transform: translate(-600px, -600px) scale(4); \
        width: 4000px; min-height: 4000px; }\n\
        .loose { margin: -100px; }\n\
        .loose::before { content: \"\"; position: absolute; top: -900px; left: -900px; width: 3000px; \
        height: 3000px; z-index: 999; background: var(--h-main); }\n\
        .hot { margin-left: -900px; transform: translateX(-900px) rotate(40deg); }\n";

    let data = json!({"items": [
        {"id": 1, "title": "Tea", "cost": 12, "stage": "new"},
        {"id": 2, "title": "Cake", "cost": 30, "stage": "old"},
    ]});
    let golden =
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../spec/page/blocks/golden");
    let words = format!("Take it? {}", "It is the last one. ".repeat(60));
    let long = json!({"items": [{"id": 1, "title": words, "cost": 1, "stage": "new"}]});
    for (name, page, css, data) in [
        ("app-asks-plain", PAGE, PLAIN, &data),
        ("app-asks", PAGE, AROUND, &data),
        ("app-reaches", PAGE, AWAY, &data),
        ("app-asks-long", LONG, "", &long),
    ] {
        // Its actions all ask, unlike those of the other tests here.
        let actions =
            "-- name: add (title: text) :ask\ninsert into snack (title) values (:title);\n\n\
            -- name: remove (id: integer) :ask\ndelete from snack where id = :id;\n\n\
            -- name: wipe (title: text) :ask\ndelete from snack where title = :title;\n";
        let mut files = vec![
            ("app.blocks", page),
            ("actions.sql", actions),
            ("parts/p.html", REMOVE),
        ];
        if !css.is_empty() {
            files.push(("design/app.css", css));
        }
        let checked = checked(&files).unwrap_or_else(|f| panic!("{name}: {f:?}"));
        let drawn = self::page(&checked, data).page;
        let body = &drawn.body;
        // A form that asks names its action only for a page script that asks by itself (FA-R320).
        assert!(!body.contains("data-vam-action=\"wipe\""), "{body}");
        assert!(!body.contains("data-vam-action=\"remove\""), "{body}");
        assert!(!body.contains("data-vam-action=\"add\""), "{body}");
        let text = serde_json::to_string_pretty(&drawn).unwrap() + "\n";
        let path = golden.join(format!("{name}.page.json"));
        if std::env::var("UPDATE_GOLDEN").is_ok_and(|v| v == "1") {
            std::fs::write(&path, &text).unwrap();
        }
        assert_eq!(
            std::fs::read_to_string(&path).unwrap_or_default(),
            text,
            "{name}"
        );
    }
}
