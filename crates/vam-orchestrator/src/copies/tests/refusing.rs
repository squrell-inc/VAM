//! What VAM never replaces: a list it didn't write, a copy that is newer or whole while the data
//! here isn't, and people and apps that are lost here (DS-R631 to R634, R639, R645).

use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex};

use vam_e2e::copies_read;
use vam_e2e::object_storage::{Fault, Request};

use super::super::round::Ended;
use super::super::test_lab::{CopiesLab, BUCKET, FOLDER};
use super::super::watching::note_seen;
use super::super::Code;
use super::{bytes, problem, ran, three_apps};
use crate::data_sets::removals::RemovalKind::{App, Data};

fn seen(lab: &CopiesLab) {
    note_seen(&lab.store, &lab.layout).unwrap();
}

fn list_of(lab: &CopiesLab, page: &str) -> String {
    let folder = lab.copy(page).folder.unwrap();
    format!("{}/{folder}/list", CopiesLab::path(&lab.current()))
}

// ---- another machine wrote it ------------------------------------------------------------------

#[test]
fn a_machine_set_back_to_yesterday_overwrites_nothing() {
    let (lab, [bills, trips, _]) = three_apps();
    let yesterday = lab.clone_machine();
    lab.save(&bills, &[("a.db", b"today")]);
    lab.add_user("bob");
    lab.good_round();
    let before = bytes(&lab);
    // The old disk, with new work on it.
    yesterday.save(&bills, &[("a.db", b"on the old disk")]);
    yesterday.add_user("carol");
    let new = yesterday.app("new", &[("n", b"n")]);
    for _ in 0..3 {
        yesterday.round();
        yesterday.a_day_passes();
    }
    assert_eq!(bytes(&lab), before);
    assert_eq!(problem(&yesterday, &bills), Some(Code::ListChanged));
    assert!(yesterday.current().problem == Some(Code::ListChanged));
    assert!(!yesterday.numbers().nothing_waits());
    assert_eq!(yesterday.copy(&new).confirmed, None);

    // A person's delete there doesn't take away what the other machine sent, either.
    yesterday.delete(&bills, Data);
    yesterday.delete(&trips, App);
    yesterday.round();
    assert!(lab.objects().contains_key(&list_of(&lab, &bills)));
    lab.assert_copied(&bills);
}

/// Machine and clone take turns with their requests, in many different orders (DS-R631).
#[test]
fn two_clones_never_destroy_a_copy() {
    /// Whose turn it is: the first `.0` requests of machine 0, then `.1` of machine 1, then the
    /// rest of 0, then the rest of 1.
    struct Turns {
        asked: [usize; 2],
        over: [bool; 2],
    }
    let allowed = |t: &Turns, who: usize, cut: (usize, usize)| match who {
        0 => t.asked[0] < cut.0 || t.asked[1] >= cut.1 || t.over[1],
        _ => (t.asked[0] >= cut.0 || t.over[0]) && (t.asked[1] < cut.1 || t.over[0]),
    };
    let mut won = [0; 2];
    for first in (0..36).step_by(5) {
        for second in [1, 6, 12, 18, 25, 60] {
            let lab = CopiesLab::with_copies();
            let page = lab.app("bills", &[("a", b"at first")]);
            let quiet = lab.app("trips", &[("t", b"quiet")]);
            lab.good_round();
            let clone = lab.clone_machine();
            clone.put(|change| {
                let storage = change.settings.storage.as_mut().unwrap();
                storage.access_key_id = "CLONE".into();
            });
            clone.storage.clear_log();
            for (who, node) in [&lab, &clone].into_iter().enumerate() {
                node.save(&page, &[("a", format!("work of {who}").as_bytes())]);
                node.save(&page, &[("a", format!("more of {who}").as_bytes())]);
                node.add_user(["bob", "carol"][who]);
            }
            let turns = Arc::new((
                Mutex::new(Turns {
                    asked: [0; 2],
                    over: [false; 2],
                }),
                Condvar::new(),
            ));
            let gate = turns.clone();
            let cut = (first, second);
            lab.storage.before(move |r: &Request| {
                let named = &r.query["X-Amz-Credential"];
                let who = usize::from(named.starts_with("CLONE"));
                let (lock, changed) = &*gate;
                let mut now = lock.lock().unwrap();
                while !allowed(&now, who, cut) {
                    now = changed.wait(now).unwrap();
                }
                now.asked[who] += 1;
                changed.notify_all();
                None
            });
            std::thread::scope(|scope| {
                for (who, node) in [&lab, &clone].into_iter().enumerate() {
                    let turns = turns.clone();
                    scope.spawn(move || {
                        let ended = node.round();
                        assert!(matches!(ended, Ended::Done), "{ended:?}");
                        turns.0.lock().unwrap().over[who] = true;
                        turns.1.notify_all();
                    });
                }
            });
            lab.storage.no_hook();
            for at in 0..3 {
                // Everything on the storage opens, and the app is one of the two machines' work.
                let there = lab.open();
                let app = there.apps[&page].newest()["a"].clone();
                let text = String::from_utf8(app).unwrap();
                let who = usize::from(text.ends_with('1'));
                assert!(text.contains(" of "), "{cut:?}, round {at}: {text}");
                assert_eq!(there.apps[&quiet].newest()["t"], b"quiet");
                won[who] += usize::from(at == 2);
                for node in [&lab, &clone] {
                    if at == 1 {
                        node.a_day_passes();
                    }
                    node.round();
                }
            }
            // The one that didn't win says so.
            let loser = [&lab, &clone].into_iter();
            let changed = loser.filter(|node| problem(node, &page) == Some(Code::ListChanged));
            assert_eq!(changed.count(), 1, "{cut:?}");
        }
    }
    assert!(won[0] > 0 && won[1] > 0, "{won:?}");
}

