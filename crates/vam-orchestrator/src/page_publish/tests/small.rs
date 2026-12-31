//! Publishing an app made of files (full-apps FA-R30 to FA-R37), with a stand-in for the
//! machine that the check goes to.

use vam_spec::app_core::{code, CoreAsk, MAX_ANSWER_BYTES};
use vam_spec::app_files::Mark;

use super::*;
use crate::small_app::tests::{guest, guest_with_columns, old_guest, Guest, Reply};
use vam_storage::app_data_state::{write_held_data, HeldData, HeldSet};

const SCREEN: &str = "root = Page(\"Snack money\", [Text(data.total.line), \
    Table(data.items, [Col(\"What\", item.title), Col(\"Cost\", item.cost)], empty: \"None\"), \
    Form(\"add\", [Input(\"title\", \"What\", required: true), \
    Number(\"cost\", \"Cost\", required: true)]), \
    Table(data.items, [Col(\"Id\", item.id)], actions: [Button(\"Remove\", \"remove\", \
    values: {id: item.id}, confirm: \"Remove it?\")])])\n";
const QUERIES: &str = "-- name: items :many\nselect id, title, cost from snack;\n\n\
    -- name: total :one\nselect 'x' as line;\n";
const ACTIONS: &str = "-- name: add (title: text, cost: integer = 1) :free \"Added {title}\"\n\
    insert into snack (title, cost) values (:title, :cost);\n\n\
    -- name: remove (id: integer) :ask\ndelete from snack where id = :id;\n";
const TABLES: &str = "create table snack (id integer primary key, title text, cost integer);\n";
const ENTRY: &str = "apps/snacks/app.blocks";

/// Which way the saved step was made: the manifest of the process backend, or the image copy of
/// a microVM.
#[derive(Debug, Clone, Copy)]
enum Saved {
    Tree,
    Image,
}

const BOTH: [Saved; 2] = [Saved::Tree, Saved::Image];

fn columns() -> Value {
    let column = |name: &str, kind: &str| json!({"name": name, "type": kind});
    json!({
        "items": [column("id", "INTEGER"), column("title", "TEXT"), column("cost", "INTEGER")],
        "total": [column("line", "")],
    })
}

/// The files of a good app, with `changes` in place of or besides them. An empty text takes a
/// file out.
fn app_files<'a>(changes: &[(&'a str, &'a str)]) -> Vec<(String, &'a str)> {
    let mut files = vec![
        ("app.blocks", SCREEN),
        ("queries.sql", QUERIES),
        ("actions.sql", ACTIONS),
        ("tables.sql", TABLES),
    ];
    for (name, text) in changes {
        files.retain(|(held, _)| held != name);
        if !text.is_empty() {
            files.push((name, text));
        }
    }
    files
        .into_iter()
        .map(|(name, text)| (format!("apps/snacks/{name}"), text))
        .collect()
}

/// Saves a step with `files`, and `links` as `(name in the app folder, what it leads to)`.
/// `false` when the image can't be made here.
fn save(f: &mut Fixture, saved: Saved, files: &[(String, &str)], links: &[(&str, &str)]) -> bool {
    let files: Vec<(&str, &[u8])> = files
        .iter()
        .map(|(path, text)| (path.as_str(), text.as_bytes()))
        .collect();
    let links: Vec<(String, &str)> = links
        .iter()
        .map(|(name, to)| (format!("apps/snacks/{name}"), *to))
        .collect();
    let links: Vec<(&str, &str)> = links.iter().map(|(p, to)| (p.as_str(), *to)).collect();
    match saved {
        Saved::Tree => {
            f.commit_tree(&files, &links);
            true
        }
        Saved::Image => f.commit_image_with_links(&files, &links),
    }
}

/// A fixture whose run is on the machine `machine`.
fn on(machine: &Guest) -> Fixture {
    // A Space of its own: a publish takes its place in the Space's line, which all tests share.
    static NEXT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    let n = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let mut f = fixture_unbound();
    f.bind_space(&format!("sp_small_{n}"));
    f.store
        .connection
        .lock()
        .unwrap()
        .execute("UPDATE sessions SET vm_id = ?1", [&machine.vm])
        .unwrap();
    f
}

/// A fixture with a saved step of the good app and `changes`.
fn with_app(machine: &Guest, changes: &[(&str, &str)]) -> Fixture {
    let mut f = on(machine);
    assert!(save(&mut f, Saved::Tree, &app_files(changes), &[]));
    f
}

async fn publish(f: &Fixture, call: &str) -> Result<String, PublishError> {
    let args = vec![
        ("path", s(ENTRY)),
        ("kind", s("app")),
        ("title", s("Snack money")),
    ];
    f.publish(call, args).await
}

fn stored(f: &Fixture) -> usize {
    f.store.page_versions_for_run(&f.run).unwrap().len()
}

