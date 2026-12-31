//! The house names, the colours in parts and the ready effects (full-apps FA-R337 to FA-R341).

use std::collections::{BTreeMap, BTreeSet};

use crate::app_files::read;
use serde_json::json;
use vam_page::{HOUSE_COLOURS, HOUSE_SIZES, READABLE_PAIRS};

use super::super::style::{flat, HOUSE_CSS};
use super::super::{check, render_with_print, CheckOptions, Kind, Theme, HOST_CSS};
use super::render::Files;

/// The CSS of the page of an app with these `app.blocks` and more files.
fn css_of(source: &str, more: &[(&str, &str)]) -> (String, String) {
    let mut files = vec![
        ("app.blocks", source),
        ("tables.sql", "create table t (title text);"),
        ("queries.sql", "-- name: items :many\nselect title from t;"),
        (
            "actions.sql",
            "-- name: add (title: text) :free\ninsert into t values (:title);",
        ),
    ];
    files.extend_from_slice(more);
    let files = files.iter().map(|(n, t)| (n.to_string(), t.to_string()));
    let app = read(&files.collect()).unwrap();
    let manifest = json!({"format": "blocks/1", "schema": {"type": "object"},
        "handler": {"command": [crate::small_app::COMMAND]}});
    let data = json!({});
    let opts = CheckOptions {
        kind: Kind::App,
        files: None,
        app: Some(&app),
        stored: false,
    };
    let checked = check(source, Some(&manifest), Some(&data), &opts).unwrap();
    let files = Files::default();
    let page = render_with_print(&checked, &data, &Theme::default(), &files, None).unwrap();
    (page.css, page.body)
}

const PLAIN: &str = "root = Page(\"T\", [Text(\"a\")])";

#[test]
fn an_app_with_one_effect_and_no_design() {
    let (plain, _) = css_of(PLAIN, &[]);
    assert!(!plain.contains("--h-") && !plain.contains("fx-"), "{plain}");

    let (css, body) = css_of("root = Page(\"T\", [Text(\"a\", class: \"fx-rise\")])", &[]);
    assert!(body.contains("fx-rise"), "{body}");
    assert!(
        css.contains("fx-rise") && css.contains("@keyframes vam-b-rise"),
        "{css}"
    );
    assert!(
        css.contains("--b-motion") && css.contains("--b-ease"),
        "{css}"
    );
    assert!(
        !css.contains("fx-draw") && !css.contains("fx-lift"),
        "{css}"
    );
    assert!(!css.contains("--h-"), "{css}");
}

#[test]
fn a_part_that_reads_a_house_name_gets_them() {
    let part = "<!-- Mark() -->\n<p style=\"width: var(--h-t1)\">a</p><svg viewBox=\"0 0 2 2\">\
                <rect width=\"2\" height=\"2\" fill=\"var(--h-main)\"></rect></svg>";
    let source = "root = Page(\"T\", [Mark()])";
    let (css, _) = css_of(source, &[("parts/mark.html", part)]);
    for name in HOUSE_COLOURS.iter().chain(&HOUSE_SIZES) {
        assert!(css.contains(&format!("--h-{name}:")), "{name}: {css}");
    }
}

#[test]
fn a_design_that_reads_a_house_name_gets_them() {
    let design = [("design/app.css", ".Text { color: var(--h-ink) }")];
    let (css, _) = css_of(PLAIN, &design);
    assert!(
        css.contains("--h-ink:") && css.contains("--b-ink:"),
        "{css}"
    );
}

#[test]
fn house_css_gives_the_house_names_under_the_looks_selectors() {
    let all: BTreeSet<String> = HOUSE_COLOURS
        .iter()
        .chain(&HOUSE_SIZES)
        .map(|n| format!("--h-{n}"))
        .collect();
    let rules = flat(HOUSE_CSS);
    let given: BTreeSet<String> = rules
        .iter()
        .flat_map(|r| r.body.iter().map(|(n, _)| n.clone()))
        .filter(|n| n.starts_with("--"))
        .collect();
    assert_eq!(given, all);
    // The colours stand where the look sets `--b-*`: the first rule of blocks.css.
    let look = flat(HOST_CSS);
    let first: Vec<&str> = look
        .iter()
        .take_while(|r| r.body == look[0].body)
        .map(|r| r.selector.as_str())
        .collect();
    let ours: Vec<&str> = rules
        .iter()
        .filter(|r| r.body == rules[0].body)
        .map(|r| r.selector.as_str())
        .collect();
    assert_eq!(ours, first);
}

/// What `:root` sets in VAM's own look.
fn own_look() -> BTreeMap<String, String> {
    let mut set = BTreeMap::new();
    for css in [HOST_CSS, HOUSE_CSS] {
        for rule in flat(css) {
            if rule.head.is_empty() && rule.selector == ":root" {
                set.extend(rule.body);
            }
        }
    }
    set
}

/// The arguments of a function, split at the commas outside brackets.
fn arguments(text: &str) -> Vec<&str> {
    let (mut depth, mut from, mut out) = (0, 0, Vec::new());
    for (at, c) in text.char_indices() {
        match c {
            '(' => depth += 1,
            ')' => depth -= 1,
            ',' if depth == 0 => {
                out.push(text[from..at].trim());
                from = at + 1;
            }
            _ => {}
        }
    }
    out.push(text[from..].trim());
    out
}

/// The sRGB colour of a value, with no theme from a host.
fn colour(value: &str, set: &BTreeMap<String, String>) -> [f64; 3] {
    let value = value.trim();
    let inside = |start: &str| value.strip_prefix(start)?.strip_suffix(')');
    if let Some(args) = inside("var(") {
        let args = arguments(args);
        let held = set.get(args[0]).map(String::as_str);
        return colour(held.unwrap_or_else(|| args[1]), set);
    }
    if let Some(args) = inside("color-mix(") {
        let args = arguments(args);
        let (first, share) = args[1].rsplit_once(' ').unwrap();
        let share: f64 = share.trim_end_matches('%').parse::<f64>().unwrap() / 100.0;
        let (a, b) = (colour(first, set), colour(args[2], set));
        return std::array::from_fn(|i| a[i] * share + b[i] * (1.0 - share));
    }
    let hex = value.strip_prefix('#').unwrap();
    let hex: String = match hex.len() {
        3 => hex.chars().flat_map(|c| [c, c]).collect(),
        _ => hex.to_string(),
    };
    std::array::from_fn(|i| u8::from_str_radix(&hex[2 * i..2 * i + 2], 16).unwrap() as f64)
}

fn contrast(a: [f64; 3], b: [f64; 3]) -> f64 {
    let light = |c: [f64; 3]| {
        let [r, g, b] = c.map(|v| {
            let v = v / 255.0;
            if v <= 0.04045 {
                v / 12.92
            } else {
                ((v + 0.055) / 1.055).powf(2.4)
            }
        });
        0.2126 * r + 0.7152 * g + 0.0722 * b
    };
    let (x, y) = (light(a), light(b));
    (x.max(y) + 0.05) / (x.min(y) + 0.05)
}

#[test]
fn every_good_pair_can_be_read_in_vams_own_look() {
    let set = own_look();
    let of = |name: &str| colour(&set[&format!("--h-{name}")], &set);
    for (letters, ground) in READABLE_PAIRS {
        let found = contrast(of(letters), of(ground));
        assert!(found >= 4.5, "{letters} on {ground}: {found:.2}");
    }
}
