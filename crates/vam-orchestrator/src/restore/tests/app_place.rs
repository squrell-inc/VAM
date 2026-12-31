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

/// Passes the moved app `bills` of alice on to bob (team-apps TA-R200).
fn pass_to_bob(lab: &CopiesLab, page: &str) {
    let role = crate::users::UserRole::Publisher;
    lab.store.create_user_with_role("bob", "bob", role).unwrap();
    // Only an app made of files is passed on, and the lab's apps are the other kind.
    let path = |to: &str| {
        lab.sql(&format!(
            "UPDATE pages SET path = 'apps/bills/{to}' WHERE page_id = '{page}'"
        ))
    };
    path("app.blocks");
    let changes = crate::page_data::turn::Changes {
        store: lab.store.clone(),
        layout: lab.layout.clone(),
        queues: Box::leak(Box::default()),
        machines: crate::app_idle::made_up::Machines::stuck(),
    };
    let ask = crate::app_owner::PassOn {
        page_id: page.to_string(),
        by: "alice".into(),
        to: "bob".into(),
        admin: false,
    };
    lab.rt.block_on(changes.pass_on(ask)).unwrap();
    path("page.json");
}

/// The owner as the page, its place and its data name them.
fn owners(lab: &CopiesLab, page: &str) -> String {
    lab.ask(&format!(
        "SELECT p.owner_user_id || ' ' || s.owner_user_id || ' ' || d.owner_user_id
         FROM pages p JOIN spaces s ON s.space_id = p.space_id
         JOIN data_sets d ON d.page_id = p.page_id WHERE p.page_id = '{page}'"
    ))
}

/// TA-R210: the next copy has the new owner, and a restore brings the app back as theirs.
#[test]
fn a_passed_on_app_comes_back_with_its_new_owner() {
    let (old, [bills, _]) = old_machine();
    old.move_out(&bills, Arc::new(|_| true));
    old.good_round();
    pass_to_bob(&old, &bills);
    old.good_round();
    let machine = NewMachine::beside(&old).with_admin("setup", "setup");
    machine.restore().whole();
    let new = machine.started();

    assert_eq!(owners(&new, &bills), "bob bob bob");
    assert_eq!(new.data(&bills), old.data(&bills));
}

/// TA-R210: a copy from before brings back the owner of then.
#[test]
fn a_copy_from_before_a_pass_on_brings_back_the_owner_of_then() {
    let (old, [bills, _]) = old_machine();
    old.move_out(&bills, Arc::new(|_| true));
    old.good_round();
    old.turn_off();
    pass_to_bob(&old, &bills);
    let machine = NewMachine::beside(&old).with_admin("setup", "setup");
    machine.restore().whole();
    let new = machine.started();

    assert_eq!(owners(&new, &bills), "alice alice alice");
}

/// An operator's app in its own place comes back there, the new machine's operator's, with the
/// levels that the operator gave.
#[test]
fn an_operators_moved_app_comes_back_in_its_place_with_its_levels() {
    let (old, [bills, _]) = old_machine();
    for table in ["spaces", "pages", "data_sets"] {
        old.sql(&format!("UPDATE {table} SET owner_user_id = 'operator'"));
    }
    let role = crate::users::UserRole::Publisher;
    old.store.create_user_with_role("bob", "bob", role).unwrap();
    let place = old.move_out(&bills, Arc::new(|_| true));
    let to = crate::page_share::Audience {
        audience: "users".into(),
        org_level: None,
        people: vec![("bob".to_string(), Some(crate::page_share::Level::Use)).into()],
    };
    assert!(old
        .store
        .save_page_audience("operator", &bills, &to)
        .unwrap());
    old.good_round();
    let machine = NewMachine::beside(&old).with_admin("setup", "setup");
    machine
        .restore()
        .whole()
        .says("This machine's operator owns them.");
    let new = machine.started();

    assert_eq!(space_of(&new, &bills), place);
    assert_eq!(home(&new, &place), format!("NULL NULL '{bills}'"));
    assert_eq!(owners(&new, &bills), "operator operator operator");
    let bob = crate::app_call::let_in(&new.store, &bills, "bob", crate::page_share::Level::Use);
    assert!(bob.is_ok(), "{:?}", bob.err().map(|r| r.body));
    assert_eq!(new.data(&bills), old.data(&bills));
}