/// The pinned files of the newest version of the run.
fn pinned(f: &Fixture) -> Vec<String> {
    let version = f
        .store
        .page_versions_for_run(&f.run)
        .unwrap()
        .pop()
        .unwrap();
    read_app_files(&f.layout, &f.space, &version.manifest_hash)
        .unwrap()
        .into_iter()
        .map(|(name, _)| name)
        .collect()
}

const RULES: &str = "Always show amounts in euros.";

fn save_rules(f: &Fixture) {
    f.store
        .put_node_theme("admin", &crate::node_theme::Theme::default(), Some(RULES))
        .unwrap();
}

/// A publish's `companyRules`.
async fn told(f: &Fixture, call: &str) -> Option<String> {
    let answer: Value = serde_json::from_str(&publish(f, call).await.unwrap()).unwrap();
    assert!(answer["pageId"].is_string(), "{answer}");
    answer["companyRules"].as_str().map(String::from)
}

fn rules_answer() -> String {
    format!(
        "Your company's rules for apps, written by an admin. If this app breaks one, change it \
         and publish once more, unless the person asked for it. If not, do nothing.\n\n{RULES}"
    )
}

#[tokio::test]
async fn the_first_app_of_a_run_answers_the_companys_rules() {
    let machine = guest_with_columns(columns());
    let f = with_app(&machine, &[]);
    save_rules(&f);
    // A refused publish before it takes nothing from it.
    assert!(f
        .publish(
            "c0",
            vec![("path", s(ENTRY)), ("kind", s("app")), ("title", s(""))]
        )
        .await
        .is_err());
    assert_eq!(told(&f, "c1").await, Some(rules_answer()));
    assert_eq!(told(&f, "c2").await, None);
}

#[tokio::test]
async fn a_card_answers_no_rules_and_takes_nothing_from_the_app() {
    let machine = guest_with_columns(columns());
    let mut f = on(&machine);
    let mut files = app_files(&[]);
    files.push((
        "cards/a/page.blocks".to_string(),
        "root = Page(\"Snacks\", [Text(\"Twelve\")])\n",
    ));
    assert!(save(&mut f, Saved::Tree, &files, &[]));
    save_rules(&f);
    let card = vec![
        ("path", s("cards/a/page.blocks")),
        ("kind", s("card")),
        ("title", s("Snacks")),
    ];
    let answer = f.publish("c1", card).await.unwrap();
    assert!(!answer.contains("companyRules"), "{answer}");
    assert_eq!(told(&f, "c2").await, Some(rules_answer()));
}

#[tokio::test]
async fn an_old_app_answers_the_rules_once_too() {
    let machine = guest_with_columns(columns());
    let mut f = on(&machine);
    let manifest = app_manifest().to_string();
    let mut files = app_files(&[]);
    files.push(("apps/old/page.json".to_string(), manifest.as_str()));
    files.push(("apps/old/page.blocks".to_string(), APP_PAGE));
    files.push(("apps/old/handler.py".to_string(), "print(1)"));
    files.push((
        "apps/old/snapshot.json".to_string(),
        "{\"headline\":\"Ten\"}",
    ));
    assert!(save(&mut f, Saved::Tree, &files, &[]));
    save_rules(&f);
    let old = vec![
        ("path", s("apps/old/page.json")),
        ("kind", s("app")),
        ("title", s("Old")),
    ];
    let answer: Value = serde_json::from_str(&f.publish("c1", old).await.unwrap()).unwrap();
    assert_eq!(answer["companyRules"], json!(rules_answer()), "{answer}");
    // Another app of the same run.
    assert_eq!(told(&f, "c2").await, None);
}

#[tokio::test]
async fn no_rules_are_answered_to_a_refresh_run_or_where_vam_cannot_tell() {
    let machine = guest_with_columns(columns());
    let sql = |f: &Fixture, statement: &str| {
        f.store
            .connection
            .lock()
            .unwrap()
            .execute_batch(statement)
            .unwrap();
    };
    // No rules.
    let f = with_app(&machine, &[]);
    assert_eq!(told(&f, "c1").await, None);

    let f = with_app(&machine, &[]);
    save_rules(&f);
    sql(&f, "UPDATE runs SET source = 'card_refresh:pin-1'");
    assert_eq!(told(&f, "c1").await, None, "a refresh run");

    let f = with_app(&machine, &[]);
    save_rules(&f);
    sql(&f, "UPDATE node_theme SET app_rules = x'ff'");
    assert_eq!(told(&f, "c1").await, None, "rules that can't be read");

    let f = with_app(&machine, &[]);
    save_rules(&f);
    // A source that is no text can't be read.
    sql(&f, "UPDATE runs SET source = x'ff'");
    assert_eq!(told(&f, "c1").await, None, "an unreadable source");
}

/// The words of a page check that an author of files never sees.
fn has_no_old_word(text: &str) {
    for old in [
        "page.json",
        "page.blocks",
        "askFirst",
        "snapshot",
        "handler",
        "manifest",
        "/actions",
        "/schema",
    ] {
        assert!(!text.contains(old), "{old}: {text}");
    }
}

