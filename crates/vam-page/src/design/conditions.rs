//! What `@media`, `@container` and `@supports` of a design may ask (full-apps FA-R334).

use super::value::{wrong, Wrong};
use cssparser::{Parser, ParserInput, Token};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Kind {
    Media,
    /// `@media` of `design/print.css`.
    Paper,
    Container,
    Supports,
}

const FEATURES: [&str; 8] = [
    "width",
    "min-width",
    "max-width",
    "height",
    "min-height",
    "max-height",
    "inline-size",
    "orientation",
];
const PREFERS: [&str; 2] = ["prefers-contrast", "prefers-reduced-motion"];
const ANSWERS: [&str; 7] = [
    "more",
    "less",
    "no-preference",
    "reduce",
    "custom",
    "portrait",
    "landscape",
];

fn refused(kind: Kind, word: &str) -> Wrong {
    if word.eq_ignore_ascii_case("print") {
        return wrong(
            "`@media print` is not read here",
            "write the style for paper in design/print.css",
        );
    }
    let fix = match kind {
        Kind::Media | Kind::Paper => "ask for a width, contrast or motion",
        Kind::Container => "ask for the width of a container, under a name of your own",
        Kind::Supports => "ask whether a declaration or `selector()` is supported",
    };
    wrong(format!("`{word}` can't be asked here"), fix)
}

/// Judges a condition as the parser wrote it.
pub(super) fn check(kind: Kind, condition: &str) -> Result<(), Wrong> {
    let mut input = ParserInput::new(condition);
    walk(&mut Parser::new(&mut input), kind, 0)
}

fn walk(parser: &mut Parser<'_, '_>, kind: Kind, depth: usize) -> Result<(), Wrong> {
    while let Ok(token) = parser.next().cloned() {
        match token {
            Token::Comma if kind != Kind::Container => {}
            Token::Delim('>' | '<' | '=' | '/' | '.' | '*' | '+' | '-' | '~') => {}
            Token::Colon => {}
            Token::Number { .. } | Token::Percentage { .. } | Token::Dimension { .. } => {}
            Token::Ident(word) => {
                let low = word.to_ascii_lowercase();
                let low = low.as_str();
                let fine = match kind {
                    Kind::Supports => !low.contains("vam") && !low.starts_with("--"),
                    _ if low == "and" || low == "or" => true,
                    _ if depth > 0 => {
                        FEATURES.contains(&low) || PREFERS.contains(&low) || ANSWERS.contains(&low)
                    }
                    Kind::Media => matches!(low, "screen" | "all"),
                    Kind::Paper => matches!(low, "screen" | "all" | "print"),
                    // The name of a container.
                    Kind::Container => !low.starts_with("vam") && low != "not",
                };
                if !fine {
                    return Err(refused(kind, &word));
                }
            }
            Token::Hash(_) | Token::IDHash(_) if kind == Kind::Supports => {}
            Token::ParenthesisBlock => nested(parser, kind, depth)?,
            Token::Function(name)
                if kind == Kind::Supports
                    && ["selector", "has", "is", "not", "calc", "color-mix"]
                        .iter()
                        .any(|f| name.eq_ignore_ascii_case(f)) =>
            {
                nested(parser, kind, depth)?
            }
            Token::Function(name) => return Err(refused(kind, &format!("{name}()"))),
            Token::UnquotedUrl(_) => return Err(refused(kind, "url()")),
            _ => return Err(refused(kind, "this")),
        }
    }
    Ok(())
}

fn nested(parser: &mut Parser<'_, '_>, kind: Kind, depth: usize) -> Result<(), Wrong> {
    if depth >= 8 {
        return Err(refused(kind, "( )"));
    }
    parser
        .parse_nested_block(|p| Ok::<_, cssparser::ParseError<'_, ()>>(walk(p, kind, depth + 1)))
        .map_err(|_| refused(kind, "( )"))?
}
