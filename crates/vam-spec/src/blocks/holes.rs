//! Where a hole of an HTML part may stand (full-apps FA-R316, FA-R318), read from the part's text
//! before anything fills it. A part is written by an agent and filled with data that may come from
//! a stranger, so this reader is strict: it accepts only HTML that a browser can't read in a second
//! way, and only the few words of the template language that FA-R316 names. What it can't place for
//! sure it refuses, never guesses.
//!
//! It gives the place of every hole, which says how its value is written ([`Place::write`]), and
//! [`check`] sends the part's own HTML through the page check for parts (FA-R319).

use std::ops::Range;

use super::issue::{Code, Issue, Severity};

/// The filters of a part (FA-R317). The filler gives the engine these and no others.
pub const FILTERS: [&str; 26] = [
    "length", "upper", "lower", "title", "trim", "replace", "round", "int", "float", "abs", "min",
    "max", "sum", "join", "first", "last", "sort", "reverse", "default", "slice", "batch",
    "number", "money", "percent", "date", "ago",
];

/// Words that may stand before a `(` without making it a call.
const BEFORE_A_GROUP: [&str; 8] = ["and", "or", "not", "in", "if", "elif", "else", "is"];
/// Elements that a browser reads by other rules, or that leave the part.
const NEVER: [&str; 20] = [
    "script",
    "style",
    "xmp",
    "iframe",
    "noembed",
    "noframes",
    "noscript",
    "plaintext",
    "template",
    "math",
    "html",
    "head",
    "body",
    "frameset",
    "frame",
    "base",
    "meta",
    "link",
    "image",
    "foreignobject",
];
/// HTML elements that end a drawing when they stand in it, so what follows is read as HTML.
const END_A_DRAWING: [&str; 42] = [
    "b",
    "big",
    "blockquote",
    "br",
    "center",
    "code",
    "dd",
    "div",
    "dl",
    "dt",
    "em",
    "embed",
    "font",
    "h1",
    "h2",
    "h3",
    "h4",
    "h5",
    "h6",
    "hr",
    "i",
    "img",
    "li",
    "listing",
    "menu",
    "nobr",
    "ol",
    "p",
    "pre",
    "ruby",
    "s",
    "small",
    "span",
    "strong",
    "strike",
    "sub",
    "sup",
    "table",
    "tt",
    "u",
    "ul",
    "var",
];
/// Elements with no end tag.
const VOID: [&str; 13] = [
    "area", "br", "col", "embed", "hr", "img", "input", "keygen", "link", "param", "source",
    "track", "wbr",
];
/// The most elements inside each other, as in every page.
const MAX_DEPTH: usize = 32;
/// The longest number that a hole in `style` writes.
const MAX_NUMBER: usize = 32;

/// Where a hole stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Place {
    /// Between tags.
    Text,
    /// In a quoted attribute value.
    Attr,
    /// A value in `style`: a plain number or nothing.
    Style,
    /// The end of a class name: small letters, digits and `-`, or nothing.
    Class,
}

impl Place {
    /// How `value` is written at this place; `None` when this place can't take it.
    pub fn write(self, value: &str) -> Option<String> {
        match self {
            Place::Text | Place::Attr => Some(escape(value)),
            Place::Style => (value.is_empty() || plain_number(value)).then(|| value.to_string()),
            Place::Class => value
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
                .then(|| value.to_string()),
        }
    }
}

fn escape(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for c in value.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            '\0' => out.push('\u{fffd}'),
            c => out.push(c),
        }
    }
    out
}

/// `-?digits(.digits)?`, so never `inf`, `NaN` or a second declaration.
fn plain_number(value: &str) -> bool {
    let digits = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
    let rest = value.strip_prefix('-').unwrap_or(value);
    let (whole, part) = rest.split_once('.').unwrap_or((rest, "0"));
    value.len() <= MAX_NUMBER && digits(whole) && digits(part)
}

/// One `{{ … }}`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Hole {
    /// The bytes of the part's text between `{{` and `}}`.
    pub expr: Range<usize>,
    pub line: u32,
    pub place: Place,
}

/// A part whose text passed.
#[derive(Debug, Clone, PartialEq)]
pub struct Part {
    /// In the order of the text.
    pub holes: Vec<Hole>,
    /// The part's HTML without its template words, every line in its place: what the agent wrote,
    /// for the page check.
    pub html: String,
    pub warnings: Vec<Issue>,
}

