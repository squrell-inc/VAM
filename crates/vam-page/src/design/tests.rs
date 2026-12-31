//! What a design may and may not hold: each rule in each way of writing it.

use super::*;
use crate::IssueKind;
use std::fmt::Write as _;

/// An app with a few names.
struct App;

impl DesignNames for App {
    fn class(&self, name: &str) -> Result<DesignClass, Option<String>> {
        let worn = [
            "Page",
            "Button",
            "at-x",
            "at-people",
            "hot",
            "hero",
            "snack_table",
        ];
        if worn.contains(&name) {
            return Ok(DesignClass::default());
        }
        match name {
            "Stat-value" => Ok(DesignClass {
                selector: Some(".vam-b-stat-value".to_string()),
                movable: false,
            }),
            "deco" => Ok(DesignClass {
                selector: None,
                movable: true,
            }),
            _ => Err((name == "snack_tabel").then(|| "snack_table".to_string())),
        }
    }

    fn near(&self, word: &str, among: &[&str]) -> Option<String> {
        let close = |a: &&&str| a.len().abs_diff(word.len()) <= 1 && a.starts_with(&word[..1]);
        among.iter().find(close).map(|a| (*a).to_string())
    }
}

const APP: &str = "design/app.css";

fn check(files: &[(&str, &str)]) -> Result<Design, Vec<PageIssue>> {
    let files: Vec<DesignFile<'_>> = files
        .iter()
        .map(|(name, text)| DesignFile { name, text })
        .collect();
    check_design(&files, None, &App)
}

fn one(css: &str) -> Result<Design, Vec<PageIssue>> {
    check(&[(APP, css)])
}

fn passes(css: &str) -> Design {
    one(css).unwrap_or_else(|e| panic!("{css}\nrefused: {e:#?}"))
}

fn refused(css: &str) -> Vec<PageIssue> {
    match one(css) {
        Ok(design) => panic!("{css}\npassed as: {}", design.css(Motion::Full)),
        Err(faults) => faults,
    }
}

fn print(css: &str) -> Result<Design, Vec<PageIssue>> {
    let file = DesignFile {
        name: "design/print.css",
        text: css,
    };
    check_design(&[], Some(file), &App)
}

/// The property with its first letter written as an escape.
fn escaped(property: &str) -> String {
    let mut chars = property.chars();
    let first = chars.next().unwrap_or('a');
    format!("\\{:x} {}", u32::from(first), chars.as_str())
}

/// One declaration in each way of writing it. `first` is a value that may stand, for the
/// forms that set an own name twice.
fn forms(on: &str, property: &str, value: &str, first: &str) -> Vec<(&'static str, Vec<String>)> {
    let rule = |body: String| vec![format!("{on} {{ {body} }}")];
    let capitals = if value.contains("var(") {
        value.to_string()
    } else {
        value.to_ascii_uppercase()
    };
    let spaced = value.replacen(' ', " /* b */ ", 1);
    let upper = property.to_ascii_uppercase();
    let plain = format!("{property}: {value}");
    vec![
        ("as written", rule(plain.clone())),
        (
            "through an own name",
            rule(format!("--m: {value}; {property}: var(--m)")),
        ),
        (
            "as the second value of an own name",
            vec![format!(
                ".at-x {{ --m: {first} }} {on} {{ --m: {value}; {property}: var(--m) }}"
            )],
        ),
        (
            "through two own names",
            rule(format!("--n: {value}; --m: var(--n); {property}: var(--m)")),
        ),
        (
            "as a fallback",
            rule(format!("{property}: var(--none, {value})")),
        ),
        (
            "inside @media",
            vec![format!(
                "@media (min-width: 600px) {{ {on} {{ {plain} }} }}"
            )],
        ),
        (
            "nested in a rule",
            vec![format!(".at-people {{ {on} {{ {plain} }} }}")],
        ),
        (
            "in @media inside a rule",
            rule(format!("@media (min-width: 600px) {{ {plain} }}")),
        ),
        (
            "with escapes",
            rule(format!("{}: {value}", escaped(property))),
        ),
        (
            "with comments",
            rule(format!("{property} /* a */: /* b */ {spaced} /* c */")),
        ),
        ("in capitals", rule(format!("{upper}: {capitals}"))),
        (
            "in a second file",
            vec![
                rule(plain).remove(0),
                ".at-x { color: var(--h-ink) }".to_string(),
            ],
        ),
    ]
}

/// The files of one form, the keyframes of the motion rows in the first.
fn files_of(texts: &[String]) -> Vec<(&'static str, String)> {
    let names = if texts.len() == 1 {
        vec![APP]
    } else {
        vec!["design/cards.css", APP]
    };
    names
        .into_iter()
        .zip(texts)
        .enumerate()
        .map(|(i, (name, text))| {
            let start = if i == 0 {
                "@keyframes in { from { opacity: 0 } }\n"
            } else {
                ""
            };
            (name, format!("{start}{text}"))
        })
        .collect()
}

fn run(texts: &[String]) -> Result<Design, Vec<PageIssue>> {
    let files = files_of(texts);
    let files: Vec<(&str, &str)> = files.iter().map(|(n, t)| (*n, t.as_str())).collect();
    check(&files)
}

/// Each row: the property, a value that is refused and one that may stand.
fn each_row(on: &str, rows: &[(&str, &str, &str)]) {
    let mut wrong = String::new();
    for (property, bad, good) in rows {
        for (form, texts) in forms(on, property, bad, good) {
            if let Ok(design) = run(&texts) {
                let _ = writeln!(
                    wrong,
                    "{property}: {bad}, {form}, passed: {}",
                    design.css(Motion::Full)
                );
            }
        }
        // The name of a motion is written where it is used, in its own case.
        let named = good.starts_with("in ") || *good == "in";
        let by_name = ["own name", "fallback", "capitals"];
        for (form, texts) in forms(on, property, good, good) {
            if named && by_name.iter().any(|f| form.contains(f)) {
                continue;
            }
            if let Err(faults) = run(&texts) {
                let _ = writeln!(wrong, "{property}: {good}, {form}, refused: {faults:?}");
            }
        }
    }
    assert!(wrong.is_empty(), "{wrong}");
}

