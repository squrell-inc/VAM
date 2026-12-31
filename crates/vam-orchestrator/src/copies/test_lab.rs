//! A node with app data, its settings for copies, and a pretend storage beside it, for tests.

use std::path::Path;
use std::sync::Arc;

use url::Url;
use vam_e2e::copies_read::{self, OpenedApp, OpenedSet};
use vam_e2e::object_storage::{Object, ObjectStorage};
use vam_storage::copy_format::RecoveryKey;

use super::records::{CopyRow, SetRow, SetState, Status};
use super::round::{Ended, Sender};
use crate::data_sets::removals::{Asker, RemovalKind};
use crate::data_sets::tests::{files, page_json, Files, Lab, Root, SPACE};
use crate::node_copies::{self, Change, CopiesSettings, Refusal, StorageSettings};
use crate::pages::NewVersion;
use crate::secrets::{SecretKind, SecretsVault};

pub(crate) const BUCKET: &str = "acme-vam";
pub(crate) const FOLDER: &str = "vam/copies";
pub(crate) const PASSWORD: &str = "the-storage-password-9f3";
pub(crate) const PASSWORD_NAME: &str = "copies/storage-password";
pub(crate) const DAY: i64 = 24 * 60 * 60 * 1000 + 60_000;

/// `https://127.0.0.1:<port>` is a pretend storage without a certificate.
pub(crate) fn stand_in(endpoint: &str) -> Option<Url> {
    let rest = endpoint.strip_prefix("https://127.0.0.1:")?;
    Url::parse(&format!("http://127.0.0.1:{rest}")).ok()
}

pub(crate) struct CopiesLab {
    pub lab: Lab,
    pub storage: ObjectStorage,
    pub key: RecoveryKey,
    pub vault: Arc<SecretsVault>,
    pub sender: Sender,
    pub rt: Arc<tokio::runtime::Runtime>,
}

impl std::ops::Deref for CopiesLab {
    type Target = Lab;
    fn deref(&self) -> &Lab {
        &self.lab
    }
}

pub(crate) fn settings_for(storage: &ObjectStorage) -> StorageSettings {
    StorageSettings {
        endpoint: format!("https://127.0.0.1:{}", storage.port),
        region: "auto".into(),
        bucket: BUCKET.into(),
        folder: FOLDER.into(),
        access_key_id: "AK123".into(),
        secret_key_ref: PASSWORD_NAME.into(),
    }
}

