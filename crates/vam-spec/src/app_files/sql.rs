//! Cutting an SQL file of an app into statements (full-apps FA-R3): tokens as SQLite reads them,
//! `-- name:` header lines, and where a statement ends. Nothing here runs SQL.

/// One statement, and the line of its first word.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Sql {
    pub text: String,
    pub line: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// A word, keyword or number.
    Word,
    /// `'...'`.
    Text,
    /// `"..."`, `[...]` or in backticks.
    Name,
    /// What SQLite takes as a parameter: `?`, `?1`, or `:x`, `@x`, `$x` and `#x`, also with a
    /// suffix, as in `:x::y` and `:x(1)`.
    Param,
    Semi,
    /// Any other single character, or a run such as `::::` that names no parameter.
    Punct,
    /// `-- ...`, without the line end.
    LineComment,
    /// `/* ... */`.
    BlockComment,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Token<'a> {
    pub kind: Kind,
    pub text: &'a str,
    /// Byte offset in the file.
    pub start: usize,
    /// Line of the first character, from 1.
    pub line: u32,
    /// Only white space stands before it on its line.
    pub first_on_line: bool,
}

impl Token<'_> {
    fn is_comment(&self) -> bool {
        matches!(self.kind, Kind::LineComment | Kind::BlockComment)
    }

    fn is_word(&self, word: &str) -> bool {
        self.kind == Kind::Word && self.text.eq_ignore_ascii_case(word)
    }

    /// What follows `name:` when this is a header line: `--` first on its line, then `name` and
    /// `:` in any case or spacing.
    pub fn header(&self) -> Option<&str> {
        if self.kind != Kind::LineComment || !self.first_on_line {
            return None;
        }
        let rest = self.text.strip_prefix("--")?.trim_start();
        let (word, rest) = rest.split_at_checked("name".len())?;
        if !word.eq_ignore_ascii_case("name") {
            return None;
        }
        Some(rest.trim_start().strip_prefix(':')?.trim())
    }
}

/// Why a file can't be cut.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum CutError {
    #[error("the {what} that starts here is not closed")]
    Unclosed { line: u32, what: &'static str },
    #[error("a zero character can't be in SQL")]
    ZeroCharacter { line: u32 },
}

impl CutError {
    pub fn line(&self) -> u32 {
        match self {
            Self::Unclosed { line, .. } | Self::ZeroCharacter { line } => *line,
        }
    }
}

/// A header line of `queries.sql` or `actions.sql`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Header {
    pub line: u32,
    /// What follows `name:`.
    pub text: String,
    /// What follows `--` on the line right under the header, when that line is a comment.
    pub below: Option<String>,
}

/// A header and the statements under it. The first part of a file has no header.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Part {
    pub header: Option<Header>,
    pub statements: Vec<Sql>,
}

fn is_space(byte: u8) -> bool {
    matches!(byte, b' ' | b'\t' | b'\n' | b'\x0c' | b'\r')
}

fn is_word_byte(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || byte == b'_' || byte == b'$' || byte >= 0x80
}

/// The length of the quoted text that starts `rest`, with `close` doubled standing for itself.
fn quoted(rest: &[u8], close: u8, doubles: bool) -> Option<usize> {
    let mut i = 1;
    while i < rest.len() {
        if rest[i] == close {
            if doubles && rest.get(i + 1) == Some(&close) {
                i += 2;
                continue;
            }
            return Some(i + 1);
        }
        i += 1;
    }
    None
}

/// What SQLite reads from the `:`, `@`, `$` or `#` that starts `rest`, by `sqlite3GetToken`: how
/// many bytes, and whether they are a parameter. A parameter has a name of at least one byte, in
/// which `::` may stand anywhere, and after it may come `(` and all up to a `)` or white space,
/// whatever that is, a quote or a `;` too. Without a name it is one token that SQLite refuses.
fn variable(rest: &[u8]) -> (usize, bool) {
    let mut at = 1;
    let mut named = false;
    while let Some(&byte) = rest.get(at) {
        if is_word_byte(byte) {
            named = true;
        } else if byte == b':' && rest.get(at + 1) == Some(&b':') {
            at += 1;
        } else {
            if byte == b'(' && named {
                // Here SQLite counts the vertical tab as white space too.
                let ends = |b: &u8| *b == 0 || *b == b')' || *b == b'\x0b' || is_space(*b);
                at += 1;
                at += rest[at..].iter().take_while(|b| !ends(b)).count();
                at += usize::from(rest.get(at) == Some(&b')'));
            }
            break;
        }
        at += 1;
    }
    (at, named)
}

