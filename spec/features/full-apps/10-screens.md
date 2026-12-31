---
feature: full-apps
code: FA
lane: feat/full-apps
phase: FA10 (size L)
title: Screens, an app with a menu, moves and questions for one screen
status: verified
approved_by: "the coordinator, who chose the recommended answers for Roshan under his message of 2026-12-30 19:08Z"
approved_at: 2026-12-30T19:20Z
spec_page: https://claude.ai/artifact/1Uafp8zndiRy1JnKj2EKYy
design: "design/full-apps-many-screens.md (approved 2026-12-30), sections 2 to 7"
tracker: .cursor/workstreams/full-apps.md
repos: [VAM]
new_routes: []
changed_routes:
  - "POST /v1/pages/{id}/open (`at` in, `at` out)"
  - "POST /v1/pages/{id}/calls (`at` and `version` in, `at` and `gone` out)"
changed_internal_messages:
  - "vam:app: `at` in look, press, prepare and trial; `at`, `gone`, `pages` and `picture` in the answer; `page_publish` checks every screen"
new_dependencies: []
changed_requirements: [FA-R2, FA-R3, FA-R5, FA-R6, FA-R7, FA-R16, FA-R43, FA-R46, FA-R60, FA-R151, FA-R152, AL-R210]
id_range: FA10 uses FA-R240 to FA-R267 (FA-R268 to FA-R279 stay free); FA-R267 was added after the build
depends_on_specs:
  - full-apps/1-the-core.md, 2-publish-and-press.md, 3-tables-that-change.md, 6-open-and-wake.md
  - app-look/2-look-and-layout.md (AL-R210 to AL-R215)
locked_decisions_relied_on:
  - Squrell App keeps where you are. VAM and the core remember no place.
  - What runs is the published version. The machine sends back only data, and VAM draws the page.
  - Moving never changes anything. No new route.
  - Old apps keep working. An app without screens stays exactly as it is.
---

# FA10: Screens

Read on `feat/full-apps` `b2db45cd`.

A **screen** is a file `screens/<name>.blocks`. Its **route** is the first line: which values it takes. A **place** is a screen with
its values. The **frame** is `app.blocks`, drawn around each screen. The **first screen** is the first entry of the menu. A **move** goes
to another place. **Look**, **prepare**, **trial**, **press** and **picture** are as in FA2 and FA3. An app **with screens** has at least one file in `screens/`.

## Intent

An agent writes an app of many screens. VAM opens one screen at a time, with only the questions of that screen. A press says from which
version and place it comes.

## Out of scope

- Squrell App: trails, Back, scroll, last click wins (FA15). Page script: no change here.
- JavaScript, `app.go`, `:read`, lists as values (FA11). `parts/`, own blocks (FA13). `class:`, `design/`, `look.json` (FA14).
- `try_app` that walks the screens, `use_app` with a screen, the guide, `tools.json` (FA16). Here both tools work on the first screen.
- A pin of any other screen.

## Allowed routes

None new. `openapi.yaml` gets the fields of FA-R256 and FA-R258, and the types made from it.

## Requirements

### The files

**FA-R240** WHEN an app is read THE SYSTEM SHALL accept, beside today's files, `screens/<name>.blocks`, `queries/<name>.sql` and `actions/<name>.sql`, where `<name>` is `[a-z][a-z0-9_]{0,31}`. Questions may stand in `queries.sql`, in `queries/`, or in both, and actions in the same way. At least one file of each kind is there. A name used twice is a fault at the second one that names the first. Every fault names the file and line that the agent wrote.
Proves: an-app-with-many-screens-is-published-and-every-screen-opens; unit tests (vam-spec both places, only folders, no file, a name twice over two files, bad file names)
Status: met

