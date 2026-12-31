//! The check of an app with screens: every screen with its frame (full-apps FA-R245, FA-R253).

use std::collections::{BTreeMap, BTreeSet, HashSet};

use super::*;
use crate::app_files::Body;
use crate::blocks::{check_screen, look_warning, screen_targets, targets_of, Code, Failed};

/// [`super::page_faults`] for an app with screens: the program of the first screen with the
/// warnings of all, or at most 20 faults of all, by file and line.
pub(super) fn page_faults(
    files: &Files,
    app: &App,
    page_json: &Value,
    opts: &CheckOptions<'_>,
    tried: &[Map<String, Value>],
    mut styled: Styled,
) -> Result<Checked, Vec<Fault>> {
    let text = |file: &str| files.get(file).map(String::as_str).unwrap_or_default();
    let frame = text(SCREEN);
    let mut first = None;
    let mut all = Vec::new();
    let mut used = BTreeSet::new();
    let mut asking = BTreeSet::new();
    let mut faults = Vec::new();
    let mut warnings: Vec<Issue> = Vec::new();
    let mut said = HashSet::new();
    let first_name = app.first.as_ref().or(app.screens.first().map(|s| &s.name));

    for screen in &app.screens {
        let (checked, asks) =
            check_screen(frame, text(&screen.file), &screen.name, page_json, opts);
        asking.extend(asks);
        // A fault of the frame comes once, not once for each screen.
        match checked {
            Ok(mut checked) => {
                checked.design = styled.design.clone();
                for fault in tried_faults(&checked, tried, Some(&place(screen))) {
                    if said.insert((
                        Some(fault.file.clone()),
                        fault.line.unwrap_or(0),
                        fault.wrong.clone(),
                    )) {
                        faults.push(fault);
                    }
                }
                used.extend(checked.actions.iter().cloned());
                all.push((screen.name.clone(), checked.clone()));
                warnings.extend(
                    checked
                        .warnings
                        .iter()
                        .filter(|i| new(&mut said, i))
                        .cloned(),
                );
                if Some(&screen.name) == first_name {
                    first = Some(checked);
                }
            }
            Err(Failed { issues, .. }) => faults.extend(
                issues
                    .into_iter()
                    .filter(|i| i.severity == Severity::Error && new(&mut said, i))
                    .map(screen_fault),
            ),
        }
    }

    let asking: Vec<String> = asking.into_iter().collect();
    faults.extend(mark_faults(app, &asking));
    faults.append(&mut styled.faults);
    faults.sort_by(|a, b| (&a.file, a.line).cmp(&(&b.file, b.line)));
    faults.truncate(MAX_FAULTS);
    let Some(mut checked) = first.filter(|_| faults.is_empty()) else {
        return Err(faults);
    };

    // With actions in `logic/` too, the file is not named.
    let logic = app.actions.iter().any(|a| a.logic.is_some());
    let what = if logic { "" } else { "actions.sql " };
    for action in app.actions.iter().filter(|a| !used.contains(&a.name)) {
        warnings.push(Issue::new(
            Severity::Warning,
            Code::UnusedAction,
            "/",
            0,
            0,
            format!(
                "{what}action '{}' is not used by any Form or Button",
                action.name
            ),
            "",
        ));
    }
    // These first, so that a publish's short list of warnings keeps them.
    warnings.splice(0..0, styled.warnings);
    if let Some(warning) = look_warning(&mut checked, all, &NoFiles) {
        warnings.insert(0, warning);
    }
    warnings.extend(unreachable(files, app));
    checked.actions = used.into_iter().collect();
    checked.asking_actions = asking;
    checked.warnings = warnings;
    Ok(checked)
}