/// Reads the text of an HTML part and checks the HTML the agent wrote in it.
pub fn check(file: &str, text: &str) -> Result<Part, Vec<Issue>> {
    let issue = |severity, line, message: String, fix: String| {
        let mut issue = Issue::new(severity, Code::HtmlInvalid, "/", line, 0, message, fix);
        issue.file = Some(file.to_string());
        issue
    };
    let mut part =
        read(text).map_err(|w| vec![issue(Severity::Error, w.line, w.message, w.fix)])?;
    match vam_page::clean_part(&part.html) {
        Ok(page) => {
            part.warnings = page
                .warnings
                .into_iter()
                .map(|w| issue(Severity::Warning, w.line, w.message, w.fix))
                .collect();
            Ok(part)
        }
        Err(issues) => Err(issues
            .into_iter()
            .map(|i| {
                let severity = if i.kind.is_warning() {
                    Severity::Warning
                } else {
                    Severity::Error
                };
                issue(severity, i.line, i.message, i.fix)
            })
            .collect()),
    }
}

#[derive(Debug)]
struct Wrong {
    line: u32,
    message: String,
    fix: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Loop {
    If,
    For,
}

impl Loop {
    fn word(self) -> &'static str {
        match self {
            Loop::If => "if",
            Loop::For => "for",
        }
    }
}

/// A template tag.
enum Tag {
    Hole(Range<usize>),
    /// A comment or a `set`: it writes nothing.
    Silent,
    Open(Loop),
    Elif,
    Else,
    End(Loop),
}

/// What is open in the text between tags.
enum Open {
    Element(String),
    Block(Loop, bool),
}

/// What is known about the class name that is being written.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Word {
    /// At the start of a name.
    Start,
    /// Its fixed start so far.
    Fixed(String),
    /// It has a hole, behind a good start.
    Held,
    Unknown,
}

/// What is known at a point of a quoted value, on every way that leads there.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Known {
    word: Word,
    /// A `:` stands in the current declaration.
    colon: bool,
}

impl Known {
    fn start() -> Known {
        Known {
            word: Word::Start,
            colon: false,
        }
    }

    fn nothing() -> Known {
        Known {
            word: Word::Unknown,
            colon: false,
        }
    }

    fn or(self, other: Known) -> Known {
        Known {
            word: if self.word == other.word {
                self.word
            } else {
                Word::Unknown
            },
            colon: self.colon && other.colon,
        }
    }
}

/// An `{% if %}` or `{% for %}` inside a quoted value.
struct Branch {
    kind: Loop,
    has_else: bool,
    entry: Known,
    out: Option<Known>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Attribute {
    Style,
    Class,
    /// Read for what it does: no template words at all.
    Locked,
    /// Words that the page check judges: `role` and the paints of a drawing.
    Words,
    Other,
}

impl Attribute {
    fn of(name: &str) -> Attribute {
        match name {
            "style" => Attribute::Style,
            "class" => Attribute::Class,
            "name" | "type" | "href" | "src" | "xlink:href" => Attribute::Locked,
            "role" | "fill" | "stroke" | "color" | "stop-color" | "flood-color"
            | "lighting-color" => Attribute::Words,
            _ if name.starts_with("on") || name.starts_with("data-vam-") => Attribute::Locked,
            _ => Attribute::Other,
        }
    }
}

struct Reader<'a> {
    text: &'a str,
    at: usize,
    line: u32,
    open: Vec<Open>,
    elements: usize,
    drawings: usize,
    forms: usize,
    /// Inside `<textarea>`, where a browser reads no tags but its end.
    textarea: bool,
    holes: Vec<Hole>,
    html: String,
    /// How much of `text` is in `html`.
    copied: usize,
}

fn read(text: &str) -> Result<Part, Wrong> {
    let mut reader = Reader {
        text,
        at: 0,
        line: 1,
        open: Vec::new(),
        elements: 0,
        drawings: 0,
        forms: 0,
        textarea: false,
        holes: Vec::new(),
        html: String::new(),
        copied: 0,
    };
    let odd = |c: char| c.is_control() && !matches!(c, '\t' | '\n' | '\x0c' | '\r');
    if let Some(at) = text.find(odd) {
        reader.advance(at);
        return reader.wrong("the part holds a control character", "Remove it.");
    }
    reader.run()?;
    reader.html.push_str(&text[reader.copied..]);
    Ok(Part {
        holes: reader.holes,
        html: reader.html,
        warnings: Vec::new(),
    })
}

