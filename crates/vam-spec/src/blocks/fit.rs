//! Whether a card or an app fits its size on the dashboard (spec `app-home/3-widget-sizes.md` in
//! Squrell-App, AH-R308 to AH-R310). It counts what the program can show, and never refuses.
//!
//! It does not see how many rows the data has, how long texts are, or how a `when:` turns out.

use super::model::{Call, Expr, ExprKind, Program};
use super::parts::Parts;
use super::Checked;
use crate::widget_size::WidgetSize;
use std::collections::{HashMap, HashSet};

/// Most columns a table has in a widget of 2 and of 4 columns.
const TABLE_COLUMNS_IN_TWO: usize = 3;
const TABLE_COLUMNS_IN_FOUR: usize = 8;
/// Most fields a form has in a widget of 1 row.
const FORM_FIELDS_IN_ONE_ROW: usize = 2;

/// What a page holds, from the parts reachable from `root`, also inside tabs and closed sections.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Contents {
    /// `Stat`s. Those with a `when:` and the same label count as one, because two of them are how
    /// a page changes a number's colour.
    pub main_numbers: usize,
    /// The columns of the widest table.
    pub table_columns: Option<usize>,
    pub list: bool,
    pub chart: bool,
    /// The fields of the longest form.
    pub form_fields: Option<usize>,
}

/// Counts the parts of a program that passed [`super::check`].
pub fn contents(program: &Program) -> Contents {
    counted_in(program, None)
}

/// [`contents`] of a checked page, the tables, lists and forms of its HTML parts too.
pub fn contents_of(checked: &Checked) -> Contents {
    counted_in(&checked.program, Some(&checked.parts))
}

fn counted_in<'a>(program: &'a Program, parts: Option<&'a Parts>) -> Contents {
    let mut counter = Counter {
        parts,
        by_name: program
            .stmts
            .iter()
            .map(|stmt| (stmt.name.as_str(), &stmt.expr))
            .collect(),
        ..Counter::default()
    };
    if let Some(root) = counter.by_name.get("root").copied() {
        counter.walk(root);
    }
    counter.found
}

/// The one warning for a page of this size: every reason, and a size that fits them all. `None`
/// when the page fits.
pub fn warning(contents: &Contents, size: WidgetSize) -> Option<String> {
    let mut reasons = Vec::new();
    let one_column = size.cols() == 1;
    let most_table_columns = match size.cols() {
        1 => 0,
        2 | 3 => TABLE_COLUMNS_IN_TWO,
        _ => TABLE_COLUMNS_IN_FOUR,
    };
    if let Some(columns) = contents.table_columns {
        if one_column || columns > most_table_columns {
            reasons.push(format!("a table with {}", counted(columns, "column")));
        }
    }
    if one_column && contents.list {
        reasons.push("a list".to_string());
    }
    if one_column && contents.chart {
        reasons.push("a chart".to_string());
    }
    if let Some(fields) = contents.form_fields {
        if one_column || (size.rows() == 1 && fields > FORM_FIELDS_IN_ONE_ROW) {
            reasons.push(format!("a form with {}", counted(fields, "field")));
        }
    }
    let many_numbers = one_column && contents.main_numbers > 1;
    if many_numbers {
        reasons.push(format!("{} main numbers", contents.main_numbers));
    }
    // What to do in place of a larger size, when one thing repairs every reason.
    let or_show = if one_column {
        ", or show one number".to_string()
    } else if reasons.len() == 1 && contents.table_columns > Some(most_table_columns) {
        format!(", or show at most {most_table_columns} columns")
    } else {
        String::new()
    };
    let last = reasons.pop()?;
    let plural = many_numbers || !reasons.is_empty();
    let what = if reasons.is_empty() {
        last
    } else {
        format!("{} and {last}", reasons.join(", "))
    };
    let verb = if plural { "do" } else { "does" };

    let needed = WidgetSize::FOR_AGENTS
        .into_iter()
        .find(|&larger| holds(larger, size) && holds_all(larger, contents));
    let too_wide = contents
        .table_columns
        .is_some_and(|columns| columns > TABLE_COLUMNS_IN_FOUR);
    let advice = match needed {
        _ if too_wide => {
            let fewer = format!("how at most {TABLE_COLUMNS_IN_FOUR} columns.");
            if size.cols() == 4 {
                format!("S{fewer}")
            } else {
                format!("Use 4x2, and s{fewer}")
            }
        }
        Some(larger) => format!("Use {larger}{or_show}."),
        None => return None,
    };
    let sentence = format!("{what} {verb} not fit {size}. {advice}");
    Some(sentence[..1].to_uppercase() + &sentence[1..])
}

