use std::cell::RefCell;
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

use tempfile::TempDir;
use vam_storage::{
    chunk_bytes, Cause, ChunkStore, DataInput, HistoryFile, ManifestFile, ManifestManager,
    MerkleManifest, VersionFacts,
};

use super::moving::{Moved, Mover, Outcome, Step, NO_LIMITS};
use super::*;
use crate::pages::NewVersion;

pub(crate) const SPACE: &str = "alice--ws";

/// Path to bytes and rights.
pub(crate) type Files = BTreeMap<String, (Vec<u8>, u32)>;

pub(crate) fn files(list: &[(&str, &[u8])]) -> Files {
    list.iter()
        .map(|(p, b)| (p.to_string(), (b.to_vec(), 0o100_644)))
        .collect()
}

/// The folder of a node: a fresh one that goes with it, or one that stays.
pub(crate) enum Root {
    Fresh(TempDir),
    At(std::path::PathBuf),
}

impl Root {
    pub fn path(&self) -> &Path {
        match self {
            Root::Fresh(dir) => dir.path(),
            Root::At(path) => path,
        }
    }
}

/// A node's storage and database, with app pages and a HEAD.
pub(crate) struct Lab {
    pub root: Root,
    pub layout: Drive9Layout,
    pub store: Arc<SqliteWorkflowStore>,
}

impl Lab {
    pub fn new() -> Self {
        Self::open(Root::Fresh(tempfile::tempdir().unwrap()))
    }

    pub fn open(root: Root) -> Self {
        let layout = Drive9Layout::new(root.path().join("drive9"));
        let store = SqliteWorkflowStore::open(root.path().join("vam.db")).unwrap();
        Self {
            root,
            layout,
            store: Arc::new(store),
        }
    }

    /// Publishes `apps/<name>/page.json` with that `dataFolder` and answers the page id.
    pub fn publish(&self, name: &str, data_folder: Option<&str>) -> String {
        self.publish_in(SPACE, name, data_folder)
    }

    pub fn publish_in(&self, space: &str, name: &str, data_folder: Option<&str>) -> String {
        publish_app(&self.store, &self.layout, space, name, data_folder)
    }

    fn manifests(&self) -> ManifestManager {
        ManifestManager::new(self.layout.clone(), ChunkStore::new(self.layout.clone()))
    }

    /// HEAD with exactly these files under `workspace/`, and the host's own `.vam/`.
    pub fn set_head(&self, files: &Files) -> String {
        let chunks = ChunkStore::new(self.layout.clone());
        let mut head = MerkleManifest::new(SPACE.to_string(), None);
        let vam = (".vam/log".to_string(), (b"log".to_vec(), 0o100_644));
        let all = files
            .iter()
            .map(|(p, f)| (format!("workspace/{p}"), f.clone()))
            .chain([vam]);
        for (path, (bytes, mode)) in all {
            head.files.push(ManifestFile {
                path,
                size_bytes: bytes.len() as u64,
                mode_permissions: mode,
                chunks: chunk_bytes(&bytes)
                    .iter()
                    .map(|c| chunks.put_chunk(c).unwrap())
                    .collect(),
            });
        }
        let hash = self.manifests().commit_manifest(&head).unwrap();
        self.manifests().write_head(SPACE, &hash).unwrap();
        hash
    }

    pub fn head_hash(&self) -> Option<String> {
        self.manifests().read_head(SPACE).unwrap()
    }

    /// The paths of HEAD under `workspace/`.
    pub fn head(&self) -> Vec<String> {
        let hash = self.head_hash().unwrap();
        self.manifest(&hash)
    }

    pub fn manifest(&self, hash: &str) -> Vec<String> {
        let manifest = self.manifests().get_manifest(SPACE, hash).unwrap();
        let paths = manifest.files.iter();
        paths
            .filter_map(|f| f.path.strip_prefix("workspace/"))
            .map(str::to_string)
            .collect()
    }

    pub fn move_all(&self) -> Moved {
        Mover::new(&self.store, &self.layout)
            .move_space(SPACE)
            .unwrap()
    }

    fn move_watched(&self, watch: &dyn Fn(Step)) -> Moved {
        Mover::watched(&self.store, &self.layout, watch)
            .move_space(SPACE)
            .unwrap()
    }

    pub fn history(&self, id: &str) -> HistoryFile {
        histories(&self.layout).open(id, HISTORY_WAIT).unwrap()
    }

    /// The numbers and causes of an app's versions, newest first.
    pub fn versions(&self, id: &str) -> Vec<(u64, Cause)> {
        let versions = self.history(id).versions().unwrap();
        versions.iter().map(|v| (v.number, v.facts.cause)).collect()
    }

