use crate::cas::{chunk_bytes, sha256_hex, ChunkStore};
use crate::config::Drive9Layout;
use crate::disk::Drive9ImageIo;
use crate::error::Drive9Error;
use crate::image_read::{
    content_io_error, ImageEntry, ImageEntryKind, ImageLimits, ImageVisitor, WalkReport,
};
use crate::path::validate_manifest_path;
use serde::{Deserialize, Serialize};
use std::fs;
use std::io::Read;
use std::path::Path;

/// What a data checkpoint may read: the entries (files and folders) and the file
/// bytes under the data folders, together.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DataLimits {
    pub max_bytes: u64,
    pub max_entries: u64,
}

/// What a read of the data folders found.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct DataUsage {
    pub bytes: u64,
    pub entries: u64,
}

/// Why the data folders were not read into a checkpoint.
#[derive(Debug, thiserror::Error)]
pub enum DataCheckpointError {
    #[error("the data folders hold more than {limit} bytes")]
    OverBytes { limit: u64 },
    #[error("the data folders hold more than {limit} entries")]
    OverEntries { limit: u64 },
    #[error("reading the data folders failed: {0}")]
    ReadFailed(#[from] Drive9Error),
}

/// A composed manifest and the data folders that kept the base's copy because
/// the overlay's files under them could not be read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SubtreeCompose {
    pub manifest: MerkleManifest,
    pub fell_back: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ManifestFile {
    pub path: String,
    pub size_bytes: u64,
    pub mode_permissions: u32,
    pub chunks: Vec<String>,
}

/// Unix seconds, as `created_at` holds them.
fn now_secs() -> String {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs().to_string())
        .unwrap_or_default()
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct MerkleManifest {
    pub manifest_version: u32,
    pub workspace_id: String,
    pub parent_manifest_hash: Option<String>,
    pub created_at: String,
    pub files: Vec<ManifestFile>,
}

impl MerkleManifest {
    pub fn new(workspace_id: String, parent_manifest_hash: Option<String>) -> Self {
        Self {
            manifest_version: 1,
            workspace_id,
            parent_manifest_hash,
            created_at: now_secs(),
            files: Vec::new(),
        }
    }

    /// Says that the list is made now. For one that is made from an older list and may hold
    /// files that the older one didn't: [`made_not_after`](Self::made_not_after) reads it.
    pub fn stamp_now(&mut self) {
        self.created_at = now_secs();
    }

    /// Whether the list was made at or before this unix second. One without a readable time
    /// counts as made before.
    pub fn made_not_after(&self, secs: i64) -> bool {
        self.created_at
            .parse::<i64>()
            .map_or(true, |made| made <= secs)
    }

    /// Takes out every file at or under one of `folders`. Answers whether there was one.
    pub fn leave_out(&mut self, folders: &[String]) -> bool {
        let before = self.files.len();
        self.files.retain(|f| !at_or_under_any(&f.path, folders));
        self.files.len() != before
    }

    pub fn serialize(&self) -> Result<String, Drive9Error> {
        serde_json::to_string_pretty(self).map_err(|e| Drive9Error::Serialization(e.to_string()))
    }

    pub fn deserialize(json: &str) -> Result<Self, Drive9Error> {
        serde_json::from_str(json).map_err(|e| Drive9Error::Serialization(e.to_string()))
    }

    pub fn hash(&self) -> Result<String, Drive9Error> {
        let serialized = self.serialize()?;
        Ok(sha256_hex(serialized.as_bytes()))
    }

    /// Hash of the workspace's files alone: path, size, mode and chunks of
    /// every entry outside the host `.vam/`, sorted by path. Unlike [`hash`]
    /// it does not cover the conversation, so it can be written into the
    /// conversation (the timeline, the thread log) without referring to
    /// itself, and two HEADs with the same files share it.
    ///
    /// [`hash`]: Self::hash
    pub fn files_hash(&self) -> String {
        let mut entries: Vec<(&str, u64, u32, &[String])> = self
            .files
            .iter()
            .filter(|f| f.path != ".vam" && !f.path.starts_with(".vam/"))
            .map(|f| {
                (
                    f.path.as_str(),
                    f.size_bytes,
                    f.mode_permissions,
                    f.chunks.as_slice(),
                )
            })
            .collect();
        entries.sort_by(|a, b| a.0.cmp(b.0));
        let canonical = serde_json::to_string(&entries).unwrap_or_default();
        sha256_hex(canonical.as_bytes())
    }

    /// [`files_hash`](Self::files_hash) of a workspace with no files.
    pub fn empty_files_hash() -> String {
        Self::new(String::new(), None).files_hash()
    }
}

/// A skill's package trees (`skills/<skill>/.vam/python/**`, `skills/<skill>/node_modules/**`)
/// are host-authoritative: fetched from the lockfile and re-staged on every run, so a turn commit
/// never holds them.
pub(crate) fn is_derived_package_rel(path: &str) -> bool {
    let parts: Vec<&str> = path.split('/').collect();
    if parts.len() < 4 || parts[0] != "skills" {
        return false;
    }
    parts[2] == "node_modules" || (parts[2] == ".vam" && parts[3] == "python")
}

fn is_derived_package_path(root: &Path, path: &Path) -> bool {
    path.strip_prefix(root)
        .map(|rel| is_derived_package_rel(&rel.to_string_lossy().replace('\\', "/")))
        .unwrap_or(false)
        || path
            .strip_prefix(root)
            .map(|rel| {
                // The directory itself, one level above its files.
                let s = rel.to_string_lossy().replace('\\', "/");
                let parts: Vec<&str> = s.split('/').collect();
                parts.len() == 3 && parts[0] == "skills" && parts[2] == "node_modules"
                    || parts.len() == 4
                        && parts[0] == "skills"
                        && parts[2] == ".vam"
                        && parts[3] == "python"
            })
            .unwrap_or(false)
}

pub struct ManifestManager {
    layout: Drive9Layout,
    chunk_store: ChunkStore,
}

impl ManifestManager {
    pub fn new(layout: Drive9Layout, chunk_store: ChunkStore) -> Self {
        Self {
            layout,
            chunk_store,
        }
    }

    /// Where the chunks of its manifests are.
    pub fn chunk_store(&self) -> &ChunkStore {
        &self.chunk_store
    }

