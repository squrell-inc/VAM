//! The steps for bringing everything back from the outside copies: a second machine with an empty
//! data folder, `vamd --restore` typed into a terminal, and later steps on the restored machine.
//!
//! This module is a child of `engine`; the shared runner files only register the steps.

use super::copies::{BUCKET, FOLDER, ORIGIN, PASSWORD_ALIAS};
use super::{Engine, Fail};
use crate::api::Api;
use crate::copies_read;
use crate::scenario::Class;
use crate::terminal::Terminal;
use crate::vamd::Vamd;
use serde::Deserialize;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::Duration;
use vam_storage::{Drive9Layout, HistoryFile, HistoryStore};

/// `empty-machine: { admin: true }`: with `admin`, vamd ran there once and has its first admin.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EmptyMachine {
    #[serde(default)]
    pub admin: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Which {
    /// The node of the scenario.
    First,
    /// The one that `empty-machine` made.
    #[default]
    Empty,
}

/// `restore: { key, on, stopped, check, answers, exit, contains, absent }`
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Restore {
    /// The name of the `copies-key` that is typed.
    pub key: String,
    #[serde(default)]
    pub on: Which,
    /// Stops the first machine's vamd for the time of the command.
    #[serde(default)]
    pub stopped: bool,
    /// A rehearsal.
    #[serde(default)]
    pub check: bool,
    /// What is typed at the questions with a yes, in their order. Default: `yes` to each.
    #[serde(default)]
    pub answers: Vec<String>,
    /// The exit code. Default 0.
    #[serde(default)]
    pub exit: i32,
    /// Words that the terminal shows.
    #[serde(default)]
    pub contains: Vec<String>,
    /// Words that it doesn't show.
    #[serde(default)]
    pub absent: Vec<String>,
}

/// `use-machine: { which: empty|first }`: starts the machine when it doesn't run yet.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct UseMachine {
    pub which: Which,
}

/// The machine beside the node.
#[derive(Default)]
pub(super) struct Other {
    /// Whichever machine later steps don't talk to.
    away: Option<(Box<dyn Vamd>, Option<Api>)>,
    /// The steps talk to the restored machine.
    here: bool,
    /// The admin key that the restore showed.
    key: Option<super::Secret>,
}

impl std::fmt::Debug for Other {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Other").field("here", &self.here).finish()
    }
}

fn env(want: &str, found: impl Into<String>) -> Fail {
    Fail::new(Class::Env, want, found.into())
}

/// Every file below a folder, by its path, without SQLite's `-shm`: that one is memory which
/// programs share, no data, and reading the database already changes it.
fn files(dir: &Path) -> BTreeMap<PathBuf, Vec<u8>> {
    let mut all = BTreeMap::new();
    let mut dirs = vec![dir.to_path_buf()];
    while let Some(dir) = dirs.pop() {
        for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
            let path = entry.path();
            if path.is_dir() {
                dirs.push(path);
            } else if path.to_string_lossy().ends_with("-shm") {
                continue;
            } else if let Ok(bytes) = std::fs::read(&path) {
                all.insert(path, bytes);
            }
        }
    }
    all
}

/// Every version of a history: its number, checksum and files.
type Versions = Vec<(u64, String, BTreeMap<String, Vec<u8>>)>;

fn versions(state: &Path, page: &str) -> Result<Versions, String> {
    let store = HistoryStore::new(Drive9Layout::new(state.join("drive9")));
    let read = |mut history: HistoryFile| {
        let mut all = Versions::new();
        for summed in history.sums()? {
            let number = summed.version.number;
            let mut files = BTreeMap::new();
            for file in history.files(number)?.1 {
                let bytes = history.read_file(number, &file.path, u64::MAX)?;
                files.insert(file.path, bytes.unwrap_or_default());
            }
            all.push((number, format!("{:?}", summed.checksum), files));
        }
        Ok(all)
    };
    let opened = store.open(page, Duration::from_secs(5));
    opened.and_then(read).map_err(|e| e.to_string())
}

const NO_OTHER: &str = "an `empty-machine` step before this one";

