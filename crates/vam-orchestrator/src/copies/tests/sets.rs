//! New keys, changed places, older sets and the note of another machine (DS-R610, R635 to R637).

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;

use vam_e2e::copies_read;
use vam_e2e::object_storage::Fault;
use vam_storage::copy_format::{RecoveryKey, TakeOver};

use super::super::records::SetState;
use super::super::round::Ended;
use super::super::test_lab::{CopiesLab, BUCKET, FOLDER, PASSWORD_NAME};
use super::super::Code;
use super::{bytes, problem, ran, three_apps};
use crate::data_sets::removals::RemovalKind::{App, Data};

/// Which sets are on the storage.
fn sets(lab: &CopiesLab) -> Vec<String> {
    copies_read::sets(&lab.objects(), &format!("{BUCKET}/{FOLDER}"))
}

/// The files of one set.
fn of_set(lab: &CopiesLab, set: &str) -> Vec<(String, String)> {
    let inside = format!("{BUCKET}/{FOLDER}/{set}/");
    let all = bytes(lab).into_iter();
    all.filter(|(name, _)| name.starts_with(&inside)).collect()
}

/// Puts a note on the storage that another machine took this set over.
fn put_note(lab: &CopiesLab, set: &str, by: &str, key: &RecoveryKey) {
    let note = TakeOver::new(set, by, "2026-12-25T00:00:00Z", &key.check_code());
    let note = serde_json::to_vec(&note).unwrap();
    let name = format!("{BUCKET}/{FOLDER}/{set}/taken-over");
    lab.storage.place(&name, &note, None);
}

// ---- keys --------------------------------------------------------------------------------------

/// While two sets are there, each is locked and signed with its own key.
#[test]
fn an_old_set_is_signed_with_its_own_key() {
    let (mut lab, [bills, trips, _]) = three_apps();
    let old_set = lab.current().name;
    // One app can't be sent to the new set, so the old set stays.
    std::fs::write(lab.history_path(&bills), b"not a history").unwrap();
    let old_key = lab.new_key();
    lab.add_user("bob");
    lab.delete(&trips, App);
    ran(&lab);
    ran(&lab);
    let new_set = lab.current().name;
    assert_ne!(new_set, old_set);
    // `open_set` refuses a wrong key and a wrong signature. The delete changed the old set's list.
    let old = lab.open_with(&old_set, &old_key);
    assert_eq!(old.apps.keys().collect::<Vec<_>>(), [&bills]);
    assert!(!old.list.removed_apps.is_empty());
    let new = lab.open_with(&new_set, &lab.key);
    assert!(!new.apps.contains_key(&trips));
    let folder = format!("{BUCKET}/{FOLDER}");
    for (set, key) in [(&old_set, &lab.key), (&new_set, &old_key)] {
        assert!(copies_read::open_set(&lab.objects(), &folder, set, key).is_err());
    }
}

#[test]
fn a_changed_check_code_stops_the_sender() {
    for changed in [false, true] {
        let (lab, [bills, trips, _]) = three_apps();
        lab.sql("DELETE FROM host_secrets WHERE binding_id LIKE 'copies/check-%'");
        if changed {
            // Another code under the same name, written past VAM.
            lab.sql("CREATE TEMP TABLE kept AS SELECT * FROM data_copy_sets");
            lab.sql("DELETE FROM data_copy_sets");
            let public = lab.key.lock_key();
            let other = RecoveryKey::generate().check_code().to_hex();
            let value = format!("{public}:{other}");
            let kind = crate::secrets::SecretKind::Egress;
            let name = public.check_code_name();
            lab.vault
                .put_copies_secret(&name, &value, kind, &[], None)
                .unwrap();
            lab.sql("INSERT INTO data_copy_sets SELECT * FROM kept");
        }
        lab.save(&bills, &[("a.db", b"3")]);
        let before = bytes(&lab);
        for _ in 0..2 {
            lab.round();
            lab.a_day_passes();
        }
        assert_eq!(bytes(&lab), before, "changed: {changed}");
        let view = lab.view().to_string();
        assert!(view.contains("check_code_changed"), "{view}");
        assert!(!lab.numbers().nothing_waits());

        // A person's delete still takes the files away.
        lab.delete(&trips, App);
        let folder = lab.copy(&trips).folder.unwrap();
        lab.round();
        let left = bytes(&lab);
        assert!(!left.keys().any(|name| name.contains(&folder)), "{left:?}");
        // Everything else is as it was.
        assert!(left.iter().all(|(name, sum)| before.get(name) == Some(sum)));
    }
}

