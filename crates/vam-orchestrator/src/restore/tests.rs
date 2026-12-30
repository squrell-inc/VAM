//! What a restore brings back, what it refuses, and what it leaves alone (DS7).

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use super::test_lab::NewMachine;
use super::{Exit, Step};
use crate::copies::test_lab::{tree, CopiesLab};
use crate::data_sets::removals::RemovalKind;
use crate::data_sets::tests::SPACE;
use vam_e2e::object_storage::Fault;
use vam_storage::copy_format::{AppList, SetList, Stored};
use vam_storage::{ChunkStore, ManifestManager};

mod app_place;
mod choosing;
mod damage;
mod equal;
mod kill;
mod on_a_machine;
mod people;

/// A machine with two apps in the copies, one with several versions, and an org admin.
fn old_machine() -> (CopiesLab, [String; 2]) {
    let old = CopiesLab::with_copies();
    old.sql("UPDATE users SET role = 'org_admin' WHERE user_id = 'alice'");
    let bills = old.app("bills", &[("a.db", b"bills one"), ("b/c.json", b"{}")]);
    let trips = old.app("trips", &[("t", b"trips one")]);
    old.good_round();
    old.save(&bills, &[("a.db", b"bills two")]);
    old.good_round();
    (old, [bills, trips])
}

#[test]
fn everything_comes_back() {
    let (old, pages) = old_machine();
    let machine = NewMachine::beside(&old).with_admin("setup", "setup");
    let ran = machine.restore();
    ran.whole().says("Back: 2 apps, 1 person, 3 versions");
    ran.says("Admin key: vam_sk_")
        .says("own admin \"setup\" goes");
    let again = machine.restore();
    assert_eq!(again.exit(), Exit::Refused);
    again.says("This machine isn't empty");
    let new = machine.started();
    for page in &pages {
        assert_eq!(new.data(page), old.data(page));
        assert_eq!(new.versions(page), old.versions(page));
    }
    let people: String =
        new.ask("SELECT group_concat(user_id) FROM users WHERE tenant_id = user_id");
    assert!(
        people.contains("alice") && !people.contains("setup"),
        "{people}"
    );
    new.good_round();
    for page in &pages {
        new.assert_copied(page);
    }
}

/// FA-R39, DS-R716. The workspace made again has no `page.json` of an app made of files, else
/// its next publish would be refused. An old app keeps its own.
#[test]
fn a_restored_workspace_gets_no_page_json_of_an_app_made_of_files() {
    let (old, [bills, _]) = old_machine();
    old.sql(&format!(
        "UPDATE pages SET path = 'apps/bills/app.blocks' WHERE page_id = '{bills}'"
    ));
    old.publish_again(&bills, &[("app.blocks", b"root = Page(\"Bills\", [])")]);
    old.good_round();
    let machine = NewMachine::beside(&old).with_admin("setup", "setup");
    machine.restore().whole();
    let new = machine.started();

    let layout = &new.layout;
    let manager = ManifestManager::new(layout.clone(), ChunkStore::new(layout.clone()));
    let head = manager.read_head(SPACE).unwrap().unwrap();
    let held = manager.get_manifest(SPACE, &head).unwrap();
    let held: Vec<&str> = held.files.iter().map(|file| file.path.as_str()).collect();
    assert!(
        held.contains(&"workspace/apps/bills/app.blocks"),
        "{held:?}"
    );
    assert!(
        !held.contains(&"workspace/apps/bills/page.json"),
        "{held:?}"
    );
    assert!(held.contains(&"workspace/apps/trips/page.json"), "{held:?}");
}

/// Where today's set of `old` lies in the pretend storage.
fn set_path(old: &CopiesLab) -> String {
    CopiesLab::path(&old.current())
}

fn folder_path(old: &CopiesLab, page: &str) -> String {
    format!("{}/{}", set_path(old), old.copy(page).folder.unwrap())
}

fn read_set(old: &CopiesLab) -> SetList {
    let there = old
        .objects()
        .remove(&format!("{}/list", set_path(old)))
        .unwrap();
    let stored = Stored {
        bytes: &there.bytes,
        list_id: there.list_id.as_deref().unwrap(),
    };
    SetList::open(stored, &old.key, &old.current().name).unwrap()
}

/// Replaces the list of people and apps, locked and signed as VAM does it.
fn edit_set(old: &CopiesLab, change: impl FnOnce(&mut SetList)) {
    let mut list = read_set(old);
    change(&mut list);
    let bytes = list
        .make(&old.key.lock_key(), &old.key.check_code())
        .unwrap();
    let place = format!("{}/list", set_path(old));
    old.storage.place(&place, &bytes, Some(&list.list_id));
}

/// The same for the list of an app.
fn edit_app(old: &CopiesLab, page: &str, change: impl FnOnce(&mut AppList)) {
    let place = format!("{}/list", folder_path(old, page));
    let there = old.objects().remove(&place).unwrap();
    let stored = Stored {
        bytes: &there.bytes,
        list_id: there.list_id.as_deref().unwrap(),
    };
    let folder = old.copy(page).folder.unwrap();
    let mut list = AppList::open(stored, &old.key, &read_set(old), &folder).unwrap();
    change(&mut list);
    let bytes = list
        .make(&old.key.lock_key(), &old.key.check_code())
        .unwrap();
    old.storage.place(&place, &bytes, Some(&list.list_id));
}

