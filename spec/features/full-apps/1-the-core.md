---
feature: full-apps
code: FA
lane: feat/full-apps
phase: FA1 (size M)
title: The core, a small program that runs an app made of files
status: verified
verified: 2026-12-29   # tests in the thread, and a separate review; not yet in a real machine
approved_by: "the coordinator, under Roshan's delegation of 2026-12-29 10:59Z: yes to all five questions, by name"
approved_at: 2026-12-29T11:16Z
spec_page: https://claude.ai/artifact/EeeXyg5d9SmFYcTedgM9x4
design: "design/full-apps-small-app.md (approved by the coordinator 2026-12-29, under Roshan's delegation of 10:59Z)"
tracker: .cursor/workstreams/full-apps.md
repos: [VAM]
new_routes: []
changed_routes: []
new_internal_messages: []   # `vam-app` talks over stdin and stdout; the wire changes in FA2
new_programs:
  - "`vam-app`, in the machine image (design, section 2)"
new_dependencies: []        # `rusqlite` is in the workspace; one more of its features, `column_decltype`
changed_requirements: [HH-R12, HH-R13, HH-R16, HH-R50, HH-R51]   # one more program, as for `vam-ask`
id_range: FA1 uses FA-R1 to FA-R18 (FA-R19 to FA-R29 stay free); FA2 starts at FA-R30
depends_on_specs:
  - agent-apps/6-ask-the-data.md (UA-R87, UA-R91, UA-R99, the pattern)
  - page-apps/1-page-apps.md (AP-R10, AP-R11, AP-R31), read-anything/1-read-documents.md (RA-R10, RA-R18)
  - harness-hardening/1-reader-in-the-kit.md and 5-node-check.md
locked_decisions_relied_on:
  - VAM never opens an app's database. The core sends only data, never blocks.
  - What runs is the published version, handed over with each request.
  - The core is started for each request (design, section 9, question 4).
  - It has no network and reaches only the app's data folder.
  - The number of change files that were run is kept inside `app.db`.
---

# FA1: The core

Notes: code read on `feat/full-apps` `241215fe`. "Tested" means in small programs outside VAM, with VAM's SQLite, 3.54.1.

**The core** is `vam-app`. **Value**: what an action takes. **Fault**: a mistake in the files. A request is a **check**, a
**look**, a **prepare** or a **press**.

## Intent

One small program reads an app's files, runs its questions and actions, and names each mistake with its fix.

## Out of scope

- Publishing, press wiring and `page.json` (FA2). `changes/` (FA3). `try_app`, `use_app`, the guide (FA4). Opening (FA6).
- `screens/`, `parts/`, `logic/`, `design/`, `look.json`, long lists in pages, buttons for connected tools.

## Allowed routes

None new or changed.

## Requirements

### The files

**FA-R1** WHEN vamd or the core reads an app's files THE SYSTEM SHALL use one shared reader in `vam-spec`, which never runs SQL and needs no SQLite. It gives the questions, the actions with their values, mark, message and description, the notes, and each SQL statement with its line, or all faults (FA-R4). The types of the request and the answer live in `vam-spec` too.
Proves: unit test: vam-spec `app_files::tests::the_to_do_app_is_read`; it builds without default features (`cargo check -p vam-spec --no-default-features`)
Status: met

**FA-R2** WHEN the files are read THE SYSTEM SHALL accept only `app.blocks`, `queries.sql`, `actions.sql`, `tables.sql` (all four needed) and `sample.sql`, at most 256 KB together. `queries.sql` and `actions.sql` hold at least one entry each, because without an action nothing could ever fill the tables. `tables.sql` makes at least one table, else the fault is "make at least one table", because a look would ask for a prepare forever. `data/` belongs to VAM: whoever collects the files leaves it out, and the reader refuses it with "VAM makes it". `changes/` holds the change files, which count in the 256 KB (FA-R60, FA3). The folders and files under Out of scope get "not in this part yet", `page.json` gets "VAM makes it" too, and any other name is refused with a near name if there is one.
Proves: unit tests: vam-spec `app_files::tests::` `a_file_that_an_app_does_not_have_is_refused_by_name`, `a_missing_file_is_named_and_only_the_sample_may_be_left_out`, `tables_sql_makes_a_table`, `all_files_together_hold_at_most_256_kb`, `a_question_is_a_name_many_or_one_and_one_statement`, `an_action_takes_values_one_mark_a_message_and_a_description` (no entry); vam-app `tests/check.rs` `a_check_refuses_tables_sql_that_ends_with_no_table`, `tests/prepare.rs` `tables_sql_that_ends_with_no_table_keeps_nothing`
Status: met

