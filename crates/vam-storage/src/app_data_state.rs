//! `drive9/sessions/<sid>/app-data.json`: the data folders a session keeps when
//! it is stopped, and the pointer to the newest data checkpoint.
//!
//! The file is host-only (never in a manifest, never visible to a guest). It is
//! replaced by temp file, fsync and rename, so a reader sees the whole old file
//! or the whole new one, never half of either. The pointer is moved only after
//! the checkpoint's chunks and manifest are stored ([`record_checkpoint`]), so a
//! crash before the rename keeps the previous pointer.

use std::fs;
use std::io::Write;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::config::Drive9Layout;
use crate::error::{io_at, Drive9Error};
use crate::manifest::ManifestManager;

const FILE_NAME: &str = "app-data.json";
const TEMP_NAME: &str = ".app-data.json.tmp";

/// The newest data checkpoint of a session.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct AppDataCheckpoint {
    /// The manifest of the data folders (see `WorkspaceManager::checkpoint_data`).
    pub manifest_hash: String,
    /// Wall clock when the checkpoint was taken, milliseconds.
    pub taken_at_ms: u64,
    /// The newest turn commit round of the run when the checkpoint was taken.
    /// Turn commits are stamped in seconds, so this orders a checkpoint against
    /// a turn commit where time cannot.
    pub turn_round: u32,
}

impl AppDataCheckpoint {
    /// Whether this checkpoint is at least as new as a base whose newest turn
    /// commit is `base_round` (none when the run has no turn commit). The base
    /// is newer only when its round is higher.
    pub fn is_newer_than_base(&self, base_round: Option<u32>) -> bool {
        base_round.is_none_or(|round| round <= self.turn_round)
    }
}

/// The content of `app-data.json`.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct AppDataState {
    /// The data folders read from HEAD when the session started.
    pub dirs: Vec<String>,
    pub checkpoint: Option<AppDataCheckpoint>,
}

/// Where a session's state file lives.
pub fn app_data_path(layout: &Drive9Layout, session_id: &str) -> PathBuf {
    layout.session_dir(session_id).join(FILE_NAME)
}

/// The state of a session. A missing file is a session with no data folders; a
/// temp file left by a crash is ignored.
pub fn read_app_data_state(
    layout: &Drive9Layout,
    session_id: &str,
) -> Result<AppDataState, Drive9Error> {
    let path = app_data_path(layout, session_id);
    match fs::read(&path) {
        Ok(bytes) => serde_json::from_slice(&bytes)
            .map_err(|e| Drive9Error::Serialization(format!("{}: {e}", path.display()))),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(AppDataState::default()),
        Err(e) => Err(Drive9Error::IoAt {
            step: "app_data_state.read",
            path,
            source: e,
        }),
    }
}

/// Replaces the session's state file by temp file, fsync and rename.
pub fn write_app_data_state(
    layout: &Drive9Layout,
    session_id: &str,
    state: &AppDataState,
) -> Result<(), Drive9Error> {
    let dir = layout.session_dir(session_id);
    io_at(fs::create_dir_all(&dir), "app_data_state.create_dir", &dir)?;
    let bytes = serde_json::to_vec(state).map_err(|e| Drive9Error::Serialization(e.to_string()))?;
    let temp = dir.join(TEMP_NAME);
    let path = dir.join(FILE_NAME);
    let mut file = io_at(fs::File::create(&temp), "app_data_state.create_temp", &temp)?;
    io_at(file.write_all(&bytes), "app_data_state.write_temp", &temp)?;
    io_at(file.sync_all(), "app_data_state.sync_temp", &temp)?;
    drop(file);
    io_at(fs::rename(&temp, &path), "app_data_state.rename", &path)?;
    // Make the rename itself durable.
    let dir_handle = io_at(fs::File::open(&dir), "app_data_state.open_dir", &dir)?;
    io_at(dir_handle.sync_all(), "app_data_state.sync_dir", &dir)
}

