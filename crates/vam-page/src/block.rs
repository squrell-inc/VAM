//! The CSS and the names of one `Html` block of a page drawn from Blocks (BK-R61): every rule
//! stays inside the block, and no name that VAM keeps is taken. It is judged on what the parser
//! read, never on the text, and what is not known here is not kept.

use crate::css::NESTING_CAP;
use lightningcss::rules::keyframes::{KeyframesName, KeyframesRule};
use lightningcss::rules::style::StyleRule;
use lightningcss::rules::{CssRule, CssRuleList};
use lightningcss::stylesheet::{ParserOptions, PrinterOptions, StyleSheet};
use lightningcss::traits::ToCss;

/// What is done with a rule or a name that a block can't have.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Mode {
    /// The page is being written: each one is an issue.
    Refuse,
    /// The page was written before and is drawn: each one is left out.
    Place,
}

/// The CSS of a block, apart from what may stand outside its box.
#[derive(Debug, Clone, Default)]
pub(crate) struct Placed {
    /// Rules that can't nest and reach nothing: keyframes and the like.
    pub(crate) free: String,
    /// The rules to nest under the class of the block's box.
    pub(crate) nested: String,
}

/// A rule that was not kept: where it starts (0-based line, column) and why.
pub(crate) struct Held {
    pub(crate) at: (u32, u32),
    pub(crate) why: String,
}

/// Whether a custom property is one that VAM works out and reads.
pub(crate) fn reserved_property(name: &str) -> bool {
    let low = name.to_ascii_lowercase();
    low.starts_with("--b-") || low.starts_with("--h-")
}

/// Whether a name for keyframes is one of VAM's.
pub(crate) fn reserved_keyframes(name: &str) -> bool {
    let low = name.to_ascii_lowercase();
    low.starts_with("vam-") || low.starts_with("h-")
}

pub(crate) fn keyframes_name<'a>(name: &'a KeyframesName<'_>) -> &'a str {
    match name {
        KeyframesName::Ident(ident) => &ident.0,
        KeyframesName::Custom(text) => text,
    }
}

/// Keeps the rules that stay inside the box, and prints them apart as [`Placed`]. `designed`
/// when the page wears an app's design.
pub(crate) fn place(
    sheet: &mut StyleSheet<'_>,
    designed: bool,
    held: &mut Vec<Held>,
) -> Option<Placed> {
    hold(&mut sheet.rules, true, designed, held);
    let (free, nested): (Vec<_>, Vec<_>) = std::mem::take(&mut sheet.rules.0)
        .into_iter()
        .partition(stands_free);
    let print =
        |sheet: &StyleSheet<'_>| sheet.to_css(PrinterOptions::default()).map(|r| r.code).ok();
    sheet.rules.0 = free;
    let free = print(sheet)?;
    sheet.rules.0 = nested;
    let nested = print(sheet)?;
    Some(Placed { free, nested })
}

/// The `<style>` text of the block whose box has the class `wrap`. `None` unless, read again, it
/// holds nothing but what [`place`] may write.
pub(crate) fn wrapped(free: &str, nested: &str, wrap: &str) -> Option<String> {
    let css = if nested.trim().is_empty() {
        free.to_string()
    } else {
        format!("{free}\n.{wrap} {{\n{nested}\n}}\n")
    };
    let options = ParserOptions {
        error_recovery: false,
        ..ParserOptions::default()
    };
    let mut sheet = StyleSheet::parse(&css, options).ok()?;
    let box_selector = format!(".{wrap}");
    let mut held = Vec::new();
    let mut outside = false;
    for rule in &mut sheet.rules.0 {
        match rule {
            CssRule::Style(style) => {
                let selector = style.selectors.to_css_string(PrinterOptions::default());
                outside |= selector.ok()? != box_selector;
                hold(&mut style.rules, true, false, &mut held);
            }
            rule if stands_free(rule) => {
                let mut one = CssRuleList(vec![rule.clone()]);
                hold(&mut one, true, false, &mut held);
            }
            _ => outside = true,
        }
    }
    let fine = held.is_empty() && !outside;
    drop(sheet);
    fine.then_some(css)
}

/// A rule that may stand outside the box, as it styles nothing by itself.
fn stands_free(rule: &CssRule<'_>) -> bool {
    matches!(
        rule,
        CssRule::Keyframes(_)
            | CssRule::Property(_)
            | CssRule::CounterStyle(_)
            | CssRule::LayerStatement(_)
            | CssRule::Ignored
    )
}

