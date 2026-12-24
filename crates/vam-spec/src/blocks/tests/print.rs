//! Printing: the host default and an app's own print style (CO-R201 to CO-R210).

use super::render::{theme, Files};
use super::*;
use crate::blocks::{
    check, print_css, render, render_with_print, CheckOptions, Kind, PrintCssError, HOST_CSS,
    MAX_PRINT_CSS_BYTES,
};

const APP: &str = r#"root = Page("Costs", [tabs])
tabs = Tabs([Tab("One", [Text("first")]), Tab("Two", [Text("second")])])"#;

fn folder(css: &str) -> Files {
    let mut f = Files::default();
    f.0.insert("print.css".into(), css.as_bytes().to_vec());
    f
}

fn own(css: &str) -> Result<String, PrintCssError> {
    print_css("print.css", &folder(css))
}

#[track_caller]
fn refused(css: &str, part: &str) {
    match own(css) {
        Err(PrintCssError::Refused(t)) => {
            assert!(t.contains("print.css") && t.contains(part), "{t}")
        }
        other => panic!("{css:?} gave {other:?}"),
    }
}

fn draw(print: Option<&str>) -> vam_page::CleanPage {
    let (files, data) = (Files::default(), json!({}));
    let checked = check(APP, None, Some(&data), &CheckOptions::new(Kind::Card)).unwrap();
    render_with_print(&checked, &data, &theme(), &files, print).unwrap()
}

#[test]
fn the_host_css_hides_controls_on_paper() {
    let (_, paper) = HOST_CSS.split_once("@media print {").unwrap();
    let (rule, _) = paper.split_once('}').unwrap();
    for part in [
        "button",
        ".vam-b-btn",
        ".vam-b-bform",
        ".vam-b-tablist",
        ".vam-b-search",
        ".vam-b-actions",
        "display: none",
    ] {
        assert!(rule.contains(part), "{part} is not hidden: {rule}");
    }
    let css = draw(None).css;
    assert!(css.contains("@media print"), "{css}");
}

#[test]
fn print_rules_sit_only_inside_media_print() {
    assert_eq!(HOST_CSS.matches("@media print").count(), 1);
    let (screen, paper) = HOST_CSS.split_once("@media print {").unwrap();
    assert!(!screen.contains(".vam-b-tablist, "), "{screen}");
    // The block is the last thing in the file: nothing for the screen comes after it.
    assert_eq!(paper.matches('{').count() + 1, paper.matches('}').count());
    assert!(paper.trim_end().ends_with("}\n}"), "{paper}");
}

#[test]
fn print_css_cannot_reach_the_screen() {
    let css = own("p { color: red }\n@media screen { p { color: blue } }\n@font-face { font-family: Inter; src: local(\"X\") }").unwrap();
    let css = css.trim();
    assert!(css.starts_with("@media print {"), "{css}");
    // The wrapper closes at the very end and nowhere before it.
    let mut depth = 0;
    for (i, c) in css.char_indices() {
        match c {
            '{' => depth += 1,
            '}' => {
                depth -= 1;
                assert!(depth > 0 || i == css.len() - 1, "closed early: {css}");
            }
            _ => {}
        }
    }
    // A brace that would close the wrapper early is refused, in the open or behind a string.
    refused("p { color: red } }\nbody { display: none }", ":1: ");
    refused("p { color: red }\n\n} body { display: none", ":3: ");
    refused("p { content: \"\n} } body { color: red }", "print.css");
}

#[test]
fn print_css_cannot_add_markup() {
    for bad in [
        "p{}</style><form data-vam-action=\"add\"><button>x</button></form><style>",
        "/* </STYLE ><p>x</p> */ p { color: red }",
        "p { content: \"</style>\" }",
    ] {
        refused(bad, "</style");
    }
    // An escaped end tag is only text to CSS, and may not come back as a real one.
    if let Ok(css) = own("p::before { content: \"\\3c /style>\" }") {
        assert!(!css.to_ascii_lowercase().contains("</style"), "{css}");
    }
}

#[test]
fn print_css_checks() {
    assert_eq!(
        print_css("print.css", &Files::default()),
        Err(PrintCssError::Missing)
    );
    refused("p { color: red", ":1: ");
    refused("p { color: red }\n@import url(\"other.css\");", "print.css");
    refused(&format!("/*{}*/", "x".repeat(MAX_PRINT_CSS_BYTES)), "32768");
    let mut f = Files::default();
    f.0.insert("print.css".into(), vec![0xff, 0xfe, 0x00]);
    assert!(
        matches!(print_css("print.css", &f), Err(PrintCssError::Refused(t)) if t.contains("UTF-8"))
    );
    // Braces in comments, strings and escapes are not blocks.
    own("/* } */ p::before { content: \"}\" } .a\\} { color: red }").unwrap();
}

#[test]
fn paper_size_margins_and_page_breaks_are_kept() {
    let css = own("@page { size: A4 landscape; margin: 12mm }\n.vam-b-tabpanel { display: block; break-before: page }").unwrap();
    for part in ["@page", "landscape", "12mm", "break-before: page"] {
        assert!(css.contains(part), "{part} is gone: {css}");
    }
    // And they are still there in the drawn page.
    assert!(draw(Some(&css)).css.contains("landscape"));
}

#[test]
fn print_css_follows_the_asset_rules() {
    refused(
        "p { background: url(https://example.com/a.png) }",
        "example.com",
    );
    refused("p { background: url(missing.png) }", "missing.png");
}

#[test]
fn the_app_print_style_comes_after_the_default() {
    let css = own(".vam-b-tablist { display: flex }").unwrap();
    let page = draw(Some(&css)).css;
    let last = page.rfind(".vam-b-tablist").unwrap();
    assert!(page.rfind("display: none").unwrap() < last, "{page}");
    assert_eq!(page.matches("@media print").count(), 2);
}

#[test]
fn without_a_print_style_the_page_is_as_before() {
    let (files, data) = (Files::default(), json!({}));
    let checked = check(APP, None, Some(&data), &CheckOptions::new(Kind::Card)).unwrap();
    assert_eq!(
        render(&checked, &data, &theme(), &files).unwrap(),
        draw(None)
    );
}
