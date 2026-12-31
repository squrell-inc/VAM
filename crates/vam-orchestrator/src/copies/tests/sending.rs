//! What is sent, and when a copy counts as one (DS-R615 to R625).

use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use vam_e2e::object_storage::Fault;
use vam_storage::history_file::copy::PieceLimits;

use super::super::test_lab::{tree, CopiesLab, DAY};
use super::super::{Code, Step};
use super::{problem, ran, three_apps};

/// After every kind of change the numbers say that something waits, and after the round that
/// nothing does, and then everything is on the storage (DS-R625).
#[test]
fn the_numbers_match_the_storage() {
    let lab = CopiesLab::with_copies();
    assert!(!lab.numbers().nothing_waits(), "the list of people waits");
    let bills = lab.app("bills", &[("a.db", b"one")]);
    assert_eq!(lab.numbers().waiting, 1);
    assert_eq!(lab.view()["lastCopyAt"], serde_json::Value::Null);
    lab.good_round();
    lab.assert_copied(&bills);
    assert_eq!(lab.view()["appsCopied"], 1);
    assert_ne!(lab.view()["lastCopyAt"], serde_json::Value::Null);

    let changes: [&dyn Fn(); 6] = [
        &|| lab.save(&bills, &[("a.db", b"two"), ("new", b"")]),
        &|| lab.save(&bills, &[("a.db", b"three")]),
        &|| lab.publish_again(&bills, &[("page.blocks", b"other")]),
        &|| {
            lab.app("trips", &[("t", b"t")]);
        },
        &|| lab.add_user("bob"),
        &|| lab.store.put_node_org_sharing(false).unwrap(),
    ];
    for (at, change) in changes.iter().enumerate() {
        change();
        assert!(!lab.numbers().nothing_waits(), "change {at}");
        lab.good_round();
        lab.assert_copied(&bills);
    }
    let there = lab.open();
    assert_eq!(there.apps.len(), 2);
    assert!(!there.list.org_sharing);
    assert_eq!(there.list.people.len(), 2);

    // Nothing new: nothing is written.
    let before = super::bytes(&lab);
    lab.good_round();
    assert_eq!(super::bytes(&lab), before);
}

/// Who may see an app is part of its copy (DS-R616).
#[test]
fn taking_a_reader_away_reaches_the_copy() {
    let lab = CopiesLab::with_copies();
    lab.add_user("bob");
    let page = lab.app("bills", &[("a", b"1")]);
    let share = |audience: &str, ids: &[String]| {
        let done = lab.store.set_page_audience("alice", &page, audience, ids);
        assert!(done.unwrap());
    };
    share("users", &["bob".into()]);
    lab.good_round();
    let list = lab.opened(&page).list;
    assert_eq!(list.page.audience_user_ids, ["bob"]);
    assert_eq!(list.agent.user_ids, ["alice", "bob"]);

    share("users", &[]);
    assert!(!lab.numbers().nothing_waits());
    lab.good_round();
    let list = lab.opened(&page).list;
    assert_eq!(list.page.audience_user_ids, [""; 0]);
    assert_eq!(list.agent.user_ids, ["alice"]);

    share("org", &[]);
    lab.good_round();
    let list = lab.opened(&page).list;
    assert_eq!(list.page.audience, "org");
    assert_eq!(list.agent.user_ids, ["alice", "bob"]);
}

/// The levels are part of the copy, also of the people named beside the company (team-apps
/// TA-R61).
#[test]
fn a_new_level_alone_reaches_the_copy() {
    use crate::page_share::{Audience, Level};
    let lab = CopiesLab::with_copies();
    lab.add_user("bob");
    let page = lab.app("bills", &[("a", b"1")]);
    let share = |org: Level, bob: Level| {
        let to = Audience {
            audience: "org".into(),
            org_level: Some(org),
            people: vec![("bob".to_string(), Some(bob)).into()],
        };
        assert!(lab.store.save_page_audience("alice", &page, &to).unwrap());
        lab.good_round();
        let list = lab.opened(&page).list.page;
        assert_eq!(list.audience_user_ids, ["bob"]);
        (list.org_level, list.audience_levels["bob"].clone())
    };
    let said = |org: &str, bob: &str| (Some(org.to_string()), bob.to_string());
    assert_eq!(share(Level::Look, Level::Use), said("look", "use"));
    assert_eq!(share(Level::Look, Level::Change), said("look", "change"));
    assert_eq!(share(Level::Use, Level::Change), said("use", "change"));
}

