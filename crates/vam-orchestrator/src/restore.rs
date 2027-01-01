//! Bringing everything back from the outside copies: `vamd --restore`, started by
//! `vam node restore`.
//!
//! Two rules carry it. Nothing is back before every version was checked, and nothing leaves the
//! old copy before the new one is complete. Until the switch, one commit of VAM's database, this
//! machine counts as empty, and VAM doesn't start on it. After it, everything is back.
//!
//! The storage password and the recovery key are in no option, variable, file, log line or error
//! (DS-R704).
//!
//! Spec: `spec/features/data-sets/7-bringing-back.md`.

pub mod ask;
mod bring;
pub mod machine;
mod source;
mod switch;
mod text;

#[cfg(test)]
pub(crate) mod test_lab;
#[cfg(test)]
mod tests;

pub use source::Build;

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use ask::{is_yes, line, show, Access, Options, Terminal};
use bring::{Bringer, Lost, Outcome, Workshop};
use machine::{Begun, Found, Lock, LockError, Machine};
use source::{choose, Set, Source, Survey};
use text::{Question, Summary};

use crate::copies::restored;
use crate::copies::round::Sender;
use crate::copies::storage::join;
use crate::data_sets::now_ms;
use crate::error::OrchestratorError;
use crate::secrets::SecretsVault;
use crate::users::OPERATOR_USER_ID;
use crate::workflow::SqliteWorkflowStore;

/// How the command ends, with the numbers that `vam` uses (DS-R730).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Exit {
    Whole = 0,
    Failure = 1,
    /// No terminal, or a wrong option.
    Usage = 2,
    /// Wrong key, refused password, or not signed with this key.
    Auth = 3,
    NoCopies = 4,
    /// Not empty, running, or a VAM that is too old.
    Refused = 5,
    Unreachable = 8,
    NotWhole = 9,
}

/// Why it ends early. The text holds no secret, no title and no data.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Halt {
    pub exit: Exit,
    pub text: String,
}

impl Halt {
    fn new(exit: Exit, text: impl Into<String>) -> Self {
        let text = text.into();
        Self { exit, text }
    }
}

/// What a restore has just done, for a test that watches or kills it there.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Step {
    Locked,
    Marked,
    /// One app is built and checked.
    AppBuilt,
    /// The lists were looked at again.
    LookedAgain,
    WorkspacesMade,
    /// One file or folder is in its place.
    Moved,
    FilesForced,
    DatabaseMade,
    KeyForced,
    Switched,
    WorkRemoved,
    /// The marker is gone.
    Finished,
    NoteDone,
    KeyShown,
    KeyStored,
    Told,
}

impl Step {
    pub const ALL: [Step; 16] = [
        Step::Locked,
        Step::Marked,
        Step::AppBuilt,
        Step::LookedAgain,
        Step::WorkspacesMade,
        Step::Moved,
        Step::FilesForced,
        Step::DatabaseMade,
        Step::KeyForced,
        Step::Switched,
        Step::WorkRemoved,
        Step::Finished,
        Step::NoteDone,
        Step::KeyShown,
        Step::KeyStored,
        Step::Told,
    ];
}

/// One run of the command.
pub struct Command<'a> {
    pub machine: Machine,
    pub options: Options,
    pub terminal: &'a mut dyn Terminal,
    pub build: Build,
    pub rt: tokio::runtime::Handle,
    /// The names of the machine images here. `None`: this machine runs any.
    pub images: Option<Vec<String>>,
    /// How long a request that fails is tried again.
    pub retry_for: Duration,
    pub retry_every: Duration,
    /// How much of the disk stays free.
    pub keep_free: u64,
    pub watch: Arc<dyn Fn(Step) + Send + Sync>,
}

pub const VAM_RUNS: &str = "VAM is running, stop it first.";

enum State {
    Empty,
    CutOff,
    /// Everything is back, and the last step is left.
    ToTell,
}

