use super::*;

fn refused(fragment: &str) -> Vec<PageIssue> {
    match clean_part(fragment) {
        Ok(page) => panic!("not refused: {fragment} -> {}", page.body),
        Err(issues) => issues,
    }
}

fn body(fragment: &str) -> String {
    match clean_part(fragment) {
        Ok(page) => page.body,
        Err(issues) => panic!("refused: {fragment} -> {issues:?}"),
    }
}

#[test]
fn every_thing_of_the_list_is_refused() {
    let all = [
        // Elements.
        "<style>p{}</style>",
        "<link rel=\"stylesheet\" href=\"a.css\">",
        "<script>1</script>",
        "<svg><script>1</script></svg>",
        "<title>x</title>",
        "<svg><rect><animate attributeName=\"x\"/></rect></svg>",
        "<svg><animateTransform/></svg>",
        "<svg><animateMotion/></svg>",
        "<svg><set/></svg>",
        "<dialog open>Are you sure?</dialog>",
        // Pop-ups.
        "<div popover>x</div>",
        "<button popovertarget=\"a\">x</button>",
        "<button popovertargetaction=\"show\">x</button>",
        "<div role=\"dialog\">x</div>",
        "<div role=\"ALERTDIALOG\">x</div>",
        "<div role=\"none dialog\">x</div>",
        "<div role=\"&#100;ialog\">x</div>",
        // Names that reach outside.
        "<div id=\"a\">x</div>",
        "<label for=\"a\">x</label>",
        "<svg id=\"a\"></svg>",
        "<div aria-owns=\"vam-c1\">x</div>",
        "<div aria-controls=\"a\">x</div>",
        "<div aria-describedby=\"a\">x</div>",
        "<div ARIA-LabelledBy=\"a\">x</div>",
        "<div aria-details=\"a\">x</div>",
        "<div aria-errormessage=\"a\">x</div>",
        "<div aria-flowto=\"a\">x</div>",
        "<div aria-activedescendant=\"a\">x</div>",
        "<svg aria-labelledby=\"a\"></svg>",
        "<div aria-modal=\"true\">x</div>",
        // A line for the answer outside a form that sends.
        "<p data-vam-message>x</p>",
        "<form><p data-vam-message></p></form>",
        "<form data-vam-action=\"add\" data-vam-message></form>",
        "<button data-vam-action=\"add\" data-vam-message>x</button>",
        "<form data-vam-action=\"add\"></form><p data-vam-message></p>",
        // Addresses.
        "<a href=\"https://example.com\">x</a>",
        "<a href=\"mailto:a@example.com\">x</a>",
        "<a href=\"#top\">x</a>",
        "<a data-vam-href=\"https://example.com\">x</a>",
        "<svg><use href=\"#a\"/></svg>",
        "<svg><use xlink:href=\"#a\"/></svg>",
        "<svg><rect clip-path=\"url(#a)\"/></svg>",
        // Pictures.
        "<img src=\"data:image/png;base64,iVBORw0KGgo=\" alt=\"\">",
        "<image src=\"a.png\">",
        "<picture></picture>",
        "<svg><feImage/></svg>",
        "<input type=\"IMAGE\" aria-label=\"x\">",
        // Attributes.
        "<svg pointer-events=\"all\"></svg>",
        "<svg><text font-size=\"99\">x</text></svg>",
        "<svg><text font-family=\"serif\">x</text></svg>",
        "<svg overflow=\"visible\"></svg>",
        "<svg><rect filter=\"drop-shadow(0 0 1px red)\"/></svg>",
        "<svg><rect mask=\"none\"/></svg>",
        // Colours.
        "<svg><rect fill=\"red\"/></svg>",
        "<svg><rect stroke=\"#fff\"/></svg>",
        "<svg color=\"blue\"></svg>",
        "<svg><stop stop-color=\"red\"/></svg>",
        "<svg><feFlood flood-color=\"red\"/></svg>",
        "<svg><feDiffuseLighting lighting-color=\"red\"/></svg>",
        "<svg><rect fill=\"var(--vam-brand)\"/></svg>",
        // Style.
        "<div style=\"color: red\">x</div>",
        "<div style=\"background: red\">x</div>",
        "<div style=\"position: fixed\">x</div>",
        "<div style=\"z-index: 9\">x</div>",
        "<div style=\"opacity: 0\">x</div>",
        "<div style=\"visibility: hidden\">x</div>",
        "<div style=\"transform: scale(9)\">x</div>",
        "<div style=\"pointer-events: none\">x</div>",
        "<div style=\"font-size: 40px\">x</div>",
        "<div style=\"--a: 1\">x</div>",
        "<div style=\"c\\6F lor: red\">x</div>",
        "<div style=\"width: 1px; COLOR: red\">x</div>",
        "<div style=\"width: url(data:image/png;base64,iVBORw0KGgo=)\">x</div>",
        "<svg><rect style=\"fill: red\"/></svg>",
        // Marks of VAM.
        "<div data-vam-go=\"a\">x</div>",
        "<div data-vam-screen=\"a\">x</div>",
        "<div data-vam-toggle=\"a\">x</div>",
        "<div data-vam-open=\"a\">x</div>",
        "<div data-vam-close>x</div>",
        "<div data-vam-ask=\"a\">x</div>",
        "<img data-vam-logo alt=\"\">",
        "<div DATA-VAM-HREF=\"mailto:a@example.com\">x</div>",
        // Classes.
        "<div class=\"vam-b-confirm\">x</div>",
        "<div class=\"a VAM-b-btn\">x</div>",
        "<div class=\"at-a\">x</div>",
        "<div class=\"fx-shake\">x</div>",
        "<div class=\"&#118;am-b-confirm\">x</div>",
        "<svg class=\"vam-b-card\"></svg>",
        // Attributes of the wrapper's own elements.
        "<body class=\"vam-print\">x",
        "<html data-vam-widget>x",
    ];
    for fragment in all {
        assert!(!refused(fragment).is_empty(), "{fragment}");
    }
}

