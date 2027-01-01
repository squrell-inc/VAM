//! The style a page needs: the host CSS, cut down to the pieces its program uses (AL-R100 to R103).
//!
//! A rule of `blocks.css` stays when the pieces of the program can bring every class it names. So
//! the style depends on the program alone, never on the data: the app rebuilds an open page when
//! its CSS changes, and a press only changes the data. Helpers that no rule reads and movement that
//! no rule plays stay behind too, and the cleaner prints what is left without spaces (AL-R204).

use super::model::{Call, Expr, ExprKind, Program};
use super::parts::Parts;
use super::render::HOST_CSS;
use super::Kind;
use crate::app_files::design::{CLASS, EFFECTS, USE_CLASS};
use std::collections::{HashMap, HashSet};
use std::sync::OnceLock;
use vam_page::Motion;

/// Every class of the host templates starts with this.
const PREFIX: &str = "vam-b-";

/// The classes every page can have: the page frame of `page.html`, `sub.html`, `updated.html`.
pub(super) const SHARED: &[&str] = &["page", "head", "title", "sub", "updated"];

/// The classes that only the moves of an app with screens have.
const MOVES: &[&str] = &["go", "goback", "pages", "pageof"];
const GAPS: &[&str] = &["gap-small", "gap-medium", "gap-large"];
const EMPTY: &[&str] = &["empty"];
const TABS: &[&str] = &["t1", "t2", "t3", "t4", "t5", "t6", "t7", "t8"];
const CHART: &[&str] = &["chart", "legend", "legend-item", "key", "note", "empty"];
/// The width of a chart with axes, and its labels.
const DRAWN: &[&str] = &["w320", "w720", "x", "y", "odd"];
/// The six series colours, for charts and `Avatar`.
const SERIES: &[&str] = &["s0", "s1", "s2", "s3", "s4", "s5"];
const COLS: &[&str] = &["cols-1", "cols-2", "cols-3", "cols-4"];
const ICON: &[&str] = &["icon"];
/// The value card under the mouse.
const TIP: &[&str] = &["at", "tip"];
/// The classes that only a value card and what it lights up have.
const CARD: &[&str] = &["at", "tip", "hit", "guide", "wedge"];
const AXES: &[&str] = &["axis", "axisline", "grid-line"];
const BOX: &[&str] = &["box-head", "box-title", "box-body"];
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

/// The classes of a use of an HTML part, which is no piece of the catalog.
pub(super) const PART: &[&str] = &["part", "bform"];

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
                "fix",
                "beside",
            ],
            GAPS,
        ],
        "Column" => &[&["column"], GAPS],
        "Grid" => &[&["grid", "allstat", "wide"], COLS, GAPS],
        "Tabs" | "Tab" => &[
            &["tabs", "tabradio", "tablist", "tablabel", "tabpanel"],
            TABS,
        ],
        "Nav" | "Screen" => &[
            ICON,
            &[
                "shell",
                "nav",
                "navlist",
                "navitem",
                "navname",
                "navrest",
                "navmore",
                "morelist",
                "letter",
                "btn",
                "screens",
                "screen",
                "screen-head",
                "screen-title",
            ],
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
        "BarChart" => &[CHART, SERIES, AXES, DRAWN, TIP, &["bar", "hit"]],
        "LineChart" => &[
            CHART,
            SERIES,
            AXES,
            DRAWN,
            TIP,
            &["line", "area", "dot", "hit", "guide"],
        ],
        "PieChart" => &[CHART, SERIES, TIP, &["pie", "slice", "wedge"]],
        "Form" => &[&["form", "formactions"], SUBMIT],
        "Button" => &[&["bform"], SUBMIT],
        "Go" => &[&["bform", "go", "btn", "message"]],
        "Back" => &[&["bform", "goback", "btn", "message", "quiet"]],
        "Pages" => &[&["pages", "pageof", "bform", "btn", "message", "quiet"]],
        "Ask" => &[&["bform", "btn"]],
        "Input" | "Number" | "Date" | "Select" => &[FIELD],
        "Toggle" => &[FIELD, &["toggle"]],
        "Html" => &[&["html"]],
        "Card" => &[&["card", "card-head", "card-body", "section-title"]],
        "Icon" => &[ICON, &["size-small", "size-large"]],
        "Avatar" => &[&["avatar", "initials", "said"], SERIES],
        "Dialog" => &[BOX, &["dialog", "opens", "bform", "btn", "quiet"]],
        "Detail" => &[BOX, &["detail", "opener", "btn", "quiet"]],
        "Menu" => &[&["menu", "opens", "bform", "btn", "quiet"]],
        "Filter" => &[&["filter", "filterbar", "pick"], EMPTY],
        "Banner" => &[ICON, &["banner", "banner-title", "banner-text"]],
        _ => return None,
    };
    Some(own.to_vec())
}

