//! The design: `design/app.css` and the files it imports. Everything is a class:
//! a name in Blocks (`.people_table`), a column (`.name`), an own block (`.contactcard`), a `class:`
//! (`.hot`) and a piece of VAM (`.Table`, `.Stat-value`). A class that nothing has is refused.
use std::collections::BTreeSet;
use std::fs;
use std::path::Path;

use regex::{Captures, Regex};

use crate::app::App;

/// Turns the marks of the drawing into classes.
pub fn classes(body: &str) -> String {
    let own = Regex::new(r#"<(\w+)([^>]*?) data-name="([^"]*)"([^>]*)>"#).unwrap();
    let numbered = Regex::new(r"\bp\d+_").unwrap();
    let add = |tag: &str, attrs: String, names: &str| {
        let names = numbered.replace_all(names, "");
        if attrs.contains(" class=\"") {
            format!("<{tag}{}>", attrs.replacen(" class=\"", &format!(" class=\"{names} "), 1))
        } else {
            format!("<{tag} class=\"{names}\"{attrs}>")
        }
    };
    let s = own.replace_all(body, |c: &Captures| add(&c[1], format!("{}{}", &c[2], &c[4]), &c[3]));
    Regex::new(r#"<(td) data-col="([^"]*)"([^>]*)>"#).unwrap()
        .replace_all(&s, |c: &Captures| add(&c[1], c[3].to_string(), &c[2])).to_string()
}

fn joined(dir: &Path, file: &str, seen: &mut BTreeSet<String>) -> Result<String, String> {
    if !seen.insert(file.to_string()) {
        return Ok(String::new());
    }
    if file.contains("..") || file.starts_with('/') || !file.ends_with(".css") {
        return Err(format!("design/{file}: import only a .css file of the design folder"));
    }
    let src = fs::read_to_string(dir.join(file)).map_err(|e| format!("design/{file}: {e}"))?;
    let src = Regex::new(r"(?s)/\*.*?\*/").unwrap().replace_all(&src, "").to_string();
    let import = Regex::new(r#"@import\s+["'](?:\./)?([^"']+)["']\s*;"#).unwrap();
    let mut out = String::new();
    let mut at = 0;
    for c in import.captures_iter(&src) {
        out.push_str(&src[at..c.get(0).unwrap().start()]);
        out.push_str(&joined(dir, &c[1], seen)?);
        at = c.get(0).unwrap().end();
    }
    out.push_str(&src[at..]);
    Ok(out)
}

/// Every class a design may use.
fn known(app: &App) -> BTreeSet<String> {
    let mut all: BTreeSet<String> = ["menu", "on", "off", "back", "go", "pages", "fx-rise", "fx-draw", "fx-lift"].map(String::from).into();
    let name = Regex::new(r"(?m)^(\w+)\s*=").unwrap();
    let col = Regex::new(r#"Col\("([^"]+)""#).unwrap();
    let class = Regex::new(r#"class:\s*"([^"]*)""#).unwrap();
    let html = Regex::new(r#"class="([^"]*)""#).unwrap();
    let mut texts: Vec<&str> = vec![&app.layout];
    texts.extend(app.screens.values().map(|s| s.text.as_str()));
    for (n, p) in &app.parts {
        all.insert(n.to_lowercase());
        texts.push(&p.body);
        if p.html {
            all.extend(html.captures_iter(&p.body).flat_map(|c| c[1].split_whitespace().map(String::from).collect::<Vec<_>>()));
        }
    }
    for t in texts {
        all.extend(name.captures_iter(t).map(|c| c[1].to_string()));
        all.extend(col.captures_iter(t).map(|c| {
            c[1].split(|x: char| !x.is_alphanumeric()).filter(|w| !w.is_empty()).map(str::to_lowercase).collect::<Vec<_>>().join("-")
        }));
        all.extend(class.captures_iter(t).flat_map(|c| c[1].split_whitespace().map(String::from).collect::<Vec<_>>()));
    }
    all
}

pub fn css(app: &App) -> Result<String, String> {
    let dir = app.dir.join("design");
    if !dir.join("app.css").exists() {
        return Ok(String::new());
    }
    let src = joined(&dir, "app.css", &mut BTreeSet::new())?;
    let known = known(app);
    let selector = Regex::new(r"([^{};]+)\{").unwrap();
    let one = Regex::new(r"\.([A-Za-z_][\w-]*)").unwrap();
    let mut bad = None;
    let out = selector.replace_all(&src, |c: &Captures| {
        if c[1].trim_start().starts_with('@') {
            return c[0].to_string();
        }
        one.replace_all(&c[0], |k: &Captures| {
            let n = &k[1];
            if n.starts_with(|x: char| x.is_uppercase()) {
                return match n.split_once('-') {
                    None => format!("[data-block={n}]"),
                    Some((p, inner)) => format!(".vam-b-{}-{inner}", p.to_lowercase()),
                };
            }
            // `class: "stage-{item.stage}"` is known by its start.
            if !known.iter().any(|x| x == n || x.split_once('{').is_some_and(|(start, _)| !start.is_empty() && n.starts_with(start))) {
                let close = known.iter().find(|x| x.starts_with(&n[..n.len().min(3)])).map(|x| format!(". Did you mean .{x}?")).unwrap_or_default();
                bad.get_or_insert(format!("design: no piece has the class .{n}{close}"));
            }
            k[0].to_string()
        }).to_string()
    }).to_string();
    // `:opening` is the moment a screen opens. A redraw after a press must not play it again.
    let out = out.replace(":opening", ":root[data-vam-launch]");
    bad.map_or(Ok(out), Err)
}
