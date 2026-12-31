use std::collections::BTreeMap;
use std::fs;
use std::os::unix::fs::{symlink, MetadataExt, PermissionsExt};

use tempfile::TempDir;
use vam_spec::v1::NewFolderFile;

use super::*;
use crate::primitives::{AGENT_GID, AGENT_UID};

/// Whether the write takes the agent's user here: root, and not a process guest.
fn as_root() -> bool {
    // SAFETY: geteuid has no preconditions.
    !cfg!(feature = "process-guest") && unsafe { libc::geteuid() == 0 }
}

/// Gives a path to the agent's user, as the guest's boot does with the workspace.
fn give(path: &Path) {
    if as_root() {
        std::os::unix::fs::lchown(path, Some(AGENT_UID), Some(AGENT_GID)).unwrap();
    }
}

fn workspace() -> TempDir {
    let dir = tempfile::tempdir().unwrap();
    give(dir.path());
    dir
}

fn request(folder: &str, files: &[(&str, &str)]) -> PutNewFolderRequest {
    PutNewFolderRequest {
        folder: folder.to_string(),
        files: files
            .iter()
            .map(|(name, content)| NewFolderFile {
                name: (*name).to_string(),
                content: content.as_bytes().to_vec(),
            })
            .collect(),
    }
}

fn app(folder: &str) -> PutNewFolderRequest {
    request(
        folder,
        &[
            ("app.blocks", "screen"),
            ("changes/001-due.sql", "alter"),
            ("changes/002-who.sql", "alter"),
            ("logic/due.js", "js"),
            ("screens/people.blocks", "people"),
        ],
    )
}

async fn put(dir: &TempDir, req: PutNewFolderRequest) -> Result<(), PutFolderError> {
    put_new_folder_in(dir.path().to_path_buf(), req).await
}

/// Every path below `at`, with its content, or `->target` for a link and `/` for a folder.
fn tree(at: &Path) -> BTreeMap<String, String> {
    fn walk(at: &Path, rel: &str, out: &mut BTreeMap<String, String>) {
        for entry in fs::read_dir(at).unwrap() {
            let entry = entry.unwrap();
            let name = format!("{rel}{}", entry.file_name().to_string_lossy());
            let kind = entry.file_type().unwrap();
            if kind.is_symlink() {
                let to = fs::read_link(entry.path()).unwrap();
                out.insert(name, format!("->{}", to.display()));
            } else if kind.is_dir() {
                out.insert(name.clone(), "/".to_string());
                walk(&entry.path(), &format!("{name}/"), out);
            } else {
                out.insert(name, fs::read_to_string(entry.path()).unwrap());
            }
        }
    }
    let mut out = BTreeMap::new();
    walk(at, "", &mut out);
    out
}

#[tokio::test]
async fn a_new_folder_has_all_files_and_is_the_agents() {
    let dir = workspace();
    put(&dir, app("apps/snack-money")).await.unwrap();
    let want = [
        ("apps", "/"),
        ("apps/snack-money", "/"),
        ("apps/snack-money/app.blocks", "screen"),
        ("apps/snack-money/changes", "/"),
        ("apps/snack-money/changes/001-due.sql", "alter"),
        ("apps/snack-money/changes/002-who.sql", "alter"),
        ("apps/snack-money/logic", "/"),
        ("apps/snack-money/logic/due.js", "js"),
        ("apps/snack-money/screens", "/"),
        ("apps/snack-money/screens/people.blocks", "people"),
    ];
    let want: BTreeMap<_, _> = want
        .iter()
        .map(|(a, b)| (a.to_string(), b.to_string()))
        .collect();
    assert_eq!(tree(dir.path()), want);
    for path in want.keys() {
        let found = fs::metadata(dir.path().join(path)).unwrap();
        let mode = if found.is_dir() { 0o755 } else { 0o644 };
        assert_eq!(found.permissions().mode() & 0o7777, mode, "{path}");
        if as_root() {
            assert_eq!((found.uid(), found.gid()), (AGENT_UID, AGENT_GID), "{path}");
        }
    }
}

#[tokio::test]
async fn what_has_the_name_stays_and_nothing_is_written() {
    let dir = workspace();
    let apps = dir.path().join("apps");
    for made in [apps.clone(), apps.join("empty"), apps.join("full")] {
        fs::create_dir(&made).unwrap();
        give(&made);
    }
    fs::write(apps.join("full/app.blocks"), "mine").unwrap();
    fs::write(apps.join("file"), "mine").unwrap();
    symlink("nowhere", apps.join("dangling")).unwrap();
    let before = tree(dir.path());
    for name in ["empty", "full", "file", "dangling"] {
        let got = put(&dir, app(&format!("apps/{name}"))).await;
        assert_eq!(got, Err(PutFolderError::Exists), "{name}");
    }
    assert_eq!(tree(dir.path()), before);
}

