//! Is the machine empty, and what does a refusal leave (DS-R700, R701, R703, R708, R722, R729)?

use super::super::machine::rows_of_people;
use super::super::test_lab::NewMachine;
use super::super::{hold_for_vamd, Exit};
use super::*;
use crate::copies::test_lab::BUCKET;
use crate::workflow::SqliteWorkflowStore;

/// The tables are listed here from the database itself, so one that comes later counts too.
#[test]
fn one_row_in_any_other_table_is_not_empty() {
    let lab = CopiesLab::new();
    let conn = lab.store.connection.lock().unwrap();
    conn.execute_batch("PRAGMA foreign_keys = OFF; PRAGMA ignore_check_constraints = ON;")
        .unwrap();
    let of_a_start = [
        "session_tokens",
        "node_operator_settings",
        "notification_migrations",
        "receipt_effects_marker",
        "thread_tool_use_since",
        "cleanup_clock",
        "cleanup_passes",
    ];
    let tables: Vec<String> = {
        let sql = "SELECT name FROM sqlite_master WHERE type = 'table'
                   AND name NOT LIKE 'sqlite%' ORDER BY name";
        let mut stmt = conn.prepare(sql).unwrap();
        let names = stmt.query_map([], |r| r.get(0)).unwrap();
        names.map(Result::unwrap).collect()
    };
    assert!(tables.len() > 60, "{}", tables.len());
    for table in &tables {
        conn.execute_batch(&format!("DELETE FROM \"{table}\"")).ok();
    }
    assert_eq!(rows_of_people(&conn).unwrap(), Vec::<String>::new());
    let mut tried = 0;
    for table in &tables {
        // A row with something in every column that needs it.
        let columns: Vec<(String, String, bool)> = {
            let mut stmt = conn
                .prepare("SELECT name, type, pk FROM pragma_table_xinfo(?1) WHERE hidden = 0")
                .unwrap();
            let all = stmt.query_map([table], |r| {
                Ok((r.get(0)?, r.get(1)?, r.get::<_, i64>(2)? > 0))
            });
            all.unwrap().map(Result::unwrap).collect()
        };
        let names: Vec<String> = columns.iter().map(|c| format!("\"{}\"", c.0)).collect();
        let values: Vec<&str> = columns
            .iter()
            .map(|(_, kind, _)| match kind.to_ascii_uppercase().as_str() {
                "TEXT" => "'x'",
                "BLOB" => "x'00'",
                _ => "1",
            })
            .collect();
        let put = format!(
            "INSERT INTO \"{table}\" ({}) VALUES ({})",
            names.join(", "),
            values.join(", ")
        );
        conn.execute_batch(&format!("SAVEPOINT one; {put}"))
            .unwrap_or_else(|e| panic!("{table}: {e}"));
        let found = rows_of_people(&conn).unwrap();
        let fresh = of_a_start.contains(&table.as_str());
        // One person may have been set up, and the preconfigured marketplace has a mark.
        let fresh = fresh || ["users", "node_marketplaces"].contains(&table.as_str());
        assert_eq!(found.is_empty(), fresh, "{table}: {found:?}");
        conn.execute_batch("ROLLBACK TO one; RELEASE one").unwrap();
        tried += 1;
    }
    assert_eq!(tried, tables.len());
    // The exceptions of the other tables.
    conn.execute_batch(
        "INSERT INTO users (user_id, username, tenant_id, created_at, role)
         VALUES ('operator', 'operator', 'x', 1, 'operator'), ('local', 'local', 'x', 1, 'member'),
                ('one', 'one', 'one', 1, 'org_admin');",
    )
    .unwrap();
    assert!(rows_of_people(&conn).unwrap().is_empty());
    conn.execute_batch(
        "INSERT INTO users (user_id, username, tenant_id, created_at, role)
         VALUES ('two', 'two', 'two', 1, 'member')",
    )
    .unwrap();
    assert_eq!(rows_of_people(&conn).unwrap(), ["2 people"]);
}

#[test]
fn a_refusal_changes_no_byte() {
    let (old, _) = old_machine();
    let there = old.objects();
    // Data in the database, and files alone.
    let with_rows = NewMachine::beside(&old).with_admin("one", "one");
    let with_rows = with_rows.with_admin("two", "two");
    let folders = ["data-sets", "workspaces", "sessions", "kept"].map(|folder| {
        let machine = NewMachine::beside(&old);
        let dir = machine.root.join("drive9").join(folder);
        std::fs::create_dir_all(dir.join("copies-work/x")).unwrap();
        machine
    });
    for machine in folders.into_iter().chain([with_rows]) {
        let before = tree(&machine.root);
        old.storage.clear_log();
        let ran = machine.run(|_| (), |question| panic!("asked: {question}"));
        assert_eq!(ran.exit(), Exit::Refused);
        ran.says("This machine isn't empty")
            .says("never overwrites")
            .says("vam node init --no-start");
        // Not even the lock file.
        assert_eq!(tree(&machine.root), before);
        assert!(old.storage.log().is_empty());
    }
    assert_eq!(old.objects(), there);
}