#[test]
fn a_new_key_replaces_the_set() {
    let (mut lab, pages) = three_apps();
    let old_set = lab.current().name;
    let old_key = lab.new_key();
    // At every delete each app is still whole in one of the two sets.
    let (storage, seen) = (lab.storage.clone(), Arc::new(AtomicUsize::new(0)));
    let count = seen.clone();
    let new_set = lab.current().name;
    let keys = [
        (old_set.clone(), copies_read::key_text(&old_key)),
        (new_set, copies_read::key_text(&lab.key)),
    ];
    let wanted = pages.to_vec();
    lab.storage.before(move |r| {
        if r.method == "DELETE" && !r.key.contains("vam-test-") {
            count.fetch_add(1, Ordering::SeqCst);
            let objects = storage.objects();
            let mut there = Vec::new();
            for (set, key) in &keys {
                let key = RecoveryKey::parse(key).unwrap();
                let folder = format!("{BUCKET}/{FOLDER}");
                if let Ok(open) = copies_read::open_set(&objects, &folder, set, &key) {
                    there.extend(open.apps.into_keys());
                }
            }
            assert!(wanted.iter().all(|page| there.contains(page)));
        }
        None
    });
    lab.good_round();
    lab.good_round();
    lab.storage.no_hook();
    assert!(seen.load(Ordering::SeqCst) > 5);
    assert_eq!(sets(&lab), [lab.current().name]);
    assert!(of_set(&lab, &old_set).is_empty());
    for page in &pages {
        lab.assert_copied(page);
    }
    assert_eq!(lab.view()["olderCopies"].as_array().unwrap().len(), 0);
    // A day later its rows are forgotten too.
    lab.a_day_passes();
    lab.good_round();
    lab.a_day_passes();
    lab.good_round();
    assert_eq!(lab.sets().len(), 1);
    // Then the old code can go.
    let name = old_key.lock_key().check_code_name();
    let scope = crate::secrets::SecretScope::Org;
    lab.vault.delete_copies_secret(scope, "", &name).unwrap();
}

/// What is left alone in the old set isn't written to the new one, and its old copy stays
/// (DS-R635).
#[test]
fn a_new_key_never_costs_a_copy() {
    for case in ["went back", "unreadable", "lost user", "list changed"] {
        let lab = CopiesLab::with_copies();
        lab.add_user("bob");
        let bills = lab.app("bills", &[("a", b"1")]);
        let trips = lab.app("trips", &[("t", b"trips")]);
        let path = lab.history_path(&bills);
        let first = std::fs::read(&path).unwrap();
        lab.save(&bills, &[("a", b"2")]);
        lab.good_round();
        let old_set = lab.current();
        let list = lab.copy(&bills).folder.unwrap();
        let list = format!("{}/{list}/list", CopiesLab::path(&old_set));
        let code = match case {
            "went back" => {
                std::fs::write(&path, &first).unwrap();
                for n in 3..6u8 {
                    lab.save(&bills, &[("a", &[n])]);
                }
                Code::DataWentBack
            }
            "unreadable" => {
                std::fs::write(&path, b"not a history").unwrap();
                Code::DataUnreadable
            }
            "lost user" => {
                lab.sql("PRAGMA foreign_keys = OFF; DELETE FROM users WHERE user_id = 'bob'");
                Code::RecordsMissing
            }
            _ => {
                lab.storage.place(&list, b"another machine's", Some("aa"));
                lab.save(&bills, &[("a", b"3")]);
                Code::ListChanged
            }
        };
        // Once with the problem known before the new key, once without.
        for known in [true, false] {
            let mut lab = lab.clone_machine();
            if known {
                ran(&lab);
            }
            let folder = lab.copy(&bills).folder.unwrap();
            let kept = |lab: &CopiesLab| {
                let all = of_set(lab, &old_set.name).into_iter();
                all.filter(|(name, _)| name.contains(&folder))
                    .collect::<Vec<_>>()
            };
            let before = kept(&lab);
            lab.new_key();
            for _ in 0..3 {
                lab.round();
                lab.a_day_passes();
            }
            assert_eq!(kept(&lab), before, "{case}, known: {known}");
            let set = lab.current();
            if case == "lost user" {
                assert_eq!(set.confirmed, None, "a list without bob");
                assert_eq!(set.problem, Some(code));
            } else if case == "list changed" && !known {
                // The data here went forward, so it is copied too. The other machine's stays.
                lab.assert_copied(&bills);
                let problems = lab.view()["problems"].to_string();
                assert!(problems.contains("list_changed"), "{problems}");
            } else {
                assert!(!lab.open().apps.contains_key(&bills), "{case}, {known}");
                assert_eq!(problem(&lab, &bills), Some(code), "{case}, {known}");
                lab.assert_copied(&trips);
            }
            let older = lab.view()["olderCopies"].clone();
            let named = |set: &serde_json::Value| set["path"] == old_set.path().as_str();
            assert!(older.as_array().unwrap().iter().any(named), "{older}");
        }
    }
}