impl Engine {
    pub(super) fn empty_machine(&mut self, step: &EmptyMachine) -> Result<(), Fail> {
        let mut other = self.vamd.beside().map_err(|e| env("a second machine", e))?;
        if step.admin {
            let mut command = other.one_shot().map_err(|e| env("a second machine", e))?;
            let done = command
                .arg("--bootstrap-admin")
                .env("VAMD_BOOTSTRAP_ADMIN", "setup")
                .env("VAMD_BOOTSTRAP_ADMIN_PASSWORD", super::secret_hex(12))
                .output();
            let done = done.map_err(|e| env("a first admin", e.to_string()))?;
            if !done.status.success() {
                let said = String::from_utf8_lossy(&done.stderr).into_owned();
                return Err(env("a first admin", said));
            }
        }
        other.stop();
        self.ctx.other = Other {
            away: Some((other, None)),
            ..Other::default()
        };
        Ok(())
    }

    pub(super) fn restore(&mut self, step: &Restore) -> Result<(), Fail> {
        let harness = |e: String| Fail::new(Class::Harness, "`vamd --restore` runs", e);
        let key = copies_read::key_text(self.key_named(&step.key)?);
        let password = self.ctx.secrets.get(PASSWORD_ALIAS);
        let password = password
            .map(|p| p.0.clone())
            .ok_or_else(|| Fail::new(Class::Scenario, "a `copies-settings` step before", "none"))?;
        let first = step.on == Which::First;
        if step.stopped {
            self.vamd.stop();
        }
        let vamd: &dyn Vamd = match (first, &self.ctx.other.away) {
            (true, _) => &*self.vamd,
            (false, Some((other, _))) => &**other,
            (false, None) => return Err(Fail::new(Class::Scenario, NO_OTHER, "none")),
        };
        // A rehearsal or a refusal changes nothing. While vamd runs, its own files change.
        let state = vamd.state_dir().unwrap_or_default();
        let quiet = match first && !step.stopped {
            true => state.join("drive9"),
            false => state,
        };
        let same = step.check || first;
        let storage = self.object_storage()?;
        let before = same.then(|| (files(&quiet), storage.objects()));

        let mut command = vamd.one_shot().map_err(harness)?;
        command
            .arg("--restore")
            .args(step.check.then_some("--check"))
            .args([
                format!("--endpoint={ORIGIN}"),
                "--region=auto".to_string(),
                format!("--bucket={BUCKET}"),
                format!("--folder={FOLDER}"),
                "--access-key-id=AK123".to_string(),
            ]);
        let mut terminal = Terminal::of(command);
        let mut answers = step.answers.iter();
        let questions = [
            "Storage password (hidden):",
            "Recovery key (hidden):",
            "Type yes:",
        ];
        while let Some(asked) = terminal.next_of(&questions) {
            match asked {
                0 => terminal.type_line(&password),
                1 => terminal.type_line(&key),
                _ => terminal.type_line(answers.next().map_or("yes", String::as_str)),
            }
        }
        let (exit, said) = terminal.end();
        let after = before.is_some().then(|| (files(&quiet), storage.objects()));
        if step.stopped {
            self.vamd.restart().map_err(harness)?;
            self.wait_healthy()?;
        }

        let admin_key = said.split_once("Admin key: vam_sk_").map(|(_, rest)| {
            let rest = rest.split_whitespace().next().unwrap_or_default();
            format!("vam_sk_{rest}")
        });
        let shown = match &admin_key {
            Some(key) => said.replace(key.as_str(), "<admin key>"),
            None => said.clone(),
        };
        let shown = self.scrub(&shown).replace(&key, "<recovery key>");
        let product = |want: String, found: String| Err(Fail::new(Class::Product, want, found));
        if said.contains(&password) || said.contains(&key) {
            return product("no secret is shown".into(), shown);
        }
        if exit != step.exit {
            return product(
                format!("the restore ends with {}", step.exit),
                format!("{exit}: {shown}"),
            );
        }
        for (words, there) in [(&step.contains, true), (&step.absent, false)] {
            for text in words {
                let text = self.expand_draft_urns(&self.expand(text, false)?, false)?;
                if said.contains(&text) != there {
                    let want = if there { "shown" } else { "not shown" };
                    return product(format!("{text:?} is {want}"), shown);
                }
            }
        }
        if let (Some(before), Some(after)) = (before, after) {
            if before.0 != after.0 {
                let changed = after.0.iter().filter(|(p, b)| before.0.get(*p) != Some(b));
                let changed: Vec<_> = changed.map(|(path, _)| path.display()).collect();
                let found = changed.iter().map(ToString::to_string).collect::<Vec<_>>();
                return product("no file of the machine changes".into(), found.join(", "));
            }
            if before.1 != after.1 {
                return product("no file of the storage changes".into(), "one did".into());
            }
        }
        if let Some(key) = admin_key {
            self.ctx.other.key = Some(super::Secret(key));
        }
        Ok(())
    }