/// The tokens of `source`, comments too. A byte order mark at its start is left out.
pub fn tokens(source: &str) -> Result<Vec<Token<'_>>, CutError> {
    let bytes = source.as_bytes();
    let mut out = Vec::new();
    let mut at = if source.starts_with('\u{feff}') { 3 } else { 0 };
    let mut line = 1u32;
    let mut first_on_line = true;
    while at < bytes.len() {
        let rest = &bytes[at..];
        let byte = rest[0];
        if byte == 0 {
            return Err(CutError::ZeroCharacter { line });
        }
        // Where a token starts, SQLite takes a byte order mark for white space. Elsewhere it is
        // part of a word.
        if rest.starts_with("\u{feff}".as_bytes()) {
            at += 3;
            continue;
        }
        if is_space(byte) {
            if byte == b'\n' {
                line += 1;
                first_on_line = true;
            }
            at += 1;
            continue;
        }
        let unclosed = |what| CutError::Unclosed { line, what };
        let word_after = |from: usize| {
            rest[from..]
                .iter()
                .take_while(|b| is_word_byte(**b))
                .count()
        };
        let (kind, len) = match byte {
            b'-' if rest.get(1) == Some(&b'-') => (
                Kind::LineComment,
                rest.iter().position(|b| *b == b'\n').unwrap_or(rest.len()),
            ),
            // SQLite lets a comment that is not closed run to the end, and says nothing. Here it is
            // a fault, so that no statement is left out unseen.
            b'/' if rest.get(1) == Some(&b'*') => (
                Kind::BlockComment,
                rest[2..]
                    .windows(2)
                    .position(|pair| pair == b"*/")
                    .map(|i| i + 4)
                    .ok_or_else(|| unclosed("comment"))?,
            ),
            b'\'' => (
                Kind::Text,
                quoted(rest, b'\'', true).ok_or_else(|| unclosed("text"))?,
            ),
            b'"' | b'`' => (
                Kind::Name,
                quoted(rest, byte, true).ok_or_else(|| unclosed("quoted name"))?,
            ),
            b'[' => (
                Kind::Name,
                quoted(rest, b']', false).ok_or_else(|| unclosed("quoted name"))?,
            ),
            b';' => (Kind::Semi, 1),
            b'?' => {
                let digits = rest[1..].iter().take_while(|b| b.is_ascii_digit());
                (Kind::Param, 1 + digits.count())
            }
            byte => {
                let starts_one = matches!(byte, b':' | b'@' | b'$' | b'#');
                match starts_one.then(|| variable(rest)) {
                    Some((len, true)) => (Kind::Param, len),
                    // Read as one, or a long run of `::` would be read again from each of them.
                    Some((len, false)) if len > 1 => (Kind::Punct, len),
                    _ if is_word_byte(byte) => (Kind::Word, word_after(0)),
                    _ => (Kind::Punct, 1),
                }
            }
        };
        let mut text = &source[at..at + len];
        if kind == Kind::LineComment {
            // The `\r` of a Windows line end is not part of a comment.
            text = text.trim_end_matches('\r');
        }
        out.push(Token {
            kind,
            text,
            start: at,
            line,
            first_on_line,
        });
        let token = &rest[..len];
        line += token.iter().filter(|b| **b == b'\n').count() as u32;
        first_on_line = false;
        at += len;
    }
    Ok(out)
}

/// The statement that is being read.
#[derive(Default)]
struct Open {
    /// Where its first word starts, and its line.
    start: Option<(usize, u32)>,
    end: usize,
    /// Its first words, as far as they tell whether it makes a trigger.
    head: Vec<String>,
    /// The two tokens before the one in hand were `;` and `end`.
    after_semi: bool,
    body_ended: bool,
}

impl Open {
    /// `create [temp|temporary] trigger`: its body holds `;` of its own, and it ends at the `;`
    /// after the `end` that follows a `;`.
    fn is_trigger(&self) -> bool {
        let mut words = self.head.iter().map(String::as_str);
        words.next() == Some("create")
            && match words.next() {
                Some("temp" | "temporary") => words.next() == Some("trigger"),
                second => second == Some("trigger"),
            }
    }