/// VAM lost its note about an app's folder in the old set. The new set doesn't hide that.
#[test]
fn a_new_key_never_hides_a_lost_row() {
    let (mut lab, [bills, trips, _]) = three_apps();
    let old_set = lab.current().name;
    let folder = lab.copy(&bills).folder.unwrap();
    lab.sql(&format!(
        "DELETE FROM data_copies WHERE page_id = '{bills}'"
    ));
    lab.new_key();
    for _ in 0..3 {
        lab.round();
        lab.a_day_passes();
    }
    lab.assert_copied(&trips);
    assert_eq!(lab.copy(&bills).folder, None);
    assert_eq!(problem(&lab, &bills), Some(Code::RecordsMissing));
    let old = of_set(&lab, &old_set);
    assert!(old.iter().any(|(name, _)| name.contains(&folder)));
    let list = format!("{BUCKET}/{FOLDER}/{old_set}/list");
    assert!(old.iter().any(|(name, _)| *name == list));

    lab.put(|change| change.start_over = true);
    lab.good_round();
    lab.assert_copied(&bills);
    let old = lab.sets().into_iter().find(|set| set.name == old_set);
    assert_eq!(old.unwrap().state, SetState::Left);
}

// ---- places ------------------------------------------------------------------------------------

#[test]
fn an_old_place_is_left_alone_and_named() {
    let (lab, [bills, trips, notes]) = three_apps();
    let old = lab.current();
    lab.put(|change| {
        change.settings.storage.as_mut().unwrap().folder = "vam/elsewhere".into();
    });
    let before = of_set(&lab, &old.name);
    lab.save(&bills, &[("a.db", b"3")]);
    lab.delete(&trips, App);
    lab.delete(&notes, Data);
    for _ in 0..4 {
        lab.round();
        lab.a_day_passes();
    }
    lab.good_round();
    assert_eq!(of_set(&lab, &old.name), before);
    // All of it is in the new place.
    let there = copies_read::open_set(
        &lab.objects(),
        &format!("{BUCKET}/vam/elsewhere"),
        &lab.current().name,
        &lab.key,
    );
    let there = there.unwrap();
    assert_eq!(there.apps[&bills].newest()["a.db"], b"3");
    assert!(!there.apps.contains_key(&trips));

    let view = lab.view();
    let older = view["olderCopies"].as_array().unwrap();
    assert_eq!(older.len(), 1, "it goes by time");
    assert_eq!(older[0]["path"], old.path());
    assert_eq!(older[0]["why"], "moved");
    assert_eq!(older[0]["bucket"], BUCKET);
    assert_eq!(older[0]["deletedInside"], 2);
    assert_eq!(view["deletionsWaiting"], 0);

    // Only the operator takes it off the list, by its path.
    let mut wrong = lab.change();
    wrong.settings = lab.status().settings;
    wrong.forget_older = vec!["vam/copies/other".into()];
    assert!(lab.try_put(&wrong).is_err());
    let settings = lab.status().settings;
    lab.put(|change| {
        change.settings = settings;
        change.forget_older = vec![old.path()];
    });
    assert_eq!(lab.view()["olderCopies"], serde_json::json!([]));
    lab.good_round();
    assert_eq!(of_set(&lab, &old.name), before);
}

