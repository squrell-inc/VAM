//! The notes of `tables.sql` (full-apps FA-R3), which agents read when they ask the data: the `--`
//! lines right above `create table` or `create view`, and a `--` at the end of a column's line.

use std::collections::{BTreeMap, HashMap};

use super::fault::Bad;
use super::header::is_short_line;
use super::sql::{tokens, Kind, Token};
use super::steps::moves;
use crate::app_ask::TableNotes;
use crate::app_core::MAX_WRONG_CHARS;
use crate::app_manifest::{MAX_DESCRIPTION_CHARS, MAX_NOTES_BYTES};
use crate::app_output::clip_chars;

/// The words that start a constraint of a table, which is no column.
const CONSTRAINTS: [&str; 5] = ["constraint", "primary", "unique", "check", "foreign"];

/// The text of a `--` comment; a line of dashes says nothing.
fn said(comment: &str) -> Option<&str> {
    let text = comment.strip_prefix("--").unwrap_or(comment).trim();
    (!text.bytes().all(|b| b == b'-')).then_some(text)
}

/// A name without its quotes.
fn unquoted(name: &str) -> String {
    let mut chars = name.chars();
    let (Some(open @ ('"' | '`' | '\'' | '[')), Some(_)) = (chars.next(), chars.next_back()) else {
        return name.to_string();
    };
    let inner = chars.as_str();
    match open {
        '[' => inner.to_string(),
        quote => inner.replace(&format!("{quote}{quote}"), &quote.to_string()),
    }
}

fn is(token: Option<&&Token<'_>>, word: &str) -> bool {
    token.is_some_and(|t| t.kind == Kind::Word && t.text.eq_ignore_ascii_case(word))
}

