//! Which pieces and cached files the saved file lists use, and removing pieces.
//!
//! Pieces live under a single `chunks/` tree that every workspace shares. The tree also holds
//! evidence of runs that no file list names, so nothing here ever looks for pieces that "nothing
//! uses": [`remove_noted_pieces`] is the only function that removes one, and it takes the list of
//! pieces that the clean-up noted when it removed a file list (DS-R429).

use crate::cas::{file_time, lock_piece, sha256_hex};
use crate::config::Drive9Layout;
use crate::error::Drive9Error;
use crate::manifest::{ManifestFile, MerkleManifest};
use std::collections::HashSet;
use std::fs;
use std::io::ErrorKind;

/// What the file lists of all workspaces name.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ListUses {
    pub pieces: HashSet<String>,
    /// Names in `cache/files_v2/`, see [`cached_file_name`].
    pub cached_files: HashSet<String>,
}

impl ListUses {
    pub fn add(&mut self, list: &MerkleManifest) {
        for file in &list.files {
            self.pieces.extend(file.chunks.iter().cloned());
            self.cached_files.insert(cached_file_name(file));
        }
    }
}

/// The name in `cache/files_v2/` of a file put together from its pieces.
pub fn cached_file_name(file: &ManifestFile) -> String {
    sha256_hex(file.chunks.join(",").as_bytes())
}

/// Reads every committed file list of every workspace, HEAD or not, pages' lists included. One
/// that can't be read is an error, because then nobody knows what it names (DS-R427).
///
/// A list or workspace that goes while this reads is left out.
pub fn uses_of_all_lists(layout: &Drive9Layout) -> Result<ListUses, Drive9Error> {
    let mut uses = ListUses::default();
    for workspace_id in names_in(&layout.workspaces_dir())? {
        for (_, list) in lists_of(layout, &workspace_id)? {
            uses.add(&list);
        }
    }
    Ok(uses)
}

/// The committed file lists of one workspace with their file names, pages' lists (`page-<hash>`)
/// included.
pub fn lists_of(
    layout: &Drive9Layout,
    workspace_id: &str,
) -> Result<Vec<(String, MerkleManifest)>, Drive9Error> {
    let dir = layout.manifests_dir(workspace_id);
    let mut lists = Vec::new();
    for name in names_in(&dir)? {
        if name.starts_with('.') {
            continue;
        }
        match fs::read_to_string(dir.join(&name)) {
            Ok(content) => lists.push((name, MerkleManifest::deserialize(&content)?)),
            Err(e) if e.kind() == ErrorKind::NotFound => {}
            Err(e) => return Err(e.into()),
        }
    }
    Ok(lists)
}

/// The names in a folder, sorted. None when there is no such folder.
pub fn names_in(dir: &std::path::Path) -> Result<Vec<String>, Drive9Error> {
    let entries = match fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(e.into()),
    };
    let mut names = Vec::new();
    for entry in entries {
        let name = entry?.file_name().into_string();
        // VAM gives nothing here such a name.
        names.push(name.map_err(|_| Drive9Error::Layout("a name that is not text".into()))?);
    }
    names.sort();
    Ok(names)
}

/// A piece the clean-up noted, with the file time it had then.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NotedPiece {
    pub hash: String,
    pub file_time: i64,
}

/// What became of a noted piece.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PieceFate {
    /// It had this many bytes.
    Removed(u64),
    /// It was gone already.
    Missing,
    /// Somebody stored it again after it was noted. It stays.
    StoredAgain,
}

/// A piece's file time, for [`NotedPiece`]. `None` when it is not there.
pub fn piece_time(layout: &Drive9Layout, hash: &str) -> Result<Option<i64>, Drive9Error> {
    check_hash(hash)?;
    file_time(&layout.chunk_path(hash))
}

/// Removes noted pieces, except those stored again since. The caller has made sure that nothing
/// uses them.
pub fn remove_noted_pieces(
    layout: &Drive9Layout,
    noted: &[NotedPiece],
) -> Result<Vec<PieceFate>, Drive9Error> {
    noted
        .iter()
        .map(|piece| remove_piece(layout, piece))
        .collect()
}

fn remove_piece(layout: &Drive9Layout, piece: &NotedPiece) -> Result<PieceFate, Drive9Error> {
    check_hash(&piece.hash)?;
    let path = layout.chunk_path(&piece.hash);
    // `put_chunk` takes the same lock, so nobody stores the piece between the look and the removal.
    let _lock = lock_piece(&piece.hash);
    match file_time(&path)? {
        None => Ok(PieceFate::Missing),
        Some(time) if time != piece.file_time => Ok(PieceFate::StoredAgain),
        Some(_) => {
            let bytes = fs::symlink_metadata(&path)?.len();
            fs::remove_file(&path)?;
            Ok(PieceFate::Removed(bytes))
        }
    }
}