/// The classes that only an option of a piece brings, so a page without the option leaves out
/// their rules.
pub(super) fn option_classes(piece: &str, option: &str) -> &'static [&'static str] {
    match (piece, option) {
        (_, "span") => &["span-1", "span-2", "span-3", "span-4"],
        (_, "icon") => ICON,
        (_, "count") => &["count"],
        // Those of a Table are buttons in its rows.
        ("Table", "actions") => &[],
        (_, "actions") => &["top", "acts"],
        ("Stat", "trend") => &["trend"],
        ("Button" | "Go", "quiet") => &["quiet"],
        ("List", "cols") => &["lgrid", "cols-1", "cols-2", "cols-3", "cols-4"],
        _ => &[],
    }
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
        self.value_text(named.map(|n| &n.value).or_else(|| call.pos.first())?)
    }

    /// What the statement `name` says, when `root` leads to one.
    pub(super) fn statement(&self, name: &str) -> Option<&'a Expr> {
        self.stmts.get(name).copied()
    }

    /// The text that `e` is, also through statements.
    pub(super) fn value_text(&self, mut e: &'a Expr) -> Option<&'a str> {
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

/// The house names and the effects, sent only when used (full-apps FA-R337, FA-R341).
pub(super) const HOUSE_CSS: &str = include_str!("../../../../spec/page/blocks/house.css");

/// The effects that the pieces and parts of `program` use.
pub(super) fn effects_of(program: &Program, parts: &Parts) -> Vec<&'static str> {
    let reached = Reached::of(program);
    let classes = reached.calls.iter().flat_map(|call| {
        call.named
            .iter()
            .filter(|n| n.name == CLASS || n.name == USE_CLASS)
            .filter_map(|n| reached.value_text(&n.value))
    });
    let classes: Vec<&str> = classes.flat_map(str::split_whitespace).collect();
    let filled: Vec<&str> = parts_of(&reached, parts).collect();
    EFFECTS
        .into_iter()
        .filter(|fx| classes.contains(fx) || filled.iter().any(|html| html.contains(fx)))
        .collect()
}

/// The HTML of each part that the program uses.
fn parts_of<'p>(reached: &Reached<'p>, parts: &'p Parts) -> impl Iterator<Item = &'p str> {
    let names: HashSet<&str> = reached.calls.iter().map(|c| c.name.as_str()).collect();
    let used = names.into_iter().filter_map(|name| parts.get(name));
    used.map(|part| part.filler.html.as_str())
}

/// The rules of [`HOUSE_CSS`] for this page.
fn house_rules(programs: &[&Program], parts: &Parts, wears: Wears) -> Vec<Rule> {
    static SHEET: OnceLock<Vec<Rule>> = OnceLock::new();
    let names = wears.house_names
        || programs
            .iter()
            .any(|p| parts_of(&Reached::of(p), parts).any(|html| html.contains(HOUSE_PREFIX)));
    // Every effect moves something, so a company that asks for less gets none (FA-R342).
    let effects: HashSet<&str> = match wears.motion {
        Motion::Full => programs.iter().flat_map(|p| effects_of(p, parts)).collect(),
        Motion::Calm | Motion::Still => HashSet::new(),
    };
    if !names && !wears.design && effects.is_empty() {
        return Vec::new();
    }
    let may = |selector: &Selector| match EFFECTS.iter().find(|fx| selector.text.contains(*fx)) {
        Some(fx) => effects.contains(*fx),
        None if FIXED.iter().any(|f| selector.text.starts_with(f)) => wears.design,
        None => names,
    };
    let mut kept = keep(SHEET.get_or_init(|| parse(HOUSE_CSS)), &may);
    kept.retain(|rule| !matches!(rule, Rule::Group { rules, .. } if rules.is_empty()));
    kept
}

/// How the rules of the fixed look start: the question and what holds it, VAM's messages and marks.
const FIXED: [&str; 5] = [
    ".vam-b-confirm",
    ":where(:has(.vam-b-confirm:",
    "[data-vam-message]",
    ".vam-b-more",
    ".vam-b-updated",
];

/// What a page wears beside VAM's pieces.
#[derive(Debug, Clone, Copy)]
pub(super) struct Wears {
    /// The app's design reads a house name (FA-R337).
    pub(super) house_names: bool,
    /// The page has a design, so what is VAM's own has a fixed look (FA-R334).
    pub(super) design: bool,
    pub(super) motion: Motion,
}

/// How every house name starts.
pub(super) const HOUSE_PREFIX: &str = "--h-";

/// The part of [`HOST_CSS`] that `program` can use, in the file's order, and what it needs of
/// [`HOUSE_CSS`]. With several programs, the screens of one app, what any of them can use
/// (full-apps FA-R267).
pub(super) fn style_of(programs: &[&Program], kind: Kind, parts: &Parts, wears: Wears) -> String {
    static SHEET: OnceLock<Vec<Rule>> = OnceLock::new();
    let sheet = SHEET.get_or_init(|| parse(HOST_CSS));
    // `None` for all classes, as soon as one program borrows a look.
    let allowed = programs.iter().try_fold(HashSet::new(), |mut all, p| {
        all.extend(allowed(p, parts)?);
        Some(all)
    });
    let calls: Vec<&Call> = programs.iter().flat_map(|p| Reached::of(p).calls).collect();
    // A page that borrows a look gets the whole style, but the value cards and the sizes of a
    // drawing are only for a chart, so their rules come with a chart alone (FA-R305).
    let charted = calls.iter().any(|c| c.name.ends_with("Chart"));
    // The same for moves and an app with screens, so other pages keep their style (FA-R243).
    let screens = programs.iter().any(|p| screened(p));
    // And for the box of an HTML part, which other pages don't have.
    let parted = calls.iter().any(|c| parts.get(&c.name).is_some());
    let may = |selector: &Selector| {
        let moving = selector.classes.iter().any(|c| MOVES.contains(&c.as_str()));
        let launch = kind == Kind::App || !selector.text.contains(LAUNCH);
        let card = selector.text.starts_with(".vam-b-chart:has")
            || selector
                .classes
                .iter()
                .any(|c| CARD.contains(&c.as_str()) || DRAWN.contains(&c.as_str()));
        launch
            && (parted || !selector.classes.iter().any(|c| c == "part"))
            && (charted || !card)
            && (screens || !moving)
            && allowed
                .as_ref()
                .is_none_or(|a| selector.classes.iter().all(|c| a.contains(c.as_str())))
    };
    let mut kept = keep(sheet, &may);
    // Before the helpers are dropped, as these read some.
    kept.extend(house_rules(programs, parts, wears));
    drop_unread(&mut kept);
    let mut out = String::new();
    write(&kept, &mut out);
    out
}

/// The classes the pieces of `program` can bring. `None` for all of them.
fn allowed(program: &Program, parts: &Parts) -> Option<HashSet<&'static str>> {
    let reached = Reached::of(program);
    let mut allowed: HashSet<&str> = SHARED.iter().copied().collect();
    for call in &reached.calls {
        // An `Html` block may use the look of any piece by its class or tone (AL-R103).
        let borrows = call.name == "Html"
            && reached.text(call, "html").is_some_and(|html| {
                let low = html.to_ascii_lowercase();
                low.contains(PREFIX) || low.contains("data-tone")
            });
        if borrows {
            return None;
        }
        if let Some(part) = parts.get(&call.name) {
            allowed.extend(PART.iter().chain(SUBMIT));
            let go = |p: &vam_page::Press| p.action.starts_with("go_");
            if screened(program) && part.presses.iter().any(go) {
                allowed.insert("go");
            }
        } else {
            allowed.extend(classes(&call.name)?.into_iter().flatten());
        }
        if call.name == "Form" && moves(program, reached.text(call, "action")) {
            allowed.insert("go");
        }
        for n in &call.named {
            allowed.extend(option_classes(&call.name, &n.name));
        }
    }
    Some(allowed)
}

