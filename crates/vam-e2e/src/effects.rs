//! The steps that need a world which counts: `kill-guest` (SIGKILL the task's guest, a crash and
//! never a stop) and `expect: { ledger }` (what the effects test broker did, read from the
//! broker's own ledger through its `ledger` subcommand).
//!
//! This module is a child of `engine`; the shared runner files only register the step and the
//! expectation.

use super::{Engine, Fail, Probe};
use crate::scenario::Class;
use serde::Deserialize;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

/// `kill-guest: {}`
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct KillGuest {}

/// `remove-snapshot: {}`
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RemoveSnapshot {}

/// `damage-app-data: {}`
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DamageAppData {}

/// `suspend-dir-empty: {}`
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SuspendDirEmpty {}

/// `wait-suspended: {}`
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WaitSuspended {}

/// `wait-pool: {}`
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WaitPool {}

/// The files a finished (sealed) snapshot folder holds, and the plaintext files that are gone
/// once it is sealed (names as in `vam_orchestrator::suspend`, which this crate may not depend on).
const SEALED_FILES: [&str; 3] = ["vm_mem.bin.enc", "vm_state.bin.enc", "disk.ext4.enc"];
const PLAIN_FILES: [&str; 3] = ["vm_mem.bin", "vm_state.bin", "disk.ext4"];

/// The keep-warm sweep runs once a minute, so a park can take that long to start.
const SUSPEND_WAIT: Duration = Duration::from_secs(90);

/// The warm pool is filled at vamd start and on the sweeper's minute ticks, and the first fill
/// waits for the golden snapshot.
const POOL_WAIT: Duration = Duration::from_secs(90);

/// Whether the pool's state file (`warm-pool.json`, a list of rows) names at least one VM.
fn pool_names_a_vm(state_file: &Path) -> bool {
    std::fs::read(state_file)
        .ok()
        .and_then(|raw| serde_json::from_slice::<Vec<serde_json::Value>>(&raw).ok())
        .is_some_and(|rows| !rows.is_empty())
}

/// The history file (`<app>.db`) written last.
fn newest_history(dir: &Path) -> Option<PathBuf> {
    let files = std::fs::read_dir(dir).ok()?.flatten().map(|e| e.path());
    files
        .filter(|path| path.extension().is_some_and(|x| x == "db"))
        .max_by_key(|path| path.metadata().and_then(|m| m.modified()).ok())
}

/// Flips every bit of a file's first 4 KiB.
fn flip_first_block(path: &Path) -> std::io::Result<()> {
    let mut bytes = std::fs::read(path)?;
    bytes.iter_mut().take(4096).for_each(|b| *b = !*b);
    std::fs::write(path, bytes)
}

/// A snapshot folder whose sealed files are all there and whose plaintext files are all gone.
fn sealed(folder: &Path) -> bool {
    SEALED_FILES.iter().all(|f| folder.join(f).is_file())
        && PLAIN_FILES.iter().all(|f| !folder.join(f).exists())
}

/// The folders of the snapshots a node keeps for its parked runs: `suspend/` under its drive9
/// root. Each is one run's (the folder is named by a hash of the run id).
/// The folders under `suspend/` that are not in `baseline`.
fn folders_since(suspend: &Path, baseline: &[PathBuf]) -> Vec<PathBuf> {
    snapshot_folders(suspend)
        .into_iter()
        .filter(|f| !baseline.contains(f))
        .collect()
}

pub(super) fn snapshot_folders(suspend: &Path) -> Vec<PathBuf> {
    let Ok(rd) = std::fs::read_dir(suspend) else {
        return Vec::new();
    };
    let mut out: Vec<PathBuf> = rd
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.is_dir())
        .collect();
    out.sort();
    out
}

/// `ledger: { piece, tool, title?, count }`: the broker of the `piece` has exactly `count` ledger
/// lines for the tool (and the title, when given).
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LedgerExpect {
    pub piece: String,
    pub tool: String,
    pub title: Option<String>,
    pub count: u64,
}

