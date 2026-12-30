//! BK-R31, R17, R24, R26, R60, R62 to R65, R68, R69, R73, R74, R81 to R92.

use super::*;
use std::fs;

/// `n` statements of the shape `sN = Text("x")` plus a root that uses the first.
fn many_statements(n: usize) -> String {
    let mut s = String::from("root = Page(\"T\", [s0])\n");
    for i in 0..n.saturating_sub(1) {
        s.push_str(&format!("s{i} = Text(\"x\")\n"));
    }
    s
}

/// A chain of `n` nested Columns, the innermost holding a Text.
fn nested(n: usize) -> String {
    let mut s = String::from("root = Page(\"T\", [c1])\n");
    for i in 1..n {
        s.push_str(&format!("c{i} = Column([c{}])\n", i + 1));
    }
    s.push_str(&format!("c{n} = Text(\"x\")\n"));
    s
}

/// Page of `outer` copies of a Column that holds `inner` Texts (references expanded on paint).
fn wide(outer: usize, inner: usize) -> String {
    let texts = vec!["Text(\"x\")"; inner].join(", ");
    let cols = vec!["a"; outer].join(", ");
    format!("root = Page(\"T\", [{cols}])\na = Column([{texts}])\n")
}

/// BK-R31
mod check {
    use super::*;

    #[test]
    fn a_good_program_returns_the_checked_program_with_its_warnings() {
        let src = "root = Page(\"T\", [Text(data.name)])\nspare = Text(\"x\")\n";
        let c = card(src).expect("checked");
        assert_eq!(c.program.stmts.len(), 2);
        assert_eq!(c.kind, Kind::Card);
        assert_eq!(c.warnings.len(), 1);
        assert_eq!(c.warnings[0].code.as_str(), "unused");
        assert_eq!(c.warnings[0].severity, crate::blocks::Severity::Warning);
        assert_eq!(c.catalog_digest.len(), 64);
        assert!(c.actions.is_empty());
    }

    #[test]
    fn a_bad_program_returns_the_issues_found() {
        let f =
            card("root = Page(\"T\", [Hedding(\"x\"), Text(data.nope)])\n").expect_err("failed");
        let codes: Vec<&str> = f.issues.iter().map(|i| i.code.as_str()).collect();
        assert_eq!(codes, ["unknown_component", "bad_path"]);
        assert_eq!(f.omitted, 0);
    }

    #[test]
    fn the_public_entry_reads_page_json_and_snapshot_json() {
        let m = json!({"format": "blocks/1", "actions": {"approve": {"input": {"id": {"type": "integer", "required": true}}}}});
        let snap = json!({"rows": [{"id": 1, "note": "a"}]});
        let src = "root = Page(\"T\", [Table(data.rows, [Col(\"A\", item.note)], actions: [Button(\"Go\", \"approve\", values: {id: item.id})])])\n";
        let c = crate::blocks::check(src, Some(&m), Some(&snap), &CheckOptions::new(Kind::App))
            .expect("checked");
        assert_eq!(c.actions, ["approve"]);
        assert!(c.schema.is_some());
    }

    #[test]
    fn the_same_program_gives_the_same_answer_every_time() {
        let src = "root = Page(\"T\", [Text(data.nope), Hedding(\"x\")])\n";
        assert_eq!(card(src), card(src));
    }
}

/// BK-R63, R81, R82, R83
mod app_caps {
    use super::*;

    fn app_run(src: &str) -> Res {
        run(src, Kind::App, None, Some(schema()))
    }

    #[test]
    fn a_page_over_64_kib_is_too_many_before_parsing() {
        // not valid Blocks at all: only the size check can have fired
        let junk = "$".repeat(64 * 1024 + 1);
        let f = app_run(&junk).expect_err("failed");
        assert_eq!(f.issues.len(), 1);
        assert_eq!(f.issues[0].code.as_str(), "too_many");
        assert!(f.issues[0].message.contains("65537 bytes"));
        assert!(app_run(&format!(
            "# {}\nroot = Page(\"T\", [Text(\"x\")])\n",
            "x".repeat(64 * 1024 - 60)
        ))
        .is_ok());
    }

    #[test]
    fn over_400_statements_is_too_many() {
        assert_code(&app_run(&many_statements(401)), "too_many");
        let ok = app_run(&many_statements(400));
        assert!(!error_codes(&ok).contains(&"too_many"));
    }

