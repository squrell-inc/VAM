---
feature: full-apps
code: FA
lane: feat/full-apps
phase: FA4 (size M)
title: Agents test and use it, a test on a copy, a short guide and a starter app
status: verified
approved_by: "the coordinator, under Roshan's delegation of 2026-12-29 10:59Z: yes to all seven questions, by name"
approved_at: 2026-12-29T12:03Z
spec_page: https://claude.ai/artifact/8viC8oJxGBHUN5gaCfT4Ne
design: "design/full-apps-small-app.md (approved 2026-12-29), sections 2, 4 and 8"
tracker: .cursor/workstreams/full-apps.md
repos: [VAM]
new_routes: []
changed_routes: []
new_tools: []               # `try_app` takes one more word for `data`, `sample` (design, section 4)
changed_internal_messages: []   # inside the request of FA-R6: the kind `sample` (question 1)
changed_requirements: [FA-R6, FA-R34, FA-R37, FA-R49, UA-R14, UA-R15, UA-R40, UA-R44, UA-R45, UA-R46, UA-R48, UA-R49, UA-R50, UA-R51, UA-R53, UA-R54, UA-R56, UA-R98, HP-R1, HP-R5, HP-R6, HP-R7, AL-R263]
id_range: FA4 uses FA-R90 to FA-R107 (FA-R108 to FA-R119 stay free)
depends_on_specs:
  - full-apps/1-the-core.md, 2-publish-and-press.md (all of both)
  - full-apps/3-tables-that-change.md (only FA-R100 and the part of the guide on changes)
  - agent-apps/2-use-app.md, 3-try-app.md, 6-ask-the-data.md
  - harness-pages/1-built-in-pages-skill.md (HP-R1 to HP-R9), app-look/2-look-and-layout.md (AL-R260 to AL-R263)
locked_decisions_relied_on:
  - No new agent tool.
  - The core has no network and reaches only the app's data folder.
  - An app may still be published untested (agent-apps design).
  - Old apps keep working on the lane until its last part.
---

# FA4: Agents test and use it

Notes: code read on `feat/full-apps` `3e0ce5d7`. FA1 to FA3 are not in it, so their specs count. "Tested" means in a small
program outside VAM that calls VAM's own page check, or with Python's SQLite, 3.55.0.

**Small app**, **old app**, **check**, **prepare**, **press** and **fault** are as in FA1 and FA2. **The copy** is the throwaway
folder of a test (UA-R45). A **real press** is one by a person or with `use_app`.

## Intent

An agent presses every button of its small app on made-up data or a copy of the real data, before you get it. It learns the format
from one short guide with a complete example.

## Out of scope

- Testing by an agent that may not run commands, and any other change of rights: FA5. The design lists it under "Every agent gets".
- The company's rules (FA9). A test by a real model (design, question 5).
- Rewriting `recipes.md` for the new format (question 6). Squrell PA's own guide (question 7).
- Layout warnings in a test: they stay in the answer of `page_publish`.

## Allowed routes

None new or changed.

## Requirements

### The test: files and faults

**FA-R90** WHEN `try_app` gets a path that FA-R30 takes as a small app THE SYSTEM SHALL read the app's files as they are now in the machine, with files written in the same turn, never through a link, and check names and sizes before it reads any. `data/` is left out. The shared reader (FA-R1) judges them. A path that ends in `/page.json` is an old app, and any other path is refused with both forms.
Proves: an-agent-tests-an-app-made-of-files-with-made-up-data; unit tests: vam-runtime `try_app::tests::a_path_names_an_app_made_of_files_or_an_old_one`; `try_app::copy::tests::` `the_files_are_those_of_the_app_as_they_are_now`, `a_link_is_left_out_and_never_followed`, `files_over_256_kb_are_refused_and_none_is_read`, `files_that_an_app_has_none_of_are_named_and_not_read`
Status: met

