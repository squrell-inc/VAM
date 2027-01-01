//! What a restore writes on this machine: files into their places, then every row in one commit
//! (DS-R713, R715 to R719, R721).

use std::collections::{BTreeMap, BTreeSet};
use std::fs::File;
use std::io;
use std::path::Path;

use rusqlite::{params, Connection, Transaction};
use secrecy::ExposeSecret;
use serde_json::json;
use vam_storage::copy_format::{hex, AgentFacts, AppList, Person};
use vam_storage::{ChunkStore, Drive9Layout, ManifestFile, ManifestManager, MerkleManifest};

use super::ask::{Access, PASSWORD_NAME};
use super::bring::{Back, Outcome};
use super::machine::{own_people, rows_of_people, sync_dir};
use super::source::Set;
use super::Step;
use crate::agent_access::{AccessMode, Visibility};
use crate::app_place::make_place_in;
use crate::copies::records::{signed, to_json, AppWrite, SetWrite, Written};
use crate::copies::restored::{AppNote, RestoreRow};
use crate::copies::{random_name, restored};
use crate::data_sets::now_ms;
use crate::error::OrchestratorError;
use crate::node_copies::{CopiesSettings, RESTORED};
use crate::secrets::SecretsVault;
use crate::users::OPERATOR_USER_ID;
use crate::workflow::SqliteWorkflowStore;

/// All that a restore found, ready to be written.
pub(super) struct Plan<'a> {
    pub marker: &'a str,
    pub access: &'a Access,
    pub set: &'a Set,
    /// By folder.
    pub outcomes: &'a BTreeMap<String, Outcome>,
    /// This machine's own person goes, because a restored admin can sign in.
    pub own_admin_goes: bool,
    /// What step 10 shows, kept until it was shown.
    pub report: String,
}

impl Plan<'_> {
    fn back(&self) -> impl Iterator<Item = (&String, &Back)> {
        self.outcomes
            .iter()
            .filter_map(|(folder, outcome)| match outcome {
                Outcome::Back(back) => Some((folder, &**back)),
                Outcome::Not { .. } => None,
            })
    }
}

// ---- files -------------------------------------------------------------------------------------

/// Removes what was built for apps that don't come back after all.
pub(super) fn only_what_is_back(layout: &Drive9Layout, plan: &Plan<'_>) -> io::Result<()> {
    let back = plan.back().map(|(_, back)| &back.list.page.page_id);
    let keep: BTreeSet<_> = back.map(|page| layout.data_set_path(page)).collect();
    let entries = match std::fs::read_dir(layout.data_sets_dir()) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(()),
        entries => entries?,
    };
    for entry in entries {
        let entry = entry?;
        if entry.file_type()?.is_file() && !keep.contains(&entry.path()) {
            std::fs::remove_file(entry.path())?;
        }
    }
    only_named_files(layout, plan)
}

/// Removes the published files of apps that don't come back after all: whatever no version that
/// comes back names.
fn only_named_files(layout: &Drive9Layout, plan: &Plan<'_>) -> io::Result<()> {
    let (mut manifests, mut chunks) = (BTreeSet::new(), BTreeSet::new());
    for (_, back) in plan.back() {
        let Some(stored) = &back.stored else { continue };
        let (space, hash) = (&back.list.workspace.space_id, &stored.manifest_hash);
        let list =
            crate::page_publish::load_manifest(layout, space, hash).map_err(io::Error::other)?;
        let name = crate::page_publish::manifest_file_name(hash);
        manifests.insert(layout.manifest_path(space, &name));
        let named = list.files.iter().flat_map(|file| &file.chunks);
        chunks.extend(named.map(|chunk| layout.chunk_path(chunk)));
    }
    remove_others(&layout.workspaces_dir(), &manifests)?;
    remove_others(&layout.chunks_dir(), &chunks)
}

fn remove_others(dir: &Path, keep: &BTreeSet<std::path::PathBuf>) -> io::Result<()> {
    let entries = match std::fs::read_dir(dir) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(()),
        entries => entries?,
    };
    for entry in entries {
        let entry = entry?;
        let path = entry.path();
        if entry.file_type()?.is_dir() {
            remove_others(&path, keep)?;
            if std::fs::read_dir(&path)?.next().is_none() {
                std::fs::remove_dir(&path)?;
            }
        } else if !keep.contains(&path) {
            std::fs::remove_file(&path)?;
        }
    }
    Ok(())
}

