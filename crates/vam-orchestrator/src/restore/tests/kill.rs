//! A restore that is killed at any moment leaves nothing or everything (DS-R714). The killed
//! process is this test program again, with a real SIGKILL.
//!
//! This does not prove anything about a power cut: after a kill, the operating system still writes
//! what it was given.

use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use super::super::hold_for_vamd;
use super::super::test_lab::NewMachine;
use super::*;

const CHILD: &str = "VAM_TEST_RESTORE_CHILD";
/// The largest file, in bytes, that the child can write.
const LIMIT: &str = "VAM_TEST_RESTORE_LIMIT";

/// Not a test of its own: what the killed process runs. Without its settings it does nothing.
#[test]
fn the_child() {
    let Ok(settings) = std::env::var(CHILD) else {
        return;
    };
    let parts: Vec<&str> = settings.split('\n').collect();
    let [root, port, key, step, nth] = parts[..] else {
        panic!("wrong settings");
    };
    if let Ok(limit) = std::env::var(LIMIT) {
        let limit: libc::rlim_t = limit.parse().unwrap();
        let limit = libc::rlimit {
            rlim_cur: limit,
            rlim_max: limit,
        };
        // SAFETY: plain numbers, and `limit` outlives the call.
        unsafe {
            libc::signal(libc::SIGXFSZ, libc::SIG_IGN);
            libc::setrlimit(libc::RLIMIT_FSIZE, &limit);
        }
    }
    let machine = NewMachine::at(Path::new(root), port.parse().unwrap(), key);
    let (step, nth) = (step.to_string(), nth.parse::<usize>().unwrap());
    let count = AtomicUsize::new(0);
    machine.run(
        |command| {
            command.watch = Arc::new(move |now| {
                let here = format!("{now:?}") == step;
                if here && count.fetch_add(1, Ordering::SeqCst) + 1 == nth {
                    // SAFETY: plain numbers. It never returns.
                    unsafe { libc::kill(libc::getpid(), libc::SIGKILL) };
                }
            });
        },
        |_| None,
    );
}

/// Runs the child. It kills itself at the `nth` time of `step`, or is killed after `after`.
/// Answers whether it was killed.
fn child(machine: &NewMachine, step: &str, nth: usize, after: Option<Duration>) -> bool {
    let mut child = command(machine, step, nth).spawn().unwrap();
    if let Some(after) = after {
        std::thread::sleep(after);
        let _ = child.kill();
    }
    !child.wait().unwrap().success()
}

/// A child whose files can't grow beyond `limit` bytes. It ends by itself.
pub(super) fn limited_child(machine: &NewMachine, limit: u64) {
    let mut command = command(machine, "never", 1);
    command.env(LIMIT, limit.to_string()).status().unwrap();
}

fn command(machine: &NewMachine, step: &str, nth: usize) -> Command {
    let key = crate::copies::test_lab::secret(&machine.key);
    let root = machine.root.display();
    let settings = format!("{root}\n{}\n{key}\n{step}\n{nth}", machine.storage.port);
    let mut command = Command::new(std::env::current_exe().unwrap());
    command
        .args(["--exact", "restore::tests::kill::the_child"])
        .env(CHILD, settings)
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    command
}

/// After a kill: vamd starts only when everything is there, the storage has the whole old set, and
/// the command run again brings everything back.
type Objects = std::collections::BTreeMap<String, vam_e2e::object_storage::Object>;

