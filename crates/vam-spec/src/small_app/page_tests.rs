//! The `page.json` that VAM makes, and the words of the page check for an app made of files.

use std::collections::HashSet;

use serde_json::json;

use super::*;
use crate::app_manifest::{check_publish_rules, validate, DEFAULT_CALL_MAX_SECS};
use crate::app_output::clip_chars;
use crate::blocks::{check_with_schema, layout, Code, Issue};

const SCREEN_TEXT: &str = "root = Page(\"Snack money\", [Text(data.total.line), Table(data.items, \
    [Col(\"What\", item.title), Col(\"Cost\", item.cost)], empty: \"No snacks yet\"), \
    Form(\"add\", [Input(\"title\", \"What\", required: true), Number(\"cost\", \"Cost\")]), \
    Table(data.items, [Col(\"Id\", item.id)], actions: [Button(\"Remove\", \"remove\", \
    values: {id: item.id}, confirm: \"Remove it?\")])])\n";

fn files(screen: &str) -> Files {
    [
        ("app.blocks", screen),
        (
            "queries.sql",
            "-- name: items :many\nselect id, title, cost from snack;\n\n\
             -- name: total :one\nselect 'x' as line;\n",
        ),
        (
            "actions.sql",
            "-- name: add (title: text, cost: integer = 1) :free \"Added {title}\"\n\
             -- Adds one thing to the list\n\
             insert into snack (title, cost) values (:title, :cost);\n\n\
             -- name: remove (id: integer) :ask\ndelete from snack where id = :id;\n",
        ),
        (
            "tables.sql",
            "-- one row per thing bought, ₹\ncreate table snack (\n  id integer primary key,\n  \
             title text not null, -- what it is, é\n  cost integer\n);\n\
             create table \"a/b~c é\" (\n  x text -- odd\n);\n",
        ),
    ]
    .into_iter()
    .map(|(name, text)| (name.to_string(), text.to_string()))
    .collect()
}

fn app_of(files: &Files) -> App {
    crate::app_files::read(files).expect("the files are fine")
}

fn column(name: &str, kind: &str) -> Column {
    Column {
        name: name.into(),
        kind: kind.into(),
        note: None,
    }
}

fn columns() -> BTreeMap<String, Vec<Column>> {
    BTreeMap::from([
        (
            "items".to_string(),
            vec![
                column("id", "INTEGER"),
                column("title", "TEXT"),
                column("cost", "integer"),
            ],
        ),
        ("total".to_string(), vec![column("line", "")]),
    ])
}

fn made(app: &App) -> Value {
    page_json(app, &columns(), DEFAULT_CALL_MAX_SECS)
}

#[test]
fn page_json_says_what_the_files_say() {
    let app = app_of(&files(SCREEN_TEXT));
    assert_eq!(
        made(&app),
        json!({
            "v": 1,
            "format": "blocks/1",
            "page": "app.blocks",
            "dataFolder": "data",
            "snapshot": "data/screen.json",
            "handler": { "command": ["vam:app"], "timeoutSecs": 10 },
            "actions": {
                "add": {
                    "askFirst": false,
                    "description": "Adds one thing to the list",
                    "input": {
                        "title": { "type": "string", "required": true },
                        "cost": { "type": "integer", "default": 1 },
                    },
                },
                "remove": {
                    "askFirst": true,
                    "input": { "id": { "type": "integer", "required": true } },
                },
            },
            "schema": { "type": "object", "properties": {
                "items": { "type": "array", "items": { "type": "object", "properties": {
                    "id": { "type": "integer" },
                    "title": { "type": "string" },
                    "cost": { "type": "integer" },
                } } },
                "total": { "type": ["object", "null"], "properties": { "line": {} } },
            } },
            "database": { "file": "data/app.db", "tables": {
                "snack": {
                    "note": "one row per thing bought, ₹",
                    "columns": { "title": "what it is, é" },
                },
                "a/b~c é": { "columns": { "x": "odd" } },
            } },
        })
    );
}

