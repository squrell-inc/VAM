//! Only the style a page uses (AL-R100 to R104).

use super::render::{go_with, theme, Files};
use super::*;
use crate::blocks::style::{classes, flat, option_classes, PART, SHARED};
use crate::blocks::{catalog, HOST_CSS};
use std::collections::HashSet;
use vam_page::CleanPage;

/// One small page for each piece, with every option that brings a class of its own.
const PIECES: &[(&str, &str)] = &[
    (
        "Page",
        r#"root = Page("T", [Text("a")], subtitle: "s", updated: data.due, actions: [Link("a", "https://example.com/")])"#,
    ),
    (
        "Section",
        r#"root = Page("T", [Section("A", [Text("a")], subtitle: "s", actions: [Link("a", "https://example.com/")]), Section("B", [Text("a")], collapsed: true)])"#,
    ),
    (
        "Row",
        r#"root = Page("T", [Row([Badge("a")], gap: "small", align: "between"), Row([Text("a")], gap: "large", align: "end"), Row([Text("b"), Icon("home")], align: "center")])"#,
    ),
    (
        "Column",
        r#"root = Page("T", [Column([Text("a")], gap: "small"), Column([Text("a")], gap: "large")])"#,
    ),
    (
        "Grid",
        r#"root = Page("T", [Grid([Stat("a", 1), Stat("b", 2, span: 2)], cols: 3), Grid([Text("a", span: 4), Stat("b", 2)], cols: 4, gap: "large"), Grid([Text("a")], cols: 1)])"#,
    ),
    (
        "Tabs",
        r#"root = Page("T", [Tabs([Tab("a", [Text("a")], count: 4), Tab("b", [Text("a")]), Tab("c", [Text("a")]), Tab("d", [Text("a")]), Tab("e", [Text("a")]), Tab("f", [Text("a")]), Tab("g", [Text("a")]), Tab("h", [Text("a")])])])"#,
    ),
    (
        "Heading",
        r#"root = Page("T", [Heading("a"), Heading("b", level: 3)])"#,
    ),
    (
        "Text",
        r#"root = Page("T", [Text("a", size: "small", tone: "danger"), Text("b", size: "large")])"#,
    ),
    (
        "Stat",
        r#"root = Page("T", [Stat("a", 1, delta: "+2%", hint: "h", tone: "success", trend: data.rows, trendBy: "amount")])"#,
    ),
    (
        "Badge",
        r#"root = Page("T", [Badge("a", tone: "warning")])"#,
    ),
    (
        "Progress",
        r#"root = Page("T", [Progress(40, label: "a")])"#,
    ),
    ("KeyValue", r#"root = Page("T", [KeyValue("a", "b")])"#),
    (
        "Image",
        r#"root = Page("T", [Image("a.png", "x", size: "small"), Image("a.png", "x", size: "large")])"#,
    ),
    (
        "Link",
        r#"root = Page("T", [Link("a", "https://example.com/")])"#,
    ),
    (
        "Table",
        r#"root = Page("T", [Table(data.rows, [Col("A", item.note, align: "end"), Col("B", item.note, align: "center")], limit: 1, search: true, actions: [Button("Go", "go")])])"#,
    ),
    (
        "List",
        r#"root = Page("T", [List(data.rows, Text(item.note), limit: 1), List(data.rows, Text(item.note), cols: 3)])"#,
    ),
    (
        "BarChart",
        r#"root = Page("T", [BarChart(data.rows, "note", ["amount", "id"]), BarChart(data.rows, "note", "amount", horizontal: true)])"#,
    ),
    (
        "LineChart",
        r#"root = Page("T", [LineChart(data.rows, "note", ["amount", "id"], area: true)])"#,
    ),
    (
        "PieChart",
        r#"root = Page("T", [PieChart(data.rows, "note", "amount")])"#,
    ),
    (
        "Form",
        r#"root = Page("T", [Form("go", [Input("a", "A"), Number("b", "B"), Date("c", "C"), Toggle("d", "D"), Select("e", "E", ["x", "y"])], confirm: "Sure?")])"#,
    ),
    (
        "Button",
        r#"root = Page("T", [Button("Go", "go"), Button("Drop", "go", tone: "danger", confirm: "Sure?"), Button("No", "go", quiet: true, icon: "send")])"#,
    ),
    (
        "Ask",
        r#"root = Page("T", [Ask("Start", "start 3", name: "3. Call"), Ask("Hand over", "hand over 3", tone: "neutral")])"#,
    ),
    (
        "Html",
        r#"root = Page("T", [Html("""<p class="own">x</p>""")])"#,
    ),
    (
        "Card",
        r#"root = Page("T", [Card([Card([Text("a")])], title: "a", subtitle: "b", icon: "home", actions: [Button("Go", "go")])])"#,
    ),
    (
        "Icon",
        r#"root = Page("T", [Icon("home", tone: "danger", size: "small"), Icon("home", size: "large")])"#,
    ),
    (
        "Avatar",
        r#"root = Page("T", [Avatar("Asha Rao", label: "Asha"), Avatar("")])"#,
    ),
    (
        "Banner",
        r#"root = Page("T", [Banner("a", title: "b", tone: "warning")])"#,
    ),
    (
        "Filter",
        r#"root = Page("T", [Filter("note", [Table(data.rows, [Col("A", item.note)], limit: 1), List(data.rows, Text(item.note))])])"#,
    ),
    (
        "Detail",
        r#"root = Page("T", [Table(data.rows, [Col("A", item.note)], detail: Detail(item.note, [Text("a")])), List(data.rows, Text(item.note), detail: Detail(item.note, [Text("a")]))])"#,
    ),
    (
        "Menu",
        r#"root = Page("T", [Menu([Button("Go", "go"), Link("a", "https://example.com/"), Ask("b", "c")])])"#,
    ),
    (
        "Dialog",
        r#"root = Page("T", [Dialog("a", [Text("a")], icon: "home")])"#,
    ),
    (
        "Nav",
        r#"root = Page("T", [Nav([Screen("a", [Text("a")], icon: "home", actions: [Button("Go", "go")]), Screen("b", [Text("a")], count: 4), Screen("c", [Text("a")]), Screen("d", [Text("a")]), Screen("e", [Text("a")]), Screen("f", [Text("a")])])], subtitle: "s", updated: data.due)"#,
    ),
];

fn rows(n: usize) -> Value {
    let rows: Vec<Value> = (0..n)
        .map(|i| json!({"id": i, "note": format!("n{i}"), "amount": 5 + i}))
        .collect();
    json!({"due": "2026-12-08T10:00:00Z", "rows": rows})
}

fn manifest() -> Value {
    json!({"format": "blocks/1", "schema": schema(), "actions": {"go": {"input": {
        "a": {"type": "string"}, "b": {"type": "number"}, "c": {"type": "string"},
        "d": {"type": "boolean"}, "e": {"type": "string"}}}}})
}

fn drawn(src: &str, data: &Value) -> CleanPage {
    let png = [
        &[
            0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a, 0, 0, 0, 0x0d,
        ][..],
        b"IHDR\0\0\0\x01\0\0\0\x01\x08\x06\0\0\0\x1f\x15\xc4\x89",
    ]
    .concat();
    let files = Files([("a.png".to_string(), png)].into());
    go_with(src, data, &theme(), &files, Kind::App, Some(&manifest()))
        .unwrap_or_else(|i| panic!("{src}: {i:?}"))
}

/// The Blocks classes in a page's body, without their prefix.
fn body_classes(body: &str) -> HashSet<String> {
    body.split("class=\"")
        .skip(1)
        .filter_map(|s| s.split_once('"'))
        .flat_map(|(list, _)| list.split_whitespace())
        .filter_map(|c| c.strip_prefix("vam-b-"))
        // The number after an `Html` block's own class scopes its style.
        .filter(|c| !c.starts_with("html-"))
        .map(str::to_string)
        .collect()
}

/// The whole style file, as the cleaner prints it.
fn whole() -> String {
    drawn(
        r#"root = Page("T", [Html("""<p class="vam-b-text">x</p>""")])"#,
        &json!({}),
    )
    .css
}

/// AL-R100
#[test]
fn the_style_follows_the_pieces_of_the_program() {
    let css = |src: &str| drawn(src, &rows(2)).css;
    let stat = css(r#"root = Page("T", [Stat("a", 1)])"#);
    assert!(stat.contains(".vam-b-stat-value") && stat.contains(".vam-b-page"));
    // What paper leaves out is one rule for every page.
    let (screen, print) = stat.split_once("@media print").unwrap();
    assert!(print.contains(".vam-b-tablist"));
    for other in [
        "form", "tabs", "chart", "scroll", "badge", "grid", "kv", "section",
    ] {
        assert!(!screen.contains(&format!("vam-b-{other}")), "{other}");
    }
    // A piece that is hidden, in a closed tab or section, or without data counts.
    for hidden in [
        r#"root = Page("T", [Badge("x", when: data.nothere)])"#,
        r#"root = Page("T", [Tabs([Tab("a", [Text("a")], count: 4), Tab("b", [b])])]) b = Badge("x")"#,
        r#"root = Page("T", [Section("a", [Badge("x")], collapsed: true)])"#,
        r#"root = Page("T", [List(data.rows, Badge(item.note))])"#,
    ] {
        let src = hidden
            .replace(") b =", ")\nb =")
            .replace("data.nothere", "data.paused");
        let page = drawn(&src, &json!({"rows": []}));
        assert!(page.css.contains(".vam-b-badge"), "{src}");
    }
    // One that `root` doesn't reach does not.
    let spare = css("root = Page(\"T\", [Text(\"a\")])\nspare = Badge(\"x\")\n");
    assert!(!spare.contains("vam-b-badge"));
}

/// AL-R101
#[test]
fn the_style_is_the_same_for_any_data() {
    let src = r#"root = Page("T", [Badge("x", when: data.paused), Table(data.rows, [Col("A", item.note)], limit: 200, actions: [Button("Go", "go", confirm: "Sure?")]), Tabs([Tab("a", [Table(data.rows, [Col("A", item.note), Col("B", item.note), Col("C", item.note), Col("D", item.note)], limit: 200)]), Tab("b", [List(data.rows, Text(item.note), limit: 200)])]), LineChart(data.rows, "note", "amount")])"#;
    let empty = drawn(src, &json!({}));
    let full = drawn(src, &rows(20));
    let mut long = rows(200);
    for row in long["rows"].as_array_mut().unwrap() {
        row["note"] = json!("x".repeat(900));
    }
    let over = drawn(src, &long);
    assert!(over.body.contains("more</p>"), "the lists are cut");
    assert_eq!(empty.css, full.css);
    assert_eq!(empty.css, over.css);
}

/// AL-R102: every rule whose classes are all on the page is in the page's style, in the same order.
/// Only a helper that nothing on the page reads may be missing, and the launch on a card (AL-R204).
fn assert_nothing_left_out(name: &str, page: &CleanPage, kind: Kind) {
    let on_page = body_classes(&page.body);
    let sent = flat(&page.css);
    let mut at = 0;
    for mut rule in flat(&whole()) {
        rule.body.retain(|(prop, _)| {
            !prop.starts_with("--b-") || page.css.contains(&format!("var({prop})"))
        });
        let launch = kind == Kind::Card && rule.selector.contains("data-vam-launch");
        if rule.body.is_empty() || launch {
            continue;
        }
        if rule.classes.iter().all(|c| on_page.contains(c)) {
            let found = sent[at..].iter().position(|r| *r == rule);
            at += found.unwrap_or_else(|| panic!("{name}: {rule:?} is missing")) + 1;
        }
    }
    assert!(at > 0, "{name}");
}

#[test]
fn no_matching_rule_is_left_out() {
    for (name, src) in PIECES {
        for data in [rows(3), json!({})] {
            assert_nothing_left_out(name, &drawn(src, &data), Kind::App);
        }
    }
    let golden = blocks_dir().join("golden");
    let mut n = 0;
    for entry in std::fs::read_dir(golden).unwrap() {
        let path = entry.unwrap().path();
        let name = path.file_name().unwrap().to_string_lossy().into_owned();
        if name.ends_with(".page.json") {
            let page = std::fs::read_to_string(&path).unwrap();
            let kind = if name.starts_with("card") {
                Kind::Card
            } else {
                Kind::App
            };
            assert_nothing_left_out(&name, &serde_json::from_str(&page).unwrap(), kind);
            n += 1;
        }
    }
    assert!(n >= 4, "{n} golden pages");
}

/// Every piece of the catalog is in the table, and the table names every class of the file: a new
/// piece or class can't be forgotten.
#[test]
fn the_table_knows_every_piece_and_every_class() {
    let mut known: HashSet<&str> = SHARED.iter().chain(PART).copied().collect();
    let cat = catalog().unwrap();
    for c in &cat.components {
        for option in cat.common.iter().chain(&c.props) {
            known.extend(option_classes(&c.name, &option.name));
        }
        let own = classes(&c.name).unwrap_or_else(|| panic!("{} is not in the table", c.name));
        known.extend(own.into_iter().flatten());
    }
    for rule in flat(HOST_CSS) {
        for class in &rule.classes {
            assert!(known.contains(class.as_str()), "no piece brings {class}");
        }
    }
    let mut tried: HashSet<&str> = PIECES.iter().map(|(name, _)| *name).collect();
    // These need an app with screens: `screens.rs` draws them.
    tried.extend(["Go", "Back", "Pages"]);
    for c in cat.components.iter().filter(|c| c.painted) {
        let field = ["Input", "Number", "Date", "Select", "Toggle"].contains(&c.name.as_str());
        assert!(field || tried.contains(c.name.as_str()), "{}", c.name);
    }
    assert!(tried.contains("Nav"));
}

/// AL-R103
#[test]
fn an_html_block_that_borrows_a_look_gets_the_whole_style() {
    let whole = whole();
    assert!(whole.contains(".vam-b-stat") && whole.contains(".vam-b-tablist"));
    let css = |html: &str| {
        let src = format!("root = Page(\"T\", [h])\nh = Html(\"\"\"{html}\"\"\")\n");
        drawn(&src, &json!({})).css
    };
    assert_eq!(css(r#"<b data-tone="danger">x</b>"#), whole);
    assert_eq!(css(r#"<p CLASS="VAM-B-badge">x</p>"#), whole);
    assert!(css("<p>x</p>").len() < whole.len() / 2);
}

/// AL-R104, R350
#[test]
fn the_style_stays_small() {
    const KIB: usize = 1024;
    let small = |name: &str, css: &str| {
        assert!(css.len() <= 8 * KIB, "{name}: {} bytes", css.len());
        println!("{name}: {} bytes", css.len());
    };
    for (name, src) in PIECES {
        if [
            "Stat", "Text", "Badge", "Progress", "KeyValue", "List", "Table",
        ]
        .contains(name)
        {
            small(name, &drawn(src, &rows(3)).css);
        }
    }
    let page = std::fs::read_to_string(blocks_dir().join("golden/card-small.page.json")).unwrap();
    let page: CleanPage = serde_json::from_str(&page).unwrap();
    // It has a chart, which may bring 2 KB more for its value cards (FA-R305).
    assert!(page.css.len() <= 10 * KIB, "card-small: {}", page.css.len());
    // Every piece on one page.
    let all: Vec<String> = PIECES
        .iter()
        .filter(|(name, _)| !["Page", "Nav"].contains(name))
        .map(|(_, src)| {
            let body = src.strip_prefix(r#"root = Page("T", ["#).unwrap();
            body.strip_suffix("])").unwrap().to_string()
        })
        .collect();
    let css = drawn(
        &format!(
            "root = Page(\"T\", [Nav([Screen(\"a\", [{}], count: 4, actions: [Button(\"Go\", \"go\")]), Screen(\"b\", [Text(\"a\")])])])\n",
            all.join(", ")
        ),
        &rows(3),
    )
    .css;
    println!("every piece: {} bytes", css.len());
    // A page without the pieces of AL3 has none of their rules.
    let own = [
        "dialog", "detail", "box-", "menu", "opener", "opens", "filter", "pick", "slide",
    ];
    for (name, src) in PIECES {
        if ["Html", "Filter", "Detail", "Menu", "Dialog"].contains(name) {
            continue;
        }
        let css = drawn(src, &rows(3)).css;
        let found = own.iter().find(|c| css.contains(&format!("vam-b-{c}")));
        assert_eq!(found, None, "{name}");
    }
    assert!(css.len() <= 32 * KIB, "every piece: {} bytes", css.len());
}
