//! What only an app with screens draws (full-apps FA-R243 to FA-R248, FA-R262): the menu, `Go`,
//! `Back` and `Pages`, each with the messages of a press.

use super::super::check::MAX_SCREENS;
use super::super::icons;
use super::pieces::{initial, IN_THE_BAR};
use super::*;
use crate::app_files::design::is_class_arg;
use crate::app_place::At;
use serde_json::{json, Map};

/// The menu of [`R::page`]'s shell, as `nav.html` takes it.
pub(super) struct Menu {
    pub(super) cls: String,
    pub(super) items: String,
    pub(super) rest: String,
}

/// `snapshot` with `data.here` filled from the place (FA-R248).
pub fn with_here(snapshot: &Value, at: &At) -> Value {
    let mut here: Map<String, Value> = at.values.clone();
    here.insert("screen".into(), json!(at.screen));
    here.insert("menu".into(), json!(at.menu));
    here.insert("back".into(), json!(at.back));
    let mut data = snapshot.as_object().cloned().unwrap_or_default();
    data.insert("here".into(), Value::Object(here));
    Value::Object(data)
}

/// [`render`] of a screen with its frame at a place. Without one, as [`render`].
pub fn render_at(
    checked: &Checked,
    snapshot: &Value,
    at: Option<&At>,
    theme: &Theme,
    files: &dyn FileSource,
) -> Result<CleanPage, Vec<Issue>> {
    match at {
        Some(at) => render(checked, &with_here(snapshot, at), theme, files),
        None => render(checked, snapshot, theme, files),
    }
}

/// "Back", "Next" and "Page {n} of {m}".
fn words(lang: &str) -> (&'static str, &'static str, &'static str) {
    match lang {
        "de" => ("Zur\u{fc}ck", "Weiter", "Seite {n} von {m}"),
        "fr" => ("Retour", "Suivant", "Page {n} sur {m}"),
        "es" => ("Atr\u{e1}s", "Siguiente", "P\u{e1}gina {n} de {m}"),
        "it" => ("Indietro", "Avanti", "Pagina {n} di {m}"),
        "nl" => ("Terug", "Volgende", "Pagina {n} van {m}"),
        "pt" => ("Voltar", "Seguinte", "P\u{e1}gina {n} de {m}"),
        "sv" => ("Tillbaka", "N\u{e4}sta", "Sida {n} av {m}"),
        "da" => ("Tilbage", "N\u{e6}ste", "Side {n} af {m}"),
        "nb" => ("Tilbake", "Neste", "Side {n} av {m}"),
        "fi" => ("Takaisin", "Seuraava", "Sivu {n}/{m}"),
        "pl" => ("Wstecz", "Dalej", "Strona {n} z {m}"),
        _ => ("Back", "Next", "Page {n} of {m}"),
    }
}

fn plain_or_empty(v: &Value) -> String {
    if v.is_null() {
        String::new()
    } else {
        format::plain(v)
    }
}

/// A quiet button that sends `action` with `values`.
fn mover(action: &str, label: &str, cls: &str, values: &[(String, String)]) -> String {
    let hidden: String = values
        .iter()
        .map(|(name, value)| fill(t::HIDDEN, &[("name", t::t(name)), ("value", t::t(value))]))
        .collect();
    let submit = fill(
        t::SUBMIT,
        &[
            ("cls", t::t(" vam-b-quiet")),
            ("tone", t::t("neutral")),
            ("icon", h("")),
            ("label", t::t(label)),
        ],
    );
    fill(
        t::BUTTON_FORM,
        &[
            ("cls", t::t(cls)),
            ("by", t::t("action")),
            ("action", t::t(action)),
            ("hidden", h(&hidden)),
            ("submit", h(&submit)),
        ],
    )
}

