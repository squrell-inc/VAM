//! Blocks (`blocks/1`): the short program an agent writes for a card or app page, and its checker.
//!
//! [`check`] parses a program, checks it against the component catalog, `page.json` and the
//! snapshot shape, and returns a [`Checked`] program or the [`Issue`]s found (made for one repair
//! round). It does no I/O of its own and evaluates nothing as script: files come only through the
//! caller's [`FileSource`]. Spec: `spec/features/page-protocol/3-blocks-compiler.md`; grammar:
//! `spec/page/blocks/reference.md`. Behind the cargo feature `blocks`, because `Html` blocks go
//! through `vam_page::clean`. The parser alone builds without it: the reader of an app made of
//! files uses it too.

#[cfg(feature = "blocks")]
mod app;
#[cfg(feature = "blocks")]
mod app_words;
#[cfg(feature = "blocks")]
mod ask;
#[cfg(feature = "blocks")]
mod catalog;
#[cfg(feature = "blocks")]
mod check;
#[cfg(feature = "blocks")]
pub mod design;
#[cfg(feature = "blocks")]
pub mod fill;
#[cfg(feature = "blocks")]
pub mod fit;
#[cfg(feature = "blocks")]
mod format;
#[cfg(feature = "blocks")]
pub mod holes;
#[cfg(feature = "blocks")]
mod html;
#[cfg(feature = "blocks")]
mod icons;
mod issue;
#[cfg(feature = "blocks")]
pub mod layout;
mod lex;
#[cfg(feature = "blocks")]
mod look;
mod model;
pub(crate) mod origin;
pub(crate) mod own;
mod parse;
#[cfg(feature = "blocks")]
mod parts;
#[cfg(feature = "blocks")]
mod print;
#[cfg(feature = "blocks")]
mod render;
#[cfg(feature = "blocks")]
mod schema;
#[cfg(feature = "blocks")]
mod style;
#[cfg(feature = "blocks")]
mod svg;
#[cfg(feature = "blocks")]
mod template;

#[cfg(test)]
mod tests;

#[cfg(feature = "blocks")]
pub use app::LOOK_WARNING;
#[cfg(feature = "blocks")]
pub use app::{check_app_page, check_app_screen, draw_app_open, draw_app_page, share_look};
#[cfg(feature = "blocks")]
pub(crate) use app::{draw_app_issues, look_warning};
#[cfg(feature = "blocks")]
pub use catalog::{
    catalog, catalog_digest, parse_catalog, Catalog, Component, PropSpec, PropType, CATALOG_JSON,
};
#[cfg(feature = "blocks")]
#[cfg(feature = "blocks")]
pub(crate) use check::screens::targets_of;
#[cfg(feature = "blocks")]
pub use check::screens::{check_screen, screen_targets};
#[cfg(feature = "blocks")]
pub use check::{Limits, MAX_CHOICES};
pub use issue::{Code, Failed, Issue, Severity, MAX_ISSUES};
pub use model::{Call, Define, Expr, ExprKind, MapEntry, Named, PathRoot, Program, Stmt};
pub use parse::parse;
pub(crate) use parse::{
    parse_blocks, parse_inner, parse_inner_in, valid_name, MAX_APP_SOURCE_BYTES,
};
#[cfg(feature = "blocks")]
pub use parts::Parts;
#[cfg(feature = "blocks")]
pub use print::{print_css, PrintCssError, MAX_PRINT_CSS_BYTES};
#[cfg(feature = "blocks")]
pub use render::{
    draw, draw_once, files_of_all_rows, render, render_at, render_with_print, with_here,
    CrowdedFilter, Drawn, Refused, Theme, HOST_CSS,
};
#[cfg(feature = "blocks")]
pub use schema::infer_schema;
#[cfg(feature = "blocks")]
pub use vam_page::FileSource;

#[cfg(feature = "blocks")]
use serde_json::Value;

#[cfg(feature = "blocks")]
/// The format id in `page.json` `format`.
pub const FORMAT_ID: &str = "blocks/1";

#[cfg(feature = "blocks")]
/// The valid tone names (one list: the org theme and Blocks share it).
pub const TONES: &[&str] = &[
    "neutral", "info", "success", "warning", "danger", "accent", "muted",
];

#[cfg(feature = "blocks")]
/// A card (a dashboard tile) or an app page: the caps differ (grammar.md section 12).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Card,
    App,
}

#[cfg(feature = "blocks")]
impl Kind {
    pub fn as_str(self) -> &'static str {
        match self {
            Kind::Card => "card",
            Kind::App => "app",
        }
    }
}

