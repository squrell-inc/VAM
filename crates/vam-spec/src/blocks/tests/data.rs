//! BK-R50 to R58: schema paths, page.json, actions.

use super::*;

fn snap() -> Value {
    json!({"name": "x", "open": 3, "total": 1.5, "rows": [{"id": 1, "note": "a", "amount": 2.5}, {"id": 2, "note": "b", "extra": true}]})
}

/// BK-R50
mod schema_paths {
    use super::*;

    #[test]
    fn a_missing_field_is_bad_path_with_the_nearest_and_the_field_list() {
        let r = card("root = Page(\"T\", [Text(data.nme)])\n");
        let i = issue(&r, "bad_path");
        assert!(i.fix.contains("did you mean data.name?"), "{}", i.fix);
        assert!(i.fix.contains("fields: "));
        assert_eq!(i.path, "/root/children/0/text");
        assert_eq!((i.line, i.col), (1, 24));
        let r = card("root = Page(\"T\", [Text(data.owner.firts)])\n");
        assert!(issue(&r, "bad_path")
            .fix
            .contains("did you mean data.owner.first?"));
    }

    #[test]
    fn a_list_read_as_a_value_is_wrong_type() {
        assert_code(
            &card("root = Page(\"T\", [Text(data.rows)])\n"),
            "wrong_type",
        );
        assert_code(
            &card("root = Page(\"T\", [Text(data.rows.note)])\n"),
            "bad_path",
        );
    }

    #[test]
    fn rows_must_be_a_list() {
        assert_code(
            &card("root = Page(\"T\", [Table(data.name, [Col(\"A\", item)])])\n"),
            "wrong_type",
        );
    }

    #[test]
    fn the_schema_comes_from_page_json_first() {
        let m = json!({"format": "blocks/1", "schema": {"type": "object", "properties": {"only": {"type": "string"}}}});
        let r = crate::blocks::check(
            "root = Page(\"T\", [Text(data.name)])\n",
            Some(&m),
            Some(&snap()),
            &CheckOptions::new(Kind::Card),
        );
        assert_code(&r, "bad_path");
        let ok = crate::blocks::check(
            "root = Page(\"T\", [Text(data.only)])\n",
            Some(&m),
            Some(&snap()),
            &CheckOptions::new(Kind::Card),
        );
        assert_ok(&ok);
    }

    #[test]
    fn format_calls_check_their_argument_types() {
        assert_code(
            &card("root = Page(\"T\", [Text(money(data.name))])\n"),
            "wrong_type",
        );
        assert_code(
            &card("root = Page(\"T\", [Text(date(data.open))])\n"),
            "wrong_type",
        );
        assert_ok(&card("root = Page(\"T\", [Text(money(data.total)), Text(percent(data.total, 1)), Text(date(data.due)), Text(ago(data.due)), Text(datetime(data.due)), Text(number(data.open, 2))])\n"));
    }
}

/// BK-R51
mod inferred_schema {
    use super::*;

    #[test]
    fn the_shape_is_read_from_the_snapshot_and_paths_are_checked() {
        let opts = CheckOptions::new(Kind::Card);
        let ok = crate::blocks::check("root = Page(\"T\", [Text(data.name), Table(data.rows, [Col(\"A\", item.note), Col(\"B\", item.extra)])])\n", None, Some(&snap()), &opts);
        assert_ok(&ok);
        let bad = crate::blocks::check(
            "root = Page(\"T\", [Text(data.nope)])\n",
            None,
            Some(&snap()),
            &opts,
        );
        assert_code(&bad, "bad_path");
        let bad = crate::blocks::check(
            "root = Page(\"T\", [Table(data.rows, [Col(\"A\", item.nope)])])\n",
            None,
            Some(&snap()),
            &opts,
        );
        assert_code(&bad, "bad_path");
    }