    /// The files of the newest version, with rights 644 and 755.
    pub fn data(&self, id: &str) -> Files {
        let mut history = self.history(id);
        let newest = history.newest().unwrap().number;
        let (_, list) = history.files(newest).unwrap();
        list.into_iter()
            .map(|f| {
                let bytes = history.read_file(newest, &f.path, u64::MAX).unwrap();
                (f.path, (bytes.unwrap(), f.mode))
            })
            .collect()
    }

    pub fn row(&self, id: &str) -> Option<DataSet> {
        self.store.data_set_of_page(id).unwrap()
    }

    pub fn history_path(&self, id: &str) -> std::path::PathBuf {
        self.layout.data_set_path(id)
    }

    fn names(&self) -> Vec<String> {
        let mut names: Vec<String> = std::fs::read_dir(self.layout.data_sets_dir())
            .map(|d| {
                d.map(|e| e.unwrap().file_name().into_string().unwrap())
                    .filter(|n| n != "work")
                    .collect()
            })
            .unwrap_or_default();
        names.sort();
        names
    }

    fn create(&self, id: &str, files: &Files, cause: Cause) {
        let ws = tempfile::tempdir().unwrap();
        write_tree(&ws.path().join("d"), files);
        let input = DataInput::Folder {
            workspace: ws.path(),
            folder: "d",
        };
        histories(&self.layout)
            .create(id, &input, &NO_LIMITS, &facts(cause), HISTORY_WAIT)
            .unwrap();
    }

    pub fn add_version(&self, id: &str, files: &Files) {
        add_version(&self.layout, id, files);
    }
}

/// Publishes `apps/<name>/page.json` of a workspace and answers the page id.
pub(crate) fn publish_app(
    store: &SqliteWorkflowStore,
    layout: &Drive9Layout,
    space: &str,
    name: &str,
    data_folder: Option<&str>,
) -> String {
    let page = page_json(data_folder).into_bytes();
    let page = [("page.json".to_string(), page)];
    let stored = crate::page_publish::store_files(layout, space, &page, 1).unwrap();
    store
        .publish_page_version(&NewVersion {
            owner_user_id: "alice",
            space_id: space,
            path: &format!("apps/{name}/page.json"),
            kind: "app",
            title: name,
            size: None,
            refresh_note: None,
            agent_urn: "urn:vam:agent:test",
            agent_version: "1.0.0",
            thread_id: "",
            manifest_hash: &stored.manifest_hash,
            source_manifest: None,
            run_id: "run-1",
            call_id: "",
            bytes_total: stored.bytes_total,
            asset_count: stored.asset_count,
            clean_report: "[]",
            published_by: None,
            made_from: None,
        })
        .unwrap()
        .page_id
}

/// Adds a version to a history as a press does.
pub(crate) fn add_version(layout: &Drive9Layout, id: &str, files: &Files) {
    let ws = tempfile::tempdir().unwrap();
    write_tree(&ws.path().join("d"), files);
    let input = DataInput::Folder {
        workspace: ws.path(),
        folder: "d",
    };
    let mut history = histories(layout).open(id, HISTORY_WAIT).unwrap();
    history
        .save(&input, &NO_LIMITS, &facts(Cause::Press))
        .unwrap();
}

pub(crate) fn page_json(data_folder: Option<&str>) -> String {
    let mut page = serde_json::json!({"v": 1, "format": "blocks/1", "page": "page.blocks",
        "handler": {"command": ["node", "main.ts"]}, "actions": {"add": {}}});
    if let Some(folder) = data_folder {
        page["dataFolder"] = folder.into();
    }
    page.to_string()
}

fn facts(cause: Cause) -> VersionFacts {
    VersionFacts {
        at_ms: 1_798_070_400_000,
        cause,
        who: "test".into(),
        press: None,
        app_version: None,
    }
}

pub(crate) fn write_tree(root: &Path, files: &Files) {
    use std::os::unix::fs::PermissionsExt;
    std::fs::create_dir_all(root).unwrap();
    for (path, (bytes, mode)) in files {
        let path = root.join(path);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, bytes).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(mode & 0o777)).unwrap();
    }
}

/// `files` as a version holds them: `prefix` taken off the paths, rights 644 or 755.
fn as_saved(files: &Files, prefix: &str) -> Files {
    files
        .iter()
        .filter_map(|(p, (b, m))| {
            let mode = if m & 0o111 == 0 { 0o644 } else { 0o755 };
            Some((p.strip_prefix(prefix)?.to_string(), (b.clone(), mode)))
        })
        .collect()
}