#[test]
fn an_svg_a_form_and_a_layout_are_kept() {
    let svg = "<svg viewBox=\"0 0 10 10\" role=\"img\" aria-label=\"Bars\"><title>Bars</title><rect x=\"1\" width=\"2\" height=\"3\" fill=\"currentColor\" fill-opacity=\"0.5\" stroke=\"none\"></rect></svg>";
    assert_eq!(body(svg), svg);
    let form = "<form data-vam-action=\"add\"><label>What <input type=\"text\" name=\"title\"></label><button type=\"submit\">Add</button><p data-vam-message=\"\"></p></form>";
    let page = clean_part(form).unwrap();
    assert_eq!(page.body, form);
    assert_eq!(page.actions, ["add"]);
    let layout = body("<div class=\"bar stage-lead fx-rise\" data-n=\"1\" style=\"display: grid; grid-template-columns: repeat(2, 1fr); gap: var(--gap, 8px); width: 50%; margin: 0 auto; padding-inline: 2px; flex: 1 0 auto\">x</div>");
    assert!(layout.contains("grid-template-columns"), "{layout}");
}

#[test]
fn an_element_left_open_ends_with_the_fragment() {
    assert_eq!(body("<div><b>open"), "<div><b>open</b></div>");
    assert_eq!(body("</div></body></html>after"), "after");
    assert_eq!(body("<!-- never closed"), "");
}

#[test]
fn a_part_is_refused_at_its_line_and_other_pages_keep_their_rules() {
    let issues = refused("<p>\n<b id=\"a\">x</b>\n</p>");
    assert_eq!(issues[0].line, 2);
    assert_eq!(issues[0].file, "part.html");
    let page = "<!doctype html><title>t</title><div id=\"a\" style=\"color: red\">x</div>";
    let files = Fragment(page.as_bytes().to_vec());
    assert!(crate::clean(ENTRY, &files, &CleanOptions::default()).is_ok());
}

