use super::*;
use crate::app_files::{read, App, Files};

fn files(extra: &[(&str, &str)]) -> Files {
    let base = [
        ("app.blocks", "root = Page(\"T\", [])\n"),
        (
            "queries.sql",
            "-- name: all :many\nselect id, a from t order by id;\n\
             -- name: one :one\nselect id, a from t order by id;\n",
        ),
        (
            "actions.sql",
            "-- name: add :free\ninsert into t default values;\n",
        ),
        ("tables.sql", "create table t (id integer, a text);\n"),
    ];
    base.iter()
        .chain(extra)
        .map(|(name, text)| (name.to_string(), text.to_string()))
        .collect()
}

fn app_of(extra: &[(&str, &str)]) -> App {
    read(&files(extra)).unwrap()
}

/// The frame with its own blocks in place, or the faults.
fn frame(app: &str, part: &str) -> Result<Program, Vec<Issue>> {
    let extra = [("app.blocks", app), ("parts/p.blocks", part)];
    let read = app_of(&extra);
    let blocks: Vec<_> = read.blocks.iter().collect();
    let (program, _) = crate::blocks::parse_blocks(app).unwrap();
    expand(&blocks, &HashSet::new(), &[("app.blocks", &program)], false)
        .map(|mut done| done.programs.remove(0))
}

/// The program without its places.
fn shape(program: &Program) -> String {
    let text = format!("{program:?}");
    let mut out = String::new();
    let mut rest = text.as_str();
    while let Some(at) = rest.find(" line: ") {
        out.push_str(&rest[..at]);
        let tail = &rest[at..];
        let col = tail.find("col: ").unwrap() + 5;
        rest = tail[col..].trim_start_matches(|c: char| c.is_ascii_digit());
    }
    out + rest
}

fn same(app: &str, part: &str, written_out: &str) {
    let got = frame(app, part).unwrap_or_else(|e| panic!("{e:?}"));
    let want = crate::blocks::parse(written_out).unwrap();
    assert_eq!(shape(&got), shape(&want));
}

fn wrong(app: &str, part: &str, words: &str) -> Issue {
    let issues = frame(app, part).unwrap_err();
    assert_eq!(issues.len(), 1, "{issues:?}");
    assert!(issues[0].message.contains(words), "{issues:?}");
    issues[0].clone()
}

#[test]
fn each_kind_of_value_is_put_in_place() {
    same(
        "root = Page(\"T\", [C(\"a\", 2, data.one, money(data.one.id), [Text(\"x\")])])\n",
        "C(t, n, p, f, kids) = Column([Text(t), Text(n), Text(p.a), Text(f), Card(kids)])\n",
        "root = Page(\"T\", [Column([Text(\"a\"), Text(2), Text(data.one.a), \
         Text(money(data.one.id)), Card([Text(\"x\")])])])\n",
    );
}

#[test]
fn texts_are_filled() {
    same(
        "root = Page(\"T\", [C(t: \"a {{ \\\" b\", p: data.one, n: 2.5)])\n",
        "C(p, t, n) = Text(\"{t}: {p.a} {money(p.id, \\\"EUR\\\")} {n} {{t}}\")\n",
        "root = Page(\"T\", [Text(\"a {{ \\\" b: {data.one.a} {money(data.one.id, \\\"EUR\\\")} \
         2.5 {{t}}\")])\n",
    );
}

#[test]
fn a_use_inside_a_use_and_when_and_span() {
    same(
        "root = Page(\"T\", [Grid([A(data.one, when: data.one.a == \"x\", span: 2)])])\n",
        "A(p) = B(p.a)\nB(t) = Text(t, when: t != \"\")\n",
        "root = Page(\"T\", [Grid([Text(data.one.a, when: data.one.a != \"\" && \
         data.one.a == \"x\", span: 2)])])\n",
    );
}

#[test]
fn what_can_not_be_given() {
    let root = |use_: &str| format!("root = Page(\"T\", [{use_}])\n");
    let cases = [
        ("A(1, 2)", "A(x) = Text(x)", "takes 1 values"),
        ("A()", "A(x) = Text(x)", "needs `x`"),
        ("A(1, y: 1)", "A(x) = Text(x)", "has no value `y`"),
        ("A(1, x: 1)", "A(x) = Text(x)", "given twice"),
        ("A(\"t\")", "A(x) = Text(x.a)", "goes on from a path"),
        ("A(\"add\")", "A(x) = Button(\"Go\", x)", "name an action"),
        (
            "A(\"add\")",
            "A(x) = Button(\"Go\", action: \"do_{x}\")",
            "name an action",
        ),
        ("A(\"add\")", "A(x) = Form(x, [])", "name an action"),
        ("A(\"<b>\")", "A(x) = Html(x)", "`Html`"),
        ("A([1])", "A(x) = Text(\"{x}\")", "inside a text"),
        (
            "List(data.all, A(item.a))",
            "A(x) = List(data.all, Text(x))",
            "used in a list",
        ),
    ];
    for (use_, part, words) in cases {
        wrong(&root(use_), &format!("{part}\n"), words);
    }
}

