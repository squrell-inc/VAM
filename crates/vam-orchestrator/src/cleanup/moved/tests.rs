//! What an app that moved into its own place left behind, and what is left of it once it or its
//! old workspace is deleted (team-apps TA-R15, TA-R18 and TA-R20): on the node of the clean-up's
//! tests, moved by a real share.

use vam_storage::{ChunkStore, ManifestFile, ManifestManager, MerkleManifest};

use super::super::tests::{damage, share, Bench};
use crate::app_retention::removing::{Remover, Step as Removing};
use crate::data_sets::removals::{Asker, RemovalKind};
use crate::data_sets::tests::{files, Files, SPACE};
use crate::page_data::{Changer, Step};

const SECRET: &[u8] = b"IBAN of alice";
const DATA: &str = "apps/bills/data/a";

/// The second of the move.
fn moved_at(bench: &Bench) -> i64 {
    bench.count("SELECT made_at FROM app_copies")
}

/// A saved file list of a workspace that was made at this second.
fn list_at(bench: &Bench, space: &str, all: &Files, at: i64) -> String {
    let chunks = ChunkStore::new(bench.layout.clone());
    let mut list = MerkleManifest::new(space.to_string(), None);
    list.created_at = at.to_string();
    for (path, (bytes, mode)) in all {
        list.files.push(ManifestFile {
            path: format!("workspace/{path}"),
            size_bytes: bytes.len() as u64,
            mode_permissions: *mode,
            chunks: vec![chunks.put_chunk(bytes).unwrap()],
        });
    }
    let manifests = ManifestManager::new(bench.layout.clone(), chunks);
    manifests.commit_manifest(&list).unwrap()
}

fn has_list_in(bench: &Bench, space: &str, name: &str) -> bool {
    bench.layout.manifest_path(space, name).exists()
}

fn links(bench: &Bench) -> i64 {
    bench.count("SELECT COUNT(*) FROM app_copies")
}

fn places(bench: &Bench) -> i64 {
    bench.count("SELECT COUNT(*) FROM spaces WHERE app_place_of IS NOT NULL")
}

fn alice() -> Asker {
    Asker {
        user_id: "alice".into(),
        as_admin: false,
    }
}

fn page_is_there(bench: &Bench, page: &str) -> bool {
    bench.store.get_page_any_owner(page).unwrap().is_some()
}

/// A session that ran in a place and is over, with its folder.
fn session_in(bench: &Bench, place: &str) -> std::path::PathBuf {
    bench.sql(&format!(
        "INSERT INTO sessions (session_id, desired_state, observed_state, vm_id, workspace_id,
             storage_profile_id, created_at, updated_at, origin)
         VALUES ('sess-in-place', 'TERMINATED', 'TERMINATED', 'vm', '{place}', 'p', 0, 0, 'app')"
    ));
    let dir = bench.layout.session_dir("sess-in-place");
    std::fs::create_dir_all(dir.join("materialized/workspace")).unwrap();
    std::fs::write(dir.join("materialized/workspace/left"), SECRET).unwrap();
    dir
}

// ---- TA-R18 ----

#[test]
fn an_old_save_of_a_moved_app_goes_after_30_days() {
    let bench = Bench::new();
    share(&bench);
    bench.days(29);
    assert!(bench.has_list(&bench.old_list));
    bench.days(1);
    assert!(!bench.has_list(&bench.old_list));
    // By the link the old folder is still known as the app's.
    assert_eq!(links(&bench), 1);
    let data = [("a".to_string(), SECRET.to_vec())];
    assert_eq!(bench.newest(&bench.page), data);
}

#[test]
fn a_damaged_history_keeps_the_old_save_of_a_moved_app() {
    let bench = Bench::new();
    share(&bench);
    damage(&bench, &bench.page);
    bench.days(40);
    assert!(bench.has_list(&bench.old_list));
    assert!(bench.has_piece(SECRET));
    assert_eq!(links(&bench), 1);
}

