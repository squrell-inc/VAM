//! The strict mode for one filling of an app's HTML part (full-apps FA-R319): everything the page
//! check refuses, and what a part may not hold on top of it. A part stands among VAM's own pieces,
//! so it can't bring a sheet, an address, a picture, a colour of its own, a name that reaches
//! outside it, or anything that looks like VAM's.
//!
//! [`clean_part`] takes one fragment alone, so an element left open ends with it. It never uses
//! the rules of a page drawn from Blocks.

use crate::house::{HOUSE_COLOURS, HOUSE_SIZES};
use crate::html::Rules;
use crate::issue::{IssueKind, PageIssue};
use crate::sink;
use crate::{
    html, CleanOptions, CleanPage, FileSource, Limits, ReadError, MAX_DRAWN_ELEMENTS, WHOLE_TIMES,
};
use markup5ever_rcdom::{Handle, NodeData};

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

/// What a person presses or writes in.
const PRESSED: [&str; 10] = [
    "a", "button", "details", "dialog", "form", "input", "label", "select", "summary", "textarea",
];

/// Each `class` value of a part's HTML as written, with whether its element is, holds or sits in
/// something to press (full-apps FA-R335). Read from the parsed tree.
pub fn part_class_places(fragment: &str) -> Vec<(String, bool)> {
    let document = page(fragment).0;
    let text = String::from_utf8_lossy(&document);
    let parsed = sink::parse(&text, &Limits::default());
    let mut found = Vec::new();
    class_places(&parsed.document, false, 0, &mut found);
    if parsed.stopped.is_some() {
        found.iter_mut().for_each(|(_, pressed)| *pressed = true);
    }
    found
}

/// Whether a part's HTML has anything to press.
pub fn part_holds_pressed(fragment: &str) -> bool {
    let document = page(fragment).0;
    let text = String::from_utf8_lossy(&document);
    let parsed = sink::parse(&text, &Limits::default());
    parsed.stopped.is_some() || class_places(&parsed.document, false, 0, &mut Vec::new())
}

/// Whether `node` is or holds something to press.
fn class_places(
    node: &Handle,
    inside: bool,
    depth: usize,
    found: &mut Vec<(String, bool)>,
) -> bool {
    let (mut pressed, mut class) = (false, None);
    if let NodeData::Element { name, attrs, .. } = &node.data {
        pressed = PRESSED.contains(&&*name.local);
        for attr in attrs.borrow().iter() {
            let key = &*attr.name.local;
            if key == "class" {
                class = Some(attr.value.to_string());
            }
            pressed |=
                key.starts_with("data-vam") || key.starts_with("popover") || key == "tabindex";
        }
    }
    let at = found.len();
    let classed = class.is_some();
    if let Some(class) = class {
        found.push((class, inside || pressed));
    }
    let mut holds = pressed;
    // As deep as the parser lets a page be.
    if depth < 128 {
        for child in node.children.borrow().iter() {
            holds |= class_places(child, inside || pressed, depth + 1, found);
        }
    }
    if let (true, true, Some(own)) = (holds, classed, found.get_mut(at)) {
        own.1 = true;
    }
    holds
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
    html::clean_page_as(ENTRY, &page(html), &options, Rules::Page).map(|(page, _)| page.body)
}

