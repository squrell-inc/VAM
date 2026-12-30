//! What one statement may start with (full-apps FA-R5), and the values that it names (FA-R3).

use super::fault::Bad;
use super::sql::{tokens, Kind, Sql, Token};

/// The file that a statement is in.
#[derive(Debug, Clone, Copy)]
pub(super) enum Of {
    Question,
    Action,
    Sample,
    Tables,
    Change,
}

/// The tokens of a statement, without its comments. The cutter has read it already, so it reads.
fn code(sql: &Sql) -> Vec<Token<'_>> {
    let mut all = tokens(&sql.text).unwrap_or_default();
    all.retain(|t| !matches!(t.kind, Kind::LineComment | Kind::BlockComment));
    all
}

/// The word at `at` in small letters; empty when there is none, or it is quoted.
fn word(code: &[Token<'_>], at: usize) -> String {
    match code.get(at) {
        Some(token) if token.kind == Kind::Word => token.text.to_ascii_lowercase(),
        _ => String::new(),
    }
}

/// Whether `sql` starts with `create table`.
pub(super) fn makes_table(sql: &Sql) -> bool {
    let code = code(sql);
    word(&code, 0) == "create" && word(&code, 1) == "table"
}

pub(super) fn first_word(sql: &Sql, of: Of) -> Result<(), Bad> {
    let code = code(sql);
    let first = word(&code, 0);
    let (allowed, place, fix): (&[&str], _, _) = match of {
        Of::Question => (
            &["select", "with", "values"],
            "a question",
            "Start it with `select`, `with` or `values`.",
        ),
        Of::Action => (
            &[
                "select", "with", "values", "insert", "replace", "update", "delete",
            ],
            "a statement of an action",
            "Start it with `insert`, `replace`, `update`, `delete`, `select`, `with` or `values`.",
        ),
        Of::Sample => (
            &["insert", "with"],
            "a statement of sample.sql",
            "Start it with `insert` or `with`.",
        ),
        Of::Tables => (
            &["create"],
            "a statement of tables.sql",
            "Write `create table`, `create index`, `create unique index`, `create view` or \
             `create trigger`.",
        ),
        Of::Change => (
            &[
                "create", "alter", "drop", "insert", "replace", "update", "delete", "with",
            ],
            "a statement of a change file",
            "Start it with `create`, `alter table`, `drop`, `insert`, `replace`, `update`, \
             `delete` or `with`.",
        ),
    };
    if !allowed.contains(&first.as_str()) {
        let start = code.first().map_or("", |token| token.text);
        return Err(Bad::new(format!("{place} can't start with `{start}`"), fix));
    }
    let second = word(&code, 1);
    match (of, first.as_str()) {
        // A change file creates what `tables.sql` can.
        (Of::Tables, _) | (Of::Change, "create") => create(&code),
        (Of::Change, "alter") if second != "table" => Err(not_allowed(&code, fix)),
        (Of::Change, "drop")
            if !["table", "index", "view", "trigger"].contains(&second.as_str()) =>
        {
            Err(not_allowed(&code, fix))
        }
        _ => Ok(()),
    }
}

/// The fault of a statement whose first two words don't go together.
fn not_allowed(code: &[Token<'_>], fix: &str) -> Bad {
    let both: Vec<&str> = code.iter().take(2).map(|token| token.text).collect();
    let both = both.join(" ");
    Bad::new(format!("`{both}` is not allowed"), fix)
}

fn create(code: &[Token<'_>]) -> Result<(), Bad> {
    match word(code, 1).as_str() {
        "index" | "view" | "trigger" => Ok(()),
        "unique" if word(code, 2) == "index" => Ok(()),
        "table" => {
            // `as` outside the brackets of the columns is `create table ... as`.
            let mut depth = 0usize;
            for token in code {
                match token.text {
                    "(" => depth += 1,
                    ")" => depth = depth.saturating_sub(1),
                    text if depth == 0 && text.eq_ignore_ascii_case("as") => {
                        return Err(Bad::new(
                            "`create table ... as` brings rows",
                            "Write the columns in brackets, and put made-up rows in sample.sql.",
                        ))
                    }
                    _ => {}
                }
            }
            Ok(())
        }
        _ => Err(not_allowed(
            code,
            "Write `create table`, `create index`, `create unique index`, `create view` or \
             `create trigger`.",
        )),
    }
}

/// The parameters that `sql` names ([`Kind::Param`]), each as written and with its line.
pub(super) fn params(sql: &Sql) -> Vec<(String, u32)> {
    code(sql)
        .iter()
        .filter(|token| token.kind == Kind::Param)
        .map(|token| {
            let line = sql.line.saturating_add(token.line.saturating_sub(1));
            (token.text.to_string(), line)
        })
        .collect()
}
