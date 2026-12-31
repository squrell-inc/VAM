use std::os::unix::fs::{symlink, MetadataExt, PermissionsExt};

use vam_spec::app_core::{CoreAnswer, CoreAsk, CoreRequest};

use super::super::AppFiles;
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
    let files = m.app().small_files(soon()).unwrap();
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
    let files = m.app().small_files(soon()).unwrap();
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
    let files = m.app().small_files(soon()).unwrap();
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
    let files = m.app().small_files(soon()).unwrap();
    assert!(!files.contains_key("tables.sql"));
    assert!(faults(files).contains("tables.sql: the file is missing"));
}

#[test]
fn files_over_256_kb_are_refused_and_none_is_read() {
    let m = Machine::new();
    m.sized("tables.sql", 257 * 1024);
    let mut read = false;
    let refused = m
        .app()
        .small_files_with(soon(), || read = true)
        .unwrap_err();
    assert!(!read);
    let refused = lines(refused);
    assert!(refused.contains("tables.sql: the files are"), "{refused}");
    assert!(refused.contains("at most 262144 fit"), "{refused}");

    // A file with holes is judged by its full size.
    m.sized("tables.sql", 1 << 40);
    assert!(m.app().small_files_with(soon(), || panic!("read")).is_err());
}

#[test]
fn files_that_an_app_has_none_of_are_named_and_not_read() {
    let m = Machine::new();
    std::fs::write(m.folder.join("page.json"), "{}").unwrap();
    std::fs::create_dir(m.folder.join("screens")).unwrap();
    std::fs::write(m.folder.join("screens/x.blocks"), "x").unwrap();
    // Not an app's file, so its size does not count and nothing of it is read.
    m.sized("photo.raw", 1 << 40);
    let files = m.app().small_files(soon()).unwrap();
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
    let said = lines(m.app().small_files(soon()).unwrap_err());
    assert!(said.contains("more than 10000 files"), "{said}");
}

#[test]
fn a_path_over_300_bytes_is_refused_with_its_name_cut() {
    let m = Machine::new();
    let name = "n".repeat(200);
    std::fs::create_dir(m.folder.join(&name)).unwrap();
    std::fs::write(m.folder.join(&name).join(&name), "").unwrap();
    let faults = m.app().small_files(soon()).unwrap_err();
    assert_eq!(faults.len(), 1);
    assert_eq!(
        faults[0].file,
        format!("{}...", "n".repeat(SHOWN_PATH_CHARS))
    );
    assert_eq!(faults[0].wrong, "its path is over 300 bytes");
}

#[test]
fn the_listing_stops_at_its_time_and_counts_names_that_are_gone() {
    let m = Machine::new();
    let said = lines(m.app().small_files(Instant::now()).unwrap_err());
    assert!(said.contains("not listed in the test's time"), "{said}");

    // Each name is gone before it is looked at, with room for one more name.
    let mut listing = Listing {
        stop_at: soon(),
        seen: MAX_FILES - 1,
        found: Vec::new(),
        named: &mut |name| std::fs::remove_file(m.folder.join(name)).unwrap(),
    };
    let said = lines(listing.folder(&m.app().0, "", 0).unwrap_err());
    assert!(said.contains("more than 10000 files"), "{said}");
    assert!(listing.found.is_empty());
}

