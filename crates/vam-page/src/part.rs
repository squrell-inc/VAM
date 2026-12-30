//! The strict mode for one filling of an app's HTML part (full-apps FA-R319): everything the page
//! check refuses, and what a part may not hold on top of it. A part stands among VAM's own pieces,
//! so it can't bring a sheet, an address, a picture, a colour of its own, a name that reaches
//! outside it, or anything that looks like VAM's.
//!
//! [`clean_part`] takes one fragment alone, so an element left open ends with it. It never uses
//! the rules of a page drawn from Blocks.

use crate::issue::{IssueKind, PageIssue};
use crate::{html, CleanOptions, CleanPage, FileSource, ReadError};

/// The file that a part's issues name; the caller puts the part's own file in its place.
const ENTRY: &str = "part.html";

/// No class of a part starts with one of these, but for [`PART_EFFECTS`].
pub const PART_CLASS_PREFIXES: [&str; 3] = ["vam-", "at-", "fx-"];
/// VAM's ready effects, which a part may name.
pub const PART_EFFECTS: [&str; 3] = ["fx-rise", "fx-draw", "fx-lift"];

/// The `style` properties of a part: size, space, grid and flex.
const STYLE_PROPERTIES: &[&str] = &[
    "width",
    "height",
    "min-width",
    "min-height",
    "max-width",
    "max-height",
    "aspect-ratio",
    "box-sizing",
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
    "display",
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
    "grid-column-end",
    "grid-column-start",
    "grid-row",
    "grid-row-end",
    "grid-row-start",
    "grid-template",
    "grid-template-areas",
    "grid-template-columns",
    "grid-template-rows",
];

/// SVG attributes that paint.
const PAINT_ATTRS: &[&str] = &[
    "fill",
    "stroke",
    "color",
    "stop-color",
    "flood-color",
    "lighting-color",
];
/// What they may say: nothing, or the colour of the text around.
const PAINT_WORDS: &[&str] = &["none", "currentColor", "inherit", "transparent"];

/// Whether a part may have this class.
pub fn part_class_allowed(class: &str) -> bool {
    let low = class.to_ascii_lowercase();
    PART_EFFECTS.contains(&class) || !PART_CLASS_PREFIXES.iter().any(|p| low.starts_with(p))
}

/// Whether a part may set this `style` property.
pub fn part_style_property(name: &str) -> bool {
    STYLE_PROPERTIES
        .iter()
        .any(|p| p.eq_ignore_ascii_case(name))
}

struct Fragment(Vec<u8>);

impl FileSource for Fragment {
    fn read(&self, path: &str, _max_bytes: usize) -> Result<Vec<u8>, ReadError> {
        if path == ENTRY {
            Ok(self.0.clone())
        } else {
            Err(ReadError::Missing)
        }
    }
}

/// Checks one filling of a part and returns it written out again from the parsed tree, or every
/// issue found. Lines are those of `fragment`.
pub fn clean_part(fragment: &str) -> Result<CleanPage, Vec<PageIssue>> {
    let document = format!(
        "<!doctype html><html lang=\"en\"><head><title>part</title></head><body>{fragment}</body></html>"
    );
    html::clean_page_as(
        ENTRY,
        &Fragment(document.into_bytes()),
        &CleanOptions::default(),
        true,
    )
}

/// Why a part may not have this element, when it may not.
pub(crate) fn element(local: &str, svg: bool) -> Option<(IssueKind, String, &'static str)> {
    let fix = match local {
        "style" | "link" => "remove it; a part uses the look of the app",
        "title" if !svg => "remove it; write the words as text",
        "animate" | "animateTransform" | "animateMotion" | "set" => {
            "remove it; a part does not move"
        }
        "img" | "picture" | "image" | "feImage" => {
            "remove it; a part has no pictures, draw with SVG shapes"
        }
        "dialog" => "remove it; VAM makes the pop-ups, use Dialog or Detail",
        _ => return None,
    };
    let message = format!("<{local}> is not allowed in a part");
    Some((IssueKind::ElementNotAllowed, message, fix))
}

