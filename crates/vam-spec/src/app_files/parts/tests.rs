use super::*;
use crate::app_files::{is_app_file, read as read_app, MAX_FILES};

fn files(extra: &[(&str, &str)]) -> Files {
    let base = [
        ("app.blocks", "root = Page(\"T\", [])\n"),
        ("queries.sql", "-- name: all :many\nselect * from t;\n"),
        (
            "actions.sql",
            "-- name: add :free\ninsert into t default values;\n",
        ),
        ("tables.sql", "create table t (a text);\n"),
    ];
    base.iter()
        .chain(extra)
        .map(|(name, text)| (name.to_string(), text.to_string()))
        .collect()
}

fn blocks(extra: &[(&str, &str)]) -> Vec<OwnBlock> {
    read_app(&files(extra)).map(|app| app.blocks).unwrap()
}

/// The one fault: file, line and what is wrong.
fn says(extra: &[(&str, &str)], file: &str, line: u32, wrong: &str) {
    let faults = read_app(&files(extra)).unwrap_err();
    assert_eq!(faults.len(), 1, "{faults:?}");
    assert_eq!(
        (faults[0].file.as_str(), faults[0].line),
        (file, Some(line))
    );
    assert!(faults[0].wrong.contains(wrong), "{faults:?}");
}

fn part(text: &str, line: u32, wrong: &str) {
    says(&[("parts/a.blocks", text)], "parts/a.blocks", line, wrong);
}

#[test]
fn own_blocks_are_read_from_parts_and_from_app_blocks() {
    let found = blocks(&[
        (
            "parts/person_card.blocks",
            "# one\nPersonCard(p, big) = Card(p.name, [Text(\"{p.a.b}\")])\n",
        ),
        (
            "app.blocks",
            "Two() = Text(money(data.n))\nroot = Page(\"T\", [])\n",
        ),
        (
            "parts/stage_bar.html",
            "<!-- StageBar(stages, title) -->\n<div>{{ title }}</div>\n",
        ),
    ]);
    let names: Vec<(&str, usize, u32)> = found
        .iter()
        .map(|b| (b.name.as_str(), b.params.len(), b.line))
        .collect();
    assert_eq!(
        names,
        [("Two", 0, 1), ("PersonCard", 2, 2), ("StageBar", 2, 1)]
    );
    assert_eq!(
        found[2].body,
        Body::Html("\n<div>{{ title }}</div>\n".to_string())
    );
}

#[test]
fn the_names_of_blocks_and_parameters_are_judged() {
    part("card(x) = Card(x)\n", 1, "not the name of an own block");
    let long = format!("A{}() = Text(\"\")\n", "a".repeat(32));
    part(&long, 1, "not the name of an own block");
    part("A(data) = Text(data)\n", 1, "can't be called `data`");
    part("A(item) = Text(\"\")\n", 1, "can't be called `item`");
    part("A(here) = Text(\"\")\n", 1, "can't be called `here`");
    part("A(x, x) = Text(x)\n", 1, "twice");
    part("A(a,b,c,d,e,f,g,h,i) = Text(a)\n", 1, "more than 8");
    part("A() = Text(\"\")\nA() = Text(\"\")\n", 2, "made twice");
    part("A() = Text(\"\")\nx = Text(\"\")\n", 2, "own blocks only");
    part("A() = \"text\"\n", 1, "not made of one piece");
    part("A(x) = Text(x) Text(x)\n", 1, "after the end");
}

#[test]
fn an_app_has_at_most_sixty_own_blocks() {
    let many = |n: usize| -> String { (0..n).map(|i| format!("B{i}() = Text(\"\")\n")).collect() };
    assert_eq!(blocks(&[("parts/a.blocks", &many(60))]).len(), 60);
    part(&many(61), 61, "at most 60");
}

