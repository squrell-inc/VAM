---
feature: full-apps
code: FA
lane: feat/full-apps
phase: FA14 (size M)
title: An app's own design, inside the house rules
status: approved
approved_by: "the coordinator, who chose the recommended answers for Roshan under his message of 2026-12-30 19:08Z"
approved_at: 2026-12-30T19:47Z
spec_page: https://claude.ai/artifact/NvW4VHEvJFSyofhMnRNn7j
design: "design/full-apps-many-screens.md (approved 2026-12-30), sections 2, 4 and 5; design/app-look-themes.md (approved by Roshan 2026-12-27), sections 5 and 7, phase AL8"
tracker: .cursor/workstreams/full-apps.md
repos: [VAM]
new_routes: []
changed_routes:
  - "GET and PUT /v1/node/theme: the field `appAccents`, as approved in design/app-look-themes.md"
changed_internal_messages: []
new_dependencies: []
changed_requirements: [FA-R2, AL-R101, AL-R104, CO-R205]
id_range: FA14 uses FA-R330 to FA-R349 (FA-R350 to FA-R359 stay free)
depends_on_specs:
  - full-apps/10-screens.md, 12-charts.md, 13-own-blocks.md, 15-new-screen.md (FA-R386), Squrell-App full-apps/15-screens.md (FA-R379 to R381)
  - app-look/6-light-and-dark.md, 7-company-look.md; chat-order (CO-R205 to CO-R210)
locked_decisions_relied_on:
  - The company's colours and letters win. Apps differ in layout, shape and motion.
  - Every page can be read in light, dark, high contrast and the company look.
  - VAM checks all CSS of agents with one checker.
---

# FA14: Design

Read on `feat/full-apps` `58f1c060`.

**House names** are the CSS values `--h-…` that VAM gives. The **design** of an app is `design/app.css` with the files it brings in,
`design/print.css` and `look.json`.

## Intent

An app can look like itself: own layout, shapes and motion, in its own colour. It still fits the company, light and dark, and can be read.

## Out of scope

- Pictures, own fonts, own colours outside the house names. Own style in old apps, cards and documents.
- Colours of a person (`ownThemes`, phase AL9 of the looks).
- Working out the shades of the app's colour in the frame, and the admin's screen for it (FA15).

## Allowed routes

None new. `openapi.yaml` gets `appAccents` in the company theme.

## Requirements

### What can be styled

**FA-R330** WHEN an app has `design/app.css` THE SYSTEM SHALL make these names classes that it can use:

| In the files | In CSS |
|---|---|
| A statement, `people_table = Table(...)`, in the frame or a screen | `.people_table` |
| A column, `Col("Last talk", …)` | `.last-talk`, on its cells |
| An own block, `PersonCard` | `.PersonCard` |
| A piece of VAM | `.Table`, and its named parts such as `.Stat-value` |
| The open screen | `.at-people` on the page |
| `class: "hot stage-{item.stage}"` on any piece or use | `.hot`, `.stage-lead` |
| `class="…"` in an HTML part | As written |

A value in `class:` is made small, with `-` for all but letters and digits. The list of pieces with their parts is one file in `spec/page/blocks/`, and names in it are kept from then on.
Proves: an-app-wears-its-own-design; unit tests: vam-spec `every_name_stands_on_its_piece`, `the_open_screen_is_a_class_of_the_page`, `what_is_known_is_exact_names_and_fixed_starts`
Status: met

**FA-R331** WHEN a page is drawn THE SYSTEM SHALL write only those classes that the app's CSS uses. An app without `design/` is drawn byte for byte as before.
Proves: unit tests: vam-spec `a_page_gets_only_the_classes_that_the_css_uses`, golden pages
Status: met

**FA-R332** WHEN a class in the CSS is none of these THE SYSTEM SHALL refuse the app with file, line and a near name. A class with a value in it is known by its fixed start of at least two letters. `class:`, also in an HTML part, can't start with a capital or `vam-`, nor with `fx-` or `at-` unless VAM gives that name (FA-R330, FA-R341).
Proves: a-mistake-in-the-design-names-file-line-and-fix; unit tests: vam-spec `a_class_that_could_be_a_name_of_vam_is_refused`, `class_is_for_apps_made_of_files_only`, `a_design_gives_its_faults_by_file_and_line_with_a_near_name`
Status: met

### The files