    #[test]
    fn over_2000_painted_components_is_too_many_with_references_expanded() {
        let r = app_run(&wide(60, 60));
        assert_code(&r, "too_many");
        assert!(issue(&r, "too_many").message.contains("2000"));
        assert_ok(&app_run(&wide(30, 60)));
    }

    #[test]
    fn deeply_shared_references_cannot_blow_up_the_check() {
        // 2^15 paints if expanded fully; the cap stops it
        let mut s = String::from("root = Page(\"T\", [a1])\n");
        for i in 1..15 {
            s.push_str(&format!("a{i} = Row([a{}, a{}])\n", i + 1, i + 1));
        }
        s.push_str("a15 = Text(\"x\")\n");
        assert_code(&app_run(&s), "too_many");
    }

    #[test]
    fn nesting_deeper_than_16_is_too_deep() {
        // root Page is level 1, so 15 Columns plus a Text is exactly 17 levels
        assert_ok(&app_run(&nested(15)));
        assert_code(&app_run(&nested(16)), "too_deep");
        assert_code(&app_run(&nested(40)), "too_deep");
    }

    #[test]
    fn hostile_bracket_nesting_is_refused_not_overflowed() {
        let src = format!(
            "root = Page(\"T\", {}Text(\"x\"){})\n",
            "[".repeat(5000),
            "]".repeat(5000)
        );
        assert_code(&app_run(&src), "too_deep");
    }
}

/// BK-R64, R84, R85, R83 (card)
mod card_caps {
    use super::*;

    #[test]
    fn a_page_over_16_kib_is_too_many_before_parsing() {
        let junk = "$".repeat(16 * 1024 + 1);
        let f = card(&junk).expect_err("failed");
        assert_eq!(f.issues.len(), 1);
        assert_eq!(f.issues[0].code.as_str(), "too_many");
        assert!(f.issues[0].message.contains("card limit is 16384"));
        // the same size is fine for an app page
        assert!(run(
            &format!(
                "# {}\nroot = Page(\"T\", [Text(\"x\")])\n",
                "x".repeat(20_000)
            ),
            Kind::App,
            None,
            Some(schema())
        )
        .is_ok());
    }

    #[test]
    fn over_80_statements_is_too_many() {
        assert_code(&card(&many_statements(81)), "too_many");
        assert!(!error_codes(&card(&many_statements(80))).contains(&"too_many"));
    }

    #[test]
    fn over_400_painted_components_is_too_many() {
        let r = card(&wide(10, 40));
        assert_code(&r, "too_many");
        assert!(issue(&r, "too_many").message.contains("400"));
        assert_ok(&card(&wide(9, 40)));
    }

    #[test]
    fn nesting_deeper_than_16_is_too_deep() {
        assert_code(&card(&nested(16)), "too_deep");
        assert_ok(&card(&nested(15)));
    }
}

/// BK-R65, R86, R87, R88, R89, R90, R91, R92
mod item_caps {
    use super::*;

    fn texts(n: usize) -> String {
        vec!["Text(\"x\")"; n].join(", ")
    }

    #[test]
    fn a_children_list_is_capped_at_60_in_an_app_and_40_in_a_card() {
        assert_code(
            &card(&format!("root = Page(\"T\", [{}])\n", texts(41))),
            "too_many",
        );
        assert_ok(&card(&format!("root = Page(\"T\", [{}])\n", texts(40))));
        assert_code(
            &run(
                &format!("root = Page(\"T\", [{}])\n", texts(61)),
                Kind::App,
                None,
                Some(schema()),
            ),
            "too_many",
        );
        assert_ok(&run(
            &format!("root = Page(\"T\", [{}])\n", texts(60)),
            Kind::App,
            None,
            Some(schema()),
        ));
    }

    #[test]
    fn one_string_over_2000_chars_is_too_many() {
        let r = card(&format!(
            "root = Page(\"T\", [Text(\"{}\")])\n",
            "a".repeat(2001)
        ));
        assert_code(&r, "too_many");
        assert!(r.err().unwrap().issues[0]
            .message
            .contains("2001 characters"));
        assert_ok(&card(&format!(
            "root = Page(\"T\", [Text(\"{}\")])\n",
            "a".repeat(2000)
        )));
    }

