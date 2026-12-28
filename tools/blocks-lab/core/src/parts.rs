//! Own blocks. `ContactCard(person) = Card(...)` is written once and used like a piece of VAM.
//! A use is replaced by the block's text before VAM's check, so the check sees only known pieces.
use std::collections::{BTreeMap, BTreeSet};

use regex::Regex;
use serde_json::{json, Value};
use vam_page::{clean, CleanOptions, FileSource, ReadError};

use crate::app::{App, Part, Screen};
use crate::session::Session;

const USES_MAX: usize = 300;

/// Splits the text into strings, names and the rest. Joined again they are the same text.
fn tokens(src: &str) -> Vec<&str> {
    Regex::new(r#"(?s)"""(?:.*?)"""|"(?:\\.|[^"\\])*"|#[^\n]*|[A-Za-z_]\w*|\s+|."#).unwrap()
        .find_iter(src).map(|m| m.as_str()).collect()
}

/// The index after the bracket that closes the one at `open`.
fn closing(t: &[&str], open: usize) -> Result<usize, String> {
    let mut depth = 0i32;
    for (i, x) in t.iter().enumerate().skip(open) {
        match *x {
            "(" | "[" | "{" => depth += 1,
            ")" | "]" | "}" => { depth -= 1; if depth == 0 { return Ok(i + 1); } }
            _ => {}
        }
    }
    Err("a bracket is not closed".into())
}

fn arguments(t: &[&str]) -> Vec<String> {
    let (mut out, mut depth, mut cur) = (Vec::new(), 0i32, String::new());
    for x in t {
        match *x {
            "(" | "[" | "{" => depth += 1,
            ")" | "]" | "}" => depth -= 1,
            "," if depth == 0 => { out.push(std::mem::take(&mut cur).trim().to_string()); continue; }
            _ => {}
        }
        cur.push_str(x);
    }
    if !cur.trim().is_empty() { out.push(cur.trim().to_string()); }
    out
}

/// Takes the lines that define own blocks out of a file.
pub fn take_parts(src: &str, parts: &mut BTreeMap<String, Part>) -> Result<String, String> {
    let head = Regex::new(r"(?m)^([A-Z]\w*)\(([\w, ]*)\)\s*=\s*").unwrap();
    let mut rest = String::new();
    let mut at = 0;
    while let Some(c) = head.captures_at(src, at) {
        let m = c.get(0).unwrap();
        rest.push_str(&src[at..m.start()]);
        let t = tokens(&src[m.end()..]);
        let open = t.iter().position(|x| *x == "(").ok_or_else(|| format!("{}: a block is one piece, such as Card(...)", &c[1]))?;
        let body: String = t[..closing(&t, open).map_err(|e| format!("{}: {e}", &c[1]))?].concat();
        at = m.end() + body.len();
        let params = c[2].split(',').map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).collect();
        if parts.insert(c[1].into(), Part { params, body, html: false }).is_some() {
            return Err(format!("the block {} is written twice", &c[1]));
        }
    }
    rest.push_str(&src[at..]);
    Ok(rest)
}

/// Puts the given values in place of the block's own names, also inside `{...}` of a text.
fn with_values(body: &str, params: &[String], args: &[String]) -> String {
    let t = tokens(body);
    let mut out = String::new();
    for (i, x) in t.iter().enumerate() {
        let value = params.iter().position(|p| p == x).map(|k| &args[k]);
        let named = t.get(i + 1) == Some(&":") && !out.trim_end().ends_with('?');
        if let (Some(v), false, false) = (value, i > 0 && t[i - 1] == ".", named) {
            out.push_str(v);
        } else if x.starts_with('"') {
            let hole = Regex::new(r"\{([^{}]+)\}").unwrap();
            out.push_str(&hole.replace_all(x, |c: &regex::Captures| {
                match params.iter().position(|p| *p == c[1]) {
                    Some(k) if args[k].starts_with('"') => args[k].trim_matches('"').to_string(),
                    _ => format!("{{{}}}", with_values(&c[1], params, args)),
                }
            }));
        } else {
            out.push_str(x);
        }
    }
    out
}

