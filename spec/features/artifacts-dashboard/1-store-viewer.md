---
feature: artifacts-dashboard
code: PG
lane: feat/artifacts-dashboard
phase: 2a
title: Pages store and viewer
status: shipped
shipped_at: 2026-12-09
verified_at: 2026-12-09 (all requirements met; PG-R47 delivered by lane 4 AP-R35, met in VAM PR 370)
approved_by: Roshan 2026-12-08 09:05Z (all design recommendations and the Blocks research); spec checked by the coordinator on his behalf
approved_at: 2026-12-08T09:50Z
design: design/pages-artifacts-dashboard.md on feat/artifacts-dashboard (sections 2, 3 pages and page_versions, 4 less pins, 5, 6, 8 phase 1, 9); scope https://claude.ai/artifact/PbQ5RYeWmLjGpPbu3YfmuK
tracker: https://claude.ai/artifact/CF1jcYoZCJuyuKh6TQWMMB
repos:
  - VAM           # page_publish, pages tables, page manifests, page routes, card event
  - Squrell-App   # /pages/:pageId viewer, PageCard and Open tile in chat
new_routes:
  - GET /v1/pages
  - GET /v1/pages/{id}
  - GET /v1/pages/{id}/versions
  - GET /v1/pages/{id}/assets/{*path}
  - DELETE /v1/pages/{id}
changed_routes: []
owner_approval: Roshan 2026-12-08 09:05Z (all design recommendations)
depends_on_specs:
  - page-protocol-2-page-protocol.md (1b): cleaner, CleanPage, PageFrame, runtime, bridge v1, print.
  - page-protocol-3-blocks-compiler.md (1c): cards are `page.blocks`, checked at publish, rendered at GET.
  - page-apps-1-page-apps.md (lane 4, code AP): which snapshot an app page renders with.
locked_decisions_relied_on:
  - Pinned cards are written in Blocks and compiled by lane 1 at publish; documents and decks stay HTML (Roshan, 8 Dec 07:36Z).
  - A page shows only content lane 1 cleaned; the frame has no network (design section 5).
  - The `show` tool and `SHOW_JIGS` stay unchanged (`vam-spec/src/outbox.rs:62`); Jig unchanged.
  - Answers recommended in design questions 4 and 5: keep the newest 20 versions; the owner is the person whose run made the page.
---

# 2a: Pages store and viewer

Notes: line numbers are VAM `193165b`. "Newest turn commit" is the newest complete one of the run's Space (`turn_commit.rs:1-20`).

## Intent

An agent can publish a card (Blocks) or a document or deck (HTML) from its workspace. vamd checks it
with lane 1, freezes a copy as a version, and posts a card in chat. The owner can open any version
again in a viewer and print it, all served with no VM.

## Out of scope

- Pins, `/dashboard`, pinned tool cards, Inbox tile, card refresh runs (2b).
- Kind `app` and actions (lane 4); sharing (lane 3); a guest file RPC, server PDF, outside assets (Later).

## Requirements

Withdrawn: PG-R41 (folded into PG-R23, PG-R46, PG-R47), PG-R42 (duplicate of BK-R53), PG-R43

**PG-R1** WHEN the builtin tool list is built THE SYSTEM SHALL offer host tool `page_publish` with
`path`, `kind`, `title`, `size`, `refresh`, `show` as in design 4, side effect MUTABLE_LOCAL, no ask.
Proves: Unit tests: page_publish::tests::the_tool_spec_is_a_mutable_local_host_tool_with_the_design_inputs
Status: met

**PG-R2** WHEN `page_publish` names a file not in the newest turn commit, or that copy cannot be read,
THE SYSTEM SHALL answer `page_not_saved` (with the reason) and store nothing.
Proves: a-page-written-in-the-same-step-is-not-saved
Note: unit test page_publish::tests::a_file_not_in_the_newest_commit_is_not_saved_and_stores_nothing also proves it. The e2e mock now takes `alsoToolCalls` (a second call in the same reply), so the write and the publish share one round.
Status: met

**PG-R3** WHEN `path` leaves the workspace or is not a file THE SYSTEM SHALL answer `page_not_found_in_workspace`.
Proves: Unit tests: page_publish::tests::the_path_is_normalised_and_cannot_leave_the_workspace; a_file_not_in_the_newest_commit_is_not_saved_and_stores_nothing (a folder)
Status: met

**PG-R4** WHEN `kind` is `app` or unknown THE SYSTEM SHALL answer `kind_not_supported`.
Proves: Unit tests: page_publish::tests::app_and_unknown_kinds_are_not_supported_and_a_card_is_accepted
Status: met

