//! What leaves the storage, and when a delete counts as done (DS-R626 to R629).

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use vam_e2e::object_storage::{Fault, Request};
use vam_storage::copy_format::{AppList, RecoveryKey};

use super::super::deleting::AUDIT_REMOVED;
use super::super::test_lab::{holds, secret, CopiesLab};
use super::super::{Code, Step};
use super::{problem, ran, three_apps};
use crate::data_sets::removals::Asker;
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

/// The files of an app's folder but its list, with their whole names.
fn pieces_of(lab: &CopiesLab, page: &str) -> Vec<String> {
    let folder = lab.copy(page).folder.unwrap();
    let path = format!("{}/{folder}/", CopiesLab::path(&lab.current()));
    let names = lab
        .folder_of(page)
        .into_iter()
        .filter(|name| name != "list");
    names.map(|name| format!("{path}{name}")).collect()
}

/// Refuses to delete one file, as a storage does that has to keep it for a time.
fn keep(lab: &CopiesLab, name: &str) {
    let kept = name.to_string();
    lab.storage.before(move |r| {
        let kept = r.method == "DELETE" && kept.ends_with(&r.key);
        kept.then(|| Fault::Answer(403, "AccessDenied".into()))
    });
}

/// DS-R639, for deletes.
#[test]
fn one_file_that_can_not_be_deleted_holds_up_nobody() {
    let (lab, [bills, trips, notes]) = three_apps();
    let pieces = pieces_of(&lab, &bills);
    assert!(pieces.len() > 1);
    keep(&lab, &pieces[0]);
    lab.delete(&bills, App);
    lab.delete(&notes, Data);
    lab.save(&trips, &[("t", b"trips two")]);
    ran(&lab);
    lab.assert_copied(&trips);
    assert!(!lab.storage_holds("notes one"));
    assert_eq!(problem(&lab, &bills), Some(Code::CantDelete));
    let left: Vec<String> = pieces
        .iter()
        .filter(|p| lab.objects().contains_key(*p))
        .cloned()
        .collect();
    assert_eq!(left, [pieces[0].clone()], "the others go all the same");
    assert_eq!(lab.view()["deletionsWaiting"], 1);
    // Also in the look at everything.
    lab.a_day_passes();
    lab.save(&trips, &[("t", b"trips three")]);
    ran(&lab);
    lab.assert_copied(&trips);
    lab.storage.no_hook();
    lab.good_round();
    assert!(!lab.storage_holds("bills"));
    assert_eq!(lab.view()["deletionsWaiting"], 0);
}

/// The same for a piece of an app that is there: its new versions go on.
#[test]
fn an_old_piece_that_can_not_be_deleted_stops_no_copy() {
    let (lab, [bills, ..]) = three_apps();
    let old = lab.opened(&bills).list.files.piece.name;
    let kept = pieces_of(&lab, &bills)
        .into_iter()
        .find(|p| p.ends_with(&old));
    keep(&lab, &kept.unwrap());
    for look in [&b"look two"[..], b"look three"] {
        lab.publish_again(&bills, &[("page.blocks", look)]);
        lab.save(&bills, &[("a.db", look)]);
        ran(&lab);
        lab.assert_copied(&bills);
        assert_eq!(problem(&lab, &bills), Some(Code::CantDelete));
        // Everything new is copied, so nothing waits and no notice will come.
        assert!(lab.numbers().nothing_waits());
        assert_eq!(lab.copy(&bills).first_failed_at, None);
    }
    lab.storage.no_hook();
    lab.good_round();
    only_named(&lab, &bills);
    assert_eq!(problem(&lab, &bills), None);
}

/// A full storage takes no list, and still lets files go (DS-R628).
#[test]
fn a_full_storage_does_not_keep_a_deleted_app() {
    let (lab, [bills, trips, _]) = three_apps();
    lab.storage
        .before(|r| (r.method == "PUT").then(|| Fault::Answer(507, "InsufficientStorage".into())));
    lab.delete(&bills, App);
    lab.round();
    assert!(!lab.storage_holds("bills"));
    assert_eq!(lab.view()["deletionsWaiting"], 0);
    assert_eq!(lab.view()["state"], "failing");
    lab.storage.no_hook();
    lab.good_round();
    assert_eq!(lab.open().list.removed_apps.len(), 1);
    lab.assert_copied(&trips);
}

