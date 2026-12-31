//! The design of an app (full-apps FA-R333): the files of `design/`, and the rules of class
//! names (FA-R330, FA-R332). Each file is read alone and no text of one is joined to another.
//! Only the `@import` lines at the top are judged here.

use std::collections::{BTreeMap, BTreeSet};

use once_cell::sync::Lazy;
use serde_json::Value;

use super::fault::{near, Bad, Faults};
use super::{App, Files};

/// Most bytes of the files of `design/` together.
pub const MAX_DESIGN_BYTES: usize = 64 * 1024;
/// The file that the design starts with.
pub const APP_CSS: &str = "design/app.css";
/// The style for paper (FA-R345). Nothing brings it in.
pub const PRINT_CSS: &str = "design/print.css";
const FOLDER: &str = "design/";

/// The named argument of a piece or a use.
pub(crate) const CLASS: &str = "class";
/// The `class:` of a use of an own block, on what the block made. No agent can write a `~`.
pub(crate) const USE_CLASS: &str = "~class";
/// The name of the own block that made a piece.
pub(crate) const USE_NAME: &str = "~own";

/// How the names of VAM start.
const RESERVED: [&str; 3] = ["vam-", "at-", "fx-"];
/// The effects that VAM gives (FA-R341).
pub(crate) const EFFECTS: [&str; 3] = ["fx-rise", "fx-draw", "fx-lift"];

/// The names of the pieces, `spec/page/blocks/names.json`.
pub(crate) static PIECES: Lazy<BTreeMap<String, Value>> = Lazy::new(|| {
    serde_json::from_str(include_str!("../../../../spec/page/blocks/names.json"))
        .unwrap_or_default()
});

/// Whether VAM has no selector of its own for the piece, so that the page gets its name as a
/// class. So does a name that is no piece: an HTML part.
pub(crate) fn is_bare_piece(name: &str) -> bool {
    PIECES.get(name).is_none_or(|p| p.get("is").is_none())
}

/// What the files of `design/` say.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Design {
    /// `app.css` and what it brings in, each once, in the order of the CSS: name and text.
    pub files: Vec<(String, String)>,
    /// The text of `design/print.css`.
    pub print: Option<String>,
    /// The classes that the selectors name.
    pub classes: BTreeSet<String>,
}

pub(crate) fn is_class_arg(name: &str) -> bool {
    name == CLASS || name.starts_with('~')
}

/// Small letters, with `-` for all but letters and digits (FA-R330).
pub fn made_small(value: &str) -> String {
    value
        .chars()
        .flat_map(|c| {
            let c = if c.is_alphanumeric() { c } else { '-' };
            c.to_lowercase()
                .filter(|c| c.is_alphanumeric() || *c == '-')
        })
        .collect()
}

/// Whether a class of the files may stand in a page at all.
pub(crate) fn writable(name: &str) -> bool {
    let low = name.to_ascii_lowercase();
    !name.is_empty() && !low.starts_with("vam-") && !name.contains(char::is_whitespace)
}

/// One part of a class name as written: a text, or what stands in `{...}`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Piece<'a> {
    Text(&'a str),
    Slot(&'a str),
}

/// The class names of a `class:` text, each as its parts. A space in a slot ends no name.
pub(crate) fn split_class(text: &str) -> Vec<Vec<Piece<'_>>> {
    let mut names = Vec::new();
    let mut name = Vec::new();
    let mut from = 0;
    let mut at = 0;
    while let Some(c) = text[at..].chars().next() {
        let end = (c == '{' && !text[at + 1..].starts_with('{'))
            .then(|| text[at + 1..].find('}'))
            .flatten();
        if c.is_whitespace() || end.is_some() {
            if from < at {
                name.push(Piece::Text(&text[from..at]));
            }
            if let Some(end) = end {
                name.push(Piece::Slot(&text[at + 1..at + 1 + end]));
                at += end + 2;
            } else {
                if !name.is_empty() {
                    names.push(std::mem::take(&mut name));
                }
                at += c.len_utf8();
            }
            from = at;
        } else {
            at += c.len_utf8();
        }
    }
    if from < text.len() {
        name.push(Piece::Text(&text[from..]));
    }
    if !name.is_empty() {
        names.push(name);
    }
    names
}

/// The class names of a `class:` text with each slot filled by `value`.
pub(crate) fn class_names(text: &str, mut value: impl FnMut(&str) -> String) -> Vec<String> {
    split_class(text)
        .into_iter()
        .map(|parts| {
            parts
                .into_iter()
                .map(|part| match part {
                    Piece::Text(text) => text.to_string(),
                    Piece::Slot(slot) => value(slot),
                })
                .collect()
        })
        .collect()
}

