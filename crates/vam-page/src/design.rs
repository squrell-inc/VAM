//! The checker of an app's design (full-apps FA-R332 to R336, R338, R345, R349): the files of
//! `design/`, each read alone, judged on what the parser read, and written anew.
//!
//! It refuses whatever it does not know. In this order: the page check's token pass; the parser
//! with no error recovery; the rules of this module on the tree; writing; and [`gate`], which
//! reads the written text again as a stranger would. An error in any step gives no CSS at all.

mod conditions;
mod gate;
mod motion;
mod selector;
mod value;
mod write;

pub use write::Motion;

use std::collections::{BTreeMap, BTreeSet};

use crate::css::{self, CssChunk};
use crate::house::READABLE_PAIRS;
use crate::issue::{IssueKind, PageIssue};
use crate::{Cx, FileSource, Limits, ReadError};
use lightningcss::declaration::DeclarationBlock;
use lightningcss::rules::keyframes::{KeyframeSelector, KeyframesRule};
use lightningcss::rules::style::StyleRule;
use lightningcss::rules::{CssRule, CssRuleList};
use lightningcss::stylesheet::{ParserOptions, PrinterOptions, StyleSheet};
use lightningcss::traits::ToCss;
use selector::{Complex, Written};
use value::{Place, Vars, Wrong};
use write::written;

/// The files of `design/` together, as written and as a page sends them.
pub const MAX_DESIGN_BYTES: usize = 64 * 1024;
/// `design/print.css`, as written and as a page sends it.
pub const MAX_DESIGN_PRINT_BYTES: usize = 32 * 1024;
const MAX_SELECTORS: usize = 5_000;
/// The most selectors of one rule, written flat.
const MAX_FLAT: usize = 256;
/// The most that one rule, and the whole design, weigh with their selectors written flat.
const MAX_RULE_WEIGHT: usize = 4_000;
const MAX_WEIGHT: usize = 40_000;
/// The most text that the values of own names add up to, put in.
const MAX_WORK: usize = 1024 * 1024;
const MAX_FAULTS: usize = 20;
/// What VAM adds to each `::before` and `::after` of a design.
const NO_PRESS: (&str, &str) = ("pointer-events", "none");
/// How VAM writes the name of a design's `@keyframes`: a start that no CSS of an agent can
/// define, as `vam-` is VAM's.
const MOTION_PREFIX: &str = "vam-app-";

/// One file of a design.
#[derive(Debug, Clone, Copy)]
pub struct DesignFile<'a> {
    pub name: &'a str,
    pub text: &'a str,
}

/// What a class that a design may name stands for.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DesignClass {
    /// The selector of VAM that the class is written as, for a piece or a part of one; none for a
    /// name that the page wears as a class.
    pub selector: Option<String>,
    /// A box of an HTML part that holds nothing to press: it may be taken out of the flow.
    pub movable: bool,
}

/// What the app knows of the names of its design.
pub trait DesignNames {
    /// The class `name`, or the name that is closest to it.
    fn class(&self, name: &str) -> Result<DesignClass, Option<String>>;
    /// The one of `among` that is closest to `word`.
    fn near(&self, word: &str, among: &[&str]) -> Option<String>;
}

/// A design that passed. Only [`check_design`] makes one.
#[derive(Debug, Clone, PartialEq)]
pub struct Design {
    screen: Vec<Item>,
    print: Vec<Item>,
    classes: BTreeSet<String>,
    warnings: Vec<PageIssue>,
}

impl Design {
    /// The CSS of the screens, with as much motion as `motion` says.
    pub fn css(&self, motion: Motion) -> String {
        written(&self.screen, motion)
    }

    /// The CSS for paper, inside `@media print`; empty without `design/print.css`.
    pub fn print_css(&self) -> String {
        if self.print.is_empty() {
            return String::new();
        }
        format!("@media print{{{}}}", written(&self.print, Motion::Still))
    }

    /// The classes, as written, that the selectors name.
    pub fn classes(&self) -> &BTreeSet<String> {
        &self.classes
    }

    /// Pairs of colours that may be hard to read.
    pub fn warnings(&self) -> &[PageIssue] {
        &self.warnings
    }
}

#[derive(Debug, Clone, PartialEq)]
enum Item {
    Rule {
        selectors: Vec<String>,
        declarations: Vec<(String, String)>,
    },
    /// `@media`, `@container` or `@supports` with its condition.
    Group { at: String, items: Vec<Item> },
    Keyframes {
        name: String,
        steps: Vec<(String, Vec<(String, String)>)>,
    },
    Page {
        head: String,
        declarations: Vec<(String, String)>,
    },
}

/// The classes that the selectors of `css` name, also in a file that has faults.
pub fn design_classes(css: &str) -> BTreeSet<String> {
    fn walk(rules: &CssRuleList<'_>, found: &mut BTreeSet<String>) {
        for rule in &rules.0 {
            match rule {
                CssRule::Style(style) => {
                    let text = style.selectors.to_css_string(PrinterOptions::default());
                    selector::class_names(&text.unwrap_or_default(), found);
                    walk(&style.rules, found);
                }
                CssRule::Media(rule) => walk(&rule.rules, found),
                CssRule::Supports(rule) => walk(&rule.rules, found),
                CssRule::Container(rule) => walk(&rule.rules, found),
                _ => {}
            }
        }
    }
    let mut found = BTreeSet::new();
    let mut cx = Cx::new(&NoFiles, Limits::default());
    let options = ParserOptions {
        error_recovery: true,
        ..ParserOptions::default()
    };
    if css::prescan(&mut cx, css, "design", 1) {
        if let Ok(sheet) = StyleSheet::parse(css, options) {
            walk(&sheet.rules, &mut found);
        }
    }
    found
}

