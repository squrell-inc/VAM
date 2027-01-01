//! App data and background agents: a copy of a workspace gets today's data as ordinary files, and
//! none of it comes back (DS-R250 to R252).

use std::fs;

use vam_storage::{
    ChunkStore, Drive9Layout, HeadLock, ManifestFile, ManifestManager, MerkleManifest,
};

use super::starting::{newest_into, write_note};
use super::{in_app, saved_folder, Reason};
use crate::error::OrchestratorError;
use crate::workflow::SqliteWorkflowStore;

/// Puts the newest version of every data set of the main Space into the copy's HEAD. A history
/// that can't be read gives the copy only the note for the agent.
pub fn put_into_copy(
    store: &SqliteWorkflowStore,
    layout: &Drive9Layout,
    main_space_id: &str,
    copy_space_id: &str,
) -> Result<(), Reason> {
    let sets = store.data_sets_in_space(main_space_id)?;
    let folders = store.folders_outside_head(main_space_id)?;
    if folders.is_empty() {
        return Ok(());
    }
    let work = layout.data_sets_dir().join("work").join(copy_space_id);
    let put = || -> Result<(), Reason> {
        for set in &sets {
            let target = work.join(set.saved_folder());
            // Its data is being deleted (DS-R340).
            if store.started_removal(&set.id)?.is_some() {
                write_note(&target)?;
                continue;
            }
            match newest_into(layout, &set.id, &target) {
                Ok(_) => {}
                Err(reason) if reason.is_unreadable() => write_note(&target)?,
                Err(reason) => return Err(reason),
            }
        }
        let manifests = ManifestManager::new(layout.clone(), ChunkStore::new(layout.clone()));
        fs::create_dir_all(&work)?;
        let data = manifests.build_from_dir(copy_space_id, &work, None)?;
        let lock: HeadLock = manifests.lock_head(copy_space_id)?;
        let mut copy = match manifests.read_head(copy_space_id)? {
            Some(head) => manifests.get_manifest(copy_space_id, &head)?,
            None => MerkleManifest::new(copy_space_id.to_string(), None),
        };
        // A move or a delete that was cut off may have left the old copy in the main Space's HEAD.
        copy.leave_out(&folders);
        copy.files.extend(data.files);
        copy.files.sort_by(|a, b| a.path.cmp(&b.path));
        let hash = manifests.commit_manifest(&copy)?;
        Ok(manifests.set_head(&lock, &hash)?)
    };
    let done = put();
    let _ = fs::remove_dir_all(&work);
    done
}

/// The folders of a background job that hold app data, as manifests name them: those of the main
/// Space's data sets, those whose data was deleted, the folders the copy's `page.json` files
/// name for the same apps, and those of the apps that moved out after the copy was made, which
/// got their data with it (team-apps TA-R19).
pub fn hidden_folders(
    store: &SqliteWorkflowStore,
    chunks: &ChunkStore,
    main_space_id: &str,
    copied_at: i64,
    copy: &[ManifestFile],
) -> Result<Vec<String>, OrchestratorError> {
    let sets = store.data_sets_in_space(main_space_id)?;
    let mut folders = store.folders_outside_head(main_space_id)?;
    folders.extend(store.folders_deleted_since(main_space_id, copied_at)?);
    let moved = store.moved_data_folders(main_space_id)?.into_iter();
    let had = moved.filter(|(_, at)| *at >= copied_at);
    folders.extend(had.map(|(folder, _)| folder));
    for page in store.apps_in_space(main_space_id)? {
        if !sets.iter().any(|set| set.id == page.page_id) {
            continue;
        }
        let entry = saved_folder(&page.path);
        let named = copy
            .iter()
            .find(|f| f.path == entry && f.size_bytes <= crate::app_data::MAX_PAGE_JSON_BYTES)
            .and_then(|file| {
                let mut raw = Vec::new();
                for chunk in &file.chunks {
                    raw.extend(chunks.get_chunk(chunk).ok()?);
                }
                let page: serde_json::Value = serde_json::from_slice(&raw).ok()?;
                crate::app_data::validate_data_folder(page.get("dataFolder")?.as_str()?).ok()
            });
        if let Some(folder) = named {
            folders.push(saved_folder(&in_app(&page.path, &folder)));
        }
    }
    folders.sort();
    folders.dedup();
    Ok(folders)
}

/// Splits a file list into the ordinary files and those in `folders`.
pub fn split(
    files: Vec<ManifestFile>,
    folders: &[String],
) -> (Vec<ManifestFile>, Vec<ManifestFile>) {
    files.into_iter().partition(|file| {
        !folders.iter().any(|folder| {
            file.path
                .strip_prefix(folder.as_str())
                .is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
        })
    })
}