#[test]
fn a_save_made_after_the_move_stays() {
    let bench = Bench::new();
    share(&bench);
    // An agent of the old workspace writes its own file under the old name.
    let at = moved_at(&bench) + 10;
    let after = list_at(&bench, SPACE, &files(&[(DATA, b"mine")]), at);
    bench.days(40);
    assert!(!bench.has_list(&bench.old_list));
    assert!(bench.has_list(&after));
    assert!(bench.has_piece(b"mine"));

    // Nor does a delete of the app's data take it.
    let delete = Bench::new();
    share(&delete);
    let at = moved_at(&delete) + 10;
    let after = list_at(&delete, SPACE, &files(&[(DATA, b"mine")]), at);
    delete.delete(&delete.page, RemovalKind::Data);
    delete.days(40);
    assert!(!delete.has_list(&delete.old_list));
    assert!(delete.has_list(&after));
}

#[test]
fn another_app_at_the_same_folder_is_judged_apart() {
    let bench = Bench::new();
    share(&bench);
    bench.sql("UPDATE app_copies SET made_at = made_at - 100");
    let new = bench.publish("bills", Some("data"));
    assert_ne!(new, bench.page);
    let at = moved_at(&bench);
    bench.sql(&format!(
        "UPDATE pages SET created_at = {at} + 5 WHERE page_id = '{new}'"
    ));
    // The old save is from before the move; one is from after it, with the new app's data.
    let old = list_at(&bench, SPACE, &files(&[(DATA, SECRET)]), at - 1);
    let head = list_at(&bench, SPACE, &files(&[(DATA, b"new one")]), at + 10);
    let manifests =
        ManifestManager::new(bench.layout.clone(), ChunkStore::new(bench.layout.clone()));
    manifests.write_head(SPACE, &head).unwrap();
    bench.move_all();
    let after = list_at(&bench, SPACE, &files(&[(DATA, b"new one")]), at + 20);
    bench.pass();
    bench.delete(&new, RemovalKind::App);
    bench.pass();
    // The delete takes the new app's saves and none of the moved app's before their time.
    assert!(!bench.has_list(&after));
    assert!(bench.has_list(&old));
    assert!(page_is_there(&bench, &bench.page));
}

#[test]
fn deleting_the_data_or_the_app_takes_the_old_saves_at_the_next_pass() {
    for kind in [RemovalKind::Data, RemovalKind::App] {
        let bench = Bench::new();
        let copy = bench.disk_copy("snap-1");
        share(&bench);
        bench.pass();
        assert!(bench.has_list(&bench.old_list), "{kind:?}");
        bench.delete(&bench.page, kind);
        bench.pass();
        assert!(!bench.has_list(&bench.old_list), "{kind:?}");
        assert!(!copy.exists(), "{kind:?}");
        bench.days(2);
        assert!(!bench.has_piece(SECRET), "{kind:?}");
        assert_eq!(bench.count("SELECT COUNT(*) FROM data_removals"), 0);
        let deleted = kind == RemovalKind::App;
        assert_eq!(links(&bench), i64::from(!deleted), "{kind:?}");
        assert_eq!(places(&bench), i64::from(!deleted), "{kind:?}");
    }
}

/// Passes the moved app `bills` of alice on to bob (team-apps TA-R200).
fn pass_to_bob(bench: &Bench) {
    let role = crate::users::UserRole::Publisher;
    bench
        .store
        .create_user_with_role("bob", "bob", role)
        .unwrap();
    // Only an app made of files is passed on, and the bench's app is the other kind.
    let path = |to: &str| {
        bench.sql(&format!(
            "UPDATE pages SET path = 'apps/bills/{to}' WHERE page_id = '{}'",
            bench.page
        ))
    };
    path("app.blocks");
    let changes = crate::page_data::turn::Changes {
        store: bench.node.store.clone(),
        layout: bench.layout.clone(),
        queues: Box::leak(Box::default()),
        machines: crate::app_idle::made_up::Machines::stuck(),
    };
    let ask = crate::app_owner::PassOn {
        page_id: bench.page.clone(),
        by: "alice".into(),
        to: "bob".into(),
        admin: false,
    };
    let runtime = tokio::runtime::Runtime::new().unwrap();
    runtime.block_on(changes.pass_on(ask)).unwrap();
    path("page.json");
}