#[test]
fn the_names_of_vam_and_the_ready_effects() {
    assert!(part_class_allowed("fx-lift"));
    assert!(part_class_allowed("attic"));
    assert!(!part_class_allowed("Fx-lift"));
    assert!(!part_class_allowed("at-x"));
}

fn sends(action: &str) -> Sends {
    let asked = action == "remove";
    Sends {
        class: None,
        message: "<p data-vam-message></p>".to_string(),
        question: asked.then(|| {
            "<div class=\"vam-b-confirm\" popover id=\"c\"><button type=\"submit\">Yes</button></div>"
                .to_string()
        }),
    }
}

fn sent(fragment: &str) -> String {
    send_part(fragment, &mut sends).unwrap_or_else(|e| panic!("{fragment} -> {e:?}"))
}

fn not_sent(fragment: &str) -> String {
    match send_part(fragment, &mut sends) {
        Ok(out) => panic!("no fault: {fragment} -> {out}"),
        Err(issues) => issues[0].message.clone(),
    }
}

/// FA-R320: the question stands in every form of an action that asks, however it is written.
#[test]
fn a_form_that_asks_holds_the_question() {
    let out = sent("<form data-vam-action=\"remove\"><input type=\"hidden\" name=\"id\" value=\"1\"><button>A</button><input type=\"submit\" value=\"B\"></form>");
    assert_eq!(out.matches("vam-b-confirm").count(), 1, "{out}");
    assert!(out.ends_with("</div></form>"), "{out}");
    // A form that asks does not name its action as one that sends by itself does
    assert!(
        out.starts_with("<form data-vam-asks=\"remove\">") && !out.contains("data-vam-action"),
        "{out}"
    );
    assert!(
        out.contains("<p data-vam-message=\"\"></p>") || out.contains("<p data-vam-message></p>")
    );
    let out = sent("<form data-vam-action=\"add\"><p data-vam-message></p><input name=\"t\" aria-label=\"t\"></form>");
    assert!(!out.contains("vam-b-confirm"), "{out}");
    assert_eq!(out.matches("data-vam-message").count(), 1, "{out}");
}

/// A button that asks is never left to send by itself.
#[test]
fn a_button_that_asks_gets_a_form() {
    let out = sent("<div><button name=\"id\" value=\"a&amp;&quot;\" type=\"button\" data-vam-action=\"remove\">Gone</button></div>");
    assert!(out.starts_with("<div><form class=\"vam-b-bform\" data-vam-asks=\"remove\"><input type=\"hidden\" name=\"id\" value=\"a&amp;&quot;\"><button type=\"submit\">Gone</button>"), "{out}");
    assert!(!out.contains("button data-vam-action"), "{out}");
    assert!(out.ends_with("</div></form></div>"), "{out}");
    let free = sent("<p><button data-vam-action=\"add\">Add</button></p>");
    assert_eq!(free, "<p><button data-vam-action=\"add\">Add</button></p>");
}

#[test]
fn what_could_send_without_the_question_is_refused() {
    for (fragment, word) in [
        (
            "<form data-vam-action=\"remove\"><button data-vam-action=\"remove\">x</button></form>",
            "can't stand in a form",
        ),
        (
            "<form><div><button data-vam-action=\"add\">x</button></div></form>",
            "can't stand in a form",
        ),
        (
            "<div data-vam-action=\"remove\">x</div>",
            "only a <form> or a <button>",
        ),
        (
            "<input type=\"submit\" data-vam-action=\"remove\">",
            "only a <form> or a <button>",
        ),
        (
            "<svg data-vam-action=\"remove\"></svg>",
            "only a <form> or a <button>",
        ),
        (
            "<p><button data-vam-action=\"remove\">x</button></p>",
            "can't stand in a <p>",
        ),
        (
            "<button><form data-vam-action=\"remove\"></form></button>",
            "can't stand in a button",
        ),
        (
            "<table><form data-vam-action=\"remove\"></form></table>",
            "directly in a table",
        ),
        (
            "<form method=\"dialog\" data-vam-action=\"remove\"></form>",
            "method",
        ),
    ] {
        let message = not_sent(fragment);
        assert!(message.contains(word), "{fragment}: {message}");
        assert!(
            clean_part(fragment).is_err() || fragment.starts_with("<p>"),
            "{fragment}"
        );
    }
}

