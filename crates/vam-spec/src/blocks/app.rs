//! The check and the drawing of an app page, as a page open does them (AP-R35, PG-R47).
//!
//! `vamd` opens a published version with these, and `vam-doc app-page` draws the copy that
//! `try_app` tests with them (UA-R51), so "the page opens" means the same in both.

use serde_json::Value;
use vam_page::{CleanPage, FileSource};

use super::check::screens::check_screen_own;
use super::fill::Mode;
use super::render::look_refused;
use super::{
    app_words, check, draw, render_with_print, CheckOptions, Checked, Code, Failed, Issue, Kind,
    Severity, Theme,
};
use crate::app_files::{App, OwnBlock};

fn issues_text(issues: &[Issue]) -> String {
    issues
        .iter()
        .map(Issue::to_text)
        .collect::<Vec<_>>()
        .join("\n")
}

/// Checks an app's program against its `page.json` and the data it is about to show. The error
/// is the fault's text. `blocks` are the own blocks of an app made of files; a part that can't
/// be filled leaves its place empty (full-apps FA-R321).
pub fn check_app_page(
    program: &str,
    page_json: &Value,
    data: Option<&Value>,
    files: &dyn FileSource,
    blocks: &[OwnBlock],
) -> Result<Checked, String> {
    let own = App {
        blocks: blocks.to_vec(),
        ..App::default()
    };
    let opts = CheckOptions {
        kind: Kind::App,
        files: Some(files),
        // Only an app with own blocks is read as one made of files here.
        app: (!blocks.is_empty()).then_some(&own),
        stored: true,
    };
    let checked = check(program, Some(page_json), data, &opts);
    opened(checked)
}

/// [`check_app_page`] for the screen `name` of an app with screens: the frame and that screen,
/// against the pinned `page.json` (full-apps FA-R256).
pub fn check_app_screen(
    frame: &str,
    screen: &str,
    name: &str,
    page_json: &Value,
    files: &dyn FileSource,
    blocks: &[OwnBlock],
) -> Result<Checked, String> {
    let opts = CheckOptions {
        kind: Kind::App,
        files: Some(files),
        app: None,
        stored: true,
    };
    let (checked, _) = check_screen_own(frame, screen, name, page_json, &opts, blocks);
    opened(checked)
}

fn opened(checked: Result<Checked, Failed>) -> Result<Checked, String> {
    let mut checked = checked.map_err(|f| f.to_text())?;
    checked.parts.mode = Mode::Open;
    Ok(checked)
}

/// Gives the screen `checked` the look of all `screens`, itself among them, each by its name and
/// as [`check_app_screen`] gave it (full-apps FA-R267).
pub fn share_look(checked: &mut Checked, screens: Vec<(String, Checked)>) {
    checked.look = screens
        .into_iter()
        .map(|(name, screen)| (name, screen.program))
        .collect();
}

/// The start of the warning of [`look_warning`].
pub const LOOK_WARNING: &str = "all screens together are over a limit";

/// A warning when the screens can't share one look (full-apps FA-R267): it says what is over.
pub(crate) fn look_warning(
    checked: &mut Checked,
    screens: Vec<(String, Checked)>,
    files: &dyn FileSource,
) -> Option<Issue> {
    share_look(checked, screens);
    let over = look_refused(checked, files);
    checked.look = Vec::new();
    Some(Issue::new(
        Severity::Warning,
        Code::TooMany,
        "/",
        0,
        0,
        format!(
            "{LOOK_WARNING}, so each screen keeps its own look and a screen change flashes ({})",
            over?
        ),
        "use fewer or smaller Html styles, images and fonts",
    ))
}

/// Draws a checked app page with `data` (none is the empty state) and, when given, the app's own
/// print style. The error is the fault's text.
pub fn draw_app_page(
    checked: &Checked,
    data: Option<&Value>,
    theme: &Theme,
    files: &dyn FileSource,
    print_css: Option<&str>,
) -> Result<CleanPage, String> {
    draw_app_open(checked, data, theme, files, print_css).map(|(page, _)| page)
}

/// [`draw_app_page`] with the HTML parts whose place stayed empty, to be logged (FA-R321).
pub fn draw_app_open(
    checked: &Checked,
    data: Option<&Value>,
    theme: &Theme,
    files: &dyn FileSource,
    print_css: Option<&str>,
) -> Result<(CleanPage, Vec<Issue>), String> {
    let empty = Value::Object(Default::default());
    draw(checked, data.unwrap_or(&empty), theme, files, print_css)
        .map(|drawn| (drawn.page, drawn.left_empty))
        .map_err(|issues| issues_text(&issues))
}

/// [`draw_app_page`] for an app made of files: the issues themselves, in that app's words
/// (full-apps FA-R92).
pub(crate) fn draw_app_issues(
    checked: &Checked,
    data: &Value,
    theme: &Theme,
    files: &dyn FileSource,
) -> Result<CleanPage, Vec<Issue>> {
    render_with_print(checked, data, theme, files, None).map_err(|mut issues| {
        issues.iter_mut().for_each(|i| app_words::reword(i, false));
        issues
    })
}
