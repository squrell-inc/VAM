//! `vam-doc app-page`: checks an app page and draws it, for `try_app` (agent-apps UA-R51).
//!
//! The runtime hands over the program, `page.json` and the data as one JSON value on stdin, with
//! the path of the copy and the names of the files a publish would pin. The answer is one JSON
//! value on stdout. The check and the drawing are the ones a page open uses
//! (`vam_spec::blocks::{check_app_page, draw_app_page}`); the runtime never runs them itself.

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};
use serde_json::Value;

/// What the runtime asks to have drawn.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AppPageRequest {
    /// The app's copy, an absolute path.
    pub dir: String,
    /// The files a publish would pin, relative to `dir`. Nothing else is read.
    pub files: Vec<String>,
    /// The Blocks program.
    pub program: String,
    /// `page.json`, already checked by the caller.
    pub manifest: Value,
    /// The data the page shows; `None` is the empty state.
    pub data: Option<Value>,
    /// For an app made of files (full-apps FA-R92). Then `dir`, `files` and `program` are empty.
    #[serde(default)]
    pub app: Option<SmallPage>,
}

/// The files of an app made of files, by name inside its folder. The child reads them with the
/// shared reader again; the columns are in `manifest.schema`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SmallPage {
    pub files: BTreeMap<String, String>,
    /// The data of the core's check, which HTML parts are also tried with.
    #[serde(default)]
    pub tried: Vec<serde_json::Map<String, serde_json::Value>>,
    /// The place to draw, already checked against `page.json` (full-apps FA-R394). `None` is the
    /// first screen, or the whole app when it has no screens.
    #[serde(default)]
    pub at: Option<Value>,
}

/// A move of a drawn screen: the screen it leads to, with the values it sends as text.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Move {
    pub screen: String,
    #[serde(default)]
    pub values: BTreeMap<String, String>,
    #[serde(default)]
    pub menu: bool,
    /// A form with fields to fill: a search.
    #[serde(default)]
    pub fields: bool,
}

/// Whether the page opens.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum AppPageExport {
    Ok,
    /// An app made of files that opens: the names that its drawn screen can send (FA-R394), its
    /// moves, and which screens lead to which (FA-R392, FA-R393).
    Shown {
        actions: Vec<String>,
        #[serde(default)]
        moves: Vec<Move>,
        #[serde(default)]
        links: BTreeMap<String, BTreeSet<String>>,
        /// Something the agent should know (FA-R267).
        #[serde(default)]
        warning: Option<String>,
    },
    /// The fault's text, as a page open words it.
    Fault(String),
}

#[cfg(feature = "app-page")]
pub use draw::{draw, STACK_BYTES};

#[cfg(feature = "app-page")]
mod draw {
    use std::collections::HashSet;
    use std::io::Read;
    use std::path::{Path, PathBuf};

    use vam_page::{FileSource, ReadError};
    use vam_spec::blocks::design::Shown;
    use vam_spec::blocks::{check_app_page, draw_app_page, with_here, Theme};
    use vam_spec::{app_files, app_place, small_app};

    use super::{AppPageExport, AppPageRequest, Move};

    /// The stack the check needs, the same as `vamd`'s page check thread: the page may nest deeply.
    pub const STACK_BYTES: usize = 8 * 1024 * 1024;

    /// The copy's pinned files, by their exact names. Never through a link: a press can plant one.
    struct Pinned {
        dir: PathBuf,
        names: HashSet<String>,
    }

    impl FileSource for Pinned {
        fn read(&self, path: &str, max_bytes: usize) -> Result<Vec<u8>, ReadError> {
            if !self.names.contains(path) {
                return Err(ReadError::Missing);
            }
            let mut full = self.dir.clone();
            let parts: Vec<&str> = path.split('/').collect();
            for (i, part) in parts.iter().enumerate() {
                if matches!(*part, "" | "." | "..") {
                    return Err(ReadError::Missing);
                }
                full.push(part);
                let kind = std::fs::symlink_metadata(&full)
                    .map_err(|_| ReadError::Missing)?
                    .file_type();
                let last = i + 1 == parts.len();
                if (last && !kind.is_file()) || (!last && !kind.is_dir()) {
                    return Err(ReadError::Missing);
                }
            }
            read_capped(&full, max_bytes)
        }
    }

    fn read_capped(path: &Path, max_bytes: usize) -> Result<Vec<u8>, ReadError> {
        let file = std::fs::File::open(path).map_err(|_| ReadError::Missing)?;
        let bytes = file.metadata().map_err(|_| ReadError::Missing)?.len();
        if bytes > max_bytes as u64 {
            return Err(ReadError::TooLarge { bytes });
        }
        let mut out = Vec::with_capacity(bytes as usize);
        file.take(max_bytes as u64)
            .read_to_end(&mut out)
            .map_err(|_| ReadError::Missing)?;
        Ok(out)
    }

    /// Checks the page and draws it once. The drawing itself is thrown away.
    pub fn draw(req: &AppPageRequest) -> AppPageExport {
        if let Some(app) = &req.app {
            return draw_small(app, req);
        }
        let files = Pinned {
            dir: PathBuf::from(&req.dir),
            names: req.files.iter().cloned().collect(),
        };
        let data = req.data.as_ref();
        let drawn = check_app_page(&req.program, &req.manifest, data, &files, &Shown::default())
            .and_then(|checked| draw_app_page(&checked, data, &Theme::default(), &files, None));
        match drawn {
            Ok(_) => AppPageExport::Ok,
            Err(text) => AppPageExport::Fault(text),
        }
    }

    fn moves(body: &str) -> Vec<Move> {
        let moves = vam_page::moves(body).into_iter();
        moves
            .map(|m| Move {
                screen: m.screen,
                values: m.values.into_iter().collect(),
                menu: m.menu,
                fields: m.fields,
            })
            .collect()
    }

