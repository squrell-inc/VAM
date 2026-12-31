use std::time::Instant;

use serde_json::{json, Value as Json};

use super::*;
use crate::blocks::holes::FILTERS;

fn theme() -> Theme {
    Theme::new("en", "EUR", 1_790_000_000)
}

fn filler(params: &[&str], text: &str) -> Filler {
    let params: Vec<String> = params.iter().map(|p| p.to_string()).collect();
    Filler::new("parts/x.html", &params, text).unwrap_or_else(|e| panic!("{text} -> {e:?}"))
}

fn fill_in(mode: Mode, text: &str, data: Json) -> Result<String, Issue> {
    let data = data.as_object().cloned().unwrap_or_default();
    let params: Vec<&str> = data.keys().map(String::as_str).collect();
    let args: Vec<Json> = data.values().cloned().collect();
    Fills::new(theme(), mode).fill(&filler(&params, text), &args)
}

fn filled(text: &str, data: Json) -> String {
    fill_in(Mode::Strict, text, data.clone()).unwrap_or_else(|e| panic!("{text} {data} -> {e:?}"))
}

fn open(text: &str, data: Json) -> String {
    fill_in(Mode::Open, text, data.clone()).unwrap_or_else(|e| panic!("{text} {data} -> {e:?}"))
}

fn fault(text: &str, data: Json) -> String {
    match fill_in(Mode::Strict, text, data) {
        Ok(html) => panic!("no fault: {text} -> {html}"),
        Err(issue) => issue.message,
    }
}

/// Refused when the part is read, or a fault when it is filled.
fn never(text: &str, data: Json) {
    let data = data.as_object().cloned().unwrap_or_default();
    let params: Vec<String> = data.keys().cloned().collect();
    let args: Vec<Json> = data.values().cloned().collect();
    for mode in [Mode::Strict, Mode::Open] {
        if let Ok(filler) = Filler::new("parts/x.html", &params, text) {
            let made = Fills::new(theme(), mode).fill(&filler, &args);
            assert!(made.is_err(), "{text} -> {}", made.unwrap_or_default());
        }
    }
}

#[test]
fn every_value_is_written_as_text() {
    let html = filled(
        "<p title=\"{{ t }}\">{{ t }}</p>",
        json!({"t": "<b>x</b>\"'&"}),
    );
    assert_eq!(
        html,
        "<p title=\"&lt;b&gt;x&lt;/b&gt;&quot;'&amp;\">&lt;b&gt;x&lt;/b&gt;\"'&amp;</p>"
    );
    assert_eq!(
        filled(
            "<p>{{ a }} {{ b }} {{ c }}[{{ d }}]</p>",
            json!({"a": 3, "b": 1.5, "c": true, "d": null})
        ),
        "<p>3 1.5 true[]</p>"
    );
    // Upper case and a filter's text are escaped too.
    assert_eq!(
        filled(
            "<p>{{ t|upper }}{{ u|default(\"<i>\") }}</p>",
            json!({"t": "<b>", "u": null})
        ),
        "<p>&lt;B&gt;&lt;i&gt;</p>"
    );
}

#[test]
fn style_and_class_take_only_what_fits() {
    let text = "<i style=\"width: {{ n }}px\" class=\"st-{{ c }}\">x</i>";
    assert_eq!(
        filled(text, json!({"n": 40, "c": "done-2"})),
        "<i style=\"width: 40px\" class=\"st-done-2\">x</i>"
    );
    for (n, c) in [
        (json!("1;color:red"), json!("x onclick=a")),
        (json!("\""), json!("Done")),
        (json!(1e300), json!("a b")),
    ] {
        assert_eq!(
            filled(text, json!({"n": n, "c": c})),
            "<i style=\"width: px\" class=\"st-\">x</i>"
        );
    }
    assert_eq!(
        filled("<i style=\"width: {{ 1 / z }}px\">x</i>", json!({"z": 0})),
        "<i style=\"width: px\">x</i>"
    );
}

