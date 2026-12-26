//! The operator's settings for copies of app data elsewhere, and what a change of them does to the
//! copies (DS-R600 to R606, R610, R635, R636).
//!
//! Only the name of the password is stored. A change is checked, tried on the storage and written
//! while no request of the sender runs, so nothing with the old settings starts after it.

use std::time::Duration;

use rusqlite::{params, Transaction};
use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};
use url::Url;
use vam_storage::copy_format::{CheckCode, LockKey};

use crate::copies::records::{sets_in, status_in, to_json, SetRow, SetState, Status};
use crate::copies::storage::{Storage, StorageError};
use crate::copies::{random_name, rfc3339, Code};
use crate::data_sets::now_ms;
use crate::error::OrchestratorError;
use crate::secrets::copies::{CopiesSecretError, CHECK_CODE_PREFIX};
use crate::secrets::{SecretsVault, COPIES_PREFIX};
use crate::workflow::SqliteWorkflowStore;

pub const AUDIT_CHANGED: &str = "vam.v1.node.copies_changed";
/// How long the test of a storage may take.
pub(crate) const TEST_WITHIN: Duration = Duration::from_secs(30);

/// Where the copies go.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StorageSettings {
    /// `https://host` or `https://host:port`.
    pub endpoint: String,
    pub region: String,
    pub bucket: String,
    pub folder: String,
    pub access_key_id: String,
    pub secret_key_ref: String,
}

/// The place of a set: what must stay the same for the set to go on.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Place {
    pub endpoint: String,
    pub bucket: String,
    pub folder: String,
}

impl StorageSettings {
    pub fn place(&self) -> Place {
        Place {
            endpoint: self.endpoint.clone(),
            bucket: self.bucket.clone(),
            folder: self.folder.clone(),
        }
    }

    /// The host that the password's allowed destinations have to name.
    pub fn host(&self) -> String {
        let url = Url::parse(&self.endpoint).ok();
        let host = url.as_ref().and_then(Url::host_str);
        host.unwrap_or_default().to_string()
    }
}

/// What is stored.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CopiesSettings {
    pub enabled: bool,
    pub storage: Option<StorageSettings>,
    /// The public key, `age1...`.
    pub recipient: Option<String>,
}

/// The body of `PUT /v1/node/copies`, checked for its form.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Change {
    pub settings: CopiesSettings,
    pub based_on: Option<String>,
    pub start_over: bool,
    pub forget_older: Vec<String>,
}

/// Why a change was refused. Nothing was stored then.
#[derive(Debug)]
pub enum Refusal {
    /// 400 `input_invalid`.
    Invalid {
        field: &'static str,
        text: &'static str,
    },
    KeyMissing,
    SettingsChanged,
    TestFailed(StorageError),
    Store(OrchestratorError),
}

impl From<OrchestratorError> for Refusal {
    fn from(e: OrchestratorError) -> Self {
        Self::Store(e)
    }
}

fn invalid(field: &'static str, text: &'static str) -> Refusal {
    Refusal::Invalid { field, text }
}

// ---- the form of the body ----------------------------------------------------------------------

/// Refuses every field that isn't in `known`. An unknown name isn't repeated.
fn only(map: &Map<String, Value>, known: &[&str], field: &'static str) -> Result<(), Refusal> {
    if map.keys().all(|name| known.contains(&name.as_str())) {
        return Ok(());
    }
    Err(invalid(field, "there is a field that isn't known"))
}

fn flag(map: &Map<String, Value>, field: &'static str) -> Result<Option<bool>, Refusal> {
    match map.get(field) {
        None => Ok(None),
        Some(Value::Bool(on)) => Ok(Some(*on)),
        Some(_) => Err(invalid(field, "must be true or false")),
    }
}

