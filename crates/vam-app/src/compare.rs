//! Comparing two sets of tables (full-apps FA-R64): SQLite's own texts of all tables, indexes,
//! views and triggers, by kind and name, each cut into words and signs. Comments, spaces, quotes
//! around names and letter case outside `'...'` don't count, except in a value after `default`
//! that SQLite reads as a text. Everything else does.

use std::collections::BTreeMap;

use rusqlite::Connection;
use vam_spec::app_core::{Fault, MAX_WRONG_CHARS};
use vam_spec::app_files::sql::{tokens, Kind, Token};
use vam_spec::app_output::clip_chars;

/// How many words a shown place has before the first difference, and from it on.
const BEFORE: usize = 3;
const FROM: usize = 5;
/// SQLite's own words for a value after `default`. Any other word there it reads as a text.
const OWN_DEFAULTS: [&str; 6] = [
    "null",
    "true",
    "false",
    "current_date",
    "current_time",
    "current_timestamp",
];

/// A word or sign as it counts.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
enum Part {
    /// A word or a name, in quotes or not, in small letters.
    Word(String),
    /// What a text says, as written.
    Text(String),
    Sign(String),
}

/// The items between the commas of a `create table`, each with the place of its first word.
type Items<'a> = Vec<(usize, &'a [Part])>;

/// The SQL of one table, index, view or trigger.
struct Cut<'a> {
    parts: Vec<Part>,
    /// Where each part stands.
    tokens: Vec<Token<'a>>,
}

/// What stands between the quotes of a text or name.
fn unquoted(quoted: &str) -> String {
    let inner = &quoted[1..quoted.len() - 1];
    match quoted.as_bytes()[0] {
        // Inside `[...]` nothing is doubled.
        b'[' => inner.to_string(),
        quote => {
            let quote = char::from(quote);
            inner.replace(&format!("{quote}{quote}"), &quote.to_string())
        }
    }
}

/// Whether SQLite reads the token at `at` as a text because it is the value after `default`: a
/// name in any quotes, or a bare word, as in `default Open`.
fn default_text(all: &[Token<'_>], at: usize) -> bool {
    let before = |back: usize, word: &str| {
        at.checked_sub(back)
            .is_some_and(|i| all[i].kind == Kind::Word && all[i].text.eq_ignore_ascii_case(word))
    };
    // `on delete set default` takes no value: what follows is the next rule.
    let action = before(2, "set") && (before(3, "delete") || before(3, "update"));
    if !before(1, "default") || action {
        return false;
    }
    let token = &all[at];
    match token.kind {
        Kind::Name => true,
        Kind::Word => {
            // `x'ab'` is a blob, and a word that starts with a digit is a number.
            let blob = token.text.eq_ignore_ascii_case("x")
                && all
                    .get(at + 1)
                    .is_some_and(|next| next.kind == Kind::Text && next.start == token.start + 1);
            !blob
                && !token.text.starts_with(|c: char| c.is_ascii_digit())
                && !OWN_DEFAULTS
                    .iter()
                    .any(|own| token.text.eq_ignore_ascii_case(own))
        }
        _ => false,
    }
}

fn cut(sql: &str) -> Cut<'_> {
    let Ok(mut all) = tokens(sql) else {
        // SQLite has read it, so this is not met. Then only the very same text is the same.
        return Cut {
            parts: vec![Part::Text(sql.to_string())],
            tokens: Vec::new(),
        };
    };
    all.retain(|t| !matches!(t.kind, Kind::LineComment | Kind::BlockComment));
    let mut parts = Vec::with_capacity(all.len());
    for (at, token) in all.iter().enumerate() {
        // What SQLite reads as a text, so its case counts.
        let text = default_text(&all, at);
        parts.push(match token.kind {
            Kind::Word if text => Part::Text(token.text.to_string()),
            Kind::Word => Part::Word(token.text.to_ascii_lowercase()),
            Kind::Name if text => Part::Text(unquoted(token.text)),
            Kind::Name => Part::Word(unquoted(token.text).to_ascii_lowercase()),
            Kind::Text => Part::Text(unquoted(token.text)),
            _ => Part::Sign(token.text.to_string()),
        });
    }
    Cut { parts, tokens: all }
}

impl Cut<'_> {
    /// The words around the part at `at`, on one line.
    fn around(&self, at: usize) -> String {
        let from = at.saturating_sub(BEFORE).min(self.tokens.len());
        let to = at.saturating_add(FROM).min(self.tokens.len());
        let mut shown = String::from(if from > 0 { "... " } else { "" });
        let mut end = None;
        for token in &self.tokens[from..to] {
            if end.is_some_and(|end| end < token.start) {
                shown.push(' ');
            }
            shown.push_str(token.text);
            end = Some(token.start + token.text.len());
        }
        if to < self.tokens.len() {
            shown.push_str(" ...");
        }
        shown
    }

    /// The parts of a `create table` before the `(` of its columns, those between the commas
    /// inside, and those after it, each with the place of its first one.
    fn listed(&self) -> Option<(&[Part], Items<'_>, &[Part])> {
        let sign = |part: &Part, sign: &str| matches!(part, Part::Sign(s) if s == sign);
        let open = self.parts.iter().position(|part| sign(part, "("))?;
        let mut items = Vec::new();
        let mut start = open + 1;
        let mut depth = 0usize;
        for (at, part) in self.parts.iter().enumerate().skip(open + 1) {
            if sign(part, "(") {
                depth += 1;
            } else if sign(part, ")") && depth > 0 {
                depth -= 1;
            } else if depth == 0 && (sign(part, ",") || sign(part, ")")) {
                items.push((start, &self.parts[start..at]));
                start = at + 1;
                if sign(part, ")") {
                    return Some((&self.parts[..open], items, &self.parts[at..]));
                }
            }
        }
        None
    }

    /// The items of [`Cut::listed`]: the columns, and the rules of the table.
    fn split<'a>(&self, items: Items<'a>) -> (Items<'a>, Items<'a>) {
        let (rules, columns) = items.into_iter().partition(|(at, _)| self.is_rule(*at));
        (columns, rules)
    }

    /// Whether the item that starts at `at` is a rule of the table and not a column.
    fn is_rule(&self, at: usize) -> bool {
        self.tokens.get(at).is_some_and(|token| {
            token.kind == Kind::Word
                && ["constraint", "primary", "unique", "check", "foreign"]
                    .iter()
                    .any(|word| token.text.eq_ignore_ascii_case(word))
        })
    }
}

