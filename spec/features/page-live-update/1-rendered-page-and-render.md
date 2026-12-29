---
feature: page-live-update
code: PL
lane: feat/page-live-update
phase: PL1
title: Rendered page on the calls answer and bridge `render`
status: shipped (2026-12-16, release page-live-update PL1-PL2, v0.1.0-rc.9)
verified_at: 2026-12-16 (VAM PR 493 0c3bbde, Squrell-App PR 115 f36229c)
approved_by: Roshan 2026-12-16 03:55Z ("approved", with the recommended answers on the owner page)
approved_at: 2026-12-16T03:55Z
owner_page: https://claude.ai/artifact/BnA9KANbBF44JncXZNL7qv
design: design/page-live-update.md on feat/page-live-update (cbaf9bd), sections 2, 3, 4, 5, 6, 7, 8 phase 1, 9; owner page https://claude.ai/artifact/WLTW12pjwDa6Gj3YtwjREE
scope: https://claude.ai/artifact/YavUHY3sHdovko4By7HzVt (Part 2)
repos:
  - VAM           # calls answer `page`, runtime `render`, bridge schema, openapi, SDK types
  - Squrell-App   # tests only: re-vendored runtime and schema with the runtime's jsdom tests (no app behaviour change)
new_routes: []
changed_routes:
  - POST /v1/pages/{pageId}/calls   # 200 answer `AppCallResult` gains optional `page` (approved by Roshan, scope card 2026-12-15 12:10Z)
depends_on_specs:
  - page-apps-1-page-apps.md: calls route, AP-R35 page drawing, AP-R36 press flow
  - page-protocol-2-page-protocol.md: runtime, bridge v1, PP-R18 bridge guard
locked_decisions_relied_on:
  - Bridge `render` and the rendered page on the calls answer (Roshan, scope card 2026-12-15 12:10Z).
  - Keep bridge `v: 1`; change the schema line "Anything else is bridge v2" (Roshan, design card 2026-12-15 12:14Z).
  - Design answers 2 to 5 (Roshan, 2026-12-16 03:45Z): 1 MiB cap, no typed-text keep, outside actions keep read and rebuild, design in VAM.
  - A page is clean HTML in a locked frame with one runtime we ship; no model-written script (page-protocol design 1).
  - App pages are drawn from the pinned `page.blocks` with the newest data, no machine (AP-R35).
---

# PL1: Rendered page on the calls answer and bridge `render`

Notes: line numbers are VAM `cbaf9bd`. "The drawing" is `page_publish::read_app_rendered_guarded`
(`page_publish.rs:1833`), the same one `GET /v1/pages/{id}` uses for an app page (`api/pages.rs:259`).
"The Space's turn" is the `app_queue` turn taken in `app_call.rs:487`.

## Intent

A successful app button press answers with the page already drawn again, so the app can swap the
frame's content without a second read. The page runtime learns one new message, `render`, that swaps
the body in place and keeps the screen, scroll and focus. The app starts using both in PL2.

## Out of scope

- Squrell-App sending `render`, `PageView` and `PinTile` using `page` (PL2).
- Keeping typed text in other forms during a swap; outside actions (confirm flow, OA-R6) using `render`
  (follow-ups, design answers 3 and 4).
- Storing `page` on the call row; any new route, table, column or error code.
- Chat cards and shared viewers (they never press, design rule 6).

## Requirements

### Calls answer

**PL-R1** WHEN `POST /v1/pages/{pageId}/calls` answers 200 `status: ok` to a first call (not a replay) THE SYSTEM SHALL add `page {version, clean}`, where `version` is the page version the call ran against and `clean` has the same shape as `version.clean` on the owner's `GET /v1/pages/{id}` (`format`, `title`, `lang`, `css`, `body`, `assets`, `fonts`, `actions`, `warnings`).
Proves: an-app-call-answer-carries-the-new-page (version, body and every `clean` field present)
Contract: openapi `AppCallResult.page`
Status: met (VAM PR 493)

**PL-R2** WHEN the handler returned `state` THE SYSTEM SHALL draw `page` with that state as the live call state (not the stored newest call state).
Proves: an-app-call-answer-carries-the-new-page (the body shows the new count)
Status: met (VAM PR 493)

**PL-R17** WHEN the handler returned no `state` THE SYSTEM SHALL draw `page` with the data a page open would use at that moment (AP-R35).
Proves: Unproven (unit test: vam-orchestrator page_calls draws with the page-open data when the call returned no state)
Status: met (VAM PR 493)

**PL-R3** WHEN `page` is drawn THE SYSTEM SHALL draw it only after the Space's turn is released.
Proves: Unproven (unit test: vam-orchestrator page_calls, a second call takes the Space's turn while the first call's page is being drawn)
Status: met (VAM PR 493)

**PL-R18** WHEN `page` is drawn THE SYSTEM SHALL use the same drawing, cleaner and node theme as the owner's page open.
Proves: an-app-call-answer-carries-the-new-page (`page.clean` equals the `version.clean` of a page open made right after the call)
Status: met (VAM PR 493)