/// Somebody deleted an app's list on the storage. Its pieces may be the newest bytes there are, so
/// they stay until a new copy is there (DS-R626, R630).
#[test]
fn a_list_that_vanished_costs_no_piece() {
    let (lab, [bills, ..]) = three_apps();
    let folder = lab.copy(&bills).folder.unwrap();
    let list = format!("{}/{folder}/list", CopiesLab::path(&lab.current()));
    let pieces = pieces_of(&lab, &bills);
    let good = std::fs::read(lab.history_path(&bills)).unwrap();
    std::fs::write(lab.history_path(&bills), b"not a history").unwrap();
    lab.storage.remove(&list).unwrap();
    for _ in 0..3 {
        lab.a_day_passes();
        ran(&lab);
        assert_eq!(pieces_of(&lab, &bills), pieces);
    }
    // The new copy is refused at first.
    std::fs::write(lab.history_path(&bills), good).unwrap();
    let its = folder.clone();
    lab.storage.before(move |r| {
        let refused = r.method == "PUT" && r.key.contains(&its);
        refused.then(|| Fault::Answer(400, "EntityTooLarge".into()))
    });
    ran(&lab);
    assert_eq!(pieces_of(&lab, &bills), pieces);
    lab.storage.no_hook();
    lab.good_round();
    lab.assert_copied(&bills);
    only_named(&lab, &bills);
}

/// A piece that is ready isn't sent any more once a delete has begun (DS-R629).
#[test]
fn a_delete_while_a_piece_is_locked_keeps_it_here() {
    for kind in [Data, App] {
        let (mut lab, [bills, ..]) = three_apps();
        lab.save(&bills, &[("a.db", b"never to be sent")]);
        let (store, layout, id) = (lab.store.clone(), lab.layout.clone(), bills.clone());
        let once = AtomicBool::new(false);
        lab.sender.watch = Arc::new(move |step| {
            if step == Step::PieceWritten && !once.swap(true, Ordering::SeqCst) {
                let asker = Asker {
                    user_id: "alice".into(),
                    as_admin: false,
                };
                let changer = crate::page_data::Changer::new(&store, &layout);
                changer.delete(&id, kind, &asker).unwrap();
            }
        });
        // Everything that goes out.
        let sent = vam_e2e::object_storage::ObjectStorage::start().unwrap();
        let (all, n) = (sent.clone(), std::sync::atomic::AtomicUsize::new(0));
        lab.storage.before(move |r| {
            if r.method == "PUT" {
                let n = n.fetch_add(1, Ordering::SeqCst);
                all.place(&format!("sent-{n}"), &r.body, None);
            }
            None
        });
        lab.round();
        lab.storage.no_hook();
        let sent = vam_e2e::copies_read::unlocked(&sent.objects(), &lab.key);
        let lengths: Vec<usize> = sent.iter().map(|(_, bytes)| bytes.len()).collect();
        assert!(lengths.iter().any(|n| *n > 0), "nothing was unlocked");
        let text = "never to be sent";
        assert!(
            !sent.iter().any(|(_, bytes)| holds(bytes, text)),
            "{kind:?}"
        );
        lab.good_round();
        assert!(!lab.storage_holds("bills one") && !lab.storage_holds("bills two"));
    }
}

/// A delete waits for one file at most, not for all of a big app.
#[test]
fn a_delete_goes_between_the_pieces_of_a_big_app() {
    let mut lab = CopiesLab::with_copies();
    lab.sender.limits.piece_bytes = 10_000;
    let small = lab.app("small", &[("a", b"small secret")]);
    lab.good_round();
    let big = lab.app("big", &[("a", b"0")]);
    for n in 1..10u8 {
        lab.save(&big, &[("a", &[n; 9000]), (&format!("f{n}"), &[n; 5000])]);
    }
    let (store, layout, id) = (lab.store.clone(), lab.layout.clone(), small.clone());
    let (storage, key) = (
        lab.storage.clone(),
        RecoveryKey::parse(&secret(&lab.key)).unwrap(),
    );
    let sent = std::sync::atomic::AtomicUsize::new(0);
    let still = Arc::new(AtomicBool::new(true));
    let seen = still.clone();
    lab.sender.watch = Arc::new(move |step| {
        if step != Step::PieceSent {
            return;
        }
        // The first is the published files, then come those of the history.
        match sent.fetch_add(1, Ordering::SeqCst) {
            1 => {
                let asker = Asker {
                    user_id: "alice".into(),
                    as_admin: false,
                };
                let changer = crate::page_data::Changer::new(&store, &layout);
                changer.delete(&id, App, &asker).unwrap();
            }
            2 => {
                let all = vam_e2e::copies_read::unlocked(&storage.objects(), &key);
                let there = all.iter().any(|(_, bytes)| holds(bytes, "small secret"));
                seen.store(there, Ordering::SeqCst);
            }
            _ => {}
        }
    });
    lab.good_round();
    assert!(!still.load(Ordering::SeqCst), "it waited for the big app");
    assert!(!lab.storage_holds("small secret"));
    lab.assert_copied(&big);
}

/// The delete is done with the first version that was sent after it, whatever comes next.
#[test]
fn a_later_version_that_is_too_large_costs_nothing_after_a_delete() {
    let mut lab = CopiesLab::with_copies();
    lab.sender.limits.version_bytes = 100_000;
    lab.sender.limits.piece_bytes = 1;
    let page = lab.app("bills", &[("a", b"the old data")]);
    lab.good_round();
    lab.delete(&page, Data);
    lab.save(&page, &[("a", b"new and small")]);
    let big: Vec<u8> = (0..60_000u32).flat_map(u32::to_be_bytes).collect();
    lab.save(&page, &[("a", &big)]);
    ran(&lab);
    assert!(!lab.storage_holds("the old data"));
    assert_eq!(lab.opened(&page).newest()["a"], b"new and small");
    assert_eq!(problem(&lab, &page), Some(Code::TooLarge));
    assert_eq!(lab.view()["deletionsWaiting"], 0);
}

