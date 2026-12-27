---
feature: chat-order
code: CO
lane: fix/chat-order
phase: CO3
title: Printing apps
status: shipped
shipped: 2026-12-26   # with v0.1.0-rc.10
approved_by: Roshan, 2026-12-24 03:49Z in the project thread, with the recommended answers
design: Squrell-App design/app-pages-and-files.md on fix/chat-order (approved by Roshan 2026-12-24 03:37Z, commit e08a74e), sections 5 and 9 phase 2
repos:
  - VAM   # all of it; CO1 and CO2 are in Squrell-App spec/features/chat-order/
new_routes: []
changed_routes: []
new_fields:
  - "`printCss` in an app's `page.json` (optional; approved by Roshan 2026-12-24 03:37Z, design question 1)"
id_range: CO3 uses CO-R201 to CO-R299
depends_on_specs:
  - page-apps/1-page-apps.md (AP-R1, AP-R2, AP-R6, AP-R35)
  - page-protocol/2-page-protocol.md (the page cleaner, PP-R40 print)
locked_decisions_relied_on:
  - A page is cleaned HTML and CSS in a locked frame; print CSS goes through the same cleaner.
  - Files an app uses are pinned in its version (AP-R6).
---

# CO3: Printing apps

Notes: line numbers are VAM 51058d0. Manifest: `crates/vam-orchestrator/src/app_manifest.rs` (`validate`,
`path_field`). Publish check: `page_publish.rs` `check_app` (it does not draw the page). Drawing:
`page_publish.rs:1800` `read_app_rendered`, then `crates/vam-spec/src/blocks/render.rs:155`. Host CSS:
`spec/page/blocks/blocks.css`. CSS from an `Html` block applies only inside that block
(`scope_css`, `render.rs:1747`), which is why an app cannot set a print layout today. The app's Print
button already prints the open page with its CSS, so Squrell-App needs no change.

## Intent

Every app prints without its buttons and tab bar. An app can also carry its own print style, so a person
can ask an agent for the paper layout they want.

## Out of scope

- A Print button inside an app.
- The Mac app printing the open tab: it prints a fresh copy, which starts on the first tab. Paper size
  from `@page` is not tried on the Mac app or Safari, so it is promised for Chrome, Edge and the Windows app
  only.
- Print styles for documents, decks and cards of their own: documents and decks already carry their own
  page CSS.
- Changing how an app looks on screen with this file.

## Allowed routes

None new. The print CSS is part of the existing `clean.css` in `GET /v1/pages/{id}` and
`POST /v1/pages/{id}/calls`.

## Requirements

### Default for every app

**CO-R201** WHEN a Blocks page is printed THE SYSTEM SHALL leave out its buttons, tab bars, table search
boxes (question 1) and each table's actions column. (A table takes buttons nowhere else.)
Scenario: unit `the host css hides controls on paper`; browser check in the build (see Proof).
Status: met

**CO-R202** WHEN an app with tabs is printed, except in the Mac app, THE SYSTEM SHALL print the open tab only, unless the app's own
print style shows more.
Scenario: browser check in the build (see Proof). Status: met

**CO-R203** WHEN a page is shown on screen THE SYSTEM SHALL look the same as before this change.
Scenario: unit `print rules sit only inside @media print`. Status: met

**CO-R204** WHEN an app published before this change is opened after the node update THE SYSTEM SHALL give it
the default without publishing it again.
Scenario: `an-app-prints-with-its-own-style` (its app without `printCss`, opened from its pinned files).
Status: met

### An app's own print style

**CO-R205** WHEN `page.json` has `printCss` THE SYSTEM SHALL accept it only as a relative path to a `.css`
file inside the app folder and outside the data folder, and otherwise answer `manifest_invalid` at
`/printCss` and store nothing.
Scenario: `a-bad-print-style-is-not-published`; unit `printCss path rules`. Status: met

**CO-R206** WHEN an app with `printCss` is published THE SYSTEM SHALL check the file with the page cleaner's
CSS rules: a missing file SHALL answer `manifest_invalid` at `/printCss`, and a file that breaks a rule, is
not UTF-8, has unbalanced braces, holds `</style` anywhere or is over 32 KiB SHALL answer `page_refused` with the file name, the
reason and the line where there is one, and store nothing.
Scenario: `a-bad-print-style-is-not-published`; unit `print css checks`. Status: met

