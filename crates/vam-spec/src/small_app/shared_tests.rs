//! What both ways in share (FA-R91): the reading of the files, the words of their faults, the
//! made `page.json` and the reading of the core's answer.

use serde_json::json;

use super::*;

fn raw() -> BTreeMap<String, Vec<u8>> {
    [
        ("app.blocks", "root = Page(\"T\", [])\n"),
        (
            "queries.sql",
            "-- name: items :many\nselect title from t;\n",
        ),
        (
            "actions.sql",
            "-- name: add (title: text) :free\ninsert into t values (:title);\n",
        ),
        ("tables.sql", "create table t (title text);\n"),
    ]
    .into_iter()
    .map(|(name, text)| (name.to_string(), text.as_bytes().to_vec()))
    .collect()
}

fn columns(count: usize) -> BTreeMap<String, Vec<Column>> {
    let columns = (0..count)
        .map(|i| Column {
            name: format!("{}_{i}", "c".repeat(100)),
            kind: "TEXT".into(),
            note: None,
        })
        .collect();
    BTreeMap::from([("items".to_string(), columns)])
}

#[test]
fn the_same_files_give_the_same_page_json_and_the_same_words() {
    let read = read_app(raw()).unwrap();
    let app = read.app.unwrap();
    assert_eq!(read.files.len(), 4);
    let (manifest, bytes) = made_page_json(&app, &columns(1), &Default::default(), 60).unwrap();
    assert_eq!(manifest.actions, ["add"]);
    assert_eq!(
        bytes,
        serde_json::to_vec(&page_json(&app, &columns(1), 60)).unwrap()
    );
    let again = read_app(raw()).unwrap().app.unwrap();
    assert_eq!(
        made_page_json(&again, &columns(1), &Default::default(), 60)
            .unwrap()
            .1,
        bytes
    );
}

#[test]
fn a_file_that_is_not_text_and_one_that_is_missing_are_told() {
    let mut files = raw();
    files.insert("queries.sql".into(), vec![0xff, 0xfe]);
    let faults = read_app(files).unwrap_err();
    assert_eq!(
        refused(&faults),
        "page_refused: queries.sql: the file is not UTF-8 text. Save it as plain text."
    );

    let mut files = raw();
    files.remove("tables.sql");
    files.remove("actions.sql");
    let faults = read_app(files).unwrap().app.unwrap_err();
    assert_eq!(
        refused(&faults),
        "page_refused: actions.sql: the file is missing. Write it, then publish in a later step.\n\
         tables.sql: the file is missing. Write it, then publish in a later step."
    );
}

#[test]
fn no_more_faults_are_made_of_files_that_are_not_text_than_the_reader_keeps() {
    let mut files: BTreeMap<String, Vec<u8>> =
        (0..100).map(|i| (format!("{i:03}"), vec![0xff])).collect();
    files.insert("0".repeat(5000), vec![0xff]);
    let faults = read_app(files).unwrap_err();
    assert_eq!(faults.len(), crate::app_core::MAX_FAULTS);
    assert_eq!(faults[0].file, "000");
    assert_eq!(faults[1].file.len(), crate::app_core::MAX_WRONG_CHARS);
    assert_eq!(faults[19].file, "018");
}

#[test]
fn a_page_json_over_256_kb_is_not_made() {
    let app = read_app(raw()).unwrap().app.unwrap();
    assert_eq!(
        made_page_json(&app, &columns(3000), &Default::default(), 60),
        Err(NotMade::TooBig)
    );
}

#[test]
fn what_the_core_printed_is_bounded_and_judged() {
    let app = read_app(raw()).unwrap().app.unwrap();
    let printed = |stdout: serde_json::Value| RunAppHandlerResponse {
        stdout: stdout.to_string().into_bytes(),
        ..Default::default()
    };
    let columns = json!({"items": [{"name": "title", "type": "TEXT"}]});
    let good = answered(&printed(json!({"ok": true, "core": {"columns": columns}}))).unwrap();
    assert!(matches!(
        judge_check(&app, &good),
        Some(CheckFound::Columns(found)) if found["items"][0].name == "title"
    ));
    let busy = json!({"ok": false, "error": {"code": "busy", "message": "x"}});
    assert_eq!(judge_check(&app, &answered(&printed(busy)).unwrap()), None);
    assert_eq!(
        saved_unseen(&good.core),
        "Saved, but the screen could not be updated"
    );

    let late = RunAppHandlerResponse {
        timed_out: true,
        ..Default::default()
    };
    assert_eq!(answered(&late).unwrap_err(), BadAnswer::Late);
    let failed = RunAppHandlerResponse {
        exit_code: 2,
        ..Default::default()
    };
    assert_eq!(answered(&failed).unwrap_err(), BadAnswer::Exited(2));
    assert_eq!(
        answered(&printed(json!("no answer"))).unwrap_err(),
        BadAnswer::Unusable("the answer can't be read")
    );
}

#[test]
fn what_is_not_built_yet_is_refused_for_publish_and_try() {
    let mut files = raw();
    let tables = files.get_mut("tables.sql").expect("tables.sql");
    tables.extend_from_slice(b"\n-- moves: deal.stage Lead > Won\n");
    let line = String::from_utf8_lossy(tables).lines().count() as u32;
    files.insert("screens/a.blocks".to_string(), b"route a()".to_vec());
    let faults = read_app(files).unwrap().app.unwrap_err();
    let found: Vec<_> = faults
        .iter()
        .map(|f| (f.file.as_str(), f.line, f.wrong.as_str()))
        .collect();
    assert_eq!(
        found,
        [
            ("screens/a.blocks", None, "not in this part yet"),
            ("tables.sql", Some(line), "not in this part yet"),
        ]
    );
}