/// What a part may not have among the attributes of one element: `written` as the agent gave
/// them, and `style` as it goes out.
pub(crate) fn attributes(
    local: &str,
    written: &[(String, String)],
    style: Option<&str>,
    file: &str,
    line: u32,
) -> Vec<PageIssue> {
    let mut out = Vec::new();
    let mut refuse = |kind, message: String, fix: &str| {
        out.push(PageIssue::new(kind, file, line, message, fix));
    };
    for (name, value) in written {
        let lower = name.to_ascii_lowercase();
        let lower = lower.as_str();
        let not_allowed = |fix: &'static str| {
            (
                IssueKind::AttributeNotAllowed,
                format!("`{name}` is not allowed in a part"),
                fix,
            )
        };
        let wrong = match lower {
            "id" => Some(not_allowed("use a class, or data-* for your own marks")),
            "for" => Some(not_allowed("put the field inside its <label>")),
            "popover" | "popovertarget" | "popovertargetaction" => {
                Some(not_allowed("VAM makes the pop-ups, use Dialog or Detail"))
            }
            "href" | "xlink:href" => Some(not_allowed(
                "a part has no addresses; use a button with data-vam-action",
            )),
            "pointer-events" | "overflow" | "filter" | "mask" => {
                Some(not_allowed("remove the attribute"))
            }
            _ if lower.starts_with("font") => {
                Some(not_allowed("a part uses the letters of the app"))
            }
            "data-vam-action" | "data-vam-message" => None,
            _ if lower.starts_with("data-vam-") => Some((
                IssueKind::ReservedAttribute,
                format!("`{name}` is not allowed in a part"),
                "a part may have data-vam-action and data-vam-message only",
            )),
            "role" => value
                .split_ascii_whitespace()
                .any(|r| r.eq_ignore_ascii_case("dialog") || r.eq_ignore_ascii_case("alertdialog"))
                .then(|| {
                    (
                        IssueKind::AttributeNotAllowed,
                        format!("`role=\"{value}\"` is not allowed in a part"),
                        "VAM makes the pop-ups, use Dialog or Detail",
                    )
                }),
            "type" if local == "input" && value.eq_ignore_ascii_case("image") => Some((
                IssueKind::AttributeNotAllowed,
                "a picture button is not allowed in a part".to_string(),
                "use <button>",
            )),
            "class" => value
                .split_ascii_whitespace()
                .find(|c| !part_class_allowed(c))
                .map(|c| {
                    (
                        IssueKind::AttributeNotAllowed,
                        format!("the class `{c}` is one of VAM's names"),
                        "start your classes with other letters than vam-, at- and fx-",
                    )
                }),
            _ if PAINT_ATTRS.contains(&lower) => value
                .split_ascii_whitespace()
                .any(|w| !PAINT_WORDS.iter().any(|p| p.eq_ignore_ascii_case(w)))
                .then(|| {
                    (
                        IssueKind::AttributeNotAllowed,
                        format!("`{name}` may not give a colour of its own"),
                        "write none or currentColor",
                    )
                }),
            "clip-path" if value.to_ascii_lowercase().contains("url") => {
                Some(not_allowed("a part can't point at another drawing"))
            }
            _ => None,
        };
        if let Some((kind, message, fix)) = wrong {
            refuse(kind, message, fix);
        }
    }
    if let Some(style) = style {
        if style.to_ascii_lowercase().contains("url(") {
            refuse(
                IssueKind::OutsideAddress,
                "`url()` is not allowed in the style of a part".to_string(),
                "remove it",
            );
        }
        match property_names(style) {
            Some(names) => {
                if let Some(name) = names.iter().find(|n| !part_style_property(n)) {
                    refuse(
                        IssueKind::CssParse,
                        format!("`{name}` is not allowed in the style of a part"),
                        "keep to size, space, grid and flex",
                    );
                }
            }
            None => refuse(
                IssueKind::CssParse,
                "the style of this element can't be read".to_string(),
                "write `name: value; name: value`",
            ),
        }
    }
    out
}

/// The property names of a `style` value, read with the CSS tokenizer; `None` when it is not a
/// plain list of declarations.
fn property_names(style: &str) -> Option<Vec<String>> {
    let mut input = cssparser::ParserInput::new(style);
    let mut parser = cssparser::Parser::new(&mut input);
    let mut names = Vec::new();
    loop {
        match parser.next() {
            Err(_) => return Some(names),
            Ok(cssparser::Token::Semicolon) => continue,
            Ok(cssparser::Token::Ident(name)) => names.push(name.to_string()),
            Ok(_) => return None,
        }
        parser.expect_colon().ok()?;
        // A block or a function is skipped whole, so its `;` does not end the declaration.
        while let Ok(token) = parser.next() {
            if matches!(token, cssparser::Token::Semicolon) {
                break;
            }
        }
    }
}

#[cfg(test)]
mod tests;