/// Who approves is part of the copy: a new pick alone sends a new list (team-apps TA-R178).
#[test]
fn a_new_approver_alone_reaches_the_copy() {
    use crate::page_share::{Audience, Level, Named};
    let lab = CopiesLab::with_copies();
    lab.add_user("bob");
    let page = lab.app("bills", &[("a", b"1")]);
    let share = |approver: bool| {
        let to = Audience {
            audience: "users".into(),
            org_level: None,
            people: vec![Named {
                user_id: "bob".into(),
                level: Some(Level::Use),
                approver,
            }],
        };
        assert!(lab.store.save_page_audience("alice", &page, &to).unwrap());
        lab.good_round();
        lab.opened(&page).list.page.approvers
    };
    assert!(share(false).is_empty());
    assert_eq!(share(true), ["bob".to_string()].into());
    assert!(share(false).is_empty());
}

#[test]
fn a_new_publish_replaces_the_files_piece() {
    let lab = CopiesLab::with_copies();
    let page = lab.app("bills", &[("a", b"1")]);
    lab.publish_again(&page, &[("page.blocks", b"first look")]);
    lab.good_round();
    let old = lab.opened(&page);
    assert_eq!(old.files["page.blocks"], b"first look");
    lab.publish_again(&page, &[("page.blocks", b"second look")]);
    lab.good_round();
    let new = lab.opened(&page);
    assert_eq!(new.files["page.blocks"], b"second look");
    assert_eq!(new.list.files.page_version, 3);
    assert_ne!(new.list.files.piece.name, old.list.files.piece.name);
    // The data was not sent again.
    assert_eq!(new.list.history.pieces, old.list.history.pieces);
}

/// The people of the set follow each change (DS-R617).
#[test]
fn a_new_password_replaces_the_old_one_in_the_copy() {
    let lab = CopiesLab::with_copies();
    lab.good_round();
    let first = lab.open().list;
    lab.sql("UPDATE users SET password_hash = 'scrambled-new' WHERE user_id = 'alice'");
    lab.good_round();
    let list = lab.open().list;
    let hash = list.people[0].password_hash.as_deref();
    assert_eq!(hash, Some("scrambled-new"));
    assert!(!lab.storage_holds("scrambled-alice"));
    assert_eq!(list.seq, first.seq + 1);

    lab.sql("UPDATE users SET deactivated_at = 5, role = 'org_admin' WHERE user_id = 'alice'");
    lab.sql(
        "INSERT INTO users (user_id, username, tenant_id, created_at)
         VALUES ('marketplace:acme', 'marketplace:acme', 'x', 1)",
    );
    lab.good_round();
    let list = lab.open().list;
    assert_eq!(list.people.len(), 1, "VAM's own users stay out");
    assert_eq!(list.people[0].role, "org_admin");
    assert_eq!(list.people[0].deactivated_at, Some(5));
    assert_eq!(list.seq, first.seq + 2);
}

/// The order of the requests of a first round.
#[test]
fn people_come_before_apps() {
    let lab = CopiesLab::with_copies();
    let page = lab.app("bills", &[("a", b"1")]);
    lab.storage.clear_log();
    lab.good_round();
    let set = lab.current().path();
    let folder = lab.copy(&page).folder.unwrap();
    let log = lab.storage.log();
    let put = |key: &str| {
        let is = |r: &vam_e2e::object_storage::Request| r.method == "PUT" && r.key.ends_with(key);
        log.iter().position(is).unwrap()
    };
    let first_of_app = log
        .iter()
        .position(|r| r.method == "PUT" && r.key.starts_with(&format!("{set}/{folder}/")));
    assert!(put(&format!("{set}/list")) < first_of_app.unwrap());
}

