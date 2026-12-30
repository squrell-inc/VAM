//! The kind `sample` (full-apps FA-R94): a new `app.db` with the tables and the made-up rows.

mod common;

use common::{
    answer, db, error, files, folder, names, press, printed, program, request, rows, state,
};
use serde_json::json;
use vam_spec::app_core::{CoreAnswer, CoreAsk};

const SAMPLE: (&str, &str) = ("sample.sql", "insert into todo (title) values ('milk');");

fn ask(folder: &std::path::Path) -> CoreAsk {
    CoreAsk::Sample {
        data_folder: folder.to_string_lossy().into_owned(),
    }
}

fn sample(folder: &std::path::Path, own: &[(&str, &str)]) -> CoreAnswer {
    answer(&request(own, ask(folder)))
}

#[test]
fn a_sample_makes_the_tables_and_the_rows_and_answers_like_a_prepare() {
    let (_dir, folder) = folder();
    let got = printed(program(&request(&[SAMPLE], ask(&folder))));
    assert_eq!(state(&got), json!({"todos": [{"id": 1, "title": "milk"}]}));
    assert_eq!(rows(&folder, "pragma user_version"), [[json!(0)]]);
    assert_eq!(names(&folder), ["app.db"]);
}

#[test]
fn whatever_is_there_stays_as_it_was() {
    for name in ["app.db", "app.db-journal", "app.db-wal", "app.db-shm"] {
        for kind in ["rows", "empty", "link"] {
            let (_dir, folder) = folder();
            match kind {
                "rows" => std::fs::write(folder.join(name), "kept").unwrap(),
                "empty" => std::fs::write(folder.join(name), "").unwrap(),
                _ => std::os::unix::fs::symlink("nowhere", folder.join(name)).unwrap(),
            }
            let before = files(&folder);
            let got = sample(&folder, &[SAMPLE]);
            let words = format!(
                "{name} is there already, so no sample data was made. Nothing was changed."
            );
            assert_eq!(error(&got), ("refused", words.as_str()), "{name} {kind}");
            assert_eq!(files(&folder), before);
        }
    }
    let (_dir, folder) = folder();
    db(
        &folder,
        "create table mine (v); insert into mine values (1)",
    );
    let before = files(&folder);
    assert_eq!(error(&sample(&folder, &[SAMPLE])).0, "refused");
    assert_eq!(files(&folder), before);
}

#[test]
fn a_row_of_the_sample_sets_off_a_trigger() {
    let tables = format!(
        "{}create table seen (title text);\n\
         create trigger note after insert on todo begin insert into seen values (new.title); end;\n",
        common::TABLES
    );
    let (_dir, folder) = folder();
    let got = sample(&folder, &[("tables.sql", &tables), SAMPLE]);
    assert!(got.ok, "{got:?}");
    assert_eq!(rows(&folder, "select title from seen"), [[json!("milk")]]);
}

#[test]
fn a_row_that_fails_leaves_no_table() {
    let bad = (
        "sample.sql",
        "insert into todo (title) values ('a');\ninsert into todo (title) values (null);",
    );
    let (_dir, folder) = folder();
    let got = sample(&folder, &[bad]);
    assert_eq!(error(&got).0, "refused", "{got:?}");
    assert!(rows(&folder, "select name from sqlite_schema").is_empty());
}

#[test]
fn an_app_with_a_change_file_has_no_change_missing_and_takes_a_press() {
    let tables = common::TABLES.replace("title text not null,", "title text not null, due text,");
    let own = [
        ("tables.sql", tables.as_str()),
        (
            "changes/001-due.sql",
            "alter table todo add column due text;",
        ),
        SAMPLE,
    ];
    let (_dir, folder) = folder();
    assert!(sample(&folder, &own).ok);
    assert_eq!(rows(&folder, "pragma user_version"), [[json!(1)]]);
    let got = press(&folder, &own, "add", json!({"title": "bread"}));
    assert_eq!(
        state(&got),
        json!({"todos": [{"id": 1, "title": "milk"}, {"id": 2, "title": "bread"}]})
    );
    assert_eq!(got.core, None);
}