#[test]
fn each_path_of_kind_app_is_an_app_made_of_files_an_old_app_or_refused() {
    let parsed = |path: &str| {
        parse_args(&args(&[
            ("path", s(path)),
            ("kind", s("app")),
            ("title", s("A")),
        ]))
    };
    for path in [
        ENTRY,
        "apps/a-b_2/app.blocks",
        "apps/snacks/page.json",
        "other/deep/er/page.json",
        "apps/Snacks/page.json",
    ] {
        assert!(parsed(path).is_ok(), "{path}");
    }
    for path in [
        "apps/Snacks/app.blocks",
        "apps/a/b/app.blocks",
        "apps/app.blocks",
        "app.blocks",
        "other/a/app.blocks",
        "apps/a/page.blocks",
        "apps/a/actions.sql",
        "page.json",
    ] {
        let text = match parsed(path) {
            Err(PublishError::Field(text)) => text,
            other => panic!("{path}: {other:?}"),
        };
        assert!(text.contains("apps/<name>/app.blocks"), "{text}");
        assert!(text.contains("page.json"), "{text}");
    }
}

#[tokio::test]
async fn a_good_app_is_checked_on_the_runs_machine_and_pinned_with_a_page_json() {
    let machine = guest_with_columns(columns());
    let sample = "insert into snack (title) values ('tea');";
    let f = with_app(
        &machine,
        &[("sample.sql", sample), ("data/app.db", "not text \u{1}")],
    );
    let out: Value = serde_json::from_str(&publish(&f, "call-1").await.unwrap()).unwrap();
    assert_eq!(out["kind"], "app");
    assert_eq!(out["version"], 1);
    // Nothing is wrong with the files. This stand-in asks for no save after the prepare, as a
    // real machine does, and that is said.
    let unsaved = "The app is published, but VAM could not make its tables and screen: \
                   its data was not saved";
    assert_eq!(out["warnings"], json!([unsaved]), "{out}");
    assert_eq!(
        pinned(&f),
        [
            "actions.sql",
            "app.blocks",
            "page.json",
            "queries.sql",
            "sample.sql",
            "tables.sql"
        ]
    );

    let version = f
        .store
        .page_versions_for_run(&f.run)
        .unwrap()
        .pop()
        .unwrap();
    let page_json = read_app_file(&f.layout, &f.space, &version.manifest_hash, "page.json")
        .unwrap()
        .unwrap();
    let page_json: Value = serde_json::from_slice(&page_json).unwrap();
    assert_eq!(page_json["handler"]["command"], json!(["vam:app"]));
    assert_eq!(page_json["actions"]["remove"]["askFirst"], true);
    assert_eq!(
        page_json["schema"]["properties"]["items"]["items"]["properties"]["cost"]["type"],
        "integer"
    );
    let manifest = crate::app_manifest::validate(&page_json).unwrap();
    assert_eq!(manifest.data_folder.as_deref(), Some("data"));

    // What the core is asked with: the files of the step, without VAM's own.
    let kept = crate::small_app::pinned_files(&f.layout, &f.space, &version.manifest_hash).unwrap();
    // The short check of the machine, then the check of this app, before the look and after.
    let asked = machine.seen().swap_remove(1);
    assert_eq!(asked.core.files, kept);
    assert_eq!(kept.len(), 5);
    assert_eq!(asked.core.ask, CoreAsk::Check { old: None });
    assert!(asked.request.only_look);
    assert!(
        asked.request.cwd.ends_with("apps/snacks"),
        "{}",
        asked.request.cwd
    );
    assert_eq!(f.cards().len(), 1);
}

#[tokio::test]
async fn a_change_file_is_read_and_published_with_the_app() {
    let machine = guest_with_columns(columns());
    let mut f = on(&machine);
    let change = ("changes/001-note.sql", "alter table items add note text;\n");
    assert!(save(&mut f, Saved::Tree, &app_files(&[change]), &[]));
    publish(&f, "call-1").await.unwrap();

    let version = f
        .store
        .page_versions_for_run(&f.run)
        .unwrap()
        .pop()
        .unwrap();
    let kept = crate::small_app::pinned_files(&f.layout, &f.space, &version.manifest_hash).unwrap();
    assert_eq!(kept[change.0], change.1);
}

#[tokio::test]
async fn an_edit_and_a_new_file_of_the_same_step_are_not_published() {
    for saved in BOTH {
        let machine = guest_with_columns(columns());
        let mut f = on(&machine);
        if !save(&mut f, saved, &app_files(&[]), &[]) {
            continue;
        }
        f.unfinished = true;
        let later = app_files(&[("actions.sql", "broken"), ("screens/new.blocks", "x")]);
        assert!(save(&mut f, saved, &later, &[]));
        publish(&f, "call-1")
            .await
            .unwrap_or_else(|e| panic!("{saved:?}: {e:?}"));
        let version = f
            .store
            .page_versions_for_run(&f.run)
            .unwrap()
            .pop()
            .unwrap();
        let files =
            crate::small_app::pinned_files(&f.layout, &f.space, &version.manifest_hash).unwrap();
        assert_eq!(files["actions.sql"], ACTIONS, "{saved:?}");
        assert_eq!(files.len(), 4, "{saved:?}");
    }
}

