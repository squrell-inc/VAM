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
    let layout = body("<div class=\"bar stage-lead fx-rise\" data-n=\"1\" style=\"display: grid; grid-template-columns: repeat(2, 1fr); gap: var(--vam-space-s, 8px); width: 50%; margin: 0 auto; padding-inline: 2px; flex: 1 0 auto\">x</div>");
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