**PG-R5** WHEN `title` is not 1 to 120 chars THE SYSTEM SHALL refuse the call with a tool error naming the field.
Proves: Unit tests: page_publish::tests::bad_fields_are_tool_errors_naming_the_field
Status: met

**PG-R6** WHEN a run makes an 11th publish within a minute THE SYSTEM SHALL answer `rate_limited`.
Proves: Unit tests: page_publish::tests::rate_ten_publishes_a_minute_per_run; rate_the_eleventh_publish_in_a_minute_answers_rate_limited_and_stores_nothing
Status: met

**PG-R7** WHEN `page_publish` reads files for a document or deck THE SYSTEM SHALL read only the entry HTML file and the assets it names.
Proves: an-agent-publishes-a-document-and-the-owner-reads-it-back
Status: met

**PG-R44** WHEN `page_publish` reads files for a Blocks page THE SYSTEM SHALL read only `page.blocks`, `page.json` if present, the snapshot file named in `page.json` (for a card with none named, `snapshot.json` beside `page.blocks` if present) and the assets it names.
Proves: an-agent-publishes-a-blocks-card-and-the-card-event-names-the-page; unit tests: page_publish::tests::blocks_reads_only_the_listed_files, blocks_reads_the_card_from_an_image_copy (microVM)
Status: met

**PG-R8** WHEN `kind` is `card` THE SYSTEM SHALL compile `path` with the lane 1 Blocks compiler.
Proves: an-agent-publishes-a-blocks-card-and-the-card-event-names-the-page
Status: met

**PG-R9** WHEN `kind` is `document` or `deck` THE SYSTEM SHALL check the HTML with the lane 1 cleaner.
Proves: an-agent-publishes-a-document-and-the-owner-reads-it-back
Status: met

**PG-R10** WHEN lane 1 refuses the page THE SYSTEM SHALL answer `page_refused: <lane 1 reason>` and store nothing.
Proves: a-refused-page-is-not-stored
Status: met

**PG-R11** WHEN a named asset is missing or of a type lane 1 refuses THE SYSTEM SHALL answer `asset_missing: <path>` or `asset_type: <path>`; the type is decided by the file's magic bytes against lane 1's allow-list, not by its name.
Proves: a-refused-page-is-not-stored
Status: met

**PG-R12** WHEN a version would have over 40 assets or 20 MiB, or a Space a 201st page, THE SYSTEM SHALL refuse it (`too_large`).
Proves: Unit tests: page_publish::tests::caps_a_version_over_forty_assets_or_twenty_mib_is_too_large; caps_a_space_holds_two_hundred_pages
Status: met

**PG-R13** WHEN a document or deck passes THE SYSTEM SHALL write the clean HTML as `index.html` and the assets as chunks in the shared content store.
Proves: an-agent-publishes-a-document-and-the-owner-reads-it-back
Status: met

**PG-R45** WHEN a Blocks page passes THE SYSTEM SHALL store `page.blocks`, `page.json` if present, the snapshot file read under PG-R44 and the named assets as chunks in the shared content store, and store no pre-rendered HTML.
Note: for kind `app` (lane 4) AP-R6 leaves the snapshot file out of the version; PG-R47 covers its render.
Proves: an-agent-publishes-a-blocks-card-and-the-card-event-names-the-page
Status: met

**PG-R14** WHEN vamd starts THE SYSTEM SHALL delete any page manifest with no row (the manifest is written first).
Proves: Unit tests: page_publish::tests::orphan_a_page_manifest_with_no_row_is_deleted_at_start
Status: met

**PG-R15** WHEN vamd starts THE SYSTEM SHALL create `pages` and `page_versions` as in design section 3.
Proves: Unit tests: pages::tests::pages_tables_exist_with_the_design_columns
Status: met

**PG-R16** WHEN a path is published first in a Space THE SYSTEM SHALL add a `pages` row with a `pg_` id,
owner, Space and agent taken from the leased run, never from the arguments.
Proves: an-agent-publishes-a-document-and-the-owner-reads-it-back
Status: met

**PG-R17** WHEN the same `(spaceId, path)` is published again THE SYSTEM SHALL add version n+1, set `current_version`, and never reuse a number.
Proves: publishing-the-same-path-again-adds-a-version
Status: met

**PG-R18** WHEN a page has more than 20 versions THE SYSTEM SHALL drop the oldest row and delete its manifest file.
Proves: Unit tests: pages::tests::past_twenty_versions_the_oldest_row_goes_and_its_number_is_not_reused; page_publish::tests::prune_past_twenty_versions_drops_the_oldest_row_and_its_manifest_file
Status: met

