//! A look (full-apps FA-R11, FA-R12): it changes nothing, and says when it would have to.

mod common;

use std::os::unix::fs::symlink;

use common::{
    db, error, files, folder, look, names, needs, prepare, press, rows, state, wal_with_rows,
    TABLES,
};
use serde_json::json;
use vam_spec::app_core::Needs;

const ROW: &str = "insert into todo (title) values ('milk');";

fn todo() -> serde_json::Value {
    json!({"todos": [{"id": 1, "title": "milk"}]})
}

#[test]
fn no_file_and_an_empty_one_have_no_tables() {
    let (_dir, folder) = folder();
    assert_eq!(needs(&look(&folder, &[])), Needs::Tables);
    assert!(names(&folder).is_empty());
    std::fs::write(folder.join("app.db"), "").unwrap();
    let before = files(&folder);
    assert_eq!(needs(&look(&folder, &[])), Needs::Tables);
    assert_eq!(files(&folder), before);
}

#[test]
fn a_database_has_tables_when_one_of_them_is_not_sqlites_own() {
    for sql in [
        "pragma user_version = 3",
        "create view v as select 1 as a",
        // `sqlite_sequence` stays when its table goes.
        "create table t (id integer primary key autoincrement); drop table t",
    ] {
        let (_dir, folder) = folder();
        db(&folder, sql);
        let before = files(&folder);
        assert_eq!(needs(&look(&folder, &[])), Needs::Tables, "{sql}");
        assert_eq!(files(&folder), before);
    }
    // Only `sqlite_` is kept for SQLite, so this one is the app's.
    let (_dir, folder) = folder();
    db(&folder, "create table sqlitex (v)");
    assert_eq!(error(&look(&folder, &[])).0, "app_faults");
}

#[test]
fn a_database_with_other_tables_names_the_question_and_gives_no_data() {
    let (_dir, folder) = folder();
    db(&folder, "create table other (v)");
    let before = files(&folder);
    for got in [look(&folder, &[]), prepare(&folder, &[])] {
        let (code, message) = error(&got);
        assert_eq!(code, "app_faults");
        assert!(
            message.contains("question todos: no such table: todo"),
            "{message}"
        );
    }
    assert_eq!(files(&folder), before);
}

#[test]
fn a_file_that_is_no_database_is_damaged_and_never_replaced() {
    let whole = {
        let (_dir, folder) = folder();
        db(&folder, TABLES);
        std::fs::read(folder.join("app.db")).unwrap()
    };
    // Other bytes, a short text, and a database that was cut off in its first page.
    for bytes in [&[7u8; 4096][..], b"hello", &whole[..600]] {
        let (_dir, folder) = folder();
        std::fs::write(folder.join("app.db"), bytes).unwrap();
        let before = files(&folder);
        for got in [
            look(&folder, &[]),
            prepare(&folder, &[]),
            press(&folder, &[], "add", json!({"title": "milk"})),
        ] {
            let (code, message) = error(&got);
            assert_eq!(code, "damaged", "{got:?}");
            assert!(message.ends_with("Go back to older data."), "{message}");
        }
        assert_eq!(files(&folder), before);
    }
}

#[test]
fn a_file_in_wal_mode_is_not_opened_by_a_look() {
    let (_dir, folder) = folder();
    db(&folder, "pragma journal_mode = wal");
    db(&folder, &format!("{TABLES}{ROW}"));
    assert_eq!(names(&folder), ["app.db"]);
    let before = files(&folder);
    assert_eq!(needs(&look(&folder, &[])), Needs::Repair);
    // No `-wal` and no `-shm`.
    assert_eq!(files(&folder), before);

    assert_eq!(state(&prepare(&folder, &[])), todo());
    assert_eq!(names(&folder), ["app.db"]);
    assert_eq!(rows(&folder, "pragma journal_mode"), [[json!("delete")]]);
    assert_eq!(state(&look(&folder, &[])), todo());
}

#[test]
fn rows_that_are_still_in_the_wal_file_are_kept() {
    let (_dir, folder) = folder();
    wal_with_rows(&folder, &format!("{TABLES}{ROW}"));
    let before = files(&folder);
    assert_eq!(needs(&look(&folder, &[])), Needs::Repair);
    assert_eq!(files(&folder), before);

    assert_eq!(state(&prepare(&folder, &[])), todo());
    assert_eq!(names(&folder), ["app.db"]);
    assert_eq!(state(&look(&folder, &[])), todo());
}

#[test]
fn a_wal_file_beside_a_file_that_is_not_in_wal_mode_is_not_opened_by_a_look() {
    let (_dir, folder) = folder();
    db(&folder, &format!("{TABLES}{ROW}"));
    std::fs::write(folder.join("app.db-wal"), [7u8; 100]).unwrap();
    let before = files(&folder);
    assert_eq!(needs(&look(&folder, &[])), Needs::Repair);
    assert_eq!(files(&folder), before);
    assert_eq!(state(&prepare(&folder, &[])), todo());
    assert_eq!(names(&folder), ["app.db"]);
}

#[test]
fn an_empty_file_beside_the_database_holds_nothing_to_repair() {
    for name in ["app.db-wal", "app.db-journal"] {
        let (_dir, folder) = folder();
        db(&folder, &format!("{TABLES}{ROW}"));
        std::fs::write(folder.join(name), "").unwrap();
        let before = files(&folder);
        assert_eq!(state(&look(&folder, &[])), todo(), "{name}");
        assert_eq!(files(&folder), before);
    }
}

