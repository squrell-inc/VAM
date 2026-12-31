---
feature: full-apps
code: FA
lane: feat/full-apps
phase: FA11 (size M)
title: Logic in JavaScript, and lists as values
status: approved
approved_by: "the coordinator, who chose the recommended answers for Roshan under his message of 2026-12-30 19:08Z"
approved_at: 2026-12-30T19:24Z
spec_page: https://claude.ai/artifact/HXs6knmc5PEFFQZzBKiAvy
design: "design/full-apps-many-screens.md (approved 2026-12-30), sections 2 to 6"
tracker: .cursor/workstreams/full-apps.md
repos: [VAM]
new_routes: []
changed_routes: []
changed_internal_messages: []
new_dependencies:
  - "rquickjs (MIT), with the QuickJS engine (MIT) inside, only in the crate vam-app"
changed_requirements: [FA-R2, FA-R3, FA-R4, FA-R16]
id_range: FA11 uses FA-R280 to FA-R297 (FA-R298, FA-R299 stay free)
depends_on_specs:
  - full-apps/1-the-core.md, 2-publish-and-press.md
  - full-apps/10-screens.md (FA-R250, FA-R255, FA-R258, only for FA-R289 and FA-R291)
locked_decisions_relied_on:
  - The core runs in the machine, behind its locks, and gives back only data.
  - All changes of one press happen, or none does.
  - "JavaScript has `app.all`, `one`, `run`, `stop`, `go`, `by` and `today`, and nothing else."
---

# FA11: Logic and lists

Read on `feat/full-apps` `b2db45cd`.

**Logic** is a JavaScript function in a file of `logic/`. **Action logic** is run by a press, and **reading logic** works out data for a screen.
**Core**, **press**, **look**, **check** are as in FA1 and FA2.

## Intent

What SQL can't say well is said in a short JavaScript function. It acts as an action or as a question, with the same names, values,
marks and limits. A press can carry a list of rows.

## Out of scope

- `app.call`, `app.ask`, `app.later`, `app.files`, network, npm packages, `import`, `async`.
- A form in which a person types many rows. Only an agent sends a list, as in old apps.
- The guide, and `try_app` over all screens (FA16).

## Allowed routes

None new.

## Requirements

### The files

**FA-R280** WHEN an app is read THE SYSTEM SHALL accept `logic/<name>.js` with names as in FA-R240. They count in the 256 KB and in the 100 files. `logic/lib.js` holds helpers and has no entry. An entry is a header line and, right under it with nothing but `//` lines between, a function of the same name:

| | |
|---|---|
| Action | `// name: add_person (name: text, company: text) :free "{name} added"`, then `function add_person({ name, company }) { … }` |
| Reading | `// name: outlook (months: integer) :read`, then `function outlook({ months }) { … }` |

The values, the mark `:free` or `:ask`, the message, the description (the `//` line under the header) and the limits of names are those of FA-R3. Reading logic has no message and no defaults. Logic may stand in for a file: an app with action logic needs no `actions.sql`, and one with reading logic no `queries.sql`.
Proves: logic-in-javascript-is-an-action-like-any-other; unit tests: vam-spec `app_files::tests::logic::` `an_entry_is_a_header_and_the_function_under_it`, `what_is_no_entry_is_refused`
Status: met

**FA-R281** THE SYSTEM SHALL keep names apart over all files: an action in SQL and in JavaScript can't share a name, nor can a question and reading logic. JavaScript actions count in the 64 actions, and questions and reading logic together in today's limit of questions, if there is one.
Proves: unit tests: vam-spec `app_files::tests::logic::` `a_name_is_used_once_over_two_files_of_logic`, `what_is_no_entry_is_refused` (against SQL), `actions_of_both_kinds_count_together`
Status: met

**FA-R282** WHEN logic runs THE SYSTEM SHALL load `logic/lib.js` and then the whole file of the entry, in strict mode, with their own names and lines, call the function once with one object that holds the checked values, and throw the engine away. Nothing is kept between two runs. Code outside functions may make constants. `app` can't be used there and says so.
Proves: logic-in-javascript-is-an-action-like-any-other; unit tests: vam-app `tests/logic.rs` `each_run_has_an_engine_of_its_own`; vam-app `tests/reading.rs` `two_files_of_logic_may_use_one_helper_name`
Status: met

