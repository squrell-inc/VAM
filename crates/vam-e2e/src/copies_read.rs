//! Opens the copies of app data on a storage with the recovery key alone, as a restore does: no
//! database, no settings, nothing of the machine that made them (DS6).

use std::collections::{BTreeMap, HashMap};
use std::io::Cursor;

use vam_storage::copy_format::{
    read_files, valid_name, AppList, HistoryReader, RecoveryKey, SetList, Stored,
};

use crate::object_storage::Object;

/// Path to bytes.
pub type Files = BTreeMap<String, Vec<u8>>;

#[derive(Debug, Clone)]
pub struct OpenedApp {
    pub list: AppList,
    /// Every version the list names.
    pub versions: BTreeMap<u64, Files>,
    /// The published files.
    pub files: Files,
}

impl OpenedApp {
    pub fn newest(&self) -> &Files {
        static NONE: Files = Files::new();
        self.versions.values().next_back().unwrap_or(&NONE)
    }
}

#[derive(Debug, Clone)]
pub struct OpenedSet {
    pub list: SetList,
    /// By page id.
    pub apps: BTreeMap<String, OpenedApp>,
}

/// The names of the sets in `<bucket>/<folder>/` that have a list.
pub fn sets(objects: &BTreeMap<String, Object>, folder: &str) -> Vec<String> {
    let inside = format!("{folder}/");
    let names = objects.keys().filter_map(|name| {
        let set = name.strip_prefix(&inside)?.strip_suffix("/list")?;
        valid_name(set).then(|| set.to_string())
    });
    names.collect()
}

/// Opens one set, or says what in it doesn't open. `folder` is `<bucket>/<folder>`.
pub fn open_set(
    objects: &BTreeMap<String, Object>,
    folder: &str,
    set: &str,
    key: &RecoveryKey,
) -> Result<OpenedSet, String> {
    let path = format!("{folder}/{set}");
    let stored = |name: &str| {
        let object = objects.get(name)?;
        Some(Stored {
            bytes: &object.bytes,
            list_id: object.list_id.as_deref().unwrap_or_default(),
        })
    };
    let list = stored(&format!("{path}/list")).ok_or("the set has no list")?;
    let list = SetList::open(list, key, set).map_err(|e| format!("the set's list: {e}"))?;
    let mut apps = BTreeMap::new();
    let folders: Vec<&str> = objects
        .keys()
        .filter_map(|name| {
            let folder = name.strip_prefix(&path)?.strip_prefix('/')?;
            folder.strip_suffix("/list")
        })
        .collect();
    for app in folders {
        if list.removed_apps.iter().any(|removed| removed == app) {
            continue;
        }
        let place = format!("{path}/{app}");
        let stored = stored(&format!("{place}/list")).ok_or("an app lost its list")?;
        let opened = AppList::open(stored, key, &list, app)
            .map_err(|e| format!("the list of {app}: {e}"))
            .and_then(|list| open_app(objects, &place, list, key))?;
        apps.insert(opened.list.page.page_id.clone(), opened);
    }
    Ok(OpenedSet { list, apps })
}

fn open_app(
    objects: &BTreeMap<String, Object>,
    place: &str,
    list: AppList,
    key: &RecoveryKey,
) -> Result<OpenedApp, String> {
    let page = &list.page.page_id;
    let piece = |name: &str| {
        let object = objects.get(&format!("{place}/{name}"));
        let object = object.ok_or_else(|| format!("{page}: the piece {name} isn't there"))?;
        Ok::<_, String>(Cursor::new(&object.bytes[..]))
    };
    let mut reader = HistoryReader::new();
    let mut blocks: HashMap<[u8; 32], Vec<u8>> = HashMap::new();
    for named in &list.history.pieces {
        reader
            .add(named, piece(&named.name)?, key, &mut |sum, bytes| {
                blocks.insert(*sum, bytes.to_vec());
                Ok(())
            })
            .map_err(|e| format!("{page}: a history piece: {e}"))?;
    }
    if reader.reached() != list.history.to {
        return Err(format!("{page}: the pieces don't reach the last version"));
    }
    let mut versions = BTreeMap::new();
    for named in &list.history.versions {
        let (_, files) = reader
            .version(named)
            .map_err(|e| format!("{page}: version {}: {e}", named.n))?;
        let mut whole = Files::new();
        for file in files {
            let mut bytes = Vec::new();
            for block in &file.blocks {
                bytes.extend_from_slice(blocks.get(block).ok_or("a block isn't there")?);
            }
            whole.insert(file.path, bytes);
        }
        versions.insert(named.n, whole);
    }
    let named = &list.files.piece;
    let files = read_files(named, piece(&named.name)?, key)
        .map_err(|e| format!("{page}: the published files: {e}"))?;
    let files = files.into_iter().map(|f| (f.path, f.bytes)).collect();
    Ok(OpenedApp {
        list,
        versions,
        files,
    })
}

/// Everything in the bucket unlocked, for a search. Files that aren't locked come as they are, and
/// one that this key doesn't open is left out.
pub fn unlocked(objects: &BTreeMap<String, Object>, key: &RecoveryKey) -> Vec<(String, Vec<u8>)> {
    use std::io::Read;
    let mut all = Vec::new();
    for (name, object) in objects {
        let mut bytes = Vec::new();
        match vam_storage::copy_format::lock::unlock(key, &object.bytes[..]) {
            Ok(mut content) => {
                if content.read_to_end(&mut bytes).is_ok() {
                    all.push((name.clone(), bytes));
                }
            }
            Err(_) if !object.bytes.starts_with(b"age-encryption.org/") => {
                all.push((name.clone(), object.bytes.clone()));
            }
            Err(_) => {}
        }
    }
    all
}

/// The recovery key as text: `AGE-SECRET-KEY-1...`.
pub fn key_text(key: &RecoveryKey) -> String {
    use age::secrecy::ExposeSecret;
    key.text().expose_secret().to_string()
}