/// A failure after the marker, and whether the switch may have been made.
struct Late {
    halt: Halt,
    switched: bool,
}

impl From<Halt> for Late {
    fn from(halt: Halt) -> Self {
        let switched = false;
        Self { halt, switched }
    }
}

fn failure(text: impl Into<String>) -> Halt {
    Halt::new(Exit::Failure, text)
}

fn disk_failure(e: &std::io::Error) -> Halt {
    match e.kind() {
        std::io::ErrorKind::StorageFull => failure("The disk is full."),
        kind => failure(format!("This machine can't write or read a file ({kind}).")),
    }
}

fn database_failure(e: &OrchestratorError) -> Halt {
    // SQLite's words name columns and rules, never a value.
    failure(format!("VAM's database can't be written ({e})."))
}

const NOTHING_CHANGED: &str = "Nothing was changed.";

impl<'a> Command<'a> {
    pub fn new(
        machine: Machine,
        options: Options,
        terminal: &'a mut dyn Terminal,
        build: Build,
        rt: tokio::runtime::Handle,
    ) -> Self {
        Self {
            machine,
            options,
            terminal,
            build,
            rt,
            images: None,
            retry_for: Duration::from_secs(600),
            retry_every: Duration::from_secs(10),
            keep_free: 1 << 30,
            watch: Arc::new(|_| ()),
        }
    }

    fn did(&self, step: Step) {
        (self.watch)(step);
    }

    /// Blocks: never call it on a thread of `rt`.
    pub fn run(mut self) -> Result<Exit, Halt> {
        if !self.terminal.is_there() {
            return Err(Halt::new(
                Exit::Usage,
                "This needs a terminal, because the password and the recovery key are typed.",
            ));
        }
        if self.options.check {
            return self.check();
        }
        // First without a change, so that a refusal leaves every byte as it is.
        self.not_in_use()?;
        self.state()?;
        let _lock = self.lock()?;
        self.did(Step::Locked);
        match self.state()? {
            State::ToTell => return self.tell_later(),
            State::CutOff => {
                if !self.clear_up()? {
                    return Ok(Exit::Whole);
                }
            }
            State::Empty => {}
        }
        self.restore()
    }

    // ---- the machine ----

    fn not_in_use(&self) -> Result<(), Halt> {
        match self.machine.is_in_use() {
            Ok(false) => Ok(()),
            Ok(true) => Err(Halt::new(Exit::Refused, VAM_RUNS)),
            Err(e) => Err(disk_failure(&e)),
        }
    }

    fn lock(&self) -> Result<Lock, Halt> {
        self.machine.lock().map_err(|e| match e {
            LockError::Running => Halt::new(Exit::Refused, VAM_RUNS),
            LockError::Io(e) => disk_failure(&e),
        })
    }

    fn state(&self) -> Result<State, Halt> {
        let unread = |e: String| {
            failure(format!(
                "This machine can't be looked at: {e}. {NOTHING_CHANGED}"
            ))
        };
        match self.machine.begun().map_err(unread)? {
            Begun::Switched => return Ok(State::ToTell),
            Begun::CutOff => {
                return match self.machine.look_at_database() {
                    Ok(found) if found.nothing() => Ok(State::CutOff),
                    Ok(found) => Err(cant_clear(&found.0.join(", "))),
                    Err(e) => Err(cant_clear(&e)),
                }
            }
            Begun::No => {}
        }
        if self.machine.has_to_tell().map_err(unread)? {
            return Ok(State::ToTell);
        }
        let found = self.machine.look().map_err(unread)?;
        match found.nothing() {
            true => Ok(State::Empty),
            false => Err(not_empty(&found)),
        }
    }

