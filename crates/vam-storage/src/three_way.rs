//! The three-way compare of a background job's files (BG-R23).
//!
//! A background job starts from a copy of the main Space's files (the **base**). When the job
//! is reviewed, and again when it is applied, vamd compares three file lists, path by path,
//! outside the host's `.vam/` and the guest's `workspace/.vam/`: the **base** (the main Space's HEAD when the copy was made), the
//! **copy** (the copy's HEAD now) and **main** (the main Space's HEAD now).
//!
//! A path is the same on two sides when both have it with the same chunk list, which is the
//! same content (chunks are addressed by their hash), or when both lack it. The compare never
//! looks at a manifest hash: a manifest also carries the conversation under `.vam/`, the
//! workspace id and a timestamp, so two manifests of equal files differ. Mode and size are not
//! part of "same"; the chunk list says it all.
//!
//! | Copy vs base | Main vs base | Result |
//! |---|---|---|
//! | same | any | keep main (not listed) |
//! | added, changed or deleted | same | take the copy's version, or delete ([`Change`]) |
//! | changed or added | changed or added to the same content | keep main (not listed) |
//! | deleted | deleted | keep main (not listed) |
//! | anything else | | a conflict |

use crate::manifest::ManifestFile;
use std::collections::BTreeMap;

/// What the copy did to a path.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChangeKind {
    Added,
    Changed,
    Deleted,
}

impl ChangeKind {
    /// `added`, `changed` or `deleted`.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Added => "added",
            Self::Changed => "changed",
            Self::Deleted => "deleted",
        }
    }
}

/// One file the copy changes in main.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Change {
    pub path: String,
    pub kind: ChangeKind,
    /// The copy's size of the file; 0 for a deleted one.
    pub size_bytes: u64,
}

/// The files to take from the copy, and the paths where both sides changed differently.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ThreeWay {
    /// Sorted by path.
    pub changes: Vec<Change>,
    /// Sorted by path. Apply is refused while there is one.
    pub conflicts: Vec<String>,
}

/// Whether a path is the user's: not the host's `.vam` at the top of the Space (conversations,
/// board notes) and not the guest's `workspace/.vam` (the agent's observation log and package
/// state, which every run of the Space writes). Both are the host's own and never compared.
fn outside_vam(path: &str) -> bool {
    path != ".vam"
        && !path.starts_with(".vam/")
        && path != "workspace/.vam"
        && !path.starts_with("workspace/.vam/")
}

fn by_path(files: &[ManifestFile]) -> BTreeMap<&str, &ManifestFile> {
    files
        .iter()
        .filter(|f| outside_vam(&f.path))
        .map(|f| (f.path.as_str(), f))
        .collect()
}

fn same(a: Option<&&ManifestFile>, b: Option<&&ManifestFile>) -> bool {
    match (a, b) {
        (None, None) => true,
        (Some(a), Some(b)) => a.chunks == b.chunks,
        _ => false,
    }
}

/// Compares the file lists of `base`, `copy` and `main` (see the module docs).
pub fn three_way(base: &[ManifestFile], copy: &[ManifestFile], main: &[ManifestFile]) -> ThreeWay {
    let (base, copy, main) = (by_path(base), by_path(copy), by_path(main));
    let mut paths: Vec<&str> = base
        .keys()
        .chain(copy.keys())
        .chain(main.keys())
        .copied()
        .collect();
    paths.sort_unstable();
    paths.dedup();

    let mut out = ThreeWay::default();
    for path in paths {
        let (b, c, m) = (base.get(path), copy.get(path), main.get(path));
        if same(c, b) {
            continue; // the copy left it alone: main keeps its own
        }
        if same(m, b) {
            let (kind, size_bytes) = match (b, c) {
                (_, None) => (ChangeKind::Deleted, 0),
                (None, Some(c)) => (ChangeKind::Added, c.size_bytes),
                (Some(_), Some(c)) => (ChangeKind::Changed, c.size_bytes),
            };
            out.changes.push(Change {
                path: path.to_string(),
                kind,
                size_bytes,
            });
        } else if same(c, m) {
            continue; // both sides reached the same content (or both deleted it)
        } else {
            out.conflicts.push(path.to_string());
        }
    }
    out
}