/// Moves the session's pointer to `checkpoint`, keeping its `dirs`. Refuses
/// (the previous pointer stays) unless the checkpoint's manifest is already
/// stored for `workspace_id`.
pub fn record_checkpoint(
    layout: &Drive9Layout,
    manifests: &ManifestManager,
    workspace_id: &str,
    session_id: &str,
    checkpoint: AppDataCheckpoint,
) -> Result<(), Drive9Error> {
    manifests.get_manifest(workspace_id, &checkpoint.manifest_hash)?;
    let mut state = read_app_data_state(layout, session_id)?;
    state.checkpoint = Some(checkpoint);
    write_app_data_state(layout, session_id, &state)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cas::ChunkStore;
    use crate::config::Drive9Config;
    use crate::manifest::MerkleManifest;
    use tempfile::tempdir;

    fn ck(hash: &str, round: u32) -> AppDataCheckpoint {
        AppDataCheckpoint {
            manifest_hash: hash.into(),
            taken_at_ms: 1_700_000_000_000,
            turn_round: round,
        }
    }

    #[test]
    fn app_data_state_round_trips_and_a_missing_file_has_no_data_folders() {
        let d = tempdir().unwrap();
        let layout = Drive9Config::new(d.path()).layout();
        assert_eq!(
            read_app_data_state(&layout, "s1").unwrap(),
            AppDataState::default()
        );
        let state = AppDataState {
            dirs: vec!["apps/a/data".into(), "apps/b/store".into()],
            checkpoint: Some(ck("abc", 3)),
        };
        write_app_data_state(&layout, "s1", &state).unwrap();
        assert_eq!(read_app_data_state(&layout, "s1").unwrap(), state);
        let at_start = AppDataState {
            dirs: vec!["data".into()],
            checkpoint: None,
        };
        write_app_data_state(&layout, "s1", &at_start).unwrap();
        let text = fs::read_to_string(app_data_path(&layout, "s1")).unwrap();
        assert!(text.contains("\"checkpoint\":null"), "{text}");
        assert_eq!(read_app_data_state(&layout, "s1").unwrap(), at_start);
    }

    #[test]
    fn a_crash_before_the_rename_reads_the_previous_pointer() {
        let d = tempdir().unwrap();
        let layout = Drive9Config::new(d.path()).layout();
        let old = AppDataState {
            dirs: vec!["data".into()],
            checkpoint: Some(ck("old", 1)),
        };
        write_app_data_state(&layout, "s1", &old).unwrap();
        // A write that died after the temp file, before the rename: the temp holds
        // the new pointer and half a file would be as bad.
        let temp = layout.session_dir("s1").join(TEMP_NAME);
        fs::write(
            &temp,
            br#"{"dirs":["data"],"checkpoint":{"manifest_hash":"new"#,
        )
        .unwrap();
        assert_eq!(read_app_data_state(&layout, "s1").unwrap(), old);
        // With no previous file the temp is ignored too.
        assert_eq!(
            read_app_data_state(&layout, "s2").unwrap(),
            AppDataState::default()
        );
        fs::create_dir_all(layout.session_dir("s2")).unwrap();
        fs::write(layout.session_dir("s2").join(TEMP_NAME), b"{}").unwrap();
        assert_eq!(
            read_app_data_state(&layout, "s2").unwrap(),
            AppDataState::default()
        );
        // The next write replaces the leftover temp.
        let newer = AppDataState {
            dirs: vec!["data".into()],
            checkpoint: Some(ck("new", 2)),
        };
        write_app_data_state(&layout, "s1", &newer).unwrap();
        assert_eq!(read_app_data_state(&layout, "s1").unwrap(), newer);
    }

    #[test]
    fn the_pointer_moves_only_to_a_stored_manifest() {
        let d = tempdir().unwrap();
        let layout = Drive9Config::new(d.path()).layout();
        let manifests = ManifestManager::new(layout.clone(), ChunkStore::new(layout.clone()));
        let start = AppDataState {
            dirs: vec!["data".into()],
            checkpoint: None,
        };
        write_app_data_state(&layout, "s1", &start).unwrap();
        // Not stored yet: refused, the file is as it was.
        assert!(record_checkpoint(&layout, &manifests, "w", "s1", ck("nope", 1)).is_err());
        assert_eq!(read_app_data_state(&layout, "s1").unwrap(), start);
        // Stored: the pointer moves and the folders stay.
        let hash = manifests
            .commit_manifest(&MerkleManifest::new("w".into(), None))
            .unwrap();
        record_checkpoint(&layout, &manifests, "w", "s1", ck(&hash, 4)).unwrap();
        let state = read_app_data_state(&layout, "s1").unwrap();
        assert_eq!(state.dirs, start.dirs);
        assert_eq!(state.checkpoint, Some(ck(&hash, 4)));
    }

    #[test]
    fn the_base_is_newer_only_when_its_round_is_higher() {
        let c = ck("h", 5);
        assert!(c.is_newer_than_base(None));
        assert!(c.is_newer_than_base(Some(4)));
        // Same round: the checkpoint was taken after that turn commit.
        assert!(c.is_newer_than_base(Some(5)));
        assert!(!c.is_newer_than_base(Some(6)));
    }
}
