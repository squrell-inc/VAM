//! An app that has its own place comes back in one, and a copy from before the move brings it back
//! in its old workspace (team-apps TA-R24, TA-R25).

use std::sync::Arc;

use super::*;

/// The agent and the App of a workspace, and the app whose place it is.
fn home(lab: &CopiesLab, space: &str) -> String {
    lab.ask(&format!(
        "SELECT quote(agent_urn) || ' ' || quote(app_id) || ' ' || quote(app_place_of)
         FROM spaces WHERE space_id = '{space}'"
    ))
}

fn space_of(lab: &CopiesLab, page: &str) -> String {
    lab.ask(&format!(
        "SELECT space_id FROM pages WHERE page_id = '{page}'"
    ))
}

#[test]
fn a_moved_app_comes_back_in_its_own_place() {
    let (old, [bills, trips]) = old_machine();
    let place = old.move_out(&bills, Arc::new(|_| true));
    old.save(&bills, &[("a.db", b"bills three")]);
    old.good_round();
    let machine = NewMachine::beside(&old).with_admin("setup", "setup");
    machine.restore().whole();
    let new = machine.started();

    let as_made = format!("NULL NULL '{bills}'");
    assert_eq!(space_of(&new, &bills), place);
    assert_eq!(home(&new, &place), as_made);
    assert_eq!(new.data(&bills), old.data(&bills));
    let layout = &new.layout;
    let manager = ManifestManager::new(layout.clone(), ChunkStore::new(layout.clone()));
    assert!(manager.read_head(&place).unwrap().is_none());
    assert!(manager.read_head(SPACE).unwrap().is_some());
    assert_eq!(space_of(&new, &trips), SPACE);

    // Its next copy has the mark again.
    new.good_round();
    let opened = new.open();
    assert!(opened.apps[&bills].list.workspace.app_place);
    assert!(!opened.apps[&trips].list.workspace.app_place);

    // One more start fills no agent and no App in.
    let new = new.restarted();
    assert_eq!(home(&new, &place), as_made);
}

#[test]
fn a_copy_from_before_the_move_brings_the_app_back_to_its_workspace() {
    let (old, [bills, _]) = old_machine();
    let then = old.data(&bills);
    old.turn_off();
    old.move_out(&bills, Arc::new(|_| true));
    old.save(&bills, &[("a.db", b"bills three")]);
    let machine = NewMachine::beside(&old).with_admin("setup", "setup");
    machine.restore().whole();
    let new = machine.started();

    assert_eq!(space_of(&new, &bills), SPACE);
    assert!(home(&new, SPACE).ends_with(" NULL"));
    let audience: String = new.ask(&format!(
        "SELECT audience FROM pages WHERE page_id = '{bills}'"
    ));
    assert_eq!(audience, "owner");
    assert_eq!(new.data(&bills), then);
}

/// An agent can't publish into the app's own place, so the report doesn't say that it will.
#[test]
fn a_moved_app_without_its_files_is_not_said_to_open_again_by_a_publish() {
    let (old, [bills, _]) = old_machine();
    old.move_out(&bills, Arc::new(|_| true));
    old.good_round();
    let files = old.copy(&bills).confirmed.unwrap().files.unwrap();
    let folder = super::folder_path(&old, &bills);
    old.storage.remove(&format!("{folder}/{}", files.name));
    let machine = NewMachine::beside(&old).with_admin("setup", "setup");
    let ran = machine.restore();
    assert_eq!(ran.exit(), Exit::NotWhole);
    ran.says(
        "the data is back, its published files aren't. It can't be opened again yet: \
         publishing to a shared app isn't possible yet.",
    );
    assert!(!ran.text().contains("publishes it at the same address"));
}
