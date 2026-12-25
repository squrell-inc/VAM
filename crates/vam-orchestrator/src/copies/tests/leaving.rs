//! What leaves the storage, and when a delete counts as done (DS-R626 to R629).

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use vam_e2e::object_storage::{Fault, Request};
use vam_storage::copy_format::AppList;

use super::super::deleting::AUDIT_REMOVED;
use super::super::test_lab::CopiesLab;
use super::super::Code;
use super::{problem, ran, three_apps};
use crate::data_sets::removals::RemovalKind::{App, Data};

/// The files of an app's folder are the list and the pieces it names.
fn only_named(lab: &CopiesLab, page: &str) {
    let list: AppList = lab.opened(page).list;
    let mut named: Vec<String> = list.piece_names().map(str::to_string).collect();
    named.push("list".into());
    named.sort();
    assert_eq!(lab.folder_of(page), named);
}

fn is_list_of(r: &Request, folder: &str) -> bool {
    r.method == "PUT" && r.key.ends_with(&format!("{folder}/list"))
}

/// Lets the next list of an app be stored only when the storage does its late requests.
fn next_list_is_late(lab: &CopiesLab, page: &str) {
    let folder = lab.copy(page).folder.unwrap();
    late_once(lab, move |r| is_list_of(r, &folder));
}

fn late_once(lab: &CopiesLab, which: impl Fn(&Request) -> bool + Send + Sync + 'static) {
    let once = AtomicBool::new(false);
    lab.storage.before(move |r| {
        let now = which(r) && !once.swap(true, Ordering::SeqCst);
        now.then_some(Fault::Late)
    });
}

#[test]
fn only_named_pieces_stay() {
    let lab = CopiesLab::with_copies();
    let page = lab.app("bills", &[("a", b"0")]);
    lab.good_round();
    for n in 1..8u8 {
        lab.save(&page, &[("a", &[n; 500])]);
        if n % 2 == 0 {
            lab.publish_again(&page, &[("page.blocks", &[n; 50])]);
        }
        if n % 3 == 0 {
            // The answer to a piece gets lost, and it is sent again under another name.
            let once = AtomicBool::new(false);
            lab.storage.before(move |r| {
                let piece = r.method == "PUT" && !r.key.ends_with("list");
                let now = piece && !once.swap(true, Ordering::SeqCst);
                now.then_some(Fault::DoneButSilent)
            });
            lab.round();
            lab.storage.no_hook();
            lab.history(&page).thin(0, 1).unwrap();
            lab.a_day_passes();
        }
        lab.good_round();
        lab.assert_copied(&page);
        only_named(&lab, &page);
    }
}

#[test]
fn files_of_an_older_publish_leave_a_quiet_app() {
    let lab = CopiesLab::with_copies();
    let page = lab.app("bills", &[("a", b"1")]);
    lab.publish_again(&page, &[("page.blocks", b"the older look")]);
    lab.good_round();
    assert!(lab.storage_holds("the older look"));
    // The delete of the older piece fails. Nothing else happens in that app any more.
    lab.publish_again(&page, &[("page.blocks", b"a newer look")]);
    lab.storage.before(|r| {
        let delete = r.method == "DELETE" && !r.key.contains("vam-test");
        delete.then(|| Fault::Answer(500, "InternalError".into()))
    });
    lab.round();
    lab.storage.no_hook();
    assert!(lab.storage_holds("the older look"));
    lab.good_round();
    assert!(!lab.storage_holds("the older look"));
    only_named(&lab, &page);
}

#[test]
fn a_piece_that_arrives_late_is_removed() {
    let lab = CopiesLab::with_copies();
    let page = lab.app("bills", &[("a", b"1")]);
    lab.good_round();
    lab.save(&page, &[("a", b"two")]);
    late_once(&lab, |r| r.method == "PUT" && !r.key.ends_with("list"));
    lab.round();
    lab.storage.no_hook();
    lab.good_round();
    only_named(&lab, &page);
    assert_eq!(lab.storage.late(), 1);
    let with_it = lab.folder_of(&page).len();
    ran(&lab);
    assert_eq!(lab.folder_of(&page).len(), with_it, "it may be on its way");
    lab.a_day_passes();
    ran(&lab);
    only_named(&lab, &page);
    lab.assert_copied(&page);
}