**PG-R19** WHEN a version is added THE SYSTEM SHALL store `manifest_hash`, `source_manifest`, `run_id`,
`call_id`, `bytes_total`, `asset_count` and `clean_report`.
Proves: Unit tests: pages::tests::a_version_row_holds_every_stored_field; page_publish::tests::a_publish_stores_rows_a_manifest_a_receipt_line_and_one_card
Status: met

**PG-R20** WHEN a publish succeeds THE SYSTEM SHALL return `{pageId, version, kind, title}` and list
the call in the receipt with `pageId`, `version` and `manifestHash`. (changed by FA-R206)
Proves: an-agent-publishes-a-document-and-the-owner-reads-it-back
Status: met

**PG-R21** WHEN a publish succeeds with `show` true THE SYSTEM SHALL append an `outbox.card` event
`{source: "page", pageId, version, kind, title, size, card_id: "page:<pageId>"}`; with `show` false, none.
Proves: an-agent-publishes-a-document-and-the-owner-reads-it-back (card with show true); unit tests: page_publish::tests::a_publish_stores_rows_a_manifest_a_receipt_line_and_one_card (show true and false). The Blocks scenario (W4) adds kind card (card event with kind card and size m; show false adds none): an-agent-publishes-a-blocks-card-and-the-card-event-names-the-page; unit tests: page_publish::tests::blocks_a_card_stores_its_sources_and_no_html_and_the_get_renders_it, blocks_a_version_renders_from_its_own_snapshot.
Status: met

**PG-R22** WHEN the owner sends `GET /v1/pages` THE SYSTEM SHALL list their pages newest first, filtered by `spaceId` and `kind`, paged; bad query 400.
Proves: publishing-the-same-path-again-adds-a-version
Contract: GET /v1/pages, 200, 400
Status: met

**PG-R23** WHEN the owner sends `GET /v1/pages/{id}` THE SYSTEM SHALL return the page and the current or `?version=n` version with `html` and `assets`, from the content store with no VM.
Note: for a Blocks page `html` is rendered by lane 1's renderer at this GET (PG-R46, PG-R47).
Proves: an-agent-publishes-a-document-and-the-owner-reads-it-back (also `version.clean`, the CleanPage the frame mounts)
Contract: GET /v1/pages/{id}, 200, 404
Status: met

**PG-R46** WHEN `GET /v1/pages/{id}` returns a Blocks card version THE SYSTEM SHALL render its `html` with lane 1's renderer from the snapshot stored in that version.
Proves: an-agent-publishes-a-blocks-card-and-the-card-event-names-the-page
Contract: GET /v1/pages/{id}, 200
Status: met

**PG-R47** WHEN `GET /v1/pages/{id}` returns an app page version THE SYSTEM SHALL render its `html` with lane 1's renderer from the newest snapshot, as lane 4 (spec page-apps-1-page-apps.md, AP) defines it.
Depends on: lane 4 (kind `app`).
Proves: an-app-page-opens-with-its-newest-data-and-no-machine (unit tests: vam-orchestrator page_publish app render from HEAD, call state and empty state)
Contract: GET /v1/pages/{id}, 200
Status: met

**PG-R24** WHEN the owner sends `GET /v1/pages/{id}/versions` THE SYSTEM SHALL list `{version, createdAt, runId, bytesTotal}`.
Proves: publishing-the-same-path-again-adds-a-version
Contract: GET /v1/pages/{id}/versions, 200, 404
Status: met

**PG-R25** WHEN the owner sends `GET /v1/pages/{id}/assets/{*path}` THE SYSTEM SHALL return the bytes
with an allow-listed `Content-Type` and `Cache-Control: private, immutable`; a type off the list 415.
Proves: an-agent-publishes-a-document-and-the-owner-reads-it-back
Contract: GET /v1/pages/{id}/assets/{*path}, 200, 404, 415
Status: met

**PG-R48** WHEN the owner sends `GET /v1/pages/{id}/assets/{*path}?version=n` THE SYSTEM SHALL return that asset from version n, the current version when `version` is absent, and 404 when the version or path is unknown.
Proves: Unit tests: tests/pages_api_tests.rs assets_read_by_version_and_the_current_one_by_default
Contract: GET /v1/pages/{id}/assets/{*path}, 200, 404
Status: met

**PG-R26** WHEN the owner sends `DELETE /v1/pages/{id}` THE SYSTEM SHALL drop the page, its versions and manifests, with 204.
Proves: deleting-a-page-removes-its-versions
Contract: DELETE /v1/pages/{id}, 204, 404
Status: met

