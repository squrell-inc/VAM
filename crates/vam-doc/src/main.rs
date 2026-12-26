//! `vam-doc card <file>`, `vam-doc pages <file> <range>`, `vam-doc sheet <file> <sheet> [range]`
//! print the same text `read_file` returns, without the cache (RA-R16).
//! `vam-doc export <kind>` is the runtime's hand-off: document bytes on stdin, one JSON value
//! on stdout. `vam-doc image` is `view_page`'s hand-off for pictures (RA-R20, R21): image bytes
//! on stdin, one `ImageExport` JSON value on stdout. `vam-doc app-page` is `try_app`'s hand-off
//! (agent-apps UA-R51): one `AppPageRequest` on stdin, one `AppPageExport` on stdout.

use std::io::{Read, Write};
use std::process::ExitCode;

use vam_doc::render::{self, Selector};
use vam_doc::{codec, parse, DocError, Export, ImageExport, Kind, MAX_DOC_BYTES};

const USAGE: &str = "usage: vam-doc card <file>\n       vam-doc pages <file> <range>\n       vam-doc sheet <file> <sheet> [range]";

fn read_capped(mut r: impl Read) -> std::io::Result<Vec<u8>> {
    let mut buf = Vec::new();
    r.by_ref().take(MAX_DOC_BYTES + 1).read_to_end(&mut buf)?;
    Ok(buf)
}

fn run_cli(path: &str, sel: Selector) -> Result<String, DocError> {
    let f = std::fs::File::open(path)
        .map_err(|e| DocError::ParseFailed(format!("the file could not be opened ({e})")))?;
    let bytes = read_capped(f)
        .map_err(|e| DocError::ParseFailed(format!("the file could not be read ({e})")))?;
    if bytes.len() as u64 > MAX_DOC_BYTES {
        return Err(DocError::TooLarge("the file is over 100 MiB".to_string()));
    }
    let kind = Kind::sniff(&bytes, path).ok_or_else(|| {
        DocError::UnsupportedType(
            "vam-doc reads PDF, DOCX, PPTX, XLSX, XLS and ODS files".to_string(),
        )
    })?;
    let doc = parse::parse(&bytes, kind)?;
    render::render(path, &doc, &sel)
}

fn export(kind: &str) -> ExitCode {
    let result = match Kind::parse_name(kind) {
        None => Export::Error(DocError::UnsupportedType(format!("unknown kind {kind}"))),
        Some(kind) => match read_capped(std::io::stdin().lock()) {
            Err(e) => Export::Error(DocError::ParseFailed(format!(
                "stdin could not be read ({e})"
            ))),
            Ok(bytes) => match parse::parse(&bytes, kind) {
                Ok(doc) => Export::Ok(doc),
                Err(e) => Export::Error(e),
            },
        },
    };
    let mut out = std::io::stdout().lock();
    match serde_json::to_writer(&mut out, &result) {
        Ok(()) => {
            let _ = out.flush();
            ExitCode::SUCCESS
        }
        Err(_) => ExitCode::from(3),
    }
}

/// `vam-doc image`: decode, scale and encode the picture on stdin.
fn image() -> ExitCode {
    let mut buf = Vec::new();
    let read = std::io::stdin()
        .lock()
        .take(vam_doc::MAX_IMAGE_FILE_BYTES + 1)
        .read_to_end(&mut buf);
    let result = match read {
        Err(e) => Err(DocError::RenderFailed(format!(
            "stdin could not be read ({e})"
        ))),
        Ok(_) if buf.len() as u64 > vam_doc::MAX_IMAGE_FILE_BYTES => Err(DocError::RenderFailed(
            "the image is over 20 MiB".to_string(),
        )),
        Ok(_) => codec::decode(&buf).and_then(codec::to_part),
    };
    let export = match result {
        Ok(part) => ImageExport::Ok(part),
        Err(e) => ImageExport::Error(e),
    };
    let mut out = std::io::stdout().lock();
    match serde_json::to_writer(&mut out, &export) {
        Ok(()) => {
            let _ = out.flush();
            ExitCode::SUCCESS
        }
        Err(_) => ExitCode::from(3),
    }
}

/// `vam-doc app-page`: check and draw an app page, on a thread with the stack a page check needs.
fn app_page() -> ExitCode {
    use vam_doc::app_page::{draw, AppPageRequest, STACK_BYTES};
    let Ok(req) = serde_json::from_reader::<_, AppPageRequest>(std::io::stdin().lock()) else {
        eprintln!("vam-doc app-page: stdin is not a request");
        return ExitCode::from(2);
    };
    let drawn = std::thread::Builder::new()
        .stack_size(STACK_BYTES)
        .spawn(move || draw(&req))
        .map(std::thread::JoinHandle::join);
    let Ok(Ok(export)) = drawn else {
        return ExitCode::from(4);
    };
    let mut out = std::io::stdout().lock();
    match serde_json::to_writer(&mut out, &export) {
        Ok(()) => {
            let _ = out.flush();
            ExitCode::SUCCESS
        }
        Err(_) => ExitCode::from(3),
    }
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let (path, sel) = match args
        .iter()
        .map(String::as_str)
        .collect::<Vec<_>>()
        .as_slice()
    {
        ["export", kind] => return export(kind),
        ["image"] => return image(),
        ["app-page"] => return app_page(),
        ["card", path] => (path.to_string(), Selector::Card),
        ["pages", path, range] => (path.to_string(), Selector::Pages(range.to_string())),
        ["sheet", path, sheet] => (
            path.to_string(),
            Selector::Sheet {
                name: sheet.to_string(),
                range: None,
            },
        ),
        ["sheet", path, sheet, range] => (
            path.to_string(),
            Selector::Sheet {
                name: sheet.to_string(),
                range: Some(range.to_string()),
            },
        ),
        _ => {
            eprintln!("{USAGE}");
            return ExitCode::from(2);
        }
    };
    match run_cli(&path, sel) {
        Ok(text) => {
            let mut out = std::io::stdout().lock();
            let _ = out.write_all(text.as_bytes());
            if !text.ends_with('\n') {
                let _ = out.write_all(b"\n");
            }
            ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("{}", e.for_path(&path));
            ExitCode::FAILURE
        }
    }
}
