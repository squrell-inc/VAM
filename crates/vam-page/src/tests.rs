//! Unit tests named by the spec's Proves lines (vam-page clean, elements and attributes, issue
//! position, assets, caps, warnings, utf8, link elements, svg, links, css, reserved, logo), plus a
//! table of hostile inputs.

use super::*;
use std::cell::RefCell;
use std::collections::HashMap;

const PNG_BYTES: &[u8] = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR";
const WOFF2_BYTES: &[u8] = b"wOF2\0\x01\0\0";

/// An in-memory workspace that, like `page_clean.rs`, refuses a file over the cap asked for, and
/// counts reads per path.
#[derive(Default)]
struct Files {
    files: HashMap<String, Vec<u8>>,
    /// Files the source knows only by size (too large to hold in the test).
    sizes: HashMap<String, u64>,
    reads: RefCell<HashMap<String, usize>>,
}

impl Files {
    fn with(mut self, path: &str, bytes: &[u8]) -> Self {
        self.files.insert(path.to_string(), bytes.to_vec());
        self
    }

    fn with_size(mut self, path: &str, bytes: u64) -> Self {
        self.sizes.insert(path.to_string(), bytes);
        self
    }

    fn reads(&self, path: &str) -> usize {
        self.reads.borrow().get(path).copied().unwrap_or(0)
    }
}

impl FileSource for Files {
    fn read(&self, path: &str, max_bytes: usize) -> Result<Vec<u8>, ReadError> {
        *self.reads.borrow_mut().entry(path.to_string()).or_default() += 1;
        if let Some(&bytes) = self.sizes.get(path) {
            return Err(ReadError::TooLarge { bytes });
        }
        match self.files.get(path) {
            Some(b) if b.len() > max_bytes => Err(ReadError::TooLarge {
                bytes: b.len() as u64,
            }),
            Some(b) => Ok(b.clone()),
            None => Err(ReadError::Missing),
        }
    }
}

fn page(html: &str) -> Files {
    Files::default().with("index.html", html.as_bytes())
}

fn run(files: &Files) -> Result<CleanPage, Vec<PageIssue>> {
    clean("index.html", files, &CleanOptions::default())
}

fn ok(html: &str) -> CleanPage {
    ok_files(&page(html))
}

fn ok_files(files: &Files) -> CleanPage {
    match run(files) {
        Ok(p) => p,
        Err(issues) => panic!("expected a clean page, got {issues:#?}"),
    }
}

fn errors(files: &Files) -> Vec<PageIssue> {
    match run(files) {
        Ok(p) => panic!("expected issues, got a clean page {p:#?}"),
        Err(issues) => issues
            .into_iter()
            .filter(|i| i.severity == Severity::Error)
            .collect(),
    }
}

fn kinds_of(files: &Files) -> Vec<IssueKind> {
    errors(files).into_iter().map(|i| i.kind).collect()
}

/// The page is refused, and `kind` is among the errors.
#[track_caller]
fn refused(html: &str, kind: IssueKind) {
    refused_files(&page(html), kind)
}

#[track_caller]
fn refused_files(files: &Files, kind: IssueKind) {
    let kinds = kinds_of(files);
    assert!(kinds.contains(&kind), "expected {kind:?}, got {kinds:?}");
}

fn doc(body: &str) -> String {
    format!(
        "<!doctype html><html lang=\"en\"><head><title>T</title></head><body>{body}</body></html>"
    )
}

mod clean {
    use super::*;

    #[test]
    fn returns_a_clean_page_built_from_the_tree() {
        let p = ok(&doc(
            "<main><h1 class=\"x\">Hi &amp; bye</h1><p>a<br>b</p></main>",
        ));
        assert_eq!(p.format, 1);
        assert_eq!(p.title, "T");
        assert_eq!(p.lang.as_deref(), Some("en"));
        assert_eq!(
            p.body,
            "<main><h1 class=\"x\">Hi &amp; bye</h1><p>a<br>b</p></main>"
        );
        assert!(p.warnings.is_empty());
    }

    #[test]
    fn body_is_reserialised_not_copied() {
        // Unquoted attributes, odd case, comments and a missing end tag come out normalised.
        let p = ok("<TITLE>x</TITLE><DIV ID=a CLASS='b'>one<!-- secret --><P>two</DIV>");
        assert_eq!(p.body, "<div id=\"a\" class=\"b\">one<p>two</p></div>");
    }

    #[test]
    fn text_and_attribute_values_are_escaped() {
        let p = ok(&doc("<p title=\"a&quot;b&lt;c\">x &lt;y&gt; \u{a0}</p>"));
        assert_eq!(p.body, "<p title=\"a&quot;b&lt;c\">x &lt;y&gt; &nbsp;</p>");
    }

    #[test]
    fn css_comes_in_source_order_from_style_and_links() {
        let files = Files::default()
            .with(
                "index.html",
                b"<style>a{color:red}</style><link rel=stylesheet href=one.css><style>b{color:blue}</style><p>x</p>",
            )
            .with("one.css", b"i{color:green}");
        let p = ok_files(&files);
        let a = p.css.find("a {").unwrap();
        let i = p.css.find("i {").unwrap();
        let b = p.css.find("b {").unwrap();
        assert!(a < i && i < b, "{}", p.css);
        assert!(!p.body.contains("link") && !p.body.contains("style"));
    }

    #[test]
    fn all_issues_are_returned_errors_first() {
        let issues = run(&page("<script>x</script><img src=x.png><iframe></iframe>")).unwrap_err();
        let kinds: Vec<IssueKind> = issues.iter().map(|i| i.kind).collect();
        assert_eq!(
            kinds,
            vec![
                IssueKind::ScriptNotAllowed,
                IssueKind::AssetMissing,
                IssueKind::ElementNotAllowed,
                IssueKind::MissingAlt
            ]
        );
    }

    #[test]
    fn issue_json_shape() {
        let issue = errors(&page("<p onclick=x>a</p>")).remove(0);
        let json = serde_json::to_value(&issue).unwrap();
        assert_eq!(json["kind"], "EventAttribute");
        assert_eq!(json["severity"], "error");
        assert_eq!(json["file"], "index.html");
        assert_eq!(json["line"], 1);
        assert!(json.get("col").is_none());
        assert!(json["message"].as_str().unwrap().contains("onclick"));
        assert!(!json["fix"].as_str().unwrap().is_empty());
    }

    #[test]
    fn clean_page_json_is_camel_case() {
        let p = ok(&doc("<p>x</p>"));
        let json = serde_json::to_value(&p).unwrap();
        for key in [
            "format", "title", "lang", "css", "body", "assets", "fonts", "actions", "warnings",
        ] {
            assert!(json.get(key).is_some(), "{key}");
        }
    }

    #[test]
    fn entry_in_a_folder_reads_files_beside_it() {
        let files = Files::default()
            .with("pages/r/index.html", b"<img alt=a src=img/a.png>")
            .with("pages/r/img/a.png", PNG_BYTES);
        let p = clean("pages/r/index.html", &files, &CleanOptions::default()).unwrap();
        assert_eq!(p.assets[0].path, "img/a.png");
        assert_eq!(p.body, "<img alt=\"a\" src=\"img/a.png\">");
    }

    #[test]
    fn entry_outside_or_missing() {
        let files = page("x");
        let e = clean("../index.html", &files, &CleanOptions::default()).unwrap_err();
        assert_eq!(e[0].kind, IssueKind::OutsideAddress);
        let e = clean("other.html", &files, &CleanOptions::default()).unwrap_err();
        assert_eq!(e[0].kind, IssueKind::AssetMissing);
    }

    #[test]
    fn clean_output_is_stable_when_cleaned_again() {
        let html = doc("<a href=\"https://example.com/x?a=1&amp;b=2\">x</a><a href=\"#s\">s</a><div style=\"color: red\" data-vam-action=\"go.on\">d</div>");
        let first = ok(&html);
        let again = ok(&format!("<style>{}</style>{}", first.css, first.body));
        assert_eq!(first.body, again.body);
    }

    #[test]
    fn invalid_page_prefix() {
        assert_eq!(INVALID_PAGE_PREFIX, "invalid page: ");
    }
}

mod elements_and_attributes {
    use super::*;

    #[test]
    fn allowed_elements_are_kept() {
        let body = "<section><table><caption>c</caption><thead><tr><th scope=\"col\">h</th></tr></thead><tbody><tr><td colspan=\"2\">d</td></tr></tbody></table>\
            <form name=\"f\"><fieldset><legend>l</legend><label>n <input type=\"text\" name=\"n\" required=\"\"></label>\
            <select name=\"s\" aria-label=\"s\"><optgroup label=\"g\"><option value=\"1\">1</option></optgroup></select>\
            <textarea name=\"t\" aria-label=\"t\"></textarea><button type=\"submit\">go</button></fieldset></form>\
            <details open=\"\"><summary>s</summary>x</details><dialog>d</dialog><figure><picture><img src=\"data:image/png;base64,iVBORw0KGgo=\" alt=\"\"></picture><figcaption>f</figcaption></figure>\
            <time datetime=\"2026-01-01\">t</time><abbr title=\"a\">a</abbr><mark>m</mark><small>s</small><sub>1</sub><sup>2</sup><code>c</code><pre>p</pre><kbd>k</kbd>\
            <meter value=\"1\">1</meter><progress value=\"1\" max=\"2\"></progress><output name=\"o\">o</output><datalist id=\"d\"></datalist>\
            <button popovertarget=\"pop\">p</button><div id=\"pop\" popover=\"\">pop</div></section>";
        let p = ok(&doc(body));
        assert_eq!(p.body, body);
    }

