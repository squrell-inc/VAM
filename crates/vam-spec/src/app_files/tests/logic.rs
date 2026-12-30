use super::*;

const PEOPLE: &str = "\
const SEP = `//
// name: not_one :free
`;

/*
// name: nor_this :free
*/
// name: add_person (name: text, company: text = \"\") :free \"{name} added\"
// Adds one person.
// A second line of comment.
function add_person({ name, company }) {
  if (/['\"`]/.test(name)) app.stop(\"// name: no :free\");
  return `${name.replace(/}/g, '')} ${ company / 2 }`;
}

// name: outlook (months: integer) :read
function outlook({ months }) { return months; }
";

fn people(text: &str) -> App {
    good("logic/people.js", text)
}

#[test]
fn an_entry_is_a_header_and_the_function_under_it() {
    let app = people(PEOPLE);
    let added = app.actions.last().unwrap();
    assert_eq!(added.name, "add_person");
    assert_eq!(added.logic.as_deref(), Some("logic/people.js"));
    assert_eq!(added.description.as_deref(), Some("Adds one person."));
    assert_eq!((added.line, added.statements.len()), (8, 0));
    assert_eq!(app.actions.len(), 4);
    assert_eq!(app.readings.len(), 1);
    assert_eq!(app.readings[0].name, "outlook");
    assert_eq!(app.scripts["logic/people.js"], PEOPLE);
    assert!(good(LIB, "const A = 1;\nfunction f() {}\n").scripts.len() == 1);
}

#[test]
fn what_is_no_entry_is_refused() {
    for (text, part) in [
        (
            "// name: a :free\nconst x = 1;\n",
            "no function right under",
        ),
        (
            "// name: a :free\n\nfunction a() {}\n",
            "no function right under",
        ),
        ("// name: a :free\nfunction b() {}\n", "is `b`, not `a`"),
        ("// name: a :free\nasync function a() {}\n", "`async`"),
        ("// name: a :one\nfunction a() {}\n", "`:read`"),
        ("// name: a\nfunction a() {}\n", "`:read`"),
        ("// name: a :read \"x\"\nfunction a() {}\n", "no message"),
        (
            "// name: a (n: integer = 1) :read\nfunction a() {}\n",
            "no defaults",
        ),
        ("// name: add :free\nfunction add() {}\n", "used twice"),
        ("// name: todos :read\nfunction todos() {}\n", "used twice"),
        (
            "// name: a :free\nfunction a() {}\n// name: a :read\nfunction a() {}\n",
            "used twice",
        ),
        ("// name: go_x :free\nfunction go_x() {}\n", "kept free"),
        ("function a() {}\n", "no action and no reading logic"),
    ] {
        says("logic/people.js", text, &["logic/people.js", part]);
    }
    says(
        LIB,
        "// name: a :free\nfunction a() {}\n",
        &[LIB, "no entry"],
    );
}

#[test]
fn a_name_is_used_once_over_two_files_of_logic() {
    let mut files = with("logic/a.js", "// name: x :free\nfunction x() {}\n");
    files.insert(
        "logic/b.js".into(),
        "// name: x :ask\nfunction x() {}\n".into(),
    );
    let faults = read(&files).unwrap_err();
    assert_eq!(faults.len(), 1, "{faults:?}");
    assert_eq!(faults[0].file, "logic/b.js");
}

#[test]
fn logic_may_stand_for_the_queries_and_the_actions() {
    let mut files = with(
        "logic/a.js",
        "// name: x :free\nfunction x() {}\n// name: y :read\nfunction y() {}\n",
    );
    files.remove(QUERIES);
    files.remove(ACTIONS);
    let app = read(&files).unwrap();
    assert_eq!((app.actions.len(), app.readings.len()), (1, 1));
}

#[test]
fn actions_of_both_kinds_count_together() {
    let entries: String = (0..MAX_SMALL_ACTIONS - 2)
        .map(|i| format!("// name: a{i} :free\nfunction a{i}() {{}}\n"))
        .collect();
    says("logic/a.js", &entries, &["at most", "actions"]);
}

#[test]
fn a_backtick_that_is_not_closed_loses_no_entry() {
    let app = people("const a = `;\n// name: x :free\nfunction x() {}\n");
    assert_eq!(app.actions.last().unwrap().name, "x");
}

/// The host reads these files at publish, so a long line takes no more than its length.
#[test]
fn a_long_line_that_closes_nothing_is_read_fast() {
    let under = "\n// name: f :read\nfunction f() {}\n";
    for line in [
        "(/[".repeat(80_000),
        format!("'{}", "\\'".repeat(120_000)),
        format!("\"{}", "\\\"".repeat(120_000)),
    ] {
        let started = std::time::Instant::now();
        let app = people(&format!("{line}{under}"));
        let took = started.elapsed();
        assert!(took.as_secs() < 2, "{took:?}");
        assert_eq!(app.readings.len(), 1);
    }
}
