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
`Status: met` except PG-R47 (waits on lane 4).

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
- [ ] **PG-2a.9** (W4; PG-R8, R44, R45, R46) After 1c's compiler is merged into this lane: kind `card`
  reads only `page.blocks`, `page.json` if present, the snapshot named in `page.json` (else
  `snapshot.json` beside `page.blocks` if present) and the assets they name; `vam_spec::blocks::check`
  (enable feature `blocks` in `vam-orchestrator`); stores those files as chunks in the page manifest,
  no pre-rendered HTML (catalog digest: question 5); `GET /v1/pages/{id}` renders `html` with
  `blocks::render(checked, snapshot, theme, files)` from the version's own snapshot and files, with
  `blocks::Theme` from the node theme and the clock; `kind_not_supported` for `card` removed. Tests:
  Blocks read list, store, GET render.
- [ ] **PG-R47 — deferred, waiting on lane 4.** App page render from the newest snapshot needs kind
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
| 2 | PG-2a.5, 2a.6 | unit only | R6, R12, R14, R18, R28, R35, R39 | VAM | Sonnet 5.5 medium (ext4 image read path in vam-storage and the orchestrator, start-up sweep) | yes (image read) | ~300K tokens, 150 min | 1 | `CI: scenarios=an-agent-publishes-a-document-and-the-owner-reads-it-back,a-page-written-in-the-same-step-is-not-saved lane=yes` | [ ] PR open, 6 process scenarios green locally | VAM (this PR) |
| 3 | PG-2a.7, 2a.8 | 3 Squrell-App titles | R29 to R32, R37, R38, R40, R51 | Squrell-App (the W0 draft PR, marked ready) | Sonnet 5.5 medium (new route, side panel layout in a 2.3k-line view, service, card, deck view) | no | ~400K tokens, 180 min | 1 (route shape); may run beside W2 only if the orchestrator allows (different repo, no shared file) | `CI: e2e=a-published-card-shows-in-chat-in-a-fixed-frame,a-document-opens-in-the-viewer-and-prints,a-deck-opens-in-the-viewer unit=src/utils/outbox.test.ts,src/pageframe/PageFrame.test.tsx` | [ ] | |
| 4 | PG-2a.9 | `an-agent-publishes-a-blocks-card-and-the-card-event-names-the-page` | R8, R44, R45, R46 | VAM | Sonnet 5.5 medium (wires a new module behind a cargo feature; publish and GET paths) | no | ~250K tokens, 120 min | 1, 2; **1c W2 and W3 merged into `feat/page-protocol` and that merged into this lane** | `CI: scenarios=an-agent-publishes-a-blocks-card-and-the-card-event-names-the-page,an-agent-publishes-a-document-and-the-owner-reads-it-back tests=workspace` | [ ] | |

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

## Explicitly later

- 2b: pins, `/dashboard`, pinned tool cards, Inbox tile, card refresh runs.
- PG-R47 (app page render), lane 4.

## Progress log

| Date | Phase | What landed |
|---|---|---|
| 2026-12-08 | 2a | Tracker opened; 2a breakdown written (5 waves, 5 PRs) |
| 2026-12-08 | 2a W2 | PG-2a.5 and 2a.6 built: microVM read through `walk_ext4_image` with an only-list (`vam_storage::MemoryReader`, entry pass then a pass per set of named files), rate limit, caps, orphan sweep, prune past 20, retention erase, App-owner rule; PG-R2 scenario active (mock `alsoToolCalls` in `vam-inference`); a Space has one owner, so no owner check on republish (test `two_owners_never_share_a_space_id`) |
