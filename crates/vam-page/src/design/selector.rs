//! The selectors of a design (full-apps FA-R332, FA-R334): a small grammar of what is allowed,
//! read from the text that the parser wrote, so escapes and comments are gone. What the grammar
//! doesn't name is refused.

use cssparser::{Parser, ParserInput, Token};

/// What no rule reaches, and nothing inside it: VAM's question, messages and marks.
const KEPT: &str = ".vam-b-confirm,.vam-b-confirm *,[data-vam-message],[data-vam-message] *,\
.vam-b-more,.vam-b-more *,.vam-b-updated,.vam-b-updated *";

/// `:opening` as a page has it: the mark that the page wears while a screen opens (FA-R340).
pub(super) const OPENING: &str = ":root[data-vam-opening]";

/// What a declaration that may take a box away also has before [`guard`]: it leaves alone what
/// holds an open question. It weighs nothing.
pub(super) const NOT_AROUND_A_QUESTION: &str = ":not(:where(:has(.vam-b-confirm:popover-open)))";

/// The values of `display` that keep the box and what it holds.
const BOXES: [&str; 22] = [
    "block",
    "inline",
    "inline-block",
    "flow",
    "flow-root",
    "flex",
    "inline-flex",
    "grid",
    "inline-grid",
    "contents",
    "list-item",
    "table",
    "inline-table",
    "table-row",
    "table-cell",
    "table-row-group",
    "table-header-group",
    "table-footer-group",
    "table-caption",
    "ruby",
    "inherit",
    "unset",
];

/// Whether `value` of `display` may leave a thing and what it holds without a box. Every word
/// that is not known to keep it counts, a `var()` too.
pub(super) fn takes_box(value: &str) -> bool {
    !value
        .split_whitespace()
        .all(|word| BOXES.iter().any(|b| word.eq_ignore_ascii_case(b)))
}

/// What every subject of a written selector ends with. It weighs nothing.
pub(super) fn guard() -> String {
    format!(":not(:where({KEPT}))")
}