#[test]
fn a_name_that_is_not_there() {
    let text =
        "<p>{{ s.stgae }}{% if s.stgae %}y{% endif %}{% for x in s.more %}z{% endfor %}.</p>";
    for part in [
        "<p>{{ s.stgae }}</p>",
        "<p>{% if s.stgae %}y{% endif %}</p>",
        "<p>{% for x in s.more %}z{% endfor %}</p>",
        "<p>{{ stgae }}</p>",
        "<p>{{ s.stgae|upper }}</p>",
        "<p>{{ s.stgae == \"a\" }}</p>",
    ] {
        let why = fault(part, json!({"s": {"stage": "a"}}));
        assert!(why.contains("not in its data"), "{part}: {why}");
        assert!(
            part == "<p>{{ stgae }}</p>" || why.contains("s."),
            "{part}: {why}"
        );
    }
    assert_eq!(open(text, json!({"s": {"stage": "a"}})), "<p>.</p>");
    assert_eq!(
        open("<p>{{ s.a.b.c|upper }}.</p>", json!({"s": {}})),
        "<p>.</p>"
    );
    assert_eq!(
        filled("<p>{{ s.stgae|default(\"-\") }}</p>", json!({"s": {}})),
        "<p>-</p>"
    );
    // Null and an empty list are nothing, also through VAM's filters.
    assert_eq!(
        filled(
            "<p>{{ s.n }}{{ s.n|money }}{{ s.n|upper }}{{ s.n|round }}{% for x in s.l %}{{ x }}{% else %}-{% endfor %}</p>",
            json!({"s": {"n": null, "l": []}})
        ),
        "<p>-</p>"
    );
    // Reading through a null is nothing too, as with a `:one` question without a row.
    assert_eq!(
        filled(
            "<p>{{ s.title }}{{ s.a.b|upper }}{% if s.title %}y{% endif %}{% for x in s.l %}z{% endfor %}.</p>",
            json!({"s": null})
        ),
        "<p>.</p>"
    );
    assert!(
        fault("<p>{{ s.a }}{{ r.stgae }}</p>", json!({"s": null, "r": {}}))
            .contains("not in its data")
    );
    assert!(fault("<p>{{ s }}</p>", json!({"s": [1]})).contains("list"));
    assert_eq!(open("<p>{{ s }}.</p>", json!({"s": {"a": 1}})), "<p>.</p>");
}

#[test]
fn each_filter_works() {
    let data = json!({"t": " aB cd ", "l": [3, 1, 2], "n": 1234.567, "w": ["b", "a"]});
    let cases = [
        ("t|length", "7"),
        ("t|upper", " AB CD "),
        ("t|lower", " ab cd "),
        ("t|trim|title", "Ab Cd"),
        ("t|trim|replace(\"cd\", \"x\")", "aB x"),
        ("n|round", "1235"),
        ("n|round(1)", "1234.6"),
        ("n|int", "1234"),
        ("\"2.5\"|float", "2.5"),
        ("(0 - n)|abs|int", "1234"),
        ("l|min", "1"),
        ("l|max", "3"),
        ("l|sum", "6"),
        ("l|join(\", \")", "3, 1, 2"),
        ("l|first", "3"),
        ("l|last", "2"),
        ("l|sort|join", "123"),
        ("w|sort|reverse|join", "ba"),
        ("missing|default(7)", "7"),
        ("l|slice(2)|first|join", "31"),
        ("l|batch(2, 0)|last|join", "20"),
        ("l|length", "3"),
        ("n|number", "1,234.57"),
        ("n|number(1)", "1,234.6"),
        ("n|money", "€1,234.57"),
        ("n|money(\"usd\")", "$1,234.57"),
        ("0.5|percent", "50%"),
        ("\"2026-03-05\"|date", "Mar 5, 2026"),
        ("1789999940|ago", "1 min ago"),
    ];
    for name in FILTERS {
        assert!(
            cases.iter().any(|(e, _)| e.contains(&format!("|{name}"))),
            "no case for {name}"
        );
    }
    for (expr, want) in cases {
        let html = filled(&format!("<p>{{{{ {expr} }}}}</p>"), data.clone());
        assert_eq!(html, format!("<p>{want}</p>"), "{expr}");
    }
    assert_eq!(
        filled("<p>{{ x|default(7) }}</p>", json!({"x": null})),
        "<p>7</p>"
    );
    fault("<p>{{ l|upper }}</p>", json!({"l": [1]}));
    fault("<p>{{ t|sum }}</p>", json!({"t": "ab"}));
    fault("<p>{{ t|replace(\"\", \"x\") }}</p>", json!({"t": "ab"}));
}