#[test]
fn a_link_or_a_folder_in_place_of_a_file_of_the_database_is_damaged() {
    let (_other, elsewhere) = folder();
    db(&elsewhere, &format!("{TABLES}{ROW}"));
    let target = elsewhere.join("app.db");
    let untouched = files(&elsewhere);
    let dangling = elsewhere.join("nothing");

    for name in ["app.db", "app.db-journal", "app.db-wal"] {
        for place in ["a link", "a link to nothing", "a folder"] {
            let (_dir, folder) = folder();
            if name != "app.db" {
                db(&folder, &format!("{TABLES}{ROW}"));
            }
            let at = folder.join(name);
            match place {
                "a link" => symlink(&target, at).unwrap(),
                "a link to nothing" => symlink(&dangling, at).unwrap(),
                _ => std::fs::create_dir(at).unwrap(),
            }
            let before = files(&folder);
            for got in [
                look(&folder, &[]),
                prepare(&folder, &[]),
                press(&folder, &[], "add", json!({"title": "bread"})),
            ] {
                let (code, message) = error(&got);
                assert_eq!(code, "damaged", "{name}, {place}: {got:?}");
                assert!(
                    message.starts_with(&format!("{name} is a link")),
                    "{message}"
                );
            }
            assert_eq!(files(&folder), before, "{name}, {place}");
        }
    }
    assert_eq!(files(&elsewhere), untouched);
}

#[test]
fn a_database_with_a_second_name_is_damaged_and_stays_as_it_is() {
    let (_dir, other) = folder();
    db(&other, TABLES);
    let (_mine, mine) = folder();
    std::fs::hard_link(other.join("app.db"), mine.join("app.db")).unwrap();
    // Both names are one file, so neither app may use it.
    for folder in [&mine, &other] {
        let before = files(folder);
        for got in [
            look(folder, &[]),
            prepare(folder, &[]),
            press(folder, &[], "add", json!({"title": "milk"})),
        ] {
            let (code, message) = error(&got);
            assert_eq!(code, "damaged", "{message}");
            assert!(message.starts_with("app.db is a link"), "{message}");
            assert!(message.ends_with("Go back to older data."), "{message}");
        }
        assert_eq!(files(folder), before);
    }
}

#[test]
fn a_data_folder_that_is_not_there_has_no_tables() {
    let (_dir, folder) = folder();
    let gone = folder.join("gone");
    assert_eq!(needs(&look(&gone, &[])), Needs::Tables);
    assert!(!gone.exists());
    assert!(names(&folder).is_empty());
}

#[test]
fn a_journal_of_a_running_write_is_no_reason_to_repair() {
    let (_dir, folder) = folder();
    db(&folder, &format!("{TABLES}{ROW}"));
    let writer = rusqlite::Connection::open(folder.join("app.db")).unwrap();
    writer
        .execute_batch("begin immediate; insert into todo (title) values ('bread');")
        .unwrap();
    assert!(folder.join("app.db-journal").exists());
    assert_eq!(state(&look(&folder, &[])), todo());
    // While it writes the file itself, nobody can read.
    writer.execute_batch("rollback; begin exclusive;").unwrap();
    assert_eq!(error(&look(&folder, &[])).0, "busy");
}

#[test]
fn a_question_can_not_change_the_file() {
    let (_dir, folder) = folder();
    db(&folder, &format!("{TABLES}{ROW}"));
    let before = files(&folder);
    let queries = [(
        "queries.sql",
        "-- name: gone :many\nwith w as (select 1) delete from todo returning id",
    )];
    for got in [look(&folder, &queries), prepare(&folder, &queries)] {
        let (code, message) = error(&got);
        assert_eq!(code, "app_faults");
        assert!(message.contains("can't delete from `todo`"), "{message}");
    }
    assert_eq!(files(&folder), before);
}

#[test]
fn a_page_that_is_damaged_inside_the_file_is_found_when_it_is_read() {
    let (_dir, folder) = folder();
    db(&folder, &format!("{TABLES}{ROW}"));
    // The second page is that of the table. The first, with the tables' names, stays whole.
    let mut bytes = std::fs::read(folder.join("app.db")).unwrap();
    bytes[4096..8192].fill(7);
    std::fs::write(folder.join("app.db"), bytes).unwrap();
    let before = files(&folder);
    for got in [
        look(&folder, &[]),
        prepare(&folder, &[]),
        press(&folder, &[], "add", json!({"title": "bread"})),
    ] {
        let (code, message) = error(&got);
        assert_eq!(code, "damaged", "{got:?}");
        assert!(message.ends_with("Go back to older data."), "{message}");
    }
    assert_eq!(files(&folder), before);
}

/// SQLite throws away what is left beside a database that is gone.
#[test]
fn helper_files_without_their_database_do_not_keep_a_prepare_from_making_the_tables() {
    let (_dir, folder) = folder();
    wal_with_rows(&folder, &format!("{TABLES}{ROW}"));
    std::fs::remove_file(folder.join("app.db")).unwrap();
    std::fs::write(folder.join("app.db-journal"), [7u8; 512]).unwrap();
    let before = files(&folder);
    assert_eq!(needs(&look(&folder, &[])), Needs::Tables);
    assert_eq!(files(&folder), before);
    assert_eq!(state(&prepare(&folder, &[])), json!({"todos": []}));
    assert_eq!(names(&folder), ["app.db"]);
}