    /// Answers whether to start again.
    fn clear_up(&mut self) -> Result<bool, Halt> {
        show(
            self.terminal,
            "A restore was cut off on this machine. Nothing of it counts, and VAM doesn't start \
             until it is cleared up.",
        )?;
        let answer = line(
            self.terminal,
            "Type again to start again, or clear to only clear up:",
        )?;
        let again = answer.eq_ignore_ascii_case("again");
        if !again && !answer.eq_ignore_ascii_case("clear") {
            return Err(failure(NOTHING_CHANGED));
        }
        self.machine.clear().map_err(|e| disk_failure(&e))?;
        let found = self.machine.look().map_err(failure)?;
        if !found.nothing() {
            return Err(not_empty(&found));
        }
        if !again {
            show(self.terminal, "Cleared up. This machine is empty again.")?;
        }
        Ok(again)
    }

    // ---- reading ----

    fn source<'s>(&self, access: &'s Access) -> Source<'s> {
        Source {
            storage: &access.storage,
            key: &access.key,
            rt: self.rt.clone(),
            retry_for: self.retry_for,
            retry_every: self.retry_every,
            folder: access.settings.folder.clone(),
        }
    }

    /// Asks for storage and key, and shows what is there.
    fn look_at_copies(&mut self, access: &Access) -> Result<Set, Halt> {
        let survey = self.source(access).survey()?;
        let choice = choose(&survey, self.options.set.as_deref(), &self.build)?;
        let set = choice.set;
        self.show_question(access, &survey, &set, &choice.reasons)?;
        Ok(set)
    }

    fn needs_disk(&self, set: &Set) -> u64 {
        let pieces = |list: &vam_storage::copy_format::AppList| {
            let history: u64 = list.history.pieces.iter().map(|piece| piece.bytes).sum();
            history.saturating_add(list.files.piece.bytes)
        };
        let all = set.good_apps().map(pieces);
        let all = all.fold(0u64, u64::saturating_add);
        all.saturating_mul(2).saturating_add(self.keep_free)
    }

    fn show_question(
        &mut self,
        access: &Access,
        survey: &Survey,
        set: &Set,
        reasons: &[String],
    ) -> Result<(), Halt> {
        let own = match self.options.check {
            true => None,
            false => self.own_admin()?,
        };
        let goes = switch::has_admin(&set.list.people);
        let text = Question {
            machine: &self.machine,
            settings: &access.settings,
            survey,
            set,
            reasons,
            own_admin: own.as_ref().map(|[_, name, _]| (name.as_str(), goes)),
            now: now_ms(),
            needs_disk: self.needs_disk(set),
            check: self.options.check,
        };
        let text = text.text();
        show(self.terminal, &text)?;
        // Its admin stays, and somebody in the copies has the same name.
        if let Some(own) = own.filter(|_| !goes) {
            if switch::clashes(&own, &set.list.people) {
                return Err(Halt::new(
                    Exit::Refused,
                    format!(
                        "This machine's own admin has to stay, because no admin in the copies can \
                         sign in, and somebody in the copies has the same name, id or namespace. \
                         Set this machine up again with another name for its admin. \
                         {NOTHING_CHANGED}"
                    ),
                ));
            }
        }
        Ok(())
    }

    fn own_admin(&self) -> Result<Option<[String; 3]>, Halt> {
        let read = self.machine.read_database(switch::own_admin);
        Ok(read.map_err(failure)?.flatten())
    }

    /// Brings every app of the set, except those that `outcomes` has already.
    fn bring(
        &self,
        source: &Source<'_>,
        workshop: Option<&Workshop>,
        set: &Set,
        outcomes: &mut BTreeMap<String, Outcome>,
    ) -> Result<(), Halt> {
        let bringer = Bringer {
            source,
            workshop,
            pieces_dir: match workshop {
                Some(_) => self.machine.work_dir(),
                None => std::env::temp_dir(),
            },
        };
        outcomes.retain(|folder, outcome| {
            let same = set.apps.get(folder).and_then(source::App::seen);
            matches!(outcome, Outcome::Back(back) if same == Some(&back.seen))
        });
        let lost = nobodys_or_twice(set);
        for (folder, app) in &set.apps {
            if outcomes.contains_key(folder) && !lost.contains_key(folder) {
                continue;
            }
            let outcome = match lost.get(folder) {
                Some(why) => Outcome::Not {
                    list: app.list().cloned().map(Box::new),
                    seen: app.seen().cloned(),
                    why: why.clone(),
                },
                None => bringer.app(&set.list, folder, app)?,
            };
            outcomes.insert(folder.clone(), outcome);
            self.did(Step::AppBuilt);
        }
        Ok(())
    }

    fn summary<'s>(
        &'s self,
        access: &Access,
        set: &'s Set,
        outcomes: &'s BTreeMap<String, Outcome>,
    ) -> Summary<'s> {
        Summary {
            path: join(&access.settings.folder, &set.name),
            list: &set.list,
            outcomes,
            images: self.images.as_deref(),
            check: self.options.check,
        }
    }

    // ---- the rehearsal ----

    fn check(&mut self) -> Result<Exit, Halt> {
        let access = ask::access(self.terminal, &self.options)?;
        let set = self.look_at_copies(&access)?;
        let source = self.source(&access);
        let mut outcomes = BTreeMap::new();
        self.bring(&source, None, &set, &mut outcomes)?;
        one_per_address(&mut outcomes);
        let summary = self.summary(&access, &set, &outcomes);
        let (whole, mut text) = (summary.whole(), summary.text());
        text.push_str(
            "\nThe key opens these copies, and their list was signed with the check code that \
             belongs to it.\nWriting to the storage wasn't tried. Nothing was changed.",
        );
        show(self.terminal, &text)?;
        Ok(exit_for(whole))
    }

    // ---- the restore ----

    fn restore(&mut self) -> Result<Exit, Halt> {
        let access = ask::access(self.terminal, &self.options)?;
        let set = self.look_at_copies(&access)?;
        if !is_yes(self.terminal, "Bring this back?")? {
            return Err(failure(NOTHING_CHANGED));
        }
        self.has_room(&set)?;
        let marker = self.machine.mark().map_err(|e| disk_failure(&e))?;
        self.did(Step::Marked);
        let store = match self.build_and_switch(&access, set, &marker) {
            Ok(store) => store,
            Err(Late { halt, switched }) => {
                // The next run finds out from the database how far it came.
                if switched {
                    return Err(halt);
                }
                // Whatever came into the database meanwhile, only an empty machine is cleared.
                let empty = self.machine.look_at_database();
                let cleared = match empty.is_ok_and(|found| found.nothing()) {
                    true => Some(self.machine.clear().is_ok()),
                    false => None,
                };
                let text = match cleared {
                    Some(true) => "This machine is empty again, and the copies are as they were.",
                    Some(false) => "Run this again to clear up. Until then VAM doesn't start.",
                    None => {
                        "VAM's database can't be read or isn't empty any more, so nothing was \
                         removed. Somebody has to look at it. Until then VAM doesn't start."
                    }
                };
                return Err(Halt::new(halt.exit, format!("{} {text}", halt.text)));
            }
        };
        self.finish()?;
        self.write_note(&store, &access);
        self.did(Step::NoteDone);
        self.tell(&store)
    }

    fn has_room(&self, set: &Set) -> Result<(), Halt> {
        let needed = self.needs_disk(set);
        let mut dir: &Path = &self.machine.root;
        while !dir.exists() {
            dir = dir.parent().unwrap_or(Path::new("/"));
        }
        let free = vam_storage::image_snapshot::free_bytes(dir).map_err(|e| disk_failure(&e))?;
        if free >= needed {
            return Ok(());
        }
        Err(failure(format!(
            "The disk has {} free, and this needs {}. {NOTHING_CHANGED}",
            text::size(free),
            text::size(needed)
        )))
    }

    /// Steps 3 to 7.
    fn build_and_switch(
        &mut self,
        access: &Access,
        mut set: Set,
        marker: &str,
    ) -> Result<Arc<SqliteWorkflowStore>, Late> {
        let io = |e: std::io::Error| disk_failure(&e);
        let workshop = Workshop::new(&self.machine.work_dir()).map_err(io)?;
        let source = self.source(access);
        let mut outcomes = BTreeMap::new();
        loop {
            self.bring(&source, Some(&workshop), &set, &mut outcomes)?;
            let now = source.set(&set.name)?;
            self.did(Step::LookedAgain);
            let now = now.map_err(|_| failure("The copies went while they were read."))?;
            let lists_changed = !is_same(&now, &set);
            if !lists_changed && now.note == set.note {
                break;
            }
            set = self.changed_meanwhile(access, now, lists_changed)?;
        }
        one_per_address(&mut outcomes);
        let summary = self.summary(access, &set, &outcomes);
        let (lost, mut report) = (summary.not_whole(), summary.text());
        let own_admin_goes = switch::has_admin(&set.list.people);
        if !own_admin_goes {
            if let Some([_, name, _]) = self.own_admin()? {
                report.push_str(&format!("\n{}", text::admin_stays(&name)));
            }
        }
        if !lost.is_empty() {
            show(
                self.terminal,
                &format!("Not everything can come back:\n{}", lost.join("\n")),
            )?;
            if !is_yes(self.terminal, "Bring back the rest?")? {
                return Err(failure("Not brought back.").into());
            }
        }

        let to = self.machine.layout();
        let plan = switch::Plan {
            marker,
            access,
            set: &set,
            outcomes: &outcomes,
            own_admin_goes,
            report,
        };
        switch::only_what_is_back(&workshop.layout, &plan).map_err(io)?;
        switch::make_workspaces(&workshop.layout, &plan).map_err(io)?;
        self.did(Step::WorkspacesMade);
        switch::move_into_place(&workshop.layout, &to, &|step| self.did(step)).map_err(io)?;
        let database = |e: OrchestratorError| database_failure(&e);
        let store = SqliteWorkflowStore::open(&self.machine.db).map_err(database)?;
        let store = Arc::new(store);
        self.did(Step::DatabaseMade);
        let vault = SecretsVault::initialize(store.clone(), &self.machine.db).map_err(database)?;
        self.force_key().map_err(io)?;
        self.did(Step::KeyForced);
        let done = switch::switch(&store, &vault, &plan).map_err(|e| Late {
            halt: Halt::new(
                Exit::Failure,
                format!(
                    "{} Run this again to go on.",
                    database_failure(&e).text.trim_end()
                ),
            ),
            switched: true,
        })?;
        done.map_err(|found| Late {
            halt: cant_clear(&found),
            switched: true,
        })?;
        self.did(Step::Switched);
        Ok(store)
    }

    /// The old machine sent something while its copies were read (DS-R712), or another machine
    /// brought them back meanwhile.
    fn changed_meanwhile(
        &mut self,
        access: &Access,
        now: Set,
        lists_changed: bool,
    ) -> Result<Set, Halt> {
        show(
            self.terminal,
            match lists_changed {
                true => {
                    "The copies changed while they were read, so the old machine is still \
                     sending. Stop it now. This is what is there now:"
                }
                false => {
                    "Another machine brought these copies back while they were read. This is what \
                     is there now:"
                }
            },
        )?;
        let survey = self.source(access).survey_again()?;
        // It passes the same checks as at first.
        let choice = choose(&survey, Some(&now.name), &self.build)?;
        self.show_question(access, &survey, &choice.set, &choice.reasons)?;
        if !is_yes(self.terminal, "Go on with these?")? {
            return Err(failure("Not brought back."));
        }
        Ok(choice.set)
    }

    /// VAM's own key has to be on the disk before anything is locked with it.
    fn force_key(&self) -> std::io::Result<()> {
        let dir = self.machine.state_dir();
        match std::fs::File::open(dir.join("secrets.key")) {
            Ok(file) => file.sync_all()?,
            // It comes from the environment.
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(e),
        }
        machine::sync_dir(&dir)
    }

    /// Step 8.
    fn finish(&self) -> Result<(), Halt> {
        let done = self.machine.remove_work().and_then(|()| {
            self.did(Step::WorkRemoved);
            self.machine.unmark()
        });
        done.map_err(|e| {
            let text = disk_failure(&e).text;
            failure(format!(
                "{text} Everything is back. Run this again for the rest."
            ))
        })?;
        self.did(Step::Finished);
        Ok(())
    }

    /// Step 9. What can't be done now is VAM's to do before anything else (DS-R722).
    fn write_note(&self, store: &Arc<SqliteWorkflowStore>, access: &Access) {
        let vault = match SecretsVault::initialize(store.clone(), &self.machine.db) {
            Ok(vault) => Arc::new(vault),
            Err(e) => return tracing::error!("the note for the old machine isn't written: {e}"),
        };
        let mut sender = Sender::new(store.clone(), vault, self.machine.layout());
        sender.keep_free = self.keep_free;
        sender.after_restore(&self.rt);
        if let Err(e) = self.tell_deletes_apart(store, access) {
            tracing::warn!("the old copies weren't looked at again: {}", e.text);
        }
    }

    /// Only the list of the old set says that an app was deleted, and only the recovery key opens
    /// it (DS-R712).
    fn tell_deletes_apart(
        &self,
        store: &Arc<SqliteWorkflowStore>,
        access: &Access,
    ) -> Result<(), Halt> {
        let row = {
            let conn = store.pages_conn().map_err(|e| database_failure(&e))?;
            restored::restore_in(&conn).map_err(|e| database_failure(&e.into()))?
        };
        let Some(mut row) = row.filter(|row| !row.found.gone.is_empty()) else {
            return Ok(());
        };
        let mut source = self.source(access);
        // Everything is back already, so nobody waits for this.
        source.retry_for = Duration::ZERO;
        let Ok(now) = source.set(&row.old_set)? else {
            return Ok(());
        };
        let deleted = |page: &String| {
            let app = row
                .apps
                .iter()
                .find(|app| app.page_id.as_ref() == Some(page));
            app.is_some_and(|app| now.list.removed_apps.contains(&app.folder))
        };
        let (deleted, gone) = row.found.gone.iter().cloned().partition(deleted);
        (row.found.deleted, row.found.gone) = (deleted, gone);
        restored::put_found(store, &row).map_err(|e| database_failure(&e))
    }

    /// Step 10 alone, after a restore that was cut off before it (DS-R701).
    fn tell_later(&mut self) -> Result<Exit, Halt> {
        self.finish()?;
        let store = SqliteWorkflowStore::open(&self.machine.db);
        self.tell(&Arc::new(store.map_err(|e| database_failure(&e))?))
    }

    /// Step 10: the admin key is shown first and stored after it, so a cut never leaves one that
    /// nobody saw (DS-R726).
    fn tell(&mut self, store: &Arc<SqliteWorkflowStore>) -> Result<Exit, Halt> {
        let database = |e: OrchestratorError| database_failure(&e);
        let (row, report) = {
            let conn = store.pages_conn().map_err(database)?;
            let both = restored::restore_in(&conn)
                .and_then(|row| Ok((row, restored::report_in(&conn)?.unwrap_or_default())));
            both.map_err(|e| database_failure(&e.into()))?
        };
        let row = row.ok_or_else(|| failure("VAM's database doesn't know the restore."))?;
        let status = store.copies_status().map_err(database)?;
        let taken_over = status.is_some_and(|status| status.state == "taken_over");
        let mut text = report;
        let titles = restored::titles(store).map_err(database)?;
        let named = |page: &str| match titles.get(page) {
            Some(title) => format!("{} ({page})", text::plain(title)),
            None => page.to_string(),
        };
        for line in restored::found_in_words(&row, &named) {
            text.push_str(&format!("\n{line}"));
        }
        text.push_str(match row.note_written {
            _ if taken_over => {
                "\nCopies: stopped. Another machine was restored from the same copies at the same \
                 time, and it goes on with them. If this machine is the right one, start new \
                 copies here with `vam node copies set --start-over`, and turn the other one off."
            }
            true => {
                "\nCopies: on, in a new folder. The old copies go when the new ones are complete."
            }
            false => {
                "\nCopies: on, in a new folder, but the old machine couldn't be told to stop. VAM \
                 tries that again, and sends nothing until it is done. Keep the old machine off."
            }
        });
        store.initialize_api_keys_schema().map_err(database)?;
        let key = match store.api_key_count().map_err(database)? {
            0 => Some(crate::keys::mint_api_key_secret()),
            _ => None,
        };
        match &key {
            Some(key) => text.push_str(&format!(
                "\nAdmin key: {key} Save it now. It is not shown again."
            )),
            None => text.push_str("\nAdmin key: the one that `vam node init` made here stays."),
        }
        text.push_str("\nStart VAM: systemctl start vamd");
        show(self.terminal, &text)?;
        self.did(Step::KeyShown);
        if key.is_some() {
            crate::api::bootstrap_api_key_if_empty(store, key).map_err(database)?;
            self.did(Step::KeyStored);
        }
        let told = store.durably(|conn| conn.execute("UPDATE node_restores SET report = NULL", []));
        told.map_err(database)?;
        self.did(Step::Told);
        Ok(exit_for(row.apps.iter().all(|app| app.whole)))
    }
}

