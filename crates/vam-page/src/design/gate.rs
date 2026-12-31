//! The second gate of a design (full-apps FA-R336): the written text is read again as a stranger
//! would read it, and holds only what a design may.

use super::{selector, value, write};
use lightningcss::declaration::DeclarationBlock;
use lightningcss::rules::{CssRule, CssRuleList};
use lightningcss::stylesheet::{ParserOptions, PrinterOptions, StyleSheet};
use lightningcss::traits::ToCss;

/// Whether `css` may go into a page. `paper` for what stands for print.
pub(super) fn passes(css: &str, paper: bool) -> bool {
    if css.is_empty() {
        return true;
    }
    let options = ParserOptions {
        error_recovery: false,
        ..ParserOptions::default()
    };
    let Some(guard) = canonical_guard() else {
        return false;
    };
    let Some(around) = canonical(selector::NOT_AROUND_A_QUESTION) else {
        return false;
    };
    StyleSheet::parse(css, options).is_ok_and(|sheet| {
        let gate = Gate {
            around,
            unboxing: unboxes(&sheet.rules),
            guard,
            paper,
        };
        gate.rules(&sheet.rules, false)
    })
}

/// What every rule of one sheet is read with.
struct Gate {
    guard: String,
    /// [`selector::NOT_AROUND_A_QUESTION`] as the parser writes it.
    around: String,
    /// Whether a step of some motion may take a box away.
    unboxing: bool,
    paper: bool,
}

/// Whether a step of a motion may take a box away.
fn unboxes(list: &CssRuleList<'_>) -> bool {
    list.0.iter().any(|rule| match rule {
        CssRule::Keyframes(rule) => rule
            .keyframes
            .iter()
            .any(|k| takes_a_box(&k.declarations, false)),
        CssRule::Media(rule) => unboxes(&rule.rules),
        CssRule::Supports(rule) => unboxes(&rule.rules),
        CssRule::Container(rule) => unboxes(&rule.rules),
        _ => false,
    })
}

/// Whether a block may take a box away: by its `display`, or with `motions` by naming one.
fn takes_a_box(block: &DeclarationBlock<'_>, motions: bool) -> bool {
    block.declarations.iter().any(|property| {
        let Ok(text) = property.to_css_string(false, PrinterOptions::default()) else {
            return true;
        };
        text.split_once(':').is_none_or(|(name, value)| {
            (name == "display" && selector::takes_box(value.trim()))
                || (motions && matches!(name, "animation" | "animation-name"))
        })
    })
}

/// The guard as the parser writes it.
fn canonical_guard() -> Option<String> {
    canonical(&selector::guard())
}

/// The end of a selector as the parser writes it.
fn canonical(end: &str) -> Option<String> {
    let text = format!("a{end}{{top:0}}");
    let sheet = StyleSheet::parse(&text, ParserOptions::default()).ok()?;
    let CssRule::Style(style) = sheet.rules.0.first()? else {
        return None;
    };
    let written = style
        .selectors
        .to_css_string(PrinterOptions::default())
        .ok()?;
    written.strip_prefix('a').map(str::to_string)
}

/// Whether a condition is the one that motion stands in.
fn lets_move(query: &str) -> bool {
    let tight = |s: &str| s.split_whitespace().collect::<String>();
    write::WHERE_IT_MAY
        .strip_prefix("@media")
        .is_some_and(|may| tight(query) == tight(may))
}