#[test]
fn colours_are_house_colours() {
    each_row(
        ".hot",
        &[
            ("color", "red", "var(--h-main)"),
            ("color", "#102030", "currentColor"),
            ("color", "rgb(1 2 3)", "transparent"),
            ("color", "rgb(from var(--h-main) 0 0 0)", "var(--h-ink)"),
            ("color", "oklch(50% 0.1 100)", "var(--h-ink)"),
            ("color", "Canvas", "var(--h-ink)"),
            ("color", "light-dark(red, blue)", "var(--h-ink)"),
            (
                "background-color",
                "red",
                "color-mix(in srgb, var(--h-main) 50%, transparent)",
            ),
            (
                "background-color",
                "color-mix(in srgb, var(--h-main) 50%, red)",
                "color-mix(in srgb, var(--h-main) 50%, var(--h-soft))",
            ),
            (
                "background",
                "linear-gradient(red, blue)",
                "linear-gradient(var(--h-main), var(--h-soft))",
            ),
            ("border", "1px solid red", "1px solid var(--h-line)"),
            ("fill", "blue", "var(--h-main)"),
            ("stroke", "#fff", "currentColor"),
            ("box-shadow", "0 0 4px #000", "0 0 4px var(--h-line)"),
            ("text-decoration-color", "gold", "var(--h-good)"),
        ],
    );
}

#[test]
fn sizes_and_corners_are_the_house_ones() {
    each_row(
        ".hot",
        &[
            ("font-size", "20px", "var(--h-t3)"),
            ("font-size", "calc(var(--h-t1) * 2)", "var(--h-t1)"),
            ("font-size", "calc(20px)", "var(--h-t2)"),
            ("border-radius", "8px", "var(--h-r2)"),
            ("border-radius", "10%", "50%"),
            ("border-radius", "calc(var(--h-r1) * 3)", "0"),
            ("border-top-left-radius", "4px", "var(--h-r1)"),
        ],
    );
}

#[test]
fn nothing_is_loaded() {
    let good = "linear-gradient(var(--h-main), var(--h-soft))";
    each_row(
        ".hot",
        &[
            ("background-image", "url(x.png)", good),
            ("background-image", "url(\"https://example.com/x\")", good),
            (
                "background-image",
                "url(data:image/gif;base64,R0lGOD)",
                good,
            ),
            ("background-image", "url(#a)", good),
            ("background-image", "image-set(\"x.png\" 1x)", good),
            ("background-image", "src(\"x.png\")", good),
            ("background", "var(--h-soft) url(x.png)", "var(--h-soft)"),
            ("cursor", "url(x.cur), auto", "pointer"),
            ("fill", "url(#g)", "var(--h-main)"),
        ],
    );
}

#[test]
fn a_thing_is_not_see_through_or_hidden() {
    each_row(
        ".hot",
        &[
            ("opacity", "0.1", "0.5"),
            ("opacity", "30%", "40%"),
            ("opacity", "0", "1"),
            ("opacity", "calc(0.1)", "calc(0.5)"),
            ("fill-opacity", "0", "0.4"),
            ("stroke-opacity", "0.2", "0.9"),
            ("visibility", "hidden", "visible"),
            ("visibility", "collapse", "visible"),
        ],
    );
}

#[test]
fn a_thing_stays_in_the_flow() {
    each_row(
        ".hot",
        &[
            ("position", "absolute", "relative"),
            ("position", "fixed", "static"),
            ("position", "sticky", "relative"),
            ("position", "inherit", "static"),
            ("cursor", "help", "pointer"),
            ("cursor", "none", "default"),
        ],
    );
}

#[test]
fn motion_ends_within_two_seconds() {
    each_row(
        ".hot:hover",
        &[
            ("animation", "in 1s infinite", "in 0.5s 3"),
            ("animation", "in 1s 4", "in 0.5s 3"),
            ("animation", "in 3s", "in 2s"),
            ("animation", "in 1s 1.5s", "in 1s 1s"),
            ("animation", "in 1s 3", "in 0.6s 3"),
            ("animation", "in 1e9s", "in 1s"),
            ("animation", "in 1s paused", "in 1s"),
            ("animation", "in calc(3s)", "in calc(1s)"),
            ("animation", "in 1s, in 5s", "in 1s, in 1s"),
            ("animation-iteration-count", "infinite", "2"),
            ("animation-iteration-count", "1e9", "3"),
            ("animation-duration", "3s", "1s"),
            ("animation-delay", "3s", "1s"),
            ("animation-name", "other", "in"),
            ("transition", "color 3s", "color 1s"),
            ("transition", "color 1s 1.5s", "color 1s 0.5s"),
            ("transition-duration", "3s", "var(--h-slow)"),
            ("transition-delay", "3s", "1s"),
        ],
    );
}

#[test]
fn text_is_short_and_stands_in_content() {
    let long = "\"0123456789012345678901234567890123456789x\"";
    each_row(
        ".hot::before",
        &[
            ("content", long, "\"new\""),
            (
                "content",
                "\"012345678901234567890\" \"012345678901234567890\"",
                "\"a\" \"b\"",
            ),
            ("content", "attr(title)", "\"\""),
            ("content", "counter(a)", "none"),
            ("list-style-type", "\"a long text\"", "none"),
            ("list-style", "\"a long text\"", "none"),
            ("text-overflow", "\"and more\"", "ellipsis"),
        ],
    );
    refused(".hot { content: \"new\" }");
    refused(".hot, .hot::after { content: \"new\" }");
}

#[test]
fn a_property_outside_the_list_is_refused() {
    let rows = [
        ("filter", "blur(2px)"),
        ("backdrop-filter", "blur(2px)"),
        ("mix-blend-mode", "difference"),
        ("mask", "none"),
        ("mask-image", "none"),
        ("clip-path", "inset(50%)"),
        ("font-family", "serif"),
        ("font", "20px serif"),
        ("pointer-events", "none"),
        ("user-select", "none"),
        ("direction", "rtl"),
        ("unicode-bidi", "bidi-override"),
        ("writing-mode", "vertical-rl"),
        ("zoom", "0.2"),
        ("content-visibility", "hidden"),
        ("interactivity", "inert"),
        ("color-scheme", "dark"),
        ("font-variant", "small-caps"),
        ("-webkit-text-fill-color", "red"),
        ("-webkit-text-security", "disc"),
        ("-webkit-mask", "none"),
        ("all", "unset"),
        ("quotes", "\"a\" \"b\""),
        ("text-emphasis", "\"x\""),
        ("anchor-name", "--a"),
        ("position-anchor", "--a"),
        ("view-transition-name", "a"),
        ("counter-reset", "a"),
        ("float", "left"),
        ("behavior", "none"),
        ("-moz-binding", "none"),
        ("unknown-thing", "1"),
    ];
    for (property, value) in rows {
        for (form, texts) in forms(".hot", property, value, value) {
            assert!(run(&texts).is_err(), "{property}: {value}, {form}");
        }
    }
}

