//! Reads an app folder.
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use regex::Regex;
use serde_json::{json, Map, Value};

/// A value that a screen, a question or an action takes: `id: integer`, `q: text = ""`.
#[derive(Debug, Clone)]
pub struct Param {
    pub name: String,
    pub kind: String,
    pub default: Option<Value>,
}

pub struct Screen {
    pub name: String,
    pub params: Vec<Param>,
    pub text: String,
}

/// An own block: `ContactCard(person) = Card(...)`, or a file of HTML with holes.
pub struct Part {
    pub params: Vec<String>,
    pub body: String,
    pub html: bool,
}

#[derive(Clone, Copy, PartialEq)]
pub enum Gives {
    One,
    Many,
    Pages(usize),
}

pub struct Query {
    pub name: String,
    pub sql: String,
    pub gives: Gives,
}

pub struct Action {
    pub params: Vec<Param>,
    pub body: String,
    /// JavaScript in `logic/`, else SQL in `actions/`.
    pub js: bool,
    pub ask: bool,
    /// `:read`: gives data to a screen and is no button.
    pub read: bool,
    pub message: String,
}

pub struct App {
    pub dir: PathBuf,
    pub layout: String,
    pub menu: Vec<String>,
    pub screens: BTreeMap<String, Screen>,
    pub parts: BTreeMap<String, Part>,
    pub queries: BTreeMap<String, Query>,
    pub actions: BTreeMap<String, Action>,
    /// `logic/lib.js`: functions that every logic file may use.
    pub lib: String,
}

fn files(dir: &Path, ends: &str) -> Vec<PathBuf> {
    let mut v: Vec<PathBuf> = fs::read_dir(dir).into_iter().flatten().flatten()
        .map(|e| e.path()).filter(|p| p.to_string_lossy().ends_with(ends)).collect();
    v.sort();
    v
}

/// `queries.sql` for a small app, the files of `queries/` for a large one, or both.
fn either(dir: &Path, name: &str) -> Vec<PathBuf> {
    let one = dir.join(format!("{name}.sql"));
    one.exists().then_some(one).into_iter().chain(files(&dir.join(name), ".sql")).collect()
}

fn text(p: &Path) -> Result<String, String> {
    fs::read_to_string(p).map_err(|e| format!("{}: {e}", p.display()))
}

