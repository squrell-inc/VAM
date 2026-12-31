//! The check and the drawing of an app page, as a page open does them (AP-R35, PG-R47).
//!
//! `vamd` opens a published version with these, and `vam-doc app-page` draws the copy that
//! `try_app` tests with them (UA-R51), so "the page opens" means the same in both.

use serde_json::Value;
use vam_page::{CleanPage, FileSource};

use super::{
    app_words, check, check_screen, render_with_print, CheckOptions, Checked, Issue, Kind, Theme,
};

fn issues_text(issues: &[Issue]) -> String {
    issues
        .iter()
        .map(Issue::to_text)
        .collect::<Vec<_>>()
        .join("\n")
}

/// Checks an app's program against its `page.json` and the data it is about to show. The error
/// is the fault's text.
pub fn check_app_page(
    program: &str,
    page_json: &Value,
    data: Option<&Value>,
    files: &dyn FileSource,
) -> Result<Checked, String> {
    let opts = CheckOptions {
        kind: Kind::App,
        files: Some(files),
        app: None,
    };
    check(program, Some(page_json), data, &opts).map_err(|f| f.to_text())
}

/// [`check_app_page`] for the screen `name` of an app with screens: the frame and that screen,
/// against the pinned `page.json` (full-apps FA-R256).
pub fn check_app_screen(
    frame: &str,
    screen: &str,
    name: &str,
    page_json: &Value,
    files: &dyn FileSource,
) -> Result<Checked, String> {
    let opts = CheckOptions {
        kind: Kind::App,
        files: Some(files),
        app: None,
    };
    let (checked, _) = check_screen(frame, screen, name, page_json, &opts);
    checked.map_err(|f| f.to_text())
}

/// Gives the screen `checked` the look of all `screens`, itself among them, each by its name and
/// as [`check_app_screen`] gave it (full-apps FA-R267).
pub fn share_look(checked: &mut Checked, screens: Vec<(String, Checked)>) {
    checked.look = screens
        .into_iter()
        .map(|(name, screen)| (name, screen.program))
        .collect();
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
    let empty = Value::Object(Default::default());
    render_with_print(checked, data.unwrap_or(&empty), theme, files, print_css)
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