**FA-R91** WHEN the files are read THE SYSTEM SHALL send the core a check, make the same `page.json` that a publish would make (FA-R37), and check it with the rules of `page.json`. Faults of the reader, the core or these rules end the test before any press. The answer is a tool error with the text that `page_publish` gives for the same files, beginning with `page_refused:`. Faults of the page itself, `app.blocks`, are FA-R92. So the functions that make `page.json` and word the faults live in `vam-spec`, and vamd and the machine share them.
Proves: a-mistake-in-an-app-made-of-files-reads-the-same-in-a-test-and-at-publishing; unit tests: vam-spec `small_app::shared_tests::` `the_same_files_give_the_same_page_json_and_the_same_words`, `a_file_that_is_not_text_and_one_that_is_missing_are_told`, `a_page_json_over_256_kb_is_not_made`; vam-runtime `try_app::tests::small::` `a_fault_of_the_files_or_the_check_reads_as_at_publishing`
Status: met

**FA-R92** WHEN the page is checked and drawn THE SYSTEM SHALL do it in the limited `vam-doc` child, as UA-R51 says, at the start and after each press that gave new data, with all faults of FA-R34, also an action marked `:free` where the page asks. The words are those of the publish without `page_refused:`, one fault per line: they name `app.blocks`, `queries.sql` or `actions.sql` with the line, never `page.json`. For that the child also gets the names, files and lines that the shared reader found, and the columns from the core. A page fault is no tool error: it stands in `page`, cut to 1,000 characters as today, and doesn't stop the presses. Questions with more rows go to the drawing as `_more` (FA-R48).
Proves: a-mistake-in-an-app-made-of-files-reads-the-same-in-a-test-and-at-publishing; unit tests: vam-doc `app_page::small_tests::` `a_wrong_column_is_told_with_its_line`, `a_free_action_that_the_page_asks_about_is_a_fault`, `a_fault_of_the_drawing_has_the_words_of_the_app`, `a_good_page_is_drawn_empty_and_with_rows`; vam-runtime `try_app::tests::small::` `the_page_is_drawn_from_the_files_and_its_fault_is_given`, `the_answer_has_the_data_the_presses_left_and_the_buttons_not_pressed`
Status: met

### The test: the data

**FA-R93** WHEN the checks passed THE SYSTEM SHALL start the test by what `data` says:

| `data` | The copy's data folder | First request to the core |
|---|---|---|
| `copy` (the default) | `app.db` with its `-wal` and `-journal`, as they are now. No other file of `data/` is copied. Without an `app.db` it is like `empty` | A prepare, which also repairs a cut-off write |
| `empty` | Empty | A prepare, which makes the tables |
| `sample` | Empty | The new kind `sample` (FA-R94) |

The data of the answer is the first screen. No press of an app runs in this machine while the files are copied (UA-R47). If they changed meanwhile, because a script wrote to them, they are copied anew, three times, then "app_busy: the app's data kept changing while it was copied; try again later", also when the time to copy ends after a try in which they changed. Data that did not change and is not copied in that time gives "data_too_large: the app's data could not be copied in 2 seconds; test with data `sample` or `empty`". If the first request fails, the test ends with a tool error: the core's code, its words and "no button was pressed". No answer of the core to the check reads as at publishing (`page_not_saved:`, FA-R91), and to the first request as `handler_exit`, `handler_bad_output` or `too_slow` with "no button was pressed"; when the test's own time is over, every press is `not_run`. An `app.db` or helper file that is a link, a folder or has a second name ends the test with the core's own words, "damaged: app.db is a link or a folder, not a file; no button was pressed". One that the app can't read ends it with "damaged: app.db can't be read; no button was pressed". A question that fails on the data after the changes ran ends the test as a failed first request does, without the sentence about `changes/`. With `copy` and `app_faults` it adds: "This is a copy of today's data. If you changed tables.sql, add a file in changes/." Until FA3 is in the lane, that last sentence is the way out of FA-R36: "If you changed tables.sql, put the old tables back."
Proves: an-agent-tests-an-app-made-of-files-with-made-up-data; a-test-of-an-app-made-of-files-leaves-the-real-data-alone; unit tests: vam-runtime `try_app::tests::small::` `each_word_of_data_starts_the_copy_in_its_own_way`, `a_first_request_that_fails_ends_the_test`, `a_damaged_file_no_sample_and_no_core_are_said_before_any_press`, `a_write_that_was_cut_off_is_tested_on_a_copy_and_stays`; `try_app::copy::tests::` `data_that_changes_while_it_is_copied_is_copied_anew`, `a_writer_that_never_stops_ends_the_copy`, `a_link_a_folder_or_a_second_name_is_damaged_data`
Status: met