    #[test]
    fn script_is_script_not_allowed() {
        refused("<script>alert(1)</script>", IssueKind::ScriptNotAllowed);
        refused(
            "<SCRIPT SRC=//evil.example/x.js></SCRIPT>",
            IssueKind::ScriptNotAllowed,
        );
        refused(
            "<svg><script>alert(1)</script></svg>",
            IssueKind::ScriptNotAllowed,
        );
        refused(
            "<head><script>alert(1)</script></head>",
            IssueKind::ScriptNotAllowed,
        );
    }

    #[test]
    fn other_elements_are_element_not_allowed() {
        for html in [
            "<iframe src=x></iframe>",
            "<object data=x></object>",
            "<embed src=x>",
            "<applet></applet>",
            "<base href=\"https://evil.example/\">",
            "<meta charset=utf-8>",
            "<meta http-equiv=\"Content-Security-Policy\" content=\"x\">",
            "<template><p>x</p></template>",
            "<noscript><p>x</p></noscript>",
            "<canvas></canvas>",
            "<video src=x></video>",
            "<audio src=x></audio>",
            "<picture><source srcset=x.png></picture>",
            "<math><mi>x</mi></math>",
            "<portal src=x></portal>",
            "<frameset><frame src=x></frameset>",
            "<my-widget>x</my-widget>",
            "<font color=red>x</font>",
            "<marquee>x</marquee>",
            "<area href=x>",
            "<xmp><b>x</b></xmp>",
            "<plaintext>x",
        ] {
            refused(html, IssueKind::ElementNotAllowed);
        }
    }

    #[test]
    fn attributes_outside_the_lists() {
        for html in [
            "<p foo=bar>x</p>",
            "<img alt=a src=data:image/png;base64,iVBORw0KGgo= srcset=\"a.png 2x\">",
            "<form action=\"https://evil.example/steal\"></form>",
            "<form><button formaction=\"https://evil.example\">x</button></form>",
            "<a href=\"#x\" target=_blank>x</a>",
            "<a href=\"#x\" ping=\"https://evil.example\">x</a>",
            "<a href=\"#x\" download>x</a>",
            "<p autofocus>x</p>",
            "<p contenteditable>x</p>",
            "<input formtarget=x aria-label=x>",
            "<body class=x><p>x</p></body>",
            "<p data-x\"y=1>x</p>",
            "<img alt=a src=data:image/png;base64,iVBORw0KGgo= usemap=#m>",
        ] {
            refused(html, IssueKind::AttributeNotAllowed);
        }
    }

    #[test]
    fn on_attributes_are_event_attribute() {
        for html in [
            "<p onclick=alert(1)>x</p>",
            "<img alt=a src=x.png onerror=alert(1)>",
            "<P OnMouseOver=x>x</P>",
            "<body onload=alert(1)>",
            "<svg onload=alert(1)></svg>",
            "<svg><rect onmouseover=x /></svg>",
            "<details open ontoggle=alert(1)>x</details>",
            "<form><input onfocus=x autofocus aria-label=x></form>",
        ] {
            refused(html, IssueKind::EventAttribute);
        }
    }

    #[test]
    fn element_table_is_one_table() {
        // Every kept HTML element has an entry; refused names have none.
        for name in crate::rules::REFUSED_ELEMENTS {
            assert!(crate::rules::html_element_attrs(name).is_none(), "{name}");
            assert!(!crate::rules::is_svg_element(name), "{name}");
        }
        assert!(crate::rules::html_element_attrs("script").is_none());
        assert!(!crate::rules::is_svg_element("script"));
    }
}

mod issue_position {
    use super::*;

    #[test]
    fn html_issues_give_file_and_line() {
        let issues = errors(&page(
            "<p>a</p>\n<p>b</p>\n\n<script>x</script>\n<p onclick=x>c</p>",
        ));
        assert_eq!(issues[0].kind, IssueKind::ScriptNotAllowed);
        assert_eq!(
            (issues[0].file.as_str(), issues[0].line, issues[0].col),
            ("index.html", 4, None)
        );
        assert_eq!(
            (issues[1].kind, issues[1].line),
            (IssueKind::EventAttribute, 5)
        );
    }

    #[test]
    fn css_issues_give_line_and_column() {
        let issues = errors(&page(
            "<p>x</p>\n<style>\na { color: red }\nb { --vam-brand: red }\n</style>",
        ));
        let issue = &issues[0];
        assert_eq!(issue.kind, IssueKind::ReservedVariable);
        assert_eq!(issue.line, 4);
        assert_eq!(issue.col, Some(1));
    }

    #[test]
    fn css_url_column() {
        let issues = errors(&page(
            "<style>\na { background: url(http://evil.example/x.png) }\n</style>",
        ));
        assert_eq!(issues[0].kind, IssueKind::OutsideAddress);
        assert_eq!((issues[0].line, issues[0].col), (2, Some(17)));
    }

    #[test]
    fn linked_css_issues_name_the_css_file() {
        let files = Files::default()
            .with("index.html", b"<link rel=stylesheet href=css/site.css>")
            .with(
                "css/site.css",
                b"a{color:red}\n\nb{background:url(http://evil.example/)}",
            );
        let issues = errors(&files);
        assert_eq!(issues[0].file, "css/site.css");
        assert_eq!((issues[0].line, issues[0].col), (3, Some(14)));
    }

    #[test]
    fn css_parse_error_position() {
        let issues = errors(&page("<p>x</p>\n<style>a { color: red; }\nb[ {</style>"));
        assert_eq!(issues[0].kind, IssueKind::CssParse);
        assert_eq!(issues[0].line, 3);
        assert!(issues[0].col.is_some());
    }

    #[test]
    fn style_attribute_issue_has_column() {
        let issues = errors(&page(
            "\n<p style=\"color: red; background: url(http://e.example/)\">x</p>",
        ));
        assert_eq!(issues[0].line, 2);
        assert_eq!(issues[0].col, Some(25));
    }

    #[test]
    fn asset_file_issue_names_the_asset() {
        let files = Files::default()
            .with("index.html", b"<img alt=a src=a.svg>")
            .with(
                "a.svg",
                b"<svg xmlns=\"http://www.w3.org/2000/svg\">\n<rect/>\n<script>x</script></svg>",
            );
        let issues = errors(&files);
        assert_eq!(issues[0].kind, IssueKind::ScriptNotAllowed);
        assert_eq!((issues[0].file.as_str(), issues[0].line), ("a.svg", 3));
    }

    #[test]
    fn display_shows_position() {
        let issue = errors(&page("<style>\n a{--vam-x:1}</style>")).remove(0);
        let text = issue.to_string();
        assert!(
            text.starts_with("index.html:2:2 ReservedVariable: "),
            "{text}"
        );
        assert!(text.contains(" Fix: "));
    }
}

mod assets {
    use super::*;

    fn with_png(html: &str) -> Files {
        page(html).with("img/a.png", PNG_BYTES)
    }

    #[test]
    fn workspace_images_are_listed_by_digest() {
        let p = ok_files(&with_png(
            "<img alt=a src=./img/a.png><img alt=b src=img/a.png>",
        ));
        assert_eq!(p.assets.len(), 1);
        let a = &p.assets[0];
        assert_eq!(
            (a.path.as_str(), a.mime.as_str(), a.bytes),
            ("img/a.png", "image/png", PNG_BYTES.len() as u64)
        );
        assert_eq!(
            a.digest,
            crate::asset::hex(&sha2::Sha256::digest(PNG_BYTES))
        );
        assert_eq!(
            p.body,
            "<img alt=\"a\" src=\"img/a.png\"><img alt=\"b\" src=\"img/a.png\">"
        );
    }

    use sha2::Digest;

    #[test]
    fn types_by_magic_bytes() {
        let cases: &[(&[u8], &str)] = &[
            (PNG_BYTES, "image/png"),
            (b"\xFF\xD8\xFF\xE0xx", "image/jpeg"),
            (b"GIF89a....", "image/gif"),
            (b"RIFF\0\0\0\0WEBPVP8 ", "image/webp"),
            (b"\0\0\0\x1cftypavif\0\0\0\0avifmif1", "image/avif"),
            (b"\0\0\0\x20ftypmif1\0\0\0\0mif1avifmiaf", "image/avif"),
            (
                b"<?xml version=\"1.0\"?>\n<svg xmlns=\"http://www.w3.org/2000/svg\"></svg>",
                "image/svg+xml",
            ),
        ];
        for (bytes, mime) in cases {
            assert_eq!(crate::asset::sniff(bytes), Some(*mime));
            let p = ok_files(&page("<img alt=a src=f>").with("f", bytes));
            assert_eq!(p.assets[0].mime, *mime);
        }
        assert_eq!(crate::asset::sniff(WOFF2_BYTES), Some("font/woff2"));
        assert_eq!(crate::asset::sniff(b"<html>"), None);
    }

    #[test]
    fn missing_file_is_asset_missing() {
        refused("<img alt=a src=nope.png>", IssueKind::AssetMissing);
        refused("<img alt=a src=a.png?v=2>", IssueKind::AssetMissing);
        refused("<img alt=a src=a%2epng>", IssueKind::AssetMissing);
        refused(
            "<style>a{background:url(nope.png)}</style>",
            IssueKind::AssetMissing,
        );
    }

