---
feature: artifacts-dashboard
code: DB
lane: feat/artifacts-dashboard
phase: 2b
title: Dashboard, pins and refresh
status: shipped
shipped_at: 2026-12-09
verified_at: 2026-12-09 (all DB requirements met; VAM PRs 367, 368, 369, Squrell-App PR 86)
approved_by: Roshan 2026-12-08 09:05Z (all design recommendations and the Blocks research); spec checked by the coordinator on his behalf
approved_at: 2026-12-08T09:50Z
design: design/pages-artifacts-dashboard.md on feat/artifacts-dashboard (sections 2 refresh, 3 pins, 4 pin routes and Squrell-App, 5, 6, 8 phase 2); https://claude.ai/artifact/S2p5MEa24avXwkeL1CnrFu
tracker: https://claude.ai/artifact/CF1jcYoZCJuyuKh6TQWMMB
repos:
  - VAM           # pins table, pin routes, card_refresh runs
  - Squrell-App   # /dashboard, Pin buttons, tiles, Inbox tile
owner_approval: Roshan 2026-12-08 09:05Z (all design recommendations)
new_routes:
  - GET /v1/pins
  - POST /v1/pins
  - PATCH /v1/pins/{pin_id}
  - PUT /v1/pins/order
  - DELETE /v1/pins/{pin_id}
  - POST /v1/pins/{pin_id}/refresh   # agent-run refresh; lane 6 may later share this route
changed_routes:
  - DELETE /v1/pages/{id}   # also drops every pin of the page (design 4)
depends_on_specs:
  - artifacts-dashboard-1-store-viewer.md (2a, code PG): pages, page_versions, page_publish, page routes, PageCard, viewer.
  - page-protocol-2-page-protocol.md (1b): locked frame for tiles.
  - page-protocol-3-blocks-compiler.md (1c): cards are `page.blocks`.
locked_decisions_relied_on:
  - Pinned cards are Blocks (`page.blocks` + `page.json`), compiled by lane 1 at publish; documents and decks stay HTML (Roshan, 8 Dec 07:36Z; Blocks research approved 8 Dec 09:05Z).
  - Design question 3: run type `card_refresh:<pinId>`, 4 per card per hour.
  - Design question 6: refresh on click, and on open when the tile is older than 30 minutes; timed refresh only through the agent's schedule tools.
  - Design question 8: no "refresh every N" control on the tile.
  - Design question 9: a tool card pin stores its arguments copied from the thread log and reads IR and data from the stored card event.
  - Design question 10: a page is keyed by `(spaceId, path)`, so a refresh run republishes the same path with no id.
---

# 2b: Dashboard, pins and refresh

Notes: line numbers are VAM `193165b` and Squrell-App `d61e7f6`. Everything 2a requires is not repeated here.

## Intent

A person can pin a page card, a skill tool card or an Inbox tile to `/dashboard`, size and order the
tiles, and refresh a card. A refresh starts a short agent run that republishes the same page; it is
capped per card per hour. `POST /v1/pins/{pin_id}/refresh` is defined here as that agent-run refresh.

## Out of scope

- Stored-call refresh with no machine or model (lane 6; it may later share the refresh route).
- A "refresh every N" control, push instead of polling, team dashboards, alerts (Later).
- Viewers pinning shared pages and a "shared with me" list (after lane 3).
- A per-user cap across all cards, batching refreshes by Space (Later).

## Requirements

Withdrawn: DB-R7 (design 3 caps `args_json` at 16 KiB but states no 400)

**DB-R1** WHEN vamd starts THE SYSTEM SHALL create the `pins` table as in design section 3.
Proves: Unproven: vam-orchestrator pins table
Status: met (VAM 2b W1: unit test pins::tests::pins_table_exists_with_the_design_columns_and_checks)

**DB-R2** WHEN the owner sends `POST /v1/pins` with `{kind: "page", pageId}` THE SYSTEM SHALL add a pin with a `pn_` id and the caller as `user_id`, with 201.
Proves: pinning-a-page-puts-it-on-the-dashboard-list
Contract: POST /v1/pins, 201
Status: met (VAM 2b W1: scenario pinning-a-page-puts-it-on-the-dashboard-list)

**DB-R47** WHEN a page pin is added THE SYSTEM SHALL give it the page's size unless the request gives `size`.
Proves: pinning-a-page-puts-it-on-the-dashboard-list
Status: met (VAM 2b W1: scenario pinning-a-page-puts-it-on-the-dashboard-list)