/// What is wrong in a `class:` text, each with its fix. `is_screen` knows the app's screens,
/// whose `at-` names VAM gives.
pub(crate) fn class_faults(
    text: &str,
    is_screen: &dyn Fn(&str) -> bool,
) -> Vec<(String, &'static str)> {
    let mut faults = Vec::new();
    for parts in split_class(text) {
        let start = match parts.first() {
            Some(Piece::Text(start)) => *start,
            _ => "",
        };
        let whole = parts.len() == 1 && !start.is_empty();
        let fixed: String = parts
            .iter()
            .filter_map(|p| match p {
                Piece::Text(text) => Some(*text),
                Piece::Slot(_) => None,
            })
            .collect();
        let shown: String = parts
            .iter()
            .map(|p| match p {
                Piece::Text(text) => text.to_string(),
                Piece::Slot(slot) => format!("{{{slot}}}"),
            })
            .collect();
        let low = start.to_ascii_lowercase();
        let given =
            whole && (EFFECTS.contains(&start) || start.strip_prefix("at-").is_some_and(is_screen));
        let mut wrong = |why: &str, fix| faults.push((format!("the class `{shown}` {why}"), fix));
        if !fixed
            .chars()
            .all(|c| c.is_alphanumeric() || c == '-' || c == '_')
        {
            wrong(
                "has other signs than letters, digits, - and _",
                "use - between words",
            );
        } else if start.starts_with(char::is_uppercase) {
            wrong(
                "starts with a capital, as the names of VAM and of own blocks do",
                "write it in small letters",
            );
        } else if !given && RESERVED.iter().any(|p| low.starts_with(p)) {
            wrong(
                "starts as a name of VAM does",
                "start it with other letters than vam-, at- and fx-",
            );
        } else if !whole {
            let two = start.chars().take(2).filter(|c| c.is_alphabetic()).count() == 2;
            if !two || RESERVED.iter().any(|p| p.starts_with(&low)) {
                wrong(
                    "has a value and no fixed start of two letters or more",
                    "write fixed letters before the value, such as stage-{item.stage}",
                );
            }
        }
    }
    faults
}

/// The classes that the selectors of `css` name: what stands before each `{`, without comments
/// and texts. Escapes are not read.
fn css_classes(css: &str, found: &mut BTreeSet<String>) {
    let in_name = |c: char| c.is_alphanumeric() || c == '-' || c == '_';
    let mut head = String::new();
    let mut chars = css.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '/' if chars.peek() == Some(&'*') => {
                chars.next();
                let mut star = false;
                for c in chars.by_ref() {
                    if star && c == '/' {
                        break;
                    }
                    star = c == '*';
                }
                head.push(' ');
            }
            '"' | '\'' => {
                while let Some(next) = chars.next() {
                    if next == '\\' {
                        chars.next();
                    } else if next == c || next == '\n' {
                        break;
                    }
                }
                head.push(' ');
            }
            '{' => {
                for after in head.split('.').skip(1) {
                    let name: String = after.chars().take_while(|c| in_name(*c)).collect();
                    if name.starts_with(|c: char| !c.is_ascii_digit()) {
                        found.insert(name);
                    }
                }
                head.clear();
            }
            ';' | '}' => head.clear(),
            c => head.push(c),
        }
    }
}

/// `text` after the spaces and comments at its start, and the lines passed.
fn skip(mut text: &str) -> (&str, u32) {
    let mut lines = 0;
    loop {
        let trimmed = text.trim_start();
        lines += text[..text.len() - trimmed.len()].matches('\n').count() as u32;
        let Some(comment) = trimmed.strip_prefix("/*") else {
            return (trimmed, lines);
        };
        let end = comment.find("*/").map_or(comment.len(), |at| at + 2);
        lines += comment[..end].matches('\n').count() as u32;
        text = &comment[end..];
    }
}

/// The `@import` lines at the top of a file: line, and the quoted name or none when it is written
/// otherwise.
fn imports(text: &str) -> Vec<(u32, Option<&str>)> {
    let mut found = Vec::new();
    let (mut rest, mut line) = skip(text.trim_start_matches('\u{feff}'));
    line += 1;
    while rest
        .get(..7)
        .is_some_and(|w| w.eq_ignore_ascii_case("@import"))
    {
        let (after, more) = skip(&rest[7..]);
        let quoted = after.chars().next().filter(|c| *c == '"' || *c == '\'');
        let name = quoted.and_then(|quote| {
            let (name, tail) = after[1..].split_once(quote)?;
            let (tail, _) = skip(tail);
            Some((name, tail.strip_prefix(';')?))
        });
        let Some((name, tail)) = name else {
            found.push((line + more, None));
            break;
        };
        found.push((line + more, Some(name)));
        let (next, passed) = skip(tail);
        line += more + passed;
        rest = next;
    }
    found
}