/// Files that are awkward: empty, on both sides of a block, larger than a chunk, odd names.
fn awkward() -> Files {
    let noise = |seed: u64, len: usize| -> Vec<u8> {
        let mut x = seed;
        (0..len)
            .map(|_| {
                x = x.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1);
                (x >> 40) as u8
            })
            .collect()
    };
    let mut all = files(&[
        ("apps/bills/page.json", b"{}"),
        ("apps/bills/data/empty", b""),
        ("apps/bills/data/a b 'c' \"d\".txt", b"odd"),
        ("apps/bills/data/deep/er/x", b"x"),
        ("apps/bills/database/not-data", b"beside"),
        ("notes.md", b"notes"),
    ]);
    for (name, len) in [("4k", 4096), ("4k1", 4097), ("big", 3 * 1024 * 1024 + 5)] {
        let path = format!("apps/bills/data/{name}");
        all.insert(path, (noise(len as u64 + 7, len), 0o100_644));
    }
    all.insert("apps/bills/data/run.sh".into(), (b"#!".to_vec(), 0o100_700));
    all.insert("apps/bills/data/key".into(), (b"k".to_vec(), 0o100_600));
    all
}

const BILLS: &str = "apps/bills/data/";

fn moved(id: &str, folder: &str, result: Result<u64, Reason>) -> Outcome {
    Outcome {
        page_id: id.to_string(),
        folder: folder.to_string(),
        result,
    }
}

// ---- The register ----

#[test]
fn the_table_is_added_to_an_old_database_and_nothing_else_changes() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("vam.db");
    let schema = || -> Vec<(String, Option<String>)> {
        let conn = Connection::open(&path).unwrap();
        let mut stmt = conn
            .prepare("SELECT name, sql FROM sqlite_master ORDER BY name")
            .unwrap();
        let rows = stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?))).unwrap();
        rows.map(|r| r.unwrap()).collect()
    };
    drop(SqliteWorkflowStore::open(&path).unwrap());
    let with = schema();
    // A database from before.
    Connection::open(&path)
        .unwrap()
        .execute_batch("DROP TABLE data_sets")
        .unwrap();
    let old = schema();
    assert!(old.iter().all(|(name, _)| !name.contains("data_sets")));
    drop(SqliteWorkflowStore::open(&path).unwrap());
    assert_eq!(schema(), with);

    let store = SqliteWorkflowStore::open(&path).unwrap();
    let conn = store.connection.lock().unwrap();
    let add = |id: &str, page: &str| {
        conn.execute(
            "INSERT INTO data_sets VALUES (?1, ?2, 'o', 's', 'f', 'safe', NULL, 1, 1, 1)",
            [id, page],
        )
    };
    add("1", "page").unwrap();
    assert!(add("2", "page").is_err(), "one data set per page");
}

#[test]
fn the_id_is_the_page_id_and_fits_the_history_file_rule() {
    let lab = Lab::new();
    let id = lab.publish("bills", Some("data/"));
    lab.move_all();
    let row = lab.row(&id).unwrap();
    assert_eq!(
        (row.id.as_str(), row.folder.as_str()),
        (id.as_str(), "apps/bills/data")
    );
    assert_eq!(
        (row.owner_user_id.as_str(), row.space_id.as_str()),
        ("alice", SPACE)
    );
    assert_eq!((row.state, row.state_reason), (State::Safe, None));
    assert_eq!(lab.names(), [format!("{id}.db")]);
    assert_eq!(in_app("page.json", "data"), "data");
}

#[test]
fn the_row_of_a_deleted_page_counts_for_nothing() {
    let lab = Lab::new();
    let old = lab.publish("bills", Some("data"));
    lab.set_head(&files(&[("apps/bills/data/a", b"old")]));
    lab.move_all();
    lab.store.delete_page("alice", &old).unwrap().unwrap();
    assert_eq!(lab.row(&old), None);
    assert_eq!(lab.store.data_sets_in_space(SPACE).unwrap(), []);

    // Published again at the same path: a page of its own, whose folder is not taken.
    let new = lab.publish("bills", Some("data"));
    assert_ne!(new, old);
    lab.set_head(&files(&[("apps/bills/data/a", b"new")]));
    let done = lab.move_all();
    assert_eq!(done.apps, [moved(&new, "apps/bills/data", Ok(1))]);
    assert_eq!(lab.data(&new)["a"].0, b"new");
    assert_eq!(lab.data(&old)["a"].0, b"old");
    let rows: i64 = lab
        .store
        .connection
        .lock()
        .unwrap()
        .query_row("SELECT count(*) FROM data_sets", [], |r| r.get(0))
        .unwrap();
    assert_eq!(rows, 2, "the old row stays");
}

#[test]
fn folders_overlap_only_as_whole_names() {
    for (a, b, want) in [
        ("a/data", "a/data", true),
        ("a/data", "a/data/x", true),
        ("a/data", "a/database", false),
        ("a/data", "b/data", false),
    ] {
        assert_eq!(overlaps(a, b), want);
        assert_eq!(overlaps(b, a), want);
    }
}