fn exit_for(whole: bool) -> Exit {
    match whole {
        true => Exit::Whole,
        false => Exit::NotWhole,
    }
}

fn not_empty(found: &Found) -> Halt {
    Halt::new(
        Exit::Refused,
        format!(
            "This machine isn't empty: {}. A restore never overwrites anything. {NOTHING_CHANGED}\n\
             To use this machine all the same: stop VAM, move its database and the folder drive9 \
             to another place, run `vam node init --no-start`, and then this again.",
            found.0.join(", ")
        ),
    )
}

fn cant_clear(why: &str) -> Halt {
    Halt::new(
        Exit::Refused,
        format!(
            "A restore was cut off here, and VAM's database isn't empty or can't be read: {why}. \
             Nothing was removed. Somebody has to look at it."
        ),
    )
}

/// Whether nothing was stored in the set since it was read.
fn is_same(now: &Set, before: &Set) -> bool {
    let seen = |set: &Set| -> Vec<(String, Option<source::Seen>)> {
        let apps = set.apps.iter();
        apps.map(|(folder, app)| (folder.clone(), app.seen().cloned()))
            .collect()
    };
    now.seen == before.seen && seen(now) == seen(before)
}

/// Folders that can't come back whatever their pieces are: without an owner, or with older data of
/// a page that another folder has. The old machine's `operator` is no person of the list, and this
/// machine's `operator` takes its apps (DS-R617).
fn nobodys_or_twice(set: &Set) -> BTreeMap<String, Lost> {
    let mut people: BTreeSet<&str> = set.list.people.iter().map(|p| p.user_id.as_str()).collect();
    // Every machine has it, and the id stays the same, so no row changes.
    people.insert(OPERATOR_USER_ID);
    let mut lost = BTreeMap::new();
    let mut best: BTreeMap<&str, (u64, &str)> = BTreeMap::new();
    for (folder, app) in &set.apps {
        let Some(list) = app.list() else { continue };
        let owners = [&list.page.owner_user_id, &list.workspace.owner_user_id];
        if !owners.iter().all(|owner| people.contains(owner.as_str())) {
            lost.insert(folder.clone(), Lost::NoOwner);
            continue;
        }
        let this = (list.history.to, folder.as_str());
        match best.insert(&list.page.page_id, this) {
            Some(known) if known.0 >= this.0 => {
                best.insert(&list.page.page_id, known);
                lost.insert(folder.clone(), Lost::Twice);
            }
            Some(known) => {
                lost.insert(known.1.to_string(), Lost::Twice);
            }
            None => {}
        }
    }
    lost
}