/// Why a set of [`Change`]s cannot be written into the main Space's files.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ApplyError {
    /// A change names a path that is not a plain relative path outside `.vam/`. The compare never
    /// makes one (it skips `.vam/` and a manifest path is checked when it is committed); this
    /// is the last line before anything is written.
    UnsafePath(String),
    /// A change takes a file from the copy that the copy does not have.
    MissingInCopy(String),
    /// A file would sit where a folder is needed, or the other way round: a path and one under
    /// it. The listed paths cannot both exist, so none is written.
    Collision(Vec<String>),
}

impl std::fmt::Display for ApplyError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::UnsafePath(p) => write!(f, "'{}' is not a path the apply may write", p),
            Self::MissingInCopy(p) => write!(f, "'{}' is not in the copy", p),
            Self::Collision(paths) => {
                write!(
                    f,
                    "a file and a folder would share a name: {}",
                    paths.join(", ")
                )
            }
        }
    }
}

impl std::error::Error for ApplyError {}

/// The main Space's file list with `changes` applied: each change takes the copy's entry for its
/// path (added or changed) or removes the path (deleted); every other entry, `.vam/` included,
/// is main's own, untouched. Only paths named by `changes` are touched, each checked first: a
/// plain relative path (no empty, `.` or `..` part, no NUL, not absolute) that is not `.vam` or
/// under `.vam/`. The result is sorted by path and has no path that is a folder of another
/// ([`ApplyError::Collision`]).
pub fn apply_changes(
    main: &[ManifestFile],
    copy: &[ManifestFile],
    changes: &[Change],
) -> Result<Vec<ManifestFile>, ApplyError> {
    let mut files: BTreeMap<String, ManifestFile> =
        main.iter().map(|f| (f.path.clone(), f.clone())).collect();
    let copy: BTreeMap<&str, &ManifestFile> = copy.iter().map(|f| (f.path.as_str(), f)).collect();
    for change in changes {
        if crate::path::validate_manifest_path(&change.path).is_err() || !outside_vam(&change.path)
        {
            return Err(ApplyError::UnsafePath(
                change.path.chars().take(120).collect(),
            ));
        }
        match change.kind {
            ChangeKind::Deleted => {
                files.remove(&change.path);
            }
            ChangeKind::Added | ChangeKind::Changed => {
                let Some(file) = copy.get(change.path.as_str()) else {
                    return Err(ApplyError::MissingInCopy(
                        change.path.chars().take(120).collect(),
                    ));
                };
                files.insert(change.path.clone(), (*file).clone());
            }
        }
    }
    // A path and a path under it cannot both be files: every folder part of a path is looked up.
    let mut clashes: Vec<String> = Vec::new();
    for path in files.keys() {
        let mut end = 0;
        while let Some(slash) = path[end..].find('/') {
            end += slash;
            let folder = &path[..end];
            if files.contains_key(folder) && !clashes.iter().any(|c| c == folder) {
                clashes.push(folder.to_string());
            }
            end += 1;
        }
    }
    if !clashes.is_empty() {
        clashes.sort();
        clashes.dedup();
        return Err(ApplyError::Collision(clashes));
    }
    Ok(files.into_values().collect())
}

/// A copy's fresh file list after Ask for changes (BG-R42, R43).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Rebuilt {
    /// The new list, sorted by path: main's latest files outside `.vam/` and `workspace/.vam/`
    /// with the copy's changes put back on top, and the copy's own `.vam/` and `workspace/.vam/`
    /// entries.
    pub files: Vec<ManifestFile>,
    /// Paths where the main Space changed the same file differently, or put a file where the copy
    /// needs a folder (or the reverse): the copy's version was kept. Sorted.
    pub overlaps: Vec<String>,
    /// How many paths the copy changed against the base (the job's own changes, kept).
    pub kept: usize,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Side {
    Main,
    Copy,
}