**DB-R48** WHEN a pin is added THE SYSTEM SHALL give it the next `position` after the caller's last pin.
Proves: pinning-a-page-puts-it-on-the-dashboard-list
Status: met (VAM 2b W1: scenario pinning-a-page-puts-it-on-the-dashboard-list)

**DB-R3** WHEN the caller pins a page they already pinned, or adds a second `inbox` pin, THE SYSTEM SHALL answer 409 `already_pinned`.
Proves: pinning-the-same-page-twice-is-refused
Contract: POST /v1/pins, 409
Status: met (VAM 2b W1: scenario pinning-the-same-page-twice-is-refused)

**DB-R4** WHEN `POST /v1/pins` names a page or run the caller does not own, or a `callId` with no stored card event, THE SYSTEM SHALL answer 404.
Proves: pinning-the-same-page-twice-is-refused
Contract: POST /v1/pins, 404
Status: met (VAM 2b W1: scenario pinning-the-same-page-twice-is-refused)

**DB-R5** WHEN `POST /v1/pins` has an unknown `kind`, a bad `size` or missing fields THE SYSTEM SHALL answer 400.
Proves: Unproven: vam-orchestrator pin create validation
Contract: POST /v1/pins, 400
Status: met (VAM 2b W1: unit test pins::tests::create_validation_refuses_unknown_kind_bad_size_and_missing_fields)

**DB-R6** WHEN the owner pins `{kind: "tool_card", runId, callId}` THE SYSTEM SHALL store `run_id`, `call_id`, `tool`, `skill` and the run's `space_id`, and copy `args_json` from the thread log `ToolUse.arguments` for that `callId` (`thread_log.rs:235`).
Proves: a-skill-tool-card-is-pinned-with-its-arguments
Status: met (VAM 2b W1: scenario a-skill-tool-card-is-pinned-with-its-arguments)

**DB-R8** WHEN the caller sends `GET /v1/pins` THE SYSTEM SHALL return their pins in `position` order as `Pin` (design 4) with an `ETag`.
Proves: pinning-a-page-puts-it-on-the-dashboard-list
Contract: GET /v1/pins, 200
Status: met (VAM 2b W1: scenario pinning-a-page-puts-it-on-the-dashboard-list)

**DB-R9** WHEN `GET /v1/pins` carries an `If-None-Match` equal to the current `ETag` THE SYSTEM SHALL answer 304 with no body.
Proves: refreshing-a-pinned-card-starts-a-run-that-publishes-a-new-version
Contract: GET /v1/pins, 304
Status: met (VAM 2b W1: unit test api::pins::tests::the_etag_is_the_sha256_of_the_body_and_a_matching_tag_hits; the end-to-end 304 step is in the W2 refresh scenario)

**DB-R10** WHEN `GET /v1/pins` builds a tool card pin THE SYSTEM SHALL read `jig`, `ir` and `data` from the stored `outbox.card` event (`workflow.rs:3134`), storing no IR or data in `pins`.
Proves: a-skill-tool-card-is-pinned-with-its-arguments
Status: met (VAM 2b W1: scenario a-skill-tool-card-is-pinned-with-its-arguments)

**DB-R11** WHEN a tool card pin's run or card event no longer exists THE SYSTEM SHALL return the pin with `toolCard` absent.
Proves: Unproven: vam-orchestrator pin list tool card gone
Status: met (VAM 2b W1: unit test pins::tests::a_tool_card_reads_from_the_stored_event_and_is_none_once_it_is_gone)

**DB-R12** WHEN the owner sends `PATCH /v1/pins/{pin_id}` with `{size}` of `s`, `m` or `l` THE SYSTEM SHALL save it and return the `Pin`; another value 400; a pin not theirs 404.
Proves: the-dashboard-shows-pinned-tiles-in-their-sizes
Contract: PATCH /v1/pins/{pin_id}, 200, 400, 404
Status: met (VAM 2b W1: unit test pins::tests::size_and_delete_are_the_owners_only (non-owner None gives 404); size check in api/pins.rs patch_pin; App key 403 in tests/apps_api.rs sweep)

