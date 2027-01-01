//! The properties and values of a design (full-apps FA-R335, FA-R337): a list of what is
//! allowed. An own name is followed to every value that it is set to, and each is read again.

use std::collections::{BTreeMap, BTreeSet};

use crate::house::{HOUSE_COLOURS, HOUSE_SIZES};
use cssparser::{Parser, ParserInput, Token};
use lightningcss::properties::{Property, PropertyId};
use lightningcss::stylesheet::{ParserOptions, PrinterOptions};
use lightningcss::traits::Parse;
use lightningcss::values::color::CssColor;

/// The most values that one declaration can stand for.
const MOST: usize = 64;
/// The most text that `content` holds.
const WORDS: usize = 40;

/// The properties of a design. Another one is refused.
pub(super) const PROPERTIES: &[&str] = &[
    "display",
    "position",
    "inset",
    "top",
    "right",
    "bottom",
    "left",
    "inset-block",
    "inset-inline",
    "inset-block-start",
    "inset-block-end",
    "inset-inline-start",
    "inset-inline-end",
    "z-index",
    "box-sizing",
    "width",
    "height",
    "min-width",
    "min-height",
    "max-width",
    "max-height",
    "inline-size",
    "block-size",
    "min-inline-size",
    "min-block-size",
    "max-inline-size",
    "max-block-size",
    "aspect-ratio",
    "overflow",
    "overflow-x",
    "overflow-y",
    "visibility",
    "object-fit",
    "object-position",
    "isolation",
    "margin",
    "margin-top",
    "margin-right",
    "margin-bottom",
    "margin-left",
    "margin-block",
    "margin-block-start",
    "margin-block-end",
    "margin-inline",
    "margin-inline-start",
    "margin-inline-end",
    "padding",
    "padding-top",
    "padding-right",
    "padding-bottom",
    "padding-left",
    "padding-block",
    "padding-block-start",
    "padding-block-end",
    "padding-inline",
    "padding-inline-start",
    "padding-inline-end",
    "gap",
    "row-gap",
    "column-gap",
    "flex",
    "flex-basis",
    "flex-direction",
    "flex-flow",
    "flex-grow",
    "flex-shrink",
    "flex-wrap",
    "order",
    "align-content",
    "align-items",
    "align-self",
    "justify-content",
    "justify-items",
    "justify-self",
    "place-content",
    "place-items",
    "place-self",
    "grid",
    "grid-area",
    "grid-auto-columns",
    "grid-auto-flow",
    "grid-auto-rows",
    "grid-column",
    "grid-column-start",
    "grid-column-end",
    "grid-row",
    "grid-row-start",
    "grid-row-end",
    "grid-template",
    "grid-template-areas",
    "grid-template-columns",
    "grid-template-rows",
    "table-layout",
    "border-collapse",
    "border-spacing",
    "vertical-align",
    "container",
    "container-name",
    "container-type",
    "border",
    "border-width",
    "border-style",
    "border-color",
    "border-top",
    "border-right",
    "border-bottom",
    "border-left",
    "border-top-width",
    "border-right-width",
    "border-bottom-width",
    "border-left-width",
    "border-top-style",
    "border-right-style",
    "border-bottom-style",
    "border-left-style",
    "border-top-color",
    "border-right-color",
    "border-bottom-color",
    "border-left-color",
    "border-block",
    "border-block-start",
    "border-block-end",
    "border-inline",
    "border-inline-start",
    "border-inline-end",
    "border-radius",
    "border-top-left-radius",
    "border-top-right-radius",
    "border-bottom-left-radius",
    "border-bottom-right-radius",
    "border-start-start-radius",
    "border-start-end-radius",
    "border-end-start-radius",
    "border-end-end-radius",
    "outline",
    "outline-width",
    "outline-style",
    "outline-color",
    "outline-offset",
    "box-shadow",
    "color",
    "background",
    "background-color",
    "background-image",
    "background-position",
    "background-position-x",
    "background-position-y",
    "background-size",
    "background-repeat",
    "background-clip",
    "background-origin",
    "accent-color",
    "caret-color",
    "opacity",
    "font-size",
    "font-weight",
    "font-style",
    "font-variant-numeric",
    "letter-spacing",
    "word-spacing",
    "line-height",
    "text-align",
    "text-align-last",
    "text-indent",
    "text-transform",
    "text-decoration",
    "text-decoration-line",
    "text-decoration-color",
    "text-decoration-style",
    "text-decoration-thickness",
    "text-overflow",
    "text-shadow",
    "text-wrap",
    "white-space",
    "word-break",
    "overflow-wrap",
    "hyphens",
    "tab-size",
    "list-style",
    "list-style-type",
    "list-style-position",
    "transform",
    "transform-origin",
    "translate",
    "rotate",
    "scale",
    "transition",
    "transition-property",
    "transition-duration",
    "transition-delay",
    "transition-timing-function",
    "animation",
    "animation-name",
    "animation-duration",
    "animation-delay",
    "animation-iteration-count",
    "animation-direction",
    "animation-fill-mode",
    "animation-timing-function",
    "fill",
    "fill-opacity",
    "stroke",
    "stroke-width",
    "stroke-opacity",
    "stroke-linecap",
    "stroke-linejoin",
    "stroke-dasharray",
    "stroke-dashoffset",
    "content",
    "cursor",
];