impl Reader<'_> {
    fn wrong<T>(&self, message: impl Into<String>, fix: impl Into<String>) -> Result<T, Wrong> {
        Err(Wrong {
            line: self.line,
            message: message.into(),
            fix: fix.into(),
        })
    }

    fn peek(&self) -> Option<char> {
        self.text[self.at..].chars().next()
    }

    fn rest(&self) -> &str {
        &self.text[self.at..]
    }

    /// Moves to `to`, counting lines.
    fn advance(&mut self, to: usize) {
        let passed = &self.text.as_bytes()[self.at..to];
        self.line += passed.iter().filter(|b| **b == b'\n').count() as u32;
        self.at = to;
    }

    fn step(&mut self) -> Option<char> {
        let c = self.peek()?;
        self.advance(self.at + c.len_utf8());
        Some(c)
    }

    fn space(&mut self) -> bool {
        let start = self.at;
        while self.peek().is_some_and(|c| c.is_ascii_whitespace()) {
            self.step();
        }
        self.at > start
    }

    fn at_template(&self) -> bool {
        let rest = self.rest();
        rest.starts_with("{{") || rest.starts_with("{%") || rest.starts_with("{#")
    }

    /// Writes `with` in the place of `from..to` of the text, and keeps the lines.
    fn replace(&mut self, from: usize, to: usize, with: &str) {
        self.html.push_str(&self.text[self.copied..from]);
        self.html.push_str(with);
        let lines = self.text[from..to].matches('\n').count();
        let kept = with.matches('\n').count();
        self.html
            .extend(std::iter::repeat_n('\n', lines.saturating_sub(kept)));
        self.copied = to;
    }

    fn run(&mut self) -> Result<(), Wrong> {
        while let Some(c) = self.peek() {
            if self.at_template() {
                let start = self.at;
                let line = self.line;
                match self.tag()? {
                    Tag::Hole(expr) => self.holes.push(Hole {
                        expr,
                        line,
                        place: Place::Text,
                    }),
                    tag => self.block(tag)?,
                }
                self.replace(start, self.at, "");
            } else if c == '<' {
                self.markup()?;
            } else {
                self.step();
            }
        }
        match self.open.pop() {
            None => Ok(()),
            Some(Open::Element(name)) => self.wrong(
                format!("`<{name}>` is not closed"),
                format!("Write `</{name}>`."),
            ),
            Some(Open::Block(kind, _)) => {
                let word = kind.word();
                self.wrong(
                    format!("`{{% {word} %}}` is not closed"),
                    format!("Write `{{% end{word} %}}`."),
                )
            }
        }
    }

    /// An `if` or `for` between tags: what it holds is whole elements.
    fn block(&mut self, tag: Tag) -> Result<(), Wrong> {
        let whole = "Put whole elements between `{% … %}`: open and close each one there.";
        match tag {
            Tag::Hole(_) | Tag::Silent => Ok(()),
            Tag::Open(kind) => {
                self.open.push(Open::Block(kind, false));
                Ok(())
            }
            Tag::Elif | Tag::Else => match self.open.last_mut() {
                Some(Open::Block(kind, has_else)) if !*has_else => {
                    if matches!(tag, Tag::Else) {
                        *has_else = true;
                    } else if *kind == Loop::For {
                        return self.wrong("a `for` has no `elif`", "Use `{% if %}`.");
                    }
                    Ok(())
                }
                Some(Open::Element(name)) => {
                    let message = format!("`<{name}>` is split by a `{{% … %}}`");
                    self.wrong(message, whole)
                }
                _ => self.wrong("`else` or `elif` without an `if`", whole),
            },
            Tag::End(end) => match self.open.pop() {
                Some(Open::Block(kind, _)) if kind == end => Ok(()),
                Some(Open::Element(name)) => {
                    let message = format!("`<{name}>` is split by a `{{% … %}}`");
                    self.wrong(message, whole)
                }
                _ => {
                    let word = end.word();
                    self.wrong(format!("`{{% end{word} %}}` closes nothing"), whole)
                }
            },
        }
    }

    /// What starts with `<` between tags.
    fn markup(&mut self) -> Result<(), Wrong> {
        let rest = &self.text[self.at + 1..];
        if self.textarea {
            let tail = rest.get(..9).unwrap_or_default();
            let after = rest.as_bytes().get(9);
            if !tail.eq_ignore_ascii_case("/textarea")
                || !after.is_some_and(|b| *b == b'>' || b.is_ascii_whitespace())
            {
                return self.wrong(
                    "`<` can't stand inside a `<textarea>`",
                    "Write `&lt;`, or close the `<textarea>` first.",
                );
            }
        }
        match rest.chars().next() {
            Some('!') => self.comment(),
            Some('/') => self.end_tag(),
            Some(c) if c.is_ascii_alphabetic() => self.start_tag(),
            Some('{') => self.wrong(
                "a hole or a `{% … %}` can't make the name of a tag",
                "Write the tag out.",
            ),
            Some('?') => self.wrong("`<?` is not HTML", "Write `&lt;?`."),
            _ => {
                self.step();
                Ok(())
            }
        }
    }

    fn comment(&mut self) -> Result<(), Wrong> {
        let Some(body) = self.rest().strip_prefix("<!--") else {
            return self.wrong("only `<!-- … -->` may start with `<!`", "Remove it.");
        };
        let odd = body.starts_with('>') || body.starts_with("->");
        let Some(end) = body.find("-->") else {
            return self.wrong("a comment is not closed", "Write `-->`.");
        };
        let inner = &body[..end];
        if odd || inner.contains("--!>") {
            return self.wrong(
                "a comment ends where a browser does not expect it",
                "Write `<!-- words -->`.",
            );
        }
        if ["{{", "{%", "{#"].iter().any(|t| inner.contains(t)) {
            return self.wrong(
                "a hole or a `{% … %}` can't stand in a comment",
                "Remove it, or write the comment as `{# words #}`.",
            );
        }
        self.advance(self.at + 4 + end + 3);
        Ok(())
    }

    /// A tag or attribute name.
    fn name(&mut self, more: &str) -> String {
        let rest = self.rest();
        let end = rest
            .find(|c: char| !(c.is_ascii_alphanumeric() || more.contains(c)))
            .unwrap_or(rest.len());
        let name = rest[..end].to_ascii_lowercase();
        self.advance(self.at + end);
        name
    }

    fn end_tag(&mut self) -> Result<(), Wrong> {
        self.advance(self.at + 2);
        if !self.peek().is_some_and(|c| c.is_ascii_alphabetic()) {
            return self.wrong("`</` is not followed by the name of a tag", "Write it out.");
        }
        let name = self.name("-");
        self.space();
        if self.step() != Some('>') {
            return self.wrong(format!("`</{name}` is not closed"), "Write `>`.");
        }
        match self.open.pop() {
            Some(Open::Element(open)) if open == name => {
                self.elements -= 1;
                self.drawings -= usize::from(name == "svg");
                self.forms -= usize::from(name == "form");
                self.textarea &= name != "textarea";
                Ok(())
            }
            Some(Open::Block(..)) => self.wrong(
                format!("`</{name}>` closes an element from outside the `{{% … %}}`"),
                "Put whole elements between `{% … %}`: open and close each one there.",
            ),
            _ => self.wrong(
                format!("`</{name}>` closes nothing here"),
                "Close each element in the order it was opened.",
            ),
        }
    }

    fn start_tag(&mut self) -> Result<(), Wrong> {
        self.advance(self.at + 1);
        let name = self.name("-");
        match self.peek() {
            Some(c) if c.is_ascii_whitespace() || c == '/' || c == '>' => {}
            _ => {
                return self.wrong(
                    "a hole or another sign can't be in the name of a tag",
                    "Write the tag out.",
                )
            }
        }
        let drawing = self.drawings > 0;
        let refused = if NEVER.contains(&name.as_str()) {
            Some("Remove it.")
        } else if drawing && (END_A_DRAWING.contains(&name.as_str()) || name == "textarea") {
            Some("Put it outside the `<svg>`.")
        } else if name == "title" && (!drawing || self.in_a_label()) {
            Some("Write the words as text.")
        } else if self.forms > 0 && name == "form" {
            Some("Close the first form before the next one.")
        } else {
            None
        };
        if let Some(fix) = refused {
            return self.wrong(format!("`<{name}>` is not allowed here"), fix);
        }
        let closed = self.attributes()?;
        let void = VOID.contains(&name.as_str());
        if void {
            return Ok(());
        }
        if closed {
            if drawing || name == "svg" {
                return Ok(());
            }
            return self.wrong(
                format!("a browser reads `<{name}/>` as an open `<{name}>`"),
                format!("Write `<{name}></{name}>`."),
            );
        }
        if self.elements == MAX_DEPTH {
            return self.wrong(
                format!("elements are nested more than {MAX_DEPTH} deep"),
                "Make the part flatter.",
            );
        }
        self.elements += 1;
        self.drawings += usize::from(name == "svg");
        self.forms += usize::from(name == "form");
        self.textarea |= name == "textarea";
        self.open.push(Open::Element(name));
        Ok(())
    }

    /// Inside the `<title>` or `<desc>` of a drawing, where a browser reads HTML again.
    fn in_a_label(&self) -> bool {
        self.open
            .iter()
            .any(|o| matches!(o, Open::Element(n) if n == "title" || n == "desc"))
    }

    /// The attributes up to `>`; whether the tag closes itself.
    fn attributes(&mut self) -> Result<bool, Wrong> {
        let mut seen: Vec<String> = Vec::new();
        loop {
            let spaced = self.space();
            match self.peek() {
                Some('>') => {
                    self.step();
                    return Ok(false);
                }
                Some('/') => {
                    self.step();
                    if self.step() != Some('>') {
                        return self.wrong("a `/` stands inside a tag", "Remove it.");
                    }
                    return Ok(true);
                }
                None => return self.wrong("a tag is not closed", "Write `>`."),
                _ if self.at_template() || self.peek() == Some('{') => {
                    return self.wrong(
                        "a hole or a `{% … %}` can't stand inside a tag, outside a quoted value",
                        "Put it between the quotes of a value, or around the whole element.",
                    )
                }
                _ => {}
            }
            let name = self.name("-_:.");
            let separate = spaced
                || self.text.as_bytes()[..self.at - name.len()]
                    .last()
                    .is_some_and(u8::is_ascii_whitespace);
            if name.is_empty() || !separate {
                return self.wrong(
                    "a tag holds something that is not an attribute",
                    "Write `name=\"value\"`, one space between two of them.",
                );
            }
            if seen.contains(&name) || seen.len() == 64 {
                return self.wrong(
                    format!("the attribute `{name}` is there twice, or there are too many"),
                    "Write each attribute once.",
                );
            }
            seen.push(name.clone());
            self.space();
            if self.peek() != Some('=') {
                continue;
            }
            self.step();
            self.space();
            match self.peek() {
                Some(quote @ ('"' | '\'')) => {
                    self.step();
                    self.value(&name, quote)?;
                    match self.peek() {
                        Some(c) if c.is_ascii_whitespace() || c == '/' || c == '>' => {}
                        _ => {
                            return self.wrong(
                                format!("something follows the value of `{name}`"),
                                "Put a space or `>` behind the quote.",
                            )
                        }
                    }
                }
                _ => self.bare_value(&name)?,
            }
        }
    }

    /// A value without quotes: plain text only.
    fn bare_value(&mut self, name: &str) -> Result<(), Wrong> {
        let start = self.at;
        while let Some(c) = self.peek() {
            if c.is_ascii_whitespace() || c == '>' {
                break;
            }
            if self.at_template() || matches!(c, '{' | '"' | '\'' | '<' | '=' | '`') {
                return self.wrong(
                    format!("the value of `{name}` needs quotes"),
                    format!("Write `{name}=\"…\"`."),
                );
            }
            self.step();
        }
        if self.at == start {
            return self.wrong(format!("`{name}=` has no value"), "Write `\"…\"`.");
        }
        Ok(())
    }

    /// A quoted value, up to its closing quote.
    fn value(&mut self, name: &str, quote: char) -> Result<(), Wrong> {
        let start = self.at;
        let attribute = Attribute::of(name);
        let mut known = Known::start();
        let mut branches: Vec<Branch> = Vec::new();
        // The value without its template words, for the page check, and what the agent typed.
        let mut shown = String::new();
        let mut typed = String::new();
        let (mut templated, mut holes, mut blocks) = (false, false, false);
        loop {
            let Some(c) = self.peek() else {
                return self.wrong(format!("the value of `{name}` is not closed"), "Close it.");
            };
            if c == quote {
                break;
            }
            if !self.at_template() {
                self.step();
                shown.push(c);
                typed.push(c);
                known.colon = match c {
                    ':' => true,
                    ';' => false,
                    _ => known.colon,
                };
                known.word = match known.word {
                    _ if c.is_ascii_whitespace() => Word::Start,
                    Word::Start => Word::Fixed(c.to_string()),
                    Word::Fixed(mut start) => {
                        // Long enough to tell a good start from VAM's names.
                        if start.len() < 8 {
                            start.push(c);
                        }
                        Word::Fixed(start)
                    }
                    other => other,
                };
                continue;
            }
            if attribute == Attribute::Locked {
                return self.wrong(
                    format!("a hole or a `{{% … %}}` can't stand in `{name}`"),
                    "Write the value out; use `{% if %}` around whole elements.",
                );
            }
            let line = self.line;
            templated = true;
            match self.tag()? {
                Tag::Hole(expr) => {
                    holes = true;
                    let place = self.place(attribute, &mut known)?;
                    match place {
                        Place::Class => shown.push('x'),
                        Place::Style => shown.push('1'),
                        Place::Text | Place::Attr => {}
                    }
                    self.holes.push(Hole { expr, line, place });
                }
                Tag::Silent => {}
                tag => {
                    blocks = true;
                    match attribute {
                        Attribute::Style => shown.push(';'),
                        Attribute::Class | Attribute::Words => shown.push(' '),
                        Attribute::Locked | Attribute::Other => {}
                    }
                    self.branch(tag, &mut branches, &mut known)?;
                }
            }
        }
        if let Some(branch) = branches.last() {
            let word = branch.kind.word();
            return self.wrong(
                format!("`{{% {word} %}}` is not closed inside the value of `{name}`"),
                "Open and close it between the same two quotes.",
            );
        }
        let end = self.at;
        self.step();
        if !templated {
            return Ok(());
        }
        let shown = match attribute {
            Attribute::Class => {
                if typed.contains('&') {
                    return self.wrong(
                        "`&` can't stand in a `class` with a hole or a `{% … %}`",
                        "Write the class names out.",
                    );
                }
                shown
            }
            Attribute::Words => shown,
            Attribute::Style => {
                let odd = typed.contains(['&', '\\']) || typed.contains("/*");
                if odd || (holes && typed.contains(['"', '\''])) {
                    return self.wrong(
                        "this `style` can't be read for sure",
                        "Leave out quotes, `&`, `\\` and comments in a `style` with a hole.",
                    );
                }
                if blocks {
                    self.declarations(&shown)?;
                    String::new()
                } else {
                    shown
                }
            }
            Attribute::Locked | Attribute::Other => String::new(),
        };
        self.replace(start, end, &shown);
        Ok(())
    }

    /// The names in a `style` that has `{% … %}`, which the page check can't read as one.
    fn declarations(&self, shown: &str) -> Result<(), Wrong> {
        if shown.to_ascii_lowercase().contains("url(") {
            return self.wrong(
                "`url()` is not allowed in the style of a part",
                "Remove it.",
            );
        }
        let names = shown
            .split(';')
            .filter_map(|d| d.split_once(':'))
            .map(|(name, _)| name.trim());
        for name in names {
            if !vam_page::part_style_property(name) {
                return self.wrong(
                    format!("`{name}` is not allowed in the style of a part"),
                    "Keep to size, space, grid and flex, each name written whole.",
                );
            }
        }
        Ok(())
    }

    /// The place of a hole in a quoted value.
    fn place(&self, attribute: Attribute, known: &mut Known) -> Result<Place, Wrong> {
        match attribute {
            Attribute::Style if known.colon => Ok(Place::Style),
            Attribute::Style => self.wrong(
                "a hole in `style` may only be a value, after a `:`",
                "Write `width: {{ n }}px`, with the name and `:` in the same branch.",
            ),
            Attribute::Class => {
                let good = match &known.word {
                    Word::Fixed(start) => good_start(start),
                    Word::Held => true,
                    Word::Start | Word::Unknown => false,
                };
                if !good {
                    return self.wrong(
                        "a hole in `class` needs a fixed start of two letters or more",
                        "Write `stage-{{ s.stage }}`; `vam-`, `at-` and `fx-` are VAM's.",
                    );
                }
                known.word = Word::Held;
                Ok(Place::Class)
            }
            _ => Ok(Place::Attr),
        }
    }

    /// An `if` or `for` inside a quoted value: it opens and closes there.
    fn branch(&self, tag: Tag, branches: &mut Vec<Branch>, known: &mut Known) -> Result<(), Wrong> {
        let inside = "Open and close each `{% … %}` between the same two quotes.";
        match tag {
            Tag::Hole(_) | Tag::Silent => {}
            Tag::Open(kind) => {
                branches.push(Branch {
                    kind,
                    has_else: false,
                    entry: known.clone(),
                    out: None,
                });
                // A loop may run again from where it ended, so nothing is sure at its start.
                if kind == Loop::For {
                    *known = Known::nothing();
                }
            }
            Tag::Elif | Tag::Else => {
                let elif = matches!(tag, Tag::Elif);
                let Some(branch) = branches
                    .last_mut()
                    .filter(|b| !b.has_else && !(elif && b.kind == Loop::For))
                else {
                    return self.wrong("`else` or `elif` without an `if`", inside);
                };
                branch.has_else = !elif;
                let ended = known.clone();
                branch.out = Some(match branch.out.take() {
                    Some(out) => out.or(ended),
                    None => ended,
                });
                *known = branch.entry.clone();
            }
            Tag::End(end) => {
                let Some(branch) = branches.pop().filter(|b| b.kind == end) else {
                    let word = end.word();
                    return self.wrong(format!("`{{% end{word} %}}` closes nothing"), inside);
                };
                let mut after = known.clone();
                if let Some(out) = branch.out {
                    after = after.or(out);
                }
                if !branch.has_else {
                    after = after.or(branch.entry);
                }
                *known = after;
            }
        }
        Ok(())
    }

    /// The template tag that starts here.
    fn tag(&mut self) -> Result<Tag, Wrong> {
        let kind = self.text.as_bytes()[self.at + 1];
        self.advance(self.at + 2);
        let trims = "Leave out the `-` or `+` next to the braces.";
        if matches!(self.peek(), Some('-' | '+')) {
            return self.wrong("a tag may not cut off white space", trims);
        }
        if kind == b'#' {
            let Some(end) = self.rest().find("#}") else {
                return self.wrong("a comment is not closed", "Write `#}`.");
            };
            if self.rest()[..end].ends_with(['-', '+']) {
                return self.wrong("a tag may not cut off white space", trims);
            }
            self.advance(self.at + end + 2);
            return Ok(Tag::Silent);
        }
        let closer = if kind == b'{' { "}}" } else { "%}" };
        let start = self.at;
        let mut tokens: Vec<Token> = Vec::new();
        loop {
            self.space();
            if self.rest().starts_with(closer) {
                break;
            }
            tokens.push(self.token(closer)?);
        }
        let end = self.at;
        if self.text[start..end].ends_with(['-', '+']) {
            return self.wrong("a tag may not cut off white space", trims);
        }
        self.advance(end + 2);
        self.calls(&tokens)?;
        if kind == b'{' {
            if tokens.is_empty() {
                return self.wrong("a hole is empty", "Write a value in it.");
            }
            return Ok(Tag::Hole(start..end));
        }
        self.statement(&tokens)
    }

    fn token(&mut self, closer: &str) -> Result<Token, Wrong> {
        let Some(c) = self.peek() else {
            return self.wrong("a tag is not closed", format!("Write `{closer}`."));
        };
        if c == '"' || c == '\'' {
            self.step();
            loop {
                match self.step() {
                    Some('\\') => {
                        self.step();
                    }
                    Some(next) if next == c => return Ok(Token::Value),
                    Some(_) => {}
                    None => return self.wrong("a text is not closed", "Close its quote."),
                }
            }
        }
        if c.is_ascii_alphabetic() || c == '_' {
            let rest = self.rest();
            let end = rest
                .find(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
                .unwrap_or(rest.len());
            let word = rest[..end].to_string();
            self.advance(self.at + end);
            return Ok(Token::Word(word));
        }
        if c.is_ascii_digit() {
            while self
                .peek()
                .is_some_and(|c| c.is_ascii_alphanumeric() || c == '_')
            {
                self.step();
            }
            return Ok(Token::Value);
        }
        for pair in ["==", "!=", "<=", ">=", "**", "//"] {
            if self.rest().starts_with(pair) {
                self.advance(self.at + 2);
                return Ok(Token::Sign(' '));
            }
        }
        if c == '~' {
            return self.wrong("`~` is not allowed in a part", "Write `{{ a }}{{ b }}`.");
        }
        if !"()[].,:|=+-*/%<>".contains(c) {
            return self.wrong(
                format!("`{c}` is not allowed in a hole or a `{{% … %}}`"),
                "Use a parameter, a filter and plain signs.",
            );
        }
        self.step();
        Ok(Token::Sign(c))
    }

    /// Refuses every call, and every filter that is not one of [`FILTERS`].
    fn calls(&self, tokens: &[Token]) -> Result<(), Wrong> {
        let back = |at: usize, n: usize| at.checked_sub(n).map(|i| &tokens[i]);
        for (at, token) in tokens.iter().enumerate() {
            if *token == Token::Sign('|') {
                match tokens.get(at + 1) {
                    Some(Token::Word(name)) if FILTERS.contains(&name.as_str()) => {}
                    Some(Token::Word(name)) => {
                        return self.wrong(
                            format!("`{name}` is not a filter of a part"),
                            format!("Use one of: {}.", FILTERS.join(", ")),
                        )
                    }
                    _ => return self.wrong("`|` names no filter", "Write the filter's name."),
                }
            }
            if *token != Token::Sign('(') {
                continue;
            }
            let called = match back(at, 1) {
                Some(Token::Word(name)) => match back(at, 2) {
                    Some(Token::Sign('|')) => None,
                    Some(Token::Sign('.')) => Some(name.as_str()),
                    _ if BEFORE_A_GROUP.contains(&name.as_str()) => None,
                    _ => Some(name.as_str()),
                },
                Some(Token::Value | Token::Sign(')' | ']')) => Some("a value"),
                _ => None,
            };
            if let Some(name) = called {
                return self.wrong(
                    format!("a part can't call `{name}`"),
                    "Only filters take brackets, as in `{{ n|round(1) }}`.",
                );
            }
        }
        Ok(())
    }

    /// The words of `{% … %}`.
    fn statement(&self, tokens: &[Token]) -> Result<Tag, Wrong> {
        let word = match tokens.first() {
            Some(Token::Word(word)) => word.as_str(),
            _ => "",
        };
        let alone = tokens.len() == 1;
        let has = |w: &str| tokens.iter().any(|t| matches!(t, Token::Word(x) if x == w));
        let tag = match word {
            "if" if !alone => Tag::Open(Loop::If),
            "for" if has("in") && !has("recursive") => Tag::Open(Loop::For),
            "elif" if !alone => Tag::Elif,
            "else" if alone => Tag::Else,
            "endif" if alone => Tag::End(Loop::If),
            "endfor" if alone => Tag::End(Loop::For),
            "set" if matches!(tokens, [_, Token::Word(_), Token::Sign('='), _, ..]) => Tag::Silent,
            "set" => {
                return self.wrong(
                    "`set` is written as `{% set name = value %}` only",
                    "Give the value behind `=`.",
                )
            }
            _ => {
                return self.wrong(
                    format!("`{{% {word} %}}` is not allowed in a part"),
                    "A part has `if`, `elif`, `else`, `for` and `set name = value`.",
                )
            }
        };
        Ok(tag)
    }
}

/// Whether a class that starts so can't be one of VAM's, whatever follows.
fn good_start(start: &str) -> bool {
    let low = start.to_ascii_lowercase();
    low.len() >= 2
        && low.bytes().take(2).all(|b| b.is_ascii_alphabetic())
        && !vam_page::PART_CLASS_PREFIXES
            .iter()
            .any(|p| p.starts_with(&low) || low.starts_with(p))
}

/// What the reader needs to know of a word of a hole.
#[derive(Debug, PartialEq, Eq)]
enum Token {
    Word(String),
    /// A text or a number.
    Value,
    /// A sign; two signs that make one are `' '`.
    Sign(char),
}

#[cfg(test)]
mod tests;