impl Gate {
    /// `moving` inside the condition that motion stands in.
    fn rules(&self, list: &CssRuleList<'_>, moving: bool) -> bool {
        let paper = self.paper;
        list.0.iter().all(|rule| match rule {
            CssRule::Style(style) => {
                let apart = takes_a_box(&style.declarations, self.unboxing);
                let selectors = style.selectors.0.iter().all(|one| {
                    let mut alone = style.selectors.clone();
                    alone.0.retain(|s| s == one);
                    let text = alone.to_css_string(PrinterOptions::default());
                    text.is_ok_and(|text| self.subject_is_guarded(&text, apart))
                });
                let beside = style.selectors.0.iter().all(|one| {
                    let mut alone = style.selectors.clone();
                    alone.0.retain(|s| s == one);
                    let text = alone.to_css_string(PrinterOptions::default());
                    text.is_ok_and(|t| t.ends_with(":before") || t.ends_with(":after"))
                });
                selectors
                    && style.rules.0.is_empty()
                    && (beside && takes_no_press(&style.declarations)
                        || declarations(&style.declarations, paper))
                    && (moving || !plays(&style.declarations))
            }
            CssRule::Media(rule) => {
                let query = rule.query.to_css_string(PrinterOptions::default());
                let moving = moving || query.is_ok_and(|q| lets_move(&q));
                self.rules(&rule.rules, moving)
            }
            CssRule::Supports(rule) => self.rules(&rule.rules, moving),
            CssRule::Container(rule) => self.rules(&rule.rules, moving),
            CssRule::Keyframes(rule) => {
                crate::block::keyframes_name(&rule.name).starts_with(super::MOTION_PREFIX)
                    && rule
                        .keyframes
                        .iter()
                        .all(|k| declarations(&k.declarations, paper))
            }
            CssRule::Page(rule) => paper && rule.rules.is_empty(),
            _ => false,
        })
    }

    /// Whether the subject ends with the guard, with `apart` also with what keeps it off a box
    /// around an open question, and no name of VAM is out of place.
    fn subject_is_guarded(&self, selector: &str, apart: bool) -> bool {
        let guard = self.guard.as_str();
        let mut rest = selector;
        for pseudo in ["::before", "::after", ":before", ":after"] {
            if let Some(cut) = rest.strip_suffix(pseudo) {
                rest = cut;
                break;
            }
        }
        let Some(before) = rest.strip_suffix(guard) else {
            return false;
        };
        let before = match before.strip_suffix(self.around.as_str()) {
            Some(before) => before,
            None if apart => return false,
            None => before,
        };
        // Of VAM's names a selector holds only the pieces', and never a kept one.
        let kept = [
            ".vam-b-confirm",
            ".vam-b-more",
            ".vam-b-updated",
            "data-vam",
        ];
        let before = before.strip_prefix(selector::OPENING).unwrap_or(before);
        let low = before.to_ascii_lowercase().replace(guard, "");
        let pieces = low
            .match_indices("vam-")
            .all(|(at, _)| low[..at].ends_with('.') && low[at..].starts_with("vam-b-"));
        pieces && !kept.iter().any(|k| low.contains(k)) && !low.contains('&')
    }
}

/// Whether a block is the one that VAM adds to what is drawn beside a thing.
fn takes_no_press(block: &DeclarationBlock<'_>) -> bool {
    let text = match block.declarations.as_slice() {
        [one] => one.to_css_string(false, PrinterOptions::default()).ok(),
        _ => None,
    };
    let (name, value) = super::NO_PRESS;
    block.important_declarations.is_empty()
        && text.is_some_and(|t| t.replace(' ', "") == format!("{name}:{value}"))
}

/// Whether a block makes something play.
fn plays(block: &DeclarationBlock<'_>) -> bool {
    block.declarations.iter().any(|property| {
        property
            .to_css_string(false, PrinterOptions::default())
            .map_or(true, |text| write::plays(&text))
    })
}

fn declarations(block: &DeclarationBlock<'_>, paper: bool) -> bool {
    block.important_declarations.is_empty()
        && block.declarations.iter().all(|property| {
            let Ok(text) = property.to_css_string(false, PrinterOptions::default()) else {
                return false;
            };
            let Some((name, value)) = text.split_once(':') else {
                return false;
            };
            let known = match name.strip_prefix("--") {
                Some(_) => !value::reserved(name),
                None => value::PROPERTIES.contains(&name),
            };
            known && value::tokens(name, value.trim(), paper).is_ok()
        })
}