**FA-R3** WHEN the reader reads an SQL file THE SYSTEM SHALL follow this grammar:

| | |
|---|---|
| Question | `-- name: todos :many` or `:one`, then one statement. It takes no values, so any parameter in it is a fault |
| Action | `-- name: add (title: text, due: date = null) :free "Added {title}"`, then one or more statements. The brackets may be left out when there are no values |
| Mark | `:free` or `:ask`, exactly one. The reader gives it back, and the core does not act on it |
| Message and description | Both optional, as today. The description is the `--` line right under the header |
| A value in SQL | `:title`. `?`, `?1`, `@title` and `$title` are faults |
| Note | In `tables.sql`, for agents: the `--` lines right above `create table` or `create view` belong to the table, and a `--` at the end of a column's line to that column. Joined to one line; the limits of UA-R97 hold |
| Names | `[a-z][a-z0-9_]{0,39}`, once per file; `back` and `go_...` for actions and `here` for questions are kept free and are a fault; at most 32 actions, and 32 values each (the limits of `page.json`) |
| Values | `text`, `integer`, `number`, `date`, `boolean`. After `=`, a default as in JSON, of that type, or `null`. Without one the value is required |
| Words | The message and the description are one line of 1 to 200 characters. `{value}` in the message must be a value of that action. The message is read as a JSON text, so it may hold a quote as `\"` |

A line that starts with `--` and `name:`, in any case or spacing, is a header. Inside text and `/* */` it is not, and in `tables.sql` and `sample.sql` it is a plain comment. A statement ends at `;`, at the next header or at the end of the file, but not at a `;` inside text, a comment, a quoted name or the body of a trigger. A `/*` that is never closed is a fault, because an entry after it would vanish. The core gives SQLite one statement at a time, and more than one is a fault.
Proves: unit tests: vam-spec `app_files::tests::` `a_question_is_a_name_many_or_one_and_one_statement`, `an_action_takes_values_one_mark_a_message_and_a_description`, `an_app_has_at_most_32_actions_and_an_action_32_values`, `a_default_is_json_of_exactly_the_declared_type`, `a_value_has_a_name_and_one_of_five_types`, `the_message_and_description_are_one_short_line`, `a_note_belongs_to_a_table_a_column_or_neither`, `a_note_keeps_the_limits_of_page_json`, `tables_and_sample_take_no_values_and_a_name_line_there_is_a_comment`, `line_ends_of_windows_give_the_same_app_and_the_same_lines`, and `app_files::sql::tests`; vam-app `tricky_texts_are_cut_where_sqlite_cuts_them`, `an_unclosed_text_is_refused_by_both`; vam-spec `app_files::tests::everything_that_sqlite_reads_as_a_parameter_is_refused_in_every_file`; vam-app `tests/cut.rs` `a_parameter_of_sqlite_is_a_parameter_of_the_cutter`, `tests/check.rs` `a_parameter_that_the_reader_did_not_find_is_a_fault_of_a_check`
Status: met

**FA-R4** WHEN there are faults THE SYSTEM SHALL list up to 20 at once, each with the file, the line, the question or action, what is wrong in at most 500 characters, and a fix, such as "actions.sql, line 4, action add: table todo has no column named titel. Did you mean title?" Near names come from the tables, columns, values, types or file names, with the measure that the page check uses. A value that is used but not declared, or declared but used in neither the SQL nor the message, is a fault.
Proves: unit tests: vam-spec `app_files::tests::` `a_file_that_an_app_does_not_have_is_refused_by_name`, `a_value_has_a_name_and_one_of_five_types`, `a_value_is_declared_and_used`, `at_most_20_faults_come_by_file_and_line_with_short_words`; vam-app `tests/faults.rs`: `a_wrong_table_has_a_near_name`, `a_wrong_column_has_a_near_name`, `a_wrong_column_of_an_insert_is_named_as_in_the_spec`, `a_wrong_column_of_an_update_has_its_line_and_a_near_name`, `a_wrong_value_keeps_sqlites_words`, `a_wrong_function_or_call_keeps_sqlites_words`, `a_syntax_error_has_the_line_where_sqlite_stopped`, `an_error_without_a_position_has_the_line_of_its_statement`, `a_broken_view_points_at_the_view_in_tables_sql`, `a_broken_trigger_is_found_when_the_action_has_the_same_name`, `a_wrong_function_or_table_in_a_trigger_points_at_the_trigger`, `the_words_of_a_fault_are_at_most_500_characters`, `of_21_faults_the_first_20_are_listed`; vam-spec `app_files::tests::the_worst_files_are_read_in_2_s`; vam-app `tests/faults.rs` `an_app_with_thousands_of_faults_is_checked_in_a_short_time`, `the_20_faults_that_are_listed_are_the_first_by_file_and_line`
Status: met

