//! Value cards, months and days, and what they cost (FA-R300 to R303, R305, R306).

use super::render::{go_with, theme, Files, NOW};
use super::*;
use crate::blocks::style::flat;
use crate::blocks::Theme;
use vam_page::CleanPage;

fn drawn_in(lang: &str, src: &str, data: &Value) -> CleanPage {
    let th = if lang == "en" {
        theme()
    } else {
        Theme::new(lang, "EUR", NOW)
    };
    go_with(src, data, &th, &Files::default(), Kind::Card, None)
        .unwrap_or_else(|i| panic!("{src}: {i:?}"))
}

fn page(chart: &str, data: &Value) -> CleanPage {
    drawn_in("en", &format!("root = Page(\"T\", [{chart}])\n"), data)
}

fn count(s: &str, part: &str) -> usize {
    s.matches(part).count()
}

/// `n` categories with the six series `a` to `f`.
fn six(n: usize, name: impl Fn(usize) -> String) -> Value {
    let rows: Vec<Value> = (0..n)
        .map(|i| json!({"m": name(i), "a": 1234567, "b": 2, "c": 3, "d": 4, "e": 5, "f": 6}))
        .collect();
    json!({ "rows": rows })
}

const SIX: &str = r#"["a", "b", "c", "d", "e", "f"]"#;

fn attr(s: &str, name: &str) -> f64 {
    let after = s.split_once(&format!("{name}=\"")).unwrap().1;
    after.split_once('"').unwrap().0.parse().unwrap()
}

/// Every value card is whole inside its drawing, also at its largest.
fn assert_cards_fit(body: &str) {
    let view = body.split_once("viewBox=\"0 0 ").unwrap().1;
    let view = view.split_once('"').unwrap().0;
    let (w, h) = view.split_once(' ').unwrap();
    let (w, h): (f64, f64) = (w.parse().unwrap(), h.parse().unwrap());
    // How much the style makes a card larger in a small box; a pie's is written larger here.
    let g = if body.contains("class=\"vam-b-pie\"") {
        h * 0.046 / 11.0
    } else {
        w * 0.041 / 11.0
    };
    let cards: Vec<&str> = body.split("class=\"vam-b-tip\" ").skip(1).collect();
    assert!(!cards.is_empty(), "{body}");
    for card in cards {
        let at = card.split_once("translate(").unwrap().1;
        let (x, y) = at.split_once(')').unwrap().0.split_once(' ').unwrap();
        let (x, y): (f64, f64) = (x.parse().unwrap(), y.parse().unwrap());
        let (cw, ch) = (attr(card, "width"), attr(card, "height"));
        let left = x + attr(card, " x") * g;
        assert!(left >= -0.2 && y >= 0.0, "{left} {y}");
        assert!(
            left + cw * g <= w + 0.2 && y + ch * g <= h + 0.2,
            "{left}+{cw} {y}+{ch}"
        );
    }
}

/// FA-R301: long names and six series on the smallest chart.
#[test]
fn a_value_card_stays_inside_the_smallest_chart() {
    let long = |i: usize| format!("{i} {}", "Wide Western Warehouse ".repeat(3));
    let data = six(3, long);
    let names = r#"["A series with a very long name", "b", "c", "d", "e", "f"]"#;
    for chart in [
        format!("BarChart(data.rows, \"m\", {SIX}, names: {names}, height: \"small\")"),
        format!("BarChart(data.rows, \"m\", {SIX}, horizontal: true, height: \"small\")"),
        format!("LineChart(data.rows, \"m\", {SIX}, names: {names}, height: \"small\")"),
        "PieChart(data.rows, \"m\", \"a\", height: \"small\")".to_string(),
        "PieChart(data.rows, \"m\", \"a\", donut: true, height: \"small\")".to_string(),
    ] {
        assert_cards_fit(&page(&chart, &data).body);
    }
    let bar = page(
        &format!("BarChart(data.rows, \"m\", {SIX}, names: {names})"),
        &data,
    )
    .body;
    assert!(
        bar.contains(">0 Wide Western Warehouse Wi\u{2026}</text>"),
        "{bar}"
    );
    assert!(
        bar.contains(">A series with a ver\u{2026} 1,234,567</text>"),
        "{bar}"
    );
}