#[test]
fn a_waiting_delete_is_still_counted_after_a_move() {
    let (mut lab, [_, trips, notes]) = three_apps();
    let first = lab.current();
    // The old key's set is still being removed when the place changes too.
    lab.turn_off();
    lab.delete(&trips, App);
    lab.delete(&notes, Data);
    assert_eq!(lab.view()["deletionsWaiting"], 2);
    lab.new_key();
    assert_eq!(lab.view()["deletionsWaiting"], 2);
    lab.put(|change| {
        change.settings.storage.as_mut().unwrap().folder = "vam/elsewhere".into();
    });
    let view = lab.view();
    assert_eq!(view["deletionsWaiting"], 0);
    let older = view["olderCopies"].as_array().unwrap().iter();
    let mut first = older.filter(|set| set["path"] == first.path());
    assert_eq!(first.next().unwrap()["deletedInside"], 2);
    lab.good_round();
}

// ---- the note of another machine ---------------------------------------------------------------

#[test]
fn a_note_that_comes_during_a_round_stops_it() {
    // The note comes before the first, second, ... request of a round with a lot to do.
    for at in 0.. {
        let (lab, [bills, trips, notes]) = three_apps();
        let set = lab.current().name;
        lab.save(&bills, &[("a.db", b"3")]);
        lab.publish_again(&notes, &[("page.blocks", b"new")]);
        lab.delete(&trips, App);
        lab.add_user("bob");
        let note = TakeOver::new(
            &set,
            &"cd".repeat(16),
            "2026-12-25T00:00:00Z",
            &lab.key.check_code(),
        );
        let note = serde_json::to_vec(&note).unwrap();
        let name = format!("{BUCKET}/{FOLDER}/{set}/taken-over");
        let asked = Arc::new(AtomicUsize::new(0));
        let total = asked.clone();
        let lists = Arc::new(AtomicUsize::new(0));
        let after = lists.clone();
        let storage = lab.storage.clone();
        lab.storage.before(move |r| {
            let n = asked.fetch_add(1, Ordering::SeqCst);
            if n == at {
                storage.place(&name, &note, None);
            }
            let changes = r.method == "PUT" && r.key.ends_with("/list");
            if n >= at && changes {
                after.fetch_add(1, Ordering::SeqCst);
            }
            None
        });
        let ended = lab.round();
        lab.storage.no_hook();
        if total.load(Ordering::SeqCst) <= at {
            assert!(at > 20, "the round had only {at} requests");
            return;
        }
        // Only a request between the look at the note and the change itself gets through.
        let after = lists.load(Ordering::SeqCst);
        assert!(after <= 1, "request {at}: {after} lists were written");
        if matches!(ended, Ended::Done) {
            // It came at the very end. The next round sees it.
            assert!(matches!(lab.round(), Ended::TakenOver));
        } else {
            assert!(matches!(ended, Ended::TakenOver), "{at}: {ended:?}");
        }
        let before = bytes(&lab);
        lab.save(&bills, &[("a.db", b"4")]);
        lab.round();
        assert_eq!(bytes(&lab), before);
        assert_eq!(lab.view()["state"], "taken_over");
    }
}

#[test]
fn a_take_over_ends_only_with_a_new_set() {
    let (lab, [bills, ..]) = three_apps();
    let old = lab.current();
    put_note(&lab, &old.name, &"cd".repeat(16), &lab.key);
    assert!(matches!(lab.round(), Ended::TakenOver));
    // Saving the same settings changes nothing, nor does a restart.
    lab.turn_on();
    assert_eq!(lab.view()["state"], "taken_over");
    let lab = lab.restarted();
    let before = bytes(&lab);
    lab.round();
    assert_eq!(bytes(&lab), before);
    assert_eq!(lab.view()["state"], "taken_over");
    lab.turn_off();
    assert_eq!(lab.view()["state"], "off");
    lab.turn_on();
    assert!(matches!(lab.round(), Ended::TakenOver));

    lab.put(|change| change.start_over = true);
    lab.good_round();
    lab.assert_copied(&bills);
    assert_eq!(lab.view()["state"], "working");
    // The other machine removes the old one.
    let old_files = of_set(&lab, &old.name);
    assert_eq!(old_files.len(), before.len());
    let older = lab.view()["olderCopies"].clone();
    assert_eq!(older[0]["why"], "taken_over");
}

