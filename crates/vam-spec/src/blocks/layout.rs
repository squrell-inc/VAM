//! Whether an app wastes the width of the screen (spec `app-look/2-look-and-layout.md`, AL-R262).
//! It reads the program only, so it says the same for any data, and it never refuses.
//!
//! A closed `Section` takes one line until a person opens it, so nothing in it is looked at.

use super::model::{Call, Expr, ExprKind, Program};
use super::Checked;
use std::collections::HashMap;

/// So many boxes under one another make a long column.
const BOXES_IN_A_STACK: usize = 4;
const SIDE_COLUMN: &str = "Grid([Column([...], span: 2), Column([...], span: 1)], cols: 3)";

/// One sentence for each cause, with the place of its first case and the fix. For an app that
/// passed [`super::check`]; empty when the layout is fine.
pub fn warnings(program: &Program) -> Vec<String> {
    warnings_in(program, "page.blocks")
}

/// [`warnings`], for a program in a file with another name.
pub fn warnings_in(program: &Program, file: &str) -> Vec<String> {
    said(program, |line| (file, line))
}

/// [`warnings_in`] for a checked program, whose lines may be of more files than `file`.
pub fn warnings_of(checked: &Checked, file: &str) -> Vec<String> {
    said(&checked.program, |line| checked.origins.place(line, file))
}

fn said<'f>(program: &Program, place: impl Fn(u32) -> (&'f str, u32)) -> Vec<String> {
    let mut reader = Reader {
        by_name: program
            .stmts
            .iter()
            .map(|stmt| (stmt.name.as_str(), &stmt.expr))
            .collect(),
        stack: None,
        form: None,
    };
    if let Some(root) = reader.by_name.get("root").copied() {
        reader.walk(root);
    }
    let stack = reader.stack.map(|(at, what, boxes)| {
        let (file, line) = place(at.line);
        format!(
            "The {what} at {file}:{line}:{} has {boxes} boxes under one another: put the main ones \
             in two thirds of the width and the others beside them, with {SIDE_COLUMN}.",
            at.col
        )
    });
    let form = reader.form.map(|at| {
        let (file, line) = place(at.line);
        format!(
            "The Form at {file}:{line}:{} stands before the Table or List that people come for: \
             put that first and the form beside it, with {SIDE_COLUMN}, or in a Dialog.",
            at.col
        )
    });
    stack.into_iter().chain(form).collect()
}

struct Reader<'a> {
    by_name: HashMap<&'a str, &'a Expr>,
    /// The first long stack: its place, its piece and its boxes.
    stack: Option<(&'a Expr, &'a str, usize)>,
    /// The first form that stands before a list.
    form: Option<&'a Expr>,
}

impl<'a> Reader<'a> {
    /// Looks at every stack, the outer one first. The check refuses a program that refers to
    /// itself, so following names ends.
    fn walk(&mut self, expr: &'a Expr) {
        let expr = self.behind(expr);
        match &expr.kind {
            ExprKind::List(items) => items.iter().for_each(|item| self.walk(item)),
            ExprKind::Comp(call) if self.is_closed(call) => {}
            // A pop-up is as narrow as it is, and nothing of it stands in the page (AL-R351).
            ExprKind::Comp(call) if matches!(call.name.as_str(), "Dialog" | "Detail" | "Menu") => {}
            ExprKind::Comp(call) => {
                if matches!(
                    call.name.as_str(),
                    "Page" | "Screen" | "Tab" | "Section" | "Card" | "Column" | "Filter"
                ) {
                    self.look_at(expr, call);
                }
                let named = call.named.iter().map(|n| &n.value);
                call.pos.iter().chain(named).for_each(|arg| self.walk(arg));
            }
            _ => {}
        }
    }

    fn look_at(&mut self, at: &'a Expr, call: &'a Call) {
        if self.stack.is_none() {
            let boxes = self.boxes(call);
            if boxes >= BOXES_IN_A_STACK {
                self.stack = Some((at, &call.name, boxes));
            }
        }
        if self.form.is_none() {
            let mut parts = Vec::new();
            self.forms_and_lists(call, &mut parts);
            let is_form = |part: &Expr| matches!(&part.kind, ExprKind::Comp(c) if c.name == "Form");
            let has_list = parts.iter().any(|part| !is_form(part));
            self.form = parts.first().copied().filter(|p| has_list && is_form(p));
        }
    }

    /// The boxes that stand under one another in a stack.
    fn boxes(&self, stack: &'a Call) -> usize {
        self.children(stack)
            .iter()
            .map(|child| match &self.behind(child).kind {
                ExprKind::Comp(call) if self.is_closed(call) => 0,
                ExprKind::Comp(call) => match call.name.as_str() {
                    "Column" | "Filter" => self.boxes(call),
                    "Section" | "Card" | "Table" | "List" | "Form" | "BarChart" | "LineChart"
                    | "PieChart" => 1,
                    // Its parts stand side by side, or only one of them shows.
                    "Row" | "Grid" | "Tabs" => 1,
                    _ => 0,
                },
                _ => 0,
            })
            .sum()
    }