    fn take(&mut self, token: &Token<'_>) {
        self.start.get_or_insert((token.start, token.line));
        self.end = token.start + token.text.len();
        if self.head.len() < 3 {
            self.head.push(token.text.to_ascii_lowercase());
        }
        self.body_ended = self.after_semi && token.is_word("end");
        self.after_semi = token.kind == Kind::Semi;
    }

    fn finish(&mut self, source: &str, into: &mut Vec<Sql>) {
        let done = std::mem::take(self);
        if let Some((start, line)) = done.start {
            into.push(Sql {
                text: source[start..done.end].to_string(),
                line,
            });
        }
    }
}

/// Cuts a file into its statements, without the `;` that ends them. With `headers`, a header line
/// ends a statement and starts a part; without, it is a plain comment.
pub fn cut(source: &str, headers: bool) -> Result<Vec<Part>, CutError> {
    let mut parts = Vec::new();
    let mut part = Part::default();
    let mut open = Open::default();
    for token in tokens(source)? {
        if headers {
            if let Some(text) = token.header() {
                open.finish(source, &mut part.statements);
                parts.push(std::mem::replace(
                    &mut part,
                    Part {
                        header: Some(Header {
                            line: token.line,
                            text: text.to_string(),
                            below: None,
                        }),
                        statements: Vec::new(),
                    },
                ));
                continue;
            }
        }
        if token.is_comment() {
            if let Some(header) = &mut part.header {
                if token.kind == Kind::LineComment
                    && token.first_on_line
                    && header.line.checked_add(1) == Some(token.line)
                {
                    header.below = token.text.strip_prefix("--").map(str::to_string);
                }
            }
            continue;
        }
        if token.kind == Kind::Semi && (!open.is_trigger() || open.body_ended) {
            open.finish(source, &mut part.statements);
        } else {
            open.take(&token);
        }
    }
    open.finish(source, &mut part.statements);
    parts.push(part);
    Ok(parts)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn texts(source: &str) -> Vec<String> {
        cut(source, false)
            .unwrap()
            .into_iter()
            .flat_map(|part| part.statements)
            .map(|sql| sql.text)
            .collect()
    }

    fn headers(source: &str) -> Vec<String> {
        cut(source, true)
            .unwrap()
            .into_iter()
            .filter_map(|part| part.header)
            .map(|header| header.text)
            .collect()
    }

    #[test]
    fn a_semicolon_in_text_a_comment_or_a_quoted_name_does_not_end_a_statement() {
        for one in [
            "select ';'",
            "select 'a'';b'",
            "select 1 -- ;\n , 2",
            "select 1 /* ; */ , 2",
            "select \"a;b\" from t",
            "select \"a\"\";b\" from t",
            "select [a;b] from t",
            "select `a;b` from t",
            "select `a``;b` from t",
            "select x';'",
        ] {
            assert_eq!(texts(&format!("{one}; select 2;")), [one, "select 2"]);
        }
    }

    #[test]
    fn empty_statements_and_comments_alone_give_nothing() {
        assert_eq!(texts(""), Vec::<String>::new());
        assert_eq!(texts(" ;; -- a\n /* b */ ;\n"), Vec::<String>::new());
        assert_eq!(
            texts("-- a\nselect 1 -- b\n;-- c\n select 2 /* d */"),
            ["select 1", "select 2"]
        );
    }

    #[test]
    fn a_trigger_keeps_its_body() {
        for trigger in [
            "create trigger t after insert on a begin\n\
             update a set n = case when n > 1 then 2 else 3 end;\n\
             insert into b values ('end;');\n -- end;\n end",
            "CREATE TEMP TRIGGER t AFTER DELETE ON a BEGIN select 1; END",
            "create temporary trigger t after update on a when case new.n when 1 then 1 end \
             begin delete from b; /* ; */ end",
        ] {
            assert_eq!(
                texts(&format!("{trigger};\nselect 2;")),
                [trigger, "select 2"]
            );
        }
        assert_eq!(
            texts("create table trigger_t (a); create view v as select 1; select 2"),
            [
                "create table trigger_t (a)",
                "create view v as select 1",
                "select 2"
            ]
        );
    }

    #[test]
    fn each_statement_has_the_line_of_its_first_word() {
        let parts = cut("-- note\r\n\r\nselect\r\n 1;\r\nselect 'a\r\nb'; x", false).unwrap();
        let got: Vec<(u32, &str)> = parts[0]
            .statements
            .iter()
            .map(|sql| (sql.line, sql.text.as_str()))
            .collect();
        assert_eq!(got, [(3, "select\r\n 1"), (5, "select 'a\r\nb'"), (6, "x")]);
    }

    #[test]
    fn a_header_is_a_line_that_starts_with_name_in_any_case_or_spacing() {
        let source = "--name:a :one\r\nselect 1\r\n  --   NAME : b :many\r\nselect 2;\n\
                      -- Name: c\nselect 3";
        assert_eq!(headers(source), ["a :one", "b :many", "c"]);
        let parts = cut(source, true).unwrap();
        assert_eq!(parts.len(), 4);
        assert!(parts[0].statements.is_empty());
        assert_eq!(parts[1].statements[0].text, "select 1");
        assert_eq!(parts[2].header.as_ref().unwrap().line, 3);
        assert_eq!(parts[3].statements[0].line, 6);
    }

    #[test]
    fn what_looks_like_a_header_inside_text_or_a_comment_is_not_one() {
        for source in [
            "select '\n-- name: a'",
            "/*\n-- name: a\n*/ select 1",
            "select \"\n-- name: a\"",
            "select 1 -- name: a",
            "/* b */ -- name: a",
            "-- named: a",
            "---name: a",
            "-- the name: a",
        ] {
            assert!(headers(source).is_empty(), "{source:?}");
        }
        // In `tables.sql` and `sample.sql` it is a comment.
        let parts = cut("select 1\n-- name: a\n, 2", false).unwrap();
        assert_eq!(parts.len(), 1);
        assert_eq!(parts[0].statements[0].text, "select 1\n-- name: a\n, 2");
    }

    #[test]
    fn what_is_not_closed_is_named_with_the_line_where_it_starts() {
        for (source, line, what) in [
            ("select 1;\nselect 'a;\n-- name: b", 2, "text"),
            ("select 'a''", 1, "text"),
            ("select \"a", 1, "quoted name"),
            ("\n\nselect [a", 3, "quoted name"),
            ("select `a", 1, "quoted name"),
            ("select 1 /* ; select 2", 1, "comment"),
            ("select 1;\n/* a\nselect 2;", 2, "comment"),
            ("select 1 /*", 1, "comment"),
            ("select 1 /*/", 1, "comment"),
        ] {
            assert_eq!(
                cut(source, true),
                Err(CutError::Unclosed { line, what }),
                "{source:?}"
            );
        }
        assert_eq!(
            cut("select 1\n\0", true),
            Err(CutError::ZeroCharacter { line: 2 })
        );
    }

    #[test]
    fn a_parameter_with_a_suffix_is_one_token_as_in_sqlite() {
        for param in [
            "#x",
            "#1",
            ":x(1)",
            ":x(;)",
            "$x('--/*)",
            ":x::y",
            "$::x",
            "@x::::(a",
            ":a$b",
        ] {
            let source = format!("select {param} ; select 2");
            let got: Vec<&str> = tokens(&source)
                .unwrap()
                .into_iter()
                .filter(|token| token.kind == Kind::Param)
                .map(|token| token.text)
                .collect();
            assert_eq!(got, [param], "{source:?}");
            assert_eq!(texts(&source).len(), 2, "{source:?}");
        }
        // These are no parameter: SQLite has no name for them.
        for source in [
            "select :",
            "select # x",
            "select @;",
            "select :(1)",
            "select '#x'",
            "select ::::",
        ] {
            assert!(
                tokens(source)
                    .unwrap()
                    .iter()
                    .all(|token| token.kind != Kind::Param),
                "{source:?}"
            );
        }
    }

    #[test]
    fn parameters_are_tokens_of_their_own() {
        let got: Vec<&str> = tokens("select :a, @b, $c, ?, ?12, 'x:y', a$b")
            .unwrap()
            .into_iter()
            .filter(|token| token.kind == Kind::Param)
            .map(|token| token.text)
            .collect();
        assert_eq!(got, [":a", "@b", "$c", "?", "?12"]);
    }
}
