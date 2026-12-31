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

/// Where the colours are worked out again: on the light panel of an agent's HTML in a dark page (AL-R621), in a
/// menu of the company colour, and in what opens from its title part (AL-R713, R714).
const TOPS: &[&str] = &[
    ":root",
    ":root[data-vam-mode=dark] .vam-b-html",
    ":root[data-vam-menu] .vam-b-nav",
    ":root[data-vam-menu] .vam-b-shell > .vam-b-head",
    ":root[data-vam-menu] .vam-b-shell > .vam-b-head dialog",
    ":root[data-vam-menu] .vam-b-shell > .vam-b-head [popover]",
];

fn is_top(rule: &FlatRule) -> bool {
    TOPS.contains(&rule.selector.as_str()) && rule.head.is_empty()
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

/// AL-R201: colours, corners, shadows, tints and times stand in the first two rules and nowhere else.
#[test]
fn the_helpers_are_set_in_one_place() {
    let rules = flat(HOST_CSS);
    let top: Vec<&FlatRule> = rules
        .iter()
        .filter(|r| r.selector == ":root" && r.head.is_empty())
        .collect();
    assert_eq!(top.len(), 2, "the colours, and the rest");
    let all: Vec<&str> = top
        .iter()
        .flat_map(|r| r.body.iter().map(|(n, _)| n.as_str()))
        .collect();
    let set: HashSet<&str> = all.iter().copied().collect();
    assert_eq!(set.len(), all.len(), "a helper is set twice");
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
            // Every other helper is one of the first rule; the tone, the series and the sizes of a
            // chart follow a piece.
            for used in value.split("var(").skip(1) {
                let used = used.split([',', ')']).next().unwrap().trim();
                assert!(
                    set.contains(used) || ["--b-tone", "--b-s", "--b-w", "--b-k"].contains(&used),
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
        ("--vam-link", "var(--vam-brand, #1f6feb)"),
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

/// AL-R621: the panel works out every colour again, and nothing else: a size set by a box around it, by a widget
/// or by the small look stays.
#[test]
fn the_light_panel_works_out_the_colours_again() {
    let rules = flat(HOST_CSS);
    let panel = rules
        .iter()
        .find(|r| r.selector == ":root[data-vam-mode=dark] .vam-b-html")
        .unwrap();
    let again: HashSet<&str> = panel.body.iter().map(|(n, _)| n.as_str()).collect();
    for rule in rules.iter().filter(|r| r.selector == ":root") {
        for (name, value) in &rule.body {
            let colour = [
                "ink", "soft", "brand", "paper", "raised", "alt", "warn", "info", "danger",
            ]
            .iter()
            .any(|c| value.contains(&format!("var(--b-{c})")))
                || value.contains("(--vam-") && value.contains(", #");
            // The canvas is behind the whole page, never in the panel.
            if name != "--b-canvas" {
                assert_eq!(again.contains(name.as_str()), colour, "{name}: {value}");
            }
        }
    }
    // It comes with an `Html` block alone.
    assert!(
        css_of("root = Page(\"T\", [Html(\"<p>x</p>\")])", Kind::App).contains("data-vam-mode")
    );
    assert!(!css_of("root = Page(\"T\", [Text(\"x\")])", Kind::App).contains("data-vam-mode"));
}

/// The lengths of a value in px, with the spaces of a theme, for what the style writes: `var(...)`,
/// `calc(a * n)` and plain lengths.
fn px(value: &str, helpers: &[(String, String)], spaces: [f64; 3]) -> Vec<f64> {
    fn one(v: &str, helpers: &[(String, String)], spaces: [f64; 3]) -> f64 {
        let v = v.trim();
        if let Some(inner) = v.strip_prefix("calc(").and_then(|s| s.strip_suffix(')')) {
            let (a, n) = inner.rsplit_once(" * ").expect("a * n");
            return one(a, helpers, spaces) * n.parse::<f64>().unwrap();
        }
        if let Some(name) = v.strip_prefix("var(").and_then(|s| s.strip_suffix(')')) {
            let name = name.split(',').next().unwrap();
            if let Some(at) = ["--vam-space-s", "--vam-space-m", "--vam-space-l"]
                .iter()
                .position(|n| *n == name)
            {
                return spaces[at];
            }
            let (_, value) = helpers.iter().find(|(n, _)| n == name).expect(name);
            return one(value, helpers, spaces);
        }
        let number = v.strip_suffix("px").unwrap_or(v);
        number.parse().unwrap_or_else(|_| panic!("{v}"))
    }
    let mut parts = vec![String::new()];
    let mut depth = 0;
    for c in value.chars() {
        depth += i32::from(c == '(') - i32::from(c == ')');
        if c == ' ' && depth == 0 {
            parts.push(String::new());
        } else if let Some(last) = parts.last_mut() {
            last.push(c);
        }
    }
    parts.iter().map(|p| one(p, helpers, spaces)).collect()
}

/// AL-R632: the margin of a page, the space inside boxes, cells and items, and the gaps of pages, screens, cards
/// and forms come from the theme. With VAM's own spaces they are what AL2 had, to the pixel.
#[test]
fn the_space_follows_the_theme() {
    let rules = flat(HOST_CSS);
    let helpers: Vec<(String, String)> = rules
        .iter()
        .filter(|r| r.selector == ":root" && r.head.is_empty())
        .flat_map(|r| r.body.clone())
        .collect();
    let wide = "@container vam-app (min-width: 0px)";
    let icons = "@container vam-app (max-width: 759.98px)";
    for (head, selector, name, was) in [
        ("@media screen", "body", "padding", &[24.0][..]),
        ("", ".vam-b-section", "padding", &[16.0]),
        ("", ".vam-b-stat", "padding", &[16.0]),
        ("", ".vam-b-form", "padding", &[16.0]),
        ("", ".vam-b-banner", "padding", &[12.0, 16.0]),
        ("", ".vam-b-scroll td", "padding", &[10.0, 16.0]),
        ("", ".vam-b-item", "padding", &[10.0, 0.0]),
        ("", ".vam-b-page", "gap", &[20.0]),
        ("", ".vam-b-screen", "gap", &[20.0]),
        ("", ".vam-b-card", "gap", &[12.0]),
        ("", ".vam-b-card-body", "gap", &[12.0]),
        ("", ".vam-b-form", "gap", &[12.0]),
        ("", ".vam-b-section-body", "gap", &[16.0]),
        ("", ".vam-b-gap-large", "gap", &[32.0]),
        ("", ".vam-b-shell > .vam-b-head", "margin-bottom", &[20.0]),
        (wide, ".vam-b-screens", "padding", &[20.0, 24.0, 28.0]),
        (icons, ".vam-b-screens", "padding", &[16.0]),
    ] {
        let value = rules
            .iter()
            .filter(|r| r.head == head && r.selector == selector)
            .flat_map(|r| &r.body)
            .find(|(n, _)| n == name)
            .map(|(_, v)| v)
            .unwrap_or_else(|| panic!("{head} {selector} {name}"));
        assert_eq!(
            px(value, &helpers, [8.0, 16.0, 32.0]),
            was,
            "{selector} {name}"
        );
        let compact: Vec<f64> = was.iter().map(|v| v * 5.0 / 8.0).collect();
        assert_eq!(
            px(value, &helpers, [5.0, 10.0, 20.0]),
            compact,
            "{selector} {name}"
        );
    }
}

/// AL-R203: nothing newer than `popover` (Safari 17). A new feature is looked up and added here.
#[test]
fn the_style_uses_only_known_features() {
    const AT_RULES: &[&str] = &["media", "container", "keyframes", "supports"];
    const FUNCTIONS: &[&str] = &[
        "var",
        "calc",
        "min",
        "color-mix",
        "repeat",
        "minmax",
        "cubic-bezier",
        "scale",
        "scaleY",
        "translateY",
        "inset",
        "translateX",
    ];
    const PSEUDO: &[&str] = &[
        ":root",
        ":not",
        // Safari 15.4 and Chrome 105.
        ":has",
        // Safari 14 and Chrome 88.
        ":where",
        ":first-child",
        ":last-child",
        ":nth-child",
        ":nth-of-type",
        ":checked",
        ":hover",
        ":active",
        ":focus-visible",
        ":focus",
        // Safari 15.6.
        ":modal",
        "::after",
        ":popover-open",
        "::backdrop",
        "::placeholder",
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
    // A newer one only where the page works without it (AL-R312).
    let newer: HashSet<String> = flat(HOST_CSS)
        .iter()
        .filter(|r| r.head.starts_with("@supports"))
        .flat_map(|r| r.body.iter().map(|(n, _)| n.clone()))
        .filter(|n| n.starts_with("position-"))
        .collect();
    assert_eq!(newer.len(), 2, "{newer:?}");
    for rule in flat(HOST_CSS) {
        let safe = rule.head.starts_with("@supports");
        let known = |(n, v): &(String, String)| {
            !newer.contains(n) && !v.contains("anchor") && !n.contains("anchor")
        };
        assert!(safe || rule.body.iter().all(known), "{rule:?}");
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
    for other in ["vam-b-pop", "vam-b-draw", "vam-b-grow", "vam-b-slide"] {
        assert!(!text.contains(other), "{other}");
    }
    assert!(css("Button(\"Go\", \"go\")").contains("@keyframes vam-b-pop"));
    assert!(css("Dialog(\"D\", [Text(\"a\")])").contains("@keyframes vam-b-pop"));
    let panel = "List(data.rows, Text(item.note), detail: Detail(item.note, [Text(\"a\")]))";
    assert!(css(panel).contains("@keyframes vam-b-slide"));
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
            // A value card's size in a small box, which stands still.
            let sized = rule.selector.ends_with(".vam-b-tip > *");
            if moves && !sized {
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