    /// The forms and lists of a stack in reading order, also those in its open sections and cards.
    fn forms_and_lists(&self, stack: &'a Call, found: &mut Vec<&'a Expr>) {
        for child in self.children(stack) {
            let child = self.behind(child);
            match &child.kind {
                ExprKind::Comp(call) if self.is_closed(call) => {}
                ExprKind::Comp(call) => match call.name.as_str() {
                    "Form" | "Table" | "List" => found.push(child),
                    "Section" | "Card" | "Column" | "Filter" => self.forms_and_lists(call, found),
                    _ => {}
                },
                _ => {}
            }
        }
    }

    fn children(&self, call: &'a Call) -> &'a [Expr] {
        // `Page`, `Section`, `Screen` and `Tab` have their name first, and `Filter` its field.
        let place = usize::from(!matches!(call.name.as_str(), "Column" | "Card"));
        let children = call.pos.get(place).or_else(|| named(call, "children"));
        match children.map(|list| &self.behind(list).kind) {
            Some(ExprKind::List(items)) => items,
            _ => &[],
        }
    }

    fn is_closed(&self, call: &'a Call) -> bool {
        call.name == "Section"
            && named(call, "collapsed")
                .is_some_and(|value| self.behind(value).kind == ExprKind::Bool(true))
    }

    /// What a name stands for, or the expression itself.
    fn behind(&self, mut expr: &'a Expr) -> &'a Expr {
        for _ in 0..=self.by_name.len() {
            match &expr.kind {
                ExprKind::Ref(name) => match self.by_name.get(name.as_str()) {
                    Some(target) => expr = target,
                    None => break,
                },
                _ => break,
            }
        }
        expr
    }
}

fn named<'a>(call: &'a Call, name: &str) -> Option<&'a Expr> {
    let found = call.named.iter().find(|n| n.name == name);
    found.map(|n| &n.value)
}

#[cfg(test)]
mod tests {
    use super::super::{check, CheckOptions, Kind};
    use super::*;
    use serde_json::json;

    /// What a program that passes the check brings.
    #[track_caller]
    fn said(program: &str) -> Vec<String> {
        let manifest = json!({ "format": "blocks/1",
            "actions": { "add": { "input": { "a": { "type": "string" } } } } });
        let data = json!({ "on": true, "rows": [{ "a": "x", "n": 1 }] });
        let opts = CheckOptions::new(Kind::App);
        match check(program, Some(&manifest), Some(&data), &opts) {
            Ok(checked) => warnings(&checked.program),
            Err(failed) => panic!("{}", failed.to_text()),
        }
    }

    /// The parts that the programs below are made of.
    const PARTS: &str = r#"
t = Table(data.rows, [Col("A", item.a)])
l = List(data.rows, Text(item.a))
f = Form("add", [Input("a", "A")])
b = BarChart(data.rows, "a", "n")
p = PieChart(data.rows, "a", "n")
i = LineChart(data.rows, "a", "n")
s = Section("S", [Text("x")])
c = Card([Text("x")])
shut = Section("More", [t, t, t, t, t], collapsed: true)
"#;

    /// How a page with these children starts its stack warning; `None` without one.
    fn stack(children: &str) -> Option<String> {
        let said = said(&format!("root = Page(\"T\", [{children}])\n{PARTS}"));
        let found = said.into_iter().find(|w| w.contains("under one another"));
        found.map(|w| w.split(" under").next().unwrap().to_string())
    }

    /// Whether a page with these children has a form in the way.
    fn form(children: &str) -> bool {
        let said = said(&format!("root = Page(\"T\", [{children}])\n{PARTS}"));
        said.iter().any(|w| w.starts_with("The Form at "))
    }

    /// AL-R262, the first cause.
    #[test]
    fn a_stack_of_four_boxes_warns() {
        let program = format!("root = Page(\"T\", [t, l, s, c])\n{PARTS}");
        assert_eq!(said(&program), ["The Page at page.blocks:1:8 has 4 boxes under one another: put the main ones in two thirds of the width and the others beside them, with Grid([Column([...], span: 2), Column([...], span: 1)], cols: 3)."]);
        assert_eq!(stack("t, l, s"), None, "three are fine");

        // Each kind of box, and what is none.
        let page = |boxes: usize| Some(format!("The Page at page.blocks:1:8 has {boxes} boxes"));
        assert_eq!(stack("t, l, s, c, b, p, i, f"), page(8));
        let none = r#"Text("x"), Heading("x"), Stat("a", 1), Banner("x"), Button("Go", "add"), KeyValue("a", 1), Progress(1), Icon("home"), Avatar("A B"), Badge("x"), Html("""<p>x</p>""")"#;
        assert_eq!(stack(&format!("{none}, t, t, t")), None);
        assert_eq!(stack("t, t, t, shut, shut"), None, "a closed Section");
        let open = "Section(\"S\", [Text(\"x\")], collapsed: false)";
        assert_eq!(stack(&format!("t, t, t, {open}")), page(4));

        // Parts side by side are one, and a Column inside is its own boxes.
        let grid = "Grid([t, t, t, t, t])";
        assert_eq!(
            stack(&format!("{grid}, Row([t, t]), Tabs([Tab(\"A\", [t])])")),
            None
        );
        assert_eq!(stack(&format!("{grid}, Row([t, t]), t, t")), page(4));
        assert_eq!(stack("Column([t, Column([t, t])]), t"), page(4));
        assert_eq!(stack("Column([t, t]), Text(\"x\"), t"), None);
        // A box with `when` counts, because the check doesn't know the data.
        let sometimes = "Section(\"S\", [Text(\"x\")], when: data.on)";
        assert_eq!(stack(&format!("t, t, t, {sometimes}")), page(4));
    }

