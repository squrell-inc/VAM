//! One look for every screen of an app (full-apps FA-R267). Squrell App swaps a screen in place
//! only when the CSS, actions, assets, fonts and language are those of the screen before, so each
//! is worked out from the programs of all screens with the frame, never from the data.

use std::collections::BTreeSet;

use super::model::{Call, Expr, ExprKind, Program};
use super::parts::Parts;
use super::style::Reached;

/// What all screens together bring into a page, apart from the style of the host.
#[derive(Default)]
pub(super) struct Look<'a> {
    /// The texts of the `Html` pieces, each once. The place of one here names its box.
    pub(super) html: Vec<&'a str>,
    pub(super) images: BTreeSet<&'a str>,
    pub(super) actions: BTreeSet<String>,
}

/// The argument `name` of `call`, which may stand at the place `at` without its name.
fn arg<'a>(call: &'a Call, at: usize, name: &str) -> Option<&'a Expr> {
    let named = call.named.iter().find(|n| n.name == name);
    named.map(|n| &n.value).or_else(|| call.pos.get(at))
}

impl<'a> Look<'a> {
    /// `screens` are the programs by the name of their screen, the frame in each.
    pub(super) fn of(screens: &'a [(String, Program)], parts: &'a Parts) -> Self {
        let mut look = Look::default();
        for (screen, program) in screens {
            let reached = Reached::of(program);
            for &call in &reached.calls {
                let text = |at, name| reached.value_text(arg(call, at, name)?);
                match call.name.as_str() {
                    "Form" => look.actions.extend(text(0, "action").map(str::to_string)),
                    "Button" => look.actions.extend(text(1, "action").map(str::to_string)),
                    "Go" => {
                        if let Some(ExprKind::Ref(to)) = arg(call, 1, "screen").map(|e| &e.kind) {
                            look.actions.insert(format!("go_{to}"));
                        }
                    }
                    "Back" => drop(look.actions.insert("back".to_string())),
                    "Pages" => drop(look.actions.insert(format!("go_{screen}"))),
                    "Nav" => {
                        if let Some(list) = arg(call, 0, "screens") {
                            look.entries(list, screens, &reached, 0);
                        }
                    }
                    "Html" => {
                        if let Some(html) = text(0, "html") {
                            if !look.html.contains(&html) {
                                look.html.push(html);
                            }
                        }
                    }
                    "Image" => look.images.extend(text(0, "src")),
                    name => {
                        let presses = parts.get(name).into_iter().flat_map(|p| &p.presses);
                        look.actions.extend(presses.map(|p| p.action.clone()));
                    }
                }
            }
        }
        look
    }

    /// The moves of a menu, whose names may stand in named lists.
    fn entries(
        &mut self,
        e: &'a Expr,
        screens: &[(String, Program)],
        reached: &Reached<'a>,
        depth: usize,
    ) {
        match &e.kind {
            ExprKind::List(items) if depth < 8 => {
                for item in items {
                    self.entries(item, screens, reached, depth + 1);
                }
            }
            ExprKind::Ref(name) if screens.iter().any(|(s, _)| s == name) => {
                self.actions.insert(format!("go_{name}"));
            }
            ExprKind::Ref(name) if depth < 8 => {
                if let Some(next) = reached.statement(name) {
                    self.entries(next, screens, reached, depth + 1);
                }
            }
            _ => {}
        }
    }
}