/// What the browser would move is refused, and a loose <li> stays in its own box.
#[test]
fn a_part_reads_the_same_again() {
    sent("<li>x</li><dt>a</dt><h2>b</h2><table><tr><td>c</td></tr></table>");
    sent("<div style=\"width: 10px; margin: -4px\"><pre>\n\nx</pre><textarea aria-label=\"t\">\n\ny</textarea></div>");
}

#[test]
fn presses_name_what_they_send() {
    let found = part_presses("<form data-vam-action=\"add\">\n<input name=\"title\" aria-label=\"t\"><select name=\"kind\" aria-label=\"k\"></select><input name=\"no\" disabled aria-label=\"n\"><input type=\"submit\" name=\"s\"></form>\n<button name=\"id\" data-vam-action=\"remove\">x</button>").unwrap();
    assert_eq!(found[0].fields, ["title", "kind"]);
    assert_eq!((found[0].button, found[0].line), (false, 1));
    assert_eq!(found[1].fields, ["id"]);
    assert_eq!((found[1].button, found[1].line), (true, 3));
}

/// FA-R339: house colours in the colour attributes, and what a `style` value may not say.
#[test]
fn a_part_takes_house_colours_and_no_other() {
    for attr in [
        "fill",
        "stroke",
        "color",
        "stop-color",
        "flood-color",
        "lighting-color",
    ] {
        let fragment = format!("<svg><rect {attr}=\"var(--h-main)\"></rect></svg>");
        assert_eq!(body(&fragment), fragment);
        for value in [
            "red",
            "var(--b-ink)",
            "var(--h-main, red)",
            "var(--h-t1)",
            "var(--h-mine)",
            "var(--h-main) red",
            "color-mix(in srgb, var(--h-main), red)",
        ] {
            refused(&format!("<svg><rect {attr}=\"{value}\"></rect></svg>"));
        }
    }
    body("<p style=\"width: var(--h-t1); padding: var(--gap, 4px)\">x</p>");
    body("<p style=\"width: calc(var(--h-t1) * 2)\">x</p>");
    for style in [
        "width: var(--b-ink)",
        "width: var(--vam-space-m)",
        "width: var(--h-main, red)",
        "width: var(--h-mine)",
        "width: var(--gap, var(--vam-text))",
        "width: calc(1px + VAR(--b-mid))",
        "width: var(--\\62 -mid)",
        "width: 1px !important",
        "width: 1px !/**/important",
        "width: image-set(\"a.png\" 1x)",
    ] {
        let found = refused(&format!("<p style='{style}'>x</p>"));
        assert!(!found.is_empty(), "{style}");
    }
}

#[test]
fn display_in_the_style_of_a_part_is_a_plain_word() {
    for style in [
        "display: grid",
        "width: var(--w); display: inline flex; gap: var(--gap, 4px)",
        "display: none; height: calc(1px + 2px)",
    ] {
        body(&format!("<p style=\"{style}\">x</p>"));
    }
    for style in [
        "display: var(--d)",
        "display: var(--d, block)",
        "gap: 1px; DISPLAY: var(--d)",
        "gap: var(--gap); d\\69splay: VAR(--d)",
        "display: /* a */ var(--d)",
        "display: block; display: var(--d, block)",
    ] {
        let found = refused(&format!("<p style='{style}'>x</p>"));
        assert!(!found.is_empty(), "{style}");
    }
}