#[tokio::test]
async fn a_linked_file_counts_as_missing() {
    for saved in BOTH {
        let machine = guest_with_columns(columns());
        let mut f = on(&machine);
        let files = app_files(&[("queries.sql", ""), ("real.sql", QUERIES)]);
        if !save(&mut f, saved, &files, &[("queries.sql", "real.sql")]) {
            continue;
        }
        let text = text_of(publish(&f, "call-1").await);
        assert!(
            text.contains(
                "queries.sql: the file is missing. Write it, then publish in a later step."
            ),
            "{saved:?}: {text}"
        );
        assert!(!text.contains("queries.sql: an app"), "{text}");
        assert!(machine.seen().is_empty());
        assert_eq!(stored(&f), 0);
    }
}

#[tokio::test]
async fn an_app_over_256_kb_is_refused_before_it_is_read() {
    // Not UTF-8 either: a file that was read would be told so.
    let big = "x".repeat(257 * 1024);
    for saved in BOTH {
        let machine = guest_with_columns(columns());
        let mut f = on(&machine);
        let files = app_files(&[("sample.sql", &big), ("page.json", "{}")]);
        if !save(&mut f, saved, &files, &[]) {
            continue;
        }
        let text = text_of(publish(&f, "call-1").await);
        assert!(text.starts_with("page_refused: "), "{saved:?}: {text}");
        assert!(
            text.contains("bytes together, at most 262144 fit"),
            "{text}"
        );
        assert!(text.contains("page.json: VAM makes it."), "{text}");
        assert!(machine.seen().is_empty());
        assert_eq!(stored(&f), 0);
    }
}

#[tokio::test]
async fn a_file_in_data_is_neither_counted_nor_judged_nor_pinned() {
    let big = "x".repeat(300 * 1024);
    for saved in BOTH {
        let machine = guest_with_columns(columns());
        let mut f = on(&machine);
        let files = app_files(&[("data/big.bin", &big), ("data/app.blocks", "nonsense")]);
        if !save(&mut f, saved, &files, &[]) {
            continue;
        }
        publish(&f, "call-1")
            .await
            .unwrap_or_else(|e| panic!("{saved:?}: {e:?}"));
        assert_eq!(pinned(&f).len(), 5, "{saved:?}");
    }
}

#[tokio::test]
async fn the_reader_names_every_fault_of_the_files_before_the_machine_is_asked() {
    let machine = guest_with_columns(columns());
    let f = with_app(
        &machine,
        &[
            ("tables.sql", ""),
            ("parts/more.blocks", "x"),
            ("page.json", "{}"),
            ("changes/1.sql", "x"),
        ],
    );
    let text = text_of(publish(&f, "call-1").await);
    assert_eq!(
        text,
        "page_refused: changes/1.sql: not the name of a change file. Name it like \
         changes/001-due-date.sql: three digits, then 1 to 40 of a-z, 0-9 and -.\n\
         page.json: VAM makes it. Leave it out of the app's files.\n\
         parts/more.blocks, line 1: expected '=', found end of line. write x = Component(...)\n\
         tables.sql: the file is missing. Write it, then publish in a later step."
    );
    assert!(machine.seen().is_empty());
    assert_eq!(stored(&f), 0);

    let machine = guest_with_columns(columns());
    let mut f = on(&machine);
    let mut files: Vec<(&str, &[u8])> = vec![
        ("apps/snacks/app.blocks", SCREEN.as_bytes()),
        ("apps/snacks/queries.sql", b"\xff"),
    ];
    files.push(("apps/snacks/actions.sql", ACTIONS.as_bytes()));
    f.commit(&files);
    let text = text_of(publish(&f, "call-1").await);
    assert!(
        text.contains("queries.sql: the file is not UTF-8 text."),
        "{text}"
    );
}

#[tokio::test]
async fn the_faults_of_the_machine_refuse_the_publish() {
    let machine = guest(|core| {
        let faults: Vec<Value> = (1..=30)
            .map(|line| {
                json!({"file": "actions.sql", "line": line, "place": {"action": "add"},
                    "wrong": "table snack has no column named titel",
                    "fix": "Did you mean title?"})
            })
            .collect();
        let faults = if core.files.is_empty() {
            Vec::new()
        } else {
            faults
        };
        Reply::Says(json!({"ok": false,
            "error": {"code": code::APP_FAULTS, "message": "only the first"},
            "core": {"faults": faults}}))
    });
    let f = with_app(&machine, &[]);
    let text = text_of(publish(&f, "call-1").await);
    let lines: Vec<&str> = text.lines().collect();
    assert_eq!(lines.len(), 20, "{text}");
    assert_eq!(
        lines[0],
        "page_refused: actions.sql, line 1, action add: table snack has no column named titel. \
         Did you mean title?"
    );
    assert_eq!(stored(&f), 0);
}