fn counted(n: usize, what: &str) -> String {
    format!("{n} {what}{}", if n == 1 { "" } else { "s" })
}

/// Whether `larger` is no smaller than `size`, both ways.
fn holds(larger: WidgetSize, size: WidgetSize) -> bool {
    larger.cols() >= size.cols() && larger.rows() >= size.rows()
}

/// Whether everything on the page has room at `size`. This asks more than having no reason to
/// warn: a list at 2 by 1 brings no warning, but 2 by 1 is never the advice for one.
fn holds_all(size: WidgetSize, contents: &Contents) -> bool {
    let (wide, tall) = (size.cols() >= 2, size.rows() >= 2);
    let table_fits = match contents.table_columns {
        None => true,
        Some(columns) if columns <= TABLE_COLUMNS_IN_TWO => wide && tall,
        Some(columns) => columns <= TABLE_COLUMNS_IN_FOUR && size.cols() == 4 && tall,
    };
    let form_fits = match contents.form_fields {
        None => true,
        Some(fields) => wide && (tall || fields <= FORM_FIELDS_IN_ONE_ROW),
    };
    table_fits
        && form_fits
        && (!contents.list || (wide && tall))
        && (!contents.chart || wide)
        && (contents.main_numbers <= 1 || wide)
}

#[derive(Default)]
struct Counter<'a> {
    by_name: HashMap<&'a str, &'a Expr>,
    /// The names being followed. The check refuses a program that refers to itself.
    following: Vec<&'a str>,
    labels_with_when: HashSet<String>,
    found: Contents,
    parts: Option<&'a Parts>,
}

impl<'a> Counter<'a> {
    fn walk(&mut self, expr: &'a Expr) {
        match &expr.kind {
            ExprKind::Ref(name) => {
                if self.following.contains(&name.as_str()) {
                    return;
                }
                if let Some(target) = self.by_name.get(name.as_str()).copied() {
                    self.following.push(name);
                    self.walk(target);
                    self.following.pop();
                }
            }
            ExprKind::List(items) => items.iter().for_each(|item| self.walk(item)),
            // A widget shows only the first screen of an app with a menu (AL-R222).
            ExprKind::Comp(call) if call.name == "Nav" => {
                if let Some(ExprKind::List(screens)) =
                    self.arg(call, 0, "screens").map(|list| &list.kind)
                {
                    screens.first().into_iter().for_each(|s| self.walk(s));
                }
            }
            // A widget shows no pop-up and no button that opens one (AL-R351).
            ExprKind::Comp(call) if matches!(call.name.as_str(), "Dialog" | "Detail" | "Menu") => {}
            ExprKind::Comp(call) => {
                self.count(call);
                let named = call.named.iter().map(|n| &n.value);
                call.pos.iter().chain(named).for_each(|arg| self.walk(arg));
            }
            _ => {}
        }
    }

    fn count(&mut self, call: &'a Call) {
        match call.name.as_str() {
            "Stat" => {
                let has_when = call.named.iter().any(|n| n.name == "when");
                let label = self.arg(call, 0, "label").map(shown);
                let repeated = match label {
                    Some(label) if has_when => !self.labels_with_when.insert(label),
                    _ => false,
                };
                if !repeated {
                    self.found.main_numbers += 1;
                }
            }
            "Table" => {
                let columns = self.items(call, 1, "columns");
                self.table(columns);
            }
            "List" => self.found.list = true,
            "BarChart" | "LineChart" | "PieChart" => self.found.chart = true,
            "Form" => {
                let fields = self.items(call, 1, "fields");
                self.found.form_fields = self.found.form_fields.max(Some(fields));
            }
            "Html" => {
                if let Some(ExprKind::Str(html) | ExprKind::Raw(html)) =
                    self.arg(call, 0, "html").map(|html| &html.kind)
                {
                    self.html(html);
                }
            }
            name => {
                if let Some(part) = self.parts.and_then(|p| p.get(name)) {
                    self.html(&part.filler.html);
                    let forms = part.presses.iter().filter(|p| !p.button);
                    let fields = forms.map(|p| p.fields.len()).max();
                    self.found.form_fields = self.found.form_fields.max(fields);
                }
            }
        }
    }

