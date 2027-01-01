//! The classes that an app's design can use on the drawn pieces (full-apps FA-R330, FA-R331).
//! Only a name that the CSS uses is ever written, so a page without a design stays as it was.

use super::*;
use crate::app_files::design::{
    class_names, is_bare_piece, made_small, writable, CLASS, USE_CLASS, USE_NAME,
};

/// The statements that name each piece.
pub(super) type Names<'a> = HashMap<*const Expr, Vec<&'a str>>;

/// The names of the statements of `checked`, by the piece that each stands for. Empty when the
/// CSS uses no class, so that nothing is worked out.
pub(super) fn names(checked: &Checked) -> Names<'_> {
    let mut names = Names::new();
    if checked.classes.is_empty() {
        return names;
    }
    let by_name: HashMap<&str, &Expr> = checked
        .program
        .stmts
        .iter()
        .map(|s| (s.name.as_str(), &s.expr))
        .collect();
    for stmt in &checked.program.stmts {
        let mut e = &stmt.expr;
        for _ in 0..64 {
            let ExprKind::Ref(next) = &e.kind else { break };
            let Some(next) = by_name.get(next.as_str()) else {
                break;
            };
            e = next;
        }
        if matches!(e.kind, ExprKind::Comp(_)) {
            // A screen's statements carry a mark.
            let name = stmt.name.trim_start_matches('~');
            names.entry(e as *const Expr).or_default().push(name);
        }
    }
    names
}

/// ` a b` for `class="vam-b-x{{cls}}"`: those of `found` that the CSS uses, each once.
fn written(found: Vec<String>, used: &BTreeSet<String>) -> String {
    let mut out: Vec<&str> = Vec::new();
    for name in &found {
        if used.contains(name) && writable(name) && !out.contains(&name.as_str()) {
            out.push(name);
        }
    }
    out.iter().map(|name| format!(" {name}")).collect()
}

impl<'a> R<'a> {
    fn found(&mut self, e: &'a Expr, call: &'a Call, sc: Scope<'a>) -> Vec<String> {
        let mut found: Vec<String> = Vec::new();
        if let Some(names) = self.names.get(&(e as *const Expr)) {
            found.extend(names.iter().map(|n| n.to_string()));
        }
        for arg in call.named.iter().filter(|a| a.name == USE_NAME) {
            if let ExprKind::Str(name) = &arg.value.kind {
                found.push(name.clone());
            }
        }
        if is_bare_piece(&call.name) {
            found.push(call.name.clone());
        }
        let classes = call.named.iter();
        for arg in classes.filter(|a| a.name == CLASS || a.name == USE_CLASS) {
            let value = self.deref(&arg.value);
            let text = match &value.kind {
                ExprKind::Str(text) | ExprKind::Raw(text) => text,
                _ => continue,
            };
            found.extend(class_names(text, |slot| {
                made_small(&self.interp(&format!("{{{slot}}}"), sc))
            }));
        }
        found
    }

    /// The classes of the piece or use `call`, as they are added to its own.
    pub(super) fn classes(&mut self, e: &'a Expr, call: &'a Call, sc: Scope<'a>) -> String {
        if self.used.is_empty() {
            return String::new();
        }
        let found = self.found(e, call, sc);
        written(found, self.used)
    }

    /// [`R::classes`] of the page, with `at-<screen>` of the open screen.
    pub(super) fn page_classes(&mut self, e: &'a Expr, call: &'a Call, sc: Scope<'a>) -> String {
        if self.used.is_empty() {
            return String::new();
        }
        let mut found = Vec::new();
        let open = self.screens.and(self.data.get("here"));
        if let Some(screen) = open.and_then(|h| h.get("screen")?.as_str()) {
            found.push(format!("at-{screen}"));
        }
        found.extend(self.found(e, call, sc));
        written(found, self.used)
    }

    /// The classes of the cells of one column: its label made small, and those of its `Col`.
    pub(super) fn column_classes(
        &mut self,
        e: &'a Expr,
        call: &'a Call,
        label: &str,
        row: Scope<'a>,
    ) -> String {
        if self.used.is_empty() {
            return String::new();
        }
        let mut found = vec![made_small(label)];
        found.extend(self.found(e, call, row));
        written(found, self.used)
    }
}