#[tokio::test]
async fn an_answer_that_cant_be_believed_stores_nothing() {
    let long = "c".repeat(450);
    let many: Vec<Value> = (0..200)
        .map(|n| json!({"name": format!("{long}{n}"), "type": "TEXT"}))
        .collect();
    let too_long = json!({"items": many, "total": many, "more": many});
    assert!(too_long.to_string().len() > MAX_ANSWER_BYTES);
    let foreign = json!({"items": [], "secrets": []});
    let bad_name = json!({"items": [{"name": "a b", "type": ""}]});
    for columns in [foreign, bad_name, too_long] {
        let machine = guest_with_columns(columns);
        let f = with_app(&machine, &[]);
        assert_eq!(text_of(publish(&f, "call-1").await), NOT_CHECKED);
        assert_eq!(stored(&f), 0);
    }
}

#[tokio::test]
async fn a_machine_that_cant_run_the_core_is_told_to_the_agent() {
    let words = "this node can't run apps made of files yet. The node needs the new image. \
                 Your files are fine.";
    for reply in [12, 13] {
        let machine = guest(move |_| Reply::Code(reply));
        let f = with_app(&machine, &[]);
        assert_eq!(text_of(publish(&f, "call-1").await), words, "{reply}");
        assert_eq!(stored(&f), 0);
    }

    // Files over 64 KB: an old runtime would close the connection on them.
    let machine = old_guest();
    let sample = format!("-- {}\n", "x".repeat(100 * 1024));
    let f = with_app(&machine, &[("sample.sql", &sample)]);
    assert_eq!(text_of(publish(&f, "call-1").await), words);
    let seen = machine.seen();
    assert_eq!(seen.len(), 1);
    assert!(seen[0].core.files.is_empty());
    assert_eq!(stored(&f), 0);
}

#[tokio::test]
async fn without_an_answer_to_the_check_nothing_is_stored() {
    let machine = guest(|_| Reply::Close);
    let f = with_app(&machine, &[]);
    assert_eq!(text_of(publish(&f, "call-1").await), NOT_CHECKED);
    assert_eq!(stored(&f), 0);

    // The run's machine has gone.
    let machine = guest_with_columns(columns());
    let f = with_app(&machine, &[]);
    f.store
        .connection
        .lock()
        .unwrap()
        .execute("UPDATE sessions SET observed_state = 'PAUSED'", [])
        .unwrap();
    assert_eq!(text_of(publish(&f, "call-1").await), NOT_CHECKED);
    assert!(machine.seen().is_empty());
    assert_eq!(stored(&f), 0);
}

#[tokio::test]
async fn all_faults_of_the_page_come_in_one_answer() {
    let machine = guest_with_columns(columns());
    let screen = "root = Page(\"Snack money\", [Table(data.items, [Col(\"What\", item.titel)]), \
        Button(\"Buy\", \"buy\"), Button(\"Add\", \"add\", values: {title: \"tea\"}, \
        confirm: \"Add it?\")])\n";
    let f = with_app(&machine, &[("app.blocks", screen)]);
    let text = text_of(publish(&f, "call-1").await);
    let lines: Vec<&str> = text.lines().collect();
    assert!(
        lines[0].starts_with("page_refused: actions.sql, line 1"),
        "{text}"
    );
    assert!(lines[0].contains(":free"), "{text}");
    assert!(
        lines[1..]
            .iter()
            .all(|l| l.starts_with("app.blocks, line 1:")),
        "{text}"
    );
    assert!(text.contains("item.title"), "{text}");
    assert!(
        text.contains("buttons for connected tools are not in this part"),
        "{text}"
    );
    has_no_old_word(&text);
    assert_eq!(stored(&f), 0);
}

#[tokio::test]
async fn of_21_faults_of_the_page_20_are_listed() {
    let machine = guest_with_columns(columns());
    let cells: Vec<String> = (0..21).map(|n| format!("Text(data.total.no{n})")).collect();
    let screen = format!("root = Page(\"Snack money\", [{}])\n", cells.join(", "));
    let f = with_app(&machine, &[("app.blocks", &screen)]);
    let text = text_of(publish(&f, "call-1").await);
    assert_eq!(text.lines().count(), 20, "{text}");
    assert!(text
        .lines()
        .skip(1)
        .all(|l| l.starts_with("app.blocks, line 1:")));
    has_no_old_word(&text);
    assert_eq!(stored(&f), 0);
}

#[tokio::test]
async fn the_warnings_of_a_publish_name_the_files() {
    let machine = guest_with_columns(columns());
    let actions = ACTIONS.replace(
        "-- name: remove (id: integer) :ask",
        "-- name: delete (id: integer) :free",
    );
    let screen = SCREEN
        .replace("\"remove\", values", "\"delete\", values")
        .replace(", confirm: \"Remove it?\"", "");
    let f = with_app(
        &machine,
        &[("actions.sql", &actions), ("app.blocks", &screen)],
    );
    let out: Value = serde_json::from_str(&publish(&f, "call-1").await.unwrap()).unwrap();
    let warnings: Vec<&str> = out["warnings"]
        .as_array()
        .unwrap()
        .iter()
        .map(|w| w.as_str().unwrap())
        .collect();
    assert!(
        warnings
            .iter()
            .any(|w| w.starts_with("actions.sql, line 4: action delete is marked :free")),
        "{warnings:?}"
    );
    for warning in warnings {
        has_no_old_word(warning);
    }
}

