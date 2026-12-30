//! Lines that lead back to the file (full-apps FA-R314). The page check has one line number for a
//! place, so an expression that comes from another file than `app.blocks`, or from a use of an own
//! block, carries a line that stands for both: an entry of this table times [`STRIDE`], plus the
//! line in the file.

use super::issue::Issue;

/// More than the lines of a source file.
const STRIDE: u32 = 1 << 17;
const APP: &str = "app.blocks";

/// Where a use of an own block is written: file and line.
pub(crate) type Site = (String, u32);

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Origins {
    /// The entries from 1 on. Entry 0 is `app.blocks` with no use, so its lines stay as they are.
    entries: Vec<(String, Option<Site>)>,
}

impl Origins {
    /// The line that stands for `line` of `file`, in the use at `used`.
    pub(crate) fn line(&mut self, file: &str, used: Option<&Site>, line: u32) -> u32 {
        if line == 0 || (file == APP && used.is_none()) {
            return line;
        }
        let same = |e: &(String, Option<Site>)| e.0 == file && e.1.as_ref() == used;
        let at = match self.entries.iter().position(same) {
            Some(at) => at,
            None if self.entries.len() as u32 + 1 < u32::MAX / STRIDE => {
                self.entries.push((file.to_string(), used.cloned()));
                self.entries.len() - 1
            }
            None => return line,
        };
        (at as u32 + 1) * STRIDE + line
    }

    fn entry(&self, line: u32) -> Option<&(String, Option<Site>)> {
        let at = (line / STRIDE).checked_sub(1)?;
        self.entries.get(at as usize)
    }

    /// The use that a line carries.
    pub(crate) fn used(&self, line: u32) -> Option<Site> {
        self.entry(line).and_then(|e| e.1.clone())
    }

    /// Gives an issue its file and line, and returns the use, if the fault comes from one. An issue
    /// of `app.blocks` itself is left as it is.
    pub(crate) fn resolve(&self, issue: &mut Issue) -> Option<Site> {
        let (file, used) = self.entry(issue.line)?;
        issue.file = Some(file.clone());
        issue.line %= STRIDE;
        used.clone()
    }

    /// [`Self::resolve`] for a whole round: one fault from many uses is listed once, with the
    /// first of them (FA-R314).
    pub(crate) fn resolve_all(&self, issues: Vec<Issue>) -> Vec<Issue> {
        let mut seen = std::collections::HashSet::new();
        let mut kept = Vec::new();
        for mut issue in issues {
            let inside = self.entry(issue.line).is_some();
            let used = self.resolve(&mut issue);
            let key = (
                issue.code,
                issue.file.clone(),
                issue.line,
                issue.col,
                issue.message.clone(),
            );
            if !seen.insert(key) && inside {
                continue;
            }
            if let Some((file, line)) = used {
                issue.message = format!("{} (used in {file}, line {line})", issue.message);
            }
            kept.push(issue);
        }
        kept
    }
}