/// The items in one order, to compare them as a set.
fn sorted<'a>(items: &Items<'a>) -> Vec<&'a [Part]> {
    let mut parts = texts(items);
    parts.sort();
    parts
}

/// The items without their places.
fn texts<'a>(items: &Items<'a>) -> Vec<&'a [Part]> {
    items.iter().map(|(_, parts)| *parts).collect()
}

/// The column of `want` to move, when only the place of a column differs.
fn misplaced(want: &Cut<'_>, got: &Cut<'_>) -> Option<String> {
    let (head, wanted, tail) = want.listed()?;
    let (got_head, gotten, got_tail) = got.listed()?;
    if head != got_head || tail != got_tail {
        return None;
    }
    let (columns, rules) = want.split(wanted);
    let (got_columns, got_rules) = got.split(gotten);
    if texts(&rules) != texts(&got_rules) || sorted(&columns) != sorted(&got_columns) {
        return None;
    }
    let (at, _) = columns
        .iter()
        .zip(&got_columns)
        .find(|(one, other)| one.1 != other.1)?
        .0;
    let name = want.tokens.get(*at)?.text;
    Some(match want.tokens[*at].kind {
        Kind::Word => name.to_string(),
        _ => unquoted(name),
    })
}

/// The tables, indexes, views and triggers of `conn`, by kind and name: the name and the SQL.
/// SQLite's own are left out.
fn made(conn: &Connection) -> rusqlite::Result<BTreeMap<(String, String), (String, String)>> {
    let mut schema = conn.prepare(
        "SELECT type, name, sql FROM main.sqlite_schema
         WHERE name NOT LIKE 'sqlite\\_%' ESCAPE '\\'",
    )?;
    let mut rows = schema.raw_query();
    let mut made = BTreeMap::new();
    while let Some(row) = rows.next()? {
        let kind: String = row.get(0)?;
        let name: String = row.get(1)?;
        let sql: String = row.get(2)?;
        made.insert((kind, name.to_ascii_lowercase()), (name, sql));
    }
    Ok(made)
}

fn fault(wrong: String, fix: String) -> Fault {
    Fault {
        file: "tables.sql".to_string(),
        line: None,
        place: None,
        wrong: clip_chars(&wrong, MAX_WRONG_CHARS),
        fix: clip_chars(&fix, MAX_WRONG_CHARS),
    }
}

/// The fault of a thing that both have, when it is not the same.
fn differs(kind: &str, name: &str, want: &str, got: &str) -> Option<Fault> {
    let (want, got) = (cut(want), cut(got));
    if want.parts == got.parts {
        return None;
    }
    let at = want
        .parts
        .iter()
        .zip(&got.parts)
        .take_while(|(one, other)| one == other)
        .count();
    let wrong = format!(
        "{kind} {name} is not the same: tables.sql has `{}`, and the change files give `{}`",
        want.around(at),
        got.around(at)
    );
    let column = (kind == "table").then(|| misplaced(&want, &got)).flatten();
    let fix = match column {
        Some(column) => format!(
            "move `{column}` to the end of table {name} in tables.sql: a new column always comes \
             last"
        ),
        None => "Make both the same, with a new file in changes/ or in tables.sql.".to_string(),
    };
    Some(fault(wrong, fix))
}

/// What is not the same in `want`, made by the new `tables.sql`, and `got`, made by the old tables
/// and the change files. The order of the columns counts, that of the tables does not.
pub fn differences(want: &Connection, got: &Connection) -> rusqlite::Result<Vec<Fault>> {
    let want = made(want)?;
    let mut got = made(got)?;
    let mut faults = Vec::new();
    for (key, (name, sql)) in &want {
        let kind = &key.0;
        match got.remove(key) {
            Some((_, other)) => faults.extend(differs(kind, name, sql, &other)),
            None => faults.push(fault(
                format!("{kind} {name} is in tables.sql, and the change files don't make it"),
                "Make it in a new file in changes/, or take it out of tables.sql.".to_string(),
            )),
        }
    }
    for ((kind, _), (name, _)) in got {
        faults.push(fault(
            format!("{kind} {name} is left by the change files, and is not in tables.sql"),
            "Drop it in a new file in changes/, or add it to tables.sql.".to_string(),
        ));
    }
    Ok(faults)
}
