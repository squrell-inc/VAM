//! The lists that say what a set and an app hold, and the note of a take-over.

use std::collections::{BTreeMap, BTreeSet};

use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::lock::{lock_bytes, unlock, CheckCode, LockKey, RecoveryKey};
use super::piece::check_path;
use super::{hex, unhex, valid_name, CopyError, FORMAT};

/// Every list is stored with this header: its `listId`.
pub const LIST_ID_HEADER: &str = "x-amz-meta-vam-list";
/// No list is read into memory beyond this.
pub const MAX_LIST_BYTES: u64 = 256 * 1024 * 1024;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Person {
    pub user_id: String,
    pub username: String,
    pub display_name: Option<String>,
    pub namespace: Option<String>,
    pub tenant_id: String,
    pub role: String,
    /// Scrambled, as VAM stores it.
    pub password_hash: Option<String>,
    pub password_updated_at: Option<i64>,
    pub created_at: i64,
    pub deactivated_at: Option<i64>,
}

/// The list of a set: its people and the names of its app folders.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SetList {
    pub format: u32,
    pub vam_version: String,
    pub set: String,
    pub list_id: String,
    pub written_at: String,
    /// One higher with each list of this set.
    pub seq: u64,
    pub apps: Vec<String>,
    pub removed_apps: Vec<String>,
    /// The node's setting for sharing with the whole company.
    pub org_sharing: bool,
    pub people: Vec<Person>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PageFacts {
    pub page_id: String,
    pub owner_user_id: String,
    pub path: String,
    pub title: String,
    pub size: Option<String>,
    pub refresh_note: Option<String>,
    pub version: i64,
    pub version_created_at: i64,
    pub created_at: i64,
    pub updated_at: i64,
    pub template_scope: Option<String>,
    pub audience: String,
    pub audience_user_ids: Vec<String>,
    /// The level of the whole company. Left out when it has none, which keeps the checksum of
    /// the other apps' lists.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub org_level: Option<String>,
    /// The level of each person named, by user id. Left out when nobody has one.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub audience_levels: BTreeMap<String, String>,
    /// The people picked to approve, by user id. Left out when nobody is one.
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub approvers: BTreeSet<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkspaceFacts {
    pub space_id: String,
    pub label: String,
    pub owner_user_id: String,
    pub app: Option<SharedApp>,
    /// The stored key under which a program finds the workspace. Already a checksum.
    pub ref_key: Option<String>,
    /// The workspace is the app's own place, which has no agent and no App. Left out when it isn't,
    /// so the list of any other app is as it was.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub app_place: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SharedApp {
    pub app_id: String,
    pub name: String,
    pub kind: String,
    pub stage: String,
    pub owner_user_id: String,
    pub created_at: i64,
    pub deactivated_at: Option<i64>,
    pub retention: Option<Value>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Needs {
    pub passwords: Vec<String>,
    pub connections: Vec<String>,
}

/// What a button needs to start the right machine, and nothing else of the agent (DS-R618).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentFacts {
    pub urn: String,
    pub display_name: String,
    pub version: String,
    pub owner_user_id: String,
    pub image_ref: Option<String>,
    pub vm_size: Value,
    pub visibility: String,
    pub access_mode: String,
    pub user_ids: Vec<String>,
    pub needs: Needs,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DataSetFacts {
    pub folder: String,
    pub created_at: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ListedVersion {
    pub n: u64,
    pub checksum: String,
}

/// A locked file: `bytes` and `sha256` are of the file as it is stored.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Piece {
    pub name: String,
    pub bytes: u64,
    pub sha256: String,
    pub from: u64,
    pub to: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FilesPiece {
    pub name: String,
    pub bytes: u64,
    pub sha256: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HistoryFacts {
    /// The version that the copy reaches.
    pub to: u64,
    pub versions: Vec<ListedVersion>,
    pub pieces: Vec<Piece>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PublishedFiles {
    pub page_version: i64,
    pub piece: FilesPiece,
}

/// The list of one app.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AppList {
    pub format: u32,
    pub vam_version: String,
    pub set: String,
    pub app: String,
    pub list_id: String,
    pub written_at: String,
    /// The `seq` of the set's list that was confirmed when this was written.
    pub set_seq: u64,
    pub page: PageFacts,
    pub workspace: WorkspaceFacts,
    pub agent: AgentFacts,
    pub data_set: DataSetFacts,
    pub history: HistoryFacts,
    pub files: PublishedFiles,
}

impl AppList {
    /// The names of every piece that this list needs.
    pub fn piece_names(&self) -> impl Iterator<Item = &str> {
        let history = self.history.pieces.iter().map(|p| p.name.as_str());
        history.chain(std::iter::once(self.files.piece.name.as_str()))
    }
}

/// A list as the storage gives it.
#[derive(Debug, Clone, Copy)]
pub struct Stored<'a> {
    pub bytes: &'a [u8],
    /// From the header [`LIST_ID_HEADER`].
    pub list_id: &'a str,
}

fn signed_for(kind: &str) -> String {
    format!("vam-list-1 {kind}\n")
}

fn make(
    kind: &str,
    list: &impl Serialize,
    key: &LockKey,
    code: &CheckCode,
) -> std::io::Result<Vec<u8>> {
    let json = serde_json::to_vec(list)?;
    let mut content = code.sign(&[signed_for(kind).as_bytes(), &json]).to_vec();
    content.extend_from_slice(&json);
    lock_bytes(key, &content)
}

impl SetList {
    /// The locked, signed list.
    pub fn make(&self, key: &LockKey, code: &CheckCode) -> std::io::Result<Vec<u8>> {
        make("set", self, key, code)
    }

    /// Opens the list that lies in the folder `set` (DS-R614).
    pub fn open(stored: Stored<'_>, key: &RecoveryKey, set: &str) -> Result<Self, CopyError> {
        let list: SetList = open("set", stored, key)?;
        let names = list.apps.iter().chain(&list.removed_apps);
        if list.set != set
            || !valid_name(set)
            || list.list_id != stored.list_id
            || !names.clone().all(|name| valid_name(name))
        {
            return Err(CopyError::WrongPlace);
        }
        Ok(list)
    }
}

impl AppList {
    pub fn make(&self, key: &LockKey, code: &CheckCode) -> std::io::Result<Vec<u8>> {
        make("app", self, key, code)
    }

    /// Opens the list that lies in the folder `app` of the set that `set` is the list of.
    pub fn open(
        stored: Stored<'_>,
        key: &RecoveryKey,
        set: &SetList,
        app: &str,
    ) -> Result<Self, CopyError> {
        let list: AppList = open("app", stored, key)?;
        if list.set != set.set
            || list.app != app
            || !valid_name(app)
            || list.list_id != stored.list_id
            || !list.piece_names().all(valid_name)
            || check_path(&list.page.path).is_err()
            || check_path(&list.data_set.folder).is_err()
        {
            return Err(CopyError::WrongPlace);
        }
        if set.removed_apps.iter().any(|name| name == app) {
            return Err(CopyError::RemovedApp);
        }
        if set.seq < list.set_seq {
            return Err(CopyError::OlderPeople);
        }
        Ok(list)
    }
}

fn open<T: DeserializeOwned>(
    kind: &str,
    stored: Stored<'_>,
    key: &RecoveryKey,
) -> Result<T, CopyError> {
    use std::io::Read;
    const STEP: &str = "read a list";
    let mut content = Vec::new();
    unlock(key, stored.bytes)?
        .take(MAX_LIST_BYTES + 1)
        .read_to_end(&mut content)
        .map_err(|_| CopyError::Damaged(STEP))?;
    if content.len() as u64 > MAX_LIST_BYTES {
        return Err(CopyError::Damaged(STEP));
    }
    let (mac, json) = content
        .split_at_checked(32)
        .ok_or(CopyError::Damaged(STEP))?;
    if !key
        .check_code()
        .signed(&[signed_for(kind).as_bytes(), json], mac)
    {
        return Err(CopyError::NotSigned);
    }
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct Head {
        format: u32,
        #[serde(default)]
        vam_version: String,
    }
    // The format first: a later one may have other fields.
    let head: Head = serde_json::from_slice(json).map_err(|_| CopyError::Damaged(STEP))?;
    if head.format > FORMAT {
        return Err(CopyError::NewerFormat {
            format: head.format,
            vam_version: head.vam_version,
        });
    }
    serde_json::from_slice(json).map_err(|_| CopyError::Damaged(STEP))
}

/// The note that stops the machine whose copies were brought back elsewhere. Not locked, because
/// that machine has to read it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TakeOver {
    pub format: u32,
    pub set: String,
    /// The set that the other machine makes now.
    pub by: String,
    pub at: String,
    pub mac: String,
}

impl TakeOver {
    pub fn new(set: &str, by: &str, at: &str, code: &CheckCode) -> Self {
        let mut note = Self {
            format: FORMAT,
            set: set.to_string(),
            by: by.to_string(),
            at: at.to_string(),
            mac: String::new(),
        };
        note.mac = hex(&code.sign(&[note.signed_text().as_bytes()]));
        note
    }

    fn signed_text(&self) -> String {
        format!("vam-taken-over-1\n{}\n{}\n{}", self.set, self.by, self.at)
    }

    /// The note, if it is about `set` and its signature fits.
    pub fn read(bytes: &[u8], set: &str, code: &CheckCode) -> Option<Self> {
        let note: Self = serde_json::from_slice(bytes).ok()?;
        let mac = unhex::<32>(&note.mac)?;
        (note.set == set && code.signed(&[note.signed_text().as_bytes()], &mac)).then_some(note)
    }
}
