//! After a restore: the note, the old set, and when it may go (DS-R721 to R725).

use std::sync::Arc;

use super::super::records::{SetRow, SetState};
use super::super::round::Ended;
use super::super::test_lab::CopiesLab;
use super::super::Step;
use crate::data_sets::removals::RemovalKind;
use crate::restore::test_lab::NewMachine;

/// The old machine with three apps, and the one that was restored from its copies.
fn restored() -> (CopiesLab, CopiesLab, [String; 3]) {
    let (old, pages) = super::three_apps();
    let machine = NewMachine::beside(&old);
    machine.restore().whole();
    let new = machine.started();
    new.storage.no_hook();
    (old, new, pages)
}

fn old_set(new: &CopiesLab) -> SetRow {
    let sets = new.sets().into_iter();
    let mut old = sets.filter(|set| set.why.as_deref() == Some("restored"));
    old.next().expect("no set with why `restored`")
}

/// The names of all files of a set, without the note.
fn files_of(lab: &CopiesLab, set: &SetRow) -> Vec<String> {
    let inside = format!("{}/", CopiesLab::path(set));
    let names = lab.objects().into_keys();
    names
        .filter(|name| name.starts_with(&inside) && !name.ends_with("/taken-over"))
        .collect()
}

/// A round that dies at the `nth` time it comes to `step`, as a kill would do it, and the machine
/// after its restart. `None`: it never came there.
fn cut_round(lab: CopiesLab, step: Step, nth: usize) -> (CopiesLab, bool) {
    let count = std::sync::atomic::AtomicUsize::new(0);
    let mut sender = lab.sender.clone();
    sender.watch = Arc::new(move |now| {
        if now == step && count.fetch_add(1, std::sync::atomic::Ordering::SeqCst) + 1 == nth {
            std::panic::resume_unwind(Box::new("cut"));
        }
    });
    let handle = lab.rt.handle().clone();
    let died = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        sender.round(&handle);
    }));
    drop(sender);
    (after_restart(lab), died.is_err())
}

fn after_restart(lab: CopiesLab) -> CopiesLab {
    let storage = lab.storage.clone();
    let key =
        vam_storage::copy_format::RecoveryKey::parse(&super::super::test_lab::secret(&lab.key));
    let CopiesLab {
        lab,
        vault,
        sender,
        rt,
        ..
    } = lab;
    drop((vault, sender, rt));
    let crate::data_sets::tests::Lab { root, store, .. } = lab;
    drop(store);
    CopiesLab::of_restored(root, storage, &key.unwrap())
}

/// Takes back what step 9 of the restore did, as if it had been cut off before it.
fn note_is_due(lab: &CopiesLab) {
    lab.sql("UPDATE node_restores SET note_written = 0, looked = 0, found = '{\"changed\":[],\"deleted\":[],\"gone\":[],\"newFolders\":[]}'");
    let note = format!("{}/taken-over", CopiesLab::path(&old_set(lab)));
    lab.storage.remove(&note);
}

/// DS-R722: a cut right after the note was written changes nothing.
#[test]
fn a_cut_after_the_note_is_no_takeover() {
    for step in [Step::NoteSent, Step::NoteConfirmed, Step::OldSetSeen] {
        let (old, new, pages) = restored();
        note_is_due(&new);
        let (new, died) = cut_round(new, step, 1);
        assert!(died, "{step:?}");
        let note = format!("{}/taken-over", CopiesLab::path(&old.current()));
        assert!(new.objects().contains_key(&note), "{step:?}");
        new.good_round();
        assert_ne!(new.status().state, "taken_over", "{step:?}");
        let sql = "SELECT note_written + looked FROM node_restores";
        assert_eq!(new.ask::<i64>(sql), 2, "{step:?}");
        for page in &pages {
            new.assert_copied(page);
        }
        // The old machine stops, and changes nothing there.
        old.save(&pages[0], &[("a.db", b"bills three")]);
        let before = super::bytes(&old);
        assert!(matches!(old.round(), Ended::TakenOver));
        assert_eq!(super::bytes(&old), before);
    }
}

