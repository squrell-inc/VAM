//! The pieces of AL3: a `Dialog`, a `Menu`, the `Detail` of a row and a `Filter`.

use super::super::check::MAX_CHOICES;
use super::*;
use std::collections::HashSet;

/// A `Filter` whose children are being drawn. They add the values of their rows.
pub(super) struct Filtering {
    /// The field, as the parts of its path.
    field: Vec<String>,
    /// Each value of today's rows once, in their order.
    values: Vec<Value>,
    known: HashSet<String>,
    /// The boxes of its `Dialog`s, whose lists it filters too.
    boxes: String,
}

/// What a row or a choice is told by. Empty for no value, which only "All" shows (AL-R330).
fn value_text(v: Option<&Value>) -> String {
    match v {
        None | Some(Value::Null | Value::Array(_) | Value::Object(_)) => String::new(),
        Some(v) => {
            let text = format::plain(v);
            if text.trim().is_empty() {
                String::new()
            } else {
                text
            }
        }
    }
}

fn has_field(row: &Value, field: &[String]) -> bool {
    let found = field.iter().try_fold(row, |v, part| v.get(part.as_str()));
    found.is_some()
}

/// The mark of a row that the choices of a `Filter` show or leave out.
pub(super) fn row_is(field: Option<&[String]>, row: &Value) -> String {
    field.map_or_else(String::new, |field| {
        let value = value_text(get_path(row, field));
        fill(t::ROW_IS, &[("value", t::t(&value))])
    })
}

/// Whether the markup of a cell says anything: not when it is empty, a dash or only a drawing.
fn says_something(html: &str) -> bool {
    let words: String = html
        .split('<')
        .enumerate()
        .map(|(i, part)| match part.split_once('>') {
            Some((_, text)) if i > 0 => text,
            _ => part,
        })
        .collect();
    !matches!(words.trim(), "" | DASH)
}

impl<'a> R<'a> {
    /// A box with a title, an x and the children of `a`: its id, its title and its markup.
    fn a_box(
        &mut self,
        tpl: &str,
        a: &Args<'a>,
        sc: Scope<'a>,
        cls: &str,
    ) -> (String, String, String) {
        let id = format!("vam-d{}", self.next_id());
        let title = self.opt_text(a.get("title"), sc).unwrap_or_default();
        let kids = a
            .get("children")
            .map(|c| self.kids(c, sc))
            .unwrap_or_default();
        let made = fill(
            tpl,
            &[
                ("cls", t::t(cls)),
                ("id", t::t(&id)),
                ("title", t::t(&title)),
                ("close", t::t(self.loc.close())),
                ("body", h(&joined(&kids))),
            ],
        );
        (id, title, made)
    }

    pub(super) fn dialog(&mut self, a: &Args<'a>, sc: Scope<'a>, cls: &str) -> String {
        let icon = self.icon(a, sc);
        let label = self.opt_text(a.get("label"), sc);
        let (id, title, made) = self.a_box(t::DIALOG_BOX, a, sc, "");
        match &mut self.filter {
            Some(filter) => filter.boxes.push_str(&made),
            None => self.boxes.push_str(&made),
        }
        fill(
            t::DIALOG,
            &[
                ("cls", t::t(cls)),
                ("id", t::t(&id)),
                ("icon", h(&icon)),
                ("label", t::t(&label.unwrap_or(title))),
            ],
        )
    }

    /// The button that opens the panel of a row: around the content of a table's first cell, or
    /// with only its "\u{203a}" in a list. That sign is style, so it is not in the text of the row.
    pub(super) fn opener(&mut self, detail: &'a Expr, row: Scope<'a>, body: &str) -> String {
        let detail = self.deref(detail);
        let ExprKind::Comp(call) = &detail.kind else {
            return body.to_string();
        };
        let Some(spec) = self.cat.component(&call.name) else {
            return body.to_string();
        };
        let a = Args {
            call,
            pos: &spec.positional,
        };
        let cls = self.classes(detail, call, row);
        let (id, title, made) = self.a_box(t::DETAIL_BOX, &a, row, &cls);
        self.boxes.push_str(&made);
        let name = if says_something(body) {
            String::new()
        } else {
            format!(" aria-label=\"{}\"", t::esc(&title))
        };
        fill(
            t::OPENER,
            &[("id", t::t(&id)), ("name", h(&name)), ("body", h(body))],
        )
    }

