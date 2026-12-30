//! A use of an HTML part in the page (full-apps FA-R316, FA-R319 to FA-R323): filled, with VAM's
//! question wherever something sends an action that asks, in a box that nothing leaves.

use super::*;
use vam_page::Sends;

impl<'a> R<'a> {
    pub(super) fn part(
        &mut self,
        call: &'a Call,
        e: &'a Expr,
        sc: Scope<'a>,
        extra: &str,
    ) -> String {
        let parts = self.parts;
        let Some(part) = parts.get(&call.name) else {
            return String::new();
        };
        if !self.shows(e, sc) || self.depth >= MAX_DEPTH {
            return String::new();
        }
        let boxed = |body: &str| fill(t::PART, &[("cls", t::t(extra)), ("body", h(body))]);
        if let Some(issue) = self.fills.spent(&part.filler) {
            self.left_out(issue);
            return boxed("");
        }
        let mut args = Vec::with_capacity(part.params.len());
        for (i, name) in part.params.iter().enumerate() {
            let named = || call.named.iter().find(|n| &n.name == name);
            let given = call.pos.get(i).or_else(|| named().map(|n| &n.value));
            args.push(given.map_or(Value::Null, |x| self.val(x, sc)));
        }
        let drawn = self.fills.fill(&part.filler, &args).and_then(|html| {
            let body = self.sending(&html, &part.file);
            self.fills.place(&part.filler, html.len(), &body)?;
            Ok(body)
        });
        let body = match drawn {
            Ok(body) => body,
            Err(issue) => {
                self.left_out(issue);
                String::new()
            }
        };
        boxed(&body)
    }

    /// VAM's line for the answer and its question, in each form and button of `html` that sends.
    fn sending(&mut self, html: &str, file: &str) -> String {
        let (asked, loc, screens) = (self.asked_first, self.loc, self.screens.is_some());
        let mut uid = self.uid;
        let mut add = |action: &str| {
            let question = asked.iter().any(|a| a == action).then(|| {
                uid += 1;
                let id = format!("vam-c{uid}");
                fill(
                    t::PART_QUESTION,
                    &[
                        ("id", t::t(&id)),
                        ("message", t::t(loc.are_you_sure())),
                        ("cancel", t::t(loc.cancel())),
                        ("yes", t::t(loc.yes_or_no(true))),
                    ],
                )
            });
            Sends {
                class: (screens && action.starts_with("go_")).then_some("vam-b-go"),
                message: t::PART_MESSAGE.to_string(),
                question,
            }
        };
        let sent = vam_page::send_part(html, &mut add);
        self.uid = uid;
        sent.unwrap_or_else(|wrong| {
            if let Some(first) = wrong.into_iter().next() {
                let code = Code::HtmlInvalid;
                let severity = Severity::Error;
                let mut issue = Issue::new(severity, code, "/", 0, 0, first.message, first.fix);
                issue.file = Some(file.to_string());
                self.left_out(issue);
            }
            String::new()
        })
    }

    /// A place that stays empty: a fault of a strict drawing, else a line for the log. The same
    /// one from many rows counts once.
    fn left_out(&mut self, issue: Issue) {
        let list = match self.parts.mode {
            Mode::Strict => &mut self.issues,
            Mode::Open => &mut self.left_empty,
        };
        if !list.contains(&issue) {
            list.push(issue);
        }
    }
}