/// While the set's list can't be written, no app gets anything (DS-R617).
#[test]
fn a_folder_is_in_the_set_list_before_it_is_used() {
    let lab = CopiesLab::with_copies();
    let old = lab.app("bills", &[("a", b"1")]);
    lab.good_round();
    let set_list = format!("{}/list", lab.current().path());
    let refused = set_list.clone();
    lab.storage.before(move |r| {
        let is = r.method == "PUT" && r.key == refused;
        is.then(|| Fault::Answer(500, "InternalError".into()))
    });
    let new = lab.app("trips", &[("t", b"2")]);
    lab.storage.clear_log();
    lab.round();
    let folder = lab.copy(&new).folder.unwrap();
    let of_new =
        |r: &vam_e2e::object_storage::Request| r.method == "PUT" && r.key.contains(&folder);
    assert!(!lab.storage.log().iter().any(of_new));
    lab.storage.no_hook();
    lab.good_round();
    lab.assert_copied(&new);
    let there = lab.open();
    let seq = there.apps[&new].list.set_seq;
    assert_eq!(seq, there.list.seq);
    assert!(there.apps[&old].list.set_seq <= there.list.seq);
}

/// Rows of versions that left the history stay in the pieces for a day at most (DS-R620).
#[test]
fn a_full_copy_follows_a_thinning_once_a_day() {
    let lab = CopiesLab::with_copies();
    let page = lab.app("bills", &[("a", b"version one")]);
    lab.good_round();
    for text in [b"version two", b"version 333", b"version 444"] {
        lab.save(&page, &[("a", text)]);
        lab.good_round();
    }
    assert_eq!(lab.opened(&page).list.history.pieces.len(), 4);
    lab.history(&page).thin(0, 1).unwrap();
    let left = lab.versions(&page).len();
    assert!(left < 4);

    // The list names what is left. The pieces are the old ones.
    lab.good_round();
    lab.assert_copied(&page);
    assert!(lab.storage_holds("version one"));
    lab.a_day_passes();
    assert!(!lab.numbers().nothing_waits(), "a full copy waits");
    lab.good_round();
    lab.assert_copied(&page);
    let there = lab.opened(&page);
    assert_eq!(there.versions.len(), left);
    assert_eq!(there.list.history.pieces.len(), 1);
    assert!(!lab.storage_holds("version one"));
}

#[test]
fn many_thinnings_a_day_make_one_full_copy() {
    let lab = CopiesLab::with_copies();
    let page = lab.app("bills", &[("a", b"0")]);
    lab.good_round();
    lab.a_day_passes();
    let mut full = 0;
    for n in 1..12u8 {
        lab.save(&page, &[("a", &[n; 100])]);
        lab.history(&page).thin(0, 1).unwrap();
        lab.time_passes(DAY / 24);
        lab.good_round();
        lab.assert_copied(&page);
        full += usize::from(lab.opened(&page).list.history.pieces.len() == 1);
    }
    assert_eq!(full, 1);
}

/// A new version right after a thinning makes a list that no longer names what was thinned out. The
/// rows are still in the older pieces, and leave with the next full copy all the same.
#[test]
fn a_save_after_a_thinning_does_not_hide_the_old_rows() {
    let lab = CopiesLab::with_copies();
    let page = lab.app("bills", &[("a", b"version one")]);
    lab.good_round();
    for n in 1..4u8 {
        lab.save(&page, &[("a", &[n; 100])]);
    }
    lab.good_round();
    lab.history(&page).thin(0, 1).unwrap();
    lab.save(&page, &[("a", b"another one")]);
    lab.good_round();
    // The full copy of the first round is younger than a day.
    assert!(lab.storage_holds("version one"));
    lab.a_day_passes();
    assert_eq!(lab.numbers().waiting, 1);
    lab.good_round();
    lab.assert_copied(&page);
    assert!(!lab.storage_holds("version one"));
    // And it is over: no full copy a day for ever.
    let pieces = lab.opened(&page).list.history.pieces;
    lab.a_day_passes();
    lab.good_round();
    assert_eq!(lab.opened(&page).list.history.pieces, pieces);
}