/// The request for a list is stored long after VAM gave it up (DS-R631).
#[test]
fn a_list_request_that_arrives_late_is_refused() {
    let lab = CopiesLab::with_copies();
    let page = lab.app("bills", &[("a", b"1")]);
    lab.good_round();
    lab.save(&page, &[("a", b"2")]);
    lab.storage.before(|r| {
        let list = r.method == "PUT" && r.key.ends_with("/list");
        list.then_some(Fault::Late)
    });
    lab.add_user("bob");
    lab.round();
    lab.storage.no_hook();
    lab.round();
    lab.save(&page, &[("a", b"3")]);
    lab.good_round();
    let before = bytes(&lab);
    assert_eq!(lab.storage.late(), 0, "the storage took an old list");
    assert_eq!(bytes(&lab), before);
    lab.good_round();
    lab.assert_copied(&page);
}

/// Only a clear "there is no such file" counts as no list (DS-R631).
#[test]
fn a_refused_look_is_not_a_missing_list() {
    let (lab, [bills, ..]) = three_apps();
    let before = bytes(&lab);
    lab.save(&bills, &[("a.db", b"3")]);
    for status in [400, 403, 500, 503] {
        lab.storage.before(move |r| {
            let look = r.method == "HEAD" && r.key.ends_with("/list");
            look.then(|| Fault::Answer(status, "AccessDenied".into()))
        });
        let ended = lab.round();
        assert!(matches!(ended, Ended::Failed(_)), "{status}: {ended:?}");
        assert_eq!(bytes(&lab), before);
    }
    // One that is really gone is sent again, if the set is still VAM's own.
    lab.storage.no_hook();
    lab.storage.remove(&list_of(&lab, &bills));
    lab.good_round();
    lab.assert_copied(&bills);
    lab.storage.remove(&list_of(&lab, &bills));
    let set_list = format!("{}/list", CopiesLab::path(&lab.current()));
    lab.storage
        .place(&set_list, b"another machine's", Some("aa"));
    lab.save(&bills, &[("a.db", b"4")]);
    let before = bytes(&lab);
    ran(&lab);
    assert_eq!(bytes(&lab), before);
    assert_eq!(problem(&lab, &bills), Some(Code::ListChanged));
}

// ---- the data here is older or damaged ---------------------------------------------------------

#[test]
fn an_older_history_never_replaces_a_newer_copy() {
    // Put back to a copied version, to one between a look and a round, and with new work since.
    for case in 0..4 {
        let lab = CopiesLab::with_copies();
        let page = lab.app("bills", &[("a", b"1")]);
        let path = lab.history_path(&page);
        let first = std::fs::read(&path).unwrap();
        lab.save(&page, &[("a", b"2")]);
        lab.good_round();
        let copied = std::fs::read(&path).unwrap();
        match case {
            0 => std::fs::write(&path, &first).unwrap(),
            1 => {
                lab.save(&page, &[("a", b"3")]);
                seen(&lab);
                std::fs::write(&path, &copied).unwrap();
            }
            2 => {
                std::fs::write(&path, &first).unwrap();
                lab.save(&page, &[("a", b"another 2")]);
            }
            _ => {
                std::fs::write(&path, &first).unwrap();
                for n in 5..9u8 {
                    lab.save(&page, &[("a", &[n])]);
                }
            }
        }
        let before = bytes(&lab);
        for _ in 0..2 {
            ran(&lab);
            seen(&lab);
            lab.a_day_passes();
        }
        assert_eq!(bytes(&lab), before, "case {case}");
        assert_eq!(problem(&lab, &page), Some(Code::DataWentBack), "{case}");
        // New work doesn't end it. A person's delete of the data does.
        lab.save(&page, &[("a", b"later")]);
        ran(&lab);
        assert_eq!(bytes(&lab), before, "case {case}");
        lab.delete(&page, Data);
        lab.good_round();
        lab.assert_copied(&page);
        assert_eq!(problem(&lab, &page), None);
    }
}