**FA-R241** THE SYSTEM SHALL accept, for every app made of files, with or without screens, at most 64 actions and 100 files not counting `changes/`, in 256 KB together as today, and at most 40 screens. So a version of such an app may hold 100 files where FA-R60 says 40. Each screen with its frame must fit today's limits of an app page. Old apps keep 32 actions and 40 files.
Proves: unit tests (vam-spec each limit and one more, an old app with 33 actions; vam-orchestrator a publish of 60 files)
Status: met

**FA-R242** WHEN a screen file is read THE SYSTEM SHALL take its first statement as the route: `route <name>(<values>) "<title>"`. The name equals the file's name. Values are written as in an action (`q: text = ""`), with the same types and at most 16. The title is optional; without it the name counts, with a capital and spaces. Then come blocks as today, with `screen = …` in place of `root = …`. The names `root`, `screen`, `data`, `item`, `here` and `back` can't be screens. `screen`, `menu`, `back`, `icon`, `quiet`, `when` and `span` can't be values.
Proves: an-app-with-many-screens-is-published-and-every-screen-opens; unit tests (vam-spec no route line, another name, a second route, each reserved name, each type with a default)
Status: met

**FA-R243** WHEN an app has screens THE SYSTEM SHALL draw `app.blocks` around the open one: its `root` is a `Page` that uses the name `screen` exactly once, where the open screen stands. Names in the frame and in each screen are apart, so two files may use the same one. An app without `screens/` may not use `screen` and is read, checked and drawn byte for byte as before.
Proves: a-one-screen-app-is-drawn-as-before; unit tests (vam-spec the golden pages of today, `screen` missing, twice, inside a list row or a pop-up)
Status: met

**FA-R244** WHEN an app has screens THE SYSTEM SHALL ask for one `Nav([names]; icons, counts)` in its frame with 1 to 8 different screens: directly in `Page`, or in a `Row` or `Column` there. `icons` is a map of screen to icon name, `counts` a map of screen to a number from the data. Each screen in the menu has a default for every value. It draws today's menu (AL-R214, AL-R215), at the side or on top by the width of the app. With one entry no menu shows. The open entry has `aria-current="page"`. The form `Nav([Screen(…)])` is a fault in an app made of files, and its fix shows a route. In old apps it stays.
Proves: the-menu-marks-the-entry-you-came-by; unit tests (vam-spec no `Nav`, two, nine entries, an unknown screen or icon, a value without default, the old form)
Status: met

**FA-R245** WHEN a screen can't be reached THE SYSTEM SHALL publish and warn, with its name: no menu entry, and no `Go` or form in any screen or the frame leads to it from the first screen.
Proves: unit tests (vam-spec a lone screen, two screens that only lead to each other)
Status: met

### Moves

**FA-R246** WHEN a screen or the frame has a move THE SYSTEM SHALL draw it with the messages of a press, so the page script stays as it is:

| Written | Drawn as | Name | Values |
|---|---|---|---|
| `Go("Open", person, id: item.id)`, also with `icon` and `quiet`, anywhere a `Button` may stand, row actions too | A button that looks like a link in a table row | `go_person` | The named ones |
| `Form("go_people", […])` | A form | `go_people` | Its fields and its `values` |
| `Pages(data.people)` | "Page 2 of 40", Back and Next, with this screen's own values | `go_people` | All, with another `page` |
| An entry of `Nav` | A button in the menu | `go_people` | Only `menu`, with the screen's own name, so that Squrell App knows it from a `Go` |
| `Back()` | An arrow with "Back", only while `data.here.back` is true | `back` | None |

A move has no `confirm` and no `tone`. It is no action: it is not in `page.json`'s `actions`, not in the page's list of actions, and a press with such a name is 404 `action_not_found`, as for any unknown name.
Proves: moves-carry-the-values-of-their-row; a-move-is-never-a-press; unit tests (vam-spec each piece and its HTML, `Pages` on the first and last page and with one page)
Status: met