    /// Builds a manifest from a directory of files.
    pub fn build_from_dir(
        &self,
        workspace_id: &str,
        dir_path: &Path,
        parent_hash: Option<String>,
    ) -> Result<MerkleManifest, Drive9Error> {
        self.build_from_dir_excluding(workspace_id, dir_path, parent_hash, &[], &[])
    }

    /// Like [`Self::build_from_dir`], leaving out the entries directly under
    /// `dir_path` whose name is in `skip_top` (a turn commit leaves out the
    /// host's `.vam/`, which a commit composes in separately) and everything at or under
    /// `leave_out` (app data, which has its own history).
    pub fn build_from_dir_excluding(
        &self,
        workspace_id: &str,
        dir_path: &Path,
        parent_hash: Option<String>,
        skip_top: &[&str],
        leave_out: &[String],
    ) -> Result<MerkleManifest, Drive9Error> {
        if !dir_path.is_dir() {
            return Err(Drive9Error::WorkspaceNotDirectory(dir_path.to_path_buf()));
        }

        let mut manifest = MerkleManifest::new(workspace_id.to_string(), parent_hash);
        let mut files = Vec::new();
        self.collect_files_recursive(dir_path, dir_path, skip_top, leave_out, &mut files)?;
        files.sort_by(|a, b| a.path.cmp(&b.path));
        manifest.files = files;

        Ok(manifest)
    }