#[test]
fn went_back_is_not_forgotten_after_a_thinning() {
    let lab = CopiesLab::with_copies();
    let page = lab.app("bills", &[("a", b"1")]);
    let path = lab.history_path(&page);
    let first = std::fs::read(&path).unwrap();
    lab.save(&page, &[("a", b"2")]);
    lab.good_round();
    std::fs::write(&path, &first).unwrap();
    for n in 5..9u8 {
        lab.save(&page, &[("a", &[n])]);
    }
    seen(&lab);
    // The version that shows it is gone now.
    lab.history(&page).thin(0, 1).unwrap();
    assert!(lab.versions(&page).iter().all(|(n, _)| *n > 2));
    let before = bytes(&lab);
    let lab = lab.restarted();
    for _ in 0..2 {
        ran(&lab);
        seen(&lab);
        lab.a_day_passes();
    }
    assert_eq!(bytes(&lab), before);
    assert_eq!(problem(&lab, &page), Some(Code::DataWentBack));
    // The way out is a new set.
    lab.put(|change| change.start_over = true);
    lab.good_round();
    lab.assert_copied(&page);
}

#[test]
fn a_long_outage_is_not_going_back() {
    let lab = CopiesLab::with_copies();
    let page = lab.app("bills", &[("a", b"1")]);
    lab.good_round();
    lab.storage.before(|_| Some(Fault::Silence));
    for n in 2..12u8 {
        lab.save(&page, &[("a", &[n; 10])]);
        seen(&lab);
        assert!(matches!(lab.round(), Ended::Failed(_)));
        lab.a_day_passes();
        if n % 4 == 0 {
            lab.history(&page).thin(0, 1).unwrap();
        }
    }
    lab.storage.no_hook();
    lab.good_round();
    lab.assert_copied(&page);
    // The versions in between are gone here, so there was a full copy.
    assert_eq!(lab.opened(&page).list.history.pieces.len(), 1);
}

#[test]
fn a_full_copy_with_one_bad_block_is_never_sent() {
    let lab = CopiesLab::with_copies();
    let page = lab.app("bills", &[("a", &[1; 5000]), ("b", &[2; 5000])]);
    lab.good_round();
    lab.save(&page, &[("a", &[3; 5000]), ("b", &[2; 5000])]);
    lab.good_round();
    let break_block = |lab: &CopiesLab| {
        let conn = rusqlite::Connection::open(lab.history_path(&page)).unwrap();
        let sql = "UPDATE block SET bytes = zeroblob(length(bytes))
                   WHERE id = (SELECT max(id) FROM block)";
        assert_eq!(conn.execute(sql, []).unwrap(), 1);
    };
    break_block(&lab);
    lab.a_day_passes();
    // Nothing reads that block until everything has to be sent again.
    lab.sql("UPDATE data_copies SET confirmed = json_set(confirmed, '$.broken', json('true'))");
    let before = lab.objects();
    for _ in 0..5 {
        ran(&lab);
        lab.a_day_passes();
    }
    // The old copy is as it was. The published files may be there once more, and never pile up.
    let after = lab.objects();
    for (name, object) in &before {
        assert_eq!(after[name].bytes, object.bytes);
    }
    assert!(after.len() <= before.len() + 1, "{}", after.len());
    assert_eq!(lab.opened(&page).newest()["a"], [3; 5000]);
    assert_eq!(problem(&lab, &page), Some(Code::DataUnreadable));
    let state: String = lab.ask("SELECT state FROM data_sets");
    assert_eq!(state, "unreadable");
}