### What logic can do

**FA-R283** WHEN logic runs THE SYSTEM SHALL give it one name, `app`:

| | |
|---|---|
| `app.all(sql, values)` | All rows as objects. Over 10,000 rows is an error, not a cut |
| `app.one(sql, values)` | The first row, or null |
| `app.run(sql, values)` | One `insert`, `update`, `delete` or `replace`. Gives the id of the last new row, or null when the statement added none, as an `insert` that updates, or one into a table without rowid |
| `app.stop(message)` | Ends the press and undoes everything. The person or agent reads the message |
| `app.go(screen, values)` | The place after the press (FA-R289) |
| `app.by` | `"person"` or `"agent"`, and `"screen"` in reading logic. Not the name |
| `app.today` | Today as `2026-12-30`, the day that SQL's `date('now')` gives in this run |

A text gives one statement, with values as `:name` from the object beside it, bound and never joined. A missing or an unknown name is an error. `true` and `false` are 1 and 0, and whole numbers beyond 2^53 come as text and may go back as text. Lists and objects as a value are stored as JSON text. `app.go` waits for FA-R289.
Proves: logic-in-javascript-is-an-action-like-any-other; logic-can-stop-a-press-and-nothing-changes; unit tests: vam-app `tests/logic.rs` `app_reads_writes_and_says_who_and_when`, `values_go_into_sql_and_come_back`, `a_call_with_wrong_sql_or_values_is_an_error_of_the_logic`
Status: met

**FA-R284** WHEN logic uses SQL THE SYSTEM SHALL hold it to the rules of an action (FA-R10), and in reading logic to those of a question: the data is read only, SQLite is set to query only, and `app.run` is an error. The allowed steps of a table (FA-R263) hold too, and because the check can't see SQL in JavaScript, `app.run` refuses every `replace` form of FA-R265 on such a table when it runs.
Proves: reading-logic-can-not-change-data; unit tests: vam-app `tests/logic.rs` `sql_of_logic_is_held_to_the_rules`; vam-app `tests/steps.rs` `a_step_of_logic_is_held`, `replace_of_logic_is_refused_on_a_table_with_steps`, `data_that_goes_around_the_rule_takes_no_press_of_logic`
Status: met

**FA-R285** THE SYSTEM SHALL give logic no files, network, timers, processes, `import` or `require`. Of the engine it links only the language itself, not its `std` and `os` modules. The core's locks stay as they are, and logic runs inside them.
Proves: unit tests: vam-app `tests/logic.rs` `there_is_the_language_and_app_and_nothing_else`; vam-app `tests/program.rs` `a_press_runs_logic_and_stops_it_when_it_does_not_end`
Status: met

**FA-R286** WHEN logic runs THE SYSTEM SHALL keep these limits: 32 MB of memory, 512 KB of stack, 1 second for each function with its SQL and 2 seconds for all reading logic of one place, all inside the time of FA-R16. When the 2 seconds are over, the running one and those that wait fail as `too_slow` (FA-R292). An endless loop, an endless recursion and too much memory end the function with an error, never the core. It can't go on after the time or the memory is over; a stack overflow is an ordinary error that can be caught. Reading logic returns at most 512 KB as JSON, nested at most 32 levels deep. The rows of one call are at most 8 MB as JSON, and one call takes at most 1,000 values and 4 MB of them.
Proves: logic-without-end-is-stopped-and-nothing-changes; unit tests: vam-app `tests/logic.rs` `what_takes_too_long_is_ended`, `what_takes_too_much_memory_is_ended`, `recursion_is_an_error_and_the_program_lives`; vam-app `tests/reading.rs` `all_reading_logic_of_one_place_has_two_seconds`
Status: met

### Action logic

**FA-R287** WHEN a press names an action in JavaScript THE SYSTEM SHALL check its values, mark, size and rate as for an action in SQL, and run it in one transaction, which is saved only if the function returns. What it returns counts:

| Returns | Result |
|---|---|
| Nothing or null | The message of the header, filled in |
| A text | This text, at most 200 characters |
| Anything else, also a promise | An error, nothing saved |

Then the questions of the place run as after any press. `page.json`, approval cards, the receipt and `use_app` show it like any other action.
Proves: logic-in-javascript-is-an-action-like-any-other; an-agent-presses-logic-that-asks-first; unit tests: vam-app `tests/logic.rs` `returns_of_an_action`, `an_error_that_is_not_caught_undoes_all_and_names_its_place`
Status: met

**FA-R288** WHEN logic ends with an error THE SYSTEM SHALL undo everything and answer:

| | Code | Words |
|---|---|---|
| `app.stop("…")` | 422 `app_error`, `appCode` `stopped` | The message as it is, at most 200 characters |
| A rule of the tables or a step that isn't allowed | As for an action in SQL | As there |
| Any other error | 422 `app_error`, `appCode` `refused` | "logic/people.js, line 12: x is not a function" |
| Over a limit | As FA-R16, `too_slow`, or `refused` for memory | With file and function |

Texts over 200 characters are cut. `app.stop` ends the press also when the code catches it. Any other error can be caught. Then everything of that one `app.run` is undone and the rest goes on (a savepoint around each). An error that ended the transaction itself, such as `raise(rollback)` in a trigger, ends the press like `app.stop`. `or rollback` and `or fail` are refused in `app.run`.
Proves: logic-can-stop-a-press-and-nothing-changes; unit tests: vam-app `tests/logic.rs` `app_stop_ends_the_press_also_when_it_is_caught`, `a_transaction_that_sql_ended_ends_the_press`, `a_caught_error_undoes_all_of_its_one_run_and_the_rest_goes_on`, `an_error_that_is_not_caught_undoes_all_and_names_its_place`
Status: met

**FA-R289** WHEN action logic calls `app.go(screen, values)` THE SYSTEM SHALL work out that place after the press instead of the one that was sent, and answer it as `at`. If the press had an `at`, its `menu` stays and `back` is true when the screen is another one; without it both are as in FA-R255. The last call counts. The values are checked as in FA-R255, and a wrong screen or value is an error of the logic, so nothing is saved. If its record isn't there, it is `gone` (FA-R259). In FA-R266 any place that passes FA-R255 is then allowed. In an app without screens, and in reading logic, a call is an error.
Proves: logic-opens-the-new-record; unit tests: vam-app `tests/moves.rs` `app_go_names_the_place_after_the_press`, `a_wrong_call_of_app_go_is_an_error_of_the_logic`, `a_record_that_app_go_names_and_that_is_not_there_is_gone`, `reading_logic_has_no_app_go`; vam-app `tests/logic.rs` `a_call_with_wrong_sql_or_values_is_an_error_of_the_logic` (an app without screens); vam-orchestrator `app_call::press_place::tests::a_place_of_app_go_is_believed_only_when_it_passes_the_routes`
Status: met

### Reading logic

**FA-R290** WHEN a screen names `data.<reading logic>` THE SYSTEM SHALL run it with the questions of this place, on the same state of the data, and give what it returns: any JSON value, `NaN` and endless numbers as null. A list at the top keeps 200 entries and shows "There are more rows" (FA-R48). It counts in the 256 KB of an answer. Returning nothing gives null; a function, a promise and `app.stop` are errors (FA-R292). It never makes a record "gone" (FA-R252): a screen that needs that also shows a `:one` question.
Proves: a-screen-shows-what-reading-logic-works-out; unit tests: vam-app `tests/moves.rs` `only_the_reading_logic_that_a_place_names_runs_at_it`; vam-app `tests/reading.rs` `a_list_at_the_top_keeps_200_entries`; vam-app `tests/logic.rs` `reading_logic_gives_any_value_of_json`, `what_reading_logic_returns_can_not_fill_the_memory_of_the_program`
Status: met