#[tokio::test]
async fn a_link_on_the_way_is_not_followed() {
    let dir = workspace();
    let elsewhere = workspace();
    symlink(elsewhere.path(), dir.path().join("apps")).unwrap();
    let got = put(&dir, app("apps/todo")).await;
    assert!(matches!(got, Err(PutFolderError::Blocked(_))), "{got:?}");
    assert!(tree(elsewhere.path()).is_empty());

    // `apps` as a file is no way either.
    let dir = workspace();
    fs::write(dir.path().join("apps"), "mine").unwrap();
    let got = put(&dir, app("apps/todo")).await;
    assert!(matches!(got, Err(PutFolderError::Blocked(_))), "{got:?}");
}

#[tokio::test]
async fn only_an_apps_folder_and_an_apps_files_are_taken() {
    let dir = workspace();
    let folders = [
        "",
        "apps",
        "apps/",
        "apps/..",
        "apps/a/b",
        "apps/../x",
        "../apps/x",
        "/apps/x",
        "other/x",
        "apps/.hidden",
        "apps/Todo",
        "apps/x\0y",
        "apps//x",
    ];
    let too_long = format!("apps/{}", "a".repeat(65));
    for folder in folders.iter().copied().chain([too_long.as_str()]) {
        let got = put(&dir, app(folder)).await;
        assert!(matches!(got, Err(PutFolderError::Invalid(_))), "{folder:?}");
    }
    let names = [
        "",
        "../app.blocks",
        "changes/../../x.sql",
        "/etc/passwd",
        "data/app.db",
        "notes.txt",
        "changes/1-a.sql",
        "changes",
        ".env",
    ];
    for name in names {
        let got = put(&dir, request("apps/x", &[("app.blocks", "s"), (name, "s")])).await;
        assert!(matches!(got, Err(PutFolderError::Invalid(_))), "{name:?}");
    }
    let large = "x".repeat(app_files::MAX_NEW_FOLDER_BYTES);
    for req in [
        request("apps/x", &[]),
        request("apps/x", &[("app.blocks", "a"), ("app.blocks", "b")]),
        request("apps/x", &[("app.blocks", &large)]),
    ] {
        let got = put(&dir, req).await;
        assert!(matches!(got, Err(PutFolderError::Invalid(_))), "{got:?}");
    }
    assert!(tree(dir.path()).is_empty());
}

/// What a write leaves when `step` does this, run as the guest runs it.
fn stepped(
    dir: &TempDir,
    mut step: impl FnMut(Step<'_>) -> std::io::Result<()> + Send,
) -> Result<(), PutFolderError> {
    let req = app("apps/todo");
    std::thread::scope(|scope| {
        scope
            .spawn(move || {
                become_agent()?;
                write(dir.path(), "todo", &req, &mut step)
            })
            .join()
            .unwrap()
    })
}

#[test]
fn a_full_disk_leaves_nothing() {
    let dir = workspace();
    let got = stepped(&dir, |step| match step {
        Step::Wrote("changes/001-due.sql") => Err(std::io::Error::from_raw_os_error(libc::ENOSPC)),
        _ => Ok(()),
    });
    assert_eq!(got, Err(PutFolderError::Full));
    assert!(tree(dir.path()).is_empty());
}

#[test]
fn a_folder_that_appears_before_the_rename_stays_empty_and_nothing_is_left() {
    let dir = workspace();
    let target = dir.path().join("apps/todo");
    let got = stepped(&dir, |step| {
        if let Step::Named = step {
            fs::create_dir(&target)?;
        }
        Ok(())
    });
    assert_eq!(got, Err(PutFolderError::Exists));
    let left: Vec<_> = tree(dir.path()).into_keys().collect();
    assert_eq!(left, ["apps", "apps/todo"]);
}

#[test]
fn a_link_put_in_place_of_the_staging_folder_is_not_taken_for_it() {
    let dir = workspace();
    let elsewhere = workspace();
    let apps = dir.path().join("apps");
    let got = stepped(&dir, |step| {
        if let Step::Named = step {
            let staging = fs::read_dir(&apps)?.next().unwrap()?.path();
            fs::rename(&staging, dir.path().join("moved"))?;
            symlink(elsewhere.path(), &staging)?;
        }
        Ok(())
    });
    assert!(matches!(got, Err(PutFolderError::Blocked(_))), "{got:?}");
    assert!(tree(elsewhere.path()).is_empty());
}

/// Only root can give the thread another user, so elsewhere there is nothing to see.
#[tokio::test]
async fn it_writes_no_more_than_the_agent_could() {
    if !as_root() {
        return;
    }
    let dir = workspace();
    fs::create_dir(dir.path().join("apps")).unwrap();
    let got = put(&dir, app("apps/todo")).await;
    assert!(matches!(got, Err(PutFolderError::Failed(_))), "{got:?}");
}
