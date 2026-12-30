//! The starter app that the guide holds (full-apps FA-R106), through all that a publish and a press
//! do, and the two ways that the guide gives to change its tables, on rows.

mod common;

use std::collections::BTreeMap;

use common::{folder, rows};
use serde_json::{json, Value};
use vam_spec::app_core::{CoreAnswer, CoreAsk, CoreRequest, OldTables};
use vam_spec::app_files::Files;
use vam_spec::small_app;

const DIR: &str = "../../vam-orchestrator/skills/vam-pages";
const GUIDE: &str = include_str!("../../vam-orchestrator/skills/vam-pages/apps.head.md");

fn starter() -> Files {
    macro_rules! files {
        ($($name:literal),*) => {
            [$(($name, include_str!(
                concat!("../../vam-orchestrator/skills/vam-pages/starter/", $name)
            ))),*]
        };
    }
    files!(
        "app.blocks",
        "queries.sql",
        "actions.sql",
        "tables.sql",
        "sample.sql"
    )
    .map(|(name, text)| (name.to_string(), text.to_string()))
    .into()
}

fn ask(files: &Files, ask: CoreAsk) -> CoreAnswer {
    let got = common::answer(&CoreRequest {
        files: files.clone(),
        ask,
        limit_ms: 30_000,
    });
    assert!(got.ok, "{got:?}");
    got
}

fn at(folder: &std::path::Path) -> String {
    folder.to_string_lossy().into_owned()
}

fn press(files: &Files, folder: &std::path::Path, action: &str, values: Value) -> CoreAnswer {
    ask(
        files,
        CoreAsk::Press {
            data_folder: at(folder),
            action: action.to_string(),
            values: values.as_object().unwrap().clone(),
            by: None,
            at: None,
        },
    )
}

/// The data of the page, as an answer gives it.
fn data(answer: CoreAnswer) -> Value {
    small_app::page_data(answer.state.expect("the data"), &[], &Default::default())
}

#[test]
fn the_starter_app_publishes_draws_and_takes_each_button() {
    let files = starter();
    let bytes: usize = files.values().map(String::len).sum();
    assert!(bytes <= 2048, "{DIR}/starter is {bytes} bytes");

    // The reader, then the real core's check.
    let raw = files
        .iter()
        .map(|(name, text)| (name.clone(), text.clone().into_bytes()));
    let read = small_app::read_app(raw.collect()).expect("the files are text");
    let app = read.app.expect("the reader takes the files");
    let columns: BTreeMap<_, _> = ask(&files, CoreAsk::Check { old: None })
        .core
        .expect("the columns")
        .columns;

    // `page.json`, and the page without a fault or warning.
    let (manifest, _) = small_app::made_page_json(&app, &columns, &Default::default(), 120)
        .expect("page.json is made");
    let checked = small_app::page_faults(&files, &app, &manifest.value).expect("no fault");
    assert!(checked.warnings.is_empty(), "{:?}", checked.warnings);
    assert_eq!(
        vam_spec::blocks::layout::warnings(&checked.program),
        [""; 0]
    );
    assert_eq!(small_app::risky_name_warnings(&app), []);

    // Drawn with no data, and with the sample rows.
    let (_dir, empty) = folder();
    let first = data(ask(
        &files,
        CoreAsk::Prepare {
            data_folder: at(&empty),
            at: None,
        },
    ));
    assert_eq!(first, json!({"todos": [], "totals": {"open": 0}}));
    small_app::drawn(&checked, &first).expect("drawn with no data");

    let (_dir, folder) = folder();
    let sample = data(ask(
        &files,
        CoreAsk::Sample {
            data_folder: at(&folder),
        },
    ));
    assert_eq!(sample["totals"], json!({"open": 1}));
    small_app::drawn(&checked, &sample).expect("drawn with the sample rows");

    // Each button, and the page after it.
    let buttons: Vec<&str> = app.actions.iter().map(|a| a.name.as_str()).collect();
    assert_eq!(buttons, ["add", "done", "remove"]);
    for (action, values, message, open) in [
        (
            "add",
            json!({"title": "Water plants"}),
            "Added Water plants",
            2,
        ),
        ("done", json!({"id": 1}), "Done", 1),
        ("remove", json!({"id": 2}), "Removed", 1),
    ] {
        let got = press(&files, &folder, action, values);
        assert_eq!(got.result.as_ref().unwrap().message, message);
        let state = data(got);
        assert_eq!(state["totals"], json!({"open": open}), "{action}");
        small_app::drawn(&checked, &state).expect(action);
    }
    assert_eq!(
        rows(&folder, "select id, title, done from todo order by id"),
        [
            [json!(1), json!("Buy milk"), json!(1)],
            [json!(3), json!("Water plants"), json!(0)],
        ]
    );
}

const ROWS: &str = "select id, title, due, done from todo order by id";