#[test]
fn signs_work_on_numbers_as_before() {
    let data = json!({"a": 6, "b": 4, "o": {"c": 2.5, "l": [7]}});
    for (expr, want) in [
        ("a + b", "10"),
        ("a+b", "10"),
        ("a * b", "24"),
        ("a*b*a", "144"),
        ("a + b * a + b", "34"),
        ("(a + b) * (a - b)", "20"),
        ("a * -b", "-24"),
        ("a * o.c", "15"),
        ("a * o.l[0]", "42"),
        ("a * o[\"c\"]", "15"),
        ("a * o.c|round", "18"),
        ("a * \"3\"|int", "18"),
        ("a % b * a", "12"),
        ("a / b * a", "9"),
        ("a * b ** 2", "96"),
        ("a ** 2 * b", "144"),
        ("a * 1.5", "9"),
        ("[10, 20][b - 3] + [1,2]|sum", "23"),
    ] {
        let html = filled(&format!("<p>{{{{ {expr} }}}}</p>"), data.clone());
        assert_eq!(html, format!("<p>{want}</p>"), "{expr}");
    }
    assert_eq!(
        filled(
            "{% set n = a * b + 1 %}{% for x in [1, 2] %}<i>{{ x * n + loop.index * 2 }}</i>{% endfor %}",
            data
        ),
        "<i>27</i><i>54</i>"
    );
}

#[test]
fn no_expression_makes_a_longer_text_or_list() {
    let data = json!({"s": "abcdefgh", "n": 10_000_000, "l": [1, 2, 3]});
    for expr in [
        "s + s",
        "\"x\" + s",
        "1 + s",
        "s * n",
        "n * s",
        "2 * 3 * s",
        "s * 2 * 3",
        "2 * s|upper",
        "s|upper * 2",
        "\"ab\" * 10000000",
        "10000000 * \"ab\"",
        "l * n",
        "n * l",
        "l + l",
        "[1] * 10000000",
        "2 * (s)",
        "2 * - - s",
        "2 * s[0]",
        "n * l|sort",
        "s ~ s",
        "s[0:]",
        "s[::-1]",
        "{\"a\": s}",
        "(s, s)",
        "[s, s]",
        "[[1], [1]]",
        "s, s",
        "l|default(k=s)",
        "l|batch(1)|batch(1)",
        "l|slice(1)|slice(1)",
        "range(9)",
        "s.upper()",
        "s|safe",
        "s|escape",
        "1e+5 * s",
        "2 * *l",
        "s|join(*l)",
        "+s",
        "s is defined",
        "\"a\" in s",
        "2 in l",
        "s * .5",
    ] {
        never(&format!("<p>{{{{ {expr} }}}}</p>"), data.clone());
        never(&format!("{{% set a = {expr} %}}<p>x</p>"), data.clone());
    }
    for text in [
        "{% autoescape false %}{{ s }}{% endautoescape %}",
        "{% raw %}<b>{% endraw %}",
        "{% set a %}<b>{% endset %}{{ a }}",
        "{% filter upper %}a{% endfilter %}",
        "{% with a = s %}{% endwith %}",
        "{% include \"x\" %}",
        "{% extends \"x\" %}",
        "{% import \"x\" as y %}",
        "{% macro m() %}{% endmacro %}",
        "{% call m() %}{% endcall %}",
        "{% block b %}{% endblock %}",
        "{% from \"x\" import y %}",
        "{% do s %}",
        "{% for a, b in l, l %}{% endfor %}",
        "{% set a, b = l %}",
    ] {
        never(text, data.clone());
    }
    // Doubling a text in a row of `set` is the planner's 230 MB.
    let double = "{% set a = a ~ a %}".repeat(25);
    never(&format!("{{% set a = s %}}{double}"), data.clone());
    let double = "{% set a = a + a %}".repeat(25);
    never(&format!("{{% set a = s %}}{double}"), data);
}

