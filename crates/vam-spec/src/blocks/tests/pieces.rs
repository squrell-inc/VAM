//! The pieces and options of AL2 (AL-R230 to R235, R240 to R246).

use super::render::{go_with, theme, Files};
use super::*;
use crate::blocks::{catalog, check, render, CheckOptions};

fn manifest() -> Value {
    json!({"format": "blocks/1", "schema": schema(), "actions": {
        "go": {"input": {}}, "act": {"input": {"id": {"type": "integer"}}}}})
}

fn page(body: &str) -> String {
    format!("root = Page(\"T\", [{body}])\n")
}

fn data() -> Value {
    json!({"name": "Ada", "open": 3, "paused": false, "rows": [
        {"id": 1, "note": "Lunch", "amount": 5, "status": "users"},
        {"id": 2, "note": "Taxi", "amount": 9, "status": "nothing-like-this"}]})
}

fn drawn_with(body: &str, data: &Value) -> String {
    let m = manifest();
    let files = Files::default();
    go_with(&page(body), data, &theme(), &files, Kind::App, Some(&m))
        .unwrap_or_else(|i| panic!("{body}: {i:?}"))
        .body
}

fn drawn(body: &str) -> String {
    drawn_with(body, &data())
}

fn checked(body: &str) -> Res {
    app(&page(body), &manifest())
}

#[track_caller]
fn refused(body: &str, code: &str) {
    assert_code(&checked(body), code);
}

fn count(hay: &str, needle: &str) -> usize {
    hay.matches(needle).count()
}

/// The start tag that holds `needle`.
fn tag<'a>(html: &'a str, needle: &str) -> &'a str {
    let at = html
        .find(needle)
        .unwrap_or_else(|| panic!("no {needle}: {html}"));
    let start = html[..at].rfind('<').unwrap();
    &html[start..at + html[at..].find('>').unwrap()]
}

/// AL-R230: the style takes the frame from any box inside a Section or a Card.
#[test]
fn a_card_in_a_card_has_no_frame() {
    let body = drawn(
        r#"Card([Card([Text("in")])], title: "Out {data.name}", subtitle: "s", icon: "flag")"#,
    );
    assert_eq!(count(&body, "data-block=\"Card\""), 2, "{body}");
    assert!(
        body.contains("<h3 class=\"vam-b-section-title\">Out Ada</h3><p class=\"vam-b-sub\">s</p>")
    );
    let inner = &body[body.rfind("data-block=\"Card\"").unwrap()..];
    assert!(
        inner.starts_with("data-block=\"Card\"><div class=\"vam-b-card-body\">"),
        "no head: {inner}"
    );
    let css = crate::blocks::style::flat(crate::blocks::HOST_CSS);
    let frame = |class: &str| {
        let rule = css.iter().find(|r| {
            r.selector == format!(".vam-b-{class}") && r.body.iter().any(|(n, _)| n == "border")
        });
        rule.unwrap_or_else(|| panic!("{class} is no box"))
            .body
            .clone()
    };
    for class in [
        "card",
        "section",
        "stat",
        "tablewrap",
        "listwrap",
        "chart",
        "form",
    ] {
        assert_eq!(frame(class), frame("card"));
        for helper in ["--b-line", "--b-face", "--b-shadow", "--b-pad"] {
            let read = format!("var({helper})");
            assert!(
                frame(class).iter().any(|(_, v)| v.contains(&read)),
                "{helper}"
            );
        }
    }
    for around in [".vam-b-section-body", ".vam-b-card-body"] {
        let rule = css.iter().find(|r| r.selector == around).unwrap();
        for off in [
            ("--b-line", "0px"),
            ("--b-face", "none"),
            ("--b-shadow", "none"),
            ("--b-pad", "0px"),
        ] {
            assert!(
                rule.body.contains(&(off.0.into(), off.1.into())),
                "{around} {off:?}"
            );
        }
    }
    let r = card("root = Page(\"T\", [Crad([Text(\"x\")])])\n");
    assert!(issue(&r, "unknown_component").fix.contains("use Card"));
}

