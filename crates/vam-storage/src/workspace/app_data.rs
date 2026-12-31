//! App data in a session: it is put into the machine's folder or disk image from its own history
//! and read back from there, and no saved file list ever holds it (DS-R216 to R218, R234, R235).

use std::collections::BTreeMap;
use std::fs;
use std::io::{ErrorKind, Read};
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use super::{Drive9Backend, WorkspaceManager};
use crate::error::{io_at, Drive9Error};
use crate::history_file::DataInput;
use crate::image_read::{
    content_io_error, normalised_file_mode, ImageEntry, ImageEntryKind, ImageLimits, ImageVisitor,
};

/// Names the data folders of a workspace's data sets, such as `workspace/apps/bills/data`.
pub type DataFolders = Arc<dyn Fn(&str) -> Result<Vec<String>, Drive9Error> + Send + Sync>;

/// Names the data folders of the apps that moved out of a workspace into their own place, as
/// manifests name them, each with the unix second of its move.
pub type MovedFolders = Arc<dyn Fn(&str) -> Result<Vec<(String, i64)>, Drive9Error> + Send + Sync>;

/// Up to here a folder is written into a ready image. A larger one would eat the room the guest
/// has, and a new image is made for it.
const PUT_MAX_BYTES: u64 = 16 * 1024 * 1024;
const PUT_MAX_FILES: usize = 2_000;

/// A folder that goes into a session before its machine runs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DataIn {
    /// As manifests name it, such as `workspace/apps/bills/data`.
    pub folder: String,
    /// Its files on this machine, on the volume of the session. They are gone afterwards.
    pub source: PathBuf,
}

/// Which state of a session its app data is read from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DataFrom {
    /// The machine's folder or image as it is.
    Live,
    /// The copy that belongs to this turn commit.
    Turn(u32),
}

/// The plain files of a folder by their path in it.
type Files = BTreeMap<String, (PathBuf, u64, u32)>;

fn files_of(root: &Path) -> std::io::Result<Files> {
    fn walk(dir: &Path, rel: &str, out: &mut Files) -> std::io::Result<()> {
        for entry in fs::read_dir(dir)? {
            let entry = entry?;
            let name = entry.file_name().into_string();
            let name = name.map_err(|_| std::io::Error::from(ErrorKind::InvalidData))?;
            let path = entry.path();
            let meta = fs::symlink_metadata(&path)?;
            if meta.is_dir() {
                walk(&path, &format!("{rel}{name}/"), out)?;
            } else if meta.is_file() {
                let mode = normalised_file_mode((meta.permissions().mode() & 0o777) as u16);
                out.insert(format!("{rel}{name}"), (path, meta.len(), mode));
            }
        }
        Ok(())
    }
    let mut out = Files::new();
    walk(root, "", &mut out)?;
    Ok(out)
}

/// Compares folders of an image with folders of this machine.
struct Compare<'a> {
    folders: Vec<(&'a str, Files)>,
    differs: bool,
}

impl Compare<'_> {
    fn find(&mut self, path: &str) -> Option<(usize, String)> {
        self.folders.iter().enumerate().find_map(|(i, (f, _))| {
            let rel = path.strip_prefix(f)?.strip_prefix('/')?;
            Some((i, rel.to_string()))
        })
    }
}

impl ImageVisitor for Compare<'_> {
    fn wants_content(&mut self, entry: &ImageEntry) -> bool {
        !self.differs && entry.kind == ImageEntryKind::File && self.find(&entry.path).is_some()
    }

    fn visit(
        &mut self,
        entry: &ImageEntry,
        content: Option<&mut dyn Read>,
    ) -> Result<(), Drive9Error> {
        let Some((folder, rel)) = self.find(&entry.path) else {
            return Ok(());
        };
        if self.differs || entry.kind == ImageEntryKind::Dir {
            return Ok(());
        }
        let expected = self.folders[folder].1.remove(&rel);
        let (Some((path, size, mode)), Some(content)) = (expected, content) else {
            self.differs = true;
            return Ok(());
        };
        if entry.size != size || normalised_file_mode(entry.mode as u16) != mode {
            self.differs = true;
            return Ok(());
        }
        let mut host = fs::File::open(path)?;
        let (mut want, mut have) = (vec![0; 64 * 1024], vec![0; 64 * 1024]);
        let mut left = size;
        while left > 0 {
            let n = usize::try_from(left).unwrap_or(usize::MAX).min(want.len());
            host.read_exact(&mut want[..n])?;
            content
                .read_exact(&mut have[..n])
                .map_err(content_io_error)?;
            if want[..n] != have[..n] {
                self.differs = true;
                return Ok(());
            }
            left -= n as u64;
        }
        Ok(())
    }
}