**FA-R5** WHEN a statement is read THE SYSTEM SHALL check its first word: `select`, `with` or `values` in a question; also `insert`, `replace`, `update` or `delete` in an action; `insert` or `with` in `sample.sql`; and `create` with `table`, `index`, `unique index`, `view` or `trigger` in `tables.sql`. A change file has its own first words (FA-R61). `create table ... as` is refused, because it brings rows. Tested: SQLite's list (FA-R10) misses this one, `explain`, `reindex`, and `vacuum` in a check.
Proves: unit tests: vam-spec `app_files::tests::` `each_file_allows_its_first_words`, `only_some_things_can_be_created_and_no_table_brings_rows`
Status: met

### Request and answer

**FA-R6** WHEN the core starts THE SYSTEM SHALL read one JSON request of at most 2 MiB from its input, print one JSON answer and end. The request holds the kind (also `trial`, FA-R70), the files, the absolute path of the data folder (not for a check), for a check the published tables as `old` (FA-R63), the action with its values (for a press) and the time limit. The answer has the shape that an app's program gives today (AP-R31), and one more part: `ok`, `result.message`, `state` (the data, by question) or `error` with `code` and `message`. The new part, `core`, may hold `more` (questions with more rows), `faults`, `needs` (FA-R12, FA-R66), `changes` (FA-R67) and `columns` (FA-R7). `app_output` drops parts it doesn't know today, so FA1 makes it hand `core` on; answers without it read as before. An answer with `needs` or `faults` and no saved press is an `error` with the code `needs_prepare` or `app_faults`. A request it can't read ends with code 2 and a fixed line. It logs no value, file or row.
Proves: unit tests: vam-spec `app_output::tests::` `core_is_kept_for_each_kind_of_answer`, `an_old_answer_reads_as_before_also_one_with_a_core_of_its_own`; tests of the program: vam-app `tests/program.rs` (no environment) `a_look_answers_with_no_environment_and_changes_nothing`, `a_check_answers_the_columns_or_the_faults_and_opens_no_file`, `a_press_and_a_prepare_answer_with_the_data`, `a_request_that_can_not_be_read_ends_with_code_2_and_a_fixed_line`, `no_stream_holds_what_the_answer_is_not_about`; `tests/end.rs` `a_panic_ends_with_code_2_a_fixed_line_and_no_answer`; vam-spec `app_output::tests::core_keeps_the_columns_of_every_question`
Status: met

**FA-R7** WHEN a check comes THE SYSTEM SHALL build the tables in memory, prepare every question and action, run the questions with no rows, then add `sample.sql`, if there is one, and run them again, and open no file. With `old`, it also runs the new change files on the old tables and compares (FA-R63, FA-R64). Column names (FA-R9) are checked here too, without any row. It answers all faults, or only those of `tables.sql` if it has any, since the rest would just say that the tables are missing. Without faults it answers the columns of each question with the declared type if SQLite knows it, so a publish can check the page before there are rows.
Proves: unit tests: vam-app `tests/check.rs`: `a_check_with_no_rows_gives_each_column_with_its_declared_type`, `a_check_finds_a_bad_column_name_without_any_row`, `every_part_of_an_app_is_checked_and_all_faults_are_listed`, `a_check_runs_the_questions_again_with_the_sample_rows`, `a_sample_row_that_breaks_a_rule_is_named_with_its_line`, `an_action_whose_trigger_is_wrong_points_at_the_trigger`, `a_check_touches_no_file`
Status: met

### Values and data