pub struct Program {
    pub text: String,
}

struct Maker<'a> {
    app: &'a App,
    here: &'a Session,
    more: String,
    uses: usize,
}

impl Maker<'_> {
    fn expand(&mut self, src: &str) -> Result<String, String> {
        let t = tokens(src);
        let mut out = String::new();
        let mut i = 0;
        while i < t.len() {
            let name = t[i];
            let part = self.app.parts.get(name);
            let built_in = matches!(name, "Menu" | "Go" | "Back" | "Pages");
            if (part.is_none() && !built_in) || t.get(i + 1) != Some(&"(") {
                out.push_str(name);
                i += 1;
                continue;
            }
            let end = closing(&t, i + 1).map_err(|e| format!("{name}: {e}"))?;
            let args = arguments(&t[i + 2..end - 1]);
            i = end;
            self.uses += 1;
            if self.uses > USES_MAX {
                return Err(format!("{name}: more than {USES_MAX} uses. Does a block use itself?"));
            }
            let made = match part {
                None => self.built_in(name, &args)?,
                Some(p) if p.params.len() != args.len() => {
                    return Err(format!("{name} takes {} ({}), not {}", p.params.len(), p.params.join(", "), args.len()));
                }
                Some(p) if p.html => {
                    // Filled after drawing: a value of the row is written into the text, a list is looked up.
                    let vals: Vec<String> = args.iter().map(|a| if a.starts_with("item") { format!("{{{a}}}") } else { a.trim_matches('"').to_string() }).collect();
                    out.push_str(&format!("Text(\"\u{a7}{name}\u{a7}{}\u{a7}\")", vals.join("\u{a6}")));
                    continue;
                }
                Some(p) => with_values(&p.body, &p.params, &args),
            };
            let made = self.expand(&made)?;
            if built_in {
                out.push_str(&made);
            } else {
                // Its own statement, so the page knows the block's name.
                let id = format!("p{}_{}", self.uses, name.to_lowercase());
                self.more.push_str(&format!("{id} = {made}\n"));
                out.push_str(&id);
            }
        }
        Ok(out)
    }

    fn built_in(&self, name: &str, args: &[String]) -> Result<String, String> {
        Ok(match name {
            "Menu" => {
                let on = self.here.for_page()["context"].as_str().unwrap_or_default().to_string();
                let list = args.first().map(|a| a.trim_matches(|c| c == '[' || c == ']').to_string()).unwrap_or_default();
                let items: Vec<String> = list.split(',').map(str::trim).filter(|s| !s.is_empty()).map(|s| {
                    let label = s[..1].to_uppercase() + &s[1..].replace('_', " ");
                    format!("Button(\"{label}\", \"go_{s}\", quiet: true, class: \"{}\")", if s == on { "on" } else { "off" })
                }).collect();
                format!("Row([{}], class: \"menu\")", items.join(", "))
            }
            "Back" => "Button(\"Back\", \"back\", quiet: true, when: data.here.back, class: \"back\")".into(),
            "Go" => {
                let [label, screen, rest @ ..] = args else { return Err("Go(label, screen, id: ...)".into()) };
                if !self.app.screens.contains_key(screen) {
                    return Err(format!("Go: there is no screen named {screen}"));
                }
                let values = if rest.is_empty() { String::new() } else { format!(", values: {{{}}}", rest.join(", ")) };
                format!("Button({label}, \"go_{screen}\"{values}, quiet: true, class: \"go\")")
            }
            _ => {
                let of = args.first().and_then(|a| a.strip_prefix("data.")).ok_or("Pages(data.people)")?;
                let place = self.here.place();
                let keep: String = place.params.keys().filter(|k| *k != "page").map(|k| format!("{k}: data.here.{k}, ")).collect();
                let s = &place.screen;
                format!("Row([Button(\"Before\", \"go_{s}\", values: {{{keep}page: data.{of}_page.prev}}, quiet: true, when: data.{of}_page.page > 1), \
                         Text(\"Page {{data.{of}_page.page}} of {{data.{of}_page.last}}, {{data.{of}_page.total}} in all\", tone: \"muted\", size: \"small\"), \
                         Button(\"Next\", \"go_{s}\", values: {{{keep}page: data.{of}_page.next}}, quiet: true, when: data.{of}_page.page < data.{of}_page.last)], class: \"pages\")")
            }
        })
    }
}