#[test]
fn of_two_overlapping_apps_the_older_page_moves_and_no_file_is_lost() {
    // The newer app's folder lies in the older one's: its files are in the first app's history.
    let lab = Lab::new();
    let older = lab.publish("a", Some("data"));
    let newer = lab.publish("a/data/inner", Some("store"));
    let other = lab.publish("other", Some("data"));
    lab.set_head(&files(&[
        ("apps/a/data/x", b"1"),
        ("apps/a/data/inner/store/y", b"2"),
        ("apps/other/data/z", b"3"),
    ]));
    let done = lab.move_all();
    let inner = "apps/a/data/inner/store";
    assert_eq!(
        done.apps,
        [
            moved(&older, "apps/a/data", Ok(1)),
            moved(&newer, inner, Err(Reason::Overlap)),
            moved(&other, "apps/other/data", Ok(1)),
        ]
    );
    let data: Vec<String> = lab.data(&older).into_keys().collect();
    assert_eq!(data, ["inner/store/y", "x"]);
    assert_eq!(lab.row(&newer), None);

    // The newer app's folder is around the older one's: what is not the first app's stays in HEAD.
    let lab = Lab::new();
    let older = lab.publish("a/b", Some("data"));
    let newer = lab.publish("a", Some("b"));
    lab.set_head(&files(&[("apps/a/b/data/x", b"1"), ("apps/a/b/y", b"2")]));
    lab.move_all();
    assert_eq!(lab.data(&older).into_keys().collect::<Vec<_>>(), ["x"]);
    assert_eq!(lab.head(), ["apps/a/b/y"]);
    assert_eq!(lab.row(&newer), None);
}

// ---- The move ----

#[test]
fn the_app_sees_the_same_names_and_bytes_after_the_move() {
    let lab = Lab::new();
    let id = lab.publish("bills", Some("data"));
    let head = awkward();
    let before = lab.set_head(&head);
    let done = lab.move_all();
    assert_eq!(done.apps, [moved(&id, "apps/bills/data", Ok(1))]);
    assert_eq!(lab.data(&id), as_saved(&head, BILLS));
    assert_eq!(lab.versions(&id), [(1, Cause::MovedIn)]);
    // Everything else stays, and the old list too.
    let rest: Vec<String> = head
        .keys()
        .filter(|p| !p.starts_with(BILLS))
        .cloned()
        .collect();
    assert_eq!(lab.head(), rest);
    let manifests = lab.manifests();
    let new = manifests
        .get_manifest(SPACE, &lab.head_hash().unwrap())
        .unwrap();
    assert!(new.files.iter().any(|f| f.path == ".vam/log"));
    assert_eq!(new.parent_manifest_hash, Some(before));
    // A second start has nothing to do.
    let hash = lab.head_hash();
    assert_eq!(lab.move_all(), Moved::default());
    assert_eq!(lab.head_hash(), hash);
    assert!(!lab.layout.data_sets_dir().join("work").join(&id).exists());
}