#[test]
fn an_app_whose_page_json_would_be_too_big_is_refused() {
    let values: Vec<String> = (0..32)
        .map(|n| format!("a_value_with_a_very_long_name_no_{n}: integer = 1"))
        .collect();
    let used: Vec<String> = (0..32)
        .map(|n| format!(":a_value_with_a_very_long_name_no_{n}"))
        .collect();
    let actions: String = (0..32)
        .map(|n| {
            format!(
                "-- name: act{n} ({}) :ask\nselect {};\n",
                values.join(", "),
                used.join(", ")
            )
        })
        .collect();
    let files: Files = [
        ("app.blocks", "root = Page(\"A\", [Text(\"A\")])\n"),
        ("queries.sql", QUERIES),
        ("actions.sql", &actions),
        ("tables.sql", TABLES),
    ]
    .into_iter()
    .map(|(name, text)| (name.to_string(), text.to_string()))
    .collect();
    let app = app_files::read(&files).unwrap();
    assert!(app.actions.iter().all(|a| a.mark == Mark::Ask));
    let many: Vec<Column> = (0..200)
        .map(|n| Column {
            name: format!("{}{n}", "c".repeat(490)),
            kind: "TEXT".into(),
            note: None,
        })
        .collect();
    let columns = BTreeMap::from([
        ("items".to_string(), many.clone()),
        ("total".to_string(), many),
    ]);
    // These columns are within what is believed of an answer.
    assert!(serde_json::to_vec(&columns).unwrap().len() <= MAX_ANSWER_BYTES);
    let data = DataFolder {
        folder: "apps/snacks/data".into(),
        has_files: false,
    };
    let got = check_small_page(files, &app, &columns, &Default::default(), &[], data, None);
    assert_eq!(
        got.err().map(|e| e.text().to_string()).as_deref(),
        Some(TOO_BIG)
    );
}

/// The files of a Space's workspace, without `workspace/`.
fn workspace_of(f: &Fixture, space: &str) -> Vec<(String, Vec<u8>)> {
    let manager = ManifestManager::new(f.layout.clone(), ChunkStore::new(f.layout.clone()));
    let head = manager.read_head(space).unwrap().unwrap();
    let manifest = manager.get_manifest(space, &head).unwrap();
    let chunks = ChunkStore::new(f.layout.clone());
    manifest
        .files
        .iter()
        .map(|file| {
            let bytes = read_file(&chunks, &manifest, &file.path).unwrap().unwrap();
            let path = file.path.strip_prefix("workspace/").unwrap().to_string();
            (path, bytes)
        })
        .collect()
}

#[tokio::test]
async fn a_copy_gets_no_page_json_in_its_workspace_and_can_be_published_again() {
    let machine = guest_with_columns(columns());
    let f = with_app(&machine, &[]);
    publish(&f, "call-1").await.unwrap();
    let template = page_of(&f).await;
    let version = f
        .store
        .get_page_version(&template.page_id, template.current_version)
        .unwrap()
        .unwrap();
    let space = format!("{}_copy", f.space);
    let request = CopyRequest {
        template: &template,
        manifest_hash: &version.manifest_hash,
        owner: "",
        space_id: &space,
    };
    publish_copy(&f.store, &f.layout, &request).unwrap();

    let held = workspace_of(&f, &space);
    let names: Vec<&str> = held.iter().map(|(path, _)| path.as_str()).collect();
    assert_eq!(
        names,
        [
            "apps/snacks/actions.sql",
            "apps/snacks/app.blocks",
            "apps/snacks/queries.sql",
            "apps/snacks/tables.sql"
        ]
    );
    // Its version keeps the `page.json`.
    let copy = f.store.page_at(&space, ENTRY).unwrap().unwrap();
    let pin = f.store.get_page_version(&copy.page_id, 1).unwrap().unwrap();
    assert!(
        read_app_file(&f.layout, &space, &pin.manifest_hash, "page.json")
            .unwrap()
            .is_some()
    );

    // What the copy's agent finds in its workspace is published as it is.
    let other = guest_with_columns(columns());
    let mut again = on(&other);
    let files: Vec<(&str, &[u8])> = held
        .iter()
        .map(|(path, bytes)| (path.as_str(), bytes.as_slice()))
        .collect();
    again.commit_tree(&files, &[]);
    publish(&again, "call-2").await.unwrap();
}