    #[test]
    fn a_table_over_12_columns_is_too_many() {
        let cols = |n: usize| {
            (0..n)
                .map(|_| "Col(\"A\", item.note)")
                .collect::<Vec<_>>()
                .join(", ")
        };
        assert_code(
            &card(&format!(
                "root = Page(\"T\", [Table(data.rows, [{}])])\n",
                cols(13)
            )),
            "too_many",
        );
        assert_ok(&card(&format!(
            "root = Page(\"T\", [Table(data.rows, [{}])])\n",
            cols(12)
        )));
    }

    #[test]
    fn a_table_over_3_row_actions_is_too_many() {
        let btns = |n: usize| {
            (0..n)
                .map(|_| "Button(\"Go\", \"approve\", values: {id: item.id})")
                .collect::<Vec<_>>()
                .join(", ")
        };
        let src = |n: usize| {
            format!(
                "root = Page(\"T\", [Table(data.rows, [Col(\"A\", item.note)], actions: [{}])])\n",
                btns(n)
            )
        };
        assert_code(&app(&src(4), &petty_manifest()), "too_many");
        assert!(!error_codes(&app(&src(3), &petty_manifest())).contains(&"too_many"));
    }

    #[test]
    fn a_form_over_32_fields_is_too_many() {
        let input: serde_json::Map<String, Value> = (0..40)
            .map(|i| (format!("f{i}"), json!({"type": "string"})))
            .collect();
        let m = json!({"format": "blocks/1", "actions": {"go": {"input": input}}});
        let fields = |n: usize| {
            (0..n)
                .map(|i| format!("Input(\"f{i}\", \"F\")"))
                .collect::<Vec<_>>()
                .join(", ")
        };
        let src = |n: usize| format!("root = Page(\"T\", [Form(\"go\", [{}])])\n", fields(n));
        assert_code(&app(&src(33), &m), "too_many");
        assert_ok(&app(&src(32), &m));
    }

    #[test]
    fn an_effects_name_reads_values_not_input() {
        // OA-R5: a Button or Form may name an outside action; its fields are the `values`.
        let m = json!({"format": "blocks/1",
            "actions": {"add": {"input": {"by": {"type": "integer"}}}},
            "effects": {"mark_done": {"label": "Mark done",
                "tool": {"connection": "linear", "name": "save_issue"},
                "args": {"id": "{ticket}"},
                "values": {"ticket": {"type": "string", "required": true}}}}});
        let page = |body: &str| format!("root = Page(\"T\", [{body}])\n");
        assert_ok(&app(
            &page("Form(\"mark_done\", [Input(\"ticket\", \"Ticket\")])"),
            &m,
        ));
        assert_ok(&app(
            &page("Button(\"Done\", \"mark_done\", values: {ticket: \"ENG-1\"})"),
            &m,
        ));
        // A name outside `values`, a wrong type and a missing required value are refused.
        assert_code(
            &app(
                &page("Button(\"Done\", \"mark_done\", values: {by: 1})"),
                &m,
            ),
            "field_not_in_action",
        );
        assert_code(
            &app(
                &page("Button(\"Done\", \"mark_done\", values: {ticket: 3})"),
                &m,
            ),
            "field_type",
        );
        assert_code(
            &app(&page("Button(\"Done\", \"mark_done\")"), &m),
            "missing_field",
        );
        assert_code(
            &app(&page("Button(\"Done\", \"nope\")"), &m),
            "unknown_action",
        );
    }

    #[test]
    fn tabs_over_8_are_too_many() {
        let tabs = |n: usize| {
            (0..n)
                .map(|_| "Tab(\"t\", [Text(\"x\")])")
                .collect::<Vec<_>>()
                .join(", ")
        };
        assert_code(
            &card(&format!("root = Page(\"T\", [Tabs([{}])])\n", tabs(9))),
            "too_many",
        );
        assert_ok(&card(&format!(
            "root = Page(\"T\", [Tabs([{}])])\n",
            tabs(8)
        )));
    }

    #[test]
    fn a_chart_over_6_series_is_too_many() {
        let ys = |n: usize| (0..n).map(|_| "\"amount\"").collect::<Vec<_>>().join(", ");
        assert_code(
            &card(&format!(
                "root = Page(\"T\", [BarChart(data.rows, \"when\", [{}])])\n",
                ys(7)
            )),
            "too_many",
        );
        assert_ok(&card(&format!(
            "root = Page(\"T\", [BarChart(data.rows, \"when\", [{}])])\n",
            ys(6)
        )));
    }