#[test]
fn a_filter_can_not_make_a_huge_text() {
    let long = "a".repeat(60_000);
    for expr in [
        "s|replace(\"a\", s)",
        "l|join(s)",
        "s|upper|replace(\"A\", \"AAAAAAAA\")",
    ] {
        let why = fault(
            &format!("<p>{{{{ {expr} }}}}</p>"),
            json!({"s": long, "l": [1, 2, 3]}),
        );
        assert!(why.contains("64 KB"), "{expr}: {why}");
    }
    // Kept results add up to a fault long before memory does.
    let sets: String = (0..100)
        .map(|i| format!("{{% set a{i} = s|upper %}}"))
        .collect();
    assert!(fault(&sets, json!({"s": long})).contains("too much data"));
    let why = fault(
        "{% for i in l %}{% set a = l|sort %}{% endfor %}",
        json!({"l": (0..5000).collect::<Vec<_>>()}),
    );
    assert!(why.contains("too much data"), "{why}");
}

#[test]
fn steps_output_and_depth_are_limited() {
    let l: Vec<u32> = (0..300).collect();
    let why = fault(
        "{% for a in l %}{% for b in l %}{% endfor %}{% endfor %}",
        json!({ "l": l }),
    );
    assert!(why.contains("50,000 steps"), "{why}");
    let long = "word ".repeat(2000);
    let why = fault(
        &format!("{{% for a in l %}}<p>{long}</p>{{% endfor %}}"),
        json!({ "l": l }),
    );
    assert!(why.contains("64 KB"), "{why}");
    let why = fault("<p>{{ s }}</p>", json!({"s": "<".repeat(20_000)}));
    assert!(why.contains("64 KB"), "{why}");

    let loops = |n: usize| {
        let open = "{% for x in l %}".repeat(n);
        format!("{open}{}", "{% endfor %}".repeat(n))
    };
    filler(&["l"], &loops(4));
    assert!(Filler::new("parts/x.html", &[], &loops(5)).is_err());
    let attr = format!("<p title=\"{}\">x</p>", loops(5));
    assert!(Filler::new("parts/x.html", &[], &attr).is_err());
}

#[test]
fn a_part_can_not_exhaust_the_stack() {
    for text in [
        format!("{{{{ {}1 }}}}", "(".repeat(5000)),
        format!("{{{{ {}1 }}}}", "-".repeat(20_000)),
        format!("{{{{ {}1 }}}}", "not ".repeat(10_000)),
        format!("{{{{ 1{} }}}}", " - 1".repeat(10_000)),
        format!("{{{{ a{} }}}}", ".a".repeat(20_000)),
        format!("{{% if a %}}{}{{% endif %}}", "{% elif a %}".repeat(3000)),
        format!(
            "{}{}",
            "{% if a %}".repeat(3000),
            "{% endif %}".repeat(3000)
        ),
    ] {
        assert!(Filler::new("parts/x.html", &[], &text).is_err());
    }
    // The longest that pass are read and run.
    let long = format!("<p>{{{{ 1{} }}}}</p>", " - 1".repeat(49));
    assert_eq!(filled(&long, json!({})), "<p>-48</p>");
    let deep = format!("<p>{{{{ {}1{} }}}}</p>", "(".repeat(49), ")".repeat(49));
    assert_eq!(filled(&deep, json!({})), "<p>1</p>");
    let elifs = format!("{{% if 0 %}}{}{{% endif %}}", "{% elif 0 %}".repeat(50));
    assert_eq!(filled(&elifs, json!({})), "");
}