fn checked(fragment: &str, sending: &mut Sending<'_>) -> Result<CleanPage, Vec<PageIssue>> {
    let (checked, _) = html::clean_page_as(
        ENTRY,
        &page(fragment),
        &CleanOptions::default(),
        Rules::Part(sending),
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
    match html::clean_page_as(ENTRY, &page(&around), &options, Rules::Page) {
        Ok((again, _)) if again.body == around => Ok(()),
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
                .any(|w| !paint_word(w))
                .then(|| {
                    (
                        IssueKind::AttributeNotAllowed,
                        format!("`{name}` may not give a colour of its own"),
                        "write none, currentColor or a house name such as var(--h-main)",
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
        if let Some((message, fix)) = style_value_fault(style) {
            refuse(IssueKind::CssParse, message, fix);
        }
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

/// Whether a paint attribute may say this: a plain word, or one house colour and nothing more.
fn paint_word(word: &str) -> bool {
    let house = word
        .strip_prefix("var(--h-")
        .and_then(|w| w.strip_suffix(')'));
    house.is_some_and(|name| HOUSE_COLOURS.contains(&name))
        || PAINT_WORDS.iter().any(|p| p.eq_ignore_ascii_case(word))
}

/// What the values of a `style` may not say (full-apps FA-R339, FA-R335), judged on what the CSS
/// tokenizer reads, so that escapes and comments change nothing.
pub fn style_value_fault(style: &str) -> Option<(String, &'static str)> {
    let mut input = cssparser::ParserInput::new(style);
    value_fault(&mut cssparser::Parser::new(&mut input), 0).or_else(|| display_fault(style))
}

/// `display` says a plain word here: what a design can change is written in the design, where its
/// rules leave alone what holds an open question (full-apps FA-R334).
fn display_fault(style: &str) -> Option<(String, &'static str)> {
    let mut input = cssparser::ParserInput::new(style);
    let mut parser = cssparser::Parser::new(&mut input);
    let mut display = false;
    let mut starts = true;
    while let Ok(token) = parser.next() {
        match token {
            cssparser::Token::Semicolon => starts = true,
            cssparser::Token::Ident(name) if starts => {
                display = name.eq_ignore_ascii_case("display");
                starts = false;
            }
            cssparser::Token::Function(_) if display => {
                return Some((
                    "`display` takes a plain word in the style of a part".to_string(),
                    "write the word, or a `class` and its `display` in design/app.css",
                ));
            }
            _ => starts = false,
        }
    }
    None
}

fn value_fault(input: &mut cssparser::Parser<'_, '_>, depth: u8) -> Option<(String, &'static str)> {
    use cssparser::Token;
    loop {
        let token = input.next().ok()?.clone();
        let inside = match &token {
            Token::Delim('!') => {
                let message = "`!important` is not allowed in the style of a part".to_string();
                return Some((message, "remove it"));
            }
            Token::Function(name) => Some(name.to_ascii_lowercase()),
            Token::ParenthesisBlock | Token::SquareBracketBlock | Token::CurlyBracketBlock => {
                Some(String::new())
            }
            _ => None,
        };
        let Some(function) = inside else {
            continue;
        };
        if function == "url" || function.ends_with("image-set") {
            let message = format!("`{function}()` is not allowed in the style of a part");
            return Some((message, "remove it"));
        }
        if depth > 16 {
            let message = "the style of this element is nested too deep".to_string();
            return Some((message, "write it plainly"));
        }
        // The result of `parse_nested_block` says only whether all was read, so what was found is
        // carried out beside it.
        let mut found = None;
        let _ = input.parse_nested_block(|inner| {
            found = if function == "var" {
                var_fault(inner, depth)
            } else {
                value_fault(inner, depth + 1)
            };
            Ok::<_, cssparser::ParseError<'_, ()>>(())
        });
        if found.is_some() {
            return found;
        }
    }
}

/// The inside of one `var()`.
fn var_fault(input: &mut cssparser::Parser<'_, '_>, depth: u8) -> Option<(String, &'static str)> {
    const FIX: &str = "read a house name such as var(--h-r1), alone";
    let Ok(name) = input.expect_ident_cloned() else {
        let message = "a `var()` with no name is not allowed in the style of a part".to_string();
        return Some((message, FIX));
    };
    if name.starts_with("--b-") || name.starts_with("--vam-") {
        let message = format!("`{}` is one of VAM's own names", &*name);
        return Some((message, FIX));
    }
    if let Some(house) = name.strip_prefix("--h-") {
        let known = HOUSE_COLOURS.contains(&house) || HOUSE_SIZES.contains(&house);
        if !known || !input.is_exhausted() {
            let message = format!(
                "`{}` is no house name, or has a second value beside it",
                &*name
            );
            return Some((message, FIX));
        }
    }
    value_fault(input, depth + 1)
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