#[test]
fn the_first_start_moves_every_app_of_the_space() {
    let lab = Lab::new();
    let a = lab.publish("a", Some("data"));
    let b = lab.publish("b", Some("store/x"));
    lab.publish("c", None);
    let elsewhere = lab.publish_in("alice--other", "a", Some("data"));
    lab.set_head(&files(&[
        ("apps/a/data/x", b"a"),
        ("apps/b/store/x/y", b"b"),
        ("apps/b/store/z", b"not data"),
        ("apps/c/data/x", b"no data folder"),
        // Not published: ordinary files.
        ("apps/d/page.json", br#"{"dataFolder":"data"}"#),
        ("apps/d/data/x", b"d"),
    ]));
    let done = lab.move_all();
    assert_eq!(
        done.apps,
        [
            moved(&a, "apps/a/data", Ok(1)),
            moved(&b, "apps/b/store/x", Ok(1))
        ]
    );
    assert_eq!(lab.data(&b)["y"].0, b"b");
    assert_eq!(
        lab.head(),
        [
            "apps/b/store/z",
            "apps/c/data/x",
            "apps/d/data/x",
            "apps/d/page.json"
        ]
    );
    assert_eq!(lab.row(&elsewhere), None);
}

#[test]
fn an_app_that_never_wrote_gets_an_empty_version_1() {
    let lab = Lab::new();
    // Once without a HEAD at all.
    let a = lab.publish("a", Some("data"));
    assert_eq!(lab.move_all().apps, [moved(&a, "apps/a/data", Ok(1))]);
    let head = lab.set_head(&files(&[("apps/b/handler.py", b"x")]));
    let b = lab.publish("b", Some("data"));
    lab.move_all();
    for id in [&a, &b] {
        assert_eq!(lab.versions(id), [(1, Cause::NewApp)]);
        assert_eq!(lab.data(id), Files::new());
    }
    assert_eq!(lab.head_hash(), Some(head), "nothing to take out");
}

#[test]
fn version_1_is_compared_file_by_file_with_head() {
    let lab = Lab::new();
    lab.publish("bills", Some("data"));
    lab.set_head(&awkward());
    let steps = RefCell::new(Vec::new());
    lab.move_watched(&|s| steps.borrow_mut().push(s));
    assert_eq!(*steps.borrow(), Step::ALL);
}

/// Puts another history in the place of the one the move has just made.
fn swapped(lab: &Lab, id: &str, with: &Files) -> Moved {
    lab.move_watched(&|step| {
        if step == Step::Created {
            std::fs::remove_file(lab.history_path(id)).unwrap();
            lab.create(id, with, Cause::MovedIn);
        }
    })
}

#[test]
fn one_different_byte_name_or_right_stops_the_move_and_head_stays() {
    let good = files(&[("a", b"one"), ("b", b"two")]);
    let change = |f: &dyn Fn(&mut Files)| {
        let mut files = good.clone();
        f(&mut files);
        files
    };
    let wrong = [
        change(&|f| f.get_mut("a").unwrap().0[1] = b'x'),
        change(&|f| f.get_mut("a").unwrap().0.push(b'x')),
        change(&|f| f.get_mut("a").unwrap().1 = 0o755),
        change(&|f| drop(f.remove("b"))),
        change(&|f| drop(f.insert("c".into(), (vec![], 0o644)))),
        change(&|f| {
            let b = f.remove("b").unwrap();
            f.insert("B".into(), b);
        }),
    ];
    for (i, wrong) in wrong.iter().enumerate() {
        let lab = Lab::new();
        let id = lab.publish("bills", Some("data"));
        let head = lab.set_head(&files(&[
            ("apps/bills/data/a", b"one"),
            ("apps/bills/data/b", b"two"),
        ]));
        let done = swapped(&lab, &id, wrong);
        let failed = moved(&id, "apps/bills/data", Err(Reason::NotEqual));
        assert_eq!(done.apps, [failed], "case {i}");
        assert_eq!(lab.row(&id), None);
        assert_eq!(lab.head_hash(), Some(head));
        // The next start puts the wrong one aside and does it right.
        assert_eq!(lab.move_all().apps[0].result, Ok(1), "case {i}");
        assert_eq!(lab.data(&id), as_saved(&good, ""));
        assert_eq!(lab.names().len(), 2, "nothing is deleted");
    }
}

#[test]
fn old_rights_like_0600_do_not_stop_a_move() {
    let lab = Lab::new();
    let id = lab.publish("bills", Some("data"));
    let mut head = files(&[("apps/bills/data/a", b"1"), ("apps/bills/data/b", b"2")]);
    head.get_mut("apps/bills/data/a").unwrap().1 = 0o100_600;
    head.get_mut("apps/bills/data/b").unwrap().1 = 0o100_711;
    lab.set_head(&head);
    lab.move_all();
    let rights: Vec<u32> = lab.data(&id).into_values().map(|f| f.1).collect();
    assert_eq!(rights, [0o644, 0o755]);
}

#[test]
fn an_upload_between_the_copy_and_the_cut_restarts_the_move() {
    let lab = Lab::new();
    let id = lab.publish("bills", Some("data"));
    lab.set_head(&files(&[("apps/bills/data/a", b"1")]));
    let upload = |name: &str| {
        let path = format!("workspace/apps/bills/data/{name}");
        vam_storage::put_workspace_file_to_head(&lab.layout, SPACE, &path, name.as_bytes())
            .unwrap();
    };
    // One after the copy, one after the compare of the second try.
    let seen = RefCell::new(0);
    let done = lab.move_watched(&|step| {
        *seen.borrow_mut() += 1;
        match (*seen.borrow(), step) {
            (2, Step::Copied) => upload("b"),
            (8, Step::Compared) => upload("c"),
            _ => {}
        }
    });
    assert_eq!(done.apps, [moved(&id, "apps/bills/data", Ok(1))]);
    assert_eq!(
        lab.data(&id).into_keys().collect::<Vec<_>>(),
        ["a", "b", "c"]
    );
    assert_eq!(lab.head(), [""; 0]);

    // A HEAD that never stands still: the move gives up and leaves everything.
    let lab = Lab::new();
    let id = lab.publish("bills", Some("data"));
    lab.set_head(&files(&[("apps/bills/data/a", b"1")]));
    let count = RefCell::new(0);
    let done = lab.move_watched(&|step| {
        if step == Step::Compared {
            *count.borrow_mut() += 1;
            let bytes = vec![b'x'; *count.borrow()];
            let path = "workspace/apps/bills/data/a";
            vam_storage::put_workspace_file_to_head(&lab.layout, SPACE, path, &bytes).unwrap();
        }
    });
    assert_eq!(done.apps[0].result, Err(Reason::Busy));
    assert_eq!(lab.row(&id), None);
    assert_eq!(lab.head(), ["apps/bills/data/a"]);
}

/// Every file of the storage folder outside `data-sets/`.
fn outside(lab: &Lab) -> BTreeMap<std::path::PathBuf, Vec<u8>> {
    fn walk(dir: &Path, out: &mut BTreeMap<std::path::PathBuf, Vec<u8>>) {
        for e in std::fs::read_dir(dir).unwrap() {
            let path = e.unwrap().path();
            if path.ends_with("data-sets") || path.extension().is_some_and(|x| x == "lock") {
                continue;
            }
            if path.is_dir() {
                walk(&path, out);
            } else {
                out.insert(path.clone(), std::fs::read(&path).unwrap());
            }
        }
    }
    let mut out = BTreeMap::new();
    walk(&lab.root.path().join("drive9"), &mut out);
    out
}

#[test]
fn the_order_is_history_compare_row_sync_head() {
    let lab = Lab::new();
    let id = lab.publish("bills", Some("data"));
    lab.set_head(&awkward());
    let head = lab.head_hash();
    lab.move_watched(&|step| {
        // The row as another process would see it.
        let conn = Connection::open(lab.root.path().join("vam.db")).unwrap();
        let rows: i64 = conn
            .query_row("SELECT count(*) FROM data_sets", [], |r| r.get(0))
            .unwrap();
        let history = lab.history_path(&id).exists();
        let cut = lab.head_hash() != head;
        let want = match step {
            Step::Cleared | Step::Copied => (0, false, false),
            Step::Created | Step::Compared | Step::Locked => (0, true, false),
            Step::Registered => (1, true, false),
            Step::Cut => (1, true, true),
        };
        assert_eq!((rows, history, cut), want, "{step:?}");
    });
    // The forced write is for the row only.
    let conn = lab.store.connection.lock().unwrap();
    let synchronous: i64 = conn
        .query_row("PRAGMA synchronous", [], |r| r.get(0))
        .unwrap();
    assert_eq!(synchronous, 1);
}

#[test]
fn head_and_its_list_are_byte_equal_until_the_row_is_on_disk() {
    let lab = Lab::new();
    lab.publish("bills", Some("data"));
    lab.set_head(&awkward());
    let before = outside(&lab);
    lab.move_watched(&|step| {
        if step <= Step::Registered {
            assert!(outside(&lab) == before, "changed before {step:?}");
        }
    });
    // Afterwards only HEAD itself is another one.
    let after = outside(&lab);
    let changed: Vec<_> = before
        .iter()
        .filter(|(path, bytes)| after.get(*path) != Some(bytes))
        .map(|(path, _)| path.file_name().unwrap().to_str().unwrap())
        .collect();
    assert_eq!(changed, ["HEAD"]);
}

#[test]
fn a_history_without_a_row_is_kept_or_made_again_by_the_table() {
    let old = files(&[("a", b"old")]);
    let new = files(&[("a", b"new")]);
    let in_head = |files: &Files| -> Files {
        let paths = files.iter();
        paths
            .map(|(p, f)| (format!("apps/bills/data/{p}"), f.clone()))
            .collect()
    };
    // Versions in the history, HEAD's folder, and: the newest version after, the files after, and
    // how many files `data-sets/` holds.
    type Case<'a> = (Vec<&'a Files>, Option<&'a Files>, u64, &'a Files, usize);
    let cases: [Case<'_>; 5] = [
        (vec![&old, &new], Some(&old), 2, &new, 1),
        (vec![&old, &new], None, 2, &new, 1),
        (vec![&old], None, 1, &old, 1),
        (vec![&old], Some(&old), 1, &old, 1),
        (vec![&old], Some(&new), 1, &new, 2),
    ];
    for (i, (versions, head, newest, data, count)) in cases.into_iter().enumerate() {
        let lab = Lab::new();
        let id = lab.publish("bills", Some("data"));
        lab.create(&id, versions[0], Cause::MovedIn);
        for v in &versions[1..] {
            lab.add_version(&id, v);
        }
        lab.set_head(&head.map(in_head).unwrap_or_default());
        let done = lab.move_all();
        assert_eq!(done.apps[0].result, Ok(newest), "case {i}");
        assert_eq!(lab.data(&id), as_saved(data, ""), "case {i}");
        assert_eq!(lab.names().len(), count, "case {i}: {:?}", lab.names());
        assert_eq!(lab.row(&id).unwrap().state, State::Safe);
        assert_eq!(lab.head(), [""; 0]);
    }

    // Damaged, or from a newer VAM: a row that says so, and the file as it was.
    for (sql, reason) in [
        ("UPDATE block SET sha = zeroblob(32)", Reason::Damaged),
        ("PRAGMA user_version = 99", Reason::NewerFormat),
    ] {
        let lab = Lab::new();
        let id = lab.publish("bills", Some("data"));
        lab.create(&id, &old, Cause::MovedIn);
        Connection::open(lab.history_path(&id))
            .unwrap()
            .execute_batch(sql)
            .unwrap();
        let bytes = std::fs::read(lab.history_path(&id)).unwrap();
        lab.set_head(&in_head(&new));
        assert_eq!(lab.move_all().apps[0].result, Err(reason));
        let row = lab.row(&id).unwrap();
        assert_eq!(row.state, State::Unreadable);
        assert_eq!(row.state_reason.as_deref(), Some(reason.as_str()));
        assert_eq!(std::fs::read(lab.history_path(&id)).unwrap(), bytes);
        assert_eq!(lab.names().len(), 1);
    }
}