/// Properties that the parser does not type, each with its words.
const WORDED: &[(&str, &[&str])] = &[
    (
        "object-fit",
        &["fill", "contain", "cover", "none", "scale-down"],
    ),
    ("isolation", &["auto", "isolate"]),
    (
        "text-wrap",
        &["wrap", "nowrap", "balance", "pretty", "stable"],
    ),
    (
        "font-variant-numeric",
        &[
            "normal",
            "tabular-nums",
            "lining-nums",
            "oldstyle-nums",
            "proportional-nums",
            "slashed-zero",
        ],
    ),
    ("table-layout", &["auto", "fixed"]),
    ("border-collapse", &["collapse", "separate"]),
];

const FUNCTIONS: &[&str] = &[
    "calc",
    "min",
    "max",
    "clamp",
    "color-mix",
    "linear-gradient",
    "radial-gradient",
    "conic-gradient",
    "repeating-linear-gradient",
    "repeating-radial-gradient",
    "repeating-conic-gradient",
    "translate",
    "translatex",
    "translatey",
    "translatez",
    "translate3d",
    "rotate",
    "rotatex",
    "rotatey",
    "rotatez",
    "rotate3d",
    "scale",
    "scalex",
    "scaley",
    "scalez",
    "scale3d",
    "skew",
    "skewx",
    "skewy",
    "matrix",
    "matrix3d",
    "perspective",
    "cubic-bezier",
    "steps",
    "linear",
    "minmax",
    "repeat",
    "fit-content",
];
const COLOUR_FUNCTIONS: &[&str] = &[
    "rgb",
    "rgba",
    "hsl",
    "hsla",
    "hwb",
    "lab",
    "lch",
    "oklab",
    "oklch",
    "color",
    "light-dark",
    "device-cmyk",
    "contrast-color",
];
const UNITS: &[&str] = &[
    "px", "em", "rem", "ex", "ch", "lh", "rlh", "vw", "vh", "vmin", "vmax", "vi", "vb", "svw",
    "svh", "lvw", "lvh", "dvw", "dvh", "cqw", "cqh", "cqi", "cqb", "cqmin", "cqmax", "deg", "rad",
    "grad", "turn", "s", "ms", "fr",
];
/// Lengths of paper, in `design/print.css` only.
const PAPER_UNITS: &[&str] = &["pt", "pc", "cm", "mm", "in", "q"];

/// What is wrong with a value, and what to write instead.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct Wrong {
    pub(super) what: String,
    pub(super) fix: String,
}

