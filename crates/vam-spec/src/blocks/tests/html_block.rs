//! The style of an `Html` block stays inside its block (BK-R61).

use serde_json::json;

use super::super::{check, render, CheckOptions, Kind, Theme};
use super::render::Files;

/// A card with one `Html` block whose style is `css`.
fn card(css: &str) -> String {
    format!("root = Page(\"T\", [Html(\"\"\"<p>x</p><style>{css}</style>\"\"\")])")
}

fn drawn(source: &str, stored: bool) -> Result<String, String> {
    let manifest = json!({"format": "blocks/1"});
    let opts = CheckOptions {
        stored,
        ..CheckOptions::new(Kind::Card)
    };
    let checked =
        check(source, Some(&manifest), Some(&json!({})), &opts).map_err(|f| f.to_text())?;
    let files = Files::default();
    render(&checked, &json!({}), &Theme::default(), &files)
        .map(|page| page.css)
        .map_err(|issues| format!("{issues:?}"))
}

#[test]
fn an_honest_style_reads_the_same_at_publishing_and_later() {
    let source = card("p { margin-top: 3px } @keyframes up { from { opacity: 0 } }");
    let new = drawn(&source, false).unwrap();
    assert_eq!(new, drawn(&source, true).unwrap());
    assert!(new.contains(".vam-b-html-1{& p{margin-top:3px}}"), "{new}");
    assert!(new.contains("@keyframes up{"), "{new}");
}

#[test]
fn a_rule_that_does_not_stay_inside_is_refused_and_an_older_page_still_opens() {
    for css in [
        "& ~ p { top: 7px }",
        "@keyframes vam-x { to { top: 7px } }",
        "@property --b-x { syntax: '*'; inherits: false }",
    ] {
        let source = card(&format!("{css} p {{ margin-top: 3px }}"));
        drawn(&source, false).expect_err(css);
        let out = drawn(&source, true).expect(css);
        assert!(out.contains("margin-top:3px"), "{out}");
        assert!(!out.contains("7px") && !out.contains("--b-x"), "{out}");
    }
}