/// A save is never held up for more than a moment, however big the app is (DS-R621).
#[test]
fn presses_go_on_during_a_big_copy() {
    let lab = CopiesLab::with_copies();
    let page = lab.app("bills", &[("a", b"1")]);
    lab.good_round();
    // 200 MB that no two blocks of are the same.
    let mut big = vec![0u8; 200 << 20];
    for (at, block) in big.chunks_mut(4096).enumerate() {
        for (i, part) in block.chunks_mut(8).enumerate() {
            let x = (at as u64) << 20 | i as u64;
            part.copy_from_slice(&x.wrapping_mul(0x9e37_79b9_7f4a_7c15).to_be_bytes());
        }
    }
    lab.save(&page, &[("big", &big)]);
    let path = lab.history_path(&page);
    let done = Arc::new(AtomicBool::new(false));
    let over = done.clone();
    let presses = std::thread::spawn(move || {
        let (mut longest, mut tries) = (Duration::ZERO, 0);
        while !over.load(Ordering::SeqCst) {
            // What a save needs in the end: the file for itself.
            let conn = rusqlite::Connection::open(&path).unwrap();
            conn.busy_timeout(Duration::ZERO).unwrap();
            let asked = Instant::now();
            while conn.execute_batch("BEGIN EXCLUSIVE; ROLLBACK").is_err() {
                std::thread::sleep(Duration::from_micros(200));
            }
            longest = longest.max(asked.elapsed());
            tries += 1;
            std::thread::sleep(Duration::from_millis(3));
        }
        (longest, tries)
    });
    let began = Instant::now();
    lab.good_round();
    let took = began.elapsed();
    done.store(true, Ordering::SeqCst);
    let (longest, tries) = presses.join().unwrap();
    println!("{tries} saves during {took:?}, the longest waited {longest:?}");
    assert!(tries > 50);
    // The rule is 100 ms. The rest is for a busy test machine.
    assert!(longest < Duration::from_millis(250), "{longest:?}");
    lab.assert_copied(&page);
}

/// What was read is thrown away when versions went meanwhile, and the next round has it all.
#[test]
fn a_thinning_during_the_read_ends_that_piece() {
    let mut lab = CopiesLab::with_copies();
    lab.sender.limits = PieceLimits {
        piece_bytes: 1,
        ..PieceLimits::default()
    };
    let page = lab.app("bills", &[("a", b"0")]);
    for n in 1..6u8 {
        lab.save(&page, &[("a", &[n; 5000])]);
    }
    let layout = lab.layout.clone();
    let (id, sent) = (page.clone(), AtomicUsize::new(0));
    lab.sender.watch = Arc::new(move |step| {
        // The second piece of the history.
        if step == Step::PieceSent && sent.fetch_add(1, Ordering::SeqCst) == 2 {
            let mut history = crate::data_sets::histories(&layout)
                .open(&id, Duration::from_secs(5))
                .unwrap();
            history.thin(0, 1).unwrap();
        }
    });
    lab.round();
    assert!(!lab.numbers().nothing_waits());
    // What is there opens all the same.
    let there = lab.opened(&page);
    assert!(there.list.history.to < 6);
    lab.sender.watch = Arc::new(|_| ());
    lab.good_round();
    lab.assert_copied(&page);
    assert_eq!(lab.opened(&page).newest()["a"], [5; 5000]);
}