/// The table of "The new pieces" (AL-R230, R231, R233, R234).
#[test]
fn the_new_pieces_stand_where_the_table_says() {
    let pieces = [
        ("Card", r#"Card([Text("x")])"#),
        ("Banner", r#"Banner("x")"#),
        ("Icon", r#"Icon("home")"#),
        ("Avatar", r#"Avatar("Ada")"#),
    ];
    for (name, piece) in pieces {
        for around in [
            "%",
            "Section(\"S\", [%])",
            "Row([%])",
            "Column([%])",
            "Grid([%])",
            "Tabs([Tab(\"A\", [%])])",
            "Card([%])",
            "List(data.rows, %)",
        ] {
            let src = around.replace('%', piece);
            assert_ok(&checked(&src));
            assert!(
                drawn(&src).contains(&format!("data-block=\"{name}\"")),
                "{src}"
            );
        }
        let with = |more: &str| format!("{}, {more})", piece.strip_suffix(')').unwrap());
        assert_ok(&checked(&with("when: data.paused")));
        assert!(!drawn(&with("when: data.paused")).contains("data-block=\"Icon\""));
        assert_ok(&checked(&format!("Grid([{}])", with("span: 2"))));
        refused(&format!("Form(\"go\", [{piece}])"), "not_allowed_here");
        let cell = checked(&format!("Table(data.rows, [Col(\"A\", {piece})])"));
        if ["Icon", "Avatar"].contains(&name) {
            assert_ok(&cell);
        } else {
            assert_code(&cell, "not_allowed_here");
        }
    }
    assert_ok(&card(
        "root = Page(\"T\", [Card([Banner(\"a\")]), Icon(\"home\"), Avatar(\"A\")])\n",
    ));
    // Rows inside rows stay refused, also through a Card.
    refused(
        "List(data.rows, Card([List(data.rows, Text(\"x\"))]))",
        "nested_rows",
    );
}

/// The names of AL-R231. One that is here once stays for ever (BK-R74).
const ICONS: &str =
    "home layout-dashboard inbox list list-todo calendar clock history folder search settings \
    user users building-2 briefcase handshake wallet credit-card banknote receipt \
    chart-column chart-line chart-pie trending-up trending-down target \
    file-text clipboard-list clipboard-check book-open paperclip image \
    package truck shopping-cart store tag map-pin plane wrench \
    mail phone message-square bell send globe link \
    info check circle-check circle-alert triangle-alert star flag lightbulb shield-check lock \
    plus pencil trash-2 copy download upload refresh-cw";

/// AL-R231
#[test]
fn no_icon_name_is_ever_removed() {
    let names: Vec<&str> = ICONS.split_whitespace().collect();
    assert_eq!(names.len(), 64);
    let icons = &catalog().unwrap().icons;
    assert_eq!(icons[..64], names[..]);
    for name in icons {
        assert_ok(&checked(&format!("Icon(\"{name}\")")));
        let body = drawn(&format!("Icon(\"{name}\")"));
        let id = format!("id=\"vam-i-{name}\"");
        let shape = &body[body.find(&id).unwrap_or_else(|| panic!("{name}"))..];
        assert!(shape.contains("<path") || shape.contains("<rect") || shape.contains("<circle"));
    }
}

/// AL-R231: one shape for each icon, inside `main`, and hidden from screen readers.
#[test]
fn each_icon_is_defined_once() {
    let body = drawn(
        r#"Icon("users", tone: "danger", size: "large"), Icon("users"), Card([Text("x")], icon: "users"), Banner("b", icon: "star"), Button("Go", "go", icon: "send"), List(data.rows, Icon("star"))"#,
    );
    for (name, uses) in [("users", 3), ("star", 3), ("send", 1)] {
        assert_eq!(
            count(&body, &format!("<symbol id=\"vam-i-{name}\"")),
            1,
            "{name}"
        );
        assert_eq!(
            count(&body, &format!("href=\"#vam-i-{name}\"")),
            uses,
            "{name}"
        );
    }
    let icons = tag(&body, "vam-b-icons");
    assert!(
        icons.contains("hidden") && icons.contains("aria-hidden=\"true\""),
        "{icons}"
    );
    assert!(body.find("vam-b-icons").unwrap() < body.find("</main>").unwrap());
    assert_eq!(
        count(&body, "class=\"vam-b-icon"),
        count(&body, "aria-hidden=\"true\"")
    );
    let first = tag(&body, "vam-b-icon vam-b-size-large");
    assert!(
        first.contains("data-block=\"Icon\"") && first.contains("data-tone=\"danger\""),
        "{first}"
    );
    assert!(!drawn("Text(\"a\")").contains("<symbol"));
}

/// AL-R232
#[test]
fn a_wrong_icon_name_is_refused_with_the_closest_names() {
    for (name, near) in [
        ("people", "users"),
        ("money", "banknote"),
        ("warning", "triangle-alert"),
        ("user-group", "user"),
        ("calender", "calendar"),
        ("Home", "home"),
        ("trash", "trash-2"),
    ] {
        let r = checked(&format!("Icon(\"{name}\")"));
        assert_code(&r, "bad_token");
        let i = issue(&r, "bad_token");
        assert!(i.fix.contains(&format!("\"{near}\"")), "{name}: {}", i.fix);
        assert_eq!(i.path, "/root/children/0/name");
        assert_code(
            &checked(&format!("Button(\"Go\", \"go\", icon: \"{name}\")")),
            "bad_token",
        );
    }
    // Nothing is close: the answer has all the names.
    let r = checked("Icon(\"zzzz\")");
    assert!(issue(&r, "bad_token").fix.contains("refresh-cw"));
    refused("Icon(Text(\"x\"))", "wrong_type");
    refused("Icon(data.nothere)", "bad_path");
}

/// AL-R232: the data can hold anything when the page opens.
#[test]
fn an_icon_from_live_data_never_stops_a_page() {
    let src = r#"List(data.rows, Row([Icon(item.status), Text(item.note)])), Card([Text("x")], title: "C", icon: data.name), Button("Go", "go", icon: "{data.name}"), Banner("b", icon: data.name)"#;
    let body = drawn(src);
    assert_eq!(count(&body, "<use "), 1, "only `users` exists: {body}");
    assert!(body.contains("Lunch") && body.contains("Taxi") && body.contains(">C</h3>"));
    for value in [
        json!(null),
        json!(7),
        json!(true),
        json!(["a"]),
        json!({"a": 1}),
        json!("\"><script>"),
    ] {
        let data = json!({"name": value, "rows": [{"id": 1, "note": "n", "status": value}]});
        assert!(!drawn_with(src, &data).contains("<use "), "{value}");
        // Without a schema the shape comes from the live data, and that is no reason to stop.
        let opts = CheckOptions::new(Kind::Card);
        let src = page("Icon(data.name), Text(\"x\")");
        let c = check(&src, None, Some(&data), &opts).unwrap_or_else(|f| panic!("{}", f.to_text()));
        assert!(render(&c, &data, &theme(), &Files::default()).is_ok());
    }
}

/// AL-R233
#[test]
fn initials_and_colour_follow_the_name() {
    let avatar = |name: &str| {
        let data = json!({"name": name, "rows": []});
        let body = drawn_with("Avatar(data.name)", &data);
        let start = body.find("vam-b-initials").unwrap();
        let text = &body[start..];
        let text = text[text.find('>').unwrap() + 1..]
            .split('<')
            .next()
            .unwrap();
        (
            text.to_string(),
            tag(&body, "data-block=\"Avatar\"").to_string(),
        )
    };
    for (name, initials) in [
        ("Ada", "A"),
        ("asha rao", "AR"),
        ("Mary Ann van Dijk", "MD"),
        ("  Ben   Okoye ", "BO"),
        ("\u{738b}\u{5c0f}\u{660e}", "\u{738b}"),
        (
            "\u{0438}\u{0432}\u{0430}\u{043d} \u{043f}\u{0435}\u{0442}\u{0440}\u{043e}\u{0432}",
            "\u{0418}\u{041f}",
        ),
        ("(Bob) \"Z\"", "BZ"),
        ("", "\u{2014}"),
        ("   ", "\u{2014}"),
        ("--", "\u{2014}"),
    ] {
        assert_eq!(avatar(name).0, initials, "{name}");
    }
    let series = |name: &str| {
        let (_, tag) = avatar(name);
        (0..6).find(|n| tag.contains(&format!(" vam-b-s{n}\"")))
    };
    assert_eq!(series("Asha Rao"), series(" Asha  Rao "));
    let people = [
        "Asha Rao",
        "Ben Okoye",
        "Chen Li",
        "Dana Fox",
        "Eli Roy",
        "Finn Ode",
        "Gus Hale",
        "Hana Ito",
    ];
    let used: std::collections::HashSet<_> = people.iter().map(|p| series(p)).collect();
    assert!(used.len() >= 3 && !used.contains(&None), "{used:?}");
    assert_eq!(series(""), None, "an empty name is grey");
    // Without a label the name is for screen readers. It stands before the initials, because a table
    // sorts and searches by the text of a cell.
    for name in ["Asha Rao", "\u{1f98a}"] {
        let body = drawn_with("Avatar(data.name)", &json!({"name": name}));
        assert!(
            body.contains(&format!(
                "<span class=\"vam-b-said\">{name}</span><span class=\"vam-b-initials\""
            )),
            "{body}"
        );
    }
    let body = drawn("Avatar(data.name, label: \"Owner {data.name}\")");
    assert!(
        body.contains(">Owner Ada<span class=\"vam-b-initials\"") && !body.contains("vam-b-said"),
        "{body}"
    );
    let none = drawn_with("Avatar(data.name)", &json!({"name": null}));
    assert!(
        none.contains('\u{2014}') && !none.contains("vam-b-s"),
        "{none}"
    );
}

/// AL-R234
#[test]
fn a_banner_has_an_icon_for_its_tone() {
    for (tone, icon) in [
        ("success", "circle-check"),
        ("warning", "triangle-alert"),
        ("danger", "circle-alert"),
        ("info", "info"),
        ("neutral", "info"),
        ("accent", "info"),
        ("muted", "info"),
    ] {
        let body = drawn(&format!("Banner(\"x\", tone: \"{tone}\")"));
        assert!(body.contains(&format!("#vam-i-{icon}\"")), "{tone}: {body}");
        assert!(tag(&body, "data-block=\"Banner\"").contains(&format!("data-tone=\"{tone}\"")));
        let own = drawn(&format!("Banner(\"x\", tone: \"{tone}\", icon: \"plane\")"));
        assert!(own.contains("#vam-i-plane\"") && count(&own, "<symbol") == 1);
    }
    let body = drawn("Banner(\"Now {data.open}\", title: \"Late\")");
    assert!(tag(&body, "data-block=\"Banner\"").contains("data-tone=\"info\""));
    assert!(body.contains("banner-title\">Late</p>") && body.contains("banner-text\">Now 3</p>"));
}

/// AL-R235
#[test]
fn a_cell_takes_an_icon_and_an_avatar() {
    let body = drawn(
        r#"Table(data.rows, [Col("A", Icon(item.status)), Col("B", Avatar(item.note, label: item.note)), Col("C", item.id)])"#,
    );
    assert_eq!(count(&body, "data-block=\"Avatar\""), 2);
    assert_eq!(count(&body, "data-block=\"Icon\""), 1);
    assert!(
        body.contains("<td class=\"vam-b-al-start\"></td>"),
        "an unknown icon leaves its cell: {body}"
    );
    let r = checked("Table(data.rows, [Col(\"A\", Stat(\"a\", 1))])");
    assert!(issue(&r, "not_allowed_here").fix.contains("Avatar"));
}

fn points(body: &str) -> Vec<(f64, f64)> {
    let at = body.find("points=\"").unwrap() + 8;
    let list = body[at..].split('"').next().unwrap();
    list.split(' ')
        .map(|p| p.split_once(',').unwrap())
        .map(|(x, y)| (x.parse().unwrap(), y.parse().unwrap()))
        .collect()
}

const TREND: &str = r#"Stat("A", 1, trend: data.rows, trendBy: "amount")"#;

fn amounts(list: &[Value]) -> Value {
    json!({"rows": list.iter().map(|v| json!({"amount": v})).collect::<Vec<_>>()})
}

/// AL-R240
#[test]
fn a_trend_needs_two_numbers() {
    let svg = |list: &[Value]| drawn_with(TREND, &amounts(list)).contains("vam-b-trend");
    assert!(!svg(&[]) && !svg(&[json!(4)]) && !svg(&[json!(4), json!("x"), json!(null)]));
    assert!(svg(&[json!(4), json!("x"), json!(6)]));
    let body = drawn_with(
        TREND,
        &amounts(&[json!(2), json!(null), json!(6), json!(4)]),
    );
    let p = points(&body);
    assert_eq!(p.len(), 3, "what is no number is left out");
    assert!(
        p[0].1 > p[2].1 && p[2].1 > p[1].1,
        "higher is higher: {p:?}"
    );
    // Its tone is that of the Stat, or the company colour.
    assert!(tag(&body, "vam-b-trend").contains("data-tone=\"accent\""));
    let toned = drawn(&TREND.replace(", trend:", ", tone: \"danger\", trend:"));
    assert!(!tag(&toned, "vam-b-trend").contains("data-tone"));
    for hostile in [vec![json!(1e308), json!(-1e308)], vec![json!(5), json!(5)]] {
        for (x, y) in points(&drawn_with(TREND, &amounts(&hostile))) {
            assert!(
                (0.0..=100.0).contains(&x) && (0.0..=32.0).contains(&y),
                "{x},{y}"
            );
        }
    }
    // One without the other, and in a row template.
    refused("Stat(\"A\", 1, trend: data.rows)", "missing_prop");
    refused("Stat(\"A\", 1, trendBy: \"amount\")", "missing_prop");
    refused(
        "Stat(\"A\", 1, trend: data.rows, trendBy: \"nope\")",
        "bad_path",
    );
    refused(
        "Stat(\"A\", 1, trend: data.rows, trendBy: \"note\")",
        "wrong_type",
    );
    refused(
        "Stat(\"A\", 1, trend: data.open, trendBy: \"note\")",
        "wrong_type",
    );
    assert_eq!(
        error_codes(&checked(&format!("List(data.rows, {TREND})"))),
        ["nested_rows"]
    );
    refused(
        "List(data.rows, Card([Stat(\"A\", 1, trend: item.rows, trendBy: \"amount\")]))",
        "nested_rows",
    );
}

/// AL-R240
#[test]
fn a_trend_shows_the_last_60() {
    // 100 numbers that rise, with a gap after each: the last 60 numbers, and not the last 60 rows.
    let list: Vec<Value> = (0..200)
        .map(|i| if i % 2 == 0 { json!(i) } else { json!(null) })
        .collect();
    let p = points(&drawn_with(TREND, &amounts(&list)));
    assert_eq!(p.len(), 60);
    assert_eq!((p[0].0, p[59].0), (0.0, 100.0));
    let flat_start = points(&drawn_with(
        TREND,
        &amounts(&[json!(9000), json!(1), json!(2)]),
    ));
    assert_eq!(flat_start.len(), 3);
    let mut early = vec![json!(9000)];
    early.extend((0..60).map(|i| json!(i)));
    let p = points(&drawn_with(TREND, &amounts(&early)));
    assert!(
        p[0].1 > p[59].1,
        "the first one is left out and changes nothing: {p:?}"
    );
}

/// AL-R241
#[test]
fn a_quiet_button_is_neutral_or_red() {
    let button = |more: &str| drawn(&format!("Button(\"Go\", \"go\", quiet: true{more})"));
    for (more, tone) in [
        ("", "neutral"),
        (", tone: \"neutral\"", "neutral"),
        (", tone: \"accent\"", "neutral"),
        (", tone: \"danger\"", "danger"),
    ] {
        let body = button(more);
        let tag = tag(&body, "vam-b-btn");
        assert!(
            tag.contains("class=\"vam-b-btn vam-b-quiet\"")
                && tag.contains(&format!("data-tone=\"{tone}\"")),
            "{tag}"
        );
    }
    // The question itself is not quiet: its button says what it does.
    let body = button(", confirm: \"Sure?\"");
    assert_eq!(count(&body, "vam-b-quiet"), 1);
    assert!(tag(&body, "vam-b-quiet").contains("popovertarget"));
    assert!(
        tag(&body, "type=\"submit\"").contains("data-tone=\"accent\""),
        "{body}"
    );
    let body = drawn("Button(\"Go\", \"go\", icon: \"send\"), Button(\"Ask\", \"go\", icon: \"send\", confirm: \"Sure?\")");
    assert!(!body.contains("vam-b-quiet"));
    assert_eq!(
        count(
            &body,
            "aria-hidden=\"true\"><use href=\"#vam-i-send\"></use></svg>Go</button>"
        ),
        1,
        "{body}"
    );
    assert_eq!(count(&body, "#vam-i-send"), 2);
}

/// AL-R242
#[test]
fn a_count_of_nothing_shows_nothing() {
    let shown = |value: Value| {
        let body = drawn_with(
            "Tabs([Tab(\"A\", [Text(\"x\")], count: data.open), Tab(\"B\", [Text(\"y\")])])",
            &json!({"open": value}),
        );
        assert!(body.contains("for=\"vam-t1-1\">A") && body.contains("id=\"vam-t1-1\""));
        let at = body.find("vam-b-count\">")? + 13;
        Some(body[at..].split('<').next().unwrap().to_string())
    };
    for nothing in [
        json!(null),
        json!(0),
        json!(-2),
        json!(""),
        json!("0"),
        json!("many"),
        json!([]),
    ] {
        assert_eq!(shown(nothing.clone()), None, "{nothing}");
    }
    for (value, text) in [
        (json!(1), "1"),
        (json!(99), "99"),
        (json!(100), "99+"),
        (json!(12000), "99+"),
        (json!("7"), "7"),
    ] {
        assert_eq!(shown(value).as_deref(), Some(text));
    }
    refused(
        "Tabs([Tab(\"A\", [Text(\"x\")], count: data.name)])",
        "wrong_type",
    );
}

/// AL-R243
#[test]
fn a_list_has_columns() {
    let list = |more: &str| {
        let body = drawn(&format!("List(data.rows, Text(item.note){more})"));
        tag(&body, "data-block=\"List\"").to_string()
    };
    for n in 2..=4 {
        let tag = list(&format!(", cols: {n}"));
        assert!(
            tag.contains(&format!("vam-b-lgrid vam-b-cols-{n}")),
            "{tag}"
        );
    }
    for one in ["", ", cols: 1"] {
        assert!(!list(one).contains("cols"), "one column is a plain list");
    }
    // By the width of the app, not of the page inside its margins.
    let css = super::render::ok(
        "root = Page(\"T\", [List(data.rows, Text(item.note), cols: 2)])\n",
        &data(),
    )
    .css;
    assert!(
        css.contains("@media (width<=519.98px){.vam-b-list.vam-b-lgrid{"),
        "{css}"
    );
    refused("List(data.rows, Text(\"x\"), cols: 5)", "out_of_range");
    refused("List(data.rows, Text(\"x\"), cols: 0)", "out_of_range");
}

/// AL-R243
#[test]
fn only_the_first_empty_list_has_a_drawing() {
    let empty = json!({"open": 3, "rows": [], "cats": []});
    let l = "List(data.rows, Text(\"x\"), empty: \"No rows\")";
    let t = "Table(data.cats, [Col(\"A\", item.label)])";
    let body = drawn_with(&format!("Section(\"S\", [{t}]), {l}, {t}"), &empty);
    assert_eq!(count(&body, "vam-b-empty"), 3);
    assert_eq!(count(&body, "<svg"), 1);
    let first = &body[body.find("vam-b-empty").unwrap()..];
    assert!(
        first.starts_with("vam-b-empty\" data-block=\"Table\"><svg"),
        "{body}"
    );
    assert!(first.contains("</svg>Nothing yet</p>") && body.contains(">No rows</p>"));
    // The first one that is drawn: a hidden one does not count, one with rows does.
    let body = drawn_with(
        &format!("{}, {l}", t.replace("])", "], when: data.open > 5)")),
        &empty,
    );
    assert!(body.contains("</svg>No rows</p>"), "{body}");
    let some = json!({"rows": [], "cats": [{"label": "x"}]});
    assert!(!drawn_with(&format!("{t}, {l}"), &some).contains("<svg"));
    // A chart is no list, and without data it stays as it was.
    let body = drawn_with(
        &format!("BarChart(data.rows, \"note\", \"amount\"), {l}"),
        &empty,
    );
    assert!(
        body.contains("<p class=\"vam-b-empty\" data-block=\"BarChart\">\u{2014}</p>"),
        "{body}"
    );
    assert_eq!(count(&body, "<svg"), 1);
}

/// AL-R244
#[test]
fn fixed_parts_keep_their_width() {
    let row = |parts: &str| drawn(&format!("Row([{parts}])"));
    let fixed = [
        "Button(\"Go\", \"go\")",
        "Link(\"L\", \"https://example.com\")",
        "Badge(\"b\")",
        "Icon(\"home\")",
        "Avatar(\"Ada\")",
        "Row([Badge(\"a\"), Badge(\"b\")])",
    ];
    for part in fixed {
        let body = row(&format!("Text(\"t\"), {part}"));
        let own = 1 + count(part, "Badge(\"") * usize::from(part.starts_with("Row"));
        assert_eq!(count(&body, "vam-b-fix"), own, "{part}: {body}");
        assert!(!tag(&body, "data-block=\"Text\"").contains("vam-b-fix"));
        let outer = tag(&body, "data-block=\"Row\"");
        assert!(!outer.contains("vam-b-inline"), "{outer}");
        // Beside an icon or an avatar, the text stays on the line at every width.
        let beside = part.starts_with("Icon") || part.starts_with("Avatar");
        assert_eq!(outer.contains("vam-b-beside"), beside, "{outer}");
        assert!(
            tag(&row(part), "data-block=\"Row\"").contains("vam-b-inline"),
            "{part}"
        );
    }
    let all = row(&fixed.join(", "));
    assert!(tag(&all, "data-block=\"Row\"").contains("vam-b-inline"));
    assert_eq!(count(&all, "vam-b-fix"), fixed.len() + 2, "{all}");
    for part in [
        "Stat(\"a\", 1)",
        "Card([Badge(\"b\")])",
        "Row([Badge(\"b\"), Text(\"t\")])",
        "Column([Icon(\"home\")])",
    ] {
        let body = row(&format!("{part}, Text(\"t\")"));
        let own = &body[body.find("data-block=\"Row\"").unwrap() + 16..];
        assert!(
            !own.split('>').nth(1).unwrap().contains("vam-b-fix"),
            "{part}: {body}"
        );
    }
    // What a condition hides does not count.
    let body = row("Row([Badge(\"b\"), Text(\"t\", when: data.paused)]), Text(\"u\")");
    assert_eq!(count(&body, "vam-b-fix"), 2, "{body}");
}

/// AL-R245
#[test]
fn a_grid_with_a_wide_part_is_marked() {
    let grid = |parts: &str| {
        let body = drawn(&format!("Grid([{parts}], cols: 3)"));
        tag(&body, "data-block=\"Grid\"").contains("vam-b-wide")
    };
    for n in 2..=4 {
        assert!(grid(&format!("Text(\"a\", span: {n}), Text(\"b\")")));
    }
    for narrow in [
        "Text(\"a\", span: 1), Text(\"b\")",
        "Stat(\"a\", 1, span: 2), Text(\"b\")",
        "Text(\"a\", span: 2, when: data.paused), Text(\"b\")",
    ] {
        assert!(!grid(narrow), "{narrow}");
    }
    // The rule measures the frame, as the menu does, and not the page inside its margins.
    let one_column: Vec<_> = crate::blocks::style::flat(crate::blocks::HOST_CSS)
        .into_iter()
        .filter(|r| r.selector.contains(".vam-b-wide"))
        .collect();
    assert_eq!(one_column.len(), 2);
    for rule in one_column {
        assert_eq!(rule.head, "@media (max-width: 759.98px)");
    }
}

/// AL-R246
#[test]
fn actions_are_at_most_three_buttons_or_links() {
    let b = "Button(\"Go\", \"go\")";
    let l = "Link(\"L\", \"https://example.com\")";
    for (open, close) in [
        ("Section(\"S\", [Text(\"x\")], actions: [", "])"),
        ("Card([Text(\"x\")], title: \"C\", actions: [", "])"),
    ] {
        let with = |list: &str| format!("{open}{list}{close}");
        for good in [b.to_string(), format!("{b}, {l}"), format!("{b}, {b}, {l}")] {
            let body = drawn(&with(&good));
            let top = &body[body.find("vam-b-top").unwrap()..];
            assert!(
                top.contains("</div><") && top.contains("</h2><div class=\"vam-b-acts\">")
                    || top.contains("</h3><div class=\"vam-b-acts\">"),
                "{body}"
            );
        }
        refused(&with(&format!("{b}, {b}, {b}, {l}")), "too_many");
        refused(&with(""), "wrong_type");
        refused(&with("Text(\"x\")"), "not_allowed_here");
        refused(&with(&format!("Row([{b}])")), "not_allowed_here");
    }
    let page = |list: &str| {
        format!("root = Page(\"T\", [Text(\"x\")], subtitle: \"s\", actions: [{list}])\n")
    };
    let m = manifest();
    let body = go_with(
        &page(b),
        &data(),
        &theme(),
        &Files::default(),
        Kind::App,
        Some(&m),
    )
    .unwrap()
    .body;
    assert!(body.contains("<header class=\"vam-b-head\"><div class=\"vam-b-top\"><h1 class=\"vam-b-title\">T</h1><div class=\"vam-b-acts\"><form"), "{body}");
    assert_code(&app(&page(&[b; 4].join(", ")), &m), "too_many");
    assert_code(&app(&page(""), &m), "wrong_type");
    // One that is hidden leaves its place, and with none left the title stands alone.
    assert!(!drawn(
        "Section(\"S\", [Text(\"x\")], actions: [Button(\"Go\", \"go\", when: data.paused)])"
    )
    .contains("vam-b-top"));
    assert!(!drawn("Section(\"S\", [Text(\"x\")])").contains("vam-b-top"));
    // In a row, the actions of a Card read the row.
    let body = drawn("List(data.rows, Card([Text(\"x\")], title: item.note, actions: [Button(\"Go\", \"act\", values: {id: item.id})]))");
    assert!(
        body.contains("name=\"id\" value=\"1\"") && body.contains("name=\"id\" value=\"2\""),
        "{body}"
    );
}

/// AL-R246
#[test]
fn actions_need_a_title_that_does_not_fold() {
    let a = "actions: [Button(\"Go\", \"go\")]";
    refused(&format!("Card([Text(\"x\")], {a})"), "missing_prop");
    refused(
        &format!("Section(\"S\", [Text(\"x\")], collapsed: true, {a})"),
        "not_allowed_here",
    );
    assert_ok(&checked(&format!(
        "Section(\"S\", [Text(\"x\")], collapsed: false, {a})"
    )));
    let named = format!(
        "root = Page(\"T\", [Section(\"S\", [Text(\"x\")], collapsed: fold, {a})])\nfold = true\n"
    );
    assert_code(&app(&named, &manifest()), "not_allowed_here");
}

/// What brings an option brings its style, and a page without it does not (AL-R100, R204).
#[test]
fn an_option_brings_its_own_style() {
    let css = |body: &str| {
        let files = Files::default();
        go_with(
            &page(body),
            &data(),
            &theme(),
            &files,
            Kind::App,
            Some(&manifest()),
        )
        .unwrap()
        .css
    };
    for (plain, with, class) in [
        ("Stat(\"a\", 1)", TREND, "trend"),
        (
            "Button(\"Go\", \"go\")",
            "Button(\"Go\", \"go\", icon: \"send\")",
            "icon",
        ),
        (
            "Button(\"Go\", \"go\")",
            "Button(\"Go\", \"go\", quiet: false)",
            "quiet",
        ),
        (
            "Tabs([Tab(\"A\", [Text(\"x\")])])",
            "Tabs([Tab(\"A\", [Text(\"x\")], count: 0)])",
            "count",
        ),
        (
            "List(data.rows, Text(\"x\"))",
            "List(data.rows, Text(\"x\"), cols: 2)",
            "lgrid",
        ),
        (
            "Section(\"S\", [Text(\"x\")])",
            "Section(\"S\", [Text(\"x\")], actions: [Link(\"L\", \"https://a.example\")])",
            "top",
        ),
    ] {
        let class = format!(".vam-b-{class}");
        assert!(css(with).contains(&class), "{with}");
        let screen = css(plain);
        assert!(
            !screen
                .split("@media print")
                .next()
                .unwrap()
                .contains(&class),
            "{plain}"
        );
    }
}
