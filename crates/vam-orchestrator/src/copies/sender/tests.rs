use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use vam_e2e::object_storage::Fault;

use super::super::round::Ended;
use super::super::test_lab::{CopiesLab, BUCKET};
use super::super::Code;
use super::*;
use crate::data_sets::removals::{Asker, RemovalKind};
use crate::page_data::Changer;

/// Waits for something that another thread does.
fn soon(what: &str, done: impl Fn() -> bool) {
    let began = std::time::Instant::now();
    while !done() {
        assert!(began.elapsed() < Duration::from_secs(20), "never: {what}");
        std::thread::sleep(Duration::from_millis(5));
    }
}

#[test]
fn rounds_follow_each_other_and_never_overlap() {
    let lab = CopiesLab::with_copies();
    let page = lab.app("bills", &[("a", b"1")]);
    let (inside, most) = (Arc::new(AtomicUsize::new(0)), Arc::new(AtomicUsize::new(0)));
    let (now, highest) = (inside.clone(), most.clone());
    lab.storage.before(move |_| {
        let at_once = now.fetch_add(1, Ordering::SeqCst) + 1;
        highest.fetch_max(at_once, Ordering::SeqCst);
        std::thread::sleep(Duration::from_millis(2));
        now.fetch_sub(1, Ordering::SeqCst);
        None
    });
    let every = Duration::from_millis(40);
    let running = lab.rt.spawn(run(lab.sender.clone(), Some(every)));
    for n in 0..15u8 {
        lab.save(&page, &[("a", &[n])]);
        // Another round at the same time waits for its turn.
        lab.round();
        std::thread::sleep(Duration::from_millis(20));
    }
    soon("everything is copied", || lab.numbers().nothing_waits());
    running.abort();
    assert_eq!(most.load(Ordering::SeqCst), 1, "requests at the same time");
    lab.assert_copied(&page);
}

#[test]
fn a_change_of_the_settings_starts_a_round_at_once() {
    let lab = CopiesLab::new();
    let page = lab.app("bills", &[("a", b"1")]);
    let every = Duration::from_secs(3600);
    // As if the first round after a start were long over.
    let sender = lab.sender.clone();
    let running = lab.rt.spawn(async move { rounds(&sender, every).await });
    std::thread::sleep(Duration::from_millis(50));
    assert!(lab.storage.log().is_empty(), "copies are off");
    lab.turn_on();
    soon("the first copy", || lab.numbers().nothing_waits());
    running.abort();
    lab.assert_copied(&page);
}

/// DS-R615: deletes are looked for again before each app.
#[test]
fn a_delete_during_a_long_first_copy_goes_next() {
    let lab = CopiesLab::with_copies();
    let first = lab.app("first", &[("a", b"copied")]);
    lab.good_round();
    let folder = lab.copy(&first).folder.unwrap();
    for n in 0..4 {
        lab.app(&format!("app{n}"), &[("a", b"1")]);
    }
    let (store, layout) = (lab.store.clone(), lab.layout.clone());
    let deleted = AtomicBool::new(false);
    let page = first.clone();
    lab.storage.clear_log();
    lab.storage.before(move |r| {
        // While the first new app is being sent.
        let piece = r.method == "PUT" && !r.key.ends_with("/list");
        if piece && !deleted.swap(true, Ordering::SeqCst) {
            let asker = Asker {
                user_id: "alice".into(),
                as_admin: false,
            };
            let changer = Changer::new(&store, &layout);
            changer.delete(&page, RemovalKind::App, &asker).unwrap();
        }
        None
    });
    lab.good_round();
    let log = lab.storage.log();
    let gone = log
        .iter()
        .position(|r| r.method == "DELETE" && r.key.contains(&folder));
    let gone = gone.expect("the app wasn't deleted in this round");
    let app_of = |key: &str| key.rsplit('/').nth(1).unwrap().to_string();
    let sent_before = log[..gone].iter().filter(|r| r.method == "PUT");
    let apps: std::collections::BTreeSet<String> = sent_before
        .filter(|r| !r.key.ends_with("/list"))
        .map(|r| app_of(&r.key))
        .collect();
    assert_eq!(apps.len(), 1, "more than one app went first");
    assert!(!lab.storage_holds("copied"));
}