/// Makes each workspace's files from the published files of its apps (DS-R716). An app's own place
/// gets none: it had only the lists of its versions (team-apps TA-R6).
pub(super) fn make_workspaces(layout: &Drive9Layout, plan: &Plan<'_>) -> io::Result<()> {
    let mut spaces: BTreeMap<&str, Vec<ManifestFile>> = BTreeMap::new();
    let in_workspaces = plan
        .back()
        .filter(|(_, back)| !back.list.workspace.app_place);
    for (_, back) in in_workspaces {
        let space = back.list.workspace.space_id.as_str();
        let files = spaces.entry(space).or_default();
        let Some(stored) = &back.stored else { continue };
        let pinned = crate::page_publish::load_manifest(layout, space, &stored.manifest_hash)
            .map_err(io::Error::other)?;
        let root = crate::page_publish::root_of(&back.list.page.path);
        for file in pinned.files {
            if crate::page_publish::stays_out_of_workspace(&back.list.page.path, &file.path) {
                continue;
            }
            let path = format!("workspace/{root}{}", file.path);
            // Two apps may share a file when one's folder lies in the other's.
            if !files.iter().any(|known| known.path == path) {
                files.push(ManifestFile { path, ..file });
            }
        }
    }
    let manager = ManifestManager::new(layout.clone(), ChunkStore::new(layout.clone()));
    for (space, mut files) in spaces {
        let mut head = MerkleManifest::new(space.to_string(), None);
        files.sort_by(|a, b| a.path.cmp(&b.path));
        head.files = files;
        let hash = manager.commit_manifest(&head).map_err(io::Error::other)?;
        manager.write_head(space, &hash).map_err(io::Error::other)?;
    }
    Ok(())
}

/// Moves histories, workspaces and pieces of files into place. All of it is on disk when this
/// returns (step 5).
pub(super) fn move_into_place(
    from: &Drive9Layout,
    to: &Drive9Layout,
    did: &dyn Fn(Step),
) -> io::Result<()> {
    let all = [
        (from.data_sets_dir(), to.data_sets_dir(), 0),
        (from.workspaces_dir(), to.workspaces_dir(), 0),
        // The folders of the pieces may be there already.
        (from.chunks_dir(), to.chunks_dir(), 1),
    ];
    for (from, to, shared) in all {
        force_tree(&from)?;
        move_entries(&from, &to, shared, did)?;
    }
    did(Step::FilesForced);
    Ok(())
}

fn move_entries(from: &Path, to: &Path, shared: u32, did: &dyn Fn(Step)) -> io::Result<()> {
    if !from.exists() {
        return Ok(());
    }
    let is_new = !to.exists();
    std::fs::create_dir_all(to)?;
    if is_new {
        std::fs::set_permissions(to, std::fs::metadata(from)?.permissions())?;
    }
    for entry in std::fs::read_dir(from)? {
        let entry = entry?;
        let target = to.join(entry.file_name());
        if shared > 0 && entry.file_type()?.is_dir() {
            move_entries(&entry.path(), &target, shared - 1, did)?;
        } else {
            std::fs::rename(entry.path(), &target)?;
            did(Step::Moved);
        }
    }
    sync_dir(to)?;
    sync_dir(to.parent().unwrap_or(Path::new("/")))
}

fn force_tree(dir: &Path) -> io::Result<()> {
    let entries = match std::fs::read_dir(dir) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(()),
        entries => entries?,
    };
    for entry in entries {
        let entry = entry?;
        if entry.file_type()?.is_dir() {
            force_tree(&entry.path())?;
        } else {
            File::open(entry.path())?.sync_all()?;
        }
    }
    sync_dir(dir)
}

// ---- the first admin of this machine -----------------------------------------------------------

/// Whether somebody in the list can manage VAM and sign in.
pub(super) fn has_admin(people: &[Person]) -> bool {
    admins(people).next().is_some()
}

pub(super) fn admins(people: &[Person]) -> impl Iterator<Item = &Person> {
    people.iter().filter(|person| {
        person.role == "org_admin"
            && person.deactivated_at.is_none()
            && person.password_hash.is_some()
    })
}