**DB-R13** WHEN the owner sends `PUT /v1/pins/order` naming every one of their pins once THE SYSTEM SHALL store that order with 204; any other list 400 `order_mismatch`.
Proves: reordering-pins-needs-every-pin-once
Contract: PUT /v1/pins/order, 204, 400
Status: met (VAM 2b W1: scenario reordering-pins-needs-every-pin-once)

**DB-R14** WHEN the owner sends `DELETE /v1/pins/{pin_id}` THE SYSTEM SHALL drop the pin with 204 and leave the page untouched; a pin not theirs 404.
Proves: unpinning-leaves-the-page
Contract: DELETE /v1/pins/{pin_id}, 204, 404
Status: met (VAM 2b W1: scenario unpinning-leaves-the-page)

**DB-R15** WHEN a page is deleted (`DELETE /v1/pages/{id}`) THE SYSTEM SHALL drop every pin of that page.
Proves: Unproven: vam-orchestrator page delete drops pins
Contract: DELETE /v1/pages/{id}, 204
Status: met (VAM 2b W1: unit test pins::tests::deleting_a_page_drops_its_pins_and_only_those)

**DB-R16** WHEN retention erases an App Space (`app_retention.rs:362`) THE SYSTEM SHALL delete the pins of its pages and the tool card pins whose `space_id` is that Space.
Proves: Unproven: vam-orchestrator app erase removes pins
Status: met (VAM 2b W1: unit test pins::tests::app_erase_removes_pins_of_its_pages_and_tool_cards_in_it)

**DB-R17** WHEN the owner sends `POST /v1/pins/{pin_id}/refresh` for a page or tool card pin that passes the checks THE SYSTEM SHALL start an agent run with `runs.source = 'card_refresh:<pinId>'` and answer 202 `{runId}`.
Note: 6b (page-actions-2-refresh.md, SR) extends this route to 200 for a stored-call refresh.
Proves: refreshing-a-pinned-card-starts-a-run-that-publishes-a-new-version
Contract: POST /v1/pins/{pin_id}/refresh, 202
Status: met (VAM 2b W2: scenario refreshing-a-pinned-card-starts-a-run-that-publishes-a-new-version)

**DB-R49** WHEN a refresh run starts for a pin THE SYSTEM SHALL set the pin's `refresh_state` to `running` and `refresh_run_id` to that run.
Proves: refreshing-a-pinned-card-starts-a-run-that-publishes-a-new-version
Status: met (VAM 2b W2: scenario refreshing-a-pinned-card-starts-a-run-that-publishes-a-new-version)

**DB-R18** WHEN a refresh repeats an `Idempotency-Key` already used for that pin THE SYSTEM SHALL return the first `{runId}` and start no second run.
Proves: Unproven: vam-orchestrator pin refresh idempotency
Contract: POST /v1/pins/{pin_id}/refresh, 202
Status: met (VAM 2b W2: integration test pin_refresh_api::a_repeated_idempotency_key_returns_the_first_run_and_starts_no_second)

**DB-R19** WHEN the pin is not the caller's THE SYSTEM SHALL answer 404.
Proves: Unproven: vam-orchestrator pin refresh owner
Contract: POST /v1/pins/{pin_id}/refresh, 404
Status: met (VAM 2b W2: integration test pin_refresh_api::a_pin_that_is_not_the_callers_is_404_and_starts_nothing)

**DB-R20** WHEN the pin is of kind `inbox` THE SYSTEM SHALL answer 422 `not_refreshable`.
Proves: Unproven: vam-orchestrator pin refresh inbox
Contract: POST /v1/pins/{pin_id}/refresh, 422
Status: met (VAM 2b W2: integration test pin_refresh_api::the_inbox_pin_is_not_refreshable)

**DB-R21** WHEN the pin's `refresh_state` is `running` THE SYSTEM SHALL answer 409 `refresh_running` and start nothing.
Proves: a-refresh-while-the-space-is-busy-is-refused
Contract: POST /v1/pins/{pin_id}/refresh, 409
Status: met (VAM 2b W2: scenario a-refresh-while-the-space-is-busy-is-refused)

**DB-R22** WHEN another run is live in the target Space THE SYSTEM SHALL answer 409 `space_busy` and start nothing.
Proves: a-refresh-while-the-space-is-busy-is-refused
Contract: POST /v1/pins/{pin_id}/refresh, 409
Status: met (VAM 2b W2: scenario a-refresh-while-the-space-is-busy-is-refused)

