//! What a panic leaves behind (full-apps FA-R6): one fixed line, never the panic's own words,
//! and a saved press is still told as saved (FA-R15). Each case is a process of its own.

use std::process::{Command, Output};
use std::time::Duration;

use vam_app::{end, Run};
use vam_spec::app_core::CoreAnswer;
use vam_spec::app_files::{self, Files};

const CASE: &str = "VAM_APP_TEST_PANIC";
const SECRET: &str = "a-title-that-no-log-may-hold";

/// Not a test of its own: the process that panics.
#[test]
fn the_process_that_panics() {
    let Ok(case) = std::env::var(CASE) else {
        return;
    };
    end::guard_panics();
    let run = Run::new(Duration::from_secs(5));
    let files: Files = [
        ("app.blocks", ""),
        ("queries.sql", "-- name: todos :many\nselect 1 as a"),
        ("actions.sql", "-- name: a :free\nselect 1"),
        ("tables.sql", "create table t (x)"),
    ]
    .map(|(name, text)| (name.to_string(), text.to_string()))
    .into();
    let app = app_files::read(&files).unwrap();
    run.note_questions(&app.questions, &app.readings);
    let code = end::finish(&run, || -> CoreAnswer {
        if case == "saved" {
            let mut conn = rusqlite::Connection::open_in_memory().unwrap();
            conn.execute_batch("BEGIN").unwrap();
            run.commit(&mut conn, "Added".into()).unwrap();
        }
        panic!("{SECRET}");
    });
    std::process::exit(code.into());
}

fn panics(case: &str) -> Output {
    let out = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "the_process_that_panics", "--nocapture"])
        .env(CASE, case)
        .output()
        .unwrap();
    for stream in [&out.stdout, &out.stderr] {
        assert!(!String::from_utf8_lossy(stream).contains(SECRET), "{out:?}");
    }
    assert_eq!(
        String::from_utf8_lossy(&out.stderr),
        "vam-app could not finish the request\n"
    );
    out
}

#[test]
fn a_panic_ends_with_code_2_a_fixed_line_and_no_answer() {
    let out = panics("working");
    assert_eq!(out.status.code(), Some(2));
    assert!(!String::from_utf8_lossy(&out.stdout).contains("\"ok\""));
}

#[test]
fn a_panic_after_the_save_answers_as_saved() {
    let out = panics("saved");
    assert_eq!(out.status.code(), Some(0));
    let text = String::from_utf8_lossy(&out.stdout);
    let answer: CoreAnswer = serde_json::from_str(&text[text.find('{').unwrap()..]).unwrap();
    assert!(answer.ok && answer.state.is_none(), "{answer:?}");
    assert_eq!(answer.result.unwrap().message, "Added");
    assert_eq!(
        answer.core.unwrap().faults[0].to_string(),
        "queries.sql, line 2, question todos: the question could not be run. Open the app again."
    );
}
