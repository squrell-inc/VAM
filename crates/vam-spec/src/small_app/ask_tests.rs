//! An action marked `:ask` is always asked first (full-apps FA-R320).

use serde_json::{json, Value};

use super::*;
use crate::app_manifest::DEFAULT_CALL_MAX_SECS;
use crate::blocks::{check_app_page, draw_app_page, Theme};

const ACTIONS: &str = "-- name: add (title: text) :free \"Added\"\n\
    insert into snack (title) values (:title);\n\n\
    -- name: remove (id: integer) :ask\ndelete from snack where id = :id;\n\n\
    -- name: wipe (title: text) :ask\ndelete from snack where title = :title;\n";

/// The `page.json` that VAM makes for `screen`, and the data to draw it with.
fn made(screen: &str) -> (Value, Value) {
    let files: Files = [
        ("app.blocks", screen),
        (
            "queries.sql",
            "-- name: items :many\nselect id, title from snack;\n",
        ),
        ("actions.sql", ACTIONS),
        (
            "tables.sql",
            "create table snack (\n  id integer primary key,\n  title text\n);\n",
        ),
    ]
    .into_iter()
    .map(|(name, text)| (name.to_string(), text.to_string()))
    .collect();
    let app = crate::app_files::read(&files).expect("the files are fine");
    let columns = [("id", "integer"), ("title", "text")]
        .map(|(name, kind)| Column {
            name: name.into(),
            kind: kind.into(),
            note: None,
        })
        .to_vec();
    let page = page_json(
        &app,
        &BTreeMap::from([("items".to_string(), columns)]),
        DEFAULT_CALL_MAX_SECS,
    );
    let data = json!({ "items": [{ "id": 1, "title": null }, { "id": 2, "title": "Tea?" }] });
    (page, data)
}

/// The body of the page that an open of the app draws.
#[track_caller]
fn drawn_in(screen: &str, page: &Value, data: &Value, locale: &str) -> String {
    let checked = check_app_page(screen, page, Some(data), &NoFiles, &Default::default())
        .expect("a good screen");
    let theme = Theme::new(locale, "EUR", 0);
    draw_app_page(&checked, Some(data), &theme, &NoFiles, None)
        .expect("drawn")
        .body
}

#[track_caller]
fn open(screen: &str) -> String {
    let (page, data) = made(screen);
    drawn_in(screen, &page, &data, "en")
}

/// Each form that sends `action`, from its mark to its end.
fn forms<'a>(body: &'a str, action: &str) -> Vec<&'a str> {
    let mark = format!("data-vam-asks=\"{action}\"");
    assert!(
        !body.contains(&format!("data-vam-action=\"{action}\"")),
        "{body}"
    );
    body.match_indices(&mark)
        .map(|(at, _)| {
            let start = body[..at].rfind('<').expect("in a tag");
            assert!(body[start..].starts_with("<form "), "not on a form");
            let end = body[at..].find("</form>").expect("closed") + at;
            &body[start..end]
        })
        .collect()
}

/// The words of each form of `action`: each asks, and only the question's button sends.
#[track_caller]
fn questions(body: &str, action: &str) -> Vec<String> {
    forms(body, action)
        .into_iter()
        .map(|form| {
            assert_eq!(form.matches("type=\"submit\"").count(), 1, "{form}");
            let question = form.find("class=\"vam-b-confirm\"").expect(form);
            assert!(form.find("type=\"submit\"") > Some(question), "{form}");
            let words = form.split("class=\"vam-b-confirm-text\">").nth(1);
            words.and_then(|w| w.split('<').next()).expect(form).into()
        })
        .collect()
}

#[test]
fn a_button_a_row_button_and_a_form_ask_without_words_of_their_own() {
    let screen = "root = Page(\"T\", [Button(\"Clear\", \"wipe\", values: {title: \"a\"}), \
        Table(data.items, [Col(\"Id\", item.id)], actions: [Button(\"Remove\", \"remove\", \
        values: {id: item.id})]), Menu([Button(\"Drop\", \"remove\", values: {id: 1})]), \
        Dialog(\"D\", [Form(\"wipe\", [Input(\"title\", \"What\")])])])\n";
    let body = open(screen);
    assert_eq!(questions(&body, "wipe"), ["Are you sure?"; 2]);
    assert_eq!(questions(&body, "remove"), ["Are you sure?"; 3]);
    let (page, data) = made(screen);
    let german = drawn_in(screen, &page, &data, "de");
    assert_eq!(questions(&german, "wipe"), ["Sind Sie sicher?"; 2]);
}

#[test]
fn the_words_of_confirm_are_kept_and_an_empty_value_gets_vams() {
    let screen = "root = Page(\"T\", [Table(data.items, [Col(\"Id\", item.id)], actions: \
        [Button(\"Remove\", \"remove\", values: {id: item.id}, confirm: item.title)]), \
        Form(\"wipe\", [Input(\"title\", \"What\")], confirm: \"Wipe it?\"), \
        Button(\"Clear\", \"wipe\", values: {title: \"a\"}, confirm: \"\"), \
        Button(\"Gone\", \"remove\", values: {id: 1}, tone: \"danger\")])\n";
    let body = open(screen);
    assert_eq!(
        questions(&body, "remove"),
        ["Are you sure?", "Tea?", "Are you sure?"]
    );
    assert_eq!(questions(&body, "wipe"), ["Wipe it?", "Are you sure?"]);
}

/// Words and a label that nobody can see are none: a question says what it is, and its button too.
#[test]
fn a_question_and_its_button_have_words_that_can_be_seen() {
    let screen = "root = Page(\"T\", [Table(data.items, [Col(\"Id\", item.id)], actions: \
        [Button(item.title, \"remove\", values: {id: item.id}, confirm: item.title)])])\n";
    let (page, _) = made(screen);
    for unseen in [
        "\u{200b}",
        " \u{2060}\u{feff}",
        "\u{2800}\u{3164}",
        "\u{200d}\u{fe0f}",
    ] {
        let data = json!({ "items": [{ "id": 1, "title": unseen }] });
        let body = drawn_in(screen, &page, &data, "en");
        assert_eq!(questions(&body, "remove"), ["Are you sure?"], "{unseen:?}");
        assert!(
            body.contains("popovertargetaction=\"hide\">Yes</button>"),
            "{body}"
        );
    }
    let data = json!({ "items": [{ "id": 1, "title": "\u{200b}Tea" }] });
    let body = drawn_in(screen, &page, &data, "en");
    assert_eq!(questions(&body, "remove"), ["\u{200b}Tea"]);
}

#[test]
fn a_free_action_is_sent_as_before() {
    let body = open(
        "root = Page(\"T\", [Form(\"add\", [Input(\"title\", \"What\")]), \
         Button(\"Add tea\", \"add\", values: {title: \"Tea\"})])\n",
    );
    assert_eq!(body.matches("data-vam-action=\"add\"").count(), 2, "{body}");
    assert!(
        !body.contains("vam-b-confirm") && !body.contains("data-vam-asks"),
        "{body}"
    );
}

#[test]
fn an_app_with_its_own_page_json_is_drawn_as_before() {
    let screen = "root = Page(\"T\", [Button(\"Remove\", \"remove\", values: {id: 1})])\n";
    let (mut page, data) = made(screen);
    page["handler"]["command"] = json!(["python3", "app.py"]);
    let body = drawn_in(screen, &page, &data, "en");
    assert_eq!(
        body.matches("data-vam-action=\"remove\"").count(),
        1,
        "{body}"
    );
    assert!(!body.contains("vam-b-confirm"), "{body}");
}