**FA-R333** WHEN an app is read THE SYSTEM SHALL accept `design/<name>.css` and take `design/app.css` as the start. `@import "cards.css";` at its top brings in files of `design/`, each once. They hold at most 64 KB together. A file that nothing brings in warns.
Proves: an-app-wears-its-own-design; unit tests: vam-spec `an_import_of_no_file_of_design_is_a_fault`, `a_design_starts_with_app_css_and_is_at_most_64_kb`, `a_file_that_nothing_brings_in_is_warned_about`
Status: met

**FA-R334** WHEN the CSS is read THE SYSTEM SHALL let every rule start from a known class, `:opening` or, for own values, `:root`, and allow behind it tags, `:hover`, `:focus-visible`, `:active`, `:first-child` and its family, `:has`, `:is`, `:not`, `::before`, `::after`, `[open]` and `[aria-current]`. The classes sit on pieces inside the page only. The "Are you sure?" box, VAM's messages and marks are no part of any piece's names, and rules are written so that they don't match inside them. VAM's own style for the box starts from fixed values and takes nothing over from the page around it: no colour, visibility, spacing, size or motion. The page script draws the box outside the page's `<main>`, tied to the form that asks, so no rule selects it or what it holds and nothing of the page is inherited. A form that asks names its action in `data-vam-asks`, so a page script from before this sends nothing for it. `*`, ids, other attributes and names with `vam-` are refused. `@media` for width, contrast and motion, `@container`, `@supports` and `@keyframes` are allowed.
Proves: a-design-can-not-touch-the-question-that-asks-first; unit tests: vam-page `a_rule_starts_at_a_class_of_the_app`, `a_rule_can_not_start_or_name_a_name_of_vam`, `every_subject_has_the_guard`, `what_takes_a_box_leaves_alone_what_holds_an_open_question`, `only_what_takes_a_box_is_written_apart`, `a_motion_that_takes_a_box_is_named_apart`, `the_gate_wants_what_takes_a_box_written_apart`, `a_transition_names_properties_and_nothing_else`, `the_gate_lets_no_display_wait`, `display_in_the_style_of_a_part_is_a_plain_word`, vam-spec `the_question_has_its_fixed_look_with_every_design_and_without_none`, `golden_apps_with_a_design_around_their_questions`, `a_question_and_its_button_have_words_that_can_be_seen`; browser tests: Squrell App `e2e/page-question-drawn.spec.ts` "The question of a drawn page (FA-R334)" (long labels and words, a field that must be filled in, the app's box, its buttons, its forms, `:has` and rules for what stands beside it, against the box, in light and dark)
Status: met

### The house rules

**FA-R335** THE SYSTEM SHALL refuse these, each with what to write instead:

| Refused | Instead |
|---|---|
| Any colour but the house names, `transparent`, `currentColor`, and `color-mix()` and gradients of them | `var(--h-main)` … |
| `font-family`, `@font-face`, `font-size` outside `--h-t1` to `--h-t6` | The house sizes |
| `border-radius` outside `--h-r1` to `--h-r3`, 0 and 50% | The house corners |
| `url()`, `image-set()`, pictures, `@import` elsewhere, `@layer`, `@namespace`, `@page` | A piece of VAM |
| `!important` | A closer selector |
| `filter`, `backdrop-filter`, `mix-blend-mode`, `mask`, and `opacity` under 0.4 except in the steps of a motion that ends visible | A lighter house colour |
| `position: absolute` on anything that can be pressed | `grid` or `flex` |
| `position: fixed` and `sticky` | The page keeps its own scroll |
| `infinite`, more than 3 repeats, motion that with its delay takes over 2 s | Motion that ends |
| `content` with more than 40 characters, `pointer-events`, `user-select`, `cursor` other than `pointer` and `default` | Text belongs in blocks |
| Setting a name with `--h-`, `--b-` or `--vam-`, or reading one with `--b-` or `--vam-` | Own names `--…`, and house names |

Own names are followed to what they hold, so `--mine: red` is caught where it is set. The short forms (`font`, `background`, `border`, `animation`) are held to the same rules.
Proves: a-design-keeps-the-house-rules; unit tests: vam-page `design::tests`, each row in each way of writing it
Status: met

**FA-R336** WHEN VAM checks the CSS THE SYSTEM SHALL read it with the checker that all page CSS goes through, and add the rules above on what was read, never on the text. What the checker can't read is refused, not passed on. The result is written new from what was read.
Proves: a-design-keeps-the-house-rules; unit tests: vam-spec `a_stored_design_that_no_longer_passes_is_left_out`, vam-page `the_tricks_against_the_page_check_are_refused`, `the_second_gate_alone_refuses`
Status: met

**FA-R337** THE SYSTEM SHALL give these house names, worked out from the names that the looks already set (`--b-…`, `--vam-…`), so they follow light, dark, high contrast, compact, the company and the app's colour:

| Name | For |
|---|---|
| `--h-main`, `--h-on-main`, `--h-deep`, `--h-soft` | The app's colour, text on it, its strong and its light shade |
| `--h-ground`, `--h-paper`, `--h-ink`, `--h-quiet`, `--h-line` | Page, boxes, text, quiet text, lines |
| `--h-good`, `--h-warn`, `--h-bad` | The state colours |
| `--h-t1` to `--h-t6` | Letter sizes from a large title to small print |
| `--h-r1` to `--h-r3` | Corners: small, large, round |
| `--h-fast`, `--h-slow`, `--h-ease` | Pace of motion |

They are sent only with a page whose app uses them.
Proves: a-design-follows-light-dark-and-the-company; unit tests: vam-spec `house_css_gives_the_house_names_under_the_looks_selectors`, `a_part_that_reads_a_house_name_gets_them`, `a_design_that_reads_a_house_name_gets_them`; Unproven (browser test: each name in the four sets of looks)
Status: pending

**FA-R338** THE SYSTEM SHALL make sure that `ink`, `quiet` and `deep` can be read on `ground`, `paper` and `soft`, and `on-main` on `main`, in every look (AL-R202). A rule that sets letters and ground to another pair is published with a warning that names it.
Proves: a-design-follows-light-dark-and-the-company; unit tests: vam-spec `every_good_pair_can_be_read_in_vams_own_look`, vam-page `a_pair_that_may_be_hard_to_read_warns`; Unproven (unit test: a pair over an own name; browser test: each pair in every look)
Status: pending

**FA-R339** WHEN HTML parts have `style`, `fill` or `stroke` THE SYSTEM SHALL allow house names there, and in the other colour attributes of FA-R319, and hold `style` to all rules of FA-R335 and to the list of properties of FA-R319.
Proves: unit tests: vam-page `a_part_takes_house_colours_and_no_other`
Status: pending

### Motion

**FA-R340** WHEN CSS says `:opening .hero { … }` THE SYSTEM SHALL let it play only while a screen opens (FA-R386), so never on an update or after a press on the same screen. `animation` outside `:opening`, `:hover`, `:focus-visible` and `:active` is refused; `transition` is allowed.
Proves: unit tests: vam-page `motion_plays_only_at_an_opening_or_under_the_hand`, `an_opening_is_the_mark_of_the_page`; Unproven (browser test: open, press, update)
Status: pending

**FA-R341** THE SYSTEM SHALL give three ready effects for `class:`, also without a `design/`: `fx-rise` and `fx-draw` when a screen opens, `fx-lift` under the mouse. They are sent only when used.
Proves: unit tests: vam-spec `an_app_with_one_effect_and_no_design`; Unproven (browser test: open, hover, less motion)
Status: pending

**FA-R342** WHEN a person's device asks for less motion, or the company's `motion` is `none`, THE SYSTEM SHALL play none of an app's motion, and with `calm` only changes of colour and see-through. No rule of an app can win over this.
Proves: Unproven (browser test: both settings, with a rule that is very specific)
Status: pending

### Drawing

**FA-R343** WHEN a page of such an app is drawn THE SYSTEM SHALL send the app's CSS after VAM's own, all of it with every screen of a version, so that Squrell App can swap screens in place, at most 64 KB, beside the 32 KB of VAM's pieces.
Proves: an-app-wears-its-own-design; Unproven (unit test: vam-spec the bytes of an app and of its widget)
Status: pending

**FA-R344** THE SYSTEM SHALL keep an app's design inside the app: in Squrell App's frame, in widgets and on share pages it can't cover or move anything outside its own box.
Proves: browser tests: Squrell App `e2e/page-question-drawn.spec.ts` "A design stays in the app's own box (FA-R344)" (negative margins, `transform` and `absolute` on a `::before`, on a shared page, in the app's view and in a widget); vam-spec `golden_apps_with_a_design_around_their_questions`
Status: met

**FA-R345** WHEN an app has `design/print.css` THE SYSTEM SHALL use it as `printCss` is used today (CO-R205 to CO-R210), with its 32 KB, the names of FA-R330 and the house rules, but with `@page` allowed. `@media print` in `app.css` is refused and points there.
Proves: unit tests: vam-spec `a_design_is_pinned_with_its_print_style_and_its_faults_name_the_file`, `the_print_css_of_the_design_is_the_print_style`, vam-page `paper_has_its_own_file`; Unproven (unit test: vam-spec an app without screens)
Status: pending

### The app's colour

**FA-R346** WHEN an app has `look.json` THE SYSTEM SHALL accept `{"colour": "<name>"}` with one of the eight names in `spec/page/accents.json` (FA-R380), which it reads from that one file, and pin it in `page.json` as `accent`. Another name or key is a fault with a near name. Old apps may write `"accent"` in `page.json` themselves, as the looks' design says.
Proves: an-app-has-its-own-colour-until-an-admin-says-no; unit tests: vam-spec `look_json_names_one_colour`, `a_wrong_look_json_is_one_fault`
Status: met

**FA-R347** WHEN a page of an app is drawn, for an open, a press, a read, a widget or a share, THE SYSTEM SHALL give `accent` in `clean` if the company allows that name now. So a change of the admin counts at the next drawing, also for apps published before.
Proves: an-app-has-its-own-colour-until-an-admin-says-no; unit test: vam-orchestrator `an_app_carries_its_colour_only_while_the_company_allows_it`; open, press and read share that one drawing
Status: met

**FA-R348** WHEN an admin saves the company theme THE SYSTEM SHALL take `appAccents`, a list of these names, each once. Missing means all eight, empty means none. Another name is refused as other wrong fields are today. Only who may change the theme today may change it.
Proves: an-app-has-its-own-colour-until-an-admin-says-no; unit tests: vam-orchestrator `app_accents_are_saved_answered_and_refused_by_name`, `a_copy_of_the_database_keeps_the_app_accents`
Status: met

### The check

**FA-R349** WHEN an app is published or checked THE SYSTEM SHALL list all faults of the design with the others, at most 20, by file and line of the file that the agent wrote, also for a file that was brought in.
Proves: a-mistake-in-the-design-names-file-line-and-fix; unit test: vam-spec `a_design_is_pinned_with_its_print_style_and_its_faults_name_the_file`
Status: met

## Scenarios

| Scenario | Proves |
|---|---|
| an-app-wears-its-own-design | FA-R330, FA-R333, FA-R343 |
| a-mistake-in-the-design-names-file-line-and-fix | FA-R332, FA-R349 |
| a-design-can-not-touch-the-question-that-asks-first | FA-R334 |
| a-design-keeps-the-house-rules | FA-R335, FA-R336 |
| a-design-follows-light-dark-and-the-company | FA-R337, FA-R338 |
| an-app-has-its-own-colour-until-an-admin-says-no | FA-R346 to FA-R348 |

## Safety

- CSS can lie: hide a question, or make "delete" look like "save". So it can't reach VAM's own question (FA-R334), can't write long texts, and can't lay an invisible button over another one (FA-R335).
- CSS can't load anything (FA-R335), so it can't tell anyone that a page was opened.
- FA-R334 to FA-R336 are security-critical: their wave gets its own review.

## Delivery

- Starting point: the playground's `design.rs`, `house.css` and `rules.mjs` on `claude/project-thread-ofsxjd`. There rules look at the text; here at what lightningcss has read (`vam-page/src/css.rs`).
- Starts after FA12 and FA13 are in the lane.
- `spec/page/accents.json` is made by FA15. Use that file, and don't make another.
- Update `docs/api/openapi.yaml`, `AGENTS.md`, `page_publish`'s text, and `spec/page/blocks/screens.md`.

## Hand-offs

- **FA15**: applies `accent`; the admin's switches.
- **FA16**: the guide's chapter on design, with the house names and the example app.
- **Follow-up**: a person's own theme (AL9).

## Spec changes

| date | requirement | class | approved by | PR | note |
|---|---|---|---|---|---|
| 2026-12-30 | FA-R2 | B | coordinator 2026-12-30T19:47Z | | `design/` and `look.json` are read (FA-R333, FA-R346) |
| 2026-12-30 | AL-R101, AL-R104 | B | coordinator 2026-12-30T19:47Z | | An app's own CSS comes beside VAM's (FA-R343) |
| 2026-12-30 | CO-R205 | B | coordinator 2026-12-30T19:47Z | | `design/print.css` in an app made of files (FA-R345) |
| 2026-12-31 | FA-R343 | B | coordinator 2026-12-31 | | A widget gets the whole CSS; the sentence about the rules of its first screen is removed |
| 2026-12-31 | FA-R335 | B | coordinator 2026-12-31 | | A design has a fixed list of allowed properties; another one is refused with a near name |
| 2026-12-31 | FA-R334 | B | the coordinator for Roshan | | The "Are you sure?" box is drawn by the page script outside the page's `<main>`; a form that asks names its action in `data-vam-asks`. Squrell App is released first: with a page script from before, such a form sends nothing |