/// Removes the cache folder of earlier versions, and answers how many files it had and their
/// size.
pub fn remove_earlier_cached_files(layout: &Drive9Layout) -> Result<(u64, u64), Drive9Error> {
    let dir = layout.cache_dir().join("files");
    let (mut files, mut bytes) = (0, 0);
    for name in names_in(&dir)? {
        let path = dir.join(name);
        bytes += fs::symlink_metadata(&path)?.len();
        fs::remove_file(&path)?;
        files += 1;
    }
    match fs::remove_dir(&dir) {
        Err(e) if e.kind() != ErrorKind::NotFound => Err(e.into()),
        _ => Ok((files, bytes)),
    }
}

/// Removes a file of `cache/files_v2/` and answers its size. It is only a cache: a start that needs
/// it puts it together again.
pub fn remove_cached_file(layout: &Drive9Layout, name: &str) -> Result<Option<u64>, Drive9Error> {
    check_hash(name)?;
    let path = layout.cached_files_dir().join(name);
    let bytes = match fs::symlink_metadata(&path) {
        Ok(meta) => meta.len(),
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e.into()),
    };
    fs::remove_file(&path)?;
    Ok(Some(bytes))
}

/// Names of pieces come out of file lists, and a removal must not leave its folder.
fn check_hash(hash: &str) -> Result<(), Drive9Error> {
    match hash.len() == 64 && hash.bytes().all(|b| b.is_ascii_hexdigit()) {
        true => Ok(()),
        false => Err(Drive9Error::Layout("not the name of a piece".into())),
    }
}

