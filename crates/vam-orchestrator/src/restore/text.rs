//! What the person at the terminal reads: the question before a restore, and what came of it
//! (DS-R706, R720).

use std::collections::{BTreeMap, BTreeSet};

use chrono::DateTime;
use vam_storage::copy_format::{AppList, SetList};

use super::bring::{Back, Lost, Outcome};
use super::machine::Machine;
use super::source::{apps, App, Closed, Set, Survey};
use crate::copies::storage::join;
use crate::node_copies::StorageSettings;
use crate::users::OPERATOR_USER_ID;

/// An old machine that sent something this recently probably runs.
const JUST_NOW_MS: i64 = 15 * 60 * 1000;

/// `24 Dec 2026 19:42 UTC`.
pub(super) fn time(ms: i64) -> String {
    let time = DateTime::from_timestamp_millis(ms).unwrap_or_default();
    time.format("%-d %b %Y %H:%M UTC").to_string()
}

fn time_of(text: &str) -> String {
    let parsed = DateTime::parse_from_rfc3339(text);
    parsed.map_or_else(|_| "unknown".into(), |at| time(at.timestamp_millis()))
}

/// A name that somebody chose, without what would steer the terminal.
pub(super) fn plain(name: &str) -> String {
    let turns = |c: char| {
        matches!(c, '\u{061c}' | '\u{200e}' | '\u{200f}')
            || ('\u{202a}'..='\u{202e}').contains(&c)
            || ('\u{2066}'..='\u{2069}').contains(&c)
    };
    let hidden = |c: char| c.is_control() || turns(c);
    let name: String = name.chars().filter(|c| !hidden(*c)).take(80).collect();
    match name.trim() {
        "" => "(no name)".to_string(),
        name => name.to_string(),
    }
}

pub(super) fn admin_stays(name: &str) -> String {
    format!(
        "This machine's own admin \"{}\" stays, because no admin in the copies can sign in.",
        plain(name)
    )
}

fn people(count: usize) -> String {
    match count {
        1 => "1 person".to_string(),
        n => format!("{n} people"),
    }
}

/// The name of the person with this id.
fn name_of(list: &SetList, id: &str) -> String {
    if id == OPERATOR_USER_ID {
        return OPERATOR_USER_ID.to_string();
    }
    let person = list.people.iter().find(|person| person.user_id == id);
    person.map_or_else(|| "nobody known".to_string(), |p| plain(&p.username))
}

fn title(list: &AppList) -> String {
    match list.page.title.trim() {
        "" => plain(&list.page.path),
        title => plain(title),
    }
}

/// What a person has to see before the yes.
pub(super) struct Question<'a> {
    pub machine: &'a Machine,
    pub settings: &'a StorageSettings,
    pub survey: &'a Survey,
    pub set: &'a Set,
    /// Why another set may hold more.
    pub reasons: &'a [String],
    /// The name of the person set up on this machine, and whether they go.
    pub own_admin: Option<(&'a str, bool)>,
    pub now: i64,
    /// Bytes.
    pub needs_disk: u64,
    pub check: bool,
}

