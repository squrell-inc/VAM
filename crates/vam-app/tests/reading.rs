//! Reading logic with the questions and in the check (full-apps FA-R290, FA-R292 to FA-R294).

mod common;

use common::{answer, db, faults, folder, request};
use serde_json::{json, Value};
use vam_spec::app_core::{CoreAnswer, CoreAsk};

/// The to-do app with one file of reading logic.
fn files<'a>(logic: &'a str, more: &[(&'a str, &'a str)]) -> Vec<(&'a str, &'a str)> {
    let mut all = vec![("logic/reports.js", logic)];
    all.extend_from_slice(more);
    all
}

fn check(files: &[(&str, &str)]) -> CoreAnswer {
    answer(&request(files, CoreAsk::Check { old: None }))
}

const SUMMARY: &str = "// name: summary :read\nfunction summary() {\n  \
    const all = app.all('select title from todo order by id');\n  \
    return { count: all.length, first: all[0], by: app.by };\n}\n";

fn look(logic: &str, rows: &str) -> CoreAnswer {
    let (_dir, data) = folder();
    let data_folder = data.to_str().unwrap().to_string();
    let prepare = CoreAsk::Prepare {
        data_folder: data_folder.clone(),
        at: None,
    };
    let all = files(logic, &[]);
    assert!(answer(&request(&all, prepare)).ok);
    db(&data, rows);
    answer(&request(
        &all,
        CoreAsk::Look {
            data_folder,
            at: None,
        },
    ))
}

#[test]
fn a_look_gives_what_reading_logic_returns_beside_the_questions() {
    let got = look(SUMMARY, "insert into todo (title) values ('Milk')");
    let state = Value::Object(got.state.unwrap());
    assert_eq!(state["todos"][0]["title"], "Milk");
    assert_eq!(
        state["summary"],
        json!({"count": 1, "first": {"title": "Milk"}, "by": "screen"})
    );
}

#[test]
fn a_list_at_the_top_keeps_200_entries() {
    let long = "// name: long :read\nfunction long() { return Array.from({ length: 201 }, (_, i) => i); }\n";
    let got = look(long, "");
    assert_eq!(got.state.unwrap()["long"].as_array().unwrap().len(), 200);
    assert_eq!(got.core.unwrap().more, ["long"]);
}

#[test]
fn a_failing_function_in_a_look_names_file_and_line() {
    let bad = "// name: bad :read\nfunction bad() {\n  const x = null;\n  return x.y;\n}\n";
    let (_dir, data) = folder();
    let data_folder = data.to_str().unwrap().to_string();
    let prepare = CoreAsk::Prepare {
        data_folder,
        at: None,
    };
    let got = answer(&request(&files(bad, &[]), prepare));
    let said = faults(&got)[0].clone();
    assert!(
        said.starts_with("logic/reports.js, line 4, question bad: "),
        "{said}"
    );
}

#[test]
fn a_press_that_is_saved_stays_saved_when_reading_logic_fails() {
    let bad = "// name: bad :read\nfunction bad() {\n  \
        if (app.one('select 1 from todo')) app.stop('no');\n  return 1;\n}\n";
    let (_dir, data) = folder();
    let data_folder = data.to_str().unwrap().to_string();
    let press = CoreAsk::Press {
        data_folder,
        action: "add".into(),
        values: json!({"title": "Milk"}).as_object().unwrap().clone(),
        by: None,
        at: None,
        person: None,
    };
    let got = answer(&request(&files(bad, &[]), press));
    assert!(got.ok && got.state.is_none(), "{got:?}");
    let said = got.core.unwrap().faults[0].to_string();
    assert!(said.contains("can't use app.stop: no"), "{said}");
}

#[test]
fn reading_logic_that_runs_on_fails_as_too_slow() {
    let slow = "// name: slow :read\nfunction slow() { while (true) {} }\n";
    let (_dir, data) = folder();
    let data_folder = data.to_str().unwrap().to_string();
    let prepare = CoreAsk::Prepare {
        data_folder,
        at: None,
    };
    let got = answer(&request(&files(slow, &[]), prepare));
    let error = got.error.unwrap();
    assert_eq!(error.code, "too_slow");
    assert!(error.message.contains("function slow"), "{}", error.message);
}

#[test]
fn a_check_compiles_every_file_and_runs_reading_logic() {
    // A syntax error in the second file, told once though two entries are in it.
    let broken = "// name: one (n: integer) :free\nfunction one({ n }) {\n  const x = 1 +;\n}\n\
                  // name: two :free\nfunction two() {}\n";
    let got = faults(&check(&files(SUMMARY, &[("logic/z.js", broken)])));
    assert_eq!(got.len(), 1, "{got:?}");
    assert!(got[0].starts_with("logic/z.js, line 3: "), "{got:?}");

    // In lib.js alone.
    let got = faults(&check(&files(
        SUMMARY,
        &[("logic/lib.js", "const a = ;\n")],
    )));
    assert!(got[0].starts_with("logic/lib.js, line 1: "), "{got:?}");

    // A function that is not a global.
    let inside = "// name: one :free\n{\nfunction x() {}\n}\n";
    let got = check(&files(SUMMARY, &[("logic/z.js", inside)]));
    assert!(!got.ok, "{got:?}");

    // Fails only on empty tables.
    let empty = "// name: first :read\nfunction first() {\n  \
                 return app.one('select title from todo').title;\n}\n";
    let got = faults(&check(&files(
        empty,
        &[("sample.sql", "insert into todo (title) values ('a');")],
    )));
    assert!(
        got[0].starts_with("logic/reports.js, line 3, question first: "),
        "{got:?}"
    );
}