#[test]
fn the_text_of_html_is_never_filled() {
    same(
        "root = Page(\"T\", [A(\"x\")])\n",
        "A(p) = Card([Html(\"\"\"<i>{p}</i>\"\"\"), Text(p)])\n",
        "root = Page(\"T\", [Card([Html(\"\"\"<i>{p}</i>\"\"\"), Text(\"x\")])])\n",
    );
}

#[test]
fn most_uses_on_a_screen() {
    let uses = |n: usize| {
        let all = vec!["A()"; n].join(", ");
        format!("root = Page(\"T\", [{all}])\n")
    };
    assert!(frame(&uses(300), "A() = Text(\"x\")\n").is_ok());
    wrong(&uses(301), "A() = Text(\"x\")\n", "more than 300 uses");
}

/// `B1` to `Bn`, each using the next `times` times.
fn chain(n: usize, times: usize) -> String {
    (1..=n)
        .map(|i| {
            if i == n {
                format!("B{i}() = Text(\"x\")\n")
            } else {
                let next = vec![format!("B{}()", i + 1); times].join(", ");
                format!("B{i}() = Column([{next}])\n")
            }
        })
        .collect()
}

#[test]
fn most_uses_inside_each_other() {
    let root = "root = Page(\"T\", [B1()])\n";
    assert!(frame(root, &chain(8, 1)).is_ok());
    wrong(root, &chain(9, 1), "more than 8");
    let started = std::time::Instant::now();
    wrong(root, &chain(60, 2), "more than 8");
    assert!(started.elapsed().as_secs() < 1);
}

#[test]
fn a_list_that_is_copied_can_not_grow_without_end() {
    let many = vec!["p"; 100].join(", ");
    let part: String = (1..=7)
        .map(|i| format!("B{i}(p) = B{}([{many}])\n", i + 1))
        .chain(["B8(p) = Column(p)\n".to_string()])
        .collect();
    let started = std::time::Instant::now();
    let root = "root = Page(\"T\", [B1(Text(\"x\"))])\n";
    assert!(frame(root, &part).is_err());
    let texts = many.replace("p", "{p}").replace(", ", "");
    let part: String = (1..=7)
        .map(|i| format!("B{i}(p) = B{}(\"{texts}\")\n", i + 1))
        .chain(["B8(p) = Text(p)\n".to_string()])
        .collect();
    assert!(frame("root = Page(\"T\", [B1(\"word\")])\n", &part).is_err());
    assert!(started.elapsed().as_secs() < 2);
}

#[test]
fn what_is_written_in_a_block_counts_too() {
    let ones = vec!["1"; 30_000].join(",");
    let uses = vec!["A()"; 300].join(", ");
    let root = format!("root = Page(\"T\", [{uses}])\n");
    let started = std::time::Instant::now();
    wrong(&root, &format!("A() = Column([{ones}])\n"), "copy too much");
    assert!(started.elapsed().as_secs() < 1);
}

#[test]
fn many_arguments_do_not_copy_what_was_given_each_time() {
    let ones = vec!["1"; 14_000].join(",");
    let part = format!("A() = B([{ones}])\nB(x) = Text({ones})\n");
    for n in [1, 10, 300] {
        let uses = vec!["A()"; n].join(", ");
        let started = std::time::Instant::now();
        let done = frame(&format!("root = Page(\"T\", [{uses}])\n"), &part);
        assert_eq!(done.is_ok(), n == 1);
        assert!(started.elapsed().as_secs() < 1, "{n}");
    }
}

#[test]
fn one_fault_from_the_uses_of_two_screens_is_listed_once() {
    let extra = [
        ("app.blocks", "root = Page(\"T\", [screen])\n"),
        ("parts/p.blocks", "A(x) = Button(\"G\", x)\n"),
        (
            "screens/people.blocks",
            "route people() \"People\"\nscreen = A(\"add\")\n",
        ),
        (
            "screens/tasks.blocks",
            "route tasks() \"Tasks\"\nscreen = A(\"add\")\n",
        ),
    ];
    let faults = read(&files(&extra)).unwrap_err();
    let named: Vec<_> = faults
        .iter()
        .filter(|f| f.wrong.contains("name an action"))
        .collect();
    assert_eq!(named.len(), 1, "{faults:?}");
}

#[test]
fn a_block_that_uses_itself_is_refused() {
    let extra = [("parts/p.blocks", "A() = Card([B()])\nB() = Card([A()])\n")];
    let faults = read(&files(&extra)).unwrap_err();
    assert_eq!(faults.len(), 1, "{faults:?}");
    assert_eq!(faults[0].wrong, "`A` uses itself");
}

