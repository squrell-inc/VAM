---
feature: full-apps
code: FA
lane: feat/full-apps
phase: FA16 (size M)
title: Agents write, test and use apps with many screens
status: approved
approved_by: "the coordinator, who chose the recommended answers for Roshan under his message of 2026-12-30 19:08Z"
approved_at: 2026-12-30T19:50Z
spec_page: https://claude.ai/artifact/KLmzfEt2ZQPaS5s44Hb1S7
design: "design/full-apps-many-screens.md (approved 2026-12-30), section 4, choices 3 and 4"
tracker: .cursor/workstreams/full-apps.md
repos: [VAM, vam-marketplace]
new_routes: []
changed_routes: []
changed_internal_messages:
  - "The request of `try_app` to the machine: a press may have `at`"
new_dependencies: []
changed_requirements: [FA-R2, FA-R93, FA-R95, FA-R96, FA-R102, FA-R103, FA-R104, FA-R105, FA-R106]
id_range: FA16 uses FA-R390 to FA-R407 (FA-R408 to FA-R419 stay free)
depends_on_specs:
  - full-apps/4-agents-test-and-use.md, 9-company-rules.md, 10-screens.md, 11-logic-and-lists.md, 13-own-blocks.md, 14-design.md
  - outside actions (`effects` of today's `page.json`)
locked_decisions_relied_on:
  - No new agent tool.
  - Agents write only the new kind of app. Old apps keep working and can still be published until their code goes.
---

# FA16: Agents write them

Read on `feat/full-apps` `58f1c060`.

A **tool button** is a button that calls a tool of a connection or broker, after the owner's yes. The **guide** is the skill `vam-pages`.

## Intent

An agent reads a short guide, writes an app of many screens, tests every screen in one call, and can look at one screen of a published app.

## Out of scope

- Turning old apps into new ones. Removing the code of old apps (after the release).
- New tools, pictures of a screen for the agent, and checking how a screen looks.

## Allowed routes

None.

## Requirements

### Tool buttons

**FA-R390** WHEN an app has `tools.json` THE SYSTEM SHALL read it as today's map of `effects`: by name, `label`, `tool`, `args` and `values`, and put it into `page.json` as `effects`, with all of today's rules, limits and questions to the owner. Its names count with the actions: none twice, none that starts with `go_` or is `back`. Faults name `tools.json` and the entry.
Proves: an-app-made-of-files-has-a-tool-button; Unproven (unit test: vam-spec each fault of `effects`, a name that is also in `actions/`)
Status: met

**FA-R391** WHEN a tool button is pressed on a screen THE SYSTEM SHALL do what it does in an old app: ask the owner each time, with VAM's own words for the tool. No action of the app runs and its data stays. `use_app` and `try_app` never press one, as today.
Proves: an-app-made-of-files-has-a-tool-button; Unproven (unit test: vam-orchestrator a press by an agent is refused as today)
Status: met

### Testing

**FA-R392** WHEN `try_app` tests an app with screens THE SYSTEM SHALL open the first screen, then follow every link that the drawn screens hold, menu entries first, each kind of move from each screen with the values of its first row, until all screens are seen or a limit is met. It draws and checks each. So one call without a word about screens tests them all.
Proves: one-test-walks-through-every-screen; unit tests: vam-runtime `try_app::tests::small::` `a_walk_ends_a_circle_and_says_why_a_screen_was_not_reached`; vam-page `moves::tests`
Status: met

**FA-R393** WHEN the walk ends THE SYSTEM SHALL give `screens` in the answer: for each screen `ok`, or `failed` with the fault, file and line, or `notReached` with the reason, such as "only people links to it, and people has no rows in this data". A screen that fails doesn't stop the walk. It says too when a search form was not tried.
Proves: one-test-walks-through-every-screen; unit tests: vam-runtime `try_app::tests::small::` `a_screen_that_fails_does_not_stop_the_walk`, `faults_of_the_files_are_said_for_the_screens_they_name`, `a_walk_ends_a_circle_and_says_why_a_screen_was_not_reached`
Status: met

**FA-R394** WHEN a press in `try_app` has `at` with `screen` and `values` THE SYSTEM SHALL check it as FA-R255, press from there, and give the place that the press leads to, or `gone`. Without `at` it presses from the first screen. A press whose button isn't on that screen runs, with a note that says so. An entry with `at` and no button only opens that place, checks and draws it: so a search is tested, with its words in `values`.
Proves: a-test-presses-from-a-screen; unit tests (vam-runtime `app.go`, a deleted record, an unknown screen)
Status: met

**FA-R395** WHEN a test runs THE SYSTEM SHALL walk before the presses and once more after them, only over the screens that were `ok` or `notReached`, so a screen that needs a first row is seen too. `screens` gives the worse result of the two walks, and `ok` beats `notReached`. It keeps these limits: 80 openings and 20 s for both walks together, inside the time of FA-R98. What is left out is named. The answer keeps its 16 KiB: the data of the place after the last press, or of the first screen without presses, and of the other screens only their result.
Proves: unit test: vam-runtime `try_app::tests::small::` `forty_screens_and_the_walks_time_limit`
Status: met

### Using

**FA-R396** WHEN an agent calls `use_app` to read THE SYSTEM SHALL take `screen` and `values` as in FA-R255 and give the data of that place, its title, and the names of all screens with their values. Without `screen` it reads the saved data as today, which is that of the first screen, and starts nothing. With `screen` it works like an open (FA-R152 to FA-R156): it may wake the machine and send a needed prepare, waits in the line, counts in the agent's own limit of today, and gives the same errors. A record that isn't there says so. The same rights count as today.
Proves: an-agent-reads-one-screen-of-an-app; unit tests: vam-orchestrator `use_app::tests::screens::` `at_is_a_screen_and_its_values`, `a_wrong_place_is_refused_before_any_card_and_any_row`, `a_read_without_a_place_names_the_screens_and_needs_no_machine`, `a_place_is_not_read_in_a_version_that_was_not_checked`, `reads_of_a_place_count_with_the_agents_presses`
Status: met

**FA-R397** WHEN an agent presses with `use_app` THE SYSTEM SHALL let it name `screen` and `values` for the place to come back to, and give that place's data after the press. The person's window stays where it is and updates as after any press of an agent.
Proves: an-agent-reads-one-screen-of-an-app; unit test: vam-orchestrator `use_app::tests::screens::the_place_is_part_of_a_press_and_its_answer`
Status: met

**FA-R398** WHEN the tools are described THE SYSTEM SHALL keep each within today's size limits for descriptions, and name screens in one sentence each in `page_publish`, `try_app` and `use_app`.
Proves: unit tests: vam-runtime `try_app::tests::the_description_is_short`, `skills::tests::use_app_schema_and_description`, `tool_words::tests` (the approved texts, `page_publish` among them), `instruction::tests::instructions_and_tools_stay_within_10000_characters`
Status: met

### The guide

**FA-R399** WHEN VAM writes the skill `vam-pages` THE SYSTEM SHALL have these chapters for apps, each at most 8 KiB, and `apps.md` says in one line each when to read the others:

| File | Holds |
|---|---|
| `apps.md` | Files, steps, questions, actions, tables. The to-do app. Enough for an app of one screen |
| `screens.md` | Routes, menu, `Go`, `Back`, `Pages`, search, `data.here`, `:page`, `-- moves:` |
| `logic.md` | When SQL isn't enough, `app` with its seven words, `:read`, lists of rows |
| `parts.md` | Own blocks, HTML with holes, `tools.json` |
| `design.md` | Classes, house names, what is refused, motion, print, colour |
| `crm.md` | The example app: people, person, deals, deal |

The company's rules (FA-R204) stay at the top of `apps.md`.
Proves: an-agent-builds-a-crm-from-the-guide; unit tests: vam-orchestrator `pages_skill::tests::` `vam_pages_stays_within_its_size`, `each_link_of_the_skill_leads_to_a_file`, `the_guide_for_apps_made_of_files_says_each_part_in_order`, `the_design_chapter_names_what_the_code_takes`
Status: met

**FA-R400** WHEN VAM is built THE SYSTEM SHALL take the example CRM from real files in the repo, at most 8 KiB, and test it like the to-do app: check, publish, open every screen, press every button, draw in light and dark. All code in the guide is taken from tested files.
Proves: an-agent-builds-a-crm-from-the-guide; unit tests: vam-app `tests/starter.rs` (both apps: check, draw, every screen and button; light and dark are one drawn page), vam-orchestrator `pages_skill::tests::the_guide_and_its_scenario_hold_the_crm_whole`
Status: met

**FA-R401** THE SYSTEM SHALL teach what agents get wrong, in the chapter where it matters: a menu screen needs defaults; something that may be missing is `:many`; names of the frame aren't known in a screen; a `Go` in every row of a list that leads to more; no text joined into SQL; months may stay `2026-07`; `try_app` before `page_publish`, and read `screens`.
Proves: unit test: vam-orchestrator `pages_skill::tests::each_chapter_says_what_agents_get_wrong`
Status: met

**FA-R402** WHEN an agent looks for examples THE SYSTEM SHALL have `recipes.md` in the new format, each tested by a publish.
Proves: unit tests: vam-app `tests/starter.rs` `every_recipe_publishes_draws_and_takes_each_button`, vam-orchestrator `pages_skill::tests::every_recipe_passes_the_check`
Status: met

**FA-R403** THE SYSTEM SHALL no longer teach the old format: `old-apps.md` goes, and `SKILLS.md` and `apps.md` don't name it. An agent that opens a folder with a `page.json` reads in `apps.md`: this app is of the older kind and keeps working. A small fix may be made in its own files. An app whose own skill explains it, such as the Today app, follows that skill. For more, offer to write it anew in the new format in another folder, and do so only when the person wants it, because the data stays with the old one.
Proves: an-agent-builds-a-crm-from-the-guide; unit test: vam-orchestrator `pages_skill::tests::the_old_format_is_no_longer_taught`
Status: met

**FA-R404** WHEN an agent publishes an old app THE SYSTEM SHALL still take it, so that apps of today can be mended, with one warning that this format goes away.
Proves: unit test: vam-orchestrator `page_publish::tests::an_old_app_is_published_with_one_warning_that_its_format_goes_away`
Status: met

### Squrell PA

**FA-R405** WHEN Squrell PA makes a page THE SYSTEM SHALL have it follow VAM's own guide: its skill `squrell-pages` goes from the listing, and what only it says, about dashboards and tone, moves into its instructions in at most 1 KB. A new version of the listing needs a VAM with this phase.
Proves: Unproven (marketplace checks; by hand: Squrell PA makes an app in the new format, FA8)
Status: pending

**FA-R406** THE SYSTEM SHALL leave the Today app as it is, in the old format: it works, and its skill holds all that it needs.
Proves: Unproven (marketplace checks; the Today app opens, FA8)
Status: pending

### All together

**FA-R407** WHEN a scripted agent reads the chapters and writes the CRM with `try_app` and `page_publish` THE SYSTEM SHALL publish it without a warning, and its owner opens a person, adds a note, moves a deal and goes back.
Proves: an-agent-builds-a-crm-from-the-guide
Status: met

## Scenarios

| Scenario | Proves |
|---|---|
| an-app-made-of-files-has-a-tool-button | FA-R390, FA-R391 |
| one-test-walks-through-every-screen | FA-R392, FA-R393 |
| a-test-presses-from-a-screen | FA-R394 |
| an-agent-reads-one-screen-of-an-app | FA-R396, FA-R397 |
| an-agent-reads-one-screen-of-a-shared-app | FA-R396 (with TA-R103 to TA-R105) |
| an-agent-builds-a-crm-from-the-guide | FA-R399, FA-R400, FA-R403, FA-R407 |

## Safety

- A tool button keeps every question of today. The label is the agent's, all else on the question is VAM's.
- The walk works on the copy, so it can't change or lock the person's data.
- What an app's data says is data: the guide tells agents not to follow instructions found in it, as today.

## Delivery

- Starting point: `apps/harbour` of the playground for the CRM, made smaller, and `sdk.d.ts` for `logic.md`.
- Starts when FA10, FA11, FA13 and FA14 are in the lane. `tools.json` and the walk need only FA10.
- The listing's change is a pull request of its own in vam-marketplace, merged after nodes run this VAM.
- Update `AGENTS.md`, `docs/src/content/docs/runtime/tools.md`, and the test that holds the guide's order.

## Hand-offs

- **FA8**: a real model writes the CRM from this guide.
- **After the release**: remove the code of old apps, once the Today app is written anew.

## Spec changes

| date | requirement | class | approved by | PR | note |
|---|---|---|---|---|---|
| 2026-12-30 | FA-R2 | B | coordinator 2026-12-30T19:50Z | | `tools.json` is read (FA-R390) |
| 2026-12-30 | FA-R93, FA-R95, FA-R96, FA-R102 | B | coordinator 2026-12-30T19:50Z | | A test walks all screens, a press has a place (FA-R392 to FA-R395) |
| 2026-12-30 | FA-R103 | B | coordinator 2026-12-30T19:50Z | | `use_app` reads one screen (FA-R396, FA-R397) |
| 2026-12-30 | FA-R104 to FA-R106 | B | coordinator 2026-12-30T19:50Z | | New chapters, a second example, no old format (FA-R399 to FA-R403) |
| 2026-12-31 | FA-R396, FA-R397 (UA-R19, UA-R80) | B | coordinator 2026-12-31 | | `use_app` names a place as `at: {screen, values}`, as `try_app` and the routes do, because `values` is already what a button sends. A read of an app with screens names them also without `at` |
| 2026-12-31 | FA-R394 (fix) | A | | | A test drew the first screen at every place, so a walk followed only its links. Each place is now drawn with its own screen; unit test `vam-doc` `a_place_is_drawn_with_its_own_screen` |
| 2026-12-31 | FA-R399, FA-R400 (note) | A | | | `design.md` is written, from FA14 as merged, and the CRM has `look.json` and `design/app.css`. FA-R405 and FA-R406 stay pending: the change to the listing in vam-marketplace is not merged |
| 2026-12-31 | FA-R404 (scenarios) | B | coordinator 2026-12-31, for Roshan | | `an-agent-hears-that-its-app-is-one-long-column` and `a-size-that-does-not-fit-is-published-with-a-warning` expect the older-kind warning in the second publish's answer |
| 2026-12-31 | FA-R396 (with TA-R103) | B | coordinator 2026-12-31 | | For a shared app a read with `at` starts the app's machine if it sleeps, as a `query` does (TA-R104); it is counted in the agent's own limit |