impl Change {
    pub fn parse(body: &str) -> Result<Self, Refusal> {
        let body: Value = serde_json::from_str(body)
            .map_err(|_| invalid("body", "the body is not a JSON object"))?;
        let Value::Object(body) = body else {
            return Err(invalid("body", "the body is not a JSON object"));
        };
        let known = [
            "enabled",
            "storage",
            "key",
            "basedOn",
            "startOver",
            "forgetOlder",
        ];
        only(&body, &known, "body")?;
        let enabled = flag(&body, "enabled")?.ok_or_else(|| invalid("enabled", "is required"))?;
        let based_on = match body.get("basedOn") {
            Some(Value::Null) => None,
            Some(Value::String(at)) => Some(at.clone()),
            _ => {
                return Err(invalid(
                    "basedOn",
                    "must be the updatedAt you read, or null for the first time",
                ))
            }
        };
        let storage = match body.get("storage") {
            None | Some(Value::Null) => None,
            Some(Value::Object(storage)) => Some(parse_storage(storage)?),
            Some(_) => return Err(invalid("storage", "must be an object or null")),
        };
        if enabled && storage.is_none() {
            return Err(invalid("storage", "is required to turn copies on"));
        }
        let recipient = match body.get("key") {
            None | Some(Value::Null) => None,
            Some(Value::Object(key)) => {
                only(key, &["recipient"], "key")?;
                let text = key.get("recipient").and_then(Value::as_str);
                let key = text.and_then(LockKey::parse);
                let bad = || {
                    invalid(
                        "key.recipient",
                        "must be a public key that begins with age1",
                    )
                };
                Some(key.ok_or_else(bad)?.to_string())
            }
            Some(_) => return Err(invalid("key", "must be an object or null")),
        };
        let forget_older = match body.get("forgetOlder") {
            None => Vec::new(),
            Some(list) => serde_json::from_value(list.clone())
                .map_err(|_| invalid("forgetOlder", "must be a list of paths"))?,
        };
        Ok(Self {
            settings: CopiesSettings {
                enabled,
                storage,
                recipient,
            },
            based_on,
            start_over: flag(&body, "startOver")?.unwrap_or(false),
            forget_older,
        })
    }
}

fn parse_storage(map: &Map<String, Value>) -> Result<StorageSettings, Refusal> {
    let known = [
        "endpoint",
        "region",
        "bucket",
        "folder",
        "accessKeyId",
        "secretKeyRef",
    ];
    only(map, &known, "storage")?;
    let text = |name: &str, field: &'static str| {
        let text = map.get(name).and_then(Value::as_str);
        text.ok_or_else(|| invalid(field, "is required, as text"))
    };
    let made_of = |text: &str, most: usize, more: &str| {
        let fits = |c: char| c.is_ascii_alphanumeric() || more.contains(c);
        (1..=most).contains(&text.len()) && text.chars().all(fits)
    };

    let endpoint = parse_endpoint(text("endpoint", "storage.endpoint")?)?;
    let region = text("region", "storage.region")?;
    if !made_of(region, 64, "-_") {
        return Err(invalid(
            "storage.region",
            "must be 1 to 64 letters, digits or hyphens",
        ));
    }
    let bucket = text("bucket", "storage.bucket")?;
    let ends = |c: Option<char>| c.is_some_and(|c| c.is_ascii_alphanumeric());
    if !(3..=63).contains(&bucket.len())
        || !made_of(bucket, 63, ".-")
        || bucket.chars().any(|c| c.is_ascii_uppercase())
        || bucket.contains("..")
        || !ends(bucket.chars().next())
        || !ends(bucket.chars().last())
    {
        return Err(invalid("storage.bucket", "is not the name of a bucket"));
    }
    let folder = text("folder", "storage.folder")?;
    let part = |part: &str| made_of(part, 200, "-_.") && !part.starts_with('.');
    if folder.len() > 200 || !folder.split('/').all(part) {
        return Err(invalid(
            "storage.folder",
            "must be names of letters, digits, hyphens, dots and underscores, with / between them",
        ));
    }
    let access_key_id = text("accessKeyId", "storage.accessKeyId")?;
    if !made_of(access_key_id, 256, "-_.+=:@") {
        return Err(invalid("storage.accessKeyId", "is not an access key id"));
    }
    let secret_key_ref = text("secretKeyRef", "storage.secretKeyRef")?;
    let named = secret_key_ref.strip_prefix(COPIES_PREFIX);
    if !named.is_some_and(|name| made_of(name, 120, "-_./"))
        || secret_key_ref.starts_with(CHECK_CODE_PREFIX)
    {
        return Err(invalid(
            "storage.secretKeyRef",
            "must be the name of a stored secret that begins with copies/",
        ));
    }
    Ok(StorageSettings {
        endpoint,
        region: region.to_string(),
        bucket: bucket.to_string(),
        folder: folder.to_string(),
        access_key_id: access_key_id.to_string(),
        secret_key_ref: secret_key_ref.to_string(),
    })
}

