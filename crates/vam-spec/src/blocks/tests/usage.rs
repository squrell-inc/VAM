//! BK-R11, R37, R38, R42, R46, R47, R48, R79, R19, R72.

use super::*;

/// BK-R37
mod components {
    use super::*;

    #[test]
    fn the_40_names_are_the_catalog() {
        let names: Vec<&str> = crate::blocks::catalog()
            .unwrap()
            .components
            .iter()
            .filter(|c| !c.screens)
            .map(|c| c.name.as_str())
            .collect();
        assert_eq!(
            names,
            [
                "Page",
                "Section",
                "Row",
                "Column",
                "Grid",
                "Tabs",
                "Tab",
                "Heading",
                "Text",
                "Stat",
                "Badge",
                "Progress",
                "KeyValue",
                "Image",
                "Link",
                "Table",
                "Col",
                "List",
                "BarChart",
                "LineChart",
                "PieChart",
                "Form",
                "Input",
                "Number",
                "Select",
                "Date",
                "Toggle",
                "Button",
                "Html",
                "Nav",
                "Screen",
                "Card",
                "Icon",
                "Avatar",
                "Banner",
                "Ask",
                "Filter",
                "Detail",
                "Menu",
                "Dialog"
            ]
        );
    }

    #[test]
    fn an_unknown_component_is_refused_with_the_nearest_name() {
        let r = card("root = Page(\"T\", [Hedding(\"x\")])\n");
        assert_code(&r, "unknown_component");
        assert!(issue(&r, "unknown_component").fix.contains("use Heading"));
    }

    #[test]
    fn known_aliases_are_named() {
        let r = card("root = Page(\"T\", [Stack([Text(\"x\")])])\n");
        assert!(issue(&r, "unknown_component").fix.contains("use Column"));
        let r = card("root = Page(\"T\", [Metric(\"x\", 1)])\n");
        assert!(issue(&r, "unknown_component").fix.contains("use Stat"));
    }
}

/// BK-R11
mod props {
    use super::*;

    #[test]
    fn an_unknown_prop_is_refused_never_dropped() {
        let r = card("root = Page(\"T\", [Text(\"x\", tonee: \"info\")])\n");
        assert_code(&r, "unknown_prop");
        assert!(issue(&r, "unknown_prop").fix.contains("did you mean tone"));
        assert_eq!(issue(&r, "unknown_prop").path, "/root/children/0/tonee");
    }

    #[test]
    fn a_prop_of_the_wrong_type_is_refused() {
        assert_code(
            &card("root = Page(\"T\", [Heading(\"x\", level: \"big\")])\n"),
            "wrong_type",
        );
        assert_code(
            &card("root = Page(\"T\", [Heading(\"x\", level: 7)])\n"),
            "out_of_range",
        );
        assert_code(
            &card("root = Page(\"T\", [Heading(\"x\", level: 1.5)])\n"),
            "wrong_type",
        );
        assert_code(
            &card("root = Page(\"T\", [Section(\"x\", [Text(\"y\")], collapsed: \"yes\")])\n"),
            "wrong_type",
        );
        assert_code(
            &card("root = Page(\"T\", [Progress(money(data.total))])\n"),
            "wrong_type",
        );
        assert_code(
            &card("root = Page(\"T\", [Progress(data.name)])\n"),
            "wrong_type",
        );
        assert_code(
            &card("root = Page(\"T\", [Row([Text(\"x\")], align: \"middle\")])\n"),
            "bad_token",
        );
        assert_code(
            &card("root = Page(\"T\", [Table(data.rows, [Col(\"A\", item.note)], limit: 500)])\n"),
            "out_of_range",
        );
    }

    #[test]
    fn a_chart_with_a_wrong_names_count_is_refused() {
        let r = card("root = Page(\"T\", [LineChart(data.rows, \"when\", [\"amount\", \"id\"], names: [\"One\"])])\n");
        assert_code(&r, "wrong_type");
    }

    #[test]
    fn a_stat_tone_is_one_plain_tone_never_a_map() {
        assert_code(
            &card("root = Page(\"T\", [Stat(\"A\", data.open, tone: {x: \"danger\"})])\n"),
            "wrong_type",
        );
    }

    #[test]
    fn span_is_only_for_a_direct_child_of_grid() {
        assert_ok(&card(
            "root = Page(\"T\", [Grid([Text(\"x\", span: 2)])])\n",
        ));
        assert_code(
            &card("root = Page(\"T\", [Column([Text(\"x\", span: 2)])])\n"),
            "not_allowed_here",
        );
    }
}