pub(super) fn wrong(what: impl Into<String>, fix: impl Into<String>) -> Wrong {
    Wrong {
        what: what.into(),
        fix: fix.into(),
    }
}

const COLOUR_FIX: &str = "use a house colour, such as var(--h-main) or var(--h-ink), \
                          `transparent`, `currentColor`, or `color-mix()` of them";

fn colour(word: &str) -> Wrong {
    wrong(format!("`{word}` is a colour of your own"), COLOUR_FIX)
}

/// Whether a custom property belongs to VAM, in any case of its letters.
pub(super) fn reserved(name: &str) -> bool {
    let low = name.to_ascii_lowercase();
    ["--h-", "--b-", "--vam-"]
        .iter()
        .any(|p| low.starts_with(p))
}

fn house(name: &str) -> bool {
    name.strip_prefix("--h-")
        .is_some_and(|short| HOUSE_COLOURS.contains(&short) || HOUSE_SIZES.contains(&short))
}

/// The text with each house name put as a value of its kind, for the parser to read.
pub(super) fn sampled(value: &str) -> String {
    let mut out = value.to_string();
    for name in HOUSE_COLOURS {
        out = out.replace(&format!("var(--h-{name})"), "#010203");
    }
    for name in HOUSE_SIZES {
        let sample = match name {
            "fast" => "0.15s",
            "slow" => "0.4s",
            "ease" => "ease",
            r if r.starts_with('r') => "7px",
            _ => "17px",
        };
        out = out.replace(&format!("var(--h-{name})"), sample);
    }
    out
}

/// The values of own names, as written anywhere in the design.
pub(super) type Vars = BTreeMap<String, BTreeSet<String>>;

/// Whether every own name that `value` reads, also through other names, is one that is set.
pub(super) fn all_set(value: &str, vars: &Vars) -> Result<(), Wrong> {
    let mut texts = vec![value];
    let mut seen = BTreeSet::new();
    while let Some(text) = texts.pop() {
        let mut names = Vec::new();
        let mut input = ParserInput::new(text);
        read_names(&mut Parser::new(&mut input), &mut names, 0)?;
        for name in names.into_iter().filter(|n| !reserved(n)) {
            let Some((key, values)) = vars.get_key_value(&name) else {
                return Err(wrong(
                    format!("`{name}` is never set, and a motion reads only own names that are"),
                    "set it in the design, or write the value here",
                ));
            };
            if seen.insert(key) {
                texts.extend(values.iter().map(String::as_str));
            }
        }
    }
    Ok(())
}

/// The names that the `var()`s of a value read, their fallbacks too.
fn read_names(
    parser: &mut Parser<'_, '_>,
    names: &mut Vec<String>,
    depth: usize,
) -> Result<(), Wrong> {
    let unreadable = || wrong("this value can't be read", "write it simpler");
    while let Ok(token) = parser.next_including_whitespace_and_comments().cloned() {
        let is_var = matches!(&token, Token::Function(n) if n.eq_ignore_ascii_case("var"));
        if matches!(
            token,
            Token::Function(_)
                | Token::ParenthesisBlock
                | Token::SquareBracketBlock
                | Token::CurlyBracketBlock
        ) {
            if depth >= 16 {
                return Err(unreadable());
            }
            parser
                .parse_nested_block(|p| {
                    if is_var {
                        if let Ok(name) = p.try_parse(|p| p.expect_ident_cloned()) {
                            names.push(name.to_string());
                        }
                    }
                    Ok::<_, cssparser::ParseError<'_, ()>>(read_names(p, names, depth + 1))
                })
                .map_err(|_| unreadable())??;
        }
    }
    Ok(())
}

/// Every text that `value` can stand for, own names put in. House names stay as written.
pub(super) fn expand(value: &str, vars: &Vars) -> Result<Vec<String>, Wrong> {
    let mut input = ParserInput::new(value);
    let mut stack = Vec::new();
    let mut steps = 0;
    expanded(&mut Parser::new(&mut input), vars, &mut stack, &mut steps)
}