/// Another machine was restored from the set that a new key is replacing here.
#[test]
fn a_note_in_the_set_being_replaced_counts() {
    let (mut lab, [bills, ..]) = three_apps();
    let old_set = lab.current().name;
    std::fs::write(lab.history_path(&bills), b"not a history").unwrap();
    let old_key = lab.new_key();
    ran(&lab);
    let new_set = lab.current().name;
    put_note(&lab, &old_set, &"cd".repeat(16), &old_key);
    let before = bytes(&lab);
    assert!(matches!(lab.round(), Ended::TakenOver));
    lab.add_user("bob");
    lab.round();
    assert_eq!(bytes(&lab), before);

    // One that this machine wrote itself counts for nothing.
    put_note(&lab, &old_set, &new_set, &old_key);
    lab.put(|change| change.start_over = true);
    lab.round();
    assert_eq!(lab.view()["state"], "working");
}

#[test]
fn a_forged_takeover_note_is_ignored() {
    let (lab, [bills, ..]) = three_apps();
    let set = lab.current().name;
    let name = format!("{BUCKET}/{FOLDER}/{set}/taken-over");
    let by = "cd".repeat(16);
    let at = "2026-12-25T00:00:00Z";
    let code = lab.key.check_code();
    let changed = |change: &dyn Fn(&mut serde_json::Value)| {
        let mut note = serde_json::to_value(TakeOver::new(&set, &by, at, &code)).unwrap();
        change(&mut note);
        serde_json::to_vec(&note).unwrap()
    };
    let other = RecoveryKey::generate();
    let notes = [
        serde_json::to_vec(&TakeOver::new(&set, &by, at, &other.check_code())).unwrap(),
        // Good for another set.
        serde_json::to_vec(&TakeOver::new(&by, &by, at, &code)).unwrap(),
        changed(&|note| note["by"] = "ef".repeat(16).into()),
        changed(&|note| note["at"] = "2027-12-25T00:00:00Z".into()),
        changed(&|note| note["mac"] = "".into()),
        b"nonsense".to_vec(),
        vec![b'x'; 200_000],
    ];
    for (n, note) in notes.iter().enumerate() {
        lab.storage.place(&name, note, None);
        lab.save(&bills, &[("a.db", &[n as u8; 5])]);
        lab.good_round();
        lab.assert_copied(&bills);
        // VAM never deletes or changes one.
        assert_eq!(&lab.objects()[&name].bytes, note);
        assert_eq!(lab.view()["state"], "working", "note {n}");
    }
    assert_eq!(
        lab.status().settings.storage.unwrap().secret_key_ref,
        PASSWORD_NAME
    );
}

/// Copies are turned off after a take-over, and come back with a new key: the old set is still the
/// other machine's.
#[test]
fn a_take_over_is_not_forgotten_while_copies_are_off() {
    let (lab, [bills, ..]) = three_apps();
    let old = lab.current().name;
    put_note(&lab, &old, &"cd".repeat(16), &lab.key);
    assert!(matches!(lab.round(), Ended::TakenOver));
    lab.turn_off();
    let mut lab = lab.restarted();
    let before = of_set(&lab, &old);
    lab.new_key();
    lab.good_round();
    lab.good_round();
    lab.assert_copied(&bills);
    assert_eq!(of_set(&lab, &old), before);
    let view = lab.view();
    assert_eq!(view["state"], "working");
    assert_eq!(view["olderCopies"][0]["why"], "taken_over");
    // And that is over: the next new key replaces a set as always.
    lab.new_key();
    lab.good_round();
    assert_eq!(sets(&lab).len(), 2);
}

/// The last delete of a replaced set gets through, but its answer is lost, or VAM is.
#[test]
fn a_replaced_set_whose_last_answer_got_lost_is_gone() {
    let (mut lab, [bills, ..]) = three_apps();
    let old = lab.current().name;
    lab.new_key();
    let list = format!("{old}/list");
    lab.storage.before(move |r| {
        let last = r.method == "DELETE" && r.key.ends_with(&list);
        last.then_some(Fault::DoneButSilent)
    });
    lab.round();
    lab.storage.no_hook();
    assert_eq!(of_set(&lab, &old), []);
    lab.good_round();
    assert_eq!(lab.view()["olderCopies"], serde_json::json!([]));
    lab.assert_copied(&bills);
    lab.a_day_passes();
    lab.good_round();
    assert_eq!(lab.sets().len(), 1);
}