    #[test]
    fn wrong_type_is_asset_type() {
        refused_files(
            &page("<img alt=a src=a.png>").with("a.png", b"<html>not an image"),
            IssueKind::AssetType,
        );
        refused_files(
            &page("<img alt=a src=f.woff2>").with("f.woff2", WOFF2_BYTES),
            IssueKind::AssetType,
        );
        refused_files(
            &page("<style>@font-face{font-family:X;src:url(a.png)}</style>")
                .with("a.png", PNG_BYTES),
            IssueKind::AssetType,
        );
        refused(
            "<img alt=a src=\"data:text/html,<script>alert(1)</script>\">",
            IssueKind::AssetType,
        );
        refused(
            "<img alt=a src=\"data:image/png;base64,PHNjcmlwdD4=\">",
            IssueKind::AssetType,
        );
        refused(
            "<img alt=a src=\"data:image/svg+xml;base64,iVBORw0KGgo=\">",
            IssueKind::AssetType,
        );
    }

    #[test]
    fn outside_addresses() {
        for html in [
            "<img alt=a src=https://evil.example/a.png>",
            "<img alt=a src=//evil.example/a.png>",
            "<img alt=a src=/etc/passwd>",
            "<img alt=a src=../secret.png>",
            "<img alt=a src=a\\..\\b.png>",
            "<img alt=a src=\"javascript:alert(1)\">",
            "<img alt=a src=\"  JaVa&#x09;ScRiPt:alert(1)\">",
            "<img alt=a src=\"file:///etc/passwd\">",
            "<img alt=a src=\"blob:https://x/1\">",
            "<img alt=a src=\"#frag\">",
            "<img alt=a src=\"\">",
            "<style>a{background:url(https://evil.example/x)}</style>",
            "<style>a{background:url('javascript:alert(1)')}</style>",
            "<style>a{background:url(data:text/html,x)}</style>",
        ] {
            let kinds = kinds_of(&page(html));
            assert!(
                kinds.contains(&IssueKind::OutsideAddress) || kinds.contains(&IssueKind::AssetType),
                "{html}: {kinds:?}"
            );
        }
        refused(
            "<img alt=a src=https://evil.example/a.png>",
            IssueKind::OutsideAddress,
        );
        refused(
            "<style>a{background:url(data:text/html,x)}</style>",
            IssueKind::AssetType,
        );
    }

    #[test]
    fn small_data_images_are_kept() {
        let src = "data:image/png;base64,iVBORw0KGgo=";
        let p = ok(&format!("<img alt=a src=\"{src}\">"));
        assert_eq!(p.body, format!("<img alt=\"a\" src=\"{src}\">"));
        assert!(p.assets.is_empty());
        let p = ok("<style>a{background:url(data:image/gif;base64,R0lGODlhAQABAAAAACw=)}</style>");
        assert!(p.css.contains("data:image/gif"));
    }

    #[test]
    fn svg_assets_are_cleaned_with_the_svg_rules() {
        let good = b"<?xml version=\"1.0\"?>\n<svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"0 0 1 1\"><rect fill=\"red\" width=\"1\" height=\"1\"/></svg>";
        ok_files(&page("<img alt=a src=a.svg>").with("a.svg", good));
        for (bad, kind) in [
            (&b"<svg xmlns=\"http://www.w3.org/2000/svg\"><script>alert(1)</script></svg>"[..], IssueKind::ScriptNotAllowed),
            (b"<svg xmlns=\"http://www.w3.org/2000/svg\" onload=\"alert(1)\"></svg>", IssueKind::EventAttribute),
            (b"<svg xmlns=\"http://www.w3.org/2000/svg\"><foreignObject><p>x</p></foreignObject></svg>", IssueKind::ElementNotAllowed),
            (b"<svg xmlns=\"http://www.w3.org/2000/svg\"><image href=\"https://evil.example/x.png\"/></svg>", IssueKind::ElementNotAllowed),
            (b"<svg xmlns=\"http://www.w3.org/2000/svg\"><use href=\"https://evil.example/x.svg#a\"/></svg>", IssueKind::OutsideAddress),
            (b"<svg xmlns=\"http://www.w3.org/2000/svg\"><rect style=\"fill:url(other.svg#a)\"/></svg>", IssueKind::OutsideAddress),
            (b"<!DOCTYPE svg [<!ENTITY x \"<script>alert(1)</script>\">]><svg xmlns=\"http://www.w3.org/2000/svg\">&x;</svg>", IssueKind::AssetType),
            (b"<?xml version=\"1.0\"?><?xml-stylesheet href=\"https://evil.example/x.css\"?><svg xmlns=\"http://www.w3.org/2000/svg\"></svg>", IssueKind::AssetType),
            (b"<svg xmlns=\"http://www.w3.org/2000/svg\"></svg><svg xmlns=\"http://www.w3.org/2000/svg\"></svg>", IssueKind::AssetType),
            (b"<svg xmlns=\"http://www.w3.org/1999/xhtml\"></svg>", IssueKind::AttributeNotAllowed),
            (b"<svg xmlns=\"http://www.w3.org/2000/svg\" xmlns:h=\"http://www.w3.org/1999/xhtml\"><h:script>alert(1)</h:script></svg>", IssueKind::AttributeNotAllowed),
        ] {
            refused_files(&page("<img alt=a src=a.svg>").with("a.svg", bad), kind);
        }
    }

    #[test]
    fn svg_data_urls_are_cleaned_too() {
        refused(
            "<img alt=a src=\"data:image/svg+xml,%3Csvg xmlns='http://www.w3.org/2000/svg' onload='alert(1)'%3E%3C/svg%3E\">",
            IssueKind::EventAttribute,
        );
        refused(
            "<img alt=a src=\"data:image/svg+xml;base64,PHN2ZyB4bWxucz0naHR0cDovL3d3dy53My5vcmcvMjAwMC9zdmcnPjxzY3JpcHQ+YWxlcnQoMSk8L3NjcmlwdD48L3N2Zz4=\">",
            IssueKind::ScriptNotAllowed,
        );
        ok("<img alt=a src=\"data:image/svg+xml,%3Csvg xmlns='http://www.w3.org/2000/svg'%3E%3Ccircle r='1'/%3E%3C/svg%3E\">");
    }

    #[test]
    fn fonts_must_be_workspace_woff2() {
        let files = page("<style>@font-face{font-family:Brand;src:url(f/brand.woff2) format('woff2')}p{font-family:Brand}</style><p>x</p>")
            .with("f/brand.woff2", WOFF2_BYTES);
        let p = ok_files(&files);
        assert_eq!(p.assets[0].mime, "font/woff2");
        assert!(p.css.contains("url(\"f/brand.woff2\")"), "{}", p.css);
        assert_eq!(p.fonts, vec!["Brand"]);
        assert!(p.warnings.is_empty());
        refused(
            "<style>@font-face{font-family:X;src:url(https://fonts.example/x.woff2)}</style>",
            IssueKind::OutsideAddress,
        );
        refused(
            "<style>@font-face{font-family:X;src:url(data:font/woff2;base64,d09GMg==)}</style>",
            IssueKind::AssetType,
        );
    }

    #[test]
    fn css_urls_resolve_from_the_css_file_and_are_rewritten() {
        let files = Files::default()
            .with(
                "index.html",
                b"<link rel=stylesheet href=css/site.css><p>x</p>",
            )
            .with("css/site.css", b"a{background:url(./bg.png)}")
            .with("css/bg.png", PNG_BYTES);
        let p = ok_files(&files);
        assert_eq!(p.assets[0].path, "css/bg.png");
        assert!(p.css.contains("url(\"css/bg.png\")"), "{}", p.css);
    }
}

mod caps {
    use super::*;

    fn with(limits: Limits) -> CleanOptions {
        CleanOptions {
            limits,
            ..CleanOptions::default()
        }
    }

    #[test]
    fn defaults_are_design_4_1() {
        let l = Limits::default();
        assert_eq!(
            (
                l.html_bytes,
                l.css_bytes,
                l.elements,
                l.depth,
                l.assets,
                l.asset_total_bytes,
                l.image_bytes,
                l.font_bytes,
                l.data_url_bytes
            ),
            (
                512 * 1024,
                128 * 1024,
                5000,
                32,
                40,
                20 * 1024 * 1024,
                5 * 1024 * 1024,
                2 * 1024 * 1024,
                32 * 1024
            )
        );
    }

    #[test]
    fn a_caller_may_only_lower_caps() {
        let raised = Limits {
            html_bytes: usize::MAX,
            ..Limits::default()
        };
        assert_eq!(raised.effective(), Limits::default());
        let lowered = Limits {
            elements: 3,
            ..Limits::default()
        };
        assert_eq!(lowered.effective().elements, 3);
    }

    #[test]
    fn html_over_the_cap_is_too_large_before_parsing() {
        // Invalid UTF-8 past the cap: TooLarge wins, so nothing was decoded or parsed.
        let mut big = vec![b'a'; 512 * 1024];
        big.push(0xFF);
        let e = clean(
            "index.html",
            &Files::default().with("index.html", &big),
            &CleanOptions::default(),
        )
        .unwrap_err();
        assert_eq!(e.len(), 1);
        assert_eq!(e[0].kind, IssueKind::TooLarge);
        let small = Limits {
            html_bytes: 10,
            ..Limits::default()
        };
        let e = clean("index.html", &page("<p>twelve..</p>"), &with(small)).unwrap_err();
        assert_eq!(e[0].kind, IssueKind::TooLarge);
    }

