# Workstream: artifacts-dashboard (Pages lane 2)

```yaml
status: active
slug: artifacts-dashboard
current_phase: 2a
design_docs:
  - design/pages-artifacts-dashboard.md
```

Design: `design/pages-artifacts-dashboard.md`. Plan: https://claude.ai/artifact/CF1jcYoZCJuyuKh6TQWMMB

## Goal

An agent publishes a card (Blocks) or a document or deck (HTML) from its workspace; vamd checks it
with lane 1, freezes a copy as a version and posts a card in chat; the owner reopens any version in a
side panel beside the chat and prints it, all served with no VM (2a). Then pins, `/dashboard`,
pinned tool cards, the Inbox tile and card refresh runs (2b).

## Out of scope

- Kind `app` and actions (lane 4); sharing (lane 3); a guest file RPC, server PDF, outside assets (Later).

## Locked decisions

1. Pinned cards are written in Blocks and compiled by lane 1 at publish; documents and decks stay HTML (Roshan, 8 Dec 07:36Z).
2. A page shows only content lane 1 cleaned; the frame has no network (design section 5).
3. The `show` tool and `SHOW_JIGS` stay unchanged (`vam-spec/src/outbox.rs:62`); Jig unchanged.
4. Newest 20 versions kept; the owner is the person whose run made the page (design questions 4, 5).
5. The viewer is a side panel beside the chat (`?page=<pageId>`); `/pages/:pageId` is only a deep link inside the signed-in layout (spec changes row, 2026-12-08).

## Status legend

- `[ ]` not started
- `[~]` in progress
- `[x]` done (code + tests, or merged)

## Phases

### Done phases

| Phase | Name | Done |
|---|---|---|

### Phase 2a — Pages store and viewer