/// `https://host[:port]` without anything else, as it is stored and compared.
fn parse_endpoint(text: &str) -> Result<String, Refusal> {
    let bad = || {
        invalid(
            "storage.endpoint",
            "must be a plain address like https://host",
        )
    };
    let url = Url::parse(text).map_err(|_| bad())?;
    let host = url.host_str().filter(|host| !host.is_empty());
    let host = host.ok_or_else(bad)?.to_ascii_lowercase();
    let plain = match url.port() {
        Some(port) => format!("https://{host}:{port}"),
        None => format!("https://{host}"),
    };
    // Compared with the text itself, so that a user, a path, a query or white space shows. The
    // usual port may be written out.
    let given = text.strip_suffix('/').unwrap_or(text).to_ascii_lowercase();
    if url.scheme() != "https" || (given != plain && given != format!("{plain}:443")) {
        return Err(bad());
    }
    Ok(plain)
}

// ---- the secrets behind the settings -----------------------------------------------------------

fn secret_refusal(
    e: CopiesSecretError,
    field: &'static str,
    missing: &'static str,
    wrong: &'static str,
) -> Refusal {
    match e {
        CopiesSecretError::Missing => invalid(field, missing),
        CopiesSecretError::WrongHost | CopiesSecretError::WrongKey => invalid(field, wrong),
        CopiesSecretError::Vault(OrchestratorError::SecretDecryptFailed(_)) => {
            invalid(field, "the stored secret can't be opened, store it again")
        }
        CopiesSecretError::Vault(e) => Refusal::Store(e),
    }
}

/// The client for the storage of `settings`, with the password that is stored now.
pub(crate) fn open_storage(
    vault: &SecretsVault,
    settings: &StorageSettings,
) -> Result<Result<Storage, StorageError>, CopiesSecretError> {
    use secrecy::ExposeSecret;
    let password = vault.copies_password(&settings.secret_key_ref, &settings.host())?;
    Ok(storage_client(settings, password.expose_secret()))
}

pub(crate) fn storage_client(
    settings: &StorageSettings,
    password: &str,
) -> Result<Storage, StorageError> {
    Storage::new(settings, password, stand_in(&settings.endpoint))
}

/// The settings if they have the form that `PUT /v1/node/copies` asks for.
pub(crate) fn checked_storage(settings: &StorageSettings) -> Result<StorageSettings, Refusal> {
    match json!(settings) {
        Value::Object(map) => parse_storage(&map),
        _ => Err(invalid("storage", "is not a storage")),
    }
}

/// The plain address that stands in for a storage: in tests for `https://127.0.0.1:<port>`, and in
/// process mode for the origins it names. A release build has no stand-ins.
fn stand_in(endpoint: &str) -> Option<Url> {
    #[cfg(any(test, feature = "test-support"))]
    if let Some(port) = endpoint.strip_prefix("https://127.0.0.1:") {
        return Url::parse(&format!("http://127.0.0.1:{port}")).ok();
    }
    #[cfg(feature = "process-guest")]
    return crate::process_mode::copies_origin(endpoint);
    #[cfg(not(feature = "process-guest"))]
    {
        let _ = endpoint;
        None
    }
}

// ---- a change ----------------------------------------------------------------------------------