/// `create table` or `create view` at the start of `code`: whether it is a table, its name, and
/// where what follows the name starts.
fn created(code: &[&Token<'_>]) -> Option<(bool, String, usize)> {
    if !is(code.first(), "create") {
        return None;
    }
    let table = is(code.get(1), "table");
    if !table && !is(code.get(1), "view") {
        return None;
    }
    let mut at = 2;
    if is(code.get(at), "if") && is(code.get(at + 1), "not") && is(code.get(at + 2), "exists") {
        at += 3;
    }
    if code.get(at + 1).is_some_and(|t| t.text == ".") {
        at += 2;
    }
    let name = unquoted(code.get(at)?.text);
    Some((table, name, at + 1))
}

#[derive(Default)]
struct Found<'a> {
    /// The note of each table or view, and the line of its `create`.
    tables: BTreeMap<String, (Vec<&'a str>, u32)>,
    /// The name of each table whose columns were read.
    names: Vec<String>,
    /// The columns, each with the place of its table in `names`: a name may be long, and a table
    /// may have thousands of columns.
    columns: Vec<(usize, String)>,
    /// The column of the last code on each line.
    lines: HashMap<u32, usize>,
}

impl Found<'_> {
    /// Notes which column each line of one statement ends with.
    fn take(&mut self, code: &[&Token<'_>]) {
        let list = created(code)
            .filter(|(table, _, at)| *table && code.get(*at).is_some_and(|t| t.text == "("));
        let table = self.names.len();
        self.names
            .extend(list.as_ref().map(|(_, name, _)| name.clone()));
        let mut depth = 0usize;
        // Whether the next token starts a column or a constraint, and the column in hand.
        let mut first = false;
        let mut column = None;
        for (i, token) in code.iter().enumerate() {
            let end = token.line + token.text.matches('\n').count() as u32;
            let in_list = list.as_ref().is_some_and(|(_, _, at)| i >= *at);
            let was = depth;
            match token.text {
                "(" => depth += 1,
                ")" => depth = depth.saturating_sub(1),
                _ => {}
            }
            if !in_list {
                self.lines.remove(&end);
                continue;
            }
            if (was == 0 && token.text == "(") || (was == 1 && token.text == ",") {
                first = true;
                continue;
            }
            if depth == 0 {
                if token.text != ")" {
                    self.lines.remove(&end);
                }
                continue;
            }
            if std::mem::take(&mut first) {
                let constraint = token.kind == Kind::Word
                    && CONSTRAINTS
                        .iter()
                        .any(|c| token.text.eq_ignore_ascii_case(c));
                column = None;
                if !constraint && list.is_some() {
                    column = Some(self.columns.len());
                    self.columns.push((table, unquoted(token.text)));
                }
            }
            match column {
                Some(column) => self.lines.insert(end, column),
                None => self.lines.remove(&end),
            };
        }
    }
}

/// The notes of `source`, and what is wrong with them: each with its line.
pub(super) fn read(source: &str) -> (TableNotes, Vec<(u32, Bad)>) {
    // A file that can't be cut has its fault already.
    let all = tokens(source).unwrap_or_default();
    let mut found = Found::default();

    let mut statement = Vec::new();
    for token in &all {
        match token.kind {
            Kind::LineComment | Kind::BlockComment => {}
            Kind::Semi => {
                found.take(&statement);
                statement.clear();
            }
            _ => statement.push(token),
        }
    }
    found.take(&statement);

    // The `--` lines that stand together, and the line of the last one.
    let mut above: Vec<&str> = Vec::new();
    let mut last = 0;
    // Only comments came since the start of the file or the last `;`.
    let mut starts = true;
    let mut column_notes: BTreeMap<usize, (Vec<&str>, u32)> = BTreeMap::new();
    for (i, token) in all.iter().enumerate() {
        match token.kind {
            // A `-- moves:` line is a rule and no note; it keeps the lines around it together.
            Kind::LineComment if moves(token.text).is_some() => {
                if token.first_on_line && last + 1 == token.line {
                    last = token.line;
                }
                continue;
            }
            Kind::LineComment if token.first_on_line => {
                if last + 1 != token.line {
                    above.clear();
                }
                above.extend(said(token.text));
                last = token.line;
                continue;
            }
            Kind::LineComment => {
                if let (Some(column), Some(text)) = (found.lines.get(&token.line), said(token.text))
                {
                    let note = column_notes.entry(*column).or_default();
                    note.0.push(text);
                    note.1 = token.line;
                }
                continue;
            }
            Kind::BlockComment => continue,
            _ => {}
        }
        if starts && token.first_on_line && last + 1 == token.line && !above.is_empty() {
            // The name is within the few tokens that follow `create`.
            let head: Vec<&Token<'_>> = all[i..]
                .iter()
                .filter(|t| !matches!(t.kind, Kind::LineComment | Kind::BlockComment))
                .take(8)
                .collect();
            if let Some((_, name, _)) = created(&head) {
                let note = found.tables.entry(name).or_default();
                note.0.append(&mut above);
                note.1 = token.line;
            }
        }
        above.clear();
        starts = token.kind == Kind::Semi;
    }

    let mut notes = TableNotes::new();
    let mut wrong = Vec::new();
    // `of` names what the note is on, and is asked only for a note that is wrong.
    let mut joined = |of: &dyn Fn() -> String, parts: &[&str], line: u32| {
        let note = parts.join(" ");
        let note = note.trim();
        if note.is_empty() {
            return None;
        }
        if !is_short_line(note) {
            wrong.push((
                line,
                Bad::new(
                    format!(
                        "the note on {} is not one line of 1 to {MAX_DESCRIPTION_CHARS} \
                         characters",
                        of()
                    ),
                    "Keep what a reader can't guess from the names.",
                ),
            ));
        }
        Some(note.to_string())
    };
    // No more of a name than the words of a fault hold.
    let short = |name: &str| clip_chars(name, MAX_WRONG_CHARS);
    for (name, (parts, line)) in &found.tables {
        if let Some(note) = joined(&|| format!("`{}`", short(name)), parts, *line) {
            notes.entry(name.clone()).or_default().note = Some(note);
        }
    }
    let mut last_line = found.tables.values().map(|note| note.1).max().unwrap_or(1);
    // The columns come in the order of the file, so those of one table stand together.
    let noted: Vec<_> = column_notes
        .iter()
        .filter_map(|(column, note)| Some((found.columns.get(*column)?, note)))
        .collect();
    for of_table in noted.chunk_by(|a, b| a.0 .0 == b.0 .0) {
        let Some(table) = of_table
            .first()
            .and_then(|((table, _), _)| found.names.get(*table))
        else {
            continue;
        };
        let mut columns = BTreeMap::new();
        for ((_, column), (parts, line)) in of_table {
            let of = || format!("`{}.{}`", short(table), short(column));
            if let Some(note) = joined(&of, parts, *line) {
                columns.insert(column.clone(), note);
                last_line = last_line.max(*line);
            }
        }
        if !columns.is_empty() {
            notes
                .entry(table.clone())
                .or_default()
                .columns
                .extend(columns);
        }
    }
    // Counted as `page.json` counts them (UA-R97).
    let bytes: usize = notes
        .iter()
        .map(|(name, table)| {
            let columns: usize = table.columns.iter().map(|(c, n)| c.len() + n.len()).sum();
            name.len() + table.note.as_ref().map_or(0, String::len) + columns
        })
        .sum();
    if bytes > MAX_NOTES_BYTES {
        wrong.push((
            last_line,
            Bad::new(
                format!(
                    "the names and notes are {bytes} bytes together, at most {MAX_NOTES_BYTES} fit"
                ),
                "Keep the notes that say what a reader can't guess.",
            ),
        ));
    }
    (notes, wrong)
}
