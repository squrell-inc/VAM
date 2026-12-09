//! BK-R3, R75, R33, R34, R7, R76, R35, R36, R39, R5, R40, R44, R49.

use super::*;

const OK: &str = "root = Page(\"T\", [Text(\"hi\")])\n";

/// BK-R3
mod parse {
    use super::*;

    #[test]
    fn accepts_statements_and_comments() {
        assert_ok(&card(
            "# a comment\nroot = Page(\"T\", [a]) # trailing\n// slashes too\na = Text(\"x\")\n",
        ));
    }

    #[test]
    fn a_statement_may_span_lines_inside_brackets() {
        assert_ok(&card(
            "root = Page(\n  \"T\",\n  [\n    Text(\"x\"),\n  ],\n)\n",
        ));
    }

    #[test]
    fn refuses_any_other_line_with_syntax() {
        for bad in [
            "root = Page(\"T\", [Text(\"x\")])\nText(\"loose\")\n",
            "root = Page(\"T\", [Text(\"x\")])\n42\n",
            "root: Page(\"T\", [Text(\"x\")])\n",
            "root Page(\"T\", [Text(\"x\")])\n",
            "root = Page(\"T\", [Text(\"x\")]) extra\n",
        ] {
            assert_code(&card(bad), "syntax");
        }
    }

    #[test]
    fn the_first_syntax_error_stops_the_parse() {
        let r = card("root = Page(\"T\", [Text(\"x\")]\nb = ;\nc = ;\n");
        let n = error_codes(&r).len();
        assert_eq!(n, 1, "{:?}", r.err().map(|f| f.to_text()));
    }

    #[test]
    fn no_root_is_refused() {
        assert_code(&card("page = Page(\"T\", [Text(\"x\")])\n"), "no_root");
        assert_code(&card(""), "no_root");
    }

    #[test]
    fn name_equals_null_is_not_a_statement_outside_a_patch() {
        assert_code(
            &card("root = Page(\"T\", [Text(\"x\")])\nold = null\n"),
            "syntax",
        );
    }
}

/// BK-R33
pub(super) mod root {
    use super::*;

    #[test]
    fn root_must_be_a_page_call() {
        assert_code(
            &card("root = Section(\"T\", [Text(\"x\")])\n"),
            "root_not_page",
        );
        assert_code(&card("root = Text(\"x\")\n"), "root_not_page");
        assert_ok(&card(OK));
    }

    #[test]
    fn page_is_only_allowed_as_root() {
        let r = card("root = Page(\"T\", [Page(\"inner\", [Text(\"x\")])])\n");
        assert_code(&r, "not_allowed_here");
    }
}

/// BK-R34
mod duplicate_names {
    use super::*;

    #[test]
    fn a_name_defined_twice_is_refused() {
        let r = card("root = Page(\"T\", [a])\na = Text(\"1\")\na = Text(\"2\")\n");
        assert_code(&r, "duplicate_name");
        assert!(issue(&r, "duplicate_name").message.contains("line 2"));
    }
}

/// BK-R7
mod cycles {
    use super::*;

    #[test]
    fn names_that_refer_to_each_other_are_refused() {
        let r = card("root = Page(\"T\", [a])\na = Column([b])\nb = Column([a])\n");
        assert_code(&r, "cycle");
    }

    #[test]
    fn a_name_that_refers_to_itself_is_refused() {
        assert_code(&card("root = Page(\"T\", [a])\na = Column([a])\n"), "cycle");
        assert_code(&card("root = Page(\"T\", [a])\na = b\nb = a\n"), "cycle");
    }

    #[test]
    fn a_shared_name_is_not_a_cycle() {
        assert_ok(&card(
            "root = Page(\"T\", [a, b])\na = Column([c])\nb = Column([c])\nc = Text(\"x\")\n",
        ));
    }
}

/// BK-R76
mod unknown_refs {
    use super::*;

    #[test]
    fn a_name_used_but_never_defined_is_refused_with_the_nearest() {
        let r = card("root = Page(\"T\", [kpis])\nkpi = Text(\"x\")\n");
        assert_code(&r, "unknown_ref");
        assert!(issue(&r, "unknown_ref").fix.contains("kpi"));
    }
}

/// BK-R35
mod lexer {
    use super::*;

    fn first(src: &str) -> crate::blocks::Issue {
        let r = card(src);
        r.expect_err("failed").issues[0].clone()
    }

    #[test]
    fn single_quotes_are_refused_with_a_hint() {
        let i = first("root = Page('T', [Text(\"x\")])\n");
        assert_eq!(i.code.as_str(), "bad_string");
        assert!(i.fix.contains("\"text\""));
        assert_eq!((i.line, i.col), (1, 13));
    }

    #[test]
    fn semicolons_are_refused() {
        let i = first("root = Page(\"T\", [Text(\"x\")]);\n");
        assert_eq!(i.code.as_str(), "syntax");
        assert!(i.message.contains(';'));
    }

    #[test]
    fn a_missing_comma_is_refused() {
        let i = first("root = Page(\"T\" [Text(\"x\")])\n");
        assert_eq!(i.code.as_str(), "syntax");
        assert!(i.fix.contains("comma"));
    }