**FA-R94** WHEN the core gets the kind `sample` THE SYSTEM SHALL make a new `app.db` with the tables as FA-R13 does, `user_version` included, so that no change file is missing, add the rows of `sample.sql` under the rules that FA-R10 has for it, all in one transaction, and answer like a prepare. It refuses if an `app.db` or a helper file of it is there, so made-up rows can never mix with real ones. Only `try_app` sends this kind; vamd has no code for it (question 1). An app without `sample.sql` gets "apps/todo has no sample.sql. Write it, or test with `empty`". A fault in `sample.sql` ends the test already in the check of FA-R91.
Proves: an-agent-tests-an-app-made-of-files-with-made-up-data; unit tests: vam-app `tests/sample.rs` `a_sample_makes_the_tables_and_the_rows_and_answers_like_a_prepare`, `a_row_of_the_sample_sets_off_a_trigger`, `a_row_that_fails_leaves_no_table`, `an_app_with_a_change_file_has_no_change_missing_and_takes_a_press`; vam-runtime `core_run::tests::a_sample_that_vamd_sends_is_refused_and_makes_nothing`, `try_app::tests::small::a_damaged_file_no_sample_and_no_core_are_said_before_any_press`
Status: met

### The test: presses and the answer

**FA-R95** WHEN a press is tested THE SYSTEM SHALL first check its values as vamd does, and then send the core a press with the copy's data folder and the files that were read at the start. The results keep the names of UA-R49:

| The core | `result` | `error` and `message` |
|---|---|---|
| Worked | `worked` | The app's message |
| Saved, but a question failed after it (FA-R15) | `worked` | The message a real press gives (FA-R44). `page` holds the core's fault, and `state` stays as before |
| `refused` | `app_refused` | `refused`, and the app's or SQLite's words |
| `app_faults`, `too_much_data`, `damaged`, `busy` | `failed` | That code and the core's words |
| `too_slow`, or killed by the machine | `timed_out` | |
| Ends with another code, or prints no answer | `failed` | `handler_exit` or `handler_bad_output` |

When the core gives no answer at the start, the test ends as FA-R93 says. `value_refused`, `no_such_button` and `not_run` stay as they are, and `connected_tool` can't happen. The words of the core in an error may have 1,000 characters here, not 200, because they name the fix (question 4). The app's own message keeps 200. The limit of 16 KiB in UA-R54 still holds.
Proves: an-agent-tests-an-app-made-of-files-with-made-up-data (`worked`, `app_refused`, `value_refused`); unit tests: vam-runtime `try_app::tests::small::` `each_answer_of_the_core_has_its_result`, `values_are_checked_before_the_core_is_asked`
Status: met

**FA-R96** WHEN a test ends THE SYSTEM SHALL answer with the object of UA-R53 (`page`, `presses`, `notPressed`, `state`), with one new part, `changes` (FA-R100). `state` is what the page would get, by question, with `_more` if there is any. Data over 16 KiB is cut as today. Nothing else is left behind: UA-R55 holds, and the owner's data gets no new version.
Proves: a-test-of-an-app-made-of-files-leaves-the-real-data-alone; unit tests: vam-runtime `try_app::tests::small::` `the_answer_has_the_data_the_presses_left_and_the_buttons_not_pressed`, `the_time_ends_in_a_check_a_prepare_and_a_press`, `a_stopped_run_ends_the_test_in_its_check_or_first_request`, `a_first_request_that_fails_ends_the_test`
Status: met