impl Question<'_> {
    pub fn text(&self) -> String {
        let mut lines: Vec<String> = Vec::new();
        let set = self.set;
        let path = |name: &str| join(&self.settings.folder, name);
        if !self.check {
            lines.push(format!(
                "This machine is empty: {}, {}",
                self.machine.db.display(),
                self.machine.root.display()
            ));
        }
        let mut head = format!(
            "Copies: {}, made by VAM {}. {}, {}.",
            path(&set.name),
            plain(&set.list.vam_version),
            apps(set.good_apps().count()),
            people(set.list.people.len())
        );
        for (folder, app) in &set.apps {
            match app {
                App::NoList => head.push_str(&format!(" No list: folder {folder}.")),
                App::Damaged(_) => head.push_str(&format!(" List damaged: folder {folder}.")),
                App::Good(..) => {}
            }
        }
        lines.push(head);
        if let Some(note) = &set.note {
            let at = time_of(&note.at);
            lines.push(format!(
                "  These copies were already brought back on another machine, {at}. That machine \
                 stops copying if you go on."
            ));
        }
        for closed in &self.survey.closed {
            let what = match &closed.why {
                Closed::WrongKey => "Not readable with this key",
                Closed::NotSigned => "Not signed with this key",
                Closed::NoList => "Without a list of people",
                Closed::Damaged | Closed::Newer(_) => "With a damaged list of people",
            };
            let (name, at) = (path(&closed.name), time(closed.newest));
            lines.push(format!("{what}: {name}, last written {at}"));
        }
        lines.push(format!(
            "People list from: {}. Newest change: {}",
            time(set.people_at),
            time(set.newest)
        ));
        for list in set.good_apps() {
            lines.push(format!(
                "  {}  {}  {}",
                title(list),
                name_of(&set.list, &list.page.owner_user_id),
                time_of(&list.written_at)
            ));
        }
        lines.push(self.who_can_manage());
        for other in self.survey.open.iter().filter(|o| o.name != set.name) {
            let mut line = format!(
                "Other copies here: {}, newest change {}, {}",
                path(&other.name),
                time(other.newest),
                apps(other.good_apps().count())
            );
            if let Some(note) = &other.note {
                line.push_str(&format!(
                    ", already brought back on another machine, {}",
                    time_of(&note.at)
                ));
            }
            lines.push(line);
        }
        lines.extend(self.reasons.iter().map(|reason| format!("  {reason}")));
        lines.push(format!("Disk needed: {}", size(self.needs_disk)));
        if !self.check {
            lines.push(String::new());
            lines.extend(self.warnings());
        }
        lines.join("\n")
    }

    fn who_can_manage(&self) -> String {
        let people = self.set.list.people.iter();
        let admins = people.filter(|p| p.role == "org_admin" && p.deactivated_at.is_none());
        let names: Vec<String> = admins
            .map(|p| match p.password_hash {
                Some(_) => plain(&p.username),
                None => format!("{} (has no password)", plain(&p.username)),
            })
            .collect();
        let who = match names.len() {
            0 => "nobody from the copies, only the operator".to_string(),
            1 => format!("{} (org admin), and the operator", names[0]),
            _ => format!("{} (org admins), and the operator", names.join(", ")),
        };
        format!("Can manage this VAM afterwards: {who}")
    }

    fn warnings(&self) -> Vec<String> {
        let running = if self.now - self.set.newest < JUST_NOW_MS {
            "It seems to be running: it sent something in the last 15 minutes."
        } else {
            "That nothing came lately doesn't show that it is off: VAM sends only what changed."
        };
        let mut lines = vec![
            "Before you say yes:".to_string(),
            "- Do times and admins look right? Someone who can write to your storage could have \
             put\n  back an older state. VAM can't see that."
                .to_string(),
            format!(
                "- Is the old machine off? What it didn't send isn't here. If it runs, stop it \
                 now.\n  {running}"
            ),
            "- The old machine stops copying from now on, and its copies go once this machine has \
             made\n  new ones. Only trying? Stop here and use `vam node restore --check`."
                .to_string(),
        ];
        if let Some((name, goes)) = self.own_admin {
            lines.push(match goes {
                true => format!("- This machine's own admin \"{}\" goes.", plain(name)),
                false => format!("- {}", admin_stays(name)),
            });
        }
        lines
    }
}

pub(super) fn size(bytes: u64) -> String {
    let mb = bytes.div_ceil(1 << 20);
    match mb {
        0..=1023 => format!("{mb} MB"),
        _ => format!("{}.{} GB", mb / 1024, mb % 1024 * 10 / 1024),
    }
}

/// How everything came out.
pub(super) struct Summary<'a> {
    pub path: String,
    pub list: &'a SetList,
    pub outcomes: &'a BTreeMap<String, Outcome>,
    /// The names of the machine images here. `None`: this machine runs any.
    pub images: Option<&'a [String]>,
    pub check: bool,
}