/// People emptied many apps while the storage was away. Each goes in turn, none inside another.
#[test]
fn many_waiting_deletes_are_done_one_after_the_other() {
    let lab = CopiesLab::with_copies();
    let names: Vec<String> = (0..60).map(|n| format!("app-{n}")).collect();
    let pages: Vec<String> = names
        .iter()
        .map(|name| lab.app(name, &[("a", b"the deleted data")]))
        .collect();
    lab.good_round();
    lab.turn_off();
    for page in &pages {
        lab.delete(page, Data);
    }
    lab.turn_on();
    lab.good_round();
    assert!(!lab.storage_holds("the deleted data"));
    assert_eq!(lab.view()["deletionsWaiting"], 0);
    let logged = lab.audit(AUDIT_REMOVED);
    assert_eq!(logged.len(), pages.len(), "each once");
}

/// The list of a replaced set names a deleted app until it can be written (DS-R628).
#[test]
fn an_old_list_that_could_not_be_written_follows_later() {
    let (mut lab, [bills, _, notes]) = three_apps();
    let folder = lab.copy(&bills).folder.unwrap();
    std::fs::write(lab.history_path(&notes), b"not a history").unwrap();
    let old = lab.current().name;
    let its = format!("{old}/{folder}/");
    lab.storage.before(move |r| {
        let kept = r.method == "DELETE" && r.key.contains(&its);
        kept.then(|| Fault::Answer(403, "AccessDenied".into()))
    });
    let old_key = lab.new_key();
    ran(&lab);
    let list = format!("{old}/list");
    lab.storage.before(move |r| {
        let put = r.method == "PUT" && r.key.ends_with(&list);
        put.then(|| Fault::Answer(507, "InsufficientStorage".into()))
    });
    lab.delete(&bills, App);
    lab.round();
    assert!(!lab.storage_holds("bills"));
    let named = |lab: &CopiesLab| {
        let list = lab.open_with(&old, &old_key).list;
        (
            list.apps.contains(&folder),
            list.removed_apps.contains(&folder),
        )
    };
    assert_eq!(named(&lab), (true, false));
    lab.storage.no_hook();
    ran(&lab);
    assert_eq!(named(&lab), (false, true));
}

/// Like `a_list_that_vanished_costs_no_piece`, for a history of several pieces: the old ones stay
/// until the whole of it is there again.
#[test]
fn a_vanished_list_is_replaced_in_one_step() {
    let mut lab = CopiesLab::with_copies();
    lab.sender.limits.piece_bytes = 10_000;
    let page = lab.app("big", &[("a", b"0")]);
    for n in 1..10u8 {
        lab.save(&page, &[("a", &[n; 9000])]);
    }
    lab.good_round();
    let pieces = pieces_of(&lab, &page);
    assert!(pieces.len() > 3);
    let folder = lab.copy(&page).folder.unwrap();
    let list = format!("{}/{folder}/list", CopiesLab::path(&lab.current()));
    lab.storage.remove(&list).unwrap();
    lab.save(&page, &[("a", b"last")]);
    // Three new files are taken and no more: the published one and two of the history.
    let taken = std::sync::atomic::AtomicUsize::new(0);
    lab.storage.before(move |r| {
        let of_app = r.method == "PUT" && r.key.contains(&folder);
        let refused = of_app && taken.fetch_add(1, Ordering::SeqCst) >= 3;
        refused.then(|| Fault::Answer(400, "EntityTooLarge".into()))
    });
    ran(&lab);
    let still = pieces_of(&lab, &page);
    assert!(pieces.iter().all(|piece| still.contains(piece)));
    lab.storage.no_hook();
    lab.good_round();
    lab.assert_copied(&page);
    only_named(&lab, &page);
}

/// The daily look goes on after a file that the storage keeps (DS-R626).
#[test]
fn the_daily_look_goes_past_a_file_that_stays() {
    let (lab, [bills, ..]) = three_apps();
    let folder = lab.copy(&bills).folder.unwrap();
    let path = format!("{}/{folder}", CopiesLab::path(&lab.current()));
    let (first, second) = (format!("{path}/{:032x}", 1), format!("{path}/{:032x}", 2));
    lab.storage.place(&first, b"late", None);
    lab.storage.place(&second, b"late", None);
    lab.a_day_passes();
    keep(&lab, &first);
    ran(&lab);
    let there = lab.objects();
    assert!(there.contains_key(&first) && !there.contains_key(&second));
    assert_eq!(lab.view()["state"], "working");
}
