//! The check of a use of an HTML part (full-apps FA-R316, FA-R320): what it is given, and what
//! its forms and buttons send, as for a `Form`.

use super::*;
use crate::blocks::parts::{HtmlPart, Parts};
use vam_page::Press;

impl<'a> Checker<'a> {
    /// Checks `call` as a use of an HTML part; false when it names none.
    pub(super) fn part_use(
        &mut self,
        parts: &Parts,
        call: &Call,
        e: &Expr,
        path: &str,
        ctx: &Ctx,
    ) -> bool {
        let Some(part) = parts.get(&call.name) else {
            return parts.is_broken(&call.name);
        };
        let at = (e.line, e.col);
        self.nodes += 1;
        if self.nodes > self.lim.nodes {
            self.aborted = true;
            let message = format!("more than {} components painted", self.lim.nodes);
            self.err(Code::TooMany, "/", (0, 0), message, "simplify the page");
            return true;
        }
        let shown = format!("{}({})", part.name, part.params.join(", "));
        let takes = format!("It is `{shown}`.");
        if call.pos.len() > part.params.len() {
            let message = format!(
                "`{}` takes {} values, and {} are given",
                part.name,
                part.params.len(),
                call.pos.len()
            );
            self.err(Code::TooManyArgs, path, at, message, takes.clone());
        }
        let mut given = vec![false; part.params.len()];
        for (i, value) in call.pos.iter().take(part.params.len()).enumerate() {
            given[i] = true;
            let p = format!("{path}/{}", part.params[i]);
            self.part_value(value, &p, ctx);
        }
        self.class_args(call, path, ctx);
        for arg in &call.named {
            let p = format!("{path}/{}", arg.name);
            // Checked by `class_args`; a part's own value of that name goes first.
            let class = crate::app_files::design::is_class_arg(&arg.name);
            if self.classes && class && !part.params.contains(&arg.name) {
                continue;
            }
            match part.params.iter().position(|n| *n == arg.name) {
                Some(i) if !given[i] => {
                    given[i] = true;
                    self.part_value(&arg.value, &p, ctx);
                }
                Some(_) => {
                    let message = format!("`{}` is given twice", arg.name);
                    let at = (arg.line, arg.col);
                    self.err(Code::DuplicateProp, &p, at, message, takes.clone());
                }
                None if arg.name == "when" => {
                    self.check_expr(&arg.value, &PropType::Cond, &p, ctx);
                }
                None if arg.name == "span" => {
                    if ctx.parent != "Grid" {
                        self.err(
                            Code::NotAllowedHere,
                            &p,
                            (arg.line, arg.col),
                            "span works only on a direct child of Grid",
                            "remove span, or put this directly inside Grid([...])",
                        );
                    }
                    self.check_expr(&arg.value, &PropType::Int(1, 4), &p, ctx);
                }
                None => {
                    let message = format!("`{}` has no value `{}`", part.name, arg.name);
                    let at = (arg.line, arg.col);
                    self.err(Code::UnknownProp, &p, at, message, takes.clone());
                }
            }
        }
        if let Some((name, _)) = part.params.iter().zip(&given).find(|(_, given)| !**given) {
            let message = format!("`{}` needs `{name}`", part.name);
            self.err(Code::MissingProp, path, at, message, takes.clone());
        }
        for press in &part.presses {
            self.part_press(part, press);
        }
        true
    }

