//! The check of `class:` on a piece or a use (full-apps FA-R330, FA-R332).

use super::*;
use crate::app_files::design::{class_faults, CLASS};

impl<'a> Checker<'a> {
    pub(super) fn class_args(&mut self, call: &Call, path: &str, ctx: &Ctx) {
        if !self.classes {
            return;
        }
        let path = format!("{path}/{CLASS}");
        for (i, arg) in call.named.iter().filter(|n| n.name == CLASS).enumerate() {
            if i > 0 {
                let message = "'class' is given twice".to_string();
                let at = (arg.line, arg.col);
                self.err(Code::DuplicateProp, &path, at, message, "write it once");
            }
            self.class_text(&arg.value, &path, ctx);
        }
    }

    fn class_text(&mut self, e: &Expr, path: &str, ctx: &Ctx) {
        match &e.kind {
            ExprKind::Ref(_) => {
                let Some((target, p, names)) = self.deref(e, path) else {
                    return;
                };
                let n = names.len();
                self.stack.extend(names);
                self.class_text(target, &p, ctx);
                let keep = self.stack.len() - n;
                self.stack.truncate(keep);
            }
            ExprKind::Str(text) | ExprKind::Raw(text) => {
                let screens = self.screens.as_ref().map(|s| s.all);
                let is_screen = |name: &str| screens.is_some_and(|all| all.contains_key(name));
                for (wrong, fix) in class_faults(text, &is_screen) {
                    self.err(Code::BadName, path, (e.line, e.col), wrong, fix);
                }
                if matches!(e.kind, ExprKind::Str(_)) {
                    self.check_interp(e, text, path, ctx);
                }
            }
            _ => self.wrong(
                e,
                path,
                "a text of class names",
                "write class: \"hot stage-{item.stage}\"",
            ),
        }
    }
}