**FA-R8** WHEN a press comes THE SYSTEM SHALL check its values with the check that vamd uses (`app_input`, where `text` is `string`), fill in the default for a value that is missing, null or, unless it is `text`, blank, and give SQLite: `text` and `date` as text, `integer` as a whole number, `number` always as a real one, so that 5 / 2 is 2.5, and `boolean` as 1 or 0. Values never become SQL text. A whole number that does not fit 64 bits is refused. In the message null is shown as nothing, a boolean as `true` or `false`, and a number as JSON writes it, so 2.50 shows as 2.5. The message is filled in one pass, so braces inside a value stay as they are, and is cut at 200 characters.
Proves: unit tests: vam-app `tests/values.rs`: `each_type_reaches_sqlite_as_its_own`, `a_value_that_is_sent_as_text_becomes_its_type_and_shows_as_sent`, `a_number_is_always_a_real_one`, `a_whole_number_holds_64_bits_and_comes_back_from_text`, `a_value_of_the_wrong_type_is_refused`, `a_missing_a_null_and_a_blank_value_get_the_default`, `null_reaches_sqlite_as_null_and_shows_as_nothing`, `a_value_without_a_default_is_required`, `braces_inside_a_value_stay_and_the_message_is_cut`; `tests/program.rs` `a_large_value_that_the_message_uses_often_stays_within_the_memory`
Status: met

**FA-R9** WHEN a question gives rows THE SYSTEM SHALL answer `:many` as a list and `:one` as its first row, or null without one. Whole numbers stay exact beyond 2^53: VAM draws them as text and a button sends them back as text. Null and infinite numbers read null, and a blob `"<n bytes>"` (UA-R91). Two columns with one name, or a name that is not made of letters, digits and `_`, are a fault in a check and in every run: "add `as total`".
Proves: unit tests: vam-app `tests/rows.rs`: `each_kind_of_value_reads_as_json`, `a_whole_number_beyond_2_to_the_53_comes_out_exact`, `many_is_a_list_and_one_is_the_first_row_or_null`, `a_bad_column_name_is_a_fault_in_a_look_too_with_no_part_of_the_data`, `two_names_that_differ_only_in_case_are_two_names`; `tests/check.rs` `a_check_finds_a_bad_column_name_without_any_row`; `tests/values.rs` `a_whole_number_holds_64_bits_and_comes_back_from_text`
Status: met

### What SQL may do

**FA-R10** WHEN SQL from the files runs THE SYSTEM SHALL let SQLite allow only what its place needs, on `main` alone. Everywhere: select, read, recursion and functions, never `load_extension` or `fts3_tokenizer`, which gives and takes a memory address. In an action also insert, update and delete, and in `sample.sql` insert, but not on SQLite's own tables. A trigger of the app may insert, update and delete there too, so sample rows can set it off. In `tables.sql` also making tables, indexes, views and triggers. So these are refused: other database files, extensions, `PRAGMA` and the `pragma_` functions, `VACUUM`, temporary and virtual tables (question 1), dropping and altering (a change file may do both, FA-R65), and `begin`, `commit` or `savepoint`. Code in the file's schema is not trusted, the schema can't be written directly, foreign keys count, and `"text"` in double quotes is a name and never a text, with one exception: SQLite always reads `default "abc"` in `create table` as a text, and that stays so.
Proves: unit tests: vam-app `tests/rule.rs` (the hash of `app.db` before and after): `what_no_place_may_do_is_refused_in_each_plain_behind_a_comment_and_inside_with`, `a_with_name_that_hides_a_refused_step_is_refused_too`, `each_of_these_is_stopped_by_the_list_itself`, `inside_a_trigger_the_same_is_refused_when_it_is_set_off`, `a_question_only_reads`, `an_action_writes_rows_of_the_app_and_nothing_else`, `sample_sql_only_inserts_outside_a_trigger`, `a_sample_row_that_sets_off_an_updating_trigger_works`, `tables_sql_makes_tables_indexes_views_and_triggers_and_writes_no_row`, `a_schema_that_an_app_db_brings_along_is_not_trusted`, `a_call_that_was_written_into_the_schema_by_force_is_not_run`, `virtual_tables_of_the_file_and_their_helper_tables_stay_as_they_are`, `extensions_and_direct_writes_to_the_schema_are_locked_without_the_list_too`, `foreign_keys_count`, `double_quotes_are_a_name_and_never_a_text_but_in_a_default`; `rule::tests::an_action_code_that_is_not_named_is_refused_everywhere`; `tests/rule.rs` `a_table_or_view_of_the_app_whose_name_starts_with_pragma_is_its_own`, `a_pragma_function_stays_refused_beside_a_table_of_a_similar_name`, `a_batch_keeps_a_virtual_table_of_the_file_on_the_list`; `tests/check.rs` `a_table_that_takes_the_name_of_a_virtual_table_is_its_own_at_once`
Status: met