    #[test]
    fn css_over_the_cap_is_too_large() {
        let files = page("<style>a{color:red}</style><link rel=stylesheet href=a.css>")
            .with("a.css", &vec![b' '; 128 * 1024]);
        refused_files(&files, IssueKind::TooLarge);
        let small = Limits {
            css_bytes: 5,
            ..Limits::default()
        };
        let e = clean(
            "index.html",
            &page("<style>a{color:red}</style>"),
            &with(small),
        )
        .unwrap_err();
        assert_eq!(e[0].kind, IssueKind::TooLarge);
    }

    /// AL-R111: a document or a deck, and a caller that asks for more, stay at 5,000.
    #[test]
    fn a_document_keeps_the_limit_of_5000() {
        let page = |n: usize| {
            let body = "<br>".repeat(n);
            format!("<!doctype html><html lang=\"en\"><head><title>x</title></head><body>{body}</body></html>")
        };
        let refused = |n: usize, opts: &CleanOptions| {
            let files = Files::default().with("p/index.html", page(n).as_bytes());
            let out = clean("p/index.html", &files, opts);
            out.is_err_and(|i| i[0].kind == IssueKind::TooManyElements)
        };
        let asks = CleanOptions {
            limits: Limits {
                elements: crate::MAX_DRAWN_ELEMENTS,
                ..Limits::default()
            },
            ..CleanOptions::default()
        };
        for opts in [CleanOptions::default(), asks.clone()] {
            assert!(!refused(4_900, &opts));
            assert!(refused(5_001, &opts));
        }
        let drawn = CleanOptions {
            drawn: true,
            ..asks
        };
        assert!(!refused(14_900, &drawn));
        assert!(refused(15_001, &drawn));
        // To learn the files of all rows, never for a document.
        let whole = |drawn| CleanOptions {
            limits: Limits {
                elements: usize::MAX,
                ..Limits::default()
            },
            drawn,
            whole: true,
            ..CleanOptions::default()
        };
        assert!(!refused(15_001, &whole(true)));
        assert!(refused(5_001, &whole(false)));
    }

    /// AL-R204: the style of a page that VAM draws is printed tight, the one of a document is not.
    #[test]
    fn a_drawn_page_has_its_css_without_spaces() {
        let html = "<style>.a > p, .b {\n  color: red;\n  margin: calc(1px + 2em)\n}\n@media print { p { top: 0 } }</style><style>.c { left: 0 }</style><p>x</p>";
        let files = Files::default().with("p/index.html", html.as_bytes());
        let css = |drawn| {
            let opts = CleanOptions {
                drawn,
                ..CleanOptions::default()
            };
            clean("p/index.html", &files, &opts).unwrap().css
        };
        assert_eq!(
            css(true),
            ".a>p,.b{color:red;margin:calc(1px + 2em)}@media print{p{top:0}}.c{left:0}"
        );
        assert!(css(false).contains(".b {\n  color: red;"));
    }

    #[test]
    fn too_many_elements() {
        let html = "<i></i>".repeat(5001);
        refused(&html, IssueKind::TooManyElements);
        let small = Limits {
            elements: 4,
            ..Limits::default()
        };
        let e = clean("index.html", &page("<p><b>x</b></p>"), &with(small)).unwrap_err();
        assert_eq!(e[0].kind, IssueKind::TooManyElements);
        // Inline SVG counts.
        let svg = format!("<svg>{}</svg>", "<rect/>".repeat(5001));
        refused(&svg, IssueKind::TooManyElements);
    }

    #[test]
    fn too_deep() {
        ok(&format!("{}{}", "<div>".repeat(32), "</div>".repeat(32)));
        let issues = errors(&page(&format!(
            "{}{}",
            "<div>".repeat(33),
            "</div>".repeat(33)
        )));
        assert_eq!(issues.len(), 1);
        assert_eq!(issues[0].kind, IssueKind::TooDeep);
        // A very deep page is refused without walking all of it.
        refused(&"<div>".repeat(100_000), IssueKind::TooDeep);
    }

    #[test]
    fn too_many_assets_count_and_total() {
        let mut files = Files::default();
        let mut html = String::new();
        for i in 0..41 {
            files = files.with(&format!("{i}.png"), PNG_BYTES);
            html.push_str(&format!("<img alt=a src={i}.png>"));
        }
        refused_files(
            &files.with("index.html", html.as_bytes()),
            IssueKind::TooManyAssets,
        );
        let small = Limits {
            asset_total_bytes: PNG_BYTES.len() + 1,
            ..Limits::default()
        };
        let files = page("<img alt=a src=a.png><img alt=a src=b.png>")
            .with("a.png", PNG_BYTES)
            .with("b.png", PNG_BYTES);
        let e = clean("index.html", &files, &with(small)).unwrap_err();
        assert_eq!(e[0].kind, IssueKind::TooManyAssets);
    }

    #[test]
    fn one_asset_too_large() {
        let mut big = PNG_BYTES.to_vec();
        big.resize(5 * 1024 * 1024 + 1, 0);
        refused_files(
            &page("<img alt=a src=a.png>").with("a.png", &big),
            IssueKind::AssetTooLarge,
        );
        let mut font = WOFF2_BYTES.to_vec();
        font.resize(2 * 1024 * 1024 + 1, 0);
        refused_files(
            &page("<style>@font-face{font-family:X;src:url(f.woff2)}</style>")
                .with("f.woff2", &font),
            IssueKind::AssetTooLarge,
        );
        let data = format!("data:image/png;base64,{}", "A".repeat(32 * 1024));
        refused(
            &format!("<img alt=a src=\"{data}\">"),
            IssueKind::AssetTooLarge,
        );
    }

    #[test]
    fn a_file_the_source_finds_too_large_is_too_large_not_missing() {
        // The source refuses each file over the cap the cleaner asks for, without reading it.
        let e = clean(
            "index.html",
            &Files::default().with_size("index.html", 600 * 1024),
            &CleanOptions::default(),
        )
        .unwrap_err();
        assert_eq!(e.len(), 1);
        assert_eq!(e[0].kind, IssueKind::TooLarge);
        assert!(e[0].message.contains("614400 bytes"), "{}", e[0].message);
        let files = page("<link rel=stylesheet href=a.css><img alt=a src=a.png>")
            .with_size("a.css", 200 * 1024)
            .with_size("a.png", 6 * 1024 * 1024);
        let kinds = kinds_of(&files);
        assert_eq!(
            kinds,
            vec![IssueKind::TooLarge, IssueKind::AssetTooLarge],
            "{kinds:?}"
        );
    }

    #[test]
    fn each_path_is_read_once_and_every_issue_is_kept() {
        let html = format!(
            "{}{}<style>{}</style><link rel=stylesheet href=gone.css><link rel=stylesheet href=gone.css>",
            "<img alt=a src=gone.png>".repeat(30),
            "<img alt=a src=notes.png>".repeat(30),
            "a{background:url(gone.png)}".repeat(30),
        );
        let files = page(&html)
            .with("notes.png", b"plain text")
            .with_size("huge.png", 9 * 1024 * 1024);
        let issues = errors(&files);
        assert_eq!(files.reads("gone.png"), 1);
        assert_eq!(files.reads("notes.png"), 1);
        assert_eq!(files.reads("gone.css"), 1);
        let count = |k| issues.iter().filter(|i| i.kind == k).count();
        // PP-R1: all issues are returned, one per use.
        assert_eq!(count(IssueKind::AssetMissing), 30 + 30 + 2);
        assert_eq!(count(IssueKind::AssetType), 30);
    }
}

mod warnings {
    use super::*;

    fn warn_kinds(p: &CleanPage) -> Vec<IssueKind> {
        p.warnings.iter().map(|w| w.kind).collect()
    }

    #[test]
    fn each_warning_still_returns_the_page() {
        let p = ok("<img src=data:image/png;base64,iVBORw0KGgo=>");
        assert_eq!(warn_kinds(&p), vec![IssueKind::MissingAlt]);
        assert_eq!(p.warnings[0].severity, Severity::Warning);

        let p = ok("<input name=a><label>b <input name=b></label><label for=c>c</label><input id=c><input type=hidden name=h><input aria-label=d>");
        assert_eq!(warn_kinds(&p), vec![IssueKind::UnlabeledInput]);

        let p = ok("<h1>a</h1><h3>b</h3><h2>c</h2><h3>d</h3>");
        assert_eq!(warn_kinds(&p), vec![IssueKind::HeadingOrder]);

        let p = ok("<style>p{font-family: Comic Neue, sans-serif}</style><p>x</p>");
        assert_eq!(warn_kinds(&p), vec![IssueKind::UnknownFont]);
        assert_eq!(p.fonts, vec!["Comic Neue"]);

        let p = ok("<style>textarea{field-sizing:content} @page { @top-center { content: 'x' } }</style><p>x</p>");
        assert_eq!(
            warn_kinds(&p),
            vec![IssueKind::ChromiumOnly, IssueKind::ChromiumOnly]
        );
    }