    #[test]
    fn a_bad_escape_is_refused() {
        let i = first("root = Page(\"a\\qb\", [Text(\"x\")])\n");
        assert_eq!(i.code.as_str(), "bad_string");
        assert!(i.message.contains("\\q"));
        assert_ok(&card(
            "root = Page(\"a\\n\\t\\\"\\\\\\/\\u00e9\", [Text(\"x\")])\n",
        ));
    }

    #[test]
    fn an_unterminated_string_is_refused() {
        assert_eq!(
            first("root = Page(\"T, [Text(\"x\")])\n").code.as_str(),
            "unterminated_string"
        );
        assert_eq!(
            first("a = \"\"\"never closed\n").code.as_str(),
            "unterminated_string"
        );
    }

    #[test]
    fn a_name_outside_the_pattern_is_refused() {
        for bad in ["Root", "_x", &format!("a{}", "b".repeat(40))] {
            let i = first(&format!(
                "{bad} = Text(\"x\")\nroot = Page(\"T\", [Text(\"x\")])\n"
            ));
            assert_eq!(i.code.as_str(), "bad_name", "{bad}");
            assert!(!i.fix.is_empty());
        }
        assert_eq!(first("data = Text(\"x\")\n").code.as_str(), "bad_name");
        assert_ok(&card(&format!(
            "a{} = Text(\"x\")\nroot = Page(\"T\", [a{}])\n",
            "b".repeat(39),
            "b".repeat(39)
        )));
    }

    #[test]
    fn dollar_at_and_single_ampersand_are_refused_with_hints() {
        assert_eq!(first("root = Page(\"T\", [$x])\n").code.as_str(), "syntax");
        assert_eq!(first("root = Page(\"T\", [@x])\n").code.as_str(), "syntax");
        assert!(
            first("root = Page(\"T\", [Text(\"x\", when: true & false)])\n")
                .fix
                .contains("&&")
        );
    }
}

/// BK-R36
mod arguments {
    use super::*;

    #[test]
    fn positional_arguments_fill_required_props_in_order() {
        assert_ok(&card("root = Page(\"T\", [Stat(\"A\", data.open)])\n"));
        assert_ok(&card(
            "root = Page(\"T\", [Stat(label: \"A\", value: data.open)])\n",
        ));
        assert_ok(&card(
            "root = Page(\"T\", [Stat(\"A\", value: data.open, hint: \"h\")])\n",
        ));
    }

    #[test]
    fn a_positional_after_a_named_argument_is_refused() {
        let r = card("root = Page(\"T\", [Stat(label: \"A\", data.open)])\n");
        assert_code(&r, "positional_after_named");
    }

    #[test]
    fn too_many_positionals_are_refused_with_the_signature() {
        let r = card("root = Page(\"T\", [Stat(\"A\", data.open, \"hint\")])\n");
        assert_code(&r, "too_many_args");
        assert!(issue(&r, "too_many_args")
            .fix
            .contains("Stat(label, value, delta:"));
    }

    #[test]
    fn an_optional_prop_cannot_be_positional() {
        // `Heading(text; level)`: the second positional would be `level`, which is optional.
        assert_code(
            &card("root = Page(\"T\", [Heading(\"A\", 2)])\n"),
            "too_many_args",
        );
    }

    #[test]
    fn a_prop_given_twice_and_a_missing_prop_are_refused() {
        assert_code(
            &card("root = Page(\"T\", [Heading(\"A\", text: \"B\")])\n"),
            "duplicate_prop",
        );
        assert_code(&card("root = Page(\"T\", [Stat(\"A\")])\n"), "missing_prop");
        assert_code(
            &card("root = Page(\"T\", [Section([Text(\"x\")])])\n"),
            "missing_prop",
        );
    }
}

/// BK-R39
mod values {
    use super::*;

    #[test]
    fn literals_lists_maps_paths_and_formats_are_accepted() {
        assert_ok(&card(
            "root = Page(\"T\", [\n  Stat(\"A\", data.open),\n  Stat(\"B\", 3),\n  Stat(\"C\", money(data.total, \"USD\")),\n  Badge(data.name, tone: {a: \"success\", _: \"muted\"}),\n  Progress(data.total, max: 10),\n])\n",
        ));
        assert_ok(&card("root = Page(\"T\", [Stat(\"A\", -3.5)])\n"));
    }

    #[test]
    fn anything_else_is_refused() {
        assert_code(
            &card("root = Page(\"T\", [Stat(\"A\", [1, 2])])\n"),
            "wrong_type",
        );
        assert_code(
            &card("root = Page(\"T\", [Stat(\"A\", Text(\"x\"))])\n"),
            "not_allowed_here",
        );
        assert_code(
            &card("root = Page(\"T\", [Stat(\"A\", {a: 1})])\n"),
            "wrong_type",
        );
        assert_code(
            &card("root = Page(\"T\", [Stat(\"A\", sum(data.total))])\n"),
            "unknown_function",
        );
        assert_code(
            &card("root = Page(\"T\", [Stat(\"A\", data)])\n"),
            "bad_path",
        );
        assert_code(
            &card("root = Page(\"T\", [Stat(\"A\", money(1, 2, 3))])\n"),
            "wrong_type",
        );
        assert_code(
            &card("root = Page(\"T\", [Stat(\"A\", money(data.name))])\n"),
            "wrong_type",
        );
    }