**FA-R11** WHEN a look, or the questions after a press, run THE SYSTEM SHALL make a change impossible: for a look the file is opened read-only, SQLite is set to query only, and only the list for questions holds. A link in place of `app.db` is not followed.
Proves: unit tests: vam-app `tests/look.rs` `a_question_can_not_change_the_file` (a delete with `returning`), `a_link_or_a_folder_in_place_of_a_file_of_the_database_is_damaged`; `tests/press.rs` `a_question_can_not_write_after_a_press`; `tests/program.rs` `a_folder_without_the_right_to_write_can_be_looked_at_and_stays_as_it_is`
Status: met

### Tables, look and press

**FA-R12** WHEN a look finds that it would have to write THE SYSTEM SHALL change nothing and answer `needs`: `tables` when `app.db` is missing, empty or has no tables, `repair` when a write was cut off or the file is in WAL mode, or `changes` when change files have not run (FA-R66). VAM then sends a prepare. A prepare lets SQLite repair the file, leaves WAL mode, makes the tables if there are none, runs the missing changes (FA-R67), and answers like a look. A press does the same first. A damaged file gives `damaged` with the advice to go back to older data, and is never replaced; a link or a folder in place of `app.db` gives `damaged` too, and so does an `app.db` with more than one name (a hard link). When the data folder itself is missing, a look answers `needs: tables`, and a prepare or a press ends with code 2 (FA-R6): VAM makes the folder, not the core. When a question fails on a look or a prepare, for example because the tables are not the ones it expects, the answer is `app_faults` with the question (FA-R4), and no part of the data.
Proves: unit tests: vam-app `tests/look.rs` (each look leaves the folder as it was): `no_file_and_an_empty_one_have_no_tables`, `a_database_has_tables_when_one_of_them_is_not_sqlites_own`, `a_database_with_other_tables_names_the_question_and_gives_no_data`, `a_file_that_is_no_database_is_damaged_and_never_replaced`, `a_page_that_is_damaged_inside_the_file_is_found_when_it_is_read`, `a_file_in_wal_mode_is_not_opened_by_a_look`, `rows_that_are_still_in_the_wal_file_are_kept`, `a_wal_file_beside_a_file_that_is_not_in_wal_mode_is_not_opened_by_a_look`, `a_link_or_a_folder_in_place_of_a_file_of_the_database_is_damaged`, `a_database_with_a_second_name_is_damaged_and_stays_as_it_is`, `a_data_folder_that_is_not_there_has_no_tables`, `a_journal_of_a_running_write_is_no_reason_to_repair`; `tests/between.rs` (a killed process) `a_start_that_is_killed_after_any_statement_leaves_all_tables_or_none`, `a_press_that_is_killed_after_any_statement_keeps_all_of_it_or_nothing`, `a_first_press_that_is_killed_leaves_no_half_of_anything`; `tests/program.rs` `a_prepare_or_a_press_without_its_data_folder_ends_with_code_2`
Status: met

**FA-R13** WHEN the tables are made THE SYSTEM SHALL run all of `tables.sql` once, in one transaction, and in it set `user_version` to the number of change files the app has, and runs none of them (FA-R77). Two at once make them once. It never runs on this file again, and `sample.sql` never touches it.
Proves: unit tests: vam-app `tests/between.rs` `a_start_that_is_killed_after_any_statement_leaves_all_tables_or_none`, `of_two_starts_the_second_finds_the_tables_that_the_first_made_meanwhile`; `tests/program.rs` `eight_at_once_make_the_tables_once`; `tests/prepare.rs` `a_prepare_makes_the_tables_and_answers_like_a_look` (no sample row), `tables_sql_does_not_run_again_on_a_file_that_has_tables` (without `if not exists`), `when_one_statement_of_tables_sql_fails_nothing_of_it_stays`
Status: met

**FA-R14** WHEN a press runs THE SYSTEM SHALL run all statements of the action in one transaction, stop at the first that fails, and undo everything. The answer is then `refused`, with the text of the app's own `raise` or SQLite's words for a broken rule, and says that nothing was changed. An unknown action gives a near name.
Proves: unit tests: vam-app `tests/press.rs` `a_statement_that_fails_undoes_the_whole_action` (a second statement, `raise(rollback)`, `insert or rollback`, a foreign key, also a deferred one), `an_unknown_action_gives_a_near_name`, `what_can_not_run_makes_and_repairs_nothing`, `a_press_saves_and_answers_with_its_message_and_the_data`
Status: met