    #[test]
    fn page_json_over_32_actions_in_an_app_or_8_in_a_card_is_too_many() {
        let actions = |n: usize| -> Value {
            let m: serde_json::Map<String, Value> = (0..n)
                .map(|i| (format!("a{i}"), json!({"input": {}})))
                .collect();
            json!({"format": "blocks/1", "actions": m})
        };
        let src = "root = Page(\"T\", [Text(\"x\")])\n";
        assert_code(
            &run(src, Kind::App, Some(&actions(33)), Some(schema())),
            "too_many",
        );
        assert!(
            !error_codes(&run(src, Kind::App, Some(&actions(32)), Some(schema())))
                .contains(&"too_many")
        );
        assert_code(
            &run(src, Kind::Card, Some(&actions(9)), Some(schema())),
            "too_many",
        );
        assert!(
            !error_codes(&run(src, Kind::Card, Some(&actions(8)), Some(schema())))
                .contains(&"too_many")
        );
    }
}

/// BK-R17
mod html_block {
    use super::*;

    fn html(frag: &str) -> Res {
        card(&format!("root = Page(\"T\", [Html(\"\"\"{frag}\"\"\")])\n"))
    }

    #[test]
    fn a_clean_fragment_with_css_passes() {
        assert_ok(&html(
            "<div class=\"x\"><p>Hello</p></div><style>.x { color: red; padding: 4px }</style>",
        ));
    }

    #[test]
    fn cleaner_issues_come_back_under_the_blocks_path() {
        let r =
            html("\n<div class=\"hero\" onclick=\"go()\">Hi</div>\n<script>alert(1)</script>\n");
        assert_code(&r, "html_invalid");
        let f = r.err().unwrap();
        let kinds: Vec<&str> = f.issues.iter().map(|i| i.message.as_str()).collect();
        assert!(
            kinds.iter().any(|m| m.starts_with("EventAttribute:")),
            "{kinds:?}"
        );
        assert!(
            kinds.iter().any(|m| m.starts_with("ScriptNotAllowed:")),
            "{kinds:?}"
        );
        assert!(
            f.issues.iter().all(|i| i.path == "/root/children/0/html"),
            "{:?}",
            f.issues
        );
    }

    #[test]
    fn cleaner_lines_are_mapped_back_into_the_program() {
        let r = html("\n<div>ok</div>\n<script>x</script>\n");
        let i = issue(&r, "html_invalid");
        // the Html literal starts on line 1; its third line is the script, so program line 3
        assert_eq!(i.line, 3, "{}", i.message);
    }

    #[test]
    fn outside_addresses_and_whole_documents_are_refused() {
        assert_code(
            &html("<img src=\"https://example.com/a.png\" alt=\"x\">"),
            "html_invalid",
        );
        assert_code(
            &html("<style>.a { background: url(https://example.com/a.png) }</style>"),
            "html_invalid",
        );
        assert_code(&html("<html><body>x</body></html>"), "html_invalid");
        assert_code(&html("</body><p>x</p>"), "html_invalid");
    }

    #[test]
    fn a_workspace_image_in_html_is_read_from_the_callers_files() {
        struct Files;
        impl crate::blocks::FileSource for Files {
            fn read(&self, path: &str, _max: usize) -> Result<Vec<u8>, vam_page::ReadError> {
                if path == "img/a.png" {
                    // a 1x1 PNG
                    Ok(vec![
                        0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a, 0, 0, 0, 0x0d, 0x49, 0x48,
                        0x44, 0x52, 0, 0, 0, 1, 0, 0, 0, 1, 8, 6, 0, 0, 0, 0x1f, 0x15, 0xc4, 0x89,
                        0, 0, 0, 0x0d, 0x49, 0x44, 0x41, 0x54, 0x78, 0x9c, 0x63, 0xf8, 0xff, 0xff,
                        0x3f, 0, 0x05, 0xfe, 0x02, 0xfe, 0xa7, 0x35, 0x81, 0x84, 0, 0, 0, 0, 0x49,
                        0x45, 0x4e, 0x44, 0xae, 0x42, 0x60, 0x82,
                    ])
                } else {
                    Err(vam_page::ReadError::Missing)
                }
            }
        }
        let src = |p: &str| {
            format!("root = Page(\"T\", [Html(\"\"\"<img src=\"{p}\" alt=\"a\">\"\"\")])\n")
        };
        let mut o = CheckOptions::new(Kind::Card);
        o.files = Some(&Files);
        assert!(check_with_schema(&src("img/a.png"), None, Some(schema()), &o).is_ok());
        let r = check_with_schema(&src("img/b.png"), None, Some(schema()), &o);
        assert_code(&r, "html_invalid");
        assert!(issue(&r, "html_invalid")
            .message
            .starts_with("AssetMissing:"));
    }
}

