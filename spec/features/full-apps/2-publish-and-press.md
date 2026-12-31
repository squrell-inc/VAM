---
feature: full-apps
code: FA
lane: feat/full-apps
phase: FA2 (size L)
title: Publish and press, an app made of files works in VAM
status: verified
approved_by: "the coordinator, under Roshan's delegation of 2026-12-29 10:59Z: yes to all seven questions, by name, with one exception to question 4"
approved_at: 2026-12-29T11:36Z
spec_page: https://claude.ai/artifact/FwtRpCTEt5cHUHwfKss1Xm
design: "design/full-apps-small-app.md (approved 2026-12-29)"
tracker: .cursor/workstreams/full-apps.md
repos: [VAM]
new_routes: []
changed_routes: []          # `state` of a press may hold one more key, question 1
changed_internal_messages:
  - "`RunAppHandler` (vamd to the guest): the mark `only_look`, and a request over 64 KB (design, section 4)"
changed_requirements: [AP-R1, AP-R4, AP-R6, AP-R27, AP-R28, AP-R35, AP-R43, DF-R7, DF-R30, DS-R204, DS-R220, AL-R333, UA-R44, FA-R12, FA-R16, DS-R716, TU-R201]
id_range: FA2 uses FA-R30 to FA-R50 (FA-R51 to FA-R59 stay free); FA3 starts at FA-R60
depends_on_specs:
  - full-apps/1-the-core.md (all of it)
  - page-apps/1-page-apps.md (AP-R1 to AP-R43), app-data/2-data-folder.md, data-sets/2-data-moves-in.md
  - agent-apps/1-button-settings.md, 2-use-app.md, 6-ask-the-data.md; page-live-update/1 (PL-R1 to PL-R6)
locked_decisions_relied_on:
  - What runs is the published version, handed over with each request.
  - The machine sends back only data. VAM draws the page and never opens an app's database.
  - The core is started for each request, without network, with only the app's data folder.
  - Old apps keep working on the lane until its last part.
---

# FA2: Publish and press

Notes: code read on `feat/full-apps` `1e7b58cd`. "Tested" means in a small program that calls VAM's own page check and drawing.

A **small app** is a page of kind `app` whose path ends in `/app.blocks`. An **old app** has a path that ends in
`/page.json`. **Check, look, prepare, press** and **fault** are as in FA1. The **line** is the workspace's queue of presses
(AP-R17). The **picture** is `data/screen.json`, the last data of the screen.

## Intent

An agent publishes a folder of short files, its owner presses the buttons, and each change is in the data history.

## Out of scope

- Changing tables that hold data (FA3). `try_app`, the guide, the starter app (FA4). Rights for every agent (FA5).
- Opening with new data from the machine (FA6). `screens/`, `parts/`, `logic/`, `design/`, `look.json`, long lists, and
  buttons for connected tools.

## Allowed routes

None new. Presses use `POST /v1/pages/{id}/calls` with its codes of today.

## Requirements

### Publishing: the files

**FA-R30** WHEN `page_publish` gets kind `app` THE SYSTEM SHALL take a path that is exactly `apps/<name>/app.blocks`, where the name is 1 to 64 of `a-z`, `0-9`, `-` and `_`, as a small app, and a path that ends in `/page.json` as an old app, as today. Any other path is refused with both forms. The path alone tells the two apart, also later, so no field is stored for it (question 6).
Proves: an-agent-publishes-an-app-made-of-files-and-its-owner-presses-it; unit tests: vam-spec `small_app::tests::only_apps_name_app_blocks_is_an_app_made_of_files`; vam-orchestrator `page_publish::tests::small::each_path_of_kind_app_is_an_app_made_of_files_an_old_app_or_refused`
Status: met

**FA-R31** WHEN a small app is published THE SYSTEM SHALL read its folder from the newest saved step, as today, never from the live files. So an edit made in the same step as the publish is not in it, as for every page today, and a missing file gets the fix "write it, then publish in a later step". It leaves out `data/`, checks names and sizes from the list before it reads any file, and gives the rest to the shared reader. A saved step holds no links, so a linked file counts as missing.
Proves: an-unpublished-edit-does-not-change-an-app-made-of-files; unit tests: vam-orchestrator `page_publish::tests::small::` `a_linked_file_counts_as_missing`, `an_app_over_256_kb_is_refused_before_it_is_read`, `a_file_in_data_is_neither_counted_nor_judged_nor_pinned`, `an_edit_and_a_new_file_of_the_same_step_are_not_published`
Status: met