/// The layout (`app.blocks`) with the open screen in the place of `screen`.
pub fn program(app: &App, screen: &Screen, here: &Session) -> Result<Program, String> {
    let mut m = Maker { app, here, more: String::new(), uses: 0 };
    let layout = m.expand(&app.layout).map_err(|e| format!("app.blocks: {e}"))?;
    let body = m.expand(&screen.text).map_err(|e| format!("screens/{}.blocks: {e}", screen.name))?;
    Ok(Program { text: format!("{layout}\n{body}\n{}", m.more) })
}

/// A screen loads the questions it uses and no others, so there is nothing to wire up.
pub fn questions_used(program: &str, app: &App) -> Result<BTreeSet<String>, String> {
    let mut out = BTreeSet::new();
    for c in Regex::new(r"\bdata\.(\w+)|\u{a7}data\.(\w+)").unwrap().captures_iter(program) {
        let name = c.get(1).or(c.get(2)).unwrap().as_str();
        let base = name.strip_suffix("_page").unwrap_or(name);
        if app.queries.contains_key(base) || app.actions.get(base).is_some_and(|a| a.read) {
            out.insert(base.to_string());
        } else if name != "here" {
            return Err(format!("data.{name}: there is no question named {name}. There is: {}", app.queries.keys().cloned().collect::<Vec<_>>().join(", ")));
        }
    }
    Ok(out)
}

struct One(String);
impl FileSource for One {
    fn read(&self, path: &str, _: usize) -> Result<Vec<u8>, ReadError> {
        if path == "index.html" { Ok(self.0.clone().into_bytes()) } else { Err(ReadError::Missing) }
    }
}

/// Fills the HTML blocks. What comes out goes through VAM's page check, like any HTML of an agent.
pub fn fill_html_parts(body: &str, app: &App, data: &Value) -> Result<String, String> {
    let hole = Regex::new(r#"<p[^>]*>\u{a7}(\w+)\u{a7}([^\u{a7}]*)\u{a7}</p>"#).unwrap();
    let mut failed = None;
    let out = hole.replace_all(body, |c: &regex::Captures| {
        let part = &app.parts[&c[1]];
        let mut ctx = serde_json::Map::new();
        for (p, a) in part.params.iter().zip(c[2].split('\u{a6}')) {
            let v = a.strip_prefix("data.").map(|path| path.split('.').fold(data.clone(), |v, k| v[k].clone()))
                .unwrap_or_else(|| json!(a.replace("&lt;", "<").replace("&gt;", ">").replace("&quot;", "\"").replace("&#39;", "'").replace("&amp;", "&")));
            ctx.insert(p.clone(), v);
        }
        let mut env = minijinja::Environment::new();
        env.set_auto_escape_callback(|_| minijinja::AutoEscape::Html);
        env.set_undefined_behavior(minijinja::UndefinedBehavior::Strict);
        let made = env.render_str(&part.body, Value::Object(ctx)).map_err(|e| format!("parts, {}: {e}", &c[1]))
            .and_then(|html| clean("index.html", &One(format!("<!doctype html><html lang=\"en\"><head><title>x</title></head><body>{html}</body></html>")), &CleanOptions::default())
                .map_err(|i| format!("parts, {}: {}", &c[1], serde_json::to_string(&i[0]).unwrap_or_default())));
        match made {
            Ok(page) => format!("<div class=\"{}\">{}</div>", c[1].to_lowercase(), page.body),
            Err(e) => { failed.get_or_insert(e); String::new() }
        }
    }).to_string();
    failed.map_or(Ok(out), Err)
}
