//! The page of an app made of files (full-apps FA-R92).

use std::collections::BTreeMap;

use serde_json::{json, Value};
use vam_spec::app_ask::Column;
use vam_spec::{app_files, small_app};

use super::*;

const SCREEN: &str = "root = Page(\"Todo\", [Table(data.items, [Col(\"What\", item.title)], \
    actions: [Button(\"Remove\", \"remove\", values: {title: item.title})]), \
    Link(\"More\", data.about.url)])\n";

/// The request for the app whose page is `screen`, with the `page.json` that VAM makes.
fn request(screen: &str, data: Option<Value>) -> AppPageRequest {
    let files: BTreeMap<String, String> = [
        ("app.blocks", screen),
        (
            "queries.sql",
            "-- name: items :many\nselect title from t;\n\
             -- name: about :one\nselect url from link;\n",
        ),
        (
            "actions.sql",
            "-- name: remove (title: text) :free\ndelete from t where title = :title;\n",
        ),
        (
            "tables.sql",
            "create table t (title text);\ncreate table link (url text);\n",
        ),
    ]
    .into_iter()
    .map(|(name, text)| (name.to_string(), text.to_string()))
    .collect();
    let app = app_files::read(&files).expect("the files are fine");
    let column = |name: &str| {
        vec![Column {
            name: name.into(),
            kind: "TEXT".into(),
            note: None,
        }]
    };
    let columns = BTreeMap::from([
        ("items".to_string(), column("title")),
        ("about".to_string(), column("url")),
    ]);
    AppPageRequest {
        dir: String::new(),
        files: Vec::new(),
        program: String::new(),
        manifest: small_app::page_json(&app, &columns, 60),
        data,
        app: Some(SmallPage {
            files,
            tried: Vec::new(),
            at: None,
        }),
    }
}

fn fault(request: &AppPageRequest) -> String {
    let AppPageExport::Fault(text) = draw(request) else {
        panic!("the page was drawn");
    };
    for word in ["page.json", "page.blocks", "snapshot"] {
        assert!(!text.contains(word), "{text}");
    }
    text
}

fn data(rows: usize, url: &str) -> Value {
    let items: Vec<Value> = (0..rows).map(|i| json!({"title": i.to_string()})).collect();
    json!({"items": items, "about": {"url": url}})
}

#[test]
fn a_good_page_is_drawn_empty_and_with_rows() {
    assert!(matches!(
        draw(&request(SCREEN, None)),
        AppPageExport::Shown { .. }
    ));
    let full = request(SCREEN, Some(data(2, "https://vam.dev")));
    assert!(matches!(draw(&full), AppPageExport::Shown { .. }));
    let mut cut = data(201, "https://vam.dev");
    cut["_more"] = json!(["items"]);
    assert!(matches!(
        draw(&request(SCREEN, Some(cut))),
        AppPageExport::Shown { .. }
    ));
}

#[test]
fn a_wrong_column_is_told_with_its_line() {
    let screen = SCREEN.replace("item.title)]", "item.titel)]");
    let text = fault(&request(&screen, None));
    assert!(text.starts_with("app.blocks, line 1: "), "{text}");
    assert!(text.contains("titel"), "{text}");
}

#[test]
fn a_free_action_that_the_page_asks_about_is_a_fault() {
    let screen = SCREEN.replace("item.title})", "item.title}, confirm: \"Remove it?\")");
    let text = fault(&request(&screen, None));
    assert!(
        text.starts_with("actions.sql, line 1, action remove: marked :free"),
        "{text}"
    );
}

#[test]
fn a_fault_of_the_drawing_has_the_words_of_the_app() {
    let text = fault(&request(SCREEN, Some(data(1, "javascript:alert(1)"))));
    assert!(text.starts_with("app.blocks"), "{text}");
    assert!(text.contains("queries.sql"), "{text}");
}

#[test]
fn a_request_without_app_reads_as_before() {
    let old: AppPageRequest = serde_json::from_value(json!({
        "dir": "/d", "files": [], "program": "", "manifest": {}, "data": null
    }))
    .unwrap();
    assert!(old.app.is_none());
}

#[test]
fn the_buttons_of_the_drawn_screen_are_given() {
    let AppPageExport::Shown { actions, .. } =
        draw(&request(SCREEN, Some(data(1, "https://vam.dev"))))
    else {
        panic!("not drawn");
    };
    assert!(actions.iter().any(|name| name == "remove"), "{actions:?}");
}

/// FA-R394: a place of an app with screens is drawn with its own screen, not the first one.
#[test]
fn a_place_is_drawn_with_its_own_screen() {
    let files: BTreeMap<String, String> = [
        (
            "app.blocks",
            "root = Page(\"Club\", [menu, screen])\nmenu = Nav([one, two])\n",
        ),
        (
            "screens/one.blocks",
            "route one()\nscreen = Text(\"first\")\n",
        ),
        (
            "screens/two.blocks",
            "route two()\nscreen = Column([Text(\"second\"), Go(\"Deeper\", three)])\n",
        ),
        (
            "screens/three.blocks",
            "route three()\nscreen = Text(\"third\")\n",
        ),
        (
            "queries.sql",
            "-- name: items :many\nselect title from t;\n",
        ),
        (
            "actions.sql",
            "-- name: add (title: text) :free\ninsert into t values (:title);\n",
        ),
        ("tables.sql", "create table t (title text);\n"),
    ]
    .into_iter()
    .map(|(name, text)| (name.to_string(), text.to_string()))
    .collect();
    let app = app_files::read(&files).expect("the files are fine");
    let request = AppPageRequest {
        dir: String::new(),
        files: Vec::new(),
        program: String::new(),
        manifest: small_app::page_json(&app, &Default::default(), 60),
        data: None,
        app: Some(SmallPage {
            files,
            tried: Vec::new(),
            at: Some(json!({"screen": "two", "values": {}})),
        }),
    };
    let AppPageExport::Shown { moves, .. } = draw(&request) else {
        panic!("not drawn");
    };
    assert!(moves.iter().any(|m| m.screen == "three"), "{moves:?}");
}
