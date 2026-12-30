---
feature: app-repairs
code: AR
lane: fix/app-repairs
phase: AR1
title: App repairs
status: shipped
shipped: 2026-12-26   # with v0.1.0-rc.10
approved_by: Roshan (decision card, "Approve with the field")
approved_at: 2026-12-24T09:45Z
scope: "The next level for apps, Part 0 Repairs (direction A and the parts approved by Roshan 2026-12-24); no design page, the scope is the source"
repos:
  - VAM           # the reason on a page that cannot open, the agent's app guide
  - Squrell-App   # the Share window for apps, showing the reason on web and desktop
new_routes: []
changed_routes:
  - GET /v1/pages/{id}   # its 503 body gains the optional `reason`, for the owner only
new_fields:
  - "`reason` in the 503 body of `GET /v1/pages/{id}` (optional string). Approved by Roshan 2026-12-24 09:45Z, question 1"
id_range: AR1 uses AR-R1 to AR-R15
depends_on_specs:
  - share-links/1-share-links.md (SL-R10, SL-R32, SL-R33)
  - artifacts-dashboard/1-store-viewer.md (PG-R23, PG-R40, PG-R46, PG-R47)
  - page-apps/1-page-apps.md (AP-R35, AP-R40, AP-R45)
  - page-actions/3-actions.md (OA-R1 to OA-R5, OA-R9, OA-R16, OA-R17, OA-R21)
  - harness-pages/1-built-in-pages-skill.md (HP-R6, HP-R7)
locked_decisions_relied_on:
  - An app page is its owner's only; anyone else gets the missing-page 404.
  - An app is drawn on open from its pinned `page.blocks` with the newest data, no machine (AP-R35).
  - Every button for a connected tool is confirmed on every press, with no "do not ask again" (page-actions design question 3).
  - A template copy starts with empty data (AP-R45).
---

# AR1: App repairs

