//! The look of AL2: one set of helpers, a tight style and movement only for screens (AL-R201 to
//! R204, R251, R252).

use super::render::{go_with, theme, Files};
use super::*;
use crate::blocks::style::{flat, FlatRule};
use crate::blocks::HOST_CSS;
use std::collections::HashSet;

/// The style file without its comments.
fn sheet() -> String {
    let mut out = String::new();
    let mut rest = HOST_CSS;
    while let Some((before, after)) = rest.split_once("/*") {
        out.push_str(before);
        rest = after.split_once("*/").unwrap().1;
    }
    out + rest
}

/// `value` without what stands inside its `var(...)`: names, and fallbacks.
fn outside_var(value: &str) -> String {
    let mut out = String::new();
    let mut rest = value;
    while let Some(at) = rest.find("var(") {
        out.push_str(&rest[..at]);
        let mut depth = 0;
        let end = rest[at..].find(|c| {
            depth += i32::from(c == '(') - i32::from(c == ')');
            c == ')' && depth == 0
        });
        rest = &rest[at + end.expect("closed") + 1..];
    }
    out + rest
}

fn is_top(rule: &FlatRule) -> bool {
    rule.selector == ":root" && rule.head.is_empty()
}

pub(super) fn css_of(src: &str, kind: Kind) -> String {
    let data = json!({"rows": [{"note": "a", "amount": 1}, {"note": "b", "amount": 2}]});
    let manifest =
        json!({"format": "blocks/1", "schema": schema(), "actions": {"go": {"input": {}}}});
    go_with(
        src,
        &data,
        &theme(),
        &Files::default(),
        kind,
        Some(&manifest),
    )
    .unwrap()
    .css
}

/// Every piece of today, through an `Html` block that may use any look.
fn whole(kind: Kind) -> String {
    css_of(
        "root = Page(\"T\", [Html(\"\"\"<p class=\"vam-b-text\">x</p>\"\"\")])",
        kind,
    )
}

/// AL-R201: colours, corners, shadows, tints and times stand in the first rule and nowhere else.
#[test]
fn the_helpers_are_set_in_one_place() {
    let rules = flat(HOST_CSS);
    let top: Vec<&FlatRule> = rules.iter().filter(|r| is_top(r)).collect();
    assert_eq!(top.len(), 1);
    let set: HashSet<&str> = top[0].body.iter().map(|(n, _)| n.as_str()).collect();
    assert_eq!(set.len(), top[0].body.len(), "a helper is set twice");
    assert!(set.iter().all(|n| n.starts_with("--b-")), "{set:?}");
    let named = |value: &str| {
        value.contains('#')
            || ["rgb(", "rgba(", "hsl", "hwb", "lab(", "lch(", "color("]
                .iter()
                .any(|f| value.contains(f))
            || value
                .split(|c: char| !c.is_ascii_alphabetic())
                .any(|w| ["black", "white", "red", "gray", "grey"].contains(&w))
    };
    let mut weights = HashSet::new();
    for rule in &rules {
        for (name, value) in &rule.body {
            let at = format!("{} {} {{ {name}: {value} }}", rule.head, rule.selector);
            assert!(
                !named(&outside_var(value)),
                "a colour that is no fallback: {at}"
            );
            weights.extend((name == "font-weight").then(|| value.clone()));
            assert!(name != "font-style" && !value.contains("mono"), "{at}");
            if is_top(rule) {
                continue;
            }
            assert!(!value.contains("--vam-"), "read a helper instead: {at}");
            let plain = outside_var(value);
            let digit = |s: &str| s.contains(|c: char| c.is_ascii_digit());
            match name.as_str() {
                n if n.ends_with("radius") => {
                    assert!(plain.contains('/') || !digit(&plain), "{at}")
                }
                "box-shadow" | "--b-shadow" | "--b-lift" | "--b-over" => {
                    assert!(!digit(&plain), "{at}")
                }
                "transition" | "animation" | "animation-delay" => assert!(
                    !digit(
                        &plain
                            .replace("* 2", "")
                            .replace("* 3", "")
                            .replace("* 4", "")
                            .replace("* 5", "")
                    ),
                    "{at}"
                ),
                _ => {}
            }
            // Every other helper is one of the first rule; the tone and the series follow a piece.
            for used in value.split("var(").skip(1) {
                let used = used.split([',', ')']).next().unwrap().trim();
                assert!(
                    set.contains(used) || ["--b-tone", "--b-s"].contains(&used),
                    "{used} is not set: {at}"
                );
            }
        }
    }
    for w in weights {
        assert!(["400", "600", "700"].contains(&w.as_str()), "{w}");
    }
}

/// AL-R201: a theme may set these names. Until it does, each has its fallback.
#[test]
fn each_theme_name_has_a_fallback() {
    let sheet = sheet();
    for (name, fallback) in [
        ("--vam-link", "var(--b-brand)"),
        ("--vam-raised", "var(--b-paper)"),
        ("--vam-chart-1", "var(--b-brand)"),
        ("--vam-chart-2", "var(--b-warn)"),
        ("--vam-chart-3", "var(--b-info)"),
        ("--vam-chart-4", "var(--b-danger)"),
        ("--vam-chart-5", "var(--b-soft)"),
        ("--vam-chart-6", "var(--b-ink)"),
        (
            "--vam-shadow",
            "0 1px 2px #0000000d, 0 4px 16px -8px #0000001f",
        ),
        ("--vam-menu", "var(--b-raised)"),
        ("--vam-menu-text", "var(--b-ink)"),
        ("--vam-motion", "1"),
    ] {
        let want = format!("var({name}, {fallback})");
        assert!(sheet.contains(&want), "{want}");
    }
    // And no name is read without one.
    for read in sheet.split("var(--vam-").skip(1) {
        let name = read.split([',', ')']).next().unwrap();
        assert!(read[name.len()..].starts_with(", "), "--vam-{name}");
    }
}