/// Only a screen of an app has names that start with `~`.
fn screened(program: &Program) -> bool {
    program.stmts.iter().any(|s| s.name.starts_with('~'))
}

/// Whether a form with this action is a move.
fn moves(program: &Program, action: Option<&str>) -> bool {
    action.is_some_and(|a| a.starts_with("go_")) && screened(program)
}

/// The mark the app sets on `<html>` for the first drawing of an app. A card never plays the
/// launch, so it gets none of its rules (AL-R204).
const LAUNCH: &str = "data-vam-launch";

#[derive(Clone)]
struct Selector {
    text: String,
    classes: Vec<String>,
}

/// A rule of the host CSS.
#[derive(Clone)]
enum Rule {
    /// `selectors { name: value; ... }`.
    Style {
        selectors: Vec<Selector>,
        body: Vec<(String, String)>,
    },
    /// `@media` or `@container`, with the rules inside.
    Group { head: String, rules: Vec<Rule> },
    /// `@keyframes name { body }`.
    Keyframes { name: String, body: String },
}

const PRINT: &str = "@media print";
const KEYFRAMES: &str = "@keyframes ";

/// The rules with a selector that `may` stay, each with only those.
fn keep(rules: &[Rule], may: &dyn Fn(&Selector) -> bool) -> Vec<Rule> {
    let mut out = Vec::new();
    for rule in rules {
        match rule {
            Rule::Style { selectors, body } => {
                let kept: Vec<Selector> = selectors.iter().filter(|s| may(s)).cloned().collect();
                if !kept.is_empty() {
                    out.push(Rule::Style {
                        selectors: kept,
                        body: body.clone(),
                    });
                }
            }
            // What paper leaves out is one rule for every page, not the look of a piece.
            Rule::Group { head, .. } if head == PRINT => out.push(rule.clone()),
            Rule::Group { head, rules } => out.push(Rule::Group {
                head: head.clone(),
                rules: keep(rules, may),
            }),
            Rule::Keyframes { .. } => out.push(rule.clone()),
        }
    }
    out
}