**DB-R23** WHEN the pin already has `VAMD_CARD_REFRESH_PER_HOUR` (default 4) `card_refresh:<pinId>` runs started in the last hour THE SYSTEM SHALL answer 429 `refresh_cap` with `Retry-After` and start nothing.
Proves: a-fifth-refresh-in-an-hour-is-refused
Contract: POST /v1/pins/{pin_id}/refresh, 429
Status: met (VAM 2b W2: scenario a-fifth-refresh-in-an-hour-is-refused)

**DB-R24** WHEN a page pin is refreshed THE SYSTEM SHALL run as the page owner in the page's Space on its `refresh_thread_id`, creating that thread and storing it on the first refresh.
Proves: refreshing-a-pinned-card-starts-a-run-that-publishes-a-new-version
Status: met (VAM 2b W2: scenario refreshing-a-pinned-card-starts-a-run-that-publishes-a-new-version; unit test pins::tests::a_page_remembers_its_refresh_thread_once_the_first_refresh_made_it)

**DB-R25** WHEN a page pin is refreshed THE SYSTEM SHALL give the run a host prompt with the page's title, path and `refresh_note`, and "update the data, then call page_publish with the same path".
Proves: Unproven: vam-orchestrator card refresh prompt page
Status: met (VAM 2b W2: unit test card_refresh::tests::the_page_prompt_names_title_path_note_and_the_instruction)

**DB-R26** WHEN a tool card pin is refreshed THE SYSTEM SHALL run in the pin's `space_id` on a new thread, with a host prompt naming the tool and the stored arguments.
Proves: Unproven: vam-orchestrator card refresh prompt tool card
Status: met (VAM 2b W2: unit test card_refresh::tests::the_tool_card_prompt_names_the_tool_and_the_stored_arguments)

**DB-R27** WHEN a refresh run starts THE SYSTEM SHALL apply the existing check that the owner may still use the agent, and on refusal set `refresh_state` to `failed` with `refresh_error` "agent no longer available".
Proves: Unproven: vam-orchestrator card refresh agent access
Status: met (VAM 2b W2: integration test pin_refresh_api::an_agent_the_owner_may_no_longer_use_fails_the_pin_and_answers_the_start_refusal)

**DB-R28** WHEN a refresh run reaches 5 minutes THE SYSTEM SHALL stop it.
Proves: Unproven: vam-orchestrator card refresh max run time
Status: met (VAM 2b W2: unit test api::pin_refresh::tests::the_refresh_spec_stops_at_five_minutes_and_keeps_that_after_the_budgets_resolve (the existing active-time sweep enforces it))

**DB-R29** WHEN a page refresh run publishes the same path THE SYSTEM SHALL set `refresh_state` to `idle` and `refreshed_at`, and change the pins `ETag`.
Proves: refreshing-a-pinned-card-starts-a-run-that-publishes-a-new-version
Status: met (VAM 2b W2: scenario refreshing-a-pinned-card-starts-a-run-that-publishes-a-new-version; unit test pins::tests::a_publish_by_the_refresh_run_settles_the_pin_and_a_later_failure_leaves_it_idle)

**DB-R30** WHEN a tool card refresh run posts a new card from the same tool THE SYSTEM SHALL point the pin at that newest `runId` and `callId`, copy its arguments, and set `refresh_state` to `idle` and `refreshed_at`.
Proves: Unproven: vam-orchestrator tool card refresh moves pin to newest call
Status: met (VAM 2b W2: unit test pins::tests::a_tool_card_refresh_moves_the_pin_to_the_newest_card_of_the_same_tool)

**DB-R31** WHEN a refresh run fails, is stopped, or ends without publishing (or, for a tool card, without a new card) THE SYSTEM SHALL set `refresh_state` to `failed` with a short host reason in `refresh_error`, keeping the last version.
Proves: a-refresh-that-does-not-publish-marks-the-pin-failed
Status: met (VAM 2b W2: scenario a-refresh-that-does-not-publish-marks-the-pin-failed; unit test pins::tests::each_way_a_refresh_run_ends_without_a_publish_has_its_host_reason)

**DB-R32** WHEN a tool refuses runs that have a source (for example `notifications_list`) THE SYSTEM SHALL refuse it in a `card_refresh` run too.
Proves: Unproven: vam-orchestrator card refresh is a non-person run
Status: met (VAM 2b W2: unit test notifications_tool::tests::a_card_refresh_run_is_refused_like_any_run_with_a_source)

