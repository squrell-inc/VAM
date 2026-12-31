---
feature: full-apps
code: FA
lane: feat/full-apps
phase: FA3 (size M)
title: Tables that change, a new column keeps all data
status: verified
approved_by: "the coordinator, under Roshan's delegation of 2026-12-29 10:59Z: yes to all nine questions, by name"
approved_at: 2026-12-29T11:52Z
spec_page: https://claude.ai/artifact/3DeNo5Z2HLufv9ermNHrkX
design: "design/full-apps-small-app.md (approved 2026-12-29), sections 3, 4 and 6"
tracker: .cursor/workstreams/full-apps.md
repos: [VAM]
new_routes: []
changed_routes:
  - "GET /v1/pages/{id}/data and GET /v1/pages/{id}: `cause` may be `tables_changed` (question 5)"
changed_internal_messages: []   # inside the request of FA-R6: the kind `trial` and the parts of FA-R66 and FA-R70
changed_requirements: [FA-R2, FA-R5, FA-R6, FA-R7, FA-R10, FA-R12, FA-R13, FA-R16, FA-R32, FA-R35, FA-R36, FA-R38, FA-R40, FA-R41, FA-R42, FA-R43, FA-R44, FA-R45, DS-R12, DS-R220, DS-R300]
id_range: FA3 uses FA-R60 to FA-R77 (FA-R78 to FA-R89 stay free); FA4 starts at FA-R90
depends_on_specs:
  - full-apps/1-the-core.md, 2-publish-and-press.md (all of both)
  - data-sets/1-history-file.md, 2-data-moves-in.md, 3-history-and-going-back.md
  - agent-apps/6-ask-the-data.md (UA-R90, the private copy)
locked_decisions_relied_on:
  - The number of change files that were run is kept inside `app.db`.
  - A published change file can't be edited or removed.
  - Going back changes the data, not the app. The core then runs the missing changes again.
  - VAM never opens an app's database.
---

# FA3: Tables that change

Notes: code read on `feat/full-apps` `b6fb5527`. FA1 and FA2 are not in it, so their specs count. "Tested" means in small
programs outside VAM, with VAM's SQLite, 3.54.1.

A **change file** is a file in `changes/`. The **number** is `user_version` in `app.db`: how many change files were run on it. A
change is **missing** when the app has more files than the number says. The **old tables** are `tables.sql` of the published
version, and a **new change file** is one that the published version doesn't have. A **trial** is a new kind of request to the core.

## Intent

An agent adds a column to an app that is in use, and every row is still there, also after the owner goes back to older data.

## Out of scope

- `try_app` and the guide (FA4). Opening from the machine, and the code `app_change_failed` on it (FA6).
- Folding old change files into one. Undoing a change. Bringing back an older version of an app: VAM has no such call today.

## Allowed routes

None new. One more word for `cause` in the data history (FA-R76).

## Requirements

### The change files

**FA-R60** WHEN an app's files are read THE SYSTEM SHALL also accept `changes/<number>-<name>.sql`: three digits, from `001` on without a gap and each once, then 1 to 40 of `a-z`, `0-9` and `-`. They count in the 256 KB of FA-R2, but not towards the 40 files that a version may hold. Any other name in `changes/` is a fault that shows the right form and the next free number. So the count of files is also the number of the last one.
Proves: unit tests: vam-spec `app_files::tests::` `a_change_file_has_a_number_and_a_short_name`, `change_numbers_have_no_gap_and_each_comes_once`, `up_to_999_change_files_are_read`, `change_files_count_in_the_256_kb`; vam-orchestrator `page_publish::tests::small::more_than_40_change_files_are_published`
Status: met

**FA-R61** WHEN a change file is read THE SYSTEM SHALL cut it into statements as FA-R3 does, and need at least one. Each must begin with `create` (as in `tables.sql`, so never `create table ... as`), `alter table`, `drop` with `table`, `index`, `view` or `trigger`, `insert`, `replace`, `update`, `delete` or `with`. A parameter such as `:title` is a fault, because SQLite would silently read it as null. Every fault has file and line (FA-R4).
Proves: unit tests: vam-spec `app_files::tests::` `a_change_file_allows_its_first_words`, `a_change_file_takes_no_value_and_needs_a_statement`
Status: met

**FA-R62** WHEN an app is published again THE SYSTEM SHALL refuse if a change file of the published version is missing, has another name, or has other statements. Comments and spaces may change. The words are "changes/001-due-date.sql is published and can't change. Put it back, and add a new file for a new change". The fix holds the published text, if it has at most 4,000 characters. This holds with and without data, also after the owner deleted the data (question 3).
Proves: a-wrong-change-to-the-tables-is-not-published-and-the-old-app-stays (an edited file); unit tests: vam-orchestrator `page_publish::tests::in_line::table::` `a_published_change_file_that_is_gone_renamed_or_edited_is_refused`, `a_published_change_file_that_is_removed_before_another_is_told_to_be_put_back`, `only_comments_and_spaces_of_a_published_change_file_may_change`, `a_published_text_of_more_than_4000_characters_is_not_shown`, `a_published_change_file_stays_after_the_owner_deleted_the_data`
Status: met

