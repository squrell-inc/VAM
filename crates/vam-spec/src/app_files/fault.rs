//! The faults of the reader (full-apps FA-R4): their words, their near names and their order.

use crate::app_core::{Fault, Place, MAX_FAULTS, MAX_WRONG_CHARS};
use crate::near::nearest;

/// A word longer than this is near to no name, and measuring it would be slow.
const MAX_NEAR_CHARS: usize = 80;

/// What is wrong and how to fix it, before it is known where.
#[derive(Debug)]
pub(super) struct Bad {
    pub wrong: String,
    pub fix: String,
}

impl Bad {
    pub fn new(wrong: impl Into<String>, fix: impl Into<String>) -> Self {
        Bad {
            wrong: wrong.into(),
            fix: fix.into(),
        }
    }

    pub fn at(self, file: &str, line: Option<u32>, place: Option<Place>) -> Fault {
        Fault {
            file: capped(file.to_string()),
            line,
            place,
            wrong: capped(self.wrong),
            fix: capped(self.fix),
        }
    }
}

/// `text`, cut at the most characters that a fault holds.
fn capped(mut text: String) -> String {
    if let Some((end, _)) = text.char_indices().nth(MAX_WRONG_CHARS) {
        text.truncate(end);
    }
    text
}

/// The option that is closest to `word`, if one is close.
pub(super) fn near<'a>(word: &str, options: impl IntoIterator<Item = &'a str>) -> Option<String> {
    if word.chars().nth(MAX_NEAR_CHARS).is_some() {
        return None;
    }
    nearest(word, options, 1).pop()
}

/// At most 20 of `faults`, by file and line.
pub(super) fn listed(mut faults: Vec<Fault>) -> Vec<Fault> {
    faults.sort_by(|a, b| (&a.file, a.line).cmp(&(&b.file, b.line)));
    faults.truncate(MAX_FAULTS);
    faults
}
