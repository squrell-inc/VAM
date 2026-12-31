//! The strict mode for one filling of an app's HTML part (full-apps FA-R319): everything the page
//! check refuses, and what a part may not hold on top of it. A part stands among VAM's own pieces,
//! so it can't bring a sheet, an address, a picture, a colour of its own, a name that reaches
//! outside it, or anything that looks like VAM's.
//!
//! [`clean_part`] takes one fragment alone, so an element left open ends with it. It never uses
//! the rules of a page drawn from Blocks.

use crate::issue::{IssueKind, PageIssue};
use crate::{
    html, CleanOptions, CleanPage, FileSource, Limits, ReadError, MAX_DRAWN_ELEMENTS, WHOLE_TIMES,
};

pub(crate) use sending::{Added, Sending};
pub use sending::{Press, Sends};

mod sending;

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
    PART_EFFECTS.contains(&class)
        || !class.starts_with(char::is_uppercase)
            && !PART_CLASS_PREFIXES.iter().any(|p| low.starts_with(p))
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

fn page(body: &str) -> Fragment {
    let document = format!(
        "<!doctype html><html lang=\"en\"><head><title>part</title></head><body>{body}</body></html>"
    );
    Fragment(document.into_bytes())
}

/// Checks one filling of a part and returns it written out again from the parsed tree, or every
/// issue found. Lines are those of `fragment`.
pub fn clean_part(fragment: &str) -> Result<CleanPage, Vec<PageIssue>> {
    checked(fragment, &mut Sending::new(None))
}

/// The forms and buttons of a part that send, in the order of the text.
pub fn part_presses(fragment: &str) -> Result<Vec<Press>, Vec<PageIssue>> {
    let mut sending = Sending::new(None);
    checked(fragment, &mut sending)?;
    Ok(sending.presses)
}

/// [`clean_part`] with what VAM adds to each form and button that sends (full-apps FA-R320):
/// `add` says it for an action. A form gets a line for the answer, and its question when there is
/// one; a button outside a form that has a question is put into a form of its own.
pub fn send_part(
    fragment: &str,
    add: &mut dyn FnMut(&str) -> Sends,
) -> Result<String, Vec<PageIssue>> {
    let mut failed = None;
    let mut written = |action: &str| {
        let mut sends = add(action);
        let written = [Some(&mut sends.message), sends.question.as_mut()];
        for html in written.into_iter().flatten() {
            match as_written(html) {
                Ok(same) => *html = same,
                Err(issues) => failed = Some(issues),
            }
        }
        sends
    };
    let out = checked(fragment, &mut Sending::new(Some(&mut written)))?.body;
    if let Some(issues) = failed {
        return Err(issues);
    }
    stable(&out)?;
    Ok(out)
}

/// VAM's own HTML as the cleaner writes it, so that [`stable`] can compare the whole.
fn as_written(html: &str) -> Result<String, Vec<PageIssue>> {
    let options = CleanOptions {
        drawn: true,
        ..CleanOptions::default()
    };
    html::clean_page_as(ENTRY, &page(html), &options, None).map(|page| page.body)
}

fn checked(fragment: &str, sending: &mut Sending<'_>) -> Result<CleanPage, Vec<PageIssue>> {
    let checked = html::clean_page_as(
        ENTRY,
        &page(fragment),
        &CleanOptions::default(),
        Some(sending),
    )?;
    // The question goes in after this, so what stands here must read the same again.
    if sending.adds() {
        return Ok(checked);
    }
    stable(&checked.body)?;
    Ok(checked)
}

/// Whether a browser reads `body` as it is written, also inside a row of a list. A form or a
/// question that the browser would move somewhere else is no form or question there.
fn stable(body: &str) -> Result<(), Vec<PageIssue>> {
    let around = format!("<ul><li><section>{body}</section></li></ul>");
    // What VAM added may pass the caps of one page; the caller counts it against the page's.
    let caps = Limits::default();
    let options = CleanOptions {
        limits: Limits {
            elements: MAX_DRAWN_ELEMENTS * WHOLE_TIMES,
            html_bytes: caps.html_bytes * WHOLE_TIMES,
            ..caps
        },
        drawn: true,
        whole: true,
        ..CleanOptions::default()
    };
    match html::clean_page_as(ENTRY, &page(&around), &options, None) {
        Ok(again) if again.body == around => Ok(()),
        _ => Err(vec![PageIssue::new(
            IssueKind::ElementNotAllowed,
            ENTRY,
            1,
            "a browser would read this part another way than it is written",
            "put each element where HTML allows it, such as <li> in <ul> and <td> in <tr>",
        )]),
    }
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
            "method" => Some(not_allowed("remove it; VAM sends the form")),
            "aria-activedescendant"
            | "aria-controls"
            | "aria-describedby"
            | "aria-details"
            | "aria-errormessage"
            | "aria-flowto"
            | "aria-labelledby"
            | "aria-owns" => Some(not_allowed(
                "a part can't point at other elements; use aria-label",
            )),
            "aria-modal" => Some(not_allowed("VAM makes the pop-ups, use Dialog or Detail")),
            "name" if value.to_ascii_lowercase().starts_with("vam-") => {
                Some(not_allowed("names that start with vam- are VAM's"))
            }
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