/// DS-R606. The change comes at every request of a round in turn.
#[test]
fn nothing_goes_to_the_old_place_after_a_change() {
    for at in 0.. {
        let lab = CopiesLab::with_copies();
        for n in 0..2 {
            lab.app(&format!("app{n}"), &[("a", b"1")]);
        }
        let old = lab.current().path();
        lab.storage.clear_log();
        let (reached, go_on) = (Arc::new(AtomicBool::new(false)), Arc::new(Mutex::new(())));
        let hold = go_on.lock().unwrap();
        let (asked, seen, gate) = (AtomicUsize::new(0), reached.clone(), go_on.clone());
        lab.storage.before(move |_| {
            if asked.fetch_add(1, Ordering::SeqCst) == at {
                seen.store(true, Ordering::SeqCst);
                // The answer takes until the change is waiting for it.
                drop(gate.lock());
            }
            None
        });
        let over = std::thread::scope(|scope| {
            let round = scope.spawn(|| lab.round());
            soon("the request", || {
                reached.load(Ordering::SeqCst) || round.is_finished()
            });
            if round.is_finished() {
                return true;
            }
            let change = scope.spawn(|| {
                lab.put(|change| {
                    change.settings.storage.as_mut().unwrap().folder = "vam/elsewhere".into();
                });
                lab.storage.log().len()
            });
            std::thread::sleep(Duration::from_millis(20));
            assert!(!change.is_finished(), "it didn't wait for the request");
            drop(hold);
            let sent = change.join().unwrap();
            let ended = round.join().unwrap();
            // After its last request the round may be over before the change is written.
            let fine = matches!(ended, Ended::Changed | Ended::Done);
            assert!(fine, "{at}: {ended:?}");
            let later = lab.storage.log().split_off(sent);
            assert!(later.iter().all(|r| !r.key.starts_with(&old)), "{at}");
            false
        });
        if over {
            assert!(at > 10, "the round had only {at} requests");
            return;
        }
        let log_before = lab.storage.log().len();
        lab.good_round();
        for request in lab.storage.log().split_off(log_before) {
            let prefix = request.query.get("prefix").cloned().unwrap_or_default();
            assert!(!request.key.starts_with(&old) && !prefix.starts_with(&old));
        }
        assert!(lab.sets().len() == 2, "{BUCKET}");
    }
}

#[test]
fn waiting_grows_to_an_hour() {
    let minutes = |failed| wait_after(failed, EVERY).as_secs() / 60;
    let waits: Vec<u64> = (0..9).map(minutes).collect();
    assert_eq!(waits, [5, 5, 10, 20, 40, 60, 60, 60, 60]);
    assert_eq!(wait_after(u32::MAX, EVERY).as_secs(), 3600);
}

#[test]
fn one_upload_that_always_fails_holds_up_nobody() {
    let lab = CopiesLab::with_copies();
    let good = lab.app("good", &[("a", b"1")]);
    let bad = lab.app("bad", &[("a", b"1")]);
    let last = lab.app("last", &[("a", b"1")]);
    lab.good_round();
    let folder = lab.copy(&bad).folder.unwrap();
    for page in [&good, &bad, &last] {
        lab.save(page, &[("a", b"2")]);
    }
    let its_own = folder.clone();
    lab.storage.before(move |r| {
        let piece = r.method == "PUT" && r.key.contains(&its_own) && !r.key.ends_with("/list");
        piece.then(|| Fault::Answer(400, "EntityTooLarge".into()))
    });
    for _ in 0..3 {
        assert!(matches!(lab.round(), Ended::Done));
        lab.assert_copied(&good);
        lab.assert_copied(&last);
        assert_eq!(lab.copy(&bad).problem, Some(Code::StorageError));
        lab.save(&good, &[("a", b"3")]);
    }
    let view = lab.view();
    assert_eq!(view["state"], "working");
    let problems = view["problems"].as_array().unwrap();
    assert_eq!(problems.len(), 1);
    assert_eq!(problems[0]["pageId"], bad.as_str());
    assert_eq!(problems[0]["versionsNotCopied"], 1);

    // When a small file fails too it is the storage, and the round ends there.
    lab.storage.before(|r| {
        let piece = r.method == "PUT" && !r.key.ends_with("/list");
        piece.then(|| Fault::Answer(507, "InsufficientStorage".into()))
    });
    lab.storage.clear_log();
    assert!(matches!(lab.round(), Ended::Failed(_)));
    let puts = lab
        .storage
        .log()
        .iter()
        .filter(|r| r.method == "PUT")
        .count();
    assert_eq!(puts, 2, "one piece and one small file");
    assert_eq!(lab.view()["state"], "failing");
    assert_eq!(
        lab.view()["lastError"]["storageCode"],
        "InsufficientStorage"
    );
    lab.storage.no_hook();
    lab.good_round();
    lab.assert_copied(&bad);
}

/// DS-R642.
#[test]
fn the_fallback_store_sends_and_deletes_nothing() {
    let lab = CopiesLab::with_copies();
    let page = lab.app("bills", &[("a", b"1")]);
    lab.good_round();
    let before = lab.objects();
    lab.save(&page, &[("a", b"2")]);
    lab.delete(&page, RemovalKind::Data);
    lab.store.set_degraded();
    lab.storage.clear_log();
    assert!(matches!(lab.round(), Ended::Idle));
    // It ends at once instead of running until vamd stops.
    lab.rt.block_on(run(lab.sender.clone(), None));
    assert!(lab.storage.log().is_empty());
    assert_eq!(lab.objects(), before);
}