#[test]
fn important_and_circles_are_refused() {
    refused(".hot { color: var(--h-ink) !important }");
    refused(".hot { color: var(--h-ink) ! IMPORTANT }");
    refused(".hot { --m: 1px !important }");
    refused(".hot { --m: var(--m); width: var(--m) }");
    refused(".hot { --m: var(--n); --n: var(--m); width: var(--m) }");
    refused(".hot { width: var(--never) }");
    refused(".hot { --m: ; width: var(--m) }");
    let mut many = String::new();
    for i in 0..9 {
        let _ = write!(many, ".at-x {{ --a: {i}px; --b: {i}px }}");
    }
    refused(&format!("{many} .hot {{ margin: var(--a) var(--b) }}"));
    refused(".hot { color: inherit; width: revert }");
    refused(".hot { color: initial }");
    passes(".hot { color: inherit; width: unset }");
}

#[test]
fn names_of_vam_are_not_set_or_read() {
    for css in [
        ".hot { --b-ink: transparent }",
        ".hot { --B-ink: transparent }",
        ".hot { --\\62-ink: transparent }",
        ".hot { --h-main: transparent }",
        ".hot { --H-main: transparent }",
        ".hot { --vam-brand: transparent }",
        ":root { --b-ink: transparent }",
        ".hot { color: var(--b-ink) }",
        ".hot { color: var(--\\62-ink) }",
        ".hot { color: var(--vam-brand) }",
        ".hot { color: var(--h-none) }",
        ".hot { --m: var(--b-ink) }",
        ".hot { color: var(--m, var(--b-ink)) }",
        "@media (min-width: 1px) { .hot { --b-ink: red } }",
        "@property --b-ink { syntax: '*'; inherits: false }",
        "@property --mine { syntax: '*'; inherits: false }",
        "@keyframes a { to { --b-ink: transparent } }",
        "@container style(--b-ink) { .hot { width: 1px } }",
        "@container vam-app (min-width: 1px) { .hot { width: 1px } }",
        "@supports (--b-ink: red) { .hot { width: 1px } }",
        ".hot { container-name: vam-app }",
        ".hot { container: vam-app / inline-size }",
    ] {
        refused(css);
    }
}

#[test]
fn a_rule_starts_at_a_class_of_the_app() {
    for css in [
        "button { width: 1px }",
        "* { width: 1px }",
        ".hot * { width: 1px }",
        "#vam-c3 { width: 1px }",
        ".hot #a { width: 1px }",
        "[popover] { width: 1px }",
        ".hot [role=alertdialog] { width: 1px }",
        ".hot [data-vam-message] { width: 1px }",
        ".hot[id] { width: 1px }",
        ".hot::backdrop { width: 1px }",
        ".hot::part(x) { width: 1px }",
        ".hot::first-line { width: 1px }",
        ".hot:popover-open { width: 1px }",
        ".hot:empty { width: 1px }",
        ".hot:where(p) { width: 1px }",
        ".hot:nth-child(1 of .hot) { width: 1px }",
        ".hot::before:hover { width: 1px }",
        ".hot::before .at-x { width: 1px }",
        ".hot:is(::before) { width: 1px }",
        ".nothing { width: 1px }",
        ":root { width: 1px }",
        ":root .hot { width: 1px }",
        ".hot :root { width: 1px }",
        ":opening { width: 1px }",
        ".hot :opening { width: 1px }",
        ".hot:is(:root) { width: 1px }",
        "& .hot { width: 1px } button & { width: 1px }",
        "> .hot { width: 1px }",
        ":is(.hot, button) { width: 1px }",
        ":not(.hot) { width: 1px }",
        ":has(.hot) { width: 1px }",
        ".hot, button { width: 1px }",
    ] {
        refused(css);
    }
}

#[test]
fn a_rule_can_not_start_or_name_a_name_of_vam() {
    for css in [
        ".vam-b-confirm { width: 1px }",
        ".\\76 am-b-confirm { width: 1px }",
        ".VAM-b-confirm { width: 1px }",
        ".hot .vam-b-confirm { width: 1px }",
        ".hot:is(.vam-b-confirm) { width: 1px }",
        ".hot:not(.vam-b-confirm) { width: 1px }",
        ".hot:has(.vam-b-confirm) { width: 1px }",
        ".hot:has(> .vam-b-confirm) { width: 1px }",
        ".hot:has(> [popover]) { width: 1px }",
        ".hot:is(.at-x:has(.vam-b-more)) { width: 1px }",
        ".hot { & .vam-b-confirm { width: 1px } }",
        ".hot { @media (min-width: 1px) { & .vam-b-confirm { width: 1px } } }",
        ".hot, .vam-b-confirm { width: 1px }",
    ] {
        let faults = refused(css);
        assert!(!faults.is_empty(), "{css}");
    }
    let faults = refused(".Page .vam-b-confirm { width: 1px }");
    assert_eq!((faults[0].file.as_str(), faults[0].line), (APP, 1));
    assert!(faults[0].message.contains("vam-"), "{faults:?}");
}