    #[test]
    fn allowed_and_declared_fonts_do_not_warn() {
        let opts = CleanOptions {
            allowed_fonts: vec!["Inter".to_string()],
            ..CleanOptions::default()
        };
        let files = page("<style>p{font: 12px inter, serif} h1{font-family:'Source Serif 4'} code{font-family: monospace}</style><h1>x</h1>");
        let p = clean("index.html", &files, &opts).unwrap();
        assert_eq!(p.fonts, vec!["inter", "Source Serif 4"]);
        assert_eq!(p.warnings.len(), 1);
        assert!(p.warnings[0].message.contains("Source Serif 4"));
    }

    #[test]
    fn warnings_ride_along_with_errors() {
        let issues = run(&page("<img src=x.png onerror=x>")).unwrap_err();
        assert!(issues
            .iter()
            .any(|i| i.kind == IssueKind::MissingAlt && i.severity == Severity::Warning));
    }
}

mod utf8 {
    use super::*;

    #[test]
    fn entry_not_utf8() {
        let e = run(&Files::default().with("index.html", b"<p>a</p>\n<p>\xFF</p>")).unwrap_err();
        assert_eq!(e[0].kind, IssueKind::NotUtf8);
        assert_eq!(e[0].line, 2);
    }

    #[test]
    fn linked_css_not_utf8() {
        let files = page("<link rel=stylesheet href=a.css>").with("a.css", b"a{}\n\xC3\x28");
        let e = errors(&files);
        assert_eq!(
            (e[0].kind, e[0].file.as_str(), e[0].line),
            (IssueKind::NotUtf8, "a.css", 2)
        );
    }

    #[test]
    fn svg_asset_not_utf8() {
        let files = page("<img alt=a src=a.svg>").with(
            "a.svg",
            b"<svg xmlns=\"http://www.w3.org/2000/svg\">\xFF</svg>",
        );
        // Not UTF-8 means it does not sniff as SVG at all.
        refused_files(&files, IssueKind::AssetType);
    }
}

mod link_elements {
    use super::*;

    #[test]
    fn local_stylesheet_is_inlined_and_removed() {
        let files = page(
            "<head><link rel=\"StyleSheet\" href=\"site.css\" type=\"text/css\"></head><p>x</p>",
        )
        .with("site.css", b"p{color:red}");
        let p = ok_files(&files);
        assert!(p.css.contains("color: red"));
        assert_eq!(p.body, "<p>x</p>");
    }

    #[test]
    fn any_other_link_is_element_not_allowed() {
        for html in [
            "<link rel=stylesheet href=https://cdn.example/x.css>",
            "<link rel=stylesheet href=//cdn.example/x.css>",
            "<link rel=icon href=favicon.png>",
            "<link rel=preload href=a.png as=image>",
            "<link rel=\"stylesheet alternate\" href=a.css>",
            "<link rel=import href=x.html>",
            "<link href=a.css>",
            "<link rel=stylesheet href=data:text/css,a{}>",
            "<link rel=stylesheet href=a.txt>",
        ] {
            refused_files(
                &page(html).with("a.css", b"").with("a.txt", b""),
                IssueKind::ElementNotAllowed,
            );
        }
        refused(
            "<link rel=stylesheet href=../x.css>",
            IssueKind::OutsideAddress,
        );
        refused(
            "<link rel=stylesheet href=missing.css>",
            IssueKind::AssetMissing,
        );
        refused_files(
            &page("<link rel=stylesheet href=a.css media=print>").with("a.css", b""),
            IssueKind::AttributeNotAllowed,
        );
    }
}

mod svg {
    use super::*;

    #[test]
    fn inline_svg_is_kept() {
        let body = "<svg xmlns=\"http://www.w3.org/2000/svg\" xmlns:xlink=\"http://www.w3.org/1999/xlink\" viewBox=\"0 0 10 10\"><defs><linearGradient id=\"g\"><stop offset=\"0\" stop-color=\"red\"></stop></linearGradient><symbol id=\"s\"><circle r=\"1\"></circle></symbol></defs>\
            <rect fill=\"url(#g)\" width=\"10\" height=\"10\"><animate attributeName=\"opacity\" from=\"0\" to=\"1\" dur=\"1s\"></animate></rect><use href=\"#s\"></use><use xlink:href=\"#s\"></use>\
            <text x=\"1\" y=\"1\">a &lt; b</text><filter id=\"f\"><feGaussianBlur stdDeviation=\"1\"></feGaussianBlur></filter></svg>";
        let p = ok(&doc(body));
        assert_eq!(p.body, body);
    }

    #[test]
    fn href_only_to_an_id() {
        for html in [
            "<svg><use href=\"https://evil.example/a.svg#x\"/></svg>",
            "<svg><use xlink:href=\"data:image/svg+xml,x\"/></svg>",
            "<svg><use href=\"sprite.svg#a\"/></svg>",
            "<svg><linearGradient href=\"javascript:alert(1)\"/></svg>",
            "<svg><filter><feImage href=\"https://evil.example/x.png\"/></filter></svg>",
        ] {
            refused(html, IssueKind::OutsideAddress);
        }
    }

    #[test]
    fn animate_may_not_target_href_or_events() {
        refused(
            "<svg><animate attributeName=\"href\" to=\"javascript:alert(1)\"/></svg>",
            IssueKind::AttributeNotAllowed,
        );
        refused(
            "<svg><animate attributeName=\"xlink:href\" values=\"#a\"/></svg>",
            IssueKind::AttributeNotAllowed,
        );
        refused(
            "<svg><animate attributeName=\"onbegin\" to=\"x\"/></svg>",
            IssueKind::EventAttribute,
        );
        refused(
            "<svg><animateTransform attributeName=\"ONclick\"/></svg>",
            IssueKind::EventAttribute,
        );
        refused(
            "<svg><set attributeName=\"href\" to=\"javascript:alert(1)\"/></svg>",
            IssueKind::ElementNotAllowed,
        );
    }

    #[test]
    fn presentation_urls_only_to_an_id() {
        refused(
            "<svg><rect fill=\"url(https://evil.example/p.svg#a)\"/></svg>",
            IssueKind::OutsideAddress,
        );
        refused(
            "<svg><rect filter=\"URL( 'x.svg#f' )\"/></svg>",
            IssueKind::OutsideAddress,
        );
        refused(
            "<svg><rect fill=\"\\75rl(https://evil.example/)\"/></svg>",
            IssueKind::CssParse,
        );
        refused(
            "<svg><animate attributeName=\"fill\" to=\"url(https://evil.example/#a)\"/></svg>",
            IssueKind::OutsideAddress,
        );
        refused(
            "<svg><rect fill=\"&#117;rl(https://evil.example/)\"/></svg>",
            IssueKind::OutsideAddress,
        );
        ok("<svg><rect fill=\"url( '#g' ) red\"/></svg>");
    }

    #[test]
    fn refused_svg_parts() {
        for html in [
            "<svg><foreignObject><div>x</div></foreignObject></svg>",
            "<svg><image href=\"x.png\"/></svg>",
            "<svg><a href=\"https://evil.example\"><text>x</text></a></svg>",
            "<svg><style>rect{fill:red}</style></svg>",
            "<svg><marker id=\"m\"/></svg>",
            "<svg><desc><p>html inside svg</p></desc></svg>",
        ] {
            refused(html, IssueKind::ElementNotAllowed);
        }
    }
}

mod links {
    use super::*;

    #[test]
    fn id_links_are_kept() {
        let p = ok(&doc("<a href=\"#part-2\">2</a><h2 id=\"part-2\">x</h2>"));
        assert_eq!(p.body, "<a href=\"#part-2\">2</a><h2 id=\"part-2\">x</h2>");
    }

    #[test]
    fn http_and_mailto_move_to_data_vam_href() {
        let p = ok(&doc("<a href=\" https://example.com/a?b=1&amp;c=2 \" class=\"x\">a</a><a href=\"HTTP://x.example\">b</a><a href=\"mailto:a@example.com\">m</a>"));
        assert_eq!(
            p.body,
            "<a data-vam-href=\"https://example.com/a?b=1&amp;c=2\" class=\"x\">a</a><a data-vam-href=\"HTTP://x.example\">b</a><a data-vam-href=\"mailto:a@example.com\">m</a>"
        );
        assert!(!p.body.contains(" href="));
    }

    #[test]
    fn other_schemes_and_relative_pages_are_bad_scheme() {
        for href in [
            "javascript:alert(1)",
            "JAVASCRIPT:alert(1)",
            " \tjava\nscript:alert(1)",
            "&#106;avascript:alert(1)",
            "&#x6A;&#x61;vascript&colon;alert(1)",
            "jav&#x09;ascript:alert(1)",
            "vbscript:x",
            "data:text/html,<script>alert(1)</script>",
            "file:///etc/passwd",
            "tel:123",
            "page2.html",
            "/other",
            "//evil.example/",
            "",
            "?q=1",
        ] {
            refused(&format!("<a href=\"{href}\">x</a>"), IssueKind::BadScheme);
        }
    }

    #[test]
    fn meta_refresh_is_redirect() {
        refused(
            "<meta http-equiv=\"refresh\" content=\"0;url=https://evil.example\">",
            IssueKind::Redirect,
        );
        refused("<META HTTP-EQUIV=Refresh CONTENT=0>", IssueKind::Redirect);
        refused(
            "<body><meta http-equiv=\" refresh \" content=1></body>",
            IssueKind::Redirect,
        );
    }
}

