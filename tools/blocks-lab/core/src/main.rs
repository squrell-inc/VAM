//! The trial core of a many-screen app. One JSON request on stdin, one JSON answer on stdout:
//! `{"app": folder, "db": file, "session": {...}, "event": {...}}` gives `{"page", "session", "message"}`.
//! Events: `{"type": "open"}`, `{"type": "press", "name", "values"}` (`go_<screen>` and `back` move).
//!
//! | File | What it does |
//! |---|---|
//! | `session.rs` | Where the person is: one trail of places for each menu entry |
//! | `app.rs` | Reads the folder: screens, parts, questions, actions |
//! | `parts.rs` | Puts own blocks and the built-in moves (`Menu`, `Go`, `Back`, `Pages`) into a program |
//! | `store.rs` | The app's database: tables, allowed moves, questions, actions |
//! | `logic.rs` | Runs an action written in JavaScript, in a small locked engine |
//! | `design.rs` | Joins the CSS files and checks every class name |
mod app;
mod design;
mod logic;
mod parts;
mod session;
mod store;

use std::io::Read;
use std::path::Path;

use serde_json::{json, Map, Value};
use vam_page::{FileSource, ReadError};
use vam_spec::blocks::{check_app_page, draw_app_page, Theme};

struct NoFiles;
impl FileSource for NoFiles {
    fn read(&self, _: &str, _: usize) -> Result<Vec<u8>, ReadError> {
        Err(ReadError::Missing)
    }
}

fn run(req: &Value) -> Result<Value, String> {
    let app = app::App::read(Path::new(req["app"].as_str().ok_or("no app")?))?;
    let db = store::Store::open(req["db"].as_str().ok_or("no db")?, &app)?;
    let mut here = session::Session::from_json(&req["session"], &app);
    let event = &req["event"];
    let mut message = Value::Null;
    if event["type"] == "press" {
        let name = event["name"].as_str().unwrap_or_default();
        let empty = Map::new();
        let values = event["values"].as_object().unwrap_or(&empty);
        if name == "back" {
            here.back();
        } else if let Some(screen) = name.strip_prefix("go_") {
            here.go(screen, values, &app)?;
        } else {
            let (said, go) = db.act(&app, name, values, event["by"].as_str().unwrap_or("person"))?;
            message = json!(said);
            if let Some(screen) = go["screen"].as_str() {
                here.go(screen, go["values"].as_object().unwrap_or(&empty), &app)?;
            }
        }
    }
    let place = here.place().clone();
    let screen = &app.screens[&place.screen];
    let program = parts::program(&app, screen, &here)?;
    let mut data = Map::new();
    data.insert("here".into(), here.for_page());
    for name in parts::questions_used(&program.text, &app)? {
        match app.queries.get(&name) {
            Some(q) => db.ask(q, &place, &mut data)?,
            None => {
                data.insert(name.clone(), db.work_out(&app, &name, &place)?);
            }
        }
    }
    let data = Value::Object(data);
    let manifest = app.manifest();
    let checked = check_app_page(&program.text, &manifest, Some(&data), &NoFiles)
        .map_err(|e| e.lines().filter(|l| !l.starts_with("warning")).collect::<Vec<_>>().join("\n"))
        .map_err(|e| format!("{e}\n(screen {}, after the parts were put in)", place.screen))?;
    let mut page = serde_json::to_value(draw_app_page(&checked, Some(&data), &Theme::default(), &NoFiles, None)?)
        .map_err(|e| e.to_string())?;
    let body = design::classes(page["body"].as_str().unwrap_or_default());
    let body = parts::fill_html_parts(&body, &app, &data)?;
    page["body"] = json!(body);
    let css = design::css(&app)?;
    page["css"] = json!(format!("{}\n/* own */\n{css}", page["css"].as_str().unwrap_or_default()));
    Ok(json!({ "page": page, "session": here.to_json(), "message": message, "at": place.address(), "data": data }))
}

fn main() {
    // The Blocks check needs a deep stack, as in vamd.
    let out = std::thread::Builder::new()
        .stack_size(8 * 1024 * 1024)
        .spawn(|| {
            let mut text = String::new();
            std::io::stdin().read_to_string(&mut text).expect("stdin");
            let req = serde_json::from_str(&text).expect("a JSON request");
            run(&req).unwrap_or_else(|e| json!({ "error": e }))
        })
        .expect("a thread")
        .join()
        .unwrap_or_else(|_| json!({ "error": "the core stopped" }));
    println!("{out}");
}