**PG-R27** WHEN a caller who is not the owner uses any page route THE SYSTEM SHALL answer 404, as for a missing page.
Proves: a-page-another-member-owns-reads-as-missing
Contract: GET /v1/pages/{id}, 404
Status: met

**PG-R49** WHEN an App key calls any page route THE SYSTEM SHALL answer 403 from the existing allowlist.
Proves: Unit tests: tests/apps_api.rs an_app_key_reads_its_own_app_and_is_refused_everywhere_else (page routes) and the route sweep
Contract: GET /v1/pages/{id}, 403
Status: met

**PG-R50** WHEN a caller without scope `runs:write` calls any page route THE SYSTEM SHALL refuse it as the existing scope check does.
Proves: Unit tests: tests/pages_api_tests.rs a_key_without_runs_write_is_refused_on_every_page_route
Status: met

**PG-R28** WHEN retention erases an App Space (`app_retention.rs:362`) THE SYSTEM SHALL delete its pages and versions.
Proves: Unit tests: pages::tests::app_erase_removes_the_spaces_pages_and_versions_only
Status: met

**PG-R29** WHEN the page side panel (PG-R32) opens a document or deck THE SYSTEM SHALL fetch HTML and assets with
the user's token and turn assets into `data:` URLs.
Proves: a-document-opens-in-the-viewer-and-prints; a-deck-opens-in-the-viewer
Status: met (Squrell-App PR 83, e2e/pages.spec.ts 3 of 3 + unit tests)

**PG-R30** WHEN the user presses Print in the page side panel THE SYSTEM SHALL send bridge `print` so the page prints with its own `@media print`.
Depends on: 1a spike result (print). Proves: a-document-opens-in-the-viewer-and-prints
Status: met (Squrell-App PR 83, e2e/pages.spec.ts 3 of 3 + unit tests)

**PG-R31** WHEN chat gets a card event of kind `card` THE SYSTEM SHALL show a `PageCard` in a frame of
the page's size (S, M or L), in lane 1 tile mode (no runtime) when the card has no actions (PP-R57).
Proves: a-published-card-shows-in-chat-in-a-fixed-frame
Status: met (Squrell-App PR 83, e2e/pages.spec.ts 3 of 3 + unit tests)

**PG-R32** WHEN chat gets a card event of kind `document` or `deck` THE SYSTEM SHALL show an Open tile; WHEN the user clicks an Open tile or a page card in chat THE SYSTEM SHALL open the page in a side panel beside the chat (resizable, closable, the chat stays usable) and put `?page=<pageId>` in the URL. `/pages/:pageId` is only a deep link that renders the same panel content full width inside the signed-in layout, with the left sidebar kept.
Proves: a-document-opens-in-the-viewer-and-prints
Status: met (Squrell-App PR 83, e2e/pages.spec.ts 3 of 3 + unit tests)

**PG-R33** WHEN `size` is given on a non-card THE SYSTEM SHALL refuse the call with a tool error naming the field.
Proves: Unit tests: page_publish::tests::bad_fields_are_tool_errors_naming_the_field
Status: met

**PG-R34** WHEN `refresh` is over 1 000 chars THE SYSTEM SHALL refuse the call with a tool error naming the field.
Proves: Unit tests: page_publish::tests::bad_fields_are_tool_errors_naming_the_field
Status: met

**PG-R35** WHEN `page_publish` reads the entry file and its assets THE SYSTEM SHALL read from the directory on the process backend and through `walk_ext4_image` with an `only` list on microVMs.
Proves: Unit tests: page_publish::tests::a_page_read_only_list_on_an_image_reads_only_the_listed_files; a_page_on_an_image_that_cannot_be_published_is_not_saved_and_stores_nothing; vam-storage image_read::tests::a_memory_reader_reads_only_the_listed_files_under_its_caps
Status: met

**PG-R36** WHEN a page passes THE SYSTEM SHALL write one page manifest in the Space's manifest folder and no page bytes in SQLite.
Proves: an-agent-publishes-a-document-and-the-owner-reads-it-back; unit tests: page_publish::tests::a_stored_page_manifest_parses_for_the_sweep_and_reads_back
Status: met

**PG-R37** WHEN the page side panel opens a document or deck THE SYSTEM SHALL mount the lane 1 frame with the runtime and auto height.
Proves: a-document-opens-in-the-viewer-and-prints; a-deck-opens-in-the-viewer
Status: met (Squrell-App PR 83, e2e/pages.spec.ts 3 of 3 + unit tests)

