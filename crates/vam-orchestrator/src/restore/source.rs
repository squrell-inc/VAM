//! What lies on the storage: which sets of copies open with the key, what they hold, and which one
//! is brought back (DS-R705, R707, R712, R732).

use std::collections::{BTreeMap, BTreeSet};
use std::future::Future;
use std::time::{Duration, Instant};

use vam_storage::copy_format::{
    valid_name, AppList, CopyError, RecoveryKey, SetList, Stored, TakeOver, FORMAT,
};

use super::{Exit, Halt};
use crate::copies::notice;
use crate::copies::storage::{inside, join, Listed, ReadList, Storage, StorageError};
use crate::copies::Code;

/// How often a list or an app is read again because it changed meanwhile (DS-R712).
pub(super) const READS: usize = 5;
const DAY_MS: i64 = 24 * 60 * 60 * 1000;

/// The storage, asked again and again when it doesn't answer (DS-R731).
pub(super) struct Source<'a> {
    pub storage: &'a Storage,
    pub key: &'a RecoveryKey,
    pub rt: tokio::runtime::Handle,
    /// How long a request that fails is tried again.
    pub retry_for: Duration,
    pub retry_every: Duration,
    /// The folder of all sets.
    pub folder: String,
}

/// A list with the storage's words about it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Seen {
    pub list_id: String,
    pub size: u64,
    pub etag: Option<String>,
}