/// Drops the helpers (`--b-*`) that no rule reads and the movement that no rule plays (AL-R204).
/// Dropping a helper can leave another one unread, so this repeats until nothing changes.
fn drop_unread(rules: &mut Vec<Rule>) {
    loop {
        let (mut read, mut played) = (HashSet::new(), HashSet::new());
        each_value(rules, &mut |name, value| {
            read.extend(value.split("var(").skip(1).filter_map(|s| {
                let end = s.find([',', ')'])?;
                Some(s[..end].trim().to_string())
            }));
            if name.starts_with("animation") {
                played.extend(value.split_whitespace().map(str::to_string));
            }
        });
        if !drop_from(rules, &read, &played) {
            return;
        }
    }
}

fn each_value(rules: &[Rule], see: &mut dyn FnMut(&str, &str)) {
    for rule in rules {
        match rule {
            Rule::Style { body, .. } => body.iter().for_each(|(name, value)| see(name, value)),
            Rule::Group { rules, .. } => each_value(rules, see),
            Rule::Keyframes { .. } => {}
        }
    }
}

/// Whether anything was dropped.
fn drop_from(rules: &mut Vec<Rule>, read: &HashSet<String>, played: &HashSet<String>) -> bool {
    let mut dropped = false;
    rules.retain_mut(|rule| {
        let stays = match rule {
            Rule::Style { body, .. } => {
                let before = body.len();
                body.retain(|(name, _)| !name.starts_with(HELPER) || read.contains(name));
                dropped |= body.len() < before;
                !body.is_empty()
            }
            Rule::Group { rules, .. } => {
                dropped |= drop_from(rules, read, played);
                !rules.is_empty()
            }
            Rule::Keyframes { name, .. } => played.contains(name),
        };
        dropped |= !stays;
        stays
    });
    dropped
}