**FA-R32** WHEN the folder is read THE SYSTEM SHALL first let the shared reader judge it in vamd, and then send a check, with the published tables (FA-R63), to the machine of the agent's own run. Either one's faults refuse the publish as `page_refused:`, up to 20, one per line, as FA-R4 writes them. `changes/` and the folders under Out of scope get "not in this part yet", and `page.json` gets "VAM makes it". The check has no data folder, takes no place in the line and saves nothing. Without an answer nothing is stored: `page_not_saved: the app could not be checked; publish again in a few seconds`. vamd does not trust its answer: columns only for questions of the files, names as FA-R9 allows, at most 256 KB.
Proves: an-app-made-of-files-with-mistakes-is-not-published-and-each-has-a-fix (a missing file, `screens/`, `page.json`, a wrong column in SQL); unit tests: vam-orchestrator `page_publish::tests::small::` `the_reader_names_every_fault_of_the_files_before_the_machine_is_asked`, `a_good_app_is_checked_on_the_runs_machine_and_pinned_with_a_page_json`, `the_faults_of_the_machine_refuse_the_publish`, `without_an_answer_to_the_check_nothing_is_stored`, `an_answer_that_cant_be_believed_stores_nothing`; `small_app::tests::` `columns_are_believed_only_for_questions_of_the_files_and_with_good_names`, `a_check_tells_what_is_wrong_or_nothing`, `what_cant_be_used_is_no_answer`, `an_answer_without_the_columns_of_a_question_is_no_answer`
Status: met

**FA-R33** WHEN the machine has no `vam-app`, or its runtime is older than FA2, THE SYSTEM SHALL refuse the publish: "this node can't run apps made of files yet. The node needs the new image. Your files are fine." The guest says "no program" with code 12, as for `vam-ask`. The command is written `vam:app`, a name that no file on the path has, so an old runtime can't start it by chance under the old locks: it answers code 13. An old runtime can't read a request over 64 KB, so before the first long one vamd sends a check without files. A press on such a node answers 503 `machine_unavailable` with the same reason.
Proves: unit tests: vam-runtime `core_run::tests::` `a_guest_without_vam_app_answers_code_12`, `only_the_guests_own_vam_app_is_started` (`vam:app` as an ordinary command fails); vam-orchestrator `page_publish::tests::small::a_machine_that_cant_run_the_core_is_told_to_the_agent`, `small_app::tests::` `codes_12_and_13_say_that_the_machine_cant_run_it`, `a_long_request_to_an_old_guest_sends_the_short_check_first_and_nothing_after_it`; vam-orchestrator `page_publish::tests::in_line::presses::` `a_machine_that_cant_run_the_core_is_not_sent_the_press`, `a_press_that_fails_after_it_was_sent_says_that_it_may_be_saved` (codes 12 and 13)
Status: met

**FA-R34** WHEN the SQL is fine THE SYSTEM SHALL check `app.blocks` with today's page check, against the questions with their columns and the actions with their values (FA-R37). All faults come at once: a wrong column, an unknown action, a missing or foreign value, a wrong type, and an action marked `:free` where the page asks (`confirm`, or tone `danger`). The words name `app.blocks`, `queries.sql` or `actions.sql` with the line, never `page.json`, `askFirst` or a pointer. An unknown action also gets "buttons for connected tools are not in this part". The warnings of today stay, in the same sentences, with the names of the new files.
Proves: an-app-made-of-files-with-mistakes-is-not-published-and-each-has-a-fix (a wrong column in a table, an unknown button, `:free` with `confirm`); unit tests: vam-spec `small_app::page_tests::` `each_fault_of_the_page_names_its_file_and_line`, `the_mistakes_of_one_screen_and_its_marks_come_at_once`, `a_free_action_that_the_page_asks_about_is_the_only_fault`, `every_code_of_the_check_says_no_old_word`, `the_warnings_stay_and_name_the_files`; vam-orchestrator `page_publish::tests::small::` `all_faults_of_the_page_come_in_one_answer`, `of_21_faults_of_the_page_20_are_listed`, `the_warnings_of_a_publish_name_the_files`
Status: met

### Publishing: the app's data

**FA-R35** WHEN all checks passed THE SYSTEM SHALL wait for its place in the line, send a look with the new files on the app's own data, and go by the table of FA-R73, which replaces the one here (FA3).

A refused publish leaves the old version. Whether the data can be read is asked of vamd first (DS-R229), because the machine then shows an empty folder. Data that the app has but the run's machine does not, because an agent removed it in its run (DS-R238), counts as data that can't be read.
Proves: unit tests: vam-orchestrator `page_publish::tests::in_line::` `the_look_comes_after_the_check_and_before_the_version_is_stored`, `each_line_of_the_look_goes_on_or_leaves_the_old_version`, `data_that_vamd_cant_read_is_not_looked_at_and_not_prepared`, `a_full_line_refuses_the_publish_and_stores_nothing`, `the_rows_warning_of_an_app_goes_by_the_data_of_the_look`; `page_publish::in_the_line::tests::each_answer_of_a_look_says_one_thing_about_the_data`; vam-orchestrator `page_publish::tests::in_line::a_publish_on_a_machine_that_lost_the_data_warns_and_prepares_nothing`
Status: met

**FA-R36** Gone (FA3). Changed tables are no longer refused as such: change files and a trial on a copy take its place (FA-R62 to FA-R64 and FA-R73, in `3-tables-that-change.md`).

**FA-R37** WHEN the version is stored THE SYSTEM SHALL pin the files as they are, with a `page.json` that VAM makes:

