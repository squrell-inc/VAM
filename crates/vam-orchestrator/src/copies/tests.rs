//! What reaches the storage, what leaves it, and what never does (DS6).

use std::collections::BTreeMap;

use vam_e2e::object_storage::Fault;

use super::round::Ended;
use super::test_lab::{holds, secret, CopiesLab, BUCKET, FOLDER, PASSWORD};
use super::Code;
use crate::data_sets::removals::RemovalKind;
use crate::data_sets::tests::SPACE;

/// Every file with a checksum of what it is, without its date.
fn bytes(lab: &CopiesLab) -> BTreeMap<String, String> {
    let objects = lab.objects().into_iter();
    objects
        .map(|(name, object)| {
            (
                name,
                super::storage::content_md5(&object.bytes) + &object.etag,
            )
        })
        .collect()
}

/// Three apps, all copied, one of them with several pieces.
fn three_apps() -> (CopiesLab, [String; 3]) {
    let lab = CopiesLab::with_copies();
    let bills = lab.app("bills", &[("a.db", b"bills one"), ("b/c.json", b"{}")]);
    let trips = lab.app("trips", &[("t", b"trips one")]);
    let notes = lab.app("notes", &[("n", b"notes one")]);
    lab.good_round();
    lab.save(&bills, &[("a.db", b"bills two")]);
    lab.good_round();
    (lab, [bills, trips, notes])
}

// ---- what never happens ------------------------------------------------------------------------

/// Whatever is missing or damaged here, nothing on the storage changes (DS-R630).
#[test]
fn a_damaged_machine_changes_nothing_on_the_storage() {
    type Damage = fn(&CopiesLab, &[String; 3]);
    let cases: &[(&str, Damage)] = &[
        ("an empty register", |lab, _| {
            lab.sql("DELETE FROM data_sets")
        }),
        ("an empty page table", |lab, _| {
            lab.sql("PRAGMA foreign_keys = OFF; DELETE FROM pages")
        }),
        ("an empty user table", |lab, _| {
            lab.sql("PRAGMA foreign_keys = OFF; DELETE FROM users")
        }),
        ("no rows of apps", |lab, _| {
            lab.sql("DELETE FROM data_copies")
        }),
        ("no rows of sets", |lab, _| {
            lab.sql("DELETE FROM data_copy_sets")
        }),
        ("neither", |lab, _| {
            lab.sql("DELETE FROM data_copies; DELETE FROM data_copy_sets")
        }),
        ("one row of the register lost", |lab, [one, ..]| {
            lab.sql(&format!("DELETE FROM data_sets WHERE page_id = '{one}'"))
        }),
        ("one page lost", |lab, [one, ..]| {
            lab.sql(&format!(
                "PRAGMA foreign_keys = OFF; DELETE FROM pages WHERE page_id = '{one}'"
            ))
        }),
        ("one user lost", |lab, _| {
            lab.sql("PRAGMA foreign_keys = OFF; DELETE FROM users WHERE user_id = 'alice'")
        }),
        ("one row of an app lost", |lab, [one, ..]| {
            lab.sql(&format!("DELETE FROM data_copies WHERE page_id = '{one}'"))
        }),
        ("the published files lost", |lab, _| {
            lab.sql("PRAGMA foreign_keys = OFF; DELETE FROM page_versions")
        }),
        ("the folder data-sets gone", |lab, _| {
            std::fs::remove_dir_all(lab.layout.data_sets_dir()).unwrap()
        }),
        ("every history gone", |lab, pages| {
            for page in pages {
                std::fs::remove_file(lab.history_path(page)).unwrap();
            }
        }),
        ("every history cut", |lab, pages| {
            for page in pages {
                let file = std::fs::File::options()
                    .write(true)
                    .open(lab.history_path(page));
                let file = file.unwrap();
                file.set_len(file.metadata().unwrap().len() / 2).unwrap();
            }
        }),
        ("every history empty", |lab, pages| {
            for page in pages {
                std::fs::write(lab.history_path(page), b"").unwrap();
            }
        }),
        ("an empty database", |lab, _| {
            let tables: String = {
                let conn = lab.store.connection.lock().unwrap();
                let mut stmt = conn
                    .prepare(
                        "SELECT name FROM sqlite_master
                         WHERE type = 'table' AND name NOT LIKE 'sqlite_%'",
                    )
                    .unwrap();
                let names = stmt.query_map([], |r| r.get::<_, String>(0)).unwrap();
                names
                    .map(|name| format!("DELETE FROM \"{}\";", name.unwrap()))
                    .collect()
            };
            lab.sql(&format!("PRAGMA foreign_keys = OFF; {tables}"));
        }),
    ];
    for restart in [false, true] {
        for (what, damage) in cases {
            let (mut lab, pages) = three_apps();
            let before = bytes(&lab);
            damage(&lab, &pages);
            if restart {
                lab = lab.restarted();
            }
            for _ in 0..3 {
                lab.round();
                let _ = super::watching::note_seen(&lab.store, &lab.layout);
                lab.round();
                assert_eq!(bytes(&lab), before, "{what}, restart: {restart}");
                lab.a_day_passes();
            }
            // Nothing says that all is well, unless copies are off now.
            let on = lab.store.copies_status().unwrap().is_some();
            assert!(!on || !lab.numbers().nothing_waits(), "{what}");
        }
    }
}

/// The database that VAM uses when its own can't be opened (DS-R642).
#[test]
fn a_node_on_the_fallback_store_touches_nothing() {
    let (lab, [bills, ..]) = three_apps();
    let before = bytes(&lab);
    lab.save(&bills, &[("a.db", b"bills three")]);
    lab.store.set_degraded();
    lab.storage.clear_log();
    assert!(matches!(lab.round(), Ended::Idle));
    let run = super::sender::run(lab.sender.clone(), None);
    // It ends at once instead of running until vamd stops.
    lab.rt.block_on(run);
    assert!(lab.storage.log().is_empty());
    assert_eq!(bytes(&lab), before);
}

#[test]
fn placeholder() {
    let _ = (holds(b"a", "a"), secret, BUCKET, FOLDER, PASSWORD, SPACE);
    let _ = (
        Fault::Silence,
        Ended::Idle,
        Code::Refused,
        RemovalKind::Data,
    );
}