**FA-R15** WHEN the action is saved THE SYSTEM SHALL run the questions after it, and a question that fails SHALL NOT undo the press: the answer has `ok` and the message, but no `state`, and the fault names the question. Otherwise an app with too much data could not delete any.
Proves: unit tests: vam-app `tests/press.rs` `a_question_that_fails_after_a_press_does_not_undo_it`; `tests/limits.rs` `a_question_that_runs_out_of_time_after_a_press_does_not_undo_it`, `a_press_whose_data_is_too_much_stays_saved`; `press::tests::data_that_can_not_be_locked_is_named_on_the_first_question`; `tests/program.rs` `a_question_that_needs_too_much_memory_after_a_press_does_not_undo_it`; `tests/watchdog.rs` `a_question_that_the_watchdog_ends_after_a_press_is_named_and_the_row_is_there`
Status: met

### Limits

**FA-R16** WHEN a request runs THE SYSTEM SHALL keep these limits. Their errors hold for a look, a prepare, a check and a press that is not saved yet; after the save FA-R15 holds:

| | |
|---|---|
| Rows of a question | 200, and `more` names it when there are more |
| The whole answer | 256 KB, what the message carries today. Over it nothing is cut: `too_much_data`, with the largest question and "choose fewer columns". |
| Time | 10 s for a press with its questions, for a check, for a prepare that runs changes and for a trial (FA-R69), 5 s for a look or a prepare without a missing change, or less if the request says so |
| Memory | 64 MiB for SQLite, 1 MB per value, temporary data in memory, all within the 256 MiB of RA-R10 |
| `app.db` | 255 MiB. VAM saves at most 256 MiB after a press, and the saved screen counts too |
| Waiting for another writer | 1 s, then `busy` |

A full disk, an `app.db` over its limit, too much memory and a value over 1 MB have no code of their own. In an action, and while the tables are made, the answer is `refused`; in a question it is `app_faults` with the question. Both carry SQLite's words.

Proves: unit tests: vam-app `tests/limits.rs`: `a_question_gives_200_rows_and_says_when_there_are_more`, `a_check_reads_no_more_rows_than_a_look_would`, `an_answer_holds_256_kb_of_the_json_that_is_printed`, `all_questions_count_together_and_the_largest_is_named`, `the_columns_of_a_check_count_too`, `each_kind_of_request_has_its_time_or_less_if_it_says_so`, `a_question_without_end_is_stopped`, `a_value_holds_1_mb`, `app_db_grows_to_255_mib_and_not_a_page_further`, `an_app_db_that_is_over_its_limit_can_be_read_and_emptied_but_does_not_grow`, `another_writer_is_waited_for_a_second`, `the_wait_to_leave_wal_mode_ends_with_the_time`; `tests/press.rs` `a_press_waits_for_no_writer_longer_than_it_may`; `open::tests::a_connection_keeps_the_limits_of_memory_and_of_a_value`; `tests/program.rs` `too_much_memory_refuses_an_action_and_is_a_fault_of_a_question` and `a_question_that_needs_too_much_memory_after_a_press_does_not_undo_it` (a sort under and over 64 MiB); `tests/limits.rs` `many_tables_are_checked_in_a_short_time`
Status: met

**FA-R17** WHEN the time is over THE SYSTEM SHALL answer `too_slow` even if SQLite does not come back, with a watchdog as in `vam-ask`. The watchdog and the commit share one lock: before the commit it ends the program and nothing is kept, and after the commit has begun it waits for it and answers as FA-R15. So it never says "nothing was changed" about a saved press. Tested 400 times.
Proves: tests of the program: vam-app `tests/watchdog.rs`: `a_slow_like_is_ended_by_the_watchdog`, `four_hundred_presses_that_end_around_the_commit_say_what_the_file_holds`, `the_next_look_after_a_cut_off_press_asks_for_a_repair`, `a_commit_that_has_begun_is_waited_for_and_the_press_is_told_as_saved`, `a_commit_that_fails_after_the_time_saves_nothing_and_says_so`, `a_prepare_that_is_cut_off_at_its_commit_leaves_all_tables`; `run::tests::` `the_commit_holds_the_lock_until_the_press_is_saved`, `the_watchdog_says_what_is_saved_and_takes_the_one_answer`
Status: met

