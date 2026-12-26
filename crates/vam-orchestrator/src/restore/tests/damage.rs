//! Missing and damaged pieces, a storage that fails, and a full disk (DS-R708 to R712, R731, R732).

use std::collections::BTreeSet;
use std::os::unix::fs::PermissionsExt;
use std::sync::Mutex;

use super::super::test_lab::{NewMachine, Ran};
use super::super::Exit;
use super::*;

/// What a restore, and a rehearsal before it, find. Both have to say the same.
fn both(old: &CopiesLab) -> (NewMachine, Ran) {
    let machine = NewMachine::beside(old);
    let there = old.objects();
    let checked = machine.run(|command| command.options.check = true, |_| None);
    assert_eq!(old.objects(), there);
    assert!(tree(&machine.root).is_empty());
    let ran = machine.restore();
    assert_eq!(
        checked.exit(),
        ran.exit(),
        "{}\n{}",
        checked.text(),
        ran.text()
    );
    let lost = |ran: &Ran| -> BTreeSet<String> {
        let text = ran.text();
        let (_, lost) = text.rsplit_once("Not whole:").unwrap_or_default();
        let lines = lost.lines().skip(1);
        let lines = lines.take_while(|line| line.starts_with("  "));
        lines.map(str::to_string).collect()
    };
    assert_eq!(lost(&checked), lost(&ran));
    (machine, ran)
}

/// Every way to damage one file of the storage.
const WAYS: [fn(&CopiesLab, &str); 4] = [
    |old, name| {
        old.storage.remove(name).unwrap();
    },
    |old, name| {
        old.storage
            .change(name, |object| object.bytes.truncate(object.bytes.len() / 2));
    },
    |old, name| {
        old.storage.change(name, |object| {
            let middle = object.bytes.len() / 2;
            object.bytes[middle] ^= 1;
        });
    },
    |old, name| {
        old.storage.change(name, |object| object.bytes.push(0));
    },
];

/// DS-R710: each piece in turn, damaged in each way.
#[test]
fn a_bad_piece_costs_only_what_came_after_it() {
    let pieces = 3;
    for bad in 0..pieces {
        for way in WAYS {
            let (old, [bills, trips]) = old_machine();
            old.save(&bills, &[("a.db", b"bills three")]);
            old.good_round();
            let list = old.copy(&bills).confirmed.unwrap();
            assert_eq!(list.pieces.len(), pieces);
            let piece = &list.pieces[bad];
            way(
                &old,
                &format!("{}/{}", folder_path(&old, &bills), piece.name),
            );
            let (machine, ran) = both(&old);
            assert_eq!(ran.exit(), Exit::NotWhole);
            ran.says("bills (alice)");
            let new = machine.started();
            assert_eq!(new.data(&trips), old.data(&trips));
            if piece.from == 0 {
                // Never with empty data.
                assert!(new.row(&bills).is_none());
                ran.says("no version of its data is good");
                let page = new.store.get_page_any_owner(&bills).unwrap();
                assert!(page.is_none());
                continue;
            }
            ran.says(&format!("back up to version {}", piece.from));
            let kept = new.versions(&bills);
            assert_eq!(kept.first().unwrap().0, piece.from);
            assert_eq!(kept, old.versions(&bills)[pieces - bad..]);
        }
    }
}

/// DS-R711.
#[test]
fn good_data_comes_back_without_its_files() {
    for way in WAYS {
        let (old, [bills, _]) = old_machine();
        let files = old.copy(&bills).confirmed.unwrap().files.unwrap();
        way(
            &old,
            &format!("{}/{}", folder_path(&old, &bills), files.name),
        );
        let (machine, ran) = both(&old);
        assert_eq!(ran.exit(), Exit::NotWhole);
        ran.says("the data is back, its published files aren't");
        let new = machine.started();
        assert_eq!(new.data(&bills), old.data(&bills));
        // Its copy is named as not there, and nothing of it leaves the old set.
        new.round();
        let problems = new.view()["problems"].to_string();
        assert!(problems.contains(&bills), "{problems}");
    }
}