/// A copy of a template keeps its change files, and they are published for its next publish
/// (FA-R77, FA-R62).
#[tokio::test]
async fn a_copy_of_a_template_with_a_change_file_is_published_with_a_second_one() {
    // Neither the app nor its copy has data, so a look asks for tables.
    let machine = guest(|request| {
        Reply::Says(match request.ask {
            CoreAsk::Look { .. } => json!({
                "ok": false,
                "error": {"code": code::NEEDS_PREPARE, "message": "no tables"},
                "core": {"needs": "tables"},
            }),
            _ => json!({"ok": true, "core": {"columns": columns()}}),
        })
    });
    let first = ("changes/001-note.sql", "alter table items add note text;\n");
    let mut f = with_app(&machine, &[first]);
    publish(&f, "call-1").await.unwrap();
    let template = page_of(&f).await;
    let version = f
        .store
        .get_page_version(&template.page_id, template.current_version)
        .unwrap()
        .unwrap();
    let space = format!("{}_copy", f.space);
    let request = CopyRequest {
        template: &template,
        manifest_hash: &version.manifest_hash,
        owner: "",
        space_id: &space,
    };
    publish_copy(&f.store, &f.layout, &request).unwrap();
    let held = workspace_of(&f, &space);
    assert!(held
        .iter()
        .any(|(p, _)| p == "apps/snacks/changes/001-note.sql"));

    // The run's agent now works in the copy's Space.
    f.store
        .connection
        .lock()
        .unwrap()
        .execute("UPDATE sessions SET workspace_id = ?1", [&space])
        .unwrap();
    // It starts as a session does there, holding the copy's data, which is empty. A real run
    // does that by itself: seen with a scenario on 2026-12-30, where a copy never pressed and
    // one pressed once were both published with a second change file, the pressed one saved as
    // `tables_changed`.
    let copy = f.store.page_at(&space, ENTRY).unwrap().unwrap();
    if let Some(set) = f.store.data_set_of_page(&copy.page_id).unwrap() {
        let held = HeldSet {
            id: set.id,
            folder: set.folder,
            version: Some(1),
            last_save: None,
            saving: None,
        };
        let held = HeldData { sets: vec![held] };
        write_held_data(&f.layout, SESSION, &held).unwrap();
    }
    f.space = space;

    // Its published change file can't change.
    let edited = ("changes/001-note.sql", "alter table items add memo text;\n");
    assert!(save(&mut f, Saved::Tree, &app_files(&[edited]), &[]));
    let err = publish(&f, "call-2").await.unwrap_err();
    assert!(
        err.text()
            .contains("changes/001-note.sql is published and can't change"),
        "{err:?}"
    );

    let second = ("changes/002-shop.sql", "alter table items add shop text;\n");
    assert!(save(&mut f, Saved::Tree, &app_files(&[first, second]), &[]));
    publish(&f, "call-3").await.unwrap();

    // The check of that publish compared with the copy's one published change.
    let told: Vec<u32> = machine
        .seen()
        .into_iter()
        .filter_map(|seen| match seen.core.ask {
            CoreAsk::Check { old } => old.map(|old| old.changes),
            _ => None,
        })
        .collect();
    assert_eq!(told.last(), Some(&1));
    let kept = pinned(&f);
    assert!(kept.iter().any(|name| name == first.0), "{kept:?}");
    assert!(kept.iter().any(|name| name == second.0), "{kept:?}");
}

/// Change files count in the 256 KB, but not towards the 40 files of a version (FA-R60).
#[tokio::test]
async fn more_than_40_change_files_are_published() {
    let machine = guest_with_columns(columns());
    let changes: Vec<(String, String)> = (1..=45)
        .map(|n| {
            let name = format!("changes/{n:03}-more.sql");
            (name, format!("alter table items add c{n} text;\n"))
        })
        .collect();
    let changes: Vec<(&str, &str)> = changes
        .iter()
        .map(|(name, text)| (name.as_str(), text.as_str()))
        .collect();
    for saved in BOTH {
        let mut f = on(&machine);
        if !save(&mut f, saved, &app_files(&changes), &[]) {
            continue;
        }
        publish(&f, "call-1").await.unwrap();
        // 45 change files, the four files and `page.json`.
        assert_eq!(pinned(&f).len(), 50, "{saved:?}");
    }
}

/// FA-R241: 100 files, not counting the `page.json` that VAM made.
#[tokio::test]
async fn an_app_made_of_files_may_hold_100_files() {
    let mut columns = columns();
    let extra: Vec<(String, String)> = (0..96)
        .map(|n| {
            let name = format!("q{n:02}");
            columns[&name] = json!([{"name": "id", "type": "INTEGER"}]);
            let text = format!("-- name: {name} :many\nselect id from snack;\n");
            (format!("queries/{name}.sql"), text)
        })
        .collect();
    let extra: Vec<(&str, &str)> = extra.iter().map(|(n, t)| (&**n, &**t)).collect();
    let machine = guest_with_columns(columns);
    let f = with_app(&machine, &extra);
    publish(&f, "call-1").await.unwrap();
    assert_eq!(pinned(&f).len(), 101);
}