#[test]
fn lists_and_rows_compare_as_before() {
    let data =
        json!({"a": [1, 2], "b": [1, 2], "c": [2, 1], "r": {"x": 1}, "s": {"x": 1}, "t": "b"});
    let text = "<p>{{ a == b }} {{ a == c }} {{ a == c|sort }} {{ r == s }} {{ r != a }} {{ a == [1, 2] }} {{ t in [\"a\", \"b\"] }} {{ t not in [\"a\"] }}</p>";
    assert_eq!(
        filled(text, data),
        "<p>true false true true true true true true</p>"
    );
    assert_eq!(
        filled(
            "{% for k in r %}{{ k }}={{ r[k] }}{% endfor %}{% if r %}y{% endif %} {{ a|length }}{{ a[1] }}{{ a|batch(1)|length }}",
            json!({"r": {"x": 1, "y": 2}, "a": [3, 4]})
        ),
        "x=1y=2y 242"
    );
}

#[test]
fn what_the_engine_says_is_not_quoted() {
    let why = fault("<p>{{ s - 1 }}</p>", json!({"s": "secret"}));
    assert!(!why.contains("secret"), "{why}");
    let why = fault("<p>{{ n // 0 }}</p>", json!({"n": 987_654}));
    assert!(!why.contains("987"), "{why}");
}

#[test]
fn every_filling_goes_through_the_page_check() {
    // A value of an attribute that the page check reads is judged as it comes out.
    let text = "<p role=\"{{ r }}\">x</p>";
    assert_eq!(filled(text, json!({"r": "note"})), "<p role=\"note\">x</p>");
    assert!(fault(text, json!({"r": "dialog"})).contains("dialog"));
    let kept = fill_in(Mode::Open, text, json!({"r": "secret dialog"})).unwrap_err();
    assert!(!kept.message.contains("secret"), "{kept:?}");
    fault(
        "<svg><rect fill=\"{{ c }}\"></rect></svg>",
        json!({"c": "red"}),
    );
}

#[test]
fn a_filling_is_kept_and_the_page_has_its_limits() {
    let part = filler(&["s"], "<p>{{ s }}</p>");
    let big = json!("b".repeat(60_000));
    let mut fills = Fills::new(theme(), Mode::Open);
    for _ in 0..4 {
        fills.fill(&part, std::slice::from_ref(&big)).unwrap();
    }
    let why = fills.fill(&part, std::slice::from_ref(&big)).unwrap_err();
    assert!(why.message.contains("256 KB"), "{why:?}");
    fills.draw_again();
    fills.fill(&part, std::slice::from_ref(&big)).unwrap();

    let busy = filler(
        &["l", "i"],
        "{% for a in l %}{% for b in l %}{% endfor %}{% endfor %}",
    );
    let l = json!((0..100).collect::<Vec<_>>());
    let mut fills = Fills::new(theme(), Mode::Open);
    let done = (0..100)
        .take_while(|i| fills.fill(&busy, &[l.clone(), json!(i)]).is_ok())
        .count();
    assert!((10..30).contains(&done), "{done}");
    assert!(fills.fill(&busy, &[l.clone(), json!(0)]).is_err());
    fills.draw_again();
    fills.fill(&busy, &[l, json!(0)]).unwrap();
}