/// Checks, tries and writes a change (DS-R600, R602, R606).
pub async fn change(
    store: &SqliteWorkflowStore,
    vault: &SecretsVault,
    change: &Change,
    who: &str,
) -> Result<(), Refusal> {
    // Waits for the request that is running, and keeps others out until the change is written.
    let _turn = store.copies_line.turn.lock().await;
    let status = store.copies_status()?;
    let today = status.as_ref().map(|s| rfc3339(s.updated_at * 1000));
    if change.based_on != today {
        return Err(Refusal::SettingsChanged);
    }
    let sets = store.copy_sets()?;
    for path in &change.forget_older {
        named_older(&sets, path)?;
    }
    let settings = &change.settings;
    let mut keeps_old_files = false;
    let mut key = None;
    if settings.enabled {
        let recipient = settings.recipient.as_deref().and_then(LockKey::parse);
        let lock_key = recipient.ok_or(Refusal::KeyMissing)?;
        let storage = settings
            .storage
            .as_ref()
            .ok_or_else(|| invalid("storage", "is required to turn copies on"))?;
        let client = open_storage(vault, storage).map_err(|e| {
            secret_refusal(
                e,
                "storage.secretKeyRef",
                "there is no org-scope secret with this name",
                "the secret's allowed destinations don't name the storage's host",
            )
        })?;
        let code = vault.copies_check_code(&lock_key).map_err(|e| {
            secret_refusal(
                e,
                "key.recipient",
                "there is no check code for this key. Make the key with: vam node copies new-key",
                "the stored check code is of another key",
            )
        })?;
        let client = client.map_err(Refusal::TestFailed)?;
        let tested = client.try_out(&storage.folder, TEST_WITHIN).await;
        tested.map_err(Refusal::TestFailed)?;
        keeps_old_files = client.keeps_old_files();
        key = Some((lock_key, code));
    }
    let done = store.durably(|conn| {
        let tx = conn.transaction()?;
        let done = Applying {
            tx: &tx,
            change,
            status: status.as_ref(),
            key: key.as_ref(),
            keeps_old_files,
        }
        .apply()?;
        if done.is_ok() {
            tx.commit()?;
        }
        Ok(done)
    })?;
    let changed = done?;
    if !changed.is_empty() {
        let facts = json!({ "changed": changed, "enabled": settings.enabled,
                            "recipient": settings.recipient });
        let facts = facts.to_string();
        if let Err(e) = store.record_identity_audit_event(who, AUDIT_CHANGED, facts.as_bytes()) {
            tracing::error!("a change of the copies is not in the audit log: {e}");
        }
    }
    if !settings.enabled {
        crate::copies::notice::resolve(store);
    }
    store.copies_line.wake.notify_one();
    Ok(())
}

/// Why the set that was today's isn't any more.
pub(crate) const NEW_KEY: &str = "new_key";
const MOVED: &str = "moved";
const STARTED_OVER: &str = "started_over";
const TAKEN_OVER: &str = "taken_over";
/// This machine was brought back from the set.
pub(crate) const RESTORED: &str = "restored";
/// The operator took the set off the list. The row stays, so it isn't found again as unknown.
pub(crate) const FORGOTTEN: &str = "forgotten";

/// The set that `forgetOlder` names.
fn named_older<'s>(sets: &'s [SetRow], path: &str) -> Result<&'s SetRow, Refusal> {
    let named = sets.iter().find(|set| {
        let why = set.why.as_deref().unwrap_or_default();
        set.path() == path && [MOVED, STARTED_OVER, TAKEN_OVER, RESTORED].contains(&why)
    });
    named.ok_or_else(|| {
        invalid(
            "forgetOlder",
            "names a path that isn't in olderCopies, or one that can't be forgotten",
        )
    })
}

struct Applying<'a> {
    tx: &'a Transaction<'a>,
    change: &'a Change,
    status: Option<&'a Status>,
    key: Option<&'a (LockKey, CheckCode)>,
    keeps_old_files: bool,
}