/// BK-R60 (check side)
mod html_static {
    use super::*;

    fn html(frag: &str) -> Res {
        card(&format!("root = Page(\"T\", [Html(\"\"\"{frag}\"\"\")])\n"))
    }

    #[test]
    fn any_data_vam_action_inside_html_is_refused() {
        for frag in [
            "<form data-vam-action=\"go\"><button>Go</button></form>",
            "<button data-vam-action=\"go\">Go</button>",
            "<div DATA-VAM-ACTION=\"go\">x</div>",
            "<div data-vam-sort=\"x\">x</div>",
        ] {
            let r = html(frag);
            assert_code(&r, "html_invalid");
            assert!(
                r.err()
                    .unwrap()
                    .issues
                    .iter()
                    .any(|i| i.message.starts_with("runtime_hook:")),
                "{frag}"
            );
        }
    }

    #[test]
    fn data_braces_in_html_are_not_filled_and_say_so() {
        let r = html("<p>{data.name}</p>");
        assert_ok(&r);
        assert_eq!(warning_codes(&r), ["html_static"]);
    }
}

/// BK-R62
mod html_cap {
    use super::*;

    fn big(n: usize) -> String {
        format!("<p>{}</p>", "x".repeat(n))
    }

    #[test]
    fn html_over_8_kib_in_a_card_is_too_many() {
        let ok = card(&format!(
            "root = Page(\"T\", [Html(\"\"\"{}\"\"\")])\n",
            big(8000)
        ));
        assert_ok(&ok);
        let r = card(&format!(
            "root = Page(\"T\", [Html(\"\"\"{}\"\"\")])\n",
            big(8200)
        ));
        assert_code(&r, "too_many");
        assert!(issue(&r, "too_many").message.contains("Html blocks total"));
    }

    #[test]
    fn html_totals_over_32_kib_in_an_app_page_are_too_many() {
        let two = |n: usize| {
            format!(
                "root = Page(\"T\", [Html(\"\"\"{}\"\"\"), Html(\"\"\"{}\"\"\")])\n",
                big(n),
                big(n)
            )
        };
        let sch = Some(schema());
        assert!(run(&two(15_000), Kind::App, None, sch.clone()).is_ok());
        assert_code(&run(&two(17_000), Kind::App, None, sch), "too_many");
        // the same total is refused in a card
        assert_code(&card(&two(5_000)), "too_many");
    }
}

/// BK-R68
mod issue_format {
    use super::*;

    #[test]
    fn an_issue_has_the_json_fields() {
        let r = card("root = Page(\"T\", [\n  Table(data.rows, [Col(\"A\", item.amont)]),\n])\n");
        let i = issue(&r, "bad_path").clone();
        let v = serde_json::to_value(&i).unwrap();
        assert_eq!(v["severity"], "error");
        assert_eq!(v["code"], "bad_path");
        assert_eq!(v["path"], "/root/children/0/columns/0/value");
        assert_eq!(v["line"], 2);
        assert_eq!(v["col"], 30);
        assert_eq!(v["message"], "item has no field 'amont'");
        assert!(v["fix"]
            .as_str()
            .unwrap()
            .starts_with("did you mean item.amount?"));
        let keys: Vec<&str> = v.as_object().unwrap().keys().map(String::as_str).collect();
        assert_eq!(keys.len(), 7, "{keys:?}");
    }

