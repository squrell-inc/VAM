use std::os::unix::fs::{symlink, PermissionsExt};

use super::*;

/// A workspace with one app made of files in `apps/todo`, a file outside it, and room for copies.
struct Machine {
    _dir: tempfile::TempDir,
    base: PathBuf,
    folder: PathBuf,
    secret: PathBuf,
}

const FILES: [(&str, &str); 5] = [
    ("app.blocks", "root = Page(\"Todo\", [])"),
    (
        "queries.sql",
        "-- name: all :many\nselect title from todo;\n",
    ),
    (
        "actions.sql",
        "-- name: add :free\n-- value: title text\ninsert into todo (title) values (:title);\n",
    ),
    ("tables.sql", "create table todo (title text not null);\n"),
    ("sample.sql", "insert into todo (title) values ('Milk');\n"),
];

fn open_to_all(path: &Path) {
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
}

impl Machine {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        open_to_all(dir.path());
        let base = dir.path().canonicalize().unwrap();
        let folder = base.join("workspace/apps/todo");
        std::fs::create_dir_all(&folder).unwrap();
        for (name, text) in FILES {
            std::fs::write(folder.join(name), text).unwrap();
        }
        let secret = base.join("secret");
        std::fs::write(&secret, "secret").unwrap();
        Self {
            _dir: dir,
            base,
            folder,
            secret,
        }
    }

    fn app(&self) -> AppFolder {
        let names = ["apps".to_string(), "todo".to_string()];
        AppFolder::open(&self.base.join("workspace"), &names).unwrap()
    }

    /// Sets the file `name` to `bytes` bytes, all of them a hole.
    fn sized(&self, name: &str, bytes: u64) {
        let file = std::fs::File::create(self.folder.join(name)).unwrap();
        file.set_len(bytes).unwrap();
    }

    fn link(&self, name: &str) {
        let path = self.folder.join(name);
        let _ = std::fs::remove_file(&path);
        symlink(&self.secret, path).unwrap();
    }
}

fn names_of(files: &BTreeMap<String, Vec<u8>>) -> Vec<&str> {
    files.keys().map(String::as_str).collect()
}

/// The reader's words for the files, one line each.
fn faults(files: BTreeMap<String, Vec<u8>>) -> String {
    let read = vam_spec::small_app::read_app(files).unwrap();
    let lines: Vec<String> = read
        .app
        .unwrap_err()
        .iter()
        .map(ToString::to_string)
        .collect();
    lines.join("\n")
}

fn lines(faults: Vec<Fault>) -> String {
    let lines: Vec<String> = faults.iter().map(ToString::to_string).collect();
    lines.join("\n")
}

#[test]
fn the_files_are_those_of_the_app_as_they_are_now() {
    let m = Machine::new();
    std::fs::create_dir_all(m.folder.join("data")).unwrap();
    std::fs::write(m.folder.join("data/app.db"), "rows").unwrap();
    std::fs::create_dir(m.folder.join("changes")).unwrap();
    std::fs::write(m.folder.join("changes/001-due.sql"), "alter").unwrap();
    let files = m.app().small_files().unwrap();
    assert_eq!(
        names_of(&files),
        [
            "actions.sql",
            "app.blocks",
            "changes/001-due.sql",
            "queries.sql",
            "sample.sql",
            "tables.sql"
        ]
    );
    for (name, text) in FILES {
        assert_eq!(files[name], text.as_bytes(), "{name}");
    }
    // Written in the same turn: the next call sees it.
    std::fs::write(m.folder.join("app.blocks"), "root = Page(\"New\", [])").unwrap();
    let files = m.app().small_files().unwrap();
    assert_eq!(files["app.blocks"], b"root = Page(\"New\", [])");
}

#[test]
fn a_link_is_left_out_and_never_followed() {
    let m = Machine::new();
    m.link("app.blocks");
    m.link("other");
    let outside = m.base.join("outside");
    std::fs::create_dir(&outside).unwrap();
    std::fs::write(outside.join("001-a.sql"), "secret").unwrap();
    symlink(&outside, m.folder.join("changes")).unwrap();
    let files = m.app().small_files().unwrap();
    assert_eq!(
        names_of(&files),
        ["actions.sql", "queries.sql", "sample.sql", "tables.sql"]
    );
    assert!(faults(files).contains("app.blocks: the file is missing"));
}