**FA-R291** WHEN reading logic has values THE SYSTEM SHALL give it the route's values with the rules of FA-R250. In an app without screens it takes none.
Proves: a-screen-shows-what-reading-logic-works-out; unit tests: vam-spec `app_files::route_values::tests::a_screen_has_each_value_of_its_reading_logic_with_its_type`; vam-app `tests/moves.rs` `reading_logic_gets_the_values_of_the_route`
Status: met

**FA-R292** WHEN reading logic fails THE SYSTEM SHALL do what it does for a question that fails: a look is 422 with file, line and words, a press that is already saved stays saved and says so, and other screens work.
Proves: unit tests: vam-app `tests/reading.rs` `a_failing_function_in_a_look_names_file_and_line`, `a_press_that_is_saved_stays_saved_when_reading_logic_fails`; vam-app `tests/moves.rs` `only_the_reading_logic_that_a_place_names_runs_at_it`, `a_first_screen_whose_reading_logic_fails_leaves_the_old_picture`
Status: met

### The check

**FA-R293** WHEN an app is published or checked THE SYSTEM SHALL compile every file, also `lib.js`, and run each reading logic on the empty tables and on the sample rows, with the values of FA-R253. An error is a fault with file, line and words, at most 20 together with all others. Action logic is only compiled. SQL inside it is read when it runs, so a wrong table name there shows in `try_app`.
Proves: a-mistake-in-javascript-is-refused-with-file-and-line; unit tests: vam-app `tests/reading.rs` `a_check_compiles_every_file_and_runs_reading_logic`; vam-app `tests/moves.rs` `a_check_runs_reading_logic_with_the_values_of_each_screen`, `a_check_finds_a_mistake_in_a_second_file_and_one_of_empty_tables_only`
Status: met

**FA-R294** WHEN the page is checked THE SYSTEM SHALL take the shape of reading logic from what it returned on the sample rows, for `page.json` and for the paths in blocks. A field that isn't in it is a warning with a near name and no fault, because the sample may not show everything. Without `sample.sql` any path is allowed.
Proves: unit tests: vam-app `tests/reading.rs` `a_check_gives_the_shape_from_the_sample_rows_only`, `an_empty_list_names_no_field`; vam-spec `small_app::page_tests::a_field_that_reading_logic_did_not_show_is_a_warning_only`
Status: met

### Lists as values

**FA-R295** WHEN an action, in SQL or JavaScript, declares `lines: list(what: text, amount: number = 0)` THE SYSTEM SHALL take a list of at most 200 rows with those fields, 1 to 16 of the five simple types with optional defaults, no list inside a list. The list itself may have the default `null`. A required list may not be empty. Another field, a wrong type or a missing one is refused with the row, such as `lines[3].amount`, and nothing runs. `page.json` holds it in today's form for a `list`, so routes, approval cards and `use_app` show it as today. Routes of a screen take no lists.
Proves: an-agent-books-many-rows-in-one-press; unit tests: vam-spec `app_files::tests::a_value_may_be_a_list_of_rows`, `app_files::screens::tests::a_route_takes_no_list`, `app_input::tests::an_empty_or_missing_list_depends_on_required`, `a_bad_row_is_named_by_its_number_and_its_value`
Status: met

**FA-R296** WHEN SQL uses `:lines` THE SYSTEM SHALL bind the checked rows as one JSON text, with defaults filled in, so that `insert into line(what, amount) select value ->> 'what', value ->> 'amount' from json_each(:lines)` adds them all. JavaScript gets a list of objects. `{lines}` in a message reads as the number of rows. A form or button that needs a list is a fault at publish: "only an agent can send a list".
Proves: an-agent-books-many-rows-in-one-press; unit tests: vam-app `tests/values.rs` `a_list_reaches_sql_with_the_defaults_of_each_row`; vam-spec `blocks::tests::data` `list_inputs::a_page_cannot_use_an_action_whose_list_is_required`
Status: met

### Build