mod css {
    use super::*;

    #[test]
    fn import_and_namespace_are_css_import() {
        refused("<style>@import url(x.css);</style>", IssueKind::CssImport);
        refused(
            "<style>@import 'x.css' screen;</style>",
            IssueKind::CssImport,
        );
        refused(
            "<style>a{color:red} @import url(x.css);</style>",
            IssueKind::CssImport,
        );
        refused(
            "<style>@media print { @import 'x.css'; }</style>",
            IssueKind::CssImport,
        );
        refused("<style>@IMPORT url(x.css);</style>", IssueKind::CssImport);
        refused(
            "<style>@\\69mport url(x.css);</style>",
            IssueKind::CssImport,
        );
        refused(
            "<style>@namespace svg url(http://www.w3.org/2000/svg);</style>",
            IssueKind::CssImport,
        );
        refused_files(
            &page("<link rel=stylesheet href=a.css>").with("a.css", b"@import 'b.css';"),
            IssueKind::CssImport,
        );
    }

    #[test]
    fn setting_vam_variables_is_reserved_variable() {
        refused(
            "<style>a{--vam-brand: red}</style>",
            IssueKind::ReservedVariable,
        );
        refused(
            "<style>:root{--VAM-brand: red}</style>",
            IssueKind::ReservedVariable,
        );
        refused(
            "<p style=\"--vam-brand: red\">x</p>",
            IssueKind::ReservedVariable,
        );
        refused(
            "<style>@media all { a { --vam-space-m: 0 } }</style>",
            IssueKind::ReservedVariable,
        );
        refused("<style>@property --vam-brand { syntax: '<color>'; inherits: true; initial-value: red }</style>", IssueKind::ReservedVariable);
        let p = ok("<style>a{color: var(--vam-brand); --mine: 1}</style><p>x</p>");
        assert!(p.css.contains("var(--vam-brand)"));
    }

    #[test]
    fn important_in_a_style_attribute_is_css_parse() {
        refused(
            "<p style=\"color: red !important\">x</p>",
            IssueKind::CssParse,
        );
        refused(
            "<p style=\"color: red ! IMPORTANT\">x</p>",
            IssueKind::CssParse,
        );
        let p = ok("<style>p{color:red !important}</style><p style=\"color: blue\">x</p>");
        assert!(p.css.contains("!important"));
        assert_eq!(p.body, "<p style=\"color: #00f\">x</p>");
    }

    #[test]
    fn bad_css_is_css_parse() {
        refused("<style>a[{color:red}</style>", IssueKind::CssParse);
        refused("<style>}}{{</style>", IssueKind::CssParse);
        refused("<p style=\"color red\">x</p>", IssueKind::CssParse);
        refused("<p style=\"color: red; }{\">x</p>", IssueKind::CssParse);
    }

    #[test]
    fn local_css_is_inlined_in_source_order() {
        let files = page("<link rel=stylesheet href=a.css><link rel=stylesheet href=b.css><link rel=stylesheet href=a.css>")
            .with("a.css", b"a{color:red}")
            .with("b.css", b"b{color:blue}");
        let p = ok_files(&files);
        assert_eq!(
            p.css,
            "a {\n  color: red;\n}\n\nb {\n  color: #00f;\n}\n\na {\n  color: red;\n}\n"
        );
        assert!(p.body.is_empty());
    }

    #[test]
    fn style_blocks_are_not_in_the_body() {
        let p = ok("<p>a</p><style>p{margin:0}</style><p>b</p>");
        assert_eq!(p.body, "<p>a</p><p>b</p>");
        assert!(p.css.contains("margin: 0"));
    }

    #[test]
    fn script_in_css_is_refused() {
        refused(
            "<style>a{width: expression(alert(1))}</style>",
            IssueKind::CssParse,
        );
        refused(
            "<style>a{width: EXPRESSION(alert(1))}</style>",
            IssueKind::CssParse,
        );
        refused(
            "<p style=\"width: expression(alert(1))\">x</p>",
            IssueKind::CssParse,
        );
        refused(
            "<style>a{behavior: url(x.htc)}</style>",
            IssueKind::CssParse,
        );
        refused(
            "<style>a{-moz-binding: url(x.xml#xss)}</style>",
            IssueKind::CssParse,
        );
        refused("<style>a{-MOZ-BINDING: none}</style>", IssueKind::CssParse);
    }

    #[test]
    fn style_end_tag_cannot_break_out() {
        // html5ever ends the style at `</style>`, so the rest is page markup and gets checked.
        refused(
            "<style>a{content:\"</style><script>alert(1)</script>\"}</style>",
            IssueKind::ScriptNotAllowed,
        );
        // An escaped `<` that the CSS printer would write back raw.
        refused(
            "<style>a::after{content:\"\\3c/style><script>alert(1)<\\/script>\"}</style>",
            IssueKind::CssParse,
        );
        refused_files(
            &page("<link rel=stylesheet href=a.css>").with(
                "a.css",
                b"a::after{content:'</STYLE><img src=x onerror=alert(1)>'}",
            ),
            IssueKind::CssParse,
        );
    }

    #[test]
    fn every_loading_url_form_is_judged() {
        for css in [
            "a{background: url(https://evil.example/a)}",
            "a{background: URL(\"https://evil.example/a\")}",
            "a{background: u\\72l(https://evil.example/a)}",
            "a{background-image: image-set(\"https://evil.example/a.png\" 1x)}",
            "a{background-image: -webkit-image-set(url(https://evil.example/a.png) 1x)}",
            "a{--x: image-set(\"https://evil.example/a.png\" 1x); background: var(--x)}",
            "a{--x: url(https://evil.example/a)}",
            "a{unknown-prop: url(https://evil.example/a)}",
            "a{mask: src(\"https://evil.example/a\")}",
            "a{cursor: url(https://evil.example/c.cur), auto}",
            "a{list-style: url(https://evil.example/a)}",
            "a{border-image: url(https://evil.example/a) 30}",
            "a{content: url(https://evil.example/a)}",
            "a{filter: url(https://evil.example/f.svg#x)}",
            "@property --x { syntax: '<url>'; inherits: false; initial-value: url(https://evil.example/d) }",
            "@font-face{font-family:X;src:url(https://evil.example/f.woff2) format('woff2')}",
            "@font-feature-values Font { @styleset { nice: 1 } } a{background:url(https://evil.example/)}",
            "@unknown url(https://evil.example/u) { a { b: c } }",
            "@media print { a { background: url(https://evil.example/m) } }",
            "a { & b { background: url(https://evil.example/n) } }",
        ] {
            refused(&format!("<style>{css}</style>"), IssueKind::OutsideAddress);
        }
    }

    #[test]
    fn id_urls_and_gradients_are_allowed() {
        let p = ok("<style>rect{clip-path: url(#c); fill: url(#g)} a{background: linear-gradient(red, blue)}</style><p>x</p>");
        assert!(p.css.contains("url(\"#c\")"));
    }
    #[test]
    fn vam_cascade_layers_are_reserved_layer() {
        // PP-R78: a page layer named vam or vam.* could outrank vam.locked (PP-R17).
        for css in [
            "@layer vam { a { color: red !important } }",
            "@layer vam.locked { a { color: red } }",
            "@layer VAM { a { color: red } }",
            "@LAYER Vam.Locked { a { color: red } }",
            "@layer v\\61m { a { color: red } }",
            "@layer \\76 am { a { color: red } }",
            "@l\\61yer vam { a { color: red } }",
            "@layer  vam . locked { a { color: red } }",
            "@layer /* x */ vam/**/.locked { a { color: red } }",
            "@layer vam;",
            "@layer vam\\.locked;",
            "@layer x, vam;",
            "@layer x,vam.locked { }",
            "@media screen { @layer vam { a { color: red } } }",
            "@import url(x.css) layer(vam);",
            "@import 'x.css' layer( VAM.locked );",
        ] {
            refused(&format!("<style>{css}</style>"), IssueKind::ReservedLayer);
        }
        refused_files(
            &page("<link rel=stylesheet href=a.css>").with("a.css", b"@layer vam{a{color:red}}"),
            IssueKind::ReservedLayer,
        );
        let p = ok("<style>@layer base, vamp, x.vam; @layer base { a { color: red } } @layer vampire { b { color: blue } }</style><p>x</p>");
        assert!(p.css.contains("@layer base"), "{}", p.css);
    }

    #[test]
    fn attr_is_refused() {
        // attr() can build a URL from an attribute: image-set(attr(data-x type(<url>)) 1x).
        for html in [
            "<style>a{background-image:image-set(attr(data-x type(<url>)) 1x)}</style>",
            "<style>a::after{content:attr(title)}</style>",
            "<style>a{width:ATTR(data-w px)}</style>",
            "<style>a{width:\\61ttr(data-w px)}</style>",
            "<style>a{--x: calc(1px + attr(data-w px))}</style>",
            "<svg><rect fill=\"attr(data-f type(&lt;color&gt;))\"/></svg>",
            "<p style=\"background-image:image-set(attr(data-x type(&lt;url&gt;)) 1x)\" data-x=\"https://evil.example/a.png\">x</p>",
        ] {
            refused(html, IssueKind::CssParse);
        }
        refused_files(
            &page("<link rel=stylesheet href=a.css>")
                .with("a.css", b"a::after{content:attr(title)}"),
            IssueKind::CssParse,
        );
        let e = errors(&page("<style>a::after{content:attr(title)}</style>"));
        assert!(e.iter().any(|i| i.message.contains("`attr()`")), "{e:?}");
    }