struct Walk<'a> {
    files: &'a Files,
    /// The files gone into, the last the one that is read now.
    open: Vec<&'a str>,
    done: Vec<(String, String)>,
}

const HOW: &str = "Write `@import \"cards.css\";` with the name of a file of design/.";

impl<'a> Walk<'a> {
    fn file(&mut self, name: &'a str, text: &'a str, faults: &mut Faults) {
        self.open.push(name);
        for (line, import) in imports(text) {
            let mut fault = |wrong: String, fix: String| {
                faults.push(Bad::new(wrong, fix).at(name, Some(line), None));
            };
            let Some(import) = import else {
                fault("this `@import` can't be read".to_string(), HOW.to_string());
                continue;
            };
            let plain = import.strip_prefix("./").unwrap_or(import);
            if plain.contains(['/', '\\', ':']) || plain.contains("..") {
                let wrong = format!("`@import` takes a file of design/, not `{import}`");
                fault(wrong, HOW.to_string());
                continue;
            }
            let wanted = format!("{FOLDER}{plain}");
            if wanted == PRINT_CSS {
                let wrong = "design/print.css is for paper and is used on its own".to_string();
                fault(wrong, "Remove this line.".to_string());
            } else if self.open.contains(&wanted.as_str()) {
                let wrong = format!("`{plain}` brings itself in, in a circle");
                fault(wrong, "Remove this line.".to_string());
            } else if self.done.iter().any(|(done, _)| *done == wanted) {
                // Each once.
            } else if let Some((found, text)) = self.files.get_key_value(&wanted) {
                self.file(found, text, faults);
            } else {
                let names = self.files.keys().filter_map(|n| n.strip_prefix(FOLDER));
                let fix = near(plain, names).map_or_else(
                    || "Write the file, or remove the line.".to_string(),
                    |known| format!("Did you mean {known}?"),
                );
                fault(format!("there is no file design/{plain}"), fix);
            }
        }
        self.open.pop();
        self.done.push((name.to_string(), text.to_string()));
    }
}

/// Reads the files of `design/` into `app`.
pub(super) fn read(files: &Files, app: &mut App, faults: &mut Faults) {
    let design: Vec<(&str, &str)> = files
        .iter()
        .filter(|(name, _)| name.starts_with(FOLDER) && super::is_app_file(name))
        .map(|(name, text)| (name.as_str(), text.as_str()))
        .collect();
    let Some(largest) = design.iter().max_by_key(|(_, text)| text.len()) else {
        return;
    };
    let bytes: usize = design.iter().map(|(_, text)| text.len()).sum();
    if bytes > MAX_DESIGN_BYTES {
        let bad = Bad::new(
            format!(
                "the files of design/ are {bytes} bytes together, at most {MAX_DESIGN_BYTES} fit"
            ),
            "Make them shorter.",
        );
        faults.push(bad.at(largest.0, None, None));
        return;
    }
    let mut walk = Walk {
        files,
        open: Vec::new(),
        done: Vec::new(),
    };
    if let Some((name, text)) = files.get_key_value(APP_CSS) {
        walk.file(name, text, faults);
    } else if design.iter().any(|(name, _)| *name != PRINT_CSS) {
        let bad = Bad::new(
            super::MISSING,
            "Add design/app.css. The design starts there.",
        );
        faults.push(bad.at(APP_CSS, None, None));
    }
    let done = walk.done;
    let mut classes = BTreeSet::new();
    let print = files.get(PRINT_CSS).cloned();
    let texts = done.iter().map(|(_, text)| text).chain(print.as_ref());
    texts.for_each(|text| css_classes(text, &mut classes));
    if done.iter().any(|(name, _)| name == APP_CSS) {
        for (name, _) in &design {
            if *name != PRINT_CSS && !done.iter().any(|(used, _)| used == name) {
                let bad = Bad::new(
                    "nothing brings this file in",
                    "Write its `@import` in design/app.css, or remove it.",
                );
                app.warnings.push(bad.at(name, None, None));
            }
        }
    }
    app.design = Some(Design {
        files: done,
        print,
        classes,
    });
}

#[cfg(test)]
mod tests;