/// FA-R300: a long name is cut, never the value beside it.
#[test]
fn a_long_name_leaves_the_value_whole() {
    let data = six(2, |i| format!("c{i}"));
    let name = "\u{6771}".repeat(20);
    let chart =
        format!("Grid([BarChart(data.rows, \"m\", [\"a\"], names: [\"{name}\"])], cols: 4)");
    let body = page(&chart, &data).body;
    assert!(body.contains("\u{2026} 1,234,567</text>"), "{body}");
}

/// FA-R300: the n-th legend entry lights the n-th slice alone, and fades nothing without cards.
#[test]
fn the_legend_of_a_pie_lights_one_slice() {
    let css = page("PieChart(data.rows, \"m\", \"a\")", &dated(&["a", "b"])).css;
    // A card holds a `g` of its own, which a descendant selector would match too.
    // The minifier writes the first one as `first-of-type`.
    assert_eq!(count(&css, ".vam-b-pie>g:nth-of-type("), 11, "{css}");
    assert!(css.contains(".vam-b-pie>g:first-of-type *"), "{css}");
    assert!(!css.contains(".vam-b-pie g"), "{css}");
    assert!(css.contains(":hover) .vam-b-slice:has(~g)"), "{css}");
}

/// FA-R302
#[test]
fn a_chart_over_40_categories_keeps_titles_and_has_no_cards() {
    let data = |n: usize| six(n, |i| format!("c{i}"));
    for chart in [
        "BarChart(data.rows, \"m\", \"a\")",
        "LineChart(data.rows, \"m\", \"a\")",
        "PieChart(data.rows, \"m\", \"a\")",
    ] {
        let few = page(chart, &data(40)).body;
        assert_eq!(count(&few, "class=\"vam-b-at\""), 40, "{chart}");
        assert_eq!(count(&few, "<title>c"), 0, "{chart}");
        let many = page(chart, &data(41)).body;
        assert_eq!(count(&many, "class=\"vam-b-at\""), 0, "{chart}");
        // Today a line over 40 categories draws no dots, so it has no titles to keep.
        assert_eq!(
            many.contains("<title>c0: 1,234,567"),
            !chart.starts_with("Line"),
            "{chart}"
        );
    }
}

fn dated(cats: &[&str]) -> Value {
    let rows: Vec<Value> = cats.iter().map(|m| json!({"m": m, "a": 1})).collect();
    json!({ "rows": rows })
}

/// The labels under the axis and the first row of each card.
fn said(lang: &str, chart: &str, cats: &[&str]) -> (Vec<String>, Vec<String>) {
    let src = format!("root = Page(\"T\", [{chart}])\n");
    let body = drawn_in(lang, &src, &dated(cats)).body;
    let texts = |from: &str| {
        body.split(from)
            .skip(1)
            .map(|s| {
                let s = s.split_once('>').unwrap().1;
                s.split_once('<').unwrap().0.to_string()
            })
            .collect()
    };
    (texts("text-anchor=\"middle\""), texts(" y=\"17\""))
}

const LINE: &str = "LineChart(data.rows, \"m\", \"a\")";