#[test]
fn each_type_of_value_and_of_column_keeps_its_meaning() {
    let mut texts = files(SCREEN_TEXT);
    texts.insert(
        "actions.sql".into(),
        "-- name: a (t: text = null, n: number, d: date = \"2026-01-31\", b: boolean = true) \
         :free\nselect :t, :n, :d, :b;\n"
            .into(),
    );
    let made = made(&app_of(&texts));
    assert_eq!(
        made["actions"]["a"]["input"],
        json!({
            "t": { "type": "string", "default": null },
            "n": { "type": "number", "required": true },
            "d": { "type": "date", "default": "2026-01-31" },
            "b": { "type": "boolean", "default": true },
        })
    );
    for (declared, kind) in [
        ("BOOLEAN", Some("boolean")),
        ("BIGINT", Some("integer")),
        ("VARCHAR(10)", Some("string")),
        ("date", Some("string")),
        ("DATETIME", Some("string")),
        ("REAL", Some("number")),
        ("DECIMAL(10,2)", Some("number")),
        ("BLOB", None),
        ("", None),
    ] {
        let want = kind.map_or(json!({}), |kind| json!({ "type": kind }));
        assert_eq!(column_shape(declared), want, "{declared}");
    }
}

#[test]
fn a_node_with_a_shorter_maximum_gives_its_own() {
    let app = app_of(&files(SCREEN_TEXT));
    let made = page_json(&app, &columns(), 5);
    assert_eq!(made["handler"]["timeoutSecs"], 5);
    validate(&made, 5).expect("the node takes it");
}

#[test]
fn page_json_passes_the_checks_of_a_publish() {
    let app = app_of(&files(SCREEN_TEXT));
    for columns in [columns(), BTreeMap::new()] {
        let made = page_json(&app, &columns, DEFAULT_CALL_MAX_SECS);
        let manifest = validate(&made, DEFAULT_CALL_MAX_SECS).expect("a good page.json");
        let asking = ["remove".to_string()];
        check_publish_rules(&manifest, &asking).expect("publishable");
        assert!(manifest.database.is_ok());
        assert_eq!(manifest.data_folder.as_deref(), Some("data"));
        // The screen passes also when no column is known.
        page_faults(&files(SCREEN_TEXT), &app, &made).expect("a good screen");
    }
}

fn faults_of(texts: &Files) -> Vec<String> {
    let app = app_of(texts);
    page_faults(texts, &app, &made(&app))
        .expect_err("faults")
        .iter()
        .map(Fault::to_string)
        .collect()
}

#[track_caller]
fn assert_fault(faults: &[String], start: &str, part: &str) {
    assert!(
        faults
            .iter()
            .any(|f| f.starts_with(start) && f.contains(part)),
        "no fault `{start}` with `{part}`: {faults:#?}"
    );
}

#[test]
fn each_fault_of_the_page_names_its_file_and_line() {
    let screen = "root = Page(\"Snacks\", [\n  Table(data.items, [Col(\"What\", item.titel)]),\n  \
        Button(\"Buy\", \"buy\"),\n  Button(\"Add\", \"add\", values: {colour: \"red\"}),\n  \
        Form(\"remove\", [Input(\"id\", \"Id\")]),\n  Button(\"Clear\", \"clear\", tone: \
        \"danger\")\n])\n";
    let mut texts = files(screen);
    texts.insert(
        "actions.sql".into(),
        "-- name: add (title: text) :free\nselect :title;\n\n\
         -- name: remove (id: integer) :ask\nselect :id;\n\n\
         -- name: clear :free\ndelete from snack;\n"
            .into(),
    );
    let faults = faults_of(&texts);
    assert_fault(&faults, "app.blocks, line 2: ", "item.title");
    assert_fault(
        &faults,
        "app.blocks, line 3: action 'buy' is not in actions.sql",
        "buttons for connected tools are not in this part",
    );
    assert_fault(&faults, "app.blocks, line 4: ", "has no input 'colour'");
    assert_fault(&faults, "app.blocks, line 4: ", "needs input 'title'");
    assert_fault(&faults, "app.blocks, line 5: ", "Input sends string");
    assert_fault(&faults, "actions.sql, line 7, action clear: ", ":free");
    assert!(faults[0].starts_with("actions.sql"), "{faults:#?}");
}