    #[test]
    fn inference_merges_rows_and_widens_integers() {
        let s = crate::blocks::infer_schema(
            &json!({"rows": [{"a": 1}, {"a": 2, "b": "x"}], "xs": [1, 2.5], "n": null, "e": []}),
        );
        assert_eq!(s["properties"]["xs"]["items"]["type"], "number");
        assert_eq!(
            s["properties"]["rows"]["items"]["properties"]["a"]["type"],
            "integer"
        );
        assert_eq!(
            s["properties"]["rows"]["items"]["properties"]["b"]["type"],
            "string"
        );
        assert_eq!(s["properties"]["e"], json!({"type": "array"}));
    }

    #[test]
    fn a_list_with_no_sample_rows_is_unchecked_not_refused() {
        let s = json!({"rows": []});
        let r = crate::blocks::check(
            "root = Page(\"T\", [Table(data.rows, [Col(\"A\", item.whatever)])])\n",
            None,
            Some(&s),
            &CheckOptions::new(Kind::Card),
        );
        assert_ok(&r);
        assert!(warning_codes(&r).contains(&"unchecked"));
    }
}

/// BK-R52, R80
mod schema_required {
    use super::*;

    const SRC: &str = "root = Page(\"T\", [Text(data.anything)])\n";

    #[test]
    fn an_app_page_with_neither_schema_nor_snapshot_is_refused() {
        let m = json!({"format": "blocks/1"});
        let r = crate::blocks::check(SRC, Some(&m), None, &CheckOptions::new(Kind::App));
        assert_code(&r, "missing_prop");
        assert!(issue(&r, "missing_prop").fix.contains("snapshot.json"));
        let with_snapshot = crate::blocks::check(
            "root = Page(\"T\", [Text(data.name)])\n",
            Some(&m),
            Some(&snap()),
            &CheckOptions::new(Kind::App),
        );
        assert_ok(&with_snapshot);
    }

    #[test]
    fn a_card_with_neither_is_accepted_with_the_unchecked_warning() {
        let r = crate::blocks::check(SRC, None, None, &CheckOptions::new(Kind::Card));
        assert_ok(&r);
        assert_eq!(warning_codes(&r), ["unchecked"]);
    }
}

/// BK-R53
mod card_manifest {
    use super::*;

    #[test]
    fn a_card_with_no_actions_needs_no_page_json() {
        let r = crate::blocks::check(
            "root = Page(\"T\", [Text(\"x\")])\n",
            None,
            None,
            &CheckOptions::new(Kind::Card),
        );
        assert_ok(&r);
    }

    #[test]
    fn a_card_with_a_form_or_button_and_no_page_json_is_unknown_action() {
        let f = "root = Page(\"T\", [Form(\"a\", [Input(\"n\", \"N\")])])\n";
        assert_code(&card(f), "unknown_action");
        let b = "root = Page(\"T\", [Button(\"Go\", \"a\")])\n";
        assert_code(&card(b), "unknown_action");
    }
}

/// BK-R54
mod format_id {
    use super::*;

    #[test]
    fn page_json_must_say_blocks_1() {
        let src = "root = Page(\"T\", [Text(\"x\")])\n";
        for m in [
            json!({"format": "blocks/2"}),
            json!({}),
            json!({"format": 1}),
            json!({"format": "jig/1"}),
        ] {
            let r = run(src, Kind::Card, Some(&m), Some(schema()));
            assert_code(&r, "unsupported_format");
        }
        let ok = json!({"format": "blocks/1"});
        assert_ok(&run(src, Kind::Card, Some(&ok), Some(schema())));
    }
}

/// BK-R55
mod action_names {
    use super::*;

    #[test]
    fn an_unknown_action_is_refused_with_the_nearest_name() {
        let r = app(
            "root = Page(\"T\", [Button(\"Go\", \"aprove\", values: {id: 1})])\n",
            &petty_manifest(),
        );
        assert_code(&r, "unknown_action");
        assert!(issue(&r, "unknown_action")
            .fix
            .contains("did you mean \"approve\""));
        assert_eq!(issue(&r, "unknown_action").path, "/root/children/0/action");
    }