#[test]
fn every_subject_has_the_guard() {
    let guard = selector::guard();
    let css = "
        .hot { width: 1px }
        .hot p, .at-x > :last-child ~ div { width: 1px }
        .hot { :hover { width: 2px } & + p { width: 3px } button & { width: 1px } }
        .hot:has(button:focus-visible) { width: 1px }
        .hot::before { content: \"\" }
        @media (min-width: 1px) { .at-people button { width: 1px } }
    ";
    let css = css.replace("button & { width: 1px }", "& & button { width: 1px }");
    let design = passes(&css);
    let written = design.css(Motion::Full);
    // One guard for each selector of each rule, and one in the rule that VAM adds for `::before`.
    let selectors = written.matches(&guard).count();
    assert_eq!(selectors, 10, "{written}");
    assert!(written.contains(&format!("{guard}::before")), "{written}");
    assert!(!written.contains('&'), "{written}");
}

#[test]
fn pieces_get_their_names_and_parts_theirs() {
    let design = passes(".Stat-value, .Page button { color: var(--h-ink) }");
    let css = design.css(Motion::Full);
    assert!(css.contains(".vam-b-stat-value:not("), "{css}");
    assert!(css.contains(".Page button:not("), "{css}");
    let classes: Vec<&str> = design.classes().iter().map(String::as_str).collect();
    assert_eq!(classes, ["Page", "Stat-value"]);
}

#[test]
fn an_unknown_class_gets_a_near_name() {
    let faults = refused("\n.snack_tabel { width: 1px }");
    assert_eq!(faults[0].line, 2);
    assert!(faults[0].fix.contains("snack_table"), "{faults:?}");
}

#[test]
fn a_box_is_taken_out_of_the_flow_only_where_nothing_is_pressed() {
    passes(".hot::before { position: absolute; content: \"\" }");
    passes(".deco { position: absolute }");
    passes(".hot .deco { position: absolute }");
    refused(".deco p { position: absolute }");
    refused(".deco, .hot { position: absolute }");
    refused("@keyframes a { to { position: absolute } }");
}

#[test]
fn motion_plays_only_at_an_opening_or_under_the_hand() {
    let frames = "@keyframes in { from { opacity: 0 } }";
    for on in [
        ".hot:hover",
        ".hot:focus-visible",
        ".hot:active",
        ":opening .hero",
        ".hot:hover p",
    ] {
        let css = passes(&format!("{frames} {on} {{ animation: in 1s }}")).css(Motion::Full);
        assert!(css.contains("@keyframes vam-app-in{"), "{css}");
        assert!(
            css.contains("animation:1s vam-app-in") || css.contains("vam-app-in"),
            "{css}"
        );
    }
    for on in [
        ".hot",
        ".hot:is(:hover, .at-x)",
        ".hot:not(:hover)",
        ".hot:has(:hover)",
        ".hot, .at-x:hover",
    ] {
        refused(&format!("{frames} {on} {{ animation: in 1s }}"));
    }
    passes(".hot { transition: color 1s }");
}

#[test]
fn the_long_forms_of_motion_add_up() {
    let frames = "@keyframes in { from { opacity: 0 } }";
    for more in [
        ".at-x:hover { animation-delay: 1.5s }",
        ".at-x:hover { animation-iteration-count: 3 }",
    ] {
        refused(&format!(
            "{frames} .hot:hover {{ animation: in 1s }} {more}"
        ));
    }
    refused(".hot { transition: color 1.5s } .at-x { transition-delay: 1s }");
}

#[test]
fn a_motion_is_named_in_the_design() {
    let frames = "@keyframes in { from { opacity: 0 } }";
    for css in [
        ".hot:hover { animation: h-rise 1s }",
        ".hot:hover { animation: vam-b-pop 1s }",
        ".hot:hover { animation-name: vam-b-pop }",
        "@keyframes vam-b-pop { to { opacity: 1 } }",
        "@keyframes h-rise { to { opacity: 1 } }",
        "@keyframes VAM-x { to { opacity: 1 } }",
        "@keyframes \\76 am-x { to { opacity: 1 } }",
        "@keyframes none { to { opacity: 1 } }",
        "@keyframes infinite { to { opacity: 1 } }",
        "@keyframes \"a b\" { to { opacity: 1 } }",
        ".hot { @keyframes a { to { opacity: 1 } } }",
        "@keyframes a { to { transition: color 1s } }",
        "@keyframes a { to { animation-duration: 9s } }",
        "@keyframes a { to { content: \"x\" } }",
        "@keyframes a { to { --x: 1 } }",
        "@keyframes a { to { color: red } }",
        "@keyframes a { 50% { color: var(--h-ink) !important } }",
    ] {
        refused(&format!("{frames}\n{css}"));
    }
}

#[test]
fn a_motion_that_hides_ends_visible_and_runs_forward() {
    passes("@keyframes a { from { opacity: 0; visibility: hidden } to { opacity: 1 } }");
    for css in [
        "@keyframes a { to { opacity: 0 } }",
        "@keyframes a { 100% { visibility: hidden } }",
        "@keyframes a { from, to { opacity: 0.1 } }",
        "@keyframes a { from { opacity: 0 } } .hot:hover { animation: a 1s reverse }",
        "@keyframes a { from { opacity: 0 } } .hot:hover { animation: a 1s alternate 2 }",
        "@keyframes a { from { opacity: 0 } } .hot:hover { animation-direction: reverse }",
        ".at-x { --o: 0 } @keyframes a { to { opacity: var(--o) } }",
    ] {
        refused(css);
    }
}

#[test]
fn only_the_allowed_at_rules_stand() {
    for css in [
        "@layer a;",
        "@layer a { .hot { width: 1px } }",
        "@layer vam { .hot { width: 1px } }",
        "@namespace svg url(http://www.w3.org/2000/svg);",
        "@namespace x \"y\";",
        "@font-face { font-family: a; src: url(a.woff2) }",
        "@font-feature-values a { @styleset { b: 1 } }",
        "@font-palette-values --a { font-family: a }",
        "@counter-style a { system: cyclic; symbols: \"a\" }",
        "@scope (.hot) { p { width: 1px } }",
        "@starting-style { .hot { width: 1px } }",
        ".hot { @starting-style { width: 1px } }",
        "@view-transition { navigation: auto }",
        "@position-try --a { top: 0 }",
        "@page { margin: 0 }",
        "@unknown { .hot { width: 1px } }",
        "@-moz-document url-prefix() { .hot { width: 1px } }",
        "@viewport { width: 1px }",
        "@custom-media --a (min-width: 1px);",
        "@nest .hot { width: 1px }",
        "@media print { .hot { width: 1px } }",
        "@media not screen { .hot { width: 1px } }",
        "@media only print { .hot { width: 1px } }",
        "@media screen { @media print { .hot { width: 1px } } }",
        "@media (scripting) { .hot { width: 1px } }",
        "@media (prefers-color-scheme: dark) { .hot { width: 1px } }",
        "@supports (background: url(x)) { .hot { width: 1px } }",
        "@supports font-tech(color-svg) { .hot { width: 1px } }",
        "@import url(x.css) screen;",
        "@import \"a.css\" layer(a);",
        "@import \"a.css\" supports(display: grid);",
        "@media screen { @import \"a.css\"; }",
        ".hot { width: 1px } @import \"a.css\";",
    ] {
        refused(css);
    }
    for css in [
        "@media (min-width: 600px) { .hot { width: 1px } }",
        "@media screen and (400px <= width < 900px) { .hot { width: 1px } }",
        "@media (prefers-reduced-motion: no-preference), (prefers-contrast: more) { .hot { width: 1px } }",
        "@container (min-width: 300px) { .hot { width: 1px } }",
        "@container card (min-width: 300px) { .hot { width: 1px } }",
        "@supports (display: grid) and selector(.hot:has(p)) { .hot { width: 1px } }",
        ":root { --gap: 1rem } .hot { gap: var(--gap) }",
    ] {
        passes(css);
    }
}

#[test]
fn an_import_brings_in_a_file_of_the_design() {
    let cards = ("design/cards.css", ".hot { width: 1px }");
    check(&[cards, (APP, "@import \"cards.css\"; .at-x { width: 1px }")]).unwrap();
    check(&[cards, (APP, "@import './cards.css';")]).unwrap();
    for css in [
        "@import \"other.css\";",
        "@import url(x.css);",
        "@import \"https://example.com/x.css\";",
        "@import \"../cards.css\";",
    ] {
        assert!(check(&[cards, (APP, css)]).is_err(), "{css}");
    }
}

#[test]
fn paper_has_its_own_file() {
    print("@page { margin: 2cm; size: A4 } .hot { width: 10cm }").unwrap();
    let design = print("@page :first { margin-top: 1in } .hot { color: var(--h-ink) }").unwrap();
    assert!(design.print_css().starts_with("@media print{"));
    assert!(design.css(Motion::Full).is_empty());
    for css in [
        "button { width: 1px }",
        ".hot { color: red }",
        ".hot { background: url(x.png) }",
        ".hot { position: fixed }",
        ".vam-b-confirm { width: 1px }",
        "@page { color: red }",
        "@page { margin: var(--m) }",
        "@page { margin: url(x) }",
        "@page a { margin: 0 }",
        "@page { @top-center { content: \"x\" } }",
        "@import \"a.css\" print;",
        "@font-face { font-family: a; src: url(a.woff2) }",
    ] {
        assert!(print(css).is_err(), "{css}");
    }
    refused(".hot { width: 10cm }");
}

#[test]
fn a_pair_that_may_be_hard_to_read_warns() {
    let design = passes(".snack_table { color: var(--h-quiet); background-color: var(--h-main) }");
    let warnings = design.warnings();
    assert_eq!(warnings.len(), 1);
    assert_eq!(warnings[0].kind, IssueKind::HardToRead);
    assert_eq!(warnings[0].severity, crate::Severity::Warning);
    assert!(warnings[0].message.contains("quiet"), "{warnings:?}");
    let design = passes(".Button { color: var(--h-ink); background: var(--h-main) }");
    assert!(design.warnings()[0].message.contains("company"));
    let design = passes(".hot { color: var(--h-ink); background: var(--h-paper) }");
    assert!(design.warnings().is_empty());
}

#[test]
fn faults_give_the_file_and_the_line_and_at_most_twenty() {
    let cards = "\n.snack_table {\n  color: red;\n}\n";
    let faults = check(&[("design/cards.css", cards), (APP, "@import \"cards.css\";")]);
    let faults = faults.unwrap_err();
    assert_eq!(
        (faults[0].file.as_str(), faults[0].line),
        ("design/cards.css", 2)
    );
    let many: String = (0..30)
        .map(|i| format!(".a{i} {{ width: 1px }}\n"))
        .collect();
    let faults = refused(&many);
    assert_eq!(faults.len(), 20);
    assert_eq!(faults[19].line, 20);
}

#[test]
fn what_can_not_be_read_gives_nothing() {
    for css in [
        ".hot { width: 1px",
        ".hot { width: 1px } }",
        ".hot { width: 1px } .hot[ {",
        ".hot { color red }",
        ".hot { width: 1px; }{ }",
        ".hot { width: expression(alert(1)) }",
        ".hot { width: EXPRESSION(alert(1)) }",
        ".hot { width: attr(data-w px) }",
        ".hot { width: \\61ttr(data-w px) }",
        ".hot { --x: calc(1px + attr(data-w px)) }",
        ".hot::after { content: \"</style><script>alert(1)</script>\" }",
        ".hot::after { content: \"\\3c/style><b>\" }",
        ".hot { width: 1px } </style><script>",
        "<!-- .hot { width: 1px } -->",
    ] {
        assert!(
            one(css).map_or(true, |d| !d.css(Motion::Full).contains('<')),
            "{css}"
        );
    }
}

/// The known ways around the page check, each in a design.
#[test]
fn the_tricks_against_the_page_check_are_refused() {
    let at_rules = [
        "@import url(x.css);",
        "@import 'x.css' screen;",
        "a{color:red} @import url(x.css);",
        "@media print { @import 'x.css'; }",
        "@IMPORT url(x.css);",
        "@\\69mport url(x.css);",
        "@namespace svg url(http://www.w3.org/2000/svg);",
        "@layer vam.locked { a { color: red } }",
        "@LAYER Vam.Locked { a { color: red } }",
        "@layer v\\61m { a { color: red } }",
        "@l\\61yer vam { a { color: red } }",
        "@layer /* x */ vam/**/.locked { a { color: red } }",
        "@layer vam;",
        "@layer x, vam;",
        "@import 'x.css' layer( VAM.locked );",
        "@property --vam-brand { syntax: '<color>'; inherits: true; initial-value: red }",
        "@unknown url(https://evil.example/u) { a { b: c } }",
    ];
    for css in at_rules {
        refused(css);
    }
    for body in [
        "background: url(https://evil.example/a)",
        "background: URL(\"https://evil.example/a\")",
        "background: u\\72l(https://evil.example/a)",
        "background-image: image-set(\"https://evil.example/a.png\" 1x)",
        "background-image: -webkit-image-set(url(https://evil.example/a.png) 1x)",
        "--x: image-set(\"https://evil.example/a.png\" 1x); background: var(--x)",
        "--x: url(https://evil.example/a)",
        "unknown-prop: url(https://evil.example/a)",
        "mask: src(\"https://evil.example/a\")",
        "cursor: url(https://evil.example/c.cur), auto",
        "list-style: url(https://evil.example/a)",
        "border-image: url(https://evil.example/a) 30",
        "content: url(https://evil.example/a)",
        "filter: url(https://evil.example/f.svg#x)",
        "behavior: url(x.htc)",
        "-moz-binding: url(x.xml#xss)",
        "--vam-brand: red",
        "--VAM-brand: red",
        "clip-path: url(#c)",
    ] {
        for css in [
            format!(".hot {{ {body} }}"),
            format!("@media screen {{ .hot {{ {body} }} }}"),
            format!(".hot {{ & p {{ {body} }} }}"),
            format!(".hot::before {{ {body} }}"),
        ] {
            refused(&css);
        }
    }
}

/// Deep CSS is refused before it is parsed: on a small stack too.
#[test]
fn deep_css_is_refused_without_overflowing_a_small_stack() {
    let cases = [
        ".hot{".repeat(1000),
        format!("{}{}", ".hot{".repeat(1000), "}".repeat(1000)),
        "@media screen{".repeat(1000),
        "@supports (a:b){".repeat(1000),
        format!(".hot{{width:{}}}", "(".repeat(5000)),
        format!(".hot{{width:{}1px}}", "calc(".repeat(5000)),
        format!(".hot{{--x:{}}}", "[".repeat(5000)),
        format!(
            ".hot{}{}{{width:1px}}",
            ":is(.hot".repeat(3000),
            ")".repeat(3000)
        ),
        format!(".hot{}{{width:1px}}", ":not(".repeat(5000)),
    ];
    for css in cases {
        let handle = std::thread::Builder::new()
            .stack_size(2 * 1024 * 1024)
            .spawn(move || one(&css).is_err())
            .unwrap();
        assert!(handle.join().unwrap());
    }
}

#[test]
fn large_designs_are_refused_with_both_sizes() {
    let long = ".hot { width: 1px }\n".repeat(4000);
    let faults = refused(&long);
    assert!(faults[0].message.contains("at most"), "{faults:?}");
    let paper = ".hot { width: 1px }\n".repeat(2000);
    assert!(print(&paper).is_err());
    // Short as written, long with the guard on every selector.
    let list = vec![".hot p"; 200].join(",");
    let grown = format!("{list} {{ width: 1px }}").repeat(3);
    assert!(grown.len() < 8 * 1024);
    let faults = refused(&grown);
    assert!(faults[0].message.contains("as written"), "{faults:?}");
}

#[test]
fn nesting_that_multiplies_is_refused_in_time() {
    let list = ".hot p, .at-x p, .at-people p, .Page p";
    let mut css = String::new();
    for _ in 0..12 {
        let _ = write!(css, "{list} {{ ");
    }
    css.push_str("width: 1px");
    css.push_str(&" }".repeat(12));
    let start = std::time::Instant::now();
    refused(&css);
    assert!(start.elapsed().as_secs() < 5);
}

#[test]
fn nesting_that_copies_long_selectors_is_refused_in_time() {
    let long = ".hot".repeat(1000);
    let amps = "& ".repeat(10_000);
    let list = vec!["& p"; 5_000].join(",");
    let many = "p { width: 1px }".repeat(1000);
    for inner in [
        format!("{amps} {{ width: 1px }}"),
        format!("{list} {{ width: 1px }}"),
        many,
        format!("& :is({}) {{ width: 1px }}", vec!["&"; 8_000].join(",")),
    ] {
        let css = format!("{long} {{ {inner} }}");
        let start = std::time::Instant::now();
        refused(&css);
        assert!(start.elapsed().as_secs() < 2, "{}", &inner[..40]);
    }
}

#[test]
fn own_names_that_stand_for_much_are_refused_in_time() {
    let mut css = String::new();
    for i in 0..60 {
        let long = format!("{i}px ").repeat(100);
        let _ = writeln!(css, ".at-x {{ --a: {long} }}");
    }
    css.push_str(&".hot { margin: var(--a) }".repeat(500));
    let start = std::time::Instant::now();
    refused(&css);
    assert!(start.elapsed().as_secs() < 5);
}

#[test]
fn the_second_gate_alone_refuses() {
    let guard = selector::guard();
    let good = format!(
        ".hot{guard}{{width:1px}}.vam-b-stat-value{guard}::before{{content:\"a\"}}\
         @media screen{{.hot p{guard}{{color:var(--h-ink)}}}}@keyframes vam-app-a{{to{{opacity:1}}}}"
    );
    assert!(gate::passes(&good, false), "{good}");
    for bad in [
        ".hot{width:1px}".to_string(),
        format!(".hot{guard} p{{width:1px}}"),
        format!(".hot{guard},.hot{{width:1px}}"),
        format!(".vam-b-confirm{guard}{{width:1px}}"),
        format!(".vam-b-confirm p{guard}{{width:1px}}"),
        format!(".hot [data-vam-message]{guard}{{width:1px}}"),
        format!(".hot #vam-c1{guard}{{width:1px}}"),
        format!(".hot{guard}{{width:1px;& p{{width:1px}}}}"),
        format!(".hot{guard}{{width:1px !important}}"),
        format!(".hot{guard}{{zoom:2}}"),
        format!(".hot{guard}{{color:red}}"),
        format!(".hot{guard}{{--b-ink:1px}}"),
        format!(".hot{guard}{{background:url(x)}}"),
        "@keyframes vam-b-pop{to{opacity:1}}".to_string(),
        "@keyframes a{to{opacity:1}}".to_string(),
        "@keyframes app-a{to{opacity:1}}".to_string(),
        format!(".hot{guard}{{pointer-events:none}}"),
        format!(".hot{guard}::after{{pointer-events:auto}}"),
        "@layer a{}".to_string(),
        "@unknown;".to_string(),
        "@font-face{font-family:a}".to_string(),
        "@page{margin:0}".to_string(),
        "@import \"a.css\";".to_string(),
        "@property --a{syntax:\"*\";inherits:false}".to_string(),
        ".hot{".to_string(),
    ] {
        assert!(!gate::passes(&bad, false), "{bad}");
    }
    assert!(gate::passes("@page{margin:0}", true));
}

#[test]
fn what_is_written_passes_the_gate_again() {
    let design = passes(
        ":root { --gap: 0.5rem; --tone: var(--h-main) }
         .Page { display: grid; gap: var(--gap); grid-template-areas: \"a b\"; margin: -4px 0 }
         .hot { color: var(--tone); border: 1px solid var(--h-line); border-radius: var(--h-r2) }
         .hot:nth-child(2n+1) [aria-current=\"page\"] { font-weight: 600 }
         .at-x > p + p ~ p, .at-x:not(.hot, :first-child) li[open] { line-height: 1.4 }
         :opening .hero { animation: in var(--h-slow) var(--h-ease) }
         @keyframes in { from { opacity: 0; transform: translateY(8px) } }",
    );
    assert!(
        gate::passes(&design.css(Motion::Full), false),
        "{}",
        design.css(Motion::Full)
    );
}

/// A small generator of numbers that gives the same ones each run.
struct Random(u64);

impl Random {
    fn below(&mut self, n: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 % n as u64) as usize
    }

    fn of<'a>(&mut self, list: &[&'a str]) -> &'a str {
        list[self.below(list.len())]
    }
}