impl Applying<'_> {
    /// Answers what changed, for the audit log.
    fn apply(&self) -> rusqlite::Result<Result<Vec<&'static str>, Refusal>> {
        let (tx, new) = (self.tx, &self.change.settings);
        // The status was read before the test: nothing else writes settings meanwhile, but a
        // second process on this database might.
        let now = status_in(tx)?;
        let same = |s: &Status| (s.generation, s.updated_at);
        if now.as_ref().map(same) != self.status.map(same) {
            return Ok(Err(Refusal::SettingsChanged));
        }
        let sets = sets_in(tx)?;
        if let Err(refusal) = self.forget(&sets)? {
            return Ok(Err(refusal));
        }

        let was = self.status.map(|s| s.settings.clone()).unwrap_or_default();
        // Turning copies off hides the state, and the set is the other machine's all the same.
        let taken_over = self.status.is_some_and(|s| s.taken_over);
        let stopped = self.status.is_some_and(|s| s.state == TAKEN_OVER);
        let current = sets.iter().find(|set| set.state == SetState::Current);
        let set_name = self.today(&sets, current, taken_over)?;

        let same_set = set_name.as_deref() == current.map(|set| set.name.as_str());
        let state = match new.enabled {
            false => "off",
            // Another machine took the copies over. Only a new set ends that.
            true if stopped && same_set => TAKEN_OVER,
            true => "working",
        };
        let old_state = self.status.map(|s| s.state.clone());
        let state_since = match self.status {
            Some(status) if old_state.as_deref() == Some(state) => status.state_since,
            _ => now_ms(),
        };
        let last_copy_at = self
            .status
            .and_then(|s| s.last_copy_at)
            .filter(|_| same_set);
        // Seconds are what the API shows, so two changes in one second still differ.
        let updated_at = self
            .status
            .map_or(0, |s| s.updated_at + 1)
            .max(now_ms() / 1000);
        let keeps = match (new.enabled, self.status) {
            (true, _) => self.keeps_old_files,
            (false, status) => status.is_some_and(|s| s.keeps_old_files),
        };
        tx.execute(
            "INSERT INTO node_copies_settings (id, settings_json, set_name, generation, updated_at,
                state, state_since, last_copy_at, keeps_old_files, taken_over)
             VALUES (1, ?1, ?2, 1, ?3, ?4, ?5, ?6, ?7, ?8)
             ON CONFLICT(id) DO UPDATE SET settings_json = excluded.settings_json,
                set_name = excluded.set_name, generation = generation + 1,
                updated_at = excluded.updated_at, state = excluded.state,
                state_since = excluded.state_since, last_copy_at = excluded.last_copy_at,
                keeps_old_files = excluded.keeps_old_files, last_error = NULL, failed_rounds = 0,
                failing_ms = 0, taken_over = excluded.taken_over,
                -- The next notice is about something else.
                since_notice_ms = CASE WHEN taken_over AND NOT excluded.taken_over THEN NULL
                    ELSE since_notice_ms END",
            params![
                to_json(new)?,
                set_name,
                updated_at,
                state,
                state_since,
                last_copy_at,
                keeps,
                taken_over && same_set
            ],
        )?;

        let mut changed = Vec::new();
        if new.enabled != was.enabled {
            changed.push(if new.enabled {
                "turned_on"
            } else {
                "turned_off"
            });
        }
        let place = |s: &CopiesSettings| s.storage.as_ref().map(StorageSettings::place);
        if place(new) != place(&was) {
            changed.push("place");
        }
        let rest = |s: &CopiesSettings| {
            let storage = s.storage.clone();
            storage.map(|s| (s.region, s.access_key_id, s.secret_key_ref))
        };
        if rest(new) != rest(&was) {
            changed.push("access");
        }
        if new.recipient != was.recipient {
            changed.push("key");
        }
        if self.change.start_over {
            changed.push(STARTED_OVER);
        }
        if !self.change.forget_older.is_empty() {
            changed.push("forgot_older");
        }
        Ok(Ok(changed))
    }

    fn forget(&self, sets: &[SetRow]) -> rusqlite::Result<Result<(), Refusal>> {
        for path in &self.change.forget_older {
            let set = match named_older(sets, path) {
                Ok(set) => set,
                Err(refusal) => return Ok(Err(refusal)),
            };
            self.leave(&set.name, FORGOTTEN)?;
        }
        Ok(Ok(()))
    }

    fn leave(&self, set: &str, why: &str) -> rusqlite::Result<()> {
        self.tx.execute(
            "UPDATE data_copy_sets SET state = 'left', why = ?2, state_at = ?3 WHERE name = ?1",
            params![set, why, now_ms()],
        )?;
        Ok(())
    }

    /// The name of today's set after this change: the same one, a new one, or none.
    fn today(
        &self,
        sets: &[SetRow],
        current: Option<&SetRow>,
        taken_over: bool,
    ) -> rusqlite::Result<Option<String>> {
        let new = &self.change.settings;
        let place = new.storage.as_ref().map(StorageSettings::place);
        let why = current.and_then(|set| {
            // While copies are off, only an order to start over ends a set. A form that is saved
            // without a key or a place doesn't.
            let on = new.enabled;
            if self.change.start_over {
                Some(STARTED_OVER)
            } else if on && place.as_ref() != Some(&set.place) {
                Some(MOVED)
            } else if on && new.recipient.as_deref() != Some(&set.recipient) {
                Some(NEW_KEY)
            } else {
                None
            }
        });
        if let (None, Some(set)) = (why, current) {
            return Ok(Some(set.name.clone()));
        }
        // VAM lost the row of today's set. A new set would hide it, so only an order starts one.
        let lost = self.status.and_then(|s| s.set_name.clone());
        if current.is_none() && lost.is_some() && !self.change.start_over {
            return Ok(lost);
        }
        if let (Some(set), Some(why)) = (current, why) {
            let gone = why == NEW_KEY && !taken_over;
            if gone {
                self.tx.execute(
                    "UPDATE data_copy_sets SET state = 'replaced', why = ?2, state_at = ?3
                     WHERE name = ?1",
                    params![set.name, NEW_KEY, now_ms()],
                )?;
            } else {
                self.leave(&set.name, if taken_over { TAKEN_OVER } else { why })?;
            }
        }
        if taken_over || self.change.start_over || why == Some(MOVED) {
            let why = match why {
                _ if taken_over => TAKEN_OVER,
                Some(MOVED) => MOVED,
                _ => STARTED_OVER,
            };
            for older in sets.iter().filter(|set| set.state == SetState::Replaced) {
                self.leave(&older.name, why)?;
            }
        }
        let (Some((key, code)), Some(place)) = (self.key, place) else {
            return Ok(None);
        };
        let name = random_name();
        // Only a new key in the same place inherits what the old set knew.
        let old = current.filter(|_| why == Some(NEW_KEY) && !taken_over);
        let mut users = old
            .map(|set| set.must_have_users.clone())
            .unwrap_or_default();
        if let Some(confirmed) = old.and_then(|set| set.confirmed.as_ref()) {
            users.extend(confirmed.users.iter().cloned());
        }
        users.sort();
        users.dedup();
        let blocked = old.and_then(|set| set.problem);
        let blocked = blocked.filter(|code| *code == Code::ListChanged);
        self.tx.execute(
            "INSERT INTO data_copy_sets (name, endpoint, bucket, folder, recipient, check_name,
                check_sum, created_at, state, state_at, must_have_users, problem)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, 'current', ?8, ?9, ?10)",
            params![
                name,
                place.endpoint,
                place.bucket,
                place.folder,
                key.to_string(),
                key.check_code_name(),
                code.checksum(),
                now_ms(),
                to_json(&users)?,
                blocked.map(Code::as_str)
            ],
        )?;
        if let Some(old) = old {
            self.tx.execute(
                "INSERT INTO data_copies (set_name, page_id, problem, seen_n, seen_sum,
                    removal, removal_no)
                 SELECT ?1, page_id, problem, seen_n, seen_sum, removal, removal_no
                 FROM data_copies
                 WHERE set_name = ?2 AND files_gone = 0 AND removal IS NOT 'app'",
                [&name, &old.name],
            )?;
        }
        Ok(Some(name))
    }
}

impl SetRow {
    /// The set's folder in the bucket.
    pub fn path(&self) -> String {
        crate::copies::storage::join(&self.place.folder, &self.name)
    }
}

impl SqliteWorkflowStore {
    /// Whether an app has a mark of a delete that has begun and isn't done.
    pub(crate) fn deletes_begun(
        &self,
    ) -> Result<std::collections::HashSet<String>, OrchestratorError> {
        let conn = self.pages_conn()?;
        let mut stmt = conn.prepare(
            "SELECT page_id FROM data_removals WHERE state = 'started' AND kind IN ('data', 'app')",
        )?;
        let rows = stmt.query_map([], |r| r.get(0))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }
}

#[cfg(test)]
mod tests;