#[test]
fn a_free_action_that_the_page_asks_about_is_the_only_fault() {
    let screen = "root = Page(\"S\", [Button(\"Add\", \"add\", values: {title: \"x\"}, \
        confirm: \"Sure?\")])\n";
    assert_eq!(
        faults_of(&files(screen)),
        [
            "actions.sql, line 1, action add: marked :free, but the page asks the person there \
          (confirm, or tone danger). Write :ask, or take the confirm and the tone off."
        ]
    );
}

#[test]
fn a_program_that_does_not_parse_gives_its_line() {
    let faults = faults_of(&files("root = Page(\"S\", [\n  Text(\"x)\n])\n"));
    assert_eq!(faults.len(), 1, "{faults:#?}");
    assert_fault(&faults, "app.blocks, line 2: ", "");
}

#[test]
fn at_most_twenty_faults_of_one_publish() {
    let texts: Vec<String> = (0..25).map(|i| format!("Text(data.no{i})")).collect();
    let screen = format!(
        "root = Page(\"S\", [{}, Button(\"Add\", \"add\", values: {{title: \"x\"}}, \
         confirm: \"Sure?\")])\n",
        texts.join(", ")
    );
    let faults = faults_of(&files(&screen));
    assert_eq!(faults.len(), 20);
    assert_fault(&faults, "actions.sql, line 1", ":free");
}

#[test]
fn an_image_is_no_file_of_an_app() {
    let faults = faults_of(&files(
        "root = Page(\"S\", [Image(\"logo.png\", \"Logo\")])\n",
    ));
    assert_fault(&faults, "app.blocks, line 1: ", "has no image files");
}

#[test]
fn the_warnings_stay_and_name_the_files() {
    let screen = "root = Page(\"S\", [Form(\"add\", [Input(\"title\", \"What\")])])\n";
    let texts = files(screen);
    let app = app_of(&texts);
    let checked = page_faults(&texts, &app, &made(&app)).expect("only warnings");
    let said: Vec<&str> = checked
        .warnings
        .iter()
        .map(|w| w.message.as_str())
        .collect();
    assert!(
        said.contains(&"actions.sql action 'remove' is not used by any Form or Button"),
        "{said:?}"
    );
    assert!(
        said.contains(&"input 'title' is required by actions.sql"),
        "{said:?}"
    );

    let boxes = "[Card([Text(\"a\")]), Card([Text(\"b\")]), Card([Text(\"c\")]), \
        Card([Text(\"d\")])]";
    let texts = files(&format!("root = Page(\"S\", {boxes})\n"));
    let checked = page_faults(&texts, &app, &made(&app)).expect("only warnings");
    let said = layout::warnings_in(&checked.program, "app.blocks");
    assert!(
        said[0].starts_with("The Page at app.blocks:1:8"),
        "{said:?}"
    );
}

#[test]
fn a_free_action_with_a_risky_name_is_warned_about() {
    let mut texts = files(SCREEN_TEXT);
    texts.insert(
        "actions.sql".into(),
        "-- name: delete_all :free\ndelete from snack;\n\n-- name: pay :ask\nselect 1;\n".into(),
    );
    texts.insert(
        "actions/more.sql".into(),
        "-- name: send_all :free\nselect 1;\n".into(),
    );
    let app = app_of(&texts);
    let warned = |file: &str, action: &str| {
        let text = format!(
            "{file}, line 1: action {action} is marked :free; mark it :ask if the press can't \
             be undone or reaches other people"
        );
        (file.to_string(), text)
    };
    let got: Vec<(String, String)> = risky_name_warnings(&app)
        .into_iter()
        .map(|(file, text)| (file.to_string(), text))
        .collect();
    assert_eq!(
        got,
        [
            warned("actions.sql", "delete_all"),
            warned("actions/more.sql", "send_all"),
        ]
    );
}

