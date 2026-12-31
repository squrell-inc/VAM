//! The pieces of AL2 and what their options draw: icons, counts and the buttons beside a title.

use super::super::check::MAX_SCREENS;
use super::super::icons;
use super::*;

/// The last numbers a trend shows (AL-R240).
const TREND_POINTS: usize = 60;

/// How many screens a phone shows beside "More", when there is more than one other (AL-R214).
pub(super) const IN_THE_BAR: usize = 4;

impl<'a> R<'a> {
    // ---- shared by several pieces

    /// The `icon:` of a piece, or nothing without one that exists.
    pub(super) fn icon(&mut self, a: &Args<'a>, sc: Scope<'a>) -> String {
        let name = self.icon_name(a.get("icon"), sc);
        name.map(|n| self.draw_icon(n, "", "")).unwrap_or_default()
    }

    /// The name of an icon that exists: live data may hold anything (AL-R232).
    pub(super) fn icon_name(&mut self, e: Option<&'a Expr>, sc: Scope<'a>) -> Option<&'static str> {
        match self.val(e?, sc) {
            Value::String(name) => icons::shape(name.trim()).map(|(name, _)| name),
            _ => None,
        }
    }

    /// One use of an icon. Its drawing goes to the end of the page, once.
    pub(super) fn draw_icon(&mut self, name: &'static str, cls: &str, attrs: &str) -> String {
        if let Some((name, shape)) = icons::shape(name) {
            self.icons.insert(name, shape);
        }
        self.icon_use(name, cls, attrs)
    }

    pub(super) fn icon_use(&self, name: &str, cls: &str, attrs: &str) -> String {
        fill(
            t::ICON,
            &[
                ("cls", t::t(cls)),
                ("attrs", h(attrs)),
                ("name", t::t(name)),
            ],
        )
    }

    /// The drawings of all icons that the page uses. Call it when the rest is drawn.
    pub(super) fn icon_shapes(&self) -> String {
        if self.icons.is_empty() {
            return String::new();
        }
        let shapes: String = self
            .icons
            .iter()
            .map(|(name, shape)| fill(t::ICON_SHAPE, &[("name", t::t(name)), ("shape", h(shape))]))
            .collect();
        fill(t::ICONS, &[("shapes", h(&shapes))])
    }

    /// The `count:` of a piece in a small round mark; nothing for zero or no number (AL-R242).
    pub(super) fn count(&mut self, a: &Args<'a>, sc: Scope<'a>) -> String {
        self.count_mark(a.get("count"), sc)
    }

    /// [`R::count`] of a number from the data.
    pub(super) fn count_mark(&mut self, e: Option<&'a Expr>, sc: Scope<'a>) -> String {
        let Some(e) = e else {
            return String::new();
        };
        let text = match format::as_number(&self.val(e, sc)) {
            Some(n) if n > 99.0 => "99+".to_string(),
            Some(n) if n > 0.0 => format::number(self.loc, n, None),
            _ => return String::new(),
        };
        fill(t::COUNT, &[("text", t::t(&text))])
    }

    /// A title in its template, with the `actions:` of the piece at its right (AL-R246).
    pub(super) fn titled(&mut self, tpl: &str, text: &str, a: &Args<'a>, sc: Scope<'a>) -> String {
        let title = fill(tpl, &[("text", t::t(text))]);
        let kids = a
            .get("actions")
            .map(|list| self.kids(list, sc))
            .unwrap_or_default();
        if kids.is_empty() {
            return title;
        }
        fill(
            t::TOP,
            &[("title", h(&title)), ("actions", h(&joined(&kids)))],
        )
    }

    // ---- the menu

    /// The menu of an app and its screens (AL-R210, R211). Only the first screen shows, and the
    /// page's script opens the others. From the sixth screen on, those after the fourth stand in
    /// the list of "More" too, which only a phone shows (AL-R214).
    pub(super) fn nav(&mut self, a: &Args<'a>, sc: Scope<'a>, cls: &str) -> String {
        let Some(list) = a.get("screens") else {
            return String::new();
        };
        let list = self.deref(list);
        let ExprKind::List(items) = &list.kind else {
            return String::new();
        };
        let has_more = items.len() > IN_THE_BAR + 1;
        let (mut bar, mut rest, mut screens) = (String::new(), String::new(), String::new());
        for (i, it) in items.iter().take(MAX_SCREENS).enumerate() {
            let it = self.deref(it);
            let ExprKind::Comp(call) = &it.kind else {
                continue;
            };
            let Some(spec) = self.cat.component(&call.name) else {
                continue;
            };
            let sa = Args {
                call,
                pos: &spec.positional,
            };
            let name = sa.get("name").map(|x| self.text(x, sc)).unwrap_or_default();
            let id = format!("s{}", i + 1);
            let icon = self.icon(&sa, sc);
            let mark = if icon.is_empty() {
                let letter = Some(initial(&name)).filter(|l| !l.is_empty());
                let letter = letter.unwrap_or_else(|| DASH.to_string());
                fill(t::NAV_LETTER, &[("letter", t::t(&letter))])
            } else {
                icon
            };
            let count = self.count(&sa, sc);
            let current = if i == 0 { " aria-current=\"page\"" } else { "" };
            let item = |cls: &str| {
                fill(
                    t::NAV_ITEM,
                    &[
                        ("cls", t::t(cls)),
                        ("id", t::t(&id)),
                        ("name", t::t(&name)),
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
            self.listed = false;
            let kids = sa
                .get("children")
                .map(|c| self.kids(c, sc))
                .unwrap_or_default();
            let head = self.titled(t::SCREEN_TITLE, &name, &sa, sc);
            let hidden = if i == 0 { "" } else { " hidden" };
            let own = self.classes(it, call, sc);
            screens.push_str(&fill(
                t::SCREEN,
                &[
                    ("cls", t::t(&own)),
                    ("id", t::t(&id)),
                    ("hidden", h(hidden)),
                    ("name", t::t(&name)),
                    ("head", h(&head)),
                    ("body", h(&joined(&kids))),
                ],
            ));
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
        fill(
            t::NAV,
            &[
                ("label", t::t(self.loc.menu())),
                ("cls", t::t(cls)),
                ("items", h(&bar)),
                ("rest", h(&rest)),
                ("screens", h(&screens)),
            ],
        )
    }

    // ---- pieces

    pub(super) fn card(&mut self, a: &Args<'a>, sc: Scope<'a>, cls: &str) -> String {
        let icon = self.icon(a, sc);
        let title = match self.opt_text(a.get("title"), sc) {
            Some(text) => self.titled(t::CARD_TITLE, &text, a, sc),
            None => String::new(),
        };
        let sub = match self.opt_text(a.get("subtitle"), sc) {
            Some(s) => fill(t::SUB, &[("text", t::t(&s))]),
            None => String::new(),
        };
        let head = if [&icon, &title, &sub].iter().all(|part| part.is_empty()) {
            String::new()
        } else {
            fill(
                t::CARD_HEAD,
                &[("icon", h(&icon)), ("title", h(&title)), ("sub", h(&sub))],
            )
        };
        let kids = a
            .get("children")
            .map(|c| self.kids(c, sc))
            .unwrap_or_default();
        fill(
            t::CARD,
            &[
                ("cls", t::t(cls)),
                ("head", h(&head)),
                ("body", h(&joined(&kids))),
            ],
        )
    }

    pub(super) fn icon_piece(&mut self, a: &Args<'a>, sc: Scope<'a>, cls: &str) -> String {
        let Some(name) = self.icon_name(a.get("name"), sc) else {
            return String::new();
        };
        let mut cls = cls.to_string();
        let size = self.token(a.get("size"), &["small", "medium", "large"], "medium");
        if size != "medium" {
            cls.push_str(&format!(" vam-b-size-{size}"));
        }
        // Without a tone it has the colour of the text around it.
        let tone = self.token(a.get("tone"), TONES, "");
        let mut attrs = " data-block=\"Icon\"".to_string();
        if !tone.is_empty() {
            attrs.push_str(&format!(" data-tone=\"{tone}\""));
        }
        self.draw_icon(name, &cls, &attrs)
    }

    /// A person or company as a circle with initials, in a colour that follows the name (AL-R233).
    pub(super) fn avatar(&mut self, a: &Args<'a>, sc: Scope<'a>, cls: &str) -> String {
        let name = match a.get("name").map(|x| self.val(x, sc)) {
            Some(v) if !v.is_null() => format::plain(&v),
            _ => String::new(),
        };
        let words: Vec<&str> = name
            .split_whitespace()
            .filter(|w| w.contains(char::is_alphanumeric))
            .collect();
        let mut cls = cls.to_string();
        let initials = match words.as_slice() {
            [] => DASH.to_string(),
            [one] => initial(one),
            [first, .., last] => initial(first) + &initial(last),
        };
        if !words.is_empty() {
            cls.push_str(&format!(" vam-b-s{}", series_of(&words)));
        }
        let label = self.opt_text(a.get("label"), sc).unwrap_or_default();
        // Without a label the name is for screen readers, and for a table that sorts or searches by it.
        let name = if !label.is_empty() {
            t::esc(&label)
        } else if !name.trim().is_empty() {
            format!("<span class=\"vam-b-said\">{}</span>", t::esc(name.trim()))
        } else {
            String::new()
        };
        fill(
            t::AVATAR,
            &[
                ("cls", t::t(&cls)),
                ("name", h(&name)),
                ("initials", t::t(&initials)),
            ],
        )
    }

    pub(super) fn banner(&mut self, a: &Args<'a>, sc: Scope<'a>, cls: &str) -> String {
        let tone = self.token(a.get("tone"), TONES, "info");
        let icon = if a.get("icon").is_some() {
            self.icon(a, sc)
        } else {
            let name = match tone.as_str() {
                "success" => "circle-check",
                "warning" => "triangle-alert",
                "danger" => "circle-alert",
                _ => "info",
            };
            self.draw_icon(name, "", "")
        };
        let title = match self.opt_text(a.get("title"), sc) {
            Some(text) => fill(t::BANNER_TITLE, &[("text", t::t(&text))]),
            None => String::new(),
        };
        let text = a.get("text").map(|x| self.text(x, sc)).unwrap_or_default();
        fill(
            t::BANNER,
            &[
                ("cls", t::t(cls)),
                ("tone", t::t(&tone)),
                ("icon", h(&icon)),
                ("title", h(&title)),
                ("text", t::t(&text)),
            ],
        )
    }

    /// The small line of a `Stat`: its last numbers, lowest at the bottom. Nothing with fewer than
    /// two (AL-R240).
    pub(super) fn trend(&mut self, a: &Args<'a>, sc: Scope<'a>) -> String {
        let field = a.get("trendBy").and_then(|x| self.field(x));
        let Some(rows) = self.rows(a.get("trend"), sc) else {
            return String::new();
        };
        let mut numbers: Vec<f64> = rows
            .iter()
            .rev()
            .filter_map(|row| num(row, &field))
            .take(TREND_POINTS)
            .collect();
        numbers.reverse();
        if numbers.len() < 2 {
            return String::new();
        }
        let low = numbers.iter().copied().fold(f64::INFINITY, f64::min);
        let high = numbers.iter().copied().fold(f64::NEG_INFINITY, f64::max);
        let last = (numbers.len() - 1) as f64;
        let points: Vec<String> = numbers
            .iter()
            .enumerate()
            .map(|(i, v)| {
                // Numbers that are all the same give a line in the middle.
                let up = if high > low {
                    (v - low) / (high - low)
                } else {
                    0.5
                };
                format!(
                    "{},{}",
                    svg::n(i as f64 * 100.0 / last),
                    svg::n(30.0 - up * 28.0)
                )
            })
            .collect();
        let tone = if a.get("tone").is_some() {
            ""
        } else {
            " data-tone=\"accent\""
        };
        fill(
            t::STAT_TREND,
            &[("tone", h(tone)), ("points", t::t(&points.join(" ")))],
        )
    }
}

/// The first letter or digit of a word, as a capital.
pub(super) fn initial(word: &str) -> String {
    word.chars()
        .find(|c| c.is_alphanumeric())
        .and_then(|c| c.to_uppercase().next())
        .map(String::from)
        .unwrap_or_default()
}

/// Which of the six chart colours a name has: always the same one, however it is spaced (FNV-1a).
fn series_of(words: &[&str]) -> u32 {
    let mut hash: u32 = 0x811c_9dc5;
    for byte in words.join(" ").bytes() {
        hash = (hash ^ u32::from(byte)).wrapping_mul(0x0100_0193);
    }
    // The low bits of FNV are weak, so the high half is folded in.
    (hash ^ (hash >> 16)) % 6
}