/// Everything of a machine except the lock, which stays.
fn all_of(machine: &NewMachine) -> std::collections::BTreeMap<std::path::PathBuf, Vec<u8>> {
    let mut all = tree(&machine.root);
    all.retain(|path, _| !path.ends_with("vamd.lock"));
    all
}

// ---- the four rules whose tests came first -----------------------------------------------------

/// DS-R713.
#[test]
fn the_first_admin_stays_when_no_restored_admin_can_sign_in() {
    let cases = [
        "UPDATE users SET role = 'member'",
        "UPDATE users SET password_hash = NULL",
        "UPDATE users SET deactivated_at = 5",
    ];
    for change in cases {
        let (old, _) = old_machine();
        old.sql(&format!("{change} WHERE user_id = 'alice'"));
        old.good_round();
        for step in [Step::Moved, Step::KeyForced, Step::Switched, Step::Finished] {
            let machine = NewMachine::beside(&old).with_admin("setup", "setup");
            cut_at(&machine, step);
            let ran = machine.restore();
            ran.whole();
            // In the question or, when that was before the cut, in the final list.
            ran.says("own admin \"setup\" stays");
            let new = machine.started();
            let hash: String = new.ask("SELECT password_hash FROM users WHERE user_id = 'setup'");
            assert_eq!(hash, "made-here", "{change}");
            assert_eq!(
                new.ask::<i64>("SELECT count(*) FROM users WHERE user_id = 'alice'"),
                1
            );
        }
        // The same name in the copies: refused, and nothing changes.
        for (id, name) in [("setup", "Alice"), ("alice", "setup")] {
            let machine = NewMachine::beside(&old).with_admin(id, name);
            let before = tree(&machine.root);
            let ran = machine.restore();
            assert_eq!(ran.exit(), Exit::Refused, "{}", ran.text());
            ran.says("Set this machine up again with another name for its admin");
            let mut after = tree(&machine.root);
            after.retain(|path, _| !path.ends_with("vamd.lock"));
            assert_eq!(after, before);
        }
    }
}

/// Runs a restore that dies at `step`, as a kill would do it.
fn cut_at(machine: &NewMachine, step: Step) {
    let died = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        machine.run(
            |command| {
                command.watch = Arc::new(move |now| {
                    if now == step {
                        std::panic::resume_unwind(Box::new("cut"));
                    }
                });
            },
            |_| None,
        )
    }));
    assert!(died.is_err(), "{step:?} never came");
}

/// Does something on the old machine once, when the restore is at `step`.
fn restore_while(
    machine: &NewMachine,
    step: Step,
    act: impl Fn() + Send + Sync,
) -> super::test_lab::Ran {
    let done = AtomicBool::new(false);
    std::thread::scope(|scope| {
        let (tell, told) = std::sync::mpsc::channel::<std::sync::mpsc::Sender<()>>();
        scope.spawn(|| {
            for back in told {
                act();
                back.send(()).unwrap();
            }
        });
        let done = &done;
        let tell = std::sync::Mutex::new(tell);
        let hit = Arc::new(AtomicBool::new(false));
        let hit_here = hit.clone();
        let ran = machine.run(
            |command| {
                command.watch = Arc::new(move |now| {
                    if now == step && !hit_here.swap(true, Ordering::SeqCst) {
                        let (back, wait) = std::sync::mpsc::channel();
                        tell.lock().unwrap().send(back).unwrap();
                        wait.recv().unwrap();
                    }
                });
            },
            |_| None,
        );
        done.store(hit.load(Ordering::SeqCst), Ordering::SeqCst);
        ran
    })
}

/// DS-R712. The list of an app is gone after the restore read it: that is no delete.
#[test]
fn a_missing_list_is_never_called_a_delete() {
    for cut in [None, Some(Step::Switched), Some(Step::Finished)] {
        let (old, [bills, trips]) = old_machine();
        let machine = NewMachine::beside(&old);
        let folder = old.copy(&bills).folder.unwrap();
        let list = format!("{}/{folder}/list", CopiesLab::path(&old.current()));
        let remove = || {
            old.storage.remove(&list).unwrap();
        };
        let ran = match cut {
            None => restore_while(&machine, Step::Switched, remove),
            Some(step) => {
                cut_at(&machine, step);
                remove();
                machine.restore()
            }
        };
        ran.whole();
        assert!(!ran.text().contains("were deleted"), "{}", ran.text());
        if cut.is_none() {
            ran.says("no longer in the old copy").says(&bills);
        }
        let new = machine.started();
        for _ in 0..2 {
            new.round();
            new.a_day_passes();
        }
        // It is copied anew, and nothing here was deleted.
        new.assert_copied(&bills);
        new.assert_copied(&trips);
        let old_row = new
            .store
            .copy_of(&old.current().name, &bills)
            .unwrap()
            .unwrap();
        assert_eq!(old_row.restored_whole, Some(false));
        assert!(old_row.removal.is_none() && !old_row.files_gone);
    }
}

#[test]
fn an_app_deleted_on_the_old_machine_meanwhile_is_named() {
    let (old, [bills, _]) = old_machine();
    let machine = NewMachine::beside(&old);
    let ran = restore_while(&machine, Step::Switched, || {
        old.delete(&bills, RemovalKind::App);
        old.round();
    });
    ran.whole()
        .says("were deleted on the old machine")
        .says(&bills);
    assert!(!ran.text().contains("no longer in the old copy"));
}
