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
    StyleSheet::parse(css, options).is_ok_and(|sheet| rules(&sheet.rules, &guard, paper, false))
}

/// The guard as the parser writes it.
fn canonical_guard() -> Option<String> {
    let text = format!("a{}{{top:0}}", selector::guard());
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

/// `moving` inside the condition that motion stands in.
fn rules(list: &CssRuleList<'_>, guard: &str, paper: bool, moving: bool) -> bool {
    list.0.iter().all(|rule| match rule {
        CssRule::Style(style) => {
            let selectors = style.selectors.0.iter().all(|one| {
                let mut alone = style.selectors.clone();
                alone.0.retain(|s| s == one);
                let text = alone.to_css_string(PrinterOptions::default());
                text.is_ok_and(|text| subject_is_guarded(&text, guard))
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
            rules(&rule.rules, guard, paper, moving)
        }
        CssRule::Supports(rule) => rules(&rule.rules, guard, paper, moving),
        CssRule::Container(rule) => rules(&rule.rules, guard, paper, moving),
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

/// Whether the subject ends with the guard, and no name of VAM is out of place.
fn subject_is_guarded(selector: &str, guard: &str) -> bool {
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