| In `page.json` | From |
|---|---|
| `v` 1, `format` `blocks/1`, `page` `app.blocks`, `dataFolder` `data`, `snapshot` `data/screen.json` | Fixed |
| `handler` | `command` `["vam:app"]` (FA-R33), `timeoutSecs` 10, or the node's own maximum if that is lower |
| `actions.<name>.description` | The line under the header |
| `actions.<name>.askFirst` | `:ask` is true, `:free` is false |
| `actions.<name>.input.<value>` | `type` (`text` becomes `string`, the others keep their name), and `required: true` without a default, or `default` with it, which the readers of today ignore and agents see |
| `schema` | One entry per question: `:many` a list of objects, `:one` an object or null. A column gets its declared type, or none if SQLite knows none |
| `database` | `file` `data/app.db`, and the notes of `tables.sql` |

The message of an action is not in it, because the core fills it in. The file passes today's check of `page.json` before it is stored. Tested: the check accepts such a file, also with `default`; the page check finds a wrong column with "did you mean"; and the page draws with no data, empty lists, and 1 or 0 in a `boolean` column.
Proves: an-agent-uses-an-app-made-of-files; unit tests: vam-spec `small_app::page_tests::` `page_json_says_what_the_files_say`, `each_type_of_value_and_of_column_keeps_its_meaning`, `a_node_with_a_shorter_maximum_gives_its_own`, `page_json_passes_the_checks_of_a_publish`; vam-orchestrator `page_publish::tests::small::` `a_good_app_is_checked_on_the_runs_machine_and_pinned_with_a_page_json`, `an_app_whose_page_json_would_be_too_big_is_refused`
Status: met

**FA-R38** WHEN the version is stored and the data set exists (DS-R243) THE SYSTEM SHALL, still in its place in the line, send one prepare that saves. So the tables and the picture exist, and the first open shows the whole screen before any press. The prepare is no press: it writes no press row and no receipt line. The history shows its save as an "agent edit" by this run (question 3), or as `tables_changed` when it ran changes (FA-R76), and only if something changed; so the permit to save now carries the cause, where today every save after a handler is a "press". If the prepare fails, the publish stands and the answer warns; the first press then makes the tables. A background job's copy has no data set, so it gets no prepare, and neither does a machine that the look found without the app's data.
Proves: an-agent-publishes-an-app-made-of-files-and-its-owner-presses-it (the screen before a press, the history); unit tests: vam-orchestrator `page_publish::tests::in_line::` `the_prepare_saves_the_tables_and_the_picture_as_an_agent_edit_of_the_run`, `a_prepare_that_changed_nothing_saves_nothing`, `a_failing_prepare_leaves_the_publish_standing_with_a_warning`, `vamd_stopped_between_the_version_and_the_prepare_leaves_a_press_to_make_the_tables`, `an_app_with_no_data_set_yet_gets_one_at_the_next_start_and_its_first_press_saves`, `a_copy_for_a_background_job_gets_no_prepare`, `the_publish_holds_the_line_until_its_save_so_a_press_keeps_its_own_permit`, `two_publishes_in_one_session_each_save_with_their_own_permit`, `a_publish_on_a_machine_that_lost_the_data_warns_and_prepares_nothing`; vam-orchestrator `page_publish::tests::in_line::an_unchanged_save_after_a_prepare_is_not_warned_of`
Status: met

**FA-R39** WHEN VAM reads a small app's `page.json` elsewhere THE SYSTEM SHALL work as for an old app, from the published version: pins, opening, sharing, templates, downloads, receipts and the data page. Three readers change. An emptied workspace that is filled again gets no `page.json`, the kept last picture goes by the published version, and a copy of a template gets the app's files in its workspace without `page.json`, but its version keeps it. Else its next publish would be refused by FA-R32 (question 6). A copy opens empty, and its first press makes the tables.
Proves: a-copy-of-an-app-made-of-files-starts-empty-and-works; unit tests: vam-orchestrator `page_publish::tests::small::` `a_copy_gets_no_page_json_in_its_workspace_and_can_be_published_again`; `page_publish::tests::in_line::` `every_other_reader_takes_the_page_json_of_the_published_version` (share dialog, download, pin, a removed data folder), `the_kept_picture_after_a_session_goes_by_the_published_version`; `restore::tests::a_restored_workspace_gets_no_page_json_of_an_app_made_of_files`; `app_retention::tests::an_emptied_workspace_gets_no_page_json_of_an_app_made_of_files`
Status: met

### VAM and the machine

