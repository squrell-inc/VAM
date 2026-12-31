//! An answer that may hold no value of the app's data (team-apps TA-R139): SQLite's words that
//! could hold one are left out, and the file and the line stay.

mod common;

use common::{answer, db, folder, request, TABLES};
use vam_spec::app_core::{CoreAnswer, CoreAsk, CoreRequest};

const SECRET: &str = "secret-of-a-row";

/// The answer of `ask` on a folder with one row, plainly and with no values asked.
fn both(own: &[(&str, &str)], ask: fn(String, String) -> CoreAsk) -> (CoreAnswer, CoreAnswer) {
    let ((_one, data), (_two, copy)) = (folder(), folder());
    db(
        &data,
        &format!("{TABLES}insert into todo (title) values ('{SECRET}');"),
    );
    let text = |path: std::path::PathBuf| path.to_str().unwrap().to_string();
    let mut asked: CoreRequest = request(own, ask(text(data), text(copy)));
    let plain = answer(&asked);
    asked.no_values = true;
    (plain, answer(&asked))
}

fn hidden(plain: &CoreAnswer, safe: &CoreAnswer, file: &str) {
    let text = |answer: &CoreAnswer| serde_json::to_string(answer).unwrap();
    assert!(text(plain).contains(SECRET), "{plain:?}");
    assert!(!text(safe).contains(SECRET), "{safe:?}");
    let fault = &safe.core.as_ref().unwrap().faults[0];
    assert_eq!(fault.file, file);
    assert!(fault.line.is_some(), "{fault:?}");
    assert!(fault.wrong.contains("is not shown"), "{fault:?}");
}

#[test]
fn a_question_that_quotes_a_row_in_its_error() {
    let queries = "-- name: todos :many\nselect json_extract('{}', title) as x from todo;\n";
    let (plain, safe) = both(&[("queries.sql", queries)], |data_folder, _| {
        CoreAsk::Look {
            data_folder,
            at: None,
        }
    });
    hidden(&plain, &safe, "queries.sql");
}

#[test]
fn a_change_whose_trigger_raises_a_row() {
    let change = "create trigger tell before update on todo\n\
        begin select raise(abort, 'no such column: ' || new.title); end;\n\
        update todo set done = 1;";
    let (plain, safe) = both(
        &[("changes/001-tell.sql", change)],
        |data_folder, copy_folder| CoreAsk::Trial {
            data_folder,
            copy_folder,
            at: None,
        },
    );
    hidden(&plain, &safe, "changes/001-tell.sql");
}

#[test]
fn a_rule_of_the_tables_still_says_its_names() {
    let change = "update todo set done = 2;";
    let (_, safe) = both(
        &[("changes/001-done.sql", change)],
        |data_folder, copy_folder| CoreAsk::Trial {
            data_folder,
            copy_folder,
            at: None,
        },
    );
    let fault = &safe.core.as_ref().unwrap().faults[0];
    assert!(
        fault.wrong.starts_with("CHECK constraint failed"),
        "{fault:?}"
    );
}