#[test]
fn a_check_does_not_call_action_logic_and_takes_no_values_for_reading_logic() {
    let action =
        "// name: one :free\nfunction one() { app.run('insert into nowhere default values'); }\n";
    assert!(check(&[("logic/z.js", action)]).ok);
    let valued = "// name: v (n: integer) :read\nfunction v({ n }) { return n; }\n";
    let got = faults(&check(&files(valued, &[])));
    assert!(got[0].contains("gives reading logic no values"), "{got:?}");
}

#[test]
fn a_check_gives_the_shape_from_the_sample_rows_only() {
    let got = check(&files(SUMMARY, &[]));
    assert!(got.core.unwrap().shapes.is_empty());
    let sample = ("sample.sql", "insert into todo (title) values ('a');");
    let shapes = check(&files(SUMMARY, &[sample])).core.unwrap().shapes;
    assert_eq!(
        shapes["summary"],
        json!({"type": "object", "x-open": true, "properties": {
            "count": {"type": "integer"},
            "first": {"type": "object", "x-open": true,
                      "properties": {"title": {"type": "string"}}},
            "by": {"type": "string"},
        }})
    );
}

/// A look at these files over empty tables.
fn look_of(all: &[(&str, &str)]) -> CoreAnswer {
    let (_dir, data) = folder();
    let data_folder = data.to_str().unwrap().to_string();
    let prepare = CoreAsk::Prepare {
        data_folder: data_folder.clone(),
        at: None,
    };
    let prepared = answer(&request(all, prepare));
    if !prepared.ok {
        return prepared;
    }
    answer(&request(
        all,
        CoreAsk::Look {
            data_folder,
            at: None,
        },
    ))
}

#[test]
fn two_files_of_logic_may_use_one_helper_name() {
    let one =
        "function pick() { return 'a'; }\n// name: one :read\nfunction one() { return pick(); }\n";
    let two =
        "function pick() { return 'b'; }\n// name: two :read\nfunction two() { return pick(); }\n";
    let got = look_of(&files(one, &[("logic/z.js", two)]));
    let state = got.state.unwrap();
    assert_eq!((&state["one"], &state["two"]), (&json!("a"), &json!("b")));
}

#[test]
fn all_reading_logic_of_one_place_has_two_seconds() {
    let busy = |name: &str| {
        format!(
            "// name: {name} :read\nfunction {name}() {{\n  const t = Date.now();\n  \
             while (Date.now() - t < 800) {{}}\n  return 1;\n}}\n"
        )
    };
    let text = [busy("first"), busy("second"), busy("third")].concat();
    let got = look_of(&files(&text, &[]));
    let error = got.error.unwrap();
    assert_eq!(error.code, "too_slow");
    assert!(
        error.message.contains("function third"),
        "{}",
        error.message
    );
}

#[test]
fn an_empty_list_names_no_field() {
    let none = "// name: none :read\nfunction none() { return []; }\n";
    let sample = ("sample.sql", "insert into todo (title) values ('a');");
    let shapes = check(&files(none, &[sample])).core.unwrap().shapes;
    assert_eq!(shapes["none"], json!({"type": "array", "items": {}}));
}

#[test]
fn what_reading_logic_returns_may_be_32_levels_deep_and_is_read_back() {
    let deep = |levels: usize| {
        format!(
            "// name: deep :read\nfunction deep() {{\n  let v = '[{{';\n  \
             for (let i = 0; i < {levels}; i++) v = [v];\n  return v;\n}}\n"
        )
    };
    let got = look_of(&files(&deep(32), &[]));
    assert!(got.ok, "{got:?}");
    // As the host reads it.
    let printed = serde_json::to_vec(&got).unwrap();
    let read: Value = serde_json::from_slice(&printed).unwrap();
    assert!(read["state"]["deep"][0].is_array());

    let got = look_of(&files(&deep(33), &[]));
    let message = got.error.unwrap().message;
    assert!(message.contains("nested too deeply"), "{message}");
}

#[test]
fn a_check_gives_all_reading_logic_of_one_place_two_seconds() {
    let busy = |name: &str| {
        format!(
            "// name: {name} :read\nfunction {name}() {{\n  const t = Date.now();\n  \
             while (Date.now() - t < 800) {{}}\n  return 1;\n}}\n"
        )
    };
    let text = [busy("first"), busy("second"), busy("third")].concat();
    let got = faults(&check(&files(&text, &[])));
    assert_eq!(got.len(), 1, "{got:?}");
    assert!(
        got[0].starts_with("logic/reports.js, line 13, question third: "),
        "{got:?}"
    );
}