Notes: line numbers are VAM `51058d0` and Squrell-App `c374a85`. Page open: `api/pages.rs:201` `get_page`
(an app viewer's 404 is at 224-227). Drawing: `page_publish.rs:1786` `read_app_rendered`, 1891
`read_version_themed`, and their `_guarded` forms with a 5 second limit. Error body: `api/error.rs`. App:
`components/pages/PageView.tsx`, `ShareDialog.tsx`, `usePageContent.ts`; desktop `src-tauri/src/vamd.rs:266`
`handle_http_error`. Guide: `crates/vam-orchestrator/skills/vam-pages/apps.md`.

"Cannot open" means the owner's `GET /v1/pages/{id}` answers today's 503: `code` `Unavailable`, `message`
"workflow storage is unavailable", `retryable` true.

## Intent

The Share window stops promising something apps cannot do. A page that will not open tells its owner why.
The agent's guide shows an app that keeps opening, and explains buttons for connected tools.

## Out of scope

- Sharing apps with people, and roles.
- A "Fix this" button, and telling the agent about the failure.
- Changing how a schema is guessed, or fixing it at publish time (tracked for later).
- Repairing apps that are already published.
- Saying more after a button press whose new data cannot be drawn: the page on screen stays (AR-R11).
- Anything from Parts 1 to 3 of the scope.

## Allowed routes

None new. Only the 503 body of `GET /v1/pages/{id}` changes.

## Requirements

### Share window

**AR-R1** WHEN the owner presses Share on an app that is not a template THE SYSTEM SHALL open the Share window with only its title, Close and this text: "Apps can't be shared with people yet. To let people in your org make their own empty copy, use "Share as template"." It SHALL show no audience choice, people picker, Save, Copy link or "Who opened it", and send no audience request (no GET, no PUT).
Proves: an-app-cannot-be-shared-with-people-yet
Status: met

**AR-R2** WHEN the app is already a template (`templateScope` `org`, the toolbar shows "Stop sharing") THE SYSTEM SHALL show this text instead: "Apps can't be shared with people yet. People in your org can already make their own empty copy of this app. To end that, use "Stop sharing"."
Proves: Unproven (unit test: Squrell-App share window for a template app)
Status: met

**AR-R3** WHEN the page is a document, deck or card THE SYSTEM SHALL keep the Share window as it is. The audience route does not change: an audience already stored on an app stays stored and still gives nobody access.
Proves: the-owner-shares-a-page-from-the-share-dialog (existing); Unproven (unit test: vam-orchestrator an app with a stored audience still reads as missing)
Status: met

### The reason, from the node

**AR-R4** WHEN the owner opens a page that is drawn on open (an app or a Blocks card, any version) and the page itself is the cause THE SYSTEM SHALL answer today's 503 with the same status, `code`, `message` and `retryable`, plus a string field `reason`. The page itself is the cause when the Blocks check or the drawing refuses it, when its `page.json` or a card's stored snapshot is not valid, or when `page.blocks` is not UTF-8. `reason` is the text of that refusal, one problem per line, as `page_publish` words it.
Proves: an-app-page-that-cannot-open-tells-its-owner-why; Unproven (unit test: vam-orchestrator each page fault gives a reason, app and card)
Contract: GET /v1/pages/{id}, 503
Status: met

**AR-R5** WHEN the drawing goes over its 5 second limit or crashes THE SYSTEM SHALL give the owner the fixed `reason` "Drawing this page took more than 5 seconds or failed.", with no crash text.
Proves: Unproven (unit test: vam-orchestrator a drawing over the limit gives the fixed reason)
Contract: GET /v1/pages/{id}, 503
Status: met

**AR-R6** WHEN the cause is anything else (a stored file, image or manifest that is missing or cannot be read, the database, a node that is not ready) THE SYSTEM SHALL answer exactly as today, with no `reason`. An unreadable stored image SHALL NOT be reported as an image the agent forgot to write. A HEAD, manifest or snapshot chunk that exists but cannot be read counts here too, and SHALL NOT be passed off as empty data that then fails the check; a snapshot file that is absent, or in an app not valid JSON, still counts as empty data. A file the version's manifest does not list is a storage fault, not a page fault. `reason` SHALL hold only the text of the Blocks check, the drawing or the parse, never a storage error, a server path or a content hash.
Proves: Unproven (unit test: vam-orchestrator a missing manifest, chunk, image or HEAD snapshot chunk gives no reason and no path)
Contract: GET /v1/pages/{id}, 503
Status: met

**AR-R7** WHEN `reason` is longer than 2,000 characters THE SYSTEM SHALL cut it on the node to 1,999 characters and "…". The log line is not cut.
Proves: Unproven (unit test: vam-orchestrator a long reason is cut)
Status: met

**AR-R8** WHEN a viewer opens a shared card that cannot be drawn THE SYSTEM SHALL answer today's 503 byte for byte, with no `reason`. A viewer of an app still gets the missing-page 404.
Proves: Unproven (unit test: vam-orchestrator a viewer gets no reason)
Contract: GET /v1/pages/{id}, 404, 503
Status: met

**AR-R9** THE SYSTEM SHALL keep writing today's log warnings, and describe the 503 of `GET /v1/pages/{id}` with the optional `reason` in `docs/api/openapi.yaml` (the 503 is not listed there today) and in the regenerated SDK types.
Proves: Unproven (review: the 503 with `reason` is in `openapi.yaml` and the SDK types, and the log calls are unchanged; the SDK `check:gen` step)
Contract: GET /v1/pages/{id}, 503
Status: met

### The reason, in the app

**AR-R10** WHEN the first load of a page fails with a `reason` THE SYSTEM SHALL show, in the page's place, "This page could not be opened." and the reason under it, as plain text with its line breaks and never as HTML. It stays until a later load answers or the person leaves; a later failure is shown by this rule or AR-R11. No toast is shown as well.
Proves: a-page-that-cannot-open-shows-the-reason (the reason holds `<b>` and shows it as typed)
Status: met

**AR-R11** WHEN there is no usable `reason` (older node, viewer, another error, an empty value or not a string) THE SYSTEM SHALL show what it shows today. A later load that fails keeps the page on screen (PG-R40). Pin tiles and chat cards keep "This card could not be read"; opening one shows the reason.
Proves: Unproven (unit test: Squrell-App page view without a reason, and a failed second load)
Status: met

**AR-R12** WHEN the same 503 with a `reason` reaches the desktop app THE SYSTEM SHALL show the same text as on web, not "Cannot reach the node" with raw JSON. The desktop's `unreachable` error gains an optional `reason`, set only from a 503 body (`src-tauri/src/error.rs`, `vamd.rs`), and the page view reads it. A 503 without a `reason`, and every other error, stay as they are.
Proves: Unproven (unit tests: Squrell-App vamd.rs a 503 keeps its reason; page view shows it from a desktop error)
Status: met

### Agent guide

**AR-R13** THE SYSTEM SHALL give the to-do example's `page.json` in `apps.md` a `schema` that describes all of its data (`open_count`, and `todos` rows with `id`, `title`, `status`), and one line that says why: without it VAM guesses the fields from the data that is there when the page opens, and a missing field stops the page from opening.
Proves: Unproven (unit test: `vam_pages_app_example_passes_the_checks`, extended: the example passes `validate`, and passes the Blocks check and draws with its schema for the starting data, for `{}`, for data with no `todos`, and for a row with only an `id`)
Status: met

**AR-R14** THE SYSTEM SHALL add a short section on `effects` (buttons that call a connected tool) to `apps.md`, with one example and these rules:
- An entry has `label` (1 to 80 characters), `tool` as `{connection, name}` or `{broker, name}`, `args`, and `values` (written like an action's `input`). A `"{value}"` slot in `args` is the whole string and names an entry in `values`.
- The name must not also be in `actions`. A `Button` or `Form` uses it like any action. `page.json` still needs a handler and at least one entry in `actions`.
- The owner confirms every press, and the tool's own approval may come after that. `handler.py` is not called, so the app's data does not change.
- Where to find the exact names: `host_exec.adapter_id` of the tool in `/mnt/drive9/skills/mcp-<connection>/manifest.json` is `mcp:<connection>:<name>`; for a broker it is `hosted:<broker>:<name>` in `hosted-<broker>/manifest.json`. The name the agent calls (`linear__save_issue`) is not always exact: capitals become small letters, and any character other than a letter, a digit or `_` becomes `_`. If the tool is not there, do not make the button.

Proves: Unproven (unit test: vam-orchestrator the effects example passes `validate` and a button that uses it passes the Blocks check)
Status: met

**AR-R15** THE SYSTEM SHALL correct "Every action the page uses must be in `page.json` `actions`" to say `actions` or `effects`, with each field sent listed in `input` or `values`, and keep `apps.md` at or under 8 KiB (HP-R7).
Proves: Unproven (unit tests: `vam_pages_stays_within_its_size` (existing); `vam_pages_app_example_passes_the_checks` looks for the sentence)
Status: met

## Scenarios to add (pending)

VAM `e2e/scenarios/` (process):
- `an-app-page-that-cannot-open-tells-its-owner-why`: modelled on
  `an-app-page-opens-with-its-newest-data-and-no-machine`. A counter app is published without `schema`, with a
  starting snapshot that has `count` and `headline`. Its handler returns a state with only `count`. The press
  answers 200; the next `GET /v1/pages/{id}` answers 503, `code` `Unavailable`, `retryable` true, and a
  `reason` that contains "data has no field 'headline'".

Squrell-App `e2e/`, Desktop Web, vamd mocked:
- `an-app-cannot-be-shared-with-people-yet` (`page-apps.spec.ts`; also checks that no audience request is sent)
- `a-page-that-cannot-open-shows-the-reason` (`pages.spec.ts`)

## Delivery

- One pull request per repo into `fix/app-repairs`. There is no CI on lanes, so the thread runs the tests itself.
- The Share window needs only an app release and works with older nodes. The reason and the guide need a VAM
  release and a node update. Either side can go first.
- A desktop app that is not updated keeps showing the raw 503 body, now with the reason inside it.
- `apps.md` is 4,116 bytes on main and 4,967 on the unreleased `fix/chat-order`, which adds a Printing section
  to the same file and also edits `pages_skill.rs`, `page_publish.rs` and `app_manifest.rs`. Whichever lane
  merges second keeps both, and the 8 KiB limit counts for the merged file.

## For the team apps part

Apps may already have a stored audience that opens nothing today. When team apps ship, such an audience must
not silently open the app: the owner has to choose people again.

## Spec changes

| date | requirement | class | approved by | PR | note |
|---|---|---|---|---|---|
| 2026-12-24 | SL-R32, SL-R33 (share-links) | B | Roshan 2026-12-24 09:45Z | Squrell-App #131 | For an app the Share window says apps cannot be shared yet (AR-R1, AR-R2). Same row to add in the share-links spec. |
| 2026-12-24 | PG-R23, PG-R46, PG-R47 (artifacts-dashboard) | B | Roshan 2026-12-24 09:45Z | #519 | The owner's 503 on `GET /v1/pages/{id}` gains the optional `reason` (AR-R4 to AR-R8). Same row to add there. |
| 2026-12-24 | HP-R6 (harness-pages) | A | Roshan 2026-12-24 09:45Z | #519 | The example gains a `schema`, and the guide gains `effects` (AR-R13 to AR-R15). Same row to add there. |
| 2026-12-30 | AR-R3 | B | Roshan 2026-12-30 04:20Z | | Sharing a small app moves it first, and an old app is refused (TA-R1, TA-R3). From `team-apps/1-own-place.md`. |
| 2026-12-30 | AR-R1, AR-R2 | B | coordinator for Roshan 2026-12-30 19:18Z | | Only for an app in the old format now. Its text starts "This app is in the old format. Ask an agent to build it again, then you can share it." in place of "Apps can't be shared with people yet."; the rest of each text stays. A small app gets the Share window with levels (TA-R75). From team-apps/3-in-squrell-app.md in Squrell-App. |

## Questions to the owner

Answered by Roshan, 2026-12-24 09:45Z: yes.

1. May the node add one optional text field, `reason`, to the error an owner gets when their own page cannot
   be opened? **Recommended: yes.** Viewers never get it and older apps keep working. If no, AR-R4 to AR-R12
   are dropped, and the Share window and the guide still ship.
