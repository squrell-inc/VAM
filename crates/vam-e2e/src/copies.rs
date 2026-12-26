//! The steps for the copies of app data on a storage elsewhere (`/v1/node/copies`): the runner makes
//! a recovery key, sets the copies up on its pretend storage, and opens what lies there with the
//! storage and the key alone, as a restore would.
//!
//! The scenarios share one node, so each empties the storage first, begins a new copy, and turns
//! the copies off at its end.
//!
//! This module is a child of `engine`; the shared runner files only register the steps.

use super::{field_problems, Engine, Fail};
use crate::api::Reply;
use crate::copies_read::{self, OpenedApp, OpenedSet};
use crate::object_storage::{Fault, Object, ObjectStorage};
use crate::scenario::Class;
use serde::Deserialize;
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::time::{Duration, Instant};
use vam_storage::copy_format::{AppList, RecoveryKey, Stored, TakeOver};

/// The address of the pretend storage. In process mode vamd reaches it on loopback.
pub const ORIGIN: &str = "https://storage.example";
pub(super) const BUCKET: &str = "acme-vam";
pub(super) const FOLDER: &str = "vam";
const PASSWORD_NAME: &str = "copies/storage-password";
/// The alias under which `secret-absent` finds the storage's password.
pub const PASSWORD_ALIAS: &str = "copies-password";
/// How long the storage and the node get to look as a step wants.
const WAIT: Duration = Duration::from_secs(60);

/// `copies-key: { as }`: makes a recovery key, keeps it in the runner and stores its check code, as
/// `vam node copies new-key` does. `{{<as>}}` is the public half.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CopiesKey {
    #[serde(rename = "as")]
    pub as_: String,
}

/// `copies-settings: { key, off, startOver, storage, status, fields }`: `PUT /v1/node/copies` as the
/// operator, over the settings of the node.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct CopiesSettings {
    /// The name of a `copies-key`. Without it the node's key stays.
    pub key: Option<String>,
    #[serde(default)]
    pub off: bool,
    #[serde(default)]
    pub start_over: bool,
    /// Fields of `storage` that are other than those of the pretend storage.
    #[serde(default)]
    pub storage: BTreeMap<String, String>,
    /// 200 when omitted.
    pub status: Option<u16>,
    pub fields: Option<BTreeMap<String, serde_yaml::Value>>,
}

/// What the pretend storage does from now on.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Answers {
    Well,
    /// Every connection ends without an answer.
    Nothing,
    AccessDenied,
    /// It replaces a file whatever the condition says.
    NoSafeReplace,
    /// It stores no take-over note, so a restored machine can't tell the old one to stop yet.
    NoNote,
}

/// `copies-storage:` with one of these fields.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "kebab-case")]
pub struct CopiesStorage {
    pub answers: Option<Answers>,
    /// A page id: the list of that app is replaced as another machine with the same key would.
    pub another_machine: Option<String>,
    /// The newest set's list of people and apps is replaced as another machine with the same key
    /// would.
    #[serde(default)]
    pub another_machines_people: bool,
    /// A page id: the newest piece of that app's data is cut in half.
    pub damage: Option<String>,
    /// Writes the note that a restore on another machine leaves.
    #[serde(default)]
    pub taken_over: bool,
}

/// `expect: { copies: { ... } }`, waited for up to a minute.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CopiesExpect {
    /// The name of the `copies-key` that opens the copy. Every list and every version opens.
    pub key: Option<String>,
    /// How many sets are on the storage, whoever's key opens them.
    pub sets: Option<usize>,
    /// A page id. Its copy is there, or with `absent` isn't.
    pub app: Option<String>,
    #[serde(default)]
    pub absent: bool,
    /// The app's newest version holds the text, and no file on the storage shows it.
    pub has: Option<String>,
    /// The user id of the app's owner, who is also among the people of the copy.
    pub owner: Option<String>,
    /// No file on the storage holds the text, unlocked with any key of the scenario.
    pub lacks: Option<String>,
    /// The list that `another-machine` wrote is still there, byte for byte.
    #[serde(default, rename = "another-machines-list-stays")]
    pub foreign_stays: bool,
    /// Fields of `GET /v1/node/copies`.
    pub node: Option<BTreeMap<String, serde_yaml::Value>>,
}