/// The new copy lost a piece and can't be made again: then the old one stays.
#[test]
fn a_broken_new_copy_does_not_end_the_old_one() {
    let (mut lab, [bills, ..]) = three_apps();
    let old = lab.current().name;
    let folder = lab.copy(&bills).folder.unwrap();
    lab.new_key();
    let its = folder.clone();
    lab.storage.before(move |r| {
        let refused = r.method == "DELETE" && r.key.contains(&its);
        refused.then(|| Fault::Answer(403, "AccessDenied".into()))
    });
    ran(&lab);
    let new = lab.copy(&bills);
    let new_folder = format!(
        "{}/{}",
        CopiesLab::path(&lab.current()),
        new.folder.unwrap()
    );
    let piece = new.confirmed.unwrap().pieces[0].name.clone();
    lab.storage
        .remove(&format!("{new_folder}/{piece}"))
        .unwrap();
    let good = std::fs::read(lab.history_path(&bills)).unwrap();
    std::fs::write(lab.history_path(&bills), b"not a history").unwrap();
    lab.storage.no_hook();
    lab.a_day_passes();
    let of_app = |lab: &CopiesLab| {
        let files = of_set(lab, &old).into_iter();
        files.filter(|(name, _)| name.contains(&folder)).count()
    };
    let before = of_app(&lab);
    assert!(before > 1);
    ran(&lab);
    assert_eq!(of_app(&lab), before);
    std::fs::write(lab.history_path(&bills), good).unwrap();
    lab.good_round();
    lab.good_round();
    lab.assert_copied(&bills);
    assert_eq!(of_app(&lab), 0);
}

/// A piece with deleted data couldn't be removed before the copies moved: it is still counted.
#[test]
fn a_piece_that_was_to_go_is_counted_after_a_move() {
    let (lab, [bills, ..]) = three_apps();
    lab.storage.before(|r| {
        let piece = r.method == "DELETE" && !r.key.contains("vam-test");
        piece.then(|| Fault::Answer(403, "AccessDenied".into()))
    });
    lab.delete(&bills, Data);
    lab.round();
    assert!(lab.storage_holds("bills one"));
    assert_eq!(lab.view()["deletionsWaiting"], 1);
    lab.put(|change| change.start_over = true);
    assert_eq!(lab.view()["olderCopies"][0]["deletedInside"], 1);
}

/// Somebody deleted the list of the old copy. Its pieces still count until the new copy has as
/// much (DS-R635).
#[test]
fn a_vanished_old_list_does_not_end_the_old_pieces() {
    let mut lab = CopiesLab::with_copies();
    lab.sender.limits.piece_bytes = 10_000;
    let page = lab.app("big", &[("a", b"0")]);
    for n in 1..10u8 {
        lab.save(&page, &[("a", &[n; 9000])]);
    }
    lab.good_round();
    let old = lab.current().name;
    let folder = lab.copy(&page).folder.unwrap();
    let list = format!("{}/{folder}/list", CopiesLab::path(&lab.current()));
    lab.storage.remove(&list).unwrap();
    let pieces = |lab: &CopiesLab| {
        let files = of_set(lab, &old).into_iter();
        files.filter(|(name, _)| name.contains(&folder)).count()
    };
    let before = pieces(&lab);
    // The look notes that the list is gone. Nothing new can be sent.
    let good = std::fs::read(lab.history_path(&page)).unwrap();
    std::fs::write(lab.history_path(&page), b"not a history").unwrap();
    lab.a_day_passes();
    ran(&lab);
    std::fs::write(lab.history_path(&page), good).unwrap();
    lab.store
        .set_data_set_state(&page, crate::data_sets::State::Safe, None)
        .unwrap();
    // The new set gets the files piece, one piece of the history, and their list.
    lab.new_key();
    let new = lab.current().name;
    let taken = std::sync::atomic::AtomicUsize::new(0);
    lab.storage.before(move |r| {
        let in_app = r.key.split_once(&format!("{new}/")).map(|(_, rest)| rest);
        let of_app = r.method == "PUT" && in_app.is_some_and(|rest| rest.contains('/'));
        let refused = of_app && taken.fetch_add(1, Ordering::SeqCst) >= 3;
        refused.then(|| Fault::Answer(400, "EntityTooLarge".into()))
    });
    ran(&lab);
    let reached = lab.copy(&page).confirmed.unwrap().to;
    assert!(reached < 10, "{reached}");
    assert_eq!(pieces(&lab), before);
    lab.storage.no_hook();
    lab.good_round();
    lab.assert_copied(&page);
    assert_eq!(pieces(&lab), 0);
}