    #[test]
    fn a_stack_is_found_in_every_piece_that_stacks() {
        let at =
            |what: &str, col: usize| Some(format!("The {what} at page.blocks:1:{col} has 4 boxes"));
        assert_eq!(stack(r#"Section("S", [t, t, t, t])"#), at("Section", 19));
        assert_eq!(stack("Card([t, t, t, t])"), at("Card", 19));
        assert_eq!(
            stack(r#"Tabs([Tab("A", [t]), Tab("B", [t, t, t, t])])"#),
            at("Tab", 40)
        );
        assert_eq!(
            stack("Grid([Column([t]), Column([t, t, t, t])])"),
            at("Column", 38)
        );
        assert_eq!(stack("Row([Column([t, t, t, t]), t])"), at("Column", 24));
        // The outer one is the first, whatever its order in the file, and a closed Section is not
        // looked into.
        assert_eq!(
            stack("s, s, s, Section(\"S\", [t, t, t, t])"),
            at("Page", 8)
        );
        let closed = r#"Section("S", [Column([t, t, t, t])], collapsed: true)"#;
        assert_eq!(stack(closed), None);
        let screens = r#"
other = Screen("B", rows)
rows = [t, t, t, t]
root = Page("T", [Nav(screens: [Screen("A", [t]), other])])
"#;
        let said = said(&format!("{screens}{PARTS}"));
        assert_eq!(said.len(), 1, "{said:?}");
        assert!(said[0].starts_with("The Screen at page.blocks:2:9 has 4 boxes"));
    }

    /// AL-R351: nothing of a pop-up stands in the page.
    #[test]
    fn a_form_in_a_dialog_brings_no_warning() {
        for fine in [
            "Dialog(\"New\", [f, t]), t",
            "Dialog(\"New\", [Section(\"S\", [f, t])]), t",
            "Table(data.rows, [Col(\"A\", item.a)], detail: Detail(item.a, [Section(\"S\", [f])])), t",
        ] {
            assert!(!form(fine), "{fine}");
        }
        let long = "Dialog(\"New\", [t, t, t, t]), Dialog(\"B\", [Column([t, t, t, t])])";
        assert_eq!(stack(long), None);
        assert_eq!(
            stack(&format!("{long}, Menu([Button(\"Go\", \"add\")]), t, t, t")),
            None
        );
    }

    /// AL-R262, the second cause.
    #[test]
    fn a_form_before_its_list_warns() {
        let program = format!("root = Page(\"T\", [f, t])\n{PARTS}");
        assert_eq!(said(&program), ["The Form at page.blocks:5:5 stands before the Table or List that people come for: put that first and the form beside it, with Grid([Column([...], span: 2), Column([...], span: 1)], cols: 3), or in a Dialog."]);
        for warns in [
            "f, l",
            "Text(\"x\"), Section(\"New\", [Text(\"x\"), f]), b, Card([l])",
            "Card([Section(\"New\", [f])]), Section(\"All\", [t])",
            "Section(\"All\", [f, t])",
            "Column([f]), t",
            "f, t, f",
            "Grid([Column([f, t]), l])",
            "Tabs([Tab(\"A\", [f, t])])",
        ] {
            assert!(form(warns), "{warns}");
        }
        for fine in [
            "t, f",
            "Section(\"All\", [t, f]), t",
            "f, b",
            "f",
            "Section(\"New\", [f], collapsed: true), t",
            "Section(\"New\", [Column([f, t])], collapsed: true)",
            "Grid([f, t])",
            "Row([f, t])",
            "Grid([Column([t], span: 2), Column([f])], cols: 3), t",
            "Tabs([Tab(\"New\", [f]), Tab(\"All\", [t])])",
        ] {
            assert!(!form(fine), "{fine}");
        }
        // A Filter is its children.
        assert!(form("f, Filter(\"a\", [t])") && form("Filter(\"a\", [f, t])"));
        assert_eq!(
            stack("Filter(\"a\", [t, t]), t, t").unwrap(),
            "The Page at page.blocks:1:8 has 4 boxes"
        );
        // One sentence for each cause, the stack first.
        let both = said(&format!("root = Page(\"T\", [f, t, f, t, l])\n{PARTS}"));
        assert_eq!(both.len(), 2, "{both:?}");
        assert!(both[0].starts_with("The Page") && both[1].starts_with("The Form"));
    }
}