/// How the helpers of the host CSS start.
const HELPER: &str = "--b-";

fn write(rules: &[Rule], out: &mut String) {
    for rule in rules {
        match rule {
            Rule::Style { selectors, body } => {
                let heads: Vec<&str> = selectors.iter().map(|s| s.text.as_str()).collect();
                let body: Vec<String> = body.iter().map(|(n, v)| format!("{n}: {v}")).collect();
                out.push_str(&format!("{} {{ {} }}\n", heads.join(", "), body.join("; ")));
            }
            Rule::Group { head, rules } => {
                out.push_str(&format!("{head} {{\n"));
                write(rules, out);
                out.push_str("}\n");
            }
            Rule::Keyframes { name, body } => {
                out.push_str(&format!("{KEYFRAMES}{name} {{{body}}}\n"));
            }
        }
    }
}

/// Reads the host CSS, a file of ours: no braces or semicolons in strings, and at-rules only as
/// groups and `@keyframes`.
fn parse(css: &str) -> Vec<Rule> {
    super::render::split_rules(css)
        .iter()
        .filter_map(|text| {
            let (head, rest) = text.split_once('{')?;
            let head = head.trim();
            let body = &rest[..rest.rfind('}')?];
            Some(if let Some(name) = head.strip_prefix(KEYFRAMES) {
                Rule::Keyframes {
                    name: name.trim().to_string(),
                    body: body.to_string(),
                }
            } else if head.starts_with('@') {
                Rule::Group {
                    head: head.to_string(),
                    rules: parse(body),
                }
            } else {
                Rule::Style {
                    selectors: selectors(head),
                    body: body
                        .split(';')
                        .filter_map(|d| d.split_once(':'))
                        .map(|(n, v)| (n.trim().to_string(), v.trim().to_string()))
                        .collect(),
                }
            })
        })
        .collect()
}

/// The selectors of a list, split at the commas outside brackets, with their class names.
fn selectors(head: &str) -> Vec<Selector> {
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
            let classes = asked
                .iter()
                .flat_map(|s| s.split(PREFIX).skip(1))
                .map(|s| {
                    s.chars()
                        .take_while(|c| c.is_ascii_alphanumeric() || *c == '-')
                        .collect()
                })
                .collect();
            Selector {
                text: text.trim().to_string(),
                classes,
            }
        })
        .collect()
}

/// One selector of a style sheet with its rule, for the tests.
#[cfg(test)]
#[derive(Debug, PartialEq, Clone)]
pub(super) struct FlatRule {
    /// The head of the group it is in, or empty.
    pub(super) head: String,
    pub(super) selector: String,
    pub(super) body: Vec<(String, String)>,
    pub(super) classes: Vec<String>,
}

/// Every selector of `css` with its rule, in order. `@keyframes` are left out.
#[cfg(test)]
pub(super) fn flat(css: &str) -> Vec<FlatRule> {
    fn add(rules: Vec<Rule>, head: &str, out: &mut Vec<FlatRule>) {
        for rule in rules {
            match rule {
                Rule::Style { selectors, body } => {
                    out.extend(selectors.into_iter().map(|s| FlatRule {
                        head: head.to_string(),
                        selector: s.text,
                        body: body.clone(),
                        classes: s.classes,
                    }))
                }
                Rule::Group { head, rules } => add(rules, &head, out),
                Rule::Keyframes { .. } => {}
            }
        }
    }
    let mut out = Vec::new();
    add(parse(css), "", &mut out);
    out
}