/// The person who was set up on this machine: id, name and namespace.
pub(super) fn own_admin(conn: &Connection) -> rusqlite::Result<Option<[String; 3]>> {
    let Some(id) = own_people(conn)?.into_iter().next() else {
        return Ok(None);
    };
    let sql = "SELECT username, coalesce(namespace, '') FROM users WHERE user_id = ?1";
    let (name, namespace) = conn.query_row(sql, [&id], |r| Ok((r.get(0)?, r.get(1)?)))?;
    Ok(Some([id, name, namespace]))
}

pub(super) fn clashes(own: &[String; 3], people: &[Person]) -> bool {
    let [id, name, namespace] = own;
    people.iter().any(|person| {
        person.user_id == *id
            || person.username.eq_ignore_ascii_case(name)
            || person.namespace.as_ref().is_some_and(|n| n == namespace)
    })
}

// ---- the rows ----------------------------------------------------------------------------------

/// The switch: every row of the restore in one commit, forced to disk.
pub(super) fn switch(
    store: &SqliteWorkflowStore,
    vault: &SecretsVault,
    plan: &Plan<'_>,
) -> Result<Result<(), String>, OrchestratorError> {
    let access = plan.access;
    let key = access.key.lock_key();
    let code = access.key.check_code();
    let password = vault.seal(access.password.expose_secret())?;
    let check = vault.seal(&format!("{key}:{}", code.to_hex()))?;
    let host = access.settings.host();
    store.durably(|conn| {
        let tx = conn.transaction()?;
        // Nobody can have written here: the lock is held. It costs nothing to be sure.
        let found = rows_of_people(&tx)?;
        if !found.is_empty() {
            return Ok(Err(found.join(", ")));
        }
        let rows = Rows {
            tx: &tx,
            plan,
            now: now_ms() / 1000,
        };
        rows.people()?;
        rows.apps()?;
        rows.agents()?;
        let secrets = [
            (PASSWORD_NAME.to_string(), &password, vec![host.clone()]),
            (key.check_code_name(), &check, Vec::new()),
        ];
        for (name, sealed, hosts) in secrets {
            let stored = crate::secrets::copies::write_sealed(&tx, &name, sealed, &hosts);
            if let Err(e) = stored {
                return Ok(Err(format!("a secret can't be stored: {e}")));
            }
        }
        rows.copies(&key.to_string(), &key.check_code_name(), &code.checksum())?;
        tx.commit()?;
        Ok(Ok(()))
    })
}

struct Rows<'a> {
    tx: &'a Transaction<'a>,
    plan: &'a Plan<'a>,
    /// Seconds.
    now: i64,
}