#[test]
fn a_file_swapped_for_a_link_after_its_size_is_not_followed() {
    let m = Machine::new();
    std::fs::create_dir(m.folder.join("changes")).unwrap();
    std::fs::write(m.folder.join("changes/001-a.sql"), "alter").unwrap();
    let files = m
        .app()
        .small_files_with(soon(), || {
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
        .small_files_with(soon(), || m.sized("sample.sql", 1 << 30))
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
    let files = m.app().small_files(soon()).unwrap();
    assert!(!files.contains_key("sample.sql"));
}

// ---- the copy of the data -----------------------------------------------------------------------

impl Machine {
    fn data(&self, name: &str) -> PathBuf {
        let data = self.folder.join("data");
        std::fs::create_dir_all(&data).unwrap();
        data.join(name)
    }

    fn with_data(self, name: &str, text: &str) -> Self {
        std::fs::write(self.data(name), text).unwrap();
        self
    }

    fn scratch(&self) -> PathBuf {
        let scratch = self.base.join("scratch");
        if !scratch.is_dir() {
            std::fs::create_dir(&scratch).unwrap();
            open_to_all(&scratch);
        }
        scratch
    }

    fn copy_with(
        &self,
        with_data: bool,
        meanwhile: &mut dyn FnMut(Step),
    ) -> Result<SmallCopy, CopyStop> {
        SmallCopy::make_with(
            &self.app(),
            with_data,
            &self.scratch(),
            soon(),
            Some(hold()),
            meanwhile,
        )
    }

    fn copy(&self) -> Result<SmallCopy, CopyStop> {
        self.copy_with(true, &mut |_| ())
    }

    /// No copy is left, and none holds the secret.
    fn nothing_left(&self) {
        assert_eq!(std::fs::read_dir(self.scratch()).unwrap().count(), 0);
    }

    /// Every file of the workspace with its owner, mode and bytes.
    fn workspace(&self) -> BTreeMap<PathBuf, (u32, u32, Vec<u8>)> {
        walkdir::WalkDir::new(self.base.join("workspace"))
            .into_iter()
            .map(Result::unwrap)
            .map(|entry| {
                let meta = entry.path().symlink_metadata().unwrap();
                let bytes = std::fs::read(entry.path()).unwrap_or_default();
                (entry.into_path(), (meta.uid(), meta.mode(), bytes))
            })
            .collect()
    }
}

fn soon() -> Instant {
    Instant::now() + Duration::from_secs(60)
}

fn files_of() -> &'static AppFiles {
    Box::leak(Box::new(AppFiles::new()))
}

fn hold() -> Hold {
    files_of().try_hold(true).unwrap()
}

/// The names in the copy's data folder, with their text.
fn copied(copy: &SmallCopy) -> BTreeMap<String, String> {
    std::fs::read_dir(&copy.path)
        .unwrap()
        .map(|entry| {
            let entry = entry.unwrap();
            let name = entry.file_name().into_string().unwrap();
            (name, std::fs::read_to_string(entry.path()).unwrap())
        })
        .collect()
}

#[test]
fn only_the_database_and_its_helpers_are_copied_for_the_agents_user() {
    let m = Machine::new()
        .with_data("app.db", "rows")
        .with_data("app.db-wal", "log")
        .with_data("app.db-journal", "journal")
        .with_data("app.db-shm", "shared")
        .with_data("screen.json", "{}")
        .with_data("notes.txt", "notes");
    let before = m.workspace();
    // The scratch folder is reached through a link: the core gets the real path.
    let scratch = m.base.join("to-scratch");
    symlink(m.scratch(), &scratch).unwrap();
    let files = files_of();
    let held = files.try_hold(true).unwrap();
    let copy = SmallCopy::make(&m.app(), true, &scratch, soon(), Some(held)).unwrap();
    assert!(files.try_hold(false).is_some(), "presses still wait");

    let names: Vec<_> = copied(&copy).into_iter().collect();
    assert_eq!(
        names,
        [
            ("app.db", "rows"),
            ("app.db-journal", "journal"),
            ("app.db-wal", "log")
        ]
        .map(|(n, t)| (n.to_string(), t.to_string()))
    );
    assert!(copy.path.starts_with(m.scratch()) && copy.path.ends_with("app/data"));
    assert_eq!(copy.path, copy.path.canonicalize().unwrap());
    let opened = stat_of(&copy.folder).unwrap();
    assert_eq!(opened.st_ino, std::fs::metadata(&copy.path).unwrap().ino());
    if running_as_root() {
        for path in ["", "app.db", "app.db-wal", "app.db-journal"] {
            let meta = std::fs::metadata(copy.path.join(path)).unwrap();
            assert_eq!((meta.uid(), meta.gid()), (AGENT_UID, AGENT_GID), "{path}");
        }
        // The app folder around it is not the agent's, so no one can swap the data folder.
        let around = std::fs::metadata(copy.path.parent().unwrap()).unwrap();
        assert_eq!((around.uid(), around.mode() & 0o022), (0, 0));
    }
    // Today's sweep leaves it, and a drop takes it.
    sweep(&scratch);
    assert!(copy.path.is_dir());
    drop(copy);
    m.nothing_left();
    assert_eq!(m.workspace(), before);
}

#[test]
fn without_a_database_or_without_data_the_copy_is_empty() {
    let m = Machine::new();
    assert!(copied(&m.copy().unwrap()).is_empty(), "no data folder");
    let m = m.with_data("app.db-journal", "journal");
    assert!(copied(&m.copy().unwrap()).is_empty(), "no app.db");
    // With `empty` and `sample` the app's data is not even looked at.
    let m = m.with_data("app.db", "rows");
    m.sized("data/app.db-wal", 1 << 30);
    let copy = m.copy_with(false, &mut |step| panic!("{step:?}")).unwrap();
    assert!(copied(&copy).is_empty());
}

#[test]
fn data_that_changes_while_it_is_copied_is_copied_anew() {
    let m = Machine::new().with_data("app.db", "old rows");
    let mut tries = 0;
    let copy = m
        .copy_with(true, &mut |step| {
            if step == Step::Copied {
                tries += 1;
                if tries == 1 {
                    std::fs::write(m.data("app.db"), "new rows and more").unwrap();
                }
            }
        })
        .unwrap();
    assert_eq!(tries, 2);
    assert_eq!(copied(&copy)["app.db"], "new rows and more");

    // A helper file that comes or goes is a change too.
    let mut tries = 0;
    let copy = m
        .copy_with(true, &mut |step| {
            if step == Step::Copied {
                tries += 1;
                match tries {
                    1 => std::fs::write(m.data("app.db-journal"), "journal").unwrap(),
                    2 => std::fs::remove_file(m.data("app.db-journal")).unwrap(),
                    _ => {}
                }
            }
        })
        .unwrap();
    assert_eq!(tries, 3);
    assert_eq!(copied(&copy).keys().collect::<Vec<_>>(), ["app.db"]);
}

#[test]
fn a_file_that_grows_or_is_replaced_before_it_is_read_is_copied_anew() {
    let m = Machine::new().with_data("app.db", "rows");
    let mut looks = 0;
    let copy = m
        .copy_with(true, &mut |step| {
            if step == Step::Looked {
                looks += 1;
                match looks {
                    1 => std::fs::write(m.data("app.db"), "more rows").unwrap(),
                    2 => {
                        std::fs::write(m.data("new"), "other row").unwrap();
                        std::fs::rename(m.data("new"), m.data("app.db")).unwrap();
                    }
                    _ => {}
                }
            }
        })
        .unwrap();
    assert_eq!(looks, 3);
    assert_eq!(copied(&copy)["app.db"], "other row");
    drop(copy);

    // Grown past the limit: the next look refuses it before it reads.
    let mut looks = 0;
    let stop = m
        .copy_with(true, &mut |step| {
            if step == Step::Looked {
                looks += 1;
                m.sized("data/app.db", 1 << 30);
            }
        })
        .unwrap_err();
    assert_eq!((stop, looks), (CopyStop::SmallDataTooLarge, 1));
    m.nothing_left();
}

#[test]
fn a_writer_that_never_stops_ends_the_copy() {
    let m = Machine::new().with_data("app.db", "rows");
    let mut tries = 0;
    let stop = m
        .copy_with(true, &mut |step| {
            if step == Step::Copied {
                tries += 1;
                std::fs::write(m.data("app.db"), "rows".repeat(tries + 1)).unwrap();
            }
        })
        .unwrap_err();
    assert_eq!((stop, tries), (CopyStop::KeptChanging, TRIES));
    assert_eq!(
        CopyStop::KeptChanging.text(Duration::ZERO),
        "app_busy: the app's data kept changing while it was copied; try again later"
    );
    m.nothing_left();
}

#[test]
fn time_that_ends_after_a_changed_try_says_the_data_kept_changing() {
    let m = Machine::new().with_data("app.db", "rows");
    let stop_at = Instant::now() + Duration::from_millis(500);
    let mut tries = 0;
    let stop = SmallCopy::make_with(
        &m.app(),
        true,
        &m.scratch(),
        stop_at,
        Some(hold()),
        &mut |step| {
            if step == Step::Copied {
                tries += 1;
                std::fs::write(m.data("app.db"), "other rows").unwrap();
                std::thread::sleep(Duration::from_millis(600));
            }
        },
    )
    .unwrap_err();
    assert_eq!((stop, tries), (CopyStop::KeptChanging, 1));
    m.nothing_left();
}

#[test]
fn a_link_a_folder_or_a_second_name_is_damaged_data() {
    for name in ["app.db", "app.db-wal", "app.db-journal"] {
        let m = Machine::new().with_data("app.db", "rows");
        let path = m.data(name);
        let _ = std::fs::remove_file(&path);
        symlink(&m.secret, &path).unwrap();
        let stop = m.copy().unwrap_err();
        assert_eq!(
            stop.text(Duration::ZERO),
            format!("damaged: {name} is a link or a folder, not a file; no button was pressed")
        );
        std::fs::remove_file(&path).unwrap();
        std::fs::hard_link(&m.secret, &path).unwrap();
        assert_eq!(m.copy().unwrap_err(), stop, "a second name");
        std::fs::remove_file(&path).unwrap();
        std::fs::create_dir(&path).unwrap();
        assert_eq!(m.copy().unwrap_err(), stop, "a folder");
        m.nothing_left();
    }
}

#[test]
fn a_data_folder_that_is_a_link_or_a_file_is_not_followed() {
    let m = Machine::new().with_data("app.db", "rows");
    std::fs::rename(m.folder.join("data"), m.base.join("moved")).unwrap();
    symlink(m.base.join("moved"), m.folder.join("data")).unwrap();
    let stop = m.copy().unwrap_err();
    assert_eq!(stop, CopyStop::NotAFile("data"));
    assert!(stop
        .text(Duration::ZERO)
        .starts_with("damaged: data is a link or a file, not a folder"));
    std::fs::remove_file(m.folder.join("data")).unwrap();
    std::fs::write(m.folder.join("data"), "x").unwrap();
    assert_eq!(m.copy().unwrap_err(), CopyStop::NotAFile("data"));
    m.nothing_left();
}

#[test]
fn a_database_the_app_could_not_read_is_damaged_data() {
    let m = Machine::new().with_data("app.db", "rows");
    let database = m.data("app.db");
    std::fs::set_permissions(&database, std::fs::Permissions::from_mode(0o000)).unwrap();
    if running_as_root() {
        std::os::unix::fs::chown(&database, Some(AGENT_UID), Some(AGENT_GID)).unwrap();
    }
    let stop = m.copy().unwrap_err();
    assert_eq!(stop, CopyStop::Unreadable("app.db"));
    assert_eq!(
        stop.text(Duration::ZERO),
        "damaged: app.db can't be read; no button was pressed"
    );
    m.nothing_left();
}

#[test]
fn a_database_swapped_for_a_link_after_the_look_is_not_followed() {
    let m = Machine::new().with_data("app.db", "rows");
    let stop = m
        .copy_with(true, &mut |step| {
            if step == Step::Looked {
                m.link("data/app.db");
            }
        })
        .unwrap_err();
    assert_eq!(stop, CopyStop::NotAFile("app.db"));
    m.nothing_left();
}

#[test]
fn data_over_64_mib_is_refused_by_its_size() {
    const MIB: u64 = 1024 * 1024;
    let m = Machine::new().with_data("app.db", "");
    m.sized("data/app.db", 64 * MIB);
    let copy = m.copy().unwrap();
    assert_eq!(
        std::fs::metadata(copy.path.join("app.db")).unwrap().len(),
        64 * MIB
    );
    drop(copy);
    m.sized("data/app.db", 65 * MIB);
    let stop = m.copy_with(true, &mut |_| panic!("read")).unwrap_err();
    assert_eq!(stop, CopyStop::SmallDataTooLarge);
    assert_eq!(
        stop.text(Duration::ZERO),
        "data_too_large: the app's data is over 64 MiB; test with data `sample` or `empty`"
    );
    // The three files count together.
    m.sized("data/app.db", 40 * MIB);
    m.sized("data/app.db-wal", 25 * MIB);
    assert_eq!(m.copy().unwrap_err(), CopyStop::SmallDataTooLarge);
    m.nothing_left();
}

#[test]
fn a_copy_stops_when_its_time_is_over() {
    let m = Machine::new().with_data("app.db", "rows");
    let past = Instant::now();
    let stop = SmallCopy::make(&m.app(), true, &m.scratch(), past, Some(hold())).unwrap_err();
    assert_eq!(stop, CopyStop::OutOfTime);
    m.nothing_left();
}

/// The core of a test on a copy: the stand-in, under the real locks, as the agent's user.
#[tokio::test]
async fn the_core_of_a_test_works_in_the_copy_and_leaves_the_data_alone() {
    if !crate::app_handler::network_deny_available() {
        eprintln!("skipped: kernel lacks Landlock ABI 4");
        return;
    }
    let m = Machine::new().with_data("app.db", "rows");
    let core = crate::core_run::tests::build_stand_in(&m.base);
    let before = m.workspace();
    let copy = m.copy().unwrap();
    let real = m.data("app.db");
    let request = CoreRequest {
        files: [("app.blocks".to_string(), format!("@@{}##", real.display()))]
            .into_iter()
            .collect(),
        ask: CoreAsk::Prepare {
            data_folder: copy.path.to_str().unwrap().to_string(),
        },
        limit_ms: 5_000,
        no_values: false,
    };
    let out = crate::core_run::run_for_test(&core, &request, Some(&copy.folder), &|_| true)
        .await
        .unwrap();
    let answer: CoreAnswer = serde_json::from_slice(&out.stdout).unwrap();
    let found = answer.state.unwrap();
    for (what, want) in [
        ("list data", "ok"),
        ("read data", "ok"),
        ("write data", "ok"),
    ] {
        assert_eq!(found[what], want, "{what}");
    }
    // 13 is "no permission".
    assert_eq!(found[&format!("read {}", real.display())], "13");
    drop(copy);
    m.nothing_left();
    assert_eq!(m.workspace(), before);
}