/// FA-R303
#[test]
fn months_and_days_are_written_in_the_pages_language() {
    let (axis, cards) = said("en", LINE, &["2026-11", "2026-12", "2027-01", "2027-02"]);
    assert_eq!(axis, ["Nov 2026", "Dec", "Jan 2027", "Feb"]);
    assert_eq!(cards[2], "January 2027");

    let (axis, cards) = said("en", LINE, &["2026-07-12", "2026-07-13"]);
    assert_eq!(axis, ["12 Jul 2026", "13 Jul"]);
    assert_eq!(cards[0], "12 July 2026");

    let (axis, cards) = said("en", LINE, &["2026-07-12T14:00:00Z", "2026-07-12 15:30"]);
    assert_eq!(axis, ["14:00", "15:30"]);
    assert_eq!(cards[0], "12 July 2026, 14:00");

    let (axis, _) = said("en", LINE, &["2026-12-31T23:00", "2027-01-01T00:00"]);
    assert_eq!(axis, ["31 Dec 2026 23:00", "1 Jan 2027 00:00"]);

    let (axis, cards) = said("de", LINE, &["2026-03-05", "2026-03-06"]);
    assert_eq!(axis, ["5. M\u{e4}rz 2026", "6. M\u{e4}rz"]);
    assert_eq!(cards[0], "5. M\u{e4}rz 2026");

    for other in [
        ["2026-07", "2026-13"],
        ["2026-07", ""],
        ["2026-07", "2026-07-01"],
        ["2026-07", "Total"],
    ] {
        let (axis, _) = said("en", LINE, &other);
        assert_eq!(axis[0], "2026-07", "{other:?}");
    }

    // The order stays that of the rows, and bars and pies say them too.
    let (axis, _) = said(
        "en",
        "BarChart(data.rows, \"m\", \"a\")",
        &["2026-08", "2026-07"],
    );
    assert_eq!(axis, ["Aug 2026", "Jul"]);
    let pie = page("PieChart(data.rows, \"m\", \"a\")", &dated(&["2026-07"])).body;
    assert!(pie.contains("</span>July 2026: 1</li>"), "{pie}");
    // A screen reader hears what it heard before.
    assert!(pie.contains("aria-label=\"2026-07\""), "{pie}");
}

/// Bytes of the rules that only the value cards bring.
fn card_style(css: &str) -> usize {
    let mut said = std::collections::HashSet::new();
    flat(css)
        .iter()
        .filter(|r| {
            r.selector.starts_with(".vam-b-chart:has")
                || r.body.iter().any(|(n, _)| n == "--b-k")
                || r.classes.iter().any(|c| {
                    [
                        "at", "tip", "hit", "guide", "wedge", "w320", "w720", "x", "y", "odd",
                    ]
                    .contains(&c.as_str())
                })
        })
        .map(|r| {
            let body: usize = r.body.iter().map(|(n, v)| n.len() + v.len() + 2).sum();
            // A rule with several selectors is sent with its body once.
            let once = said.insert((r.head.clone(), r.body.clone()));
            r.selector.len() + 2 + if once { body } else { 0 }
        })
        .sum()
}

/// FA-R305
#[test]
fn value_cards_and_their_style_stay_in_budget() {
    let all = page(
        "BarChart(data.rows, \"m\", \"a\"), LineChart(data.rows, \"m\", \"a\"), PieChart(data.rows, \"m\", \"a\")",
        &dated(&["a"]),
    );
    let added = card_style(&all.css);
    println!("card style: {added} bytes");
    assert!(added > 0 && added <= 2 * 1024, "{added} bytes");
    // A page with no chart has none of it, also when its own HTML borrows a look.
    for src in [
        "Stat(\"a\", 1)",
        "Html(\"\"\"<p class=\"vam-b-text\">x</p>\"\"\")",
    ] {
        assert_eq!(card_style(&page(src, &json!({})).css), 0, "{src}");
    }
    // 40 categories with six series are over 24 KB of cards: none, and the titles stay.
    let data = six(40, |i| format!("c{i}"));
    let big = page(&format!("BarChart(data.rows, \"m\", {SIX})"), &data).body;
    assert_eq!(count(&big, "class=\"vam-b-at\""), 0);
    assert!(big.contains("<title>c0 (a): 1,234,567</title>"), "{big}");
    // Just under, and the cards are there.
    let some = page(
        &format!("BarChart(data.rows, \"m\", {SIX})"),
        &six(20, |i| format!("c{i}")),
    )
    .body;
    let cards: usize = some.len() - some.find("<g class=\"vam-b-at\"").unwrap();
    assert_eq!(count(&some, "class=\"vam-b-at\""), 20);
    assert!(cards < 25 * 1024, "{cards}");
}