**PG-R51** WHEN the user picks a slide in the side panel's deck view (go to slide) THE SYSTEM SHALL send bridge `slide {n}` to the frame (PP-R56).
Proves: a-deck-opens-in-the-viewer
Status: met (Squrell-App PR 83, e2e/pages.spec.ts 3 of 3 + unit tests)

**PG-R38** WHEN chat gets a card event whose `card_id` it already shows THE SYSTEM SHALL update that `PageCard` in place.
Proves: a-published-card-shows-in-chat-in-a-fixed-frame
Status: met (Squrell-App PR 83, e2e/pages.spec.ts 3 of 3 + unit tests)

**PG-R39** WHEN a page is published in an App Space THE SYSTEM SHALL set the page owner to the App owner.
Proves: Unit tests: page_publish::tests::owner_on_an_app_space_is_the_app_owner; pages::tests::two_owners_never_share_a_space_id (a Space has one owner, so a publish into an existing page needs no owner check)
Status: met

**PG-R40** WHEN a page version is pruned while the viewer has it open THE SYSTEM SHALL keep showing what the app already loaded, and show the current version on the next load.
Proves: Unproven (Squrell-App unit tests: pages viewer keeps loaded version after prune)
Status: met (Squrell-App PR 83, e2e/pages.spec.ts 3 of 3 + unit tests)

## Scenarios (all active)

VAM `e2e/scenarios/` (process):
- `an-agent-publishes-a-document-and-the-owner-reads-it-back`
- `a-page-written-in-the-same-step-is-not-saved`
- `a-refused-page-is-not-stored`
- `publishing-the-same-path-again-adds-a-version`
- `a-page-another-member-owns-reads-as-missing`
- `an-agent-publishes-a-blocks-card-and-the-card-event-names-the-page`
- `deleting-a-page-removes-its-versions`

Squrell-App `e2e/pages.spec.ts`, Desktop Web, vamd mocked:
- `a-published-card-shows-in-chat-in-a-fixed-frame`
- `a-document-opens-in-the-viewer-and-prints`
- `a-deck-opens-in-the-viewer`

## Spec changes

| date | requirement | class | approved by | PR | note |
|---|---|---|---|---|---|
| 2026-12-29 | PG-R20 (artifacts-dashboard) | B | coordinator 2026-12-29 12:30Z | #634 | The first publish of an app in a run also answers `companyRules` (FA-R206) |
| 2026-12-24 | PG-R20 | B | coordinator 2026-12-24 19:42Z (UA1 spec) | #526 | The publish answer for an app gains the optional `warnings` (UA-R5). |
| 2026-12-08 | PG-R29, PG-R30, PG-R32, PG-R37, PG-R51 | B | coordinator for Roshan (his message 18:47Z: open pages in a side panel beside the chat, like Claude, never replacing the app) | none (docs) | viewer becomes a side panel beside the chat; `/pages/:pageId` stays as a deep link inside the signed-in layout; 2b DB-R52 "open" uses the same panel; no route or data change |
| 2026-12-08 | PG-R23 | A | coordinator for Roshan (18:56Z) | this PR | `GET /v1/pages/{id}` returns `version.clean` (the lane 1 CleanPage) beside `html`, and the page manifest stores `clean.json` beside `index.html`: PageFrame takes a CleanPage, not an HTML string (workstream question 1) |
| 2026-12-08 | PG-R22 | A | W1 agent, within the approved route set | this PR | the `pages` table carries an internal `seq` column (not in the design list) so the list is exactly newest first and paged by a one-number cursor; no field or route change |
| 2026-12-08 | PG-R44, PG-R45, PG-R46 | A | W4 agent, within the approved workstream defaults (question 5) | this PR | a Blocks version's manifest holds `blocks/page.blocks`, `blocks/page.json`, `blocks/snapshot.json` (whatever name `page.json` gave it) and `assets/<path>`; the catalog digest is kept in `clean_report` as `{catalogDigest, warnings}` for a card (an array for a document); publish runs `check` and a trial render with the default theme (refusals are `page_refused`), GET re-checks the stored sources (the checker is pure) and renders with the node theme and the clock; `version.clean` is the rendered CleanPage |
| 2026-12-24 | PG-R23, PG-R46, PG-R47 | B | Roshan 2026-12-24 09:45Z | | The owner's 503 on `GET /v1/pages/{id}` gains the optional `reason` (AR-R4 to AR-R8 of app repairs (`app-repairs/1-app-repairs.md`)). |
| 2026-12-26 | PG-R33 | B | coordinator for Roshan, 2026-12-26 19:43Z (AH3 spec, `spec/features/app-home/3-widget-sizes.md` in Squrell-App) | AH3 | An app has a size too, and an update without a size keeps the one the page has (AH-R305, AH-R306). |