#[test]
fn a_body_names_only_what_it_was_given() {
    part("A() = Card(\"t\", [other])\n", 1, "`other` is not known");
    part("A() = Text(\"{other}\")\n", 1, "`other` is not known");
    part("A() = Text(item.name)\n", 1, "no `item`");
    part("A() = Text(\"{item.name}\")\n", 1, "no `item`");
    part("A() = List(item.rows, Text(\"\"))\n", 1, "no `item`");
    // A list of its own has its own `item`.
    let found = blocks(&[(
        "parts/a.blocks",
        "A(rows) = List(rows, Text(\"{item.name}\"))\n\
         B() = Table(data.all, [Col(\"N\", item.n)], actions: [Button(\"X\", \"add\", values: {id: item.id})])\n\
         C(p) = Html(\"<b>{p}</b>{nothing}\", when: p.ok)\n",
    )]);
    assert_eq!(found.len(), 3);
}

#[test]
fn a_screen_is_named_in_a_move_only() {
    let screens = [(
        "screens/person.blocks",
        "route person()\nscreen = Text(\"\")\n",
    )];
    let with = |part: &'static str| [screens[0], ("parts/a.blocks", part)];
    assert_eq!(blocks(&with("A() = Go(\"Open\", person)\n")).len(), 1);
    assert_eq!(blocks(&with("A() = Nav([person])\n")).len(), 1);
    assert_eq!(blocks(&with("A() = Nav(screens: [person])\n")).len(), 1);
    let named = "A() = Go(\"Open\", screen: person)\n";
    assert_eq!(blocks(&with(named)).len(), 1);
    says(
        &with("A() = Text(person)\n"),
        "parts/a.blocks",
        1,
        "not known",
    );
}

#[test]
fn the_first_line_of_an_html_part_names_it() {
    let html = |text: &str, line: u32, wrong: &str| {
        says(&[("parts/a.html", text)], "parts/a.html", line, wrong);
    };
    html("<div></div>\n", 1, "does not name");
    html("", 1, "does not name");
    html("<!-- a note -->\n<!-- A() -->\n", 1, "does not name");
    html("<!-- a() -->\n", 1, "does not name");
    html("<!-- A(x) = B() -->\n", 1, "does not name");
    html("<!-- A(data) -->\n", 1, "can't be called");
    html("<!-- A() -->\n<p>\n</p><!-- B(x) -->\n", 3, "second block");
    assert_eq!(
        blocks(&[("parts/a.html", "<!-- A() -->\r\n<!-- a note -->\r\n")]).len(),
        1
    );
}

#[test]
fn parts_are_files_of_the_app() {
    assert!(is_app_file("parts/a_1.blocks") && is_app_file("parts/a.html"));
    for name in ["parts/A.blocks", "parts/a.css", "parts/a/b.html"] {
        assert!(!is_app_file(name), "{name}");
    }
    let names: Vec<String> = (0..MAX_FILES)
        .map(|i| format!("parts/p{i}.blocks"))
        .collect();
    let extra: Vec<(&str, &str)> = names.iter().map(|n| (n.as_str(), "")).collect();
    let faults = read_app(&files(&extra)).unwrap_err();
    assert!(faults[0].wrong.contains("at most 100 files"), "{faults:?}");
}

#[test]
fn an_app_without_screens_and_parts_has_no_own_blocks() {
    assert!(blocks(&[]).is_empty());
    assert_eq!(own_block_line("root = Page(\"T\", [])\n"), None);
    assert_eq!(
        own_block_line("a = Text(\"\")\nB() = Text(\"\")\n"),
        Some(2)
    );
}

#[test]
fn publish_does_not_take_own_blocks_yet() {
    for (name, text) in [
        ("parts/a.blocks", "A() = Text(\"\")\n"),
        ("app.blocks", "A() = Text(\"\")\nroot = Page(\"T\", [])\n"),
    ] {
        let raw = files(&[(name, text)])
            .into_iter()
            .map(|(file, text)| (file, text.into_bytes()))
            .collect();
        let faults = crate::small_app::read_app(raw).unwrap().app.unwrap_err();
        assert_eq!(faults[0].wrong, "not in this part yet");
        assert_eq!(faults[0].file, name);
    }
}