**FA-R247** WHEN a move is checked THE SYSTEM SHALL refuse at publish: an unknown screen, a value that the route doesn't have, a missing value without a default, and a fixed value or a column of a wrong type where the type is known. The fault names what the route takes.
Proves: a-wrong-move-is-refused-with-file-line-and-fix; unit tests (vam-spec each case for `Go`, a form and `Pages`)
Status: met

**FA-R248** WHEN blocks read `data.here` THE SYSTEM SHALL give `screen`, `menu`, `back` and each value of the route by its name, such as `data.here.q`. In the frame only the first three can be read.
Proves: a-search-keeps-its-words-in-the-field; unit tests (vam-spec a value of another route, `data.here.q` in the frame)
Status: met

### Questions for one screen

**FA-R249** WHEN a place is worked out THE SYSTEM SHALL run only the questions that its screen and the frame name with `data.<question>`, each once, all on the same state of the data, with today's limits of rows, time and size for them together. The shared reader finds them in the text at publish and again in the core, by the same code. A question that no screen uses still gets checked, and warns.
Proves: a-screen-asks-only-its-own-questions; unit tests (vam-spec and vam-app questions in the frame, in a condition, in a string with `{}`)
Status: met

**FA-R250** WHEN a question uses `:value` THE SYSTEM SHALL bind the route's value of that name with the route's type. Every screen that uses the question has the value, always with the same type, else it is a fault that names question and screen. A question of the frame uses none. A question without screens keeps the fault of today. Values are always bound and never put into the SQL text.
Proves: a-search-finds-only-what-you-typed; unit tests (vam-app each type, null never, quotes and `%` in the text; vam-spec the faults)
Status: met

**FA-R251** WHEN a question's header says `-- name: people :page 25`, with `:page N` in place of `:many` or `:one` and N from 1 to 200, THE SYSTEM SHALL give N rows of it as a list, and `page`, `last` and `total`. The screen has a value `page: integer = 1` and uses one such question at most. A page below 1 is the first and one after the last is the last, and the place that comes back says which. With no rows it is page 1 of 1. The question's own order counts; one without `order by` warns. "There are more rows" doesn't show for it.
Proves: a-long-list-comes-page-by-page; unit tests (vam-app 0, N, N+1 rows, page 0, page 999, a question with its own `limit`; vam-spec `:page` without a number, with 0, 201, and beside `:one`)
Status: met

**FA-R252** WHEN a `:one` question that uses a route value without a default finds no row THE SYSTEM SHALL take the record as gone (FA-R257, FA-R259). A question that may find nothing is written as `:many`.
Proves: a-deleted-record-says-that-it-is-gone; unit tests (vam-app with a default, without a value, `count(*)`)
Status: met

**FA-R253** WHEN an app is checked at publish THE SYSTEM SHALL run every question on the empty tables and on `sample.sql`, with the defaults of its screens, or `0`, `0.0`, `""`, today and `false` where there is none, and check every screen with its frame. All faults of all screens come together, at most 20, by file and line. No row for a `:one` is no fault here.
Proves: a-wrong-move-is-refused-with-file-line-and-fix; unit tests (vam-app a question that fails only in the third screen)
Status: met

### The place on the routes

**FA-R254** WHEN `page.json` is made THE SYSTEM SHALL pin the screens in it: `screens` by name with title, values (type and default), whether it is in the menu, and `first`. An app without screens has neither.
Proves: unit tests (vam-spec the made file, and one with an own `screens` by hand is refused as today)
Status: met

**FA-R255** WHEN a request has `at` THE SYSTEM SHALL check it against the pinned routes, before a machine starts:

| Field | Rule |
|---|---|
| `screen` | A screen of the published version. Needed |
| `values` | Checked and converted as the input of an action; missing ones get their default. An unknown one is refused |
| `menu` | A screen in the menu. Missing: `screen` itself if it is in the menu, else none is marked |
| `back` | True or false. Missing: false |

It is at most 16 KB. Anything else, and any `at` for an app without screens, is 400 `input_invalid` with `field`, such as `at.screen` or `at.values.id`.
Proves: an-unknown-place-is-refused-with-its-field; unit tests (vam-orchestrator each row, a text for a whole number, an old app)
Status: met