/// DS-R633 and R639.
#[test]
fn one_damaged_app_does_not_stop_the_others() {
    let (lab, [bills, trips, notes]) = three_apps();
    let was = list_of(&lab, &bills);
    let before = lab.objects()[&was].clone();
    std::fs::write(lab.history_path(&bills), b"not a history").unwrap();
    lab.save(&trips, &[("t", b"trips two")]);
    lab.save(&notes, &[("n", b"notes two")]);
    ran(&lab);
    lab.assert_copied(&trips);
    lab.assert_copied(&notes);
    assert_eq!(lab.objects()[&was], before);
    assert_eq!(lab.opened(&bills).newest()["a.db"], b"bills two");
    let view = lab.view();
    assert_eq!(view["appsWaiting"], 1);
    assert_eq!(view["lastError"], serde_json::Value::Null);
    let problems = view["problems"].as_array().unwrap();
    assert_eq!(problems.len(), 1);
    assert_eq!(problems[0]["pageId"], bills.as_str());
    assert_eq!(problems[0]["code"], "data_unreadable");
    assert_eq!(problems[0]["versionsNotCopied"], serde_json::Value::Null);
}

// ---- rows that are lost here -------------------------------------------------------------------

#[test]
fn a_missing_row_never_removes_a_copy() {
    let lose = [
        "DELETE FROM data_sets WHERE page_id = 'ID'",
        "PRAGMA foreign_keys = OFF; DELETE FROM pages WHERE page_id = 'ID'",
        "PRAGMA foreign_keys = OFF; DELETE FROM page_versions WHERE page_id = 'ID'",
    ];
    for sql in lose {
        let (lab, [bills, trips, _]) = three_apps();
        let list = list_of(&lab, &bills);
        let before = lab.objects()[&list].clone();
        lab.sql(&sql.replace("ID", &bills));
        lab.save(&trips, &[("t", b"trips two")]);
        for _ in 0..2 {
            ran(&lab);
            lab.a_day_passes();
        }
        assert_eq!(lab.objects()[&list].bytes, before.bytes, "{sql}");
        assert_eq!(problem(&lab, &bills), Some(Code::RecordsMissing), "{sql}");
        assert_eq!(lab.opened(&bills).newest()["a.db"], b"bills two");
        lab.assert_copied(&trips);
        assert_eq!(lab.view()["deletionsWaiting"], 0);
        assert_eq!(lab.view()["appsWaiting"], 1);
    }
}

#[test]
fn people_never_disappear_from_the_list() {
    let lab = CopiesLab::with_copies();
    lab.add_user("bob");
    let page = lab.app("bills", &[("a", b"1")]);
    let share = lab.store.set_page_audience("alice", &page, "org", &[]);
    assert!(share.unwrap());
    lab.good_round();
    let before = bytes(&lab);
    lab.sql("PRAGMA foreign_keys = OFF; DELETE FROM users WHERE user_id = 'bob'");
    lab.add_user("carol");
    ran(&lab);
    assert_eq!(bytes(&lab), before, "the list lost bob");
    assert_eq!(lab.current().problem, Some(Code::RecordsMissing));
    assert_eq!(problem(&lab, &page), Some(Code::RecordsMissing));
    let problems = lab.view()["problems"].clone();
    assert!(problems[0]["pageId"].is_null());
    assert_eq!(problems[0]["code"], "records_missing");
    // The row is back, from a backup of VAM.
    lab.add_user("bob");
    lab.good_round();
    assert_eq!(lab.open().list.people.len(), 3);
    assert_eq!(lab.current().problem, None);
}

/// VAM lost its notes about a folder. A second one would hide the first from later deletes.
#[test]
fn lost_notes_never_make_a_second_copy() {
    for restart in [false, true] {
        let (mut lab, [bills, trips, _]) = three_apps();
        let before = bytes(&lab);
        lab.sql(&format!(
            "DELETE FROM data_copies WHERE page_id = '{bills}'"
        ));
        if restart {
            lab = lab.restarted();
        }
        let new = lab.app("later", &[("l", b"later")]);
        lab.save(&trips, &[("t", b"trips two")]);
        for _ in 0..2 {
            ran(&lab);
            lab.a_day_passes();
        }
        lab.assert_copied(&trips);
        for page in [&bills, &new] {
            assert_eq!(lab.copy(page).folder, None);
            assert_eq!(problem(&lab, page), Some(Code::RecordsMissing));
        }
        let folders = |of: &std::collections::BTreeMap<String, String>| {
            let names = of.keys().filter(|name| name.ends_with("/list"));
            names.cloned().collect::<Vec<_>>()
        };
        assert_eq!(folders(&bytes(&lab)), folders(&before));
        let problems = lab.view()["problems"].clone();
        assert!(problems[0]["pageId"].is_null(), "{problems}");

        // Starting over is the way out, and leaves the old set alone.
        let old = lab.current().name;
        lab.put(|change| change.start_over = true);
        lab.good_round();
        for page in [&bills, &new, &trips] {
            lab.assert_copied(page);
        }
        assert!(lab.open_with(&old, &lab.key).apps.contains_key(&bills));
    }
}

