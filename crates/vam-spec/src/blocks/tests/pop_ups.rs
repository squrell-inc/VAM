//! `Dialog`, `Menu`, `Detail` and `Filter` (AL-R301, R310, R311, R320 to R322, R330, R333, R334,
//! R340, R351).

use super::render::{go_with, theme, Files};
use super::*;
use crate::blocks::{check, draw, CrowdedFilter, Drawn};

const OPEN: &str = "data-vam-open=";

fn manifest() -> Value {
    json!({"format": "blocks/1", "schema": schema(), "actions": {
        "go": {"input": {"note": {"type": "string"}}},
        "drop": {"input": {}}}})
}

fn page(body: &str) -> String {
    format!("root = Page(\"T\", [{body}])\n")
}

fn checked(src: &str) -> Res {
    app(src, &manifest())
}

fn drawn(body: &str, data: &Value) -> Drawn {
    let m = manifest();
    let checked = check(
        &page(body),
        Some(&m),
        Some(data),
        &CheckOptions::new(Kind::App),
    )
    .unwrap_or_else(|f| panic!("{body}: {}", f.to_text()));
    draw(&checked, data, &theme(), &Files::default(), None).unwrap_or_else(|i| panic!("{i:?}"))
}

fn body(src: &str, data: &Value) -> String {
    drawn(src, data).page.body
}

fn count(hay: &str, needle: &str) -> usize {
    hay.matches(needle).count()
}

#[track_caller]
fn refused_at(r: &Res, code: &str, path: &str) {
    assert_code(r, code);
    let i = issue(r, code);
    assert_eq!(i.path, path, "{i:?}");
    assert!(!i.fix.is_empty(), "{i:?}");
}

/// Rows with these states.
fn rows(states: &[Value]) -> Value {
    let rows = states
        .iter()
        .enumerate()
        .map(|(i, s)| json!({"id": i, "note": format!("n{i}"), "status": s, "amount": i}));
    rows.collect()
}

fn many(n: usize) -> Value {
    json!({ "rows": rows(&vec![json!("open"); n]) })
}

const DIALOG: &str = r#"Dialog("D", [Text("in it")])"#;
const MENU: &str = r#"Menu([Button("Drop", "drop")])"#;
const FILTER: &str = r#"Filter("status", [Table(data.rows, [Col("A", item.note)])])"#;
const DETAIL: &str = "detail: Detail(item.note, [Text(item.note)])";

/// The text of the choices, in order.
fn choices(html: &str) -> Vec<String> {
    let labels = html.split("<label class=\"vam-b-pick\">").skip(1);
    labels
        .map(|l| {
            l.split_once('>')
                .unwrap()
                .1
                .split_once("</label>")
                .unwrap()
                .0
        })
        .map(str::to_string)
        .collect()
}