**DB-R33** WHEN an agent's schedule runs republish a page THE SYSTEM SHALL keep their `broker:` source and not count them in the card cap.
Proves: Unproven: vam-orchestrator card cap ignores broker runs
Status: met (VAM 2b W2: unit tests pins::tests::the_card_cap_counts_only_this_pins_card_refresh_runs and a_schedule_run_that_republishes_keeps_its_source_and_never_settles_a_pin)

**DB-R34** WHEN the app routes are built THE SYSTEM SHALL add `/dashboard` to `src/routes/AppRoutes.tsx` inside the signed-in layout.
Proves: the-dashboard-shows-pinned-tiles-in-their-sizes
Status: met (Squrell-App PR 86, e2e/dashboard.spec.ts 4 of 4 with vamd mocked + unit tests; VAM routes in 2b W1/W2)

**DB-R35** WHEN a `PageCard` or a `SkillCard` shows in the chat view THE SYSTEM SHALL show a Pin button that sends `POST /v1/pins`.
Proves: pinning-a-card-from-chat-adds-it-to-the-dashboard
Status: met (Squrell-App PR 86, e2e/dashboard.spec.ts 4 of 4 with vamd mocked + unit tests; VAM routes in 2b W1/W2)

**DB-R36** WHEN `/dashboard` shows pins THE SYSTEM SHALL lay them in a grid with S 1×1, M 2×1 and L 2×2.
Proves: the-dashboard-shows-pinned-tiles-in-their-sizes
Status: met (Squrell-App PR 86, e2e/dashboard.spec.ts 4 of 4 with vamd mocked + unit tests; VAM routes in 2b W1/W2)

**DB-R50** WHEN the person drags a tile to a new place THE SYSTEM SHALL save the new order with `PUT /v1/pins/order`.
Proves: reordering-pins-needs-every-pin-once; Unproven: Squrell-App dashboard drag sends order
Status: met (Squrell-App PR 86, e2e/dashboard.spec.ts 4 of 4 with vamd mocked + unit tests; VAM routes in 2b W1/W2)

**DB-R37** WHEN a tile's menu changes its size THE SYSTEM SHALL send `PATCH /v1/pins/{pin_id}`.
Proves: the-dashboard-shows-pinned-tiles-in-their-sizes
Status: met (Squrell-App PR 86, e2e/dashboard.spec.ts 4 of 4 with vamd mocked + unit tests; VAM routes in 2b W1/W2)

**DB-R38** WHEN a tile is off screen THE SYSTEM SHALL not mount its frame.
Proves: Unproven: Squrell-App dashboard off-screen tiles not mounted
Status: met (Squrell-App PR 86, e2e/dashboard.spec.ts 4 of 4 with vamd mocked + unit tests; VAM routes in 2b W1/W2)

**DB-R39** WHEN a page or tool card tile shows THE SYSTEM SHALL draw a host strip above it with the agent, "made by an agent" and "updated N min ago".
Proves: the-dashboard-shows-pinned-tiles-in-their-sizes
Status: met (Squrell-App PR 86, e2e/dashboard.spec.ts 4 of 4 with vamd mocked + unit tests; VAM routes in 2b W1/W2)

**DB-R51** WHEN a page or tool card tile shows THE SYSTEM SHALL put a Refresh button in its host strip that sends `POST /v1/pins/{pin_id}/refresh`.
Proves: the-dashboard-shows-pinned-tiles-in-their-sizes
Status: met (Squrell-App PR 86, e2e/dashboard.spec.ts 4 of 4 with vamd mocked + unit tests; VAM routes in 2b W1/W2)

**DB-R52** WHEN a page or tool card tile shows THE SYSTEM SHALL give its host strip a menu with open in chat and unpin.
Proves: the-dashboard-shows-pinned-tiles-in-their-sizes
Status: met (Squrell-App PR 86, e2e/dashboard.spec.ts 4 of 4 with vamd mocked + unit tests; VAM routes in 2b W1/W2)

**DB-R40** WHEN `/dashboard` is open THE SYSTEM SHALL poll `GET /v1/pins` every 30 s with `If-None-Match` and show a new version when it arrives.
Proves: Unproven: Squrell-App dashboard polls with etag
Status: met (Squrell-App PR 86, e2e/dashboard.spec.ts 4 of 4 with vamd mocked + unit tests; VAM routes in 2b W1/W2)

