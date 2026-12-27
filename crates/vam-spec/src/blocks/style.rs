//! The style a page needs: the host CSS, cut down to the pieces its program uses (AL-R100 to R103).
//!
//! A rule of `blocks.css` stays when the pieces of the program can bring every class it names. So
//! the style depends on the program alone, never on the data: the app rebuilds an open page when
//! its CSS changes, and a press only changes the data.

use super::model::{Call, Expr, ExprKind, Program};
use super::render::HOST_CSS;
use std::collections::{HashMap, HashSet};
use std::sync::OnceLock;

/// Every class of the host templates starts with this.
const PREFIX: &str = "vam-b-";

/// The classes every page can have: the page frame of `page.html`, `sub.html`, `updated.html`.
pub(super) const SHARED: &[&str] = &["page", "head", "title", "sub", "updated"];

const GAPS: &[&str] = &["gap-small", "gap-medium", "gap-large"];
const EMPTY: &[&str] = &["empty"];
const TABS: &[&str] = &["t1", "t2", "t3", "t4", "t5", "t6", "t7", "t8"];
const CHART: &[&str] = &[
    "chart",
    "legend",
    "legend-item",
    "key",
    "note",
    "empty",
    "s0",
    "s1",
    "s2",
    "s3",
    "s4",
    "s5",
];
const AXES: &[&str] = &["axis", "axisline", "grid-line"];
const FIELD: &[&str] = &["field", "label"];
/// A button, its question ("Are you sure?") and the line for an error.
const SUBMIT: &[&str] = &[
    "message",
    "btn",
    "cancel",
    "confirm",
    "confirm-text",
    "confirm-buttons",
];

/// The classes a piece can bring, without the prefix. `None` for a name the catalog doesn't have.
pub(super) fn classes(piece: &str) -> Option<Vec<&'static [&'static str]>> {
    let own: &[&[&str]] = match piece {
        "Page" => &[],
        "Section" => &[&["section", "section-title", "section-body", "sub"]],
        "Row" => &[
            &[
                "row",
                "inline",
                "al-start",
                "al-center",
                "al-end",
                "al-between",
            ],
            GAPS,
        ],
        "Column" => &[&["column"], GAPS],
        "Grid" => &[
            &["grid", "allstat", "cols-1", "cols-2", "cols-3", "cols-4"],
            GAPS,
        ],
        "Tabs" | "Tab" => &[
            &["tabs", "tabradio", "tablist", "tablabel", "tabpanel"],
            TABS,
        ],
        "Heading" => &[&["heading"]],
        "Text" => &[&["text", "size-small", "size-large"]],
        "Stat" => &[&["stat", "stat-label", "stat-value", "delta", "hint"]],
        "Badge" => &[&["badge"]],
        "Progress" => &[&["progress", "plabel", "meter"]],
        "KeyValue" => &[&["kv", "k", "v"]],
        "Image" => &[&["image", "size-small", "size-large"]],
        "Link" => &[&["link", "link-off"]],
        "Table" | "Col" => &[
            &[
                "tablewrap",
                "scroll",
                "actions",
                "search",
                "more",
                "al-start",
                "al-center",
                "al-end",
            ],
            EMPTY,
        ],
        "List" => &[&["listwrap", "list", "item", "more"], EMPTY],
        "BarChart" => &[CHART, AXES, &["bar"]],
        "LineChart" => &[CHART, AXES, &["line", "area", "dot"]],
        "PieChart" => &[CHART, &["pie", "slice"]],
        "Form" => &[&["form", "formactions"], SUBMIT],
        "Button" => &[&["bform"], SUBMIT],
        "Input" | "Number" | "Date" | "Select" => &[FIELD],
        "Toggle" => &[FIELD, &["toggle"]],
        "Html" => &[&["html"]],
        _ => return None,
    };
    Some(own.to_vec())
}

/// What the program can reach from `root`: hidden pieces, closed tabs and empty lists count too.
#[derive(Default)]
pub(super) struct Reached<'a> {
    pub(super) calls: Vec<&'a Call>,
    stmts: HashMap<&'a str, &'a Expr>,
    seen: HashSet<&'a str>,
}

impl<'a> Reached<'a> {
    pub(super) fn of(program: &'a Program) -> Self {
        let mut r = Reached::default();
        for s in &program.stmts {
            r.stmts.insert(s.name.as_str(), &s.expr);
        }
        if let Some(root) = r.stmts.get("root").copied() {
            r.walk(root);
        }
        r
    }

    fn walk(&mut self, e: &'a Expr) {
        match &e.kind {
            ExprKind::Ref(name) => {
                if self.seen.insert(name) {
                    if let Some(next) = self.stmts.get(name.as_str()).copied() {
                        self.walk(next);
                    }
                }
            }
            ExprKind::Comp(call) => {
                self.calls.push(call);
                call.pos.iter().for_each(|x| self.walk(x));
                call.named.iter().for_each(|n| self.walk(&n.value));
            }
            ExprKind::List(items) => items.iter().for_each(|x| self.walk(x)),
            ExprKind::Map(entries) => entries.iter().for_each(|m| self.walk(&m.value)),
            _ => {}
        }
    }