### Build

**FA-R18** WHEN VAM is built THE SYSTEM SHALL make `vam-app` a workspace crate and one static file, and bring it to the machine the way of `vam-ask` (UA-R99): `build-reader.sh app`; `/usr/local/bin/vam-app` in the image; `VAM_APP_PATH` for the image build; the release bundle, where `package.sh` needs `--app`; `vam node init`, where a new one rebuilds the image; `vamApp` in the base manifest's `tools`; and an optional row `app core` in `vam node check`. Without one in the bundle, `vam node init` goes on and says that apps made of files can't run. The order of lookup, which FA2 uses, is `VAM_APP_BIN`, beside `vam-runtime`, the image.
Proves: `scripts/release/test/package.test.sh`, `rootfs-reader.test.sh`; unit tests: vam-cli `cmd::node_install::tests::a_kit_without_the_reader_says_so` (install with and without it), `kit_stamp_changes_with_the_reader` (the rebuild), `cmd::node_check::tests::reader_rows_follow_the_manifest_tools` (the row); scenario `node-check-with-no-key-shows-the-local-features-and-changes-nothing`; `cargo deny`
Status: met

## Scenarios

No process scenario can exist until FA2, because nothing in VAM starts the core yet. Until then, tests run the real program.

- `node-check-with-no-key-shows-the-local-features-and-changes-nothing` also expects the row `app core`.

## Safety

- FA1 applies the locks inside SQLite (FA-R10, FA-R11). FA2, which starts the core, applies the machine's locks: the agent's
  user, no environment, 256 MiB, no network, and only the data folder, read-only for a look. Today's rules for a press are
  too wide, for they open the whole workspace. Tested: a static program opens only `app.db`, its helper files and
  `/dev/urandom`.
- In its own workspace an agent can still change `app.db` by script, as today.

## Delivery

- One pull request into `feat/full-apps`.
- First step: a static `vam-app` that answers a look. About 1.7 MB is expected, like `vam-ask`.
- The locks of a connection and the clock are shared with `vam-ask`, not copied. The near-name measure moves out of the
  `blocks` feature of `vam-spec`.
- Touches what UA-R99 lists under Delivery, and `AGENTS.md`, `NOTICE` and `installation.md`.

## Hand-offs

- **FA2**: makes the data folder, starts the core, turns the files into `page.json` with the shared reader (the notes become those of UA-R97), shows `more` on the page, and sends a prepare on `needs`.
- **FA3**: allows `changes/`, and uses `user_version`. **FA4**: loads `sample.sql` into a throwaway copy, and tells agents about the grammar and the notes.

## Spec changes

