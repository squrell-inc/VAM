//! Own blocks and HTML parts in an app with screens, as a publish and an open take them
//! (full-apps FA-R310 to FA-R322).

use serde_json::{json, Map, Value};

use super::*;
use crate::blocks::{check_app_screen, draw_app_open, with_here, Theme};

const ACTIONS: &str = "-- name: add (title: text) :free\n\
     insert into snack (title) values (:title);\n\n\
     -- name: remove (id: integer) :ask\ndelete from snack where id = :id;\n";

const FRAME: &str = "root = Page(\"T\", [Nav([home, other]), Brand(\"Club\"), screen])\n";
const HOME: &str = "route home() \"Home\"\nscreen = Column([Brand(\"Home\"), \
     List(data.items, PersonCard(item)), Rows(data.items)])\n";
const OTHER: &str = "route other() \"Other\"\nscreen = Column([Rows(data.items)])\n";
const CARDS: &str = "PersonCard(p) = Card([Text(\"{p.title}\")])\n\
     Brand(t) = Badge(t)\n";
const ROWS: &str = "<!-- Rows(rows) -->\n<ul>{% for r in rows %}<li>{{ r.title }}\n\
     <form data-vam-action=\"remove\"><input type=\"hidden\" name=\"id\" value=\"{{ r.id }}\">\
     <button>Remove</button></form></li>{% endfor %}</ul>\n";

fn files(more: &[(&str, &str)]) -> Files {
    let base = [
        ("app.blocks", FRAME),
        ("screens/home.blocks", HOME),
        ("screens/other.blocks", OTHER),
        ("parts/cards.blocks", CARDS),
        ("parts/rows.html", ROWS),
        (
            "queries.sql",
            "-- name: items :many\nselect id, title from snack;\n",
        ),
        ("actions.sql", ACTIONS),
        (
            "tables.sql",
            "-- snacks\ncreate table snack (\n  id integer primary key,\n  title text\n);\n",
        ),
    ];
    let mut files: Files = base
        .iter()
        .map(|(name, text)| (name.to_string(), text.to_string()))
        .collect();
    for (name, text) in more {
        files.insert(name.to_string(), text.to_string());
    }
    files
}

fn checked(more: &[(&str, &str)], tried: &[Value]) -> Result<(Checked, Value), Vec<String>> {
    let files = files(more);
    let app = crate::app_files::read(&files)
        .map_err(|f| f.iter().map(ToString::to_string).collect::<Vec<_>>())?;
    let column = |name: &str, kind: &str| Column {
        name: name.into(),
        kind: kind.into(),
        note: None,
    };
    let columns = BTreeMap::from([(
        "items".to_string(),
        vec![column("id", "integer"), column("title", "text")],
    )]);
    let made = page_json(&app, &columns, 10);
    let tried: Vec<Map<String, Value>> = tried
        .iter()
        .map(|t| t.as_object().cloned().unwrap_or_default())
        .collect();
    match page_faults_tried(&files, &app, &made, &tried) {
        Ok(checked) => Ok((checked, made)),
        Err(faults) => Err(faults.iter().map(ToString::to_string).collect()),
    }
}

fn rows() -> Value {
    json!({"items": [{"id": 1, "title": "Tea"}]})
}

/// What an open draws, from the own blocks of the pinned files.
fn opened(screen: &str, made: &Value) -> String {
    let files = files(&[]);
    let shown = crate::blocks::design::Shown::of(&files);
    let name = format!("screens/{screen}.blocks");
    let checked = check_app_screen(
        &files["app.blocks"],
        &files[&name],
        screen,
        made,
        &NoFiles,
        &shown,
    )
    .unwrap_or_else(|e| panic!("{e}"));
    let at = At {
        screen: screen.to_string(),
        values: Map::new(),
        menu: None,
        back: false,
    };
    let data = with_here(&rows(), &at);
    let (page, left) = draw_app_open(&checked, Some(&data), &Theme::default(), &NoFiles, None)
        .unwrap_or_else(|e| panic!("{e}"));
    assert!(left.is_empty(), "{left:?}");
    page.body
}

/// FA-R315, FA-R320.
#[test]
fn every_screen_and_the_frame_get_the_own_blocks_and_a_part_still_asks() {
    let (_, made) = checked(&[], &[rows(), json!({"items": []})]).unwrap();
    for screen in ["home", "other"] {
        let body = opened(screen, &made);
        assert!(body.contains("Club"), "{body}");
        assert!(body.contains("vam-b-part"), "{body}");
        assert!(body.contains("vam-b-confirm"), "{screen}: {body}");
    }
    assert!(opened("home", &made).contains("Tea"));
}

/// FA-R314.
#[test]
fn a_mistake_names_the_block_and_the_place_of_use() {
    let cards = "PersonCard(p) = Card([Text(\"{p.nam}\")])\nBrand(t) = Badge(t)\n";
    let said = checked(&[("parts/cards.blocks", cards)], &[]).unwrap_err();
    assert!(
        said.iter()
            .any(|s| s.starts_with("parts/cards.blocks, line 1")
                && s.contains("used in screens/home.blocks, line 2")),
        "{said:?}"
    );
}

/// FA-R310: a name of a piece, and a block that nothing uses.
#[test]
fn a_piece_of_vam_is_no_name_of_an_own_block_on_screens_too() {
    let cards = format!("{CARDS}Card(x) = Badge(x)\n");
    let said = checked(&[("parts/cards.blocks", &cards)], &[]).unwrap_err();
    assert_eq!(said.len(), 1, "{said:?}");
    assert!(said[0].contains("is the name of a piece"), "{said:?}");
}

/// FA-R322: tried with the empty tables and with the rows.
#[test]
fn a_hole_that_names_what_is_not_there_is_a_fault_of_the_publish() {
    let part = ROWS.replace("r.title", "r.titel");
    let more: [(&str, &str); 1] = [("parts/rows.html", &part)];
    checked(&more, &[json!({"items": []})]).unwrap();
    let said = checked(&more, &[json!({"items": []}), rows()]).unwrap_err();
    assert_eq!(said.len(), 1, "{said:?}");
    assert!(said[0].starts_with("parts/rows.html, line 2"), "{said:?}");
}

/// FA-R320: a name that only a part writes is checked as a written one.
#[test]
fn an_action_or_a_move_named_only_in_a_part_is_checked() {
    for (to, word) in [("removed", "removed"), ("go_nowhere", "nowhere")] {
        let part = ROWS.replace("\"remove\"", &format!("\"{to}\""));
        let said = checked(&[("parts/rows.html", &part)], &[]).unwrap_err();
        assert!(said.iter().any(|s| s.contains(word)), "{said:?}");
    }
}

/// FA-R345, FA-R349.
#[test]
fn a_design_is_pinned_with_its_print_style_and_its_faults_name_the_file() {
    let good = checked(
        &[
            ("design/app.css", ".Page { color: var(--h-ink); }"),
            ("design/print.css", "@page { margin: 1cm; }"),
        ],
        &[],
    );
    let (checked_app, made) = good.unwrap();
    assert!(checked_app.design.is_some());
    assert_eq!(made["printCss"], "design/print.css");

    let faults = checked(
        &[
            ("design/app.css", "@import \"b.css\";\n@import \"c.css\";"),
            (
                "design/b.css",
                ".Page { color: var(--h-ink); }\n.Page { color: red; }",
            ),
            ("design/c.css", ".Page { color: var(--h-ink); }"),
        ],
        &[],
    )
    .unwrap_err();
    assert!(faults[0].starts_with("design/b.css, line 2"), "{faults:?}");
}
