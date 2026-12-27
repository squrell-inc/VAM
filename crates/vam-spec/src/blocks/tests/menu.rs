//! The menu of an app: `Nav` and `Screen` (AL-R210, R211, R214, R215, R220, R222, R223, R242, R243,
//! R246).

use super::render::{go_with, theme, Files};
use super::*;
use crate::blocks::style::{flat, FlatRule};
use crate::blocks::HOST_CSS;

fn manifest() -> Value {
    json!({"format": "blocks/1", "schema": schema(), "actions": {"go": {"input": {}}}})
}

fn page(body: &str) -> String {
    format!("root = Page(\"T\", [{body}])\n")
}

fn checked(src: &str) -> Res {
    app(src, &manifest())
}

fn drawn_with(src: &str, data: &Value) -> String {
    let m = manifest();
    go_with(src, data, &theme(), &Files::default(), Kind::App, Some(&m))
        .unwrap_or_else(|i| panic!("{src}: {i:?}"))
        .body
}

fn drawn(src: &str) -> String {
    drawn_with(src, &json!({"open": 3, "rows": [], "cats": []}))
}

/// A menu of `n` screens, named A, B and so on.
fn menu(n: u8) -> String {
    let screens: Vec<String> = (0..n)
        .map(|i| format!("Screen(\"{0}\", [Text(\"in {0}\")])", (b'A' + i) as char))
        .collect();
    format!("Nav([{}])", screens.join(", "))
}

fn count(hay: &str, needle: &str) -> usize {
    hay.matches(needle).count()
}

/// Every start tag that holds `needle`.
fn tags<'a>(html: &'a str, needle: &str) -> Vec<&'a str> {
    html.split('<')
        .filter_map(|part| part.split_once('>').map(|(tag, _)| tag))
        .filter(|tag| tag.contains(needle))
        .collect()
}

#[track_caller]
fn refused_at(r: &Res, code: &str, path: &str) {
    assert_code(r, code);
    let i = issue(r, code);
    assert_eq!(i.path, path, "{i:?}");
    assert!(!i.fix.is_empty(), "{i:?}");
}

/// AL-R210
#[test]
fn a_nav_stands_alone_and_only_in_an_app() {
    let two = menu(2);
    assert_ok(&checked(&page(&two)));
    assert_ok(&checked(&format!("root = Page(\"T\", [n])\nn = {two}\n")));

    let r = card(&page(&two));
    refused_at(&r, "not_allowed_here", "/root/children/0");
    assert!(issue(&r, "not_allowed_here").message.contains("card"));

    // Something beside it, before or after it, or a second menu.
    for (beside, at) in [
        (format!("{two}, Text(\"x\")"), 1),
        (format!("Text(\"x\"), {two}"), 0),
        (format!("{two}, {two}"), 1),
        (format!("{two}, Text(\"x\", when: data.paused)"), 1),
    ] {
        let r = checked(&page(&beside));
        refused_at(&r, "not_allowed_here", &format!("/root/children/{at}"));
        assert_eq!(error_codes(&r).len(), 1, "{beside}");
    }
    // Anywhere else.
    for (around, at) in [
        ("Section(\"S\", [%])", "/children/0"),
        ("Row([%])", "/children/0"),
        ("Column([%])", "/children/0"),
        ("Grid([%])", "/children/0"),
        ("Card([%])", "/children/0"),
        ("Tabs([Tab(\"A\", [%])])", "/tabs/0/children/0"),
        (
            "Nav([Screen(\"A\", [%]), Screen(\"B\", [Text(\"x\")])])",
            "/screens/0/children/0",
        ),
        ("List(data.rows, %)", "/template"),
    ] {
        let r = checked(&page(&around.replace('%', &two)));
        refused_at(&r, "not_allowed_here", &format!("/root/children/0{at}"));
    }
    let cell = format!("Table(data.rows, [Col(\"A\", {two})])");
    assert_code(&checked(&page(&cell)), "not_allowed_here");
    let button = "root = Page(\"T\", [Text(\"x\")], actions: [Nav([Screen(\"A\", [Text(\"x\")]), Screen(\"B\", [Text(\"x\")])])])\n";
    assert_code(&checked(button), "not_allowed_here");

    // A Screen stands only in a Nav, and a Nav holds only Screens.
    refused_at(
        &checked(&page("Screen(\"A\", [Text(\"x\")])")),
        "not_allowed_here",
        "/root/children/0",
    );
    refused_at(
        &checked(&page("Nav([Screen(\"A\", [Text(\"x\")]), Text(\"x\")])")),
        "not_allowed_here",
        "/root/children/0/screens/1",
    );
    // Neither takes `when` or `span`.
    for option in ["when: data.paused", "span: 2"] {
        let nav = two.replace("])])", &format!("])], {option})"));
        assert_code(&checked(&page(&nav)), "unknown_prop");
        let screen = two.replace("[Text(\"in A\")]", &format!("[Text(\"in A\")], {option}"));
        assert_code(&checked(&page(&screen)), "unknown_prop");
    }
}