**PL-R4** WHEN a call repeats an `Idempotency-Key` and gets the stored answer THE SYSTEM SHALL answer without `page` (the draw runs only on the first-call path of `app_call::handle`, never on its replay path).
Proves: an-app-call-answer-carries-the-new-page
Contract: openapi `AppCallResult.page`
Status: met (VAM PR 493)

**PL-R5** WHEN a call does not answer `status: ok` (any 4xx or 5xx, a handler error included) THE SYSTEM SHALL answer exactly as today, with no `page`.
Proves: an-app-call-answer-carries-the-new-page (the `fail` step)
Status: met (VAM PR 493)

**PL-R6** WHEN drawing fails, takes over 5 s, finds the page deleted, or gives a `clean` page over 1 MiB (1,048,576 bytes of serialized JSON) THE SYSTEM SHALL answer the call 200 `status: ok` without `page` and write a warning to vamd's log.
Proves: Unproven (unit tests: vam-orchestrator page_calls answers without page when the draw fails, times out, or is over 1 MiB)
Status: met (VAM PR 493)

**PL-R7** THE SYSTEM SHALL describe `page` in `docs/api/openapi.yaml` as an optional `AppCallResult` field with the absence cases of PL-R4 to PL-R6, and carry it in the regenerated SDK types (`sdk/typescript/src/generated/openapi.d.ts`).
Note: the SDK regeneration is not named in the design; it follows from the SDK's `check:gen` rule.
Proves: Unproven (CI: docs build and the SDK `check:gen` step)
Contract: openapi `AppCallResult.page`
Status: met (VAM PR 493)

### Bridge schema

**PL-R8** THE SYSTEM SHALL list in `spec/page/bridge.schema.json` an app-to-frame `render` message, rate 5 a second, `v: 1`, no extra properties, with `body` (string, required, `maxLength` 1,048,576, and described as at most 1 MiB of UTF-8), `clickId` (uuid pattern, optional) and `message` (string, at most 1024, optional), and the top description SHALL say that new app-to-frame messages may be added within v1 and the frame ignores ones it does not know (in place of "Anything else is bridge v2").
Proves: bridge.test.ts "render" (Squrell-App, validator accepts a good `render` and refuses a bad one, using the re-vendored schema)
Status: met (VAM PR 493, Squrell-App PR 115)

### Runtime `render`

**PL-R9** WHEN the runtime receives a valid `render` from `window.parent` THE SYSTEM SHALL parse `body` with a `DOMParser` captured at boot, remove every body child except the runtime's own script, and insert the parsed nodes before that script, leaving its listeners working (a later press still sends `action`), using only natives captured at boot, never page-shadowable names.
Proves: runtime.test.ts "runtime.js render swaps the body" (Squrell-App)
Status: met (VAM PR 493, Squrell-App PR 115)

**PL-R10** WHEN a body is swapped THE SYSTEM SHALL show the screen that was shown if the new body still has it, else the first screen.
Proves: runtime.test.ts "runtime.js render keeps the screen" (Squrell-App)
Status: met (VAM PR 493, Squrell-App PR 115)

**PL-R19** WHEN a body is swapped THE SYSTEM SHALL put the window scroll position back.
Proves: runtime.test.ts "runtime.js render keeps the scroll" (Squrell-App)
Status: met (VAM PR 493, Squrell-App PR 115)

**PL-R20** WHEN a body is swapped THE SYSTEM SHALL move focus to the new element with the focused element's `id`, else its `name`, when the new body has one.
Proves: runtime.test.ts "runtime.js render keeps focus" (Squrell-App)
Status: met (VAM PR 493, Squrell-App PR 115)

**PL-R11** WHEN a body is swapped THE SYSTEM SHALL run the boot set-up on the new nodes: toggles synced and sortable headers made focusable, as on a page load.
Proves: runtime.test.ts "runtime.js render swaps the body" (Squrell-App)
Status: met (VAM PR 493, Squrell-App PR 115)

**PL-R12** WHEN `render` carries the `clickId` of a waiting press THE SYSTEM SHALL free that press as an ok `result` does (timer cleared, no roll-back); WHEN `clickId` is absent or names no waiting press THE SYSTEM SHALL still swap the body and free nothing.
Proves: runtime.test.ts "runtime.js render frees the press" (Squrell-App)
Status: met (VAM PR 493, Squrell-App PR 115)

**PL-R21** WHEN `render` carries `message` THE SYSTEM SHALL write it into the new body's `[data-vam-message]`: inside the new form with the pressed form's `data-vam-action` (the runtime keeps that name with the waiting press), else the page's first one.
Proves: runtime.test.ts "runtime.js render shows the message" (Squrell-App)
Status: met (VAM PR 493, Squrell-App PR 115)