#[test]
fn a_start_finishes_the_cut_before_it_reads_head() {
    let lab = Lab::new();
    let id = lab.publish("bills", Some("data"));
    let head = lab.set_head(&awkward());
    lab.move_all();
    let want = lab.head();
    // Killed after the row, before HEAD.
    lab.manifests().write_head(SPACE, &head).unwrap();
    assert_eq!(lab.move_all(), Moved::default());
    assert_eq!(lab.head(), want);
    assert_eq!(lab.versions(&id).len(), 1);
}

#[test]
fn every_old_manifest_still_opens_after_the_move() {
    let lab = Lab::new();
    lab.publish("bills", Some("data"));
    let mut hashes = Vec::new();
    for n in 0..3 {
        let mut files = awkward();
        files.insert("apps/bills/data/n".into(), (vec![n], 0o100_644));
        hashes.push(lab.set_head(&files));
    }
    lab.move_all();
    let chunks = ChunkStore::new(lab.layout.clone());
    for hash in hashes {
        let manifest = lab.manifests().get_manifest(SPACE, &hash).unwrap();
        assert!(manifest.files.len() > 10);
        for chunk in manifest.files.iter().flat_map(|f| &f.chunks) {
            chunks.get_chunk(chunk).unwrap();
        }
    }
}