#[test]
fn a_big_history_goes_in_several_pieces() {
    let mut lab = CopiesLab::with_copies();
    lab.sender.limits = PieceLimits {
        piece_bytes: 10_000,
        ..PieceLimits::default()
    };
    let page = lab.app("bills", &[("a", b"0")]);
    for n in 1..10u8 {
        lab.save(&page, &[("a", &[n; 9000]), (&format!("f{n}"), &[n; 5000])]);
    }
    // Each piece is on the storage with a list that names it before the next one starts.
    let lists = Arc::new(AtomicUsize::new(0));
    let count = lists.clone();
    lab.sender.watch = Arc::new(move |step| {
        if step == Step::ListConfirmed {
            count.fetch_add(1, Ordering::SeqCst);
        }
    });
    lab.good_round();
    lab.assert_copied(&page);
    let pieces = lab.opened(&page).list.history.pieces;
    assert!(pieces.len() > 3, "{}", pieces.len());
    assert_eq!(lists.load(Ordering::SeqCst), pieces.len());
    let work = tree(&lab.sender.work_dir());
    assert!(work.is_empty(), "a piece was left in the work folder");
}

#[test]
fn a_version_that_is_too_large_is_counted_and_named() {
    let mut lab = CopiesLab::with_copies();
    lab.sender.limits.version_bytes = 100_000;
    let page = lab.app("bills", &[("a", b"small")]);
    let other = lab.app("trips", &[("t", b"small")]);
    lab.good_round();
    let big: Vec<u8> = (0..60_000u32).flat_map(u32::to_be_bytes).collect();
    lab.save(&page, &[("a", b"still small")]);
    lab.save(&page, &[("a", &big)]);
    lab.save(&page, &[("a", b"small again")]);
    lab.save(&other, &[("t", b"goes on")]);
    ran(&lab);
    lab.assert_copied(&other);
    assert_eq!(problem(&lab, &page), Some(Code::TooLarge));
    let view = lab.view();
    let problem = &view["problems"][0];
    assert_eq!(problem["code"], "too_large");
    assert_eq!(problem["pageId"], page.as_str());
    assert_eq!(problem["versionsNotCopied"], 2);
    let there = lab.opened(&page);
    assert_eq!(there.newest()["a"], b"still small");
    // It stays that way, without sending anything again.
    let before = super::bytes(&lab);
    ran(&lab);
    assert_eq!(super::bytes(&lab), before);
}

#[test]
fn a_copy_never_fills_the_disk() {
    let (mut lab, [bills, ..]) = three_apps();
    let before = super::bytes(&lab);
    lab.sender.keep_free = u64::MAX;
    lab.save(&bills, &[("a.db", b"more")]);
    lab.round();
    assert_eq!(problem(&lab, &bills), Some(Code::DiskFull));
    assert_eq!(super::bytes(&lab), before);
    assert!(tree(&lab.sender.work_dir()).is_empty());
    lab.sender.keep_free = 0;
    lab.good_round();
    lab.assert_copied(&bills);
    use std::os::unix::fs::PermissionsExt;
    let dir = std::fs::metadata(lab.sender.work_dir()).unwrap();
    assert_eq!(dir.permissions().mode() & 0o777, 0o700);
}

/// A list only goes out when a look finds every piece it names (DS-R623).
#[test]
fn a_list_never_names_a_piece_that_is_not_there() {
    let lab = CopiesLab::with_copies();
    let page = lab.app("bills", &[("a", b"1")]);
    lab.good_round();
    // An old piece disappears from the storage, by someone's hand.
    let first = lab.opened(&page).list.history.pieces[0].name.clone();
    let path = CopiesLab::path(&lab.current());
    let folder = lab.copy(&page).folder.unwrap();
    lab.storage.remove(&format!("{path}/{folder}/{first}"));
    let list = format!("{path}/{folder}/list");
    let was = lab.objects()[&list].clone();
    lab.save(&page, &[("a", b"2")]);
    lab.round();
    assert_eq!(lab.objects()[&list], was, "a list with a hole was sent");
    assert!(!lab.numbers().nothing_waits());
    // The next round sends everything again.
    lab.good_round();
    lab.assert_copied(&page);

    // A piece whose size isn't the one that was sent counts as missing.
    lab.save(&page, &[("a", b"3")]);
    let was = lab.objects()[&list].clone();
    let storage = lab.storage.clone();
    let once = AtomicBool::new(false);
    lab.storage.before(move |r| {
        if r.method == "PUT" && !r.key.ends_with("list") && !once.swap(true, Ordering::SeqCst) {
            storage.place(&format!("{}/{}", r.bucket, r.key), b"cut", None);
            return Some(Fault::Answer(200, String::new()));
        }
        None
    });
    lab.round();
    assert_eq!(lab.objects()[&list], was);
    lab.storage.no_hook();
    lab.good_round();
    lab.assert_copied(&page);
}