/// What a scenario has done with the copies.
#[derive(Default)]
pub(super) struct CopiesState {
    keys: BTreeMap<String, RecoveryKey>,
    /// The name of the key that the node uses.
    used: Option<String>,
    /// The settings were changed, so the end of the scenario turns the copies off.
    touched: bool,
    foreign: Option<(String, Object)>,
}

impl std::fmt::Debug for CopiesState {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let names: Vec<&String> = self.keys.keys().collect();
        f.debug_struct("CopiesState").field("keys", &names).finish()
    }
}

fn holds(bytes: &[u8], text: &str) -> bool {
    bytes.windows(text.len()).any(|w| w == text.as_bytes())
}

fn place() -> String {
    format!("{BUCKET}/{FOLDER}")
}

/// What `x`, with its placeholders filled in, finds wrong on the storage.
fn problem_on(
    objects: &BTreeMap<String, Object>,
    keys: &BTreeMap<String, RecoveryKey>,
    x: &CopiesExpect,
) -> Option<String> {
    let sets = copies_read::sets(objects, &place());
    if x.sets.is_some_and(|n| n != sets.len()) {
        return Some(format!("{} sets are there", sets.len()));
    }
    if let Some(text) = &x.lacks {
        let found = keys
            .values()
            .flat_map(|key| copies_read::unlocked(objects, key))
            .find(|(_, bytes)| holds(bytes, text));
        if let Some((name, _)) = found {
            return Some(format!("{name} holds the text"));
        }
    }
    let name = x.key.as_ref()?;
    let key = keys.get(name)?;
    let opened: Vec<Result<OpenedSet, String>> = sets
        .iter()
        .map(|set| copies_read::open_set(objects, &place(), set, key))
        .collect();
    let Some(set) = opened.iter().find_map(|set| set.as_ref().ok()) else {
        let why = opened.into_iter().find_map(Result::err);
        return Some(why.unwrap_or_else(|| "no set is there".into()));
    };
    let page = x.app.as_ref()?;
    let app = match (set.apps.get(page), x.absent) {
        (Some(app), false) => app,
        (None, true) => return None,
        (Some(_), true) => return Some("the app is still there".into()),
        (None, false) => return Some("the app isn't there".into()),
    };
    problem_of(app, set, objects, x)
}

fn problem_of(
    app: &OpenedApp,
    set: &OpenedSet,
    objects: &BTreeMap<String, Object>,
    x: &CopiesExpect,
) -> Option<String> {
    if let Some(owner) = &x.owner {
        if app.list.page.owner_user_id != *owner {
            return Some("the app has another owner".into());
        }
        if !set.list.people.iter().any(|p| p.user_id == *owner) {
            return Some("the owner isn't among the people".into());
        }
        if !app.files.contains_key("page.json") {
            return Some("the published files aren't there".into());
        }
    }
    if let Some(text) = &x.has {
        if objects.values().any(|object| holds(&object.bytes, text)) {
            return Some("the text can be read without the key".into());
        }
        if !app.newest().values().any(|bytes| holds(bytes, text)) {
            return Some("the app's newest version doesn't hold the text".into());
        }
    }
    None
}

impl Engine {
    pub(super) fn object_storage(&self) -> Result<ObjectStorage, Fail> {
        Ok(self.mocks()?.objects.clone())
    }

    /// An `object-storage` piece: an empty storage that answers well.
    pub(super) fn start_object_storage_piece(&mut self) -> Result<(), Fail> {
        self.object_storage()?.reset();
        Ok(())
    }

    fn copies_view(&self) -> Result<Value, Fail> {
        let r = self.api.get("/v1/node/copies").map_err(super::conn)?;
        match r.ok() {
            true => Ok(r.json()),
            false => Err(self.copies_refused("GET /v1/node/copies answers", &r)),
        }
    }

    fn copies_refused(&self, want: &str, r: &Reply) -> Fail {
        let body: String = r.body.chars().take(300).collect();
        let found = format!("{} {}", r.status, self.scrub(&body));
        Fail::new(Class::Product, want, found)
    }