struct NoFiles;

impl FileSource for NoFiles {
    fn read(&self, _path: &str, _max_bytes: usize) -> Result<Vec<u8>, ReadError> {
        Err(ReadError::Missing)
    }
}

/// Checks the design whose files are `files`, `design/app.css` and what it brings in, in the
/// order of the CSS, and `print` for paper. The error is every fault, at most 20, by file and line.
pub fn check_design(
    files: &[DesignFile<'_>],
    print: Option<DesignFile<'_>>,
    names: &dyn DesignNames,
) -> Result<Design, Vec<PageIssue>> {
    let mut check = Check::new(names);
    check.sizes(files, print);
    if !check.faults.is_empty() {
        return Err(check.listed());
    }
    let all: Vec<(DesignFile<'_>, bool)> = files
        .iter()
        .map(|f| (*f, false))
        .chain(print.map(|f| (f, true)))
        .collect();
    let mut sheets = Vec::new();
    check.files = files.iter().map(|f| f.name.to_string()).collect();
    for (file, paper) in &all {
        if let Some(sheet) = check.parse(*file) {
            check.collect(&sheet.rules);
            sheets.push((file.name, *paper, sheet));
        }
    }
    // A file that can't be read would make every name of it look unset.
    if !check.faults.is_empty() {
        return Err(check.listed());
    }
    let (mut screen, mut paper_items) = (Vec::new(), Vec::new());
    for (name, paper, sheet) in &sheets {
        check.file = (*name).to_string();
        check.paper = *paper;
        let out = if *paper {
            &mut paper_items
        } else {
            &mut screen
        };
        check.rules(&sheet.rules, None, true, out);
    }
    check.motions();
    if !check.faults.is_empty() {
        return Err(check.listed());
    }
    let design = Design {
        screen,
        print: paper_items,
        classes: std::mem::take(&mut check.classes),
        warnings: std::mem::take(&mut check.warnings),
    };
    finish(design, files, print)
}

/// Measures what was written and reads it again.
fn finish(
    design: Design,
    files: &[DesignFile<'_>],
    print: Option<DesignFile<'_>>,
) -> Result<Design, Vec<PageIssue>> {
    let file = files.first().map(|f| f.name).or(print.map(|f| f.name));
    let file = file.unwrap_or("design/app.css");
    let screens = [Motion::Full, Motion::Calm, Motion::Still].map(|m| design.css(m));
    let paper = design.print_css();
    let written: usize = files.iter().map(|f| f.text.len()).sum();
    let too_large = |wrong: String| {
        vec![PageIssue::new(
            IssueKind::TooLarge,
            file,
            1,
            wrong,
            "make the design shorter: fewer rules, and fewer selectors in one list",
        )]
    };
    let sent = screens.iter().map(String::len).max().unwrap_or_default();
    if sent > MAX_DESIGN_BYTES {
        return Err(too_large(format!(
            "the files of design/ are {written} bytes as written and {sent} bytes as the page \
             sends them, at most {MAX_DESIGN_BYTES}"
        )));
    }
    if paper.len() > MAX_DESIGN_PRINT_BYTES {
        let written = print.map_or(0, |p| p.text.len());
        return Err(too_large(format!(
            "design/print.css is {written} bytes as written and {} bytes as the page sends it, at \
             most {MAX_DESIGN_PRINT_BYTES}",
            paper.len()
        )));
    }
    let read_again = screens
        .iter()
        .all(|screen| gate::passes(screen, false) && page_check_passes(screen));
    if !read_again || !gate::passes(&paper, true) || !page_check_passes(&paper) {
        return Err(vec![PageIssue::new(
            IssueKind::CssParse,
            file,
            1,
            "VAM could not write this design safely",
            "this is a fault of VAM; write the design simpler and report it",
        )]);
    }
    Ok(design)
}

/// The page check that all CSS of a page goes through (FA-R336), on what was written.
fn page_check_passes(css: &str) -> bool {
    let mut cx = Cx::new(&NoFiles, Limits::default());
    // The names that VAM wrote itself pass, as when a stored page is read again.
    cx.stored = true;
    let chunk = CssChunk {
        file: "design.css".to_string(),
        line: 1,
        text: css.to_string(),
        ref_dir: String::new(),
    };
    css::sheets(&mut cx, &[chunk], &mut Vec::new());
    cx.issues.is_empty()
}

/// The line of the first brace without a partner: the parser would close an open block at the
/// end of the file by itself, which hides the mistake.
fn unbalanced(css: &str) -> Option<u32> {
    let mut chars = css.chars().peekable();
    let mut line = 1;
    let mut open = Vec::new();
    let mut quote: Option<char> = None;
    while let Some(c) = chars.next() {
        match (quote, c) {
            (_, '\\') => {
                if chars.next() == Some('\n') {
                    line += 1;
                }
            }
            (_, '\n') => {
                line += 1;
                quote = None;
            }
            (Some(q), c) if q == c => quote = None,
            (Some(_), _) => {}
            (None, '"' | '\'') => quote = Some(c),
            (None, '/') if chars.peek() == Some(&'*') => {
                chars.next();
                let mut last = ' ';
                for c in chars.by_ref() {
                    if c == '\n' {
                        line += 1;
                    }
                    if last == '*' && c == '/' {
                        break;
                    }
                    last = c;
                }
            }
            (None, '{') => open.push(line),
            (None, '}') if open.pop().is_none() => return Some(line),
            _ => {}
        }
    }
    open.first().copied()
}

/// What a rule's declarations stand in.
struct Rule {
    selectors: Vec<Complex>,
    line: u32,
}

struct Check<'n> {
    names: &'n dyn DesignNames,
    faults: Vec<PageIssue>,
    warnings: Vec<PageIssue>,
    classes: BTreeSet<String>,
    vars: Vars,
    /// Each `@keyframes` name, and whether it has a step that hides.
    keyframes: BTreeMap<String, bool>,
    /// Whether a step of some motion may take a box away.
    unboxing: bool,
    /// Where a motion turns back, which one that hides can't.
    turning: Vec<(String, u32)>,
    animations: motion::Sum,
    transitions: motion::Sum,
    /// Where the last motion stands, for a fault of the sum.
    moved: (String, u32),
    selectors: usize,
    weight: usize,
    work: usize,
    file: String,
    paper: bool,
    /// The names of the files of the screens, which an `@import` may bring in.
    files: BTreeSet<String>,
}

impl<'n> Check<'n> {
    fn new(names: &'n dyn DesignNames) -> Self {
        Check {
            names,
            faults: Vec::new(),
            warnings: Vec::new(),
            classes: BTreeSet::new(),
            vars: Vars::new(),
            keyframes: BTreeMap::new(),
            unboxing: false,
            turning: Vec::new(),
            animations: motion::Sum::default(),
            transitions: motion::Sum::default(),
            moved: (String::new(), 1),
            selectors: 0,
            weight: 0,
            work: 0,
            file: String::new(),
            paper: false,
            files: BTreeSet::new(),
        }
    }

    fn fault(&mut self, line: u32, what: impl Into<String>, fix: impl Into<String>) {
        if self.faults.len() < 1_000 {
            let issue = PageIssue::new(IssueKind::CssParse, &self.file, line, what, fix);
            if !self.faults.contains(&issue) {
                self.faults.push(issue);
            }
        }
    }

    fn wrong(&mut self, line: u32, wrong: Wrong) {
        self.fault(line, wrong.what, wrong.fix);
    }

    fn listed(mut self) -> Vec<PageIssue> {
        self.faults
            .sort_by(|a, b| (&a.file, a.line).cmp(&(&b.file, b.line)));
        self.faults.truncate(MAX_FAULTS);
        self.faults
    }

    fn sizes(&mut self, files: &[DesignFile<'_>], print: Option<DesignFile<'_>>) {
        let written: usize = files.iter().map(|f| f.text.len()).sum();
        let paper = print.map_or(0, |p| p.text.len());
        if written + paper > MAX_DESIGN_BYTES {
            self.file = files
                .first()
                .map_or_else(String::new, |f| f.name.to_string());
            self.fault(
                1,
                format!(
                    "the files of design/ are {} bytes together, at most {MAX_DESIGN_BYTES} fit",
                    written + paper
                ),
                "make them shorter",
            );
        }
        if let Some(print) = print.filter(|p| p.text.len() > MAX_DESIGN_PRINT_BYTES) {
            self.file = print.name.to_string();
            self.fault(
                1,
                format!("design/print.css is {paper} bytes, at most {MAX_DESIGN_PRINT_BYTES} fit"),
                "make it shorter",
            );
        }
    }

    /// Reads one file alone.
    fn parse<'a>(&mut self, file: DesignFile<'a>) -> Option<StyleSheet<'a>> {
        self.file = file.name.to_string();
        let mut cx = Cx::new(&NoFiles, Limits::default());
        if !css::prescan(&mut cx, file.text, file.name, 1) {
            self.faults.extend(cx.issues);
            return None;
        }
        if let Some(line) = unbalanced(file.text) {
            self.fault(line, "a `{` or `}` has no partner", "close each block");
            return None;
        }
        let options = ParserOptions {
            error_recovery: false,
            ..ParserOptions::default()
        };
        match StyleSheet::parse(file.text, options) {
            Ok(sheet) => Some(sheet),
            Err(e) => {
                let line = e.loc.map_or(1, |l| l.line + 1);
                self.fault(
                    line,
                    format!("the CSS can't be read: {}", e.kind),
                    "fix the CSS so it parses; `@import` stands at the top",
                );
                None
            }
        }
    }

    /// Own names with their values, and the keyframes.
    fn collect(&mut self, rules: &CssRuleList<'_>) {
        for rule in &rules.0 {
            match rule {
                CssRule::Style(style) => {
                    self.collect_values(&style.declarations);
                    self.collect(&style.rules);
                }
                CssRule::NestedDeclarations(rule) => self.collect_values(&rule.declarations),
                CssRule::Media(rule) => self.collect(&rule.rules),
                CssRule::Supports(rule) => self.collect(&rule.rules),
                CssRule::Container(rule) => self.collect(&rule.rules),
                CssRule::Keyframes(rule) => {
                    let name = crate::block::keyframes_name(&rule.name).to_string();
                    let low = self.hides(rule);
                    self.unboxing |= rule.keyframes.iter().any(|frame| {
                        declarations(&frame.declarations)
                            .iter()
                            .any(|(name, value)| name == "display" && selector::takes_box(value))
                    });
                    *self.keyframes.entry(name).or_default() |= low;
                }
                _ => {}
            }
        }
    }

    fn collect_values(&mut self, block: &DeclarationBlock<'_>) {
        for (name, value) in declarations(block) {
            if name.starts_with("--") {
                self.vars.entry(name).or_default().insert(value);
            }
        }
    }

    /// Whether a step of a motion hides what it moves. Judged again, with faults, in [`Self::steps`].
    fn hides(&self, rule: &KeyframesRule<'_>) -> bool {
        rule.keyframes.iter().any(|frame| {
            declarations(&frame.declarations)
                .iter()
                .any(|(name, value)| {
                    matches!(
                        name.as_str(),
                        "opacity" | "fill-opacity" | "stroke-opacity" | "visibility"
                    ) && value::expand(value, &self.vars).map_or(true, |all| {
                        // An own name that is not yet collected counts as hiding.
                        all.iter().any(|v| {
                            let place = Place {
                                step: true,
                                ..Place::default()
                            };
                            value::judge(name, v, place).map_or(true, |seen| seen.low)
                        })
                    })
                })
        })
    }

    fn rules(
        &mut self,
        rules: &CssRuleList<'_>,
        parent: Option<&Rule>,
        top: bool,
        out: &mut Vec<Item>,
    ) {
        for rule in &rules.0 {
            match rule {
                CssRule::Style(style) => self.style(style, parent, out),
                CssRule::NestedDeclarations(nested) => {
                    if let Some(parent) = parent {
                        let line = nested.loc.line + 1;
                        self.rule(parent, &nested.declarations, line, out);
                    }
                }
                CssRule::Media(media) => {
                    let line = media.loc.line + 1;
                    let kind = if self.paper {
                        conditions::Kind::Paper
                    } else {
                        conditions::Kind::Media
                    };
                    let query = media.query.to_css_string(PrinterOptions::default());
                    self.group(kind, "@media ", query, &media.rules, parent, line, out);
                }
                CssRule::Container(container) => {
                    let line = container.loc.line + 1;
                    let name = container.name.as_ref();
                    let name = name.and_then(|n| n.to_css_string(PrinterOptions::default()).ok());
                    if name
                        .as_deref()
                        .is_some_and(|n| n.to_ascii_lowercase().starts_with("vam"))
                    {
                        self.fault(
                            line,
                            "names that start with `vam` are VAM's",
                            "name the container otherwise",
                        );
                    }
                    let condition = match &container.condition {
                        Some(c) => c.to_css_string(PrinterOptions::default()),
                        None => Ok(String::new()),
                    };
                    let head = match &name {
                        Some(name) => format!("@container {name} "),
                        None => "@container ".to_string(),
                    };
                    let kind = conditions::Kind::Container;
                    self.group(kind, &head, condition, &container.rules, parent, line, out);
                }
                CssRule::Supports(supports) => {
                    let line = supports.loc.line + 1;
                    let condition = supports.condition.to_css_string(PrinterOptions::default());
                    let kind = conditions::Kind::Supports;
                    let rules = &supports.rules;
                    self.group(kind, "@supports ", condition, rules, parent, line, out);
                }
                CssRule::Keyframes(frames) if parent.is_none() => self.steps(frames, out),
                // What it brings in is read as its own file; only a plain one stands here.
                CssRule::Import(import) => {
                    let plain = import.media.media_queries.is_empty()
                        && import.supports.is_none()
                        && import.layer.is_none();
                    let url: &str = &import.url;
                    let name = url.strip_prefix("./").unwrap_or(url);
                    let ours = !self.paper && self.files.contains(&format!("design/{name}"));
                    if !top || !plain || !ours {
                        self.fault(
                            import.loc.line + 1,
                            "an `@import` takes a file of design/ and nothing else",
                            "write `@import \"cards.css\";` at the top",
                        );
                    }
                }
                CssRule::Page(page) if self.paper && parent.is_none() => self.page(page, out),
                CssRule::Ignored => {}
                other => {
                    let line = other_line(other);
                    self.fault(
                        line,
                        format!("`{}` is not allowed in a design", other_name(other)),
                        "write rules, @media, @container, @supports or @keyframes",
                    );
                }
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn group<E>(
        &mut self,
        kind: conditions::Kind,
        head: &str,
        condition: Result<String, E>,
        rules: &CssRuleList<'_>,
        parent: Option<&Rule>,
        line: u32,
        out: &mut Vec<Item>,
    ) {
        let Ok(condition) = condition else {
            self.fault(line, "this condition can't be read", "write it simpler");
            return;
        };
        if let Err(wrong) = conditions::check(kind, &condition) {
            self.wrong(line, wrong);
        }
        let mut items = Vec::new();
        self.rules(rules, parent, false, &mut items);
        if !items.is_empty() {
            let at = format!("{head}{condition}").trim_end().to_string();
            out.push(Item::Group { at, items });
        }
    }

    fn style(&mut self, style: &StyleRule<'_>, parent: Option<&Rule>, out: &mut Vec<Item>) {
        let line = style.loc.line + 1;
        let too_many = |check: &mut Self| {
            check.fault(
                line,
                "the design has too many selectors",
                "write fewer rules, shorter lists and less nesting",
            );
        };
        if self.weight > MAX_WEIGHT {
            return too_many(self);
        }
        let text = style.selectors.to_css_string(PrinterOptions::default());
        let read = text
            .map_err(|_| "this selector can't be read".to_string())
            .and_then(|text| {
                // Each `&` and each selector copies the parent's: counted before it is done.
                if let Some(parent) = parent {
                    let above: usize = parent.selectors.iter().map(|c| size(c, 0)).sum();
                    let copies = text.matches('&').count() + text.matches(',').count() + 1;
                    if above.saturating_mul(copies) > 2 * MAX_RULE_WEIGHT {
                        return Err("nesting makes these selectors too long".to_string());
                    }
                }
                selector::read(&text)
            })
            .and_then(|list| match parent {
                Some(parent) => list
                    .iter()
                    .map(|c| selector::flat(&parent.selectors, c))
                    .collect(),
                None => Ok(list),
            });
        let list = match read {
            Ok(list) => list,
            Err(why) => {
                self.fault(line, why, "start each rule at a class of the app");
                return;
            }
        };
        self.selectors += list.len();
        let size: usize = list.iter().map(|c| size(c, 0)).sum();
        self.weight += size;
        if self.selectors > MAX_SELECTORS
            || list.len() > MAX_FLAT
            || size > MAX_RULE_WEIGHT
            || self.weight > MAX_WEIGHT
        {
            return too_many(self);
        }
        let rule = Rule {
            selectors: list,
            line,
        };
        self.selectors_of(&rule);
        self.rule(&rule, &style.declarations, line, out);
        // What a rule nests can't name more than it: a fault here would be said twice.
        self.rules(&style.rules, Some(&rule), false, out);
    }

    /// The classes and the start of each selector.
    fn selectors_of(&mut self, rule: &Rule) {
        for complex in &rule.selectors {
            let mut found = Vec::new();
            complex.classes(&mut found);
            for name in found {
                self.classes.insert(name.to_string());
                if let Err(near) = self.names.class(name) {
                    self.unknown(rule.line, name, near);
                }
            }
            if let Some(why) = complex.misplaced() {
                self.fault(rule.line, why, "move it to the start");
            } else if !complex.is_root() && !complex.rooted() {
                self.fault(
                    rule.line,
                    "a rule starts at a class of the app, `:opening` or, for own values, `:root`",
                    "put a class in front, such as `.Page button`",
                );
            }
        }
    }

    fn unknown(&mut self, line: u32, name: &str, near: Option<String>) {
        if name.to_ascii_lowercase().starts_with("vam-") {
            self.fault(
                line,
                format!("`.{name}` is a name of VAM, and no rule names one that starts with vam-"),
                "name a piece, a statement, a column or a `class:` of the app",
            );
            return;
        }
        let fix = near.map_or_else(
            || "name a piece, a statement, a column or a `class:` of the app".to_string(),
            |near| format!("Did you mean .{near}?"),
        );
        self.fault(line, format!("`.{name}` is no class of this app"), fix);
    }

    /// The declarations of one rule, judged and written.
    fn rule(&mut self, rule: &Rule, block: &DeclarationBlock<'_>, line: u32, out: &mut Vec<Item>) {
        if !block.important_declarations.is_empty() {
            self.fault(
                line,
                "`!important` is not allowed",
                "write a closer selector",
            );
        }
        let found = declarations(block);
        if found.is_empty() {
            return;
        }
        let list = &rule.selectors;
        if list.iter().any(Complex::is_bare_opening) {
            self.fault(
                line,
                "`:opening` says when, not what",
                "write `:opening .hero`",
            );
        }
        if list.iter().any(Complex::is_root) && found.iter().any(|(n, _)| !n.starts_with("--")) {
            self.fault(
                line,
                "`:root` takes only your own values",
                "move this to `.Page`",
            );
        }
        let drawn = list
            .iter()
            .all(|c| c.subject().is_some_and(|s| s.pseudo.is_some()));
        let movable = drawn
            || list.iter().all(|c| {
                c.subject().is_some_and(|s| {
                    s.pseudo.is_some()
                        || s.simples.iter().any(|x| match x {
                            selector::Simple::Class(name) => {
                                self.names.class(name).is_ok_and(|c| c.movable)
                            }
                            _ => false,
                        })
                })
            });
        let place = Place {
            drawn,
            movable,
            step: false,
            print: self.paper,
        };
        let moves = list.iter().all(Complex::moves);
        let mut kept = Vec::new();
        let mut pair = Pair::default();
        for (name, text) in found {
            if name.starts_with("animation") && !moves {
                self.fault(
                    line,
                    format!(
                        "`{name}` plays only behind `:opening`, `:hover`, `:focus-visible` \
                             or `:active`"
                    ),
                    "write `:opening .hero { animation: … }`, or use `transition`",
                );
            }
            if let Some(value) = self.declaration(&name, &text, place, line, &mut pair) {
                kept.push((name, value));
            }
        }
        self.readable(rule, &pair, line);
        if kept.is_empty() {
            return;
        }
        let names = self.names;
        let class = move |name: &str| names.class(name).ok().and_then(|c| c.selector);
        let writer = Written { class: &class };
        // What may take a box away, itself or as the motion that it names, is written apart, so
        // that it leaves alone what holds an open question (FA-R334). The order stays.
        let around = |(name, value): &(String, String)| {
            (name == "display" && selector::takes_box(value))
                || (self.unboxing && matches!(name.as_str(), "animation" | "animation-name"))
        };
        for run in kept.chunk_by(|a, b| around(a) == around(b)) {
            let apart = run.first().is_some_and(around);
            let selectors = list.iter().map(|c| {
                if apart {
                    writer.guarded_around(c)
                } else {
                    writer.guarded(c)
                }
            });
            out.push(Item::Rule {
                selectors: selectors.collect(),
                declarations: run.to_vec(),
            });
        }
        // What is drawn beside a thing can reach far past it: it takes no press.
        let beside: Vec<String> = list
            .iter()
            .filter(|c| c.subject().is_some_and(|s| s.pseudo.is_some()))
            .map(|c| writer.guarded(c))
            .collect();
        if !beside.is_empty() {
            out.push(Item::Rule {
                selectors: beside,
                declarations: vec![(NO_PRESS.0.to_string(), NO_PRESS.1.to_string())],
            });
        }
    }

    /// Whether more may be put in and read again.
    fn room(&mut self, all: &[String], line: u32) -> bool {
        self.work += all.iter().map(String::len).sum::<usize>();
        let room = self.work <= MAX_WORK;
        if !room {
            self.fault(
                line,
                "own names stand for too much to check",
                "set each own name to fewer and shorter values",
            );
        }
        room
    }

    /// One declaration: the value as it is written, when it passes.
    fn declaration(
        &mut self,
        name: &str,
        text: &str,
        place: Place,
        line: u32,
        pair: &mut Pair,
    ) -> Option<String> {
        let before = self.faults.len();
        if name.starts_with("--") {
            if value::reserved(name) {
                self.fault(
                    line,
                    format!("`{name}` is a name of VAM"),
                    "name your own value otherwise",
                );
                return None;
            }
            let all = value::expand(text, &self.vars);
            if !all.as_ref().map_or(true, |all| self.room(all, line)) {
                return None;
            }
            let checked = value::tokens(name, text, place.print)
                .and(all)
                .and_then(|all| {
                    all.iter()
                        .try_for_each(|v| value::tokens(name, v, place.print))
                });
            if let Err(wrong) = checked {
                self.wrong(line, wrong);
            }
            return (self.faults.len() == before).then(|| text.to_string());
        }
        if !value::PROPERTIES.contains(&name) {
            let fix = value::instead(name).map(str::to_string).or_else(|| {
                let near = self.names.near(name, value::PROPERTIES);
                near.map(|near| format!("Did you mean {near}?"))
            });
            let fix = fix.unwrap_or_else(|| "remove it".to_string());
            self.fault(line, format!("`{name}` is not allowed in a design"), fix);
            return None;
        }
        let motion = name.starts_with("animation") || name.starts_with("transition");
        let written = if motion && name.starts_with("animation") {
            self.renamed(text)
        } else {
            text.to_string()
        };
        // Where a motion is named, only own names that the design sets: any other gets its value
        // from outside of the design.
        if matches!(name, "animation" | "animation-name") {
            if let Err(wrong) = value::all_set(&written, &self.vars) {
                self.wrong(line, wrong);
                return None;
            }
        }
        let all = match value::expand(&written, &self.vars) {
            Ok(all) => all,
            Err(wrong) => {
                self.wrong(line, wrong);
                return None;
            }
        };
        if !self.room(&all, line) {
            return None;
        }
        for one in &all {
            match value::judge(name, one, place) {
                Ok(seen) if seen.low && !place.step => {
                    self.fault(
                        line,
                        format!(
                            "`{name}: {}` hides a thing or makes it see-through",
                            one.trim()
                        ),
                        "keep opacity at 0.4 or more; only a step of a motion that ends visible \
                         may go lower",
                    );
                    break;
                }
                Ok(_) => {}
                Err(wrong) => {
                    self.wrong(line, wrong);
                    break;
                }
            }
            let keyword = matches!(one.trim(), "inherit" | "unset");
            if motion && !keyword {
                self.motion(name, one, line);
            }
        }
        pair.add(name, &all);
        (self.faults.len() == before).then_some(written)
    }

    fn motion(&mut self, name: &str, value: &str, line: u32) {
        let said = match motion::read(name, value::sampled(value).trim()) {
            Ok(said) => said,
            Err(wrong) => {
                self.wrong(line, wrong);
                return;
            }
        };
        for named in &said.names {
            let defined = named.strip_prefix(MOTION_PREFIX);
            if self.keyframes.contains_key(named) && defined.is_none() {
                self.fault(
                    line,
                    format!("the name `{named}` of a motion can't come through `var()`"),
                    "write the name of its `@keyframes` here itself",
                );
            } else if !defined.is_some_and(|d| self.keyframes.contains_key(d)) {
                let defined: Vec<&str> = self.keyframes.keys().map(String::as_str).collect();
                let near = self.names.near(named, &defined);
                let fix = near.map_or_else(
                    || "write its `@keyframes` in the design, and its name here".to_string(),
                    |near| format!("Did you mean {near}?"),
                );
                self.fault(line, format!("there are no `@keyframes {named}` here"), fix);
            }
        }
        if said.turns {
            self.turning.push((self.file.clone(), line));
        }
        if name.starts_with("animation") {
            self.animations.add(&said);
        } else {
            self.transitions.add(&said);
        }
        self.moved = (self.file.clone(), line);
    }

    /// What only the whole design says of its motions.
    fn motions(&mut self) {
        let (file, line) = self.moved.clone();
        self.file = file;
        for checked in [self.animations.check(), self.transitions.check()] {
            if let Err(wrong) = checked {
                self.wrong(line, wrong);
            }
        }
        if self.keyframes.values().any(|hides| *hides) {
            for (file, line) in std::mem::take(&mut self.turning) {
                self.file = file;
                self.fault(
                    line,
                    "a motion that hides a thing can't run backwards",
                    "remove `reverse` and `alternate`",
                );
            }
        }
    }

    /// `text` with each name of the design's keyframes as the page writes it.
    fn renamed(&self, text: &str) -> String {
        let mut input = cssparser::ParserInput::new(text);
        let mut parser = cssparser::Parser::new(&mut input);
        let mut out = String::new();
        loop {
            let start = parser.position();
            let Ok(token) = parser.next_including_whitespace_and_comments().cloned() else {
                return out;
            };
            if let cssparser::Token::Ident(word) = &token {
                if self.keyframes.contains_key(&**word) {
                    out.push_str(MOTION_PREFIX);
                }
            }
            // A block is passed whole: no name stands in one.
            if matches!(
                token,
                cssparser::Token::Function(_)
                    | cssparser::Token::ParenthesisBlock
                    | cssparser::Token::SquareBracketBlock
                    | cssparser::Token::CurlyBracketBlock
            ) {
                let _ = parser.parse_nested_block(|p| {
                    while p.next().is_ok() {}
                    Ok::<_, cssparser::ParseError<'_, ()>>(())
                });
            }
            out.push_str(parser.slice_from(start));
        }
    }

    fn steps(&mut self, rule: &KeyframesRule<'_>, out: &mut Vec<Item>) {
        let line = rule.loc.line + 1;
        let name = crate::block::keyframes_name(&rule.name).to_string();
        let low = name.to_ascii_lowercase();
        let letters = name
            .chars()
            .all(|c| c.is_alphanumeric() || c == '-' || c == '_');
        if !letters
            || crate::block::reserved_keyframes(&name)
            || motion::WORDS.contains(&low.as_str())
        {
            self.fault(
                line,
                format!("`@keyframes {name}` can't have this name"),
                "name it in letters, not as VAM's names (vam-, h-) or a word of `animation`",
            );
        }
        let mut steps = Vec::new();
        let mut ends_hidden = false;
        for frame in &rule.keyframes {
            let mut ends = false;
            let mut at = Vec::new();
            for selector in &frame.selectors {
                match selector {
                    KeyframeSelector::From => at.push("from".to_string()),
                    KeyframeSelector::To => {
                        ends = true;
                        at.push("to".to_string());
                    }
                    KeyframeSelector::Percentage(p) => {
                        ends |= p.0 >= 1.0;
                        at.push(format!("{}%", p.0 * 100.0));
                    }
                    _ => self.fault(line, "a step is `from`, `to` or a percentage", "write one"),
                }
            }
            if !frame.declarations.important_declarations.is_empty() {
                self.fault(line, "`!important` is not allowed", "remove it");
            }
            let mut kept = Vec::new();
            for (property, text) in declarations(&frame.declarations) {
                let moves = property == "animation-timing-function";
                if property.starts_with("--")
                    || property.starts_with("transition")
                    || property == "content"
                    || (property.starts_with("animation") && !moves)
                {
                    self.fault(
                        line,
                        format!("a motion can't change `{property}`"),
                        "move with transform, opacity and colours",
                    );
                    continue;
                }
                let place = Place {
                    step: true,
                    print: self.paper,
                    ..Place::default()
                };
                let before = self.faults.len();
                let mut pair = Pair::default();
                let value = self.declaration(&property, &text, place, line, &mut pair);
                if ends && self.faults.len() == before {
                    let all = value::expand(&text, &self.vars).unwrap_or_default();
                    ends_hidden |= all
                        .iter()
                        .any(|v| value::judge(&property, v, place).is_ok_and(|seen| seen.low));
                }
                if let Some(value) = value {
                    kept.push((property, value));
                }
            }
            steps.push((at.join(","), kept));
        }
        if ends_hidden {
            self.fault(
                line,
                format!("`@keyframes {name}` ends hidden or see-through"),
                "let its last step show the thing, at 0.4 opacity or more",
            );
        }
        out.push(Item::Keyframes {
            name: format!("{MOTION_PREFIX}{name}"),
            steps,
        });
    }

    fn page(&mut self, page: &lightningcss::rules::page::PageRule<'_>, out: &mut Vec<Item>) {
        let line = page.loc.line + 1;
        if !page.rules.is_empty() {
            self.fault(
                line,
                "margin boxes are not allowed in `@page`",
                "remove them",
            );
        }
        let mut head = "@page".to_string();
        for selector in &page.selectors {
            let text = selector.to_css_string(PrinterOptions::default());
            match text.as_deref() {
                Ok(side @ (":first" | ":left" | ":right")) => {
                    head.push(' ');
                    head.push_str(side);
                }
                _ => self.fault(
                    line,
                    "`@page` takes no name",
                    "write `@page` or `@page :first`",
                ),
            }
        }
        let mut kept = Vec::new();
        if !page.declarations.important_declarations.is_empty() {
            self.fault(line, "`!important` is not allowed", "remove it");
        }
        for (name, value) in declarations(&page.declarations) {
            let known = name == "size" || name == "margin" || name.starts_with("margin-");
            if !known {
                self.fault(
                    line,
                    format!("`@page` takes no `{name}`"),
                    "write margin or size",
                );
                continue;
            }
            match value::tokens(&name, &value, true) {
                Ok(()) if !value.contains("var(") => kept.push((name, value)),
                Ok(()) => self.fault(line, "`@page` reads no `var()`", "write the length"),
                Err(wrong) => self.wrong(line, wrong),
            }
        }
        out.push(Item::Page {
            head,
            declarations: kept,
        });
    }

    /// Warns of letters and ground that VAM does not promise to be readable (FA-R338).
    fn readable(&mut self, rule: &Rule, pair: &Pair, line: u32) {
        let button = rule.selectors.iter().any(|c| {
            c.subject().is_some_and(|s| {
                s.tag.as_deref() == Some("button")
                    || s.simples
                        .iter()
                        .any(|x| matches!(x, selector::Simple::Class(n) if n == "Button"))
            })
        });
        for letters in &pair.letters {
            for ground in &pair.grounds {
                let good = letters == ground
                    || READABLE_PAIRS
                        .iter()
                        .any(|(l, g)| l == letters && g == ground);
                // The same name twice is a mistake of its own.
                if good && letters != ground {
                    continue;
                }
                let locked = if button {
                    "; a button keeps the company's colour while that is locked"
                } else {
                    ""
                };
                let mut issue = PageIssue::new(
                    IssueKind::HardToRead,
                    &self.file,
                    line,
                    format!(
                        "`{letters}` letters on `{ground}` may be hard to read in some looks\
                         {locked}"
                    ),
                    "use ink, quiet or deep on ground, paper or soft, or on-main on main",
                );
                issue.col = None;
                if !self.warnings.contains(&issue) {
                    self.warnings.push(issue);
                }
            }
        }
    }
}

/// The house colours that one rule sets for letters and for their ground.
#[derive(Default)]
struct Pair {
    letters: BTreeSet<String>,
    grounds: BTreeSet<String>,
}

impl Pair {
    fn add(&mut self, name: &str, values: &[String]) {
        let set = match name {
            "color" => &mut self.letters,
            "background" | "background-color" => &mut self.grounds,
            _ => return,
        };
        let house = values.iter().filter_map(|v| {
            let inside = v.trim().strip_prefix("var(--h-")?;
            inside.strip_suffix(')').map(str::to_string)
        });
        set.extend(house);
    }
}

/// How large a flat selector is, `:is` lists counted out.
fn size(complex: &Complex, depth: usize) -> usize {
    let inner = complex.parts.iter().flat_map(|(_, c)| c.simples.iter());
    1 + inner
        .map(|s| match s {
            selector::Simple::Func(_, list) if depth < 40 => {
                list.iter().map(|c| size(c, depth + 1)).sum()
            }
            _ => 1,
        })
        .sum::<usize>()
}

/// The declarations of a block, without the important ones: name and value as the parser writes
/// them.
fn declarations(block: &DeclarationBlock<'_>) -> Vec<(String, String)> {
    block
        .declarations
        .iter()
        .map(|property| {
            let text = property.to_css_string(false, PrinterOptions::default());
            let text = text.unwrap_or_default();
            match text.split_once(':') {
                Some((name, value)) => (property_name(name.trim()), value.trim().to_string()),
                None => (text, String::new()),
            }
        })
        .collect()
}

/// The browser reads the name of a property in any case; an own name only as written.
fn property_name(name: &str) -> String {
    if name.starts_with("--") {
        name.to_string()
    } else {
        name.to_ascii_lowercase()
    }
}

fn other_line(rule: &CssRule<'_>) -> u32 {
    let loc = match rule {
        CssRule::Keyframes(r) => r.loc,
        CssRule::Namespace(r) => r.loc,
        CssRule::FontFace(r) => r.loc,
        CssRule::FontPaletteValues(r) => r.loc,
        CssRule::FontFeatureValues(r) => r.loc,
        CssRule::Page(r) => r.loc,
        CssRule::CounterStyle(r) => r.loc,
        CssRule::MozDocument(r) => r.loc,
        CssRule::Nesting(r) => r.loc,
        CssRule::Viewport(r) => r.loc,
        CssRule::CustomMedia(r) => r.loc,
        CssRule::LayerStatement(r) => r.loc,
        CssRule::LayerBlock(r) => r.loc,
        CssRule::Property(r) => r.loc,
        CssRule::Scope(r) => r.loc,
        CssRule::StartingStyle(r) => r.loc,
        CssRule::ViewTransition(r) => r.loc,
        CssRule::PositionTry(r) => r.loc,
        CssRule::Unknown(r) => r.loc,
        _ => return 1,
    };
    loc.line + 1
}

fn other_name(rule: &CssRule<'_>) -> String {
    match rule {
        CssRule::Keyframes(_) => "@keyframes inside a rule".to_string(),
        CssRule::Namespace(_) => "@namespace".to_string(),
        CssRule::FontFace(_) => "@font-face".to_string(),
        CssRule::FontPaletteValues(_) => "@font-palette-values".to_string(),
        CssRule::FontFeatureValues(_) => "@font-feature-values".to_string(),
        CssRule::Page(_) => "@page".to_string(),
        CssRule::CounterStyle(_) => "@counter-style".to_string(),
        CssRule::MozDocument(_) => "@-moz-document".to_string(),
        CssRule::Nesting(_) => "@nest".to_string(),
        CssRule::Viewport(_) => "@viewport".to_string(),
        CssRule::CustomMedia(_) => "@custom-media".to_string(),
        CssRule::LayerStatement(_) | CssRule::LayerBlock(_) => "@layer".to_string(),
        CssRule::Property(_) => "@property".to_string(),
        CssRule::Scope(_) => "@scope".to_string(),
        CssRule::StartingStyle(_) => "@starting-style".to_string(),
        CssRule::ViewTransition(_) => "@view-transition".to_string(),
        CssRule::PositionTry(_) => "@position-try".to_string(),
        CssRule::Unknown(r) => format!("@{}", r.name),
        _ => "this rule".to_string(),
    }
}

#[cfg(test)]
mod tests;