/// Drops what can't be in a block. `boxed` says that the rules' `&` may be the box itself.
fn hold(rules: &mut CssRuleList<'_>, boxed: bool, designed: bool, held: &mut Vec<Held>) {
    rules.0.retain_mut(|rule| match rule {
        CssRule::Style(style) => hold_style(style, boxed, designed, held),
        CssRule::Nesting(rule) => hold_style(&mut rule.style, boxed, designed, held),
        CssRule::Media(rule) => {
            hold(&mut rule.rules, boxed, designed, held);
            true
        }
        CssRule::Supports(rule) => {
            hold(&mut rule.rules, boxed, designed, held);
            true
        }
        CssRule::Container(rule) => {
            hold(&mut rule.rules, boxed, designed, held);
            true
        }
        CssRule::LayerBlock(rule) => {
            hold(&mut rule.rules, boxed, designed, held);
            true
        }
        CssRule::StartingStyle(rule) => {
            hold(&mut rule.rules, boxed, designed, held);
            true
        }
        CssRule::Property(rule) => {
            let name = rule.name.0.to_string();
            let why = if reserved_property(&name) {
                Some("VAM keeps this name")
            } else {
                designed.then_some("an app with a design registers none in an `Html` block")
            };
            if let Some(why) = why {
                held.push(Held {
                    at: (rule.loc.line, rule.loc.column),
                    why: format!("`@property {name}`: {why}"),
                });
            }
            why.is_none()
        }
        CssRule::Keyframes(rule) => {
            let name = keyframes_name(&rule.name);
            let why = if reserved_keyframes(name) {
                Some("VAM keeps this name")
            } else {
                sets_reserved(rule).then_some("its steps set a name that VAM keeps")
            };
            if let Some(why) = why {
                held.push(Held {
                    at: (rule.loc.line, rule.loc.column),
                    why: format!("`@keyframes {name}`: {why}"),
                });
            }
            why.is_none()
        }
        // Its name reaches the whole page, as a registered property does.
        CssRule::CounterStyle(rule) => {
            if designed {
                held.push(Held {
                    at: (rule.loc.line, rule.loc.column),
                    why: "`@counter-style`: an app with a design defines none in an `Html` block"
                        .to_string(),
                });
            }
            !designed
        }
        CssRule::NestedDeclarations(_) | CssRule::LayerStatement(_) | CssRule::Ignored => true,
        // The page check refuses these two by itself.
        CssRule::Import(_) | CssRule::Namespace(_) => true,
        // It styles the printout of the whole page.
        CssRule::Page(rule) => {
            held.push(Held {
                at: (rule.loc.line, rule.loc.column),
                why: "`@page` is not allowed in an `Html` block".to_string(),
            });
            false
        }
        CssRule::FontFace(rule) => {
            held.push(Held {
                at: (rule.loc.line, rule.loc.column),
                why: "`@font-face` is not allowed in an `Html` block".to_string(),
            });
            false
        }
        _ => {
            held.push(Held {
                at: (0, 1),
                why: "this at-rule is not allowed in an `Html` block".to_string(),
            });
            false
        }
    });
}

/// Whether a step of the motion sets a custom property that VAM works out.
fn sets_reserved(rule: &KeyframesRule<'_>) -> bool {
    rule.keyframes.iter().any(|frame| {
        let block = &frame.declarations;
        let mut all = block
            .declarations
            .iter()
            .chain(&block.important_declarations);
        all.any(|property| reserved_property(property.property_id().name()))
    })
}

fn hold_style(
    style: &mut StyleRule<'_>,
    boxed: bool,
    designed: bool,
    held: &mut Vec<Held>,
) -> bool {
    let selector = style.selectors.to_css_string(PrinterOptions::default());
    let inside = selector
        .as_deref()
        .ok()
        .and_then(|s| stays_inside(s, boxed));
    let Some(inner_boxed) = inside else {
        held.push(Held {
            at: (style.loc.line, style.loc.column),
            why: format!(
                "the rule `{}` reaches outside its `Html` block",
                selector.unwrap_or_default()
            ),
        });
        return false;
    };
    hold(&mut style.rules, inner_boxed, designed, held);
    true
}

