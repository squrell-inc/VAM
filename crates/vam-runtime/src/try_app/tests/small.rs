//! A test of an app made of files (full-apps FA-R90 to FA-R100), with the stand-in core of
//! `core_run`: it prints the answer that a mark in the app's files gives for a kind of request,
//! and without one says what it could reach. That the real core and the test fit together is shown
//! by the scenarios.

use std::collections::BTreeMap;

use vam_spec::app_output::{read_answer, read_core, HandlerAnswer};
use vam_spec::small_app::{self, CANT_RUN, NOT_CHECKED};

use super::*;
use crate::core_run::tests::build_stand_in;

const PAGE: &str = r#"root = Page("To-do", [Button("Add", "add")])"#;
const QUERIES: &str = "-- name: total :one\nselect count(*) as count from todo;\n";
const TABLES: &str = "create table todo (id integer primary key, title text);\n";
/// The buttons; a test says by a mark what the core does for each.
const BUTTONS: [&str; 12] = [
    "add", "refuse", "faults", "much", "damaged", "busy", "late", "hang", "exit", "babble",
    "unseen", "odd",
];
const CHECK: &str =
    r#"{"ok":true,"core":{"columns":{"total":[{"name":"count","type":"INTEGER"}]}}}"#;
const START: &str = r#"{"ok":true,"state":{"total":{"count":1}}}"#;

fn actions() -> String {
    let button = |name: &&str| {
        format!("-- name: {name} :free \"Done\"\ninsert into todo (title) values ('x');\n")
    };
    BUTTONS.iter().map(button).collect()
}

fn no(code: &str, words: &str) -> String {
    json!({"ok": false, "error": {"code": code, "message": words}}).to_string()
}

/// An app made of files, on a machine with the stand-in core. `None` on a kernel that can't lock
/// it.
struct Small {
    app: App,
    core: PathBuf,
}

impl Small {
    fn new() -> Option<Self> {
        if !crate::app_handler::network_deny_available() {
            eprintln!("skipped: kernel lacks Landlock ABI 4");
            return None;
        }
        let app = App::new();
        let core = build_stand_in(app.scratch.parent().unwrap());
        let folder = app.workspace.join("apps/todo");
        std::fs::create_dir_all(folder.join("data")).unwrap();
        let small = Self {
            app: App { folder, ..app },
            core,
        };
        small.app.write("queries.sql", QUERIES);
        small.app.write("actions.sql", actions());
        small.app.write("tables.sql", TABLES);
        small.app.write("data/app.db", "rows");
        small.marks(&[("check", CHECK), ("prepare", START)]);
        Some(small)
    }

    /// Writes the page with what the core answers, by kind or `press:<button>`.
    fn marks(&self, marks: &[(&str, &str)]) {
        let marks: String = marks
            .iter()
            .map(|(key, answer)| format!("# ANSWER {key} {answer}##\n"))
            .collect();
        self.app.write("app.blocks", format!("{PAGE}\n{marks}"));
        give_to_agent(&self.app.workspace);
    }