    /// Builds a manifest of the regular files in a guest-written ext4 image,
    /// reading it through the safe reader: the top-level host `.vam/` is never
    /// read, symlinks and devices are not held (the report lists them), and no
    /// host path is built from an image name. Content goes straight to the chunk
    /// store. What is at or under `leave_out` is not read.
    pub fn build_from_image(
        &self,
        workspace_id: &str,
        image_io: &dyn Drive9ImageIo,
        image: &Path,
        parent_hash: Option<String>,
        limits: &ImageLimits,
        leave_out: &[String],
    ) -> Result<(MerkleManifest, WalkReport), Drive9Error> {
        struct Collect<'a> {
            store: &'a ChunkStore,
            leave_out: &'a [String],
            files: Vec<ManifestFile>,
        }
        impl ImageVisitor for Collect<'_> {
            fn wants_content(&mut self, entry: &ImageEntry) -> bool {
                entry.kind == ImageEntryKind::File
                    && !is_derived_package_rel(&entry.path)
                    && !at_or_under_any(&entry.path, self.leave_out)
            }
            fn visit(
                &mut self,
                entry: &ImageEntry,
                content: Option<&mut dyn Read>,
            ) -> Result<(), Drive9Error> {
                let (ImageEntryKind::File, Some(content)) = (entry.kind, content) else {
                    return Ok(());
                };
                if is_derived_package_rel(&entry.path)
                    || at_or_under_any(&entry.path, self.leave_out)
                {
                    return Ok(());
                }
                validate_manifest_path(&entry.path)?;
                let mut bytes = Vec::with_capacity(entry.size.min(64 * 1024 * 1024) as usize);
                content.read_to_end(&mut bytes).map_err(content_io_error)?;
                if bytes.len() as u64 != entry.size {
                    return Err(Drive9Error::ImageCorrupt(
                        "a file in the image is shorter than its size".to_string(),
                    ));
                }
                let mut chunks = Vec::new();
                for payload in chunk_bytes(&bytes) {
                    chunks.push(self.store.put_chunk(&payload)?);
                }
                self.files.push(ManifestFile {
                    path: entry.path.clone(),
                    size_bytes: entry.size,
                    mode_permissions: 0o100000 | entry.mode,
                    chunks,
                });
                Ok(())
            }
        }
        let mut collect = Collect {
            store: &self.chunk_store,
            leave_out,
            files: Vec::new(),
        };
        let report = image_io.walk_image(image, limits, &mut collect)?;
        let mut manifest = MerkleManifest::new(workspace_id.to_string(), parent_hash);
        let mut files = collect.files;
        files.sort_by(|a, b| a.path.cmp(&b.path));
        manifest.files = files;
        Ok((manifest, report))
    }

    /// A manifest of `base`'s entries outside `host_dir`, plus the files now
    /// under `<tree>/<host_dir>`. This is how a stop keeps the conversation
    /// (host `.vam/`) while the files stay as of an earlier turn commit,
    /// without reading the rest of the tree. Symlinks are not followed and a
    /// `host_dir` that is not a plain directory contributes nothing.
    pub fn compose_with_host_dir(
        &self,
        workspace_id: &str,
        base: Option<&MerkleManifest>,
        tree: &Path,
        host_dir: &str,
        parent_hash: Option<String>,
    ) -> Result<MerkleManifest, Drive9Error> {
        let prefix = format!("{host_dir}/");
        let mut manifest = MerkleManifest::new(workspace_id.to_string(), parent_hash);
        let mut files: Vec<ManifestFile> = base
            .map(|b| {
                b.files
                    .iter()
                    .filter(|f| !f.path.starts_with(&prefix) && f.path != host_dir)
                    .cloned()
                    .collect()
            })
            .unwrap_or_default();
        let host_path = tree.join(host_dir);
        let plain = fs::symlink_metadata(&host_path)
            .map(|m| m.file_type().is_dir())
            .unwrap_or(false);
        if plain {
            self.collect_files_recursive(tree, &host_path, &[], &[], &mut files)?;
        }
        files.sort_by(|a, b| a.path.cmp(&b.path));
        manifest.files = files;
        Ok(manifest)
    }

    /// `base`'s files outside `dirs`, plus the files of `overlay` that sit under
    /// one of `dirs` (a checkpoint of those folders). A folder not in `dirs`
    /// keeps `base`'s version even when `overlay` has files under it, so a folder
    /// a guest named later is rolled back. A folder the overlay deleted loses
    /// its base files. When the overlay's files under a folder cannot be read
    /// (a chunk is missing from the store), that folder keeps `base`'s version
    /// and is listed in [`SubtreeCompose::fell_back`].
    pub fn compose_with_subtrees(
        &self,
        workspace_id: &str,
        base: Option<&MerkleManifest>,
        overlay: &MerkleManifest,
        dirs: &[String],
        parent_hash: Option<String>,
    ) -> Result<SubtreeCompose, Drive9Error> {
        let dirs = checked_subtrees(dirs)?;
        let mut fell_back = Vec::new();
        let mut taken = Vec::new();
        for dir in &dirs {
            let readable = overlay
                .files
                .iter()
                .filter(|f| under_any(&f.path, std::slice::from_ref(dir)))
                .all(|f| f.chunks.iter().all(|c| self.chunk_store.has_chunk(c)));
            if readable {
                taken.push(dir.clone());
            } else {
                fell_back.push(dir.clone());
            }
        }
        let mut files: Vec<ManifestFile> = base
            .map(|b| {
                b.files
                    .iter()
                    .filter(|f| !under_any(&f.path, &taken))
                    .cloned()
                    .collect()
            })
            .unwrap_or_default();
        files.extend(
            overlay
                .files
                .iter()
                .filter(|f| under_any(&f.path, &taken))
                .cloned(),
        );
        files.sort_by(|a, b| a.path.cmp(&b.path));
        let mut manifest = MerkleManifest::new(workspace_id.to_string(), parent_hash);
        manifest.files = files;
        Ok(SubtreeCompose {
            manifest,
            fell_back,
        })
    }

    /// A manifest of the regular files under `dirs` in an ext4 image, read through
    /// the safe reader and stored in the chunk store. Only those files' content is
    /// read; the rest of the image costs a metadata walk. The walk stops as soon
    /// as the entries or bytes under `dirs` pass `limits` (a file is refused by its
    /// size before its content is read).
    pub fn build_subtrees_from_image(
        &self,
        workspace_id: &str,
        image_io: &dyn Drive9ImageIo,
        image: &Path,
        dirs: &[String],
        image_limits: &ImageLimits,
        limits: &DataLimits,
    ) -> Result<(MerkleManifest, DataUsage), DataCheckpointError> {
        struct Collect<'a> {
            store: &'a ChunkStore,
            dirs: Vec<String>,
            limits: DataLimits,
            usage: DataUsage,
            over: Option<DataCheckpointError>,
            files: Vec<ManifestFile>,
        }
        impl Collect<'_> {
            fn refuse(&mut self, why: DataCheckpointError) -> Drive9Error {
                let text = why.to_string();
                self.over = Some(why);
                Drive9Error::ImageLimit(text)
            }
        }
        impl ImageVisitor for Collect<'_> {
            fn wants_content(&mut self, entry: &ImageEntry) -> bool {
                entry.kind == ImageEntryKind::File
                    && under_any(&entry.path, &self.dirs)
                    && !is_derived_package_rel(&entry.path)
            }
            fn visit(
                &mut self,
                entry: &ImageEntry,
                content: Option<&mut dyn Read>,
            ) -> Result<(), Drive9Error> {
                if !under_any(&entry.path, &self.dirs) {
                    return Ok(());
                }
                self.usage.entries += 1;
                if self.usage.entries > self.limits.max_entries {
                    return Err(self.refuse(DataCheckpointError::OverEntries {
                        limit: self.limits.max_entries,
                    }));
                }
                let (ImageEntryKind::File, Some(content)) = (entry.kind, content) else {
                    return Ok(());
                };
                if self.usage.bytes.saturating_add(entry.size) > self.limits.max_bytes {
                    return Err(self.refuse(DataCheckpointError::OverBytes {
                        limit: self.limits.max_bytes,
                    }));
                }
                validate_manifest_path(&entry.path)?;
                let mut bytes = Vec::with_capacity(entry.size.min(64 * 1024 * 1024) as usize);
                content.read_to_end(&mut bytes).map_err(content_io_error)?;
                if bytes.len() as u64 != entry.size {
                    return Err(Drive9Error::ImageCorrupt(
                        "a file in the image is shorter than its size".to_string(),
                    ));
                }
                let mut chunks = Vec::new();
                for payload in chunk_bytes(&bytes) {
                    chunks.push(self.store.put_chunk(&payload)?);
                }
                self.usage.bytes += entry.size;
                self.files.push(ManifestFile {
                    path: entry.path.clone(),
                    size_bytes: entry.size,
                    mode_permissions: 0o100000 | entry.mode,
                    chunks,
                });
                Ok(())
            }
        }
        let mut collect = Collect {
            store: &self.chunk_store,
            dirs: checked_subtrees(dirs)?,
            limits: *limits,
            usage: DataUsage::default(),
            over: None,
            files: Vec::new(),
        };
        let walked = image_io.walk_image(image, image_limits, &mut collect);
        if let Some(over) = collect.over.take() {
            return Err(over);
        }
        walked?;
        collect.files.sort_by(|a, b| a.path.cmp(&b.path));
        let mut manifest = MerkleManifest::new(workspace_id.to_string(), None);
        manifest.files = collect.files;
        Ok((manifest, collect.usage))
    }

    /// A manifest of the plain files under `dirs` in a session tree (the directory
    /// backend: the host copies them itself), stored in the chunk store. A folder
    /// that is missing or not a plain directory contributes nothing; links are
    /// not followed. Stops as soon as the entries or bytes pass `limits`, before
    /// reading the file that would pass them.
    pub fn build_subtrees_from_tree(
        &self,
        workspace_id: &str,
        tree: &Path,
        dirs: &[String],
        limits: &DataLimits,
    ) -> Result<(MerkleManifest, DataUsage), DataCheckpointError> {
        let mut files = Vec::new();
        let mut usage = DataUsage::default();
        for dir in checked_subtrees(dirs)? {
            // Every component must be a real directory: a guest could plant a
            // symlink at `apps/` (not only at the last name) to point the walk
            // outside the tree.
            let mut path = tree.to_path_buf();
            let mut plain = true;
            for part in dir.split('/') {
                path.push(part);
                plain = fs::symlink_metadata(&path)
                    .map(|m| m.file_type().is_dir())
                    .unwrap_or(false);
                if !plain {
                    break;
                }
            }
            if plain {
                self.collect_limited(tree, &path, limits, &mut usage, &mut files)?;
            }
        }
        files.sort_by(|a, b| a.path.cmp(&b.path));
        let mut manifest = MerkleManifest::new(workspace_id.to_string(), None);
        manifest.files = files;
        Ok((manifest, usage))
    }

    fn collect_limited(
        &self,
        root: &Path,
        current: &Path,
        limits: &DataLimits,
        usage: &mut DataUsage,
        files: &mut Vec<ManifestFile>,
    ) -> Result<(), DataCheckpointError> {
        for entry in fs::read_dir(current).map_err(Drive9Error::Io)? {
            let entry = entry.map_err(Drive9Error::Io)?;
            let path = entry.path();
            let metadata = entry.metadata().map_err(Drive9Error::Io)?;
            usage.entries += 1;
            if usage.entries > limits.max_entries {
                return Err(DataCheckpointError::OverEntries {
                    limit: limits.max_entries,
                });
            }
            if metadata.is_dir() {
                self.collect_limited(root, &path, limits, usage, files)?;
            } else if metadata.is_file() {
                let rel = path
                    .strip_prefix(root)
                    .map_err(|e| Drive9Error::Io(std::io::Error::other(e)))?
                    .to_string_lossy()
                    .replace('\\', "/");
                if is_derived_package_rel(&rel) {
                    continue;
                }
                if usage.bytes.saturating_add(metadata.len()) > limits.max_bytes {
                    return Err(DataCheckpointError::OverBytes {
                        limit: limits.max_bytes,
                    });
                }
                let file_bytes = read_no_follow_bounded(&path, metadata.len())?;
                let mut chunks = Vec::new();
                for payload in chunk_bytes(&file_bytes) {
                    chunks.push(self.chunk_store.put_chunk(&payload)?);
                }
                #[cfg(unix)]
                let mode = {
                    use std::os::unix::fs::MetadataExt;
                    metadata.mode()
                };
                #[cfg(not(unix))]
                let mode = 0o644;
                usage.bytes += metadata.len();
                files.push(ManifestFile {
                    path: rel,
                    size_bytes: metadata.len(),
                    mode_permissions: mode,
                    chunks,
                });
            }
        }
        Ok(())
    }

    fn collect_files_recursive(
        &self,
        root: &Path,
        current: &Path,
        skip_top: &[&str],
        leave_out: &[String],
        files: &mut Vec<ManifestFile>,
    ) -> Result<(), Drive9Error> {
        for entry in fs::read_dir(current)? {
            let entry = entry?;
            let path = entry.path();
            if current == root && skip_top.iter().any(|name| entry.file_name() == **name) {
                continue;
            }
            let metadata = entry.metadata()?;
            if is_derived_package_path(root, &path) {
                continue;
            }
            if leave_out.iter().any(|folder| path == root.join(folder)) {
                continue;
            }

            if metadata.is_dir() {
                self.collect_files_recursive(root, &path, skip_top, leave_out, files)?;
            } else if metadata.is_file() {
                let relative = path.strip_prefix(root).map_err(std::io::Error::other)?;
                let rel_str = relative.to_string_lossy().replace('\\', "/");

                let file_bytes = fs::read(&path)?;
                let chunk_payloads = chunk_bytes(&file_bytes);
                let mut chunk_hashes = Vec::new();
                for payload in chunk_payloads {
                    let hash = self.chunk_store.put_chunk(&payload)?;
                    chunk_hashes.push(hash);
                }

                #[cfg(unix)]
                let mode = {
                    use std::os::unix::fs::MetadataExt;
                    metadata.mode()
                };
                #[cfg(not(unix))]
                let mode = 0o644;

                files.push(ManifestFile {
                    path: rel_str,
                    size_bytes: metadata.len(),
                    mode_permissions: mode,
                    chunks: chunk_hashes,
                });
            }
        }
        Ok(())
    }

    /// Commits the given manifest. Writes to physical manifests directory and returns its hash.
    pub fn commit_manifest(&self, manifest: &MerkleManifest) -> Result<String, Drive9Error> {
        for file in &manifest.files {
            validate_manifest_path(&file.path)?;
        }
        let hash = manifest.hash()?;
        let path = self.layout.manifest_path(&manifest.workspace_id, &hash);

        if path.exists() {
            return Ok(hash);
        }

        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }

        let serialized = manifest.serialize()?;
        let parent_dir = path.parent().unwrap();
        let temp_path = parent_dir.join(format!(".tmp-manifest-{}", hash));
        fs::write(&temp_path, serialized.as_bytes())?;

        if let Err(e) = fs::rename(&temp_path, &path) {
            let _ = fs::remove_file(&temp_path);
            return Err(Drive9Error::Io(e));
        }

        Ok(hash)
    }

    /// Reads a manifest from storage.
    pub fn get_manifest(
        &self,
        workspace_id: &str,
        hash: &str,
    ) -> Result<MerkleManifest, Drive9Error> {
        let path = self.layout.manifest_path(workspace_id, hash);
        if !path.exists() {
            return Err(Drive9Error::Io(std::io::Error::new(
                std::io::ErrorKind::NotFound,
                format!("Manifest {} not found", hash),
            )));
        }
        let content = fs::read_to_string(path)?;
        MerkleManifest::deserialize(&content)
    }

    /// Makes `to_workspace` a copy of `from_workspace`'s files at `from_hash` (BG-R6): a new
    /// manifest under the copy's own id over the same chunks, leaving out the host's `.vam/`
    /// (the source's thread logs and board notes), then the copy's HEAD. No chunk is written,
    /// so the copy costs nothing until a file changes. Returns the copy's manifest hash.
    /// A source with no HEAD (`from_hash` empty) gives the copy no HEAD either: `None`.
    pub fn copy_files_without_vam(
        &self,
        from_workspace: &str,
        from_hash: &str,
        to_workspace: &str,
    ) -> Result<Option<String>, Drive9Error> {
        if from_hash.is_empty() {
            return Ok(None);
        }
        let source = self.get_manifest(from_workspace, from_hash)?;
        let mut copy = MerkleManifest::new(to_workspace.to_string(), None);
        copy.files = source
            .files
            .into_iter()
            .filter(|f| f.path != ".vam" && !f.path.starts_with(".vam/"))
            .collect();
        let hash = self.commit_manifest(&copy)?;
        self.write_head(to_workspace, &hash)?;
        Ok(Some(hash))
    }

    /// Reads the active manifest hash from HEAD file.
    pub fn read_head(&self, workspace_id: &str) -> Result<Option<String>, Drive9Error> {
        let head_path = self.layout.head_path(workspace_id);
        if !head_path.exists() {
            return Ok(None);
        }
        let hash = fs::read_to_string(head_path)?.trim().to_string();
        if hash.is_empty() {
            Ok(None)
        } else {
            Ok(Some(hash))
        }
    }

    /// Moves HEAD to `new_hash` only if it still reads `expected` (`None`: no HEAD yet). Holds an
    /// advisory lock on `HEAD.lock` across the read and the write, so two callers that both use
    /// this cannot both win. `Ok(false)` when HEAD is something else; nothing is written then.
    /// The manifest `new_hash` names must already be committed.
    pub fn compare_and_set_head(
        &self,
        workspace_id: &str,
        expected: Option<&str>,
        new_hash: &str,
    ) -> Result<bool, Drive9Error> {
        let lock = self.lock_head(workspace_id)?;
        if self.read_head(workspace_id)?.as_deref() != expected {
            return Ok(false);
        }
        self.set_head(&lock, new_hash)?;
        Ok(true)
    }

    /// Writes the active manifest hash to the HEAD file, waiting for a holder of `HEAD.lock`.
    pub fn write_head(&self, workspace_id: &str, hash: &str) -> Result<(), Drive9Error> {
        self.set_head(&self.lock_head(workspace_id)?, hash)
    }

    /// Takes `HEAD.lock` and waits for it. Whoever reads HEAD, changes it and writes it back holds
    /// it all the way through: an upload, a compare-and-set, the move of app data (DS-R207).
    /// Never call [`write_head`](Self::write_head) while holding it: that would wait for ever.
    pub fn lock_head(&self, workspace_id: &str) -> Result<HeadLock, Drive9Error> {
        let path = self.layout.head_path(workspace_id).with_extension("lock");
        Ok(HeadLock {
            workspace_id: workspace_id.to_string(),
            _file: lock_file(&path)?,
        })
    }

    /// Writes HEAD of the workspace whose lock the caller holds.
    pub fn set_head(&self, lock: &HeadLock, hash: &str) -> Result<(), Drive9Error> {
        let head_path = self.layout.head_path(&lock.workspace_id);
        let temp_path = head_path.with_extension("tmp");
        fs::write(&temp_path, hash.as_bytes())?;
        fs::rename(&temp_path, &head_path)?;
        Ok(())
    }

    /// [`set_head`](Self::set_head) that answers only when the manifest `hash` names and HEAD
    /// are both forced to disk, in that order (DS-R208).
    pub fn set_head_durably(&self, lock: &HeadLock, hash: &str) -> Result<(), Drive9Error> {
        let force = |path: &Path| fs::File::open(path).and_then(|f| f.sync_all());
        let manifest_path = self.layout.manifest_path(&lock.workspace_id, hash);
        force(&manifest_path)?;
        if let Some(dir) = manifest_path.parent() {
            force(dir)?;
        }
        let head_path = self.layout.head_path(&lock.workspace_id);
        let temp_path = head_path.with_extension("tmp");
        fs::write(&temp_path, hash.as_bytes())?;
        force(&temp_path)?;
        fs::rename(&temp_path, &head_path)?;
        if let Some(dir) = head_path.parent() {
            force(dir)?;
        }
        Ok(())
    }
}