const SELECTORS: &[&str] = &[
    ".hot",
    ".at-x",
    ".Page",
    ".deco",
    ".Stat-value",
    "button",
    "p",
    "*",
    "&",
    "#a",
    "> p",
    ".vam-b-confirm",
    ".\\76 am-b-more",
    ":root",
    ":opening",
    ":hover",
    "::before",
    "::backdrop",
    "[open]",
    "[popover]",
    "[data-vam-message]",
    ":has(",
    ":is(",
    ":not(",
    ":where(",
    ")",
    ":nth-child(2)",
    ",",
    " ",
    " ",
    ">",
    "+",
    "~",
    ".",
];
const NAMES: &[&str] = &[
    "color",
    "background",
    "width",
    "position",
    "opacity",
    "visibility",
    "content",
    "animation",
    "animation-delay",
    "transition",
    "font-size",
    "border-radius",
    "--m",
    "--n",
    "--b-ink",
    "zoom",
    "margin",
    "container-name",
    "c\\6Flor",
    "COLOR",
];
const VALUES: &[&str] = &[
    "red",
    "var(--h-main)",
    "var(--m)",
    "var(--n)",
    "var(--n, red)",
    "var(--b-ink)",
    "1px",
    "0.1",
    "1",
    "absolute",
    "relative",
    "hidden",
    "infinite",
    "a 1s",
    "a 9s",
    "url(x)",
    "\"text\"",
    "!important",
    "calc(",
    ")",
    "(",
    "vam-app",
    "transparent",
    "#000",
    ";",
    "{",
    "}",
    "</style>",
    "\\",
    "'",
    "/*",
    "*/",
    "@media",
    ",",
];
const AT: &[&str] = &[
    "@media screen",
    "@media print",
    "@media (min-width: 1px)",
    "@supports (a: b)",
    "@container (width > 1px)",
    "@keyframes a",
    "@keyframes vam-b-pop",
    "@layer vam",
    "@scope",
    "@property --b-ink",
    "@page",
    "@unknown",
];