#[test]
fn a_failed_move_leaves_head_and_no_row() {
    let lab = Lab::new();
    let bad = lab.publish("bad", Some("data"));
    let good = lab.publish("good", Some("data"));
    let lost = b"this chunk is lost".to_vec();
    let head = files(&[("apps/bad/data/x", &lost), ("apps/good/data/y", b"y")]);
    lab.set_head(&head);
    let hash = vam_storage::sha256_hex(&lost);
    let chunk = lab.layout.chunk_path(&hash);
    let bytes = std::fs::read(&chunk).unwrap();
    std::fs::remove_file(&chunk).unwrap();
    let done = lab.move_all();
    assert_eq!(
        done.apps,
        [
            moved(&bad, "apps/bad/data", Err(Reason::ReadFailed)),
            moved(&good, "apps/good/data", Ok(1))
        ]
    );
    assert_eq!(lab.row(&bad), None);
    assert_eq!(lab.head(), ["apps/bad/data/x"]);
    // The next start tries again.
    std::fs::write(&chunk, bytes).unwrap();
    assert_eq!(lab.move_all().apps, [moved(&bad, "apps/bad/data", Ok(1))]);
    assert_eq!(lab.data(&bad)["x"].0, lost);
}

#[test]
fn a_refused_or_linked_folder_is_not_registered() {
    let lab = Lab::new();
    for (name, folder) in [("a", "../b/data"), ("b", "/data"), ("c", ".vam"), ("d", "")] {
        lab.publish(name, Some(folder));
    }
    lab.publish("e", Some("data"));
    lab.publish("f", Some("x/data"));
    let mut head = files(&[
        ("apps/b/data/x", b"1"),
        ("apps/e/data", b"/somewhere"),
        ("apps/f/x", b"/somewhere"),
    ]);
    for link in ["apps/e/data", "apps/f/x"] {
        head.get_mut(link).unwrap().1 = 0o120_777;
    }
    let hash = lab.set_head(&head);
    assert_eq!(lab.move_all(), Moved::default());
    assert_eq!(lab.store.data_sets_in_space(SPACE).unwrap(), []);
    assert_eq!(lab.head_hash(), Some(hash));
    assert_eq!(lab.names(), [""; 0]);
}

