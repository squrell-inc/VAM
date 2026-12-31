use super::*;
use crate::app_files::{read, Files};

fn files(design: &[(&str, &str)]) -> Files {
    let mut files: Files = [
        ("app.blocks", "root = Page(\"T\", [Text(data.a.x)])\n"),
        ("queries.sql", "-- name: a :one\nselect 'x' as x;\n"),
        (
            "actions.sql",
            "-- name: add :free\ninsert into t (x) values (1);\n",
        ),
        ("tables.sql", "create table t (x integer);\n"),
    ]
    .into_iter()
    .map(|(n, t)| (n.to_string(), t.to_string()))
    .collect();
    let design = design.iter().map(|(n, t)| (n.to_string(), t.to_string()));
    files.extend(design);
    files
}

fn design(of: &[(&str, &str)]) -> Design {
    read(&files(of)).unwrap().design.expect("a design")
}

fn fault(of: &[(&str, &str)]) -> String {
    let faults = read(&files(of)).unwrap_err();
    assert_eq!(faults.len(), 1, "{faults:?}");
    faults[0].to_string()
}

#[test]
fn app_css_brings_files_in_each_once_in_the_order_of_the_css() {
    let found = design(&[
        (
            APP_CSS,
            "/* a */\n@import \"cards.css\";\n@import './more.css' ;\n.hot { x: 1 }",
        ),
        (
            "design/cards.css",
            "@import \"more.css\"; .PersonCard { x: 1 }",
        ),
        (
            "design/more.css",
            ".a-b, .c_d:hover { content: \".no\" } /* .not { */",
        ),
    ]);
    let names: Vec<&str> = found.files.iter().map(|(n, _)| n.as_str()).collect();
    assert_eq!(names, ["design/more.css", "design/cards.css", APP_CSS]);
    let classes: Vec<&str> = found.classes.iter().map(String::as_str).collect();
    assert_eq!(classes, ["PersonCard", "a-b", "c_d", "hot"]);
    assert_eq!(read(&files(&[])).unwrap().design, None);
}

#[test]
fn a_file_is_read_alone() {
    // A block that is left open takes nothing of the next file with it.
    let found = design(&[
        (APP_CSS, "@import \"open.css\";\n.after { x: 1 }"),
        ("design/open.css", ".open { x: 1"),
    ]);
    assert!(found.classes.contains("after") && found.classes.contains("open"));
}

#[test]
fn an_import_of_no_file_of_design_is_a_fault() {
    let circle = fault(&[
        (APP_CSS, "@import \"b.css\";"),
        ("design/b.css", "@import \"app.css\";"),
    ]);
    assert!(
        circle.contains("design/b.css, line 1") && circle.contains("circle"),
        "{circle}"
    );
    for import in [
        "\"../app.css\"",
        "\"https://x.test/a.css\"",
        "url(a.css)",
        "\"sub/a.css\"",
        "\"nope.css\"",
        "\"a.css\" screen",
    ] {
        let found = fault(&[(APP_CSS, &format!("\n@import {import};"))]);
        assert!(found.starts_with("design/app.css, line 2"), "{found}");
    }
}

#[test]
fn a_design_starts_with_app_css_and_is_at_most_64_kb() {
    let found = fault(&[("design/cards.css", "")]);
    assert!(found.starts_with("design/app.css"), "{found}");
    assert_eq!(design(&[(PRINT_CSS, ".p { x: 1 }")]).files, []);
    let half = " ".repeat(MAX_DESIGN_BYTES / 2);
    design(&[(APP_CSS, &half), (PRINT_CSS, &half)]);
    let big = fault(&[(APP_CSS, &half), (PRINT_CSS, &format!("{half} "))]);
    assert!(big.contains("65537 bytes"), "{big}");
}

#[test]
fn a_file_that_nothing_brings_in_is_warned_about() {
    let app = read(&files(&[(APP_CSS, ""), ("design/lost.css", ".x {}")])).unwrap();
    assert_eq!(app.warnings.len(), 1);
    assert_eq!(app.warnings[0].file, "design/lost.css");
    assert!(app.design.unwrap().classes.is_empty());
}

#[test]
fn a_value_is_made_small() {
    assert_eq!(made_small("Last talk"), "last-talk");
    assert_eq!(made_small("Won / lost"), "won---lost");
    assert_eq!(made_small("Über.1"), "über-1");
}

#[test]
fn class_names_are_split_outside_slots() {
    let names = class_names("hot  stage-{money(item.x, \"A B\")} {{a", |_| "v".into());
    assert_eq!(names, ["hot", "stage-v", "{{a"]);
}

#[test]
fn a_class_that_could_be_a_name_of_vam_is_refused() {
    let screen = |name: &str| name == "people";
    for fine in [
        "hot",
        "stage-{item.stage}",
        "fx-rise fx-draw fx-lift",
        "at-people",
        "a1 b_c",
    ] {
        assert_eq!(class_faults(fine, &screen), [], "{fine}");
    }
    for wrong in [
        "Hot",
        "vam-b-page",
        "VAM-x",
        "at-nowhere",
        "at-{item.x}",
        "fx-spin",
        "fx-{item.x}",
        "v{item.x}",
        "va{item.x}",
        "{item.x}",
        "a.b",
    ] {
        assert_eq!(class_faults(wrong, &screen).len(), 1, "{wrong}");
    }
}