fn sheet(random: &mut Random) -> String {
    let mut css = String::new();
    if random.below(3) == 0 {
        css.push_str("@keyframes a { from { opacity: 0 } }");
    }
    for _ in 0..=random.below(4) {
        let wrapped = random.below(5) == 0;
        if wrapped {
            css.push_str(random.of(AT));
            css.push('{');
        }
        // Most sheets start at a class, so that many get past the first rule.
        if random.below(4) > 0 {
            css.push_str(random.of(&[".hot", ".at-x", ".deco", ":opening .hero", ".hot:hover"]));
        }
        for _ in 0..random.below(3) {
            css.push_str(random.of(SELECTORS));
        }
        css.push('{');
        for _ in 0..=random.below(3) {
            css.push_str(random.of(NAMES));
            css.push(':');
            css.push_str(random.of(VALUES));
            if random.below(5) == 0 {
                css.push(' ');
                css.push_str(random.of(VALUES));
            }
            css.push(';');
        }
        css.push('}');
        if wrapped {
            css.push('}');
        }
    }
    css
}

#[test]
fn ten_thousand_made_sheets_are_refused_or_pass_the_gate() {
    let mut random = Random(0x5eed_cafe_f00d_0001);
    let mut passed = 0;
    for _ in 0..10_000 {
        let css = sheet(&mut random);
        let start = std::time::Instant::now();
        if let Ok(design) = one(&css) {
            passed += 1;
            let written = design.css(Motion::Full);
            assert!(gate::passes(&written, false), "{css}\n{written}");
            assert!(!written.contains(".vam-b-confirm p"), "{css}\n{written}");
            assert!(!written.contains('<'), "{css}\n{written}");
        }
        assert!(start.elapsed().as_secs() < 1, "{css}");
    }
    assert!(passed > 50, "only {passed} passed");
}