/// The old saves are in a workspace of the owner before, and a delete by the new one reaches them.
#[test]
fn a_new_owners_delete_of_the_data_takes_the_old_saves_of_the_owner_before() {
    let bench = Bench::new();
    let copy = bench.disk_copy("snap-1");
    share(&bench);
    pass_to_bob(&bench);
    bench.pass();
    assert!(bench.has_list(&bench.old_list));
    let bob = Asker {
        user_id: "bob".into(),
        as_admin: false,
    };
    let changer = Changer::new(&bench.node.lab.store, &bench.layout);
    changer
        .delete(&bench.page, RemovalKind::Data, &bob)
        .unwrap();
    bench.pass();
    assert!(!bench.has_list(&bench.old_list));
    assert!(!copy.exists());
    bench.days(2);
    assert!(!bench.has_piece(SECRET));
    assert_eq!(bench.count("SELECT COUNT(*) FROM data_removals"), 0);
}

/// Writes down in which second a disk copy was made.
fn made_at(disk: &std::path::Path, at: i64) {
    let meta = serde_json::json!({ "workspace_id": SPACE, "created_at": at });
    std::fs::write(disk.with_file_name("meta.json"), meta.to_string()).unwrap();
}

#[test]
fn a_disk_copy_made_after_the_move_waits_its_30_days() {
    for kind in [RemovalKind::Data, RemovalKind::App] {
        let bench = Bench::new();
        share(&bench);
        let (same, after) = (bench.disk_copy("snap-same"), bench.disk_copy("snap-after"));
        made_at(&same, moved_at(&bench));
        made_at(&after, moved_at(&bench) + 1);
        bench.pass();
        bench.delete(&bench.page, kind);
        bench.pass();
        // In the second of the move it counts as from before.
        assert!(!same.exists(), "{kind:?}");
        assert!(after.exists(), "{kind:?}");
        // Nothing else waits for that copy.
        bench.days(2);
        assert!(after.exists(), "{kind:?}");
        assert_eq!(bench.count("SELECT COUNT(*) FROM data_removals"), 0);
        let deleted = kind == RemovalKind::App;
        assert_eq!(links(&bench), i64::from(!deleted), "{kind:?}");
        bench.days(30);
        assert!(!after.exists(), "{kind:?}");
    }
}

/// The mark of a delete in the app's place is what says that the old saves hold deleted data.
#[test]
fn a_delete_is_remembered_while_the_old_workspace_is_in_use() {
    let bench = Bench::new();
    share(&bench);
    bench.delete(&bench.page, RemovalKind::Data);
    let turn = bench.queues.try_idle_turn(SPACE).unwrap();
    bench.days(3);
    assert!(bench.has_list(&bench.old_list));
    assert_eq!(bench.count("SELECT COUNT(*) FROM data_removals"), 1);
    drop(turn);
    bench.pass();
    assert!(!bench.has_list(&bench.old_list));
    bench.days(2);
    assert_eq!(bench.count("SELECT COUNT(*) FROM data_removals"), 0);
}

// ---- TA-R15 ----

#[test]
fn a_delete_of_a_moved_app_that_is_stopped_leaves_no_place() {
    for last in Step::DELETING_AN_APP {
        let bench = Bench::new();
        let place = share(&bench);
        let session = session_in(&bench, &place);
        let history = bench.history_path(&bench.page);
        let watch = |step| assert!(step != last, "cut off");
        let changer = Changer::watched(&bench.node.lab.store, &bench.layout, &watch);
        let delete = || changer.delete(&bench.page, RemovalKind::App, &alice());
        let cut = std::panic::AssertUnwindSafe(delete);
        assert!(std::panic::catch_unwind(cut).is_err(), "{last:?}");
        // What a start of vamd and the daily pass do.
        let queues = &bench.queues;
        crate::page_data::turn::finish_where_free(&bench.node.lab.store, &bench.layout, queues)
            .unwrap();
        // Stopped before its mark, nothing was deleted, and the owner asks again.
        if page_is_there(&bench, &bench.page) {
            assert_eq!(last, Step::Woken);
            bench.delete(&bench.page, RemovalKind::App);
        }
        bench.days(2);
        assert!(!page_is_there(&bench, &bench.page), "{last:?}");
        assert_eq!(places(&bench), 0, "{last:?}");
        assert!(!bench.layout.workspace_dir(&place).exists(), "{last:?}");
        assert!(!session.exists(), "{last:?}");
        assert!(!history.exists(), "{last:?}");
        let sessions = format!("SELECT COUNT(*) FROM sessions WHERE workspace_id = '{place}'");
        assert_eq!(bench.count(&sessions), 0, "{last:?}");
        assert_eq!(links(&bench), 0, "{last:?}");
        assert!(!bench.has_list(&bench.old_list), "{last:?}");
        assert!(!bench.has_piece(SECRET), "{last:?}");
    }
}