/// `HEAD.lock` of one workspace, held until this is dropped.
#[derive(Debug)]
pub struct HeadLock {
    workspace_id: String,
    _file: fs::File,
}

/// Opens (or makes) the lock file at `path` and waits for its lock, which the system drops when
/// the file is closed or its holder dies.
pub(crate) fn lock_file(path: &Path) -> Result<fs::File, Drive9Error> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let file = fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(path)?;
    #[cfg(unix)]
    {
        use std::os::unix::io::AsRawFd;
        // SAFETY: `flock` on a descriptor that `file` owns and keeps open during the call.
        while unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX) } != 0 {
            let e = std::io::Error::last_os_error();
            if e.kind() != std::io::ErrorKind::Interrupted {
                return Err(Drive9Error::Io(e));
            }
        }
    }
    Ok(file)
}

/// The folders a checkpoint names, each a plain relative path (no `..`, no
/// leading `/`, no empty part, not under the host `.vam/`), without a trailing
/// slash.
fn checked_subtrees(dirs: &[String]) -> Result<Vec<String>, Drive9Error> {
    let mut out = Vec::new();
    for d in dirs {
        let d = d.trim_end_matches('/');
        let bad = d.is_empty()
            || d.starts_with('/')
            || d.split('/').any(|c| c.is_empty() || c == "." || c == "..")
            || d.split('/').next() == Some(".vam");
        if bad {
            return Err(Drive9Error::Layout(format!("not a folder path: {d:?}")));
        }
        out.push(d.to_string());
    }
    Ok(out)
}