impl<'a> R<'a> {
    fn here(&self, key: &str) -> Option<&'a Value> {
        self.data.get("here")?.get(key)
    }

    /// The screens that a `Nav` names, through named lists.
    fn entries(&mut self, e: &'a Expr, depth: usize, found: &mut Vec<&'a str>) {
        if found.len() >= MAX_SCREENS || depth > 8 {
            return;
        }
        match &e.kind {
            ExprKind::List(items) => {
                for item in items {
                    self.entries(item, depth + 1, found);
                }
            }
            ExprKind::Ref(name) => {
                if self.screens.is_some_and(|all| all.get(name).is_some()) {
                    if !found.contains(&name.as_str()) {
                        found.push(name);
                    }
                } else if let Some(next) = self.stmts.get(name.as_str()).copied() {
                    self.entries(next, depth + 1, found);
                }
            }
            _ => {}
        }
    }

    /// The entry `key` of a map such as `icons: {people: "home"}`.
    fn entry_of(&mut self, map: Option<&'a Expr>, key: &str) -> Option<&'a Expr> {
        match &self.deref(map?).kind {
            ExprKind::Map(entries) => entries.iter().find(|m| m.key == key).map(|m| &m.value),
            _ => None,
        }
    }

    /// `Nav([names])`: it draws nothing where it stands, and [`R::page`] puts it in the shell.
    /// With one entry there is no menu and no shell (FA-R244).
    pub(super) fn moves_menu(&mut self, a: &Args<'a>, sc: Scope<'a>, cls: &str) -> String {
        let mut names = Vec::new();
        if let Some(list) = a.get("screens") {
            self.entries(list, 0, &mut names);
        }
        if names.len() < 2 {
            return String::new();
        }
        let has_more = names.len() > IN_THE_BAR + 1;
        let (mut bar, mut rest) = (String::new(), String::new());
        for (i, screen) in names.into_iter().enumerate() {
            let title = self
                .screens
                .and_then(|all| all.get(screen)?.get("title")?.as_str())
                .unwrap_or(screen);
            let icon = self.entry_of(a.get("icons"), screen);
            let icon = icon.and_then(|e| self.icon_name(Some(e), sc));
            let mark = match icon {
                Some(name) => self.draw_icon(name, "", ""),
                None => fill(t::NAV_LETTER, &[("letter", t::t(&initial(title)))]),
            };
            let count = self.entry_of(a.get("counts"), screen);
            let count = self.count_mark(count, sc);
            let current = if self.here("menu").and_then(Value::as_str) == Some(screen) {
                " aria-current=\"page\""
            } else {
                ""
            };
            let item = |cls: &str| {
                fill(
                    t::NAV_MOVE,
                    &[
                        ("cls", t::t(cls)),
                        ("screen", t::t(screen)),
                        ("name", t::t(title)),
                        ("current", h(current)),
                        ("mark", h(&mark)),
                        ("count", h(&count)),
                    ],
                )
            };
            if has_more && i >= IN_THE_BAR {
                bar.push_str(&item(" vam-b-navrest"));
                rest.push_str(&item(""));
            } else {
                bar.push_str(&item(""));
            }
        }
        if has_more {
            let (name, shape) = icons::ELLIPSIS;
            self.icons.insert(name, shape);
            let icon = self.icon_use(name, "", "");
            bar.push_str(&fill(
                t::NAV_MORE,
                &[("icon", h(&icon)), ("label", t::t(self.loc.others()))],
            ));
            rest = fill(t::NAV_REST, &[("items", h(&rest))]);
        }
        let cls = cls.to_string();
        self.menu_of_screens = Some(Menu {
            cls,
            items: bar,
            rest,
        });
        String::new()
    }

    pub(super) fn go(&mut self, a: &Args<'a>, sc: Scope<'a>, cls: &str) -> String {
        let Some(ExprKind::Ref(screen)) = a.get("screen").map(|e| &e.kind) else {
            return String::new();
        };
        let label = a.get("label").map(|x| self.text(x, sc)).unwrap_or_default();
        let mut hidden = String::new();
        for n in &a.call.named {
            let own = matches!(n.name.as_str(), "when" | "span" | "icon" | "quiet");
            if !own && !is_class_arg(&n.name) {
                let value = plain_or_empty(&self.val(&n.value, sc));
                hidden.push_str(&fill(
                    t::HIDDEN,
                    &[("name", t::t(&n.name)), ("value", t::t(&value))],
                ));
            }
        }
        let (submit, by) = self.submit(a, &format!("go_{screen}"), &label, sc);
        fill(
            t::BUTTON_FORM,
            &[
                ("cls", t::t(&format!("{cls} vam-b-go"))),
                ("by", t::t(by)),
                ("action", t::t(&format!("go_{screen}"))),
                ("hidden", h(&hidden)),
                ("submit", h(&submit)),
            ],
        )
    }

    pub(super) fn back(&mut self, cls: &str) -> String {
        if self.here("back").and_then(Value::as_bool) != Some(true) {
            return String::new();
        }
        let label = words(self.loc.lang).0;
        mover("back", label, &format!("{cls} vam-b-goback"), &[])
    }

    /// "Page 2 of 40" with Back and Next to the same place with another `page` (FA-R246). The
    /// numbers are those of `_pages` in the data.
    pub(super) fn pages(&mut self, a: &Args<'a>, cls: &str) -> String {
        let Some(ExprKind::Path { parts, .. }) = a.get("rows").map(|e| &e.kind) else {
            return String::new();
        };
        let info = parts
            .first()
            .and_then(|q| self.data.get("_pages")?.get(q.as_str()));
        let number = |key: &str| info.and_then(|i| i.get(key)?.as_u64());
        let (Some(page), Some(last)) = (number("page"), number("last")) else {
            return String::new();
        };
        let Some(screen) = self.here("screen").and_then(Value::as_str) else {
            return String::new();
        };
        if last < 2 {
            return String::new();
        }
        // Sorted, so the page is the same whether or not serde_json keeps the order of keys (another
        // crate of the workspace can turn that on).
        let mut keys: Vec<&String> = self
            .screens
            .and_then(|all| all.get(screen)?.get("values")?.as_object())
            .into_iter()
            .flatten()
            .map(|(key, _)| key)
            .collect();
        keys.sort_unstable();
        let (back, next, of) = words(self.loc.lang);
        let to = |label: &str, to: u64| {
            let values: Vec<(String, String)> = keys
                .iter()
                .map(|key| {
                    let value = if key.as_str() == "page" {
                        to.to_string()
                    } else {
                        self.here(key).map(plain_or_empty).unwrap_or_default()
                    };
                    ((*key).clone(), value)
                })
                .collect();
            mover(&format!("go_{screen}"), label, "", &values)
        };
        let back = if page > 1 {
            to(back, page - 1)
        } else {
            String::new()
        };
        let next = if page < last {
            to(next, page + 1)
        } else {
            String::new()
        };
        let text = of
            .replace("{n}", &page.to_string())
            .replace("{m}", &last.to_string());
        fill(
            t::PAGES,
            &[
                ("cls", t::t(cls)),
                ("back", h(&back)),
                ("text", t::t(&text)),
                ("next", h(&next)),
            ],
        )
    }
}