#[test]
fn a_deleted_app_without_data_leaves_no_place() {
    let bench = Bench::of(crate::data_sets::test_node::Node::new(), |bench| {
        bench.page = bench.publish("plain", None);
        bench.set_head(&files(&[("notes.md", b"notes")]));
    });
    let place = share(&bench);
    bench.delete(&bench.page, RemovalKind::App);
    assert_eq!(places(&bench), 0);
    assert!(!bench.layout.workspace_dir(&place).exists());
    bench.pass();
    assert_eq!(links(&bench), 0);
}

#[test]
fn the_clean_up_holds_the_place_of_a_deleted_app_while_it_removes_it() {
    let bench = Bench::new();
    let place = share(&bench);
    // The page is gone and its place is still there, as after a delete that was stopped.
    bench.sql("PRAGMA foreign_keys = OFF");
    bench.sql(&format!(
        "DELETE FROM pages WHERE page_id = '{}'",
        bench.page
    ));
    bench.sql("PRAGMA foreign_keys = ON");
    let held = std::cell::Cell::new(None);
    let watch = |step| {
        if step == crate::cleanup::Step::PlaceRemoved {
            held.set(Some(bench.store.space_moves.is_moving(&place)));
        }
    };
    bench.cleaner(&watch).pass().unwrap();
    assert_eq!(held.get(), Some(true));
    assert_eq!(places(&bench), 0);
    assert!(!bench.layout.workspace_dir(&place).exists());
}

// ---- TA-R20 ----

/// The app is whole in its place and points at no chat any more.
fn kept_whole(bench: &Bench, place: &str) {
    let page = bench
        .store
        .get_page_any_owner(&bench.page)
        .unwrap()
        .unwrap();
    assert_eq!(page.space_id, place);
    assert_eq!(page.origin_thread_id, "");
    assert_eq!(page.current_version, 1);
    let chats = "SELECT COUNT(*) FROM pages WHERE refresh_thread_id IS NOT NULL";
    assert_eq!(bench.count(chats), 0);
    let data = [("a".to_string(), SECRET.to_vec())];
    assert_eq!(bench.newest(&bench.page), data);
    assert_eq!(places(bench), 1);
    for version in bench.store.list_page_versions(&bench.page).unwrap() {
        let name = crate::page_publish::manifest_file_name(&version.manifest_hash);
        assert!(has_list_in(bench, place, &name));
    }
}

fn with_chats(bench: &Bench) {
    bench.sql("UPDATE pages SET origin_thread_id = 'th_made', refresh_thread_id = 'th_fresh'");
}

#[test]
fn a_moved_app_outlives_an_old_workspace_that_is_emptied_or_deleted() {
    let person = alice();
    let reaper = Asker {
        user_id: "system:space-reaper".into(),
        as_admin: false,
    };
    for (asker, reason, empty) in [
        (&person, "asked", true),
        (&person, "asked", false),
        (&reaper, "idle", true),
        (&reaper, "idle", false),
    ] {
        let bench = Bench::new();
        let place = share(&bench);
        with_chats(&bench);
        let remover = Remover::new(&bench.node.lab.store, &bench.layout);
        match empty {
            true => remover.empty(SPACE, "alice", asker, reason).map(drop),
            false => remover.delete(SPACE, "alice", asker, reason).map(drop),
        }
        .unwrap();
        kept_whole(&bench, &place);
        bench.pass();
        // No save with the old data is left, so the link goes too.
        assert!(!bench.has_list(&bench.old_list), "{reason} {empty}");
        assert_eq!(links(&bench), 0, "{reason} {empty}");
        kept_whole(&bench, &place);
    }
}