/// Two apps at one address of a workspace: the page made later comes back (DS-R716).
fn one_per_address(outcomes: &mut BTreeMap<String, Outcome>) {
    let mut best: BTreeMap<(String, String), (i64, String, String)> = BTreeMap::new();
    let mut losers: Vec<(String, String)> = Vec::new();
    for (folder, outcome) in outcomes.iter() {
        let Outcome::Back(back) = outcome else {
            continue;
        };
        let page = &back.list.page;
        let address = (back.list.workspace.space_id.clone(), page.path.clone());
        let this = (page.created_at, page.page_id.clone(), folder.clone());
        match best.remove(&address) {
            None => {
                best.insert(address, this);
            }
            Some(known) => {
                let (winner, loser) = if known > this {
                    (known, this)
                } else {
                    (this, known)
                };
                losers.push((loser.2, winner.1.clone()));
                best.insert(address, winner);
            }
        }
    }
    for (folder, page_id) in losers {
        if let Some(Outcome::Back(back)) = outcomes.remove(&folder) {
            let back = *back;
            let not = Outcome::Not {
                list: Some(Box::new(back.list)),
                seen: Some(back.seen),
                why: Lost::SamePath { page_id },
            };
            outcomes.insert(folder, not);
        }
    }
}

/// Why vamd may not start here, if it may not (DS-R702, R703). The lock is held until the process
/// ends. After a restore that switched, this does what it left. A command that changes one thing
/// in the database, like `--reset-password`, works beside a VAM that runs and takes no lock.
pub fn hold_for_vamd(db: &Path, root: &Path, serves: bool) -> Result<Option<Lock>, String> {
    if db == Path::new(":memory:") {
        return Ok(None);
    }
    let machine = Machine::new(db, root);
    if !serves {
        return match machine.begun()? {
            Begun::CutOff => Err(CUT_OFF.to_string()),
            _ => Ok(None),
        };
    }
    let lock = machine.lock().map_err(|e| match e {
        LockError::Running => VAM_RUNS.to_string(),
        LockError::Io(e) => format!("the lock of the data folder can't be taken: {}", e.kind()),
    })?;
    match machine.begun()? {
        Begun::No => {}
        Begun::Switched => machine
            .finish()
            .map_err(|e| format!("a finished restore can't be cleared up: {}", e.kind()))?,
        Begun::CutOff => return Err(CUT_OFF.to_string()),
    }
    Ok(Some(lock))
}

const CUT_OFF: &str = "a restore was cut off on this machine, so VAM doesn't start. Run `vam node \
    restore` to start it again or to clear up.";

/// Where vamd keeps its files.
pub fn root_from_env() -> PathBuf {
    let root = std::env::var_os("VAM_DRIVE9_ROOT");
    root.map_or_else(|| PathBuf::from("/var/lib/vam/drive9"), PathBuf::from)
}

/// Keeps this process's memory, and with it the recovery key, out of crash files and away from
/// other processes of the same user (DS-R704).
pub fn no_core_dumps() {
    let none = libc::rlimit {
        rlim_cur: 0,
        rlim_max: 0,
    };
    // SAFETY: `none` outlives the call, which only reads it.
    unsafe { libc::setrlimit(libc::RLIMIT_CORE, &none) };
    #[cfg(target_os = "linux")]
    // SAFETY: this option takes plain numbers.
    unsafe {
        libc::prctl(libc::PR_SET_DUMPABLE, 0, 0, 0, 0)
    };
}
