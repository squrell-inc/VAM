---
feature: page-protocol
code: BK
lane: feat/page-protocol
phase: 1c
title: Blocks compiler
status: shipped
shipped_at: 2026-12-08
verified_at: 2026-12-08T21:40Z
approved_by: Roshan 2026-12-08 09:05Z (all design recommendations and the Blocks research); spec checked by the coordinator on his behalf
approved_at: 2026-12-08T09:50Z
design: design/page-protocol.md on feat/page-protocol (sections 4.2b, 8 phase 3, 9 question 10); full grammar in project files rust-ui/research/blocks/grammar.md, reasons in rust-ui/research/blocks/report.md; https://claude.ai/artifact/KjXr2mSX9pQkEBcAa2793c
tracker: https://claude.ai/artifact/CF1jcYoZCJuyuKh6TQWMMB
owner_approval: Roshan 2026-12-08 09:05Z (all design recommendations, and the Blocks research)
repos:
  - VAM           # vam-spec/src/blocks.rs, spec/page/blocks/ host templates and catalog, grammar trial results
  - Squrell-App   # one frame scenario with a rendered card; no new app code
new_routes: []    # no route in 1c; lane 2 wires page_publish and the page-version GET
changed_routes: []
depends_on_specs:
  - page-protocol-2-page-protocol.md (1b): `vam_page::clean`, `CleanPage`, the frame, base.css, theme variables, and the theme route (`GET /v1/node/theme`) that carries the `locale` and `currency` fields.
locked_decisions_relied_on:
  - Cards and app pages are written in Blocks (`page.blocks` + `page.json`); documents and decks stay HTML; both end as the same clean Page (Roshan, 8 Dec 07:36Z).
  - A Page has no model-written script and no network from the frame (design section 1).
  - No `$state`; totals come from the handler's snapshot (owner rule, design 4.2b).
  - Blocks is not Jig; Jig stays frozen; Blocks only copies its path style and tone names (design 4.2b, section 7).
  - Lane 2 owns `page_publish` and the page-version GET; both call this module (lane 2 design section 2).
  - Blocks pages are rendered on the server with the latest snapshot when lane 2's page-version GET is called; no new route (Blocks research 5.1, approved 09:05Z).
  - Optional `schema` field in `page.json`, inferred from `snapshot.json` when absent (research 5.2, approved).
  - Answers recommended in research section 6 (questions 1 to 9) and design question 10.
---

# 1c: Blocks compiler

Notes: line numbers are VAM `193165b`. No route reaches the module until lane 2 (spec 2a: `page_publish`
calls `check`; `GET /v1/pages/{id}` calls `render`), so most requirements are proven by unit tests.
Error codes are those of grammar.md section 15; component props are grammar.md section 8; every cap is
grammar.md section 12 (all caps below are stated there).

## Intent

vamd can check a short Blocks program (`blocks/1`) against the 29-component catalog, `page.json` and the
snapshot shape, returning errors made for one repair round, and render a checked program with a snapshot
into a clean Page from host templates and the org theme. A grammar trial runs first and gates the lock.

## Out of scope

- `$state`, `Each`, arithmetic, ternary, aggregates, indexing, rows inside rows (Later).
- Patch-by-name edits and `page_publish(patch:)`; edits use the existing `edit_file` (research 6.9).
- A `page_check` tool; `page_publish`, storing pages and the catalog digest, the page-version GET wiring (lane 2).
- Lane 4 action runtime: handlers, re-render after an action, form string conversion by manifest type.
- Phone table option `phone: "cards"`, more components, data-bound images (Later); any change to Jig.

## Requirements

Withdrawn: BK-R1, BK-R2, BK-R4, BK-R6, BK-R8, BK-R9, BK-R10, BK-R12, BK-R13, BK-R14, BK-R21, BK-R23, BK-R25, BK-R28

**BK-R29** WHEN the phase starts, before `blocks.rs` is written, THE SYSTEM SHALL have the 20 trial tasks (research `trial-prompts.md`) written in Blocks by at least 2 models, recording per task and model: pass on first try, pass after one round of fed-back errors, Blocks tokens against the same task in HTML, and a screenshot, in the results fixture `spec/page/blocks/grammar-trial.md`.
Proves: spec/page/blocks/grammar-trial.md (rerun: Sonnet and Haiku 40/40 first try; VAM PR 356)
Status: met (VAM PR 356)

**BK-R30** WHEN the trial results are in THE SYSTEM SHALL lock `blocks/1` only if at least 85% pass on the first try and at least 95% after one fed-back round; otherwise change names and argument style from the results and run the trial again.
Depends on: BK-R29. Proves: Unproven: results fixture shows the bar met; owner reads it before the lock
Status: met (VAM PR 356)

**BK-R31** WHEN `vam_spec::blocks::check(program, manifest, snapshot, opts)` is called THE SYSTEM SHALL return a checked program with its warnings, or the issues found.
Proves: unit tests vam-spec blocks::tests::caps::check (a_good_program_returns_the_checked_program_with_its_warnings, a_bad_program_returns_the_issues_found, the_public_entry_reads_page_json_and_snapshot_json, the_same_program_gives_the_same_answer_every_time); blocks::tests::corpus (all_trial_answers_pass_check, trial_answers_pass_the_public_check_with_schema_in_page_json, every_proto_case_gives_the_same_verdict_and_codes) (VAM PR 358)
Status: met (VAM PR 358)

**BK-R32** WHEN `vam_spec::blocks::render(checked, snapshot, theme, files)` is called THE SYSTEM SHALL return a `CleanPage` (format 1) built from that snapshot, where `theme` is a `blocks::Theme { locale, currency, now }` (vamd fills it from the node theme and its clock) and `files` is a read-only workspace file source given by the caller.
Proves: unit test vam-spec blocks::tests::render::render_api (render_returns_a_clean_page_of_format_1_built_from_the_snapshot) (VAM PR 360)
Status: met (VAM PR 360)