// ---- a person deletes the data -----------------------------------------------------------------

#[test]
fn a_finished_delete_never_costs_later_data() {
    let (lab, [bills, trips, _]) = three_apps();
    lab.delete(&bills, Data);
    assert_eq!(lab.view()["deletionsWaiting"], 1);
    lab.good_round();
    assert!(!lab.storage_holds("bills one"));
    assert!(!lab.storage_holds("bills two"));
    assert_eq!(lab.view()["deletionsWaiting"], 0);
    lab.assert_copied(&trips);

    lab.save(&bills, &[("a.db", b"entered later")]);
    lab.good_round();
    lab.storage.clear_log();
    for _ in 0..3 {
        lab.a_day_passes();
        lab.good_round();
    }
    lab.assert_copied(&bills);
    assert_eq!(lab.opened(&bills).newest()["a.db"], b"entered later");
    assert!(!lab.storage.log().iter().any(|r| r.method == "DELETE"));
}

/// The list from before the delete is stored after it (DS-R627).
#[test]
fn a_list_from_before_the_delete_never_ends_it() {
    let lab = CopiesLab::with_copies();
    let page = lab.app("bills", &[("a", b"first")]);
    lab.good_round();
    lab.save(&page, &[("a", b"a secret of old")]);
    next_list_is_late(&lab, &page);
    lab.round();
    lab.storage.no_hook();
    lab.delete(&page, Data);
    assert_eq!(lab.storage.late(), 1);
    assert_eq!(lab.opened(&page).newest()["a"], b"a secret of old");
    assert_eq!(lab.view()["deletionsWaiting"], 1);

    lab.good_round();
    assert!(!lab.storage_holds("a secret of old"));
    assert!(!lab.storage_holds("first"));
    only_named(&lab, &page);
    lab.assert_copied(&page);
}

/// The history can't be read, and what a person deleted goes all the same.
#[test]
fn deleted_data_goes_even_when_the_history_is_damaged() {
    let lab = CopiesLab::with_copies();
    let page = lab.app("bills", &[("a", b"a secret of old")]);
    let other = lab.app("trips", &[("t", b"t")]);
    lab.good_round();
    lab.delete(&page, Data);
    let good = std::fs::read(lab.history_path(&page)).unwrap();
    std::fs::write(lab.history_path(&page), b"not a history").unwrap();
    ran(&lab);
    assert_eq!(lab.folder_of(&page), [""; 0]);
    assert_eq!(problem(&lab, &page), Some(Code::DataUnreadable));
    assert_eq!(lab.view()["deletionsWaiting"], 0);
    lab.assert_copied(&other);
    // Only that once: the next round has no reason to delete, and copies what can be read.
    std::fs::write(lab.history_path(&page), good).unwrap();
    lab.save(&page, &[("a", b"new")]);
    lab.good_round();
    lab.assert_copied(&page);
}

/// After a delete the numbers may start anew (DS-R627, R632).
#[test]
fn a_new_history_after_a_delete_is_not_going_back() {
    let lab = CopiesLab::with_copies();
    let page = lab.app("bills", &[("a", b"1")]);
    for n in 2..9u8 {
        lab.save(&page, &[("a", &[n])]);
    }
    lab.good_round();
    // The history is damaged, the owner deletes the data, and a new history starts.
    std::fs::write(lab.history_path(&page), b"not a history").unwrap();
    lab.delete(&page, Data);
    super::super::watching::note_seen(&lab.store, &lab.layout).unwrap();
    lab.good_round();
    let newest = lab.versions(&page)[0].0;
    assert!(newest < 8, "{newest}");
    lab.save(&page, &[("a", b"new")]);
    super::super::watching::note_seen(&lab.store, &lab.layout).unwrap();
    lab.good_round();
    lab.assert_copied(&page);
    assert_eq!(problem(&lab, &page), None);
}