/// Words of an app with `page.json` that no answer to an app made of files may hold.
const OLD_WORDS: [&str; 7] = [
    "page.json",
    "page.blocks",
    "askFirst",
    "snapshot",
    "handler",
    "manifest",
    "schema",
];

/// A program for each code of the check, and what `page.json` says when it is not the made one.
fn programs() -> Vec<(String, Value)> {
    let app = app_of(&files(SCREEN_TEXT));
    let good = made(&app);
    let page = |body: &str| format!("root = Page(\"T\", [{body}])\n");
    let mut programs: Vec<(String, Value)> = [
        "root = Page(\"T\" [",
        "root = Page(\"a\\q\", [])",
        "root = Page(\"a",
        "Ro-ot = 1",
        "a = 1\na = 2",
        "x = Text(\"a\")",
        "root = Text(\"a\")",
    ]
    .into_iter()
    .map(str::to_string)
    .chain(
        [
            "nothing",
            "a])\na = Column([a",
            "Txt(\"a\")",
            "Text(\"a\", colour: \"red\")",
            "Text()",
            "Text(\"a\", tone: \"info\", tone: \"info\")",
            "Text(\"a\", \"b\", \"c\", \"d\", \"e\", \"f\", \"g\")",
            "Text(value: \"a\", \"b\")",
            "Text([1])",
            "Text(\"a\", tone: \"red\")",
            "Progress(1000)",
            "Grid([Text(\"a\")], cols: 99)",
            "Text(shout(data.total.line))",
            "Text(1 + 2)",
            "Text(data.total.line + 1)",
            "Text(data.total.line == 1 ? 1 : 2)",
            "Text(\"a\", when: data.total.line * 2 > 1)",
            "Text(data.items.title)",
            "Text(data.items[0])",
            "Text(state.x)",
            "Text(item.title)",
            "Table(data.items, [Col(\"a\", Table(data.items, [Col(\"b\", item.id)]))])",
            "List(data.items, List(data.items, Text(item.title)))",
            "Col(\"a\", 1)",
            "Button(\"Go\", \"buy\")",
            "Button(\"Go\", \"add\", values: {title: \"x\", colour: 1})",
            "Button(\"Go\", \"remove\")",
            "Button(\"Go\", \"remove\", values: {id: \"x\"})",
            "Form(\"add\", [Input(\"title\", \"a\"), Input(\"title\", \"b\")])",
            "Link(\"a\", \"http://x\")",
            "Image(\"logo.png\", \"a\")",
            "Image(\"../x.png\", \"a\")",
            "Html(\"<script>x</script>\")",
            "Html(\"<p>{data.total.line}</p>\")",
            "Html(\"<form><button>x</button></form>\")",
            "Form(\"add\", [Input(\"title\", \"a\")])",
        ]
        .into_iter()
        .map(page),
    )
    .map(|program| (program, good.clone()))
    .collect();
    programs.push((page(&"Text(\"a\"), ".repeat(70)), good.clone()));
    programs.push((
        page(&format!("Text(\"{}\")", "a".repeat(9000))),
        good.clone(),
    ));
    let mut deep = "Text(\"a\")".to_string();
    for _ in 0..20 {
        deep = format!("Column([{deep}])");
    }
    programs.push((page(&deep), good.clone()));
    // What VAM makes is never like this; its words are the app's own all the same.
    let mut other = good.clone();
    other["format"] = json!("blocks/2");
    programs.push((page("Text(\"a\")"), other));
    programs.push((page("Text(\"a\")"), json!({})));
    programs
}