#[test]
fn a_publish_at_the_same_path_finds_the_data() {
    let (old, [bills, _]) = old_machine();
    let files = old.copy(&bills).confirmed.unwrap().files.unwrap();
    WAYS[0](
        &old,
        &format!("{}/{}", folder_path(&old, &bills), files.name),
    );
    let machine = NewMachine::beside(&old);
    assert_eq!(machine.restore().exit(), Exit::NotWhole);
    let new = machine.started();
    assert_eq!(new.lab.publish("bills", Some("data")), bills);
    assert_eq!(new.data(&bills), old.data(&bills));
    new.good_round();
    new.assert_copied(&bills);
}

/// DS-R729: several kinds of damage at once.
#[test]
fn check_and_restore_find_the_same_damage() {
    let (old, [bills, trips]) = old_machine();
    let notes = old.app("notes", &[("n", b"notes one")]);
    let plans = old.app("plans", &[("p", b"plans one")]);
    old.good_round();
    let place = |page: &str, name: &str| format!("{}/{name}", folder_path(&old, page));
    let list = |page: &str| old.copy(page).confirmed.unwrap();
    WAYS[2](&old, &place(&bills, &list(&bills).pieces[1].name));
    WAYS[0](&old, &place(&trips, "list"));
    WAYS[1](&old, &place(&notes, &list(&notes).files.unwrap().name));
    let (machine, ran) = both(&old);
    assert_eq!(ran.exit(), Exit::NotWhole);
    ran.says("Back: 3 apps");
    assert_eq!(machine.started().data(&plans), old.data(&plans));
}

/// DS-R732.
#[test]
fn each_app_folder_is_told_apart() {
    let (old, [bills, trips]) = old_machine();
    let notes = old.app("notes", &[("n", b"notes one")]);
    let gone = old.app("gone", &[("g", b"gone")]);
    old.good_round();
    let name = |page: &str| old.copy(page).folder.unwrap();
    let (bills_at, trips_at, gone_at) = (name(&bills), name(&trips), name(&gone));
    // Named without a list; named by nobody, so it is new; and removed with its files still there.
    old.storage
        .remove(&format!("{}/list", folder_path(&old, &bills)));
    edit_set(&old, |list| {
        list.apps.retain(|app| *app != trips_at && *app != gone_at);
        list.removed_apps.push(gone_at.clone());
    });
    let (machine, ran) = both(&old);
    assert_eq!(ran.exit(), Exit::NotWhole);
    ran.says(&format!("No list: folder {bills_at}"));
    ran.says(&format!("Folder {bills_at}: no list, not back"));
    let new = machine.started();
    assert_eq!(new.data(&trips), old.data(&trips));
    assert_eq!(new.data(&notes), old.data(&notes));
    assert!(new.row(&bills).is_none() && new.row(&gone).is_none());
}

/// DS-R731: the damage is shown first, and a "no" leaves everything as it was.
#[test]
fn damage_is_shown_before_the_switch() {
    let (old, [bills, _]) = old_machine();
    let list = old.copy(&bills).confirmed.unwrap();
    let last = &list.pieces.last().unwrap().name;
    old.storage
        .remove(&format!("{}/{last}", folder_path(&old, &bills)));
    let machine = NewMachine::beside(&old).with_admin("setup", "setup");
    let (before, there) = (all_of(&machine), old.objects());
    let ran = machine.run(
        |_| (),
        |question| question.contains("the rest").then(|| "no".into()),
    );
    assert_eq!(ran.exit(), Exit::Failure);
    ran.says("Not everything can come back")
        .says("back up to version 1");
    assert_eq!(old.objects(), there);
    let mut after = all_of(&machine);
    // The database was there before, and nothing in it changed.
    after.retain(|path, _| before.contains_key(path) || !path.to_string_lossy().contains("chunks"));
    assert_eq!(after, before);
    assert_eq!(machine.restore().exit(), Exit::NotWhole);
}