/// Exactly the fields of the spec, and nothing else of the agent (DS-R618).
#[test]
fn the_agent_entry_has_exactly_these_fields() {
    let lab = CopiesLab::with_copies();
    let page = lab.app("bills", &[("a", b"1")]);
    lab.good_round();
    let list = serde_json::to_value(lab.opened(&page).list).unwrap();
    let names = |value: &serde_json::Value| {
        let mut names: Vec<String> = value.as_object().unwrap().keys().cloned().collect();
        names.sort();
        names.join(" ")
    };
    assert_eq!(
        names(&list["agent"]),
        "accessMode displayName imageRef needs ownerUserId urn userIds version visibility vmSize"
    );
    assert_eq!(names(&list["agent"]["needs"]), "connections passwords");
    assert_eq!(
        names(&list),
        "agent app dataSet files format history listId page set setSeq vamVersion workspace \
         writtenAt"
    );
}

// ---- a move into the app's own place (team-apps TA-R8) -----------------------------------------

/// The app's list on the storage names the place, and has its newest data.
fn copied_from_its_place(lab: &CopiesLab, page: &str, place: &str, newest: &[u8]) {
    let set = lab.current().name;
    let opened = lab.open_with(&set, &lab.key);
    let app = &opened.apps[page];
    assert_eq!(app.list.workspace.space_id, place);
    assert!(app.list.workspace.app_place);
    assert_eq!(app.list.page.audience, "org");
    assert_eq!(app.newest()["a"], newest);
    assert!(!app.files.is_empty());
}

#[test]
fn a_round_before_or_after_a_move_copies_the_app_whole() {
    for round_first in [true, false] {
        let lab = CopiesLab::with_copies();
        let page = lab.app("bills", &[("a", b"one")]);
        let old_list = round_first.then(|| {
            lab.good_round();
            let opened = lab.open_with(&lab.current().name, &lab.key);
            let list = &opened.apps[&page].list;
            assert!(!list.workspace.app_place);
            list.list_id.clone()
        });
        let place = lab.move_out(&page, std::sync::Arc::new(|_| true));
        lab.good_round();
        copied_from_its_place(&lab, &page, &place, b"one");
        let opened = lab.open_with(&lab.current().name, &lab.key);
        assert_ne!(Some(&opened.apps[&page].list.list_id), old_list.as_ref());
        lab.save(&page, &[("a", b"two")]);
        lab.good_round();
        copied_from_its_place(&lab, &page, &place, b"two");
    }
}

#[test]
fn a_round_while_an_app_moves_copies_it_whole() {
    let lab = CopiesLab::with_copies();
    let page = lab.app("bills", &[("a", b"one")]);
    let (there, reached) = std::sync::mpsc::channel();
    let (go, wait) = std::sync::mpsc::channel::<()>();
    let (there, wait) = (std::sync::Mutex::new(there), std::sync::Mutex::new(wait));
    let watch: crate::app_move::Watch = std::sync::Arc::new(move |step| {
        if step == crate::app_move::MoveStep::Listed {
            there.lock().unwrap().send(()).unwrap();
            let limit = std::time::Duration::from_secs(30);
            let _ = wait.lock().unwrap().recv_timeout(limit);
        }
        true
    });
    let place = std::thread::scope(|threads| {
        let moving = threads.spawn(|| lab.move_out(&page, watch));
        reached.recv().unwrap();
        lab.good_round();
        go.send(()).unwrap();
        moving.join().unwrap()
    });
    lab.good_round();
    copied_from_its_place(&lab, &page, &place, b"one");
}