#[test]
fn the_fallback_store_moves_and_deletes_nothing() {
    let lab = Lab::new();
    let id = lab.publish("bills", Some("data"));
    let head = lab.set_head(&awkward());
    lab.store.set_degraded();
    let refused = Mover::new(&lab.store, &lab.layout).move_space(SPACE);
    assert_eq!(refused, Err(Reason::StorageFailed));
    assert_eq!(lab.row(&id), None);
    assert_eq!(lab.head_hash(), Some(head));
    assert_eq!(lab.names(), [""; 0]);
}

/// Everything logged by this thread while it is the subscriber.
#[derive(Clone, Default)]
pub(crate) struct Logs(Arc<Mutex<Vec<u8>>>);

impl std::io::Write for Logs {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(buf);
        Ok(buf.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

impl Logs {
    pub fn during<T>(&self, body: impl FnOnce() -> T) -> T {
        let logs = self.clone();
        let subscriber = tracing_subscriber::fmt()
            .with_max_level(tracing::Level::TRACE)
            .with_writer(move || logs.clone())
            .finish();
        tracing::subscriber::with_default(subscriber, body)
    }
    pub fn text(&self) -> String {
        String::from_utf8_lossy(&self.0.lock().unwrap()).into_owned()
    }
}

/// A publish from a machine's image that finds a history an attempt before it left.
#[test]
fn a_publish_from_an_image_is_tried_again() {
    let lab = Lab::new();
    let tree = lab.root.path().join("tree");
    let now = files(&[("a", b"now")]);
    write_tree(&tree.join("workspace/apps/bills/data"), &now);
    let image = lab.root.path().join("turn.ext4");
    let made = std::process::Command::new("mke2fs")
        .args(["-q", "-t", "ext4", "-O", "^has_journal", "-d"])
        .args([&tree, &image])
        .arg("8M")
        .status();
    assert!(made.unwrap().success(), "mke2fs is needed");
    let publish = |id: &str| {
        let pages = lab.store.apps_in_space(SPACE).unwrap();
        let page = pages.iter().find(|p| p.page_id == id).unwrap();
        let files = moving::TurnFiles::Image(image.clone());
        Mover::new(&lab.store, &lab.layout).from_a_turn(page, "apps/bills/data", &files, false)
    };
    let page = lab.publish("bills", Some("data"));
    lab.create(&page, &files(&[("a", b"cut off")]), Cause::NewApp);
    assert_eq!(publish(&page), Ok(Some(Ok(1))));
    assert_eq!(lab.data(&page)["a"].0, b"now");
    assert_eq!(lab.row(&page).unwrap().state, State::Safe);
    assert_eq!(lab.names().len(), 2, "the first file is only set aside");

    // One that can't be read stays, and may hold more than the image.
    let lab_row = "DELETE FROM data_sets";
    lab.store
        .connection
        .lock()
        .unwrap()
        .execute(lab_row, [])
        .unwrap();
    std::fs::write(lab.history_path(&page), b"not a history").unwrap();
    assert_eq!(publish(&page), Ok(Some(Err(Reason::Damaged))));
    assert_eq!(lab.row(&page).unwrap().state, State::Unreadable);
}

/// A turn's copy that can't be finished leaves the one before it whole (DS-R246).
#[test]
fn a_turns_copy_of_a_folder_is_filled_whole_or_not_at_all() {
    let lab = Lab::new();
    let folder = "apps/bills/data";
    let good = lab.set_head(&files(&[
        ("apps/bills/data/a", b"one"),
        ("apps/bills/data/b", b"two"),
    ]));
    let to = lab.root.path().join("3.data");
    let mover = Mover::new(&lab.store, &lab.layout);
    mover.copy_folder(SPACE, &good, folder, &to).unwrap();
    let there = to.join(saved_folder(folder));
    assert_eq!(std::fs::read(there.join("b")).unwrap(), b"two");

    let bad = lab.set_head(&files(&[
        ("apps/bills/data/a", b"new"),
        ("apps/bills/data/b", b"gone chunk"),
    ]));
    let chunks = ChunkStore::new(lab.layout.clone());
    let list = ManifestManager::new(lab.layout.clone(), chunks)
        .get_manifest(SPACE, &bad)
        .unwrap();
    let gone = list.files.iter().find(|f| f.path.ends_with("/b")).unwrap();
    std::fs::remove_file(lab.layout.chunk_path(&gone.chunks[0])).unwrap();
    assert!(mover.copy_folder(SPACE, &bad, folder, &to).is_err());
    assert_eq!(std::fs::read(there.join("a")).unwrap(), b"one");
    assert_eq!(std::fs::read(there.join("b")).unwrap(), b"two");
}