    /// The text of a piece's first argument, or of the one named `name`.
    pub(super) fn text(&self, call: &'a Call, name: &str) -> Option<&'a str> {
        let named = call.named.iter().find(|n| n.name == name);
        let mut e = named.map(|n| &n.value).or_else(|| call.pos.first())?;
        for _ in 0..64 {
            match &e.kind {
                ExprKind::Ref(next) => e = self.stmts.get(next.as_str()).copied()?,
                ExprKind::Str(s) | ExprKind::Raw(s) => return Some(s),
                _ => return None,
            }
        }
        None
    }
}

/// The part of [`HOST_CSS`] that `program` can use, in the file's order.
pub(super) fn style_of(program: &Program) -> String {
    let reached = Reached::of(program);
    let mut allowed: HashSet<&str> = SHARED.iter().copied().collect();
    for call in &reached.calls {
        // An `Html` block may use the look of any piece by its class or tone (AL-R103).
        let borrows = call.name == "Html"
            && reached.text(call, "html").is_some_and(|html| {
                let low = html.to_ascii_lowercase();
                low.contains(PREFIX) || low.contains("data-tone")
            });
        let own = classes(&call.name).filter(|_| !borrows);
        let Some(own) = own else {
            return HOST_CSS.to_string();
        };
        allowed.extend(own.into_iter().flatten());
        if call.named.iter().any(|n| n.name == "span") {
            allowed.extend(["span-1", "span-2", "span-3", "span-4"]);
        }
    }
    static SHEET: OnceLock<Vec<Rule>> = OnceLock::new();
    let mut out = String::new();
    write(SHEET.get_or_init(|| parse(HOST_CSS)), &allowed, &mut out);
    out
}

/// A rule of the host CSS.
enum Rule {
    /// `selectors { body }`, each selector with the classes it names.
    Style {
        selectors: Vec<(String, Vec<String>)>,
        body: String,
    },
    /// `@media` or `@container`, with the rules inside.
    Group { head: String, rules: Vec<Rule> },
}

const PRINT: &str = "@media print";

fn write(rules: &[Rule], allowed: &HashSet<&str>, out: &mut String) {
    for rule in rules {
        match rule {
            Rule::Style { selectors, body } => {
                let kept: Vec<&str> = selectors
                    .iter()
                    .filter(|(_, names)| names.iter().all(|n| allowed.contains(n.as_str())))
                    .map(|(text, _)| text.as_str())
                    .collect();
                if !kept.is_empty() {
                    out.push_str(&format!("{} {{{body}}}\n", kept.join(", ")));
                }
            }
            Rule::Group { head, rules } => {
                let mut inner = String::new();
                if head == PRINT {
                    // What paper leaves out is one rule for every page, not the look of a piece.
                    write_all(rules, &mut inner);
                } else {
                    write(rules, allowed, &mut inner);
                }
                if !inner.is_empty() {
                    out.push_str(&format!("{head} {{\n{inner}}}\n"));
                }
            }
        }
    }
}

fn write_all(rules: &[Rule], out: &mut String) {
    for rule in rules {
        if let Rule::Style { selectors, body } = rule {
            let texts: Vec<&str> = selectors.iter().map(|(text, _)| text.as_str()).collect();
            out.push_str(&format!("{} {{{body}}}\n", texts.join(", ")));
        }
    }
}

/// Reads the host CSS, a file of ours: no braces in strings, and at-rules only as groups.
fn parse(css: &str) -> Vec<Rule> {
    super::render::split_rules(css)
        .iter()
        .filter_map(|text| {
            let (head, rest) = text.split_once('{')?;
            let head = head.trim();
            let body = &rest[..rest.rfind('}')?];
            Some(if head.starts_with('@') {
                Rule::Group {
                    head: head.to_string(),
                    rules: parse(body),
                }
            } else {
                Rule::Style {
                    selectors: selectors(head),
                    body: body.to_string(),
                }
            })
        })
        .collect()
}

/// The selectors of a list, split at the commas outside brackets, with their class names.
fn selectors(head: &str) -> Vec<(String, Vec<String>)> {
    let mut parts = vec![String::new()];
    let mut depth = 0i32;
    for c in head.chars() {
        match c {
            '(' | '[' => depth += 1,
            ')' | ']' => depth -= 1,
            _ => {}
        }
        if c == ',' && depth == 0 {
            parts.push(String::new());
        } else if let Some(last) = parts.last_mut() {
            last.push(c);
        }
    }
    parts
        .into_iter()
        .map(|text| {
            // A class inside `:not(...)` is one the element lacks, so it asks for no piece.
            let asked = text
                .split(":not(")
                .enumerate()
                .map(|(i, s)| {
                    if i == 0 {
                        s
                    } else {
                        s.split_once(')').map_or("", |x| x.1)
                    }
                })
                .collect::<Vec<_>>();
            let names = asked
                .iter()
                .flat_map(|s| s.split(PREFIX).skip(1))
                .map(|s| {
                    s.chars()
                        .take_while(|c| c.is_ascii_alphanumeric() || *c == '-')
                        .collect()
                })
                .collect();
            (text.trim().to_string(), names)
        })
        .collect()
}

/// One selector of a style sheet with its rule, for the tests.
#[cfg(test)]
#[derive(Debug, PartialEq)]
pub(super) struct FlatRule {
    head: String,
    selector: String,
    body: String,
    pub(super) classes: Vec<String>,
}

/// Every selector of `css` with its rule, in order.
#[cfg(test)]
pub(super) fn flat(css: &str) -> Vec<FlatRule> {
    fn add(rules: Vec<Rule>, head: &str, out: &mut Vec<FlatRule>) {
        for rule in rules {
            match rule {
                Rule::Style { selectors, body } => {
                    out.extend(selectors.into_iter().map(|(selector, classes)| FlatRule {
                        head: head.to_string(),
                        selector,
                        body: body.clone(),
                        classes,
                    }))
                }
                Rule::Group { head, rules } => add(rules, &head, out),
            }
        }
    }
    let mut out = Vec::new();
    add(parse(css), "", &mut out);
    out
}