**FA-R256** WHEN an app with screens is opened THE SYSTEM SHALL take `at` in the body of the route `open`, or the first screen without it, look with that place, draw it, and answer `at` beside `page`: `{screen, title, values, menu, back}`, with every value filled in. With `"stay": true` an `at` is 400; with `false` it is fine. Everything else of an open stays: the line, the machine, 120 a minute, nothing saved, no line on a receipt. A needed prepare (FA-R153) works out the same place.
Proves: an-app-with-many-screens-is-published-and-every-screen-opens; opening-a-place-saves-nothing; unit tests (vam-orchestrator a prepare first, a publish while the open waits)
Status: met

**FA-R257** WHEN the record of an opened place is gone (FA-R252) THE SYSTEM SHALL answer 422 `app_error` with `appCode` `not_there`, the message "This is no longer here.", and no page.
Proves: a-deleted-record-says-that-it-is-gone
Status: met

**FA-R258** WHEN a press has `at` THE SYSTEM SHALL run the action, then work out that place, and answer with `at` as in FA-R256 and the page drawn there. Without `at`, for an app with screens, it is the first screen. `at` is checked before the action. When it does not fit the published version but fits the version that the press names or was sent for, the press runs (FA-R46, FA-R260) and answers with the first screen. So it makes no difference whether the new version came just before the press or while it waited.
Proves: a-press-brings-back-the-screen-it-came-from; unit tests (vam-orchestrator the screen gone, and a new value without default, each for a press that waited and for one sent after the publish)
Status: met

**FA-R259** WHEN the place is gone after a press THE SYSTEM SHALL answer 200 with the message, `gone: true`, and without `at`, `state` and `page`. The press counts and is saved, and the picture is worked out as in FA-R261.
Proves: deleting-the-open-record-says-so-and-keeps-the-message (also that the picture no longer lists the record)
Status: met

**FA-R260** WHEN a press has `version` THE SYSTEM SHALL compare the button in that version with the one that is published now, right before it runs, for old apps and for apps made of files:

| The button | Answer, and nothing runs |
|---|---|
| Did not ask then and asks now | 400 `input_invalid`, the message of FA-R46 |
| Is gone, or was not in that version | 404 `action_not_found` |
| Takes other values that the sent ones don't fit | 400 `input_invalid`, with `field` |
| The version is not one of this page | 400 `input_invalid`, field `version` |
| The version's file can't be read, and the button asks now | As in the first row |

Only 20 versions of a page are kept, so a `version` older than those is not one of this page and gets the 400 of the fourth row. The person opens the app again.

It "asks" as in FA-R46. Otherwise the press runs on the published version. Without `version` a press works as today. The refusal is stored like that of FA-R46.
Proves: an-old-page-can-not-press-a-button-that-now-asks; unit tests (vam-orchestrator each row, for both kinds of app, and a version older than the last change)
Status: met

### The picture

**FA-R261** WHEN a press, a prepare or a trial has worked out a place that isn't the first screen with its defaults, or found it gone, THE SYSTEM SHALL also work out that first screen, on the same data and after the commit, and hand it over as `picture`. The guest writes it as the saved picture and takes it out of its answer to VAM. So the picture, every widget and `GET /v1/pages/{id}` always show the first screen. It has its own 256 KB and is not counted in the 256 KB of FA-R16; the guest reads up to both from the core. If it fails, takes longer than the time that is left, or is over 256 KB, the old picture stays, a line in the log says so, and the press counts.
Proves: the-saved-picture-stays-the-first-screen; unit tests (vam-app a first screen that fails; vam-runtime the picture written and not sent on, both parts at their limit)
Status: met