/// AL-R210
#[test]
fn a_nav_has_two_to_eight_screens() {
    for n in 2..=8 {
        let src = page(&menu(n));
        assert_ok(&checked(&src));
        assert_eq!(count(&drawn(&src), "data-vam-screen="), usize::from(n));
    }
    refused_at(
        &checked(&page(&menu(1))),
        "wrong_type",
        "/root/children/0/screens",
    );
    refused_at(
        &checked(&page("Nav([])")),
        "wrong_type",
        "/root/children/0/screens",
    );
    refused_at(
        &checked(&page(&menu(9))),
        "too_many",
        "/root/children/0/screens",
    );
}

/// AL-R211
#[test]
fn only_the_first_screen_shows_as_drawn() {
    let body = drawn(
        "root = Page(\"Studio\", [Nav([a, Screen(\"Team\", [Text(\"y\")]), Screen(\"Money & <more>\", [Text(\"z\")], icon: \"wallet\")])], subtitle: \"s\")\na = Screen(\"Home\", [Text(\"x\")], icon: \"home\")\n",
    );
    let screens = tags(&body, "data-vam-screen=");
    assert_eq!(screens.len(), 3, "{body}");
    for (i, screen) in screens.iter().enumerate() {
        assert!(screen.starts_with("section "), "{screen}");
        assert!(
            screen.contains(&format!("data-vam-screen=\"s{}\"", i + 1)),
            "{screen}"
        );
        assert_eq!(screen.contains(" hidden"), i > 0, "{screen}");
    }
    let items = tags(&body, "data-vam-go=");
    assert_eq!(items.len(), 3, "{body}");
    for (i, item) in items.iter().enumerate() {
        assert!(item.starts_with("button type=\"button\""), "{item}");
        assert!(
            item.contains(&format!("data-vam-go=\"s{}\"", i + 1)),
            "{item}"
        );
        assert_eq!(item.contains("aria-current=\"page\""), i == 0, "{item}");
        assert!(item.contains("data-tone=\"neutral\""), "{item}");
    }
    // The name is the heading of the screen, the word of the item and its tip.
    for name in ["Home", "Team", "Money &amp; &lt;more&gt;"] {
        assert_eq!(
            count(
                &body,
                &format!("<h2 class=\"vam-b-screen-title\">{name}</h2>")
            ),
            1,
            "{body}"
        );
        assert_eq!(
            count(
                &body,
                &format!("<span class=\"vam-b-navname\">{name}</span>")
            ),
            1
        );
        assert_eq!(count(&body, &format!(" title=\"{name}\"")), 1);
    }
    // The page's title stands before the menu, and the menu before the screens.
    let at = |s: &str| body.find(s).unwrap_or_else(|| panic!("{s}: {body}"));
    assert!(at("Studio</h1>") < at("<nav ") && at("<nav ") < at("data-vam-screen"));
}

/// AL-R215: a letter in place of an icon, also when live data names one that doesn't exist.
#[test]
fn a_screen_without_an_icon_has_its_letter() {
    let src = |icon: &str| {
        page(&format!(
            "Nav([Screen(\"team\", [Text(\"x\")]{icon}), Screen(\"B\", [Text(\"y\")], icon: \"home\")])"
        ))
    };
    for icon in ["", ", icon: data.name"] {
        let body = drawn_with(&src(icon), &json!({"name": "no-such-icon"}));
        assert_eq!(count(&body, "vam-b-letter"), 1);
        assert!(
            body.contains("<span class=\"vam-b-letter\" aria-hidden=\"true\">T</span>"),
            "{body}"
        );
    }
    let body = drawn_with(&src(", icon: data.name"), &json!({"name": "users"}));
    assert!(!body.contains("vam-b-letter") && body.contains("#vam-i-users"));
}