impl Rows<'_> {
    fn people(&self) -> rusqlite::Result<()> {
        let tx = self.tx;
        tx.execute("DELETE FROM session_tokens", [])?;
        if self.plan.own_admin_goes {
            for id in own_people(tx)? {
                tx.execute("DELETE FROM users WHERE user_id = ?1", [id])?;
            }
        }
        for person in &self.plan.set.list.people {
            tx.execute(
                "INSERT INTO users (user_id, username, tenant_id, created_at, password_hash,
                    password_updated_at, role, deactivated_at, namespace, display_name)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
                params![
                    person.user_id,
                    person.username,
                    person.tenant_id,
                    person.created_at,
                    person.password_hash,
                    person.password_updated_at,
                    person.role,
                    person.deactivated_at,
                    person.namespace,
                    person.display_name
                ],
            )?;
        }
        // A new machine shares with the whole company, which would open pages to everyone.
        if !self.plan.set.list.org_sharing {
            crate::node_sharing::put_in(tx, false)?;
        }
        Ok(())
    }

    fn apps(&self) -> rusqlite::Result<()> {
        let mut all: Vec<&Back> = self.plan.back().map(|(_, back)| back).collect();
        // What the newest list says of a workspace or a shared App counts.
        all.sort_by(|a, b| b.list.written_at.cmp(&a.list.written_at));
        // Of an App also the lists of pages that don't come back.
        let mut lists: Vec<&AppList> = self.plan.set.good_apps().collect();
        lists.sort_by(|a, b| b.written_at.cmp(&a.written_at));
        let mut spaces = BTreeSet::new();
        let mut shared = BTreeSet::new();
        for list in all.iter().map(|back| &back.list) {
            if spaces.insert(&list.workspace.space_id) {
                let same: Vec<&AppList> = all
                    .iter()
                    .map(|other| &other.list)
                    .filter(|other| other.workspace.space_id == list.workspace.space_id)
                    .collect();
                self.workspace(list, &same)?;
            }
            let Some(app) = &list.workspace.app else {
                continue;
            };
            let same = |other: &&AppList| {
                let of = other.workspace.app.as_ref();
                of.is_some_and(|of| of.app_id == app.app_id)
            };
            let newest = lists.iter().copied().find(same).unwrap_or(list);
            let app = newest.workspace.app.as_ref().unwrap_or(app);
            if shared.insert(&app.app_id) {
                self.tx.execute(
                    "INSERT INTO apps (app_id, owner_user_id, name, kind, agent_urn,
                        retention_json, created_at, deactivated_at, stage)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
                    params![
                        app.app_id,
                        app.owner_user_id,
                        app.name,
                        app.kind,
                        newest.agent.urn,
                        app.retention.as_ref().map(ToString::to_string),
                        app.created_at,
                        app.deactivated_at,
                        app.stage
                    ],
                )?;
            }
        }
        all.sort_by_key(|back| (back.list.page.updated_at, &back.list.page.page_id));
        for (at, back) in all.iter().enumerate() {
            self.page(back, at + 1)?;
        }
        Ok(())
    }

    fn workspace(&self, list: &AppList, all: &[&AppList]) -> rusqlite::Result<()> {
        let space = &list.workspace;
        // An app's own place is made as the move made it: no agent and no App, whatever the list
        // says of the agent of the page (team-apps TA-R24).
        if space.app_place {
            let (id, owner) = (&space.space_id, &space.owner_user_id);
            return make_place_in(self.tx, id, owner, &list.page.page_id);
        }
        let created = all.iter().map(|list| list.page.created_at).min();
        // Only a workspace that a program or a person made by itself has a key or an App.
        let via = match (&space.app, &space.ref_key) {
            (None, None) => "run",
            _ => "api",
        };
        self.tx.execute(
            "INSERT INTO spaces (space_id, app_id, owner_user_id, agent_urn, label, created_via,
                created_at, last_active_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
            params![
                space.space_id,
                space.app.as_ref().map(|app| &app.app_id),
                space.owner_user_id,
                list.agent.urn,
                space.label,
                via,
                created,
                self.now
            ],
        )?;
        if let Some(key) = &space.ref_key {
            self.tx.execute(
                "INSERT INTO space_create_keys (owner_user_id, idempotency_key, space_id)
                 VALUES (?1, ?2, ?3)",
                [&space.owner_user_id, key, &space.space_id],
            )?;
        }
        Ok(())
    }

    fn page(&self, back: &Back, seq: usize) -> rusqlite::Result<()> {
        let (tx, list) = (self.tx, &back.list);
        let page = &list.page;
        tx.execute(
            "INSERT INTO pages (page_id, owner_user_id, space_id, path, kind, title, size,
                refresh_note, agent_urn, agent_version, current_version, created_at, updated_at,
                seq, template_scope, audience, org_level)
             VALUES (?1, ?2, ?3, ?4, 'app', ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16)",
            params![
                page.page_id,
                page.owner_user_id,
                list.workspace.space_id,
                page.path,
                page.title,
                page.size,
                page.refresh_note,
                list.agent.urn,
                list.agent.version,
                page.version,
                page.created_at,
                page.updated_at,
                i64::try_from(seq).unwrap_or(i64::MAX),
                page.template_scope,
                page.audience,
                page.org_level
            ],
        )?;
        if let Some(stored) = &back.stored {
            tx.execute(
                "INSERT INTO page_versions (page_id, version, manifest_hash, run_id, call_id,
                    bytes_total, asset_count, clean_report, created_at)
                 VALUES (?1, ?2, ?3, '', '', ?4, ?5, '[]', ?6)",
                params![
                    page.page_id,
                    page.version,
                    stored.manifest_hash,
                    stored.bytes_total,
                    stored.asset_count,
                    page.version_created_at
                ],
            )?;
        }
        // A list without levels opens nothing: the app comes back for its owner (TA-R61). No
        // notice is sent for a restore (TA-R60).
        for user in &page.audience_user_ids {
            tx.execute(
                "INSERT INTO page_audience_users (page_id, user_id, added_at, level, approver)
                 VALUES (?1, ?2, ?3, ?4, ?5)",
                params![
                    page.page_id,
                    user,
                    self.now,
                    page.audience_levels.get(user),
                    page.approvers.contains(user)
                ],
            )?;
        }
        tx.execute(
            "INSERT INTO data_sets (data_set_id, page_id, owner_user_id, space_id, folder, state,
                state_since, created_at, change_no)
             VALUES (?1, ?1, ?2, ?3, ?4, 'safe', ?5, ?6, ?7)",
            params![
                page.page_id,
                page.owner_user_id,
                list.workspace.space_id,
                list.data_set.folder,
                now_ms(),
                list.data_set.created_at,
                // In seconds, which is above any count of changes (team-apps TA-R54).
                self.now
            ],
        )?;
        tx.execute(
            "INSERT INTO restored_agents (page_id, agent_urn, facts_json) VALUES (?1, ?2, ?3)",
            params![page.page_id, list.agent.urn, to_json(&list.agent)?],
        )?;
        Ok(())
    }

    /// Who may use each agent (DS-R719). An agent without these rows is open to everyone once it
    /// is installed again.
    fn agents(&self) -> rusqlite::Result<()> {
        // Also those of apps that didn't come back: their agent may be installed again all the same.
        let mut lists: Vec<&AppList> = self.plan.set.good_apps().collect();
        // What the newest list says of a person or of the agent counts.
        lists.sort_by(|a, b| a.written_at.cmp(&b.written_at));
        let mut policies: BTreeMap<&str, &AgentFacts> = BTreeMap::new();
        let mut people: BTreeMap<(&str, &str), bool> = BTreeMap::new();
        for list in lists {
            let agent = &list.agent;
            policies.insert(&agent.urn, agent);
            let page = &list.page;
            let asked = page.audience_user_ids.iter().chain([&page.owner_user_id]);
            for person in asked.chain(&agent.user_ids) {
                let may = agent.user_ids.contains(person);
                people.insert((&agent.urn, person), may);
            }
        }
        for (urn, agent) in policies {
            let open = agent.visibility == Visibility::Org.as_str()
                && agent.access_mode == AccessMode::Everyone.as_str();
            if open {
                continue;
            }
            self.tx.execute(
                "INSERT INTO agent_access_policy (urn, visibility, access_mode, updated_by,
                    updated_at) VALUES (?1, ?2, ?3, ?4, ?5)",
                params![
                    urn,
                    agent.visibility,
                    agent.access_mode,
                    OPERATOR_USER_ID,
                    self.now
                ],
            )?;
            let may = people.iter().filter(|((of, _), may)| *of == urn && **may);
            for ((_, person), _) in may {
                self.tx.execute(
                    "INSERT INTO agent_access (request_id, urn, user_id, state, requested_at,
                        decided_by, decided_at)
                     SELECT ?1, ?2, user_id, 'approved', ?4, ?5, ?4 FROM users WHERE user_id = ?3",
                    params![
                        crate::spaces::mint_id(crate::agent_access::REQUEST_ID_PREFIX),
                        urn,
                        person,
                        self.now,
                        OPERATOR_USER_ID
                    ],
                )?;
            }
        }
        Ok(())
    }

    /// Copies go on in a new set, and the old one stays until that is complete (DS-R721, R724).
    fn copies(&self, recipient: &str, check_name: &str, check_sum: &str) -> rusqlite::Result<()> {
        let (tx, plan) = (self.tx, self.plan);
        let (old, now) = (plan.set, now_ms());
        let new = random_name();
        let settings = CopiesSettings {
            enabled: true,
            storage: Some(plan.access.settings.clone()),
            recipient: Some(recipient.to_string()),
        };
        tx.execute(
            "INSERT INTO node_copies_settings (id, settings_json, set_name, generation, updated_at,
                state, state_since)
             VALUES (1, ?1, ?2, 1, ?3, 'working', ?4)",
            params![to_json(&settings)?, new, self.now, now],
        )?;
        let users: Vec<&String> = old.list.people.iter().map(|p| &p.user_id).collect();
        let old_list = SetWrite {
            written: written(&old.seen),
            seq: old.list.seq,
            users: users.iter().map(|id| (*id).clone()).collect(),
            apps: old.list.apps.clone(),
            removed: old.list.removed_apps.clone(),
            facts: String::new(),
        };
        let nobody: [String; 0] = [];
        let place = plan.access.settings.place();
        let sets = [
            (
                &old.name,
                "replaced",
                Some(RESTORED),
                to_json(&nobody)?,
                old.list.seq,
                Some(&old_list),
            ),
            (&new, "current", None, to_json(&users)?, 0, None),
        ];
        for (name, state, why, must_have, seq, confirmed) in sets {
            tx.execute(
                "INSERT INTO data_copy_sets (name, endpoint, bucket, folder, recipient, check_name,
                    check_sum, created_at, state, why, state_at, must_have_users, seq, confirmed)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?8, ?11, ?12, ?13)",
                params![
                    name,
                    place.endpoint,
                    place.bucket,
                    place.folder,
                    recipient,
                    check_name,
                    check_sum,
                    now,
                    state,
                    why,
                    must_have,
                    signed(seq),
                    confirmed.map(to_json).transpose()?
                ],
            )?;
        }
        let mut notes = Vec::new();
        // One row per page: the app that is back comes first.
        let mut outcomes: Vec<_> = plan.outcomes.iter().collect();
        outcomes.sort_by_key(|(_, outcome)| matches!(outcome, Outcome::Not { .. }));
        for (folder, outcome) in outcomes {
            let (list, seen, back) = match outcome {
                Outcome::Back(back) => (Some(&back.list), Some(&back.seen), Some(&**back)),
                Outcome::Not { list, seen, .. } => (list.as_deref(), seen.as_ref(), None),
            };
            notes.push(AppNote {
                folder: folder.clone(),
                page_id: list.map(|list| list.page.page_id.clone()),
                list_id: seen.map(|seen| seen.list_id.clone()),
                to: back.map(Back::newest),
                whole: back.is_some_and(Back::whole),
            });
            let (Some(list), Some(seen)) = (list, seen) else {
                continue;
            };
            let whole = back.is_some_and(Back::whole);
            tx.execute(
                "INSERT INTO data_copies (set_name, page_id, folder, confirmed, restored_whole)
                 VALUES (?1, ?2, ?3, ?4, ?5) ON CONFLICT DO NOTHING",
                params![
                    old.name,
                    list.page.page_id,
                    folder,
                    to_json(&app_write(list, seen))?,
                    whole
                ],
            )?;
            let newest = back.and_then(|back| back.data.versions.last());
            if let Some(newest) = newest {
                tx.execute(
                    "INSERT INTO data_copies (set_name, page_id, seen_n, seen_sum)
                     VALUES (?1, ?2, ?3, ?4)",
                    params![
                        new,
                        list.page.page_id,
                        signed(newest.version.number),
                        hex(&newest.checksum)
                    ],
                )?;
            }
        }
        let partial: Vec<_> = notes
            .iter()
            .filter(|note| !note.whole)
            .map(|note| json!({ "pageId": note.page_id, "version": note.to }))
            .collect();
        let facts = json!({
            "set": old.name,
            "apps": plan.back().count(),
            "people": old.list.people.len(),
            "notWhole": partial,
        });
        restored::insert(
            tx,
            &RestoreRow {
                id: plan.marker.to_string(),
                old_set: old.name.clone(),
                new_set: new.clone(),
                restored_at: now,
                read_note: old.note.as_ref().map(|note| note.mac.clone()),
                note_written: false,
                looked: false,
                found: restored::Found::default(),
                apps: notes,
                removed: old.list.removed_apps.clone(),
            },
            &facts.to_string(),
            &plan.report,
        )
    }
}

fn written(seen: &super::source::Seen) -> Written {
    Written {
        id: seen.list_id.clone(),
        size: seen.size,
        etag: seen.etag.clone(),
        superseded_at: None,
    }
}

/// The list of an app in the old set, as if this machine had written it.
fn app_write(list: &AppList, seen: &super::source::Seen) -> AppWrite {
    let last = list.history.versions.last();
    AppWrite {
        written: written(seen),
        to: list.history.to,
        sum: last.map(|v| v.checksum.clone()).unwrap_or_default(),
        versions: list.history.versions.clone(),
        pieces: list.history.pieces.clone(),
        files: Some(list.files.piece.clone()),
        page_version: list.files.page_version,
        set_seq: list.set_seq,
        full: true,
        ..AppWrite::default()
    }
}