    pub(super) fn menu(&mut self, a: &Args<'a>, sc: Scope<'a>, cls: &str) -> String {
        self.in_menu = true;
        let items = a.get("items").map(|c| self.kids(c, sc)).unwrap_or_default();
        self.in_menu = false;
        if items.is_empty() {
            return String::new();
        }
        let label = self.opt_text(a.get("label"), sc);
        let label = label.unwrap_or_else(|| self.loc.others().to_string());
        let id = format!("vam-m{}", self.next_id());
        fill(
            t::MENU,
            &[
                ("cls", t::t(cls)),
                ("id", t::t(&id)),
                ("label", t::t(&label)),
                ("items", h(&joined(&items))),
            ],
        )
    }

    /// Notes the values of all rows of a list in a `Filter`, also of those past its limit. Its
    /// field when the choices work on this list: not when no row has it (AL-R331).
    pub(super) fn picked_by(&mut self, rows: &[Value]) -> Option<Vec<String>> {
        let filter = self.filter.as_mut()?;
        if !rows.iter().any(|row| has_field(row, &filter.field)) {
            return None;
        }
        for row in rows {
            let Some(value) = get_path(row, &filter.field) else {
                continue;
            };
            let text = value_text(Some(value));
            if !text.is_empty() && filter.known.insert(text) {
                filter.values.push(value.clone());
            }
        }
        Some(filter.field.clone())
    }

    /// The hidden line for a list that a choice leaves empty.
    pub(super) fn none(&self, picked: bool) -> String {
        if picked {
            fill(t::NONE, &[("text", t::t(self.loc.none()))])
        } else {
            String::new()
        }
    }

    /// The children with a row of choices above them. A card has no script, so it gets no choices
    /// and its lists stay as without a `Filter` (AL-R333, R340).
    pub(super) fn filter(&mut self, a: &Args<'a>, sc: Scope<'a>, cls: &str) -> String {
        let id = format!("vam-f{}", self.next_id());
        let field = a.get("field").and_then(|f| self.field(f));
        if self.kind == Kind::App {
            self.filter = field.map(|field| Filtering {
                field,
                values: Vec::new(),
                known: HashSet::new(),
                boxes: String::new(),
            });
        }
        let kids = a
            .get("children")
            .map(|c| self.kids(c, sc))
            .unwrap_or_default();
        let (choices, boxes) = match self.filter.take() {
            Some(mut found) => {
                let boxes = std::mem::take(&mut found.boxes);
                (self.choices(a, sc, &id, found), boxes)
            }
            None => Default::default(),
        };
        fill(
            t::FILTER,
            &[
                ("cls", t::t(cls)),
                ("id", t::t(&id)),
                ("choices", h(&choices)),
                ("body", h(&(joined(&kids) + &boxes))),
            ],
        )
    }

    /// "All", then the `options`, or without them the values of today's rows (AL-R330).
    fn choices(&mut self, a: &Args<'a>, sc: Scope<'a>, id: &str, found: Filtering) -> String {
        let offered = if a.get("options").is_some() {
            self.options(a, sc)
        } else {
            found.values.into_iter().map(|v| (v.clone(), v)).collect()
        };
        let mut choices: Vec<(String, String)> = Vec::new();
        let mut known = HashSet::new();
        for (value, label) in &offered {
            let value = value_text(Some(value));
            if value.is_empty() || !known.insert(value.clone()) {
                continue;
            }
            let label = match label {
                Value::Bool(yes) => self.loc.yes_or_no(*yes).to_string(),
                label => format::plain(label),
            };
            choices.push((value, label));
        }
        if choices.is_empty() {
            return String::new();
        }
        let field = found.field.join(".");
        if choices.len() > MAX_CHOICES {
            self.crowded.push(CrowdedFilter {
                field: field.clone(),
                values: choices.len(),
            });
        }
        let all = (String::new(), self.loc.all().to_string());
        let shown: String = std::iter::once(&all)
            .chain(choices.iter().take(MAX_CHOICES))
            .enumerate()
            .map(|(i, (value, label))| {
                fill(
                    t::FILTER_CHOICE,
                    &[
                        ("id", t::t(id)),
                        ("value", t::t(value)),
                        ("checked", h(if i == 0 { " checked" } else { "" })),
                        ("label", t::t(label)),
                    ],
                )
            })
            .collect();
        let label = field.replace(['_', '.'], " ");
        fill(
            t::FILTER_CHOICES,
            &[("label", t::t(&label)), ("choices", h(&shown))],
        )
    }
}
