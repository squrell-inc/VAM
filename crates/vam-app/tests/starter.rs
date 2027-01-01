//! The starter app that the guide holds (full-apps FA-R106), through all that a publish and a press
//! do, and the two ways that the guide gives to change its tables, on rows.

mod common;

use std::collections::BTreeMap;

use common::{folder, rows};
use serde_json::{json, Value};
use vam_spec::app_core::{CoreAnswer, CoreAsk, CoreRequest, OldTables};
use vam_spec::app_files::Files;
use vam_spec::app_place;
use vam_spec::blocks::{with_here, Checked};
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
        no_values: false,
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
            person: None,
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

/// The files of the example CRM of the guide (full-apps FA-R400).
fn crm() -> Files {
    macro_rules! files {
        ($($name:literal),*) => {
            [$(($name, include_str!(
                concat!("../../vam-orchestrator/skills/vam-pages/crm/", $name)
            ))),*]
        };
    }
    files!(
        "app.blocks",
        "screens/people.blocks",
        "screens/person.blocks",
        "screens/deals.blocks",
        "screens/deal.blocks",
        "parts/cards.blocks",
        "queries.sql",
        "actions.sql",
        "logic/people.js",
        "tables.sql",
        "sample.sql",
        "look.json",
        "design/app.css"
    )
    .map(|(name, text)| (name.to_string(), text.to_string()))
    .into()
}

/// Reads and checks `files` as a publish does, and says that nothing warns.
fn published(files: &Files) -> (vam_spec::app_files::App, Value, Checked) {
    let (app, page_json, checked) = publish(files);
    assert!(checked.warnings.is_empty(), "{:?}", checked.warnings);
    (app, page_json, checked)
}

/// Reads and checks `files` as a publish does.
fn publish(files: &Files) -> (vam_spec::app_files::App, Value, Checked) {
    let raw = files
        .iter()
        .map(|(name, text)| (name.clone(), text.clone().into_bytes()));
    let read = small_app::read_app(raw.collect()).expect("the files are text");
    let app = read.app.expect("the reader takes the files");
    let columns: BTreeMap<_, _> = ask(files, CoreAsk::Check { old: None })
        .core
        .expect("the columns")
        .columns;
    let (manifest, _) = small_app::made_page_json(&app, &columns, &Default::default(), 120)
        .expect("page.json is made");
    let checked = small_app::page_faults(files, &app, &manifest.value).expect("no fault");
    assert_eq!(small_app::risky_name_warnings(&app), []);
    (app, manifest.value, checked)
}

/// The data of the screen `screen` with `values` on `folder`, drawn: the page's body.
fn screen(
    files: &Files,
    page_json: &Value,
    checked: &Checked,
    folder: &std::path::Path,
    screen: &str,
    values: Value,
) -> String {
    let place = app_place::check(page_json, &json!({"screen": screen, "values": values}))
        .expect("a place of the app");
    let got = ask(
        files,
        CoreAsk::Prepare {
            data_folder: at(folder),
            at: Some(place.clone()),
        },
    );
    let core = got.core.clone().unwrap_or_default();
    let state = small_app::page_data(got.state.expect("the data"), &core.more, &core.pages);
    let read = vam_spec::app_files::read(files).expect("the reader takes the files");
    let data = with_here(&state, &place);
    let page = small_app::drawn_here(files, &read, page_json, checked, &data);
    page.unwrap_or_else(|faults| panic!("{screen}: {faults:?}"))
        .body
}