/// AL-R214: "More" and its list stand there from the sixth screen on. A phone shows them.
#[test]
fn more_holds_the_screens_from_the_fifth_on() {
    let five = drawn(&page(&menu(5)));
    assert!(
        !five.contains("vam-more") && !five.contains("navmore"),
        "{five}"
    );
    let body = drawn(&page(&menu(7)));
    let (bar, list) = body.split_once("id=\"vam-more\"").unwrap();
    assert_eq!(count(bar, "data-vam-go="), 7);
    let list = &list[..list.find("</nav>").unwrap()];
    for n in 1..=7 {
        assert_eq!(
            list.contains(&format!("data-vam-go=\"s{n}\"")),
            n > 4,
            "{list}"
        );
    }
    let more = tags(&body, "vam-b-navmore");
    assert!(more[0].contains("popovertarget=\"vam-more\"") && !more[0].contains("data-vam-go"));
    assert_eq!(count(&body, "<symbol id=\"vam-i-ellipsis\""), 1, "{body}");
    // It is no icon that a program can ask for.
    let r = checked(&page("Icon(\"ellipsis\")"));
    assert_code(&r, "bad_token");
}

/// AL-R242, AL-R246: a count in the menu, and the buttons of a screen beside its name.
#[test]
fn a_screen_has_a_count_and_actions() {
    let src = |value: &str| {
        page(&format!(
            "Nav([Screen(\"A\", [Text(\"x\")], actions: [Button(\"Go\", \"go\")]), Screen(\"B\", [Text(\"y\")], count: {value})])"
        ))
    };
    let body = drawn(&src("data.open"));
    assert!(
        body.contains("B</span> <span class=\"vam-b-count\">3</span></button>"),
        "{body}"
    );
    assert!(
        body.contains("<h2 class=\"vam-b-screen-title\">A</h2><div class=\"vam-b-acts\"><form"),
        "{body}"
    );
    assert!(drawn(&src("120")).contains(">99+</span>"));
    assert!(!drawn(&src("0")).contains("vam-b-count"));
}

/// AL-R243: each screen has its own first list.
#[test]
fn each_screen_has_its_own_first_empty_list() {
    let l = "List(data.rows, Text(\"x\"))";
    let body = drawn(&page(&format!(
        "Nav([Screen(\"A\", [{l}, {l}]), Screen(\"B\", [Text(\"x\")]), Screen(\"C\", [{l}])])"
    )));
    assert_eq!(count(&body, "class=\"vam-b-empty\""), 3);
    assert_eq!(count(&body, "<svg"), 2, "{body}");
}

/// AL-R214, R220, R223: a widget and paper have no menu. Its look asks for the name `vam-app`,
/// which only an app on a screen has.
#[test]
fn the_menu_is_only_for_an_app_on_a_screen() {
    let rules = flat(HOST_CSS);
    let named: Vec<&FlatRule> = rules
        .iter()
        .filter(|r| r.body.iter().any(|(n, _)| n == "container-name"))
        .collect();
    assert_eq!(named.len(), 1);
    assert_eq!(named[0].head, "@media screen");
    assert!(named[0].selector.contains(":root:not([data-vam-widget])"));
    let shows =
        |r: &&FlatRule| r.selector == ".vam-b-nav" && r.body.iter().any(|(n, _)| n == "display");
    let nav: Vec<&FlatRule> = rules.iter().filter(shows).collect();
    assert_eq!(nav.len(), 2);
    assert!(nav[0].head.is_empty() && nav[0].body == [("display".into(), "none".into())]);
    assert!(nav[1].head.starts_with("@container vam-app"));
    let has = |selector: &str, property: &str, value: &str| {
        let rule = rules
            .iter()
            .find(|r| r.selector == selector && r.body.contains(&(property.into(), value.into())));
        rule.unwrap_or_else(|| panic!("{selector} {property}: {value}"));
    };
    has(
        ":root[data-vam-widget] .vam-b-screen-head",
        "display",
        "none",
    );
    has(".vam-b-screen + .vam-b-screen", "break-before", "page");
}