/// AL-R203: nothing newer than `popover` (Safari 17). A new feature is looked up and added here.
#[test]
fn the_style_uses_only_known_features() {
    const AT_RULES: &[&str] = &["media", "container", "keyframes"];
    const FUNCTIONS: &[&str] = &[
        "var",
        "calc",
        "min",
        "color-mix",
        "repeat",
        "minmax",
        "cubic-bezier",
        "brightness",
        "scale",
        "scaleY",
        "translateY",
        "inset",
    ];
    const PSEUDO: &[&str] = &[
        ":root",
        ":not",
        // Safari 15.4 and Chrome 105.
        ":has",
        ":first-child",
        ":last-child",
        ":nth-child",
        ":checked",
        ":hover",
        ":active",
        ":focus-visible",
        ":popover-open",
        "::backdrop",
        "::-webkit-progress-bar",
        "::-webkit-progress-value",
        "::-moz-progress-bar",
    ];
    let word = |s: &str| -> String {
        s.chars()
            .take_while(|c| c.is_ascii_alphanumeric() || *c == '-')
            .collect()
    };
    let sheet = sheet();
    for at in sheet.split('@').skip(1) {
        assert!(AT_RULES.contains(&word(at).as_str()), "@{}", word(at));
    }
    for rule in flat(HOST_CSS) {
        let mut s = rule.selector.as_str();
        while let Some(at) = s.find(':') {
            let colons = if s[at..].starts_with("::") { "::" } else { ":" };
            s = &s[at + colons.len()..];
            let name = format!("{colons}{}", word(s));
            assert!(
                PSEUDO.contains(&name.as_str()),
                "{name} in {}",
                rule.selector
            );
        }
        for (name, value) in &rule.body {
            for (at, _) in value.match_indices('(') {
                let start = value[..at]
                    .rfind(|c: char| !(c.is_ascii_alphanumeric() || c == '-'))
                    .map_or(0, |i| i + 1);
                let f = &value[start..at];
                assert!(
                    f.is_empty() || FUNCTIONS.contains(&f),
                    "{f}() in {name}: {value}"
                );
            }
        }
    }
}

/// AL-R204: no line break, no space that means nothing, and only what a sent rule needs.
#[test]
fn the_style_is_sent_tight() {
    for css in [
        whole(Kind::App),
        css_of(r#"root = Page("T", [Stat("a", 1)])"#, Kind::Card),
    ] {
        assert!(!css.contains('\n') && !css.contains("  "), "{css}");
        for gap in [": ", "; ", " {", "{ ", "} ", " }", ";}"] {
            assert!(!css.contains(gap), "{gap:?} in {css}");
        }
        for set in css.split("--b-").skip(1).filter(|s| {
            let name = s.split([':', ',', ')']).next().unwrap();
            s[name.len()..].starts_with(':')
        }) {
            let name = set.split(':').next().unwrap();
            assert!(
                css.contains(&format!("var(--b-{name})")),
                "nothing reads --b-{name}"
            );
        }
    }
    let stat = css_of(r#"root = Page("T", [Stat("a", 1)])"#, Kind::Card);
    for unread in ["--b-link", "--b-menu", "--b-c1", "--b-open-time", "--b-dim"] {
        assert!(!stat.contains(unread), "{unread}: {stat}");
    }
}

/// AL-R204
#[test]
fn movement_comes_only_with_its_piece() {
    let css = |body: &str| css_of(&format!("root = Page(\"T\", [{body}])"), Kind::App);
    let text = css("Text(\"a\")");
    assert!(text.contains("@keyframes vam-b-rise"), "{text}");
    for other in ["vam-b-pop", "vam-b-draw", "vam-b-grow"] {
        assert!(!text.contains(other), "{other}");
    }
    assert!(css("Button(\"Go\", \"go\")").contains("@keyframes vam-b-pop"));
    assert!(css("Progress(4)").contains("@keyframes vam-b-draw"));
    assert!(css("BarChart(data.rows, \"note\", \"amount\")").contains("@keyframes vam-b-grow"));
}

/// AL-R204: a card never plays the launch, also when it may use any look.
#[test]
fn a_card_brings_no_launch_rules() {
    const LAUNCH: &[&str] = &["data-vam-launch", "vam-b-rise", "vam-b-draw", "vam-b-grow"];
    let card = whole(Kind::Card);
    let app = whole(Kind::App);
    for part in LAUNCH {
        assert!(!card.contains(part), "{part}");
        assert!(app.contains(part), "{part}");
    }
    assert!(card.contains("@keyframes vam-b-pop"));
}

/// AL-R252: whatever moves stands in a group for screens where the device asks for no less.
#[test]
fn movement_is_only_for_screens() {
    let mut n = 0;
    for rule in flat(HOST_CSS) {
        for (name, value) in &rule.body {
            let moves = [
                "transition",
                "animation",
                "transform",
                "translate",
                "scale",
                "rotate",
            ]
            .iter()
            .any(|p| name.starts_with(p));
            if moves {
                n += 1;
                assert!(
                    rule.head.starts_with("@media screen")
                        && rule
                            .head
                            .contains("(prefers-reduced-motion: no-preference)"),
                    "{} {}: {name}: {value}",
                    rule.head,
                    rule.selector
                );
            }
        }
    }
    assert!(n >= 10, "{n} rules move");
}