    #[test]
    fn css_nesting_is_capped_before_parsing() {
        let open = |n: usize, o: &str| o.repeat(n);
        // 32 blocks deep is fine; 33 is TooDeep.
        ok(&format!(
            "<style>{}a{{color:red}}{}</style>",
            open(31, "@media all{"),
            open(31, "}")
        ));
        refused(
            &format!(
                "<style>{}a{{color:red}}{}</style>",
                open(32, "@media all{"),
                open(32, "}")
            ),
            IssueKind::TooDeep,
        );
        // Braces in strings, comments and escapes are not blocks.
        ok(&format!(
            "<style>a::after{{content:\"{}\"}} /* {} */ .b\\{{{{}}{}</style><p>x</p>",
            open(100, "{"),
            open(100, "{"),
            "b{color:red}"
        ));
    }
}

mod reserved {
    use super::*;

    #[test]
    fn data_vam_attributes_from_4_3_are_kept() {
        let body = "<section data-vam-screen=\"one\"><button data-vam-go=\"two\">go</button><button data-vam-toggle=\"x\">t</button>\
            <table data-vam-sort=\"\"><tbody><tr><td>1</td></tr></tbody></table><input data-vam-filter=\"t\" aria-label=\"f\"><img data-vam-logo=\"\" alt=\"logo\"></section>";
        let p = ok(&doc(body));
        assert_eq!(p.body, body);
    }

    #[test]
    fn data_vam_message_is_kept() {
        let body = "<form data-vam-action=\"a.b\"><button>go</button><p data-vam-message=\"\"></p></form><p data-vam-message=\"\"></p>";
        let p = ok(&doc(body));
        assert_eq!(p.body, body);
    }

    #[test]
    fn other_data_vam_attributes_are_reserved_attribute() {
        refused("<p data-vam-run=\"x\">x</p>", IssueKind::ReservedAttribute);
        refused("<p data-vam-=\"x\">x</p>", IssueKind::ReservedAttribute);
    }

    /// TD-R52: only a page drawn from Blocks has the button that opens a chat.
    #[test]
    fn the_ask_button_is_refused_outside_blocks() {
        for attr in ["data-vam-ask", "data-vam-ask-name", "DATA-VAM-ASK"] {
            let html = doc(&format!("<p>a</p>\n<button {attr}=\"start 3\">x</button>"));
            let issues = errors(&page(&html));
            let issue = &issues[0];
            assert_eq!(issue.kind, IssueKind::ReservedAttribute, "{attr}");
            let line = html[..html.find("<button").unwrap()].matches('\n').count() + 1;
            assert_eq!(issue.line as usize, line, "{attr}");
            assert!(issue.fix.contains("Ask(label, text)"), "{}", issue.fix);
        }
    }

    /// TA-R175: no source writes the mark of an approvers-only button.
    #[test]
    fn only_vam_marks_an_approvers_only_button() {
        let html = doc("<form data-vam-action=\"a\" data-vam-approvers=\"true\">x</form>");
        let files = page(&html);
        let issues = errors(&files);
        assert_eq!(issues[0].kind, IssueKind::ReservedAttribute);
        assert!(issues[0].fix.contains("page.json"), "{}", issues[0].fix);
        let drawn = CleanOptions {
            drawn: true,
            ..CleanOptions::default()
        };
        let page = clean("index.html", &files, &drawn).unwrap();
        assert!(page.body.contains("data-vam-approvers"), "{}", page.body);
    }

    /// AL-R301: the marks of pop-ups and filters.
    #[test]
    fn only_a_drawn_page_may_open_boxes() {
        for attr in [
            "data-vam-open=\"x\"",
            "data-vam-close",
            "data-vam-pick=\"x\"",
            "data-vam-is=\"x\"",
            "data-vam-none",
            "DATA-VAM-OPEN=\"x\"",
        ] {
            let html = doc(&format!("<p>a</p><button {attr}>x</button>"));
            let files = page(&html);
            let issues = errors(&files);
            assert_eq!(issues[0].kind, IssueKind::ReservedAttribute, "{attr}");
            assert!(issues[0].fix.contains("Dialog"), "{}", issues[0].fix);
            let drawn = CleanOptions {
                drawn: true,
                ..CleanOptions::default()
            };
            let page = clean("index.html", &files, &drawn).unwrap();
            let kept = attr.to_lowercase();
            assert!(page.body.contains(&kept), "{}", page.body);
        }
    }

    /// FA-R320: the mark of a form that asks first is VAM's, and its action is listed as any other.
    #[test]
    fn only_a_drawn_page_has_a_form_that_asks() {
        let html = doc("<form data-vam-asks=\"remove\"><button>x</button></form>");
        let files = page(&html);
        assert_eq!(errors(&files)[0].kind, IssueKind::ReservedAttribute);
        let drawn = CleanOptions {
            drawn: true,
            ..CleanOptions::default()
        };
        let cleaned = clean("index.html", &files, &drawn).unwrap();
        assert!(cleaned.body.contains("data-vam-asks=\"remove\""));
        assert_eq!(cleaned.actions, vec!["remove"]);
        let bad = page(&doc("<form data-vam-asks=\"a b\"></form>"));
        assert!(clean("index.html", &bad, &drawn).is_err());
    }

    /// FA-R388: the page script marks a new screen with it, so an agent's own HTML can't.
    #[test]
    fn the_opening_mark_is_not_for_agents() {
        for attr in ["data-vam-opening", "DATA-VAM-OPENING=\"x\""] {
            refused(&format!("<p {attr}>x</p>"), IssueKind::ReservedAttribute);
            let html = doc("<p>x</p>").replacen("<html", &format!("<html {attr}"), 1);
            // On the root no attribute of this kind is taken at all.
            assert!(!errors(&page(&html)).is_empty(), "{attr}");
        }
    }

    #[test]
    fn names_near_the_reserved_ones_are_free() {
        refused("<p DATA-VAM-EVAL=\"x\">x</p>", IssueKind::ReservedAttribute);
        ok("<p data-vamish=\"x\" data-x.y=\"1\">x</p>");
    }

    #[test]
    fn action_names_are_checked_and_listed() {
        let p = ok("<form data-vam-action=\"invoice.approve\"><button data-vam-action=\"a_b-c.9\">x</button></form><button data-vam-action=\"invoice.approve\">y</button>");
        assert_eq!(p.actions, vec!["invoice.approve", "a_b-c.9"]);
        let long_ok = format!("a{}", "b".repeat(63));
        ok(&format!("<button data-vam-action=\"{long_ok}\">x</button>"));
        for bad in [
            "Invoice",
            "9go",
            "",
            "a b",
            "a/b",
            "é",
            " a",
            &format!("a{}", "b".repeat(64)),
        ] {
            refused(
                &format!("<button data-vam-action=\"{bad}\">x</button>"),
                IssueKind::BadActionName,
            );
        }
    }

    #[test]
    fn data_vam_href_written_by_hand_is_checked() {
        ok("<a data-vam-href=\"https://example.com\">x</a>");
        refused(
            "<a data-vam-href=\"javascript:alert(1)\">x</a>",
            IssueKind::BadScheme,
        );
        refused(
            "<a href=\"#a\" data-vam-href=\"https://example.com\">x</a>",
            IssueKind::ReservedAttribute,
        );
    }
}

mod logo {
    use super::*;

    #[test]
    fn logo_without_src_is_kept() {
        let p = ok("<img data-vam-logo alt=\"Acme\">");
        assert_eq!(p.body, "<img data-vam-logo=\"\" alt=\"Acme\">");
    }

    #[test]
    fn logo_with_src_is_refused() {
        refused_files(
            &page("<img data-vam-logo alt=a src=a.png>").with("a.png", PNG_BYTES),
            IssueKind::ReservedAttribute,
        );
        refused(
            "<img data-vam-logo alt=a src=\"data:image/png;base64,iVBORw0KGgo=\">",
            IssueKind::ReservedAttribute,
        );
    }
}

/// Hostile inputs: each is refused with the right kind, and nothing of it reaches a clean page.
mod hostile {
    use super::*;