    fn table(&mut self, columns: usize) {
        self.found.table_columns = self.found.table_columns.max(Some(columns));
    }

    /// The argument at `place`, or the one written with its name, behind any reference.
    fn arg(&self, call: &'a Call, place: usize, name: &str) -> Option<&'a Expr> {
        let named = || call.named.iter().find(|n| n.name == name);
        let mut expr = call.pos.get(place).or_else(|| Some(&named()?.value))?;
        for _ in 0..=self.by_name.len() {
            match &expr.kind {
                ExprKind::Ref(target) => expr = self.by_name.get(target.as_str())?,
                _ => return Some(expr),
            }
        }
        None
    }

    fn items(&self, call: &'a Call, place: usize, name: &str) -> usize {
        match self.arg(call, place, name).map(|list| &list.kind) {
            Some(ExprKind::List(items)) => items.len(),
            _ => 0,
        }
    }

    /// Counts `<table>` by the most cells in one row, and `<ul>` and `<ol>` as a list. The block
    /// passed the cleaner, so it has no script and its tags are whole.
    fn html(&mut self, html: &str) {
        // Cells in the present row, one entry per open table.
        let mut open_tables: Vec<usize> = Vec::new();
        for tag in tags(html) {
            match tag.as_str() {
                "ul" | "ol" => self.found.list = true,
                "table" => {
                    open_tables.push(0);
                    self.table(0);
                }
                "/table" => {
                    open_tables.pop();
                }
                "tr" => {
                    if let Some(cells) = open_tables.last_mut() {
                        *cells = 0;
                    }
                }
                "td" | "th" => {
                    if let Some(cells) = open_tables.last_mut() {
                        *cells += 1;
                        let cells = *cells;
                        self.table(cells);
                    }
                }
                _ => {}
            }
        }
    }
}

/// The names of the tags in an HTML fragment, in order and in small letters, a closing one with
/// its slash. Comments, styles and attribute values hold none.
fn tags(html: &str) -> Vec<String> {
    let html = html.to_ascii_lowercase();
    let mut names = Vec::new();
    let mut rest = html.as_str();
    while let Some(at) = rest.find('<') {
        rest = &rest[at + 1..];
        if let Some(comment) = rest.strip_prefix("!--") {
            rest = comment.split_once("-->").map_or("", |(_, after)| after);
            continue;
        }
        let end = rest
            .find(|c: char| !c.is_ascii_alphanumeric() && c != '/')
            .unwrap_or(rest.len());
        let name = rest[..end].to_string();
        // A lone `<` in the text opens no tag.
        if !name.starts_with(|c: char| c.is_ascii_alphabetic() || c == '/') {
            continue;
        }
        rest = after_tag(&rest[end..]);
        if name == "style" {
            rest = rest.split_once("</style").map_or("", |(_, after)| after);
        }
        let name = match name.strip_suffix('/') {
            Some(name) if !name.is_empty() => name.to_string(),
            _ => name,
        };
        names.push(name);
    }
    names
}

/// What follows the `>` that ends a tag, looking past quoted attribute values.
fn after_tag(attributes: &str) -> &str {
    let mut quote = None;
    for (at, c) in attributes.char_indices() {
        match (quote, c) {
            (None, '>') => return &attributes[at + 1..],
            (None, '"' | '\'') => quote = Some(c),
            (Some(open), _) if open == c => quote = None,
            _ => {}
        }
    }
    ""
}

/// A text to compare labels by: the same words or the same data make the same text.
fn shown(label: &Expr) -> String {
    match &label.kind {
        ExprKind::Str(text) | ExprKind::Raw(text) => format!("text {text}"),
        ExprKind::Path { root, parts } => format!("data {}.{}", root.as_str(), parts.join(".")),
        // Anything else is told apart by where it stands.
        _ => format!("at {}:{}", label.line, label.col),
    }
}

#[cfg(test)]
mod tests {
    use super::super::parse;
    use super::*;

