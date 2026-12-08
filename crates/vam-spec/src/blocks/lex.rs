//! The lexer (grammar.md section 3). The first lexical error stops it.

use super::issue::Code;

/// The longest one string may be, in characters.
pub const MAX_STRING_CHARS: usize = 2000;

#[derive(Debug, Clone, PartialEq)]
pub enum Tok {
    Str(String),
    Raw(String),
    Num {
        value: f64,
        int: bool,
    },
    Id(String),
    /// Punctuation or an operator.
    P(&'static str),
    Nl,
    Eof,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Token {
    pub tok: Tok,
    pub line: u32,
    pub col: u32,
}

/// A lexical or grammar error: the parser does not guess, so there is only ever one.
#[derive(Debug, Clone, PartialEq)]
pub struct ParseError {
    pub code: Code,
    pub line: u32,
    pub col: u32,
    pub message: String,
    pub fix: String,
}

impl ParseError {
    pub fn new(
        code: Code,
        line: u32,
        col: u32,
        message: impl Into<String>,
        fix: impl Into<String>,
    ) -> Self {
        ParseError {
            code,
            line,
            col,
            message: message.into(),
            fix: fix.into(),
        }
    }
}

const PUNCT2: [&str; 6] = ["==", "!=", "<=", ">=", "&&", "||"];
const PUNCT1: [&str; 19] = [
    "=", "(", ")", "[", "]", "{", "}", ",", ":", ".", "!", "<", ">", "+", "-", "*", "/", "?", "%",
];

pub fn lex(src: &str) -> Result<Vec<Token>, ParseError> {
    let chars: Vec<char> = src.chars().collect();
    let n = chars.len();
    let mut toks = Vec::new();
    let (mut i, mut line, mut col, mut depth) = (0usize, 1u32, 1u32, 0usize);

    macro_rules! adv {
        ($k:expr) => {
            for _ in 0..$k {
                if chars[i] == '\n' {
                    line += 1;
                    col = 1;
                } else {
                    col += 1;
                }
                i += 1;
            }
        };
    }
    let starts = |i: usize, s: &str| -> bool {
        s.chars()
            .enumerate()
            .all(|(k, c)| chars.get(i + k) == Some(&c))
    };

    while i < n {
        let c = chars[i];
        if c == '\r' || c == ' ' || c == '\t' {
            adv!(1);
            continue;
        }
        if c == '#' || starts(i, "//") {
            while i < n && chars[i] != '\n' {
                adv!(1);
            }
            continue;
        }
        if c == '\n' {
            if depth == 0 {
                toks.push(Token {
                    tok: Tok::Nl,
                    line,
                    col,
                });
            }
            adv!(1);
            continue;
        }
        let (sl, sc) = (line, col);
        if starts(i, "\"\"\"") {
            let mut j = i + 3;
            let mut found = None;
            while j + 3 <= n {
                if starts(j, "\"\"\"") {
                    found = Some(j);
                    break;
                }
                j += 1;
            }
            let Some(j) = found else {
                return Err(ParseError::new(
                    Code::UnterminatedString,
                    sl,
                    sc,
                    "a \"\"\" string is not closed",
                    "close it with \"\"\"",
                ));
            };
            let val: String = chars[i + 3..j].iter().collect();
            adv!(j + 3 - i);
            toks.push(Token {
                tok: Tok::Raw(val),
                line: sl,
                col: sc,
            });
            continue;
        }
        if c == '"' {
            let mut j = i + 1;
            let mut buf = String::new();
            loop {
                if j >= n || chars[j] == '\n' {
                    return Err(ParseError::new(
                        Code::UnterminatedString,
                        sl,
                        sc,
                        "string is not closed on this line",
                        "close it with \"; use \"\"\"...\"\"\" for text over several lines",
                    ));
                }
                let ch = chars[j];
                if ch == '\\' {
                    let Some(&e) = chars.get(j + 1) else {
                        return Err(ParseError::new(
                            Code::UnterminatedString,
                            sl,
                            sc,
                            "string is not closed",
                            "",
                        ));
                    };
                    match e {
                        '"' | '\\' | '/' => {
                            buf.push(e);
                            j += 2;
                        }
                        'n' => {
                            buf.push('\n');
                            j += 2;
                        }
                        't' => {
                            buf.push('\t');
                            j += 2;
                        }
                        'u' => {
                            let hex: String = chars
                                .get(j + 2..j + 6)
                                .map(|s| s.iter().collect())
                                .unwrap_or_default();
                            match (hex.len() == 4)
                                .then(|| u32::from_str_radix(&hex, 16).ok())
                                .flatten()
                                .and_then(char::from_u32)
                            {
                                Some(ch) => {
                                    buf.push(ch);
                                    j += 6;
                                }
                                None => {
                                    return Err(ParseError::new(
                                        Code::BadString,
                                        line,
                                        col + (j - i) as u32,
                                        "unknown escape \\u",
                                        "use \\\" \\\\ \\n \\t or \\uXXXX",
                                    ))
                                }
                            }
                        }
                        _ => {
                            return Err(ParseError::new(
                                Code::BadString,
                                line,
                                col + (j - i) as u32,
                                format!("unknown escape \\{e}"),
                                "use \\\" \\\\ \\n \\t or \\uXXXX",
                            ))
                        }
                    }
                    continue;
                }
                if ch == '"' {
                    break;
                }
                buf.push(ch);
                j += 1;
            }
            adv!(j + 1 - i);
            let len = buf.chars().count();
            if len > MAX_STRING_CHARS {
                return Err(ParseError::new(
                    Code::TooMany,
                    sl,
                    sc,
                    format!("string is {len} characters; limit {MAX_STRING_CHARS}"),
                    "shorten it, or put the text in the snapshot",
                ));
            }
            toks.push(Token {
                tok: Tok::Str(buf),
                line: sl,
                col: sc,
            });
            continue;
        }
        if c == '\'' || c == '`' {
            return Err(ParseError::new(
                Code::BadString,
                sl,
                sc,
                format!("strings use double quotes, not {c}"),
                "write \"text\"",
            ));
        }
        if c.is_ascii_digit() {
            let mut j = i;
            while j < n && chars[j].is_ascii_digit() {
                j += 1;
            }
            let mut int = true;
            if j + 1 < n && chars[j] == '.' && chars[j + 1].is_ascii_digit() {
                int = false;
                j += 1;
                while j < n && chars[j].is_ascii_digit() {
                    j += 1;
                }
            }
            let txt: String = chars[i..j].iter().collect();
            adv!(j - i);
            let value = txt.parse::<f64>().unwrap_or(0.0);
            toks.push(Token {
                tok: Tok::Num { value, int },
                line: sl,
                col: sc,
            });
            continue;
        }
        if c.is_ascii_alphabetic() || c == '_' {
            let mut j = i;
            while j < n && (chars[j].is_ascii_alphanumeric() || chars[j] == '_') {
                j += 1;
            }
            let w: String = chars[i..j].iter().collect();
            adv!(j - i);
            toks.push(Token {
                tok: Tok::Id(w),
                line: sl,
                col: sc,
            });
            continue;
        }
        if let Some(p) = PUNCT2.iter().find(|p| starts(i, p)) {
            adv!(2);
            toks.push(Token {
                tok: Tok::P(p),
                line: sl,
                col: sc,
            });
            continue;
        }
        if c == '&' || c == '|' {
            return Err(ParseError::new(
                Code::Syntax,
                sl,
                sc,
                format!("single '{c}'"),
                format!("write '{c}{c}'"),
            ));
        }
        if let Some(p) = PUNCT1.iter().find(|p| p.starts_with(c)) {
            match c {
                '(' | '[' | '{' => depth += 1,
                ')' | ']' | '}' => depth = depth.saturating_sub(1),
                _ => {}
            }
            adv!(1);
            toks.push(Token {
                tok: Tok::P(p),
                line: sl,
                col: sc,
            });
            continue;
        }
        return Err(match c {
            ';' => ParseError::new(
                Code::Syntax,
                sl,
                sc,
                "';' is not used",
                "end each statement with a new line",
            ),
            '$' => ParseError::new(
                Code::Syntax,
                sl,
                sc,
                "$state is not in blocks/1",
                "keep state in the handler; read values with data.*",
            ),
            '@' => ParseError::new(
                Code::Syntax,
                sl,
                sc,
                "'@' calls are not in blocks/1",
                "use Button(label, \"action\") or Form(\"action\", [...])",
            ),
            _ => ParseError::new(
                Code::Syntax,
                sl,
                sc,
                format!("unexpected character {c:?}"),
                "",
            ),
        });
    }
    toks.push(Token {
        tok: Tok::Nl,
        line,
        col,
    });
    toks.push(Token {
        tok: Tok::Eof,
        line,
        col,
    });
    Ok(toks)
}