#[test]
fn an_opening_is_the_mark_of_the_page() {
    let design = passes(
        "@keyframes in { from { opacity: 0 } } :opening .hero { animation: in 1s } \
         .hot { :opening & { transition: color 1s } }",
    );
    let css = design.css(Motion::Full);
    assert!(css.contains(":root[data-vam-opening] .hero:not("), "{css}");
    assert!(css.contains(":root[data-vam-opening] .hot:not("), "{css}");
    assert!(!css.contains(":opening"), "{css}");
    for css in [
        ":opening.hero { width: 1px }",
        ".hero:opening { width: 1px }",
        "div:opening .hero { width: 1px }",
    ] {
        refused(css);
    }
}

const MOVING: &str = "@keyframes in { from { opacity: 0; transform: translateY(8px) } }
    :opening .hero { color: var(--h-ink); animation: in 1s }
    .hot { transition: transform 1s, color 1s }
    @media (min-width: 1px) { .hot:hover { animation: in 1s } }";

#[test]
fn motion_stands_where_the_device_lets_it() {
    let css = passes(MOVING).css(Motion::Full);
    let may = "@media (prefers-reduced-motion:no-preference){";
    assert_eq!(css.matches(may).count(), 3, "{css}");
    for part in css.split(may) {
        let outside = part.split_once("}}").map_or("", |(_, after)| after);
        let outside = outside.split("@media").next().unwrap_or_default();
        assert!(
            !outside.contains("animation:") && !outside.contains("transition:"),
            "{css}"
        );
    }
    let plain = css.split(may).next().unwrap_or_default();
    assert!(!plain.contains("animation:"), "{css}");
}

#[test]
fn a_calm_company_keeps_changes_of_colour_and_see_through() {
    let css = passes(MOVING).css(Motion::Calm);
    assert!(!css.contains("transform:"), "{css}");
    assert!(css.contains("@keyframes vam-app-in{"), "{css}");
    assert!(css.contains("opacity:0"), "{css}");
    // After whatever the rule names, so only these change.
    let (named, after) = css.split_once("transition-property:").expect("the list");
    assert!(named.contains("transition:transform"), "{css}");
    assert!(after.starts_with("color,background-color,"), "{css}");
}

#[test]
fn a_company_without_motion_gets_none() {
    let css = passes(MOVING).css(Motion::Still);
    for none in ["animation", "transition", "@keyframes", "prefers-reduced"] {
        assert!(!css.contains(none), "{none}: {css}");
    }
    assert!(css.contains("color:var(--h-ink)"), "{css}");
    assert_eq!(Motion::of("none"), Motion::Still);
    assert_eq!(Motion::of("fast"), Motion::Still);
    assert_eq!(Motion::of("calm"), Motion::Calm);
    assert_eq!(Motion::of("normal"), Motion::Full);
}

#[test]
fn the_gate_takes_motion_only_behind_the_devices_word() {
    let guard = selector::guard();
    let moving = format!(".hot{guard}{{transition:color 1s}}");
    assert!(!gate::passes(&moving, false));
    let may = "@media (prefers-reduced-motion:no-preference)";
    assert!(gate::passes(&format!("{may}{{{moving}}}"), false));
    let opening = format!(":root[data-vam-opening] .hot{guard}{{width:1px}}");
    assert!(gate::passes(&opening, false), "{opening}");
    for other in [
        format!(".hot :root[data-vam-opening]{guard}{{width:1px}}"),
        format!(":root[data-vam-launch] .hot{guard}{{width:1px}}"),
    ] {
        assert!(!gate::passes(&other, false), "{other}");
    }
}

#[test]
fn a_motion_of_a_design_is_written_under_a_name_of_vam() {
    let css = passes("@keyframes in { from { opacity: 0 } } .hot:hover { animation: in 1s }")
        .css(Motion::Full);
    assert!(css.contains("@keyframes vam-app-in{"), "{css}");
    assert!(css.contains("animation:1s vam-app-in"), "{css}");
    refused("@keyframes vam-app-in { to { opacity: 1 } }");
}

#[test]
fn a_motion_reads_only_own_names_that_the_design_sets() {
    let frames = "@keyframes in { from { opacity: 0 } }";
    for css in [
        ".hot:hover { animation: var(--w, none) }",
        ".hot:hover { animation-name: var(--w, none) }",
        ".hot:hover { animation: in 1s, var(--w, none) }",
        ".hot { --m: var(--w, none) } .hot:hover { animation: var(--m) }",
    ] {
        refused(&format!("{frames} {css}"));
    }
    passes(&format!(
        "{frames} .hot {{ --d: 1s }} .hot:hover {{ animation: in var(--d, 2s) }}"
    ));
    passes(".hot { width: var(--w, 1px) }");
}