#[test]
fn a_page_at_the_limit_is_fast() {
    let row = filler(
        &["s"],
        "<div class=\"row st-{{ s.stage }}\" style=\"width: {{ s.cost * 2 }}px\"><b>{{ s.title }}</b> {{ s.cost|money }} <p>{{ s.note }}</p></div>",
    );
    let rows: Vec<Json> = (0..200)
        .map(|i| json!({"stage": "a", "title": format!("Row {i}"), "cost": i, "note": "n".repeat(1200)}))
        .collect();
    let mut fills = Fills::new(theme(), Mode::Strict);
    let start = Instant::now();
    let bytes: usize = rows
        .iter()
        .map_while(|r| fills.fill(&row, std::slice::from_ref(r)).ok())
        .map(|html| html.len())
        .sum();
    let took = start.elapsed();
    assert!(bytes > 240_000, "{bytes}");
    let most = if cfg!(debug_assertions) { 2000 } else { 200 };
    assert!(took.as_millis() < most, "{took:?}");
}

/// FA-R321: what the parts of a page are given has a limit, and shared data is made once.
#[test]
fn a_page_limits_what_its_parts_are_given() {
    let part = filler(&["all", "n"], "<p>{{ n }} {{ all|length }}</p>");
    let all = json!((0..200)
        .map(|i| json!({"title": format!("{i:01200}")}))
        .collect::<Vec<_>>());
    let each = all.to_string().len();
    let mut fills = Fills::new(theme(), Mode::Open);
    let done = (0..4000)
        .take_while(|n| fills.fill(&part, &[all.clone(), json!(n)]).is_ok())
        .count();
    assert!(
        (MAX_PAGE_ARG_BYTES / each - 1..=MAX_PAGE_ARG_BYTES / each).contains(&done),
        "{done}"
    );
    // The list once, and each number.
    assert_eq!(fills.shared.len(), done + 1);
    assert_eq!(fills.kept.len(), done);
    let why = fills.fill(&part, &[json!([]), json!(0)]).unwrap_err();
    assert!(why.message.contains("8 MB"), "{why:?}");
}

/// FA-R321: once a limit of the page is used up, nothing more is filled.
#[test]
fn a_spent_page_fills_no_more() {
    let big = filler(&["s", "n"], "<p>{{ n }} {{ s }}</p>");
    let s = json!("b".repeat(60_000));
    let mut fills = Fills::new(theme(), Mode::Open);
    let done = (0..100)
        .take_while(|n| fills.fill(&big, &[s.clone(), json!(n)]).is_ok())
        .count();
    assert_eq!(done, 4);
    let kept = fills.kept.len();
    for n in 0..100 {
        let why = fills.fill(&big, &[json!("a"), json!(n)]).unwrap_err();
        assert!(why.message.contains("256 KB"), "{why:?}");
    }
    assert_eq!(fills.kept.len(), kept);

    let tiny = filler(&["n"], "<p>{{ n }}</p>");
    let mut fills = Fills::new(theme(), Mode::Open);
    let done = (0..2000)
        .take_while(|n| fills.fill(&tiny, &[json!(n)]).is_ok())
        .count();
    assert_eq!(done, MAX_PAGE_FILLS);
    assert!(fills.fill(&tiny, &[json!(0)]).is_err());
    assert_eq!(fills.kept.len(), MAX_PAGE_FILLS);
    fills.draw_again();
    fills.fill(&tiny, &[json!(0)]).unwrap();

    // HTML that the page check refuses is counted too.
    let refused = filler(&["s", "r"], "<p role=\"{{ r }}\">{{ s }}</p>");
    let mut fills = Fills::new(theme(), Mode::Open);
    let faults: Vec<String> = (0..50)
        .map(|n| {
            fills
                .fill(&refused, &[s.clone(), json!(format!("dialog n{n}"))])
                .unwrap_err()
                .message
        })
        .collect();
    assert!(faults[49].contains("to check"), "{}", faults[49]);
    assert!(fills.kept.len() <= MAX_PAGE_CHECKED_BYTES / 60_000 + 1);
}