#[test]
fn the_crm_publishes_draws_each_screen_and_takes_each_button() {
    let files = crm();
    let (app, page_json, checked) = published(&files);
    for (name, text) in files
        .iter()
        .filter(|(name, _)| name.starts_with("screens/"))
    {
        let body = text.split_once('\n').expect("a route line").1;
        let program = vam_spec::blocks::parse(&body.replace("screen = ", "root = ")).expect(name);
        assert_eq!(
            vam_spec::blocks::layout::warnings(&program),
            [""; 0],
            "{name}"
        );
    }

    // Every screen, with no rows and with the sample rows. Light and dark are the same page.
    let (_dir, empty) = folder();
    ask(
        &files,
        CoreAsk::Prepare {
            data_folder: at(&empty),
            at: None,
        },
    );
    for name in ["people", "deals"] {
        screen(&files, &page_json, &checked, &empty, name, json!({}));
    }
    let (_dir, folder) = folder();
    ask(
        &files,
        CoreAsk::Sample {
            data_folder: at(&folder),
        },
    );
    let drawn =
        |name: &str, values: Value| screen(&files, &page_json, &checked, &folder, name, values);
    assert!(drawn("people", json!({})).contains("Tom Hale"));
    assert!(!drawn("people", json!({"q": "mira"})).contains("Tom Hale"));
    assert!(drawn("person", json!({"id": 1})).contains("Met at the fair"));
    assert!(drawn("deals", json!({"stage": "Offer"})).contains("Autumn order"));
    assert!(drawn("deal", json!({"id": 1})).contains("Send offer"));
    assert_eq!(app.screens.len(), 4);

    // Each button, and the screen after it.
    let buttons: std::collections::BTreeSet<&str> =
        app.actions.iter().map(|a| a.name.as_str()).collect();
    assert_eq!(
        buttons.into_iter().collect::<Vec<_>>(),
        [
            "add_deal",
            "add_note",
            "add_person",
            "lose_deal",
            "offer_deal",
            "win_deal"
        ]
    );
    for (action, values, message) in [
        (
            "add_person",
            json!({"name": "Ana Costa", "company": "Kite Labs"}),
            "Ana Costa added",
        ),
        (
            "add_deal",
            json!({"contact": 3, "title": "Yearly plan", "value": 700}),
            "Deal added",
        ),
        (
            "add_note",
            json!({"contact": 3, "what": "Called"}),
            "Note saved",
        ),
        ("offer_deal", json!({"id": 1}), "Moved to Offer"),
        ("lose_deal", json!({"id": 2}), "Deal lost"),
        // The free move can't reopen a closed deal.
        ("offer_deal", json!({"id": 2}), "Moved to Offer"),
    ] {
        let got = press(&files, &folder, action, values);
        assert_eq!(got.result.as_ref().unwrap().message, message);
    }
    assert!(drawn("person", json!({"id": 3})).contains("Yearly plan"));
    assert!(drawn("deal", json!({"id": 1})).contains("Won"));
    assert!(drawn("person", json!({"id": 1})).contains("Shop refit moved to Offer"));
    press(&files, &folder, "win_deal", json!({"id": 1}));
    assert_eq!(
        rows(
            &folder,
            "select id, stage from deal where id < 3 order by id"
        ),
        [[json!(1), json!("Won")], [json!(2), json!("Lost")]]
    );
}

/// The recipes of the guide as apps (FA-R402), each with its files.
fn recipes() -> Vec<(String, Files)> {
    let text = include_str!("../../vam-orchestrator/skills/vam-pages/recipes.md");
    text.split("\n## ")
        .skip(1)
        .map(|recipe| {
            let files = (recipe
                .split("```")
                .collect::<Vec<_>>()
                .windows(2)
                .step_by(2))
            .map(|pair| {
                // The file's name stands in the line above its fence.
                let file = pair[0].trim_end().rsplit('`').nth(1).expect("a name");
                let (_, body) = pair[1].split_once('\n').expect("a fence line");
                (file.to_string(), body.to_string())
            })
            .collect();
            (recipe.lines().next().unwrap().to_string(), files)
        })
        .collect()
}

#[test]
fn every_recipe_publishes_draws_and_takes_each_button() {
    let all = recipes();
    assert_eq!(all.len(), 4);
    for (name, files) in all {
        let (app, _, checked) = published(&files);
        let (_dir, empty) = folder();
        let first = data(ask(
            &files,
            CoreAsk::Prepare {
                data_folder: at(&empty),
                at: None,
            },
        ));
        small_app::drawn(&checked, &first).unwrap_or_else(|f| panic!("{name}, no rows: {f:?}"));
        let (_dir, folder) = folder();
        let sample = data(ask(
            &files,
            CoreAsk::Sample {
                data_folder: at(&folder),
            },
        ));
        small_app::drawn(&checked, &sample).unwrap_or_else(|f| panic!("{name}: {f:?}"));
        if name == "form" {
            // 25 days less the 12 of the approved request, both ends counted.
            assert_eq!(sample["days"], json!({"remaining": 13}));
        }
        for action in &app.actions {
            let values = match action.name.as_str() {
                "close_month" => json!({}),
                "add_customer" => {
                    json!({"name": "Oak", "owner": "Asha Rao", "renews": "2027-01-01"})
                }
                "send_request" => {
                    json!({"kind": "Other", "first_day": "2027-01-04", "last_day": "2027-01-05"})
                }
                "add_order" => json!({"what": "Tags", "customer": "Elm Bakery"}),
                _ => json!({"id": 1}),
            };
            let got = press(&files, &folder, &action.name, values);
            small_app::drawn(&checked, &data(got))
                .unwrap_or_else(|f| panic!("{name}, {}: {f:?}", action.name));
        }
    }
}