fn too_many() -> Wrong {
    wrong(
        "own names here stand for too many values",
        "set each own name to fewer values",
    )
}

fn expanded<'v>(
    parser: &mut Parser<'_, '_>,
    vars: &'v Vars,
    stack: &mut Vec<&'v str>,
    steps: &mut usize,
) -> Result<Vec<String>, Wrong> {
    let mut all = vec![String::new()];
    loop {
        *steps += 1;
        if *steps > 20_000 {
            return Err(too_many());
        }
        let start = parser.position();
        let Ok(token) = parser.next_including_whitespace_and_comments().cloned() else {
            break;
        };
        let (open, close) = match &token {
            Token::Function(name) => (format!("{name}("), ")"),
            Token::ParenthesisBlock => ("(".to_string(), ")"),
            Token::SquareBracketBlock => ("[".to_string(), "]"),
            Token::CurlyBracketBlock => ("{".to_string(), "}"),
            _ => {
                let text = match token {
                    Token::Comment(_) => " ",
                    _ => parser.slice_from(start),
                };
                all.iter_mut().for_each(|a| a.push_str(text));
                continue;
            }
        };
        let is_var = matches!(&token, Token::Function(n) if n.eq_ignore_ascii_case("var"));
        let options = parser
            .parse_nested_block(|p| {
                let found = if is_var {
                    var(p, vars, stack, steps)
                } else {
                    expanded(p, vars, stack, steps).map(|inner| {
                        let whole = inner.into_iter();
                        whole.map(|i| format!("{open}{i}{close}")).collect()
                    })
                };
                Ok::<_, cssparser::ParseError<'_, ()>>(found)
            })
            .map_err(|_| wrong("this value can't be read", "write it simpler"))??;
        if all.len() * options.len() > MOST {
            return Err(too_many());
        }
        let grown = all.iter();
        all = grown
            .flat_map(|a| options.iter().map(move |o| format!("{a}{o}")))
            .collect();
        if all.iter().any(|a| a.len() > 4096) {
            return Err(too_many());
        }
    }
    Ok(all)
}

fn var<'v>(
    parser: &mut Parser<'_, '_>,
    vars: &'v Vars,
    stack: &mut Vec<&'v str>,
    steps: &mut usize,
) -> Result<Vec<String>, Wrong> {
    let name = parser
        .expect_ident()
        .map_err(|_| wrong("a `var()` has no name", "write `var(--name)`"))?
        .to_string();
    let fallback = if parser.try_parse(|p| p.expect_comma()).is_ok() {
        Some(expanded(parser, vars, stack, steps)?)
    } else if parser.is_exhausted() {
        None
    } else {
        return Err(wrong("a `var()` can't be read", "write `var(--name)`"));
    };
    let mut found: Vec<String> = Vec::new();
    if reserved(&name) {
        if !house(&name) {
            return Err(wrong(
                format!("`var({name})` reads a name of VAM"),
                "read a house name, such as var(--h-ink), or an own name",
            ));
        }
        found.push(format!("var({name})"));
    } else {
        let Some((key, values)) = vars.get_key_value(&name) else {
            return match fallback {
                Some(fallback) => Ok(fallback),
                None => Err(wrong(
                    format!("`{name}` is never set"),
                    "set it in the design, or write the value here",
                )),
            };
        };
        if stack.contains(&key.as_str()) || stack.len() >= 16 {
            return Err(wrong(
                format!("`{name}` holds itself, in a circle"),
                "give it a value of its own",
            ));
        }
        stack.push(key);
        for value in values {
            let mut input = ParserInput::new(value);
            found.extend(expanded(&mut Parser::new(&mut input), vars, stack, steps)?);
            if found.len() > MOST {
                return Err(too_many());
            }
        }
        stack.pop();
    }
    found.extend(fallback.into_iter().flatten());
    found.sort();
    found.dedup();
    if found.len() > MOST {
        return Err(too_many());
    }
    Ok(found.into_iter().map(|v| format!(" {v} ")).collect())
}