### Old tables plus changes give the new ones

**FA-R63** WHEN an app is published again THE SYSTEM SHALL put `old` into the check of FA-R32: the old tables, and how many change files the published version has. The core then makes the old tables in memory, runs the new change files on them, and compares the result with the tables of the new `tables.sql` (FA-R64). A difference, or a change that fails, is a fault beside those of FA-R7. Without new change files the old and new tables themselves must be equal. Without a published version nothing is compared. If the app has a page but no version of it as an app is left, and it may have data, the publish is refused: "page_refused: no published version of this app is left to compare its tables with. Ask the owner to delete the app's data first." If another version was stored since `old` was read, the publish ends with `page_not_saved:` and "publish again".
Proves: a-wrong-change-to-the-tables-is-not-published-and-the-old-app-stays (no change file); unit tests: vam-app `tests/check.rs` `old_tables_and_change_files_that_give_the_new_tables_pass` (only a changed note, a change of rows alone), `a_check_runs_only_the_change_files_that_are_not_published`, `a_change_that_fails_is_a_fault_with_its_line_and_nothing_after_it_is_said`, `a_check_runs_the_changes_with_foreign_keys_off`, `a_fault_of_a_change_is_listed_beside_those_of_the_questions`; vam-orchestrator `page_publish::tests::in_line::table::` `of_two_publishes_at_once_the_second_is_told_to_publish_again`, `the_check_is_told_the_published_tables_and_how_many_changes_they_have`; vam-orchestrator `page_publish::tests::in_line::tables_cant_be_compared_once_no_app_version_is_kept`
Status: met

**FA-R64** WHEN two sets of tables are compared THE SYSTEM SHALL compare SQLite's own texts of all tables, indexes, views and triggers, by kind and name, without SQLite's own (`sqlite_...`). Each text is cut into words and signs. Comments, spaces, quotes around names, and letter case outside `'...'` don't count, except that SQLite reads a word right after `default` as a text, also bare (`default Open`), in double quotes, in `[...]` or in backticks, so its case counts there, unless it is one of SQLite's own words (`null`, `true`, `false`, `current_date`, `current_time`, `current_timestamp`); everything else does, so `int` and `integer` differ. The order of the tables doesn't count, but the order of the columns does (question 1): `insert into todo values (...)` and `select *` depend on it. The fault names the table or other thing and shows the first difference on both sides. If only the place of a column differs, the fix is "move `due` to the end of table todo in tables.sql: a new column always comes last".
Proves: unit tests: vam-app `tests/check.rs` `old_tables_and_change_files_that_give_the_new_tables_pass`, `a_difference_between_the_new_tables_and_the_changes_is_a_fault`, `a_column_in_the_middle_is_told_to_move_to_the_end`, `the_case_counts_in_the_defaults_that_sqlite_reads_as_a_text`
Status: met

### Running the changes

**FA-R65** WHEN a change file runs THE SYSTEM SHALL let SQLite allow what FA-R10 allows in `tables.sql` and in an action, and also altering and dropping. SQLite's own tables may be touched only by a `create`, `alter` or `drop` statement. While an `alter` runs, SQLite's own `quick_check` is allowed too: without it a new column with a `check` is refused as soon as there are rows. Foreign keys are switched off before the transaction begins, because with them on `drop table` also deletes or empties the rows that point to the table. All of them are checked before the commit instead (FA-R67).
Proves: unit tests: vam-app `tests/rule.rs` `a_change_file_creates_alters_drops_and_writes_rows_plain_and_behind_a_comment`, `a_change_file_is_refused_what_no_place_may_do`, `no_step_of_a_change_reaches_outside_the_tables`, `a_trigger_that_a_change_sets_off_is_refused_the_same`, `a_table_made_anew_keeps_the_rows_that_point_to_it_with_on_delete_cascade`, `a_new_column_with_a_check_is_tried_on_the_rows`; vam-app `tests/changes.rs` `a_table_made_anew_keeps_the_rows_that_point_to_it`, `a_change_after_which_a_row_points_to_a_missing_one_is_undone`
Status: met