    pub(super) fn use_machine(&mut self, step: &UseMachine) -> Result<(), Fail> {
        if self.ctx.other.here == (step.which == Which::Empty) {
            return Ok(());
        }
        let away = self.ctx.other.away.take();
        let (mut vamd, api) = away.ok_or_else(|| Fail::new(Class::Scenario, NO_OTHER, "none"))?;
        let api = match api {
            Some(api) => api,
            None => {
                vamd.start().map_err(|e| env("the machine starts", e))?;
                let key = self.ctx.other.key.as_ref().map(|key| key.0.clone());
                let key = key.unwrap_or_else(|| self.api.key().to_string());
                Api::with_ca_path(&vamd.base_url(), &key, "restored", vamd.ca_path())
            }
        };
        std::mem::swap(&mut self.vamd, &mut vamd);
        let api = std::mem::replace(&mut self.api, api);
        self.ctx.other.away = Some((vamd, Some(api)));
        self.ctx.other.here = !self.ctx.other.here;
        self.wait_healthy()
    }

    pub(super) fn expect_same_data(&mut self, pages: &[String]) -> Result<(), Fail> {
        let away = self.ctx.other.away.as_ref();
        let (other, _) = away.ok_or_else(|| Fail::new(Class::Scenario, NO_OTHER, "none"))?;
        let states = [self.vamd.state_dir(), other.state_dir()];
        for page in pages {
            let page = self.expand_draft_urns(page, false)?;
            let [here, there] = states
                .each_ref()
                .map(|state| versions(&state.clone().unwrap_or_default(), &page));
            let want = "both machines have the same data of the app";
            match (here, there) {
                (Ok(here), Ok(there)) if here == there && !here.is_empty() => {}
                (Ok(here), Ok(there)) => {
                    let numbers = |all: &Versions| all.iter().map(|v| v.0).collect::<Vec<_>>();
                    let found = format!("versions {:?} and {:?}", numbers(&here), numbers(&there));
                    return Err(Fail::new(Class::Product, want, found));
                }
                (Err(e), _) | (_, Err(e)) => return Err(Fail::new(Class::Product, want, e)),
            }
        }
        Ok(())
    }

    /// Back to the first machine, and the other one is gone.
    pub(super) fn cleanup_other_machine(&mut self) {
        if self.ctx.other.here {
            let first = UseMachine {
                which: Which::First,
            };
            let _ = self.use_machine(&first);
        }
        if let Some((mut other, _)) = self.ctx.other.away.take() {
            other.stop();
            if let Some(dir) = other.state_dir() {
                let _ = std::fs::remove_dir_all(dir);
            }
        }
        self.ctx.other = Other::default();
    }
}

#[cfg(test)]
mod tests {
    use crate::scenario::Step;

    #[test]
    fn the_steps_are_read() {
        let step = |yaml: &str| serde_yaml::from_str::<Step>(yaml);
        let Step::Restore(restore) =
            step("restore: { key: first, answers: [yes, no], exit: 1 }").unwrap()
        else {
            panic!("another step");
        };
        assert_eq!((restore.exit, restore.on), (1, super::Which::Empty));
        assert_eq!(restore.answers, ["yes", "no"]);
        assert!(step("restore: { exit: 0 }").is_err());
        assert!(step("empty-machine: { admin: true }").is_ok());
        assert!(step("use-machine: { which: empty }").is_ok());
        assert!(step("use-machine: { which: second }").is_err());
    }
}