/// Copies the plain files of a folder. A link is not followed and not copied.
fn copy_plain(from: &Path, to: &Path) -> std::io::Result<()> {
    fs::create_dir_all(to)?;
    for entry in fs::read_dir(from)? {
        let entry = entry?;
        let (path, to) = (entry.path(), to.join(entry.file_name()));
        let kind = entry.file_type()?;
        if kind.is_dir() {
            copy_plain(&path, &to)?;
        } else if kind.is_file() {
            let mut from = fs::OpenOptions::new()
                .read(true)
                .custom_flags(libc::O_NOFOLLOW)
                .open(&path)?;
            let mut copy = fs::File::create(&to)?;
            std::io::copy(&mut from, &mut copy)?;
            copy.set_permissions(from.metadata()?.permissions())?;
        }
    }
    Ok(())
}

fn is_plain_dir(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok_and(|m| m.is_dir())
}

fn remove(path: &Path) -> std::io::Result<bool> {
    let gone = match fs::symlink_metadata(path) {
        Ok(meta) if meta.is_dir() => fs::remove_dir_all(path),
        Ok(_) => fs::remove_file(path),
        Err(e) => Err(e),
    };
    match gone {
        Ok(()) => Ok(true),
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(false),
        Err(e) => Err(e),
    }
}

impl WorkspaceManager {
    /// Tells the manager how to find the data folders of a workspace. From then on no HEAD, turn
    /// commit, comparison or list it makes holds a file of them (DS-R235). The first call counts.
    pub fn set_data_folders(&self, folders: DataFolders) {
        let _ = self.data_folders.set(folders);
    }

    /// The data folders of the workspace's data sets, as manifests name them.
    pub fn data_folders(&self, workspace_id: &str) -> Result<Vec<String>, Drive9Error> {
        self.data_folders
            .get()
            .map_or_else(|| Ok(Vec::new()), |find| find(workspace_id))
    }

    /// Tells the manager how to find the folders that moved apps had their data in. The first
    /// call counts.
    pub fn set_moved_folders(&self, folders: MovedFolders) {
        let _ = self.moved_folders.set(folders);
    }

    /// Takes all app data out of a saved list that a new HEAD is about to start from. Beside the
    /// workspace's data folders, a list from before an app moved out still holds that app's data,
    /// which is not the workspace's any more (team-apps TA-R17). A list from after the move
    /// keeps what an agent wrote there. Answers whether there was such a file.
    pub fn leave_out_of_base(
        &self,
        workspace_id: &str,
        list: &mut crate::manifest::MerkleManifest,
    ) -> Result<bool, Drive9Error> {
        let mut folders = self.data_folders(workspace_id)?;
        if let Some(moved) = self.moved_folders.get() {
            let moved = moved(workspace_id)?.into_iter();
            let old = moved.filter(|(_, at)| list.made_not_after(*at));
            folders.extend(old.map(|(folder, _)| folder));
        }
        Ok(list.leave_out(&folders))
    }

    /// Where a caller puts files of a session that no guest sees.
    pub fn data_in_dir(&self, session_id: &str) -> PathBuf {
        self.layout.session_dir(session_id).join("data-in")
    }