**FA-R97** WHEN the machine starts the core for a test THE SYSTEM SHALL set the locks of FA-R42, but with the file limit of FA-R98, and with the copy's data folder as the only one it can write in or read, and none for the check. So a test never runs code or opens a path that the agent chose: only SQL, inside the core. FA5 rests on this. If a lock can't be set, the answer is `machine_unavailable`. Without a `vam-app` in the machine it is the text of FA-R33.
Proves: a-test-of-an-app-made-of-files-leaves-the-real-data-alone; an-app-made-of-files-works-on-a-microvm (FA2's, changed); unit tests: vam-runtime `core_run::tests::` `the_core_of_a_test_reaches_the_copy_and_nothing_else`, `a_check_in_a_test_reaches_no_data`, `a_test_without_its_lock_or_its_program_starts_no_core`
Status: pending

**FA-R98** WHEN a test runs THE SYSTEM SHALL keep these limits:

| | |
|---|---|
| A press, the check | 10 s |
| The first request | 5 s, or 10 s when it runs changes (FA-R69) |
| The whole test, a drawing, presses in one call | 120 s, 5 s, 40, as today (UA-R44, UA-R51, UA-R52) |
| Data that is copied | 64 MiB, as today. Over it `data_too_large`: "test with `sample` or `empty`" (question 4) |
| A file that the core writes | 100 MiB, as in a test today, because the copy lies in the machine's memory. A press that needs more is `failed` |

The limits of FA-R16 hold too. The node's own maximum is left to publishing (UA-R48).
Proves: unit tests: vam-runtime `try_app::copy::tests::` `data_over_64_mib_is_refused_by_its_size`; `core_run::tests::a_file_over_100_mib_is_refused_in_a_test_and_not_in_a_press`; `try_app::tests::small::` `the_time_ends_in_a_check_a_prepare_and_a_press`
Status: met

### The test: changed tables

**FA-R99** WHEN an agent reads `apps.md` THE SYSTEM SHALL tell it in one line that a fine test doesn't promise a publish, because the machine doesn't have the published version. Only `page_publish` judges these: a published change file that was edited or removed (FA-R62), whether the old tables plus the changes give exactly the new ones (FA-R63), a change that needs more than half of the trial's 10 s (FA-R69), and the title, size and layout. Files that the test read but no saved step has yet are missing at publishing, as FA-R31 says.
Proves: a-change-to-the-tables-is-tested-on-a-copy-of-the-data (an edited file passes the test and is refused at publishing); unit tests: vam-orchestrator `pages_skill::tests::the_guide_for_apps_made_of_files_says_each_part_in_order`
Status: met

**FA-R100** WHEN a test with `copy` finds missing changes THE SYSTEM SHALL run them on the copy, because its first request is a prepare (FA-R67), with all checks of FA-R71 against lost data. The answer has `changes`, the names of the files that ran. `change_failed` ends the test as FA-R93 says, with file, line and reason. A question that fails on the data after the changes ran ends it the same way, with "app_faults" and the core's fault. With `empty` and `sample` no change file runs (FA-R77).
**This requirement needs FA3** (see Delivery). Until FA3 is in the lane, the shared reader refuses `changes/` in a test as at publishing.
Proves: a-change-to-the-tables-is-tested-on-a-copy-of-the-data; unit tests: vam-runtime `try_app::tests::small::` `the_change_files_that_ran_are_named`, `a_first_request_that_fails_ends_the_test`, `many_long_refusals_and_change_files_still_fit`
Status: met

### The tools

**FA-R101** WHEN a run's tools are put together THE SYSTEM SHALL offer `try_app` by the rules of today: `page_publish` and `run` must be offered too (UA-R41), and `path` is checked as a file read (UA-R43). FA5 changes this for small apps.
Proves: an-agent-that-may-not-run-commands-tests-only-apps-made-of-files (FA-R126); unit tests: vam-orchestrator `try_app_path_of_an_app_made_of_files_is_checked_as_a_file_read`
Status: met

**FA-R102** WHEN `try_app` is offered THE SYSTEM SHALL describe the three words of `data` in at most 600 characters (a draft has 506), name `app.blocks` first and `page.json` second in the schema of `path`, and use a small app in its example. `sample` with an old app is a tool error: "sample needs an app with app.blocks".
Proves: unit tests: vam-runtime `try_app::tests::` `the_description_is_short`, `the_texts_name_an_app_made_of_files_first_and_the_three_words_of_data`, `a_path_names_an_app_made_of_files_or_an_old_one`
Status: met

**FA-R103** WHEN an agent uses a small app with `use_app` THE SYSTEM SHALL work as FA-R49 says. FA4 adds no behaviour. Read in code: `use_app` finds an app by its folder or stored path, so `apps/todo/app.blocks` works too, and its description names no file.
Proves: an-agent-uses-an-app-made-of-files (FA2); unit tests: vam-orchestrator `use_app::tests::an_app_made_of_files_is_found_by_the_path_of_app_blocks`
Status: met

### The guide and the starter app

**FA-R104** WHEN vamd writes the skill `vam-pages` THE SYSTEM SHALL make `apps.md` the guide for small apps, and keep today's text for old apps, without changes, as `old-apps.md` (question 5). `apps.md` has 2 bytes left of its 8 KiB today, so both can't share it. Each stays within 8 KiB. `SKILLS.md`, within its 16 KiB, sends an agent to `apps.md` for every new app. `apps.md` sends it to `old-apps.md` only for an app folder that has a `page.json`, or for an app that needs a button that calls a connected tool or takes a list of rows: that whole app is then written in the old format. `recipes.md` gets one short note: write the buttons shown as JSON as headers in `actions.sql`; each list becomes a `:many` question, read as `data.<question>` with `item.<column>`; single values become columns of a `:one` question, read as `data.<question>.<column>`. `old-apps.md` goes with the old apps. (changed by FA-R204)
Proves: an-agent-reads-the-guide-for-an-app-made-of-files; unit tests: vam-orchestrator `pages_skill::tests::` `vam_pages_stays_within_its_size`, `seed_replaces_a_package_folder_named_vam_pages`, `each_link_of_the_skill_leads_to_a_file`
Status: met

**FA-R105** WHEN an agent reads `apps.md` THE SYSTEM SHALL tell it, in this order: (changed by FA-R204)

| Part | What it says |
|---|---|
| The folder | Each file in one line. VAM makes `page.json` and `data/`, the agent never writes them. Where the Blocks guide says `page.json`, read `actions.sql` |
| Steps | Write. Test with `sample`, then `empty`, and `copy` when the app is published. Publish in the next step and read `warnings`. Answer in two lines, with the buttons that the agent may press alone and those that ask first. Without `try_app`, publish and say that it is untested. When a button does it, press it with `use_app`, and never change the app's data in another way. What only a publish judges (FA-R99) |
| Questions and actions | The headers of FA-R3, that `:one` is read as `data.totals.open`, a name for each column, 200 rows, the values and defaults, when to use `:ask`, how to refuse a press with `check` or `raise` |
| Tables | How notes are written. `date('now')` is the day in UTC, so let the person choose the date when it matters. What SQL may not do |
| Changes, only with FA3 | A new column stands last. A published file never changes. Keep a column that has values and leave it out of the page. How to make a table anew, with the views and triggers that use it |
| Not possible yet | What FA-R2 refuses with "not in this part yet" |
| The example | The starter app, whole |

Measured: a draft with the starter app is 5.6 KB. It lacks only three lines: on `page.json` in the Blocks guide, on `warnings`, and on what only a publish judges.
Proves: unit tests: vam-orchestrator `pages_skill::tests::the_guide_for_apps_made_of_files_says_each_part_in_order`
Status: met

**FA-R106** WHEN VAM is built THE SYSTEM SHALL take the starter app, a to-do app with all five files, from real files in the repo beside the guide, and put them into `apps.md` as they are. An agent gets it by reading the guide, and writes its own files from it. There is no tool or command that copies it (question 5). At most 2 KB (a draft has 1.5 KB). One test runs it through all that a publish and a press do: the reader, the real core's check, `page.json`, the page check without a fault or warning, the drawing with no data and with the sample rows, and each button. The same test runs the guide's change file, and its way to make a table anew, on the starter app with rows, and no row is lost.
Proves: unit tests: vam-app `tests/starter.rs` `the_starter_app_publishes_draws_and_takes_each_button`, `the_guides_change_file_and_a_table_made_anew_lose_no_row`; vam-orchestrator `pages_skill::tests::the_guide_holds_the_starter_app_whole`
Status: met

### Old apps

**FA-R107** WHEN `try_app` gets the `page.json` of an old app THE SYSTEM SHALL work as before, in every requirement of UA3.
Proves: an-agent-tests-an-app-it-has-just-written; an-app-test-leaves-the-real-data-alone; a-broken-button-shows-its-error-in-the-app-test (all existing, unchanged)
Status: met

## Tested

| What | Result |
|---|---|
| The starter app's page against a `page.json` as FA-R37 makes it, with VAM's own checks | No fault, no layout warning. Drawn with no data, with two rows, and with an empty `:one` |
| Its tables, questions and sample rows in SQLite | Fine |
| The guide's way to make a table anew, on the starter app | Both rows kept |
| Data from before a change, with no change file | SQLite says only "no such column: due". So FA-R93 adds the line about `changes/` |
| `date('now')`, also with `localtime`, on a computer set to UTC | The day in UTC |

Only read in code: `try_app`, its copy, the locks, `vam-doc`, the skill. Not tried: the real core, a real machine, a model.

## Scenarios

All new and `needs: process`, with `org-admin` and `agent-that-tests-apps` unless said otherwise. No new stand-in is needed.
One of FA2 changes: `an-app-made-of-files-works-on-a-microvm` (KVM) uses `agent-that-tests-apps` and tests the app with `sample`
before it publishes.

| Scenario | What it shows |
|---|---|
| `an-agent-tests-an-app-made-of-files-with-made-up-data` | In one turn the agent writes a small app and tests it with `sample`: the sample rows, a press that works, one that a trigger refuses, a wrong value, and a button in `notPressed`. No app is in the list |
| `a-test-of-an-app-made-of-files-leaves-the-real-data-alone` | You press once. The agent tests with `copy` and sees 2 there. You press again and get 2, not 3. The data page has no entry for the test, and the receipt no app call |
| `a-mistake-in-an-app-made-of-files-reads-the-same-in-a-test-and-at-publishing` | A wrong column in SQL, then one on the page: `try_app` and `page_publish` give the same words |
| `a-change-to-the-tables-is-tested-on-a-copy-of-the-data` (needs FA3) | A new column with its change file: the test shows the old row, and `changes` names the file. Then an edited published file: the test is fine, the publish is refused |
| `an-agent-reads-the-guide-for-an-app-made-of-files` | With `agent-that-publishes-pages-with-skills-and-shell`, as in `an-agent-reads-the-guide-for-the-new-pieces`: `SKILLS.md` names `apps.md`, and `apps.md` holds the starter app |

## Safety

- The core sees only the copy, so a test can't reach the real data. An old app's test keeps its wider rules (UA-R50).
- The test's answer is not scanned as text from an app, as today (UA3, question 5).
- Sample rows are made up by the agent. They never reach a real `app.db`, and a publish doesn't add them.

## Delivery

- Two pull requests into `feat/full-apps`: (1) the core's `sample`, the shared functions, `try_app` and its scenarios; (2) the
  guide, the starter app and the tool texts.
- **Order.** FA4 needs FA2 in the lane. It can be built beside FA3 and FA6. FA-R100, its scenario, the words about `changes/` in FA-R93, and the part "Changes" of the
  guide and of its test need FA3. If FA3 is not in the lane yet, they come last, in a small third pull request. FA4 is done
  only when they are met.
- FA2 is not built yet. It should put the maker of `page.json` (without the `blocks` feature, which the machine's program
  leaves out) and the wording of the page faults (with it, for `vam-doc`) into `vam-spec` from the start (FA-R91).
- Nodes need the new vamd **and** a rebuilt machine image, as for FA2.
- Update `docs/src/content/docs/runtime/tools.md` ("Testing an app"), `AGENTS.md` and the tracker.

## Hand-offs

- **FA5**: lets an agent without `run` test a small app. FA-R97 is the reason that this is safe.
- **FA9**: adds the company's rules to the guide.
- **Before the lane's release**, in the tracker: Squrell PA's own guide must teach the new format or go (question 7), `recipes.md`
  in the new format, and `old-apps.md` goes with the old apps.
- **Follow-up**: a test of data over 64 MiB, to be decided together with the room for a trial (FA3, question 6).

## Spec changes

| date | requirement | class | approved by | PR | note |
|---|---|---|---|---|---|
| 2026-12-29 | FA-R104, FA-R105 (full-apps), HP-R7, HP-R8 (harness-pages) | B | coordinator 2026-12-29 12:30Z | #634 | With rules, `apps.md` and `old-apps.md` begin with them, and the 8 KiB count without them (FA-R204, FA-R205) |
| 2026-12-29 | FA-R6 (full-apps) | B | coordinator 2026-12-29 12:03Z | | One more kind of request, `sample`, which only a test sends (FA-R94) |
| 2026-12-29 | FA-R34, FA-R37 (full-apps) | A | coordinator 2026-12-29 12:03Z | | The maker of `page.json` and the words of the faults live in `vam-spec` (FA-R91) |
| 2026-12-29 | FA-R49 (full-apps) | B | coordinator 2026-12-29 12:03Z | | `try_app` now takes a small app (FA-R90) |
| 2026-12-29 | UA-R44, UA-R46 (agent-apps) | B | coordinator 2026-12-29 12:03Z | | `path` may be `app.blocks`, `data` may be `sample`; of a small app's data only `app.db` and its helper files are copied (FA-R90, FA-R93) |
| 2026-12-29 | UA-R45, UA-R48, UA-R50 (agent-apps) | B | coordinator 2026-12-29 12:03Z | | For small apps: the files are read, not copied; `page_refused:` in place of `manifest_invalid`; the core under its own locks, with no `by` or `callId` (FA-R90, FA-R91, FA-R97) |
| 2026-12-29 | UA-R49, UA-R51, UA-R53, UA-R54 (agent-apps) | B | coordinator 2026-12-29 12:03Z | | For small apps: the core's codes, with up to 1,000 characters; all faults of FA-R34, for which `vam-doc` gets names, lines and columns; `changes` in the answer (FA-R92, FA-R95, FA-R96) |
| 2026-12-29 | UA-R14, UA-R15, UA-R40, UA-R56, UA-R98 (agent-apps) | A | coordinator 2026-12-29 12:03Z | | Their text for `apps.md` now stands in `old-apps.md`. What holds for small apps too, `warnings`, the reply, `use_app` and testing, is also in the new `apps.md` (FA-R104, FA-R105) |
| 2026-12-29 | AL-R263 (app-look) | A | coordinator 2026-12-29 12:03Z | | `recipes.md` gets a note on how to write a recipe as a small app (FA-R104) |
| 2026-12-29 | HP-R1, HP-R5, HP-R6, HP-R7 (harness-pages) | B | coordinator 2026-12-29 12:03Z | | `apps.md` teaches small apps, and `old-apps.md` joins the skill, at most 8 KiB (FA-R104, FA-R105) |
| 2026-12-30 | FA-R93, FA-R100 | B | coordinator 2026-12-30 02:47Z | #627 | A question that fails on the data after the changes ran ends the test like any failed first request (breakdown, question 1) |
| 2026-12-30 | FA-R93 | B | coordinator 2026-12-30 02:47Z | #627 | An `app.db` or helper file that is no plain file ends the test with the core's own `damaged` words (question 2) |
| 2026-12-30 | FA-R93, FA-R95 | B | coordinator 2026-12-30 02:47Z | #627 | What a test says when the core gives no answer at the start (question 3) |
| 2026-12-30 | FA-R93 | B | coordinator 2026-12-30 02:47Z | #627 | The words of `app_busy` after three tries to copy (question 4) |
| 2026-12-30 | FA-R93 | A | coordinator 2026-12-30 05:01Z | #627 | clarification from the review: the words for data that the app can't read, for a time to copy that ends after a changed try, and for one that ends without |
| 2026-12-29 | FA-R101 (full-apps) | B | coordinator 2026-12-29 12:18Z | | `try_app` no longer needs `run` for an app made of files (FA-R126). `an-agent-that-may-not-run-commands-is-not-offered-the-app-test` is replaced by `an-agent-that-may-not-run-commands-tests-only-apps-made-of-files` |
| 2026-12-30 | FA-R93 | B | coordinator for Roshan | | No `copy` of data for a linked folder (team-apps TA-R134) |

## Questions to the owner

The design has `data: sample`, the guide, the starter app and "no new tool". These points are **not in it**.
The coordinator answered yes to each, under Roshan's delegation, 2026-12-29 12:03Z.

1. May the core get one more kind of request, `sample`, that makes a new data file with the sample rows? FA1 keeps `sample.sql`
   away from every data file, so a test could not load it. It refuses when there is already a file. It stays inside the
   machine. **Recommended: yes** (FA-R94).
2. May the answer of a test get one new part, `changes`, with the change files that ran on the copy? Else the agent can't tell if
   its change was tried. **Recommended: yes** (FA-R96, FA-R100).
3. May a test end before any press when the files have a fault, or the data can't be prepared? An old app's test does so only for a
   broken `page.json`. Without right SQL there is nothing to press. **Recommended: yes** (FA-R91, FA-R93).
4. May these limits hold in a test? (a) A copy of the real data up to 64 MiB, though an app may hold 255, and files up to 100 MiB: both as in
   a test today, because the copy lies in the machine's memory. Larger apps are tested with `sample`, and a publish still tries
   changes on a copy of the real data. (b) 1,000 characters for the core's words, because they name the fix. **Recommended: yes**, (a) for now
   (FA-R98, FA-R95).
5. May `apps.md` teach the new format, with today's text moved to `old-apps.md`, and the starter app stand inside the guide
   and not in a folder to copy? An agent without `run` can't copy files anyway, and one read gives it all.
   **Recommended: yes** (FA-R104, FA-R106).
6. May the four recipes keep their JSON for now, with a short note that says how to translate it? Rewriting them costs a phase
   of its own and fits better when many screens come. **Recommended: yes**, and it goes on the list before the release (FA-R104).
7. May Squrell PA's own guide stay as it is in FA4? It teaches the old format, and Squrell PA sees both guides, so it may still make old
   apps. That is harmless on the lane, but must be settled before the release. **Recommended: yes**, as a
   point in the tracker.