#[test]
fn a_marker_beside_a_database_with_data_removes_nothing() {
    let (old, _) = old_machine();
    let machine = NewMachine::beside(&old);
    machine.machine().mark().unwrap();
    let data = machine.root.join("drive9/data-sets/x.db");
    std::fs::create_dir_all(data.parent().unwrap()).unwrap();
    std::fs::write(&data, b"somebody's").unwrap();
    let machine = machine.with_admin("one", "one").with_admin("two", "two");
    let before = all_of(&machine);
    let refused = |machine: &NewMachine, why: &str| {
        let ran = machine.run(|_| (), |question| panic!("asked: {question}"));
        assert_eq!(ran.exit(), Exit::Refused);
        ran.says("Nothing was removed").says(why);
    };
    refused(&machine, "2 people");
    assert_eq!(all_of(&machine), before);
    let (db, root) = (machine.root.join("vam.db"), machine.root.join("drive9"));
    assert!(hold_for_vamd(&db, &root, true).is_err());
    assert!(hold_for_vamd(&db, &root, false).is_err());
    // One that can't be read.
    std::fs::write(&db, b"this is no database at all, is it?").unwrap();
    let before = all_of(&machine);
    refused(&machine, "can't be read");
    assert_eq!(all_of(&machine), before);
}

/// Cut off before the switch, the command clears up when asked.
#[test]
fn a_cut_off_restore_is_cleared_or_begun_again() {
    for step in [Step::Marked, Step::AppBuilt, Step::Moved, Step::KeyForced] {
        for answer in ["again", "clear", "what"] {
            let (old, [bills, _]) = old_machine();
            let machine = NewMachine::beside(&old);
            cut_at(&machine, step);
            let before = all_of(&machine);
            let ran = machine.run(
                |_| (),
                move |question| question.contains("Type again").then(|| answer.into()),
            );
            let (db, root) = (machine.root.join("vam.db"), machine.root.join("drive9"));
            if answer == "what" {
                assert_eq!(ran.exit(), Exit::Failure);
                assert_eq!(all_of(&machine), before);
                assert!(hold_for_vamd(&db, &root, true).is_err());
                continue;
            }
            ran.whole();
            drop(hold_for_vamd(&db, &root, true).unwrap());
            let new = machine.started();
            assert_eq!(new.row(&bills).is_some(), answer == "again");
            assert_eq!(new.history_path(&bills).exists(), answer == "again");
        }
    }
}

#[test]
fn no_note_before_the_switch() {
    let (old, _) = old_machine();
    let note = format!("{}/taken-over", CopiesLab::path(&old.current()));
    let machine = NewMachine::beside(&old);
    let storage = old.storage.clone();
    let place = note.clone();
    machine
        .run(
            |command| {
                command.watch = Arc::new(move |step| {
                    let there = storage.objects().contains_key(&place);
                    assert_eq!(there, step >= Step::NoteDone, "{step:?}");
                });
            },
            |_| None,
        )
        .whole();
    assert!(old.objects().contains_key(&note));
    let writes = old.storage.log().into_iter();
    let writes = writes.filter(|r| r.method != "GET" && r.key.starts_with(BUCKET));
    drop(writes);
    let ran = machine.run(|command| command.options.check = true, |_| None);
    ran.whole();
}

#[test]
fn a_wrong_check_code_is_found_by_check() {
    let (old, _) = old_machine();
    let list = read_set(&old);
    let other = vam_storage::copy_format::RecoveryKey::generate();
    // What VAM would write if its stored check code were another one.
    let bytes = list.make(&old.key.lock_key(), &other.check_code()).unwrap();
    let place = format!("{}/list", set_path(&old));
    old.storage.place(&place, &bytes, Some(&list.list_id));
    let ran = NewMachine::beside(&old).run(|c| c.options.check = true, |_| None);
    assert_eq!(ran.exit(), Exit::Auth);
    ran.says("weren't signed with it");
}

/// DS-R708: the disk fills up at any moment. The child has a limit on the size of its files, and
/// a write beyond it fails as one on a full disk does.
#[test]
fn a_disk_that_fills_up_leaves_no_half_restore() {
    let (old, pages) = old_machine();
    old.save(&pages[0], &[("a.db", &vec![7; 300_000])]);
    old.good_round();
    let there = old.objects();
    let mut whole = 0;
    for limit in [
        0, 200, 5_000, 40_000, 200_000, 500_000, 1_000_000, 4_000_000,
    ] {
        let machine = NewMachine::beside(&old);
        super::kill::limited_child(&machine, limit);
        let marked = machine.machine().has_marker().unwrap();
        let db = machine.root.join("vam.db");
        let restored = machine.machine().has_to_tell();
        let nothing = machine.machine().look();
        let empty = nothing.as_ref().is_ok_and(|found| found.nothing());
        // Empty and ready, everything there, or marked so that VAM doesn't start.
        assert!(
            marked || empty || !matches!(restored, Ok(true)) || db.exists(),
            "{limit}"
        );
        if !marked && empty {
            SqliteWorkflowStore::open(&db).unwrap();
        }
        let ran = machine.restore();
        if ran.exit() == Exit::Refused {
            whole += 1;
        } else {
            ran.whole();
        }
        let new = machine.started();
        for page in &pages {
            assert_eq!(new.data(page), old.data(page), "{limit}");
        }
        for (name, object) in &there {
            if !name.ends_with("taken-over") {
                old.storage
                    .place(name, &object.bytes, object.list_id.as_deref());
            }
        }
        old.storage
            .remove(&format!("{}/taken-over", set_path(&old)));
    }
    assert!(whole < 8, "the limit never mattered");
}