| date | requirement | class | approved by | PR | note |
|---|---|---|---|---|---|
| 2026-12-29 | HH-R12, HH-R13, HH-R16 (harness-hardening) | B | coordinator 2026-12-29 11:16Z | | The bundle and the image also get `vam-app`, and a new one rebuilds the image (FA-R18). Same row there. |
| 2026-12-29 | HH-R50, HH-R51 (harness-hardening) | B | coordinator 2026-12-29 11:16Z | | `tools` gains `vamApp`, and `vam node check` one optional row (FA-R18). Same row there. |
| 2026-12-29 | FA-R2, FA-R12 | B | coordinator 2026-12-29 11:27Z | | `tables.sql` must make at least one table. |
| 2026-12-29 | FA-R10 | B | coordinator 2026-12-29 11:27Z | | `default "abc"` in `create table` stays a text, as SQLite reads it. |
| 2026-12-29 | FA-R3, FA-R8, FA-R12, FA-R16 | B | coordinator 2026-12-29 11:27Z | | Gaps closed: no new code for a full disk, a too large file, memory or a value; how a message shows a value; `-- name:` in `tables.sql` and `sample.sql` is a comment; a missing data folder. |
| 2026-12-29 | FA-R16 | B | coordinator 2026-12-29 11:36Z; Roshan 12:13Z, on a decision card | #617 | `app.db` stops at 255 MiB, not 256: a full file could not be saved (FA-R42). |
| 2026-12-29 | FA-R3 | B | coordinator 2026-12-29 11:41Z; Roshan 12:13Z, on the same card | | A `/*` that is never closed is a fault. |
| 2026-12-29 | FA-R10 | B | coordinator 2026-12-29 13:13Z, as approver for this lane by Roshan's message of 10:59Z | | `fts3_tokenizer` is refused like `load_extension`. |
| 2026-12-29 | FA-R7 | B | coordinator 2026-12-29 13:13Z, the same way | | When `tables.sql` has faults, a check answers only those. |
| 2026-12-29 | FA-R8 | A | coordinator 2026-12-29 13:13Z, the same way | | A number in a message shows as JSON writes it. |
| 2026-12-29 | FA-R12 | B | coordinator 2026-12-29 14:13Z, the same way | #619 | An `app.db` with more than one name (a hard link) is `damaged`: after a crash, another app that shares the file could overwrite a saved press. Built in FA2. |
| 2026-12-29 | FA-R2, FA-R5 | B | coordinator 2026-12-29 11:52Z | | `changes/` is allowed, with its own first words (FA-R60, FA-R61). From FA3, `full-apps/3-tables-that-change.md`. |
| 2026-12-29 | FA-R6, FA-R7 | B | coordinator 2026-12-29 11:52Z | | Kind `trial`, `old` in a check, `core.changes`, the error `change_failed` (FA-R63, FA-R67, FA-R68, FA-R70). From FA3, `full-apps/3-tables-that-change.md`. |
| 2026-12-29 | FA-R10 | B | coordinator 2026-12-29 11:52Z | | A change file may also alter and drop, and foreign keys are checked before the commit (FA-R65). From FA3, `full-apps/3-tables-that-change.md`. |
| 2026-12-29 | FA-R12, FA-R13 | B | coordinator 2026-12-29 11:52Z | | `needs: changes`; only a prepare runs changes; new tables take the number of change files (FA-R66, FA-R77). From FA3, `full-apps/3-tables-that-change.md`. |
| 2026-12-29 | FA-R16 | B | coordinator 2026-12-29 11:52Z | | 10 s for a prepare that runs changes, and for a trial (FA-R69). From FA3, `full-apps/3-tables-that-change.md`. |
| 2026-12-29 | FA-R6 (full-apps) | B | coordinator 2026-12-29 12:03Z | | One more kind of request, `sample`, which only a test sends (FA-R94) |
| 2026-12-30 | FA-R2, FA-R5 | B | coordinator 2026-12-30T19:20Z | | `screens/`, `queries/`, `actions/` are read (FA-R240), with first words of their own. From FA10, `full-apps/10-screens.md`. |
| 2026-12-30 | FA-R3 | B | coordinator 2026-12-30T19:20Z | | `:page N` in a header (FA-R251); a question may use route values (FA-R250). From FA10, `full-apps/10-screens.md`. |
| 2026-12-30 | FA-R6, FA-R7 | B | coordinator 2026-12-30T19:20Z | | `at` in the request; `at`, `gone`, `pages`, `picture` in the answer (FA-R255 to FA-R261). From FA10, `full-apps/10-screens.md`. |
| 2026-12-30 | FA-R16 | B | coordinator 2026-12-30T19:20Z | | `picture` has its own 256 KB (FA-R261). From FA10, `full-apps/10-screens.md`. |
| 2026-12-30 | FA-R3 | B | coordinator for Roshan | | A third mark `:approvers`, and the name `person` is kept free (team-apps TA-R170, TA-R180) |

## Questions to the owner

All five are **not in the design**. The coordinator answered yes to each, under Roshan's delegation, 2026-12-29 11:16Z.

1. May virtual tables, such as full-text search, be refused for now? `use_app` can't ask them either.
   **Recommended: yes.** `like` still works.
2. May a press be refused when `app.db` would pass 256 MiB? That is the default limit of a data folder, and VAM
   could not save more. **Recommended: yes.**
3. May the names `back`, `go_...` (actions) and `here` (questions) be kept free now? The trial needs them for many screens,
   and taking them later would break apps. **Recommended: yes**, as a fault in FA-R3.
4. `date('now')` is UTC, so in India it gives yesterday until 05:30. May FA1 leave it so? Today's apps do the same.
   **Recommended: yes**, and FA4's guide says it. Local time is a follow-up in
   the tracker.
5. May the core use the limits and codes that the design does not give? They are 2 MiB for a request, 20 faults, 64 MiB of
   SQLite memory, 1 MB per value, 10 s for a check, 1 s of waiting, and the codes in FA-R6, FA-R12, FA-R14, FA-R16 and
   FA-R17. **Recommended: yes.** They follow `vam-ask`, and they stay inside VAM.