**FA-R40** WHEN vamd asks the core for anything THE SYSTEM SHALL use `RunAppHandler` with the command `vam:app` and the request of FA-R6, filled with the files of the version, never those of the workspace. The guest starts its own `vam-app` for that command, in the order of FA-R18, and never a file of that name in the workspace. It works with the workspace's app folder missing or changed, makes a missing data folder, owned by the agent's user, for a prepare or press but not for a look or a trial, and refuses a link anywhere on the way to it. When vamd says that the app has data (the newest version of its data holds a non-empty `app.db`), the guest makes no folder and starts nothing unless the data folder holds a non-empty plain `app.db`, and answers FAILED_PRECONDITION (DS-R238).
Proves: an-unpublished-edit-does-not-change-an-app-made-of-files (the folder's files are broken, a press works); unit tests: vam-runtime `core_run::tests::` `only_the_guests_own_vam_app_is_started`, `a_missing_app_folder_is_made_for_a_prepare_and_a_press_only`, `a_link_on_the_way_to_the_data_folder_is_refused`, `a_link_above_the_workspace_is_the_machines_own`, `a_broken_request_is_refused_and_makes_nothing`, `an_app_with_data_is_not_started_without_its_database`; vam-orchestrator `app_call::tests::an_app_has_data_only_when_its_newest_version_holds_a_database`, `page_publish::tests::in_line::an_app_without_data_is_not_said_to_have_any_until_it_was_saved`; vam-orchestrator `page_publish::tests::in_line::presses::` `a_press_asks_the_core_with_the_published_files_and_answers_as_always`
Status: met

**FA-R41** WHEN a request is marked `only_look` (a check, a look or a trial) THE SYSTEM SHALL save nothing after it: no freeze, no checkpoint, no picture, no version, and vamd does not allow the save either. The mark is a new field of the message, false by default, so old apps don't notice it. So is the field that says that the app has data (FA-R40), and a request that the guest refuses for missing data is followed by no save and no checkpoint. A prepare and a press are not marked. A request over 64 KB goes in pieces, as answers do today, up to 2 MiB, and a shorter one in one frame as today.
Proves: an-app-made-of-files-says-that-there-are-more-rows (its files are over 64 KB); unit tests: vam-runtime `app_handler::tests::` `a_request_in_one_frame_and_in_pieces_reads_the_same`, `a_request_in_pieces_holds_2_mib_of_input_and_no_more_than_that`, `a_request_that_breaks_off_or_changes_on_the_way_is_refused`; vam-orchestrator `driver::app_handler_client_tests::` `an_old_apps_request_is_byte_for_byte_as_before`, `a_request_goes_in_pieces_only_over_one_frame`, `a_request_over_2_mib_is_not_sent`; vam-runtime `core_run::tests::` `nothing_is_saved_after_a_check_and_a_look`, `a_mark_that_does_not_fit_the_kind_is_refused`; vam-orchestrator `page_publish::tests::in_line::a_save_asked_after_a_look_is_refused`; vam-orchestrator `page_publish::tests::in_line::a_save_asked_after_a_check_is_refused_unless_a_press_holds_the_line`
Status: met

**FA-R42** WHEN the guest starts the core THE SYSTEM SHALL give it the agent's user, no environment, 256 MiB of memory, no network and only the data folder, read-only for a look, and none for a check or for a look whose folder is missing, besides its own program and `/dev/urandom`. A trial also gets a private folder to write in (FA-R72). If a lock can't be set, the core does not start. It may write files up to 256 MiB, where a press today stops at 100 MiB. `app.db` itself stops at 255 MiB, because VAM saves at most 256 MiB after a press and the picture counts too (question 7). The guest kills it 1 s after its time is over, and vamd waits 10 s longer than that, as today.
Proves: an-app-made-of-files-works-on-a-microvm; unit tests: vam-runtime `core_run::tests::` (a static stand-in) `a_press_reaches_its_data_folder_and_nothing_else`, `a_look_only_reads_and_a_check_reaches_no_data`, `a_lock_that_cannot_be_set_is_an_error`, `a_core_that_cannot_be_started_is_machine_unavailable`, `a_core_that_hangs_is_killed_with_its_group_and_the_next_press_works`, `no_more_than_the_allowed_output_is_read`
Status: met

### Pressing

**FA-R43** WHEN someone presses a button THE SYSTEM SHALL check owner, agent, action, values, size, rate and line as today, send one press, and answer in today's shape: `result.message`, `state`, `durable`, `page`. The core makes missing tables or a repair by itself, so a press needs a prepare only when change files have not run (FA-R75). vamd says with the press whether the app has data (FA-R40), so that lost data is never made again empty. A press that changed the data adds one version to the history as today, cause "press", with `app.db` and the picture together, and one that changed nothing adds none.
Proves: an-agent-publishes-an-app-made-of-files-and-its-owner-presses-it; a-refused-press-of-an-app-made-of-files-changes-nothing; an-app-made-of-files-whose-data-folder-was-removed-keeps-its-data; unit tests: vam-orchestrator `page_publish::tests::in_line::presses::` `a_press_asks_the_core_with_the_published_files_and_answers_as_always`, `a_press_on_a_machine_that_lost_the_data_changes_nothing`; vam-orchestrator `page_publish::tests::in_line::presses::a_press_that_never_ran_leaves_no_save_open_and_a_lost_one_does`
Status: met

**FA-R44** WHEN the core's answer names an error or a fault THE SYSTEM SHALL use the codes of the route:

| The core | The route |
|---|---|
| `refused`, `app_faults`, `damaged`, `too_much_data`, `change_failed` (FA-R75) | 422 `app_error`, with the core's code in `appCode` and its words in `appMessage` |
| `too_slow`, or killed by the guest | 504 `handler_timeout` |
| `busy` | 429 `app_busy` with `Retry-After` |
| Ends with another code, or prints no answer | 422 `handler_exit` or `handler_bad_output` |
| Not started, because the app's data is missing on the machine (FA-R40) | 503 `app_data_unavailable`, reason `missing`: "The app's data is missing from the agent's machine. Nothing was changed. It comes back when the agent's work ends." |
| Saved the press, but a question failed after it (FA-R15) | 200 without `state`. `result.message` is "Saved, but the screen could not be updated: `<question>` failed", or "took too long", or "gives too much data" (question 6). A damaged or busy file counts as "failed". The page is drawn as a page open would, and the last picture stays |

The words say that nothing was changed only when the core said so. If the change is or may be saved, they say that, so that nobody presses twice.
Proves: a-refused-press-of-an-app-made-of-files-changes-nothing (`refused`, and a saved press whose screen is too large); an-app-made-of-files-whose-data-folder-was-removed-keeps-its-data (lost data); unit tests: vam-spec `small_app::tests::` `why_a_saved_press_has_no_data_is_read_from_the_fault`, `each_message_of_a_saved_press_says_that_it_is_saved`; vam-orchestrator `app_call::tests::a_press_on_a_machine_that_lost_the_data_says_so_and_that_nothing_changed`; vam-orchestrator `page_publish::tests::in_line::presses::` `each_answer_of_the_core_has_its_code_and_says_when_it_may_be_saved`, `a_press_that_fails_after_it_was_sent_says_that_it_may_be_saved`, `a_saved_press_without_data_says_that_it_is_saved_and_shows_the_last_screen`, `a_press_on_a_machine_that_lost_the_data_changes_nothing`, `a_press_cut_short_by_a_stop_of_vamd_says_that_it_may_be_saved`, `a_press_that_was_saved_and_got_no_answer_is_never_run_again`
Status: met

**FA-R45** WHEN something goes wrong around a press THE SYSTEM SHALL do this:

| Case | What happens |
|---|---|
| Change files have not run, also after going back | The press prepares first and then presses (FA-R75) |
| The core or the machine dies before the save in SQLite | Nothing is kept. The next press repairs the file first |
| The machine dies after it, before VAM saved | The answer is an error, and the data is that of the last version, as today |
| VAM can't save | 200 with `durable: false`, and the next press tries again, as today |
| Two presses at once | One after the other |
| The agent works in the workspace | The press uses its machine. Its unpublished edits don't count. If a script of it holds `app.db`, `busy` after 1 s |
| The owner goes back to older data | The next press works on it. If its tables don't fit the questions, `app_faults`, until FA3 |

Proves: going-back-works-for-an-app-made-of-files; an-unpublished-edit-does-not-change-an-app-made-of-files (the agent's run is live); unit tests: vam-runtime `core_run::tests::a_core_that_hangs_is_killed_with_its_group_and_the_next_press_works`; vam-orchestrator `page_publish::tests::in_line::presses::` `a_press_whose_save_fails_is_not_durable_and_the_next_one_saves`
Status: met

**FA-R46** WHEN a person's press waited in the line and the small app was published meanwhile THE SYSTEM SHALL check action and values again and run the new version. The press is then kept with the new version, and its answer shows the new page. If the app has no such button or other values, the answer is 404 `action_not_found` or 400 `input_invalid`. If its mark changed from `:free` to `:ask`, the press is refused too, with 400 `input_invalid` and "this button now asks first; nothing was changed, press it again", so that no press runs something that now asks first. The press counts once for the rate. Today the old version would run (question 4), and its picture would not fit the new screen. An agent's press stays refused with `app_changed`.
Proves: unit tests: vam-orchestrator `page_publish::tests::in_line::presses::` `a_press_that_waited_runs_the_new_version` (the version in the row, the answer and the page, one count for the rate), `a_press_that_waited_is_refused_when_its_button_is_gone_or_takes_more`, `a_button_that_began_to_ask_while_a_press_waited_is_not_run`; `use_app::tests::a_publish_while_the_press_waits_in_line_drops_it` (an agent's press)
Status: met

### The screen

**FA-R47** WHEN a small app is drawn THE SYSTEM SHALL use the blocks of the published version and only data from the machine: the answer of the press, else what a page open uses today. The `state` of a press counts only if that press ran the current version. Else, after a publish during a live run, the page would show the data of the old questions until the next press.
Proves: a-new-question-shows-right-after-publishing-again; unit tests: vam-orchestrator `page_publish::tests::in_line::presses::` `a_state_of_an_older_version_is_left_out_for_an_app_made_of_files_only`
Status: met

**FA-R48** WHEN the core names questions in `more` THE SYSTEM SHALL keep their names with the data as `_more`, in the picture and in `state` (question 1). One function in `vam-spec` adds it: the guest uses it for the picture, vamd for the answer. A `Table` or `List` of such a question then ends with "There are more rows", in the page's language, in place of "and 150 more", because VAM doesn't know how many. This also holds in a `Filter`. A question name starts with a letter, so the key can't clash.
Proves: an-app-made-of-files-says-that-there-are-more-rows; unit tests: vam-spec `blocks::tests::render::more_rows::` `a_table_and_a_list_of_a_cut_question_say_that_there_are_more_rows`, `it_says_so_in_a_filter_too`, `it_says_so_for_200_rows_with_a_limit_of_200_and_through_a_name_of_the_rows`, `a_chart_says_nothing_and_another_question_is_not_touched`, `the_more_of_an_old_apps_own_data_changes_nothing`, `each_language_says_it`; `small_app::tests::page_data_names_the_questions_with_more_rows_only_when_there_are_any`
Status: met

### Agents and old apps

**FA-R49** WHEN an agent lists, reads, presses or asks a small app with `use_app` THE SYSTEM SHALL work as for an old app, because `use_app` reads `page.json`: `:ask` asks the person first, the values show their defaults, and an ask opens `data/app.db` with the notes of `tables.sql`. A list of buttons that is too long names `actions.sql` under `buttonsIn`, not `app.blocks`. `try_app` takes a small app by its `app.blocks` (FA-R90).
Proves: an-agent-uses-an-app-made-of-files; unit tests: vam-orchestrator `use_app::tests::a_long_button_list_gives_names_and_where_to_read_the_rest`
Status: met

**FA-R50** WHEN an old app is published or pressed THE SYSTEM SHALL work as before. An old and a small app in one folder are two pages with the same data folder, so the second publish is refused as today, in words that name the folder and not `/dataFolder`.
Proves: an-owner-presses-an-app-button-and-the-data-changes; an-agent-finds-reads-and-presses-an-app; unit tests: vam-orchestrator `page_publish::tests::in_line::` `an_app_made_of_files_after_an_old_app_of_its_folder_is_refused_by_the_folders_name`, `an_old_app_after_an_app_made_of_files_of_its_folder_is_refused_by_the_folders_name`; `page_publish::tests::an_overlapping_data_folder_is_refused` (two old apps, as before); vam-orchestrator `page_publish::tests::in_line::a_data_folder_taken_while_the_publish_waited_refuses_it`
Status: met

## Scenarios

All new. All but the last need no KVM (`needs: process`) and run the real core: `scripts/e2e/run.sh` builds `vam-app` and puts
it beside the runtime, as for `vam-ask`. They use `org-admin` and `agent-that-builds-apps` unless said otherwise. No new
stand-in is needed.

| Scenario | What it shows |
|---|---|
| `an-agent-publishes-an-app-made-of-files-and-its-owner-presses-it` | After the publish the page shows its empty lists and a total of 0. A press answers message, `state`, `page`, `durable: true`. Data page: "new app", "agent edit", "press" |
| `an-app-made-of-files-with-mistakes-is-not-published-and-each-has-a-fix` | One publish per stage: files, SQL, page. Each answer has file, line and fix, and no app is listed until the last one is right |
| `an-unpublished-edit-does-not-change-an-app-made-of-files` | The agent breaks `actions.sql` and stays live. The owner's press works, with the published words |
| `a-refused-press-of-an-app-made-of-files-changes-nothing` | `raise` in a trigger: 422, `appCode` `refused`, no new version. Then a saved press whose screen is too large |
| `a-new-question-shows-right-after-publishing-again` | Press, publish with one more question in a live run, open: its data is there |
| `an-app-made-of-files-says-that-there-are-more-rows` | With `agent-that-builds-apps-with-shell`, which writes a `sample.sql` of 100 KB. One press makes 201 rows. The page says so, also after the machine sleeps |
| `going-back-works-for-an-app-made-of-files` | Two presses, back to the first, a third builds on it |
| `an-agent-uses-an-app-made-of-files` | With `agent-that-uses-apps`: list, read, press `:free`, `:ask` parks for a yes, ask by SQL with a note |
| `a-copy-of-an-app-made-of-files-starts-empty-and-works` | With `org-member`: copy a template, open it, press |
| `an-app-made-of-files-whose-data-folder-was-removed-keeps-its-data` | With `agent-that-builds-apps-with-shell-and-asks`: a script removes the data folder and the run stays live. A press answers 503 and adds no version. After the run it works and the first row is there |
| `an-app-made-of-files-works-on-a-microvm` | `needs: firecracker` (KVM): publish and press under the real locks, with the program of the image. First run in the release PR. The unit test of FA-R42 shows what the locks refuse |

## Safety

- The machine's locks are in FA-R42, and SQLite's in FA1. The machine's answer never brings blocks, actions or marks.
- The agent can still change `data/` by script in its own workspace, as today.

## Delivery

- Three pull requests into `feat/full-apps`: (1) the message, the guest and its locks; (2) publish and press, with the
  scenarios; (3) `_more` on the page.
- A publish holds the line for up to 10 s of work (look 5, prepare 5), and for about 32 s if the machine hangs both times. A
  press that is next waits up to 15 s and then gets `app_busy`, as today.
- Nothing deadlocks: an agent's own press already takes the line, uses the run's machine and saves from inside a step.
- Update `docs/api/openapi.yaml` (`state._more`), the text of `page_publish` with the new path, and `AGENTS.md`.

## Hand-offs

- **FA3**: must be in the lane before any release, because of FA-R36. It replaces FA-R36, adds `changes/` and "Tables changed", and settles older data with older tables.
- **FA4**: `try_app`, the guide, the starter app, `sample` data.
- **FA6**: the route `open` sends the look, and a prepare on `needs`, with the pieces of FA-R40 and FA-R41.
- **FA8**: measures what the look and the prepare add to a publish.

## Spec changes

| date | requirement | class | approved by | PR | note |
|---|---|---|---|---|---|
| 2026-12-29 | AP-R1, AP-R4, AP-R6 (page-apps) | B | coordinator 2026-12-29 11:36Z | #623 | Kind `app` also takes `app.blocks`; its faults name the files; the pinned `page.json` is made by VAM (FA-R30, FA-R34, FA-R37) |
| 2026-12-29 | AP-R27, AP-R28 (page-apps) | B | coordinator 2026-12-29 11:36Z | #619, #623 | Published files with the request, longer requests, narrower locks for the core (FA-R40, FA-R41, FA-R42) |
| 2026-12-29 | AP-R35, AP-R43 (page-apps) | B | coordinator 2026-12-29 11:36Z | #623 | For small apps: only a `state` of the current version (FA-R47); a copy's workspace gets no `page.json` (FA-R39) |
| 2026-12-29 | DF-R7, DF-R30 (app-data) | B | coordinator 2026-12-29 11:36Z | #619, #623 | Nothing is saved after a request marked `only_look` (FA-R41) |
| 2026-12-29 | DS-R204 (data-sets) | A | coordinator 2026-12-29 11:36Z | #623 | The refusal names the folder and not `/dataFolder` (FA-R50) |
| 2026-12-29 | UA-R44 (agent-apps) | A | coordinator 2026-12-29 11:36Z | #623 | `try_app` takes only `page.json` until FA4 (FA-R49) |
| 2026-12-29 | FA-R16 (full-apps) | B | coordinator 2026-12-29 11:36Z | #617 | `app.db` at most 255 MiB, not 256 (FA-R42) |
| 2026-12-29 | DS-R220 (data-sets) | B | coordinator 2026-12-29 11:36Z | #623 | A save after a publish's prepare has cause "agent edit" and the run (FA-R38) |
| 2026-12-29 | AL-R333 (app-look) | B | coordinator 2026-12-29 11:36Z | #624 | "There are more rows" when the question itself was cut (FA-R48) |
| 2026-12-29 | FA-R12 (full-apps) | B | coordinator 2026-12-29 14:13Z | #619 | An `app.db` with more than one name (a hard link) is `damaged` |
| 2026-12-29 | FA-R34 | A | coordinator 2026-12-29 14:13Z | #623 | Warnings keep their sentences, but name `app.blocks`, `queries.sql` or `actions.sql` |
| 2026-12-29 | FA-R39 | B | coordinator 2026-12-29 14:13Z | #623 | Two more readers change: an emptied workspace that is filled again gets no `page.json`, and the kept last picture goes by the published version |
| 2026-12-29 | FA-R44 | A | coordinator 2026-12-29 14:13Z | #623 | A saved press whose file is then damaged or busy says "failed" after "Saved, but". If a change is or may be saved, the words say so |
| 2026-12-29 | FA-R32 | A | coordinator 2026-12-29 14:13Z | #623 | No answer to the check: nothing is stored, `page_not_saved: the app could not be checked; publish again in a few seconds` |
| 2026-12-29 | FA-R46 | A | coordinator 2026-12-29 14:13Z | #623 | A press that waited counts once for the rate |
| 2026-12-29 | FA-R37 | A | coordinator 2026-12-29 16:43Z | #623 | An app whose made `page.json` would be over the 256 KB that its readers take is refused: `page_refused: the app has too many questions, columns and buttons. Use fewer.` |
| 2026-12-29 | FA-R35 | B | coordinator 2026-12-29 17:37Z | #623 | Data that the app has and the machine has lost counts as data that can't be used; the publish warns (DS-R238) |
| 2026-12-29 | FA-R36 | B | coordinator 2026-12-29 17:37Z | #623 | Lost data counts as data that VAM can't tell of, so changed tables are refused |
| 2026-12-29 | FA-R38 | B | coordinator 2026-12-29 17:37Z | #623 | No prepare for a machine that the look found without the app's data |
| 2026-12-29 | FA-R40 | B | coordinator 2026-12-29 17:37Z | #623 | For an app with data the guest starts nothing and makes nothing without a non-empty `app.db`: FAILED_PRECONDITION |
| 2026-12-29 | FA-R41 | B | coordinator 2026-12-29 17:37Z | #623 | `RunAppHandlerRequest.has_data`, false by default; such a refusal is followed by no checkpoint |
| 2026-12-29 | FA-R43 | B | coordinator 2026-12-29 17:37Z | #623 | A press says whether the app has data |
| 2026-12-29 | FA-R44 | B | coordinator 2026-12-29 17:37Z | #623 | One more row: 503 `app_data_unavailable`, reason `missing`, for data that is missing on the machine |
| 2026-12-29 | DS-R716 (data-sets) | B | coordinator 2026-12-29 19:22Z | #623 | A workspace made again at a node's restore gets no `page.json` of an app made of files (FA-R39) |
| 2026-12-29 | TU-R201 (tool-use) | A | coordinator 2026-12-29 19:22Z | #623 | `page_publish`'s description also names `apps/<name>/app.blocks` (FA-R49) |
| 2026-12-29 | FA-R32 | B | coordinator 2026-12-29 11:52Z | | The check also gets the published tables (FA-R63). From FA3, `full-apps/3-tables-that-change.md`. |
| 2026-12-29 | FA-R35, FA-R36 | B | coordinator 2026-12-29 11:52Z | | The table is replaced, and changed tables are no longer refused as such (FA-R73). From FA3, `full-apps/3-tables-that-change.md`. |
| 2026-12-29 | FA-R38 | B | coordinator 2026-12-29 11:52Z | | Its save has cause `tables_changed` when it ran changes (FA-R74, FA-R76). From FA3, `full-apps/3-tables-that-change.md`. |
| 2026-12-29 | FA-R40, FA-R41, FA-R42 | B | coordinator 2026-12-29 11:52Z | | A trial is also marked `only_look`, makes no data folder, and gets a private folder to write in (FA-R70, FA-R72). From FA3, `full-apps/3-tables-that-change.md`. |
| 2026-12-29 | FA-R43, FA-R44, FA-R45 | B | coordinator 2026-12-29 11:52Z | | A press on data with missing changes prepares and presses again; `change_failed` in the first row (FA-R75). From FA3, `full-apps/3-tables-that-change.md`. |
| 2026-12-29 | FA-R34, FA-R37 (full-apps) | A | coordinator 2026-12-29 12:03Z | | The maker of `page.json` and the words of the faults live in `vam-spec` (FA-R91) |
| 2026-12-29 | FA-R49 (full-apps) | B | coordinator 2026-12-29 12:03Z | | `try_app` now takes a small app (FA-R90) |
| 2026-12-29 | FA-R39 | B | coordinator 2026-12-29 12:09Z | | A copy's tables are made by the first open or press, whichever comes first (FA-R153) |
| 2026-12-29 | FA-R42 | B | coordinator 2026-12-29 12:09Z | | For the look of an open vamd waits 2 s longer than the guest, not 10 (FA-R156) |
| 2026-12-29 | FA-R44 | B | coordinator 2026-12-29 12:09Z | | The codes and times also hold for an open, with `app_change_failed` for `change_failed` (FA-R155, FA-R156) |
| 2026-12-30 | FA-R42 | A | coordinator 2026-12-30 05:46Z | | The core also has its own list of refused system calls: no signal to another process, no new process or session, no change of a file's mode, owner, times or attributes, no new namespace, and no `bpf`, `perf_event_open`, `userfaultfd` or `keyctl`; `clone3` answers `ENOSYS`; threads start |
| 2026-12-30 | FA-R43 | B | coordinator 2026-12-30T19:20Z | | After a press only the questions of the place run (FA-R249, FA-R258). From FA10, `full-apps/10-screens.md`. |
| 2026-12-30 | FA-R46 | B | coordinator 2026-12-30T19:20Z | | Also for a press that names an older version, and for old apps (FA-R260). From FA10, `full-apps/10-screens.md`. |
| 2026-12-30 | FA-R43 | B | Roshan 2026-12-30 04:20Z | | A moved app needs no agent, and its machine has the node's image and size (TA-R11, TA-R12). From `team-apps/1-own-place.md`. |
| 2026-12-30 | FA-R46 | B | Roshan 2026-12-30 04:20Z | | A press or an open that waits during the move goes on in the new place (TA-R9). From `team-apps/1-own-place.md`. |
| 2026-12-30 | FA-R30 | B | Roshan 2026-12-30 04:20Z | | The old folder of a moved app can't publish (TA-R16). From `team-apps/1-own-place.md`. |
| 2026-12-30 | FA-R30, FA-R32, FA-R38 | B | coordinator for Roshan | | From a linked folder a publish goes to the shared app: all requests go to the app's own place, after a card (team-apps TA-R135, TA-R137, TA-R138) |
| 2026-12-31 | AP-R24 (page-apps), DF-R30 (app-data) | B | the coordinator for Roshan | #668 | A press right after the app's machine died waits up to 15 s while it restarts, and the guest sends a save that was refused again |

## Questions to the owner

All seven are **not in the design**. The coordinator answered yes to each, under Roshan's delegation, 2026-12-29 11:36Z.

1. A page that opens without a machine must know which question has more rows. May VAM keep the names as `_more` with the
   data? It then shows in `state` of a press and in `use_app`. A chart doesn't say it. **Recommended: yes** (FA-R48).
2. Until FA3, may a publish with changed tables be refused while the app has data? Else the app would break at the next
   press. The way out is to delete the data. **Recommended: yes** (FA-R36).
3. May publishing also look at the app's data, refuse when a question fails on it, and then make the tables and the first picture, shown
   in the history as an edit by the agent? Else the first screen misses its data until a press. **Recommended: yes** (FA-R35, FA-R38).
4. May a press that waited while a small app was published run the new version? **Recommended: yes** (FA-R46). Answered yes,
   except that a button whose mark changed from `:free` to `:ask` is refused.
5. May the core's codes `refused`, `app_faults`, `damaged` and `too_much_data` appear as `appCode`, with its words in
   `appMessage`? The route has no new error code. **Recommended: yes** (FA-R44).
6. May these small rules hold? (a) An app is `apps/<name>/app.blocks`, with a short plain name. (b) A copy of a template gets no
   `page.json` in its workspace. (c) A press that is saved but can't show the screen answers 200 with a message that says so.
   **Recommended: yes** (FA-R30, FA-R39, FA-R44).
7. May `app.db` stop at 255 MiB in place of 256? VAM saves at most 256 MiB after a press, with the picture, so a full file could
   never be saved. This changes FA-R16, which is being built. **Recommended: yes** (FA-R42).