/// FA-R240, FA-R245, FA-R254: an app with screens is stored with its routes, and each warning
/// names the file and the line that the agent wrote.
#[tokio::test]
async fn an_app_with_screens_is_published_with_warnings_of_its_files() {
    let frame = "root = Page(\"Snacks\", [menu, screen])\nmenu = Nav([items, about])\n";
    let table = "Table(data.items, [Col(\"What\", item.title)])";
    let items = format!(
        "route items()\nscreen = Column([Section(\"All\", [{table}, {table}, {table}, {table}])])\n"
    );
    let about = "route about()\nscreen = Column([Text(data.total.line), \
        Form(\"add\", [Input(\"title\", \"What\"), Number(\"cost\", \"Cost\")])])\n";
    let lost = "route lost()\nscreen = Column([Text(\"Lost\")])\n";
    let queries = format!("{QUERIES}\n-- name: spare :many\nselect id from snack;\n");
    let mut columns = columns();
    columns["spare"] = json!([{"name": "id", "type": "INTEGER"}]);
    let machine = guest_with_columns(columns);
    let f = with_app(
        &machine,
        &[
            ("app.blocks", frame),
            ("queries.sql", &queries),
            ("screens/items.blocks", &items),
            ("screens/about.blocks", about),
            ("screens/lost.blocks", lost),
        ],
    );
    let answer: Value = serde_json::from_str(&publish(&f, "call-1").await.unwrap()).unwrap();
    let warnings = answer["warnings"].to_string();
    for said in [
        "Section at screens/items.blocks:2:",
        "screens/lost.blocks, line 1: no menu entry",
        "question spare",
    ] {
        assert!(warnings.contains(said), "{said}: {warnings}");
    }
    let version = f
        .store
        .page_versions_for_run(&f.run)
        .unwrap()
        .pop()
        .unwrap();
    let file = crate::app_manifest::MANIFEST_FILE;
    let made = read_app_file(&f.layout, &f.space, &version.manifest_hash, file);
    let made: Value = serde_json::from_slice(&made.unwrap().unwrap()).unwrap();
    assert_eq!(made["first"], "items");
    assert_eq!(made["screens"]["items"]["menu"], true);
}

/// FA-R241, FA-R256: the pinned files of an app with screens are drawn at a place, and on the
/// first screen without one. So many actions are drawn as were published.
#[tokio::test]
async fn a_published_app_with_screens_is_drawn_at_a_place() {
    let frame = "root = Page(\"Snacks\", [menu, screen])\nmenu = Nav([items, about])\n";
    let items = "route items()\nscreen = Column([Text(data.total.line)])\n";
    let about = "route about(who: text = \"nobody\")\nscreen = Column([Text(data.here.who)])\n";
    let many: String = (0..40)
        .map(|n| format!("-- name: a{n:02} :free \"Done\"\ndelete from snack;\n"))
        .collect();
    let many = format!("{ACTIONS}\n{many}");
    let machine = guest_with_columns(columns());
    let f = with_app(
        &machine,
        &[
            ("app.blocks", frame),
            ("actions.sql", &many),
            ("screens/items.blocks", items),
            ("screens/about.blocks", about),
        ],
    );
    publish(&f, "call-1").await.unwrap();
    let version = f
        .store
        .page_versions_for_run(&f.run)
        .unwrap()
        .pop()
        .unwrap();
    let draw = |at: Option<&At>| {
        let data = AppData::Call(json!({"total": {"line": "Twelve"}, "items": []}));
        let (layout, hash) = (&f.layout, &version.manifest_hash);
        let theme = Default::default();
        read_app_rendered(layout, &f.space, hash, ENTRY, &data, at, &theme)
            .unwrap()
            .html
    };
    let first = draw(None);
    assert!(
        first.contains("Twelve") && !first.contains("nobody"),
        "{first}"
    );
    let file = crate::app_manifest::MANIFEST_FILE;
    let made = read_app_file(&f.layout, &f.space, &version.manifest_hash, file);
    let made: Value = serde_json::from_slice(&made.unwrap().unwrap()).unwrap();
    let sent = json!({"screen": "about", "values": {"who": "Ada"}});
    let at = vam_spec::app_place::check(&made, &sent).unwrap();
    let there = draw(Some(&at));
    assert!(there.contains("Ada"), "{there}");
}

/// FA-R241: a version of an app made of files holds more files than the 40 of other pages.
#[tokio::test]
async fn an_app_made_of_files_is_published_with_60_files() {
    let names: Vec<String> = (0..57).map(|n| format!("queries/q{n}.sql")).collect();
    let texts: Vec<String> = (0..57)
        .map(|n| format!("-- name: q{n} :many\nselect id from snack;\n"))
        .collect();
    let mut with: Vec<(&str, &str)> = Vec::new();
    for (name, text) in names.iter().zip(&texts) {
        with.push((name, text));
    }
    let mut columns = columns();
    for n in 0..57 {
        columns[format!("q{n}")] = json!([{"name": "id", "type": "INTEGER"}]);
    }
    let machine = guest_with_columns(columns);
    let f = with_app(&machine, &with);
    publish(&f, "call-1").await.unwrap();
}