**FA-R66** WHEN a look or a press finds missing changes THE SYSTEM SHALL change nothing, run no action or question, and answer `needs: changes`. When there are no tables yet, `tables.sql` is run and sets the number to the count of files, as FA-R13 says, so no change file runs. A press that first had to repair the file or make the tables does that, and then looks at the number. A number below 0 or above the count of files is an `app_faults` in every request on the data: "data/app.db says that 5 changes were run, but the app has 2 change files. Go back to older data in the history".
Proves: unit tests: vam-app `tests/changes.rs` `a_look_and_a_press_with_a_missing_change_leave_the_file_byte_for_byte`, `new_tables_take_the_number_of_change_files_and_none_runs`, `a_cut_off_write_is_undone_first_and_then_the_change_is_missing`, `a_number_that_the_app_can_not_have_is_a_fault_of_every_request`; vam-app `tests/trial.rs` `a_wrong_number_and_a_damaged_file_are_said_as_on_the_data`
Status: met

**FA-R67** WHEN a prepare finds missing changes THE SYSTEM SHALL run them in the order of their numbers in one transaction, which takes the right to write first and reads the number inside it. Before the commit it checks that no row points to a missing one, that no data is lost (FA-R71), that every question and action can be prepared on the new tables, and sets the number. Then it commits as FA-R17 does, runs the questions, and answers like a look, with the names of the files it ran in `core.changes`. A question that fails after the commit doesn't undo the changes: the answer is as in FA-R15, with `core.changes`, and VAM saves them. If a statement ended the transaction itself, such as `insert or rollback`, nothing after it runs. Two at once run them once.
Proves: unit tests: vam-app `tests/changes.rs` `a_prepare_runs_the_missing_changes_in_the_order_of_their_numbers`, `a_change_that_a_question_or_an_action_no_longer_fits_is_undone`, `a_question_that_gives_too_much_after_the_commit_leaves_the_changes_saved`, `a_statement_that_ends_the_transaction_is_the_last_one_that_runs`, `a_commit_that_comes_after_the_answer_saves_nothing`; vam-app `tests/between.rs` `of_two_prepares_the_second_finds_the_changes_that_the_first_ran_meanwhile`; vam-app `tests/program.rs` `a_prepare_that_is_killed_at_random_moments_runs_all_changes_or_none`, `eight_prepares_at_once_run_the_changes_once`, `changes_of_large_data_stay_within_the_memory`; vam-app `tests/watchdog.rs` `prepares_of_changes_that_end_around_the_commit_say_what_the_file_holds`, `a_commit_of_changes_is_waited_for_and_one_that_fails_after_the_time_saves_nothing`
Status: met

**FA-R68** WHEN a missing change fails THE SYSTEM SHALL undo all changes of that request and answer the error `change_failed`, with one fault: the file, the line and SQLite's words, or the table and the number of rows whose reference is broken, or the question or action that no longer fits. The message ends with "Nothing was changed." A full disk, too much memory and an `app.db` over its limit are `change_failed` too. `busy` and `too_slow` stay as they are.
Proves: a-change-that-fails-on-older-data-leaves-it-as-it-was; unit tests: vam-app `tests/changes.rs` `a_change_that_fails_keeps_nothing_of_any_of_the_files`, `a_statement_that_ends_the_transaction_is_the_last_one_that_runs`, `a_change_after_which_a_row_points_to_a_missing_one_is_undone`, `a_reference_to_what_can_not_be_pointed_to_is_undone`, `a_change_that_a_question_or_an_action_no_longer_fits_is_undone`, `a_change_that_needs_too_much_memory_is_undone`, `a_busy_file_and_a_change_that_is_too_slow_keep_their_codes_and_change_nothing`; vam-app `tests/between.rs` `a_full_disk_fails_a_change_and_keeps_nothing_of_it`
Status: met

**FA-R69** WHEN changes run THE SYSTEM SHALL allow 10 s for a prepare that runs changes, and 10 s for a whole trial, in which the changes and their checks may take half. So the real run has twice the time in which its trial passed. vamd sends 10 s with every prepare, or the node's own maximum if that is lower (FA-R37), and the core stops at 5 s when no change is missing. The other limits of FA-R16 hold.
Proves: unit tests: vam-app `tests/watchdog.rs` `a_prepare_stops_at_5_s_without_a_missing_change_and_at_10_s_with_one` (also a node maximum of 6 s), `a_long_step_ends_a_trial_at_half_its_time_in_a_change_and_at_its_end_in_a_question`; vam-app `tests/trial.rs` `a_change_that_is_too_slow_and_a_question_that_is_are_told_apart`; vam-spec `app_core::tests::each_kind_has_its_time_and_says_whether_it_only_looks`
Status: met

### The trial on a copy

