//! Many rows: the element cap of a drawn page and the shared limit (AL-R110 to R112, R114).

use super::render::{theme, Files};
use super::*;
use crate::blocks::{check, draw, draw_once, print_css, Drawn, Issue, Refused};

fn data(lists: &[(&str, usize)]) -> Value {
    let mut out = serde_json::Map::new();
    for (name, n) in lists {
        let rows = (0..*n).map(|i| {
            json!({"id": i, "a": format!("Client {i}"), "b": "2026-12-01", "c": 1250.5, "d": "Waiting", "e": "Mia"})
        });
        out.insert(name.to_string(), rows.collect());
    }
    Value::Object(out)
}

/// A table of five columns and one button, as in the spec's measurements.
fn table(rows: &str, confirm: &str) -> String {
    format!("Table(data.{rows}, [Col(\"A\", item.a), Col(\"B\", item.b), Col(\"C\", item.c), Col(\"D\", item.d), Col(\"E\", item.e)], limit: 200, actions: [Button(\"Done\", \"done\", values: {{id: item.id}}{confirm})])")
}

fn page(children: &[String]) -> String {
    format!("root = Page(\"T\", [{}])\n", children.join(", "))
}

fn checked(src: &str, data: &Value) -> Checked {
    let manifest =
        json!({"format": "blocks/1", "actions": {"done": {"input": {"id": {"type": "integer"}}}}});
    let opts = CheckOptions::new(Kind::App);
    check(src, Some(&manifest), Some(data), &opts).unwrap_or_else(|f| panic!("{}", f.to_text()))
}

fn drawn(src: &str, data: &Value, print: Option<&str>) -> Result<Drawn, Vec<Issue>> {
    let files = Files::default();
    draw(&checked(src, data), data, &theme(), &files, print)
}

fn elements(body: &str) -> usize {
    body.match_indices('<')
        .filter(|(i, _)| body.as_bytes()[i + 1] != b'/')
        .count()
}

const ASK: &str = ", confirm: \"Are you sure?\"";

/// AL-R111
#[test]
fn eight_hundred_rows_with_a_button_fit() {
    let data = data(&[("rows", 200)]);
    let out = drawn(&page(&vec![table("rows", ""); 4]), &data, None).unwrap();
    assert_eq!(out.row_limit, None);
    assert_eq!(out.page.body.matches("<tr>").count(), 4 * 201);
    let n = elements(&out.page.body);
    assert!((8_000..15_000).contains(&n), "{n} elements");
}

/// AL-R111: one `Html` block is still checked against 5,000.
#[test]
fn an_html_block_keeps_the_limit_of_5000() {
    let src = format!(
        "root = Page(\"T\", [Html(\"\"\"{}\"\"\")])\n",
        "<b>x</b>".repeat(4)
    );
    assert!(card(&src).is_ok());
    let src = format!(
        "root = Page(\"T\", [Html(\"\"\"{}\"\"\")])\n",
        "<b>".repeat(10) + &"<br>".repeat(5_001)
    );
    let f = run(&src, Kind::App, None, Some(schema())).unwrap_err();
    assert!(
        f.issues
            .iter()
            .any(|i| i.message.contains("more than 5000 elements")),
        "{:?}",
        f.issues
    );
}

/// AL-R110
#[test]
fn one_shared_limit_cuts_only_the_long_lists() {
    let data = data(&[("long", 240), ("short", 7)]);
    let mut lists = vec![table("long", ASK); 4];
    lists.push(table("short", ""));
    lists.push("List(data.long, Text(item.a), limit: 200)".into());
    let out = drawn(&page(&lists), &data, None).unwrap();
    let limit = out.row_limit.expect("a shared limit");
    let body = &out.page.body;
    assert_eq!(body.matches("<tr>").count(), 4 * (limit + 1) + 8);
    assert_eq!(body.matches("<li class=\"vam-b-item\">").count(), limit);
    // The line counts every row past the limit, also those past the list's own.
    let more = format!("and {} more", 240 - limit);
    assert_eq!(body.matches(&more).count(), 5, "{more}");
}

/// AL-R110: one row more does not fit, and the search takes at most 8 more drawings.
#[test]
fn the_largest_limit_that_fits_is_used() {
    for (tables, confirm) in [(4, ASK), (6, ASK), (12, ""), (40, ASK)] {
        let data = data(&[("rows", 200)]);
        let src = page(&vec![table("rows", confirm); tables]);
        let limit = drawn(&src, &data, None).unwrap().row_limit.unwrap();
        let program = checked(&src, &data);
        let files = Files::default();
        let once = |n| draw_once(&program, &data, &theme(), &files, None, Some(n));
        assert!(once(limit).is_ok(), "{tables} tables: {limit}");
        let next = once(limit + 1);
        assert!(matches!(next, Err(Refused::TooBig { .. })), "{limit} + 1");
    }
    // Halving 1 to 199 ends in 8 steps whatever the answer is.
    for answer in 0..200 {
        let (mut low, mut high, mut steps) = (1, 200, 0);
        while low < high {
            let limit = low + (high - low) / 2;
            steps += 1;
            if limit <= answer {
                low = limit + 1;
            } else {
                high = limit;
            }
        }
        assert_eq!(low - 1, answer);
        assert!(steps <= 8, "{steps} drawings for {answer}");
    }
}

/// AL-R112
#[test]
fn a_page_too_big_without_its_rows_is_refused() {
    let mut big = data(&[("rows", 200)]);
    big["note"] = json!("x".repeat(520 * 1024));
    let mut lists = vec![table("rows", ""); 2];
    lists.push("Text(data.note)".into());
    let e = drawn(&page(&lists), &big, None).unwrap_err();
    assert_eq!(e[0].code.as_str(), "too_many");
    assert!(e[0].message.contains("(TooLarge)"), "{}", e[0].message);

    // Refused for another reason: no shared limit, and that reason.
    let rows = data(&[("rows", 200)]);
    let mut lists = vec![table("rows", ""); 2];
    lists.push("Image(\"gone.png\", \"x\")".into());
    let e = drawn(&page(&lists), &rows, None).unwrap_err();
    assert_eq!(e[0].code.as_str(), "bad_asset");
}

/// AL-R114
#[test]
fn a_big_page_keeps_its_print_style() {
    let filler = "b".repeat(100);
    let sheet: String = (0..200)
        .map(|i| format!(".r{i} {{ --n: \"{filler}\"; }}\n"))
        .collect();
    let files = Files([("print.css".to_string(), sheet.into_bytes())].into());
    let print = print_css("print.css", &files).unwrap();
    let rows = data(&[("rows", 200)]);
    let src = page(&vec![table("rows", ASK); 4]);
    let with = drawn(&src, &rows, Some(&print)).unwrap();
    let without = drawn(&src, &rows, None).unwrap();
    assert!(with.page.css.contains(".r199"));
    // Its size counts, so fewer rows fit beside it.
    assert!(with.row_limit.unwrap() < without.row_limit.unwrap());
    // With little data the style is the same.
    let few = drawn(&src, &data(&[("rows", 2)]), Some(&print)).unwrap();
    assert_eq!(few.page.css, with.page.css);
}