    #[test]
    fn table() {
        let cases: &[(&str, IssueKind)] = &[
            ("<ScRiPt>alert(1)</sCrIpT>", IssueKind::ScriptNotAllowed),
            ("<script/src=x></script>", IssueKind::ScriptNotAllowed),
            ("<scr<script>ipt>alert(1)</script>", IssueKind::ElementNotAllowed),
            ("<!--<script>--><p>x</p><script>alert(1)</script>", IssueKind::ScriptNotAllowed),
            ("<p><!--><img src=x onerror=alert(1)>--></p>", IssueKind::EventAttribute),
            ("<img alt=a src=x.png onerror=alert(1)>", IssueKind::EventAttribute),
            ("<img alt=a src=x.png ONERROR=alert(1)>", IssueKind::EventAttribute),
            ("<img alt=a src=\"x.png\"/onerror=alert(1)>", IssueKind::EventAttribute),
            ("<svg><animate onbegin=alert(1) attributeName=x dur=1s>", IssueKind::EventAttribute),
            ("<a href=\"jav&#x09;ascript:alert(1)\">x</a>", IssueKind::BadScheme),
            ("<a href=\"&#0000106&#0000097&#0000118&#0000097&#0000115&#0000099&#0000114&#0000105&#0000112&#0000116&#0000058alert(1)\">x</a>", IssueKind::BadScheme),
            ("<a href=\"\u{1}javascript:alert(1)\">x</a>", IssueKind::BadScheme),
            ("<img alt=a src=\"data:image/svg+xml;utf8,<svg onload=alert(1)>\">", IssueKind::EventAttribute),
            ("<p style=\"background:url(javascript:alert(1))\">x</p>", IssueKind::CssParse),
            ("<p style=\"background:url('javascript:alert(1)')\">x</p>", IssueKind::OutsideAddress),
            ("<p style=\"background:url(&quot;https://evil.example&quot;)\">x</p>", IssueKind::OutsideAddress),
            ("<p style=\"background:url(data:text/html;base64,PHNjcmlwdD4=)\">x</p>", IssueKind::AssetType),
            ("<style>@import 'https://evil.example/x.css';</style>", IssueKind::CssImport),
            ("<style>@font-face{font-family:x;src:url(//evil.example/f.woff2)}</style>", IssueKind::OutsideAddress),
            ("<style>a{background:url(\"\\68ttps://evil.example\")}</style>", IssueKind::OutsideAddress),
            ("<svg><foreignObject><iframe src=x></iframe></foreignObject></svg>", IssueKind::ElementNotAllowed),
            ("<svg><script href=\"https://evil.example/x.js\"/></svg>", IssueKind::ScriptNotAllowed),
            ("<base href=\"https://evil.example/\"><img alt=a src=a.png>", IssueKind::ElementNotAllowed),
            ("<meta http-equiv=\"refresh\" content=\"0; url=javascript:alert(1)\">", IssueKind::Redirect),
            ("<meta http-equiv=\"set-cookie\" content=\"a=b\">", IssueKind::ElementNotAllowed),
            ("<iframe srcdoc=\"<script>alert(1)</script>\"></iframe>", IssueKind::ElementNotAllowed),
            ("<object data=\"javascript:alert(1)\"></object>", IssueKind::ElementNotAllowed),
            ("<embed src=\"https://evil.example/x.swf\">", IssueKind::ElementNotAllowed),
            ("<form action=\"https://evil.example/\"><input name=a aria-label=a></form>", IssueKind::AttributeNotAllowed),
            ("<form><input type=submit formaction=\"javascript:alert(1)\"></form>", IssueKind::AttributeNotAllowed),
            ("<a href=\"#x\" xlink:href=\"javascript:alert(1)\">x</a>", IssueKind::AttributeNotAllowed),
            ("<svg><use xlink:href=\"https://evil.example/s.svg#a\"/></svg>", IssueKind::OutsideAddress),
            ("<svg><use href=\"data:image/svg+xml;base64,PHN2Zz48L3N2Zz4=#a\"/></svg>", IssueKind::OutsideAddress),
            ("<img alt=a srcset=\"https://evil.example/a.png 1x\">", IssueKind::AttributeNotAllowed),
            ("<noscript><p title=\"</noscript><img src=x onerror=alert(1)>\"></noscript>", IssueKind::ElementNotAllowed),
            ("<math><mtext><table><mglyph><style><img src=x onerror=alert(1)>", IssueKind::ElementNotAllowed),
            ("<svg></p><style><a id=\"</style><img src=1 onerror=alert(1)>\">", IssueKind::EventAttribute),
            ("<template><script>alert(1)</script></template>", IssueKind::ElementNotAllowed),
            ("<div><template shadowrootmode=open><script>alert(1)</script></template></div>", IssueKind::ElementNotAllowed),
            ("<select><selectedcontent></selectedcontent><option>x</option></select>", IssueKind::ElementNotAllowed),
            ("<p is=\"x-evil\">x</p>", IssueKind::AttributeNotAllowed),
            ("<p data-vam-exec=\"rm\">x</p>", IssueKind::ReservedAttribute),
            ("<button data-vam-action=\"../../admin\">x</button>", IssueKind::BadActionName),
        ];
        for (html, kind) in cases {
            let files = page(html).with("x.png", PNG_BYTES).with("a.png", PNG_BYTES);
            match run(&files) {
                Ok(p) => panic!("{html}: expected {kind:?}, got a clean page {p:#?}"),
                Err(issues) => {
                    let kinds: Vec<IssueKind> = issues.iter().map(|i| i.kind).collect();
                    assert!(
                        kinds.contains(kind),
                        "{html}: expected {kind:?}, got {kinds:?}"
                    );
                }
            }
        }
    }

    #[test]
    fn quoted_markup_in_attributes_stays_text() {
        let p = ok("<p title=\"</p><script>alert(1)</script>\">x</p>");
        assert_eq!(
            p.body,
            "<p title=\"&lt;/p&gt;&lt;script&gt;alert(1)&lt;/script&gt;\">x</p>"
        );
        let p = ok("<textarea aria-label=t><script>alert(1)</script></textarea>");
        assert_eq!(
            p.body,
            "<textarea aria-label=\"t\">&lt;script&gt;alert(1)&lt;/script&gt;</textarea>"
        );
    }

    #[test]
    fn comment_and_cdata_tricks_leave_only_text() {
        // In HTML, `<![CDATA[` opens a bogus comment that ends at the first `>`; the rest is text.
        let p = ok("<p><![CDATA[<script>alert(1)</script>]]></p>");
        assert_eq!(p.body, "<p>alert(1)]]&gt;</p>");
        // In SVG, CDATA is text: it is escaped on the way out, never markup.
        let p = ok("<svg><![CDATA[</svg><script>alert(1)</script>]]></svg>");
        assert_eq!(
            p.body,
            "<svg>&lt;/svg&gt;&lt;script&gt;alert(1)&lt;/script&gt;</svg>"
        );
    }

    #[test]
    fn clean_output_holds_no_script_vectors() {
        // A page with every kept feature; its output must contain none of the dangerous forms.
        let html = doc("<a href=\"https://example.com\">l</a><svg><rect fill=\"url(#g)\"/></svg><p style=\"color:red\" data-x=\"y\">t</p><img alt=a src=a.png>");
        let p = ok_files(&page(&html).with("a.png", PNG_BYTES));
        let out = format!("{}{}", p.body, p.css).to_ascii_lowercase();
        for bad in [
            "<script",
            "javascript:",
            " on",
            " href=\"http",
            "src=\"http",
            "<iframe",
            "<base",
            "<meta",
        ] {
            assert!(!out.contains(bad), "{bad} in {out}");
        }
    }

    /// Deep CSS overflowed the parser's stack and aborted the process (`catch_unwind` cannot
    /// catch that). Each case runs on a 2 MiB thread, the tokio blocking-pool default.
    #[test]
    fn deep_css_is_refused_without_overflowing_a_small_stack() {
        let cases: Vec<(&str, Files)> = vec![
            (
                "rules",
                page(&format!("<style>{}</style>", "a{".repeat(1000) + "}")),
            ),
            (
                "nested rules closed",
                page(&format!(
                    "<style>{}{}</style>",
                    "a{".repeat(1000),
                    "}".repeat(1000)
                )),
            ),
            (
                "@media",
                page(&format!("<style>{}</style>", "@media x{".repeat(1000))),
            ),
            (
                "@supports",
                page(&format!(
                    "<style>{}</style>",
                    "@supports (a:b){".repeat(1000)
                )),
            ),
            (
                "parentheses",
                page(&format!("<style>a{{width:{}}}</style>", "(".repeat(5000))),
            ),
            (
                "functions",
                page(&format!(
                    "<style>a{{width:{}1px</style>",
                    "calc(".repeat(5000)
                )),
            ),
            (
                "custom property",
                page(&format!("<style>a{{--x:{}}}</style>", "[".repeat(5000))),
            ),
            (
                "style attribute",
                page(&format!(
                    "<p style=\"width:{}1px\">x</p>",
                    "calc(".repeat(5000)
                )),
            ),
            (
                "linked file",
                page("<link rel=stylesheet href=a.css>")
                    .with("a.css", "a{".repeat(5000).as_bytes()),
            ),
            // A bad url() swallows a quote, so the braces after it are real blocks.
            (
                "bad url",
                page(&format!(
                    "<style>a{{background:url(a\"){}</style>",
                    "{".repeat(5000)
                )),
            ),
        ];
        for (name, files) in cases {
            let handle = std::thread::Builder::new()
                .stack_size(2 * 1024 * 1024)
                .spawn(move || kinds_of(&files))
                .unwrap();
            let kinds = handle.join().unwrap();
            assert!(
                kinds.contains(&IssueKind::TooDeep),
                "{name}: expected TooDeep, got {kinds:?}"
            );
        }
    }

    #[test]
    fn nesting_and_size_limits_hold_on_hostile_input() {
        refused(
            &format!("{}<script>x</script>", "<div>".repeat(40)),
            IssueKind::TooDeep,
        );
        refused(&"<svg>".repeat(50), IssueKind::TooDeep);
        refused(&"<table><tr><td>".repeat(20), IssueKind::TooDeep);
        let many_attrs = format!(
            "<p {}>x</p>",
            (0..2000)
                .map(|i| format!("data-a{i}=x"))
                .collect::<Vec<_>>()
                .join(" ")
        );
        ok(&many_attrs);
    }
}