    fn put_copies_secret(&self, name: &str, value: &str, to: &[&str]) -> Result<(), Fail> {
        let body = json!({
            "bindingId": name, "value": value, "kind": 2,
            "scope": "SCOPE_ORG", "allowedDestinations": to,
        });
        let r = self.api.put("/v1/secrets", &body).map_err(super::conn)?;
        match r.ok() {
            true => Ok(()),
            false => Err(self.copies_refused("a secret of the copies is stored", &r)),
        }
    }

    pub(super) fn copies_key(&mut self, step: &CopiesKey) -> Result<(), Fail> {
        let key = RecoveryKey::generate();
        let public = key.lock_key();
        let value = format!("{public}:{}", key.check_code().to_hex());
        self.put_copies_secret(&public.check_code_name(), &value, &[])?;
        let public = public.to_string();
        self.ctx.cli_vars.insert(step.as_.clone(), public);
        self.ctx.copies.keys.insert(step.as_.clone(), key);
        Ok(())
    }

    pub(super) fn key_named(&self, name: &str) -> Result<&RecoveryKey, Fail> {
        let key = self.ctx.copies.keys.get(name);
        key.ok_or_else(|| {
            Fail::new(
                Class::Scenario,
                format!("a `copies-key` as `{name}`"),
                "none",
            )
        })
    }

    pub(super) fn copies_settings(&mut self, step: &CopiesSettings) -> Result<(), Fail> {
        let first = !std::mem::replace(&mut self.ctx.copies.touched, true);
        if first {
            let password = super::connectors::rand_token();
            self.put_copies_secret(PASSWORD_NAME, &password, &["storage.example"])?;
            let password = super::Secret(password);
            self.ctx.secrets.insert(PASSWORD_ALIAS.into(), password);
        }
        let now = self.copies_view()?;
        let mut storage = json!({
            "endpoint": ORIGIN, "region": "auto", "bucket": BUCKET, "folder": FOLDER,
            "accessKeyId": "AK123", "secretKeyRef": PASSWORD_NAME,
        });
        for (field, value) in &step.storage {
            storage[field] = json!(value);
        }
        let key = match &step.key {
            Some(name) => json!({ "recipient": self.key_named(name)?.lock_key().to_string() }),
            None => now["key"].clone(),
        };
        let body = json!({
            "enabled": !step.off, "storage": storage, "key": key, "basedOn": now["updatedAt"],
            // What an earlier scenario left on this node is no part of this one.
            "startOver": step.start_over || first && !now["storage"].is_null(),
        });
        let want = format!("PUT /v1/node/copies answers {}", step.status.unwrap_or(200));
        let r = self
            .api
            .put("/v1/node/copies", &body)
            .map_err(super::conn)?;
        if r.status != step.status.unwrap_or(200) {
            return Err(self.copies_refused(&want, &r));
        }
        if let Some(fields) = &step.fields {
            let fields = self.expand_fields(fields)?;
            let bad = field_problems(&r.json(), &fields);
            if !bad.is_empty() {
                let found = self.scrub(&bad.join("; "));
                return Err(Fail::new(Class::Product, want, found));
            }
        }
        if r.ok() && step.key.is_some() {
            self.ctx.copies.used = step.key.clone();
        }
        Ok(())
    }