impl Seen {
    fn of(list: &ReadList) -> Self {
        Self {
            list_id: list.list_id.clone().unwrap_or_default(),
            size: list.bytes.len() as u64,
            etag: list.etag.clone(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum App {
    Good(Box<AppList>, Seen),
    /// Its folder is named, and there is no list.
    NoList,
    /// The list doesn't open.
    Damaged(Seen),
}

impl App {
    /// What the storage said of its list.
    pub fn seen(&self) -> Option<&Seen> {
        match self {
            App::Good(_, seen) | App::Damaged(seen) => Some(seen),
            App::NoList => None,
        }
    }

    pub fn list(&self) -> Option<&AppList> {
        match self {
            App::Good(list, _) => Some(list),
            _ => None,
        }
    }
}

/// A set that the key opens.
#[derive(Debug, Clone)]
pub(super) struct Set {
    pub name: String,
    pub list: SetList,
    pub seen: Seen,
    /// By folder.
    pub apps: BTreeMap<String, App>,
    /// When a list in it was stored last, by the storage's clock.
    pub newest: i64,
    /// When the list of people was stored.
    pub people_at: i64,
    /// A valid note of another restore.
    pub note: Option<TakeOver>,
}

impl Set {
    pub fn good_apps(&self) -> impl Iterator<Item = &AppList> {
        self.apps.values().filter_map(App::list)
    }

    /// The newest list for each page id.
    fn by_page(&self) -> BTreeMap<&str, &AppList> {
        let mut apps: BTreeMap<&str, &AppList> = BTreeMap::new();
        for list in self.good_apps() {
            let known = apps.entry(&list.page.page_id).or_insert(list);
            if known.history.to < list.history.to {
                *known = list;
            }
        }
        apps
    }
}

/// Why a set doesn't open.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Closed {
    WrongKey,
    NotSigned,
    NoList,
    Damaged,
    /// Written by this later version of VAM.
    Newer(String),
}

#[derive(Debug, Clone)]
pub(super) struct ClosedSet {
    pub name: String,
    pub why: Closed,
    pub newest: i64,
}

/// Everything in the folder.
#[derive(Debug, Default)]
pub(super) struct Survey {
    /// The one stored last comes first.
    pub open: Vec<Set>,
    pub closed: Vec<ClosedSet>,
}

/// This build, as the lists name it.
#[derive(Debug, Clone)]
pub struct Build {
    pub version: String,
    /// Not a release: its number says nothing.
    pub dev: bool,
}

impl Build {
    /// Whether a list was written by a later VAM than this one (DS-R707).
    fn is_older_than(&self, version: &str) -> bool {
        let parsed = |text: &str| semver::Version::parse(text).ok();
        match (parsed(&self.version), parsed(version)) {
            (Some(own), Some(other)) if !self.dev => own.cmp_precedence(&other).is_lt(),
            _ => false,
        }
    }
}

fn unreachable(e: &StorageError) -> Halt {
    let why = notice::why(Some(e.code));
    let named = e.storage_code.as_deref();
    let named = named.map(|code| format!(" It says: {code}."));
    let exit = match e.code {
        Code::Refused => Exit::Auth,
        Code::BucketMissing => Exit::NoCopies,
        _ => Exit::Unreachable,
    };
    Halt::new(exit, format!("{why}{}", named.unwrap_or_default()))
}

impl Source<'_> {
    /// One request, tried once: for the first ones, while a person waits.
    pub fn once<T>(
        &self,
        request: impl Future<Output = Result<T, StorageError>>,
    ) -> Result<T, Halt> {
        self.rt.block_on(request).map_err(|e| unreachable(&e))
    }

    /// One request, tried again until it is answered. Only what the storage says is not there
    /// counts as missing.
    pub fn ask<T, F>(&self, request: impl Fn() -> F) -> Result<T, Halt>
    where
        F: Future<Output = Result<T, StorageError>>,
    {
        let began = Instant::now();
        loop {
            match self.rt.block_on(request()) {
                Ok(done) => return Ok(done),
                Err(e) if began.elapsed() >= self.retry_for => {
                    let halt = unreachable(&e);
                    // It opened before, so this isn't a mistyped password.
                    return Err(Halt::new(Exit::Unreachable, halt.text));
                }
                Err(_) => std::thread::sleep(self.retry_every),
            }
        }
    }

    pub fn path(&self, set: &str) -> String {
        join(&self.folder, set)
    }

    /// Opens every set that the key opens, for the first time.
    pub fn survey(&self) -> Result<Survey, Halt> {
        let prefix = inside(&self.folder);
        let folders = self.once(self.storage.folders(&prefix))?;
        self.open_all(&prefix, &folders)
    }

    /// The same when much was read already: a request that fails is tried again (DS-R731).
    pub fn survey_again(&self) -> Result<Survey, Halt> {
        let prefix = inside(&self.folder);
        let folders = self.ask(|| self.storage.folders(&prefix))?;
        self.open_all(&prefix, &folders)
    }

    fn open_all(&self, prefix: &str, folders: &[String]) -> Result<Survey, Halt> {
        let names = folders
            .iter()
            .filter_map(|path| path.strip_prefix(prefix)?.strip_suffix('/'))
            .filter(|name| valid_name(name));
        let mut survey = Survey::default();
        for name in names {
            match self.set(name)? {
                Ok(set) => survey.open.push(set),
                Err(Some(closed)) => survey.closed.push(closed),
                // Only a note is left: the set was removed.
                Err(None) => {}
            }
        }
        survey.open.sort_by_key(|set| std::cmp::Reverse(set.newest));
        survey
            .closed
            .sort_by_key(|set| std::cmp::Reverse(set.newest));
        Ok(survey)
    }

    /// Reads all lists of one set. A list that is replaced meanwhile is read again.
    pub fn set(&self, name: &str) -> Result<Result<Set, Option<ClosedSet>>, Halt> {
        let path = self.path(name);
        let mut reads = 0;
        loop {
            reads += 1;
            let within = inside(&path);
            let files = self.ask(|| self.storage.list(&within))?;
            let at = |key: &str| {
                let file = files.iter().find(|f| f.key == key);
                file.map(|f| f.modified)
            };
            let is_list = |f: &&Listed| f.key.ends_with("/list");
            let newest = files.iter().filter(is_list).map(|f| f.modified).max();
            let closed = |why| {
                Ok(Err(Some(ClosedSet {
                    name: name.to_string(),
                    why,
                    newest: newest.unwrap_or_default(),
                })))
            };
            let list_key = join(&path, "list");
            let Some(read) = self.ask(|| self.storage.read_list(&list_key))? else {
                let only_note = files.iter().all(|f| f.key == join(&path, "taken-over"));
                if only_note {
                    return Ok(Err(None));
                }
                if reads < READS && at(&list_key).is_some() {
                    continue;
                }
                return closed(Closed::NoList);
            };
            let seen = Seen::of(&read);
            let stored = Stored {
                bytes: &read.bytes,
                list_id: &seen.list_id,
            };
            let list = match SetList::open(stored, self.key, name) {
                Ok(list) => list,
                Err(CopyError::WrongKey) => return closed(Closed::WrongKey),
                Err(CopyError::NotSigned) => return closed(Closed::NotSigned),
                Err(CopyError::NewerFormat { vam_version, .. }) => {
                    return closed(Closed::Newer(vam_version))
                }
                Err(_) => return closed(Closed::Damaged),
            };
            let named = files.iter().filter_map(|f| {
                let (folder, _) = f.key.strip_prefix(&within)?.split_once('/')?;
                valid_name(folder).then_some(folder)
            });
            let mut folders: BTreeSet<&str> = named.collect();
            folders.extend(list.apps.iter().map(String::as_str));
            folders.retain(|folder| !list.removed_apps.iter().any(|gone| gone == folder));

            let mut apps = BTreeMap::new();
            let mut moved = false;
            for folder in folders {
                let named = list.apps.iter().any(|app| app == folder);
                match self.app(&list, folder)? {
                    Ok(App::NoList) if !named => {}
                    Ok(app) => {
                        moved |= app.list().is_none();
                        apps.insert(folder.to_string(), app);
                    }
                    Err(version) => return closed(Closed::Newer(version)),
                }
            }
            // An app without a list, or with one from after the list of people: perhaps the set's
            // list was replaced after it was read here.
            if moved && reads < READS {
                let now = self.ask(|| self.storage.look(&list_key))?;
                if now.and_then(|now| now.list_id).as_ref() != Some(&seen.list_id) {
                    continue;
                }
            }
            let note_key = join(&path, "taken-over");
            let note = self.ask(|| self.storage.read_small(&note_key))?;
            let code = self.key.check_code();
            return Ok(Ok(Set {
                name: name.to_string(),
                people_at: at(&list_key).unwrap_or_default(),
                newest: newest.unwrap_or_default(),
                note: note.and_then(|note| TakeOver::read(&note, name, &code)),
                seen,
                apps,
                list,
            }));
        }
    }

    /// Reads one app's list. The error is the later version of VAM that wrote it.
    pub fn app(&self, set: &SetList, folder: &str) -> Result<Result<App, String>, Halt> {
        let key = join(&join(&self.path(&set.set), folder), "list");
        let Some(read) = self.ask(|| self.storage.read_list(&key))? else {
            return Ok(Ok(App::NoList));
        };
        let seen = Seen::of(&read);
        let stored = Stored {
            bytes: &read.bytes,
            list_id: &seen.list_id,
        };
        Ok(match AppList::open(stored, self.key, set, folder) {
            Ok(list) => Ok(App::Good(Box::new(list), seen)),
            Err(CopyError::NewerFormat { vam_version, .. }) => Err(vam_version),
            Err(_) => Ok(App::Damaged(seen)),
        })
    }
}

/// The chosen set, and what a person has to know about the others.
#[derive(Debug)]
pub(super) struct Choice {
    pub set: Set,
    /// Why another set may hold more. Then only `--set` chooses.
    pub reasons: Vec<String>,
}

/// Takes the set whose newest list was stored last (DS-R705).
pub(super) fn choose(survey: &Survey, wanted: Option<&str>, build: &Build) -> Result<Choice, Halt> {
    let halt = |exit, text: String| Err(Halt::new(exit, text));
    let mut newer: Vec<&str> = survey
        .closed
        .iter()
        .filter_map(|set| match &set.why {
            Closed::Newer(version) => Some(version.as_str()),
            _ => None,
        })
        .collect();
    let written = survey.open.iter().flat_map(|set| {
        let apps = set.good_apps().map(|app| app.vam_version.as_str());
        apps.chain([set.list.vam_version.as_str()])
    });
    newer.extend(written.filter(|version| build.is_older_than(version)));
    let newest = newer
        .into_iter()
        .max_by_key(|version| semver::Version::parse(version).ok());
    if let Some(version) = newest {
        return halt(
            Exit::Refused,
            format!(
                "These copies were made by VAM {version}, and this is VAM {}, which reads format \
                 {FORMAT}. Install VAM {version} or later, then run this again.",
                build.version
            ),
        );
    }

    if survey.open.is_empty() && survey.closed.is_empty() {
        return halt(
            Exit::NoCopies,
            "There are no copies in this folder of the storage.".into(),
        );
    }
    // As it is shown, or its last part, or the beginning of that.
    let wanted = wanted.map(|name| name.rsplit('/').next().unwrap_or(name));
    let named = |name: &str, of: &str| of == name || of.starts_with(name) && name.len() >= 4;
    let set = match wanted {
        Some(name) => {
            let found: Vec<&Set> = survey
                .open
                .iter()
                .filter(|set| named(name, &set.name))
                .collect();
            match found[..] {
                [set] => set,
                [] => {
                    let closed = survey.closed.iter().find(|set| named(name, &set.name));
                    return Err(match closed {
                        Some(set) => closed_halt(set),
                        None => Halt::new(Exit::NoCopies, "There is no such set of copies here."),
                    });
                }
                _ => return halt(Exit::Usage, "More than one set has that name.".into()),
            }
        }
        None => match survey.open.first() {
            Some(set) => set,
            None => return Err(closed_halt(&survey.closed[0])),
        },
    };
    let reasons = reasons(survey, set);
    if wanted.is_none() && !reasons.is_empty() {
        let mut text =
            String::from("There is more than one set of copies, and VAM can't choose:\n");
        for reason in &reasons {
            text.push_str(&format!("  {reason}\n"));
        }
        text.push_str(&format!(
            "The newest is {}. Name the one to bring back: vam node restore --set <name>",
            set.name
        ));
        return halt(Exit::Usage, text);
    }
    check_people(&set.list)?;
    Ok(Choice {
        set: set.clone(),
        reasons,
    })
}

fn closed_halt(set: &ClosedSet) -> Halt {
    let (exit, text) = match &set.why {
        Closed::WrongKey => (
            Exit::Auth,
            "This recovery key doesn't open these copies.".to_string(),
        ),
        Closed::NotSigned => (
            Exit::Auth,
            "The copies open with this key, but they weren't signed with it. Somebody else may \
             have put them there."
                .to_string(),
        ),
        Closed::NoList => (
            Exit::Failure,
            "The copies have no list of people, so nobody would own the apps.".to_string(),
        ),
        Closed::Damaged => (
            Exit::Failure,
            "The list of people is damaged, so nobody would own the apps.".to_string(),
        ),
        Closed::Newer(version) => (
            Exit::Refused,
            format!("These copies were made by VAM {version}. Install it, then run this again."),
        ),
    };
    Halt::new(exit, format!("{text} (set {})", set.name))
}

/// What another set may hold that `set` doesn't. Sets are never mixed: an app that the newer one
/// lacks may have been deleted.
fn reasons(survey: &Survey, set: &Set) -> Vec<String> {
    let own = set.by_page();
    let mut reasons = Vec::new();
    for other in survey.open.iter().filter(|other| other.name != set.name) {
        let (mut lacks, mut higher, mut differs) = (0, 0, 0);
        for (page, theirs) in other.by_page() {
            let Some(ours) = own.get(page) else {
                lacks += 1;
                continue;
            };
            let sums: BTreeMap<u64, &str> = ours
                .history
                .versions
                .iter()
                .map(|v| (v.n, v.checksum.as_str()))
                .collect();
            let other_sum = theirs
                .history
                .versions
                .iter()
                .any(|v| sums.get(&v.n).is_some_and(|sum| *sum != v.checksum));
            differs += usize::from(other_sum);
            higher += usize::from(theirs.history.to > ours.history.to);
        }
        let name = &other.name;
        if lacks > 0 {
            reasons.push(format!(
                "{name} has {} that {} doesn't have. They may have been deleted since, or not.",
                apps(lacks),
                set.name
            ));
        }
        if higher > 0 {
            reasons.push(format!("{name} has newer data of {}.", apps(higher)));
        }
        if differs > 0 {
            reasons.push(format!("{name} has other data of {}.", apps(differs)));
        }
    }
    for closed in &survey.closed {
        if closed.newest >= set.newest - 7 * DAY_MS {
            let why = match closed.why {
                Closed::WrongKey => {
                    "It doesn't open with this key. It may hold newer apps, and the other recovery \
                     key may open it: a change of the key is done app by app."
                }
                Closed::NotSigned => "It opens with this key but wasn't signed with it.",
                Closed::NoList => "It has no list of people.",
                Closed::Damaged | Closed::Newer(_) => "Its list of people is damaged.",
            };
            reasons.push(format!(
                "{} was last written {}. {why}",
                closed.name,
                super::text::time(closed.newest)
            ));
        }
    }
    reasons
}

pub(super) fn apps(count: usize) -> String {
    match count {
        1 => "1 app".to_string(),
        n => format!("{n} apps"),
    }
}

/// A list that would make two people one, or somebody the operator, is refused (DS-R715).
fn check_people(list: &SetList) -> Result<(), Halt> {
    let mut known = BTreeSet::new();
    let mut unique = |kind: &'static str, value: &str| known.insert((kind, value.to_string()));
    for person in &list.people {
        let name = person.username.to_ascii_lowercase();
        let namespace = person.namespace.as_deref();
        let good = unique("id", &person.user_id)
            && unique("name", &name)
            && namespace.is_none_or(|n| unique("namespace", n))
            && crate::page_share::is_nameable_user_id(&person.user_id)
            && !["operator", "local"].contains(&name.as_str())
            && crate::users::UserRole::parse(&person.role)
                .is_ok_and(|role| role != crate::users::UserRole::Operator);
        if !good {
            return Err(Halt::new(
                Exit::Failure,
                "The list of people can't be right: two of them have the same id, name or \
                 namespace, or one has the operator's. Nothing was changed.",
            ));
        }
    }
    Ok(())
}