    #[test]
    fn the_text_form_is_one_line_per_issue() {
        let r = card("root = Page(\"T\", [\n  Table(data.rows, [Col(\"A\", item.amont)]),\n])\n");
        let t = issue(&r, "bad_path").to_text();
        // the field list follows the schema's own key order (alphabetical, or declared order when
        // serde_json keeps insertion order, as it does in a workspace build)
        let fields = schema()["properties"]["rows"]["items"]["properties"]
            .as_object()
            .unwrap()
            .keys()
            .cloned()
            .collect::<Vec<_>>()
            .join(", ");
        assert_eq!(
            t,
            format!("error page.blocks:2:30 /root/children/0/columns/0/value bad_path: item has no field 'amont'. Fix: did you mean item.amount? fields: {fields}")
        );
        assert_eq!(r.err().unwrap().to_text().lines().count(), 1);
    }

    #[test]
    fn positional_arguments_are_named_by_their_prop_in_the_path() {
        let r = card("root = Page(\"T\", [Stat(\"A\", data.nope)])\n");
        assert_eq!(issue(&r, "bad_path").path, "/root/children/0/value");
        let r = card("root = Page(\"T\", [Stat(label: \"A\", value: data.nope)])\n");
        assert_eq!(issue(&r, "bad_path").path, "/root/children/0/value");
    }

    #[test]
    fn only_codes_of_the_error_model_exist() {
        // the 41 codes of grammar.md section 15 (35 errors, 6 warnings counting `deprecated`)
        let codes = serde_json::to_value(crate::blocks::Code::Syntax).unwrap();
        assert_eq!(codes, "syntax");
        let all = [
            "syntax",
            "bad_string",
            "unterminated_string",
            "bad_name",
            "duplicate_name",
            "no_root",
            "root_not_page",
            "unknown_ref",
            "cycle",
            "too_deep",
            "unknown_component",
            "unknown_prop",
            "missing_prop",
            "duplicate_prop",
            "too_many_args",
            "positional_after_named",
            "wrong_type",
            "bad_token",
            "out_of_range",
            "unknown_function",
            "operator_not_allowed",
            "bad_path",
            "item_outside_rows",
            "nested_rows",
            "not_allowed_here",
            "unknown_action",
            "field_not_in_action",
            "missing_field",
            "field_type",
            "duplicate_field",
            "bad_url",
            "bad_asset",
            "html_invalid",
            "too_many",
            "unsupported_format",
            "unused",
            "unused_action",
            "not_required",
            "unchecked",
            "html_static",
            "deprecated",
        ];
        for c in all {
            let back: crate::blocks::Code =
                serde_json::from_value(json!(c)).unwrap_or_else(|_| panic!("{c}"));
            assert_eq!(back.as_str(), c);
        }
    }
}

/// BK-R69
mod issue_cap {
    use super::*;

    #[test]
    fn more_than_20_issues_return_the_first_20_and_count_the_rest() {
        let mut src = String::from("root = Page(\"T\", [");
        let n = 30;
        src.push_str(
            &(0..n)
                .map(|i| format!("h{i}"))
                .collect::<Vec<_>>()
                .join(", "),
        );
        src.push_str("])\n");
        for i in 0..n {
            src.push_str(&format!("h{i} = Hedding(\"x\")\n"));
        }
        let f = card(&src).expect_err("failed");
        assert_eq!(f.issues.len(), 20);
        assert_eq!(f.omitted, 10);
        assert!(f.to_text().ends_with("10 more not shown; fix these first"));
        let lines: Vec<u32> = f.issues.iter().map(|i| i.line).collect();
        let mut sorted = lines.clone();
        sorted.sort();
        assert_eq!(lines, sorted, "by line");
    }

    #[test]
    fn errors_come_before_warnings_and_warnings_never_block() {
        let mut src = String::from("root = Page(\"T\", [Hedding(\"x\")])\n");
        for i in 0..25 {
            src.push_str(&format!("spare{i} = Text(\"x\")\n"));
        }
        let f = card(&src).expect_err("failed");
        assert_eq!(f.issues[0].severity, crate::blocks::Severity::Error);
        assert_eq!(f.issues.len(), 20);
        assert_eq!(f.omitted, 6);
        assert!(f.issues[1..]
            .iter()
            .all(|i| i.severity == crate::blocks::Severity::Warning));
        // warnings alone do not block
        let only_warnings: String =
            std::iter::once("root = Page(\"T\", [Text(\"x\")])\n".to_string())
                .chain((0..25).map(|i| format!("spare{i} = Text(\"x\")\n")))
                .collect();
        let c = card(&only_warnings).expect("checked");
        assert_eq!(c.warnings.len(), 20);
        assert_eq!(c.warnings_omitted, 5);
    }
}