#[test]
fn a_motion_runs_at_least_once() {
    each_row(
        ".hot:hover",
        &[
            ("animation", "in 1s 0 forwards", "in 1s 1 forwards"),
            ("animation-iteration-count", "0", "1"),
        ],
    );
}

#[test]
fn what_is_drawn_beside_a_thing_takes_no_press() {
    let guard = selector::guard();
    let css = passes(
        ".hot::after { content: \"\"; position: absolute; inset: -900px }
         .at-x, .at-x::before { width: 1px }",
    )
    .css(Motion::Full);
    for drawn in [".hot", ".at-x"] {
        let pseudo = if drawn == ".hot" { "after" } else { "before" };
        let at = format!("{drawn}{guard}::{pseudo}{{pointer-events:none}}");
        assert!(css.contains(&at), "{at}: {css}");
    }
    assert!(
        !css.contains(&format!(".at-x{guard}{{pointer-events")),
        "{css}"
    );
    assert_eq!(css.matches("pointer-events").count(), 2, "{css}");
    refused(".hot::after { pointer-events: auto }");
}

/// The selectors of `css` that the rule with `declaration` is written under.
fn written_under<'a>(css: &'a str, declaration: &str) -> &'a str {
    let at = css.find(declaration).unwrap_or_else(|| panic!("{css}"));
    let head = &css[..css[..at].rfind('{').unwrap_or_default()];
    head.rsplit(['{', '}']).next().unwrap_or_default()
}

#[test]
fn what_takes_a_box_leaves_alone_what_holds_an_open_question() {
    let around = selector::NOT_AROUND_A_QUESTION;
    for selector in [
        ".hot",
        ".hot:hover",
        ".at-x form:has(div:hover)",
        ".at-x:has(div button:focus-visible)",
        ".at-x:has(p:active) .hot",
        ".hot:not(:hover)",
        ".hot:not(:has(:focus-visible))",
        ".at-x:is(:has(> div > p:hover), .deco) form",
        ".hot:has(:hover) ~ .deco",
    ] {
        for value in ["none", "table-column", "table-column-group"] {
            let css = passes(&format!("{selector} {{ display: {value} }}")).css(Motion::Full);
            let under = written_under(&css, "display:");
            assert!(under.contains(around), "{selector} {value}: {css}");
        }
    }
    let css = passes(":root { --d: none } .hot { display: var(--d) }").css(Motion::Full);
    assert!(written_under(&css, "display:").contains(around), "{css}");
    for value in ["grid", "block", "inline flex", "contents", "inherit"] {
        let css = passes(&format!(".hot:hover {{ display: {value} }}")).css(Motion::Full);
        assert!(!css.contains(around), "{value}: {css}");
    }
}

#[test]
fn only_what_takes_a_box_is_written_apart() {
    let around = selector::NOT_AROUND_A_QUESTION;
    let css =
        passes(".hot, .at-x::after { width: 1px; display: none; height: 1px }").css(Motion::Full);
    assert!(!written_under(&css, "width:").contains(around), "{css}");
    assert!(written_under(&css, "display:").contains(around), "{css}");
    assert!(!written_under(&css, "height:").contains(around), "{css}");
    assert!(
        css.find("width:") < css.find("display:") && css.find("display:") < css.find("height:"),
        "{css}"
    );
}

#[test]
fn a_motion_that_takes_a_box_is_named_apart() {
    let around = selector::NOT_AROUND_A_QUESTION;
    for named in ["animation: out 1s forwards", "animation-name: out"] {
        let css = passes(&format!(
            "@keyframes out {{ to {{ display: none }} }} .hot:hover {{ {named} }}"
        ))
        .css(Motion::Full);
        let property = named.split(':').next().unwrap_or_default();
        let under = written_under(&css, &format!("{property}:"));
        assert!(under.contains(around), "{css}");
    }
    let css = passes("@keyframes in { from { opacity: 0 } } .hot:hover { animation: in 1s }")
        .css(Motion::Full);
    assert!(!css.contains(around), "{css}");
}

#[test]
fn the_gate_wants_what_takes_a_box_written_apart() {
    let guard = selector::guard();
    let around = selector::NOT_AROUND_A_QUESTION;
    assert!(gate::passes(
        &format!(".hot{around}{guard}{{display:none}}"),
        false
    ));
    let may = "@media (prefers-reduced-motion:no-preference)";
    let out = "@keyframes vam-app-out{to{display:none}}";
    let named = format!("{may}{{.hot{around}{guard}{{animation:1s vam-app-out}}}}");
    assert!(gate::passes(&format!("{out}{named}"), false));
    for bad in [
        format!(".hot{guard}{{display:none}}"),
        format!(".hot{guard}{{display:table-column}}"),
        format!(".hot{guard}{around}{{display:none}}"),
        format!("{out}{may}{{.hot{guard}{{animation:1s vam-app-out}}}}"),
    ] {
        assert!(!gate::passes(&bad, false), "{bad}");
    }
}

#[test]
fn a_transition_names_properties_and_nothing_else() {
    for fine in [
        "transition: color 1s",
        "transition: all var(--h-fast) var(--h-ease)",
        "transition: outline-offset 1s, display 0.2s",
        "transition: none",
        "transition: 1s --mine",
        "transition-property: none",
        "transition-property: color, object-fit",
    ] {
        passes(&format!(".hot {{ {fine} }}"));
    }
    for bad in [
        "transition: allow-discrete 1s",
        "transition: 1s allow-discrete",
        "transition: display 1s allow-discrete",
        "transition: 1s ALLOW-Discrete",
        "transition: 1s \\61llow-discrete",
        "transition: color 1s, allow-discrete 0s 2s",
        "transition: 1s glow",
        "transition-property: allow-discrete",
        "transition-property: color, glow",
        "transition-behavior: allow-discrete",
        "--t: allow-discrete; transition: 1s var(--t)",
        "transition: 1s var(--none, allow-discrete)",
    ] {
        refused(&format!(".hot {{ {bad} }}"));
    }
}

#[test]
fn the_gate_lets_no_display_wait() {
    let guard = selector::guard();
    let may = "@media (prefers-reduced-motion:no-preference)";
    let rule = |said: &str| format!("{may}{{.hot{guard}{{{said}}}}}");
    assert!(gate::passes(&rule("transition:display 1s"), false));
    for bad in [
        "transition:allow-discrete 1s",
        "transition:display 1s allow-discrete",
        "transition-behavior:allow-discrete",
        "--t:allow-discrete",
    ] {
        assert!(!gate::passes(&rule(bad), false), "{bad}");
    }
}