**FA-R297** WHEN VAM is built THE SYSTEM SHALL keep `vam-app` one static file, x86_64 release, aarch64 build proven, with the engine compiled in, and no engine in any other crate. The licence check passes without a new exception. An app without `logic/` never starts the engine, so its speed stays.
Proves: Unproven (unit test: the engine is not started without logic; `cargo deny check licenses`; the x86_64 release build; the aarch64 build by hand)
Status: pending (no unit test that the engine stays off without logic; the aarch64 build was not run again after W1)

## Scenarios

| Scenario | Proves |
|---|---|
| logic-in-javascript-is-an-action-like-any-other | FA-R280, FA-R282, FA-R283, FA-R287 |
| logic-can-stop-a-press-and-nothing-changes | FA-R283, FA-R288 |
| reading-logic-can-not-change-data | FA-R284 |
| logic-without-end-is-stopped-and-nothing-changes | FA-R286 |
| an-agent-presses-logic-that-asks-first | FA-R287 |
| logic-opens-the-new-record | FA-R289 |
| a-screen-shows-what-reading-logic-works-out | FA-R290, FA-R291 |
| a-mistake-in-javascript-is-refused-with-file-and-line | FA-R293 |
| an-agent-books-many-rows-in-one-press | FA-R295, FA-R296 |

## Safety

- The engine is C code that reads text an agent wrote. It runs only in the machine, inside the core's list of allowed system calls, as the agent's user. VAM on the host never compiles or runs it.
- Rights, the mark `:ask` and the values are judged before the machine gets the press, so logic can't loosen them.
- Values reach SQL only bound. A guide example never joins text.

## Delivery

- Check first that the engine builds static for both processors with the toolchain that `build-reader.sh` uses. Its Rust bindings must come ready made, without libclang. If that fails after two tries, stop and report; don't change the engine without a word.
- Starting point: the playground's `logic.rs`, `sdk.d.ts` and `apps/harbour/logic`. There the engine evaluates one joined text; here each file keeps its name, so lines are right.
- Side by side with FA10. FA-R289 and FA-R291 come last, after FA10's reader is in the lane. Both change `app_files/mod.rs`: merge the lane before the pull request.
- Update `AGENTS.md` and `page_publish`'s text. The guide waits for FA16.

## Hand-offs

- **FA13**: own blocks may name reading logic like a question.
- **FA16**: teaches `logic/`, with `sdk.d.ts` as a short chapter; `try_app` presses action logic; recipes with many rows use lists.
- **FA8**: time of a press with logic on a real machine. The playground had 0.3 ms to start the engine.
- **Follow-ups**: "today" is the day in UTC, as for SQL today. A form for many rows.

## Spec changes

| date | requirement | class | approved by | PR | note |
|---|---|---|---|---|---|
| 2026-12-30 | FA-R2 | B | coordinator 2026-12-30T19:24Z | | `logic/` is read (FA-R280) |
| 2026-12-30 | FA-R3, FA-R4 | B | coordinator 2026-12-30T19:24Z | | The type `list(…)` for values (FA-R295); names are kept apart over SQL and JavaScript (FA-R281) |
| 2026-12-30 | FA-R16 | B | coordinator 2026-12-30T19:24Z | | Limits of logic inside today's times (FA-R286) |
| 2026-12-30 | FA-R297 | B | coordinator for Roshan, 2026-12-30 | | x86_64 release, aarch64 build proven: the release builds `vam-app` for x86_64 only |
| 2026-12-30 | FA-R295 | A | coordinator 2026-12-30 (a default of the approved plan) | | The words are those that old apps already use: a bad row reads "row 3, amount: …" with the field `lines` |
| 2026-12-30 | FA-R296 | A | not yet | | A form reads "only an agent can send rows", the words that UA-R8 (agent-apps) asks for |
| 2026-12-30 | FA-R286 | B | coordinator for Roshan, 2026-12-30 | | Only the time and the memory can't be caught; a stack overflow can |
| 2026-12-30 | FA-R280, FA-R283, FA-R286, FA-R295 | A | coordinator for Roshan, 2026-12-30 | | What the code does: logic stands in for `actions.sql` and `queries.sql`; no id when no row is added, and `app.go` waits for FA-R289; the limits of what goes in and comes out, 32 levels among them; a required list is not empty |