**FA-R262** WHEN an app with screens is shown in a widget THE SYSTEM SHALL show its first screen without `Nav`, `Back` and pop-ups, as AL-R220 does today, a `Go` as its label in plain text, a move's form and `Pages` not at all. A widget that uses none of the new pieces gets no new style.
Proves: unit tests (vam-spec the widget of an app with screens; the byte sizes of AL-R102 stay)
Status: met

### One look for every screen

**FA-R267** WHEN an app with screens is drawn THE SYSTEM SHALL give every screen of one version the same `css`, `actions`, `assets`, `fonts`, `lang` and `format`: those of all its screens and the frame together, worked out from the published files and never from the data. A widget keeps only what the first screen needs. Reason: Squrell App swaps a screen in place only if these are equal (`LOOK_FIELDS` in its `src/pageframe/PageFrame.tsx`); else the page flashes and loads anew.
Proves: every-screen-of-an-app-has-the-same-look; unit tests (vam-spec screens with different pieces, all together under 32 KB)
Status: met

### Allowed steps

**FA-R263** WHEN `tables.sql` has a line `-- moves: deal.stage Lead > Offer | Lost, Offer > Won | Lost` THE SYSTEM SHALL let a press change that column only by a listed step or leave it as it is. A value with spaces stands in quotes. Any change that isn't listed is refused, also to or from an empty value and from a value that has no step, such as `Won`. A new row may start with any value, so an action that deletes a row and adds it again is not caught. When a change is refused, nothing of the press is saved, and the answer is 422 `app_error`, `appCode` `step_not_allowed`, with the message "stage can't change like this. Allowed: Lead to Offer or Lost, Offer to Won or Lost."
Proves: a-deal-can-not-skip-a-step; unit tests (vam-app an update of many rows with one wrong, `insert … on conflict do update`, null, numbers)
Status: met

**FA-R264** WHEN it does so THE SYSTEM SHALL put the rule on for the press only, on the connection, and store nothing in the app's data. So a changed line needs no change file. Prepares, change files and `sample.sql` are not held to it.
Proves: unit tests (vam-app the file has no trigger after a press; the line changes without a change file)
Status: met

**FA-R265** WHEN an app with such a line is checked THE SYSTEM SHALL refuse an unknown table or column, a second line for one column, a step written twice, and in actions and in the table itself every `replace` on that table (`replace into`, `insert or replace`, `update or replace`, `on conflict replace`), because it goes around the rule.
Proves: unit tests (vam-spec and vam-app each case)
Status: met

### Safety

**FA-R266** WHEN the machine answers with a place THE SYSTEM SHALL use it only if it passes FA-R255 for the version that ran, differs from the place asked for in nothing but `page`, and else treat the answer as damaged. Titles, routes and which menu entries exist come from the published files, never from the machine.
Proves: unit tests (vam-orchestrator an answer with an unknown screen, another record, a title)
Status: met

## Scenarios

| Scenario | Proves |
|---|---|
| an-app-with-many-screens-is-published-and-every-screen-opens | FA-R240, FA-R242, FA-R256 |
| a-one-screen-app-is-drawn-as-before | FA-R243 |
| the-menu-marks-the-entry-you-came-by | FA-R244 |
| moves-carry-the-values-of-their-row | FA-R246 |
| a-move-is-never-a-press | FA-R246 |
| a-wrong-move-is-refused-with-file-line-and-fix | FA-R247, FA-R253 |
| a-search-keeps-its-words-in-the-field | FA-R248 |
| a-screen-asks-only-its-own-questions | FA-R249 |
| a-search-finds-only-what-you-typed | FA-R250 |
| a-long-list-comes-page-by-page | FA-R251 |
| a-deleted-record-says-that-it-is-gone | FA-R252, FA-R257 |
| an-unknown-place-is-refused-with-its-field | FA-R255 |
| opening-a-place-saves-nothing | FA-R256 |
| a-press-brings-back-the-screen-it-came-from | FA-R258 |
| deleting-the-open-record-says-so-and-keeps-the-message | FA-R259 |
| an-old-page-can-not-press-a-button-that-now-asks | FA-R260 |
| the-saved-picture-stays-the-first-screen | FA-R261 |
| a-deal-can-not-skip-a-step | FA-R263 |
| every-screen-of-an-app-has-the-same-look | FA-R267 |