#[cfg(feature = "blocks")]
/// Options for one [`check`].
#[derive(Clone, Copy)]
pub struct CheckOptions<'a> {
    pub kind: Kind,
    /// The caller's read-only workspace file source: `Html` images and `Image` files are looked up
    /// in it. When absent, `Image` paths are checked for shape only and `Html` cannot load files.
    pub files: Option<&'a dyn FileSource>,
    /// The app made of files that the program belongs to: the issues then name its files and not
    /// those of an app with `page.json` (full-apps FA-R34).
    pub app: Option<&'a crate::app_files::App>,
    /// The program was published before and is checked again to be drawn: what only the writing
    /// of a page refuses in an `Html` block is left out of the drawing instead.
    pub stored: bool,
}

#[cfg(feature = "blocks")]
impl CheckOptions<'_> {
    pub fn new(kind: Kind) -> Self {
        CheckOptions {
            kind,
            files: None,
            app: None,
            stored: false,
        }
    }
}

#[cfg(feature = "blocks")]
/// A program that passed `check`.
#[derive(Debug, Clone, PartialEq)]
pub struct Checked {
    pub program: Program,
    pub kind: Kind,
    /// The schema the data paths were checked against, when there was one.
    pub schema: Option<Value>,
    /// Action names the program uses, in first-use order.
    pub actions: Vec<String>,
    /// The ones the page asks the person about: a `Form` or `Button` that uses the action, a row
    /// button included, has a `confirm` or the tone "danger".
    pub asking_actions: Vec<String>,
    /// The ones that `page.json` keeps for approvers: the drawn page marks their buttons
    /// (TA-R175).
    pub approver_actions: Vec<String>,
    /// The `page.json` starts the core of an app made of files, so the data may name lists that
    /// are cut (FA-R48). The data of other pages is theirs alone.
    pub made_of_files: bool,
    /// Never blocking; at most [`MAX_ISSUES`].
    pub warnings: Vec<Issue>,
    /// How many warnings were left out of `warnings`.
    pub warnings_omitted: usize,
    /// SHA-256 of the catalog file, for lane 2 to store per page version.
    pub catalog_digest: String,
    /// Where the lines of `program` lead (full-apps FA-R314).
    pub origins: origin::Origins,
    /// The actions marked `:ask` of an app made of files: the page always asks before it sends
    /// one (full-apps FA-R320).
    pub asked_first: Vec<String>,
    /// The HTML parts of the app (FA-R316). Its `mode` says what an open does with one that
    /// can't be filled.
    pub parts: Parts,
    /// The classes that the app's CSS uses: a drawing writes no other (full-apps FA-R331).
    pub classes: std::collections::BTreeSet<String>,
    /// Whether the app's design reads a house name, so the page gets them (full-apps FA-R337).
    pub house_names: bool,
    /// The app's design as the checker passed it, the same for every screen of a version
    /// (full-apps FA-R343): only [`design::check`] makes one.
    pub design: Option<vam_page::Design>,
    /// The programs of all screens by name, of an app with screens: the page gets the look of
    /// them all (full-apps FA-R267). Empty: the look of `program` alone.
    pub look: Vec<(String, Program)>,
}

#[cfg(feature = "blocks")]
#[cfg(feature = "blocks")]
/// Checks a program. `manifest` is `page.json` (absent for a card with no actions), `snapshot` is
/// `snapshot.json`: its shape is the schema when `page.json` has no `schema`.
pub fn check(
    program: &str,
    manifest: Option<&Value>,
    snapshot: Option<&Value>,
    opts: &CheckOptions<'_>,
) -> Result<Checked, Failed> {
    let schema = match manifest.and_then(|m| m.get("schema")) {
        Some(s) if s.is_object() => Some(s.clone()),
        _ => snapshot.map(infer_schema),
    };
    check_with_schema(program, manifest, schema, opts)
}

#[cfg(feature = "blocks")]
pub(crate) fn check_with_schema(
    program: &str,
    manifest: Option<&Value>,
    schema: Option<Value>,
    opts: &CheckOptions<'_>,
) -> Result<Checked, Failed> {
    check_asking(program, manifest, schema, opts).0
}