    #[test]
    fn an_action_in_effects_is_a_valid_name() {
        let m = json!({"format": "blocks/1", "actions": {}, "effects": {"send_mail": {"values": {"to": {"type": "string", "required": true}}}}});
        let r = app(
            "root = Page(\"T\", [Form(\"send_mail\", [Input(\"to\", \"To\", required: true)])])\n",
            &m,
        );
        assert_ok(&r);
        let r = app(
            "root = Page(\"T\", [Form(\"send_mail\", [Input(\"cc\", \"Cc\")])])\n",
            &m,
        );
        assert_code(&r, "field_not_in_action");
        assert_code(&r, "missing_field");
    }

    #[test]
    fn an_unused_action_is_a_warning() {
        let r = app(
            "root = Page(\"T\", [Button(\"Go\", \"approve\", values: {id: 1})])\n",
            &petty_manifest(),
        );
        assert_ok(&r);
        assert!(warning_codes(&r).contains(&"unused_action"));
    }
}

/// UA-R8 (agent-apps): rows come from an agent, never from the page.
mod list_inputs {
    use super::*;

    fn manifest(required: bool) -> Value {
        json!({ "format": "blocks/1", "actions": {
            "add_many": { "input": {
                "note": { "type": "string" },
                "rows": { "type": "list", "required": required,
                    "fields": { "item": { "type": "string" } } }
            } },
            "add": { "input": { "item": { "type": "string" } } }
        } })
    }

    fn page(action: &str) -> String {
        format!(
            "root = Page(\"T\", [Button(\"Add\", \"add\", values: {{item: \"a\"}}), {action}])\n"
        )
    }

    #[test]
    fn a_field_or_value_for_a_list_is_refused() {
        for action in [
            r#"Form("add_many", [Input("rows", "Rows")])"#,
            r#"Button("Go", "add_many", values: {rows: "a"})"#,
            r#"Button("Go", "add_many", values: {rows: data.items})"#,
            r#"Form("add_many", [Input("note", "Note")], values: {rows: "a"})"#,
            // Through named statements, as the page is drawn.
            "b])\nn = \"add_many\"\nv = {rows: \"a\"}\nb = Button(\"Go\", n, values: v)\nx = Row([b",
            "f])\ni = Input(\"rows\", \"Rows\")\nl = [i]\nf = Form(\"add_many\", l)\nx = Row([f",
        ] {
            let r = app(&page(action), &manifest(false));
            assert_code(&r, "field_type");
            let i = issue(&r, "field_type");
            assert!(
                i.message.contains("only an agent can send rows"),
                "{}",
                i.message
            );
        }
    }

    #[test]
    fn a_page_cannot_use_an_action_whose_list_is_required() {
        let action = r#"Button("Go", "add_many", values: {note: "a"})"#;
        let r = app(&page(action), &manifest(true));
        assert_code(&r, "missing_field");
        let i = issue(&r, "missing_field");
        assert!(
            i.message.contains("only an agent can send rows"),
            "{}",
            i.message
        );
        assert_ok(&app(&page(action), &manifest(false)));
        let named = "b])\nn = \"add_many\"\nb = Button(\"Go\", n)\nx = Row([b";
        assert_code(&app(&page(named), &manifest(true)), "missing_field");
    }