const PLAIN: [&str; 11] = [
    "hover",
    "focus-visible",
    "active",
    "first-child",
    "last-child",
    "only-child",
    "first-of-type",
    "last-of-type",
    "only-of-type",
    "root",
    "opening",
];
const NTH: [&str; 4] = [
    "nth-child",
    "nth-last-child",
    "nth-of-type",
    "nth-last-of-type",
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Comb {
    /// None before the first compound.
    Start,
    Descendant,
    Child,
    Next,
    Later,
}

#[derive(Debug, Clone, PartialEq)]
pub(super) enum Simple {
    /// `&`, gone once a rule is flat.
    Amp,
    /// A class as the agent wrote it.
    Class(String),
    /// `[open]` or `[aria-current]`, with its value.
    Attr(&'static str, Option<String>),
    /// A pseudo-class without arguments, `root` and `opening` among them.
    Pseudo(&'static str),
    Nth(&'static str, String),
    /// `:is`, `:not` or `:has`.
    Func(&'static str, Vec<Complex>),
}

#[derive(Debug, Clone, PartialEq, Default)]
pub(super) struct Compound {
    pub(super) tag: Option<String>,
    pub(super) simples: Vec<Simple>,
    /// `before` or `after`.
    pub(super) pseudo: Option<&'static str>,
}

impl Compound {
    fn is_empty(&self) -> bool {
        self.tag.is_none() && self.simples.is_empty() && self.pseudo.is_none()
    }

    pub(super) fn has(&self, pseudo: &str) -> bool {
        self.simples
            .iter()
            .any(|s| matches!(s, Simple::Pseudo(p) if *p == pseudo))
    }
}

#[derive(Debug, Clone, PartialEq)]
pub(super) struct Complex {
    pub(super) parts: Vec<(Comb, Compound)>,
}

impl Complex {
    pub(super) fn subject(&self) -> Option<&Compound> {
        self.parts.last().map(|(_, c)| c)
    }

    fn has_amp(&self) -> bool {
        self.parts.iter().any(|(_, c)| {
            c.simples.iter().any(|s| match s {
                Simple::Amp => true,
                Simple::Func(_, list) => list.iter().any(Complex::has_amp),
                _ => false,
            })
        })
    }

    /// Whether it starts at a known class, at `:opening`, or at an `:is` of which each does.
    pub(super) fn rooted(&self) -> bool {
        self.parts.first().is_some_and(|(comb, first)| {
            *comb == Comb::Start
                && first.simples.iter().any(|s| match s {
                    Simple::Class(_) => true,
                    Simple::Pseudo(p) => *p == "opening",
                    Simple::Func("is", list) => {
                        !list.is_empty() && list.iter().all(Complex::rooted)
                    }
                    _ => false,
                })
        })
    }

    /// Whether it is `:root` and nothing else.
    pub(super) fn is_root(&self) -> bool {
        matches!(self.parts.as_slice(), [(Comb::Start, c)]
            if c.tag.is_none() && c.pseudo.is_none() && c.simples == [Simple::Pseudo("root")])
    }

    /// Whether it is `:opening` and nothing that it opens.
    pub(super) fn is_bare_opening(&self) -> bool {
        matches!(self.parts.as_slice(), [(_, c)]
            if c.tag.is_none() && c.simples.iter().all(|s| *s == Simple::Pseudo("opening")))
    }

    /// Whether the browser plays motion for it: behind `:opening`, or under the hand.
    pub(super) fn moves(&self) -> bool {
        let opens = self.parts.first().is_some_and(|(_, c)| c.has("opening"));
        opens
            || self
                .parts
                .iter()
                .any(|(_, c)| c.has("hover") || c.has("focus-visible") || c.has("active"))
    }

    /// Why `:root` or `:opening` stands where it may not.
    pub(super) fn misplaced(&self) -> Option<&'static str> {
        fn found(list: &[Complex]) -> bool {
            list.iter().any(|c| {
                c.parts.iter().any(|(_, c)| {
                    c.has("root")
                        || c.has("opening")
                        || c.simples
                            .iter()
                            .any(|s| matches!(s, Simple::Func(_, l) if found(l)))
                })
            })
        }
        for (i, (_, compound)) in self.parts.iter().enumerate() {
            if compound.has("root") && !self.is_root() {
                return Some("`:root` takes only your own values, alone: `:root { --gap: 1rem }`");
            }
            let alone =
                compound.tag.is_none() && compound.pseudo.is_none() && compound.simples.len() == 1;
            if compound.has("opening") && (i > 0 || !alone) {
                return Some("`:opening` stands first, as in `:opening .hero`");
            }
            let inner = compound.simples.iter();
            if inner
                .into_iter()
                .any(|s| matches!(s, Simple::Func(_, l) if found(l)))
            {
                return Some("`:root` and `:opening` can't stand inside `( )`");
            }
        }
        None
    }

    /// Every class it names, also inside `:is`, `:not` and `:has`.
    pub(super) fn classes<'a>(&'a self, found: &mut Vec<&'a str>) {
        for (_, compound) in &self.parts {
            for simple in &compound.simples {
                match simple {
                    Simple::Class(name) => found.push(name),
                    Simple::Func(_, list) => list.iter().for_each(|c| c.classes(found)),
                    _ => {}
                }
            }
        }
    }
}

/// The selector `child` of a rule nested in a rule with the selectors `parents`, without `&`.
pub(super) fn flat(parents: &[Complex], child: &Complex) -> Result<Complex, String> {
    if parents
        .iter()
        .any(|p| p.parts.iter().any(|(_, c)| c.pseudo.is_some()))
    {
        return Err("nothing nests under `::before` or `::after`".to_string());
    }
    let one = match parents {
        [one] => one.clone(),
        many => Complex {
            parts: vec![(
                Comb::Start,
                Compound {
                    simples: vec![Simple::Func("is", many.to_vec())],
                    ..Compound::default()
                },
            )],
        },
    };
    let mut child = child.clone();
    let relative = child.parts.first().is_some_and(|(c, _)| *c != Comb::Start);
    let amp = Compound {
        simples: vec![Simple::Amp],
        ..Compound::default()
    };
    if relative {
        child.parts.insert(0, (Comb::Start, amp));
    } else if !child.has_amp() {
        if let Some(first) = child.parts.first_mut() {
            first.0 = Comb::Descendant;
        }
        child.parts.insert(0, (Comb::Start, amp));
    }
    // `& …`: the parent's own compounds go in front.
    let leads = child
        .parts
        .first()
        .is_some_and(|(_, c)| c.tag.is_none() && c.pseudo.is_none() && c.simples == [Simple::Amp]);
    if leads {
        let rest = child.parts.split_off(1);
        let mut whole = one.clone();
        whole.parts.extend(rest);
        child = whole;
    }
    put(&mut child, &one);
    Ok(child)
}

/// Writes `parent` where `&` stands.
fn put(child: &mut Complex, parent: &Complex) {
    let single = match parent.parts.as_slice() {
        [(_, compound)] => Some(compound),
        _ => None,
    };
    for (_, compound) in &mut child.parts {
        let mut simples = Vec::new();
        for mut simple in std::mem::take(&mut compound.simples) {
            match &mut simple {
                Simple::Amp => match single {
                    Some(p) if p.tag.is_none() || compound.tag.is_none() => {
                        compound.tag = compound.tag.take().or_else(|| p.tag.clone());
                        simples.extend(p.simples.iter().cloned());
                    }
                    _ => simples.push(Simple::Func("is", vec![parent.clone()])),
                },
                Simple::Func(_, list) => {
                    list.iter_mut().for_each(|c| put(c, parent));
                    simples.push(simple);
                }
                _ => simples.push(simple),
            }
        }
        compound.simples = simples;
    }
}

/// How a list of selectors is written.
pub(super) struct Written<'a> {
    /// The selector of VAM for a class that names a piece.
    pub(super) class: &'a dyn Fn(&str) -> Option<String>,
}

impl Written<'_> {
    /// `complex` with VAM's selectors for the pieces and the guard on its subject.
    pub(super) fn guarded(&self, complex: &Complex) -> String {
        let mut out = String::new();
        self.complex(complex, Some(""), &mut out);
        out
    }

    /// As [`Self::guarded`], for declarations that may take a box away.
    pub(super) fn guarded_around(&self, complex: &Complex) -> String {
        let mut out = String::new();
        self.complex(complex, Some(NOT_AROUND_A_QUESTION), &mut out);
        out
    }

    /// `subject` is given for the selector of a rule: what its subject has before the guard.
    fn complex(&self, complex: &Complex, subject: Option<&str>, out: &mut String) {
        for (i, (comb, compound)) in complex.parts.iter().enumerate() {
            out.push_str(match comb {
                Comb::Start => "",
                Comb::Descendant => " ",
                Comb::Child => ">",
                Comb::Next => "+",
                Comb::Later => "~",
            });
            let last = i + 1 == complex.parts.len();
            self.compound(compound, subject.filter(|_| last), out);
        }
    }

    fn compound(&self, compound: &Compound, subject: Option<&str>, out: &mut String) {
        if let Some(tag) = &compound.tag {
            out.push_str(tag);
        }
        for simple in &compound.simples {
            match simple {
                Simple::Amp => out.push('&'),
                Simple::Class(name) => match (self.class)(name) {
                    Some(selector) => out.push_str(&selector),
                    None => {
                        out.push('.');
                        let _ = cssparser::serialize_identifier(name, out);
                    }
                },
                Simple::Attr(name, value) => {
                    out.push('[');
                    out.push_str(name);
                    if let Some(value) = value {
                        out.push('=');
                        let _ = cssparser::serialize_string(value, out);
                    }
                    out.push(']');
                }
                Simple::Pseudo("opening") => out.push_str(OPENING),
                Simple::Pseudo(name) => {
                    out.push(':');
                    out.push_str(name);
                }
                Simple::Nth(name, argument) => {
                    out.push_str(&format!(":{name}({argument})"));
                }
                Simple::Func(name, list) => {
                    out.push_str(&format!(":{name}("));
                    for (i, complex) in list.iter().enumerate() {
                        if i > 0 {
                            out.push(',');
                        }
                        self.complex(complex, None, out);
                    }
                    out.push(')');
                }
            }
        }
        if let Some(more) = subject {
            out.push_str(more);
            out.push_str(&guard());
        }
        if let Some(pseudo) = compound.pseudo {
            out.push_str("::");
            out.push_str(pseudo);
        }
    }
}

/// Where a list stands.
#[derive(Clone, Copy, PartialEq)]
enum Within {
    /// The list of a rule: `&`, a leading combinator of a nested rule and pseudo-elements.
    Rule,
    /// `:has(…)`, whose selectors may start with a combinator.
    Has,
    /// `:is(…)` and `:not(…)`.
    Is,
}

/// Reads the selector list of a rule. The error says what it has that no rule of a design has.
pub(super) fn read(list: &str) -> Result<Vec<Complex>, String> {
    let mut input = ParserInput::new(list);
    let mut parser = Parser::new(&mut input);
    read_list(&mut parser, Within::Rule, 0)
}

const DEPTH: usize = 8;

fn read_list(
    parser: &mut Parser<'_, '_>,
    within: Within,
    depth: usize,
) -> Result<Vec<Complex>, String> {
    let mut list = Vec::new();
    let mut parts: Vec<(Comb, Compound)> = Vec::new();
    let mut compound = Compound::default();
    let mut comb = Comb::Start;
    let mut next: Option<Comb> = None;
    loop {
        let Ok(token) = parser.next_including_whitespace_and_comments().cloned() else {
            break;
        };
        match token {
            Token::Comment(_) => continue,
            Token::WhiteSpace(_) => {
                if !compound.is_empty() && next.is_none() {
                    next = Some(Comb::Descendant);
                }
                continue;
            }
            Token::Delim(c @ ('>' | '+' | '~')) => {
                let found = match c {
                    '>' => Comb::Child,
                    '+' => Comb::Next,
                    _ => Comb::Later,
                };
                if compound.is_empty() && parts.is_empty() {
                    if within == Within::Is {
                        return Err("a selector here can't start with a combinator".to_string());
                    }
                    comb = found;
                } else {
                    next = Some(found);
                }
                continue;
            }
            Token::Comma => {
                if compound.is_empty() {
                    return Err("a selector is missing".to_string());
                }
                parts.push((comb, std::mem::take(&mut compound)));
                list.push(Complex {
                    parts: std::mem::take(&mut parts),
                });
                comb = Comb::Start;
                next = None;
                continue;
            }
            _ => {}
        }
        if let Some(found) = next.take() {
            if compound.pseudo.is_some() {
                return Err("nothing follows `::before` or `::after`".to_string());
            }
            parts.push((comb, std::mem::take(&mut compound)));
            comb = found;
        }
        if compound.pseudo.is_some() {
            return Err("nothing follows `::before` or `::after`".to_string());
        }
        match token {
            Token::Ident(name) if compound.is_empty() => {
                if !name.chars().all(|c| c.is_ascii_alphanumeric() || c == '-') {
                    return Err(format!("`{name}` is no tag"));
                }
                compound.tag = Some(name.to_string());
            }
            Token::Delim('.') => match parser.next_including_whitespace_and_comments() {
                Ok(Token::Ident(name)) => compound.simples.push(Simple::Class(name.to_string())),
                _ => return Err("a `.` has no class".to_string()),
            },
            Token::Delim('&') => compound.simples.push(Simple::Amp),
            Token::Colon => read_pseudo(parser, within, depth, &mut compound)?,
            Token::SquareBracketBlock => {
                let attr = parser
                    .parse_nested_block(|p| Ok::<_, cssparser::ParseError<'_, ()>>(read_attr(p)))
                    .ok()
                    .flatten();
                let Some(attr) = attr else {
                    return Err(
                        "of attributes only `[open]` and `[aria-current]` can be named".to_string(),
                    );
                };
                compound.simples.push(attr);
            }
            Token::Delim('*') => {
                return Err("`*` reaches everything; name a class or a tag".to_string())
            }
            Token::IDHash(_) | Token::Hash(_) => {
                return Err("ids can't be named; give the piece a `class:`".to_string())
            }
            _ => return Err("this selector can't be read".to_string()),
        }
    }
    if compound.is_empty() {
        return Err("a selector is missing".to_string());
    }
    parts.push((comb, compound));
    list.push(Complex { parts });
    Ok(list)
}

fn read_attr(parser: &mut Parser<'_, '_>) -> Option<Simple> {
    let name = parser.expect_ident().ok()?.to_ascii_lowercase();
    let name = ["open", "aria-current"].into_iter().find(|n| *n == name)?;
    if parser.is_exhausted() {
        return Some(Simple::Attr(name, None));
    }
    parser.expect_delim('=').ok()?;
    let value = parser.expect_ident_or_string().ok()?.to_string();
    parser.expect_exhausted().ok()?;
    Some(Simple::Attr(name, Some(value)))
}

fn read_pseudo(
    parser: &mut Parser<'_, '_>,
    within: Within,
    depth: usize,
    compound: &mut Compound,
) -> Result<(), String> {
    let element = |name: &str| {
        ["before", "after"]
            .into_iter()
            .find(|e| name.eq_ignore_ascii_case(e))
    };
    let refused = |name: &str| format!("`:{name}` is not a pseudo-class or element of a design");
    let mut token = parser.next_including_whitespace_and_comments().cloned();
    let double = matches!(token, Ok(Token::Colon));
    if double {
        token = parser.next_including_whitespace_and_comments().cloned();
    }
    match token {
        Ok(Token::Ident(name)) => {
            if let Some(found) = element(&name) {
                if within != Within::Rule {
                    return Err("`::before` and `::after` can't stand inside `( )`".to_string());
                }
                compound.pseudo = Some(found);
                return Ok(());
            }
            let plain = PLAIN.into_iter().find(|p| name.eq_ignore_ascii_case(p));
            match plain {
                Some(plain) if !double => compound.simples.push(Simple::Pseudo(plain)),
                _ => return Err(refused(&name)),
            }
        }
        Ok(Token::Function(name)) if !double => {
            let name = name.to_ascii_lowercase();
            if depth >= DEPTH {
                return Err("`( )` are nested too deep".to_string());
            }
            let func = ["is", "not", "has"].into_iter().find(|f| *f == name);
            if let Some(func) = func {
                let inner = if func == "has" {
                    Within::Has
                } else {
                    Within::Is
                };
                let list = parser
                    .parse_nested_block(|p| {
                        Ok::<_, cssparser::ParseError<'_, ()>>(read_list(p, inner, depth + 1))
                    })
                    .map_err(|_| refused(&name))??;
                compound.simples.push(Simple::Func(func, list));
                return Ok(());
            }
            let Some(nth) = NTH.into_iter().find(|n| *n == name) else {
                return Err(refused(&name));
            };
            let argument = parser
                .parse_nested_block(|p| Ok::<_, cssparser::ParseError<'_, ()>>(read_nth(p)))
                .ok()
                .flatten()
                .ok_or_else(|| format!("`:{nth}()` takes `2`, `odd` or `2n+1`, without `of`"))?;
            compound.simples.push(Simple::Nth(nth, argument));
        }
        _ => return Err("a `:` has no name".to_string()),
    }
    Ok(())
}

fn read_nth(parser: &mut Parser<'_, '_>) -> Option<String> {
    let start = parser.position();
    while let Ok(token) = parser.next_including_whitespace_and_comments() {
        match token {
            Token::WhiteSpace(_) | Token::Number { .. } | Token::Delim('+' | '-') => {}
            Token::Dimension { unit, .. } if unit.to_ascii_lowercase().starts_with('n') => {}
            Token::Ident(name)
                if ["n", "-n", "odd", "even", "n-", "-n-"]
                    .iter()
                    .any(|w| name.eq_ignore_ascii_case(w)) => {}
            _ => return None,
        }
    }
    let text = parser.slice_from(start).trim();
    (!text.is_empty()).then(|| text.to_string())
}

/// Every name behind a `.` in a selector list, also inside `( )`.
pub(super) fn class_names(list: &str, found: &mut std::collections::BTreeSet<String>) {
    fn walk(
        parser: &mut Parser<'_, '_>,
        depth: usize,
        found: &mut std::collections::BTreeSet<String>,
    ) {
        let mut dot = false;
        while let Ok(token) = parser.next_including_whitespace_and_comments().cloned() {
            match token {
                Token::Ident(ref name) if dot => {
                    found.insert(name.to_string());
                }
                Token::Function(_) | Token::ParenthesisBlock if depth < DEPTH => {
                    let _ = parser.parse_nested_block(|p| {
                        walk(p, depth + 1, found);
                        Ok::<_, cssparser::ParseError<'_, ()>>(())
                    });
                }
                _ => {}
            }
            dot = matches!(token, Token::Delim('.'));
        }
    }
    let mut input = ParserInput::new(list);
    walk(&mut Parser::new(&mut input), 0, found);
}