/// Judges every token of a value: its colours, functions, units and texts. `name` is the
/// property, or the own name, that holds it.
pub(super) fn tokens(name: &str, value: &str, print: bool) -> Result<(), Wrong> {
    let own = name.starts_with("--");
    // Words here are names of things, never colours.
    let naming =
        name.starts_with("grid") || name.starts_with("animation") || name.starts_with("container");
    let texts = own
        || matches!(
            name,
            "content" | "grid" | "grid-template" | "grid-template-areas"
        );
    let grid = own || name.starts_with("grid");
    let mut input = ParserInput::new(value);
    walk(
        &mut Parser::new(&mut input),
        &Judge {
            naming,
            texts,
            grid,
            print,
        },
        0,
    )
}

struct Judge {
    naming: bool,
    texts: bool,
    grid: bool,
    print: bool,
}

fn walk(parser: &mut Parser<'_, '_>, judge: &Judge, depth: usize) -> Result<(), Wrong> {
    let unreadable = || wrong("this value can't be read", "write it simpler");
    loop {
        let Ok(token) = parser.next_including_whitespace_and_comments().cloned() else {
            return Ok(());
        };
        match token {
            Token::WhiteSpace(_) | Token::Comment(_) | Token::Comma => {}
            Token::Number { .. } | Token::Percentage { .. } => {}
            Token::Delim('+' | '-' | '*' | '/') => {}
            Token::Delim('!') => {
                return Err(wrong(
                    "`!important` is not allowed",
                    "write a closer selector",
                ))
            }
            Token::Ident(word) => {
                let low = word.to_ascii_lowercase();
                if low == "infinite" {
                    return Err(wrong(
                        "`infinite` motion is not allowed",
                        "write motion that ends: at most 3 times, within 2s",
                    ));
                }
                if low == "allow-discrete" {
                    return Err(wrong(
                        "`allow-discrete` is not allowed",
                        "remove it: `display` changes at once",
                    ));
                }
                let allowed = matches!(low.as_str(), "transparent" | "currentcolor");
                if !judge.naming && !allowed && CssColor::parse_string(&low).is_ok() {
                    return Err(colour(&word));
                }
            }
            Token::Hash(hex) | Token::IDHash(hex) => {
                // How the parser writes `transparent`.
                if !matches!(&*hex, "0000" | "00000000") {
                    return Err(colour(&format!("#{hex}")));
                }
            }
            Token::Dimension { unit, .. } => {
                let unit = unit.to_ascii_lowercase();
                let paper = judge.print && PAPER_UNITS.contains(&unit.as_str());
                if !paper && !UNITS.contains(&unit.as_str()) {
                    return Err(wrong(
                        format!("the unit `{unit}` is not allowed"),
                        "use px, rem, em, % or a unit of the box",
                    ));
                }
            }
            Token::QuotedString(_) if judge.texts => {}
            Token::QuotedString(_) => {
                return Err(wrong(
                    "a text in quotes stands only in `content`",
                    "put words in blocks",
                ))
            }
            Token::UnquotedUrl(_) | Token::BadUrl(_) => return Err(loads("url")),
            Token::Function(function) => {
                let function = function.to_ascii_lowercase();
                if COLOUR_FUNCTIONS.contains(&function.as_str()) {
                    return Err(colour(&format!("{function}()")));
                }
                if matches!(function.as_str(), "url" | "src" | "image-set" | "image") {
                    return Err(loads(&function));
                }
                if function != "var" && !FUNCTIONS.contains(&function.as_str()) {
                    return Err(wrong(
                        format!("`{function}()` is not allowed"),
                        "use calc(), min(), max(), clamp(), color-mix(), a gradient or a transform",
                    ));
                }
                nested(parser, judge, depth)?;
            }
            Token::ParenthesisBlock => nested(parser, judge, depth)?,
            Token::SquareBracketBlock if judge.grid => nested(parser, judge, depth)?,
            _ => return Err(unreadable()),
        }
    }
}