    #[test]
    fn an_action_with_a_list_gets_no_unused_warning() {
        for required in [true, false] {
            let r = app(&page(r#"Text("x")"#), &manifest(required));
            assert_ok(&r);
            assert!(!warning_codes(&r).contains(&"unused_action"));
        }
        // One without a list still does.
        let mut m = manifest(false);
        m["actions"]["other"] = json!({ "input": {} });
        let r = app(&page(r#"Text("x")"#), &m);
        assert!(warning_codes(&r).contains(&"unused_action"));
    }
}

/// UA-R2 (agent-apps): which actions the page asks the person about.
mod asking_actions {
    use super::*;

    #[test]
    fn a_confirm_or_the_danger_tone_on_a_form_a_button_or_a_row_button_asks() {
        let m = json!({ "format": "blocks/1",
            "actions": { "go": { "input": {} }, "fill": { "input": { "name": { "type": "string" } } } },
            "schema": { "type": "object", "properties": {
                "rows": { "type": "array", "items": { "type": "object", "properties": {
                    "id": { "type": "integer" } } } } } } });
        let page = |part: &str| format!("root = Page(\"T\", [{part}])\n");
        let row = |button: &str| {
            page(&format!(
                r#"Table(data.rows, [Col("Id", item.id)], actions: [{button}])"#
            ))
        };
        let asking = |src: &str| app(src, &m).expect("passes").asking_actions;
        for extra in [r#"confirm: "Sure?""#, r#"tone: "danger""#] {
            let button = format!(r#"Button("Go", "go", {extra})"#);
            assert_eq!(asking(&page(&button)), ["go"], "{extra}");
            assert_eq!(asking(&row(&button)), ["go"], "{extra}");
            let form = format!(r#"Form("fill", [Input("name", "Name")], {extra})"#);
            assert_eq!(asking(&page(&form)), ["fill"], "{extra}");
        }
        // Through named statements, as the page is drawn.
        for button in [
            r#"Button("Go", n, confirm: "Sure?")"#,
            r#"Button("Go", n, confirm: c)"#,
            r#"Button("Go", n, tone: t)"#,
        ] {
            let src = format!(
                "root = Page(\"T\", [b])\nb = {button}\nn = \"go\"\nc = \"Sure?\"\nt = \"danger\"\n"
            );
            assert_eq!(asking(&src), ["go"], "{button}");
        }
        // One of two buttons is enough.
        let two = r#"Button("Go", "go"), Button("Sure", "go", confirm: "Sure?")"#;
        assert_eq!(asking(&page(two)), ["go"]);
        for quiet in [
            r#"Button("Go", "go")"#,
            r#"Button("Go", "go", tone: "neutral")"#,
        ] {
            assert!(asking(&page(quiet)).is_empty(), "{quiet}");
            assert!(asking(&row(quiet)).is_empty(), "{quiet}");
        }
    }
}

/// BK-R56
mod action_fields {
    use super::*;

    #[test]
    fn a_field_that_is_not_an_input_is_refused() {
        let r = app(
            "root = Page(\"T\", [Form(\"approve\", [Number(\"idd\", \"Id\", required: true)])])\n",
            &petty_manifest(),
        );
        assert_code(&r, "field_not_in_action");
        assert!(issue(&r, "field_not_in_action")
            .fix
            .contains("did you mean id?"));
        let r = app(
            "root = Page(\"T\", [Button(\"Go\", \"approve\", values: {id: 1, extra: 2})])\n",
            &petty_manifest(),
        );
        assert_code(&r, "field_not_in_action");
        assert_eq!(
            issue(&r, "field_not_in_action").path,
            "/root/children/0/values/extra"
        );
    }

    #[test]
    fn an_input_sent_twice_is_refused() {
        let r = app("root = Page(\"T\", [Form(\"approve\", [Number(\"id\", \"Id\", required: true), Number(\"id\", \"Id 2\")])])\n", &petty_manifest());
        assert_code(&r, "duplicate_field");
        let r = app("root = Page(\"T\", [Form(\"approve\", [Number(\"id\", \"Id\", required: true)], values: {id: 3})])\n", &petty_manifest());
        assert_code(&r, "duplicate_field");
    }

    #[test]
    fn a_required_input_without_required_true_is_a_warning() {
        let r = app(
            "root = Page(\"T\", [Form(\"approve\", [Number(\"id\", \"Id\")])])\n",
            &petty_manifest(),
        );
        assert_ok(&r);
        assert!(warning_codes(&r).contains(&"not_required"));
    }
}

/// BK-R57
mod missing_field {
    use super::*;

    #[test]
    fn a_required_input_sent_by_nothing_is_refused_with_the_exact_fix() {
        let r = app("root = Page(\"T\", [Table(data.rows, [Col(\"A\", item.note)], actions: [Button(\"Approve\", \"approve\")])])\n", &petty_manifest());
        assert_code(&r, "missing_field");
        assert!(issue(&r, "missing_field")
            .fix
            .contains("add values: {id: item.id}"));
        let r = app(
            "root = Page(\"T\", [Button(\"Approve\", \"approve\")])\n",
            &petty_manifest(),
        );
        assert!(issue(&r, "missing_field")
            .fix
            .contains("add values: {id: ...}"));
        let r = app(
            "root = Page(\"T\", [Form(\"approve\", [Input(\"x\", \"X\")])])\n",
            &petty_manifest(),
        );
        assert!(issue(&r, "missing_field")
            .fix
            .contains("add a field named \"id\""));
    }
}

/// BK-R58
mod field_types {
    use super::*;

    #[test]
    fn a_field_kind_that_does_not_match_the_input_type_is_refused() {
        let r = app("root = Page(\"T\", [Form(\"add_expense\", [Number(\"note\", \"Note\", required: true), Number(\"amount\", \"A\", required: true), Input(\"category\", \"C\", required: true)])])\n", &petty_manifest());
        assert_code(&r, "field_type");
        assert!(issue(&r, "field_type").fix.contains("use Input or Select"));
        let r = app("root = Page(\"T\", [Form(\"add_expense\", [Input(\"note\", \"Note\", required: true), Toggle(\"amount\", \"A\"), Input(\"category\", \"C\", required: true)])])\n", &petty_manifest());
        assert_code(&r, "field_type");
    }

    #[test]
    fn values_literals_and_paths_are_type_checked() {
        let r = app(
            "root = Page(\"T\", [Button(\"Go\", \"approve\", values: {id: \"7\"})])\n",
            &petty_manifest(),
        );
        assert_code(&r, "field_type");
        let r = app("root = Page(\"T\", [Table(data.rows, [Col(\"A\", item.note)], actions: [Button(\"Go\", \"approve\", values: {id: item.note})])])\n", &petty_manifest());
        assert_code(&r, "field_type");
        let r = app("root = Page(\"T\", [Table(data.rows, [Col(\"A\", item.note)], actions: [Button(\"Go\", \"approve\", values: {id: item.id})])])\n", &petty_manifest());
        assert_ok(&r);
        let r = app(
            "root = Page(\"T\", [Button(\"Go\", \"approve\", values: {id: data.open})])\n",
            &petty_manifest(),
        );
        assert_ok(&r);
    }

    #[test]
    fn a_select_with_literal_options_stays_inside_the_enum() {
        let ok = "root = Page(\"T\", [Form(\"add_expense\", [Input(\"note\", \"N\", required: true), Number(\"amount\", \"A\", required: true), Select(\"category\", \"C\", [\"food\"], required: true)])])\n";
        assert_ok(&app(ok, &petty_manifest()));
        let bad = ok.replace("[\"food\"]", "[\"food\", \"fuel\"]");
        let r = app(&bad, &petty_manifest());
        assert_code(&r, "field_type");
        assert!(issue(&r, "field_type")
            .fix
            .contains("use only: food, travel"));
    }

    #[test]
    fn a_select_may_read_value_label_rows() {
        let m = json!({"format": "blocks/1", "actions": {"go": {"input": {"cat": {"type": "string", "required": true}}}}});
        assert_ok(&app("root = Page(\"T\", [Form(\"go\", [Select(\"cat\", \"C\", data.cats, required: true)])])\n", &m));
        assert_code(&app("root = Page(\"T\", [Form(\"go\", [Select(\"cat\", \"C\", data.rows, required: true)])])\n", &m), "wrong_type");
    }
}