/// AL-R310 and the table of places: `(place, Dialog, Menu, Filter)`.
#[test]
fn a_dialog_stands_where_the_table_says() {
    let actions = |piece: &str| format!("{piece}([Text(\"x\")], title: \"C\", actions: [%])");
    let card_actions = actions("Card");
    for (place, dialog, menu, filter) in [
        ("%", true, true, true),
        ("Section(\"S\", [%])", true, true, true),
        ("Row([%])", true, true, true),
        ("Column([%])", true, true, true),
        ("Grid([%])", true, true, true),
        ("Tabs([Tab(\"A\", [%])])", true, true, true),
        ("Card([%])", true, true, true),
        (
            "Section(\"S\", [Text(\"x\")], actions: [%])",
            true,
            true,
            false,
        ),
        (card_actions.as_str(), true, true, false),
        (
            "Filter(\"status\", [List(data.rows, Text(item.note)), %])",
            true,
            true,
            false,
        ),
        (
            "Filter(\"status\", [List(data.rows, Text(item.note)), Section(\"S\", [%])])",
            true,
            true,
            false,
        ),
        (
            "Table(data.rows, [Col(\"A\", item.note)], actions: [%])",
            false,
            true,
            false,
        ),
        ("List(data.rows, %)", false, true, false),
        ("List(data.rows, Row([Card([%])]))", false, true, false),
        (
            "List(data.rows, Card([Text(\"x\")], title: \"C\", actions: [%]))",
            false,
            true,
            false,
        ),
        ("Table(data.rows, [Col(\"A\", %)])", false, false, false),
        ("Form(\"go\", [%])", false, false, false),
        ("Dialog(\"E\", [%])", false, false, false),
        (
            "Dialog(\"E\", [Section(\"S\", [Text(\"x\")], actions: [%])])",
            false,
            false,
            false,
        ),
        (
            "Table(data.rows, [Col(\"A\", item.note)], detail: Detail(\"E\", [%]))",
            false,
            false,
            false,
        ),
        (
            "List(data.rows, Text(item.note), detail: Detail(\"E\", [Card([%])]))",
            false,
            false,
            false,
        ),
        ("Menu([%])", false, false, false),
    ] {
        for (piece, allowed) in [(DIALOG, dialog), (MENU, menu), (FILTER, filter)] {
            let src = page(&place.replace('%', piece));
            let r = checked(&src);
            let refused = error_codes(&r).contains(&"not_allowed_here");
            assert_eq!(refused, !allowed, "{src}: {:?}", error_codes(&r));
            if allowed {
                assert_ok(&r);
            }
        }
    }
    // The page's and a screen's own actions. A closed Section has none.
    let page_actions = format!("root = Page(\"T\", [Text(\"x\")], actions: [{DIALOG}, {MENU}])\n");
    assert_ok(&checked(&page_actions));
    let screen = format!("Screen(\"A\", [{DIALOG}, {FILTER}], actions: [{DIALOG}, {MENU}])");
    assert_ok(&checked(&page(&format!(
        "Nav([{screen}, Screen(\"B\", [Text(\"x\")])])"
    ))));
    let closed = format!("Section(\"S\", [Text(\"x\")], collapsed: true, actions: [{DIALOG}])");
    assert_code(&checked(&page(&closed)), "not_allowed_here");
    let four = format!(
        "root = Page(\"T\", [Text(\"x\")], actions: [{DIALOG}, {MENU}, {DIALOG}, {MENU}])\n"
    );
    refused_at(&checked(&four), "too_many", "/root/actions");

    // In a row the refusal names what to use.
    for row in [
        format!("List(data.rows, {DIALOG})"),
        format!("Table(data.rows, [Col(\"A\", item.note)], actions: [{DIALOG}])"),
        format!("Table(data.rows, [Col(\"A\", {DIALOG})])"),
    ] {
        let r = checked(&page(&row));
        let i = issue(&r, "not_allowed_here");
        assert!(
            i.fix.contains("detail: Detail(") && i.fix.contains("Form("),
            "{i:?}"
        );
    }
    // `span` and `when` as on any piece, and its own width in a Row.
    let data = json!({"paused": false, "rows": []});
    let grid = r#"Grid([Dialog("D", [Text("x")], span: 2), Dialog("Gone", [Text("x")], when: data.paused)], cols: 3)"#;
    let html = body(grid, &data);
    assert!(
        html.contains("vam-b-opens vam-b-span-2") && !html.contains("Gone"),
        "{html}"
    );
    let row = body(&format!("Row([{DIALOG}, {MENU}])"), &data);
    assert_eq!(count(&row, " vam-b-fix"), 2, "{row}");
}

/// AL-R310: the button, and the box with its title, an x and the children.
#[test]
fn a_dialog_is_a_button_and_a_box() {
    let html = body(
        r#"Dialog("New <b>", [Form("go", [Input("note", "Note")])], label: "Add", icon: "send"), Dialog("Plain", [Text("x")])"#,
        &json!({}),
    );
    let (page_part, boxes) = html.split_once("<dialog").unwrap();
    assert!(
        page_part.contains(&format!("data-tone=\"accent\" {OPEN}\"vam-d1\"")),
        "{html}"
    );
    assert!(page_part.contains("</svg>Add</button>") && page_part.contains(">Plain</button>"));
    for part in [
        "id=\"vam-d1\"",
        "aria-label=\"New &lt;b&gt;\"",
        ">New &lt;b&gt;</h2>",
        "data-vam-close",
        "aria-label=\"Close\"",
        "data-vam-action=\"go\"",
    ] {
        assert!(boxes.contains(part), "{part}: {html}");
    }
    assert!(
        !page_part.contains("data-vam-action"),
        "the form is in the box"
    );
}