#[test]
fn an_old_workspace_whose_removal_is_stopped_halfway_keeps_the_moved_app() {
    let all = Removing::DELETING.iter().map(|step| (*step, false));
    let all = all.chain(Removing::EMPTYING.iter().map(|step| (*step, true)));
    for (last, empty) in all {
        let bench = Bench::new();
        let place = share(&bench);
        with_chats(&bench);
        let watch = |step| assert!(step != last, "cut off");
        let remover = Remover::watched(&bench.node.lab.store, &bench.layout, &watch);
        let person = alice();
        let cut = std::panic::AssertUnwindSafe(|| match empty {
            true => remover.empty(SPACE, "alice", &person, "asked").map(drop),
            false => remover.delete(SPACE, "alice", &person, "asked").map(drop),
        });
        // A step that this removal does not reach stops nothing.
        let _ = std::panic::catch_unwind(cut);
        Remover::new(&bench.node.lab.store, &bench.layout)
            .finish(SPACE)
            .unwrap();
        bench.pass();
        kept_whole(&bench, &place);
        assert!(!bench.has_list(&bench.old_list), "{last:?} {empty}");
        assert_eq!(links(&bench), 0, "{last:?} {empty}");
    }
}

#[test]
fn an_old_save_inside_a_background_copy_from_before_the_move_goes_after_30_days() {
    const COPY: &str = "alice--copy";
    let bench = Bench::new();
    share(&bench);
    let at = moved_at(&bench) - 1;
    // A save of the copy that is not its HEAD.
    let head = list_at(&bench, COPY, &files(&[(DATA, SECRET)]), at);
    let old = list_at(&bench, COPY, &files(&[(DATA, b"IBAN in the copy")]), at);
    let manifests =
        ManifestManager::new(bench.layout.clone(), ChunkStore::new(bench.layout.clone()));
    manifests.write_head(COPY, &head).unwrap();
    bench.sql(&format!(
        "INSERT INTO background_jobs (job_id, owner_user_id, agent_urn, main_space_id,
             main_thread_id, parent_run_id, copy_space_id, copy_thread_id, run_id, title, state,
             created_at)
         VALUES ('bg_1', 'alice', 'a', '{SPACE}', 't', 'r', '{COPY}', 't', 'r2', 't', 'review',
             {at})"
    ));
    bench.days(29);
    assert!(has_list_in(&bench, COPY, &old));
    bench.days(1);
    assert!(!has_list_in(&bench, COPY, &old));
    assert!(has_list_in(&bench, COPY, &head));
    bench.days(2);
    assert!(!bench.has_piece(b"IBAN in the copy"));
}

/// A background copy made before the move holds the app's data as long as it is there.
#[test]
fn a_copy_from_before_the_move_keeps_the_link_and_goes_with_the_workspace() {
    const COPY: &str = "alice--copy";
    let bench = Bench::new();
    share(&bench);
    let at = moved_at(&bench) - 1;
    let head = list_at(&bench, COPY, &files(&[(DATA, SECRET)]), at);
    let manifests =
        ManifestManager::new(bench.layout.clone(), ChunkStore::new(bench.layout.clone()));
    manifests.write_head(COPY, &head).unwrap();
    bench.sql(&format!(
        "INSERT INTO background_jobs (job_id, owner_user_id, agent_urn, main_space_id,
             main_thread_id, parent_run_id, copy_space_id, copy_thread_id, run_id, title, state,
             created_at)
         VALUES ('bg_1', 'alice', 'a', '{SPACE}', 't', 'r', '{COPY}', 't', 'r2', 't', 'review',
             {at})"
    ));
    bench.days(40);
    assert!(!bench.has_list(&bench.old_list));
    assert!(has_list_in(&bench, COPY, &head));
    assert_eq!(links(&bench), 1);
    let remover = Remover::new(&bench.node.lab.store, &bench.layout);
    remover.delete(SPACE, "alice", &alice(), "asked").unwrap();
    assert!(!bench.layout.workspace_dir(COPY).exists());
    bench.pass();
    assert_eq!(links(&bench), 0);
}
