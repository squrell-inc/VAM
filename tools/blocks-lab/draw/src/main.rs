//! One JSON request on stdin, one JSON answer on stdout.
//! `{"program", "manifest", "data"}` draws Blocks as VAM does when an app opens;
//! `{"html"}` puts a finished HTML page through VAM's page check.
use std::io::Read;

use serde_json::{json, Value};
use vam_page::{clean, CleanOptions, FileSource, ReadError};
use vam_spec::blocks::{check_app_page, draw_app_page, Theme};

struct Only(Option<String>);

impl FileSource for Only {
    fn read(&self, path: &str, max_bytes: usize) -> Result<Vec<u8>, ReadError> {
        match &self.0 {
            Some(html) if path == "index.html" && html.len() > max_bytes => {
                Err(ReadError::TooLarge { bytes: html.len() as u64 })
            }
            Some(html) if path == "index.html" => Ok(html.clone().into_bytes()),
            _ => Err(ReadError::Missing),
        }
    }
}

fn answer(req: &Value) -> Value {
    if let Some(html) = req["html"].as_str() {
        return match clean("index.html", &Only(Some(html.into())), &CleanOptions::default()) {
            Ok(page) => json!({ "page": page }),
            Err(issues) => json!({ "error": issues.iter()
                .map(|i| serde_json::to_string(i).unwrap_or_default()).collect::<Vec<_>>().join("\n") }),
        };
    }
    let program = req["program"].as_str().unwrap_or_default();
    let data = req.get("data");
    let drawn = check_app_page(program, &req["manifest"], data, &Only(None))
        .and_then(|checked| draw_app_page(&checked, data, &Theme::default(), &Only(None), None));
    match drawn {
        Ok(page) => json!({ "page": page }),
        Err(text) => json!({ "error": text }),
    }
}

fn main() {
    // The check needs a deep stack, as in vamd.
    let out = std::thread::Builder::new()
        .stack_size(8 * 1024 * 1024)
        .spawn(|| {
            let mut text = String::new();
            std::io::stdin().read_to_string(&mut text).expect("stdin");
            answer(&serde_json::from_str(&text).expect("a JSON request"))
        })
        .expect("a thread")
        .join()
        .unwrap_or_else(|_| json!({ "error": "the drawing stopped" }));
    println!("{out}");
}