impl CopiesLab {
    /// A node with one workspace, one user `alice`, and copies that are still off.
    pub fn new() -> Self {
        let lab = Self::on(Lab::new(), ObjectStorage::start().unwrap());
        lab.sql(&format!(
            "INSERT INTO spaces (space_id, owner_user_id, agent_urn, label, created_via, created_at,
                last_active_at) VALUES ('{SPACE}', 'alice', 'urn:vam:agent:test', 'Work', 'api', 1, 1)"
        ));
        lab.add_user("alice");
        // A start gives the workspace the rows it has on a real node.
        let lab = lab.restarted();
        lab.put_password();
        lab.put_code(&lab.key);
        lab
    }

    fn on(lab: Lab, storage: ObjectStorage) -> Self {
        let ledger = Arc::new(vam_telemetry::PartitionedAuditLedger::new());
        lab.store.set_audit_ledger(ledger);
        let vault = SecretsVault::for_tests(lab.store.clone());
        let mut sender = Sender::new(lab.store.clone(), vault.clone(), lab.layout.clone());
        // The disk of a test machine may be nearly full.
        sender.keep_free = 0;
        let rt = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build();
        Self {
            lab,
            storage,
            key: RecoveryKey::generate(),
            vault,
            sender,
            rt: Arc::new(rt.unwrap()),
        }
    }

    /// A node with these copies on.
    pub fn with_copies() -> Self {
        let lab = Self::new();
        lab.turn_on();
        lab
    }

    /// The same node after a restart: what vamd keeps in memory is gone.
    pub fn restarted(self) -> Self {
        let Self {
            lab,
            storage,
            key,
            vault,
            sender,
            rt,
        } = self;
        let Lab { root, store, .. } = lab;
        drop((store, vault, sender, rt));
        Self {
            key,
            ..Self::on(Lab::open(root), storage)
        }
    }

    /// A machine that was restored from the copies in `storage`.
    pub fn of_restored(root: Root, storage: ObjectStorage, key: &RecoveryKey) -> Self {
        let mut lab = Self::on(Lab::open(root), storage);
        let db = lab.lab.root.path().join("vam.db");
        lab.vault = Arc::new(SecretsVault::initialize(lab.store.clone(), &db).unwrap());
        lab.sender.vault = lab.vault.clone();
        lab.key = RecoveryKey::parse(&secret(key)).unwrap();
        lab
    }

    /// Another machine with the same disk, as a backup of the machine would give.
    pub fn clone_machine(&self) -> Self {
        let dir = tempfile::tempdir().unwrap();
        self.sql("PRAGMA wal_checkpoint(TRUNCATE)");
        let done = std::process::Command::new("cp")
            .arg("-a")
            .arg(format!("{}/.", self.lab.root.path().display()))
            .arg(dir.path())
            .status();
        assert!(done.unwrap().success());
        Self {
            key: RecoveryKey::parse(&secret(&self.key)).unwrap(),
            ..Self::on(Lab::open(Root::Fresh(dir)), self.storage.clone())
        }
    }

    pub fn sql(&self, sql: &str) {
        let conn = self.store.connection.lock().unwrap();
        conn.execute_batch(sql).unwrap();
    }

    pub fn ask<T: rusqlite::types::FromSql>(&self, sql: &str) -> T {
        let conn = self.store.connection.lock().unwrap();
        conn.query_row(sql, [], |r| r.get(0)).unwrap()
    }

    pub fn add_user(&self, id: &str) {
        self.sql(&format!(
            "INSERT INTO users (user_id, username, tenant_id, created_at, namespace, password_hash,
                password_updated_at)
             VALUES ('{id}', '{id}', '{id}', 1, 'ns-{id}', 'scrambled-{id}', 1)"
        ));
    }

    pub fn put_password(&self) {
        let there = vec!["https://127.0.0.1".to_string(), "127.0.0.1".to_string()];
        let kind = SecretKind::Egress;
        self.vault
            .put_copies_secret(PASSWORD_NAME, PASSWORD, kind, &there, None)
            .unwrap();
    }

    pub fn put_code(&self, key: &RecoveryKey) {
        let public = key.lock_key();
        let value = format!("{public}:{}", key.check_code().to_hex());
        let kind = SecretKind::Egress;
        self.vault
            .put_copies_secret(&public.check_code_name(), &value, kind, &[], None)
            .unwrap();
    }

    // ---- settings ----

    pub fn status(&self) -> Status {
        self.store.copies_status().unwrap().unwrap()
    }

    /// The change that turns copies on with these settings.
    pub fn change(&self) -> Change {
        let status = self.store.copies_status().unwrap();
        Change {
            settings: CopiesSettings {
                enabled: true,
                storage: Some(settings_for(&self.storage)),
                recipient: Some(self.key.lock_key().to_string()),
            },
            based_on: status.map(|s| super::rfc3339(s.updated_at * 1000)),
            start_over: false,
            forget_older: Vec::new(),
        }
    }

    pub fn try_put(&self, change: &Change) -> Result<(), Refusal> {
        let put = node_copies::change(&self.store, &self.vault, change, "operator");
        self.rt.block_on(put)
    }

    pub fn put(&self, change: impl FnOnce(&mut Change)) {
        let mut wanted = self.change();
        change(&mut wanted);
        self.try_put(&wanted).unwrap();
    }

    pub fn turn_on(&self) {
        self.put(|_| ());
    }

    pub fn turn_off(&self) {
        self.put(|change| change.settings.enabled = false);
    }

    /// Makes a new key and turns the copies over to it. Answers the old one.
    pub fn new_key(&mut self) -> RecoveryKey {
        let old = std::mem::replace(&mut self.key, RecoveryKey::generate());
        self.put_code(&self.key);
        self.turn_on();
        old
    }

    // ---- apps ----

    /// An app with data in its history.
    pub fn app(&self, name: &str, data: &[(&str, &[u8])]) -> String {
        let page = self.lab.publish(name, Some("data"));
        let mut head: Files = Files::new();
        let json = page_json(Some("data")).into_bytes();
        head.insert(format!("apps/{name}/page.json"), (json, 0o100_644));
        for (path, bytes) in data {
            let path = format!("apps/{name}/data/{path}");
            head.insert(path, (bytes.to_vec(), 0o100_644));
        }
        self.set_head(&head);
        self.move_all();
        assert!(self.row(&page).is_some(), "the app has no history");
        page
    }

    pub fn save(&self, page: &str, data: &[(&str, &[u8])]) {
        self.add_version(page, &files(data));
    }

    /// Shares the app with the whole company, which moves it into its own place (team-apps
    /// TA-R1). Answers that place.
    pub fn move_out(&self, page: &str, watch: crate::app_move::Watch) -> String {
        let changes = crate::page_data::turn::Changes {
            store: self.store.clone(),
            layout: self.layout.clone(),
            queues: Box::leak(Box::default()),
            machines: crate::app_idle::made_up::Machines::stuck(),
        };
        let row = self.store.get_page_any_owner(page).unwrap().unwrap();
        let shared = changes.share_watched(
            row,
            crate::page_share::Audience::without_levels("org", &[]),
            watch,
        );
        self.rt.block_on(shared).unwrap();
        let row = self.store.get_page_any_owner(page).unwrap().unwrap();
        assert_ne!(row.space_id, SPACE);
        row.space_id
    }

    /// Publishes other files for an app that is there.
    pub fn publish_again(&self, page: &str, extra: &[(&str, &[u8])]) {
        let row = self.store.get_page_any_owner(page).unwrap().unwrap();
        let mut all = vec![(
            "page.json".to_string(),
            page_json(Some("data")).into_bytes(),
        )];
        all.extend(extra.iter().map(|(p, b)| (p.to_string(), b.to_vec())));
        let version = row.current_version + 1;
        let stored = crate::page_publish::store_files(&self.layout, SPACE, &all, version).unwrap();
        self.store
            .publish_page_version(&NewVersion {
                owner_user_id: "alice",
                space_id: SPACE,
                path: &row.path,
                kind: "app",
                title: &row.title,
                size: None,
                refresh_note: None,
                agent_urn: "urn:vam:agent:test",
                agent_version: "1.0.0",
                thread_id: "",
                manifest_hash: &stored.manifest_hash,
                source_manifest: None,
                run_id: "run-2",
                call_id: "",
                bytes_total: stored.bytes_total,
                asset_count: stored.asset_count,
                clean_report: "[]",
                published_by: None,
                made_from: None,
            })
            .unwrap();
    }

    /// A person deletes the data or the app.
    pub fn delete(&self, page: &str, kind: RemovalKind) {
        let changer = crate::page_data::Changer::new(&self.store, &self.layout);
        let asker = Asker {
            user_id: "alice".into(),
            as_admin: false,
        };
        changer.delete(page, kind, &asker).unwrap();
    }

    // ---- rounds ----

    pub fn round(&self) -> Ended {
        self.sender.round(self.rt.handle())
    }

    /// A round after which nothing waits.
    pub fn good_round(&self) {
        let ended = self.round();
        assert!(matches!(ended, Ended::Done), "{ended:?}");
        let numbers = self.numbers();
        let problems: Vec<_> = self.rows().iter().map(|row| row.problem).collect();
        assert!(numbers.nothing_waits(), "{numbers:?} {problems:?}");
    }

    pub fn numbers(&self) -> super::view::Numbers {
        super::view::numbers(&self.store, &self.layout).unwrap()
    }

    pub fn view(&self) -> serde_json::Value {
        super::view::view(&self.store, &self.layout, true).unwrap()
    }

    pub fn sets(&self) -> Vec<SetRow> {
        self.store.copy_sets().unwrap()
    }

    pub fn current(&self) -> SetRow {
        let mut sets = self.sets().into_iter();
        sets.find(|set| set.state == SetState::Current).unwrap()
    }

    pub fn rows(&self) -> Vec<CopyRow> {
        self.store.copies_of_set(&self.current().name).unwrap()
    }

    pub fn copy(&self, page: &str) -> CopyRow {
        let copy = self.store.copy_of(&self.current().name, page);
        copy.unwrap().unwrap()
    }

    /// Everything VAM keeps gets a day older, and the files on the storage too.
    pub fn a_day_passes(&self) {
        self.time_passes(DAY);
        for name in self.storage.objects().keys() {
            self.storage.change(name, |object| object.modified -= DAY);
        }
    }

    pub fn time_passes(&self, ms: i64) {
        let conn = self.store.connection.lock().unwrap();
        let columns = [
            ("data_copies", "last_full_at"),
            ("data_copies", "last_ok_at"),
            ("data_copies", "last_try_at"),
            ("data_copies", "first_failed_at"),
            ("data_copies", "taken_off_at"),
            ("data_copy_sets", "created_at"),
            ("data_copy_sets", "state_at"),
            ("data_copy_sets", "looked_at"),
        ];
        for (table, column) in columns {
            let sql = format!("UPDATE {table} SET {column} = {column} - ?1");
            conn.execute(&sql, [ms]).unwrap();
        }
        for (table, key) in [("data_copies", "rowid"), ("data_copy_sets", "rowid")] {
            let sql = format!("SELECT {key}, intended FROM {table}");
            let mut stmt = conn.prepare(&sql).unwrap();
            let rows = stmt.query_map([], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?)));
            let rows: Vec<(i64, String)> = rows.unwrap().map(Result::unwrap).collect();
            for (id, intended) in rows {
                let mut writes: serde_json::Value = serde_json::from_str(&intended).unwrap();
                for write in writes.as_array_mut().unwrap() {
                    let at = &mut write["written"]["supersededAt"];
                    if let Some(was) = at.as_i64() {
                        *at = (was - ms).into();
                    }
                }
                let sql = format!("UPDATE {table} SET intended = ?1 WHERE {key} = ?2");
                conn.execute(&sql, rusqlite::params![writes.to_string(), id])
                    .unwrap();
            }
        }
    }

    /// The checksums of what the audit log says of one kind of event. It keeps no more.
    pub fn audit(&self, event: &str) -> Vec<String> {
        let records = self.audit_records(event).into_iter();
        records.map(|record| record.payload_digest).collect()
    }

    /// Who did it, each once.
    pub fn audit_users(&self, event: &str) -> Vec<String> {
        let records = self.audit_records(event).into_iter();
        let mut users: Vec<String> = records.filter_map(|record| record.user_id).collect();
        users.dedup();
        users
    }

    fn audit_records(&self, event: &str) -> Vec<vam_telemetry::AuditRecord> {
        let tenant = vam_telemetry::current_tenant_id();
        let key = vam_telemetry::tenant::TenantContext::partition_key(
            tenant.as_str(),
            crate::workflow::IDENTITY_AUDIT_PARTITION,
        );
        let mut all = self.store.audit_ledger().unwrap().read_partition(&key);
        all.retain(|record| record.event_type == event);
        all
    }

    // ---- what is on the storage ----

    pub fn objects(&self) -> std::collections::BTreeMap<String, Object> {
        self.storage.objects()
    }

    /// Where a set lies in the pretend storage.
    pub fn path(set: &SetRow) -> String {
        format!("{BUCKET}/{}", set.path())
    }

    /// Opens a set with nothing but the storage and its key.
    pub fn open_with(&self, set: &str, key: &RecoveryKey) -> OpenedSet {
        let folder = format!("{BUCKET}/{FOLDER}");
        copies_read::open_set(&self.objects(), &folder, set, key).unwrap()
    }

    pub fn open(&self) -> OpenedSet {
        self.open_with(&self.current().name, &self.key)
    }

    pub fn opened(&self, page: &str) -> OpenedApp {
        self.open().apps.remove(page).expect("the app isn't there")
    }

    /// The names of the files in an app's folder in today's set.
    pub fn folder_of(&self, page: &str) -> Vec<String> {
        let row = self.copy(page);
        let folder = format!("{}/{}/", Self::path(&self.current()), row.folder.unwrap());
        let objects = self.objects();
        let names = objects.keys().filter_map(|name| name.strip_prefix(&folder));
        names.map(str::to_string).collect()
    }

    /// Whether any file there, unlocked, holds this text.
    pub fn storage_holds(&self, text: &str) -> bool {
        let all = copies_read::unlocked(&self.objects(), &self.key);
        all.iter().any(|(_, bytes)| holds(bytes, text))
    }

    /// The files in today's folder of an app and the data here say the same.
    pub fn assert_copied(&self, page: &str) {
        let copied = self.opened(page).versions;
        let mut history = self.history(page);
        for version in history.versions().unwrap() {
            let (_, there) = history.files(version.number).unwrap();
            let mut whole = copies_read::Files::new();
            for file in there {
                let bytes = history.read_file(version.number, &file.path, u64::MAX);
                whole.insert(file.path, bytes.unwrap().unwrap());
            }
            assert_eq!(copied.get(&version.number), Some(&whole), "{page}");
        }
    }
}

pub(crate) fn holds(bytes: &[u8], text: &str) -> bool {
    bytes.windows(text.len()).any(|w| w == text.as_bytes())
}

pub(crate) use copies_read::key_text as secret;

/// Every file under a folder with its bytes.
pub(crate) fn tree(dir: &Path) -> std::collections::BTreeMap<std::path::PathBuf, Vec<u8>> {
    let mut all = std::collections::BTreeMap::new();
    let mut dirs = vec![dir.to_path_buf()];
    while let Some(dir) = dirs.pop() {
        for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
            let path = entry.path();
            if path.is_dir() {
                dirs.push(path);
            } else if let Ok(bytes) = std::fs::read(&path) {
                all.insert(path, bytes);
            }
        }
    }
    all
}