**FA-R70** WHEN a trial comes THE SYSTEM SHALL copy `app.db` and its helper files into a private folder, let SQLite repair the copy if it needs it, and do on it all that a prepare does (FA-R12, FA-R67). A question that fails is here an `app_faults`. Without a data folder or tables it answers `needs: tables`. The copying is that of `vam-ask` (UA-R90), shared and not written again: plain reading and writing, at most 256 MiB together. If the files changed meanwhile, it starts anew, three times, then `busy`. The app's own files are only read. The answer has `core.changes`, or the fault.
Proves: a-new-column-keeps-all-data-of-an-app-made-of-files; unit tests: vam-app `tests/trial.rs` `a_trial_runs_the_changes_on_a_copy` (also with no missing change), `a_cut_off_write_and_rows_in_a_wal_file_are_repaired_on_the_copy`, `a_question_that_fails_after_the_changes_is_an_app_fault_with_the_files_that_ran`, `a_trial_without_tables_asks_for_them_and_copies_nothing`, `a_writer_beside_the_data_makes_a_trial_busy`, `data_over_256_mib_and_no_folder_to_copy_into_are_no_room` (after each trial the data folder is byte for byte as before); vam-app `tests/trial.rs` `a_disk_that_fills_while_the_changes_run_is_no_room` (Linux, where a user may make namespaces), `a_change_that_passes_the_size_limit_of_the_database_is_a_failed_change`, `a_data_folder_that_is_a_link_is_refused_as_a_prepare_refuses_it`
Status: met

**FA-R71** WHEN changes run, in a trial or on the real data, THE SYSTEM SHALL refuse them if data is lost (question 2). It counts the rows of each table, and the values that are not null of each column, before and after. No count may be lower, and a table or column with a count above 0 must still be there. It also looks at the tables before and after each `alter table`: a column that is gone and had values is refused at once, so dropping it and adding it again is caught, and a column or table with a new name counts under that name. The fault is `change_failed`: "changes/002-tidy.sql: column note of table todo has 12 values and would lose them. Keep the column, and leave it out of the screen". What is empty may be dropped. The real run checks it again, because older data may hold values in a column that was empty when the change was published. The counts don't notice values that an `update` replaces by others, or rows deleted and as many added. The counts are held against the start after each change file, so 001 may not clear what 002 fills again.
Proves: a-wrong-change-to-the-tables-is-not-published-and-the-old-app-stays (a dropped column with values); unit tests: vam-app `tests/changes.rs` `a_change_that_would_lose_data_is_refused`, `a_column_that_would_lose_its_values_is_named_with_their_number`, `what_keeps_all_values_runs`, `a_published_change_is_checked_again_on_older_data`; vam-app `tests/trial.rs` `what_fails_a_prepare_fails_a_trial_the_same_way`; vam-app `tests/changes.rs` `a_table_renamed_onto_a_dropped_one_must_hold_what_both_held`, `a_column_renamed_onto_a_dropped_one_must_hold_what_both_held`, `what_is_held_follows_its_own_table`
Status: met

**FA-R72** WHEN the guest starts a trial THE SYSTEM SHALL mark it `only_look` (FA-R41) and set the locks of FA-R42, with the data folder read-only and one more folder to write in: a fresh private one beside the workspace on the machine's data disk, made and removed as in UA-R90. It is not `/tmp`, which is the machine's memory. When the disk has no room, or the files are over 256 MiB, the publish is refused with "this machine has no room to try the change on a copy of the app's data (180 MB). Nothing was changed." (question 6). vamd adds "The old app stays." only when it refuses the publish.
Proves: unit tests: vam-runtime `core_run::tests` `a_trial_writes_in_its_copy_folder_and_nowhere_else` (also a write into the data folder), `the_copy_folder_is_the_agents_alone_and_gone_after_a_crash_and_a_kill`, `a_dropped_trial_is_killed_and_its_copy_folder_removed`, `only_a_full_disk_leaves_a_trial_without_a_folder`, `a_trial_whose_folder_cant_be_made_is_a_fault_of_the_machine`, `nothing_is_saved_after_a_check_and_a_look` (also a trial); no room and a full disk: vam-app `tests/trial.rs`; vam-orchestrator `page_publish::tests::in_line::table::` `line_6_a_change_that_fails_refuses_only_new_changes` ("The old app stays." only when the publish is refused)
Status: met by its unit tests; the real locks wait for `an-app-made-of-files-works-on-a-microvm` in the release pull request

### Publishing

**FA-R73** WHEN all checks passed THE SYSTEM SHALL wait for its place in the line and send a look, as FA-R35 says, and then a trial when the look answers `needs: changes`, or `needs: repair` and there are new change files. The publish goes by the first line that fits, in place of the table of FA-R35:

| The app's data | The publish |
|---|---|
| `busy`, or no place in the line | `page_not_saved:` and "publish again in a few seconds" |
| No folder, or `needs: tables` | Goes on. The comparison of FA-R63 is enough |
| Can't be read, was lost by the machine (DS-R238), is damaged, or needs a repair and has no trial | With new change files: refused, "the app's data can't be read now, so the change can't be tried". Else goes on, and the answer warns |
| The look or the trial was fine | Goes on |
| A question fails, gives too much or is too slow, or the number is wrong (FA-R66) | `page_refused:` with the core's words |
| The changes fail, lose data or are too slow, or there is no room for the copy (FA-R72) | With new change files: `page_refused:` with those words. Else goes on, and the answer warns |
| Anything else, such as a machine that stops | With new change files: `page_not_saved:` and "publish again in a few seconds". Else goes on |