#[test]
fn every_code_of_the_check_says_no_old_word() {
    let app = app_of(&files(SCREEN_TEXT));
    let mut seen = HashSet::new();
    let mut said = |issues: &[Issue]| {
        for issue in issues {
            seen.insert(issue.code.as_str());
            let text = format!("{} {}", issue.message, issue.fix);
            for word in OLD_WORDS {
                assert!(
                    !text.contains(word),
                    "{}: `{word}` in `{}`",
                    issue.code.as_str(),
                    clip_chars(&text, 300)
                );
            }
        }
    };
    let mut run = |program: &str, manifest: &Value, kind, schema: Option<Value>| {
        let opts = CheckOptions {
            kind,
            files: Some(&NoFiles),
            app: Some(&app),
            stored: false,
        };
        match check_with_schema(program, Some(manifest), schema, &opts) {
            Ok(checked) => said(&checked.warnings),
            Err(failed) => said(&failed.issues),
        }
    };
    for (program, manifest) in programs() {
        let schema = manifest.get("schema").cloned();
        run(&program, &manifest, Kind::App, schema);
    }
    let good = made(&app);
    // Without a schema, and a list of rows with nothing known of them.
    run(SCREEN_TEXT, &good, Kind::App, None);
    run(SCREEN_TEXT, &good, Kind::Card, None);
    let bare = json!({"type": "object", "properties": {"items": {"type": "array"}}});
    run(SCREEN_TEXT, &good, Kind::App, Some(bare));
    // `deprecated` is in the list of codes, but nothing raises it.
    let all = [
        "syntax",
        "bad_string",
        "unterminated_string",
        "bad_name",
        "duplicate_name",
        "no_root",
        "root_not_page",
        "unknown_ref",
        "cycle",
        "too_deep",
        "unknown_component",
        "unknown_prop",
        "missing_prop",
        "duplicate_prop",
        "too_many_args",
        "positional_after_named",
        "wrong_type",
        "bad_token",
        "out_of_range",
        "unknown_function",
        "operator_not_allowed",
        "bad_path",
        "item_outside_rows",
        "nested_rows",
        "not_allowed_here",
        "unknown_action",
        "field_not_in_action",
        "missing_field",
        "field_type",
        "duplicate_field",
        "bad_url",
        "bad_asset",
        "html_invalid",
        "too_many",
        "unsupported_format",
        "unused",
        "unused_action",
        "not_required",
        "unchecked",
        "html_static",
    ];
    let missing: Vec<&str> = all.into_iter().filter(|c| !seen.contains(c)).collect();
    assert!(missing.is_empty(), "no program raised {missing:?}");
    assert!(!seen.contains(Code::Deprecated.as_str()));
}

#[test]
fn the_mistakes_of_one_screen_and_its_marks_come_at_once() {
    let screen = "root = Page(\"Snack money\", [Text(data.total.line), Table(data.items, \
        [Col(\"What\", item.titel), Col(\"Cost\", item.cost)], empty: \"No snacks yet\"), \
        Form(\"add\", [Input(\"title\", \"What\", required: true), Number(\"cost\", \"Cost\", \
        required: true)]), Button(\"Buy\", \"buy\"), Button(\"Clear\", \"clear\", confirm: \
        \"Clear the list?\")])\n";
    let mut texts = files(screen);
    texts.insert(
        "actions.sql".into(),
        "-- name: add (title: text, cost: integer = 1) :free \"Added {title}\"\n\
         -- Adds one thing to the list\n\
         insert into snack (title, cost) values (:title, :cost);\n\n\
         -- name: remove (id: integer) :ask \"Removed item {id}\"\n\
         delete from snack where id = :id;\n\n\
         -- name: clear :free \"Cleared the list\"\ndelete from snack;\n"
            .into(),
    );
    let faults = faults_of(&texts);
    assert_eq!(faults.len(), 3, "{faults:#?}");
    assert_fault(&faults, "actions.sql, line 8, action clear: ", ":free");
    assert_fault(&faults, "app.blocks, line 1: ", "item.title");
    assert_fault(
        &faults,
        "app.blocks, line 1: ",
        "buttons for connected tools are not in this part",
    );
}

