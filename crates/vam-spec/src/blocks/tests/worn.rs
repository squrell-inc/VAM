//! A page with an app's design: where its CSS and the question's fixed look stand, and how much
//! it moves (full-apps FA-R334, FA-R340, FA-R342, FA-R343).

use std::collections::BTreeMap;

use serde_json::json;

use super::super::{check, design, draw, CheckOptions, Kind, Theme};
use super::render::Files;
use crate::app_ask::Column;
use crate::app_files::read;
use crate::small_app::page_json;

const PAGE: &str = "root = Page(\"T\", [Text(\"a\", class: \"hero\"), \
    Button(\"Delete\", \"add\", values: {title: \"a\"}, confirm: \"Delete it?\")])";

/// The fixed look starts so.
const FIXED: &str = ".vam-b-confirm{all:initial";
/// What holds an open question has its box at once.
const AT_ONCE: &str =
    ":where(:has(.vam-b-confirm:popover-open)){transition-behavior:normal!important}";
const MOTION: &str = "@media (prefers-reduced-motion:no-preference){";

/// The page CSS of the app with these files beside [`PAGE`], with the company's `motion`.
fn css_of(more: &[(&str, &str)], motion: &str, print: Option<&str>) -> String {
    let mut files = vec![
        ("app.blocks", PAGE),
        ("tables.sql", "create table t (title text);"),
        ("queries.sql", "-- name: items :many\nselect title from t;"),
        (
            "actions.sql",
            "-- name: add (title: text) :free\ninsert into t values (:title);",
        ),
    ];
    files.extend_from_slice(more);
    let files: crate::app_files::Files = files
        .iter()
        .map(|(n, t)| (n.to_string(), t.to_string()))
        .collect();
    let app = read(&files).unwrap();
    let title = Column {
        name: "title".to_string(),
        kind: "TEXT".to_string(),
        note: None,
    };
    let columns = BTreeMap::from([("items".to_string(), vec![title])]);
    let manifest = page_json(&app, &columns, 30);
    let data = json!({"items": []});
    let opts = CheckOptions {
        kind: Kind::App,
        files: None,
        app: Some(&app),
        stored: false,
    };
    let mut checked = check(PAGE, Some(&manifest), Some(&data), &opts).unwrap();
    checked.design = design::check(&files, &app).unwrap().map(|c| c.design);
    let theme = Theme {
        motion: motion.to_string(),
        ..Theme::default()
    };
    let drawn = draw(&checked, &data, &theme, &Files::default(), print).unwrap();
    drawn.page.css
}

const DESIGN: (&str, &str) = (
    "design/app.css",
    "@keyframes in { from { opacity: 0; transform: translateY(8px) } } \
     .hero { color: var(--h-ink) } :opening .hero { animation: in 1s } \
     .Button { transition: transform 1s }",
);
const PRINT: (&str, &str) = ("design/print.css", ".hero { color: var(--h-quiet) }");
const OWN_PRINT: &str = "@media print { .vam-b-title { margin: 0 } }";

#[test]
fn a_design_stands_after_vams_css_and_before_the_print_style() {
    let css = css_of(&[DESIGN], "normal", Some(OWN_PRINT));
    let at = |what: &str| css.find(what).unwrap_or_else(|| panic!("{what}: {css}"));
    assert!(at(".vam-b-page{") < at(".hero:not("), "{css}");
    assert!(at(FIXED) < at(".hero:not("), "{css}");
    assert!(at(".hero:not(") < at(".vam-b-title{margin:0}}"), "{css}");
}

#[test]
fn the_print_css_of_the_design_is_the_print_style() {
    let css = css_of(&[DESIGN, PRINT], "normal", Some(OWN_PRINT));
    assert!(!css.contains(".vam-b-title{margin:0}}"), "{css}");
    let paper = css.rfind("@media print{.hero:not(").expect("for paper");
    assert!(css.find("vam-app-in").is_some_and(|at| at < paper), "{css}");
}

#[test]
fn the_question_has_its_fixed_look_with_every_design_and_without_none() {
    for design in [DESIGN, PRINT] {
        let css = css_of(&[design], "normal", None);
        assert!(css.contains(FIXED), "{css}");
        assert!(
            css.contains(".vam-b-confirm[popover]:not(:popover-open){display:none!important}"),
            "{css}"
        );
        assert!(css.contains(AT_ONCE), "{css}");
        // What the fixed look reads is there.
        assert!(
            css.contains("--b-raised:") && css.contains("--b-wide:"),
            "{css}"
        );
    }
    let plain = css_of(&[], "normal", None);
    assert!(!plain.contains(FIXED), "{plain}");
    assert!(!plain.contains("transition-behavior"), "{plain}");
    assert!(!plain.contains("-webkit-text-security"), "{plain}");
}

#[test]
fn a_page_moves_as_much_as_the_company_says() {
    let full = css_of(&[DESIGN], "normal", None);
    assert!(
        full.contains(&format!("{MOTION}:root[data-vam-opening] .hero")),
        "{full}"
    );
    assert!(full.contains("translateY(8px)"), "{full}");

    let calm = css_of(&[DESIGN], "calm", None);
    assert!(
        calm.contains("@keyframes vam-app-in{0%{opacity:0}}"),
        "{calm}"
    );
    assert!(calm.contains("transition-property:color,"), "{calm}");

    let still = css_of(&[DESIGN], "none", None);
    for none in ["vam-app-in", "data-vam-opening", "transform 1s"] {
        assert!(!still.contains(none), "{none}: {still}");
    }
    assert!(still.contains(".hero:not("), "{still}");
}

#[test]
fn an_effect_moves_only_where_the_company_lets_all_move() {
    let page = "root = Page(\"T\", [Text(\"a\", class: \"fx-rise\")])";
    let css = |motion: &str| {
        let checked = {
            let manifest = json!({"format": "blocks/1", "schema": {"type": "object"},
                "handler": {"command": [crate::small_app::COMMAND]}});
            let opts = CheckOptions {
                kind: Kind::App,
                files: None,
                app: None,
                stored: false,
            };
            check(page, Some(&manifest), Some(&json!({})), &opts).unwrap()
        };
        let theme = Theme {
            motion: motion.to_string(),
            ..Theme::default()
        };
        let drawn = draw(&checked, &json!({}), &theme, &Files::default(), None).unwrap();
        drawn.page.css
    };
    assert!(css("normal").contains("fx-rise"));
    for motion in ["calm", "none"] {
        assert!(!css(motion).contains("fx-rise"), "{motion}");
    }
}

/// The largest design that passes still leaves the page room for VAM's CSS and a print style.
#[test]
fn a_large_design_fits_beside_vams_css_and_the_print_style() {
    let rules = |n: usize| -> String {
        (0..n)
            .map(|i| format!(".hero p:nth-child({i}) {{ color: var(--h-ink) }}\n"))
            .collect()
    };
    let app = rules(340);
    let paper = rules(160);
    let css = css_of(
        &[
            ("design/app.css", app.as_str()),
            ("design/print.css", paper.as_str()),
        ],
        "normal",
        None,
    );
    assert!(css.len() > 90 * 1024, "{}", css.len());
}