#[test]
fn a_fault_names_the_block_and_the_use() {
    let issue = wrong(
        "root = Page(\"T\", [\n  A(\"t\"), A(\"u\")])\n",
        "# people\nA(x) = Text(x.a)\n",
        "goes on from a path",
    );
    assert_eq!(issue.file.as_deref(), Some("parts/p.blocks"));
    assert_eq!(issue.line, 2);
    assert!(
        issue.message.ends_with("(used in app.blocks, line 2)"),
        "{issue:?}"
    );
}

#[test]
fn a_screen_counts_the_questions_inside_its_blocks() {
    let app = app_of(&[
        ("app.blocks", "root = Page(\"T\", [Top(), screen])\n"),
        (
            "parts/p.blocks",
            "Top() = Text(data.one.a)\nAll(q) = List(q, Text(item.a))\nNo() = Text(\"no\")\n",
        ),
        (
            "screens/people.blocks",
            "route people() \"People\"\nscreen = Column([All(data.all)])\n",
        ),
    ]);
    assert_eq!(app.frame, ["one"]);
    assert_eq!(app.screens[0].questions, ["all"]);
    let used: Vec<bool> = app.blocks.iter().map(|b| b.used).collect();
    assert_eq!(used, [true, true, false]);
}

#[cfg(feature = "blocks")]
mod page {
    use serde_json::json;

    use super::{app_of, files};
    use crate::small_app::{drawn, page_faults, page_json, warning_line};

    const WRITTEN: &str =
        "root = Page(\"T\", [Card([Heading(data.one.a), Text(\"Hi {data.one.a}\")]), \
         List(data.all, Card([Text(item.a)])), Button(\"Add\", \"add\")])\n";
    const USED: &str = "root = Page(\"T\", [Person(data.one, \"Hi\"), \
         List(data.all, Line(item)), Adder()])\n";
    const PARTS: &str = "Person(p, hi) = Card([Heading(p.a), Text(\"{hi} {p.a}\")])\n\
         Line(s) = Card([Text(s.a)])\nAdder() = Button(\"Add\", \"add\")\n";

    fn checked(
        app_blocks: &str,
        parts: &str,
    ) -> Result<crate::blocks::Checked, Vec<crate::app_core::Fault>> {
        let extra = [("app.blocks", app_blocks), ("parts/p.blocks", parts)];
        let (all, app) = (files(&extra), app_of(&extra));
        let columns = ["all", "one"]
            .iter()
            .map(|q| {
                let columns = serde_json::from_value(json!([
                    {"name": "id", "type": "integer"}, {"name": "a", "type": "text"}
                ]));
                (q.to_string(), columns.unwrap())
            })
            .collect();
        page_faults(&all, &app, &page_json(&app, &columns, 60))
    }

    #[test]
    fn the_page_is_the_one_written_out() {
        let data = json!({"one": {"id": 1, "a": "Ada"}, "all": [{"id": 2, "a": "Ben"}]});
        let used = drawn(&checked(USED, PARTS).unwrap(), &data).unwrap();
        let out = drawn(&checked(WRITTEN, "").unwrap(), &data).unwrap();
        assert_eq!(used, out);
    }

    #[test]
    fn a_wrong_field_names_both_places_once() {
        let app = "root = Page(\"T\", [List(data.all, Line(item)), List(data.all, Line(item))])\n";
        let faults = checked(app, "Line(s) = Card([Text(s.titel)])\n").unwrap_err();
        assert_eq!(faults.len(), 1, "{faults:?}");
        let text = faults[0].to_string();
        assert!(text.starts_with("parts/p.blocks, line 1"), "{text}");
        assert!(text.contains("titel"), "{text}");
        assert!(text.contains("used in app.blocks, line 1"), "{text}");
    }

    #[test]
    fn an_unused_block_warns_and_a_piece_of_vam_is_no_name() {
        let app = "root = Page(\"T\", [Text(\"x\")])\n";
        let unused = checked(app, "No() = Text(\"no\")\n").unwrap();
        let warnings: Vec<String> = unused.warnings.iter().map(warning_line).collect();
        assert!(
            warnings
                .iter()
                .any(|w| w.starts_with("parts/p.blocks, line 1") && w.contains("not used")),
            "{warnings:?}"
        );
        for name in ["Card", "Chart"] {
            let faults = checked(app, &format!("{name}(x) = Text(x)\n")).unwrap_err();
            assert!(faults[0].wrong.contains("piece of VAM"), "{faults:?}");
        }
    }

    #[test]
    fn a_list_inside_a_block_in_a_list_is_refused_as_written_out() {
        let used = "root = Page(\"T\", [List(data.all, Again())])\n";
        let part = "Again() = Card([List(data.all, Text(item.a))])\n";
        let written =
            "root = Page(\"T\", [List(data.all, Card([List(data.all, Text(item.a))]))])\n";
        let used = checked(used, part).unwrap_err();
        let written = checked(written, "").unwrap_err();
        assert_eq!(used.len(), 1, "{used:?}");
        assert!(
            used[0].wrong.starts_with(&written[0].wrong),
            "{used:?} {written:?}"
        );
    }
}