/// Removes an entire workspace tree (manifests, HEAD, locks) and the disk images made for it. Used
/// when a user deletes a volume. The caller notes the pieces first (DS-R424).
pub fn remove_workspace_tree(layout: &Drive9Layout, workspace_id: &str) -> Result<(), Drive9Error> {
    for path in [
        layout.workspace_templates_dir(workspace_id),
        layout.workspace_dir(workspace_id),
    ] {
        match fs::remove_dir_all(&path) {
            Err(e) if e.kind() != ErrorKind::NotFound => return Err(e.into()),
            _ => {}
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::apply_owner_prefix;
    use crate::cas::ChunkStore;
    use crate::config::Drive9Config;
    use crate::manifest::ManifestManager;
    use tempfile::{tempdir, TempDir};

    struct Lab {
        _dir: TempDir,
        layout: Drive9Layout,
        chunks: ChunkStore,
        manager: ManifestManager,
    }

    fn lab() -> Lab {
        let dir = tempdir().unwrap();
        let layout = Drive9Config::new(dir.path()).layout();
        let chunks = ChunkStore::new(layout.clone());
        Lab {
            manager: ManifestManager::new(layout.clone(), chunks.clone()),
            chunks,
            layout,
            _dir: dir,
        }
    }

    impl Lab {
        fn commit(&self, workspace_id: &str, pieces: &[&str]) -> String {
            let mut manifest = MerkleManifest::new(workspace_id.to_string(), None);
            manifest.files.push(ManifestFile {
                path: "shared.bin".to_string(),
                size_bytes: 0,
                mode_permissions: 0o644,
                chunks: pieces.iter().map(|p| p.to_string()).collect(),
            });
            let hash = self.manager.commit_manifest(&manifest).unwrap();
            self.manager.write_head(workspace_id, &hash).unwrap();
            hash
        }

        fn note(&self, hash: &str) -> NotedPiece {
            NotedPiece {
                hash: hash.to_string(),
                file_time: piece_time(&self.layout, hash).unwrap().unwrap(),
            }
        }
    }

    #[test]
    fn cas_two_users_share_identical_chunk_digest() {
        let lab = lab();
        let payload = b"shared dedup payload for alice and bob";
        let hash_a = lab.chunks.put_chunk(payload).unwrap();
        let hash_b = lab.chunks.put_chunk(payload).unwrap();
        assert_eq!(hash_a, hash_b);
        assert!(lab.chunks.has_chunk(&hash_a));
    }

    #[test]
    fn a_shared_piece_is_still_used_when_one_workspace_is_removed() {
        let lab = lab();
        let alice = apply_owner_prefix("alice", "assistant").unwrap();
        let bob = apply_owner_prefix("bob", "assistant").unwrap();
        let shared = lab.chunks.put_chunk(b"referenced by both").unwrap();
        let own = lab.chunks.put_chunk(b"only alice").unwrap();
        lab.commit(&alice, &[&shared, &own]);
        lab.commit(&bob, &[&shared]);
        let image = lab.layout.template_path(&alice, "empty", "none");
        fs::create_dir_all(image.parent().unwrap()).unwrap();
        fs::write(&image, b"image").unwrap();

        remove_workspace_tree(&lab.layout, &alice).unwrap();
        assert!(!lab.layout.workspace_dir(&alice).exists());
        assert!(!image.parent().unwrap().exists(), "its disk images go too");
        assert!(lab.layout.workspace_dir(&bob).exists());
        remove_workspace_tree(&lab.layout, &alice).unwrap();

        let uses = uses_of_all_lists(&lab.layout).unwrap();
        assert!(uses.pieces.contains(&shared));
        assert!(!uses.pieces.contains(&own));
        assert!(lab.chunks.has_chunk(&own), "nobody noted it");
    }

    /// A background job reads its base manifest (the main Space's HEAD at copy time) after the
    /// main Space moved on (BG-R23). Every manifest on disk is a root, not only HEAD, so the
    /// base's chunks stay for as long as its manifest file does.
    #[test]
    fn a_list_that_is_no_longer_head_still_uses_its_pieces() {
        let lab = lab();
        let old = lab.chunks.put_chunk(b"only-in-the-base").unwrap();
        let new = lab.chunks.put_chunk(b"in-the-new-head").unwrap();
        let base = lab.commit("sp_main", &[&old]);
        lab.commit("sp_main", &[&new]);
        let uses = uses_of_all_lists(&lab.layout).unwrap();
        assert_eq!(uses.pieces, HashSet::from([old.clone(), new]));
        let names = lists_of(&lab.layout, "sp_main").unwrap();
        assert!(names.iter().any(|(name, _)| *name == base));
        // The whole files made from them are known by their names in the cache.
        assert!(uses.cached_files.contains(&sha256_hex(old.as_bytes())));
    }

    #[test]
    fn a_list_that_cannot_be_read_is_an_error() {
        let lab = lab();
        let piece = lab.chunks.put_chunk(b"p").unwrap();
        lab.commit("ws-a", &[&piece]);
        // A half-written one has its own name and doesn't count.
        let dir = lab.layout.manifests_dir("ws-a");
        fs::write(dir.join(".tmp-manifest-x"), b"{").unwrap();
        uses_of_all_lists(&lab.layout).unwrap();
        fs::write(dir.join("page-x"), b"{").unwrap();
        uses_of_all_lists(&lab.layout).unwrap_err();
    }

    #[test]
    fn only_noted_pieces_can_be_removed() {
        let lab = lab();
        let hashes: Vec<String> = [b"one", b"two", b"six"]
            .iter()
            .map(|p| lab.chunks.put_chunk(*p).unwrap())
            .collect();
        let noted = [lab.note(&hashes[0]), lab.note(&hashes[1])];
        lab.chunks.put_chunk(b"two").unwrap();
        let fates = remove_noted_pieces(&lab.layout, &noted).unwrap();
        assert_eq!(fates, [PieceFate::Removed(3), PieceFate::StoredAgain]);
        assert!(!lab.chunks.has_chunk(&hashes[0]));
        assert!(lab.chunks.has_chunk(&hashes[1]));
        assert!(lab.chunks.has_chunk(&hashes[2]), "unused, but not noted");
        let again = remove_noted_pieces(&lab.layout, &noted[..1]).unwrap();
        assert_eq!(again, [PieceFate::Missing]);
        // A name that is not a hash never reaches the disk.
        for bad in ["../HEAD", "", "ab"] {
            let bad = NotedPiece {
                hash: bad.to_string(),
                file_time: 0,
            };
            remove_noted_pieces(&lab.layout, &[bad]).unwrap_err();
        }
    }

    /// A thread stores a piece and then relies on it, while another removes it by an older note.
    #[test]
    fn a_piece_stored_again_during_a_removal_survives() {
        let lab = lab();
        for round in 0..1000u32 {
            let bytes = round.to_be_bytes();
            let hash = lab.chunks.put_chunk(&bytes).unwrap();
            let noted = [lab.note(&hash)];
            let start = std::sync::Barrier::new(2);
            let fate = std::thread::scope(|s| {
                let removes = s.spawn(|| {
                    start.wait();
                    remove_noted_pieces(&lab.layout, &noted).unwrap()[0]
                });
                start.wait();
                lab.chunks.put_chunk(&bytes).unwrap();
                removes.join().unwrap()
            });
            assert_ne!(fate, PieceFate::Missing);
            assert_eq!(
                lab.chunks.get_chunk(&hash).unwrap(),
                bytes,
                "{round}: {fate:?}"
            );
        }
    }

    #[test]
    fn a_cached_file_is_removed_by_its_name() {
        let lab = lab();
        let file = ManifestFile {
            path: "a".into(),
            size_bytes: 2,
            mode_permissions: 0o644,
            chunks: vec![lab.chunks.put_chunk(b"aa").unwrap()],
        };
        let name = cached_file_name(&file);
        assert_eq!(remove_cached_file(&lab.layout, &name).unwrap(), None);
        fs::create_dir_all(lab.layout.cached_files_dir()).unwrap();
        fs::write(lab.layout.cached_files_dir().join(&name), b"aa").unwrap();
        assert_eq!(remove_cached_file(&lab.layout, &name).unwrap(), Some(2));
        assert_eq!(remove_cached_file(&lab.layout, &name).unwrap(), None);
    }
}
