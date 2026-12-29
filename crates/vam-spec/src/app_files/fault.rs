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

/// The first 20 faults by file and line, those of one line in the order they were found. No more
/// are kept, and it says before a fault is made whether it would be one of them: vamd reads the
/// files with no limit of time, and a near name takes long to find.
#[derive(Default)]
pub(super) struct Faults {
    first: Vec<Fault>,
    found: usize,
}

fn order(fault: &Fault) -> (&str, Option<u32>) {
    (&fault.file, fault.line)
}

impl Faults {
    /// Whether a fault of `file` at `line` would be kept.
    pub fn takes(&self, file: &str, line: Option<u32>) -> bool {
        let last = self.first.last().map(order);
        self.first.len() < MAX_FAULTS || last.is_some_and(|last| (file, line) < last)
    }

    pub fn push(&mut self, fault: Fault) {
        self.found += 1;
        let at = self
            .first
            .partition_point(|kept| order(kept) <= order(&fault));
        self.first.insert(at, fault);
        self.first.truncate(MAX_FAULTS);
    }

    /// How many were found, the ones that are not kept too.
    pub fn found(&self) -> usize {
        self.found
    }

    pub fn listed(self) -> Vec<Fault> {
        self.first
    }
}