**CO-R207** WHEN an app with `printCss` is drawn THE SYSTEM SHALL add the pinned file after all other page
CSS, applied to the whole page and only on paper, whatever the file contains; it SHALL never add
markup or actions to the page. `@page` rules (paper size and margins) and page breaks SHALL be kept.
Scenario: `an-app-prints-with-its-own-style`; units `print css cannot reach the screen` and
`print css cannot add markup`. Status: met

**CO-R208** WHEN an app's print style sets a part that the default hides THE SYSTEM SHALL let the app's
style win, so it can show the tab bar, or every tab one after another.
Scenario: unit `the app print style comes after the default`; browser check in the build (see Proof).
Status: met

**CO-R209** WHEN `printCss` names images or fonts THE SYSTEM SHALL hold them to the same rules as other page
CSS: pinned files of the app folder only, and no outside address.
Scenario: unit `print css follows the asset rules`. Status: met

**CO-R210** WHEN a drawn page is refused only because of its print style (for example, together with the
data it is over a size limit) THE SYSTEM SHALL open the page with the default print style and log a warning.
Scenario: unit `a print style never stops a page from opening`. Status: met

**CO-R211** WHEN `page.json` has no `printCss` THE SYSTEM SHALL publish and draw the app as before, with the
default of CO-R201.
Scenario: `an-app-prints-with-its-own-style`. Status: met

**CO-R212** WHEN a template app is copied THE SYSTEM SHALL copy its print style with its other files.
Scenario: unit `a template copy keeps the print style`. Status: met

### Agent guide

**CO-R213** THE SYSTEM SHALL describe `printCss` in the agent's app guide
(`crates/vam-orchestrator/skills/vam-pages/apps.md`) with one short example: A4 landscape, every tab
printed with a page break between tabs, the `data-block` names for picking parts of the page, and the class
names for the parts that have none (`vam-b-tablist`, `vam-b-tabpanel`, `vam-b-search`).
Scenario: unit `the app guide example passes the print css check`. Status: met

## Proof

VAM has no browser in CI. The build prints a drawn app to PDF in Chromium once, with the default, with an A4
landscape style and with a style that shows all tabs, and puts the results in the pull request. CI keeps the
CSS itself under test.

## Delivery

One pull request into VAM `fix/chat-order`. It needs a node update. It can be built at the same time as CO1
and CO2.

## Spec changes

| date | requirement | class | approved by | PR | note |
|---|---|---|---|---|---|
| 2026-12-24 | AP-R1 (page-apps) | B | Roshan 2026-12-24 03:37Z | | `page.json` gains the optional `printCss`; the same row is in the page-apps spec. |
| 2026-12-24 | CO-R205 | A | - | VAM 501 | The file name may hold only letters, digits, `.`, `_`, `-` and `/`, so the checked file and the linked file are always the same one. |
| 2026-12-24 | CO-R201 | A | - | VAM 501 | Wording: the Blocks check allows buttons in a table only in the actions column, so the sentence about other columns had nothing to cover. |
| 2026-12-27 | CO-R206 | B | Roshan, 2026-12-27 (AL1 spec, `spec/features/app-look/1-light-and-steady-base.md`) | AL1 | A page that is too big shows fewer rows in each table and list (AL-R110). |
| 2026-12-27 | CO-R210 | B | Roshan, 2026-12-27 (AL1 spec, `spec/features/app-look/1-light-and-steady-base.md`) | AL1 | An app is drawn once when it is published (AL-R113), and a big page keeps its print style with fewer rows (AL-R114). |
| 2026-12-27 | CO-R201, CO-R203 | B | Roshan, 2026-12-27 (AL2 spec, `spec/features/app-look/2-look-and-layout.md`) | AL2 | The menu is left out on paper too (AL-R223), and the look on the screen changes (AL-R200). |

## Questions to the owner (answered 2026-12-24: as recommended)

1. The design hides buttons and the tab bar. Hide a table's search box and actions column too?
   **Recommended: yes, they are controls and mean nothing on paper.** Form fields stay.