    /// A part is given texts, numbers and paths.
    fn part_value(&mut self, e: &Expr, path: &str, ctx: &Ctx) {
        let at = (e.line, e.col);
        match &e.kind {
            ExprKind::Ref(_) => {
                let Some((target, p, names)) = self.deref(e, path) else {
                    return;
                };
                let n = names.len();
                self.stack.extend(names);
                self.part_value(target, &p, ctx);
                let keep = self.stack.len() - n;
                self.stack.truncate(keep);
            }
            ExprKind::Str(text) => self.check_interp(e, text, path, ctx),
            ExprKind::Raw(_) | ExprKind::Num { .. } | ExprKind::Bool(_) | ExprKind::Null => {}
            ExprKind::Path { root, parts } => {
                self.resolve(*root, parts, e, path, ctx);
            }
            ExprKind::Comp(_) | ExprKind::List(_) => self.err(
                Code::NotAllowedHere,
                path,
                at,
                "an HTML part takes texts, numbers and data paths, not pieces or written lists",
                "give a data path such as data.items, or write the piece outside the part",
            ),
            _ => self.wrong(
                e,
                path,
                "a text, a number or a data path",
                "format inside the part, as in {{ n|money }}",
            ),
        }
    }

    /// What one form or button of a part sends. Its faults name the part's file and line.
    fn part_press(&mut self, part: &HtmlPart, press: &Press) {
        let path = format!("/parts/{}/{}", part.name, press.action);
        let before = self.issues.len();
        self.press_faults(press, (press.line, 0), &path);
        for issue in &mut self.issues[before..] {
            issue.file = Some(part.file.clone());
        }
    }

    fn press_faults(&mut self, press: &Press, at: (u32, u32), path: &str) {
        let fields: Vec<&str> = press.fields.iter().map(String::as_str).collect();
        let name = press.action.as_str();
        if let Some(screen) = name.strip_prefix("go_").filter(|_| self.screens.is_some()) {
            let Some(route) = self.route(screen, at, path) else {
                return;
            };
            for field in &fields {
                self.route_value(screen, route, field, at, path);
            }
            self.missing(screen, route, &fields, at, path);
            return;
        }
        let Some((entry, fields_key)) = self.action_entry(name) else {
            let names = self.action_names();
            let near = nearest(name, names.iter().map(String::as_str), 1);
            let mut fix = String::new();
            if let Some(near) = near.first() {
                fix.push_str(&format!("did you mean \"{near}\"? "));
            }
            if names.is_empty() {
                fix.push_str("add it to page.json actions");
            } else {
                fix.push_str(&format!("actions: {}", names.join(", ")));
            }
            let message = format!("action '{name}' is not in page.json");
            self.err(Code::UnknownAction, path, at, message, fix);
            return;
        };
        if press.cant_ask && entry.get("askFirst") == Some(&Value::Bool(true)) {
            self.err(
                Code::NotAllowedHere,
                path,
                at,
                "a button that asks first can't stand in a <p> or directly in a table",
                "put it in a <div> or a cell",
            );
        }
        if !self.used_actions.iter().any(|a| a == name) {
            self.used_actions.push(name.to_string());
        }
        let inputs = entry.get(fields_key).and_then(Value::as_object);
        for field in &fields {
            match inputs.and_then(|i| i.get(*field)) {
                None => {
                    let known: Vec<&str> = inputs
                        .into_iter()
                        .flatten()
                        .map(|(k, _)| k.as_str())
                        .collect();
                    let fix = if known.is_empty() {
                        "the action takes no input".to_string()
                    } else {
                        format!("inputs: {}", known.join(", "))
                    };
                    let message = format!("action '{name}' has no input '{field}'");
                    self.err(Code::FieldNotInAction, path, at, message, fix);
                }
                Some(spec) if is_list(spec) => {
                    let message =
                        format!("input '{field}' is a list, and only an agent can send rows");
                    let fix = format!("do not send {field} from the page");
                    self.err(Code::FieldType, path, at, message, fix);
                }
                Some(_) => {}
            }
        }
        for (field, spec) in inputs.into_iter().flatten() {
            if spec.get("required").and_then(Value::as_bool) != Some(true) {
                continue;
            }
            if !fields.contains(&field.as_str()) {
                let what = if press.button { "button" } else { "form" };
                let message = format!(
                    "action '{name}' needs input '{field}', which this {what} does not send"
                );
                let fix = format!("add a field with name=\"{field}\"");
                self.err(Code::MissingField, path, at, message, fix);
            }
        }
    }
}