/// BK-R38
mod placement {
    use super::*;

    #[test]
    fn tab_outside_tabs_is_refused() {
        assert_code(
            &card("root = Page(\"T\", [Tab(\"x\", [Text(\"y\")])])\n"),
            "not_allowed_here",
        );
        assert_ok(&card(
            "root = Page(\"T\", [Tabs([Tab(\"x\", [Text(\"y\")])])])\n",
        ));
    }

    #[test]
    fn col_outside_table_columns_is_refused() {
        assert_code(
            &card("root = Page(\"T\", [Col(\"x\", data.name)])\n"),
            "not_allowed_here",
        );
        assert_code(
            &card("root = Page(\"T\", [Table(data.rows, [Text(\"x\")])])\n"),
            "not_allowed_here",
        );
    }

    #[test]
    fn a_field_outside_a_form_is_refused() {
        assert_code(
            &card("root = Page(\"T\", [Input(\"note\", \"Note\")])\n"),
            "not_allowed_here",
        );
        assert_code(
            &card("root = Page(\"T\", [Form(\"a\", [Text(\"x\")])])\n"),
            "not_allowed_here",
        );
    }

    #[test]
    fn button_or_form_inside_a_form_is_refused() {
        let m = json!({"format": "blocks/1", "actions": {"a": {"input": {}}}});
        let r = app(
            "root = Page(\"T\", [Form(\"a\", [Button(\"x\", \"a\")])])\n",
            &m,
        );
        assert_code(&r, "not_allowed_here");
        let r = app(
            "root = Page(\"T\", [Form(\"a\", [Form(\"a\", [Input(\"n\", \"N\")])])])\n",
            &m,
        );
        assert_code(&r, "not_allowed_here");
    }

    #[test]
    fn a_table_list_or_chart_inside_a_row_template_is_refused() {
        let r = card(
            "root = Page(\"T\", [List(data.rows, Table(data.rows, [Col(\"A\", item.note)]))])\n",
        );
        assert_code(&r, "nested_rows");
        let r = card(
            "root = Page(\"T\", [List(data.rows, BarChart(data.rows, \"when\", \"amount\"))])\n",
        );
        assert_code(&r, "nested_rows");
        assert_ok(&card(
            "root = Page(\"T\", [List(data.rows, Text(\"{item.note}\"))])\n",
        ));
    }

    #[test]
    fn a_table_cell_is_a_value_or_badge_link_progress_text() {
        assert_ok(&card("root = Page(\"T\", [Table(data.rows, [Col(\"A\", Badge(item.status)), Col(\"B\", Progress(item.amount)), Col(\"C\", Link(\"x\", \"https://example.com\")), Col(\"D\", Text(item.note))])])\n"));
        assert_code(
            &card("root = Page(\"T\", [Table(data.rows, [Col(\"A\", Stat(\"a\", 1))])])\n"),
            "not_allowed_here",
        );
    }

    #[test]
    fn tabs_hold_only_tab() {
        assert_code(
            &card("root = Page(\"T\", [Tabs([Text(\"x\")])])\n"),
            "not_allowed_here",
        );
    }
}

/// BK-R42
mod when_types {
    use super::*;

    #[test]
    fn an_ordering_operator_on_a_non_number_is_refused() {
        assert_code(
            &card("root = Page(\"T\", [Text(\"x\", when: data.name > \"a\")])\n"),
            "wrong_type",
        );
        assert_code(
            &card("root = Page(\"T\", [Text(\"x\", when: data.paused < 1)])\n"),
            "wrong_type",
        );
        assert_ok(&card("root = Page(\"T\", [Text(\"x\", when: data.open >= 1), Text(\"y\", when: data.total < 2.5)])\n"));
    }

    #[test]
    fn sides_of_different_known_types_are_refused() {
        assert_code(
            &card("root = Page(\"T\", [Text(\"x\", when: data.name == 3)])\n"),
            "wrong_type",
        );
        assert_code(
            &card("root = Page(\"T\", [Text(\"x\", when: data.open == data.name)])\n"),
            "wrong_type",
        );
        assert_ok(&card(
            "root = Page(\"T\", [Text(\"x\", when: data.open == data.total)])\n",
        ));
        assert_ok(&card(
            "root = Page(\"T\", [Text(\"x\", when: data.name == null)])\n",
        ));
    }