    fn setting(&self, core: Option<PathBuf>, lease: Option<&'static str>) -> Setting<'static> {
        Setting {
            workspace: self.app.workspace.clone(),
            scratch: self.app.scratch.clone(),
            reader: self.app.reader.clone(),
            core,
            agent_name: "Builder",
            person: "",
            lease,
            files: self.app.files,
            limits: self.app.limits,
        }
    }

    /// One call, after which no copy is left and nothing runs in one.
    async fn run(&self, args: Value, setting: &Setting<'_>) -> Result<Value, String> {
        let args = vam_spec::harness::json_to_struct(&args).unwrap();
        let answer = run_in(&args, setting, PLENTY).await;
        assert!(self.app.copies().is_empty(), "a copy is left");
        answer.map(|text| serde_json::from_str(&text).unwrap())
    }

    async fn call(&self, data: &str, presses: &[&str]) -> Result<Value, String> {
        let presses: Vec<Value> = presses.iter().map(|b| button(b)).collect();
        let args = json!({"path": "apps/todo/app.blocks", "data": data, "presses": presses});
        self.run(args, &self.setting(Some(self.core.clone()), None))
            .await
    }

    async fn refused(&self, data: &str) -> String {
        self.call(data, &["add"]).await.unwrap_err()
    }
}

/// The answer of the core as vamd would get it.
fn response(printed: &str) -> RunAppHandlerResponse {
    RunAppHandlerResponse {
        stdout: printed.as_bytes().to_vec(),
        ..Default::default()
    }
}

#[tokio::test]
async fn each_word_of_data_starts_the_copy_in_its_own_way() {
    let Some(app) = Small::new() else { return };
    app.app
        .write("sample.sql", "insert into todo (title) values ('a');\n");
    // Without a mark for the first request, the stand-in says what it could reach.
    app.marks(&[("check", CHECK)]);
    let before = app.app.contents();
    for (data, there) in [("copy", "ok"), ("empty", "2"), ("sample", "2")] {
        let answer = app.call(data, &[]).await.unwrap();
        let state = &answer["state"];
        assert_eq!(state["read data"], there, "{data}: {state}");
        let folder = state["data folder"].as_str().unwrap();
        assert!(folder.ends_with("/app/data"), "{folder}");
        assert!(folder.starts_with(app.app.scratch.canonicalize().unwrap().to_str().unwrap()));
        // The locks of a test: only the copy, and no file over 100 MiB.
        assert_eq!(state["101 MiB"], "27", "{data}: {state}");
        assert_eq!(state["tcp bind"], "13");
        assert_eq!(state["tmp"], "13");
    }
    // Which kind of request each word sends.
    let sample = r#"{"ok":true,"state":{"total":{"count":7}}}"#;
    app.marks(&[("check", CHECK), ("prepare", START), ("sample", sample)]);
    for (data, count) in [("copy", 1), ("empty", 1), ("sample", 7)] {
        let answer = app.call(data, &[]).await.unwrap();
        assert_eq!(answer["state"]["total"]["count"], count, "{data}");
    }
    let mut after = app.app.contents();
    let mut before = before;
    for contents in [&mut before, &mut after] {
        contents.retain(|path, _| !path.ends_with("app.blocks"));
    }
    assert_eq!(after, before);
}

#[tokio::test]
async fn the_answer_has_the_data_the_presses_left_and_the_buttons_not_pressed() {
    let Some(mut app) = Small::new() else { return };
    // The child says by its answer whether it got the data that the press left.
    app.app = app.app.with_reader(
        "case \"$(cat)\" in\n*'\"count\":2'*) echo '{\"fault\":\"drawn with 2\"}';;\n\
         *) echo '\"ok\"';;\nesac",
    );
    let more = r#"{"ok":true,"state":{"total":{"count":1}},"core":{"more":["total"]}}"#;
    let pressed = r#"{"ok":true,"result":{"message":"Added"},"state":{"total":{"count":2}},"core":{"more":["total"]}}"#;
    app.marks(&[("check", CHECK), ("prepare", more), ("press:add", pressed)]);
    let answer = app.call("copy", &[]).await.unwrap();
    assert_eq!(
        answer["state"],
        json!({"total": {"count": 1}, "_more": ["total"]})
    );
    let answer = app.call("copy", &["add", "gone"]).await.unwrap();
    assert_eq!(answer["page"], "ok");
    assert_eq!(
        answer["state"],
        json!({"total": {"count": 2}, "_more": ["total"]})
    );
    assert_eq!(
        answer["presses"][0],
        json!({"button": "add", "result": "worked", "message": "Added", "page": "drawn with 2"})
    );
    assert_eq!(answer["presses"][1]["result"], "no_such_button");
    let names = answer["presses"][1]["message"].as_str().unwrap();
    assert!(
        names.starts_with("the app has: add, refuse, faults"),
        "{names}"
    );
    assert_eq!(answer["notPressed"][0], "refuse");
    assert!(answer.get("changes").is_none());
}

#[tokio::test]
async fn values_are_checked_before_the_core_is_asked() {
    let Some(app) = Small::new() else { return };
    app.app.write(
        "actions.sql",
        "-- name: add (title: text, id: integer) :free \"Done\"\n\
         insert into todo (id, title) values (:id, :title);\n",
    );
    let args = json!({"path": "apps/todo/app.blocks", "presses": [
        {"button": "add", "values": {"title": "a", "id": "first"}},
        {"button": "add", "values": {"title": "a".repeat(70_000), "id": 1}},
    ]});
    let setting = app.setting(Some(app.core.clone()), None);
    let answer = app.run(args, &setting).await.unwrap();
    assert_eq!(answer["presses"][0]["result"], "value_refused");
    assert_eq!(answer["presses"][0]["field"], "id");
    assert_eq!(answer["presses"][1]["error"], "input_too_large");
    assert_eq!(answer["notPressed"], json!(["add"]));
}

/// FA-R95: each row of its table, with the words that a real press makes of the same answer.
#[tokio::test]
async fn each_answer_of_the_core_has_its_result() {
    let Some(mut app) = Small::new() else { return };
    let words = format!("{}. Nothing was changed.", "r".repeat(600));
    let fault = json!({"file": "queries.sql", "line": 2, "place": {"question": "total"},
        "wrong": "no such column: due", "fix": "Name it."});
    let unseen = json!({"ok": true, "result": {"message": "Done"}, "core": {"faults": [fault]}});
    let answers = [
        (
            "add",
            json!({"ok": true, "result": {"message": "m".repeat(300)}, "state": {}}).to_string(),
        ),
        ("refuse", no("refused", &words)),
        ("faults", no("app_faults", "queries.sql: wrong")),
        ("much", no("too_much_data", "too much")),
        ("damaged", no("damaged", "damaged. Go back to older data.")),
        ("busy", no("busy", "the data is busy")),
        ("late", no("too_slow", "it took longer than it may")),
        ("hang", "SLEEP".to_string()),
        ("exit", "EXIT 7".to_string()),
        ("babble", "hello".to_string()),
        ("unseen", unseen.to_string()),
        ("odd", no("needs_prepare", &"w".repeat(1500))),
    ];
    let keys: Vec<String> = answers.iter().map(|(a, _)| format!("press:{a}")).collect();
    let mut marks = vec![("check", CHECK), ("prepare", START)];
    marks.extend(keys.iter().zip(&answers).map(|(k, (_, a))| (&**k, &**a)));
    app.marks(&marks);
    app.app.limits.total = Duration::from_secs(60);
    let answer = app.call("copy", &BUTTONS).await.unwrap();
    let presses = answer["presses"].as_array().unwrap();
    let of = |name: &str| &presses[BUTTONS.iter().position(|b| *b == name).unwrap()];
    let shown = |name: &str| {
        let press = of(name);
        (press["result"].clone(), press["error"].clone())
    };
    assert_eq!(of("add")["message"], "m".repeat(200));
    assert_eq!(shown("refuse"), (json!("app_refused"), json!("refused")));
    assert_eq!(of("refuse")["message"], words);
    for (name, code) in [
        ("faults", "app_faults"),
        ("much", "too_much_data"),
        ("damaged", "damaged"),
        ("busy", "busy"),
        ("exit", "handler_exit"),
        ("babble", "handler_bad_output"),
        ("odd", "needs_prepare"),
    ] {
        assert_eq!(shown(name), (json!("failed"), json!(code)), "{name}");
    }
    assert_eq!(of("odd")["message"], "w".repeat(1000));
    let HandlerAnswer::Refused { message, .. } =
        read_answer(&response(&no("damaged", "damaged. Go back to older data.")))
    else {
        panic!("not an error");
    };
    assert_eq!(of("damaged")["message"], message);
    for name in ["late", "hang"] {
        assert_eq!(of(name)["result"], "timed_out", "{name}");
    }
    // Saved, and a question failed after it: a real press says the same.
    let core = read_core(&response(&unseen.to_string())).unwrap();
    assert_eq!(of("unseen")["result"], "worked");
    assert_eq!(of("unseen")["message"], small_app::saved_unseen(&core));
    assert_eq!(of("unseen")["page"], core.faults[0].to_string());
    assert_eq!(answer["state"], json!({}));
}

#[tokio::test]
async fn a_first_request_that_fails_ends_the_test() {
    let Some(app) = Small::new() else { return };
    let change = "changes/001-due.sql";
    let faults = |changes: &[&str]| {
        json!({"ok": true, "core": {"changes": changes, "faults": [
            {"file": "queries.sql", "line": 2, "place": {"question": "total"},
             "wrong": "no such column: due", "fix": "Name it."}]}})
        .to_string()
    };
    let lost = "changes/001-due.sql, line 1: it would lose values. Nothing was changed.";
    for (answer, data, text) in [
        (
            no("app_faults", "queries.sql, line 2: no such column: due."),
            "copy",
            "app_faults: queries.sql, line 2: no such column: due; no button was pressed. This is \
             a copy of today's data. If you changed tables.sql, add a file in changes/.",
        ),
        (
            no("app_faults", "queries.sql: wrong"),
            "empty",
            "app_faults: queries.sql: wrong; no button was pressed",
        ),
        (
            faults(&[change]),
            "copy",
            "app_faults: queries.sql, line 2, question total: no such column: due. Name it; no \
             button was pressed",
        ),
        (
            no("change_failed", lost),
            "copy",
            "change_failed: changes/001-due.sql, line 1: it would lose values. Nothing was \
             changed; no button was pressed",
        ),
        (
            no("damaged", "the file is damaged. Go back to older data."),
            "copy",
            "damaged: the file is damaged. Go back to older data; no button was pressed",
        ),
        (
            "EXIT 7".to_string(),
            "copy",
            "handler_exit: the handler exited with code 7; no button was pressed",
        ),
        (
            "hello".to_string(),
            "copy",
            "handler_bad_output: the handler's output is not the contract JSON: stdout is not one \
             JSON object; no button was pressed",
        ),
        (
            "SLEEP".to_string(),
            "copy",
            "too_slow: the handler ran longer than 10 seconds and was stopped; no button was \
             pressed",
        ),
    ] {
        app.marks(&[("check", CHECK), ("prepare", &answer)]);
        assert_eq!(app.refused(data).await, text);
    }
}

#[tokio::test]
async fn the_change_files_that_ran_are_named() {
    let Some(app) = Small::new() else { return };
    std::fs::create_dir(app.app.folder.join("changes")).unwrap();
    for name in ["changes/001-due.sql", "changes/002-shop.sql"] {
        app.app
            .write(name, "alter table todo add column due text;\n");
    }
    let ran = r#"{"ok":true,"state":{},"core":{"changes":["changes/001-due.sql","changes/002-shop.sql"]}}"#;
    app.marks(&[("check", CHECK), ("prepare", ran)]);
    let database = std::fs::read(app.app.folder.join("data/app.db")).unwrap();
    let answer = app.call("copy", &[]).await.unwrap();
    assert_eq!(
        answer["changes"],
        json!(["changes/001-due.sql", "changes/002-shop.sql"])
    );
    let left = std::fs::read(app.app.folder.join("data/app.db")).unwrap();
    assert_eq!(left, database);
}

/// FA-R91: what vamd says of the same files.
#[tokio::test]
async fn a_fault_of_the_files_or_the_check_reads_as_at_publishing() {
    let Some(app) = Small::new() else { return };
    let check = |answer: &str| app.marks(&[("check", answer)]);

    let fault = json!({"file": "actions.sql", "line": 3, "place": {"action": "add"},
        "wrong": "table todo has no column named titel. Did you mean title?", "fix": ""});
    check(&json!({"ok": false, "core": {"faults": [fault]}}).to_string());
    assert_eq!(
        app.refused("copy").await,
        "page_refused: actions.sql, line 3, action add: table todo has no column named titel. Did \
         you mean title?"
    );
    check(&no("too_much_data", "the answers are too large"));
    assert_eq!(
        app.refused("copy").await,
        "page_refused: the answers are too large"
    );
    // No answer, or one that says nothing of the files.
    for silent in ["EXIT 3", "hello", &no("busy", "busy"), r#"{"ok":true}"#] {
        check(silent);
        assert_eq!(app.refused("copy").await, NOT_CHECKED, "{silent}");
    }

    let as_read = |app: &Small| {
        let raw: BTreeMap<String, Vec<u8>> =
            ["app.blocks", "actions.sql", "queries.sql", "tables.sql"]
                .iter()
                .filter_map(|name| {
                    Some((
                        name.to_string(),
                        std::fs::read(app.app.folder.join(name)).ok()?,
                    ))
                })
                .collect();
        match small_app::read_app(raw) {
            Ok(read) => small_app::refused(&read.app.unwrap_err()),
            Err(faults) => small_app::refused(&faults),
        }
    };
    app.app.write("queries.sql", b"\xff");
    assert_eq!(app.refused("copy").await, as_read(&app));
    std::fs::remove_file(app.app.folder.join("queries.sql")).unwrap();
    std::fs::remove_file(app.app.folder.join("tables.sql")).unwrap();
    let text = app.refused("copy").await;
    assert_eq!(text, as_read(&app));
    assert!(
        text.contains("queries.sql") && text.contains("tables.sql"),
        "{text}"
    );
}

#[tokio::test]
async fn a_damaged_file_no_sample_and_no_core_are_said_before_any_press() {
    let Some(app) = Small::new() else { return };
    assert_eq!(
        app.refused("sample").await,
        "apps/todo has no sample.sql. Write it, or test with `empty`"
    );
    let database = app.app.folder.join("data/app.db");
    std::fs::remove_file(&database).unwrap();
    symlink(app.app.folder.join("tables.sql"), &database).unwrap();
    assert_eq!(
        app.refused("copy").await,
        "damaged: app.db is a link or a folder, not a file; no button was pressed"
    );
    app.call("empty", &[]).await.unwrap();

    let args = json!({"path": "apps/todo/app.blocks"});
    let error = app.run(args, &app.setting(None, None)).await.unwrap_err();
    assert_eq!(error, CANT_RUN);
}

#[tokio::test]
async fn a_write_that_was_cut_off_is_tested_on_a_copy_and_stays() {
    let Some(app) = Small::new() else { return };
    app.app.write("data/app.db-journal", "half a write");
    give_to_agent(&app.app.workspace);
    let before = app.app.contents();
    app.call("copy", &["add"]).await.unwrap();
    assert_eq!(app.app.contents(), before);
}

#[tokio::test]
async fn the_time_ends_in_a_check_a_prepare_and_a_press() {
    let Some(mut app) = Small::new() else { return };
    app.app.limits.total = Duration::from_secs(2);
    for marks in [
        &[("check", "SLEEP")][..],
        &[("check", CHECK), ("prepare", "SLEEP")][..],
    ] {
        app.marks(marks);
        let answer = app.call("copy", &["add"]).await.unwrap();
        assert_eq!(answer["presses"][0]["result"], "not_run");
        let note = answer["notes"][0].as_str().unwrap();
        assert!(note.contains("before the first press"), "{note}");
        assert!(answer["notPressed"].as_array().unwrap().len() == BUTTONS.len());
    }
    app.marks(&[("check", CHECK), ("prepare", START), ("press", "SLEEP")]);
    let started = Instant::now();
    let answer = app.call("copy", &["add", "refuse"]).await.unwrap();
    assert!(started.elapsed() < Duration::from_secs(6));
    assert_eq!(answer["presses"][0]["result"], "timed_out");
    assert_eq!(
        answer["presses"][0]["message"],
        "the test's own time ran out"
    );
    assert_eq!(answer["presses"][1]["result"], "not_run");
}

#[tokio::test]
async fn a_stopped_run_ends_the_test_in_its_check_or_first_request() {
    let Some(app) = Small::new() else { return };
    for (lease, marks) in [
        ("urn:vam:lease:try-small-check", &[("check", "SLEEP")][..]),
        (
            "urn:vam:lease:try-small-prepare",
            &[("check", CHECK), ("prepare", "SLEEP")][..],
        ),
    ] {
        app.marks(marks);
        let stop = async {
            tokio::time::sleep(Duration::from_secs(1)).await;
            crate::exec::cancel_active_lease(lease)
        };
        let setting = app.setting(Some(app.core.clone()), Some(lease));
        let args = json!({"path": "apps/todo/app.blocks"});
        let started = Instant::now();
        let (answer, stopped) = tokio::join!(app.run(args, &setting), stop);
        assert!(stopped);
        assert!(started.elapsed() < Duration::from_secs(5));
        assert_eq!(answer.unwrap_err(), "the run was stopped");
    }
}

/// FA-R92: what the page check gets, and a fault of it in the answer.
#[tokio::test]
async fn the_page_is_drawn_from_the_files_and_its_fault_is_given() {
    let Some(mut app) = Small::new() else { return };
    let fault = "x".repeat(1500);
    // The child can write nowhere, so it says by its answer whether the request is the one meant.
    let wanted = r#"*'"dir":"","files":[],"program":""'*'"type":"integer"'*'"app":{"files":{"actions.sql"'*'count(*) as count'*"#;
    app.app = app.app.with_reader(&format!(
        "case \"$(cat)\" in\n{wanted}) echo '{{\"fault\":\"{fault}\"}}';;\n*) echo '\"ok\"';;\nesac"
    ));
    let answer = app.call("copy", &["add"]).await.unwrap();
    let page = answer["page"].as_str().unwrap();
    assert_eq!(page.chars().count(), 1000);
    // A fault of the page stops no press.
    assert_eq!(answer["presses"][0]["button"], "add");
}

/// FA-R289: the page check draws the first screen, so it gets no other screen's data.
#[tokio::test]
async fn a_press_that_leaves_the_first_screen_says_so_and_draws_nothing() {
    let Some(mut app) = Small::new() else { return };
    // A draw with the data of a press is a fault here.
    app.app = app.app.with_reader(
        "case \"$(cat)\" in\n*'\"other\":'*) echo '{\"fault\":\"drawn\"}';;\n*) echo '\"ok\"';;\nesac",
    );
    let at = json!({"screen": "person", "values": {"id": 7}, "menu": null, "back": false});
    let went = json!({"ok": true, "result": {"message": "Added."}, "state": {"other": 1},
        "core": {"at": at, "went": true}});
    let long = json!({"ok": true, "result": {"message": "m".repeat(300)}, "state": {"other": 2},
        "core": {"at": at, "went": true}});
    let gone = json!({"ok": true, "result": {"message": "Deleted"}, "core": {"gone": true}});
    app.marks(&[
        ("check", CHECK),
        ("prepare", START),
        ("press:add", &went.to_string()),
        ("press:refuse", &gone.to_string()),
        ("press:busy", &long.to_string()),
    ]);
    let answer = app.call("copy", &["add", "refuse", "busy"]).await.unwrap();
    let presses = &answer["presses"];
    assert_eq!(
        presses[0]["message"],
        "Added. It opened the screen `person`"
    );
    assert_eq!(presses[1]["result"], "worked");
    assert_eq!(presses[1]["message"], "Deleted. The record is not there");
    let cut = presses[2]["message"].as_str().unwrap();
    assert!(cut.ends_with(". It opened the screen `person`"), "{cut}");
    for press in presses.as_array().unwrap() {
        assert_eq!(press.get("page"), None, "{press}");
    }
    assert_eq!(answer["state"]["other"], 2);
}

#[tokio::test]
async fn the_error_of_a_test_is_cut_as_a_whole() {
    let Some(app) = Small::new() else { return };
    let long = "w".repeat(1000);
    let fault = json!({"file": "queries.sql", "line": 2, "place": {"question": "total"},
        "wrong": long, "fix": long});
    let answer = json!({"ok": false, "core": {"faults": vec![fault; 20]}}).to_string();
    app.marks(&[("check", &answer)]);
    let text = app.refused("copy").await;
    assert!(
        text.starts_with("page_refused: queries.sql, line 2"),
        "{text}"
    );
    assert_eq!(text.chars().count(), 16 * 1024);
}

#[tokio::test]
async fn data_that_is_not_copied_in_time_is_said_of_the_data() {
    let Some(mut app) = Small::new() else { return };
    app.app.limits.copy = Duration::ZERO;
    assert_eq!(
        app.refused("copy").await,
        "data_too_large: the app's data could not be copied in 0 seconds; test with data \
         `sample` or `empty`"
    );
}

/// The core ends a prepare without changes before the time that the request had (FA-R69).
#[tokio::test]
async fn a_request_that_the_core_ended_itself_is_not_cut_by_the_test() {
    let Some(mut app) = Small::new() else { return };
    app.app.limits.total = Duration::from_secs(8);
    let late = no("too_slow", "it took longer than it may");
    app.marks(&[("check", CHECK), ("prepare", &late)]);
    assert_eq!(
        app.refused("copy").await,
        "too_slow: it took longer than it may; no button was pressed"
    );
}

#[tokio::test]
async fn only_a_test_that_reads_data_waits_for_a_real_press() {
    let Some(mut app) = Small::new() else { return };
    app.app.limits.busy = Duration::from_millis(200);
    app.app
        .write("sample.sql", "insert into todo (title) values ('a');\n");
    app.marks(&[("check", CHECK), ("prepare", START), ("sample", START)]);
    let _press = app.app.files.press().await;
    for data in ["empty", "sample"] {
        app.call(data, &[]).await.unwrap();
    }
    let busy = app.refused("copy").await;
    assert!(busy.starts_with("app_busy: a button"), "{busy}");
    // Nothing to copy, so nothing to wait for.
    std::fs::remove_file(app.app.folder.join("data/app.db")).unwrap();
    app.call("copy", &[]).await.unwrap();
}

#[test]
fn many_long_refusals_and_change_files_still_fit() {
    let names: Vec<String> = BUTTONS.iter().map(|b| b.to_string()).collect();
    let mut report = Report::new(names);
    report.changes = (0..200)
        .map(|i| format!("changes/{i:03}-{}.sql", "n".repeat(40)))
        .collect();
    for _ in 0..MAX_PRESSES {
        let press = Press::new("add").result("app_refused").error("refused");
        report.push(press.core_message(&"w".repeat(1000)).ran());
    }
    let text = report.text();
    assert!(text.len() <= MAX_REST_BYTES + 100, "{}", text.len());
    let answer: Value = serde_json::from_str(&text).unwrap();
    assert_eq!(answer["presses"][0]["message"], "w".repeat(1000));
    assert!(answer["presses"][39].get("message").is_none());
    assert!(answer["changes"].as_array().unwrap().len() >= 5);

    // Change files alone that don't fit: the first 5, with a note.
    let mut report = Report::new(Vec::new());
    report.changes = vec!["c".repeat(200); 200];
    let answer: Value = serde_json::from_str(&report.text()).unwrap();
    assert_eq!(answer["changes"].as_array().unwrap().len(), 5);
    let notes = answer["notes"].to_string();
    assert!(notes.contains("first 5 change files"), "{notes}");
}

/// FA-R394: an app with two screens, where `person` takes a record.
fn with_screens(app: &Small, marks: &[(&str, &str)]) {
    let marks: String = marks
        .iter()
        .map(|(key, answer)| format!("# ANSWER {key} {answer}##\n"))
        .collect();
    let entry = format!("root = Page(\"Club\", [menu, screen])\nmenu = Nav([people])\n{marks}");
    app.app.write("app.blocks", entry);
    std::fs::create_dir_all(app.app.folder.join("screens")).unwrap();
    app.app.write(
        "screens/people.blocks",
        "route people(q: text = \"\") \"People\"\n\
         screen = Column([Table(data.people, [Col(\"Name\", item.name)], \
         actions: [Go(\"Open\", person, id: item.id)])])\n",
    );
    app.app.write(
        "screens/person.blocks",
        "route person(id: integer) \"Person\"\n\
         screen = Column([Heading(data.person.name), \
         Button(\"Delete\", \"add\", values: {id: data.person.id})])\n",
    );
    app.app.write(
        "queries.sql",
        "-- name: people :many\nselect id, title as name from todo where title like :q;\n\
         -- name: person :one\nselect id, title as name from todo where id = :id;\n",
    );
    app.app.write(
        "actions.sql",
        "-- name: add (id: integer) :free \"Done\"\ndelete from todo where id = :id;\n\
         -- name: refuse (id: integer) :free \"Done\"\ndelete from todo where id = :id;\n",
    );
    give_to_agent(&app.app.workspace);
}

const COLUMNS: &str = r#"{"ok":true,"core":{"columns":{"people":[{"name":"id","type":"INTEGER"},{"name":"name","type":"TEXT"}],"person":[{"name":"id","type":"INTEGER"},{"name":"name","type":"TEXT"}]}}}"#;

#[tokio::test]
async fn a_press_from_a_place_says_where_it_led() {
    let Some(mut app) = Small::new() else { return };
    // The drawn screen can send `add` and nothing else.
    app.app = app
        .app
        .with_reader("cat >/dev/null; echo '{\"shown\":{\"actions\":[\"add\"]}}'");
    let person =
        |id: u32| json!({"screen": "person", "values": {"id": id}, "menu": null, "back": false});
    // `app.go` to another record.
    let went = json!({"ok": true, "result": {"message": "Added"}, "state": {"other": 1},
        "core": {"at": person(7), "went": true}});
    let gone = json!({"ok": true, "result": {"message": "Deleted"}, "core": {"gone": true}});
    let looked = json!({"ok": true, "state": {"person": {"id": 1, "name": "Ada"}}});
    with_screens(
        &app,
        &[
            ("check", COLUMNS),
            ("prepare", START),
            ("look", &looked.to_string()),
            ("press:add", &went.to_string()),
            ("press:refuse", &gone.to_string()),
        ],
    );
    let at = |id: u32| json!({"screen": "person", "values": {"id": id}});
    let args = json!({"path": "apps/todo/app.blocks", "presses": [
        {"button": "add", "values": {"id": 1}, "at": at(1)},
        {"button": "refuse", "values": {"id": 2}, "at": at(2)},
        {"at": {"screen": "people", "values": {"q": "Ad"}}},
        {"button": "add", "values": {"id": 1}, "at": {"screen": "nobody"}},
        {"at": {"screen": "person", "values": {"id": "one"}}},
    ]});
    let setting = app.setting(Some(app.core.clone()), None);
    let answer = app.run(args, &setting).await.unwrap();
    let presses = &answer["presses"];
    assert_eq!(presses[0]["at"], at(7), "{answer}");
    assert_eq!(presses[0].get("note"), None);
    assert_eq!(presses[1]["gone"], true);
    assert_eq!(presses[1].get("at"), None);
    assert_eq!(presses[1]["note"], "the button is not on that screen");
    assert_eq!(
        presses[2],
        json!({"result": "worked", "at": {"screen": "people", "values": {"q": "Ad"}}})
    );
    assert_eq!(presses[3]["field"], "at.screen");
    assert_eq!(presses[4]["field"], "at.values.id");
    assert_eq!(answer["state"]["person"]["name"], "Ada");
}

#[tokio::test]
async fn an_app_without_screens_takes_no_place() {
    let Some(app) = Small::new() else { return };
    let args = json!({"path": "apps/todo/app.blocks", "presses": [{"at": {"screen": "people"}}]});
    let setting = app.setting(Some(app.core.clone()), None);
    let answer = app.run(args, &setting).await.unwrap();
    assert_eq!(answer["presses"][0]["field"], "at");
    let args = json!({"path": "apps/todo/app.blocks", "presses": [{"values": {}}]});
    let error = app.run(args, &setting).await.unwrap_err();
    assert!(error.contains("must name a button"), "{error}");
}

/// An app with a screen for each of `names`, the first one first, and a `vam-doc` stand-in that
/// answers by the screen it draws.
fn walked(app: &mut Small, names: &[String], drawn: &[(&str, Value)], first: Value) {
    let first_name = &names[0];
    let entry = format!("root = Page(\"Club\", [menu, screen])\nmenu = Nav([{first_name}])\n");
    std::fs::create_dir_all(app.app.folder.join("screens")).unwrap();
    for name in names {
        app.app.write(
            &format!("screens/{name}.blocks"),
            format!("route {name}() \"S\"\nscreen = Column([Heading(\"S\")])\n"),
        );
    }
    let look = json!({"ok": true, "state": {"rows": []}});
    let marks =
        format!("# ANSWER check {CHECK}##\n# ANSWER prepare {START}##\n# ANSWER look {look}##\n");
    app.app.write("app.blocks", format!("{entry}{marks}"));
    give_to_agent(&app.app.workspace);
    let case = |pattern: &str, answer: &Value| format!("{pattern}) echo '{answer}';;\n");
    let cases: String = drawn
        .iter()
        .map(|(name, answer)| case(&format!("*'\"screen\":\"{name}\",\"values\"'*"), answer))
        .collect();
    let script = format!("case \"$(cat)\" in\n{cases}{}esac", case("*", &first));
    app.app = std::mem::replace(&mut app.app, App::new()).with_reader(&script);
}

/// A drawn screen with a move to each of `to`, and who leads where.
fn drawn(to: &[&str], links: Value) -> Value {
    let moves: Vec<Value> = to.iter().map(|screen| json!({"screen": screen})).collect();
    json!({"shown": {"actions": [], "moves": moves, "links": links}})
}

fn names(names: &[&str]) -> Vec<String> {
    names.iter().map(|n| n.to_string()).collect()
}

async fn walk(app: &Small) -> Value {
    let args = json!({"path": "apps/todo/app.blocks"});
    let setting = app.setting(Some(app.core.clone()), None);
    app.run(args, &setting).await.unwrap()
}

/// FA-R392, FA-R393: a circle ends, and a screen that shows no move and one that nothing leads
/// to are said as that.
#[tokio::test]
async fn a_walk_ends_a_circle_and_says_why_a_screen_was_not_reached() {
    let Some(mut app) = Small::new() else { return };
    let links = json!({"b": ["a"], "a": ["c"], "c": ["b"], "d": ["c"]});
    walked(
        &mut app,
        &names(&["a", "b", "c", "d", "e"]),
        &[
            ("b", drawn(&["c"], json!({}))),
            ("c", drawn(&["a", "b"], json!({}))),
        ],
        drawn(&["b"], links),
    );
    let answer = walk(&app).await;
    assert_eq!(
        answer["screens"],
        json!({"a": "ok", "b": "ok", "c": "ok",
            "d": "notReached: only c links to it, and c has no rows in this data",
            "e": "notReached: no menu entry, Go or form leads to it"}),
        "{answer}"
    );
}

/// A search is said as the only way only without a link, and its note goes once `at` tried it.
#[tokio::test]
async fn a_search_is_named_only_while_it_is_the_only_way_and_untried() {
    let Some(mut app) = Small::new() else { return };
    let search = |links: Value| {
        let moves = json!([{"screen": "b", "fields": true}, {"screen": "c"}]);
        json!({"shown": {"actions": [], "moves": moves, "links": links}})
    };
    let c = [("c", drawn(&[], json!({})))];
    let abc = names(&["a", "b", "c"]);
    walked(&mut app, &abc, &c, search(json!({"b": ["a", "c"]})));
    let answer = walk(&app).await;
    assert_eq!(
        answer["screens"]["b"], "notReached: only c links to it, and c has no rows in this data",
        "{answer}"
    );

    walked(&mut app, &abc, &c, search(json!({"b": ["a"]})));
    let answer = walk(&app).await;
    assert_eq!(
        answer["screens"]["b"], "notReached: only a search form leads to it",
        "{answer}"
    );
    assert!(answer["notes"].to_string().contains("a search"), "{answer}");

    let args = json!({"path": "apps/todo/app.blocks", "presses": [{"at": {"screen": "b"}}]});
    let setting = app.setting(Some(app.core.clone()), None);
    let answer = app.run(args, &setting).await.unwrap();
    assert!(
        !answer["notes"].to_string().contains("a search"),
        "{answer}"
    );
}

/// FA-R393: a screen that fails stops nothing.
#[tokio::test]
async fn a_screen_that_fails_does_not_stop_the_walk() {
    let Some(mut app) = Small::new() else { return };
    let fault = json!({"fault": "screens/b.blocks, line 2: no such name"});
    walked(
        &mut app,
        &names(&["a", "b", "c"]),
        &[("b", fault), ("c", drawn(&[], json!({})))],
        drawn(&["b", "c"], json!({})),
    );
    let answer = walk(&app).await;
    let screens = &answer["screens"];
    assert_eq!(
        screens["b"],
        "failed: screens/b.blocks, line 2: no such name"
    );
    assert_eq!(screens["c"], "ok", "{answer}");
}

/// Question 3 of the plan: with a fault on the first screen's drawing, the named screens failed.
#[tokio::test]
async fn faults_of_the_files_are_said_for_the_screens_they_name() {
    let Some(mut app) = Small::new() else { return };
    let fault = json!({"fault": "screens/b.blocks, line 2: no such name"});
    walked(&mut app, &names(&["a", "b"]), &[], fault);
    let answer = walk(&app).await;
    assert_eq!(
        answer["screens"],
        json!({"a": "notReached: mend the faults first",
            "b": "failed: screens/b.blocks, line 2: no such name"}),
        "{answer}"
    );
}

/// FA-R395: 40 screens fit the answer, and the walk's own time ends it with the rest named.
#[tokio::test]
async fn forty_screens_and_the_walks_time_limit() {
    let Some(mut app) = Small::new() else { return };
    let all: Vec<String> = (0..40).map(|i| format!("s{i}")).collect();
    let to: Vec<&str> = all[1..].iter().map(String::as_str).collect();
    // Every screen but the first draws the same.
    let rest: Vec<(&str, Value)> = to
        .iter()
        .map(|name| (*name, drawn(&[], json!({}))))
        .collect();
    walked(&mut app, &all, &rest, drawn(&to, json!({})));
    let answer = walk(&app).await;
    let screens = answer["screens"].as_object().unwrap();
    assert_eq!(screens.len(), 40);
    assert!(screens.values().all(|said| said == "ok"), "{answer}");

    app.app.limits.walk = Duration::ZERO;
    let answer = walk(&app).await;
    assert_eq!(answer["screens"]["s0"], "ok");
    assert_eq!(
        answer["screens"]["s39"],
        "notReached: the walk stopped at its limit of 80 openings or 20 s",
        "{answer}"
    );
}

/// TA-R174: a test is on a copy, so a button for approvers is pressed like any other.
#[tokio::test]
async fn an_approvers_only_button_runs_in_a_test() {
    let Some(app) = Small::new() else { return };
    app.app.write(
        "actions.sql",
        "-- name: add :approvers \"Done\"\ninsert into todo (title) values (:person);\n",
    );
    let worked = r#"{"ok":true,"result":{"message":"Done"},"state":{"total":{"count":2}}}"#;
    app.marks(&[("check", CHECK), ("prepare", START), ("press:add", worked)]);
    let answer = app.call("copy", &["add"]).await.unwrap();
    assert_eq!(answer["presses"][0]["result"], "worked", "{answer}");
}