All run as process tests with the real core. On a real machine: FA8.

## Safety

- Route values come from the page and are never trusted: checked in VAM, bound in SQL, escaped in the page.
- The place says nothing about rights. Who may open an app is decided before it is read (FA-R150).
- The release note names: a press with `version` can now be refused, also for old apps.

## Delivery

- The shared reader does the splitting (`vam-spec/src/app_files`), so VAM and the core read a screen the same way.
- Starting point: the playground's `app.rs`, `store.rs` and `apps/harbour` on `claude/project-thread-ofsxjd`. It keeps trails in the core; here they are gone.
- Update `docs/api/openapi.yaml` and its made types, `AGENTS.md`, `page_publish`'s text, and the new `spec/page/blocks/screens.md` with its catalog.
- FA16's guide teaches screens. Until then the guide keeps saying one screen, so no agent on the lane writes half a CRM.

## Hand-offs

- **FA11**: the core's answer may hold another place than asked for once `app.go` exists; FA-R266 then allows any place that passes FA-R255. Files in `logic/` count for the 100.
- **FA13**: questions inside own blocks count for the screen that uses them (FA-R249).
- **FA15**: `at`, `version`, `gone`, `not_there`; names `go_…` and `back` in the action message.
- **FA16**: `try_app` and `use_app` get a place; the warning of FA-R245.
- **feat/team-apps**: people share one answer (TA-R56) only for the same screen with the same values. Add the place to the key, or leave sharing out for apps with screens.

## Spec changes

| date | requirement | class | approved by | PR | note |
|---|---|---|---|---|---|
| 2026-12-30 | FA-R2, FA-R5 | B | coordinator 2026-12-30T19:20Z | | `screens/`, `queries/`, `actions/` are read (FA-R240), with first words of their own |
| 2026-12-30 | FA-R3 | B | coordinator 2026-12-30T19:20Z | | `:page N` in a header (FA-R251); a question may use route values (FA-R250) |
| 2026-12-30 | FA-R6, FA-R7 | B | coordinator 2026-12-30T19:20Z | | `at` in the request; `at`, `gone`, `pages`, `picture` in the answer (FA-R255 to FA-R261) |
| 2026-12-30 | FA-R16 | B | coordinator 2026-12-30T19:20Z | | `picture` has its own 256 KB (FA-R261) |
| 2026-12-30 | FA-R43 | B | coordinator 2026-12-30T19:20Z | | After a press only the questions of the place run (FA-R249, FA-R258) |
| 2026-12-30 | FA-R46 | B | coordinator 2026-12-30T19:20Z | | Also for a press that names an older version, and for old apps (FA-R260) |
| 2026-12-30 | FA-R60 | B | coordinator 2026-12-30T19:20Z | | 100 files in a version of an app made of files (FA-R241) |
| 2026-12-30 | FA-R151, FA-R152 | B | coordinator 2026-12-30T19:20Z | | The body may have `at`; the look is for one place (FA-R256) |
| 2026-12-30 | AL-R210 | B | coordinator 2026-12-30T19:20Z | | In apps made of files `Nav` names routes, with 1 to 8 entries (FA-R244) |
| 2026-12-30 | FA-R246 | A | told to the coordinator 2026-12-30 | | Clarifies how a menu entry differs from a `Go`: the value `menu`, a name that FA-R242 already keeps free (needed by FA15) |
| 2026-12-31 | FA-R267 (new) | B | Roshan 2026-12-31T03:06Z, on a decision card | | Every screen of a version has the same look, so a move doesn't flash. Its own small pull request |
| 2026-12-31 | FA-R260 | B | the coordinator for Roshan | | For old apps, a button that got a `confirm` since the named version also "asks now", whatever its `askFirst` mark says |