The last lines let an agent mend the screen of an app whose owner went back to data that a published change doesn't fit. When a published file fails and there is a new one too, the words add "go to newer data in the history first".
FA-R36 is gone. A refused publish leaves the old version and the data as they were.
Proves: a-wrong-change-to-the-tables-is-not-published-and-the-old-app-stays; unit tests: vam-orchestrator `page_publish::tests::in_line::table::` `line_1_a_busy_app_refuses_the_publish`, `line_2_without_tables_the_comparison_is_enough`, `line_3_data_that_cant_be_read_refuses_only_new_changes`, `line_4_a_look_or_a_trial_that_was_fine_goes_on`, `line_5_a_failing_question_or_a_wrong_number_refuses_the_publish`, `line_6_a_change_that_fails_refuses_only_new_changes`, `line_6_a_published_file_that_fails_before_a_new_one_asks_for_newer_data`, `line_7_anything_else_refuses_only_new_changes`
Status: met

**FA-R74** WHEN the version is stored THE SYSTEM SHALL send the one prepare of FA-R38, still in its place in the line. It runs the missing changes on the real data, so nobody has to open the app first (question 9). The design says "at the next open": that stays the way out when this prepare fails or vamd stops before it. Then the publish stands and the answer warns: "The change worked on a copy, but not yet on the app's data: ... VAM tries again at the next press." If the trial of a published change had failed and the publish went on (FA-R73), the prepare is still sent, and there is only one warning, without "The change worked on a copy". If the changes were saved but a question then fails, the publish warns with the words of FA-R44: "Saved, but the screen could not be updated: ...".
Proves: a-new-column-keeps-all-data-of-an-app-made-of-files; unit tests: vam-orchestrator `page_publish::tests::in_line::table::` `a_prepare_that_fails_after_a_passed_trial_says_that_the_change_worked_on_a_copy`, `after_a_failed_trial_of_a_published_change_there_is_one_warning`, `a_question_that_fails_after_the_changes_are_saved_is_warned_of`, `vamd_stopped_before_the_prepare_of_a_change_leaves_the_version_and_the_old_data`; vam-orchestrator `page_publish::tests::in_line::presses::` `a_press_after_vamd_stopped_before_the_prepare_runs_the_change`
Status: met

### Pressing, and the history

**FA-R75** WHEN a press answers `needs: changes` THE SYSTEM SHALL, still in its place in the line, send one prepare that saves, and then the press again. So going back needs nothing more: the next press runs the missing changes. A normal press stays one request. If the prepare fails, the press does not run, and the route answers as FA-R44, with one more code in its first row: `change_failed` is 422 `app_error`, with `appCode` `change_failed` and the core's words in `appMessage` (question 4). vamd adds "Go to newer data in the history, or delete the data." If the core asks for changes again after a good prepare, the answer is 422 `handler_bad_output`. If only VAM's save after the prepare fails, the press goes on, and its own save tries again.
Proves: going-back-past-a-change-runs-it-again; a-change-that-fails-on-older-data-leaves-it-as-it-was; unit tests: vam-orchestrator `page_publish::tests::in_line::presses::` `a_press_on_data_that_needs_changes_prepares_and_presses_again`, `a_press_whose_changes_fail_is_not_run` (a slow and a busy prepare), `a_hanging_prepare_is_a_timeout_and_never_says_that_it_may_be_saved`, `a_save_that_fails_after_the_prepare_leaves_both_to_the_press`, `a_core_that_asks_for_changes_again_is_bad_output`, `an_agents_press_runs_the_changes_the_same_way`, `a_key_sent_again_never_runs_the_press_twice`
Status: met

**FA-R76** WHEN a prepare was sent because of missing changes THE SYSTEM SHALL save it as a version of its own with the cause `tables_changed`, before the press that asked for it (question 5). Only if that save fails does the press's own save hold both, with cause `press`. After a publish, `by` is the agent with its run; before a press it is `vam`. `action` is null. A publish whose prepare had no missing changes stays an "agent edit". After a look that answered `needs: repair` or gave no answer, and with no new change file, vamd can't know that changes were missing, so the version stays an "agent edit". A first press that had to repair the file may add a version with the cause `press` before the one with `tables_changed`. The word is new in `cause` of the list and of the look at older data. Read in code: Squrell App shows a cause it doesn't know as "Data changed", so nothing breaks before FA7 gives it words.
Proves: a-new-column-keeps-all-data-of-an-app-made-of-files; going-back-past-a-change-runs-it-again; unit tests: vam-orchestrator `api::page_data::tests::changed_tables_are_by_the_agent_that_published_or_by_vam`; vam-storage `history_file::tests::a_version_keeps_its_whole_record`, `copy_format::tests::a_version_of_changed_tables_comes_back_from_the_pieces`; vam-orchestrator `page_publish::tests::in_line::table::` `a_prepare_of_missing_changes_is_saved_as_changed_tables_by_the_run`; vam-orchestrator `page_publish::tests::in_line::presses::` `a_press_on_data_that_needs_changes_prepares_and_presses_again`, `a_save_that_fails_after_the_prepare_leaves_both_to_the_press`
Status: met