    pub(super) fn copies_storage(&mut self, step: &CopiesStorage) -> Result<(), Fail> {
        let storage = self.object_storage()?;
        if let Some(answers) = step.answers {
            storage.no_hook();
            storage.ignore_conditions(answers == Answers::NoSafeReplace);
            match answers {
                Answers::Well | Answers::NoSafeReplace => {}
                Answers::Nothing => storage.before(|_| Some(Fault::Silence)),
                Answers::NoNote => storage.before(|request| {
                    let note = request.method == "PUT" && request.key.ends_with("/taken-over");
                    note.then(|| Fault::Answer(500, "InternalError".into()))
                }),
                Answers::AccessDenied => {
                    storage.before(|_| Some(Fault::Answer(403, "AccessDenied".into())));
                }
            }
        }
        let nothing_else = step.another_machine.is_none()
            && !step.another_machines_people
            && step.damage.is_none()
            && !step.taken_over;
        if nothing_else {
            return Ok(());
        }
        let name = self.ctx.copies.used.clone().unwrap_or_default();
        let key = self.key_named(&name)?;
        let objects = storage.objects();
        let sets = copies_read::sets(&objects, &place());
        let open = |set: &String| {
            copies_read::open_set(&objects, &place(), set, key)
                .ok()
                .map(|opened| (set.clone(), opened))
        };
        let none = || Fail::new(Class::Product, "a copy that the key opens", "none");
        let (set, opened) = sets.iter().find_map(open).ok_or_else(none)?;
        if step.taken_over {
            let by = "0123456789abcdef0123456789abcdef";
            let note = TakeOver::new(&set, by, "2026-12-24T18:00:00Z", &key.check_code());
            let note = json!(note).to_string();
            storage.place(
                &format!("{}/{set}/taken-over", place()),
                note.as_bytes(),
                None,
            );
        }
        if step.another_machines_people {
            let written = |(_, opened): &(String, OpenedSet)| opened.list.written_at.clone();
            let (set, opened) = sets
                .iter()
                .filter_map(open)
                .max_by_key(written)
                .ok_or_else(none)?;
            let mut list = opened.list;
            list.list_id = "fedcba9876543210fedcba9876543210".into();
            let bytes = list
                .make(&key.lock_key(), &key.check_code())
                .map_err(|e| Fail::new(Class::Harness, "another machine's list", e.to_string()))?;
            let name = format!("{}/{set}/list", place());
            storage.place(&name, &bytes, Some(&list.list_id));
        }
        if let Some(page) = &step.damage {
            let page = self.expand_draft_urns(page, false)?;
            let app = opened.apps.get(&page).ok_or_else(none)?;
            let last = app.list.history.pieces.last().ok_or_else(none)?;
            let name = format!("{}/{set}/{}/{}", place(), app.list.app, last.name);
            storage.change(&name, |object| {
                object.bytes.truncate(object.bytes.len() / 2);
            });
        }
        if let Some(page) = &step.another_machine {
            let page = self.expand_draft_urns(page, false)?;
            let app = opened.apps.get(&page).ok_or_else(none)?;
            let name = format!("{}/{set}/{}/list", place(), app.list.app);
            let bytes = &objects[&name].bytes;
            let list_id = objects[&name].list_id.clone().unwrap_or_default();
            let stored = Stored {
                bytes,
                list_id: &list_id,
            };
            let harness = |e: String| Fail::new(Class::Harness, "another machine's list", e);
            let mut list = AppList::open(stored, key, &opened.list, &app.list.app)
                .map_err(|e| harness(e.to_string()))?;
            list.list_id = "fedcba9876543210fedcba9876543210".into();
            list.page.title = "From another machine".into();
            let bytes = list
                .make(&key.lock_key(), &key.check_code())
                .map_err(|e| harness(e.to_string()))?;
            storage.place(&name, &bytes, Some(&list.list_id));
            let placed = storage.objects().remove(&name);
            self.ctx.copies.foreign = placed.map(|object| (name, object));
        }
        Ok(())
    }

    pub(super) fn expect_copies(&mut self, x: &CopiesExpect) -> Result<(), Fail> {
        let mut x = x.clone();
        if let Some(name) = &x.key {
            self.key_named(name)?;
        }
        for text in [&mut x.app, &mut x.owner].into_iter().flatten() {
            *text = self.expand_draft_urns(&self.expand(text, false)?, false)?;
        }
        if let Some(fields) = &x.node {
            x.node = Some(self.expand_fields(fields)?);
        }
        let storage = self.object_storage()?;
        let started = Instant::now();
        loop {
            let objects = storage.objects();
            let mut problem = problem_on(&objects, &self.ctx.copies.keys, &x);
            if x.foreign_stays {
                let stays = self.ctx.copies.foreign.as_ref();
                let stays = stays.is_some_and(|(name, was)| objects.get(name) == Some(was));
                if !stays {
                    let want = "another machine's list stays as it was";
                    return Err(Fail::new(
                        Class::Product,
                        want,
                        "it was replaced or deleted",
                    ));
                }
            }
            if let (None, Some(fields)) = (&problem, &x.node) {
                let bad = field_problems(&self.copies_view()?, fields);
                problem = (!bad.is_empty()).then(|| bad.join("; "));
            }
            let Some(found) = problem else {
                return Ok(());
            };
            if started.elapsed() > WAIT {
                return Err(Fail::new(
                    Class::Product,
                    "the copies on the storage are as the step says",
                    self.scrub(&found),
                ));
            }
            std::thread::sleep(Duration::from_millis(250));
        }
    }

