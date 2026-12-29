//! App data for a reader that starts no machine: the page picture, the file list and a download
//! show the newest version (DS-R253, DS-R254).

use vam_storage::{Drive9Layout, VersionFile};

use super::{histories, DataSet, Reason, HISTORY_WAIT};

/// `path`, as manifests name it, inside the folder of one of `sets`.
pub fn set_of<'a, 'p>(sets: &'a [DataSet], path: &'p str) -> Option<(&'a DataSet, &'p str)> {
    sets.iter().find_map(|set| {
        let rest = path.strip_prefix(set.saved_folder().as_str())?;
        match rest.strip_prefix('/') {
            Some(inside) => Some((set, inside)),
            None => rest.is_empty().then_some((set, "")),
        }
    })
}

/// The files of the newest version, by their path in the folder.
pub fn newest_files(layout: &Drive9Layout, set: &DataSet) -> Result<Vec<VersionFile>, Reason> {
    let mut history = histories(layout).open(&set.id, HISTORY_WAIT)?;
    let newest = history.newest()?.number;
    Ok(history.files(newest)?.1)
}

/// One file of the newest version. `None` when it has no such file, `OverBytes` when it is larger
/// than `max_bytes`.
pub fn newest_file(
    layout: &Drive9Layout,
    set: &DataSet,
    inside: &str,
    max_bytes: u64,
) -> Result<Option<Vec<u8>>, Reason> {
    let mut history = histories(layout).open(&set.id, HISTORY_WAIT)?;
    let newest = history.newest()?.number;
    Ok(history.read_file(newest, inside, max_bytes)?)
}

/// Whether the newest version holds a database, a non-empty `app.db`: then a machine that has
/// none has lost the app's data (DS-R238).
pub fn has_database(layout: &Drive9Layout, set: &DataSet) -> Result<bool, Reason> {
    let files = newest_files(layout, set)?;
    Ok(files.iter().any(|f| f.path == "app.db" && f.size > 0))
}