/// BK-R26
mod pure {
    use super::*;

    /// The checker's own files (not these tests) name no file, network, process, environment,
    /// clock or thread API, and run nothing as script.
    #[test]
    fn the_module_reads_no_file_network_process_environment_or_clock() {
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src/blocks");
        let banned = [
            "std::fs",
            "std::net",
            "std::process",
            "std::env",
            "std::thread",
            "SystemTime",
            "Instant",
            "tokio",
            "reqwest",
            "File::",
            "TcpStream",
            "Command::",
            "eval(",
            "unsafe ",
        ];
        let mut n = 0;
        for e in fs::read_dir(&dir).unwrap() {
            let p = e.unwrap().path();
            if p.extension().and_then(|x| x.to_str()) != Some("rs") {
                continue;
            }
            let text = fs::read_to_string(&p).unwrap();
            for b in banned {
                assert!(!text.contains(b), "{} uses {b}", p.display());
            }
            n += 1;
        }
        assert!(n >= 12, "found {n} files");
    }

    /// BK-R26, render side: `render.rs`, `format.rs`, `svg.rs` and `template.rs` are among the
    /// files the scan above reads, and `ago` takes its time from the theme only.
    #[test]
    fn the_render_files_are_scanned_and_the_only_time_is_theme_now() {
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src/blocks");
        for f in ["render.rs", "format.rs", "svg.rs", "template.rs"] {
            let text = fs::read_to_string(dir.join(f)).unwrap();
            for banned in ["::now(", "UNIX_EPOCH", "chrono", "std::time"] {
                assert!(!text.contains(banned), "{f} uses {banned}");
            }
        }
        let render = fs::read_to_string(dir.join("render.rs")).unwrap();
        assert!(render.contains("self.now"));
    }

    #[test]
    fn a_check_needs_no_files_and_leaves_no_trace() {
        let src = "root = Page(\"T\", [Text(data.name)])\n";
        let a = card(src);
        let b = card(src);
        assert_eq!(a, b);
    }
}

/// BK-R73
mod catalog_digest {
    use super::*;
    use sha2::{Digest, Sha256};

    #[test]
    fn it_is_the_sha256_of_the_catalog_file() {
        let bytes = fs::read(blocks_dir().join("catalog.json")).unwrap();
        let want: String = Sha256::digest(&bytes)
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect();
        assert_eq!(crate::blocks::catalog_digest(), want);
        assert_eq!(want.len(), 64);
        assert_ne!(want, crate::jig::catalog_digest());
    }

    #[test]
    fn a_successful_check_returns_it_with_the_checked_program() {
        let c = card("root = Page(\"T\", [Text(\"x\")])\n").unwrap();
        assert_eq!(c.catalog_digest, crate::blocks::catalog_digest());
    }

    #[test]
    fn the_catalog_file_reads_as_40_components() {
        let c = crate::blocks::catalog().expect("catalog");
        let all: Vec<_> = c.components.iter().filter(|c| !c.screens).collect();
        assert_eq!(all.len(), 40);
        assert_eq!(all.iter().filter(|c| c.painted).count(), 35);
        assert_eq!(c.formats.len(), 6);
    }
}

/// BK-R74
mod catalog_additive {
    use super::*;
    use crate::blocks::{parse_catalog, Catalog};

    fn frozen() -> Catalog {
        parse_catalog(&fs::read_to_string(blocks_dir().join("catalog.blocks-1.json")).unwrap())
            .unwrap()
    }

    fn is_prefix<T: PartialEq>(old: &[T], new: &[T]) -> bool {
        new.len() >= old.len() && old.iter().zip(new).all(|(a, b)| a == b)
    }

