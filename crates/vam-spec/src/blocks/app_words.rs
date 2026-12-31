//! The words of the check for an app made of files (full-apps FA-R34). The sentences are those of
//! an app with `page.json`; where they name its files and parts, they name `queries.sql` and
//! `actions.sql` here. The line of an issue is one of `app.blocks`.

use super::issue::{Code, Issue};
use crate::app_files::App;

/// The words of the check, and what they are for an app made of files. A longer one stands before
/// a shorter one that is part of it.
const WORDS: [(&str, &str); 24] = [
    ("actions in page.json", "actions in actions.sql"),
    ("page.json action '", "actions.sql action '"),
    ("is not in page.json", "is not in actions.sql"),
    ("has no page.json to name it", "has no actions.sql to name it"),
    ("add it to page.json actions", "add it to actions.sql"),
    ("is required by page.json", "is required by actions.sql"),
    ("as in page.json", "as in actions.sql"),
    (
        "put it in the snapshot: compute totals and counts in the handler",
        "compute totals and counts in queries.sql",
    ),
    (
        "put it in the snapshot: compute values in the handler",
        "compute values in queries.sql",
    ),
    ("put it in the snapshot: use", "decide it in queries.sql: use"),
    ("put it in the snapshot", "compute it in queries.sql"),
    ("put the text in the snapshot", "give the text from queries.sql"),
    (
        "make the handler send [{value, label}] or a list of strings",
        "give a question in queries.sql the columns value and label",
    ),
    ("in the snapshot", "in queries.sql"),
    ("keep state in the handler", "keep state in the app's data"),
    ("field of the snapshot", "column in queries.sql"),
    ("data. (snapshot)", "data. (queries.sql)"),
    (
        "has no item schema (empty list in the sample?)",
        "has no known columns",
    ),
    // VAM makes these parts itself, so an author sees them only if VAM is at fault.
    (
        "no schema in page.json and no snapshot.json",
        "no known columns",
    ),
    ("page.json format", "the app's format"),
    ("page.json has no format", "the app has no format"),
    (
        "an app page needs a schema in page.json or a snapshot.json to check its data paths against",
        "the app's questions have no columns to check the data paths against",
    ),
    ("add \"schema\" to page.json, or commit snapshot.json", "publish again"),
    ("set \"format\": \"blocks/1\"", "publish again"),
];

/// The words that name `actions.sql`, for an app that has actions in `logic/` too.
const LOGIC_WORDS: [(&str, &str); 7] = [
    ("actions in actions.sql", "actions in the app"),
    ("actions.sql action '", "action '"),
    ("is not in actions.sql", "is not in actions.sql or logic/"),
    ("has no actions.sql to name it", "has no action to name it"),
    ("add it to actions.sql", "add it to actions.sql or logic/"),
    ("is required by actions.sql", "is required by its action"),
    ("as in actions.sql", "as in its action"),
];

/// Says `issue` in the words of an app made of files; `app` is what its files say, if they are
/// at hand.
pub(super) fn reword(issue: &mut Issue, app: Option<&App>) {
    let logic = app.is_some_and(|app| app.actions.iter().any(|a| a.logic.is_some()));
    let tools = app.is_some_and(|app| !app.tools.is_empty());
    let more: &[(&str, &str)] = if logic { &LOGIC_WORDS } else { &[] };
    for text in [&mut issue.message, &mut issue.fix] {
        for (old, new) in WORDS.iter().chain(more) {
            if text.contains(old) {
                *text = text.replace(old, new);
            }
        }
    }
    match issue.code {
        // With a `tools.json`, the names that the fault lists have its buttons too.
        Code::UnknownAction if !tools => {
            issue
                .fix
                .push_str("; buttons for connected tools are not in this part");
        }
        // Such an app has no files but its own, so none can be an image.
        Code::BadAsset => {
            issue.fix = "an app made of files has no image files; leave the image out".into();
        }
        _ => {}
    }
}