#[cfg(feature = "blocks")]
/// The own blocks that can be used, and what is wrong with their names: one that is a piece of
/// VAM can't, and one that nothing uses only warns (FA-R310, FA-R314).
pub(crate) fn judged_own<'a>(
    cat: &Catalog,
    own: &'a [crate::app_files::OwnBlock],
) -> (Vec<&'a crate::app_files::OwnBlock>, Vec<Issue>) {
    let mut blocks = Vec::new();
    let mut issues = Vec::new();
    for block in own {
        let name = block.name.as_str();
        let piece = cat.component(name).is_some() || cat.aliases.contains_key(name);
        let (severity, code, message, fix) = if piece {
            (
                Severity::Error,
                Code::DuplicateName,
                format!("`{name}` is the name of a piece of VAM"),
                "give the own block another name",
            )
        } else if !block.used {
            (
                Severity::Warning,
                Code::Unused,
                format!("the own block `{name}` is not used"),
                "use it, or remove it",
            )
        } else {
            blocks.push(block);
            continue;
        };
        let mut issue = Issue::new(severity, code, "/", block.line, 0, message, fix);
        issue.file = Some(block.file.clone());
        issues.push(issue);
        if !piece {
            blocks.push(block);
        }
    }
    (blocks, issues)
}

#[cfg(feature = "blocks")]
/// [`check_with_schema`], and the actions that the page asks about, which a program with errors
/// has too.
pub(crate) fn check_asking(
    program: &str,
    manifest: Option<&Value>,
    schema: Option<Value>,
    opts: &CheckOptions<'_>,
) -> (Result<Checked, Failed>, Vec<String>) {
    let fail = |mut issues: Vec<Issue>| {
        if let Some(app) = opts.app {
            issues
                .iter_mut()
                .for_each(|i| app_words::reword(i, Some(app)));
        }
        let (issues, omitted) = issue::cap_issues(issues);
        (Err(Failed { issues, omitted }), Vec::new())
    };
    let top = |code, message: String, fix: &str| {
        Issue::new(Severity::Error, code, "/", 0, 0, message, fix)
    };
    let cat = match catalog() {
        Ok(c) => c,
        Err(e) => {
            return fail(vec![top(
                Code::Syntax,
                format!("the catalog file is not readable: {e}"),
                "",
            )])
        }
    };
    let mut issues: Vec<Issue> = Vec::new();
    if let Some(m) = manifest {
        match m.get("format").and_then(Value::as_str) {
            Some(FORMAT_ID) => {}
            other => issues.push(top(
                Code::UnsupportedFormat,
                match other {
                    Some(f) => format!("page.json format '{f}' is not supported"),
                    None => "page.json has no format".to_string(),
                },
                &format!("set \"format\": \"{FORMAT_ID}\""),
            )),
        }
    }
    let lim = Limits::of(opts.kind);
    if program.len() > lim.bytes {
        issues.push(top(
            Code::TooMany,
            format!(
                "file is {} bytes; the {} limit is {}",
                program.len(),
                opts.kind.as_str(),
                lim.bytes
            ),
            "simplify the page",
        ));
        return fail(issues);
    }
    let own = opts.app.filter(|app| !app.blocks.is_empty());
    let read = match own {
        Some(_) => parse_blocks(program).map(|(program, _)| program),
        None => parse(program),
    };
    let mut prog = match read {
        Ok(p) => p,
        Err(pe) => {
            issues.push(Issue::new(
                Severity::Error,
                pe.code,
                "/",
                pe.line,
                pe.col,
                pe.message,
                pe.fix,
            ));
            return fail(issues);
        }
    };
    let mut origins = origin::Origins::default();
    let mut parts = Parts::default();
    if let Some(app) = own {
        let (blocks, wrong) = judged_own(cat, &app.blocks);
        issues.extend(wrong);
        let (read, wrong) = Parts::read(&blocks);
        parts = read;
        issues.extend(wrong);
        let screens = app.screens.iter().map(|s| s.name.as_str()).collect();
        let named = app.design.is_some();
        match own::expand(&blocks, &screens, &[("app.blocks", &prog)], named) {
            Ok(mut done) => {
                origins = done.origins;
                prog = done.programs.pop().unwrap_or(prog);
            }
            Err(wrong) => {
                issues.extend(wrong);
                return fail(issues);
            }
        }
    }
    let mut ck = check::Checker::new(
        &prog.stmts,
        cat,
        opts.kind,
        manifest,
        schema.clone(),
        opts.files,
    );
    // An app made of files may have more actions than one with its own `page.json`.
    let made_of_files = manifest
        .and_then(|m| m.pointer("/handler/command"))
        .is_some_and(|c| *c == serde_json::json!([crate::small_app::COMMAND]));
    if opts.app.is_some() || made_of_files {
        ck.lim.actions = crate::app_manifest::MAX_SMALL_ACTIONS;
    }
    ck.parts = Some(&parts);
    // `class:` belongs to apps made of files (full-apps FA-R330): others keep "has no prop".
    let made_of_files = manifest
        .and_then(|m| m.pointer("/handler/command"))
        .is_some_and(|c| *c == serde_json::json!([crate::small_app::COMMAND]));
    ck.classes = made_of_files || opts.app.is_some();
    ck.stored = opts.stored;
    ck.designed = opts.app.is_some_and(|app| app.design.is_some());
    ck.run();
    let found = origins.resolve_all(std::mem::take(&mut ck.issues));
    let used = ck.used_actions.clone();
    let asking = std::mem::take(&mut ck.asking_actions);
    issues.extend(found);
    if schema.is_none() {
        match opts.kind {
            Kind::App => issues.push(top(
                Code::MissingProp,
                "an app page needs a schema in page.json or a snapshot.json to check its data paths against".into(),
                "add \"schema\" to page.json, or commit snapshot.json",
            )),
            Kind::Card => issues.push(Issue::new(
                Severity::Warning,
                Code::Unchecked,
                "/",
                0,
                0,
                "no schema in page.json and no snapshot.json; data paths not checked",
                "",
            )),
        }
    }
    let has_error = issues.iter().any(|i| i.severity == Severity::Error);
    if let Some(app) = opts.app {
        issues
            .iter_mut()
            .for_each(|i| app_words::reword(i, Some(app)));
    }
    let (issues, omitted) = issue::cap_issues(issues);
    if has_error {
        return (Err(Failed { issues, omitted }), asking);
    }
    let asked_first = manifest
        .filter(|_| made_of_files || !parts.is_empty())
        .map_or_else(Vec::new, marked_ask);
    let designs = made_of_files || opts.app.is_some();
    let (classes, house_names) = design_of(&prog, &parts, opts.app, designs);
    let checked = Checked {
        program: prog,
        kind: opts.kind,
        schema,
        actions: used,
        asking_actions: asking.clone(),
        approver_actions: manifest.map_or_else(Vec::new, marked_approvers),
        made_of_files,
        warnings: issues,
        warnings_omitted: omitted,
        catalog_digest: catalog_digest(),
        origins,
        asked_first,
        parts,
        classes,
        house_names,
        design: None,
        look: Vec::new(),
    };
    (Ok(checked), asking)
}