/// The copy's new file list over the main Space's latest files (BG-R42, R43): every path the
/// copy changed against `base` takes the copy's version (or is removed where the copy deleted
/// it); every other path outside `.vam/` is main's; the copy's own `.vam/` and `workspace/.vam/`
/// entries come from the copy. A path both sides changed to different content is an overlap, and
/// so is a file on one side where the other needs a folder: the copy's path stays, main's goes.
/// Pure: no chunk is read or written.
pub fn rebuild_copy(
    base: &[ManifestFile],
    copy: &[ManifestFile],
    main: &[ManifestFile],
) -> Rebuilt {
    let (b_map, c_map, m_map) = (by_path(base), by_path(copy), by_path(main));
    let mut paths: Vec<&str> = b_map
        .keys()
        .chain(c_map.keys())
        .chain(m_map.keys())
        .copied()
        .collect();
    paths.sort_unstable();
    paths.dedup();

    let mut files: BTreeMap<String, (ManifestFile, Side)> = BTreeMap::new();
    let mut overlaps: Vec<String> = Vec::new();
    let mut kept = 0usize;
    for path in paths {
        let (b, c, m) = (b_map.get(path), c_map.get(path), m_map.get(path));
        if same(c, b) {
            // The copy left it alone: main's own (nothing when main has none).
            if let Some(m) = m {
                files.insert(path.to_string(), ((**m).clone(), Side::Main));
            }
            continue;
        }
        kept += 1;
        if !same(m, b) && !same(c, m) {
            overlaps.push(path.to_string());
        }
        if let Some(c) = c {
            files.insert(path.to_string(), ((**c).clone(), Side::Copy));
        }
    }
    // The copy's own `.vam/` and `workspace/.vam/`: its conversation and notes, never main's.
    for f in copy.iter().filter(|f| !outside_vam(&f.path)) {
        files.insert(f.path.clone(), (f.clone(), Side::Copy));
    }
    // A file where the other side needs a folder: the copy's path is kept.
    let mut drop: Vec<String> = Vec::new();
    for (path, (_, side)) in &files {
        let mut end = 0;
        while let Some(slash) = path[end..].find('/') {
            end += slash;
            let folder = &path[..end];
            if let Some((_, folder_side)) = files.get(folder) {
                match (*folder_side, *side) {
                    (Side::Main, Side::Copy) => drop.push(folder.to_string()),
                    (Side::Copy, Side::Main) => drop.push(path.clone()),
                    _ => {
                        end += 1;
                        continue;
                    }
                }
                overlaps.push(folder.to_string());
            }
            end += 1;
        }
    }
    for path in drop {
        files.remove(&path);
    }
    overlaps.sort();
    overlaps.dedup();
    Rebuilt {
        files: files.into_values().map(|(f, _)| f).collect(),
        overlaps,
        kept,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn file(path: &str, chunks: &[&str]) -> ManifestFile {
        ManifestFile {
            path: path.to_string(),
            size_bytes: chunks.len() as u64 * 10,
            mode_permissions: 0o100644,
            chunks: chunks.iter().map(|c| c.to_string()).collect(),
        }
    }

    /// The table of BG-R23, one path per row. Each side is the file's chunk list, `None` when
    /// the side lacks the path.
    #[test]
    fn apply_three_way_table() {
        type Side = Option<&'static [&'static str]>;
        type Row = (&'static str, Side, Side, Side, Option<ChangeKind>, bool);
        let rows: &[Row] = &[
            // path, base, copy, main, expected change, expected conflict
            (
                "untouched.txt",
                Some(&["a"]),
                Some(&["a"]),
                Some(&["a"]),
                None,
                false,
            ),
            (
                "main-only.txt",
                Some(&["a"]),
                Some(&["a"]),
                Some(&["m"]),
                None,
                false,
            ),
            (
                "main-deleted.txt",
                Some(&["a"]),
                Some(&["a"]),
                None,
                None,
                false,
            ),
            ("main-added.txt", None, None, Some(&["m"]), None, false),
            (
                "copy-changed.txt",
                Some(&["a"]),
                Some(&["c"]),
                Some(&["a"]),
                Some(ChangeKind::Changed),
                false,
            ),
            (
                "copy-added.txt",
                None,
                Some(&["c"]),
                None,
                Some(ChangeKind::Added),
                false,
            ),
            (
                "copy-deleted.txt",
                Some(&["a"]),
                None,
                Some(&["a"]),
                Some(ChangeKind::Deleted),
                false,
            ),
            (
                "both-same.txt",
                Some(&["a"]),
                Some(&["x"]),
                Some(&["x"]),
                None,
                false,
            ),
            (
                "both-added-same.txt",
                None,
                Some(&["x"]),
                Some(&["x"]),
                None,
                false,
            ),
            ("both-deleted.txt", Some(&["a"]), None, None, None, false),
            (
                "both-differ.txt",
                Some(&["a"]),
                Some(&["c"]),
                Some(&["m"]),
                None,
                true,
            ),
            (
                "both-added-differ.txt",
                None,
                Some(&["c"]),
                Some(&["m"]),
                None,
                true,
            ),
            (
                "copy-deleted-main-changed.txt",
                Some(&["a"]),
                None,
                Some(&["m"]),
                None,
                true,
            ),
            (
                "copy-changed-main-deleted.txt",
                Some(&["a"]),
                Some(&["c"]),
                None,
                None,
                true,
            ),
        ];
        let side = |pick: fn(&Row) -> Side| {
            rows.iter()
                .filter_map(|r| pick(r).map(|chunks| file(r.0, chunks)))
                .collect::<Vec<_>>()
        };
        let (base, copy, main) = (side(|r| r.1), side(|r| r.2), side(|r| r.3));
        let got = three_way(&base, &copy, &main);
        for row in rows {
            let change = got.changes.iter().find(|c| c.path == row.0);
            assert_eq!(change.map(|c| c.kind), row.4, "{}", row.0);
            assert_eq!(got.conflicts.iter().any(|p| p == row.0), row.5, "{}", row.0);
        }
        // Sorted, and a deleted file has no size.
        let paths: Vec<_> = got.changes.iter().map(|c| c.path.as_str()).collect();
        let mut sorted = paths.clone();
        sorted.sort_unstable();
        assert_eq!(paths, sorted);
        let deleted = got.changes.iter().find(|c| c.path == "copy-deleted.txt");
        assert_eq!(deleted.map(|c| c.size_bytes), Some(0));
        let added = got.changes.iter().find(|c| c.path == "copy-added.txt");
        assert_eq!(added.map(|c| c.size_bytes), Some(10));
    }

    #[test]
    fn the_compare_ignores_the_host_vam_folder_and_mode() {
        let base = vec![
            file(".vam/threads/t/log", &["a"]),
            file("notes.txt", &["n"]),
        ];
        let mut copy = base.clone();
        copy[0].chunks = vec!["other".into()];
        copy.push(file(".vam", &["x"]));
        copy[1].mode_permissions = 0o100755;
        let main = vec![
            file(".vam/threads/t/log", &["m"]),
            file("notes.txt", &["n"]),
        ];
        assert_eq!(three_way(&base, &copy, &main), ThreeWay::default());
    }

    #[test]
    fn the_compare_ignores_the_guest_vam_folder_inside_workspace() {
        let base = vec![file("workspace/notes.txt", &["n"])];
        let copy = vec![
            file("workspace/notes.txt", &["n"]),
            file("workspace/.vam/agent/observations.jsonl", &["copy"]),
        ];
        let main = vec![
            file("workspace/notes.txt", &["n"]),
            file("workspace/.vam/agent/observations.jsonl", &["main"]),
        ];
        assert_eq!(three_way(&base, &copy, &main), ThreeWay::default());
        // A file that only looks like it is still compared.
        let copy = vec![file("workspace/.vamx/a", &["c"])];
        assert_eq!(three_way(&[], &copy, &[]).changes.len(), 1);
        // And the apply never writes under it.
        let copy = vec![file("workspace/.vam/agent/x", &["c"])];
        let got = apply_changes(
            &[],
            &copy,
            &[change("workspace/.vam/agent/x", ChangeKind::Added)],
        );
        assert!(matches!(got, Err(ApplyError::UnsafePath(_))));
    }

    #[test]
    fn a_missing_base_makes_every_copy_file_an_addition() {
        let copy = vec![file("a.txt", &["a"]), file("b.txt", &["b"])];
        let got = three_way(&[], &copy, &[]);
        assert_eq!(got.changes.len(), 2);
        assert!(got.changes.iter().all(|c| c.kind == ChangeKind::Added));
        assert!(got.conflicts.is_empty());
    }

    fn change(path: &str, kind: ChangeKind) -> Change {
        Change {
            path: path.to_string(),
            kind,
            size_bytes: 0,
        }
    }

    #[test]
    fn apply_changes_takes_only_the_named_paths_and_keeps_main_vam() {
        let main = vec![
            file(".vam/threads/t/log", &["m"]),
            file("keep.txt", &["k"]),
            file("gone.txt", &["g"]),
            file("edit.txt", &["old"]),
        ];
        let copy = vec![
            file("keep.txt", &["other"]),
            file("edit.txt", &["new"]),
            file("new.txt", &["n"]),
            file(".vam/threads/t/log", &["copy"]),
        ];
        let changes = vec![
            change("edit.txt", ChangeKind::Changed),
            change("gone.txt", ChangeKind::Deleted),
            change("new.txt", ChangeKind::Added),
        ];
        let got = apply_changes(&main, &copy, &changes).unwrap();
        let by: Vec<(&str, &[String])> = got
            .iter()
            .map(|f| (f.path.as_str(), f.chunks.as_slice()))
            .collect();
        assert_eq!(
            by,
            vec![
                (".vam/threads/t/log", &["m".to_string()][..]),
                ("edit.txt", &["new".to_string()][..]),
                ("keep.txt", &["k".to_string()][..]),
                ("new.txt", &["n".to_string()][..]),
            ]
        );
    }

    #[test]
    fn apply_changes_refuses_unsafe_paths_and_missing_files() {
        let copy = vec![file("a.txt", &["a"])];
        for bad in [
            "../x", "/abs", "a//b", "./a", ".vam/x", ".vam", "a/../b", "",
        ] {
            let got = apply_changes(&[], &copy, &[change(bad, ChangeKind::Added)]);
            assert!(matches!(got, Err(ApplyError::UnsafePath(_))), "{bad:?}");
        }
        let got = apply_changes(&[], &copy, &[change("b.txt", ChangeKind::Added)]);
        assert!(matches!(got, Err(ApplyError::MissingInCopy(_))));
    }

    #[test]
    fn apply_changes_refuses_a_file_where_a_folder_is_needed() {
        let main = vec![file("notes", &["n"]), file("a-x/f", &["x"])];
        let copy = vec![file("notes/today.txt", &["t"])];
        let got = apply_changes(
            &main,
            &copy,
            &[change("notes/today.txt", ChangeKind::Added)],
        );
        assert_eq!(got, Err(ApplyError::Collision(vec!["notes".to_string()])));
        // A sibling that sorts between the two does not hide it.
        let main = vec![file("a", &["n"]), file("a-b", &["b"])];
        let copy = vec![file("a/c", &["c"])];
        let got = apply_changes(&main, &copy, &[change("a/c", ChangeKind::Added)]);
        assert_eq!(got, Err(ApplyError::Collision(vec!["a".to_string()])));
    }

    #[test]
    fn rebuild_copy_keeps_its_changes_over_latest_main() {
        let base = vec![
            file("same.txt", &["s"]),
            file("copy-edit.txt", &["a"]),
            file("copy-gone.txt", &["g"]),
            file("main-edit.txt", &["m0"]),
        ];
        let copy = vec![
            file(".vam/threads/t/log", &["copy-log"]),
            file("workspace/.vam/agent/obs", &["copy-obs"]),
            file("same.txt", &["s"]),
            file("copy-edit.txt", &["c"]),
            file("copy-new.txt", &["n"]),
            file("main-edit.txt", &["m0"]),
        ];
        let main = vec![
            file(".vam/threads/t/log", &["main-log"]),
            file("workspace/.vam/agent/obs", &["main-obs"]),
            file("same.txt", &["s"]),
            file("copy-edit.txt", &["a"]),
            file("copy-gone.txt", &["g"]),
            file("main-edit.txt", &["m1"]),
            file("main-new.txt", &["x"]),
        ];
        let got = rebuild_copy(&base, &copy, &main);
        let by: BTreeMap<&str, &[String]> = got
            .files
            .iter()
            .map(|f| (f.path.as_str(), f.chunks.as_slice()))
            .collect();
        let chunk = |c: &str| vec![c.to_string()];
        // The copy's own `.vam` entries, never main's.
        assert_eq!(by[".vam/threads/t/log"], chunk("copy-log").as_slice());
        assert_eq!(by["workspace/.vam/agent/obs"], chunk("copy-obs").as_slice());
        // The copy's changes sit on top: edited, added, deleted.
        assert_eq!(by["copy-edit.txt"], chunk("c").as_slice());
        assert_eq!(by["copy-new.txt"], chunk("n").as_slice());
        assert!(!by.contains_key("copy-gone.txt"));
        // Main's latest files everywhere else.
        assert_eq!(by["main-edit.txt"], chunk("m1").as_slice());
        assert_eq!(by["main-new.txt"], chunk("x").as_slice());
        assert_eq!(by["same.txt"], chunk("s").as_slice());
        // Three paths are the copy's own changes; none was changed on both sides.
        assert_eq!(got.kept, 3);
        assert!(got.overlaps.is_empty());
        let paths: Vec<_> = got.files.iter().map(|f| f.path.as_str()).collect();
        let mut sorted = paths.clone();
        sorted.sort_unstable();
        assert_eq!(paths, sorted);
    }

    #[test]
    fn rebuild_lists_overlaps_copy_wins() {
        let base = vec![
            file("both.txt", &["a"]),
            file("copy-gone-main-edit.txt", &["a"]),
            file("copy-edit-main-gone.txt", &["a"]),
            file("same-both.txt", &["a"]),
        ];
        let copy = vec![
            file("both.txt", &["c"]),
            file("same-both.txt", &["x"]),
            file("copy-edit-main-gone.txt", &["c"]),
            file("added.txt", &["c"]),
            file("notes/today.txt", &["t"]),
            file("plain", &["p"]),
        ];
        let main = vec![
            file("both.txt", &["m"]),
            file("copy-gone-main-edit.txt", &["m"]),
            file("same-both.txt", &["x"]),
            file("added.txt", &["m"]),
            // A file where the copy needs a folder, and the reverse.
            file("notes", &["n"]),
            file("plain/inner.txt", &["i"]),
        ];
        let got = rebuild_copy(&base, &copy, &main);
        assert_eq!(
            got.overlaps,
            vec![
                "added.txt",
                "both.txt",
                "copy-edit-main-gone.txt",
                "copy-gone-main-edit.txt",
                "notes",
                "plain",
            ]
        );
        let by: BTreeMap<&str, &[String]> = got
            .files
            .iter()
            .map(|f| (f.path.as_str(), f.chunks.as_slice()))
            .collect();
        let chunk = |c: &str| vec![c.to_string()];
        // The copy's version wins on every overlap.
        assert_eq!(by["both.txt"], chunk("c").as_slice());
        assert_eq!(by["added.txt"], chunk("c").as_slice());
        assert_eq!(by["copy-edit-main-gone.txt"], chunk("c").as_slice());
        assert!(!by.contains_key("copy-gone-main-edit.txt"));
        // Same content on both sides is not an overlap.
        assert_eq!(by["same-both.txt"], chunk("x").as_slice());
        // A file and a folder never share a name: the copy's path stays, main's goes.
        assert_eq!(by["notes/today.txt"], chunk("t").as_slice());
        assert!(!by.contains_key("notes"));
        assert_eq!(by["plain"], chunk("p").as_slice());
        assert!(!by.contains_key("plain/inner.txt"));
        // The result can be written as a manifest: no file is a folder of another.
        let clash = got.files.iter().any(|f| {
            got.files
                .iter()
                .any(|g| g.path.starts_with(&format!("{}/", f.path)))
        });
        assert!(!clash);
    }
}