#[test]
fn a_storage_that_fails_is_not_damage() {
    let faults = [
        Fault::Silence,
        Fault::Answer(503, "SlowDown".into()),
        Fault::Answer(403, "AccessDenied".into()),
        Fault::Answer(404, "NoSuchBucket".into()),
    ];
    for fault in faults {
        let (old, _) = old_machine();
        let machine = NewMachine::beside(&old);
        // For good, from the first piece on.
        let bad = fault.clone();
        old.storage.before(move |request| {
            let list = request.key.is_empty() || request.key.ends_with("list");
            let note = request.key.ends_with("taken-over");
            (!list && !note).then(|| bad.clone())
        });
        let ran = machine.restore();
        assert_eq!(ran.exit(), Exit::Unreachable, "{fault:?}: {}", ran.text());
        assert!(!ran.text().contains("Not whole"));
        ran.says("empty again");
        assert!(!machine.machine().has_marker().unwrap());
        // Now and then: it is only slower.
        let count = Mutex::new(0);
        old.storage.before(move |request| {
            let mut count = count.lock().unwrap();
            *count += 1;
            let piece = !request.key.ends_with("list") && !request.key.is_empty();
            (piece && *count % 2 == 0).then(|| fault.clone())
        });
        let ran = machine.restore();
        old.storage.no_hook();
        ran.whole();
    }
}

/// DS-R712.
#[test]
fn a_list_that_is_replaced_while_read_is_not_damage() {
    let (old, [bills, trips]) = old_machine();
    let machine = NewMachine::beside(&old);
    // A round of the old machine between two apps: it replaces a list and removes pieces.
    let ran = restore_while(&machine, Step::AppBuilt, || {
        old.save(&trips, &[("t", b"trips two")]);
        // Every piece of this one is removed, and others take their place.
        old.delete(&bills, RemovalKind::Data);
        old.save(&bills, &[("a.db", b"bills three")]);
        old.good_round();
    });
    ran.whole().says("still sending");
    let new = machine.started();
    assert_eq!(new.data(&trips), old.data(&trips));
    assert_eq!(new.data(&bills), old.data(&bills));
}

#[test]
fn an_old_machine_that_still_sends_is_named() {
    for cut in [None, Some(Step::Switched), Some(Step::Finished)] {
        let (old, [bills, _]) = old_machine();
        let machine = NewMachine::beside(&old);
        let act = || {
            old.save(&bills, &[("a.db", b"bills three")]);
            old.app("late", &[("l", b"a late app")]);
            old.good_round();
        };
        match cut {
            None => {
                let ran = restore_while(&machine, Step::Switched, act);
                ran.whole().says("sent newer data").says("sent new apps");
            }
            Some(step) => {
                cut_at(&machine, step);
                act();
                machine.restore().whole();
            }
        }
        let new = machine.started();
        for _ in 0..3 {
            new.round();
            new.a_day_passes();
        }
        let problems = new.view()["problems"].to_string();
        assert!(problems.contains("newer_in_old_copy") && problems.contains(&bills));
        let notices: i64 =
            new.ask("SELECT count(*) FROM notifications WHERE title LIKE 'Newer app data%'");
        assert!(notices >= 1);
        // The old copy keeps what only it has.
        let place = format!("{}/list", folder_path(&old, &bills));
        assert!(old.objects().contains_key(&place), "{cut:?}");
        assert_eq!(new.status().state, "working");
    }
}