#[cfg(feature = "blocks")]
/// The actions that a button or form of `program` asks the person about with `confirm`, under the
/// `page.json` it came with. A program that does not parse has none.
pub fn confirming_actions(program: &str, manifest: &Value) -> Vec<String> {
    let (Ok(cat), Ok(prog)) = (catalog(), parse(program)) else {
        return Vec::new();
    };
    let schema = manifest.get("schema").cloned();
    let (kind, stmts) = (Kind::App, &prog.stmts);
    let mut ck = check::Checker::new(stmts, cat, kind, Some(manifest), schema, None);
    ck.run();
    ck.confirming_actions
}

#[cfg(feature = "blocks")]
/// What a drawing needs to know of the design: the classes it may write, and whether the page
/// gets the house names. The ready effects need no design (full-apps FA-R341).
pub(crate) fn design_of(
    program: &Program,
    parts: &Parts,
    app: Option<&crate::app_files::App>,
    designs: bool,
) -> (std::collections::BTreeSet<String>, bool) {
    let mut classes = design::used(app);
    if designs {
        classes.extend(
            style::effects_of(program, parts)
                .into_iter()
                .map(String::from),
        );
    }
    let house_names = app.and_then(|app| app.design.as_ref()).is_some_and(|d| {
        let mut texts = d.files.iter().map(|(_, text)| text).chain(d.print.as_ref());
        texts.any(|text| text.contains(style::HOUSE_PREFIX))
    });
    (classes, house_names)
}

#[cfg(feature = "blocks")]
/// The actions that `page.json` marks for approvers only.
fn marked_approvers(manifest: &Value) -> Vec<String> {
    let actions = manifest.get("actions").and_then(Value::as_object);
    actions
        .into_iter()
        .flatten()
        .filter(|(_, def)| crate::app_manifest::approvers_only(def))
        .map(|(name, _)| name.clone())
        .collect()
}

#[cfg(feature = "blocks")]
/// The actions that `page.json` marks to be asked first.
fn marked_ask(manifest: &Value) -> Vec<String> {
    let actions = manifest.get("actions").and_then(Value::as_object);
    actions
        .into_iter()
        .flatten()
        .filter(|(_, action)| action.get("askFirst") == Some(&Value::Bool(true)))
        .map(|(name, _)| name.clone())
        .collect()
}