/// Whether a selector list, nested in the box's rule, only reaches inside the box; if so, whether
/// its `&` rules may again be the box. `&` is read only where it anchors the selector, and behind
/// the box itself only `>` and a space lead on.
fn stays_inside(list: &str, boxed: bool) -> Option<bool> {
    let mut input = cssparser::ParserInput::new(list);
    let mut parser = cssparser::Parser::new(&mut input);
    let mut any_box = false;
    let mut one = Compound::default();
    loop {
        let token = match parser.next_including_whitespace_and_comments() {
            Ok(token) => token.clone(),
            Err(_) => break,
        };
        use cssparser::Token as T;
        match token {
            T::Comment(_) => {}
            T::WhiteSpace(_) => one.space(),
            T::Comma => {
                any_box |= one.end(boxed);
                one = Compound::default();
            }
            T::Delim(c @ ('>' | '+' | '~')) => one.combine(c, boxed),
            T::Delim('|') => return None,
            T::Delim('&') => {
                one.start();
                one.and = true;
            }
            T::Colon => {
                one.start();
                if !plain_pseudo(&mut parser) {
                    return None;
                }
            }
            T::Function(_) | T::ParenthesisBlock | T::SquareBracketBlock | T::CurlyBracketBlock => {
                one.start();
                if !plain_block(&mut parser) {
                    return None;
                }
            }
            _ => one.start(),
        }
        if one.wrong {
            return None;
        }
    }
    any_box |= one.end(boxed);
    Some(any_box)
}

/// Where [`stays_inside`] stands in one complex selector.
#[derive(Default)]
struct Compound {
    /// A compound is being read.
    open: bool,
    /// It holds `&`.
    and: bool,
    /// A space or a combinator came after it.
    spaced: bool,
    combinator: Option<char>,
    /// Compounds read before it.
    before: usize,
    wrong: bool,
}

impl Compound {
    fn space(&mut self) {
        self.spaced |= self.open;
    }

    fn combine(&mut self, c: char, boxed: bool) {
        // A selector that starts with a combinator is nested behind `&`.
        if !self.open && self.before == 0 {
            self.open = true;
            self.and = true;
        }
        if boxed && self.and && c != '>' {
            self.wrong = true;
        }
        self.combinator = Some(c);
        self.spaced = true;
    }

    fn start(&mut self) {
        if self.open && self.spaced {
            self.before += 1;
            self.and = false;
            self.spaced = false;
            self.combinator = None;
        }
        self.open = true;
    }

    /// Whether the subject of the selector that ends here is the box.
    fn end(&self, boxed: bool) -> bool {
        boxed && self.and && self.before == 0
    }
}

/// Whether what follows a `:` is no pseudo that leaves the rule's own box.
fn plain_pseudo(parser: &mut cssparser::Parser<'_, '_>) -> bool {
    const OUT: [&str; 5] = ["scope", "host", "host-context", "slotted", "part"];
    let out = |name: &str| OUT.iter().any(|o| name.eq_ignore_ascii_case(o));
    let state = parser.state();
    match parser.next_including_whitespace_and_comments().cloned() {
        // `::name` is read on the next turn.
        Ok(cssparser::Token::Colon) => {
            parser.reset(&state);
            true
        }
        Ok(cssparser::Token::Ident(name)) => !out(&name),
        Ok(cssparser::Token::Function(name)) => !out(&name) && plain_block(parser),
        _ => false,
    }
}

/// Whether nothing inside a block or a function says `&` or names a pseudo that leaves the box.
fn plain_block(parser: &mut cssparser::Parser<'_, '_>) -> bool {
    parser
        .parse_nested_block(|p| Ok::<bool, cssparser::ParseError<'_, ()>>(plain_tokens(p, 0)))
        .unwrap_or(false)
}

fn plain_tokens(parser: &mut cssparser::Parser<'_, '_>, depth: usize) -> bool {
    loop {
        let token = match parser.next_including_whitespace_and_comments() {
            Ok(token) => token.clone(),
            Err(_) => return true,
        };
        use cssparser::Token as T;
        match token {
            T::Delim('&') => return false,
            T::Colon => {
                if !plain_pseudo(parser) {
                    return false;
                }
            }
            T::Function(_) | T::ParenthesisBlock | T::SquareBracketBlock | T::CurlyBracketBlock => {
                if depth >= NESTING_CAP {
                    return false;
                }
                let inner = parser.parse_nested_block(|p| {
                    Ok::<bool, cssparser::ParseError<'_, ()>>(plain_tokens(p, depth + 1))
                });
                if !inner.unwrap_or(false) {
                    return false;
                }
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests;

#[cfg(test)]
mod designed_tests {
    use super::*;
    use lightningcss::stylesheet::ParserOptions;

    /// FA-R336: a name that reaches the whole page is not defined beside a design.
    #[test]
    fn a_counter_style_is_left_out_only_beside_a_design() {
        let css = "@counter-style dots { system: cyclic; symbols: a; }";
        for (designed, kept) in [(true, false), (false, true)] {
            let mut sheet = StyleSheet::parse(css, ParserOptions::default()).unwrap();
            let mut held = Vec::new();
            hold(&mut sheet.rules, true, designed, &mut held);
            assert_eq!(held.is_empty(), kept);
            assert_eq!(!sheet.rules.0.is_empty(), kept);
        }
    }
}