**Goal:** `page_publish` (documents and decks first, Blocks cards last), the `pages` and
`page_versions` tables with page manifests in the shared CAS, the five page routes, the `outbox.card`
page event, and in Squrell-App the Open tile, `PageCard` and the page side panel with Print and go to
slide.  
**Status:** breakdown written 2026-12-08, not approved.  
**Depends on:** lane 1 1b (merged into this lane at `6f25179`: `vam-page`, `page_clean.rs`,
`spec/page/runtime.js`, `bridge.schema.json`, Squrell-App `src/pageframe/`); lane 1 1c Blocks
compiler (`vam_spec::blocks::{check, render}`, feature `blocks`) for W4 only, not yet built
(`feat/page-protocol` at `fa99df0` has 1c W1, the trial, only).  
**Spec:** `spec/features/artifacts-dashboard/1-store-viewer.md` (approved 2026-12-08 09:50Z; PG-R1 to
PG-R51, withdrawn R41 to R43).  
**Plan:** not approved (breakdown below).  
**Waits on this phase:** lanes 3 and 4 and lane 5 group B need the store and `GET /v1/pages/{id}`:
both land in W1.  
**Exit:** every wave merged with CI green; the 10 scenarios below `active` and green (7 VAM process
in the wave PRs' `CI:` runs, 3 Squrell-App titles strict-green in `E2E_SPECS`); every PG-R
`Status: met` (PG-R47 delivered by lane 4's AP-R35).

**Code map** (VAM `6f25179`, Squrell-App `efdc6a9`)

VAM:
- Builtin tool list (guest): `crates/vam-runtime/src/skills.rs:890-905` `boot_candidate_tools`; the
  host-exec pattern is `notifications_list_tool_spec` (`:543`). Host catalog entry pattern:
  `notifications_tool.rs:44` `catalog_entry`, pushed at `security.rs:5844` and `manager.rs:1391`.
  Internal adapter list `effect_path.rs:61` `is_internal_adapter`. Dispatch in `host_tools.rs:854-880`
  (run, owner, Space from the leased run, never the arguments; `trajectory::emit_guest_tool_outcome`).
  A `vam-runtime` change is a guest change: `lane=yes`.
- Cleaner: `crates/vam-page/src/lib.rs:157` `clean(entry, &dyn FileSource, &CleanOptions)`,
  `CleanPage` `:135` (format, title, lang, css, body, assets with sha256 and mime, fonts, actions,
  warnings), default caps `:62` (40 assets, 20 MiB: the same as PG-R12's version caps).
  `orchestrator/src/page_clean.rs:72` `clean_from_head` reads the workspace **HEAD**, not a named turn
  commit, and only through the CAS: 2a adds a `FileSource` over a given turn commit (process: its
  manifest; microVM: the commit's private image copy) and keeps `run_guarded`.
- Newest turn commit: `turn_commit.rs:692` `last_complete_turn_commit`, `:719` `..._for_run`; there is
  no per-Space query yet (spec note: newest complete commit of the run's Space). Image commits store
  an image token, not a manifest (`turn_commit.rs:213`, `:368`); the copy is read lazily.
- Reads: `vam-storage/src/workspace_read.rs:136` `read_workspace_file_from_head` (manifest lookup and
  chunk join; needs a variant for a given manifest hash); `image_read.rs:528` `walk_ext4_image`,
  `:600` `TreeWriter::new(root, only)` (the only-list precedent). The cleaner discovers asset names
  only after reading the entry, so an image read is two passes (entry, then the named assets).
- CAS and GC: `config.rs:50` `manifests_dir(workspace)`; `gc.rs:39-64` reads **every** file in it as
  a `MerkleManifest` (a page manifest that does not parse aborts GC; names starting `.` are skipped).
  No other code lists that folder, so a page manifest is safe from turn-copy pruning
  (`workspace.rs:1090` prunes only `turns/`).
- Schema init: `workflow.rs:695` (`node_theme::initialize_schema` pattern); no migrations folder.
- Card event: `outbox.rs:438` `append_card_event`, host card precedent `delegation.rs:1833`
  (`source: host`, own `card_id`, no guest rate). Events type `events.rs:28`.
- Receipt facts: `receipt.rs:370-403` (`MemoryFacts` pattern for a per-run tool fact list).
- Routes: router `api/mod.rs:248`; App key allowlist `api/auth.rs:308` (default deny: page routes
  are 403 to an App key with no allowlist row; PG-R49 is a test only). Scope check pattern in
  `api/node_theme.rs`. `docs/api/openapi.yaml` (theme at `:544`), TS SDK regen
  (`sdk/typescript npm run gen`, CI "Types match"), route sweep `tests/apps_api.rs:809`.
- Retention: `app_retention.rs:324` `erase_space_rows` (PG-R28 adds the page rows);
  `remove_space_tree_in` (`:361`) already removes the Space's manifest folder.
- e2e: `identity-request` matches JSON fields, `remember`, response `headers` and `bodySha256`
  (`e2e/README.md:478-490`), so the asset route is testable. World piece pattern
  `e2e/world/agent-reads-notifications.yaml`.

Squrell-App:
- Signed-in layout routes `src/routes/AppRoutes.tsx:144-225` (`/pages/:pageId` goes here).
- Chat: `src/components/dashboard/DashboardChatView.tsx` (2283 lines; `SkillCard` at `:1111`,
  `JourneySheet` at `:2275`). `JourneySheet` is a `fixed inset-0` overlay (`JourneySheet.tsx:122`), so it
  cannot be the side panel as is (the chat must stay usable); reuse its header and close styling
  only. No resizable split panel exists in the app.
- `src/utils/outbox.ts:146-158` `outboxFromEvent` / `mergeOutbox` (`card_id` replaces in place);
  `source: "page"` is a new branch beside `tool` and `host`.
- `src/pageframe/PageFrame.tsx:19` handle has `print()` only (no go to slide); props `tile`,
  `tileSize`, `readOnly`; `frameDocument.ts:25` `assetUrls` takes `data:image/*` or `blob:` URLs.
  `PageFrame` takes a `CleanPage` (`types.ts:6`), not an HTML string (open question 1).
- e2e: `e2e/page-frame.spec.ts` + `e2e/fixtures/pageFrameMock.ts` (`PAGE_FRAME_STRICT=1` pending
  pattern); `E2E_SPECS` in `.github/workflows/pr-tests.yml:26`. Squrell-App is private: each PR run
  is billed.

**Scenario delta** (from the spec's "Scenarios to add"; no existing scenario's `guards` cover the
files 2a adds, none is changed or retired)

| Scenario | Change | Layer | Given | PG ids | Why |
|---|---|---|---|---|---|
| `an-agent-publishes-a-document-and-the-owner-reads-it-back` | new | process | `agent-that-publishes-pages` (new piece), fixture `report.html` + `chart.png` | R7, R9, R13, R16, R20, R21, R23, R25, R36 | the phase's exit for documents |
| `a-page-written-in-the-same-step-is-not-saved` | new | process | same | R2 | publish reads the newest turn commit |
| `a-refused-page-is-not-stored` | new | process | same | R10, R11 | lane 1 refusal and asset checks store nothing |
| `publishing-the-same-path-again-adds-a-version` | new | process | same | R17, R22, R24 | versions and list |
| `a-page-another-member-owns-reads-as-missing` | new | process | same, plus `org-member` | R27 | owner-only reads |
| `deleting-a-page-removes-its-versions` | new | process | same | R26 | delete |
| `an-agent-publishes-a-blocks-card-and-the-card-event-names-the-page` | new | process | same, fixture `page.blocks` + `snapshot.json` | R8, R21, R44, R45, R46 | Blocks cards (last wave) |
| `a-published-card-shows-in-chat-in-a-fixed-frame` | new | Squrell-App e2e, Desktop Web, vamd mocked | thread mock with an `outbox.card` page event of kind `card` | R31, R38 | card in chat |
| `a-document-opens-in-the-viewer-and-prints` | new | Squrell-App e2e, mocked | thread mock with a `document` page event; `GET /v1/pages/{id}` and asset mocks | R29, R30, R32, R37 | side panel and print |
| `a-deck-opens-in-the-viewer` | new | Squrell-App e2e, mocked | thread mock with a `deck` page event | R29, R37, R51 | deck view, go to slide |

Sketches (given / when / then; the wave 0 agent writes the YAML and Playwright, the wave may not edit
a `then`):

- **document read back.** Given the agent. When chat step 1: the mock calls `write_file` for
  `report.html` (one `<img src="chart.png">`, a `<style>` with `@media print`) and `chart.png`; step 2
  (a later round): `page_publish {path: report.html, kind: document, title: "Q3 report"}`. Then the
  thread has a tool result with `pageId` and `version: 1`; the run has an `outbox.card` event with
  `source: page`, `kind: document`, `card_id: page:<pageId>`; `GET /v1/pages?kind=document` lists it
  (remember `pages.0.pageId`); `GET /v1/pages/{id}` is 200 with `page.title`, `version.version: 1`,
  `version.html` present, `version.assets.0.path: chart.png`; `GET .../assets/chart.png` is 200 with
  `content-type: image/png`, `cache-control: private, immutable` and the fixture's `bodySha256`; the
  receipt lists the call with `pageId`, `version`, `manifestHash`.
- **same step not saved.** When one step writes `late.html` and calls `page_publish` on it in the same
  round. Then the tool result contains `page_not_saved`; `GET /v1/pages` lists no page.
- **refused.** When step 1 writes `bad.html` with an outside `<script src="https://...">` and
  `missing.html` naming `nope.png`, and `fake.png` (text bytes named `.png`) used by `fake.html`; step 2
  publishes each. Then the results contain `page_refused:`, `asset_missing: nope.png`,
  `asset_type: fake.png`; `GET /v1/pages` is empty.
- **same path again.** When the agent publishes `report.html`, rewrites it, and publishes again (two
  chats on one thread). Then the second result has `version: 2` and the same `pageId`;
  `GET /v1/pages` lists one page with `currentVersion: 2`; `GET .../versions` lists versions 2 and 1
  with `runId` and `bytesTotal`; `GET /v1/pages/{id}?version=1` answers version 1;
  `GET /v1/pages?kind=nope` is 400.
- **another member.** Given the agent and a second member. When the owner's run publishes a page.
  Then as the member `GET /v1/pages/{id}`, `.../versions`, `.../assets/chart.png` and `DELETE` are
  404; `GET /v1/pages` lists nothing for the member; as the owner the page still reads 200.
- **delete.** When the agent publishes twice, then the owner sends `DELETE /v1/pages/{id}`. Then 204;
  `GET /v1/pages/{id}`, `?version=1` and the asset route are 404; a second `DELETE` is 404.
- **Blocks card.** When step 1 writes `cards/sales/page.blocks` and `cards/sales/snapshot.json`;
  step 2 `page_publish {path: cards/sales/page.blocks, kind: card, title: "Sales", size: m}`. Then the
  run has `outbox.card {source: page, kind: card, size: m, card_id: page:<pageId>}`;
  `GET /v1/pages/{id}` returns `version.html` rendered from the snapshot (contains a snapshot value);
  a second publish with `show: false` adds version 2 and no second card event.
- **card in chat (app).** Given a thread whose events include an `outbox.card` page event of kind
  `card`, size `m`. When the thread opens. Then a `PageCard` frame of the M size shows, in tile mode
  (no runtime script in the frame); when a second event with the same `card_id` and version 2
  arrives, the same card updates in place (one card, new content).
- **document in the side panel (app).** Given a thread with a `document` page event. When the user
  clicks its Open tile. Then a side panel opens beside the chat with the page in the frame (auto
  height, asset shown from a `data:` URL), the URL has `?page=<pageId>`, the composer is still
  usable; Print posts bridge `print` to the frame; close removes the panel and `?page`; opening
  `/#/pages/<pageId>` shows the same content full width with the left sidebar.
- **deck in the side panel (app).** Given a thread with a `deck` page event (three
  `data-vam-screen` sections). When the user opens it and picks slide 3. Then the frame receives
  bridge `slide {n: 3}` and the third screen shows.

**Benchmark delta** (playbook §11): none. No `design/benchmark.md` §1 line measures pages; recorded as
a finding, no baseline run.

**Wave 0 — scenarios** (written as `pending`, red for the right reason)

- [ ] **PG-2a.0** VAM: the 7 process scenarios above in `e2e/scenarios/`, `status: pending`,
  `expectFail` at the first step that needs `page_publish` or a page route (class `product`); world
  piece `e2e/world/agent-that-publishes-pages.yaml` (rules: `builtin:read_file`, `write_file`,
  `page_publish` allow; default deny) and fixtures under `e2e/world/fixtures/pages/` (`chart.png`,
  `snapshot.json`). Check: `cargo run -p vam-e2e -- check`;
  `scripts/e2e/run.sh --scenarios <the 7>` each red at its step, class `product`.
- [ ] **PG-2a.0b** Squrell-App: `e2e/pages.spec.ts` with the 3 titles, `pending()` unless
  `PAGES_STRICT=1` (the `page-frame.spec.ts` pattern), `e2e/fixtures/pagesMock.ts` (session,
  thread messages and run events carrying page `outbox.card` events, `GET /v1/pages/{id}`, assets,
  `GET /v1/node/theme`); added to `E2E_SPECS`. Opened as a **draft PR that stays open for W3** (one
  billed run, 1c question 2 precedent). Check: `yarn tsc --noEmit`; strict run fails all three at the
  step that needs the tile, panel or card; non-strict `E2E_SPECS` passes.

**Items**

- [x] **PG-2a.1** (W1; PG-R1, R3, R4, R5, R33, R34) `page_publish` tool spec in
  `vam-runtime/src/skills.rs` (host-exec, MUTABLE_LOCAL, schema with `path kind title size refresh show`;
  `kind` enum `card document deck`), host catalog entry and `is_internal_adapter`, dispatch in
  `host_tools.rs` to a new `orchestrator/src/page_publish.rs`. Field checks: title 1 to 120, `size` only
  on `card`, `refresh` up to 1 000, path normalised (`normalize_workspace_file_path`) else
  `page_not_found_in_workspace`, `app` or unknown kind `kind_not_supported`. Until W4, `card` also answers
  `kind_not_supported` (question 3). Tests: `page_publish` schema, path, kind, fields.
- [x] **PG-2a.2** (W1, PR 359 built it; PG-R2 closed in W2 with the mock's `alsoToolCalls`, R35 microVM half in W2; PG-R2, R7, R9, R10, R11, R13, R36, R35 process half) Read from the newest
  complete turn commit of the run's Space (new store query beside `turn_commit.rs:719`); a
  `FileSource` over that commit's manifest (process backend); the cleaner via `page_clean::run_guarded`
  reads only the entry and the files it names. No commit, file not in it, or unreadable copy:
  `page_not_saved: <reason>`. Lane 1 issues: `page_refused: <reason>`; a missing named asset
  `asset_missing: <path>`, a magic-bytes refusal `asset_type: <path>` (mapped from `PageIssue` kinds).
  On pass: chunks into the shared CAS, one page manifest (a valid `MerkleManifest` named
  `page-<hash>` in `manifests_dir(space)`; files `index.html` and the assets; question 1), written
  before the row. Tests: unit for each error; the manifest parses for `gc.rs`.
- [x] **PG-2a.3** (W1; PG-R15, R16, R17, R19, R20, R21) `pages` and `page_versions` tables (design
  section 3) at schema init; first publish of `(spaceId, path)` mints `pg_` (`spaces::mint_id`) with
  owner, Space, agent and thread from the leased run; again adds n+1 (never reused, `MAX(version)+1`
  in one transaction), sets `current_version`; version row with `manifest_hash`, `source_manifest`,
  `run_id`, `call_id`, `bytes_total`, `asset_count`, `clean_report` (the cleaner warnings JSON). Result
  `{pageId, version, kind, title}`; receipt page facts `{callId, pageId, version, manifestHash}`;
  `show` true appends `outbox.card {source: "page", pageId, version, kind, title, size, card_id:
  "page:<pageId>"}` as a host card (`delegation.rs:1833` pattern). Tests: rows, version numbering,
  receipt, card event with and without `show`.
- [x] **PG-2a.4** (W1; PG-R22, R23, R24, R25, R26, R27, R48, R49, R50) `api/pages.rs`: the five routes
  (scope `runs:write`; a page not owned by the caller is 404). `GET /v1/pages` newest first,
  `spaceId`, `kind`, `pageSize`, `pageToken` (shared paging helper `api/paging.rs`), 400 on a bad query;
  `GET /v1/pages/{id}[?version=n]` `{page, version:{version, createdAt, html, assets[]}}` read from the
  page manifest's chunks (no VM); versions list; assets by path and version with the lane 1 allow-listed
  `Content-Type`, `Cache-Control: private, immutable`, 415 off the list; `DELETE` drops rows and
  manifest files, 204. OpenAPI paths and schemas, SDK regen, route sweep. Tests: App key 403, scope,
  asset by version, 404 for another owner.
- [x] **PG-2a.5** (W2; PG-R35 microVM half) On the image backend, read the commit's private image copy
  through `walk_ext4_image` with an `only` set: pass 1 the entry, pass 2 the named assets (a visitor
  that keeps bytes in memory under the caps, like `TreeWriter`'s only-list). Test: page read only-list
  on an image (an image with other files: only the listed ones are read).
- [x] **PG-2a.6** (W2; PG-R6, R12, R14, R18, R28, R39) 10 publishes a minute per run (`rate_limited`);
  40 assets / 20 MiB per version and 200 pages per Space (`too_large`); at start, delete `page-*`
  manifests with no version row; past 20 versions drop the oldest row and its manifest file;
  `erase_space_rows` deletes the Space's pages and versions; on an App Space the owner is the App owner.
  Tests named in each requirement's Proves line.
- [ ] **PG-2a.7** (W3; PG-R29, R30, R32, R37, R40, R51) Squrell-App: `src/services/pages.ts`
  (`GET /v1/pages/{id}`, assets with the user's token, turned into `data:` URLs);
  `src/components/pages/PageSidePanel.tsx` beside the chat in `DashboardChatView` (resizable, closable,
  chat usable), driven by `?page=<pageId>`; Open tile for `document`/`deck` events; `PageView` shared by
  the panel and the `/pages/:pageId` deep link (in the signed-in layout, sidebar kept); `PageFrame` with
  runtime and auto height; Print button calls `PageFrame.print()`; deck view lists slides (count of
  `data-vam-screen` in the body) and a new handle method `goToSlide(n)` posts bridge `slide {n}`; a
  loaded version stays shown when pruned, the next load shows current. Unit tests: panel URL sync,
  goToSlide, keeps loaded version after prune.
- [ ] **PG-2a.8** (W3; PG-R31, R38) `outbox.ts` branch for `source: "page"`; `PageCard` for kind `card`
  in a frame of the S, M or L size, `PageFrame tile` (no runtime) as cards have no actions in 2a (PP-R57),
  page content from `GET /v1/pages/{id}` (mocked); a repeated `card_id` updates the card in place;
  clicking the card opens the side panel. Unit: outbox page branch, card in place.
- [x] **PG-2a.9** (W4; PG-R8, R44, R45, R46) After 1c's compiler is merged into this lane: kind `card`
  reads only `page.blocks`, `page.json` if present, the snapshot named in `page.json` (else
  `snapshot.json` beside `page.blocks` if present) and the assets they name; `vam_spec::blocks::check`
  (enable feature `blocks` in `vam-orchestrator`); stores those files as chunks in the page manifest,
  no pre-rendered HTML (catalog digest: question 5); `GET /v1/pages/{id}` renders `html` with
  `blocks::render(checked, snapshot, theme, files)` from the version's own snapshot and files, with
  `blocks::Theme` from the node theme and the clock; `kind_not_supported` for `card` removed. Tests:
  Blocks read list, store, GET render.
- [x] **PG-R47 — delivered by lane 4 (AP-R35, wave 6).** App page render from the newest snapshot needs kind
  `app` and the AP spec's snapshot rule (lane 4, `page-apps-1-page-apps.md`). Not in any 2a wave;
  stays `pending` at the phase close with "Depends on: lane 4"; lane 4 delivers it on top of W4's GET
  render.

**Coverage:** W1 PG-R1 to R5, R7, R9 to R11, R13, R15 to R17, R19 to R27, R33, R34, R35 (process),
R36, R48 to R50; W2 R6, R12, R14, R18, R28, R35 (microVM), R39; W3 R29 to R32, R37, R38, R40, R51; W4
R8, R44 to R46; deferred R47. All 48 live ids placed.

**Waves**

VAM PRs run the fast tier plus their `CI:` scenarios (free, public repo). Squrell-App has no CI-tier
parser: its `CI:` line names what the wave turns green; `pr-tests.yml` always runs tsc, vitest and the
mocked `E2E_SPECS`. One wave at a time; push once, fixes batched, at most one re-run for an
infrastructure failure.

| Wave | Items | Turns green | Requirements | Repo | Model | Lane | Budget | Depends on | CI | Status | PR |
|---|---|---|---|---|---|---|---|---|---|---|---|
| 0 | PG-2a.0, 2a.0b | none (10 red, right reason) | none | VAM PR + Squrell-App draft PR (stays open for W3) | Sonnet 5.5 low (scenarios and mocks in existing styles) | no | ~150K tokens, 60 min | approval | VAM `CI: scenarios=an-agent-publishes-a-document-and-the-owner-reads-it-back,a-page-written-in-the-same-step-is-not-saved,a-refused-page-is-not-stored,publishing-the-same-path-again-adds-a-version,a-page-another-member-owns-reads-as-missing,deleting-a-page-removes-its-versions,an-agent-publishes-a-blocks-card-and-the-card-event-names-the-page` (pending); App: draft, no run | [ ] | VAM #357, Squrell-App #83 (draft) |
| 1 | PG-2a.1 to 2a.4 | 6 VAM process scenarios (all but Blocks) | see coverage | VAM | Sonnet 5.5 medium (new host tool across guest and orchestrator, two tables, five routes, OpenAPI and SDK) | yes (`vam-runtime` tool list) | ~500K tokens, 240 min | 0 | `CI: scenarios=an-agent-publishes-a-document-and-the-owner-reads-it-back,a-refused-page-is-not-stored,publishing-the-same-path-again-adds-a-version,a-page-another-member-owns-reads-as-missing,deleting-a-page-removes-its-versions lane=yes` (same-step scenario stays pending: see PR) | [ ] PR open, 5 scenarios green locally | VAM #359 |
| 2 | PG-2a.5, 2a.6 | unit only | R6, R12, R14, R18, R28, R35, R39 | VAM | Sonnet 5.5 medium (ext4 image read path in vam-storage and the orchestrator, start-up sweep) | yes (image read) | ~300K tokens, 150 min | 1 | `CI: scenarios=an-agent-publishes-a-document-and-the-owner-reads-it-back,a-page-written-in-the-same-step-is-not-saved lane=yes` | [ ] PR open, 6 process scenarios green locally | VAM #364 |
| 3 | PG-2a.7, 2a.8 | 3 Squrell-App titles | R29 to R32, R37, R38, R40, R51 | Squrell-App (the W0 draft PR, marked ready) | Sonnet 5.5 medium (new route, side panel layout in a 2.3k-line view, service, card, deck view) | no | ~400K tokens, 180 min | 1 (route shape); may run beside W2 only if the orchestrator allows (different repo, no shared file) | `CI: e2e=a-published-card-shows-in-chat-in-a-fixed-frame,a-document-opens-in-the-viewer-and-prints,a-deck-opens-in-the-viewer unit=src/utils/outbox.test.ts,src/pageframe/PageFrame.test.tsx` | [ ] | |
| 4 | PG-2a.9 | `an-agent-publishes-a-blocks-card-and-the-card-event-names-the-page` | R8, R44, R45, R46 | VAM | Sonnet 5.5 medium (wires a new module behind a cargo feature; publish and GET paths) | no | ~250K tokens, 120 min | 1, 2; **1c W2 and W3 merged into `feat/page-protocol` and that merged into this lane** | `CI: scenarios=an-agent-publishes-a-blocks-card-and-the-card-event-names-the-page,an-agent-publishes-a-document-and-the-owner-reads-it-back tests=workspace` | [ ] PR open, 7 page scenarios green locally | VAM #366 |

Decide lines (playbook §11):
- W1: `Decide: NOW — proof 3 (lanes 3, 4, 5B cannot start without the page store and GET), cost 2 (new tool, tables, routes)`.
- W2: `Decide: NOW — proof 2 (microVM publish and caps are the spec's safety floor), cost 1`.
- W3: `Decide: NOW — proof 3 (no user sees a page without it), cost 1`.
- W4: `Decide: NOW — proof 2 (Blocks cards are 2b's pinned tiles), cost 1; trigger: 1c merged`.

**Order and cost.** W0 → W1 → W2 → W3 → W4 (W3 needs only W1's route shape; W4 waits for 1c and goes
last). Five PRs: four VAM (free Actions), one Squrell-App (one billed run of about 25 minutes, at W3).
About 1.6M tokens in all. Lanes 3, 4 and 5B can start their build waves after W1 merges.

**Open questions** (each with a default)

1. **What the GET returns for the frame.** `PageFrame` takes a `CleanPage` (css, body, fonts, actions),
   lane 1's design says lane 2 "stores `CleanPage` as is", and 1c's `render` returns a `CleanPage`; the
   spec says store `index.html` and GET returns `html`. Default: the page manifest keeps `index.html`
   (a fixed document built from the `CleanPage`: `lang`, `<title>`, one `<style>`, the body) and a
   `clean.json` (the `CleanPage`); `GET /v1/pages/{id}` returns `version.html` as specified and adds
   `version.clean` (the `CleanPage`) for the frame. Class A note to the coordinator. Alternative: the app
   parses `html` back with `DOMParser` (no route change, but page fonts and the format number are lost).
2. **Scenario count is 10, playbook cap is 8.** Default: keep the spec's 10 (7 process in VAM, 3 mocked
   UI titles in another repo); no merge.
3. **Kind `card` before W4.** Default: the schema lists `card` from W1, and W1 to W3 answer
   `kind_not_supported` for it; W4 removes that branch. Alternative: leave `card` out of the schema
   until W4 (a second guest change, `lane=yes` in W4).
4. **How `page_publish` is offered.** Default: a builtin with target `builtin:page_publish`, governed by
   the agent's permission rules like `write_file`, internal adapter (no approval card, "no ask").
5. **Where the Blocks catalog digest is kept** (1c BK-R73 hands it to lane 2; the spec has no column).
   Default: inside the version's `clean_report` JSON (`{"catalogDigest": ...}`); no new column.
6. **Newest turn commit "of the run's Space".** Default: the newest complete commit across the Space's
   runs (new query); a run with no complete commit answers `page_not_saved`.
7. **Deck slide list.** Default: the side panel counts `data-vam-screen` sections in the clean body and
   shows numbered buttons; no thumbnails.
8. **Side panel width.** Default: opens at 45% of the chat area, drag to resize between 320 px and 70%,
   width kept in local storage; on mobile widths it covers the chat with a close button (chat returns on
   close).

**Phase close:** all waves merged into the lane; the 10 scenarios `active` and green; PG-R lines `met`
with PR links (PG-R47 left `pending`, depends on lane 4); question 1 recorded in the spec changes
table; team checklist (publish a document from chat, open it in the side panel, print, open the deep
link); release on the owner's word, after lane 1.

**Team checklist — Phase 2a** (written at the close from the scenarios above)

### Phase 2b — Dashboard, pins and refresh

**Goal:** a person pins a page card, a skill tool card or an Inbox tile to `/dashboard` (inside the
signed-in layout, left sidebar kept), sizes and orders the tiles, and refreshes a card; a refresh is a
short agent run (`runs.source = 'card_refresh:<pinId>'`) that republishes the same path, capped at 4
per card per hour.  
**Status:** breakdown written 2026-12-08, not approved.  
**Depends on:** 2a merged into this lane: W1 (VAM `a72f958`: `pages`, `page_versions`, `page_publish`,
page routes), W2 (VAM PR 364: caps, retention rows, image read) and W3 (Squrell-App PR 83:
`PageCard`, `PageSidePanel` driven by `?page=`, `services/pages.ts`, outbox page cards). 2a W4 (Blocks
cards) is not needed to start: pins work for any page kind; tiles of kind `card` show Blocks once W4
lands.  
**Spec:** `spec/features/artifacts-dashboard/2-dashboard.md` (approved 2026-12-08 09:50Z; DB-R1 to
DB-R52, withdrawn R7). Side panel rule from the 1-store-viewer spec changes row (2026-12-08): the
tile's "open in chat" (DB-R52) opens the same page side panel; for a tool card it opens the thread.  
**Plan:** not approved (breakdown below).  
**Exit:** every wave merged with CI green; the 13 scenarios below `active` and green (9 VAM process in
the wave PRs' `CI:` runs, 4 Squrell-App titles strict-green in `E2E_SPECS`); every DB-R `Status: met`.

**Code map** (VAM `a72f958`, Squrell-App `efdc6a9` plus PR 83's branch `claude/project-thread-k50ghg`)

VAM:
- Schema init: `workflow.rs:695-705` (`pages::initialize_schema` at `:705`; `pins` goes beside it in a new
  `orchestrator/src/pins.rs`). `spaces::mint_id` for `pn_`.
- Pages store: `pages.rs:270` `publish_page_version`, `:279` `get_page`, `:359` `delete_page` (one
  transaction: drop the page's pins there, DB-R15). `page_publish.rs:496` calls `publish_page_version`:
  the hook for DB-R29 goes right after it (run source `card_refresh:<pinId>` and the pin's page is
  this page: `idle`, `refreshed_at`).
- Retention: `app_retention.rs:324` `erase_space_rows` (PR 364 adds the page rows; DB-R16 adds pins of
  those pages and `tool_card` pins with that `space_id`).
- Tool card event: `outbox.rs:561` payload `{jig, ir, data, tool, callId, skill, source: "tool"}` in
  `workflow_outbox` (`workflow.rs:3136` `append_outbox_event`); the pin finds it by run and `callId`.
  Arguments: `vam-storage/src/thread_log.rs:235` `Part::ToolUse {id, name, arguments}`; a reader of a
  run's thread log by tool use id exists in `api/threads.rs:378` (pattern).
- Routes: router `api/mod.rs:248-259` (merge a new `api/pins.rs` like `pages::routes()`); App key
  allowlist `api/auth.rs:308` (default deny: pin routes 403 to an App key); ETag and 304 pattern
  `api/notifications.rs:166` (`notification_summary` returns the tag). `Idempotency-Key` header helpers
  `api/auth.rs:873`. `docs/api/openapi.yaml` (pages at `:544`), TS SDK regen, route sweep
  `tests/apps_api.rs:809`.
- Run start: `api/run_start.rs:18` `RunSource` (add `CardRefresh {pin_id}` recording
  `card_refresh:<pinId>`, surface system like `Delegate`), `:132` `StartOpts.skip_if_busy` (busy ends
  as `BusyKind::Skipped`: map to 409 `space_busy`, never queue), `:366` `start_run` (idempotency lookup
  by `spec.idempotency_key` first, then App resolve, agent access at `:438`), `:525` busy admit. vamd
  started runs precedent: `delegation.rs:1060-1110` (child spec, `RunSource::Delegate`).
- Agent access: `agent_access::agent_access` (used at `delegation.rs:728` and in `start_run`); refusal
  maps to `failed` + "agent no longer available" (DB-R27).
- Max time: `RunSpec.max_duration` enforced by `manager.rs:550` `sweep_active_duration` (active time;
  parked time does not count) and `driver.rs:167`. Refresh spec sets 300 s (DB-R28).
- Run end hook: `catalog.rs:2285` and `:2344` call `delegation::on_run_state` (`delegation.rs:1872`);
  a `pins::on_run_state` beside it settles a refresh run (DB-R30, DB-R31).
- Sourced runs: `notifications_tool.rs:66` refuses any run whose `runs.source` is not NULL, so
  `card_refresh:` is refused with no code change (DB-R32 is a test). `runs.source` column
  `catalog.rs:912`, writer `catalog.rs:2126` `persist_run_spec_with_origin`. Schedule runs record
  `broker:<id>` (`run_start.rs:63`); the cap counts only `card_refresh:<pinId>` (DB-R33 is a test).
- e2e harness: `wait-run: { agent }` (`vam-e2e/src/delegation.rs:113`) follows any new run of an agent
  piece that vamd started, so it follows a refresh run (no label: mock matches the host prompt with
  `contains`). `identity-request` has `remember` and response `headers`, but **no request headers**:
  `If-None-Match` needs a small harness field (Wave 0, question 1). Busy Space precedent:
  `a-delegation-to-a-busy-space-waits-its-turn.yaml` (`chat wait: false` + `run sleep 8`). Tool card
  world: `agent-with-mail-calendar-cards` + `skill-mail-calendar-cards` (`mail-list-result-shows-as-the-skills-card.yaml`).

Squrell-App:
- Routes: `src/routes/AppRoutes.tsx:144-225` (signed-in `AppLayout` children; PR 83 adds
  `pages/:pageId` there); `/dashboard` goes beside it. No `/dashboard` path exists today; the folder
  `src/components/dashboard/` is the chat view, so the board lives in `src/components/pinboard/` and
  `src/pages/PinboardPage.tsx` to avoid the name clash.
- Chat: `DashboardChatView.tsx:1111` renders `SkillCard` from an outbox `skillCard` item
  (`src/utils/outbox.ts:28`: `callId`, `tool`, `skill`, no `runId`; the run comes from the message).
  PR 83: `src/components/pages/PageCard.tsx` (card frame or Open tile), `PageSidePanel.tsx`,
  `src/pages/ChatPage.tsx:50-63` (`?page=<pageId>`), `services/pages.ts`, `usePageContent.ts`.
- Approvals: `src/services/approvals.ts:17` `fetchApprovals` (`GET /v1/approvals`); summary carries
  `runId` only (`src/types/hitl.ts:22`), so opening its thread needs the run's thread (question 8).
- Polling with ETag: `src/services/notifications.ts:40-59` (`If-None-Match`, 304 is null).
- Off screen: `IntersectionObserver` precedent `src/components/ui/thinking-orbs.tsx:656`. No drag
  library in `package.json`: native HTML5 drag (question 6).
- e2e: PR 83's `e2e/pages.spec.ts` + `e2e/fixtures/pagesMock.ts` (strict-flag pending pattern);
  `E2E_SPECS` in `.github/workflows/pr-tests.yml:26`. Private repo: each PR run is billed.

**Scenario delta** (from the spec's "Scenarios to add"; no existing scenario's `guards` or `given`
cover `pins` or the refresh path, so none is changed or retired)

| Scenario | Change | Layer | Given | DB ids | Why |
|---|---|---|---|---|---|
| `pinning-a-page-puts-it-on-the-dashboard-list` | new | process | `agent-that-publishes-pages` | R2, R8, R47, R48 | pin a page, list |
| `pinning-the-same-page-twice-is-refused` | new | process | same, plus `org-member` | R3, R4 | 409 and 404 |
| `a-skill-tool-card-is-pinned-with-its-arguments` | new | process | `org-admin`, `agent-with-mail-calendar-cards` | R6, R10 | tool card pins |
| `reordering-pins-needs-every-pin-once` | new | process | `agent-that-publishes-pages` | R13 (R50 server half) | order |
| `unpinning-leaves-the-page` | new | process | same | R14 | unpin |
| `refreshing-a-pinned-card-starts-a-run-that-publishes-a-new-version` | new | process | same | R9, R17, R24, R29, R49 | the phase's exit for refresh |
| `a-fifth-refresh-in-an-hour-is-refused` | new | process | same | R23 | cap |
| `a-refresh-that-does-not-publish-marks-the-pin-failed` | new | process | same | R31 (R43 server half) | failure state |
| `a-refresh-while-the-space-is-busy-is-refused` | new | process | `agent-that-publishes-pages-with-shell` (new piece: the same rules plus `builtin:run` allow) | R21, R22 | busy refusals |
| `pinning-a-card-from-chat-adds-it-to-the-dashboard` | new | Squrell-App e2e, Desktop Web, vamd mocked | thread mock with a page `outbox.card` and a skill tool card | R35 | Pin buttons |
| `the-dashboard-shows-pinned-tiles-in-their-sizes` | new | Squrell-App e2e, mocked | `GET /v1/pins` mock with S, M, L page pins and a tool card pin | R12, R34, R36, R37, R39, R51, R52 | board |
| `a-stale-tile-refreshes-when-the-dashboard-opens` | new | Squrell-App e2e, mocked | one pin refreshed 31 min ago, one 5 min ago | R41 | refresh on open |
| `the-inbox-tile-lists-pending-approvals` | new | Squrell-App e2e, mocked | inbox pin, `GET /v1/approvals` with two pending | R44, R45 | Inbox tile |

Sketches (given / when / then; the wave 0 agent writes the YAML and Playwright, the wave may not edit
a `then`). Every process scenario starts the same way: step 1 writes `report.html`, step 2
`page_publish {path: report.html, kind: document, title: "Q3 report"}` (the 2a document scenario's
mock); `GET /v1/pages` remembers `pages.0.pageId`.

- **pin a page.** When `POST /v1/pins {kind: page, pageId}` (201, remember `pinId`), then
  `POST /v1/pins {kind: inbox}` (201). Then the first answer has `pinId` matching `^pn_`, `kind: page`,
  `size` equal to the page's size (`s` for a card, design default `m`: question 4 for a document),
  `position: 0`; `GET /v1/pins` is 200 with an `etag` header present, `pins.0.pinId` the page pin,
  `pins.0.page.pageId`, `pins.1.kind: inbox`, `pins.1.position: 1`.
- **twice refused.** When the owner pins the page, pins it again, adds two `inbox` pins. Then the
  second page pin and second inbox pin are 409 with `already_pinned`; as the member, pinning the
  owner's page is 404; `{kind: tool_card, runId: <owner's run>, callId: nope}` is 404.
- **tool card.** Given the mail skill published. When the agent lists mail (the
  `mail-list-result-shows-as-the-skills-card` mock); the scenario remembers `runId` and the card
  event's `data.callId`; `POST /v1/pins {kind: tool_card, runId, callId}`. Then 201 with
  `kind: tool_card`; `GET /v1/pins` has `pins.0.toolCard.tool: mail_list`, `toolCard.jig` present,
  `toolCard.data.messages.0.subject: Quarterly plan`, `toolCard.callId` equal to the remembered one.
  (Stored `args_json` is not on the wire: a unit test proves the copy, DB-R6.)
- **reorder.** When three pins exist (page, a second page, inbox). Then `PUT /v1/pins/order` with the
  three ids reversed is 204 and `GET /v1/pins` lists them reversed; with two ids, or one id twice, or
  an unknown id, 400 `order_mismatch`; the order is unchanged after a refusal.
- **unpin.** When `DELETE /v1/pins/{pinId}`. Then 204; `GET /v1/pins` is empty; `GET /v1/pages/{id}`
  still 200; a second `DELETE` 404.
- **refresh publishes.** When the owner pins the page (remember `etag` header), then
  `GET /v1/pins` with `If-None-Match: {{etag}}` is 304; `POST /v1/pins/{pinId}/refresh` is 202 with
  `runId` (remember); `GET /v1/pins` shows `refresh.state: running`, `refresh.runId` the remembered id;
  `wait-run: { agent }` follows the refresh run, whose mock matches `contains: "page_publish with the same
  path"`, rewrites `report.html` in step 1 and publishes the same path in step 2; `expect: {run:
  succeeded}`. Then `GET /v1/pins` with the old `If-None-Match` is 200 (new tag), `pins.0.refresh.state:
  idle`, `refreshedAt` present, `pins.0.page.currentVersion: 2`; `GET /v1/pages/{id}/versions` lists
  version 2 with the refresh `runId`; a thread record of that run shows the host prompt naming the title
  and path.
- **fifth refused.** When four refreshes each run to `succeeded` (each `refresh` then `wait-run`).
  Then the fifth `POST .../refresh` is 429 with `refresh_cap` and a `retry-after` header present, and no
  new run appears (`wait-run` with `within: 5s` is expected to fail: the runner's `runs` count instead,
  question 2).
- **failed.** When a refresh run's mock replies text only ("Nothing to update.") and ends. Then
  `GET /v1/pins` shows `refresh.state: failed`, `refresh.error` present (host text, not the model's),
  `page.currentVersion: 1`; a new refresh after that is 202 (failed to running).
- **busy.** Given the shell variant. When the owner's chat in the page's Space runs `sleep 8`
  (`wait: false`, `expect: event tool.invoked`). Then `POST .../refresh` is 409 `space_busy` and no
  run starts; after that run succeeds, a refresh whose run parks on a `run` approval (the piece's
  `run` rule is `ask` for the refresh prompt, question 3) leaves `refresh.state: running`, and a second
  `POST .../refresh` is 409 `refresh_running`; deny ends it as `failed`.
- **pin from chat (app).** Given a thread mock with a page card event and a skill tool card event.
  When the user presses Pin on each. Then the mock saw `POST /v1/pins` with `{kind: page, pageId}` and
  `{kind: tool_card, runId, callId}`; each Pin button shows a pinned state; `/#/dashboard` lists both
  tiles.
- **tiles in sizes (app).** Given pins S, M, L and a tool card. When `/#/dashboard` opens. Then the
  left sidebar is present; tiles take 1×1, 2×1 and 2×2 grid cells (`data-size` and computed grid
  span); each host strip shows the agent name, "made by an agent", "updated N min ago", a Refresh button
  and a menu with "Open in chat" and "Unpin"; choosing size L in a tile's menu sends `PATCH
  /v1/pins/{id} {size: l}` and the tile grows; Refresh sends `POST .../refresh`.
- **stale on open (app).** Given one tile refreshed 31 minutes ago and one 5 minutes ago. When
  `/#/dashboard` opens. Then exactly one `POST /v1/pins/{stale}/refresh` is sent, none for the fresh
  one; a later poll with a new version shows the new content.
- **inbox (app).** Given an inbox pin and two pending approvals. When the board opens. Then the
  Inbox tile lists both (tool and agent); clicking one navigates to its thread route.

**Benchmark delta** (playbook §11): none. No `design/benchmark.md` §1 line measures pins or refresh.

**Wave 0 — scenarios** (written as `pending`, red for the right reason)

- [x] **DB-2b.0** VAM: the 9 process scenarios above in `e2e/scenarios/`, `status: pending`,
  `expectFail` at the first pin route step (class `product`: 404 on `/v1/pins`); world piece
  `e2e/world/agent-that-publishes-pages-with-shell.yaml`. Harness: `identity-request` takes
  `requestHeaders: { <name>: <string> }` (placeholders and `{{remembered}}` expanded) and
  `remember: { header: <lower-case name>, as }`, documented in `e2e/README.md` beside `headers`, with a
  `check` rule and a unit test (question 1). Check: `cargo run -p vam-e2e -- check`;
  `scripts/e2e/run.sh --scenarios <the 9>` each red at its step, class `product`.
- [ ] **DB-2b.0b** Squrell-App: `e2e/dashboard.spec.ts` with the 4 titles, `pending()` unless
  `DASHBOARD_STRICT=1` (PR 83's `pages.spec.ts` pattern); `e2e/fixtures/dashboardMock.ts` (session,
  thread events with a page card and a tool card, `GET/POST/PATCH/PUT/DELETE /v1/pins`, refresh,
  `GET /v1/approvals`, the page GET from `pagesMock.ts`); added to `E2E_SPECS`. Opened as a **draft PR
  that stays open for W3** (no billed run until W3). Check: `yarn tsc --noEmit`; strict run fails all
  four at the step that needs the route, button or tile; non-strict passes.

**Items**

- [x] **DB-2b.1** (W1; DB-R1, R3, R15, R16, R47, R48) `orchestrator/src/pins.rs`: `pins` table (design
  section 3, CHECKs on `kind`, `size`, `refresh_state`; UNIQUE `(user_id, page_id)`; a partial unique
  index for one `inbox` per user) at schema init; store: insert (next `position` = max+1 for the
  user; page pin takes the page's `size` unless given; tool card and inbox default per question 4),
  get, list by position, set size, set order (one transaction), delete; `delete_page` drops the page's
  pins in its transaction; `erase_space_rows` drops pins of the Space's pages and `tool_card` pins with
  that `space_id`. Tests: unique conflicts, position, page delete drops pins, erase drops pins.
- [x] **DB-2b.2** (W1; DB-R2, R4, R5, R8, R9, R12, R13, R14) `api/pins.rs`: `GET /v1/pins` (`Pin` of
  design 4 with `page` built from `get_page`, ETag per question 5, 304 on a matching `If-None-Match`),
  `POST /v1/pins` (201; 400 unknown kind, bad size, missing fields; 404 page not owned), `PATCH`,
  `PUT /v1/pins/order` (204; 400 `order_mismatch` unless every pin exactly once), `DELETE` (204; page
  untouched); scope `runs:write`; a pin not the caller's is 404. OpenAPI paths and `Pin` schema
  (refresh route documented in W2), SDK regen, route sweep, App key 403. Tests: validation, 404 for
  another user, 304.
- [x] **DB-2b.3** (W1; DB-R6, R10, R11) Tool card pins: `POST {kind: tool_card, runId, callId}` checks
  the run is the caller's (else 404) and finds the run's `outbox.card` event with `source: tool` and
  that `callId` (else 404); stores `run_id`, `call_id`, `tool`, `skill`, the run's `space_id`, and
  `args_json` copied from the run's thread log `ToolUse.arguments` with `id == callId` (16 KiB per the
  design; larger: question 7). `GET` reads `jig`, `ir`, `data`, `createdAt` from the event; run or
  event gone: `toolCard` absent. Tests: args copied byte-exact, no IR in `pins`, gone run.
- [x] **DB-2b.4** (W2; DB-R17, R18, R19, R20, R21, R22, R23, R49) `POST /v1/pins/{pin_id}/refresh`: order
  of checks: owner (404), `inbox` (422 `not_refreshable`), idempotency (an `Idempotency-Key` seen for
  this pin returns the first `{runId}`: the run's key is `card_refresh:<pinId>:<key>` through
  `start_run`'s existing lookup; no key, no dedupe: question 9), `refresh_state = running` (409
  `refresh_running`), cap (`card_refresh:<pinId>` runs with `created_at` in the last hour ≥
  `VAMD_CARD_REFRESH_PER_HOUR`, default 4: 429 `refresh_cap`, `Retry-After` = seconds until the oldest
  leaves the hour), then start with `skip_if_busy` (Skipped: 409 `space_busy`). Started: set
  `refresh_state = running`, `refresh_run_id`, clear `refresh_error`; 202 `{runId}`. OpenAPI for the
  route. Tests: each refusal starts nothing; cap ignores `broker:` runs.
- [x] **DB-2b.5** (W2; DB-R24, R25, R26, R27, R28, R32, R33) The run: `RunSource::CardRefresh {pin_id}`
  (`card_refresh:<pinId>`, surface system); caller built from the pin's user (not the HTTP key's App);
  page pin: the page's agent and Space, on `refresh_thread_id` (create a thread on the first refresh and
  store it on the page); host prompt with title, path, `refresh_note` and "update the data, then call
  page_publish with the same path". Tool card pin: the pinned run's agent in the pin's `space_id`, a new
  thread, host prompt naming the tool and the stored arguments. `max_duration` 300 s. Agent access
  refused at start: no run, `refresh_state = failed`, `refresh_error` "agent no longer available"
  (the route answers per question 10). Tests: prompts, thread reuse, access refusal, max duration on
  the spec, `notifications_list` refused in a `card_refresh` run, cap ignores `broker:`.
- [x] **DB-2b.6** (W2; DB-R29, R30, R31) Outcome: `page_publish` after `publish_page_version` (`:496`):
  when the run's source is `card_refresh:<pinId>` and that pin's page is the published page, set
  `idle`, `refreshed_at` (the list body, so the ETag, changes). `pins::on_run_state` beside
  `delegation::on_run_state`: on a terminal state of a pin's `refresh_run_id` still `running`: a tool
  card pin whose run posted an `outbox.card` from the same tool moves to that newest `runId`/`callId`,
  copies its arguments, `idle`, `refreshed_at`; otherwise `failed` with a host reason ("the run
  failed", "the run was stopped", "the run ended without publishing", "the run ended without a new
  card"). The page keeps its last version. Tests: each reason, tool card move, publish then fail stays
  idle.
- [ ] **DB-2b.7** (W3; DB-R34, R35) Squrell-App: `src/services/pins.ts` (list with `If-None-Match`, 304
  is null; create, size, order, delete, refresh with an `Idempotency-Key`; typed refusals); route
  `/dashboard` in `AppRoutes.tsx` inside `AppLayout` (`src/pages/PinboardPage.tsx`; sidebar entry per
  question 11); a Pin button on `PageCard` (both forms) and on `SkillCard` in `DashboardChatView`
  (`{kind: tool_card, runId, callId}` with the run from the message); 409 `already_pinned` shows as
  pinned. Unit: pins service, Pin button calls.
- [ ] **DB-2b.8** (W3; DB-R36, R37, R38, R50) `src/components/pinboard/`: grid with S 1×1, M 2×1, L 2×2
  (CSS grid spans, dense flow); native HTML5 drag to reorder, saved with `PUT /v1/pins/order`
  (rolled back on 400); size menu sends `PATCH`; a tile mounts its `PageFrame` only while an
  `IntersectionObserver` says it is on screen. Unit: spans, drag sends order, off-screen not mounted.
- [ ] **DB-2b.9** (W3; DB-R39, R40, R41, R42, R43, R46, R51, R52) Tiles: page tile (PR 83's
  `usePageContent` + `PageFrame tile`, reload on `currentVersion`), tool card tile (`SkillCard` with
  `toolCard.ir`/`data`); host strip: agent, "made by an agent", "updated N min ago", Refresh, menu with
  open in chat (page: the page side panel, question 12; tool card: the run's thread) and unpin;
  exactly those controls (unit test asserts the set, no interval control); poll `GET /v1/pins` every
  30 s with `If-None-Match`; on open, one refresh per page or tool card tile last updated over 30 min
  ago (`refresh.refreshedAt`, else the page's `updatedAt` or the card's `createdAt`); refused or
  `failed` keeps the last version and age and shows "busy, try again", the cap reason or
  `refresh.error`; `toolCard` absent shows "no longer available" with Unpin. Unit: control set, stale
  pick, poll 304, failure texts, gone card.
- [ ] **DB-2b.10** (W3; DB-R44, R45) Inbox tile: pending approvals from `fetchApprovals()`; a click opens
  its thread (question 8). Unit: list and click.

**Coverage:** W1 DB-R1 to R6, R8 to R16, R47, R48; W2 R17 to R33, R49; W3 R34 to R46, R50 to R52. All
51 live ids placed (R7 withdrawn).

**Waves**

VAM PRs run the fast tier plus their `CI:` scenarios (free, public repo). Squrell-App has no CI-tier
parser: its `CI:` line names what the wave turns green; `pr-tests.yml` always runs tsc, vitest and the
mocked `E2E_SPECS`. One wave at a time; push once, fixes batched, at most one re-run for an
infrastructure failure. Four PRs: three VAM, one Squrell-App (the W0 draft, made ready at W3).

| Wave | Items | Turns green | Requirements | Repo | Model | Lane | Budget | Depends on | CI | Status | PR |
|---|---|---|---|---|---|---|---|---|---|---|---|
| 0 | DB-2b.0, 2b.0b | none (13 red, right reason) | none | VAM PR + Squrell-App draft PR (stays open for W3) | Sonnet 5.5 low (scenarios, one world piece, a small harness field, mocks in existing styles) | no | ~200K tokens, 75 min | approval; 2a W2 and W3 merged | VAM `CI: scenarios=pinning-a-page-puts-it-on-the-dashboard-list,pinning-the-same-page-twice-is-refused,a-skill-tool-card-is-pinned-with-its-arguments,reordering-pins-needs-every-pin-once,unpinning-leaves-the-page,refreshing-a-pinned-card-starts-a-run-that-publishes-a-new-version,a-fifth-refresh-in-an-hour-is-refused,a-refresh-that-does-not-publish-marks-the-pin-failed,a-refresh-while-the-space-is-busy-is-refused` (pending); App: draft, no run | [ ] | VAM #367 |
| 1 | DB-2b.1 to 2b.3 | 5 VAM process scenarios (pin, twice, tool card, reorder, unpin) | R1 to R6, R8 to R16, R47, R48 | VAM | Sonnet 5.5 medium (new table, five routes with ETag, OpenAPI and SDK, thread log and outbox reads) | no (orchestrator and API only) | ~400K tokens, 180 min | 0 | `CI: scenarios=pinning-a-page-puts-it-on-the-dashboard-list,pinning-the-same-page-twice-is-refused,a-skill-tool-card-is-pinned-with-its-arguments,reordering-pins-needs-every-pin-once,unpinning-leaves-the-page` | [x] | VAM W1 PR (this branch) |
| 2 | DB-2b.4 to 2b.6 | 4 VAM refresh scenarios | R17 to R33, R49 | VAM | Sonnet 5.5 medium (new run source through `start_run`, run end hook, publish hook: changes the run state handling) | yes (starts and stops agent runs on the Space VM; max run time sweep) | ~400K tokens, 180 min | 1 | `CI: scenarios=refreshing-a-pinned-card-starts-a-run-that-publishes-a-new-version,a-fifth-refresh-in-an-hour-is-refused,a-refresh-that-does-not-publish-marks-the-pin-failed,a-refresh-while-the-space-is-busy-is-refused,pinning-a-page-puts-it-on-the-dashboard-list lane=yes` | [ ] PR open, 4 refresh scenarios and the 5 pin scenarios green locally | VAM #369 |
| 3 | DB-2b.7 to 2b.10 | 4 Squrell-App titles | R34 to R46, R50 to R52 | Squrell-App (the W0 draft PR, marked ready) | Sonnet 5.5 medium (new route and board, grid and drag, polling, tiles across chat and board) | no | ~450K tokens, 200 min | 1 (pin shape), 2 (refresh answers); mocked, so may start after W1 if the orchestrator allows (different repo, no shared file) | `CI: e2e=pinning-a-card-from-chat-adds-it-to-the-dashboard,the-dashboard-shows-pinned-tiles-in-their-sizes,a-stale-tile-refreshes-when-the-dashboard-opens,the-inbox-tile-lists-pending-approvals unit=src/services/pins.test.ts,src/components/pinboard/` | [ ] | |

Decide lines (playbook §11):
- W1: `Decide: NOW — proof 3 (no pin, no board), cost 1`.
- W2: `Decide: NOW — proof 2 (refresh is the board's reason to exist; cap is the cost floor), cost 2 (new run source)`.
- W3: `Decide: NOW — proof 3 (no user sees a board without it), cost 1`.

**Order and cost.** W0 → W1 → W2 → W3. Four PRs: three VAM (free Actions), one Squrell-App (one
billed run of about 25 minutes, at W3). About 1.45M tokens in all.

**Open questions** (each with a default)

1. **`If-None-Match` in a process scenario.** `identity-request` cannot send request headers.
   Default: W0 adds `requestHeaders` and `remember: {header}` to the harness (documented, unit
   tested). Alternative: DB-R9 proven by a unit test only and the scenario drops its 304 steps (spec
   change, class B).
2. **Proving "no run started" after a refusal.** Default: the refusal answer is the proof, plus
   `expect: {runs: ...}` counting the agent's runs unchanged where the harness supports it; no new step.
3. **Holding a refresh run `running` for `refresh_running`.** Default: the shell variant piece has
   `builtin:run` as `ask`, and the refresh mock calls `run`, so the run parks on an approval (parked =
   still running for the pin); the owner's own `sleep 8` chat for `space_busy` is approved first.
   Alternative: two pieces, or prove `refresh_running` by a unit test only.
4. **Size of a non-card page pin and of `tool_card` and `inbox` pins** (the spec gives the page's size,
   but documents and decks have none, and is silent on the other kinds). Default: `m` when the page has
   no size, `m` for a tool card, `s` for the Inbox tile, unless the request gives `size`.
5. **ETag of `GET /v1/pins`.** Default: a strong tag from the SHA-256 of the response body, so any
   change (page republish, refresh state, tool card move) changes it; no counter column.
6. **Drag.** Default: native HTML5 drag and drop, no new dependency; drag is mouse only (the spec has
   no keyboard reorder).
7. **Tool card arguments over 16 KiB** (DB-R7 withdrawn: the cap has no stated answer). Default: store
   the arguments as they are; the 16 KiB in the design is not enforced (no 400, no cut). Alternative:
   a class A spec change adding a 400.
8. **Opening an approval's or tool card's thread.** Approvals and pins carry a run id only. Default:
   the app reads the run (`GET /v1/runs/{id}`, existing) for its Space and thread and navigates to the
   thread route; no route change.
9. **Refresh with no `Idempotency-Key`.** Default: accepted; each call is a new attempt (no 400, since
   the spec lists none); the app always sends one.
10. **Route answer when the agent access check refuses.** DB-R27 sets `failed` with "agent no longer
    available" but names no status. Default: the route returns `start_run`'s existing refusal (403
    `agent_access_required`, or 404 for a hidden agent) and the pin is set `failed` with that reason,
    so the tile shows it on the next poll.
11. **How a person reaches `/dashboard`.** The spec adds the route only. Default: one "Dashboard" entry
    in the left sidebar (`src/components/sidebar/Sidebar.tsx`), noted as a class B spec change row at
    approval. Alternative: no entry (link only).
12. **"Open in chat" for a page tile.** The side panel lives on a chat route (`ChatPage` `?page=`), and
    `Page` carries `spaceId` but no thread. Default: open the Space's new-thread chat with
    `?page=<pageId>` (`/workspaces/<spaceId>/threads/new?page=<pageId>`), W3 to confirm the app's
    workspace id is the Space id; if not, the `/pages/:pageId` deep link.
13. **Scenario count is 13, playbook cap is 8.** Default: keep the spec's 13 (9 process in VAM, 4
    mocked UI titles); no merge (2a precedent).

**Phase close:** all waves merged into the lane; the 13 scenarios `active` and green; DB-R lines `met`
with PR links; question answers recorded in the spec changes table where they are spec changes (4, 7,
10, 11); team checklist (pin a card and a tool card from chat, size and drag tiles, refresh, see a
failed refresh, Inbox tile click); release on the owner's word, after lane 1.

**Team checklist — Phase 2b** (written at the close from the scenarios above)

## Explicitly later

- Stored-call refresh with no machine or model (lane 6; may share `POST /v1/pins/{pin_id}/refresh`).
- PG-R47 (app page render), lane 4.

## Progress log

| Date | Phase | What landed |
|---|---|---|
| 2026-12-08 | 2a | Tracker opened; 2a breakdown written (5 waves, 5 PRs) |
| 2026-12-08 | 2a W2 | PG-2a.5 and 2a.6 built: microVM read through `walk_ext4_image` with an only-list (`vam_storage::MemoryReader`, entry pass then a pass per set of named files), rate limit, caps, orphan sweep, prune past 20, retention erase, App-owner rule; PG-R2 scenario active (mock `alsoToolCalls` in `vam-inference`); a Space has one owner, so no owner check on republish (test `two_owners_never_share_a_space_id`) |
| 2026-12-08 | 2b | 2b breakdown written (4 waves, 4 PRs; 13 scenarios) |
| 2026-12-09 | 2b W1 | DB-2b.1 to 2b.3 built: `pins` table and store (`pins.rs`), five pin routes with SHA-256 ETag and 304 (`api/pins.rs`), tool card pins from the run's card event and thread log arguments, page delete and App erase drop pins, OpenAPI and TS SDK, App key 403 in the sweep; `originThreadId` on `Page` (class A row); 5 VAM scenarios active and green; Pin timestamps are unix seconds (the app client's shape), refusal bodies carry `code: already_pinned` / `order_mismatch` |
| 2026-12-09 | 2b W2 | DB-2b.4 to 2b.6 built: `POST /v1/pins/{id}/refresh` (`api/pin_refresh.rs`), `RunSource::CardRefresh` (`card_refresh:<pinId>`, system surface), `card_refresh.rs` (prompts, hourly cap, 300 s), pin state hooks (`pins::on_run_state` beside `delegation::on_run_state`; publish hook in `page_publish`); OpenAPI and TS SDK; 4 refresh scenarios active and green. The pin takes `running` and the run id before the run starts (one conditional UPDATE, so two refreshes together start one run), every later change is a conditional UPDATE on the run id (a stale run never flips a newer refresh; publish then fail stays idle). Scenario mock fix: the busy scenario's `slow` and `refresh` steps got a text fallback rule for the resumed turn after an approval. Open: a vamd crash between the claim and the run row leaves a pin `running` with no run (no spec rule; reported); no `run.finished` notification rule for refresh runs (spec silent). Class A rows: DB-R18 (no key, no dedupe), DB-R27 (route returns the start refusal) |