/// Checks `new` against `old`, as a publish does, and then runs what is missing on the data.
fn change(old: &Files, new: &Files, changes: u32, folder: &std::path::Path, file: &str) {
    ask(
        new,
        CoreAsk::Check {
            old: Some(OldTables {
                tables: old["tables.sql"].clone(),
                changes,
            }),
        },
    );
    let got = ask(
        new,
        CoreAsk::Prepare {
            data_folder: at(folder),
            at: None,
        },
    );
    assert_eq!(got.core.unwrap().changes, [file]);
}

#[test]
fn the_guides_change_file_and_a_table_made_anew_lose_no_row() {
    let first = starter();
    let (_dir, folder) = folder();
    ask(
        &first,
        CoreAsk::Sample {
            data_folder: at(&folder),
        },
    );
    let before = rows(&folder, ROWS);
    assert_eq!(before.len(), 2);

    // The change file of the guide, as it stands there, and the new column last.
    let sql = GUIDE.split("```sql\n").nth(1).expect("the change file");
    let sql = &sql[..sql.find("```").unwrap()];
    assert!(GUIDE.contains("`001-owner.sql`"));
    let mut second = first.clone();
    let tables = &first["tables.sql"];
    let with_owner = tables.replace("-- 1 when done\n", "-- 1 when done\n  , owner text\n");
    assert_ne!(&with_owner, tables);
    second.insert("tables.sql".into(), with_owner);
    second.insert("changes/001-owner.sql".into(), sql.to_string());
    change(&first, &second, 0, &folder, "changes/001-owner.sql");
    assert_eq!(rows(&folder, ROWS), before);
    assert_eq!(
        rows(&folder, "select owner from todo"),
        [[Value::Null], [Value::Null]]
    );

    // What `alter table` can't do: a rule on a column, with a view, a trigger and an index on the table.
    const VIEW: &str = "create view open_todo as select title from todo where done = 0;\n";
    const TRIGGER: &str = "create trigger trimmed after insert on todo begin\n\
        update todo set title = trim(title) where id = new.id;\nend;\n";
    const INDEX: &str = "create index todo_due on todo (due);\n";
    let mut old = second.clone();
    *old.get_mut("tables.sql").unwrap() += &format!("{VIEW}{TRIGGER}{INDEX}");
    let (_dir, folder) = common::folder();
    ask(
        &old,
        CoreAsk::Sample {
            data_folder: at(&folder),
        },
    );
    let before = rows(&folder, ROWS);

    let table = |name: &str| {
        format!(
            "create table {name} (\n  id integer primary key,\n  title text not null,\n  \
             due date,\n  done integer not null default 0 check (done in (0, 1)),\n  \
             owner text\n);\n"
        )
    };
    // The guide says to drop the view first: without that the change is refused.
    let mut kept = old.clone();
    let no_drop = format!(
        "{}insert into todo_new select * from todo;\ndrop table todo;\n\
         alter table todo_new rename to todo;\n",
        table("todo_new")
    );
    kept.insert(
        "tables.sql".into(),
        format!("{}{VIEW}{TRIGGER}{INDEX}", table("todo")),
    );
    kept.insert("changes/002-done.sql".into(), no_drop);
    let refused = common::answer(&CoreRequest {
        files: kept,
        ask: CoreAsk::Prepare {
            data_folder: at(&folder),
            at: None,
        },
        limit_ms: 30_000,
    });
    let why = refused.error.expect("the change is refused").message;
    assert!(why.contains("open_todo"), "{why}");
    assert_eq!(rows(&folder, ROWS), before);

    let mut new = old.clone();
    new.insert(
        "tables.sql".into(),
        format!("{}{VIEW}{TRIGGER}{INDEX}", table("todo")),
    );
    let rebuild = format!(
        "drop view open_todo;\ndrop trigger trimmed;\n{}\
         insert into todo_new select * from todo;\ndrop table todo;\n\
         alter table todo_new rename to todo;\n{VIEW}{TRIGGER}",
        table("todo_new")
    );
    // `drop table` took the index, and a publish refuses until the change file makes it again.
    let mut without = new.clone();
    without.insert("changes/002-done.sql".into(), rebuild.clone());
    let refused = common::answer(&CoreRequest {
        files: without,
        ask: CoreAsk::Check {
            old: Some(OldTables {
                tables: old["tables.sql"].clone(),
                changes: 1,
            }),
        },
        limit_ms: 30_000,
    });
    assert!(!refused.ok, "{refused:?}");
    let faults = refused.core.expect("the faults").faults;
    assert_eq!(faults.len(), 1, "{faults:?}");
    assert!(faults[0].wrong.contains("todo_due"), "{faults:?}");
    new.insert("changes/002-done.sql".into(), rebuild + INDEX);
    change(&old, &new, 1, &folder, "changes/002-done.sql");
    assert_eq!(rows(&folder, ROWS), before);
    assert_eq!(
        rows(&folder, "select count(*) from open_todo"),
        [[json!(1)]]
    );
}