#[test]
fn a_field_that_reading_logic_did_not_show_is_a_warning_only() {
    let mut texts = files(
        "root = Page(\"A\", [Text(data.sum.line), Text(data.sum.totl), Text(data.other.any)])\n",
    );
    let logic =
        "// name: sum :read\nfunction sum() {}\n// name: other :read\nfunction other() {}\n";
    texts.insert("logic/r.js".into(), logic.into());
    let app = app_files::read(&texts).expect("good files");
    let mut made = page_json(&app, &columns(), DEFAULT_CALL_MAX_SECS);
    // Without sample rows any field may be named.
    let open = page_faults(&texts, &app, &made).expect("no fault");
    assert!(open.warnings.iter().all(|w| !w.message.contains("field")));

    let shape = json!({"type": "object", "x-open": true,
        "properties": {"line": {"type": "string"}, "total": {"type": "integer"}}});
    shaped(&mut made, &[("sum".to_string(), shape)].into());
    let checked = page_faults(&texts, &app, &made).expect("only a warning");
    let said: Vec<&str> = checked
        .warnings
        .iter()
        .map(|w| w.message.as_str())
        .collect();
    assert!(
        said.iter().any(|w| w.contains("has no field 'totl'")),
        "{said:?}"
    );
}

const TOOLS: &str = r#"{"notify": {
    "label": "Tell the shop",
    "tool": {"connection": "linear", "name": "save_issue"},
    "args": {"title": "{what}"},
    "values": {"what": {"type": "string", "required": true}}
}}"#;

#[test]
fn page_json_has_the_buttons_of_tools_json_as_effects() {
    let mut texts = files(SCREEN_TEXT);
    assert!(made(&app_of(&texts)).get("effects").is_none());

    texts.insert("tools.json".into(), TOOLS.into());
    let page_json = made(&app_of(&texts));
    let tools: Value = serde_json::from_str(TOOLS).unwrap();
    assert_eq!(page_json["effects"], tools);
    let manifest = validate(&page_json, DEFAULT_CALL_MAX_SECS).unwrap();
    assert_eq!(manifest.effects, ["notify"]);
    assert!(!manifest.actions.contains(&"notify".to_string()));
}

#[test]
fn a_tool_button_stands_in_a_button_a_form_and_an_own_block() {
    let screen = "root = Page(\"S\", [Button(\"Tell\", \"notify\", values: {what: \"tea\"}), \
        Form(\"notify\", [Input(\"what\", \"What\", required: true)]), Own(\"bun\")])\n";
    let mut texts = files(screen);
    texts.insert("tools.json".into(), TOOLS.into());
    let part = "<!-- Own(what) -->\n<form data-vam-action=\"notify\"><input type=\"hidden\" \
        name=\"what\" value=\"{{ what }}\"><button type=\"submit\">Tell</button></form>";
    texts.insert("parts/own.html".into(), part.into());
    let app = app_of(&texts);
    if let Err(faults) = page_faults(&texts, &app, &made(&app)) {
        panic!("{faults:#?}");
    }
}

#[test]
fn a_wrong_button_of_an_app_with_tools_hears_their_names() {
    let mut texts = files("root = Page(\"S\", [Button(\"Tell\", \"notfy\")])\n");
    texts.insert("tools.json".into(), TOOLS.into());
    let faults = faults_of(&texts);
    assert_fault(&faults, "app.blocks, line 1: ", "Did you mean \"notify\"?");
    assert!(
        !faults.iter().any(|f| f.contains("not in this part")),
        "{faults:#?}"
    );
}

/// TA-R170: only `:approvers` is written as approvers only, and it asks first as well, so that a
/// reader that doesn't know the field at least asks.
#[test]
fn each_mark_is_written_to_page_json() {
    for (mark, asks, only) in [
        (":free", false, false),
        (":ask", true, false),
        (":approvers", true, true),
    ] {
        let mut texts = files(SCREEN_TEXT);
        let actions = texts.get("actions.sql").unwrap().replacen(":free", mark, 1);
        texts.insert("actions.sql".into(), actions);
        let made = made(&app_of(&texts));
        let manifest = validate(&made, DEFAULT_CALL_MAX_SECS).expect("a good page.json");
        assert_eq!(manifest.asks_first("add"), asks, "{mark}");
        assert_eq!(manifest.approvers_only("add"), only, "{mark}");
        assert_eq!(made["actions"]["add"].get("approversOnly").is_some(), only);
        check_publish_rules(&manifest, &["remove".to_string()]).expect("publishable");
    }
}