    #[test]
    fn when_reads_item_inside_rows() {
        assert_ok(&card("root = Page(\"T\", [List(data.rows, Text(\"{item.note}\", when: item.status == \"open\"))])\n"));
        assert_code(
            &card("root = Page(\"T\", [Text(\"x\", when: item.done)])\n"),
            "item_outside_rows",
        );
    }
}

/// BK-R46
mod tokens {
    use super::*;

    #[test]
    fn a_wrong_tone_size_or_gap_is_refused_with_the_nearest_token() {
        let r = card("root = Page(\"T\", [Text(\"x\", tone: \"red\")])\n");
        assert_code(&r, "bad_token");
        assert!(issue(&r, "bad_token").fix.contains("\"danger\""));
        let r = card("root = Page(\"T\", [Text(\"x\", size: \"lg\")])\n");
        assert!(issue(&r, "bad_token").fix.contains("\"large\""));
        let r = card("root = Page(\"T\", [Row([Text(\"x\")], gap: \"smal\")])\n");
        assert!(issue(&r, "bad_token").fix.contains("\"small\""));
    }

    #[test]
    fn every_token_is_accepted() {
        for t in [
            "neutral", "accent", "muted", "info", "success", "warning", "danger",
        ] {
            assert_ok(&card(&format!("root = Page(\"T\", [Text(\"x\", tone: \"{t}\"), Badge(\"b\", tone: {{a: \"{t}\", _: \"muted\"}})])\n")));
        }
        for t in ["small", "medium", "large"] {
            assert_ok(&card(&format!("root = Page(\"T\", [Text(\"x\", size: \"{t}\"), Row([Text(\"x\")], gap: \"{t}\")])\n")));
        }
    }

    #[test]
    fn a_tone_map_value_is_checked() {
        assert_code(
            &card("root = Page(\"T\", [Badge(data.name, tone: {a: \"red\"})])\n"),
            "bad_token",
        );
    }

    #[test]
    fn the_catalog_tokens_match_the_tone_list() {
        let c = crate::blocks::catalog().unwrap();
        let mut a = c.tones.clone();
        let mut b: Vec<String> = crate::blocks::TONES.iter().map(|s| s.to_string()).collect();
        a.sort();
        b.sort();
        assert_eq!(a, b);
    }
}

/// BK-R47
mod colour_props {
    use super::*;

    #[test]
    fn colour_like_props_are_unknown_prop_with_the_token_fix() {
        for prop in [
            "color: \"red\"",
            "style: \"x\"",
            "class: \"big\"",
            "width: 3",
            "font: \"mono\"",
            "background: \"b\"",
            "textColor: \"red\"",
        ] {
            let r = card(&format!("root = Page(\"T\", [Text(\"x\", {prop})])\n"));
            assert_code(&r, "unknown_prop");
            let fix = &issue(&r, "unknown_prop").fix;
            assert!(
                fix.contains("use tone: neutral|accent|muted|info|success|warning|danger"),
                "{prop}: {fix}"
            );
        }
        let r = card("root = Page(\"T\", [Column([Text(\"x\")], color: \"red\")])\n");
        assert!(issue(&r, "unknown_prop").fix.contains("no styling props"));
    }
}

/// BK-R48
pub(super) mod item_scope {
    use super::*;

    #[test]
    fn item_outside_rows_is_refused() {
        let r = card("root = Page(\"T\", [Text(item.note)])\n");
        assert_code(&r, "item_outside_rows");
        let r = card("root = Page(\"T\", [Stat(\"A\", item.amount)])\n");
        assert_code(&r, "item_outside_rows");
    }

    #[test]
    fn item_is_allowed_in_columns_actions_templates_and_chart_fields() {
        let m = json!({"format": "blocks/1", "actions": {"approve": {"input": {"id": {"type": "integer", "required": true}}}}});
        let r = app(
            "root = Page(\"T\", [t, l, c])\nt = Table(data.rows, [Col(\"A\", item.note)], actions: [Button(\"Go\", \"approve\", values: {id: item.id}, when: item.status == \"open\")])\nl = List(data.rows, Text(\"{item.note}\"))\nc = BarChart(data.rows, item.when, [item.amount, \"id\"])\n",
            &m,
        );
        assert_ok(&r);
    }

    #[test]
    fn the_same_statement_used_outside_rows_is_refused_there() {
        let r = card(
            "root = Page(\"T\", [cell, List(data.rows, cell)])\ncell = Text(\"{item.note}\")\n",
        );
        assert_code(&r, "item_outside_rows");
        assert_eq!(issue(&r, "item_outside_rows").path, "/cell/text");
    }

