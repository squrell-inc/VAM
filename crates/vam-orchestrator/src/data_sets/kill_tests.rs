//! Kills a real process while it saves presses, and while it ends a session, and checks that
//! nothing is lost and nothing is saved twice (DS-R225, DS-R230). The move has its own kill test,
//! `tests/data_move_kill.rs`.
//!
//! A round copies a prepared node and starts this test binary again as the child. The parent kills
//! it after a random wait and then does what the next vamd does. `VAM_KILL_SEED` repeats a run with
//! the same waits, `VAM_KILL_ROUNDS` sets the number of kills. A kill is not a power cut: the
//! operating system still writes what it holds.

use std::collections::BTreeMap;
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use super::test_node::Node;
use super::tests::files;
use crate::session_end::Disposition;

const S: &str = "sess-kill";
const RUN: &str = "urn:vam:run:local.vam.dev/acme/run-kill";
const MODE: &str = "VAM_KILL_MODE";
const ROOT: &str = "VAM_KILL_ROOT";
const ROUNDS: usize = 40;
const THREADS: usize = 4;
const PRESSES: u32 = 5;
const DATA: &str = "apps/bills/data";

/// 600 kB that belong to press `n`, different in every block.
fn big(n: u32) -> Vec<u8> {
    let block = |i: u32| {
        let mut block = format!("{n} {i} ").into_bytes();
        block.resize(4096, n as u8);
        block
    };
    (0..150).flat_map(block).collect()
}

fn write_data(node: &Node, n: u32) {
    node.write(S, &format!("{DATA}/n"), n.to_string().as_bytes());
    node.write(S, &format!("{DATA}/big"), &big(n));
}

fn say(line: &str) {
    let mut out = std::io::stdout().lock();
    writeln!(out, "@{line}").unwrap();
    out.flush().unwrap();
}

/// Not a test of its own: what the killed process runs. Without its settings it does nothing.
#[tokio::test]
async fn killed_child() {
    let Ok(mode) = std::env::var(MODE) else {
        return;
    };
    let node = Node::open(Path::new(&std::env::var(ROOT).unwrap()));
    let page = node.store.data_sets_in_space(super::tests::SPACE).unwrap()[0]
        .id
        .clone();
    say("ready");
    if mode == "end" {
        node.end(S, Disposition::Live);
    } else {
        let run = (mode == "press in a run").then_some(RUN);
        for n in 1..=PRESSES {
            write_data(&node, n);
            say(&format!("pressed {n}"));
            node.press(S, run, &page, &format!("call-{n}")).await;
            let outcome = node.outcome(S).unwrap();
            assert!(outcome.durable(), "{outcome:?}");
            say(&format!("saved {n}"));
        }
    }
    say("done");
}

/// Runs a child, kills it `after` it was ready, and answers the lines it said.
fn run(root: &Path, mode: &str, after: Option<Duration>) -> Vec<String> {
    let mut child = Command::new(std::env::current_exe().unwrap())
        .args(["data_sets::kill_tests::killed_child", "--exact"])
        .args(["--nocapture", "--test-threads=1"])
        .env(MODE, mode)
        .env(ROOT, root)
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let mut lines = BufReader::new(child.stdout.take().unwrap())
        .lines()
        .filter_map(|line| Some(line.unwrap().split_once('@')?.1.to_string()));
    let mut said: Vec<String> = lines.by_ref().take(1).collect();
    if let Some(after) = after {
        std::thread::sleep(after);
        let _ = child.kill();
    }
    said.extend(lines);
    child.wait().unwrap();
    said
}

fn copy_tree(from: &Path, to: &Path) {
    let done = Command::new("cp").arg("-a").args([from, to]).status();
    assert!(done.unwrap().success());
}

/// The newest `<word> <n>` a child said.
fn newest_said(said: &[String], word: &str) -> u32 {
    let numbers = said.iter().filter_map(|l| l.strip_prefix(word));
    numbers
        .map(|n| n.trim().parse().unwrap())
        .max()
        .unwrap_or(0)
}

/// The number of the press or edit each version holds, oldest first; a version with files of two
/// of them fails.
fn contents(node: &Node, page: &str, what: &str) -> Vec<u32> {
    let mut history = node.history(page);
    let mut numbers: Vec<u64> = history
        .versions()
        .unwrap()
        .iter()
        .map(|v| v.number)
        .collect();
    numbers.reverse();
    let read = |number: u64| {
        let mut file = |path: &str| history.read_file(number, path, u64::MAX).unwrap().unwrap();
        let n: u32 = String::from_utf8(file("n")).unwrap().parse().unwrap();
        assert!(file("big") == big(n), "{what}: version {number} is mixed");
        n
    };
    numbers.into_iter().map(read).collect()
}

fn check_presses(node: &Node, page: &str, said: &[String], what: &str) {
    let saved = newest_said(said, "saved");
    let pressed = newest_said(said, "pressed");
    let held = contents(node, page, what);
    let newest = *held.last().unwrap();
    assert!(
        (saved..=pressed).contains(&newest),
        "{what}: {held:?} after {said:?}"
    );
    assert_eq!(held, (0..=newest).collect::<Vec<_>>(), "{what}: {said:?}");
}