#[test]
fn a_folder_in_place_of_a_file_is_a_missing_file() {
    let m = Machine::new();
    std::fs::remove_file(m.folder.join("tables.sql")).unwrap();
    std::fs::create_dir(m.folder.join("tables.sql")).unwrap();
    let files = m.app().small_files().unwrap();
    assert!(!files.contains_key("tables.sql"));
    assert!(faults(files).contains("tables.sql: the file is missing"));
}

#[test]
fn files_over_256_kb_are_refused_and_none_is_read() {
    let m = Machine::new();
    m.sized("tables.sql", 257 * 1024);
    let mut read = false;
    let refused = m.app().small_files_with(|| read = true).unwrap_err();
    assert!(!read);
    let refused = lines(refused);
    assert!(refused.contains("tables.sql: the files are"), "{refused}");
    assert!(refused.contains("at most 262144 fit"), "{refused}");

    // A file with holes is judged by its full size.
    m.sized("tables.sql", 1 << 40);
    assert!(m.app().small_files_with(|| panic!("read")).is_err());
}

#[test]
fn files_that_an_app_has_none_of_are_named_and_not_read() {
    let m = Machine::new();
    std::fs::write(m.folder.join("page.json"), "{}").unwrap();
    std::fs::create_dir(m.folder.join("screens")).unwrap();
    std::fs::write(m.folder.join("screens/x.blocks"), "x").unwrap();
    // Not an app's file, so its size does not count and nothing of it is read.
    m.sized("photo.raw", 1 << 40);
    let files = m.app().small_files().unwrap();
    assert!(files["page.json"].is_empty() && files["photo.raw"].is_empty());
    let said = faults(files);
    assert!(said.contains("page.json: VAM makes it"), "{said}");
    assert!(
        said.contains("screens/x.blocks: not in this part yet"),
        "{said}"
    );
    assert!(
        said.contains("photo.raw: an app has no file of this name"),
        "{said}"
    );
}

#[test]
fn a_folder_with_10_001_files_is_refused() {
    let m = Machine::new();
    for i in FILES.len()..10_001 {
        std::fs::write(m.folder.join(i.to_string()), "").unwrap();
    }
    let said = lines(m.app().small_files().unwrap_err());
    assert!(said.contains("more than 10000 files"), "{said}");
}

#[test]
fn a_file_swapped_for_a_link_after_its_size_is_not_followed() {
    let m = Machine::new();
    std::fs::create_dir(m.folder.join("changes")).unwrap();
    std::fs::write(m.folder.join("changes/001-a.sql"), "alter").unwrap();
    let files = m
        .app()
        .small_files_with(|| {
            m.link("sample.sql");
            std::fs::rename(m.folder.join("changes"), m.base.join("moved")).unwrap();
            symlink(m.base.join("moved"), m.folder.join("changes")).unwrap();
        })
        .unwrap();
    assert_eq!(
        names_of(&files),
        ["actions.sql", "app.blocks", "queries.sql", "tables.sql"]
    );
}

#[test]
fn a_file_that_grows_before_it_is_read_is_refused() {
    let m = Machine::new();
    let refused = m
        .app()
        .small_files_with(|| m.sized("sample.sql", 1 << 30))
        .unwrap_err();
    let said = lines(refused);
    assert!(
        said.contains("sample.sql: the files are 262145 bytes"),
        "{said}"
    );
}

#[test]
fn a_file_the_app_could_not_read_is_not_read() {
    if !running_as_root() {
        return;
    }
    let m = Machine::new();
    std::fs::set_permissions(&m.secret, std::fs::Permissions::from_mode(0o600)).unwrap();
    std::fs::remove_file(m.folder.join("sample.sql")).unwrap();
    std::fs::hard_link(&m.secret, m.folder.join("sample.sql")).unwrap();
    let files = m.app().small_files().unwrap();
    assert!(!files.contains_key("sample.sql"));
}