    fn found(program: &str) -> Contents {
        contents(&parse(program).unwrap())
    }

    fn said(contents: &Contents, size: &str) -> Option<String> {
        warning(contents, WidgetSize::from_agent(size).unwrap())
    }

    fn table(columns: usize) -> Contents {
        Contents {
            table_columns: Some(columns),
            ..Contents::default()
        }
    }

    fn form(fields: usize) -> Contents {
        Contents {
            form_fields: Some(fields),
            ..Contents::default()
        }
    }

    #[test]
    fn stats_with_when_and_one_label_count_once() {
        let two_colours = r#"
root = Page("T", [red, Stat("Open", data.open, when: data.open <= 5)])
red = Stat("Open", data.open, tone: "danger", when: data.open > 5)
"#;
        assert_eq!(found(two_colours).main_numbers, 1);
        let two_numbers = r#"root = Page("T", [Stat("Open", data.open), Stat("Open", data.open), Stat("Late", data.late, when: data.late > 0)])"#;
        assert_eq!(found(two_numbers).main_numbers, 3);
        let by_name = r#"root = Page("T", [Stat(value: 1, label: "A", when: data.a), Stat("A", 2, when: data.b)])"#;
        assert_eq!(found(by_name).main_numbers, 1);
    }

    #[test]
    fn a_table_in_a_closed_tab_counts() {
        let page = r#"
root = Page("T", [Tabs([Tab("One", [Text("a")]), Tab("Two", [shut])])])
shut = Section("More", [Table(data.rows, cols, actions: [Button("Go", "go")])], collapsed: true)
cols = [Col("A", item.a), last]
last = Col("B", item.b)
unused = List(data.rows, Text("x"))
"#;
        let found = found(page);
        assert_eq!(found.table_columns, Some(2), "a row button is no column");
        assert!(!found.list, "what the page does not show does not count");
    }

    /// AL-R222
    #[test]
    fn only_the_first_screen_of_a_menu_counts() {
        let page = r#"
root = Page("T", [menu])
menu = Nav(screens)
screens = [first, Screen("B", [Table(data.rows, [Col("A", item.a)]), Stat("Late", 2)])]
first = Screen("A", [Stat("Open", 1), List(data.rows, Text("x"))])
"#;
        let want = Contents {
            main_numbers: 1,
            list: true,
            ..Contents::default()
        };
        assert_eq!(found(page), want);
        let named = r#"root = Page("T", [Nav(screens: [Screen("A", [Stat("Open", 1)]), Screen("B", [Form("go", [Input("a", "A")])])])])"#;
        assert_eq!(found(named).form_fields, None);
        assert_eq!(found(named).main_numbers, 1);
    }

    /// AL-R351: a `Filter` is its children, and nothing of a pop-up counts.
    #[test]
    fn pop_ups_do_not_count_for_the_size() {
        let long = r#"Form("add", [Input("a", "A"), Input("b", "B"), Input("c", "C")])"#;
        let found = found(&format!(
            r#"root = Page("T", [Dialog("New", [{long}, Stat("A", 1), Table(data.rows, [Col("A", item.a)])]), Menu([Button("Go", "go")]), Filter("a", [Table(data.rows, [Col("A", item.a), Col("B", item.b)], detail: Detail(item.a, [{long}, Stat("B", 1)]))])])"#
        ));
        let want = Contents {
            table_columns: Some(2),
            ..Contents::default()
        };
        assert_eq!(found, want);
    }