/// `(pid, starttime)` lines of the pid files under `root`, at most 5 levels deep.
fn live_guests(root: &Path, out: &mut Vec<u32>, depth: usize) {
    if depth > 5 {
        return;
    }
    let Ok(rd) = std::fs::read_dir(root) else {
        return;
    };
    for e in rd.flatten() {
        let p = e.path();
        if p.is_dir() {
            live_guests(&p, out, depth + 1);
        } else if p.file_name().is_some_and(|n| n == "pid") {
            let raw = std::fs::read_to_string(&p).unwrap_or_default();
            let mut it = raw.split_whitespace();
            let (Some(pid), Some(start)) = (
                it.next().and_then(|v| v.parse::<u32>().ok()),
                it.next().and_then(|v| v.parse::<u64>().ok()),
            ) else {
                continue;
            };
            if started_at(pid) == Some(start) {
                out.push(pid);
            }
        }
    }
}

/// Live Firecracker processes under `proc_root` (comm `firecracker`). When some command line
/// names `session` (the jail id), only those; else all of them (one run is on the node at a
/// time, so the VM that is up is the run's).
pub fn vmm_pids(proc_root: &Path, session: &str) -> Vec<u32> {
    let mut all: Vec<(u32, bool)> = Vec::new();
    let Ok(rd) = std::fs::read_dir(proc_root) else {
        return vec![];
    };
    for e in rd.flatten() {
        let Some(pid) = e.file_name().to_str().and_then(|n| n.parse::<u32>().ok()) else {
            continue;
        };
        let comm = std::fs::read_to_string(e.path().join("comm")).unwrap_or_default();
        if comm.trim() != "firecracker" {
            continue;
        }
        let cmd = std::fs::read(e.path().join("cmdline")).unwrap_or_default();
        let named = !session.is_empty() && String::from_utf8_lossy(&cmd).contains(session);
        all.push((pid, named));
    }
    let mut out: Vec<u32> = if all.iter().any(|(_, n)| *n) {
        all.iter().filter(|(_, n)| *n).map(|(p, _)| *p).collect()
    } else {
        all.iter().map(|(p, _)| *p).collect()
    };
    out.sort_unstable();
    out
}

/// Field 22 of `/proc/<pid>/stat` for a live, non-zombie process.
fn started_at(pid: u32) -> Option<u64> {
    let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    let rest = stat.rsplit_once(')')?.1;
    let mut f = rest.split_whitespace();
    if f.next()? == "Z" {
        return None;
    }
    f.nth(18)?.parse().ok()
}

fn product(want: impl Into<String>, seen: impl Into<String>) -> Fail {
    Fail::new(Class::Product, want, seen)
}