/// For each screen, which screens have a move that leads to it, also through an own block that
/// they use; `app.blocks` for the frame (full-apps FA-R393).
pub(super) fn links(files: &Files, app: &App) -> BTreeMap<String, BTreeSet<String>> {
    let mut links: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    let pages = app
        .screens
        .iter()
        .map(|s| (s.name.as_str(), s.file.as_str()));
    for (from, file) in pages.chain([(SCREEN, SCREEN)]) {
        let source = files.get(file).map(String::as_str).unwrap_or_default();
        let mut targets = screen_targets(source);
        for block in &app.blocks {
            if !source.contains(&format!("{}(", block.name)) {
                continue;
            }
            match &block.body {
                Body::Blocks(body) => targets_of(body, &mut targets),
                Body::Html(text) => {
                    targets.extend(app.screens.iter().map(|s| s.name.clone()).filter(|name| {
                        ['"', '\'']
                            .iter()
                            .any(|q| text.contains(&format!("go_{name}{q}")))
                    }));
                }
            }
        }
        for target in targets.into_iter().filter(|target| target != from) {
            links.entry(target).or_default().insert(from.to_string());
        }
    }
    links
}

/// Whether this issue is not said yet.
fn new(said: &mut HashSet<(Option<String>, u32, String)>, issue: &Issue) -> bool {
    said.insert((issue.file.clone(), issue.line, issue.message.clone()))
}

/// The place that a screen is tried at: its defaults, and nothing for each value without one.
fn place(screen: &Screen) -> At {
    let values = screen.values.iter().map(|value| {
        let stand_in = match value.kind {
            ValueKind::Text => json!(""),
            ValueKind::Date => json!("2026-01-01"),
            ValueKind::Boolean => json!(false),
            ValueKind::List => Value::Null,
            ValueKind::Integer | ValueKind::Number => json!(0),
        };
        (
            value.name.clone(),
            value.default.clone().unwrap_or(stand_in),
        )
    });
    At {
        screen: screen.name.clone(),
        values: values.collect(),
        menu: None,
        back: false,
    }
}

/// A warning for each screen that no menu entry and no move from the first screen leads to
/// (FA-R245). The frame stands around every screen, so its moves count from all of them.
fn unreachable(files: &Files, app: &App) -> Vec<Issue> {
    let targets = |file: &str| {
        files
            .get(file)
            .map(|s| screen_targets(s))
            .unwrap_or_default()
    };
    let routes: BTreeMap<&str, &Screen> =
        app.screens.iter().map(|s| (s.name.as_str(), s)).collect();
    let mut found: BTreeSet<String> = app
        .screens
        .iter()
        .filter(|s| s.in_menu || Some(&s.name) == app.first.as_ref())
        .map(|s| s.name.clone())
        .collect();
    found.extend(targets(SCREEN));
    // A move in an HTML part leads there too, whichever screen uses the part.
    for block in &app.blocks {
        if let Body::Blocks(body) = &block.body {
            let mut moves = Vec::new();
            targets_of(body, &mut moves);
            found.extend(moves);
        }
        if let Body::Html(text) = &block.body {
            let moves = routes.keys().filter(|name| {
                ['"', '\'']
                    .iter()
                    .any(|q| text.contains(&format!("go_{name}{q}")))
            });
            found.extend(moves.map(|name| name.to_string()));
        }
    }
    let mut open: Vec<String> = found.iter().cloned().collect();
    while let Some(name) = open.pop() {
        let Some(screen) = routes.get(name.as_str()) else {
            continue;
        };
        for next in targets(&screen.file) {
            if found.insert(next.clone()) {
                open.push(next);
            }
        }
    }
    app.screens
        .iter()
        .filter(|s| !found.contains(&s.name))
        .map(|s| {
            let mut issue = Issue::new(
                Severity::Warning,
                Code::Unused,
                "/",
                1,
                1,
                format!(
                    "no menu entry, Go or form leads to the screen `{}` from the first screen",
                    s.name
                ),
                "add a Go to it, or remove the file",
            );
            issue.file = Some(s.file.clone());
            issue
        })
        .collect()
}
