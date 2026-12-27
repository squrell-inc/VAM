//! `Ask`, the button that opens a chat (TD-R50 to TD-R52).

use super::render::{go_with, theme, Files};
use super::*;

const ROWS: &str =
    r#"List(data.rows, Row([Ask("Start", "start {item.id}", name: "{item.id}. {item.note}")]))"#;

fn manifest() -> Value {
    json!({"format": "blocks/1", "schema": schema()})
}

fn page(body: &str) -> String {
    format!("root = Page(\"T\", [{body}])\n")
}

fn drawn(body: &str, data: &Value) -> String {
    let m = manifest();
    let files = Files::default();
    go_with(&page(body), data, &theme(), &files, Kind::App, Some(&m))
        .unwrap_or_else(|i| panic!("{body}: {i:?}"))
        .body
}

fn with_note(note: &str) -> Value {
    json!({"name": "Ada", "open": 3, "paused": false, "rows": [{"id": 3, "note": note}]})
}

/// TD-R50
#[test]
fn it_is_a_button_with_its_words() {
    let body = drawn(ROWS, &with_note("Call \"Ada\" & <b>Bo</b>"));
    assert!(
        body.contains(
            "<button type=\"button\" class=\"vam-b-btn\" data-tone=\"accent\" data-vam-ask=\"start 3\" \
             data-vam-ask-name=\"3. Call &quot;Ada&quot; &amp; &lt;b&gt;Bo&lt;/b&gt;\">Start</button>"
        ),
        "{body}"
    );
    assert!(!body.contains("data-vam-action"), "{body}");
}

/// TD-R50: `tone` and `when` as on a `Button`, no name needed, and it fits where buttons go.
#[test]
fn it_takes_tone_and_when_and_stands_among_buttons() {
    let data = with_note("a");
    let body = drawn(
        r#"Ask("Go on", "continue 3", tone: "neutral"), Ask("No", "no", when: data.paused)"#,
        &data,
    );
    assert!(
        body.contains("data-tone=\"neutral\" data-vam-ask=\"continue 3\">Go on<"),
        "{body}"
    );
    assert!(
        !body.contains(">No<") && !body.contains("data-vam-ask-name"),
        "{body}"
    );
    let body = drawn(
        r#"Table(data.rows, [Col("A", item.note)], actions: [Ask("Start", "start {item.id}")]), Section("S", [Text("x")], actions: [Ask("New", "new")])"#,
        &data,
    );
    assert!(
        body.contains("data-vam-ask=\"start 3\"") && body.contains("data-vam-ask=\"new\""),
        "{body}"
    );
}

/// TD-R51: words from the data that break the rule switch the button off.
#[test]
fn filled_in_words_that_break_the_rule_switch_it_off() {
    let long = "x".repeat(98);
    let off = [
        long.as_str(),
        "two\nlines",
        "bell\u{7}",
        "line\u{2028}end",
        "turn\u{202e}ed",
        "wide\u{200b}less",
        "tag\u{e0041}ged",
    ];
    for note in off {
        let body = drawn(ROWS, &with_note(note));
        assert!(
            body.contains("data-tone=\"accent\" disabled"),
            "{note:?}: {body}"
        );
        assert!(!body.contains("data-vam-ask"), "{note:?}: {body}");
    }
    // 100 characters with "3. " in front.
    assert!(drawn(ROWS, &with_note(&long[..97])).contains("data-vam-ask-name"));
    let text = r#"Ask("Start", data.name)"#;
    let long = "x".repeat(201);
    for name in ["", "  ", long.as_str(), "a\r\nb"] {
        let body = drawn(
            text,
            &json!({"name": name, "open": 1, "paused": false, "rows": []}),
        );
        assert!(
            body.contains(" disabled") && !body.contains("data-vam-ask"),
            "{name:?}: {body}"
        );
    }
    let body = drawn(
        text,
        &json!({"name": &long[..200], "open": 1, "paused": false, "rows": []}),
    );
    assert!(body.contains("data-vam-ask"), "{body}");
}

/// TD-R51: a rule that the written part breaks by itself is refused.
#[test]
fn written_words_that_break_the_rule_are_refused() {
    let (text, name) = ("t".repeat(201), "n".repeat(101));
    for (body, says) in [
        (r#"Ask("a", "")"#.to_string(), "the text of an Ask is empty"),
        (r#"Ask("a", "one\ntwo")"#.to_string(), "has a line break"),
        (
            format!("Ask(\"a\", \"{text}\")"),
            "the text of an Ask is over 200",
        ),
        (
            format!("Ask(\"a\", \"{text}{{data.name}}\")"),
            "is over 200",
        ),
        (
            format!("Ask(\"a\", \"b\", name: \"{name}\")"),
            "the name of an Ask is over 100",
        ),
        (
            r#"Ask("a", "b", name: "")"#.to_string(),
            "the name of an Ask is empty",
        ),
    ] {
        let r = app(&page(&body), &manifest());
        assert_code(&r, "bad_string");
        assert!(
            issue(&r, "bad_string").message.contains(says),
            "{body}: {r:?}"
        );
    }
    for body in [
        r#"Ask("a", "{data.name}")"#,
        r#"Ask("a", "{{x}}")"#,
        r#"Ask("a", data.name)"#,
    ] {
        assert!(app(&page(body), &manifest()).is_ok(), "{body}");
    }
}

/// TD-R52
#[test]
fn a_card_and_own_html_may_not_have_it() {
    let r = card("top = Text(\"x\")\nroot = Page(\"T\", [top,\n  Ask(\"Start\", \"start\")])\n");
    assert_code(&r, "not_allowed_here");
    assert_eq!(issue(&r, "not_allowed_here").line, 3);
    let own = r#"Html("""<p>a</p><button data-vam-ask="start 3">x</button>""")"#;
    assert_code(&app(&page(own), &manifest()), "html_invalid");
}