impl Summary<'_> {
    fn back(&self) -> impl Iterator<Item = &Back> {
        self.outcomes.values().filter_map(|outcome| match outcome {
            Outcome::Back(back) => Some(&**back),
            Outcome::Not { .. } => None,
        })
    }

    pub fn whole(&self) -> bool {
        let whole = |outcome: &Outcome| matches!(outcome, Outcome::Back(back) if back.whole());
        self.outcomes.values().all(whole)
    }

    fn app(&self, list: &AppList) -> String {
        let owner = name_of(self.list, &list.page.owner_user_id);
        format!("{} ({owner})", title(list))
    }

    /// Every app that isn't whole, with what is lost.
    pub fn not_whole(&self) -> Vec<String> {
        let mut lines = Vec::new();
        for (folder, outcome) in self.outcomes {
            match outcome {
                Outcome::Back(back) if back.whole() => {}
                Outcome::Back(back) => {
                    let name = self.app(&back.list);
                    if !back.data.whole {
                        lines.push(format!("  {name}: {}", lost_versions(back)));
                    }
                    if !back.has_files {
                        let again = match back.list.workspace.app_place {
                            // Its agent can't publish into the app's own place (team-apps TA-R16).
                            true => "It can't be opened again yet: publishing to a shared app \
                                     isn't possible yet."
                                .to_string(),
                            false => format!(
                                "It opens again once its agent publishes it at the same address, {}.",
                                plain(&back.list.page.path)
                            ),
                        };
                        lines.push(format!(
                            "  {name}: the data is back, its published files aren't. {again}"
                        ));
                    }
                }
                Outcome::Not { list, why, .. } => {
                    let name = match list {
                        Some(list) => self.app(list),
                        None => format!("Folder {folder}"),
                    };
                    let why = match why {
                        Lost::NoList => "no list, not back.".to_string(),
                        Lost::ListDamaged => "its list is damaged, not back.".to_string(),
                        Lost::NoData => {
                            let to = list.as_ref().map_or(0, |list| list.history.to);
                            format!("no version of its data is good (the last was {to}), not back.")
                        }
                        Lost::SamePath { page_id } => format!(
                            "not back. Another app ({page_id}) was made later at the same address."
                        ),
                        Lost::Twice => {
                            "not back. Another folder has newer data of the same app.".to_string()
                        }
                        Lost::NoOwner => "its owner isn't in the list of people, not back.".into(),
                    };
                    lines.push(format!("  {name}: {why}"));
                }
            }
        }
        if !lines.is_empty() {
            lines.push(format!("  Their old copies stay in {}.", self.path));
        }
        lines
    }

    pub fn text(&self) -> String {
        let versions: usize = self.back().map(|back| back.data.versions.len()).sum();
        let began = if self.check { "Good" } else { "Back" };
        let checked = match versions {
            1 => "1 version, checked".to_string(),
            n => format!("{n} versions, all checked"),
        };
        let mut lines = vec![format!(
            "{began}: {}, {}, {checked}.",
            apps(self.back().count()),
            people(self.list.people.len())
        )];
        lines.extend(self.of_the_operator());
        let lost = self.not_whole();
        if !lost.is_empty() {
            lines.push("Not whole:".into());
            lines.extend(lost);
        }
        lines.push(match self.check {
            true => "Would need a hand here:".into(),
            false => "Needs a hand:".into(),
        });
        lines.extend(self.needs_a_hand());
        lines.join("\n")
    }

    /// How many apps come back that the old machine's `operator` owned, or whose workspace it did
    /// (DS-R617).
    fn of_the_operator(&self) -> Option<String> {
        let theirs = self.back().filter(|back| {
            let list = &back.list;
            [&list.page.owner_user_id, &list.workspace.owner_user_id]
                .iter()
                .any(|owner| *owner == OPERATOR_USER_ID)
        });
        let count = theirs.count();
        let owns = match self.check {
            true => "would own",
            false => "owns",
        };
        (count > 0).then(|| {
            format!(
                "The old machine's operator owned {}. This machine's operator {owns} {}.",
                apps(count),
                if count == 1 { "it" } else { "them" }
            )
        })
    }

    /// By name, and never with a value (DS-R720).
    fn needs_a_hand(&self) -> Vec<String> {
        let mut agents = BTreeSet::new();
        let (mut passwords, mut connections) = (BTreeSet::new(), BTreeSet::new());
        let mut images: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
        let mut shared = BTreeSet::new();
        for back in self.back() {
            let agent = &back.list.agent;
            let urn_name = agent.urn.rsplit('/').next().unwrap_or(&agent.urn);
            let name = plain(urn_name);
            agents.insert(format!("{name} {}", plain(&agent.version)));
            passwords.extend(agent.needs.passwords.iter().map(|n| plain(n)));
            connections.extend(agent.needs.connections.iter().map(|n| plain(n)));
            if let Some(image) = &agent.image_ref {
                if self.images.is_some_and(|here| !here.contains(image)) {
                    images.entry(plain(image)).or_default().insert(name);
                }
            }
            let app = back.list.workspace.app.as_ref();
            // A person's own App has no keys of its own.
            if let Some(app) = app.filter(|app| app.kind == "shared") {
                shared.insert(plain(&app.name));
            }
        }
        let joined = |names: &BTreeSet<String>| {
            let names: Vec<&str> = names.iter().map(String::as_str).collect();
            names.join(", ")
        };
        let mut lines = Vec::new();
        if !agents.is_empty() {
            lines.push(format!(
                "  Install again to chat: {}. Until then apps send nothing out.",
                joined(&agents)
            ));
        }
        for (what, names) in [("Passwords", &passwords), ("Connections", &connections)] {
            if !names.is_empty() {
                lines.push(format!("  {what}: {}", joined(names)));
            }
        }
        for (image, of) in &images {
            lines.push(format!(
                "  Machine image: {image} (the apps of {} open, but can't start)",
                joined(of)
            ));
        }
        if !shared.is_empty() {
            lines.push(format!("  New App keys and limits: {}", joined(&shared)));
        }
        lines.push(
            "  The operator's own password isn't in the copies. Use the admin key, or \
             `vamd --reset-password operator`"
                .into(),
        );
        lines
    }
}

fn lost_versions(back: &Back) -> String {
    let to = back.newest();
    let at = back.data.versions.last().map(|v| v.version.facts.at_ms);
    let at = at.map(time).unwrap_or_default();
    let listed = back.list.history.versions.iter().map(|v| v.n);
    let lost: Vec<u64> = listed.filter(|n| *n > to).collect();
    let lost = match lost[..] {
        [] => "Older versions are damaged.".to_string(),
        [one] => format!("Version {one} is missing or damaged."),
        [first, .., last] => format!("Versions {first} to {last} are missing or damaged."),
    };
    format!("back up to version {to}, {at}. {lost}")
}