### Copies of an app

**FA-R77** WHEN an app with `changes/` starts without data, as a copy of a template, a first publish, or an app whose data was deleted, THE SYSTEM SHALL make the tables from `tables.sql` alone and run no change file. A first publish may bring change files, for example in a copied folder; they are read (FA-R61) but not run. A copy of a template keeps them, and they are published files for its next publish (FA-R62). In a background job's copy the look and the trial use that copy's data and no prepare follows, as in FA-R38. The later publish in the main workspace tries the change on the real data.
Proves: an-app-with-changed-tables-starts-anew-after-its-data-was-deleted; unit tests: vam-orchestrator `page_publish::tests::in_line::table::` `a_background_copy_tries_the_change_on_its_data_and_gets_no_prepare`; vam-orchestrator `page_publish::tests::small::a_copy_of_a_template_with_a_change_file_is_published_with_a_second_one`
Status: met

## Tested

| What | Result |
|---|---|
| Comparing SQLite's stored texts as they are | Wrong: they differ after a plain new column, because of spaces and comments, and after a rename, because of quotes |
| Comparing as in FA-R64, 35 changes | Equal for a new column (also before a table's own `check`), renames, dropped columns, constraints, a table made anew. Different for a forgotten `check`, collation or index, a column in the middle, a table left over |
| Making a table anew: new one, copy the rows, drop the old, rename the new | Equal, and references still point to it. If the old one is renamed away first, the others point to the wrong table: found. If a view, or a trigger of another table, uses it, SQLite refuses. The change must first drop that and make it again at the end |
| The same with foreign keys on | All 3 rows with `on delete cascade` are gone, without an error. Off: kept, and the check finds broken references. The switch does nothing inside a transaction |
| `not null` on a column that has a null; a new column with `not null` and no default | Refused when there are rows, but fine without rows. So the comparison in memory is not enough, and the trial is needed |
| 120 kills during two changes on 20,000 rows (Python, SQLite 3.55.0) | Before or after, never between, and the next run finished it. 8 at once ran it once |
| 232 MiB, 950,000 rows, this computer, no machine | Copy 0.1 s, new column 0.1 to 0.3 s, all rows changed 0.9 s, counting 0.1 s |
| The same data, more demanding | An index on a long text column needs more than 64 MiB of memory, and making the table anew passes 255 MiB. Both fail cleanly, and the trial says so |
| Following renames as in FA-R71, 10 changes (Python) | Both renames, two renames in a row and a table made anew pass. Dropped and added again, renamed and then dropped, set to null and a copy without its rows are refused |

Only read in code: the queue, the history, `vam-ask`'s copy, the machine's disk, Squrell App. Not tried: a real machine.

## Scenarios

All new and `needs: process`, with `org-admin` and `agent-that-builds-apps`. No new stand-in is needed. The FA2 scenario
`changed-tables-are-refused-while-an-app-made-of-files-has-data` goes, and the third and fifth take its place.

| Scenario | What it shows |
|---|---|
| `a-new-column-keeps-all-data-of-an-app-made-of-files` | Two presses, then a publish with a new column and its change file. Before any press the page shows both rows. A press uses the column. Data page: "tables_changed" by the agent |
| `going-back-past-a-change-runs-it-again` | Go back to the data before the change, press: the old rows, the new column and the new row. Data page: "went_back", "tables_changed" by VAM, "press" |
| `a-wrong-change-to-the-tables-is-not-published-and-the-old-app-stays` | One publish each: no change file, an edited published file, `not null` over a null, a dropped column with values. Each answer names file and fix, and the old button works after each |
| `a-change-that-fails-on-older-data-leaves-it-as-it-was` | A change to `not null` passes, because the null was filled in before. Back to the data with the null: 422, `appCode` `change_failed`, and only "went_back" is added. Forward again: the press works |
| `an-app-with-changed-tables-starts-anew-after-its-data-was-deleted` | The owner deletes the data. The next press works on the new tables, and the change file is not run |

`an-app-made-of-files-works-on-a-microvm` (KVM) also publishes one change, for the trial under the real locks.

## Safety

- The real data changes only after the version is stored. A new change has then passed on a copy of the newest data, and the real
  run does all checks again, also on older data. The version before it stays in the history as long as any other.
- A change that fails on older data blocks the presses on that data, because a published change file can't be mended (question 7).
- An agent can still change `app.db` by script in its own workspace, as today. If its tables then don't fit, the trial or the
  prepare says so.
- A sleeping app shows its last picture after going back, as today. The new column is in it after the next press.

## Delivery

- Two pull requests into `feat/full-apps`: (1) the reader and the core, with `trial`; (2) guest, publish, press and history, with
  the scenarios. FA2 is not released without FA3, so no node has one without the other.
- A publish with a change holds the line for up to 25 s of work (look 5, trial 10, prepare 10). A press that is next waits up to
  15 s and then gets `app_busy`, as today.
- Update `docs/api/openapi.yaml` (two lists of `cause`), the types made from it, the text of `page_publish`, and `AGENTS.md`.
- Read in code (`history_file.rs`, `version_row`): an older VAM calls a history with an unknown cause damaged. There is no way
  back to an older VAM already, so the format number stays 1, and the release note says it again.

## Hand-offs

- **FA4**: `try_app` runs missing changes on its copy of the data. The guide says: a new column comes last, how to make a table anew,
  keep columns that have values.
- **FA6**: `open` sends the prepare on `needs: changes`, answers `change_failed` as `app_change_failed`, and settles its 5 s against the 10 s
  of FA-R69. **FA7**: words for `tables_changed`.
- **Follow-ups**: more room on the machine's disk, to be decided before this lane's release (question 6), a way to mend a change that fails on older data (question 7),
  folding old change files before an app reaches 256 KB.

## Spec changes

| date | requirement | class | approved by | PR | note |
|---|---|---|---|---|---|
| 2026-12-29 | FA-R2, FA-R5, FA-R32 | B | coordinator 2026-12-29 11:52Z | | `changes/` is allowed, with its own first words (FA-R60, FA-R61) |
| 2026-12-29 | FA-R6, FA-R7 | B | coordinator 2026-12-29 11:52Z | | Kind `trial`, `old` in a check, `core.changes`, the error `change_failed` (FA-R63, FA-R67, FA-R68, FA-R70) |
| 2026-12-29 | FA-R10 | B | coordinator 2026-12-29 11:52Z | | In a change file also alter and drop, and foreign keys are checked before the commit instead (FA-R65) |
| 2026-12-29 | FA-R12, FA-R13, FA-R43 | B | coordinator 2026-12-29 11:52Z | | `needs: changes`; only a prepare runs changes; a wrong number is a fault (FA-R66, FA-R75) |
| 2026-12-29 | FA-R16 | B | coordinator 2026-12-29 11:52Z | | 10 s for a prepare that runs changes, and for a trial (FA-R69) |
| 2026-12-29 | FA-R35, FA-R36 | B | coordinator 2026-12-29 11:52Z | | The table is replaced, and changed tables are no longer refused as such (FA-R73) |
| 2026-12-29 | FA-R38 | B | coordinator 2026-12-29 11:52Z | | Its save has cause `tables_changed` when it ran changes (FA-R74, FA-R76) |
| 2026-12-29 | FA-R40, FA-R41, FA-R42 | B | coordinator 2026-12-29 11:52Z | | A trial is also marked `only_look`, makes no data folder, and gets a private folder to write in (FA-R70, FA-R72) |
| 2026-12-29 | FA-R44, FA-R45 | B | coordinator 2026-12-29 11:52Z | | `change_failed` in the first row; after going back the next press runs the missing changes (FA-R75) |
| 2026-12-29 | DS-R12, DS-R220, DS-R300 (data-sets) | B | coordinator 2026-12-29 11:52Z | | A seventh stored cause, `tables_changed`, shown by the routes (FA-R76) |
| 2026-12-29 | FA-R60 | B | coordinator 2026-12-29 22:12Z | | Change files don't count towards the 40 files of a version; 256 KB stays (plan question 1) |
| 2026-12-29 | FA-R63 | B | coordinator 2026-12-29 22:12Z | | No version as an app is left and there may be data: refused, with new words (plan question 2) |
| 2026-12-29 | FA-R64 | B | coordinator 2026-12-29 22:12Z | | A word in double quotes right after `default` is a text: its case counts (plan question 3) |
| 2026-12-29 | FA-R72 | B | coordinator 2026-12-29 22:12Z | | "The old app stays." only when the publish is refused; the message ends as FA-R68 asks (plan question 4) |
| 2026-12-29 | FA-R74 | B | coordinator 2026-12-29 22:12Z | | Saved, but a question fails: the words of FA-R44 (plan question 5) |
| 2026-12-29 | FA-R73, FA-R74 | B | coordinator 2026-12-29 22:12Z | | The prepare is sent also after a failed trial of a published change, one warning. Rests on a failed change being undone whole on the real data (plan question 6) |
| 2026-12-29 | FA-R73 | B | coordinator 2026-12-29 22:12Z | | Data that the machine has lost counts as data that can't be read (plan question 7) |
| 2026-12-29 | FA-R64 | B | coordinator 2026-12-29 22:57Z | | After `default` the case also counts in a bare word, in `[...]` and in backticks, as SQLite reads all of them as a text; not in SQLite's own words there |
| 2026-12-29 | FA-R71 | B | coordinator 2026-12-29 23:37Z | | The counts are held against the start after each change file, so 001 may not clear what 002 fills again (built so) |
| 2026-12-30 | FA-R76 | A | none needed; told to the coordinator 2026-12-30 | | Clarifies: after a look that said `needs: repair` or gave no answer, with no new change file, the version stays an "agent edit" |
| 2026-12-30 | FA-R76 | A | none needed; told to the coordinator 2026-12-30 | | Clarifies: a first press that had to repair the file may add a `press` version before `tables_changed` |
| 2026-12-29 | FA-R69 | B | coordinator 2026-12-29 12:09Z | | The codes and times also hold for an open, with `app_change_failed` for `change_failed` (FA-R155, FA-R156) |
| 2026-12-29 | FA-R76 | B | coordinator 2026-12-29 12:09Z | | An open's prepare saves with cause `tables_changed` or `agent_edit`, by `vam` (FA-R153) |
| 2026-12-30 | FA-R60 | B | coordinator 2026-12-30T19:20Z | | 100 files in a version of an app made of files (FA-R241). From FA10, `full-apps/10-screens.md`. |
| 2026-12-30 | FA-R73 | B | coordinator for Roshan | | From a linked folder the trial runs on a copy of the data in the app's own place (team-apps TA-R138) |

FA-R46 stays: a press that waited runs the new version, after the prepare of FA-R74. `sample.sql` stays: it only fills the new tables.

## Questions to the owner

All nine are **not in the design**, or differ from it. The coordinator answered yes to each, under Roshan's delegation,
2026-12-29 11:52Z.

1. Must a new column stand last in `tables.sql`? SQLite always adds it last. Else a new copy of the app would have other columns
   in place 3 than yours, and `select *` would mix them up. **Recommended: yes** (FA-R64). The fault says where to move it.
2. May a change be refused when it would lose data? Going back can't bring back a dropped column, because the change
   runs again and drops it again. So the agent keeps the old column and stops using it. The other way is to allow it and only
   warn the agent. **Recommended: yes, refuse** (FA-R71). Empty columns and tables may go. If you want a value gone, a button clears it first. Not caught:
   an `update` that replaces values by wrong ones.
3. May published change files stay fixed even when the owner deleted the data? One rule without exceptions is simpler. It also ends
   the way out of FA2, deleting the data to get new tables without a change file. **Recommended: yes** (FA-R62, FA-R77).
4. May a press say `app_error` with `appCode` `change_failed`? The design has `app_change_failed` only for the new route `open`. This way
   the press route gets no new error code, and today's Squrell App shows the words. **Recommended: yes** (FA-R75).
5. May the history get the cause `tables_changed`, always as a version of its own, also when a press set it off? You then see
   "Tables changed" and the press apart. It costs one more request to the machine, only after going back.
   **Recommended: yes** (FA-R76).
6. May a publish be refused when the machine has no room for the copy? Read in code: a microVM's disk starts with at most
   about 64 MiB free. So a change can be tried on up to about 60 MiB of data, or 30 MiB if it rewrites every row. More room means changing how VAM
   makes that disk. **Recommended: yes for now**, with more room as a follow-up (FA-R72). Answered yes for now:
   it must be decided before this lane's release, because 60 MiB is far below the 255 MiB that an app may hold.
7. A change is proven on the newest data only, so it can fail on older data, or would lose values that only the older data has. Presses are then refused until the owner goes to newer data
   or deletes the data. May that stay so? **Recommended: yes** (FA-R68, FA-R71). Letting an agent edit a published change would break the
   proof for all other versions.
8. May these small rules hold? (a) Names like `001-due-date.sql`, without gaps. (b) The time limits of FA-R69; the first press after going back may then take
   20 s, not 10. (c) With data that can't be
   read, a publish with a new change is refused. (d) A number in `app.db` that doesn't fit the files is a fault. **Recommended: yes**
   (FA-R60, FA-R69, FA-R73, FA-R66).
9. May the change run right after publishing, and not at the next open as the design says? FA2 already sends a prepare then, and you
   never wait for it. **Recommended: yes** (FA-R74). The next open or press is the way out if it fails.