fn nested(parser: &mut Parser<'_, '_>, judge: &Judge, depth: usize) -> Result<(), Wrong> {
    if depth >= 16 {
        return Err(wrong("this value is nested too deep", "write it simpler"));
    }
    parser
        .parse_nested_block(|p| Ok::<_, cssparser::ParseError<'_, ()>>(walk(p, judge, depth + 1)))
        .map_err(|_| wrong("this value can't be read", "write it simpler"))?
}

fn loads(function: &str) -> Wrong {
    wrong(
        format!("`{function}()` loads a picture or a file, and a design loads nothing"),
        "use a piece of VAM, or a gradient of house colours",
    )
}

/// The parsed property, when the parser knows both the name and the whole value.
pub(super) fn typed<'a>(name: &'a str, value: &'a str) -> Option<Property<'a>> {
    let id = PropertyId::from(name);
    match Property::parse_string(id, value, ParserOptions::default()) {
        Ok(Property::Unparsed(_) | Property::Custom(_)) | Err(_) => None,
        Ok(property) => Some(property),
    }
}

/// The number of a parsed opacity, `0.4` and `40%` alike.
fn number(property: &Property<'_>) -> Option<f32> {
    let text = property
        .value_to_css_string(PrinterOptions::default())
        .ok()?;
    match text.strip_suffix('%') {
        Some(percent) => percent.parse::<f32>().ok().map(|p| p / 100.0),
        None => text.parse().ok(),
    }
}

/// What a declaration stands in, as far as its value matters.
#[derive(Debug, Clone, Copy, Default)]
pub(super) struct Place {
    /// Every subject is `::before` or `::after`.
    pub(super) drawn: bool,
    /// Every subject may be taken out of the flow: drawn, or a box of an HTML part that holds
    /// nothing to press.
    pub(super) movable: bool,
    /// A step of `@keyframes`.
    pub(super) step: bool,
    pub(super) print: bool,
}

/// What one value can do to what is seen.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub(super) struct Seen {
    /// Hidden or see-through: only a step of a motion that ends visible may.
    pub(super) low: bool,
}