**PL-R13** WHEN `render` is not from `window.parent`, or its `body` is not a string or is over 1 MiB of UTF-8, or its `clickId` is not a uuid string, or its `message` is not a string of at most 1024 THE SYSTEM SHALL ignore it and leave the frame unchanged.
Proves: runtime.test.ts "runtime.js render ignores bad input" (Squrell-App)
Status: met (VAM PR 493, Squrell-App PR 115)

**PL-R14** WHEN the swap throws THE SYSTEM SHALL keep the old body in place and free the press named by `clickId`.
Proves: runtime.test.ts "runtime.js render keeps the old body on error" (Squrell-App)
Status: met (VAM PR 493, Squrell-App PR 115)

**PL-R15** WHEN a swapped body holds a `<script>` element or an inline event attribute THE SYSTEM SHALL not run it (the parsed nodes are inert; the frame CSP is unchanged and allows only the runtime's hash).
Proves: runtime.test.ts "runtime.js render runs no script from the body" (Squrell-App); cspHash.test.ts and specDigest.test.ts after the re-vendor (Squrell-App)
Status: met (VAM PR 493, Squrell-App PR 115)

**PL-R16** WHEN a body is swapped in `auto` mode THE SYSTEM SHALL send `size` for the new height, as on any change today.
Proves: runtime.test.ts "runtime.js render swaps the body" (Squrell-App)
Status: met (VAM PR 493, Squrell-App PR 115)

## Scenario to add

- `an-app-call-answer-carries-the-new-page` (VAM e2e, process): the counter app; `add` answers 200 with
  `page.version` equal to the published version, every `page.clean` field present and `page.clean.body`
  showing the new count; a page open right after shows the same `clean`; the same key again answers
  without `page`; `fail` answers 422 `app_error` without `page`.

## Changes to other specs (recorded with this phase)

- `spec/features/page-apps/1-page-apps.md`: AP-R36 row, class B, Roshan scope card 2026-12-15 12:10Z
  (carried over from LU1): an ok press answers with no message and the page is read again at once;
  with PL2, a usable `page` is rendered in place instead of the read.
- `spec/features/page-protocol/2-page-protocol.md`: bridge v1 gains app-to-frame `render`; the schema
  line "Anything else is bridge v2" changes (PL-R8), class B, Roshan 2026-12-15 12:10Z and 12:14Z.

## Answers (approved with the spec)

1. The runtime `render` tests land in PL1 as a test-only Squrell-App PR into the App lane
   `feat/page-live-update`: re-vendored runtime and schema, pinned digest updated, jsdom tests. No app
   behaviour change; PL2 builds on it.
2. The runtime keeps the pressed form's `data-vam-action` with the waiting press to find the message box
   in the new body (PL-R21).
3. The AP-R36 and bridge change rows are added to the page-apps and page-protocol specs in this commit.
4. Build: one VAM PR (scenario first, then vamd, then runtime and schema) plus the App test PR, each
   merged into the lane on green CI and spec review.

## Spec changes

| date | requirement | class | approved by | PR | note |
|---|---|---|---|---|---|
| 2026-12-16 | PL-R8 (Squrell-App) | A | - | Squrell-App 115 | `validateAppMessage` added to bridge.ts as the validator the PL-R8 test uses; no caller yet (PL2 uses it before sending `render`). |
| 2026-12-16 | PL-R15 | A | - | VAM 493 | Beyond inert parsing, the runtime also drops `<script>` elements and `on*` attributes from a rendered body (defence in depth). |
| 2026-12-24 | PL-R10, PL-R11 | B | Roshan 2026-12-24 03:49Z (chat-order CO2 spec, CO-R118 to CO-R121) | VAM 501 | A swap also keeps the open tab, open sections and toggled parts, put back before the scroll and focus. |
| 2026-12-28 | PL-R9, PL-R12 | B | Roshan, 2026-12-28 (AL3 spec, `spec/features/app-look/3-filter-and-pop-ups.md`) | AL3 | New data waits while a pop-up is open (AL-R304). |
| 2026-12-28 | PL-R20 | B | Roshan, 2026-12-28 (AL3 spec, `spec/features/app-look/3-filter-and-pop-ups.md`) | AL3 | After new data the focus goes back to the button that opened the box, found by its text and place (AL-R302). |
| 2026-12-29 | PL-R9 | B | coordinator 2026-12-29 12:23Z (full-apps FA7 spec, `spec/features/full-apps/7-typed-text.md`) | FA7 | A swap puts back what the person typed, chose or ticked and has not sent, and the search of a list (FA-R186). |
| 2026-12-29 | PL-R11 | B | coordinator 2026-12-29 12:23Z (full-apps FA7 spec, `spec/features/full-apps/7-typed-text.md`) | FA7 | After the set-up of the new nodes, fields hold what was typed and not sent, not only what was drawn (FA-R186). |
| 2026-12-29 | PL-R20 | B | coordinator 2026-12-29 13:20Z (full-apps FA7 spec, `spec/features/full-apps/7-typed-text.md`) | FA7 | After a swap the focus goes to the same field of the same form, found as its text is, and to no other row when that form is gone (FA-R186). |