**DB-R41** WHEN `/dashboard` opens THE SYSTEM SHALL send `POST /v1/pins/{pin_id}/refresh` once per stale tile, a stale tile being a page or tool card tile last updated over 30 minutes ago.
Proves: a-stale-tile-refreshes-when-the-dashboard-opens
Status: met (Squrell-App PR 86, e2e/dashboard.spec.ts 4 of 4 with vamd mocked + unit tests; VAM routes in 2b W1/W2)

**DB-R42** WHEN a page or tool card tile shows THE SYSTEM SHALL offer exactly the controls Refresh, open in chat and unpin, and no control that sets a refresh interval.
Proves: Unproven: Squrell-App dashboard tile control list (unit test asserts the exact set)
Status: met (Squrell-App PR 86, e2e/dashboard.spec.ts 4 of 4 with vamd mocked + unit tests; VAM routes in 2b W1/W2)

**DB-R43** WHEN a refresh is refused or a pin is `failed` THE SYSTEM SHALL keep the last version with its age and show why ("busy, try again" for `space_busy`, the reason for `refresh_cap` and `refresh_error`).
Proves: a-refresh-that-does-not-publish-marks-the-pin-failed
Status: met (Squrell-App PR 86, e2e/dashboard.spec.ts 4 of 4 with vamd mocked + unit tests; VAM routes in 2b W1/W2)

**DB-R44** WHEN an Inbox tile shows THE SYSTEM SHALL list pending approvals from `GET /v1/approvals`.
Proves: the-inbox-tile-lists-pending-approvals
Contract: GET /v1/approvals, 200 (used as is)
Status: met (Squrell-App PR 86, e2e/dashboard.spec.ts 4 of 4 with vamd mocked + unit tests; VAM routes in 2b W1/W2)

**DB-R45** WHEN the person clicks an approval in the Inbox tile THE SYSTEM SHALL open its thread.
Proves: the-inbox-tile-lists-pending-approvals
Status: met (Squrell-App PR 86, e2e/dashboard.spec.ts 4 of 4 with vamd mocked + unit tests; VAM routes in 2b W1/W2)

**DB-R46** WHEN a tool card pin comes back with no `toolCard` THE SYSTEM SHALL show "no longer available" with Unpin.
Proves: Unproven: Squrell-App dashboard tool card gone
Status: met (Squrell-App PR 86, e2e/dashboard.spec.ts 4 of 4 with vamd mocked + unit tests; VAM routes in 2b W1/W2)

## Scenarios (all active)

VAM `e2e/scenarios/` (process):
- `pinning-a-page-puts-it-on-the-dashboard-list`
- `pinning-the-same-page-twice-is-refused`
- `a-skill-tool-card-is-pinned-with-its-arguments`
- `reordering-pins-needs-every-pin-once`
- `unpinning-leaves-the-page`
- `refreshing-a-pinned-card-starts-a-run-that-publishes-a-new-version`
- `a-fifth-refresh-in-an-hour-is-refused`
- `a-refresh-that-does-not-publish-marks-the-pin-failed`
- `a-refresh-while-the-space-is-busy-is-refused`

Squrell-App `e2e/dashboard.spec.ts`, Desktop Web, vamd mocked:
- `pinning-a-card-from-chat-adds-it-to-the-dashboard`
- `the-dashboard-shows-pinned-tiles-in-their-sizes`
- `a-stale-tile-refreshes-when-the-dashboard-opens`
- `the-inbox-tile-lists-pending-approvals`

## Spec changes