**BK-R26** WHEN `check` or `render` runs THE SYSTEM SHALL do no I/O of its own (files come only through the caller's file source, the time only from `theme.now`) and evaluate nothing as script.
Proves: unit tests vam-spec blocks::tests::caps::pure (the_module_reads_no_file_network_process_environment_or_clock, a_check_needs_no_files_and_leaves_no_trace, the_render_files_are_scanned_and_the_only_time_is_theme_now); blocks::tests::render::pure_render (render_gives_the_same_page_for_the_same_inputs_and_reads_time_only_from_theme_now, a_failed_render_leaves_no_trace_either) (VAM PR 360)
Status: met (VAM PR 360)

**BK-R3** WHEN a program is parsed THE SYSTEM SHALL accept only `name = Expr` statements and `#` comments, refusing any other line with `syntax`.
Proves: unit tests vam-spec blocks::tests::syntax::parse (accepts_statements_and_comments, a_statement_may_span_lines_inside_brackets, refuses_any_other_line_with_syntax, the_first_syntax_error_stops_the_parse, no_root_is_refused, name_equals_null_is_not_a_statement_outside_a_patch) (VAM PR 358)
Status: met (VAM PR 358)

**BK-R75** WHEN a program has no `root` statement THE SYSTEM SHALL refuse it with `no_root`.
Proves: unit tests vam-spec blocks::tests::syntax::parse (accepts_statements_and_comments, a_statement_may_span_lines_inside_brackets, refuses_any_other_line_with_syntax, the_first_syntax_error_stops_the_parse, no_root_is_refused, name_equals_null_is_not_a_statement_outside_a_patch) (VAM PR 358)
Status: met (VAM PR 358)

**BK-R33** WHEN `root` is not a `Page` call THE SYSTEM SHALL refuse it with `root_not_page`.
Proves: unit tests vam-spec blocks::tests::syntax::root (root_must_be_a_page_call, page_is_only_allowed_as_root) (VAM PR 358)
Status: met (VAM PR 358)

**BK-R34** WHEN a name is defined twice THE SYSTEM SHALL refuse the program with `duplicate_name`.
Proves: unit tests vam-spec blocks::tests::syntax::duplicate_names (a_name_defined_twice_is_refused) (VAM PR 358)
Status: met (VAM PR 358)

**BK-R7** WHEN names refer to each other in a cycle THE SYSTEM SHALL refuse the program with `cycle`.
Proves: unit tests vam-spec blocks::tests::syntax::cycles (names_that_refer_to_each_other_are_refused, a_name_that_refers_to_itself_is_refused, a_shared_name_is_not_a_cycle) (VAM PR 358)
Status: met (VAM PR 358)

**BK-R76** WHEN a name is used but never defined THE SYSTEM SHALL refuse the program with `unknown_ref`.
Proves: unit tests vam-spec blocks::tests::syntax::unknown_refs (a_name_used_but_never_defined_is_refused_with_the_nearest) (VAM PR 358)
Status: met (VAM PR 358)

**BK-R35** WHEN a program breaks the lexical rules of grammar.md section 3 (single quotes, `;`, a missing comma, a bad escape, a name outside `[a-z][a-z0-9_]{0,39}`) THE SYSTEM SHALL refuse it at the first such error with a hint.
Proves: unit tests vam-spec blocks::tests::syntax::lexer (single_quotes_are_refused_with_a_hint, semicolons_are_refused, a_missing_comma_is_refused, a_bad_escape_is_refused, an_unterminated_string_is_refused, a_name_outside_the_pattern_is_refused, dollar_at_and_single_ampersand_are_refused_with_hints) (VAM PR 358)
Status: met (VAM PR 358)

**BK-R36** WHEN a call passes positional arguments THE SYSTEM SHALL accept them only for that component's required props in their fixed order, and refuse a positional after a named argument (`positional_after_named`, `too_many_args`).
Proves: unit tests vam-spec blocks::tests::syntax::arguments (positional_arguments_fill_required_props_in_order, a_positional_after_a_named_argument_is_refused, too_many_positionals_are_refused_with_the_signature, an_optional_prop_cannot_be_positional, a_prop_given_twice_and_a_missing_prop_are_refused) (VAM PR 358)
Status: met (VAM PR 358)

**BK-R37** WHEN a call names a component outside the 29 (Page, Section, Row, Column, Grid, Tabs, Tab, Heading, Text, Stat, Badge, Progress, KeyValue, Image, Link, Table, Col, List, BarChart, LineChart, PieChart, Form, Input, Number, Select, Date, Toggle, Button, Html) THE SYSTEM SHALL refuse it with `unknown_component` and the nearest name.
Proves: unit tests vam-spec blocks::tests::usage::components (the_29_names_are_the_catalog, an_unknown_component_is_refused_with_the_nearest_name, known_aliases_are_named) (VAM PR 358)
Status: met (VAM PR 358)

**BK-R11** WHEN a call has an unknown prop or a prop of the wrong type THE SYSTEM SHALL refuse it, never drop it.
Proves: unit tests vam-spec blocks::tests::usage::props (an_unknown_prop_is_refused_never_dropped, a_prop_of_the_wrong_type_is_refused, a_chart_with_a_wrong_names_count_is_refused, a_stat_tone_is_one_plain_tone_never_a_map, span_is_only_for_a_direct_child_of_grid) (VAM PR 358)
Status: met (VAM PR 358)

**BK-R38** WHEN a component is placed where grammar.md section 8 forbids it (Tab outside Tabs, Col outside Table columns, a field outside a Form, Button or Form inside a Form, a Table, List or chart inside a row template) THE SYSTEM SHALL refuse it with `not_allowed_here`.
Proves: unit tests vam-spec blocks::tests::usage::placement (tab_outside_tabs_is_refused, col_outside_table_columns_is_refused, a_field_outside_a_form_is_refused, button_or_form_inside_a_form_is_refused, a_table_list_or_chart_inside_a_row_template_is_refused, a_table_cell_is_a_value_or_badge_link_progress_text, tabs_hold_only_tab) (VAM PR 358)
Status: met (VAM PR 358)

**BK-R39** WHEN a value is parsed THE SYSTEM SHALL accept only literals, lists, maps, component calls, references, `data.`/`item.` paths, the six format calls and `"{...}"` interpolation, and refuse anything else.
Proves: unit tests vam-spec blocks::tests::syntax::values (literals_lists_maps_paths_and_formats_are_accepted, anything_else_is_refused, a_list_read_as_a_value_is_refused, a_children_list_holds_components) (VAM PR 358)
Status: met (VAM PR 358)

**BK-R5** WHEN a program uses `$state` or any `$` name THE SYSTEM SHALL refuse it.
Proves: unit tests vam-spec blocks::tests::syntax::no_state (dollar_names_are_refused) (VAM PR 358)
Status: met (VAM PR 358)

**BK-R40** WHEN an operator, ternary or arithmetic appears outside `when:` THE SYSTEM SHALL refuse it with `operator_not_allowed` and the fix "put it in the snapshot".
Proves: unit tests vam-spec blocks::tests::syntax::operators (arithmetic_ternary_and_comparison_outside_when_are_refused, operators_are_allowed_in_when, arithmetic_inside_when_is_refused) (VAM PR 358)
Status: met (VAM PR 358)

**BK-R41** WHEN a painted component's `when:` condition is false at render THE SYSTEM SHALL leave the component out.
Proves: unit tests vam-spec blocks::tests::render::when (a_false_condition_leaves_the_component_out, when_reads_the_row_in_tables_and_lists, a_hidden_child_leaves_no_trace_in_a_row) (VAM PR 360)
Status: met (VAM PR 360)

**BK-R42** WHEN a `when:` comparison uses an ordering operator on a non-number, or sides of different known types, THE SYSTEM SHALL refuse it with `wrong_type`.
Proves: unit tests vam-spec blocks::tests::usage::when_types (an_ordering_operator_on_a_non_number_is_refused, sides_of_different_known_types_are_refused, when_reads_item_inside_rows) (VAM PR 358)
Status: met (VAM PR 358)

**BK-R43** WHEN a format call (`money number percent date datetime ago`) is rendered THE SYSTEM SHALL format the value with the theme `locale` and `currency` (defaults `en`, `EUR`), a code in `money(v, "USD")` overriding the currency and `percent` reading a fraction; `date`, `datetime` and `ago` use UTC and `theme.now`.
Depends on: 1b theme route fields `locale`, `currency`. Proves: unit tests vam-spec blocks::tests::render::formats (money_uses_the_theme_currency_and_a_code_overrides_it, number_and_percent_follow_the_locale_and_percent_reads_a_fraction, dates_and_ago_are_utc_from_theme_now, the_table_has_12_languages_and_falls_back_to_the_language_part_then_en, a_value_that_is_not_a_number_or_date_shows_a_dash_or_its_text) (VAM PR 360)
Status: met (VAM PR 360)

**BK-R44** WHEN a string holds `{...}` THE SYSTEM SHALL allow only a path or a format call inside the braces and refuse anything else.
Proves: unit tests vam-spec blocks::tests::syntax::interpolation (paths_and_format_calls_are_allowed_in_braces, anything_else_in_braces_is_refused, paths_in_braces_are_checked_against_the_schema) (VAM PR 358)
Status: met (VAM PR 358)

**BK-R77** WHEN an interpolated value is rendered THE SYSTEM SHALL write it as escaped text.
Proves: unit test vam-spec blocks::tests::render::interpolation (an_interpolated_value_is_written_as_escaped_text) (VAM PR 360)
Status: met (VAM PR 360)

**BK-R78** WHEN a string holds `{{` or `}}` THE SYSTEM SHALL render each as a literal brace.
Proves: unit test vam-spec blocks::tests::render::interpolation (double_braces_render_as_literal_braces) (VAM PR 360)
Status: met (VAM PR 360)

**BK-R16** WHEN a string literal holds markup outside `Html(...)` THE SYSTEM SHALL write it as escaped text.
Proves: unit test vam-spec blocks::tests::render::escaping (markup_in_a_string_literal_is_written_as_text) (VAM PR 360)
Status: met (VAM PR 360)

**BK-R45** WHEN a `tone` is a map such as `{paid: "success", _: "muted"}` THE SYSTEM SHALL pick the tone by the rendered value, `_` being the default.
Proves: unit tests vam-spec blocks::tests::render::tone_maps (a_tone_map_picks_by_the_rendered_value_with_a_default, a_plain_tone_and_a_missing_one_are_written_as_tokens) (VAM PR 360)
Status: met (VAM PR 360)

**BK-R46** WHEN a tone, size or gap is not one of its tokens (`tone`: neutral accent muted info success warning danger; `size`, `gap`: small medium large) THE SYSTEM SHALL refuse it with `bad_token` and the nearest token.
Proves: unit tests vam-spec blocks::tests::usage::tokens (a_wrong_tone_size_or_gap_is_refused_with_the_nearest_token, every_token_is_accepted, a_tone_map_value_is_checked, the_catalog_tokens_match_the_tone_list) (VAM PR 358)
Status: met (VAM PR 358)

**BK-R47** WHEN a colour-like prop (`color`, `style`, `class`, width, font) is used THE SYSTEM SHALL refuse it with `unknown_prop` and a fix naming the token to use.
Proves: unit tests vam-spec blocks::tests::usage::colour_props (colour_like_props_are_unknown_prop_with_the_token_fix) (VAM PR 358)
Status: met (VAM PR 358)

**BK-R48** WHEN `item` or `item.path` is used outside a Table's columns and actions, a List template or a chart's fields THE SYSTEM SHALL refuse it with `item_outside_rows`.
Proves: unit tests vam-spec blocks::tests::usage::item_scope (item_outside_rows_is_refused, item_is_allowed_in_columns_actions_templates_and_chart_fields, the_same_statement_used_outside_rows_is_refused_there, a_missing_item_field_names_the_nearest_and_the_fields) (VAM PR 358)
Status: met (VAM PR 358)

**BK-R49** WHEN a path indexes a list THE SYSTEM SHALL refuse it with `syntax` and the `[0]` hint.
Proves: unit tests vam-spec blocks::tests::syntax::no_indexing (indexing_a_list_is_syntax_with_the_zero_hint) (VAM PR 358)
Status: met (VAM PR 358)

**BK-R79** WHEN a row template reads rows inside rows THE SYSTEM SHALL refuse it with `nested_rows`.
Proves: unit tests vam-spec blocks::tests::usage::nested_rows (rows_inside_rows_are_refused, a_list_must_come_from_a_data_path) (VAM PR 358)
Status: met (VAM PR 358)

**BK-R50** WHEN `page.json` has a `schema` THE SYSTEM SHALL check every `data.*` and `item.*` path against it, refusing a missing field with `bad_path`, the nearest name and the field list, and a list read as a value with `wrong_type`.
Proves: unit tests vam-spec blocks::tests::data::schema_paths (a_missing_field_is_bad_path_with_the_nearest_and_the_field_list, a_list_read_as_a_value_is_wrong_type, rows_must_be_a_list, the_schema_comes_from_page_json_first, format_calls_check_their_argument_types) (VAM PR 358)
Status: met (VAM PR 358)

**BK-R51** WHEN `page.json` has no `schema` and a `snapshot.json` is passed THE SYSTEM SHALL infer the shape from the snapshot and check paths against it.
Proves: unit tests vam-spec blocks::tests::data::inferred_schema (the_shape_is_read_from_the_snapshot_and_paths_are_checked, inference_merges_rows_and_widens_integers, a_list_with_no_sample_rows_is_unchecked_not_refused) (VAM PR 358)
Status: met (VAM PR 358)

**BK-R52** WHEN an app page has neither a `schema` nor a `snapshot.json` THE SYSTEM SHALL refuse it.
Proves: unit tests vam-spec blocks::tests::data::schema_required (an_app_page_with_neither_schema_nor_snapshot_is_refused, a_card_with_neither_is_accepted_with_the_unchecked_warning) (VAM PR 358)
Status: met (VAM PR 358)

**BK-R80** WHEN a card has neither a `schema` nor a `snapshot.json` THE SYSTEM SHALL accept it with the warning `unchecked`.
Proves: unit tests vam-spec blocks::tests::data::schema_required (an_app_page_with_neither_schema_nor_snapshot_is_refused, a_card_with_neither_is_accepted_with_the_unchecked_warning) (VAM PR 358)
Status: met (VAM PR 358)

**BK-R53** WHEN a card has no actions THE SYSTEM SHALL accept it without `page.json`, taking the format from the `.blocks` extension; a card with a Form or Button and no `page.json` SHALL be refused with `unknown_action`.
Proves: unit tests vam-spec blocks::tests::data::card_manifest (a_card_with_no_actions_needs_no_page_json, a_card_with_a_form_or_button_and_no_page_json_is_unknown_action) (VAM PR 358)
Status: met (VAM PR 358)

**BK-R54** WHEN `page.json` is given THE SYSTEM SHALL require `format: "blocks/1"` and refuse any other or missing id with `unsupported_format`.
Proves: unit tests vam-spec blocks::tests::data::format_id (page_json_must_say_blocks_1) (VAM PR 358)
Status: met (VAM PR 358)

**BK-R55** WHEN a Form or Button names an action that is in neither `page.json` `actions` nor `page.json` `effects` THE SYSTEM SHALL refuse it with `unknown_action` and the nearest name.
Note: `effects` are lane 6 outside-effect actions; until lane 6 ships, lane 4 refuses a non-empty `effects` map at publish, so here they are only further action names. BK-R56 to BK-R58 check fields against the named entry wherever it is.
Proves: unit tests vam-spec blocks::tests::data::action_names (an_unknown_action_is_refused_with_the_nearest_name, an_action_in_effects_is_a_valid_name, an_unused_action_is_a_warning) (VAM PR 358)
Status: met (VAM PR 358)

**BK-R56** WHEN a field or `values` key is not an input of its action, or is sent twice, THE SYSTEM SHALL refuse it (`field_not_in_action`, `duplicate_field`).
Proves: unit tests vam-spec blocks::tests::data::action_fields (a_field_that_is_not_an_input_is_refused, an_input_sent_twice_is_refused, a_required_input_without_required_true_is_a_warning) (VAM PR 358)
Status: met (VAM PR 358)

**BK-R57** WHEN a `required` action input is sent by no field or `values` entry THE SYSTEM SHALL refuse it with `missing_field` and the exact fix, for example `add values: {id: item.id}`.
Proves: unit tests vam-spec blocks::tests::data::missing_field (a_required_input_sent_by_nothing_is_refused_with_the_exact_fix) (VAM PR 358)
Status: met (VAM PR 358)

**BK-R58** WHEN a field kind, a `values` literal or path, or a Select literal option does not match the input's type or `enum` THE SYSTEM SHALL refuse it with `field_type`.
Proves: unit tests vam-spec blocks::tests::data::field_types (a_field_kind_that_does_not_match_the_input_type_is_refused, values_literals_and_paths_are_type_checked, a_select_with_literal_options_stays_inside_the_enum, a_select_may_read_value_label_rows) (VAM PR 358)
Status: met (VAM PR 358)

**BK-R22** WHEN a Form or Button has a valid action THE SYSTEM SHALL write `data-vam-action` on its form, with field names on the inputs and hidden inputs for `values`, as runtime 4.3 reads them.
Depends on: 1b runtime and bridge v1. Proves: unit tests vam-spec blocks::tests::render::action_markup (a_form_writes_data_vam_action_field_names_and_hidden_values, a_button_is_a_one_button_form_and_table_actions_get_one_form_per_row, field_values_and_text_are_escaped); a-blocks-button-confirms-then-sends-its-action-from-the-frame
Status: met (VAM PR 360, Squrell-App PR 82)

**BK-R59** WHEN a Form or Button has `confirm:` THE SYSTEM SHALL render a two-step HTML popover (`popovertarget`) holding the real submit, adding no runtime attribute.
Proves: unit tests vam-spec blocks::tests::render::confirm_popover (confirm_is_a_two_step_popover_holding_the_real_submit, each_confirm_gets_its_own_popover_id); a-blocks-button-confirms-then-sends-its-action-from-the-frame
Status: met (VAM PR 360, Squrell-App PR 82)

**BK-R17** WHEN a program has `Html(...)` THE SYSTEM SHALL pass its HTML and CSS through `vam_page::clean` and return its issues under that block's path.
Proves: unit tests vam-spec blocks::tests::caps::html_block (a_clean_fragment_with_css_passes, cleaner_issues_come_back_under_the_blocks_path, cleaner_lines_are_mapped_back_into_the_program, outside_addresses_and_whole_documents_are_refused, a_workspace_image_in_html_is_read_from_the_callers_files) (VAM PR 358)
Status: met (VAM PR 358)

**BK-R60** WHEN an `Html` block is rendered THE SYSTEM SHALL insert it with no interpolation and refuse any `data-vam-action` inside it.
Proves: unit tests vam-spec blocks::tests::caps::html_static (any_data_vam_action_inside_html_is_refused, data_braces_in_html_are_not_filled_and_say_so); blocks::tests::render::html_blocks (html_is_inserted_with_no_interpolation, a_data_vam_action_inside_html_is_refused_at_render) (VAM PR 360)
Status: met (VAM PR 360)

**BK-R61** WHEN an `Html` block has CSS THE SYSTEM SHALL scope that CSS to the block with one wrapper class.
Proves: unit tests vam-spec blocks::tests::render::html_blocks (html_css_is_scoped_to_its_block_with_one_wrapper_class, a_style_in_html_that_the_cleaner_refuses_comes_back_as_an_error) (VAM PR 360)
Status: met (VAM PR 360)

**BK-R62** WHEN `Html` text totals over 8 KiB in a card, or over 32 KiB in an app page (grammar.md section 12), THE SYSTEM SHALL refuse it with `too_many`.
Proves: unit tests vam-spec blocks::tests::caps::html_cap (html_over_8_kib_in_a_card_is_too_many, html_totals_over_32_kib_in_an_app_page_are_too_many) (VAM PR 358)
Status: met (VAM PR 358)

**BK-R63** WHEN an app page's `page.blocks` is over 64 KiB THE SYSTEM SHALL refuse it with `too_many` before parsing.
Proves: unit tests vam-spec blocks::tests::caps::app_caps (a_page_over_64_kib_is_too_many_before_parsing, over_400_statements_is_too_many, over_2000_painted_components_is_too_many_with_references_expanded, deeply_shared_references_cannot_blow_up_the_check, nesting_deeper_than_16_is_too_deep, hostile_bracket_nesting_is_refused_not_overflowed) (VAM PR 358)
Status: met (VAM PR 358)

**BK-R81** WHEN an app page has over 400 statements THE SYSTEM SHALL refuse it with `too_many`.
Proves: unit tests vam-spec blocks::tests::caps::app_caps (a_page_over_64_kib_is_too_many_before_parsing, over_400_statements_is_too_many, over_2000_painted_components_is_too_many_with_references_expanded, deeply_shared_references_cannot_blow_up_the_check, nesting_deeper_than_16_is_too_deep, hostile_bracket_nesting_is_refused_not_overflowed) (VAM PR 358)
Status: met (VAM PR 358)

**BK-R82** WHEN an app page paints over 2 000 components (static count, references expanded) THE SYSTEM SHALL refuse it with `too_many`.
Proves: unit tests vam-spec blocks::tests::caps::app_caps (a_page_over_64_kib_is_too_many_before_parsing, over_400_statements_is_too_many, over_2000_painted_components_is_too_many_with_references_expanded, deeply_shared_references_cannot_blow_up_the_check, nesting_deeper_than_16_is_too_deep, hostile_bracket_nesting_is_refused_not_overflowed) (VAM PR 358)
Status: met (VAM PR 358)

**BK-R83** WHEN an app page or a card nests deeper than 16 THE SYSTEM SHALL refuse it with `too_deep`.
Proves: unit tests vam-spec blocks::tests::caps::app_caps (a_page_over_64_kib_is_too_many_before_parsing, over_400_statements_is_too_many, over_2000_painted_components_is_too_many_with_references_expanded, deeply_shared_references_cannot_blow_up_the_check, nesting_deeper_than_16_is_too_deep, hostile_bracket_nesting_is_refused_not_overflowed) (VAM PR 358)
Status: met (VAM PR 358)

**BK-R64** WHEN a card's `page.blocks` is over 16 KiB THE SYSTEM SHALL refuse it with `too_many` before parsing.
Proves: unit tests vam-spec blocks::tests::caps::card_caps (a_page_over_16_kib_is_too_many_before_parsing, over_80_statements_is_too_many, over_400_painted_components_is_too_many, nesting_deeper_than_16_is_too_deep) (VAM PR 358)
Status: met (VAM PR 358)

**BK-R84** WHEN a card has over 80 statements THE SYSTEM SHALL refuse it with `too_many`.
Proves: unit tests vam-spec blocks::tests::caps::card_caps (a_page_over_16_kib_is_too_many_before_parsing, over_80_statements_is_too_many, over_400_painted_components_is_too_many, nesting_deeper_than_16_is_too_deep) (VAM PR 358)
Status: met (VAM PR 358)

**BK-R85** WHEN a card paints over 400 components (static count, references expanded) THE SYSTEM SHALL refuse it with `too_many`.
Proves: unit tests vam-spec blocks::tests::caps::card_caps (a_page_over_16_kib_is_too_many_before_parsing, over_80_statements_is_too_many, over_400_painted_components_is_too_many, nesting_deeper_than_16_is_too_deep) (VAM PR 358)
Status: met (VAM PR 358)

**BK-R65** WHEN one children list has over 60 items in an app page, or over 40 in a card, THE SYSTEM SHALL refuse it with `too_many`.
Proves: unit tests vam-spec blocks::tests::caps::item_caps (a_children_list_is_capped_at_60_in_an_app_and_40_in_a_card, one_string_over_2000_chars_is_too_many, a_table_over_12_columns_is_too_many, a_table_over_3_row_actions_is_too_many, a_form_over_32_fields_is_too_many, tabs_over_8_are_too_many, a_chart_over_6_series_is_too_many, page_json_over_32_actions_in_an_app_or_8_in_a_card_is_too_many) (VAM PR 358)
Status: met (VAM PR 358)

**BK-R86** WHEN one string is over 2 000 chars THE SYSTEM SHALL refuse it with `too_many`.
Proves: unit tests vam-spec blocks::tests::caps::item_caps (a_children_list_is_capped_at_60_in_an_app_and_40_in_a_card, one_string_over_2000_chars_is_too_many, a_table_over_12_columns_is_too_many, a_table_over_3_row_actions_is_too_many, a_form_over_32_fields_is_too_many, tabs_over_8_are_too_many, a_chart_over_6_series_is_too_many, page_json_over_32_actions_in_an_app_or_8_in_a_card_is_too_many) (VAM PR 358)
Status: met (VAM PR 358)

**BK-R87** WHEN a Table has over 12 columns THE SYSTEM SHALL refuse it with `too_many`.
Proves: unit tests vam-spec blocks::tests::caps::item_caps (a_children_list_is_capped_at_60_in_an_app_and_40_in_a_card, one_string_over_2000_chars_is_too_many, a_table_over_12_columns_is_too_many, a_table_over_3_row_actions_is_too_many, a_form_over_32_fields_is_too_many, tabs_over_8_are_too_many, a_chart_over_6_series_is_too_many, page_json_over_32_actions_in_an_app_or_8_in_a_card_is_too_many) (VAM PR 358)
Status: met (VAM PR 358)

**BK-R88** WHEN a Table has over 3 row actions THE SYSTEM SHALL refuse it with `too_many`.
Proves: unit tests vam-spec blocks::tests::caps::item_caps (a_children_list_is_capped_at_60_in_an_app_and_40_in_a_card, one_string_over_2000_chars_is_too_many, a_table_over_12_columns_is_too_many, a_table_over_3_row_actions_is_too_many, a_form_over_32_fields_is_too_many, tabs_over_8_are_too_many, a_chart_over_6_series_is_too_many, page_json_over_32_actions_in_an_app_or_8_in_a_card_is_too_many) (VAM PR 358)
Status: met (VAM PR 358)

**BK-R89** WHEN a Form has over 32 fields THE SYSTEM SHALL refuse it with `too_many`.
Proves: unit tests vam-spec blocks::tests::caps::item_caps (a_children_list_is_capped_at_60_in_an_app_and_40_in_a_card, one_string_over_2000_chars_is_too_many, a_table_over_12_columns_is_too_many, a_table_over_3_row_actions_is_too_many, a_form_over_32_fields_is_too_many, tabs_over_8_are_too_many, a_chart_over_6_series_is_too_many, page_json_over_32_actions_in_an_app_or_8_in_a_card_is_too_many) (VAM PR 358)
Status: met (VAM PR 358)

**BK-R90** WHEN a Tabs has over 8 tabs THE SYSTEM SHALL refuse it with `too_many`.
Proves: unit tests vam-spec blocks::tests::caps::item_caps (a_children_list_is_capped_at_60_in_an_app_and_40_in_a_card, one_string_over_2000_chars_is_too_many, a_table_over_12_columns_is_too_many, a_table_over_3_row_actions_is_too_many, a_form_over_32_fields_is_too_many, tabs_over_8_are_too_many, a_chart_over_6_series_is_too_many, page_json_over_32_actions_in_an_app_or_8_in_a_card_is_too_many) (VAM PR 358)
Status: met (VAM PR 358)

**BK-R91** WHEN a chart has over 6 series THE SYSTEM SHALL refuse it with `too_many`.
Proves: unit tests vam-spec blocks::tests::caps::item_caps (a_children_list_is_capped_at_60_in_an_app_and_40_in_a_card, one_string_over_2000_chars_is_too_many, a_table_over_12_columns_is_too_many, a_table_over_3_row_actions_is_too_many, a_form_over_32_fields_is_too_many, tabs_over_8_are_too_many, a_chart_over_6_series_is_too_many, page_json_over_32_actions_in_an_app_or_8_in_a_card_is_too_many) (VAM PR 358)
Status: met (VAM PR 358)

**BK-R92** WHEN `page.json` has over 32 actions for an app page, or over 8 for a card, THE SYSTEM SHALL refuse it with `too_many`.
Proves: unit tests vam-spec blocks::tests::caps::item_caps (a_children_list_is_capped_at_60_in_an_app_and_40_in_a_card, one_string_over_2000_chars_is_too_many, a_table_over_12_columns_is_too_many, a_table_over_3_row_actions_is_too_many, a_form_over_32_fields_is_too_many, tabs_over_8_are_too_many, a_chart_over_6_series_is_too_many, page_json_over_32_actions_in_an_app_or_8_in_a_card_is_too_many) (VAM PR 358)
Status: met (VAM PR 358)

**BK-R66** WHEN a Table or List is rendered THE SYSTEM SHALL paint at most `limit` rows (default 50, max 200) then "and N more".
Proves: unit tests vam-spec blocks::tests::render::row_limit (a_table_or_list_paints_at_most_limit_rows_then_and_n_more, the_default_is_50_and_the_most_is_200, table_search_and_sort_map_to_the_runtime_attributes) (VAM PR 360)
Status: met (VAM PR 360)

**BK-R93** WHEN a chart is rendered with over 200 points THE SYSTEM SHALL draw the first 200, drop the rest and note it.
Proves: unit test vam-spec blocks::tests::render::charts (a_chart_over_200_points_draws_the_first_200_and_says_so) (VAM PR 360)
Status: met (VAM PR 360)

**BK-R67** WHEN a path is missing or null at render THE SYSTEM SHALL show `—`, and a missing list SHALL show the `empty` text.
Proves: unit test vam-spec blocks::tests::render::nulls (a_missing_or_null_path_shows_a_dash_and_a_missing_list_shows_the_empty_text) (VAM PR 360)
Status: met (VAM PR 360)

**BK-R68** WHEN an issue is returned THE SYSTEM SHALL give `severity`, `code`, `path` (`JigError` style, `jig.rs:87`, positional props named), `line`, `col`, `message` and a concrete `fix`, as JSON and as the one-line text form of grammar.md section 15.
Proves: unit tests vam-spec blocks::tests::caps::issue_format (an_issue_has_the_json_fields, the_text_form_is_one_line_per_issue, positional_arguments_are_named_by_their_prop_in_the_path, only_codes_of_the_error_model_exist) (VAM PR 358)
Status: met (VAM PR 358)

**BK-R69** WHEN a round has more than 20 issues THE SYSTEM SHALL return the first 20, errors before warnings and by line, and count the rest; warnings SHALL never block.
Proves: unit tests vam-spec blocks::tests::caps::issue_cap (more_than_20_issues_return_the_first_20_and_count_the_rest, errors_come_before_warnings_and_warnings_never_block) (VAM PR 358)
Status: met (VAM PR 358)

**BK-R15** WHEN a program renders THE SYSTEM SHALL build the HTML only from host templates in `VAM/spec/page/blocks/` and style it only with `--vam-*` theme variables, `base.css` classes and the host CSS in `VAM/spec/page/blocks/`.
Proves: unit tests vam-spec blocks::tests::render::template_allowlist (every_tag_and_class_in_the_output_comes_from_the_templates_and_host_css, the_everything_page_has_no_script_style_attribute_or_event_handler); blocks::tests::render::host_css (the_host_css_reads_theme_variables_and_never_sets_them) (VAM PR 360)
Status: met (VAM PR 360)

**BK-R70** WHEN a frame is under 520 px wide THE SYSTEM SHALL have the host CSS stack Rows, put Grids in one column (two for all-Stat grids) and scroll Tables sideways, by container queries.
Proves: unit tests vam-spec blocks::tests::render::host_css (the_narrow_rules_are_container_queries_under_520px); golden fixture app-narrow.page.json; a-blocks-page-stacks-in-a-narrow-frame
Status: met (VAM PR 360, Squrell-App PR 82)

**BK-R71** WHEN `Tabs` renders THE SYSTEM SHALL draw it as `:checked` radios with no script.
Proves: unit tests vam-spec blocks::tests::render::tabs (tabs_are_checked_radios_with_labels_and_panels_and_no_script); golden fixture app-actions.page.json; a-blocks-button-confirms-then-sends-its-action-from-the-frame
Status: met (VAM PR 360, Squrell-App PR 82)

**BK-R19** WHEN `Image` names anything but a workspace file THE SYSTEM SHALL refuse it with `bad_asset`.
Proves: unit tests vam-spec blocks::tests::usage::image (anything_but_a_workspace_file_is_bad_asset, a_relative_path_is_accepted_and_looked_up_in_the_callers_files) (VAM PR 358)
Status: met (VAM PR 358)

**BK-R94** WHEN `Image` names a workspace file THE SYSTEM SHALL list that file in the page's `assets`.
Proves: unit tests vam-spec blocks::tests::render::image_assets (an_image_lists_its_workspace_file_in_assets, a_file_that_went_missing_after_the_check_is_bad_asset) (VAM PR 360)
Status: met (VAM PR 360)

**BK-R72** WHEN `Link` has a URL other than `https:`, `mailto:` or a data path THE SYSTEM SHALL refuse it with `bad_url`.
Proves: unit tests vam-spec blocks::tests::usage::link (only_https_and_mailto_or_a_data_path_are_accepted, a_url_that_is_not_a_string_is_wrong_type) (VAM PR 358); render side blocks::tests::render::link_markup (a_data_bound_value_that_is_not_https_or_mailto_is_refused_with_bad_url) (VAM PR 360)
Status: met (VAM PR 358)

**BK-R95** WHEN a valid `Link` is rendered THE SYSTEM SHALL write it as an anchor that the cleaner rewrites to `data-vam-href` (host confirm).
Proves: unit tests vam-spec blocks::tests::render::link_markup (a_valid_link_is_an_anchor_the_cleaner_rewrites_to_data_vam_href, a_data_bound_https_or_mailto_value_is_a_link, a_missing_or_null_url_shows_the_label_as_text) (VAM PR 360)
Status: met (VAM PR 360)

**BK-R20** WHEN a program has `BarChart`, `LineChart` or `PieChart` THE SYSTEM SHALL draw it on the server as inline SVG with no script and no outside `href`.
Note: the card fixture for this scenario contains a chart.
Proves: unit tests vam-spec blocks::tests::render::charts (a_bar_chart_is_inline_svg_with_one_rect_per_point_and_no_script_or_href, series_stacked_horizontal_and_negative_values_draw_one_rect_per_value, a_line_chart_draws_paths_dots_and_an_area_when_asked, a_pie_has_one_slice_per_positive_value_and_a_donut_is_thinner); golden fixture card-chart.page.json; a-blocks-card-shows-in-the-locked-frame-with-the-org-theme
Status: met (VAM PR 360, Squrell-App PR 82)

**BK-R18** WHEN render output is ready THE SYSTEM SHALL run `vam_page::clean` on it and return the cleaner's `CleanPage`.
Proves: unit tests vam-spec blocks::tests::render::output_cleaned (the_output_is_what_vam_page_clean_returns, a_page_the_cleaner_refuses_is_returned_as_issues_not_a_page) (VAM PR 360)
Status: met (VAM PR 360)

**BK-R27** WHEN any accepted program's render output gets an error issue from `vam_page::clean` THE SYSTEM SHALL fail the test run.
Proves: unit tests vam-spec blocks::tests::render::corpus_render (every_trial_answer_renders_and_passes_the_cleaner, the 40 trial-out answers over sample data); blocks::tests::render::generated (five_hundred_generated_programs_render_with_no_cleaner_error) (VAM PR 360)
Status: met (VAM PR 360)

**BK-R73** WHEN `check` succeeds THE SYSTEM SHALL return `blocks::catalog_digest()` (SHA-256 of the catalog file, as `jig.rs:361`) with the checked program, for lane 2 to store per page version.
Proves: unit tests vam-spec blocks::tests::caps::catalog_digest (it_is_the_sha256_of_the_catalog_file, a_successful_check_returns_it_with_the_checked_program, the_catalog_file_reads_as_29_components) (VAM PR 358)
Status: met (VAM PR 358)

**BK-R74** WHEN the catalog changes within `blocks/1` THE SYSTEM SHALL fail a test if any component, prop, positional slot, default or token is removed, renamed or reordered (additive only).
Proves: unit tests vam-spec blocks::tests::caps::catalog_additive (nothing_in_the_frozen_copy_is_removed_renamed_or_reordered, the_test_notices_removed_renamed_reordered_and_changed_entries) (VAM PR 358)
Status: met (VAM PR 358)

**BK-R24** WHEN this phase lands THE SYSTEM SHALL leave the Jig catalog, IR and digest unchanged.
Proves: existing unit tests vam-spec jig::tests (digest_is_stable_and_printed, embedded_files_are_in_sync_with_the_disk) and blocks::tests::caps::jig_unchanged::blocks_leaves_the_jig_digest_alone (VAM PR 358); Squrell-App specDigest (W4)
Status: met (VAM PR 358)

## Scenarios to add (pending)

Squrell-App `e2e/page-frame.spec.ts`, Desktop Web, vamd mocked, page fixture made by `render` from a trial
card with a snapshot; the card contains a chart:
- `a-blocks-card-shows-in-the-locked-frame-with-the-org-theme`
- `a-blocks-page-stacks-in-a-narrow-frame` (BK-R70)
- `a-blocks-button-confirms-then-sends-its-action-from-the-frame` (BK-R22, BK-R59, BK-R71; the card has Tabs)

## Spec changes

| date | requirement | class | approved by | PR | note |
|---|---|---|---|---|---|
| 2026-12-24 | BK-R56, BK-R57, BK-R58 | B | coordinator 2026-12-24 19:42Z (UA1 spec) | #526 | A page cannot send a list, and an action with a list gets no unused warning (UA-R8). |
| 2026-12-08 | BK-R32, BK-R26, BK-R43 | A | coordinator, under Roshan's standing approval of 2026-12-08 07:23Z (1c plan approved in advance, 18:32Z) | (none, docs) | `render` takes a caller file source (Image assets, cleaner) and a `blocks::Theme { locale, currency, now }` (vam-spec cannot use the orchestrator's Theme); no I/O of its own; dates and `ago` in UTC from `theme.now`. |
| 2026-12-08 | BK-R15 | A | coordinator, under Roshan's standing approval of 2026-12-08 07:23Z (1c plan approved in advance, 18:32Z) | (none, docs) | Host CSS from `spec/page/blocks/` allowed alongside base.css (BK-R70 needs it). |
| 2026-12-08 | BK-R29, BK-R30 | A | coordinator, under Roshan's standing approval of 2026-12-08 07:23Z (1c plan approved in advance, 18:32Z) | (none, docs) | The 8 Dec trial run stays as history; the rerun after its fixes is the one the lock reads. Screenshots come with the renderer (W3); HTML token counts from one Sonnet HTML answer per task. |
| 2026-12-08 | BK-R22, BK-R59, BK-R70, BK-R71 | A | coordinator, under Roshan's standing approval of 2026-12-08 07:23Z (1c plan approved in advance, 18:32Z) | (none, docs) | Two scenarios added (playbook asks 3 to 8): narrow-frame stacking and a confirmed button action. |
| 2026-12-08 | BK-R72 | A (locked reference.md overrides the wider spec text; raised to the coordinator 2026-12-08) | coordinator, under Roshan's standing approval of 2026-12-08 07:23Z | VAM PR 358 | `http:` is refused as in the locked reference.md and grammar.md (`url`: `https://` or `mailto:`); "or a path" is read as a data path (grammar type words). The prototype test 11 expects `bad_url` for `http://`. |
| 2026-12-08 | BK-R52 | A | coordinator, under Roshan's standing approval of 2026-12-08 07:23Z (1c plan approved in advance, 18:32Z) | VAM PR 358 | the refusal carries `missing_prop` (grammar.md section 15 has no code for it), fix: add `schema` to page.json or commit snapshot.json. |
| 2026-12-08 | BK-R69 | A | coordinator, under Roshan's standing approval of 2026-12-08 07:23Z (1c plan approved in advance, 18:32Z) | VAM PR 358 | the rest is counted in `Failed.omitted` (and `Checked.warnings_omitted`), so `check` returns `Result<Checked, Failed>` where `Failed { issues, omitted }` (the tracker said `Vec<Issue>`). |
| 2026-12-08 | BK-R82, BK-R85 | A | coordinator, under Roshan's standing approval of 2026-12-08 07:23Z (1c plan approved in advance, 18:32Z) | VAM PR 358 | the painted count skips the two helpers `Tab` and `Col` (grammar.md section 12 counts components that paint). |
| 2026-12-08 | BK-R83 | A | coordinator, under Roshan's standing approval of 2026-12-08 07:23Z (1c plan approved in advance, 18:32Z) | VAM PR 358 | depth is the component nesting depth with `Page` at level 1, references expanded; deeper than 16 is `too_deep`. |
| 2026-12-08 | BK-R53 | A | coordinator, under Roshan's standing approval of 2026-12-08 07:23Z (1c plan approved in advance, 18:32Z) | VAM PR 358 | prototype test 23 (a Form on a card with no page.json) passed in the prototype; the spec refuses it with `unknown_action`, so the Rust parity test lists it as the one deliberate difference. |
| 2026-12-08 | BK-R19 | A | coordinator, under Roshan's standing approval of 2026-12-08 07:23Z (1c plan approved in advance, 18:32Z) | VAM PR 358 | when the caller passes a file source, `Image` also checks the file exists (`bad_asset`); with none, only the path shape. |
| 2026-12-08 | BK-R32, BK-R72 | A | coordinator, under Roshan's standing approval of 2026-12-08 07:23Z (1c plan approved in advance, 18:32Z) | VAM PR 360 | `render` returns `Result<CleanPage, Vec<Issue>>`: a data-bound `Link` value that is not `https:` or `mailto:` (BK-R72 wording: refuse it with `bad_url`) refuses the whole render with `bad_url` and never reaches the page; a null or missing url shows the label as text. The cleaner's own errors come back as `html_invalid`, `bad_asset` or `too_many`. |
| 2026-12-08 | BK-R43 | A | coordinator, under Roshan's standing approval of 2026-12-08 07:23Z (1c plan approved in advance, 18:32Z) | VAM PR 360 | `datetime` shows UTC with a ` UTC` suffix; a value that is not a date shows its own text; a half rounds up (as `Intl`); `ago` shows minutes, hours and days up to 30 days, then the date; the host's own words (`and N more`, `Updated`, `Search`, `Cancel`, `N of M points`) are in the same 12-language table. |
| 2026-12-08 | BK-R22, BK-R59, BK-R70, BK-R20 | A | coordinator, under Roshan's standing approval of 2026-12-08 07:23Z (1c plan approved in advance, 18:32Z) | VAM PR 360 | Markup the Squrell-App scenarios read: `data-block="<Component>"` on every painted component, `data-tone` for tones, Page title as `h1`, tabs as `role=tab` labels over `:checked` radios with `role=tabpanel` panels, the confirm popover (Cancel plus the real submit, labelled as the button) inside the form; Toggle sends `false` through a hidden input of the same name. |
| 2026-12-08 | BK-R61 | A | coordinator, under Roshan's standing approval of 2026-12-08 07:23Z (1c plan approved in advance, 18:32Z) | VAM PR 360 | `@keyframes`, `@font-face`, `@property`, `@layer`, `@import`, `@namespace`, `@charset` and `@page` in an `Html` block's CSS cannot nest and stay outside the wrapper rule; the cleaner judges them. |
| 2026-12-08 | BK-R20 | A | coordinator, under Roshan's standing approval of 2026-12-08 07:23Z (1c plan approved in advance, 18:32Z) | Squrell-App PR 82 | Scenario check "no script of its own" reads as: the rendered page and the chart carry no script or outside href, and the frame's only script is the app runtime (PP-R12). |
| 2026-12-26 | BK-R70 | B | Roshan, 2026-12-27 05:34Z (AH3 spec, `spec/features/app-home/3-widget-sizes.md` in Squrell-App) | AH3 | One `@media (max-width: 299.98px)` block joins the container queries: the small look of a small widget and of a narrow card in a chat (AH-R311, AH-R312). |
| 2026-12-27 | BK-R15 | B | Roshan, 2026-12-27 (AL1 spec, `spec/features/app-look/1-light-and-steady-base.md`) | AL1 | A page holds only the style of the pieces its program uses, not the whole `blocks.css` (AL-R100 to AL-R103). |
| 2026-12-27 | BK-R18 | B | Roshan, 2026-12-27 (AL1 spec, `spec/features/app-look/1-light-and-steady-base.md`) | AL1 | A page drawn by Blocks may have 15,000 elements. A document keeps 5,000 (AL-R111). |
| 2026-12-27 | BK-R37, BK-R38 | B | Roshan, 2026-12-27 (AL2 spec, `spec/features/app-look/2-look-and-layout.md`) | AL2 | The catalog has 35 pieces, and AL2 says where the new ones may stand (AL-R210, AL-R230 to AL-R235). |
| 2026-12-27 | BK-R70, BK-R71 | B | Roshan, 2026-12-27 (AL2 spec, `spec/features/app-look/2-look-and-layout.md`) | AL2 | A menu follows the width of the app (AL-R214), and a tab may show a count (AL-R242). |
| 2026-12-27 | BK-R70 | B | Roshan, 2026-12-27 (AL2 spec, `spec/features/app-look/2-look-and-layout.md`) | AL2 | A grid with a wide part is one column under 760 px (AL-R245), and a row gives buttons their own width (AL-R244). |
| 2026-12-27 | BK-R74 | B | Roshan, 2026-12-27 (AL2 spec, `spec/features/app-look/2-look-and-layout.md`) | AL2 | Icon names are kept too (AL-R231). |
| 2026-12-28 | BK-R37, BK-R38 | B | Roshan, 2026-12-28 (AL3 spec, `spec/features/app-look/3-filter-and-pop-ups.md`) | AL3 | Four more pieces, `Filter`, `Detail`, `Menu` and `Dialog`, and where they may stand (AL-R310, R311, R320, R330). |
| 2026-12-28 | BK-R48, BK-R79 | B | Roshan, 2026-12-28 (AL3 spec, `spec/features/app-look/3-filter-and-pop-ups.md`) | AL3 | `item` may also stand in `detail`, and rows inside a `Detail` are refused too (AL-R322). |