/// The files that a chapter shows as `apps/club/<name>` with a fence under it.
fn club(chapter: &'static str) -> impl Iterator<Item = (String, String)> {
    chapter.split("\n`apps/club/").skip(1).map(|part| {
        let (name, rest) = part.split_once("`\n```\n").expect("a fence under the name");
        let body = rest.split("```").next().expect("a closed fence");
        (name.to_string(), body.to_string())
    })
}

/// The SQL and JavaScript of `screens.md`, `logic.md` and `parts.md` are one app that runs
/// (FA-R400).
#[test]
fn the_examples_of_the_chapters_run_on_rows() {
    const LOGIC: &str = include_str!("../../vam-orchestrator/skills/vam-pages/logic.md");
    let mut files: Files = club(include_str!(
        "../../vam-orchestrator/skills/vam-pages/screens.md"
    ))
    .chain(club(LOGIC))
    .chain(club(include_str!(
        "../../vam-orchestrator/skills/vam-pages/parts.md"
    )))
    .collect();
    // No screen of the chapters shows the parts or the reading logic, so one does here.
    let person = files.get_mut("screens/person.blocks").expect("the screen");
    let shown = person.replace(
        "Heading(data.person.name), ",
        "Heading(data.person.name), MemberCard(data.person), \
         StageBar(data.summary, \"Stages\"), Leave(data.person.id), ",
    );
    assert_ne!(&shown, person);
    *person = shown;
    let (_, page_json, checked) = publish(&files);
    // `logic.md` shows two actions that no screen of the chapters asks for.
    let warnings: Vec<&str> = checked
        .warnings
        .iter()
        .map(|w| w.message.as_str())
        .collect();
    assert_eq!(
        warnings,
        ["add_member", "add_notes"]
            .map(|name| format!("action '{name}' is not used by any Form or Button"))
    );
    let (_dir, folder) = folder();
    for (action, values, message) in [
        ("add_person", json!({"name": "Ada"}), "Ada added"),
        ("add_member", json!({"name": "Ben"}), "Ben joined"),
        ("add_note", json!({"contact": 1, "body": "Met"}), "Noted"),
        (
            "add_notes",
            json!({"contact": 2, "lines": [{"body": "Paid"}, {"body": "Came"}]}),
            "2 notes added",
        ),
        ("set_stage", json!({"id": 2, "stage": "Left"}), "Now Left"),
    ] {
        let got = press(&files, &folder, action, values);
        assert_eq!(got.result.as_ref().expect(action).message, message);
    }
    assert_eq!(
        rows(&folder, "select name, stage from person order by id"),
        [[json!("Ada"), json!("New")], [json!("Ben"), json!("Left")]]
    );
    let drawn =
        |name: &str, values: Value| screen(&files, &page_json, &checked, &folder, name, values);
    assert!(drawn("people", json!({"q": "ad"})).contains("Ada"));
    let person = drawn("person", json!({"id": 2}));
    assert!(
        person.contains("Paid") && person.contains("Left: 1"),
        "{person}"
    );
    assert!(drawn("notes", json!({})).contains("Came"));

    // The statement for a list of rows, as `logic.md` shows it.
    let sql = LOGIC.split("```sql\n").nth(1).expect("the statement");
    let sql = &sql[..sql.find("```").unwrap()];
    let request = |ask| {
        common::request(
            &[
                (
                    "tables.sql",
                    "create table item (id integer primary key, what text not null);\n",
                ),
                (
                    "queries.sql",
                    "-- name: items :many\nselect what from item order by id;\n",
                ),
                (
                    "actions.sql",
                    &format!("-- name: add_items (lines: list(what: text)) :free\n{sql}"),
                ),
            ],
            ask,
        )
    };
    let (_dir, folder) = common::folder();
    let got = common::answer(&request(CoreAsk::Prepare {
        data_folder: at(&folder),
        at: None,
    }));
    assert!(got.ok, "{got:?}");
    let got = common::answer(&request(CoreAsk::Press {
        data_folder: at(&folder),
        action: "add_items".to_string(),
        values: json!({"lines": [{"what": "a"}, {"what": "b"}]})
            .as_object()
            .unwrap()
            .clone(),
        by: None,
        at: None,
        person: None,
    }));
    assert!(got.ok, "{got:?}");
    assert_eq!(
        rows(&folder, "select what from item order by id"),
        [[json!("a")], [json!("b")]]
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
        no_values: false,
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
        no_values: false,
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