/// FA-R306
#[test]
fn text_of_the_data_stays_text_in_a_value_card() {
    let nasty = "<b a=\"1\">&";
    let data = json!({"rows": [{"m": nasty, "a": 1, "b": 2}]});
    for chart in [
        "BarChart(data.rows, \"m\", [\"a\", \"b\"], names: [\"<i>\", \"x\\\"y\"])",
        "LineChart(data.rows, \"m\", [\"a\", \"b\"], names: [\"<i>\", \"x\\\"y\"])",
        "PieChart(data.rows, \"m\", \"a\")",
    ] {
        let body = page(chart, &data).body;
        assert!(body.contains("class=\"vam-b-at\""), "{chart}");
        assert!(!body.contains("<b ") && !body.contains("<i>"), "{body}");
        assert!(body.contains("&lt;b a="), "{body}");
    }
}

/// FA-R304: the drawing is as wide as the box's share of the columns, and the labels that a
/// small box has no room for are marked.
#[test]
fn a_chart_is_drawn_for_the_share_of_the_columns_its_box_has() {
    let data = dated(&["a", "b"]);
    let line = "LineChart(data.rows, \"m\", \"a\")";
    for (src, width) in [
        (line.to_string(), 720),
        (format!("Grid([{line}], cols: 1)"), 720),
        (format!("Grid([{line}])"), 480),
        (format!("Grid([{line}], cols: 3)"), 320),
        (format!("Grid([{line}], cols: 4)"), 320),
        (format!("Grid([{line}], cols: 3), {line}"), 320),
        (format!("Grid([Column([{line}], span: 2)], cols: 3)"), 480),
        (format!("Row([{line}, {line}])"), 480),
        (format!("Row([{line}, Badge(\"b\")])"), 720),
    ] {
        let body = page(&src, &data).body;
        let view = format!("viewBox=\"0 0 {width} ");
        assert!(body.contains(&view), "{src}: {body}");
    }
    // A chart after a grid has the whole width again.
    let body = page(&format!("Grid([{line}], cols: 3), {line}"), &data).body;
    assert!(body.contains("viewBox=\"0 0 720 "), "{body}");

    let many = six(12, |i| format!("Warehouse {i}"));
    let bars = page("BarChart(data.rows, \"m\", \"a\")", &many).body;
    assert!(count(&bars, "vam-b-x vam-b-odd") > 0, "{bars}");
    assert!(count(&bars, "class=\"vam-b-axis vam-b-x\"") > 0, "{bars}");
    let few = page(
        "BarChart(data.rows, \"m\", \"a\")",
        &six(3, |i| format!("c{i}")),
    )
    .body;
    assert_eq!(count(&few, "vam-b-x vam-b-odd"), 0, "{few}");
    // The style steps at the sizes the layout counts with.
    let css = page(line, &data).css;
    for k in [crate::blocks::svg::NARROW, crate::blocks::svg::WIDE] {
        let k = format!("--b-k:{}", k.to_string().trim_start_matches('0'));
        assert!(css.contains(&k), "{k}: {css}");
    }
}

/// A field whose type is not known, such as `sum(value)` over no rows, is no wrong type.
#[test]
fn a_chart_takes_a_number_field_whose_type_is_not_known() {
    let data = json!({"rows": [{"m": "2026-11", "total": null}]});
    for chart in ["BarChart", "LineChart", "PieChart"] {
        page(&format!("{chart}(data.rows, \"m\", \"total\")"), &data);
    }
}