    /// Turns the copies off and forgets the ones this scenario left behind, today's too, so that
    /// the next scenario on this node finds none.
    pub(super) fn cleanup_copies(&mut self) {
        if !std::mem::take(&mut self.ctx.copies.touched) {
            return;
        }
        if let Ok(storage) = self.object_storage() {
            storage.reset();
        }
        // Starting over without a place leaves today's copies and begins no others.
        self.clean_up_with(
            |_| json!({ "enabled": false, "storage": null, "key": null, "startOver": true }),
        );
        self.clean_up_with(|now| {
            let left = now["olderCopies"].as_array().cloned().unwrap_or_default();
            let of_ours = |copy: &&Value| {
                let why = copy["why"].as_str();
                matches!(why, Some("moved" | "started_over" | "taken_over"))
            };
            let paths: Vec<&Value> = left.iter().filter(of_ours).map(|c| &c["path"]).collect();
            json!({ "enabled": false, "storage": null, "key": null, "forgetOlder": paths })
        });
    }

    fn clean_up_with(&self, body: impl FnOnce(&Value) -> Value) {
        let Ok(now) = self.copies_view() else {
            eprintln!("vam-e2e: cleanup: the settings of the copies can't be read");
            return;
        };
        let mut body = body(&now);
        body["basedOn"] = now["updatedAt"].clone();
        match self.api.put("/v1/node/copies", &body) {
            Ok(r) if r.ok() => {}
            Ok(r) => eprintln!("vam-e2e: cleanup: the copies stay ({})", r.status),
            Err(_) => eprintln!("vam-e2e: cleanup: the copies stay (no answer)"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scenario::Step;

    fn step(text: &str) -> Step {
        serde_yaml::from_str(text).unwrap()
    }

    #[test]
    fn the_steps_are_read() {
        assert!(
            matches!(step("copies-key: { as: first }"), Step::CopiesKey(k) if k.as_ == "first")
        );
        let text =
            "copies-settings: { key: first, startOver: true, storage: { bucket: b }, status: 422 }";
        let Step::CopiesSettings(s) = step(text) else {
            panic!("another step");
        };
        assert!(s.start_over && !s.off && s.status == Some(422) && s.storage["bucket"] == "b");
        let Step::CopiesStorage(s) = step("copies-storage: { answers: no-safe-replace }") else {
            panic!("another step");
        };
        assert_eq!(s.answers, Some(Answers::NoSafeReplace));
        let Step::Expect(e) = step("expect: { copies: { key: first, app: pg_1, has: note } }")
        else {
            panic!("another step");
        };
        assert_eq!(e.copies.unwrap().app.as_deref(), Some("pg_1"));
        assert!(serde_yaml::from_str::<Step>("copies-storage: { answer: well }").is_err());
    }

    /// The check can fail: nothing there, a readable text, a text that is left.
    #[test]
    fn a_wrong_storage_is_noticed() {
        let key = RecoveryKey::generate();
        let locked =
            vam_storage::copy_format::lock::lock_bytes(&key.lock_key(), b"a note").unwrap();
        let keys = BTreeMap::from([("first".to_string(), key)]);
        let storage = ObjectStorage::start().unwrap();
        let look = |x: CopiesExpect| problem_on(&storage.objects(), &keys, &x);
        let has = CopiesExpect {
            key: Some("first".into()),
            ..Default::default()
        };
        assert!(look(has).unwrap().contains("no set"));
        let lacks = || CopiesExpect {
            lacks: Some("a note".into()),
            ..Default::default()
        };
        assert_eq!(look(lacks()), None);
        storage.place("acme-vam/vam/x", &locked, None);
        assert!(look(lacks()).unwrap().contains("holds the text"));
        storage.reset();
        assert_eq!(look(lacks()), None);
        storage.stop();
    }
}
