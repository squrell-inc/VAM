//! What the forms and buttons of an HTML part send (full-apps FA-R320), read from the parsed tree
//! while it is written out, so it is what the browser gets. Only a `<form>` and a `<button>` may
//! send, and only in a way that VAM can put its question before.

/// A form or a button of a part that sends.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Press {
    pub action: String,
    /// A button outside a form; else a form.
    pub button: bool,
    /// The names it sends.
    pub fields: Vec<String>,
    pub line: u32,
    /// A button that can't get a form of its own where it stands, and so can't ask.
    pub cant_ask: bool,
}

/// What VAM adds to what sends one action.
#[derive(Debug, Clone, Default)]
pub struct Sends {
    /// A class of VAM's for the form or the button.
    pub class: Option<&'static str>,
    /// The line where the answer shows, for a form that has none.
    pub message: String,
    /// VAM's question, which stands inside the form.
    pub question: Option<String>,
}

/// What is written around one element of a part.
#[derive(Debug, Default)]
pub(crate) struct Added {
    pub before: String,
    /// Before its end tag.
    pub last: String,
    pub after: String,
    /// A form that sends: what goes before its end tag is known when it is left.
    form: Option<Sends>,
}

/// The walk of one part.
pub(crate) struct Sending<'f> {
    add: Option<&'f mut dyn FnMut(&str) -> Sends>,
    pub presses: Vec<Press>,
    /// The HTML elements above.
    above: Vec<String>,
    /// The form that sends and is open: its place in `presses`, and whether it has a line for
    /// the answer.
    form: Option<(usize, bool)>,
}

/// What names the action of a form that asks first, in place of `data-vam-action`: the page script
/// sends it only on the answer to its own question (FA-R320).
const ASKS: &str = "data-vam-asks";

/// Where the parser keeps no element: what it holds there, it moves.
const TABLE: [&str; 6] = ["table", "thead", "tbody", "tfoot", "tr", "colgroup"];
const NOT_SENT: [&str; 5] = ["submit", "button", "reset", "image", "file"];

fn value<'a>(attrs: &'a [(String, String)], name: &str) -> Option<&'a str> {
    attrs
        .iter()
        .find(|(n, _)| n == name)
        .map(|(_, v)| v.as_str())
}

fn add_class(attrs: &mut Vec<(String, String)>, class: &str) {
    match attrs.iter_mut().find(|(n, _)| n == "class") {
        Some((_, v)) => {
            v.push(' ');
            v.push_str(class);
        }
        None => attrs.push(("class".to_string(), class.to_string())),
    }
}

