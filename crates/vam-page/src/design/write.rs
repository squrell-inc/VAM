//! How a design is written into a page: its motion stands where the company and the person's
//! device let it (full-apps FA-R342), so no rule of an app can win over either.

use super::Item;

/// How much a page moves, as the company set it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Motion {
    /// All of it, unless the device asks for less.
    Full,
    /// Only changes of colour and see-through.
    Calm,
    /// None.
    Still,
}

impl Motion {
    /// The company's `motion`. A word that is not known here moves nothing.
    pub fn of(word: &str) -> Motion {
        match word {
            "normal" => Motion::Full,
            "calm" => Motion::Calm,
            _ => Motion::Still,
        }
    }
}

/// Where motion stands: nothing of it plays on a device that asks for less.
pub(super) const WHERE_IT_MAY: &str = "@media (prefers-reduced-motion:no-preference)";

/// What a calm page may change.
const CALM: [&str; 16] = [
    "color",
    "background-color",
    "border-color",
    "border-top-color",
    "border-right-color",
    "border-bottom-color",
    "border-left-color",
    "outline-color",
    "text-decoration-color",
    "accent-color",
    "caret-color",
    "fill",
    "stroke",
    "opacity",
    "fill-opacity",
    "stroke-opacity",
];
/// What a calm page lets a transition change, after whatever the rule names.
const CALM_CHANGES: &str = "color,background-color,border-color,outline-color,\
text-decoration-color,fill,stroke,opacity,fill-opacity,stroke-opacity";

/// Whether a declaration makes something play.
pub(super) fn plays(name: &str) -> bool {
    name.starts_with("animation") || name.starts_with("transition")
}

fn block<'a>(declarations: impl IntoIterator<Item = &'a (String, String)>) -> String {
    let all: Vec<String> = declarations
        .into_iter()
        .map(|(name, value)| format!("{name}:{value}"))
        .collect();
    format!("{{{}}}", all.join(";"))
}

fn rule(selectors: &[String], declarations: &[(String, String)], motion: Motion) -> String {
    let selectors = selectors.join(",");
    let (mut moving, at_rest): (Vec<_>, Vec<_>) =
        declarations.iter().cloned().partition(|(n, _)| plays(n));
    let mut out = String::new();
    if !at_rest.is_empty() {
        out.push_str(&selectors);
        out.push_str(&block(&at_rest));
    }
    if motion == Motion::Still || moving.is_empty() {
        return out;
    }
    if motion == Motion::Calm && moving.iter().any(|(n, _)| n.starts_with("transition")) {
        moving.push(("transition-property".to_string(), CALM_CHANGES.to_string()));
    }
    out.push_str(&format!("{WHERE_IT_MAY}{{{selectors}{}}}", block(&moving)));
    out
}

pub(super) fn written(items: &[Item], motion: Motion) -> String {
    let mut out = String::new();
    for item in items {
        match item {
            Item::Rule {
                selectors,
                declarations,
            } => out.push_str(&rule(selectors, declarations, motion)),
            Item::Group { at, items } => {
                let inner = written(items, motion);
                if !inner.is_empty() {
                    out.push_str(&format!("{at}{{{inner}}}"));
                }
            }
            Item::Keyframes { name, steps } => {
                if motion == Motion::Still {
                    continue;
                }
                out.push_str(&format!("@keyframes {name}{{"));
                for (at, declarations) in steps {
                    let kept: Vec<_> = declarations
                        .iter()
                        .filter(|(n, _)| {
                            motion == Motion::Full
                                || CALM.contains(&n.as_str())
                                || n == "animation-timing-function"
                        })
                        .collect();
                    if !kept.is_empty() {
                        out.push_str(at);
                        out.push_str(&block(kept));
                    }
                }
                out.push('}');
            }
            Item::Page { head, declarations } => {
                out.push_str(head);
                out.push_str(&block(declarations));
            }
        }
    }
    out
}