    #[test]
    fn the_widest_table_and_the_longest_form_count() {
        let page = r#"root = Page("T", [
  Table(data.rows, [Col("A", item.a), Col("B", item.b), Col("C", item.c)]),
  Table(data.rows, [Col("A", item.a)]),
  Form("add", [Input("a", "A"), Input("b", "B")]),
  Form("one", [Input("a", "A")]),
  List(data.rows, Text(item.a)), PieChart(data.rows, "a", "b")])"#;
        assert_eq!(
            found(page),
            Contents {
                main_numbers: 0,
                table_columns: Some(3),
                list: true,
                chart: true,
                form_fields: Some(2),
            }
        );
    }

    #[test]
    fn html_tables_and_lists_count() {
        let html = |inner: &str| found(&format!("root = Page(\"T\", [Html(\"\"\"{inner}\"\"\")])"));
        let two_rows = html("<table class=\"a>b\"><tr><th>1</th></tr><TR><td>1</td><td>2</td><td><table><tr><td>x</td></tr></table></td><td/></tr></table>");
        assert_eq!(two_rows.table_columns, Some(4));
        assert!(!two_rows.list);
        assert!(html("<ul><li>a</li></ul>").list);
        assert!(html("<ol><li>a</li></ol>").list);
        let nothing =
            html("<style>table > td { color: red }</style><!-- <table><ul> --><p title=\"<ul>\">1 < 2 <3</p>");
        assert_eq!(nothing, Contents::default());
    }

    #[test]
    fn each_reason_names_the_size_that_fits() {
        for (contents, size, want) in [
            (
                table(6),
                "2x1",
                "A table with 6 columns does not fit 2x1. Use 4x2, or show at most 3 columns.",
            ),
            (
                table(6),
                "l",
                "A table with 6 columns does not fit 2x2. Use 4x2, or show at most 3 columns.",
            ),
            (
                table(1),
                "1x1",
                "A table with 1 column does not fit 1x1. Use 2x2, or show one number.",
            ),
            (
                table(11),
                "4x2",
                "A table with 11 columns does not fit 4x2. Show at most 8 columns.",
            ),
            (
                table(11),
                "2x1",
                "A table with 11 columns does not fit 2x1. Use 4x2, and show at most 8 columns.",
            ),
            (
                form(5),
                "2x1",
                "A form with 5 fields does not fit 2x1. Use 2x2.",
            ),
            (
                form(1),
                "1x1",
                "A form with 1 field does not fit 1x1. Use 2x1, or show one number.",
            ),
            (
                Contents {
                    list: true,
                    main_numbers: 3,
                    ..Contents::default()
                },
                "1x1",
                "A list and 3 main numbers do not fit 1x1. Use 2x2, or show one number.",
            ),
            (
                Contents {
                    chart: true,
                    main_numbers: 1,
                    ..Contents::default()
                },
                "s",
                "A chart does not fit 1x1. Use 2x1, or show one number.",
            ),
            (
                Contents {
                    form_fields: Some(3),
                    list: true,
                    ..table(4)
                },
                "2x1",
                "A table with 4 columns and a form with 3 fields do not fit 2x1. Use 4x2.",
            ),
            (
                Contents {
                    form_fields: Some(3),
                    list: true,
                    chart: true,
                    main_numbers: 2,
                    ..table(4)
                },
                "1x1",
                "A table with 4 columns, a list, a chart, a form with 3 fields and 2 main numbers do not fit 1x1. Use 4x2, or show one number.",
            ),
        ] {
            assert_eq!(said(&contents, size).as_deref(), Some(want));
        }
    }

    #[test]
    fn a_page_that_fits_brings_no_warning() {
        let list_and_table = Contents {
            list: true,
            main_numbers: 4,
            chart: true,
            form_fields: Some(2),
            table_columns: Some(3),
        };
        for size in ["2x1", "2x2", "4x2", "4x3"] {
            assert_eq!(said(&list_and_table, size), None, "{size}");
        }
        assert_eq!(said(&table(8), "4x2"), None);
        assert_eq!(said(&form(9), "2x2"), None);
        let one_number = Contents {
            main_numbers: 1,
            ..Contents::default()
        };
        assert_eq!(said(&one_number, "1x1"), None);
        assert_eq!(said(&Contents::default(), "1x1"), None);
    }
}