pub fn params(src: &str) -> Result<Vec<Param>, String> {
    let one = Regex::new(r#"^(\w+)\s*:\s*(text|integer|number|date)\s*(?:=\s*(.+))?$"#).unwrap();
    src.split(',').map(str::trim).filter(|s| !s.is_empty()).map(|s| {
        let c = one.captures(s).ok_or_else(|| format!("'{s}': write name: text, integer, number or date, then = and a default if it has one"))?;
        let default = c.get(3).map(|d| serde_json::from_str(d.as_str()).map_err(|_| format!("'{s}': the default is not a value"))).transpose()?;
        Ok(Param { name: c[1].into(), kind: c[2].into(), default })
    }).collect()
}

pub fn typed(params: &[Param], values: &Map<String, Value>, of: &str) -> Result<Map<String, Value>, String> {
    let mut out = Map::new();
    for p in params {
        let v = match values.get(&p.name).filter(|v| !v.is_null()).or(p.default.as_ref()) {
            Some(v) => v.clone(),
            None => return Err(format!("{of} needs {}", p.name)),
        };
        let s = v.as_str().map_or_else(|| v.to_string(), str::to_string);
        out.insert(p.name.clone(), match p.kind.as_str() {
            "integer" => json!(s.parse::<f64>().ok().filter(|n| n.fract() == 0.0).ok_or_else(|| format!("{of}: {} must be a whole number", p.name))? as i64),
            "number" => json!(s.parse::<f64>().map_err(|_| format!("{of}: {} must be a number", p.name))?),
            _ => json!(s),
        });
    }
    Ok(out)
}

/// `-- name: people :page 50` and the SQL under it, the way sqlc files are written.
fn named(src: &str, file: &str) -> Result<Vec<(String, String, String)>, String> {
    let head = Regex::new(r"(?m)^(?:--|//) name:\s*(\w+)(.*)$").unwrap();
    let heads: Vec<_> = head.captures_iter(src).collect();
    if heads.is_empty() {
        return Err(format!("{file}: start each one with '-- name: the_name' (in JavaScript '// name: the_name')"));
    }
    Ok(heads.iter().enumerate().map(|(i, c)| {
        let end = heads.get(i + 1).map_or(src.len(), |n| n.get(0).unwrap().start());
        (c[1].to_string(), c[2].trim().to_string(), src[c.get(0).unwrap().end()..end].trim().to_string())
    }).collect())
}

impl App {
    pub fn read(dir: &Path) -> Result<App, String> {
        let mut layout = text(&dir.join("app.blocks"))?;
        let mut parts = BTreeMap::new();
        let mut screens = BTreeMap::new();
        let route = Regex::new(r"(?m)^route\s+(\w+)\((.*)\)\s*$").unwrap();
        for f in files(&dir.join("screens"), ".blocks") {
            let src = crate::parts::take_parts(&text(&f)?, &mut parts)?;
            let stem = f.file_stem().unwrap().to_string_lossy().to_string();
            let c = route.captures(&src).ok_or_else(|| format!("screens/{stem}.blocks: the first line is 'route {stem}()'"))?;
            if c[1] != stem {
                return Err(format!("screens/{stem}.blocks: its route is named {}. Use the name of the file", &c[1]));
            }
            let s = Screen { name: stem.clone(), params: params(&c[2])?, text: route.replace(&src, "").to_string() };
            screens.insert(stem, s);
        }
        for f in files(&dir.join("parts"), ".blocks") {
            crate::parts::take_parts(&text(&f)?, &mut parts)?;
        }
        let html_head = Regex::new(r"^<!--\s*(\w+)\(([\w, ]*)\)\s*-->").unwrap();
        for f in files(&dir.join("parts"), ".html") {
            let src = text(&f)?;
            let c = html_head.captures(&src).ok_or_else(|| format!("{}: the first line is <!-- Name(values) -->", f.display()))?;
            parts.insert(c[1].into(), Part {
                params: c[2].split(',').map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).collect(),
                body: src[c.get(0).unwrap().end()..].trim().into(), html: true,
            });
        }
        layout = crate::parts::take_parts(&layout, &mut parts)?;
        let menu_at = Regex::new(r"Menu\(\[([\w\s,]*)\]\)").unwrap();
        if screens.is_empty() {
            // A small app: `app.blocks` is the whole page.
            screens.insert("home".into(), Screen { name: "home".into(), params: vec![], text: String::new() });
        }
        let menu: Vec<String> = match menu_at.captures(&layout) {
            Some(c) => c[1].split(',').map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).collect(),
            None if screens.len() == 1 => screens.keys().cloned().collect(),
            None => return Err("app.blocks: with several screens it needs Menu([first_screen, ...])".into()),
        };
        for m in &menu {
            let s: &Screen = screens.get(m).ok_or_else(|| format!("app.blocks: the menu names {m}, but there is no screens/{m}.blocks"))?;
            if let Some(p) = s.params.iter().find(|p| p.default.is_none()) {
                return Err(format!("screens/{m}.blocks is in the menu, so {} needs a default", p.name));
            }
        }
        if menu.is_empty() {
            return Err("app.blocks: the menu is empty".into());
        }
        let mut queries = BTreeMap::new();
        for f in either(dir, "queries") {
            for (name, how, sql) in named(&text(&f)?, &f.display().to_string())? {
                let gives = match how.split_whitespace().collect::<Vec<_>>()[..] {
                    [":one"] => Gives::One,
                    [":many"] => Gives::Many,
                    [":page", n] => Gives::Pages(n.parse().ok().filter(|n| (1..=200).contains(n)).ok_or("a page is 1 to 200 rows")?),
                    _ => return Err(format!("question {name}: say :one, :many or :page 50")),
                };
                queries.insert(name.clone(), Query { name, sql, gives });
            }
        }
        let mut actions = BTreeMap::new();
        let how = Regex::new(r#"^\((.*?)\)\s*(:ask|:read)?\s*(?:"(.*)")?$"#).unwrap();
        let sql_files = either(dir, "actions").into_iter().map(|f| (f, false));
        for (f, js) in sql_files.chain(files(&dir.join("logic"), ".js").into_iter().map(|f| (f, true))) {
            if f.ends_with("logic/lib.js") {
                continue;
            }
            for (name, h, body) in named(&text(&f)?, &f.display().to_string())? {
                let c = how.captures(&h).ok_or_else(|| format!("action {name}: write (id: integer) \"Message\""))?;
                if name == "back" || name.starts_with("go_") {
                    return Err(format!("action {name}: 'back' and names that start with go_ are for moving"));
                }
                actions.insert(name, Action {
                    params: params(&c[1])?, body, js, ask: c.get(2).is_some_and(|m| m.as_str() == ":ask"),
                    read: c.get(2).is_some_and(|m| m.as_str() == ":read"),
                    message: c.get(3).map_or("Saved", |m| m.as_str()).into(),
                });
            }
        }
        if let Some((name, _)) = actions.iter().find(|(n, a)| a.read && (!a.js || queries.contains_key(*n))) {
            return Err(format!("{name}: :read is for logic/, and its name may not be a question's name"));
        }
        let lib = fs::read_to_string(dir.join("logic/lib.js")).unwrap_or_default();
        Ok(App { dir: dir.into(), layout, menu, screens, parts, queries, actions, lib })
    }

    /// The `page.json` that VAM's checker reads today, made from the folder.
    pub fn manifest(&self) -> Value {
        let input = |ps: &[Param]| -> Value {
            Value::Object(ps.iter().map(|p| {
                let kind = if p.kind == "text" { "string" } else { &p.kind };
                (p.name.clone(), json!({ "type": kind, "required": p.default.is_none() }))
            }).collect())
        };
        let mut actions = Map::new();
        actions.insert("back".into(), json!({ "description": "Goes back", "askFirst": false, "input": {} }));
        for s in self.screens.values() {
            actions.insert(format!("go_{}", s.name), json!({ "description": format!("Opens {}", s.name), "askFirst": false, "input": input(&s.params) }));
        }
        for (name, a) in self.actions.iter().filter(|(_, a)| !a.read) {
            actions.insert(name.clone(), json!({ "description": name, "askFirst": a.ask, "input": input(&a.params) }));
        }
        json!({ "v": 1, "format": "blocks/1", "page": "page.blocks", "handler": { "command": ["core"] },
                "snapshot": "data/snapshot.json", "dataFolder": "data", "actions": actions })
    }
}