| date | requirement | class | approved by | PR | note |
|---|---|---|---|---|---|
| 2026-12-08 | DB-R34 | B | coordinator for Roshan 22:21Z (matches his 18:47Z note: the dashboard keeps the left sidebar and app chrome) | none (docs) | add a "Dashboard" entry in the left sidebar that goes to `/dashboard`; the dashboard's "open" for a page opens the page side panel (2a PG-R32) on its origin thread |
| 2026-12-09 | Page JSON | A | coordinator (approved default, Roshan thread) | 2b W1 | `Page` takes `originThreadId` (from `pages.origin_thread_id`) so the dashboard's "open in chat" (DB-R52) opens the page's origin thread with the page side panel; documented in OpenAPI `Page` |
| 2026-12-09 | DB-R18 | A | coordinator (approved default, Roshan thread; design question 9) | 2b W2 | the refresh route accepts a call with no `Idempotency-Key` and does not dedupe it; the app always sends one |
| 2026-12-09 | DB-R27 | A | coordinator (approved default, Roshan thread; design question 10) | 2b W2 | when the agent access check refuses at refresh, the route answers `start_run`'s refusal (403 `agent_access_required`, 404 for a hidden agent) and the pin is `failed` with "agent no longer available" |
| 2026-12-26 | DB-R5, DB-R12, DB-R37, DB-R47 | B | coordinator for Roshan, 2026-12-26 19:43Z (AH3 spec, `spec/features/app-home/3-widget-sizes.md` in Squrell-App) | AH3 | `cols` (1 to 4) and `rows` (1 to 3) join `size` on a pin. Every write fills all three and `size` is the nearest old name (AH-R300 to AH-R303). |
| 2026-12-26 | DB-R36 | B | coordinator for Roshan, 2026-12-26 19:43Z (AH3 spec, `spec/features/app-home/3-widget-sizes.md` in Squrell-App) | AH3 | The app draws a widget `cols` wide and `rows` tall on a grid of 4 or 2 columns (AH-R200, AH-R201, AH-R315). |
| 2026-12-26 | DB-R39, DB-R42, DB-R51, DB-R52 | B | coordinator for Roshan, 2026-12-26 (AH2 spec, `spec/features/app-home/2-clean-dashboard.md` in Squrell-App) | AH2 | A widget has no host bar and no label. Its controls show when it is pointed at, with the keyboard, or in Edit. |
| 2026-12-26 | DB-R43 | B | coordinator for Roshan, 2026-12-26 (AH2 spec, `spec/features/app-home/2-clean-dashboard.md` in Squrell-App) | AH2 | A failed update shows a warning on the widget that stays until the next good one. |
| 2026-12-26 | DB-R50 | B | coordinator for Roshan, 2026-12-26 (AH2 spec, `spec/features/app-home/2-clean-dashboard.md` in Squrell-App) | AH2 | A widget also moves from its menu, and in Edit. |
| 2026-12-26 | DB-R1 | B | coordinator for Roshan, 2026-12-26 19:50Z (AH4 spec, `spec/features/app-home/4-named-dashboards.md` in Squrell-App) | AH4 | Pins also have `dashboard_id` (default `main`) and `sidebar_position`, and there is a table `dashboards` (AH-R400). |
| 2026-12-26 | DB-R2, DB-R48 | B | coordinator for Roshan, 2026-12-26 19:50Z (AH4 spec, `spec/features/app-home/4-named-dashboards.md` in Squrell-App) | AH4 | A new pin can name its dashboard, the sidebar and its number in each order. Without them it goes to the end of the main dashboard, and an app also to the end of the sidebar (AH-R402). |
| 2026-12-26 | DB-R12 | B | coordinator for Roshan, 2026-12-26 19:50Z (AH4 spec, `spec/features/app-home/4-named-dashboards.md` in Squrell-App) | AH4 | `PATCH` also takes `dashboardId` and `sidebar`. It never removes a pin (AH-R403). |
| 2026-12-26 | DB-R13 | B | coordinator for Roshan, 2026-12-26 19:50Z (AH4 spec, `spec/features/app-home/4-named-dashboards.md` in Squrell-App) | AH4 | With `list: "sidebar"` the order is that of the sidebar and names every pin in it (AH-R404). |
| 2026-12-26 | DB-R41 | B | coordinator for Roshan, 2026-12-26 19:50Z (AH4 spec, `spec/features/app-home/4-named-dashboards.md` in Squrell-App) | AH4 | Only the open dashboard refreshes, each stale widget at most once until the person leaves the dashboard page (AH-R413). |
| 2026-12-30 | DB-R17 | B | Roshan 2026-12-30 04:20Z | | A pin of a moved app starts no run (TA-R23). From `team-apps/1-own-place.md`. |
| 2026-12-30 | DB-R2, DB-R4 | B | coordinator for Roshan | | A person with a level on an app may pin it (TA-R70). In the design |
| 2026-12-30 | DB-R17 | B | coordinator for Roshan | | A colleague's pin is not refreshed by an agent (TA-R74). Follows from TA-R23 |