/// Kills `rounds` children at random moments; `check` gets the node after the next vamd has
/// settled the session.
fn kill_many(
    mode: &'static str,
    prepare: impl Fn(&Node),
    check: impl Fn(&Node, &[String], &str) + Sync,
) {
    let number = |name: &str| std::env::var(name).ok().and_then(|n| n.parse().ok());
    let seed: u64 = number("VAM_KILL_SEED").unwrap_or_else(|| super::now_ms() as u64 | 1);
    let rounds = number("VAM_KILL_ROUNDS").map_or(ROUNDS, |n: u64| n as usize);
    println!("VAM_KILL_SEED={seed}");
    let dir = tempfile::tempdir().unwrap();
    let start = dir.path().join("node");
    std::fs::create_dir(&start).unwrap();
    let node = Node::open(&start);
    let page = node.publish("bills", Some("data"));
    let (first, zero) = (format!("{DATA}/big"), format!("{DATA}/n"));
    node.set_head(&files(&[
        (first.as_str(), &big(0)),
        (zero.as_str(), b"0"),
        ("notes.md", b"old"),
    ]));
    node.start(S, (mode != "press in an app").then_some(RUN));
    prepare(&node);
    assert_eq!(contents(&node, &page, "before"), [0]);
    drop(node);

    let whole = |n: usize| {
        let root = dir.path().join(format!("whole-{n}"));
        copy_tree(&start, &root);
        let started = Instant::now();
        let said = run(&root, mode, None);
        assert_eq!(said.last().map(String::as_str), Some("done"), "{said:?}");
        started.elapsed()
    };
    let whole = std::thread::scope(|s| {
        let runs: Vec<_> = (0..THREADS).map(|n| s.spawn(move || whole(n))).collect();
        runs.into_iter().map(|r| r.join().unwrap()).max().unwrap()
    });
    println!("{mode}: a whole child takes {whole:?}");

    let ends = std::sync::Mutex::new(BTreeMap::<String, usize>::new());
    let one = |n: usize| {
        let mut waits = seed.wrapping_mul(0x9e37_79b9_7f4a_7c15) ^ (n as u64 + 1);
        waits ^= waits >> 29;
        waits = waits.wrapping_mul(0xbf58_476d_1ce4_e5b9);
        let after = Duration::from_micros((waits >> 8) % whole.as_micros() as u64);
        let root: PathBuf = dir.path().join(format!("round-{n}"));
        copy_tree(&start, &root);
        let said = run(&root, mode, Some(after));
        let at = said.last().cloned().unwrap_or_default();
        *ends.lock().unwrap().entry(at.clone()).or_default() += 1;
        let what = format!("{mode}, seed {seed}, round {n}, killed after {after:?} at '{at}'");
        let node = Node::open(&root);
        settle_as_the_next_vamd(&node, n.is_multiple_of(2));
        check(&node, &said, &what);
        // The next session starts with exactly the newest version.
        node.start("sess-next", Some("run-next"));
        let number = node.read("sess-next", &format!("{DATA}/n")).unwrap();
        let newest = contents(&node, &page, &what).pop().unwrap();
        assert_eq!(number, newest.to_string().into_bytes(), "{what}");
        assert!(!node.head().iter().any(|p| p.starts_with(DATA)), "{what}");
        drop(node);
        std::fs::remove_dir_all(root).unwrap();
    };
    std::thread::scope(|s| {
        for thread in 0..THREADS {
            let one = &one;
            s.spawn(move || (thread..rounds).step_by(THREADS).for_each(one));
        }
    });
    println!(
        "{mode}: last words before the kill: {:?}",
        ends.lock().unwrap()
    );
}

/// What a started vamd does with the session: it settles the tree if the session still holds the
/// workspace, as `reconcile` finds it.
fn settle_as_the_next_vamd(node: &Node, run_had_ended: bool) {
    let space = super::tests::SPACE;
    if run_had_ended {
        let conn = node.store.connection.lock().unwrap();
        conn.execute("UPDATE runs SET state = 'SUCCEEDED'", [])
            .unwrap();
    }
    let holder = vam_storage::read_workspace_lock_holder(&node.layout, space).unwrap();
    if holder.as_deref() == Some(S) && node.wm.layout().session_dir(S).exists() {
        let trees = [crate::reconcile::DeadTree {
            session_id: S.to_string(),
            workspace_id: space.to_string(),
            vmm_pid: None,
            vmm_start_time: None,
        }];
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let settled = crate::session_end::settle_dead_trees(&node.lab.store, &node.wm, &trees);
        assert_eq!(runtime.block_on(settled), 1);
    } else {
        vam_storage::release_workspace_lock(&node.layout, space, Some(S)).unwrap();
    }
    node.close(S);
}

/// The page of the only app.
fn page(node: &Node) -> String {
    let sets = node.store.data_sets_in_space(super::tests::SPACE).unwrap();
    sets[0].id.clone()
}

#[test]
fn a_killed_save_of_a_press_is_whole_or_not_there() {
    for mode in ["press in an app", "press in a run"] {
        kill_many(
            mode,
            |_| {},
            |node, said, what| check_presses(node, &page(node), said, what),
        );
    }
}

#[test]
fn a_killed_end_adds_its_version_once() {
    let edited = |node: &Node| {
        write_data(node, 1);
        node.write(S, "notes.md", b"new");
        node.turn(S, RUN, 1);
    };
    kill_many("end", edited, |node, said, what| {
        assert_eq!(contents(node, &page(node), what), [0, 1], "{said:?}");
        assert_eq!(node.saved_file("notes.md"), b"new", "{what}");
    });
}