    /// The same for an app made of files, with the words of a publish: one fault per line.
    fn draw_small(app: &super::SmallPage, req: &AppPageRequest) -> AppPageExport {
        let files = &app.files;
        let empty = serde_json::Value::Object(Default::default());
        let data = req.data.as_ref().unwrap_or(&empty);
        // An app with screens is drawn at a place, the first screen without one (FA-R256).
        let sent = app
            .at
            .clone()
            .and_then(|at| serde_json::from_value(at).ok());
        let at = sent.or_else(|| app_place::first(&req.manifest));
        let here = at.map(|at| with_here(data, &at));
        let data = here.as_ref().unwrap_or(data);
        let drawn = app_files::read(files).and_then(|read| {
            let checked = small_app::page_faults_tried(files, &read, &req.manifest, &app.tried)?;
            let page = small_app::drawn_here(files, &read, &req.manifest, &checked, data)?;
            let links = small_app::screen_links(files, &read);
            Ok((page, links, small_app::look_line(&checked)))
        });
        match drawn {
            Ok((page, links, warning)) => AppPageExport::Shown {
                moves: moves(&page.body),
                actions: page.actions,
                links,
                warning,
            },
            Err(faults) => {
                let lines: Vec<String> = faults.iter().map(ToString::to_string).collect();
                AppPageExport::Fault(lines.join("\n"))
            }
        }
    }
}

#[cfg(all(test, feature = "app-page"))]
mod small_tests;

#[cfg(all(test, feature = "app-page"))]
mod tests {
    use super::*;
    use serde_json::json;

    const PNG: &[u8] = &[
        0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a, 0, 0, 0, 0x0d, b'I', b'H', b'D', b'R', 0,
        0, 0, 1, 0, 0, 0, 1, 8, 6, 0, 0, 0, 0x1f, 0x15, 0xc4, 0x89, 0, 0, 0, 0x0d, b'I', b'D',
        b'A', b'T', 0x78, 0x9c, 0x63, 0, 1, 0, 0, 5, 0, 1, 0x0d, 0x0a, 0x2d, 0xb4, 0, 0, 0, 0,
        b'I', b'E', b'N', b'D', 0xae, 0x42, 0x60, 0x82,
    ];

    fn request(dir: &std::path::Path, program: &str, data: Value) -> AppPageRequest {
        AppPageRequest {
            dir: dir.to_string_lossy().into_owned(),
            files: vec!["page.json".into(), "page.blocks".into(), "logo.png".into()],
            program: program.into(),
            manifest: json!({
                "v": 1, "format": "blocks/1", "page": "page.blocks",
                "handler": {"command": ["python3", "handler.py"]},
                "actions": {"add": {"input": {}}},
                "snapshot": "data/snapshot.json", "dataFolder": "data"
            }),
            data: Some(data),
            app: None,
        }
    }

    const PAGE: &str =
        r#"root = Page("Counter", [Stat("Count", number(data.count)), Button("Add", "add")])"#;

    #[test]
    fn a_good_page_is_ok_and_a_missing_field_is_a_fault() {
        let dir = tempfile::tempdir().unwrap();
        let good = request(dir.path(), PAGE, json!({"count": 1}));
        assert_eq!(draw(&good), AppPageExport::Ok);
        let bad = request(dir.path(), PAGE, json!({"other": 1}));
        let AppPageExport::Fault(text) = draw(&bad) else {
            panic!("the missing field was drawn");
        };
        assert!(text.contains("count"), "{text}");
    }

    /// AL-R111: a test of an app draws with the cap that opening it has.
    #[test]
    fn try_app_draws_a_page_over_5000_elements() {
        let dir = tempfile::tempdir().unwrap();
        let rows: Vec<Value> = (0..200).map(|i| json!({"a": format!("Row {i}")})).collect();
        let table = r#"Table(data.rows, [Col("A", item.a), Col("B", item.a), Col("C", item.a)], limit: 200, actions: [Button("Add", "add")])"#;
        let page = format!("root = Page(\"T\", [{}])", [table; 4].join(", "));
        // 4 tables of 200 rows, 9 elements a row.
        let request = request(dir.path(), &page, json!({ "rows": rows }));
        assert_eq!(draw(&request), AppPageExport::Ok);
    }

    #[test]
    fn an_image_is_read_only_when_a_publish_would_pin_it() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir(dir.path().join("data")).unwrap();
        std::fs::write(dir.path().join("logo.png"), PNG).unwrap();
        std::fs::write(dir.path().join("data/logo.png"), PNG).unwrap();
        let page = |src: &str| {
            format!(r#"root = Page("Logo", [Image("{src}", "The logo"), Button("Add", "add")])"#)
        };
        let good = request(dir.path(), &page("logo.png"), json!({}));
        assert_eq!(draw(&good), AppPageExport::Ok);
        let in_data = request(dir.path(), &page("data/logo.png"), json!({}));
        assert!(matches!(draw(&in_data), AppPageExport::Fault(_)));
        // A press swapped the picture for a link out of the copy, then for text.
        std::fs::remove_file(dir.path().join("logo.png")).unwrap();
        std::os::unix::fs::symlink(
            dir.path().join("data/logo.png"),
            dir.path().join("logo.png"),
        )
        .unwrap();
        assert!(matches!(draw(&good), AppPageExport::Fault(_)));
        std::fs::remove_file(dir.path().join("logo.png")).unwrap();
        std::fs::write(dir.path().join("logo.png"), b"not a picture").unwrap();
        assert!(matches!(draw(&good), AppPageExport::Fault(_)));
    }
}