/// An attribute value as the cleaner writes one.
fn escaped(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('"', "&quot;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('\u{a0}', "&nbsp;")
}

type Wrong = (&'static str, &'static str);

impl<'f> Sending<'f> {
    pub fn new(add: Option<&'f mut dyn FnMut(&str) -> Sends>) -> Self {
        Sending {
            add,
            presses: Vec::new(),
            above: Vec::new(),
            form: None,
        }
    }

    /// Whether this walk adds VAM's own to what it writes.
    pub fn adds(&self) -> bool {
        self.add.is_some()
    }

    fn sends(&mut self, action: &str) -> Sends {
        self.add.as_mut().map(|add| add(action)).unwrap_or_default()
    }

    /// Takes one element before it is written; `attrs` are those that are written.
    pub fn enter(
        &mut self,
        local: &str,
        svg: bool,
        attrs: &mut Vec<(String, String)>,
        line: u32,
    ) -> (Added, Vec<Wrong>) {
        let mut added = Added::default();
        let mut wrong = Vec::new();
        let action = value(attrs, "data-vam-action").map(str::to_string);
        let parent = self.above.last().map(String::as_str).unwrap_or_default();
        let in_table = TABLE.contains(&parent);
        let inside = |name: &str| self.above.iter().any(|a| a == name);
        let (in_button, in_form, in_p) = (inside("button"), inside("form"), inside("p"));

        if value(attrs, "data-vam-message").is_some() {
            match self.form.as_mut() {
                Some((_, message)) => *message = true,
                None => wrong.push((
                    "data-vam-message can stand only in a form with data-vam-action",
                    "Move it into the form, or remove it; VAM adds the line where it is needed.",
                )),
            }
        }
        if let (false, "input" | "select" | "textarea", Some((at, _))) = (svg, local, self.form) {
            let kind = value(attrs, "type")
                .unwrap_or_default()
                .to_ascii_lowercase();
            let sent = !(local == "input" && NOT_SENT.contains(&kind.as_str()))
                && value(attrs, "disabled").is_none();
            if let (true, Some(name)) = (sent, value(attrs, "name")) {
                self.presses[at].fields.push(name.to_string());
            }
        }
        if !svg && local == "form" && in_button {
            wrong.push((
                "a form can't stand in a button",
                "Put it beside the button.",
            ));
        }
        match action {
            Some(_) if svg || !matches!(local, "form" | "button") => wrong.push((
                "only a <form> or a <button> may have data-vam-action",
                "Put it on a <form> or a <button>.",
            )),
            Some(action) if local == "form" => {
                if in_table {
                    wrong.push((
                        "a form can't stand directly in a table",
                        "Put the form inside a cell.",
                    ));
                }
                let sends = self.sends(&action);
                if let Some(class) = sends.class {
                    add_class(attrs, class);
                }
                if sends.question.is_some() {
                    for (name, _) in attrs.iter_mut() {
                        if name == "data-vam-action" {
                            *name = ASKS.to_string();
                        }
                    }
                }
                self.form = Some((self.presses.len(), false));
                self.presses.push(Press {
                    action,
                    button: false,
                    fields: Vec::new(),
                    line,
                    cant_ask: false,
                });
                added.form = Some(sends);
            }
            Some(_) if in_form => wrong.push((
                "a button with data-vam-action can't stand in a form",
                "In a form write a plain <button>; the form says what it sends.",
            )),
            Some(action) => {
                let name = value(attrs, "name").map(str::to_string);
                let cant_ask = in_p || in_table;
                self.presses.push(Press {
                    action: action.clone(),
                    button: true,
                    fields: name.iter().cloned().collect(),
                    line,
                    cant_ask,
                });
                let sends = self.sends(&action);
                match sends.question {
                    // The page script asks before a form sends, so the button gets one.
                    Some(_) if cant_ask => wrong.push((
                        "a button that asks first can't stand in a <p> or directly in a table",
                        "Put it in a <div> or a cell.",
                    )),
                    Some(question) => {
                        let class = sends.class.map(|c| format!(" {c}")).unwrap_or_default();
                        added.before = format!(
                            "<form class=\"vam-b-bform{class}\" {ASKS}=\"{}\">",
                            escaped(&action)
                        );
                        if let Some(name) = &name {
                            added.before.push_str(&format!(
                                "<input type=\"hidden\" name=\"{}\" value=\"{}\">",
                                escaped(name),
                                escaped(value(attrs, "value").unwrap_or_default()),
                            ));
                        }
                        added.after = format!("{}{question}</form>", sends.message);
                        attrs.retain(|(n, _)| {
                            !matches!(n.as_str(), "data-vam-action" | "name" | "value" | "type")
                        });
                        attrs.push(("type".to_string(), "submit".to_string()));
                    }
                    None => {
                        if let Some(class) = sends.class {
                            add_class(attrs, class);
                        }
                    }
                }
            }
            None => {}
        }
        let name = if svg { "" } else { local };
        self.above.push(name.to_string());
        (added, wrong)
    }

    /// The element that [`Self::enter`] took last and is not left yet ends here.
    pub fn leave(&mut self, local: &str, added: &mut Added) {
        self.above.pop();
        if local != "form" {
            return;
        }
        if let Some(sends) = added.form.take() {
            let has_message = self.form.take().is_some_and(|(_, message)| message);
            if !has_message {
                added.last = sends.message;
            }
            added.last.push_str(&sends.question.unwrap_or_default());
        }
    }
}