#[test]
fn an_unknown_set_is_shown_and_left_alone() {
    let lab = CopiesLab::with_copies();
    let page = lab.app("bills", &[("a", b"1")]);
    let theirs = "ab".repeat(16);
    let inside = format!("{BUCKET}/{FOLDER}/{theirs}");
    lab.storage
        .place(&format!("{inside}/list"), b"their list", None);
    lab.storage
        .place(&format!("{inside}/x/list"), b"their app", None);
    lab.storage
        .place(&format!("{BUCKET}/{FOLDER}/holiday.jpg"), b"photo", None);
    let before: Vec<_> = lab.objects().into_iter().collect();
    lab.good_round();
    for _ in 0..2 {
        lab.a_day_passes();
        lab.good_round();
    }
    for (name, object) in before {
        assert_eq!(lab.objects()[&name].bytes, object.bytes);
    }
    let older = lab.view()["olderCopies"].clone();
    assert_eq!(older.as_array().unwrap().len(), 1);
    assert_eq!(older[0]["why"], "unknown");
    assert_eq!(older[0]["path"], format!("{FOLDER}/{theirs}"));
    assert!(older[0]["since"].is_null());
    lab.assert_copied(&page);
}

/// Requests fail in every way there is, again and again, and the copies stay whole (DS-R638).
#[test]
fn every_kind_of_fault_leaves_whole_copies() {
    let (lab, [bills, trips, _]) = three_apps();
    let count = Arc::new(AtomicUsize::new(0));
    for seed in 0..60usize {
        let (at, asked) = (count.clone(), AtomicUsize::new(0));
        let broken = AtomicBool::new(false);
        lab.storage.before(move |r| {
            let n = asked.fetch_add(1, Ordering::SeqCst);
            if n != seed % 23 || broken.swap(true, Ordering::SeqCst) {
                return None;
            }
            at.fetch_add(1, Ordering::SeqCst);
            Some(match seed % 7 {
                0 => Fault::Answer(500, "InternalError".into()),
                1 => Fault::Answer(503, "SlowDown".into()),
                2 => Fault::Silence,
                3 => Fault::DoneButFailed,
                4 => Fault::DoneButSilent,
                5 if r.method == "PUT" => Fault::Late,
                _ => Fault::Answer(403, "AccessDenied".into()),
            })
        });
        lab.save(&bills, &[("a.db", format!("work {seed}").as_bytes())]);
        if seed % 5 == 0 {
            lab.publish_again(&trips, &[("page.blocks", &[seed as u8; 9])]);
        }
        if seed % 11 == 0 {
            lab.delete(&trips, Data);
        }
        lab.round();
        lab.storage.no_hook();
        if seed % 3 == 0 {
            lab.storage.late();
        }
        let folder = format!("{BUCKET}/{FOLDER}");
        let set = lab.current().name;
        let there = copies_read::open_set(&lab.objects(), &folder, &set, &lab.key);
        assert!(there.is_ok(), "seed {seed}: {there:?}");
        if seed % 4 == 0 {
            lab.a_day_passes();
        }
    }
    assert!(count.load(Ordering::SeqCst) > 30);
    ran(&lab);
    lab.good_round();
    lab.assert_copied(&bills);
    lab.assert_copied(&trips);
}

/// A row of one app that can't be understood is that app's own problem (DS-R639).
#[test]
fn an_app_with_a_damaged_row_does_not_stop_the_others() {
    let (lab, [bills, trips, _]) = three_apps();
    let was = list_of(&lab, &bills);
    let before = lab.objects()[&was].clone();
    lab.sql(&format!(
        "UPDATE page_versions SET manifest_hash = x'00ff' WHERE page_id = '{bills}'"
    ));
    for text in [&b"trips two"[..], b"trips three"] {
        lab.save(&trips, &[("t", text)]);
        ran(&lab);
        lab.assert_copied(&trips);
    }
    assert_eq!(lab.objects()[&was], before);
    assert_eq!(problem(&lab, &bills), Some(Code::RecordsMissing));
    assert_eq!(lab.view()["appsWaiting"], 1);
}
