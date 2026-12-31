use crate::{check_block, clean, place_block, CleanOptions, FileSource, PageIssue, ReadError};

struct One(String);

impl FileSource for One {
    fn read(&self, path: &str, _max: usize) -> Result<Vec<u8>, ReadError> {
        match path {
            "a.html" => Ok(self.0.clone().into_bytes()),
            _ => Err(ReadError::Missing),
        }
    }
}

fn doc(fragment: &str) -> One {
    One(format!(
        "<!doctype html><html lang=\"en\"><head><title>b</title></head><body>{fragment}</body></html>"
    ))
}

fn refused(fragment: &str) -> Vec<PageIssue> {
    match check_block("a.html", &doc(fragment), &CleanOptions::default()) {
        Ok(page) => panic!("{fragment} passed: {}", page.css),
        Err(issues) => issues,
    }
}

fn placed(fragment: &str) -> (String, String) {
    let stored = CleanOptions {
        stored: true,
        ..CleanOptions::default()
    };
    let block = place_block("a.html", &doc(fragment), &stored)
        .unwrap_or_else(|e| panic!("{fragment}: {e:?}"));
    (block.body.clone(), block.css("vam-b-html-1"))
}

#[test]
fn an_honest_block_is_kept_whole() {
    let css = "p { margin: 0 } .a:hover > b::before { content: \"x\" } \
               @media (width > 1px) { .a { gap: 1px; & + & { top: 0 } &:focus-visible { top: 1px } } } \
               @keyframes up { from { opacity: 0 } } @property --turn { syntax: '*'; inherits: false }";
    let fragment = format!("<div class=\"a\" id=\"mine\">x</div><style>{css}</style>");
    check_block("a.html", &doc(&fragment), &CleanOptions::default()).expect("honest");
    let (body, out) = placed(&fragment);
    assert_eq!(body, "<div class=\"a\" id=\"mine\">x</div>");
    for kept in [
        "margin: 0",
        "content: \"x\"",
        "& + &",
        "@keyframes up",
        "--turn",
        "focus-visible",
    ] {
        assert!(out.contains(kept), "{kept} in {out}");
    }
    let inside = out.find(".vam-b-html-1 {").expect("the box");
    assert!(out.find("margin: 0").is_some_and(|at| at > inside), "{out}");
}

#[test]
fn a_rule_of_a_block_stays_inside_the_block() {
    for css in [
        "& ~ p { top: 0 }",
        "& + p { top: 0 }",
        "&.a ~ p { top: 0 }",
        "p & + p { top: 0 }",
        "& { ~ p { top: 0 } }",
        "& { & { + p { top: 0 } } }",
        "@media (width > 1px) { & ~ p { top: 0 } }",
        ":root:has(&) p { top: 0 }",
        "p:not(&) { top: 0 }",
        ":is(&, p) { top: 0 }",
        "@scope (:root) { p { top: 0 } }",
        "@font-face { font-family: x; src: local(y) }",
        "@unknown { p { top: 0 } }",
        "@keyframes vam-x { to { top: 0 } }",
        "@keyframes h-x { to { top: 0 } }",
        "@property --b-x { syntax: '*'; inherits: false }",
        "@property --H-x { syntax: '*'; inherits: false }",
        "@media (width > 1px) { @keyframes VAM-x { to { top: 0 } } }",
        "@keyframes x { to { --b-ink: red; top: 0 } }",
        "@keyframes x { from { --H-ink: red } to { top: 0 } }",
        "@media (width > 1px) { @keyframes x { 50% { top: 0; --b-ink: red } } }",
        "@page { margin-top: 0 }",
        "@media print { @page { margin-top: 0 } }",
    ] {
        let fragment = format!("<style>{css} i {{ top: 2px }}</style>");
        refused(&fragment);
        let (_, out) = placed(&fragment);
        assert!(out.contains("top: 2px"), "{css}: {out}");
        assert!(!out.contains("top: 0"), "{css}: {out}");
        assert!(!out.contains("@font-face") && !out.contains("--b-x") && !out.contains("--H-x"));
    }
}

#[test]
fn a_layer_of_a_block_is_inside_it_too() {
    let (_, out) = placed("<style>@layer a { p { top: 0 } }</style>");
    let inside = out.find(".vam-b-html-1 {").expect("the box");
    assert!(out.find("@layer a").is_some_and(|at| at > inside), "{out}");
}

#[test]
fn the_text_of_a_style_is_read_as_the_browser_reads_it() {
    // Whatever stands around it, the only CSS is what the parsed `<style>` holds.
    let (body, out) =
        placed("<!--<style>--><style>p { top: 2px }</style><div title=\"<style>\">x</div>");
    assert!(!body.contains("<style>p"), "{body}");
    assert_eq!(out.matches("top: 2px").count(), 1, "{out}");
    let (body, _) = placed("</div><p>x");
    assert_eq!(body, "<p>x</p>");
}

#[test]
fn a_block_takes_no_id_of_vam() {
    for fragment in [
        "<p id=\"vam-x\">x</p>",
        "<button popovertarget=\"vam-x\">x</button>",
    ] {
        refused(fragment);
        let (body, _) = placed(fragment);
        assert!(!body.contains("vam-x"), "{body}");
    }
}

#[test]
fn a_page_being_written_takes_no_name_of_vam_and_an_older_one_is_still_read() {
    for css in [
        "@property --b-x { syntax: '*'; inherits: false }",
        "@property --h-x { syntax: '*'; inherits: false }",
        "@keyframes vam-x { to { top: 0 } }",
        "@keyframes h-x { to { top: 0 } }",
    ] {
        let page = doc(&format!("<style>{css}</style>"));
        clean("a.html", &page, &CleanOptions::default()).expect_err(css);
        for again in [
            CleanOptions {
                stored: true,
                ..CleanOptions::default()
            },
            CleanOptions {
                drawn: true,
                ..CleanOptions::default()
            },
        ] {
            clean("a.html", &page, &again).expect(css);
        }
    }
}

#[test]
fn a_block_has_no_pop_ups_of_its_own() {
    for fragment in [
        "<div popover>x</div>",
        "<div popover=\"manual\">x</div>",
        "<div id=\"mine\" POPOVER=\"auto\">x</div>",
        "<dialog popover=\"manual\">x</dialog>",
        "<button popovertarget=\"mine\">x</button>",
        "<button popovertargetaction=\"show\">x</button>",
        "<svg viewBox=\"0 0 1 1\" popover=\"manual\"></svg>",
    ] {
        refused(fragment);
        let (body, _) = placed(fragment);
        assert!(!body.to_ascii_lowercase().contains("popover"), "{body}");
        assert!(!body.is_empty(), "{fragment}");
    }
}

#[test]
fn a_block_of_a_page_with_a_design_registers_no_property() {
    let designed = CleanOptions {
        designed: true,
        ..CleanOptions::default()
    };
    for css in [
        "@property --w { syntax: '*'; inherits: false }",
        "@media (width > 1px) { @property --w { syntax: '*'; inherits: false } }",
    ] {
        let page = doc(&format!("<style>{css} i {{ top: 2px }}</style>"));
        check_block("a.html", &page, &designed).expect_err(css);
        check_block("a.html", &page, &CleanOptions::default()).expect(css);
        let again = CleanOptions {
            stored: true,
            ..designed.clone()
        };
        let out = place_block("a.html", &page, &again).expect(css).css("x");
        assert!(out.contains("top: 2px"), "{css}: {out}");
        assert!(!out.contains("@property"), "{css}: {out}");
    }
}