/// The delete comes while a big piece is on its way (DS-R629).
#[test]
fn a_delete_during_an_upload_wins() {
    let lab = Arc::new(CopiesLab::with_copies());
    let page = lab.app("bills", &[("a", b"first")]);
    lab.good_round();
    lab.save(&page, &[("a", b"a secret of old")]);
    let once = AtomicBool::new(false);
    let (node, id) = (lab.clone(), page.clone());
    lab.storage.before(move |r| {
        let piece = r.method == "PUT" && !r.key.ends_with("list");
        if piece && !once.swap(true, Ordering::SeqCst) {
            node.delete(&id, Data);
        }
        None
    });
    let list = format!(
        "{}/{}/list",
        CopiesLab::path(&lab.current()),
        lab.copy(&page).folder.unwrap()
    );
    let was = lab.objects()[&list].clone();
    lab.round();
    // The list that names the piece never went out.
    let now = lab.objects().get(&list).cloned();
    assert!(now.is_none_or(|now| now == was || !lab.storage_holds("a secret of old")));
    lab.storage.no_hook();
    lab.good_round();
    assert!(!lab.storage_holds("a secret of old"));
    assert!(!lab.storage_holds("first"));
    lab.assert_copied(&page);
    only_named(&lab, &page);
}

#[test]
fn a_delete_while_copies_are_off_is_done_when_they_are_on() {
    let (lab, [bills, trips, notes]) = three_apps();
    lab.turn_off();
    let before = super::bytes(&lab);
    lab.delete(&bills, Data);
    lab.delete(&trips, App);
    lab.round();
    assert_eq!(super::bytes(&lab), before);
    assert_eq!(lab.view()["deletionsWaiting"], 2);
    lab.turn_on();
    lab.good_round();
    assert!(!lab.storage_holds("bills o"));
    assert!(!lab.storage_holds("trips one"));
    assert!(!lab.open().apps.contains_key(&trips));
    lab.assert_copied(&bills);
    lab.assert_copied(&notes);
}

// ---- a person deletes the app ------------------------------------------------------------------

#[test]
fn a_deleted_app_is_gone_from_every_set() {
    let (mut lab, [bills, trips, notes]) = three_apps();
    let folder = lab.copy(&bills).folder.unwrap();
    // An app that can't be copied keeps the old set alive after a new key.
    let good = std::fs::read(lab.history_path(&notes)).unwrap();
    std::fs::write(lab.history_path(&notes), b"not a history").unwrap();
    lab.storage.before(|r| {
        let old = r.method == "DELETE" && !r.key.contains("vam-test");
        old.then(|| Fault::Answer(500, "InternalError".into()))
    });
    let old_set = lab.current().name;
    let old_key = lab.new_key();
    lab.round();
    lab.storage.no_hook();
    assert!(lab.open_with(&old_set, &old_key).apps.contains_key(&bills));
    assert!(lab.open().apps.contains_key(&bills));

    lab.delete(&bills, App);
    assert_eq!(lab.view()["deletionsWaiting"], 1);
    ran(&lab);
    assert!(!lab.storage_holds("bills"));
    let old = lab.open_with(&old_set, &old_key);
    assert!(!old.apps.contains_key(&bills));
    assert!(old.list.removed_apps.contains(&folder));
    assert!(old.apps.contains_key(&notes), "its only good copy");
    assert!(!lab.objects().keys().any(|name| name.contains(&folder)));
    assert_eq!(lab.view()["deletionsWaiting"], 0);
    lab.assert_copied(&trips);

    std::fs::write(lab.history_path(&notes), good).unwrap();
    lab.store
        .set_data_set_state(&notes, crate::data_sets::State::Safe, None)
        .unwrap();
    lab.good_round();
    lab.assert_copied(&notes);
    assert!(!lab.objects().keys().any(|name| name.contains(&old_set)));
    // The rows are forgotten a day after a set list says the app is gone.
    lab.a_day_passes();
    lab.good_round();
    let rows = lab.ask::<i64>(&format!(
        "SELECT count(*) FROM data_copies WHERE page_id = '{bills}'"
    ));
    assert_eq!(rows, 0);
    assert_eq!(lab.sets().len(), 1);
}