    #[test]
    fn a_list_read_as_a_value_is_refused() {
        assert_code(
            &card("root = Page(\"T\", [Stat(\"A\", data.rows)])\n"),
            "wrong_type",
        );
        assert_code(
            &card("root = Page(\"T\", [Stat(\"A\", data.owner)])\n"),
            "wrong_type",
        );
    }

    #[test]
    fn a_children_list_holds_components() {
        assert_code(&card("root = Page(\"T\", [\"text\"])\n"), "wrong_type");
        assert_code(&card("root = Page(\"T\", Text(\"x\"))\n"), "wrong_type");
        assert_code(&card("root = Page(\"T\", [])\n"), "wrong_type");
    }
}

/// BK-R5
mod no_state {
    use super::*;

    #[test]
    fn dollar_names_are_refused() {
        for bad in [
            "$count = 0\nroot = Page(\"T\", [Text(\"x\")])\n",
            "root = Page(\"T\", [Text($count)])\n",
            "root = Page(\"T\", [Text(\"x\", when: $open)])\n",
        ] {
            let r = card(bad);
            assert_code(&r, "syntax");
            assert!(issue(&r, "syntax").message.contains("$state"));
        }
    }
}

/// BK-R40
mod operators {
    use super::*;

    #[test]
    fn arithmetic_ternary_and_comparison_outside_when_are_refused() {
        for bad in [
            "root = Page(\"T\", [Stat(\"A\", data.open + 1)])\n",
            "root = Page(\"T\", [Stat(\"A\", data.open * data.total)])\n",
            "root = Page(\"T\", [Stat(\"A\", data.paused ? 1 : 2)])\n",
            "root = Page(\"T\", [Stat(\"A\", data.open == 1)])\n",
            "root = Page(\"T\", [Stat(\"A\", !data.paused)])\n",
            "root = Page(\"T\", [Text(\"x\", tone: data.open > 1)])\n",
        ] {
            let r = card(bad);
            assert_code(&r, "operator_not_allowed");
            assert!(
                issue(&r, "operator_not_allowed").fix.contains("snapshot"),
                "{bad}"
            );
        }
    }

    #[test]
    fn operators_are_allowed_in_when() {
        assert_ok(&card(
            "root = Page(\"T\", [Text(\"x\", when: data.open > 0 && !data.paused || data.name == \"a\"), Text(\"y\", when: (data.open >= 1))])\n",
        ));
    }

    #[test]
    fn arithmetic_inside_when_is_refused() {
        assert_code(
            &card("root = Page(\"T\", [Text(\"x\", when: data.open + 1 > 2)])\n"),
            "operator_not_allowed",
        );
    }
}

/// BK-R44, R77 (check side), R78 (check side)
pub(super) mod interpolation {
    use super::*;

    #[test]
    fn paths_and_format_calls_are_allowed_in_braces() {
        assert_ok(&card(
            "root = Page(\"Trip to {data.name}\", [Text(\"{data.open} open, {money(data.total)}, {date(data.due)}\"), Text(\"{{literal}}\")], subtitle: \"{data.owner.first}\")\n",
        ));
    }

    #[test]
    fn anything_else_in_braces_is_refused() {
        for bad in [
            "{data.open + 1}",
            "{foo}",
            "{\"x\"}",
            "{data.open",
            "data.open}",
            "{}",
            "{Text(\"x\")}",
            "{data.open ? 1 : 2}",
        ] {
            let r = card(&format!(
                "root = Page(\"T\", [Text(\"{}\")])\n",
                bad.replace('"', "\\\"")
            ));
            assert_code(&r, "bad_string");
        }
    }

    #[test]
    fn paths_in_braces_are_checked_against_the_schema() {
        assert_code(
            &card("root = Page(\"T\", [Text(\"{data.nope}\")])\n"),
            "bad_path",
        );
        assert_code(
            &card("root = Page(\"T\", [Text(\"{item.x}\")])\n"),
            "item_outside_rows",
        );
        assert_code(
            &card("root = Page(\"T\", [Text(\"{data.rows}\")])\n"),
            "wrong_type",
        );
        assert_code(
            &card("root = Page(\"T\", [Text(\"{sum(data.total)}\")])\n"),
            "unknown_function",
        );
    }
}

/// BK-R49
mod no_indexing {
    use super::*;

    #[test]
    fn indexing_a_list_is_syntax_with_the_zero_hint() {
        let r = card("root = Page(\"T\", [Text(data.rows[0])])\n");
        assert_code(&r, "syntax");
        assert!(issue(&r, "syntax").message.contains("[ ]"));
        assert!(issue(&r, "syntax").fix.contains("[0]"));
    }
}