#[test]
fn a_note_that_is_due_comes_before_everything_else() {
    use vam_e2e::object_storage::Fault;
    let (old, new, pages) = restored();
    note_is_due(&new);
    new.delete(&pages[0], RemovalKind::App);
    let before = super::bytes(&old);
    new.storage.before(|request| {
        let note = request.method == "PUT" && request.key.ends_with("/taken-over");
        note.then_some(Fault::Answer(500, "InternalError".into()))
    });
    for _ in 0..3 {
        assert!(matches!(new.round(), Ended::Failed(_)));
        assert_eq!(super::bytes(&new), before);
    }
    new.storage.no_hook();
    new.good_round();
    let copied = new.numbers();
    assert_eq!(copied.copied, 2);
}

/// DS-R724: after a move, `startOver` or a take-over VAM never touches the old set again, whatever
/// it had done there before, and also when it is killed on the way.
#[test]
fn a_move_before_the_new_set_is_complete_leaves_the_old_one_alone() {
    type Way = (&'static str, fn(&CopiesLab));
    let ways: [Way; 3] = [
        ("moved", |new| {
            new.put(|change| {
                change.settings.storage.as_mut().unwrap().folder = "elsewhere".into();
            })
        }),
        ("started over", |new| {
            new.put(|change| change.start_over = true)
        }),
        ("taken over", |new| {
            new.sql("UPDATE node_copies_settings SET state = 'taken_over'");
            new.put(|change| change.start_over = true);
        }),
    ];
    // Before the first round, inside the first one, and with one app left out.
    let cuts = [
        None,
        Some((Step::SetListConfirmed, 1)),
        Some((Step::ListConfirmed, 1)),
        Some((Step::ListConfirmed, 2)),
        Some((Step::PieceSent, 3)),
    ];
    for (what, go) in ways {
        for cut in cuts {
            let (_, mut new, pages) = restored();
            let old = old_set(&new);
            let whole = files_of(&new, &old);
            if let Some((step, nth)) = cut {
                let died;
                (new, died) = cut_round(new, step, nth);
                assert!(died, "{what} {cut:?}");
                assert_eq!(files_of(&new, &old), whole, "{what} {cut:?}");
            }
            go(&new);
            let mut sets = new.sets().into_iter();
            let row = sets.find(|set| set.name == old.name).unwrap();
            assert_eq!(row.state, SetState::Left, "{what} {cut:?}");
            for round in 0..4 {
                new.good_round();
                assert_eq!(files_of(&new, &old), whole, "{what} {cut:?} {round}");
                new.a_day_passes();
                new = after_restart(new);
            }
            // A person's delete doesn't reach a set that VAM left either.
            new.delete(&pages[0], RemovalKind::App);
            new.round();
            assert_eq!(files_of(&new, &old), whole, "{what} {cut:?}");
        }
    }
}

/// The apps of the old set whose list is still there.
fn lists_left(lab: &CopiesLab, old: &SetRow) -> usize {
    let list = |name: &&String| name.ends_with("/list") && name.matches('/').count() == 5;
    files_of(lab, old).iter().filter(list).count()
}

/// DS-R724: one set is always complete, wherever VAM is killed, and in the end the old one is gone.
#[test]
fn nothing_leaves_the_old_set_before_the_new_one_is_complete() {
    let early = [
        (Step::SetListConfirmed, 1),
        (Step::ListConfirmed, 1),
        (Step::ListConfirmed, 2),
        (Step::ListSent, 3),
    ];
    let late = [
        (Step::OldAppGoing, 1),
        (Step::OldAppGoing, 3),
        (Step::AppListDeleted, 1),
        (Step::FileDeleted, 2),
        (Step::FolderGone, 2),
        (Step::SetListDeleted, 1),
    ];
    let cuts = early.iter().map(|cut| (cut, true));
    for ((step, nth), early) in cuts.chain(late.iter().map(|cut| (cut, false))) {
        let what = format!("{step:?} {nth}");
        let (_, new, pages) = restored();
        let old = old_set(&new);
        let whole = files_of(&new, &old);
        let (new, died) = cut_round(new, *step, *nth);
        assert!(died, "{what}");
        if early {
            assert_eq!(files_of(&new, &old), whole, "{what}");
        } else {
            for page in &pages {
                new.assert_copied(page);
            }
        }
        new.good_round();
        assert_eq!(files_of(&new, &old), [""; 0], "{what}");
        let note = format!("{}/taken-over", CopiesLab::path(&old));
        assert!(new.objects().contains_key(&note), "{what}");
        for _ in 0..3 {
            new.a_day_passes();
            new.good_round();
        }
        // The note stays for good, and its folder isn't a set that nobody knows.
        assert!(new.objects().contains_key(&note), "{what}");
        assert_eq!(new.view()["olderCopies"], serde_json::json!([]), "{what}");
        for page in &pages {
            new.assert_copied(page);
        }
    }
}

/// DS-R724: a removal that was begun goes on, although the app's list there is gone.
#[test]
fn a_cut_removal_goes_on() {
    let (_, new, _) = restored();
    let old = old_set(&new);
    let (mut new, died) = cut_round(new, Step::AppListDeleted, 1);
    assert!(died);
    assert_eq!(lists_left(&new, &old), 2);
    // Also when a new key has made today's set empty again: only this one goes on.
    new.new_key();
    let (new, _) = cut_round(new, Step::ListConfirmed, 1);
    assert_eq!(lists_left(&new, &old), 2);
    new.good_round();
    new.good_round();
    assert_eq!(files_of(&new, &old), [""; 0]);
}

#[test]
fn a_new_key_before_the_new_set_is_complete() {
    let (_, new, pages) = restored();
    let old = old_set(&new);
    let whole = files_of(&new, &old);
    let (mut new, died) = cut_round(new, Step::ListConfirmed, 2);
    assert!(died);
    new.new_key();
    let (new, died) = cut_round(new, Step::ListConfirmed, 2);
    assert!(died);
    assert_eq!(files_of(&new, &old), whole);
    // The third app is copied, and only then the old set goes.
    new.good_round();
    assert_eq!(files_of(&new, &old), [""; 0]);
    for page in &pages {
        new.assert_copied(page);
    }
}

/// Only a person's delete reaches the old set at once.
#[test]
fn a_delete_reaches_the_old_set_too() {
    let (_, new, pages) = restored();
    let old = old_set(&new);
    new.delete(&pages[0], RemovalKind::App);
    let (new, died) = cut_round(new, Step::ListConfirmed, 1);
    assert!(died);
    assert_eq!(lists_left(&new, &old), 2);
    new.good_round();
    assert_eq!(files_of(&new, &old), [""; 0]);
}

/// DS-R631: the old machine wrote its list of people and apps after the restore had read it. VAM
/// leaves that list alone, and it is no problem that somebody has to end.
#[test]
fn a_list_the_old_machine_changed_is_no_problem() {
    let (old, new, pages) = restored();
    note_is_due(&new);
    old.delete(&pages[0], RemovalKind::App);
    old.save(&pages[2], &[("a.db", b"only there")]);
    old.good_round();
    new.good_round();
    let list = format!("{}/list", CopiesLab::path(&old_set(&new)));
    let before = new.objects().remove(&list).unwrap();
    let newer = |page: &String| {
        serde_json::json!({
            "pageId": page, "code": "newer_in_old_copy", "versionsNotCopied": null,
        })
    };
    let problems = new.view()["problems"].clone();
    let problems = problems.as_array().unwrap();
    assert_eq!(problems.len(), 2, "{problems:?}");
    assert!(problems.contains(&newer(&pages[0])), "{problems:?}");
    assert!(problems.contains(&newer(&pages[2])), "{problems:?}");

    // One that the old machine deleted too, and one that its list still names.
    for page in &pages[..2] {
        new.delete(page, RemovalKind::App);
    }
    for _ in 0..3 {
        new.good_round();
        super::super::notice::look(&new.store, 60 * 60 * 1000);
    }
    let view = new.view();
    // What differs there is still named, and nothing else.
    assert_eq!(view["problems"], serde_json::json!([newer(&pages[2])]));
    assert_eq!(view["state"], "working");
    assert_eq!(view["deletionsWaiting"], 0);
    assert_eq!(new.objects().get(&list), Some(&before));
    new.assert_copied(&pages[2]);

    new.delete(&pages[2], RemovalKind::App);
    new.good_round();
    assert_eq!(new.view()["problems"], serde_json::json!([]));
    assert_eq!(files_of(&new, &old_set(&new)), [list]);

    // Today's list is another matter: somebody has to end that.
    let todays = format!("{}/list", CopiesLab::path(&new.current()));
    new.storage.place(&todays, b"another machine's", Some("aa"));
    new.app("later", &[("a", b"1")]);
    new.round();
    let problems = new.view()["problems"].clone();
    assert_eq!(problems[0]["code"], "list_changed", "{problems}");
    assert_eq!(problems[0]["pageId"], serde_json::Value::Null);
}

/// A list there that isn't the restored one any more keeps the whole folder.
#[test]
fn a_changed_app_stays_in_the_old_set() {
    let (_, new, pages) = restored();
    let old = old_set(&new);
    let row = new.store.copy_of(&old.name, &pages[1]).unwrap().unwrap();
    let folder = format!("{}/{}/", CopiesLab::path(&old), row.folder.unwrap());
    new.storage.change(&format!("{folder}list"), |list| {
        list.list_id = Some("0123456789abcdef0123456789abcdef".into());
    });
    for _ in 0..3 {
        new.round();
        new.a_day_passes();
    }
    let left = files_of(&new, &old);
    let set_list = format!("{}/list", CopiesLab::path(&old));
    assert!(left.len() > 2, "{left:?}");
    assert!(left
        .iter()
        .all(|name| name.starts_with(&folder) || *name == set_list));
    new.good_round();
}

/// DS-R725: a damaged app's old copy stays, and new apps are copied all the same.
#[test]
fn the_old_copy_of_a_damaged_app_stays() {
    let (old, pages) = super::three_apps();
    let row = old.copy(&pages[0]);
    let folder = format!(
        "{}/{}/",
        CopiesLab::path(&old.current()),
        row.folder.unwrap()
    );
    let last = &row.confirmed.unwrap().pieces.last().unwrap().name.clone();
    old.storage.remove(&format!("{folder}{last}")).unwrap();
    // Another folder without a list, which has no row here.
    let machine = NewMachine::beside(&old);
    let ran = machine.restore();
    assert_eq!(ran.exit(), crate::restore::Exit::NotWhole, "{}", ran.text());
    ran.says("Not whole:").says("back up to version 1");
    let new = machine.started();
    let set = old_set(&new);
    let fresh = new.app("fresh", &[("f", b"a new app")]);
    for _ in 0..3 {
        new.good_round();
        new.assert_copied(&fresh);
        new.assert_copied(&pages[0]);
        new.a_day_passes();
    }
    let left = files_of(&new, &set);
    let list = format!("{}/list", CopiesLab::path(&set));
    assert!(left.contains(&list) && left.len() == 4, "{left:?}");
    assert!(left
        .iter()
        .all(|name| name.starts_with(&folder) || *name == list));
    assert_eq!(new.view()["olderCopies"][0]["why"], "restored");
    // The operator gives it up: VAM forgets it and deletes nothing.
    new.put(|change| change.forget_older = vec![set.path()]);
    new.good_round();
    assert_eq!(files_of(&new, &set), left);
    assert_eq!(new.view()["olderCopies"], serde_json::json!([]));
}

/// DS-R725: a folder without a list has no row here, and keeps nobody else out of the new set.
#[test]
fn new_apps_are_copied_after_a_damaged_restore() {
    let (old, pages) = super::three_apps();
    let folder = |page: &String| {
        let set = CopiesLab::path(&old.current());
        format!("{set}/{}/", old.copy(page).folder.unwrap())
    };
    let (without_list, damaged) = (folder(&pages[0]), folder(&pages[1]));
    old.storage.remove(&format!("{without_list}list")).unwrap();
    old.storage.change(&format!("{damaged}list"), |list| {
        list.bytes.truncate(40);
    });
    let machine = NewMachine::beside(&old);
    assert_eq!(machine.restore().exit(), crate::restore::Exit::NotWhole);
    let new = machine.started();
    let set = old_set(&new);
    let before = files_of(&new, &set);
    let fresh = new.app("fresh", &[("f", b"a new app")]);
    for _ in 0..3 {
        new.good_round();
        new.assert_copied(&fresh);
        new.assert_copied(&pages[2]);
        new.a_day_passes();
    }
    assert_eq!(new.numbers().copied, 2);
    let left = files_of(&new, &set);
    let kept = before.iter().filter(|name| {
        name.starts_with(&without_list)
            || name.starts_with(&damaged)
            || name.matches('/').count() == 4
    });
    assert!(left.iter().eq(kept), "{left:?}");
}

/// DS-R721.
#[test]
fn a_password_that_can_only_read_shows_as_failing() {
    use vam_e2e::object_storage::Fault;
    let (old, _) = super::three_apps();
    old.storage.before(|request| {
        let writes = ["PUT", "DELETE", "POST"].contains(&request.method.as_str());
        writes.then(|| Fault::Answer(403, "AccessDenied".into()))
    });
    let machine = NewMachine::beside(&old);
    let ran = machine.restore();
    ran.whole().says("the old machine couldn't be told to stop");
    let new = machine.started();
    assert_eq!(new.status().state, "working");
    for _ in 0..3 {
        assert!(matches!(new.round(), Ended::Failed(_)));
        super::super::notice::look(&new.store, 30 * 60 * 1000);
    }
    let status = new.status();
    assert_eq!(status.state, "stopped");
    assert!(status.settings.enabled && status.last_error.is_some());
    let notices = "SELECT count(*) FROM notifications WHERE kind = 'copies.stopped'";
    assert!(new.ask::<i64>(notices) >= 1);
}

#[test]
fn a_restored_machine_isnt_stopped_by_its_own_note() {
    let (_, new, _) = restored();
    for _ in 0..2 {
        new.good_round();
    }
    assert_eq!(new.status().state, "working");
}

/// DS-R722, R723: of two machines restored from one set, the later one goes on.
#[test]
fn a_second_restore_stops_the_first_one() {
    let (old, first, pages) = restored();
    let machine = NewMachine::beside(&old);
    let ran = machine.restore();
    ran.whole().says("already brought back on another machine");
    let second = machine.started();
    let before = super::bytes(&first);
    assert!(matches!(first.round(), Ended::TakenOver));
    assert_eq!(super::bytes(&first), before);
    assert_eq!(first.status().state, "taken_over");
    second.good_round();
    second.assert_copied(&pages[0]);
}

/// Both read the set before either wrote its note: the first note wins, and the other machine
/// stops with its notice instead of waiting for ever.
#[test]
fn of_two_restores_one_goes_on() {
    let (old, first, _) = restored();
    let second = NewMachine::beside(&old);
    let note = format!("{}/taken-over", CopiesLab::path(&old.current()));
    let kept = old.storage.remove(&note).unwrap();
    // The second one reads the set without a note, and finds the first one's when it writes.
    let storage = old.storage.clone();
    let ran = second.run(
        |command| {
            command.watch = Arc::new(move |step| {
                if step == crate::restore::Step::Switched {
                    storage.place(&note, &kept.bytes, None);
                }
            });
        },
        |_| None,
    );
    ran.whole()
        .says("Copies: stopped. Another machine was restored");
    let second = second.started();
    assert_eq!(second.status().state, "taken_over");
    assert!(matches!(second.round(), Ended::Idle));
    first.good_round();
}