impl Engine {
    /// Kills the guest of the latest run with SIGKILL and waits until it is gone. The run is
    /// never stopped: vamd sees a crash.
    pub(super) fn kill_guest(&mut self, _k: &KillGuest) -> Result<(), Fail> {
        let want = "the task's guest is killed";
        let session = self.ctx.runs[self.last_run()?].session_id.clone();
        let mut roots: Vec<PathBuf> = vec![PathBuf::from("/tmp/vam-process-guest")];
        if let Some(s) = self.vamd.state_dir() {
            roots.push(s);
        }
        let mut pids = Vec::new();
        for r in &roots {
            live_guests(r, &mut pids, 0);
        }
        pids.sort_unstable();
        pids.dedup();
        if pids.is_empty() {
            // The microVM lane: the guest is the VMM. Kill the Firecracker of the run's session
            // (its jail id or command line names the session), else every live Firecracker.
            pids = vmm_pids(Path::new("/proc"), &session);
        }
        if pids.is_empty() {
            return Err(Fail::new(
                Class::Env,
                want,
                "no live process guest has a pid file (this step needs a process guest or a Firecracker VM)",
            ));
        }
        for pid in &pids {
            let _ = std::process::Command::new("kill")
                .args(["-KILL", &pid.to_string()])
                .status();
        }
        let start = Instant::now();
        while pids.iter().any(|p| started_at(*p).is_some()) {
            if start.elapsed() > Duration::from_secs(5) {
                return Err(Fail::new(Class::Env, want, "the guest is still alive"));
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        Ok(())
    }

    /// The node's `suspend/` folder: `<state>/drive9/suspend`.
    fn suspend_dir(&self, want: &str) -> Result<PathBuf, Fail> {
        self.vamd
            .state_dir()
            .map(|s| s.join("drive9").join("suspend"))
            .ok_or_else(|| Fail::new(Class::Env, want, "this node has no state folder of its own"))
    }

    /// The folders under `suspend/` that were not there when this scenario started: the node's
    /// state folder outlives a scenario, and an earlier one (a run that ended with a between-runs
    /// snapshot) may have left a folder of its own.
    fn new_snapshot_folders(&self, dir: &Path) -> Vec<PathBuf> {
        folders_since(dir, &self.suspend_baseline)
    }

    /// Removes the snapshot folder of the run parked on the node (a node parks one run at a time
    /// in these scenarios, so every folder under `suspend/` is that run's). The node's row stays;
    /// the run's next decision finds the files gone.
    pub(super) fn remove_snapshot(&mut self, _r: &RemoveSnapshot) -> Result<(), Fail> {
        let want = "the parked run's snapshot folder is removed";
        let dir = self.suspend_dir(want)?;
        let folders = self.new_snapshot_folders(&dir);
        if folders.is_empty() {
            return Err(product(
                "a snapshot folder under the node's `suspend/` while the run is parked",
                "none (the run was not suspended)",
            ));
        }
        for f in &folders {
            std::fs::remove_dir_all(f).map_err(|e| {
                Fail::new(
                    Class::Env,
                    want,
                    format!("could not remove {}: {e}", f.display()),
                )
            })?;
        }
        Ok(())
    }

    /// Damages the data of the app that was pressed last, as a failing disk would.
    pub(super) fn damage_app_data(&mut self, _d: &DamageAppData) -> Result<(), Fail> {
        let want = "the newest file under the node's `data-sets/` is damaged";
        let fail = |found: String| Fail::new(Class::Env, want, found);
        let state = self.vamd.state_dir();
        let dir = state
            .map(|s| s.join("drive9").join("data-sets"))
            .ok_or_else(|| fail("this node has no state folder of its own".into()))?;
        let history = newest_history(&dir).ok_or_else(|| {
            product(
                "the app's history file under the node's `data-sets/`",
                "none (the app's data was never saved there)",
            )
        })?;
        flip_first_block(&history)
            .map_err(|e| fail(format!("could not write {}: {e}", history.display())))
    }

    /// Waits (up to 90 s, the keep-warm sweep runs once a minute) until a snapshot folder under
    /// the node's `suspend/` is sealed: the parked run was suspended.
    pub(super) fn wait_suspended(&mut self, _w: &WaitSuspended) -> Result<(), Fail> {
        let want = "a sealed snapshot folder under the node's `suspend/`";
        let dir = self.suspend_dir(want)?;
        let mut seen = 0usize;
        let baseline = self.suspend_baseline.clone();
        let r = self.wait_for(SUSPEND_WAIT, None, |_| {
            let folders = folders_since(&dir, &baseline);
            seen = folders.len();
            Ok(if folders.iter().any(|f| sealed(f)) {
                Probe::Met
            } else {
                Probe::Pending
            })
        });
        match r {
            Ok(()) => Ok(()),
            Err(super::WaitEnd::Fail(f)) => Err(f),
            Err(_) => {
                // What the node said about the park, so a miss can be read from the brief.
                let said: Vec<String> = self
                    .vamd
                    .log_tail(20_000)
                    .lines()
                    .filter(|l| {
                        l.contains("[suspend]")
                            || l.contains("keep-warm")
                            || l.contains("[vamd] suspend")
                            || l.contains("[vamd] parked")
                    })
                    .map(str::to_string)
                    .collect();
                let found = if seen == 0 {
                    "none (the run was not suspended)".to_string()
                } else {
                    format!("{seen} folder(s), none sealed")
                };
                Err(product(
                    want,
                    format!(
                        "{found}; the node logged about the park:\n{}",
                        said.join("\n")
                    ),
                ))
            }
        }
    }

    /// Waits (up to 90 s) until the node's warm pool holds a VM: `<state>/drive9/warm-pool.json`
    /// names one. A node that never fills its pool (the switch is off, or no golden snapshot) is
    /// `product`.
    pub(super) fn wait_pool(&mut self, _w: &WaitPool) -> Result<(), Fail> {
        let want = "a pooled VM in the node's warm pool";
        let file = self
            .vamd
            .state_dir()
            .map(|s| s.join("drive9").join("warm-pool.json"))
            .ok_or_else(|| {
                Fail::new(Class::Env, want, "this node has no state folder of its own")
            })?;
        let r = self.wait_for(POOL_WAIT, None, |_| {
            Ok(if pool_names_a_vm(&file) {
                Probe::Met
            } else {
                Probe::Pending
            })
        });
        match r {
            Ok(()) => Ok(()),
            Err(super::WaitEnd::Fail(f)) => Err(f),
            Err(_) => {
                let said: Vec<String> = self
                    .vamd
                    .log_tail(20_000)
                    .lines()
                    .filter(|l| l.contains("[pool]"))
                    .map(str::to_string)
                    .collect();
                Err(product(
                    want,
                    format!(
                        "{} names none; the node logged about the pool:\n{}",
                        file.display(),
                        said.join("\n")
                    ),
                ))
            }
        }
    }

    /// Checks the node's `suspend/` holds no folder, waiting up to 20 s: the drop runs in the
    /// same call that ends the run, but a store sweep may also be the one that removes it.
    pub(super) fn suspend_dir_empty(&mut self, _c: &SuspendDirEmpty) -> Result<(), Fail> {
        let dir = self.suspend_dir("the node's `suspend/` holds no folder")?;
        let budget = self.cfg.step_budget.min(Duration::from_secs(20));
        let mut seen: Vec<PathBuf> = Vec::new();
        let baseline = self.suspend_baseline.clone();
        let r = self.wait_for(budget, None, |_| {
            seen = folders_since(&dir, &baseline);
            Ok(if seen.is_empty() {
                Probe::Met
            } else {
                Probe::Pending
            })
        });
        match r {
            Ok(()) => Ok(()),
            Err(super::WaitEnd::Fail(f)) => Err(f),
            Err(_) => Err(product(
                "the node's `suspend/` holds no folder",
                format!("{} folder(s) left", seen.len()),
            )),
        }
    }

    /// Reads the broker's ledger through the broker binary: `(tool, title, count)` rows.
    fn read_ledger(&self, piece: &str) -> Result<Vec<(String, String, u64)>, Fail> {
        let want = format!("the ledger of `{piece}` is read");
        let dir = self
            .ctx
            .trig
            .brokers
            .iter()
            .find(|b| b.id == piece)
            .map(|b| b.dir.clone())
            .ok_or_else(|| {
                Fail::new(
                    Class::Scenario,
                    format!("a `{piece}` broker piece in `given`"),
                    "none",
                )
            })?;
        let bin = std::env::var("VAM_E2E_TEST_BROKER")
            .ok()
            .filter(|b| !b.is_empty())
            .ok_or_else(|| Fail::new(Class::Env, &want, "VAM_E2E_TEST_BROKER is not set"))?;
        let out = std::process::Command::new(&bin)
            .args(["ledger", "--state-dir"])
            .arg(&dir)
            .output()
            .map_err(|e| Fail::new(Class::Env, &want, format!("{bin}: {e}")))?;
        if !out.status.success() {
            return Err(Fail::new(
                Class::Env,
                want,
                String::from_utf8_lossy(&out.stderr).into_owned(),
            ));
        }
        Ok(String::from_utf8_lossy(&out.stdout)
            .lines()
            .filter_map(|l| serde_json::from_str::<serde_json::Value>(l).ok())
            .map(|v| {
                (
                    v["tool"].as_str().unwrap_or_default().to_string(),
                    v["title"].as_str().unwrap_or_default().to_string(),
                    v["count"].as_u64().unwrap_or(0),
                )
            })
            .collect())
    }

    /// Every ledger line of every broker piece of the scenario, `(tool, title, count)`; a
    /// broker without a ledger is skipped.
    pub(crate) fn world_ledger(&self) -> Vec<(String, String, u64)> {
        let ids: Vec<String> = self.ctx.trig.brokers.iter().map(|b| b.id.clone()).collect();
        ids.iter()
            .filter_map(|id| self.read_ledger(id).ok())
            .flatten()
            .collect()
    }

    /// `expect: { ledger }`: waits (within the step budget) for the count to be exactly `count`.
    pub(super) fn expect_ledger(&mut self, x: &LedgerExpect) -> Result<(), Fail> {
        let budget = self.cfg.step_budget.min(Duration::from_secs(20));
        let mut seen = 0u64;
        let r = self.wait_for(budget, None, |e| {
            let rows = e.read_ledger(&x.piece)?;
            seen = rows
                .iter()
                .filter(|(t, title, _)| {
                    *t == x.tool && x.title.as_deref().is_none_or(|w| w == title)
                })
                .map(|(_, _, c)| *c)
                .sum();
            Ok(if seen == x.count {
                Probe::Met
            } else {
                Probe::Pending
            })
        });
        match r {
            Ok(()) => Ok(()),
            Err(super::WaitEnd::Fail(f)) => Err(f),
            Err(_) => Err(product(
                format!(
                    "the broker's ledger holds {} `{}` line(s){}",
                    x.count,
                    x.tool,
                    x.title
                        .as_ref()
                        .map(|t| format!(" titled `{t}`"))
                        .unwrap_or_default()
                ),
                format!("{seen} line(s)"),
            )),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_pid_file_of_a_live_process_is_found_and_a_stale_one_is_not() {
        let me = std::process::id();
        let start = started_at(me).expect("this process has a start time");
        let dir = std::env::temp_dir().join(format!("effects-pid-{me}"));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("vm-a")).unwrap();
        std::fs::create_dir_all(dir.join("vm-b")).unwrap();
        std::fs::write(dir.join("vm-a/pid"), format!("{me} {start}\n")).unwrap();
        // The same pid with another start time is a reused pid, not the guest.
        std::fs::write(dir.join("vm-b/pid"), format!("{me} {}\n", start + 1)).unwrap();
        let mut found = Vec::new();
        live_guests(&dir, &mut found, 0);
        assert_eq!(found, vec![me]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_vmm_of_the_session_is_found_else_every_firecracker() {
        let dir = std::env::temp_dir().join(format!("effects-vmm-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        for (pid, comm, cmd) in [
            ("101", "firecracker", "firecracker\0--id\0sess-a\0"),
            ("102", "firecracker", "firecracker\0--id\0sess-b\0"),
            ("103", "bash", "bash\0sess-a\0"),
        ] {
            std::fs::create_dir_all(dir.join(pid)).unwrap();
            std::fs::write(dir.join(pid).join("comm"), format!("{comm}\n")).unwrap();
            std::fs::write(dir.join(pid).join("cmdline"), cmd).unwrap();
        }
        assert_eq!(vmm_pids(&dir, "sess-b"), vec![102]);
        assert_eq!(vmm_pids(&dir, "other"), vec![101, 102]);
        assert!(vmm_pids(&dir.join("none"), "x").is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn damage_goes_to_the_history_written_last() {
        let step: crate::scenario::Step = serde_yaml::from_str("damage-app-data: {}").unwrap();
        assert!(matches!(step, crate::scenario::Step::DamageAppData(_)));
        let dir = std::env::temp_dir().join(format!("effects-data-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("work")).unwrap();
        assert_eq!(newest_history(&dir), None);
        let long_ago = std::time::SystemTime::now() - Duration::from_secs(60);
        for name in ["old.db", "new.db", "new.db.lock"] {
            std::fs::write(dir.join(name), vec![1; 5000]).unwrap();
        }
        let old = std::fs::File::options()
            .write(true)
            .open(dir.join("old.db"))
            .unwrap();
        old.set_modified(long_ago).unwrap();
        let newest = newest_history(&dir).unwrap();
        assert_eq!(newest, dir.join("new.db"));
        flip_first_block(&newest).unwrap();
        let bytes = std::fs::read(&newest).unwrap();
        assert_eq!((bytes[0], bytes[4095], bytes[4096]), (254, 254, 1));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_snapshot_steps_parse_and_only_folders_count() {
        let s: crate::scenario::Step = serde_yaml::from_str("remove-snapshot: {}").unwrap();
        assert!(matches!(s, crate::scenario::Step::RemoveSnapshot(_)));
        let s: crate::scenario::Step = serde_yaml::from_str("suspend-dir-empty: {}").unwrap();
        assert!(matches!(s, crate::scenario::Step::SuspendDirEmpty(_)));
        let s: crate::scenario::Step = serde_yaml::from_str("wait-suspended: {}").unwrap();
        assert!(matches!(s, crate::scenario::Step::WaitSuspended(_)));
        assert!(
            serde_yaml::from_str::<crate::scenario::Step>("remove-snapshot: { x: 1 }").is_err()
        );
        let s: crate::scenario::Step = serde_yaml::from_str("wait-pool: {}").unwrap();
        assert!(matches!(s, crate::scenario::Step::WaitPool(_)));
        let state = std::env::temp_dir().join(format!("effects-pool-{}.json", std::process::id()));
        assert!(!pool_names_a_vm(&state));
        std::fs::write(&state, b"[]").unwrap();
        assert!(!pool_names_a_vm(&state));
        std::fs::write(&state, br#"[{"session_id":"sess-run-pool-a"}]"#).unwrap();
        assert!(pool_names_a_vm(&state));
        let _ = std::fs::remove_file(&state);

        let dir = std::env::temp_dir().join(format!("effects-suspend-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        assert!(snapshot_folders(&dir).is_empty());
        std::fs::create_dir_all(dir.join("abc")).unwrap();
        std::fs::write(dir.join("stray-file"), b"x").unwrap();
        assert_eq!(snapshot_folders(&dir), vec![dir.join("abc")]);
        // A folder an earlier scenario left is not this scenario's.
        let baseline = snapshot_folders(&dir);
        assert!(folders_since(&dir, &baseline).is_empty());
        std::fs::create_dir_all(dir.join("def")).unwrap();
        assert_eq!(folders_since(&dir, &baseline), vec![dir.join("def")]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_step_and_the_expectation_parse() {
        let s: crate::scenario::Step = serde_yaml::from_str("kill-guest: {}").unwrap();
        assert!(matches!(s, crate::scenario::Step::KillGuest(_)));
        let s: crate::scenario::Step = serde_yaml::from_str(
            "expect: { ledger: { piece: effects-test-broker, tool: echo_create_ticket, count: 1 } }",
        )
        .unwrap();
        match s {
            crate::scenario::Step::Expect(e) => {
                assert_eq!(e.families(), 1);
                assert_eq!(e.ledger.unwrap().count, 1);
            }
            _ => panic!("not an expect"),
        }
    }
}