fn check(old: &CopiesLab, before: &Objects, machine: NewMachine, pages: &[String; 2], what: &str) {
    let of_old = |all: Objects| {
        let inside = set_path(old);
        let kept = |name: &String| name.starts_with(&inside) && !name.ends_with("taken-over");
        let all = all.into_iter().filter(|(name, _)| kept(name));
        all.map(|(name, object)| (name, (object.bytes, object.list_id)))
            .collect::<std::collections::BTreeMap<_, _>>()
    };
    let there = of_old(before.clone());
    assert_eq!(of_old(old.objects()), there, "{what}");
    let db = machine.root.join("vam.db");
    let root = machine.root.join("drive9");
    let switched = std::fs::exists(&db).unwrap()
        && machine.machine().read_database(|conn| {
            conn.query_row("SELECT count(*) FROM node_restores", [], |r| {
                r.get::<_, i64>(0)
            })
        }) == Ok(Some(1));
    let marked = machine.machine().has_marker().unwrap();
    let starts = hold_for_vamd(&db, &root, true).map(drop);
    assert_eq!(starts.is_ok(), switched || !marked, "{what}: {starts:?}");
    if switched {
        // Without the command again: everything is there already.
        assert!(!machine.machine().has_marker().unwrap(), "{what}");
        assert!(!machine.machine().work_dir().exists(), "{what}");
    }
    let ran = machine.restore();
    let told = switched && ran.exit() == Exit::Refused;
    assert!(told || ran.exit() == Exit::Whole, "{what}: {}", ran.text());
    assert_eq!(of_old(old.objects()), there, "{what}");
    let new = machine.started();
    for page in pages {
        assert_eq!(new.data(page), old.data(page), "{what}");
        assert_eq!(new.versions(page), old.versions(page), "{what}");
    }
    assert_eq!(new.ask::<i64>("SELECT count(*) FROM api_keys"), 1, "{what}");
    new.good_round();
    for page in pages {
        new.assert_copied(page);
    }
}

/// The old machine's files on the storage as a start for one more case.
fn put_back(old: &CopiesLab, objects: &Objects) {
    for name in old.objects().keys() {
        old.storage.remove(name);
    }
    for (name, object) in objects {
        old.storage
            .place(name, &object.bytes, object.list_id.as_deref());
    }
}

#[test]
fn a_killed_restore_is_nothing_or_everything() {
    let mut cases: Vec<(String, usize, Option<Duration>)> = Vec::new();
    for step in Step::ALL {
        cases.push((format!("{step:?}"), 1, None));
    }
    cases.push(("AppBuilt".into(), 2, None));
    for nth in 2..=4 {
        cases.push(("Moved".into(), nth, None));
    }
    let random = std::env::var("VAM_KILL_ROUNDS").ok();
    let random = random.and_then(|n| n.parse().ok()).unwrap_or(24);
    for n in 0..random {
        let after = Duration::from_millis(20 + 400 * n / random);
        cases.push(("never".into(), 1, Some(after)));
    }
    let cases = Mutex::new(cases.into_iter());
    std::thread::scope(|scope| {
        for _ in 0..3 {
            scope.spawn(|| {
                let (old, pages) = old_machine();
                let objects = old.objects();
                loop {
                    let next = cases.lock().unwrap().next();
                    let Some((step, nth, after)) = next else {
                        break;
                    };
                    let machine = NewMachine::beside(&old);
                    let killed = child(&machine, &step, nth, after);
                    let what = format!("{step} {nth} {after:?}");
                    assert!(killed || after.is_some(), "{what}: never came there");
                    check(&old, &objects, machine, &pages, &what);
                    put_back(&old, &objects);
                }
            });
        }
    });
}

/// DS-R713: the files are on the disk before the rows that name them.
#[test]
fn the_order_is_files_sync_rows() {
    let (old, _) = old_machine();
    let machine = NewMachine::beside(&old);
    let steps = Arc::new(Mutex::new(Vec::new()));
    let seen = steps.clone();
    let place = machine.machine();
    let at = place.clone();
    machine
        .run(
            |command| {
                command.watch = Arc::new(move |step| {
                    let mut seen = seen.lock().unwrap();
                    if step == Step::Moved && seen.is_empty() {
                        panic!("nothing was built");
                    }
                    let restores = || {
                        at.read_database(|conn| {
                            let sql = "SELECT count(*) FROM node_restores";
                            conn.query_row(sql, [], |r| r.get::<_, i64>(0))
                        })
                    };
                    match step {
                        Step::FilesForced => assert!(!at.db.exists()),
                        Step::KeyForced => {
                            assert!(at.state_dir().join("secrets.key").exists());
                            assert_eq!(restores(), Ok(Some(0)));
                        }
                        Step::Switched => assert_eq!(restores(), Ok(Some(1))),
                        _ => {}
                    }
                    if seen.last() != Some(&step) {
                        seen.push(step);
                    }
                });
            },
            |_| None,
        )
        .whole();
    assert_eq!(*steps.lock().unwrap(), Step::ALL);
}