    /// Puts folders into a session that was just materialized and whose machine does not run yet
    /// (DS-R216). A source without files leaves no folder (DS-R219). For a disk image the folders
    /// are read back and compared before this answers (DS-R217).
    pub fn put_app_data(
        &self,
        session_id: &str,
        folders: &[DataIn],
        quota_bytes: u64,
    ) -> Result<(), Drive9Error> {
        let tree = self.layout.session_dir(session_id).join("materialized");
        let mut cleared = false;
        let mut sources = Vec::new();
        for data in folders {
            crate::path::validate_manifest_path(&data.folder)?;
            let target = tree.join(&data.folder);
            cleared |= io_at(clear_way(&tree, &data.folder), "app_data.clear", &target)?;
            let files = io_at(files_of(&data.source), "app_data.read", &data.source)?;
            sources.push((data, files));
        }
        // Files may be left from a move that was cut off, or from a template.
        let in_image = self.backend == Drive9Backend::Ext4Image;
        if !in_image {
            for (data, files) in &sources {
                place(&tree, data, files)?;
            }
            return self.clear_data_in(session_id);
        }
        let image = self.layout.session_image_path(session_id);
        let total: u64 = sources
            .iter()
            .flat_map(|(_, f)| f.values())
            .map(|f| f.1)
            .sum();
        let count: usize = sources.iter().map(|(_, f)| f.len()).sum();
        if !cleared && total <= PUT_MAX_BYTES && count <= PUT_MAX_FILES {
            let put = sources
                .iter()
                .filter(|(_, files)| !files.is_empty())
                .try_for_each(|(d, _)| self.image_io.put_dir(&image, &d.source, &d.folder));
            match put.and_then(|()| self.image_holds(&image, &sources)) {
                Ok(true) => return self.clear_data_in(session_id),
                Ok(false) => tracing::info!(
                    session = session_id,
                    "app data did not fit into the ready disk image, a new one is made"
                ),
                Err(e) => tracing::info!(
                    session = session_id,
                    "app data could not be put into the ready disk image, a new one is made: {e}"
                ),
            }
        }
        // The image is built from the tree, so the folders are in it for that long.
        let built = sources
            .iter()
            .try_for_each(|(data, files)| place(&tree, data, files))
            .and_then(|()| self.image_io.build_image(&tree, &image, quota_bytes));
        let checked = built.and_then(|()| {
            let placed: Vec<_> = sources
                .iter()
                .map(|(data, files)| {
                    (
                        *data,
                        relocated(files, &data.source, &tree.join(&data.folder)),
                    )
                })
                .collect();
            self.image_holds(&image, &placed)
        });
        for (data, _) in &sources {
            let target = tree.join(&data.folder);
            io_at(remove(&target), "app_data.take_out", &target)?;
        }
        if !checked.map_err(|e| e.at("app_data.build_image", &image))? {
            return Err(Drive9Error::ImageCorrupt(
                "the new disk image does not hold the app data it was made with".into(),
            ));
        }
        self.clear_data_in(session_id)
    }

    /// Makes a folder in a session that was just materialized and whose machine does not run yet:
    /// in the tree, and in the disk image where there is one. What a folder that is there holds is
    /// left as it is. `folder` is as manifests name it.
    pub fn make_folder(&self, session_id: &str, folder: &str) -> Result<(), Drive9Error> {
        crate::path::validate_manifest_path(folder)?;
        let session_dir = self.layout.session_dir(session_id);
        let target = session_dir.join("materialized").join(folder);
        io_at(fs::create_dir_all(&target), "app_folder.make", &target)?;
        if self.backend != Drive9Backend::Ext4Image {
            return Ok(());
        }
        // Writing an empty folder into the image makes the folders on its way.
        let empty = session_dir.join("empty-folder");
        io_at(fs::create_dir_all(&empty), "app_folder.empty", &empty)?;
        let image = self.layout.session_image_path(session_id);
        let put = self.image_io.put_dir(&image, &empty, folder);
        io_at(remove(&empty), "app_folder.clear", &empty)?;
        put.map_err(|e| e.at("app_folder.put", &image))
    }

    fn clear_data_in(&self, session_id: &str) -> Result<(), Drive9Error> {
        let dir = self.data_in_dir(session_id);
        io_at(remove(&dir), "app_data.clear_sources", &dir).map(|_| ())
    }

    fn image_holds(&self, image: &Path, folders: &[(&DataIn, Files)]) -> Result<bool, Drive9Error> {
        let mut compare = Compare {
            folders: folders
                .iter()
                .map(|(d, files)| (d.folder.as_str(), files.clone()))
                .collect(),
            differs: false,
        };
        self.image_io
            .walk_image(image, &ImageLimits::from_env(), &mut compare)?;
        Ok(!compare.differs && compare.folders.iter().all(|(_, left)| left.is_empty()))
    }