/// The rules of one property for one of the values that a declaration stands for.
pub(super) fn judge(name: &str, value: &str, place: Place) -> Result<Seen, Wrong> {
    let text = value.trim();
    let word = text.to_ascii_lowercase();
    let mut seen = Seen::default();
    if name == "position" && word == "inherit" {
        return Err(wrong(
            "`position: inherit` takes the place of the box around it",
            "write `static` or `relative`",
        ));
    }
    if matches!(word.as_str(), "inherit" | "unset") {
        return Ok(seen);
    }
    tokens(name, text, place.print)?;
    if matches!(word.as_str(), "initial" | "revert" | "revert-layer") {
        return Err(wrong(
            format!("`{word}` is not allowed"),
            "write the value, `inherit` or `unset`",
        ));
    }
    if name == "font-size" {
        let fine = (1..=6).any(|n| text == format!("var(--h-t{n})"));
        if !fine {
            return Err(wrong(
                format!("`{text}` is no house size"),
                "write var(--h-t1), the largest, to var(--h-t6)",
            ));
        }
        return Ok(seen);
    }
    if name.ends_with("radius") {
        let corner = |c: &str| {
            matches!(c, "0" | "50%" | "/") || (1..=3).any(|n| c == format!("var(--h-r{n})"))
        };
        if !text.replace('/', " / ").split_whitespace().all(corner) {
            return Err(wrong(
                format!("`{text}` is no house corner"),
                "write var(--h-r1), var(--h-r2), var(--h-r3), 0 or 50%",
            ));
        }
        return Ok(seen);
    }
    if name == "content" {
        return content(text, place).map(|()| seen);
    }
    if let Some((_, words)) = WORDED.iter().find(|(n, _)| *n == name) {
        let fine = text.split_whitespace().all(|w| words.contains(&w));
        if !fine {
            let list = words.join(", ");
            return Err(wrong(
                format!("`{text}` is no value of `{name}`"),
                format!("write {list}"),
            ));
        }
        return Ok(seen);
    }
    let sample = sampled(text);
    // The parser knows no `outline-offset`: it is read as the length it is.
    let read_as = if name == "outline-offset" {
        "margin-top"
    } else {
        name
    };
    let Some(property) = typed(read_as, &sample) else {
        return Err(wrong(
            format!("`{text}` is no value of `{name}` that can be read"),
            format!("write a plain value of `{name}`"),
        ));
    };
    match name {
        "position" => {
            match word.as_str() {
                "static" | "relative" => {}
                "absolute" if place.step => {
                    return Err(wrong(
                        "a motion can't change `position`",
                        "move with `transform`",
                    ))
                }
                "absolute" if place.movable => {}
                "absolute" => return Err(wrong(
                    "`position: absolute` can lay a thing over what is pressed",
                    "use grid or flex; it stands only on ::before, ::after and on a class of an \
                     HTML part whose box holds nothing to press",
                )),
                _ => {
                    return Err(wrong(
                        format!("`position: {word}` is not allowed"),
                        "leave it: the page keeps its own scroll",
                    ))
                }
            }
        }
        "cursor" if !matches!(word.as_str(), "pointer" | "default") => {
            return Err(wrong(
                format!("`cursor: {word}` is not allowed"),
                "write `pointer` or `default`",
            ))
        }
        "opacity" | "fill-opacity" | "stroke-opacity" => {
            let Some(number) = number(&property) else {
                return Err(wrong(
                    format!("`{text}` is no number"),
                    "write a number from 0.4 to 1",
                ));
            };
            seen.low = number < 0.4;
        }
        "visibility" => seen.low = word != "visible",
        "container" | "container-name" => {
            let vam = word
                .split(|c: char| c.is_whitespace() || c == '/')
                .any(|w| w.starts_with("vam"));
            if vam {
                return Err(wrong(
                    "names that start with `vam` are VAM's",
                    "name the container otherwise",
                ));
            }
        }
        _ => {}
    }
    Ok(seen)
}

/// `content` draws at most a few words, and only on `::before` and `::after`: on an element it
/// would take the place of its own words.
fn content(value: &str, place: Place) -> Result<(), Wrong> {
    if !place.drawn {
        return Err(wrong(
            "`content` stands only on `::before` and `::after`",
            "write the words in a block",
        ));
    }
    if ["none", "normal"]
        .iter()
        .any(|w| value.eq_ignore_ascii_case(w))
    {
        return Ok(());
    }
    let mut input = ParserInput::new(value);
    let mut parser = Parser::new(&mut input);
    let mut length = 0;
    while let Ok(token) = parser.next() {
        match token {
            Token::QuotedString(text) => length += text.chars().count(),
            _ => {
                return Err(wrong(
                    "`content` takes texts in quotes",
                    "write `content: \"new\"`",
                ))
            }
        }
    }
    if length > WORDS {
        return Err(wrong(
            format!("`content` holds {length} characters, at most {WORDS}"),
            "text belongs in blocks",
        ));
    }
    Ok(())
}

/// What to write instead of a property that no design has.
pub(super) fn instead(name: &str) -> Option<&'static str> {
    Some(match name {
        "font" | "font-family" => {
            "the letters are the company's: leave them, and size text with var(--h-t1) to \
             var(--h-t6)"
        }
        "filter" | "backdrop-filter" | "mix-blend-mode" | "mask" | "mask-image" => {
            "use a lighter house colour"
        }
        "pointer-events" | "user-select" => "remove it: what is shown can be pressed and read",
        _ => return None,
    })
}
