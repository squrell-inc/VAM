//! The files of the folders `screens/`, `queries/`, `actions/` (full-apps FA-R240) and `parts/`
//! (FA-R310), and how many files an app may have (FA-R241).

use super::fault::{Bad, Faults};
use super::{change_name, is_app_file, Files};

const SCREENS: &str = "screens";
const QUERIES: &str = "queries";
const ACTIONS: &str = "actions";
const PARTS: &str = "parts";
const DESIGN: &str = "design";
/// Each folder with the end of its files and the name of an example.
const FOLDERS: [(&str, &str, &str); 6] = [
    (SCREENS, ".blocks", "people"),
    (QUERIES, ".sql", "people"),
    (ACTIONS, ".sql", "people"),
    (PARTS, ".blocks", "person_card"),
    (PARTS, ".html", "stage_bar"),
    (DESIGN, ".css", "app"),
];

/// Most files of an app, the change files not counted, and most screens (FA-R241).
pub const MAX_FILES: usize = 100;
pub const MAX_SCREENS: usize = 40;

/// The name of `file` when it is a file of `folder`: `[a-z][a-z0-9_]{0,31}`.
fn stem<'a>(file: &'a str, folder: &str, end: &str) -> Option<&'a str> {
    let name = file
        .strip_prefix(folder)?
        .strip_prefix('/')?
        .strip_suffix(end)?;
    let good = name.len() <= 32
        && name.starts_with(|c: char| c.is_ascii_lowercase())
        && name
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_');
    good.then_some(name)
}

/// The name of the screen that `file` is: `people` for `screens/people.blocks`.
pub fn screen_name(file: &str) -> Option<&str> {
    stem(file, SCREENS, ".blocks")
}

/// Whether `file` is `parts/<name>.blocks`.
pub(super) fn is_blocks_part(file: &str) -> bool {
    stem(file, PARTS, ".blocks").is_some()
}

/// Whether `file` is `parts/<name>.html`.
pub(super) fn is_html_part(file: &str) -> bool {
    stem(file, PARTS, ".html").is_some()
}

/// Whether `file` is a file of one of the folders.
pub(super) fn is_folder_file(file: &str) -> bool {
    FOLDERS
        .iter()
        .any(|(folder, end, _)| stem(file, folder, end).is_some())
}

/// What is wrong with a name that is in one of the folders and is no file of it.
pub(super) fn wrong_name(file: &str) -> Option<Bad> {
    let (first, _) = file.split_once('/')?;
    let (folder, end, example) = FOLDERS.iter().find(|(folder, _, _)| *folder == first)?;
    let what = folder.strip_suffix('s').unwrap_or(folder);
    Some(Bad::new(
        format!("not the name of a file of {folder}/ ({what} file)"),
        format!(
            "Name it like {folder}/{example}{end}: a small letter, then up to 31 of a-z, 0-9 and _."
        ),
    ))
}

/// The SQL files of one kind that are there, `queries.sql` first and then those of `queries/` by
/// name, each with its text.
pub(super) fn sources<'a>(files: &'a Files, single: &str) -> Vec<(&'a str, &'a str)> {
    let folder = single.strip_suffix(".sql").unwrap_or(single);
    let one = files.get_key_value(single).into_iter();
    let more = files
        .iter()
        .filter(|(name, _)| stem(name, folder, ".sql").is_some());
    one.chain(more)
        .map(|(name, text)| (name.as_str(), text.as_str()))
        .collect()
}

/// The faults of too many files and too many screens.
pub(super) fn count(files: &Files, faults: &mut Faults) {
    let counted = files
        .keys()
        .filter(|name| is_app_file(name) && change_name(name).is_none());
    if let Some(name) = counted.clone().nth(MAX_FILES) {
        let bad = Bad::new(
            format!("an app has at most {MAX_FILES} files, not counting changes/"),
            "Join some of them.",
        );
        faults.push(bad.at(name, None, None));
    }
    let mut screens = counted.filter(|name| screen_name(name).is_some());
    if let Some(name) = screens.nth(MAX_SCREENS) {
        let bad = Bad::new(
            format!("an app has at most {MAX_SCREENS} screens"),
            "Remove some, or join two into one.",
        );
        faults.push(bad.at(name, None, None));
    }
}