pub(crate) fn under_any(path: &str, dirs: &[String]) -> bool {
    dirs.iter().any(|d| {
        path.strip_prefix(d.as_str())
            .is_some_and(|r| r.starts_with('/'))
    })
}

/// Whether `path` is one of `folders` or lies in one.
pub fn at_or_under_any(path: &str, folders: &[String]) -> bool {
    folders.iter().any(|f| path == f) || under_any(path, folders)
}

/// Reads a data-folder file without following a symlink swapped in after the
/// walk saw a plain file, and never more than the size the walk checked: a file
/// that changed size since is refused rather than read past the limit.
fn read_no_follow_bounded(path: &Path, len: u64) -> Result<Vec<u8>, DataCheckpointError> {
    use std::io::Read;
    let mut opts = fs::OpenOptions::new();
    opts.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.custom_flags(libc::O_NOFOLLOW);
    }
    let file = opts.open(path).map_err(Drive9Error::Io)?;
    let mut bytes = Vec::with_capacity(len as usize);
    file.take(len.saturating_add(1))
        .read_to_end(&mut bytes)
        .map_err(Drive9Error::Io)?;
    if bytes.len() as u64 != len {
        return Err(Drive9Error::Io(std::io::Error::other(format!(
            "{} changed size while it was read",
            path.display()
        )))
        .into());
    }
    Ok(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Drive9Config;
    use tempfile::tempdir;

    fn mf(files: &[(&str, &str)]) -> MerkleManifest {
        let mut m = MerkleManifest::new("w".into(), None);
        m.files = files
            .iter()
            .map(|(p, h)| ManifestFile {
                path: p.to_string(),
                size_bytes: 1,
                mode_permissions: 0o100644,
                chunks: vec![h.to_string()],
            })
            .collect();
        m
    }

    fn manager(dir: &Path) -> ManifestManager {
        let layout = Drive9Config::new(dir).layout();
        ManifestManager::new(layout.clone(), ChunkStore::new(layout))
    }

    fn pairs(m: &MerkleManifest) -> Vec<(String, String)> {
        m.files
            .iter()
            .map(|f| (f.path.clone(), f.chunks[0].clone()))
            .collect()
    }

    /// Stores `body` as a chunk and returns its hash, so an overlay can name it.
    fn stored(m: &ManifestManager, body: &str) -> String {
        m.chunk_store.put_chunk(body.as_bytes()).unwrap()
    }

    #[test]
    fn copy_files_without_vam_keeps_chunks_and_drops_the_host_dir() {
        let dir = tempdir().unwrap();
        let m = manager(dir.path());
        let a = stored(&m, "a");
        let b = stored(&m, "b");
        let log = stored(&m, "log");
        let mut main = mf(&[
            (".vam/threads/t1/log", log.as_str()),
            ("workspace/a.txt", a.as_str()),
            ("workspace/b.txt", b.as_str()),
        ]);
        main.workspace_id = "main".into();
        let main_hash = m.commit_manifest(&main).unwrap();
        m.write_head("main", &main_hash).unwrap();

        let copy_hash = m
            .copy_files_without_vam("main", &main_hash, "copy")
            .unwrap()
            .expect("a copy HEAD");
        assert_eq!(
            m.read_head("copy").unwrap().as_deref(),
            Some(copy_hash.as_str())
        );
        let copy = m.get_manifest("copy", &copy_hash).unwrap();
        assert_eq!(copy.workspace_id, "copy");
        assert_eq!(
            pairs(&copy),
            vec![
                ("workspace/a.txt".to_string(), a),
                ("workspace/b.txt".to_string(), b)
            ]
        );
        // The files are the main files (the conversation is left out of that hash anyway).
        assert_eq!(copy.files_hash(), main.files_hash());
        // The source is untouched, and an empty source makes no HEAD.
        assert_eq!(
            m.read_head("main").unwrap().as_deref(),
            Some(main_hash.as_str())
        );
        assert_eq!(m.copy_files_without_vam("main", "", "none").unwrap(), None);
        assert_eq!(m.read_head("none").unwrap(), None);
    }

    #[test]
    fn compare_and_set_head_moves_only_from_the_head_it_read() {
        let dir = tempdir().unwrap();
        let m = manager(dir.path());
        // No HEAD yet: only "none" matches.
        assert!(!m.compare_and_set_head("w", Some("old"), "one").unwrap());
        assert_eq!(m.read_head("w").unwrap(), None);
        assert!(m.compare_and_set_head("w", None, "one").unwrap());
        assert_eq!(m.read_head("w").unwrap().as_deref(), Some("one"));
        // A stale expectation writes nothing.
        assert!(!m.compare_and_set_head("w", Some("zero"), "two").unwrap());
        assert_eq!(m.read_head("w").unwrap().as_deref(), Some("one"));
        assert!(m.compare_and_set_head("w", Some("one"), "two").unwrap());
        assert_eq!(m.read_head("w").unwrap().as_deref(), Some("two"));
    }

    const LIMITS: DataLimits = DataLimits {
        max_bytes: 1024,
        max_entries: 100,
    };

    /// An image walker over fixed entries that records how far it was driven.
    #[derive(Debug)]
    struct ListedImage {
        entries: Vec<(&'static str, ImageEntryKind, Vec<u8>)>,
        visited: std::sync::atomic::AtomicUsize,
        content_reads: std::sync::atomic::AtomicUsize,
    }

    impl ListedImage {
        fn new(entries: Vec<(&'static str, ImageEntryKind, Vec<u8>)>) -> Self {
            Self {
                entries,
                visited: Default::default(),
                content_reads: Default::default(),
            }
        }
        fn visited(&self) -> usize {
            self.visited.load(std::sync::atomic::Ordering::SeqCst)
        }
        fn content_reads(&self) -> usize {
            self.content_reads.load(std::sync::atomic::Ordering::SeqCst)
        }
    }

    impl Drive9ImageIo for ListedImage {
        fn build_image(&self, _: &Path, _: &Path, _: u64) -> Result<(), Drive9Error> {
            Ok(())
        }
        fn walk_image(
            &self,
            _image: &Path,
            _limits: &ImageLimits,
            visitor: &mut dyn ImageVisitor,
        ) -> Result<WalkReport, Drive9Error> {
            use std::sync::atomic::Ordering::SeqCst;
            for (path, kind, body) in &self.entries {
                self.visited.fetch_add(1, SeqCst);
                let entry = ImageEntry {
                    path: path.to_string(),
                    kind: *kind,
                    size: body.len() as u64,
                    mode: 0o644,
                };
                if visitor.wants_content(&entry) {
                    self.content_reads.fetch_add(1, SeqCst);
                    let mut content: &[u8] = body;
                    visitor.visit(&entry, Some(&mut content))?;
                } else {
                    visitor.visit(&entry, None)?;
                }
            }
            Ok(WalkReport::default())
        }
        fn overlay_dir(&self, _: &Path, _: &Path, _: &str) -> Result<(), Drive9Error> {
            Ok(())
        }
    }

    fn file(path: &'static str, body: &str) -> (&'static str, ImageEntryKind, Vec<u8>) {
        (path, ImageEntryKind::File, body.as_bytes().to_vec())
    }

    #[test]
    fn subtree_swap_keeps_outside_paths_and_rolls_back_unnamed_folders() {
        let d = tempdir().unwrap();
        let m = manager(d.path());
        let base = mf(&[
            ("a.txt", "base"),
            ("data/old.db", "base"),
            ("other/x", "base"),
        ]);
        // The checkpoint holds the named folder and, as a guest edit could cause,
        // a second folder that was not named at session start.
        let overlay = mf(&[
            ("data/new.db", "ck"),
            ("data/old.db", "ck"),
            ("other/x", "ck"),
            ("a.txt", "ck"),
        ]);
        let ck = stored(&m, "ck");
        let overlay = {
            let mut o = overlay;
            for f in &mut o.files {
                f.chunks = vec![ck.clone()];
            }
            o
        };
        let out = m
            .compose_with_subtrees("w", Some(&base), &overlay, &["data".to_string()], None)
            .unwrap();
        assert!(out.fell_back.is_empty());
        assert_eq!(
            pairs(&out.manifest),
            vec![
                ("a.txt".into(), "base".into()),
                ("data/new.db".into(), ck.clone()),
                ("data/old.db".into(), ck),
                ("other/x".into(), "base".into()),
            ]
        );
    }

    #[test]
    fn subtree_swap_drops_base_files_the_checkpoint_deleted() {
        let d = tempdir().unwrap();
        let m = manager(d.path());
        let base = mf(&[("data/gone", "base"), ("data2/k", "base")]);
        let out = m
            .compose_with_subtrees("w", Some(&base), &mf(&[]), &["data".to_string()], None)
            .unwrap();
        assert!(out.fell_back.is_empty());
        assert_eq!(
            pairs(&out.manifest),
            vec![("data2/k".into(), "base".into())]
        );
    }

    #[test]
    fn compose_with_unreadable_subtree_falls_back_to_the_base_folder() {
        let d = tempdir().unwrap();
        let m = manager(d.path());
        let good = stored(&m, "good");
        let base = mf(&[("a/f", "base"), ("b/f", "base"), ("c.txt", "base")]);
        // Folder `a` has a chunk the store does not hold; `b` is readable.
        let overlay = mf(&[("a/f", "missing-chunk"), ("a/g", &good), ("b/f", &good)]);
        let out = m
            .compose_with_subtrees(
                "w",
                Some(&base),
                &overlay,
                &["a".to_string(), "b".to_string()],
                Some("parent".into()),
            )
            .unwrap();
        assert_eq!(out.fell_back, vec!["a".to_string()]);
        assert_eq!(
            pairs(&out.manifest),
            vec![
                ("a/f".into(), "base".into()),
                ("b/f".into(), good),
                ("c.txt".into(), "base".into()),
            ]
        );
        assert_eq!(out.manifest.parent_manifest_hash.as_deref(), Some("parent"));
    }

    #[test]
    fn subtree_names_must_be_plain_relative_paths() {
        let d = tempdir().unwrap();
        let m = manager(d.path());
        for bad in ["", "/abs", "../x", "a//b", "a/./b", ".vam/x", ".vam"] {
            assert!(
                m.compose_with_subtrees("w", None, &mf(&[]), &[bad.to_string()], None)
                    .is_err(),
                "{bad:?}"
            );
            assert!(
                m.build_subtrees_from_tree("w", d.path(), &[bad.to_string()], &LIMITS)
                    .is_err(),
                "{bad:?}"
            );
        }
        // A trailing slash names the same folder.
        let base = mf(&[("data/x", "base")]);
        let out = m
            .compose_with_subtrees("w", Some(&base), &mf(&[]), &["data/".to_string()], None)
            .unwrap();
        assert!(out.manifest.files.is_empty());
    }

    #[cfg(unix)]
    #[test]
    fn tree_subtrees_never_follow_a_symlink_on_the_way_to_the_folder() {
        let d = tempdir().unwrap();
        let m = manager(d.path());
        let ws = d.path().join("ws");
        let outside = d.path().join("outside");
        fs::create_dir_all(outside.join("data")).unwrap();
        fs::write(outside.join("data/secret"), "s").unwrap();
        fs::create_dir_all(&ws).unwrap();
        // `apps` is a link out of the tree; `apps/data` resolves to a real dir.
        std::os::unix::fs::symlink(&outside, ws.join("apps")).unwrap();
        // A plain file swapped for a link after the walk is not read either.
        fs::create_dir_all(ws.join("data")).unwrap();
        std::os::unix::fs::symlink(outside.join("data/secret"), ws.join("data/link")).unwrap();
        let (out, _) = m
            .build_subtrees_from_tree(
                "w",
                &ws,
                &["apps/data".to_string(), "data".to_string()],
                &LIMITS,
            )
            .unwrap();
        assert!(out.files.is_empty(), "{:?}", out.files);
        assert!(read_no_follow_bounded(&ws.join("data/link"), 1).is_err());
    }

    #[test]
    fn tree_subtrees_copy_only_the_named_folder() {
        let d = tempdir().unwrap();
        let m = manager(d.path());
        let ws = d.path().join("ws");
        for (rel, body) in [("data/app.db", "db"), ("data/sub/f", "f"), ("other/x", "x")] {
            let p = ws.join(rel);
            fs::create_dir_all(p.parent().unwrap()).unwrap();
            fs::write(p, body).unwrap();
        }
        let (out, usage) = m
            .build_subtrees_from_tree(
                "w",
                &ws,
                &["data".to_string(), "missing".to_string()],
                &LIMITS,
            )
            .unwrap();
        let paths: Vec<&str> = out.files.iter().map(|f| f.path.as_str()).collect();
        assert_eq!(paths, vec!["data/app.db", "data/sub/f"]);
        // `data/sub` counts as an entry, with two files: three in all.
        assert_eq!(
            usage,
            DataUsage {
                bytes: 3,
                entries: 3
            }
        );
    }

    /// A manager with a session tree whose `data/` holds five 10-byte files of
    /// distinct content, so every chunk in the store is one file read.
    fn five_files() -> (tempfile::TempDir, ManifestManager, std::path::PathBuf) {
        let d = tempdir().unwrap();
        let m = manager(d.path());
        let ws = d.path().join("ws");
        fs::create_dir_all(ws.join("data")).unwrap();
        for i in 0..5 {
            fs::write(ws.join(format!("data/f{i}")), i.to_string().repeat(10)).unwrap();
        }
        (d, m, ws)
    }

    #[test]
    fn tree_subtrees_over_entries_refuse_without_reading_the_rest() {
        let (d, m, ws) = five_files();
        let over = m.build_subtrees_from_tree(
            "w",
            &ws,
            &["data".to_string()],
            &DataLimits {
                max_bytes: 1024,
                max_entries: 3,
            },
        );
        assert!(
            matches!(over, Err(DataCheckpointError::OverEntries { limit: 3 })),
            "{over:?}"
        );
        // Three entries were read; the fourth was refused before it was read.
        assert_eq!(chunk_count(d.path()), 3);
        // Exactly at the limit is allowed.
        let at_limit = m.build_subtrees_from_tree(
            "w",
            &ws,
            &["data".to_string()],
            &DataLimits {
                max_bytes: 50,
                max_entries: 5,
            },
        );
        assert!(at_limit.is_ok(), "{at_limit:?}");
    }

    #[test]
    fn tree_subtrees_over_bytes_refuse_without_reading_the_rest() {
        let (d, m, ws) = five_files();
        let over = m.build_subtrees_from_tree(
            "w",
            &ws,
            &["data".to_string()],
            &DataLimits {
                max_bytes: 25,
                max_entries: 100,
            },
        );
        assert!(
            matches!(over, Err(DataCheckpointError::OverBytes { limit: 25 })),
            "{over:?}"
        );
        // Two 10-byte files fit; the third was refused by its size before it was
        // read and the other two never reached.
        assert_eq!(chunk_count(d.path()), 2);
    }

    fn chunk_count(root: &Path) -> usize {
        fn walk(p: &Path) -> usize {
            fs::read_dir(p)
                .map(|rd| {
                    rd.flatten()
                        .map(|e| {
                            if e.path().is_dir() {
                                walk(&e.path())
                            } else {
                                1
                            }
                        })
                        .sum()
                })
                .unwrap_or(0)
        }
        walk(&Drive9Config::new(root).layout().chunks_dir())
    }

    #[test]
    fn image_subtrees_read_only_the_named_folder() {
        let d = tempdir().unwrap();
        let m = manager(d.path());
        let io = ListedImage::new(vec![
            file("a.txt", "outside"),
            ("data", ImageEntryKind::Dir, Vec::new()),
            file("data/app.db", "db"),
            file("other/x", "x"),
        ]);
        let (out, usage) = m
            .build_subtrees_from_image(
                "w",
                &io,
                Path::new("img"),
                &["data".to_string()],
                &ImageLimits::default(),
                &LIMITS,
            )
            .unwrap();
        let paths: Vec<&str> = out.files.iter().map(|f| f.path.as_str()).collect();
        assert_eq!(paths, vec!["data/app.db"]);
        assert_eq!(
            usage,
            DataUsage {
                bytes: 2,
                entries: 1
            }
        );
        // Only the named folder's file had its content asked for.
        assert_eq!(io.content_reads(), 1);
    }

    #[test]
    fn image_subtrees_over_entries_stop_the_walk() {
        let d = tempdir().unwrap();
        let m = manager(d.path());
        let io = ListedImage::new(vec![
            file("data/1", "a"),
            file("data/2", "b"),
            file("data/3", "c"),
            file("data/4", "d"),
            file("data/5", "e"),
        ]);
        let err = m
            .build_subtrees_from_image(
                "w",
                &io,
                Path::new("img"),
                &["data".to_string()],
                &ImageLimits::default(),
                &DataLimits {
                    max_bytes: 1024,
                    max_entries: 2,
                },
            )
            .unwrap_err();
        assert!(matches!(err, DataCheckpointError::OverEntries { limit: 2 }));
        // The third entry passed the limit; the fourth and fifth were never visited.
        assert_eq!(io.visited(), 3);
        assert_eq!(io.content_reads(), 3);
    }

    #[test]
    fn image_subtrees_over_bytes_refuse_a_file_before_reading_it() {
        let d = tempdir().unwrap();
        let m = manager(d.path());
        let io = ListedImage::new(vec![
            file("data/1", "0123456789"),
            file("data/2", "0123456789"),
            file("data/3", "0123456789"),
        ]);
        let err = m
            .build_subtrees_from_image(
                "w",
                &io,
                Path::new("img"),
                &["data".to_string()],
                &ImageLimits::default(),
                &DataLimits {
                    max_bytes: 15,
                    max_entries: 100,
                },
            )
            .unwrap_err();
        assert!(matches!(err, DataCheckpointError::OverBytes { limit: 15 }));
        // The second file was refused by its size: the third never visited.
        assert_eq!(io.visited(), 2);
    }

    #[test]
    fn derived_package_paths_are_recognised() {
        for p in [
            "skills/a/node_modules/x/index.js",
            "skills/a/.vam/python/pkg/m.py",
        ] {
            assert!(is_derived_package_rel(p), "{p}");
        }
        for p in [
            "skills/a/.vam/deps.key",
            "skills/a/execute.js",
            "workspace/node_modules/x.js",
            "skills/a/lib/node_modules/x.js",
        ] {
            assert!(!is_derived_package_rel(p), "{p}");
        }
    }

    #[test]
    fn a_dir_commit_leaves_out_the_derived_package_trees() {
        let dir = tempdir().unwrap();
        let layout = Drive9Config::new(dir.path()).layout();
        let manager = ManifestManager::new(layout.clone(), ChunkStore::new(layout));
        let ws = dir.path().join("ws");
        for (rel, body) in [
            ("skills/a/execute.py", "print(1)"),
            ("skills/a/.vam/deps.key", "python:k\n"),
            ("skills/a/.vam/python/pkg/m.py", "x = 1"),
            ("skills/a/node_modules/x/index.js", "1"),
            ("workspace/out.txt", "kept"),
        ] {
            let p = ws.join(rel);
            fs::create_dir_all(p.parent().unwrap()).unwrap();
            fs::write(p, body).unwrap();
        }
        let manifest = manager.build_from_dir("w", &ws, None).unwrap();
        let paths: Vec<&str> = manifest.files.iter().map(|f| f.path.as_str()).collect();
        assert_eq!(
            paths,
            vec![
                "skills/a/.vam/deps.key",
                "skills/a/execute.py",
                "workspace/out.txt"
            ]
        );
    }

    #[test]
    fn test_merkle_manifest_determinism() {
        let manifest1 = MerkleManifest::new("ws-1".to_string(), None);
        let s1 = manifest1.serialize().unwrap();
        let d1 = MerkleManifest::deserialize(&s1).unwrap();
        assert_eq!(d1.workspace_id, "ws-1");
    }

    #[test]
    fn test_manifest_manager_lifecycle() {
        let dir = tempdir().unwrap();
        let config = Drive9Config::new(dir.path());
        let layout = config.layout();
        let chunk_store = ChunkStore::new(layout.clone());
        let manager = ManifestManager::new(layout, chunk_store);

        let workspace_dir = dir.path().join("my-ws");
        fs::create_dir_all(&workspace_dir).unwrap();
        fs::write(
            workspace_dir.join("a.txt"),
            b"some long file text content that chunker will process",
        )
        .unwrap();

        let manifest = manager
            .build_from_dir("my-ws", &workspace_dir, None)
            .unwrap();
        assert_eq!(manifest.files.len(), 1);
        assert_eq!(manifest.files[0].path, "a.txt");

        let hash = manager.commit_manifest(&manifest).unwrap();
        let retrieved = manager.get_manifest("my-ws", &hash).unwrap();
        assert_eq!(retrieved, manifest);

        manager.write_head("my-ws", &hash).unwrap();
        let head = manager.read_head("my-ws").unwrap().unwrap();
        assert_eq!(head, hash);
    }
}