    /// Hands `body` a data folder of the session as a history reads it. `folder` is as manifests
    /// name it.
    pub fn with_data_input<R>(
        &self,
        session_id: &str,
        from: DataFrom,
        folder: &str,
        body: impl FnOnce(&DataInput<'_>) -> R,
    ) -> R {
        let limits = ImageLimits::from_env();
        if self.backend == Drive9Backend::Ext4Image {
            let image = match from {
                DataFrom::Live => self.layout.session_image_path(session_id),
                DataFrom::Turn(round) => self.layout.session_turn_image_path(session_id, round),
            };
            body(&DataInput::Image {
                io: self.image_io.as_ref(),
                image: &image,
                limits: &limits,
                folder,
            })
        } else {
            let workspace = match from {
                DataFrom::Live => self.layout.session_dir(session_id).join("materialized"),
                DataFrom::Turn(round) => self.layout.session_turn_data_dir(session_id, round),
            };
            body(&DataInput::Folder {
                workspace: &workspace,
                folder,
            })
        }
    }

    /// Whether the app data of a turn commit can be read ([`DataFrom::Turn`]).
    pub fn has_turn_copy(&self, session_id: &str, round: u32) -> bool {
        match self.backend {
            Drive9Backend::Ext4Image => self
                .layout
                .session_turn_image_path(session_id, round)
                .is_file(),
            Drive9Backend::Directory => self
                .layout
                .session_turn_data_dir(session_id, round)
                .is_dir(),
        }
    }

    /// Keeps a copy of the data folders beside turn commit `round` of the directory backend
    /// (DS-R234). A folder that is missing or a link is missing in the copy too.
    pub fn snapshot_turn_data(
        &self,
        session_id: &str,
        round: u32,
        folders: &[String],
    ) -> Result<(), Drive9Error> {
        if self.backend != Drive9Backend::Directory || folders.is_empty() {
            return Ok(());
        }
        self.with_session_lock(session_id, || {
            let tree = self.layout.session_dir(session_id).join("materialized");
            let copy = self.layout.session_turn_data_dir(session_id, round);
            let turns = self.layout.session_turns_dir(session_id);
            io_at(fs::create_dir_all(&turns), "turn_data.create", &turns)?;
            let private = fs::Permissions::from_mode(0o700);
            io_at(
                fs::set_permissions(&turns, private),
                "turn_data.chmod",
                &turns,
            )?;
            io_at(remove(&copy), "turn_data.clear", &copy)?;
            // Also with no folder found: the copy says that this turn had none.
            io_at(fs::create_dir(&copy), "turn_data.create", &copy)?;
            for folder in folders {
                let mut way = tree.clone();
                let plain = folder.split('/').all(|part| {
                    way.push(part);
                    is_plain_dir(&way)
                });
                if plain {
                    io_at(
                        copy_plain(&way, &copy.join(folder)),
                        "turn_data.copy",
                        &copy,
                    )?;
                }
            }
            Ok(())
        })
    }
}

/// Makes room for a data folder: what is there goes, and something that stands where a folder
/// above it must be is renamed. Answers whether anything changed.
fn clear_way(tree: &Path, folder: &str) -> std::io::Result<bool> {
    let mut changed = false;
    let mut way = tree.to_path_buf();
    if let Some((above, _)) = folder.rsplit_once('/') {
        for part in above.split('/') {
            way.push(part);
            match fs::symlink_metadata(&way) {
                Ok(meta) if !meta.is_dir() => {
                    let mut aside = way.clone();
                    let mut n = 1;
                    while fs::symlink_metadata(&aside).is_ok() {
                        aside.set_file_name(format!("{part}.{n}"));
                        n += 1;
                    }
                    fs::rename(&way, &aside)?;
                    changed = true;
                }
                Ok(_) => {}
                Err(e) if e.kind() == ErrorKind::NotFound => break,
                Err(e) => return Err(e),
            }
        }
    }
    Ok(remove(&tree.join(folder))? || changed)
}

fn place(tree: &Path, data: &DataIn, files: &Files) -> Result<(), Drive9Error> {
    if files.is_empty() {
        return Ok(());
    }
    let target = tree.join(&data.folder);
    if let Some(parent) = target.parent() {
        io_at(fs::create_dir_all(parent), "app_data.create_parent", parent)?;
    }
    io_at(fs::rename(&data.source, &target), "app_data.place", &target)?;
    // The folder was made for the host alone; the guest works in it as any other one.
    let open = fs::Permissions::from_mode(0o755);
    io_at(open_dirs(&target, &open), "app_data.chmod", &target)
}

fn open_dirs(dir: &Path, mode: &fs::Permissions) -> std::io::Result<()> {
    fs::set_permissions(dir, mode.clone())?;
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        if entry.file_type()?.is_dir() {
            open_dirs(&entry.path(), mode)?;
        }
    }
    Ok(())
}

fn relocated(files: &Files, from: &Path, to: &Path) -> Files {
    files
        .iter()
        .map(|(rel, (path, size, mode))| {
            let path = path.strip_prefix(from).map_or(path.clone(), |p| to.join(p));
            (rel.clone(), (path, *size, *mode))
        })
        .collect()
}