#[test]
fn a_list_that_arrives_after_the_delete_is_deleted() {
    let lab = CopiesLab::with_copies();
    let page = lab.app("bills", &[("a", b"a secret of old")]);
    // Its folder is there, and its very first list is held back.
    late_once(&lab, |r| {
        r.method == "PUT" && r.key.ends_with("/list") && r.key.matches('/').count() == 4
    });
    lab.round();
    lab.storage.no_hook();
    let folder = lab.copy(&page).folder.unwrap();
    lab.delete(&page, App);
    lab.good_round();
    assert_eq!(lab.view()["deletionsWaiting"], 0);
    assert_eq!(lab.storage.late(), 1);
    assert!(lab.objects().keys().any(|name| name.contains(&folder)));
    // A restore wouldn't bring it back even now, and a day later it is gone.
    assert!(lab.open().apps.is_empty());
    lab.a_day_passes();
    lab.good_round();
    assert!(!lab.objects().keys().any(|name| name.contains(&folder)));
}

/// Another machine wrote the set's list, so VAM can't replace it (DS-R628).
#[test]
fn a_blocked_set_list_does_not_keep_a_deleted_app() {
    let (lab, [bills, trips, _]) = three_apps();
    let list = format!("{}/list", CopiesLab::path(&lab.current()));
    let ours = lab.storage.remove(&list).unwrap();
    lab.storage.place(&list, b"another machine's", Some("aa"));
    let theirs = lab.objects()[&list].clone();

    lab.delete(&bills, App);
    ran(&lab);
    assert!(!lab.storage_holds("bills"));
    assert_eq!(lab.view()["deletionsWaiting"], 0);
    assert_eq!(lab.objects()[&list], theirs);
    assert!(!lab.numbers().nothing_waits());
    // The apps that are there go on, and a new one waits.
    lab.save(&trips, &[("t", b"trips two")]);
    let new = lab.app("later", &[("l", b"later")]);
    ran(&lab);
    assert!(lab.storage_holds("trips two"));
    assert!(!lab.storage_holds("later"));

    lab.storage
        .place(&list, &ours.bytes, ours.list_id.as_deref());
    lab.storage
        .change(&list, |object| object.etag = ours.etag.clone());
    // One round for the list, and from the next one on the app has its folder.
    ran(&lab);
    lab.good_round();
    lab.assert_copied(&new);
    lab.assert_copied(&trips);
    assert_eq!(lab.open().list.removed_apps.len(), 1);
}

#[test]
fn a_finished_removal_is_in_the_audit_log() {
    let (lab, [bills, trips, _]) = three_apps();
    let logged = |page: &str| {
        let facts = super::super::facts::digest(&serde_json::json!({ "pageId": page })).unwrap();
        let events = lab.audit(AUDIT_REMOVED);
        events.iter().filter(|text| text.contains(&facts)).count()
    };
    lab.delete(&bills, Data);
    lab.delete(&trips, App);
    assert_eq!((logged(&bills), logged(&trips)), (0, 0));
    // The storage takes no deletes: nothing has left it yet.
    lab.storage
        .before(|r| (r.method == "DELETE").then(|| Fault::Answer(500, "InternalError".into())));
    lab.round();
    assert_eq!((logged(&bills), logged(&trips)), (0, 0));
    lab.storage.no_hook();
    lab.good_round();
    assert_eq!((logged(&bills), logged(&trips)), (1, 1));
    lab.a_day_passes();
    lab.good_round();
    assert_eq!((logged(&bills), logged(&trips)), (1, 1));
}