/// DS-R712: an app that went on the old machine is named also when VAM finds out alone, and an app
/// with newer data there leaves the old copy with a person's delete here (DS-R725).
#[test]
fn a_late_look_names_what_went_and_a_delete_here_reaches_it() {
    let (old, [bills, trips]) = old_machine();
    let machine = NewMachine::beside(&old);
    cut_at(&machine, Step::Switched);
    old.save(&bills, &[("a.db", b"bills three")]);
    old.delete(&trips, RemovalKind::App);
    old.good_round();
    machine.restore().whole();
    let new = machine.started();
    for _ in 0..3 {
        new.round();
        new.a_day_passes();
    }
    let problems = || new.view()["problems"].to_string();
    assert!(problems().contains(&bills) && problems().contains(&trips));
    let folder = format!("{}/", folder_path(&old, &bills));
    let left = || old.objects().keys().any(|key| key.starts_with(&folder));
    assert!(left());
    new.delete(&bills, RemovalKind::Data);
    new.delete(&trips, RemovalKind::App);
    for _ in 0..3 {
        new.round();
        new.a_day_passes();
    }
    assert!(!left());
    assert!(!problems().contains(&bills) && !problems().contains(&trips));
    assert_eq!(new.status().state, "working");
}

/// DS-R722: another machine that brings the same copies back meanwhile is asked about.
#[test]
fn a_note_that_comes_while_the_copies_are_read_is_shown() {
    let (old, _) = old_machine();
    let first = NewMachine::beside(&old);
    let second = NewMachine::beside(&old);
    let ran = restore_while(&second, Step::AppBuilt, || {
        first.restore().whole();
    });
    ran.whole()
        .says("Another machine brought these copies back while they were read")
        .says("already brought back on another machine");
}

/// DS-R732: what was built for an app that doesn't come back after all is no file of this machine.
#[test]
fn an_app_that_is_left_out_leaves_no_files() {
    let (old, [bills, trips]) = old_machine();
    old.publish_again(&trips, &[("only-here.css", b"mark-of-trips")]);
    old.good_round();
    let holds = |machine: &NewMachine| {
        let mut all = all_of(machine).into_values();
        all.any(|bytes| crate::copies::test_lab::holds(&bytes, "mark-of-trips"))
    };
    let machine = NewMachine::beside(&old);
    machine.restore().whole();
    assert!(holds(&machine));
    // Of two apps with one address the one made later comes back.
    edit_app(&old, &bills, |list| list.page.created_at += 100);
    edit_app(&old, &trips, |list| {
        list.page.path = "apps/bills/page.json".into()
    });
    let machine = NewMachine::beside(&old);
    assert_eq!(machine.restore().exit(), Exit::NotWhole);
    assert!(!holds(&machine));
    let new = machine.started();
    assert_eq!(new.data(&bills), old.data(&bills));
}

// ---- the disk ----------------------------------------------------------------------------------

#[test]
fn a_full_disk_is_refused_before_anything_changed() {
    let (old, _) = old_machine();
    let machine = NewMachine::beside(&old);
    let ran = machine.run(|command| command.keep_free = 1 << 60, |_| None);
    assert_eq!(ran.exit(), Exit::Failure);
    ran.says("The disk has").says("Nothing was changed");
    assert!(all_of(&machine).is_empty());
}

#[test]
fn nobody_else_can_read_the_work_folder() {
    let (old, _) = old_machine();
    let machine = NewMachine::beside(&old);
    cut_at(&machine, Step::LookedAgain);
    let work = machine.machine().work_dir();
    let mode = |path: &std::path::Path| {
        std::fs::symlink_metadata(path)
            .unwrap()
            .permissions()
            .mode()
            & 0o777
    };
    assert_eq!(mode(&work), 0o700);
    let histories = std::fs::read_dir(work.join("data-sets")).unwrap();
    for file in histories.map(|entry| entry.unwrap().path()) {
        if file.is_file() {
            assert_eq!(mode(&file), 0o600, "{}", file.display());
        }
    }
    machine.restore().whole();
    assert!(!work.exists());
}