    /// Everything in the frozen `blocks/1` copy is still in the catalog, in the same order.
    /// Returns the first break found.
    fn broken(old: &Catalog, new: &Catalog) -> Option<String> {
        if !is_prefix(&old.tones, &new.tones) {
            return Some("tones".into());
        }
        if !is_prefix(&old.sizes, &new.sizes) {
            return Some("sizes".into());
        }
        if !is_prefix(&old.gaps, &new.gaps) {
            return Some("gaps".into());
        }
        if !is_prefix(&old.icons, &new.icons) {
            return Some("icons".into());
        }
        let old_names: Vec<&str> = old.components.iter().map(|c| c.name.as_str()).collect();
        let new_names: Vec<&str> = new.components.iter().map(|c| c.name.as_str()).collect();
        if !is_prefix(&old_names, &new_names) {
            return Some("component list".into());
        }
        for oc in &old.components {
            let nc = new.component(&oc.name)?;
            if oc.positional != nc.positional {
                return Some(format!("{} positional slots", oc.name));
            }
            if oc.painted != nc.painted || oc.field != nc.field || oc.placement != nc.placement {
                return Some(format!("{} placement", oc.name));
            }
            if !is_prefix(&oc.props, &nc.props) {
                return Some(format!("{} props", oc.name));
            }
        }
        let old_f: Vec<&str> = old.formats.iter().map(|f| f.name.as_str()).collect();
        let new_f: Vec<&str> = new.formats.iter().map(|f| f.name.as_str()).collect();
        if !is_prefix(&old_f, &new_f) {
            return Some("formats".into());
        }
        for of in &old.formats {
            let nf = new.format(&of.name)?;
            if !is_prefix(&of.args, &nf.args) || of.first != nf.first {
                return Some(format!("{} format", of.name));
            }
        }
        None
    }

    #[test]
    fn nothing_in_the_frozen_copy_is_removed_renamed_or_reordered() {
        let old = frozen();
        let new = crate::blocks::catalog().unwrap();
        assert_eq!(broken(&old, new), None);
    }

    #[test]
    fn the_test_notices_removed_renamed_reordered_and_changed_entries() {
        let old = frozen();
        let mut c = old.clone();
        // additive changes are fine
        c.tones.push("brand".into());
        c.components.push(old.components[0].clone());
        c.components.last_mut().unwrap().name = "Callout".into();
        c.components[0].props.push(crate::blocks::PropSpec {
            name: "extra".into(),
            ty: crate::blocks::PropType::Bool,
            required: false,
            default: None,
            screens: false,
        });
        assert_eq!(broken(&old, &c), None);
        // removing a token, a component, a prop; renaming; reordering; changing a slot or a default
        let mut c = old.clone();
        c.tones.remove(0);
        assert_eq!(broken(&old, &c).as_deref(), Some("tones"));
        let with_icons = crate::blocks::catalog().unwrap();
        let mut c = with_icons.clone();
        c.icons.swap(0, 1);
        assert_eq!(broken(with_icons, &c).as_deref(), Some("icons"));
        let mut c = old.clone();
        c.components.remove(3);
        assert_eq!(broken(&old, &c).as_deref(), Some("component list"));
        let mut c = old.clone();
        c.components[8].props.remove(1);
        assert_eq!(broken(&old, &c).as_deref(), Some("Text props"));
        let mut c = old.clone();
        c.components[8].props[1].name = "colour".into();
        assert_eq!(broken(&old, &c).as_deref(), Some("Text props"));
        let mut c = old.clone();
        c.components[8].props.swap(1, 2);
        assert_eq!(broken(&old, &c).as_deref(), Some("Text props"));
        let mut c = old.clone();
        c.components[9].positional.swap(0, 1);
        assert_eq!(broken(&old, &c).as_deref(), Some("Stat positional slots"));
        let mut c = old.clone();
        c.components[8].props[2].default = Some(json!("large"));
        assert_eq!(broken(&old, &c).as_deref(), Some("Text props"));
        let mut c = old.clone();
        c.components.swap(0, 1);
        assert_eq!(broken(&old, &c).as_deref(), Some("component list"));
        let mut c = old.clone();
        c.formats.remove(0);
        assert_eq!(broken(&old, &c).as_deref(), Some("formats"));
    }
}

/// BK-R24
mod jig_unchanged {
    /// The Jig digest (moved only by a change under `spec/jig/`); the catalog for Blocks lives outside it.
    const JIG_DIGEST: &str = "ded32cd00478d9380c5e181c67e3a61b95e10bb4b1a6daaa152cce0ffb91d830";

    #[test]
    fn blocks_leaves_the_jig_digest_alone() {
        assert_eq!(crate::jig::catalog_digest(), JIG_DIGEST);
    }
}