/// AL-R310
#[test]
fn a_dialog_holds_no_other_pop_up() {
    let detail = format!("Dialog(\"D\", [Table(data.rows, [Col(\"A\", item.note)], {DETAIL})])");
    let r = checked(&page(&detail));
    refused_at(&r, "not_allowed_here", "/root/children/0/children/0/detail");
    let list = format!("Dialog(\"D\", [List(data.rows, Text(item.note), {DETAIL})])");
    assert_code(&checked(&page(&list)), "not_allowed_here");
    let nav = r#"Dialog("D", [Nav([Screen("A", [Text("x")]), Screen("B", [Text("x")])])])"#;
    assert_code(&checked(&page(nav)), "not_allowed_here");
    // What a Section holds is fine.
    assert_ok(&checked(&page(
        r#"Dialog("D", [Table(data.rows, [Col("A", item.note)]), Form("go", [Input("note", "N")]), Button("Drop", "drop"), Ask("Why", "why"), BarChart(data.rows, "note", "amount")])"#,
    )));
    refused_at(
        &checked(&page("Dialog(\"D\", [])")),
        "wrong_type",
        "/root/children/0/children",
    );
}

/// AL-R311
#[test]
fn a_menu_holds_one_to_eight_items() {
    let menu = |n: usize| {
        page(&format!(
            "Menu([{}])",
            vec![r#"Button("Go", "go")"#; n].join(", ")
        ))
    };
    assert_ok(&checked(&menu(1)));
    assert_ok(&checked(&menu(8)));
    refused_at(&checked(&menu(9)), "too_many", "/root/children/0/items");
    refused_at(&checked(&menu(0)), "wrong_type", "/root/children/0/items");
    assert_code(&checked(&page("Menu([Text(\"x\")])")), "not_allowed_here");

    let items = r#"Menu([Button("Close", "go", icon: "send"), Button("Drop", "drop", tone: "danger", confirm: "Sure?"), Link("Help", "https://example.com/"), Ask("Why", "why"), Ask("Stop", "stop", tone: "danger")]"#;
    let html = body(&format!("{items}, label: \"Rare\")"), &json!({}));
    let (button, list) = html.split_once("<div class=\"vam-b-menu\"").unwrap();
    assert!(
        button.ends_with(" popovertarget=\"vam-m2\">Rare</button>"),
        "{html}"
    );
    assert!(
        button.contains("class=\"vam-b-btn\" data-tone=\"neutral\""),
        "{html}"
    );
    assert!(list.starts_with(" id=\"vam-m2\" popover"), "{html}");
    // Every item is quiet, red stays red, and the question keeps its own look.
    assert_eq!(
        count(
            list,
            "class=\"vam-b-btn vam-b-quiet\" data-tone=\"neutral\""
        ),
        2,
        "{list}"
    );
    assert_eq!(
        count(list, "class=\"vam-b-btn vam-b-quiet\" data-tone=\"danger\""),
        2,
        "{list}"
    );
    assert!(
        list.contains("class=\"vam-b-btn\" data-tone=\"danger\" popovertarget"),
        "{list}"
    );
    assert!(
        list.contains("</svg>Close</button>") && list.contains(">Help</a>"),
        "{list}"
    );
    // Beside it a button is as before.
    let after = body(&format!("{items}), Button(\"Go\", \"go\")"), &json!({}));
    assert!(after.contains(">More</button>"), "{after}");
    assert!(
        after.contains("class=\"vam-b-btn\" data-tone=\"accent\">Go<"),
        "{after}"
    );
}

/// AL-R311
#[test]
fn a_menu_without_items_has_no_button() {
    let src = r#"Menu([Button("Drop", "drop", when: data.paused)]), Text("x")"#;
    let html = body(src, &json!({"paused": false}));
    assert!(
        !html.contains("vam-b-menu") && !html.contains("More"),
        "{html}"
    );
    assert!(body(src, &json!({"paused": true})).contains("More"));
}

/// AL-R320
#[test]
fn a_link_cannot_be_the_first_cell_of_a_row_that_opens() {
    let link = r#"Col("A", Link(item.note, "https://example.com/"))"#;
    let table = |cols: &str, more: &str| format!("Table(data.rows, [{cols}]{more})");
    let opens = format!(", {DETAIL}");
    let r = checked(&page(&table(link, &opens)));
    refused_at(&r, "not_allowed_here", "/root/children/0/columns/0");
    assert!(issue(&r, "not_allowed_here").fix.contains("Detail"));
    let named = format!(
        "{}cols = [c]\nc = {link}\n",
        page(&format!("Table(data.rows, cols{opens})"))
    );
    assert_code(&checked(&named), "not_allowed_here");
    assert_ok(&checked(&page(&table(
        &format!("Col(\"B\", item.note), {link}"),
        &opens,
    ))));
    assert_ok(&checked(&page(&table(link, ""))));
}

/// AL-R320
#[test]
fn a_panel_stands_outside_its_table() {
    let table = format!("Table(data.rows, [Col(\"A\", item.note), Col(\"B\", item.status)], {DETAIL}), Text(\"after\")");
    let html = body(&table, &many(3));
    let (page_part, boxes) = html.split_once("<dialog").unwrap();
    assert!(page_part.contains("</table>") && page_part.contains("after"));
    assert_eq!(count(page_part, OPEN), 3, "one for each row: {html}");
    assert_eq!(
        count(page_part, "<tr><td class=\"vam-b-al-start\"><button "),
        3,
        "{html}"
    );
    assert_eq!(count(&html, "<dialog "), 3);
    assert!(
        boxes.contains("popover=\"manual\"") && boxes.contains("aria-label=\"n2\""),
        "{html}"
    );
    // Each button has its own box.
    for id in ["vam-d2", "vam-d3", "vam-d4"] {
        assert_eq!(count(&html, &format!("{OPEN}\"{id}\"")), 1, "{html}");
        assert_eq!(count(&html, &format!(" id=\"{id}\"")), 1, "{html}");
    }
    // Only rows that are drawn have one.
    let cut = body(
        &format!("Table(data.rows, [Col(\"A\", item.note)], limit: 2, {DETAIL})"),
        &many(3),
    );
    assert_eq!(count(&cut, "<dialog "), 2);
}

/// AL-R320: sort and search read what the row shows.
#[test]
fn a_cell_that_opens_keeps_its_text() {
    let data = json!({"rows": [{"note": "Taxi", "amount": 4}, {"note": null, "amount": 5}, {"note": "", "amount": 6}]});
    let detail = "detail: Detail(\"Row {item.amount}\", [Text(\"x\")])";
    let html = body(
        &format!("Table(data.rows, [Col(\"A\", item.note)], {detail})"),
        &data,
    );
    assert!(html.contains(">Taxi</button></td>"), "{html}");
    assert!(!html.contains('\u{203a}'), "the sign is style");
    // A cell that says nothing is named after the title of its panel; one that does is not.
    let (table, _) = html.split_once("</table>").unwrap();
    assert_eq!(count(table, "aria-label"), 2, "{table}");
    assert!(
        table.contains("aria-label=\"Row 5\">\u{2014}</button>"),
        "{table}"
    );
    assert!(table.contains("aria-label=\"Row 6\"></button>"), "{table}");
    // A cell with a piece in it: a word is a name, a drawing alone is not.
    for (cell, named) in [("Badge(item.note)", 0), ("Icon(\"home\")", 1)] {
        let src = format!("Table(data.rows, [Col(\"A\", {cell})], limit: 1, {detail})");
        let html = body(&src, &data);
        let (table, _) = html.split_once("</table>").unwrap();
        assert_eq!(count(table, "aria-label"), named, "{table}");
    }
}

/// AL-R321
#[test]
fn a_list_item_has_one_opener() {
    let html = body(
        &format!("List(data.rows, Row([Text(item.note), Button(\"Go\", \"go\")]), {DETAIL})"),
        &many(2),
    );
    assert_eq!(count(&html, "<li class=\"vam-b-item\">"), 2);
    assert_eq!(count(&html, OPEN), 2, "{html}");
    assert!(html.contains("aria-label=\"n1\"></button></li>"), "{html}");
    assert_eq!(count(&html, "<dialog "), 2);
}

/// AL-R322
#[test]
fn a_detail_reads_its_row() {
    let detail = r#"Detail("About {item.note}", [KeyValue("State", item.status), Form("go", [Input("note", "Note", value: item.note)]), Button("Drop", "drop", confirm: "Drop {item.note}?", when: item.amount == 1)])"#;
    let src = format!("Table(data.rows, [Col(\"A\", item.note)], detail: d), List(data.rows, Text(item.note), detail: d)])\nd = {detail}\nunused = Row([Text(\"x\")");
    let html = body(&src, &many(2));
    assert_eq!(count(&html, ">About n0</h2>"), 2, "{html}");
    assert_eq!(count(&html, "value=\"n1\""), 2, "{html}");
    assert_eq!(count(&html, "Drop n1?</p>"), 2, "{html}");
    assert!(!html.contains("Drop n0?"), "{html}");

    let bad = |d: &str| {
        checked(&page(&format!(
            "Table(data.rows, [Col(\"A\", item.note)], detail: {d})"
        )))
    };
    assert_code(&bad("Detail(item.nope, [Text(\"x\")])"), "bad_path");
    assert_code(&bad("Detail(\"x\", [Text(item.nope)])"), "bad_path");
    refused_at(&bad("Text(\"x\")"), "wrong_type", "/root/children/0/detail");
    // It stands nowhere else, and it takes neither `when` nor `span`.
    let alone = checked(&page("Detail(\"x\", [Text(\"y\")])"));
    refused_at(&alone, "not_allowed_here", "/root/children/0");
    for option in ["when: item.done", "span: 2"] {
        assert_code(
            &bad(&format!("Detail(\"x\", [Text(\"y\")], {option})")),
            "unknown_prop",
        );
    }
}

/// AL-R322
#[test]
fn a_detail_holds_no_rows_and_no_pop_ups() {
    let with = |inner: &str| {
        checked(&page(&format!(
            "List(data.rows, Text(item.note), detail: Detail(\"x\", [Section(\"S\", [{inner}])]))"
        )))
    };
    for rows in [
        "Table(data.rows, [Col(\"A\", item.note)])",
        "List(data.rows, Text(item.note))",
        "BarChart(data.rows, \"note\", \"amount\")",
    ] {
        assert_eq!(error_codes(&with(rows)), ["nested_rows"], "{rows}");
    }
    for pop_up in [DIALOG, MENU, FILTER] {
        assert_code(&with(pop_up), "not_allowed_here");
    }
    assert_ok(&with(
        "Form(\"go\", [Input(\"note\", \"N\")]), Ask(\"Why\", \"why\")",
    ));
}

/// AL-R322: the panels count for the size of a page (AL-R110).
#[test]
fn many_panels_bring_a_shared_limit() {
    let facts = vec!["KeyValue(\"A fact with a long name\", item.note)"; 24].join(", ");
    let src =
        |detail: &str| format!("Table(data.rows, [Col(\"A\", item.note)], limit: 200{detail})");
    let data = many(200);
    assert_eq!(drawn(&src(""), &data).row_limit, None);
    let out = drawn(
        &src(&format!(", detail: Detail(item.note, [{facts}])")),
        &data,
    );
    let limit = out.row_limit.expect("a shared limit");
    assert_eq!(count(&out.page.body, "<dialog "), limit);
    assert!(out.page.body.contains(&format!("and {} more", 200 - limit)));
}

/// AL-R330
#[test]
fn a_filter_shows_the_values_of_today() {
    let mut data = json!({
        "rows": rows(&["open", "late", "open", "paid"].map(Value::from)),
        "cats": [{"status": "new", "label": "x"}, {"status": "late", "label": "y"}]});
    // Lists in the order of the program, rows in the order of the data, before any limit.
    let src = "Filter(\"status\", [List(data.cats, Text(item.label)), Section(\"S\", [Table(data.rows, [Col(\"A\", item.note)], limit: 1)])])";
    let html = body(src, &data);
    assert_eq!(choices(&html), ["All", "new", "late", "open", "paid"]);
    let first = "<input type=\"radio\" name=\"vam-f1\" value=\"\" data-vam-pick=\"vam-f1\" checked";
    assert!(
        html.contains(first) && html.contains("id=\"vam-f1\""),
        "{html}"
    );
    assert_eq!(count(&html, " checked"), 1);
    assert!(
        html.contains("role=\"radiogroup\" aria-label=\"status\""),
        "{html}"
    );
    assert!(
        html.contains("<tr data-vam-is=\"open\">")
            && html.contains("<li class=\"vam-b-item\" data-vam-is=\"new\">"),
        "{html}"
    );
    assert_eq!(
        count(&html, "data-vam-none=\"\" hidden=\"\">Nothing here</p>"),
        2,
        "{html}"
    );

    // `options`, as text or from the data with a label, also when no row has them.
    let own = body(
        &src.replace(
            "limit: 1)])]",
            "limit: 1)])], options: [\"paid\", \"void\"]",
        ),
        &data,
    );
    assert_eq!(choices(&own), ["All", "paid", "void"]);
    data["cats"] = json!([{"value": "late", "label": "Too late"}]);
    let named =
        "Filter(\"status\", [Table(data.rows, [Col(\"A\", item.note)])], options: data.cats)";
    let html = body(named, &data);
    assert_eq!(choices(&html), ["All", "Too late"]);
    assert!(html.contains("value=\"late\""), "{html}");
    // The app tells a list without the field apart.
    let other = "Filter(\"status\", [Table(data.rows, [Col(\"A\", item.note)]), List(data.cats, Text(item.label))])";
    let html = body(other, &data);
    assert!(html.contains("<li class=\"vam-b-item\">"), "{html}");
    assert_eq!(count(&html, "data-vam-none"), 1);

    // Yes, no and numbers.
    let data = json!({"rows": [{"done": true, "amount": 2.5}, {"done": false, "amount": 3}]});
    let by = |field: &str| {
        body(
            &format!("Filter(\"{field}\", [List(data.rows, Text(\"x\"))])"),
            &data,
        )
    };
    assert_eq!(choices(&by("done")), ["All", "Yes", "No"]);
    assert!(by("done").contains("value=\"true\"") && by("done").contains("data-vam-is=\"false\""));
    assert_eq!(choices(&by("amount")), ["All", "2.5", "3"]);

    // Eight at most: more `options` are refused, more values are told.
    let states: Vec<Value> = (0..23).map(|i| json!(format!("s{i}"))).collect();
    let out = drawn(FILTER, &json!({"rows": rows(&states)}));
    let shown = choices(&out.page.body);
    assert_eq!((shown.len(), shown[8].as_str()), (9, "s7"));
    let crowded = CrowdedFilter {
        field: "status".into(),
        values: 23,
    };
    assert_eq!(out.crowded, [crowded]);
    assert!(drawn(FILTER, &json!({"rows": rows(&states[..8])}))
        .crowded
        .is_empty());
    let open = FILTER.strip_suffix(')').unwrap();
    let options = |n: usize| {
        let list = vec!["\"x\""; n].join(", ");
        checked(&page(&format!("{open}, options: [{list}])")))
    };
    assert_ok(&options(8));
    refused_at(&options(9), "too_many", "/root/children/0/options");
}

/// AL-R330
#[test]
fn an_empty_value_has_no_choice() {
    let states = [json!(""), json!(null), json!("open"), json!("  ")];
    let html = body(FILTER, &json!({"rows": rows(&states)}));
    assert_eq!(choices(&html), ["All", "open"]);
    assert_eq!(count(&html, "<tr data-vam-is=\"\">"), 3, "{html}");
    // Without any value there is no row of choices.
    for data in [json!({"rows": rows(&states[..2])}), json!({"rows": []})] {
        let html = body(FILTER, &data);
        assert!(
            !html.contains("radio") && html.contains("vam-b-filter"),
            "{html}"
        );
    }
}

/// AL-R333
#[test]
fn a_filtered_list_shows_200_rows() {
    for (list, row) in [
        ("Table(data.rows, [Col(\"A\", item.note)]%)", "<tr data-"),
        ("List(data.rows, Text(item.note)%)", "<li "),
    ] {
        let shown = |limit: &str| {
            let list = list.replace('%', limit);
            count(
                &body(&format!("Filter(\"status\", [{list}])"), &many(210)),
                row,
            )
        };
        assert_eq!(shown(""), 200, "{list}");
        assert_eq!(shown(", limit: 7"), 7, "{list}");
    }
}

/// AL-R333
#[test]
fn a_cut_list_says_that_the_filter_misses_rows() {
    let html = body(FILTER, &many(240));
    assert!(
        html.contains("and 40 more, not in this filter</p>"),
        "{html}"
    );
    let outside = body("List(data.rows, Text(item.note))", &many(90));
    assert!(outside.contains("and 40 more</p>"), "{outside}");
}

/// AL-R334
#[test]
fn a_filter_needs_a_list_with_its_field() {
    let r = checked(&page(
        "Filter(\"status\", [Text(\"x\"), BarChart(data.rows, \"note\", \"amount\")])",
    ));
    refused_at(&r, "wrong_type", "/root/children/0");
    let filter =
        |field: &str, lists: &str| checked(&page(&format!("Filter(\"{field}\", [{lists}])")));
    let table = "Table(data.rows, [Col(\"A\", item.note)])";
    let r = filter("statsu", table);
    refused_at(&r, "bad_path", "/root/children/0/field");
    assert!(issue(&r, "bad_path").fix.contains("\"status\""));
    assert_ok(&filter(
        "status",
        &format!("Tabs([Tab(\"A\", [Grid([{table}])])])"),
    ));
    // One of them is enough.
    assert_ok(&filter(
        "label",
        &format!("{table}, List(data.cats, Text(item.label))"),
    ));
    assert_code(
        &filter(
            "nope",
            &format!("{table}, List(data.cats, Text(item.label))"),
        ),
        "bad_path",
    );
    // The shape of a list that is empty today is not known.
    let data = json!({"rows": []});
    let m = json!({"format": "blocks/1"});
    let src = page(&format!("Filter(\"anything\", [{table}])"));
    assert_ok(&check(
        &src,
        Some(&m),
        Some(&data),
        &CheckOptions::new(Kind::App),
    ));
}

/// AL-R333, R340
#[test]
fn a_card_shows_a_filter_without_its_choices() {
    let m = manifest();
    let html = go_with(
        &page(FILTER),
        &many(3),
        &theme(),
        &Files::default(),
        Kind::Card,
        Some(&m),
    )
    .unwrap()
    .body;
    assert_eq!(count(&html, "<tr><td"), 3, "{html}");
    for part in ["radio", "data-vam-is", "data-vam-none", "data-vam-pick"] {
        assert!(!html.contains(part), "{part}: {html}");
    }
    // A pop-up is refused, each with its place.
    for (piece, at) in [
        (DIALOG.to_string(), ""),
        (MENU.to_string(), ""),
        (
            format!("List(data.rows, Text(item.note), {DETAIL})"),
            "/detail",
        ),
    ] {
        let r = run(&page(&piece), Kind::Card, Some(&m), Some(schema()));
        refused_at(&r, "not_allowed_here", &format!("/root/children/0{at}"));
        assert!(issue(&r, "not_allowed_here")
            .fix
            .contains("publish it as an app"));
    }
}

/// AL-R333
#[test]
fn a_card_keeps_fifty_rows() {
    let m = manifest();
    let html = go_with(
        &page(FILTER),
        &many(90),
        &theme(),
        &Files::default(),
        Kind::Card,
        Some(&m),
    )
    .unwrap()
    .body;
    assert_eq!(count(&html, "<tr><td"), 50);
    assert!(html.contains("and 40 more</p>"), "{html}");
}

/// AL-R351, UA-R2: names, fields, unused and `askFirst`.
#[test]
fn an_action_in_a_pop_up_counts() {
    let around = [
        "Dialog(\"D\", [%])",
        "Menu([%])",
        "List(data.rows, Text(item.note), detail: Detail(\"x\", [%]))",
    ];
    for place in around {
        let with = |piece: &str| {
            checked(&page(&format!(
                "{}, Button(\"Go\", \"go\")",
                place.replace('%', piece)
            )))
        };
        let r = with("Button(\"Drop\", \"drop\", tone: \"danger\")").unwrap();
        assert!(r.warnings.is_empty(), "{place}: {:?}", r.warnings);
        assert_eq!(r.asking_actions, ["drop"], "{place}");
        let unused = with("Ask(\"Why\", \"why\")").unwrap();
        assert!(
            unused.warnings.iter().any(|w| w.message.contains("'drop'")),
            "{place}"
        );
        assert_code(&with("Button(\"No\", \"nope\")"), "unknown_action");
        assert_code(
            &with("Button(\"Go\", \"go\", values: {nope: 1})"),
            "field_not_in_action",
        );
    }
}

/// AL-R301
#[test]
fn an_html_block_cannot_open_a_box() {
    for mark in ["open=\"x\"", "close", "pick=\"x\"", "is=\"x\"", "none"] {
        let r = checked(&page(&format!(
            "Html(\"\"\"<p data-vam-{mark}>x</p>\"\"\")"
        )));
        assert_code(&r, "html_invalid");
    }
}