    #[test]
    fn a_missing_item_field_names_the_nearest_and_the_fields() {
        let r = card("root = Page(\"T\", [Table(data.rows, [Col(\"A\", item.amont)])])\n");
        let i = issue(&r, "bad_path");
        assert!(i.fix.contains("did you mean item.amount?"), "{}", i.fix);
        let listed: Vec<String> = crate::blocks::tests::schema()["properties"]["rows"]["items"]
            ["properties"]
            .as_object()
            .unwrap()
            .keys()
            .cloned()
            .collect();
        assert!(
            i.fix.contains(&format!("fields: {}", listed.join(", "))),
            "{}",
            i.fix
        );
        assert_eq!(i.path, "/root/children/0/columns/0/value");
    }
}

/// BK-R79
mod nested_rows {
    use super::*;

    #[test]
    fn rows_inside_rows_are_refused() {
        let r = card("root = Page(\"T\", [List(data.rows, List(item.sub, Text(\"x\")))])\n");
        assert_code(&r, "nested_rows");
        let r = card("root = Page(\"T\", [Table(item.sub, [Col(\"A\", item.x)])])\n");
        assert_code(&r, "nested_rows");
    }

    #[test]
    fn a_list_must_come_from_a_data_path() {
        assert_code(
            &card("root = Page(\"T\", [Table([1, 2], [Col(\"A\", item)])])\n"),
            "wrong_type",
        );
        assert_code(
            &card("root = Page(\"T\", [Table(data.name, [Col(\"A\", item)])])\n"),
            "wrong_type",
        );
    }
}

/// BK-R19
mod image {
    use super::*;
    use vam_page::{FileSource, ReadError};

    struct Files;
    impl FileSource for Files {
        fn read(&self, path: &str, _max: usize) -> Result<Vec<u8>, ReadError> {
            if path == "img/logo.png" {
                Ok(vec![1])
            } else {
                Err(ReadError::Missing)
            }
        }
    }

    #[test]
    fn anything_but_a_workspace_file_is_bad_asset() {
        for bad in [
            "https://example.com/a.png",
            "/etc/passwd",
            "../a.png",
            "img/../../a.png",
            "data:image/png;base64,AAAA",
            "",
            "a\\\\b.png",
            "javascript:x",
        ] {
            let r = card(&format!(
                "root = Page(\"T\", [Image(\"{bad}\", \"alt\")])\n"
            ));
            assert_code(&r, "bad_asset");
        }
        assert_code(
            &card("root = Page(\"T\", [Image(data.name, \"alt\")])\n"),
            "wrong_type",
        );
    }

    #[test]
    fn a_relative_path_is_accepted_and_looked_up_in_the_callers_files() {
        assert_ok(&card(
            "root = Page(\"T\", [Image(\"img/logo.png\", \"Logo\", size: \"small\")])\n",
        ));
        let src = "root = Page(\"T\", [Image(\"img/logo.png\", \"Logo\")])\n";
        let mut o = CheckOptions::new(Kind::Card);
        o.files = Some(&Files);
        assert!(check_with_schema(src, None, Some(schema()), &o).is_ok());
        let missing = "root = Page(\"T\", [Image(\"img/nope.png\", \"Logo\")])\n";
        let r = check_with_schema(missing, None, Some(schema()), &o);
        assert_code(&r, "bad_asset");
    }
}

/// BK-R72
mod link {
    use super::*;

    #[test]
    fn only_https_and_mailto_or_a_data_path_are_accepted() {
        assert_ok(&card("root = Page(\"T\", [Link(\"a\", \"https://example.com/x?y=1\"), Link(\"b\", \"mailto:a@example.com\"), Link(\"c\", data.name)])\n"));
        for bad in [
            "http://example.com",
            "javascript:alert(1)",
            "ftp://x",
            "/relative",
            "//example.com",
            "data:text/html,x",
            "example.com",
        ] {
            let r = card(&format!("root = Page(\"T\", [Link(\"a\", \"{bad}\")])\n"));
            assert_code(&r, "bad_url");
        }
    }

    #[test]
    fn a_url_that_is_not_a_string_is_wrong_type() {
        assert_code(
            &card("root = Page(\"T\", [Link(\"a\", 3)])\n"),
            "wrong_type",
        );
    }
}
