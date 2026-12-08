# Workstream: share-links (Pages lane 3)

```yaml
status: done
slug: share-links
current_phase: none (phase 3 verified; next /release)
design_docs:
  - design/pages-share-links.md
```

Design: `design/pages-share-links.md` (sections 2 to 6, 8). Spec:
`spec/features/share-links/1-share-links.md` (approved 2026-12-08 09:50Z, SL-R1 to SL-R40). Plan:
https://claude.ai/artifact/CF1jcYoZCJuyuKh6TQWMMB

## Goal

The owner of a document, deck or card lets named people or the whole org read it at
`<appUrl>/p/<pageId>`. vamd checks the reader on every page and asset read, at that moment, and
answers anyone else with the same 404 a missing page gets. Readers see the current version, read
only, under a banner naming the owner and the agent. The owner sees who opened it; an org admin can
turn whole-org sharing off for the node.

## Out of scope

- Anyone-with-the-link, a "shared with me" list, pinning shared cards (Later).
- Viewer refresh, viewers using action buttons, groups, comments, edit rights, expiry (Later).
- A viewer page served by vamd for nodes with no web app; share to Slack or email (Later).

## Locked decisions

Do not re-litigate without editing this list. From the spec front matter (owner approval, Roshan
2026-12-08 09:05Z).

1. Three audiences, set by the owner: only me (`owner`), named people (`users`), whole org (`org`).
2. A reader outside the audience gets the same 404 body as a missing page.
3. One node setting `orgSharing`, on by default, set by an org admin through `GET/PUT /v1/node/sharing`.
4. Viewers cannot re-share.
5. Anyone-with-the-link is not in this phase.
6. Who opened a page is a `readers` field on the audience route.
7. vamd adds `shareUrl` to the owner's page read.
8. An `org` viewer needs no access to the agent that made the page.
9. Cards are Blocks and are read through the same page GET as documents and decks (Blocks research,
   8 Dec 09:05Z).
10. Inherited from lane 2 (artifacts-dashboard locked decision 5): the viewer is a side panel beside
    the chat (`?page=<pageId>`); `/pages/:pageId` is only a deep link inside the signed-in layout.

## Status legend

- `[ ]` not started
- `[~]` in progress
- `[x]` done (code + tests, or merged)

## Phases

### Done phases

| Phase | Name | Done |
|---|---|---|
| 3 | Share links | 2026-12-08 (VAM PR 361, Squrell-App PR 87) |

### Phase 3 — Share links

**Goal:** audience fields and routes, the check on page and asset reads, the read log, the node
sharing setting (VAM); `/p/:pageId`, the viewer banner, the read-only bridge filter and the Share
dialog (Squrell-App).  
**Status:** breakdown written 2026-12-08, not approved.  
**Depends on:** lane 2 phase 2a W1 (merged into this lane at `248a000`: `pages`, `page_versions`,
the five page routes). Squrell-App W3 and W4 also depend on lane 2 2a **W3** (PG-2a.7: page service,
`PageView`, `/pages/:pageId`, side panel), not built yet (see the wave table). Lane 1 1b (bridge v1,
`PageFrame`, `LinkConfirm`) is on `origin/feat/artifacts-dashboard` at `efdc6a9`.  
**Spec:** `spec/features/share-links/1-share-links.md` (40 live ids, SL-R1 to SL-R40).  
**Plan:** not approved (breakdown below).  
**Exit:** every wave merged with CI green; the 11 scenarios below `active` and green (7 VAM process
in the wave PRs' `CI:` runs, 4 Squrell-App titles strict-green in `E2E_SPECS`); every SL-R
`Status: met`.

**Code map** (VAM `248a000` on `feat/share-links`, Squrell-App `origin/feat/artifacts-dashboard` at
`efdc6a9`; spec line numbers were VAM `193165b`, Squrell-App `d61e7f6`)

VAM (`crates/vam-orchestrator/src/` unless named):
- Page store: `pages.rs:18-61` `initialize_schema` (`pages`, `page_versions`; no audience columns),
  called at `workflow.rs:705`. Add-column precedent with an existing-column tolerance:
  `users.rs:1535` (`ALTER TABLE users ADD COLUMN deactivated_at`). Owner-filtered reads:
  `pages.rs:279` `get_page(owner, id)` (owner via `owner::resolved_owner`, `owner.rs:621`: empty is
  `local`), `:297` `list_pages` (owner only: SL-R37 already holds), `:340` `get_page_version`,
  `:359` `delete_page` (one transaction: versions then page; SL-R16 adds two deletes here). Store
  tests at `pages.rs:450-649`.
- Page routes: `api/pages.rs:26-32` `routes()`; `:48-69` `page_json` (has `spaceId`, `path`,
  `agent {urn, name}`, `owner {userId, displayName}`; no `refresh`, no `cleanReport`, no run id);
  `:72-78` `owned()` is the single owner gate used by all four id routes; `get_page` `:162-212`
  returns `{page, version:{version, createdAt, html, clean, assets}}` (`clean` is the lane 1
  `CleanPage`, whose `warnings` are what `page_versions.clean_report` stores); `list_versions`
  `:214-239`; `get_asset` `:241-285`; `delete_page` `:287-299`. Router merge `api/mod.rs:259`
  (pages), `:257` (node notify). Integration tests `tests/pages_api_tests.rs` (world `:32`, keys
  `:62`, publish `:105`; another-member test `:210`).
- Users: `users.rs:32` `OPERATOR_USER_ID = "operator"`, `:37` `LOCAL_USER_ID = "local"`, `:148`
  `deactivated_at`, `:161` `is_deactivated`, `:1128` `get_user`. A deactivated user's keys are revoked
  (`keys.rs:715`) and refused at authentication (`keys.rs:817`), so their requests are 401 before any
  handler (question 4). Session tokens stamp the user id; the bootstrap key's owner is `operator`
  (`api/auth.rs:31-36`), so in process scenarios a page published as the Owner identity is owned by
  the seeded `operator` row.
- People: `api/people.rs:101-105` is the exact exclusion filter SL-R21 needs (`deactivated_at IS
  NULL`, not caller, not `operator`/`local`, not `marketplace:%`); `:139` `answer` builds the `Person`
  body (`userId`, `label`, `username`, `role`, `hasAssistant`); openapi `Person` `:6582`.
- App keys: `api/auth.rs:290` `app_key_allows`, rows matched at `:308`; `app_key_narrowing_layer`
  `:325` refuses before the handler, so an App key gets **403** on every page route (PG-R49), never
  the handler's 404 (question 4). Route sweep `tests/apps_api.rs:600-606` (page routes listed as
  refused), `:830`.
- Node setting pattern: `node_notify.rs:45` `app_url` (`shareUrl` source), `:151-162` single-row
  table `node_notify_settings`, `:173` `node_notify_settings()` (default when no row), `:197`
  `put_node_notify_settings`. Route pattern `api/node_notify.rs:66-90` (scope check, then
  `require_idempotency_key` `api/auth.rs:896`: the header is required, not replayed). Admin scope
  `keys.rs:23` `USERS_ADMIN_SCOPE`; `AuthContext::has_users_admin` `api/auth.rs:43`.
- Rate limit: `api/rate_limit.rs:475` `key_layer` charges **every authenticated request** to its
  key's bucket (per key, not per user; `:1-9`). Shared reads are already charged; SL-R39 is a test
  (question 5). The only per-user limiter is `PerUserLimiter` `:237` (people search).
- Sweep: no daily sweep exists. The store sweeper in `bin/vamd.rs:981` ticks every 60 s and already
  prunes notifications by age (`notifications.rs:2003` `prune_notifications`, 90-day warn retention
  `:19`) at `bin/vamd.rs:1012` (question 6).
- Space erase: `app_retention.rs:324-352` `erase_space_rows` has **no page rows yet** (PG-R28 is
  lane 2 W2, PG-2a.6, unmerged).
- Contract: `docs/api/openapi.yaml` pages `:544-666`, `PageRead` `:10408`, `Person` `:6582`;
  `/v1/node/notify` is not in openapi. TS SDK `sdk/typescript` `npm run gen` (CI "Types match").
- e2e: world piece `e2e/world/agent-that-publishes-pages.yaml` and the lane 2 mock in
  `e2e/scenarios/a-page-another-member-owns-reads-as-missing.yaml` (write html, write png, publish:
  reuse as is). `identity-request` has `fields` with `absent`, `lacks`, `remember`, `body` with
  `{<alias>.userId}`, `idempotencyKey` (`e2e/README.md:478-490`); the same org piece twice under
  `as:` (`member-cannot-move-another-members-space.yaml`); deactivate step
  (`a-tag-that-is-not-a-colleague-is-refused.yaml:23`). Node-setting teardown precedent:
  `crates/vam-e2e/src/identity.rs:954-960` marks a write to `/v1/node/theme` or
  `/v1/node/primary-agent`, `engine.rs:891`, `:924` put the default back.

Squrell-App (`origin/feat/artifacts-dashboard`, `efdc6a9`):
- Router: `src/App.tsx:353` is a **`HashRouter`**; a plain path `/p/pg_x` reaches the app as hash
  `#/` (question 1). Path precedent: the OAuth callback is detected from `window.location.pathname`
  before the router (`App.tsx:343-345`).
- `src/routes/AppRoutes.tsx:144` signed-in layout `path="/"`; redirect save into
  `squrell_redirect_target` `:154-168` (the spec's `:134-147` was main); restored at `:64-72`;
  children `:172-225` (no `/pages/:pageId` yet). Tests `src/routes/AppRoutes.test.tsx:315-357`.
- Frame: `src/pageframe/PageFrame.tsx:40-63` props (`page: CleanPage`, `readOnly`, `tile`,
  `onAction`, `openUrl`); message switch `:181-226` handles frame-to-host `ready`, `size`, `scroll`,
  `open` (to `LinkConfirm` `:281`), `action` (with `readOnly` it replies `ACTIONS_UNAVAILABLE`,
  `:217-219`, no log). `print` and `theme` are host-to-frame. Message types `src/pageframe/bridge.ts:18-29`.
  Tests `src/pageframe/PageFrame.test.tsx`.
- Not built (lane 2 2a W3, PG-2a.7): `src/services/pages.ts`, `PageView`, `PageSidePanel`,
  `/pages/:pageId`, Print.
- People: `src/services/people.ts:32` `searchPeople(q)`; `src/components/dashboard/MentionPicker.tsx:32`
  (props `query`, `onPick`, `search`; shows a "can't receive requests yet" hint for people with no
  assistant, `:11`, which is wrong for sharing).
- Platform: `src/services/platform` `isTauri()` (used at `src/utils/citations.ts:35`).
- e2e: `e2e/page-frame.spec.ts:23-27` pending pattern (`PAGE_FRAME_STRICT=1`,
  `test.fail(!strict, "not built yet")`), `e2e/fixtures/pageFrameMock.ts`,
  `e2e/fixtures/askColleagueMock.ts:38-40` (people fixtures); `E2E_SPECS` in
  `.github/workflows/pr-tests.yml:26-33`. Squrell-App is private: each PR run is billed.

**Scenario delta** (from the spec's "Scenarios to add"; no existing scenario is changed or retired.
The lane 2 scenario `a-page-another-member-owns-reads-as-missing` guards `api/pages.rs` and must stay
green: its pages keep `audience = owner`.)

| Scenario | Change | Layer | Given | SL ids | Why |
|---|---|---|---|---|---|
| `a-page-shared-with-named-people-reads-for-them-only` | new | process | `org-admin`, `agent-that-publishes-pages`, `org-member` as `reader`, `org-member` as `outsider` | R2, R3, R8, R10, R19 | named-people reads and the viewer shape |
| `an-org-page-reads-for-every-active-member` | new | process | `org-admin`, agent, `org-member` as `author`, `org-member` as `reader` | R2, R7, R20 | whole org; seeded `operator` is never a reader |
| `turning-org-sharing-off-hides-org-pages` | new | process | `org-admin`, agent, `org-member` as `reader` | R6, R22, R23, R24 | node switch |
| `a-removed-reader-gets-not-found-on-the-next-read` | new | process | `org-admin`, agent, `org-member` as `reader` | R4, R5 | no cache; assets checked |
| `a-viewer-cannot-see-or-change-the-audience` | new | process | `org-admin`, agent, `org-member` as `reader` | R12, R18, R37 | no re-share |
| `the-owner-sees-who-opened-a-shared-page` | new | process | `org-admin`, agent, `org-member` as `reader` | R13, R17 | read log |
| `a-bad-audience-is-refused` | new | process | `org-admin`, agent, `org-member` as `gone` | R21 | validation |
| `a-shared-link-opens-read-only-with-a-banner` | new | Squrell-App e2e, Desktop Web, vamd mocked | session mock; `GET /v1/pages/pg_x` with `viewerMode: viewer`, assets | R29 | viewer mode |
| `a-link-the-reader-may-not-see-shows-not-found` | new | Squrell-App e2e, mocked | `GET /v1/pages/pg_x` 404 | R31 | not found |
| `the-owner-shares-a-page-from-the-share-dialog` | new | Squrell-App e2e, mocked | `viewerMode: owner` with `shareUrl`, audience GET/PUT, people | R9, R28, R32, R33 | Share dialog |
| `an-unsigned-reader-signs-in-and-lands-on-the-page` | new | Squrell-App e2e, mocked | no session; login mock; page mock | R27 | sign in and come back |

Sketches (given / when / then; the wave 0 agent writes the YAML and Playwright, a build wave may not
edit a `then`). Every VAM scenario publishes with the lane 2 three-step mock (`write-html`,
`write-png`, `publish` of `report.html` + `chart.png`, title "Q3 report"), remembers `pg` from
`GET /v1/pages` as the publisher, and ends with the publisher's `DELETE` (shared node).

- **named people.** When the owner (`org-admin`) publishes, then `PUT /v1/pages/{{pg}}/audience`
  `{audience: users, userIds: ["{reader.userId}"]}` (200, `audience: users`,
  `users.0.userId: {reader.userId}`). Then as `reader` `GET /v1/pages/{{pg}}` is 200 with
  `viewerMode: viewer`, `page.title: Q3 report`, `page.spaceId`, `page.path`, `audience`, `shareUrl`
  all `absent`; `reader` asset `chart.png` 200; as `outsider` the page is 404 with the same body as
  `GET /v1/pages/pg_nosuchpage00` (both `contains: page not found`); as the owner 200 with
  `viewerMode: owner`, `audience: users`.
- **whole org.** When `author` publishes (`chat as: author`), `PUT ... {audience: users, userIds:
  ["{reader.userId}"]}` then `PUT ... {audience: org}` (200, `users: []`). Then `reader` reads 200
  `viewerMode: viewer`; `org-admin` (the bootstrap key, seeded `operator`) reads 404; `author` reads
  `viewerMode: owner`.
- **org sharing off.** When the owner publishes and sets `org`. Then `reader` reads 200; `reader`
  `GET /v1/node/sharing` 403; `org-admin` `GET /v1/node/sharing` 200 `orgSharing: true`; `org-admin`
  `PUT /v1/node/sharing {orgSharing: false}` with `idempotencyKey` 200 `orgSharing: false`; `reader`
  page 404; owner `GET .../audience` 200 `audience: org`, `orgSharing: false`; owner `PUT ...
  {audience: org}` 403 `org_sharing_off`; `PUT /v1/node/sharing {orgSharing: true}`; `reader` 200
  again. Teardown puts `orgSharing: true` back (W0 harness change).
- **removed reader.** When the owner shares with `reader`; `reader` reads the page and asset (200).
  Then the owner `PUT {audience: owner}`; at once `reader` asset 404 and page 404; owner page 200.
- **viewer cannot.** When the owner shares with `reader`. Then as `reader`: `GET .../audience` 404,
  `PUT .../audience {audience: org}` 404, `GET .../versions` 404, `DELETE` 404, `GET /v1/pages` 200
  `pages: []`; owner page 200 with `audience: users`.
- **who opened it.** When the owner shares with `reader`; `reader` reads the page twice and the asset
  once; the owner reads the page. Then owner `GET .../audience` 200 with
  `readers.0.userId: {reader.userId}`, `readers.0.count: 2`, `readers.0.version: 1`,
  `readers.1: absent` (assets and the owner's own reads are not logged).
- **bad audience.** When the owner publishes; `org-admin` deactivates `gone`. Then `PUT .../audience`
  is 400 `audience_invalid` for `{audience: everyone}`, `{audience: users}` (no ids),
  `{audience: users, userIds: []}`, `userIds: [usr_nosuchuser]`, `[operator]`, `["{gone.userId}"]`,
  `["{org-admin.userId}"]` (own); `GET .../audience` is 200 `audience: owner`, `users: []`.
- **read-only link (app).** Given a signed-in session and a page mock with `viewerMode: viewer`,
  owner "Navya Rao", agent "Reporter". When the browser opens `/p/pg_x`. Then the banner reads
  "Shared by Navya Rao · made by agent Reporter · read only", the page shows in the frame, and no
  Share, Pin or Refresh button is visible.
- **not found (app).** Given `GET /v1/pages/pg_x` answers 404. When the browser opens `/p/pg_x`. Then
  "This page does not exist or you do not have access" shows and no frame.
- **Share dialog (app).** Given `viewerMode: owner`, `shareUrl: https://app.example.test/p/pg_x`,
  audience GET (`audience: owner`, `orgSharing: true`, one reader row), people mock. When the owner
  opens `/p/pg_x`, clicks Share, picks named people, types "na", picks Navya, saves, clicks Copy link.
  Then the view is the owner's (no banner); the PUT body is `{audience: users, userIds: [usr_navya]}`;
  the clipboard holds the `shareUrl`; "Who opened it" lists the reader row.
- **unsigned reader (app).** Given no session. When the browser opens `/p/pg_x`. Then the login page
  shows; after a mocked sign-in the URL is the page route and the page shows.

Requirements proved by unit or integration tests (`Unproven:` in the spec), and where they go:

| SL id | Test | File |
|---|---|---|
| R1 | share tables exist with the design columns | `crates/vam-orchestrator/src/pages.rs` (beside `:450`) |
| R3 (owner deactivated half), R7 (deactivated, `local`, `marketplace:` halves) | access check refuses each | `crates/vam-orchestrator/src/page_share.rs` (new) |
| R9 | owner page read adds `audience` and `shareUrl` (set and unset `appUrl`) | `crates/vam-orchestrator/tests/pages_api_tests.rs` |
| R10 | viewer page read leaves out owner fields | same |
| R11 | viewer old version 404 (page and asset) | same |
| R39 | shared page reads count toward the key bucket (429 once spent) | same |
| R14 | read log failure does not fail the read | `page_share.rs` |
| R15 | read log sweep deletes rows older than 90 days | `page_share.rs` |
| R16 | page delete and Space erase remove audience and reads | `pages.rs` (beside `:629`), `app_retention.rs` tests |
| R38 | audience PUT drops deactivated users | `tests/pages_api_tests.rs` |
| R25 | node sharing PUT errors (400 bad body, 403 member, missing key) | `tests/pages_api_tests.rs` |
| R26 | App key refused on the four new routes | `tests/apps_api.rs` (list at `:600-606`) |
| R30 | viewer frame drops action messages and logs | Squrell-App `src/pageframe/PageFrame.test.tsx` |
| R40 | viewer frame `open` shows the link-out confirm | same |
| R34, R35, R36 | dialog org off; no app url on web; no app url on desktop | Squrell-App `src/components/pages/ShareDialog.test.tsx` (new) |

**Benchmark delta** (playbook §11): none.

**Wave 0 — scenarios** (written as `pending`, red for the right reason)

- [x] **SL-3.0** VAM: the 7 process scenarios above in `e2e/scenarios/`, `status: pending`,
  `expectFail` at the first step that needs the new behaviour (the first `PUT .../audience`, class
  `product`), `guards` `api/pages.rs`, `pages.rs`, `page_share.rs`, `api/node_sharing.rs`. Harness:
  a write to `/v1/node/sharing` marks the scenario (`identity.rs:954-960` pattern) and teardown puts
  `{orgSharing: true}` back with the bootstrap key, 404 or 405 ignored (`engine.rs:924` pattern);
  one line in `e2e/README.md` beside the theme teardown. Check: `cargo run -p vam-e2e -- check`;
  `scripts/e2e/run.sh --scenarios <the 7>` each red at its step, class `product`; the lane 2
  scenario still green.
- [x] **SL-3.0b** Squrell-App: `e2e/share-links.spec.ts` with the 4 titles, `pending()` unless
  `SHARE_LINKS_STRICT=1` (the `page-frame.spec.ts:23-27` pattern), `e2e/fixtures/shareLinksMock.ts`
  (session or none, login, `GET /v1/pages/pg_x` owner, viewer and 404 bodies, assets, audience GET/PUT,
  `GET /v1/people`, `GET /v1/node/theme`); added to `E2E_SPECS`. Opened as a **draft PR that stays
  open for W3**. Check: `yarn tsc --noEmit`; strict run fails all four at the step that needs the
  route, banner or dialog; non-strict `E2E_SPECS` passes.

**Items**

- [x] **SL-3.1** (W1; R1) `pages.rs` `initialize_schema`: `ALTER TABLE pages ADD COLUMN audience TEXT
  NOT NULL DEFAULT 'owner' CHECK (audience IN ('owner','users','org'))` and `audience_updated_at
  INTEGER` (tolerate an existing column, `users.rs:1535`); `page_audience_users` and `page_reads` as
  design section 3 (index `page_reads(page_id, last_at)` for the readers list, `page_reads(day)` for
  the sweep). `PageRow` gains `audience`. `node_sharing.rs` (new): single-row table and
  `node_org_sharing() -> bool` (true when no row), `put_node_org_sharing(bool)`, `node_notify.rs:151-216`
  pattern. Tests: R1.
- [x] **SL-3.2** (W1; R2, R3, R5, R6, R7, R12, R37) `page_share.rs` (new): `page_access(store,
  caller, page_id) -> Owner(PageRow) | Viewer(PageRow) | None`, one store read per call, nothing
  cached. Owner: `resolved_owner(caller) == owner_user_id`. Viewer: the owner row is active, the
  caller is an active user that is not `operator`, `local` or `marketplace:%` and not an App key,
  and either `audience = users` with a `page_audience_users` row or `audience = org` with
  `node_org_sharing()` on. `api/pages.rs`: `get_page` and `get_asset` call it in place of `owned()`;
  `list_versions`, `delete_page` and `list_pages` keep the owner gate. Every refusal is
  `missing()` (`api/pages.rs:40`). Tests: the R3 and R7 unit rows; Opus review agent reads this file.
- [x] **SL-3.3** (W1; R4, R8, R9, R10, R11) Response shape: top-level `viewerMode` beside `page` and
  `version`; owner adds `audience` and `shareUrl` (`<app_url>/p/<pageId>` from
  `node_notify_settings().app_url`, else null); viewer drops `page.spaceId`, `page.path` and the
  clean report (question 3); viewer `?version=` not current is 404 on page and asset. Tests: R9, R10,
  R11.
- [x] **SL-3.4** (W1; R13, R14, R39) After an allowed viewer page read (not asset): upsert
  `page_reads (page_id, reader, UTC day)` setting `version`, `count = count + 1`, `first_at` on insert,
  `last_at`; a failure is `tracing::warn!` and the read answers. Rate limit: no code (key bucket,
  question 5). Tests: R14, R39.
- [x] **SL-3.5** (W1; R16 delete half, R17, R18, R19, R20, R21, R38) `GET/PUT
  /v1/pages/{id}/audience` in `api/pages.rs` (owner gate, else 404; scope `runs:write`). GET body
  `{audience, users:[Person], orgSharing, shareUrl, readers}`; readers joined to users for
  `displayName`, last 90 days, `last_at` desc, 200 max. PUT body `{audience, userIds?}`: unknown
  audience, `users` without 1 to 50 ids, or an id that fails the `api/people.rs:101-105` rules or is
  the owner's: 400 `audience_invalid`, nothing written; `org` while `orgSharing` off: 403
  `org_sharing_off`; else in one transaction set `audience`, `audience_updated_at`, replace rows
  (none for `owner`/`org`), dropping stored ids now deactivated; answer the GET body; no receipt.
  `delete_page` (`pages.rs:359`) also deletes the page's audience and read rows. OpenAPI for both
  routes and the changed `PageRead` (`viewerMode`, `audience`, `shareUrl`), SDK regen, route sweep
  rows. Tests: R16 delete, R38.
- [x] **SL-3.6** (W2; R22 route half, R23, R24, R25) `api/node_sharing.rs` (new): `GET /v1/node/sharing`
  and `PUT` (`users:admin`, else 403; PUT needs `Idempotency-Key`; body exactly `{orgSharing: bool}`,
  else 400), merged at `api/mod.rs:257`. Tests: R25.
- [x] **SL-3.7** (W2; R15, R16 erase half, R26) `prune_page_reads(now)` (rows with `day` older than
  90 days) called from the store sweeper beside `bin/vamd.rs:1012` (question 6); `erase_space_rows`
  (`app_retention.rs:324`) deletes the Space's pages' audience and read rows (subquery on
  `pages.space_id`), placed before PG-R28's page delete (question 8). OpenAPI for the two node routes,
  SDK regen, route sweep rows for all four new routes (R26). Tests: R15, R16 erase, R26.
- [x] **SL-3.8** (W3; R27, R28, R29, R31) Squrell-App: `/p/:pageId` inside the signed-in layout
  (`AppRoutes.tsx:172-225`), link form per question 1; loads `GET /v1/pages/{id}` through lane 2's
  page service; `viewerMode: owner` renders the same `PageView` as `/pages/:pageId`; `viewer`
  renders it with a host banner "Shared by <page.owner.displayName> · made by agent
  <page.agent.name> · read only" and no Share, Pin or Refresh; 404 shows "This page does not exist or
  you do not have access". Unit: `AppRoutes.test.tsx` redirect kept for `/p/...`.
- [x] **SL-3.9** (W3; R30, R40) `PageFrame` viewer mode (new prop `viewer`, implies `readOnly`): in
  the switch at `PageFrame.tsx:181-226` an `action` is dropped with a `console.warn` (question 2);
  `open` goes to `LinkConfirm` unchanged. Unit: R30, R40.
- [x] **SL-3.10** (W4; R32, R33, R34, R35, R36) `src/components/pages/ShareDialog.tsx` and a Share
  button in `PageView`'s owner header (side panel and full page, question 7):
  `src/services/pageShare.ts` (audience GET/PUT); audience radio (only me, named people, whole org);
  people picker on `searchPeople` (2+ characters; question 9); chosen people as removable chips; Save
  sends the PUT; Copy link copies `shareUrl`, or on web with null `<window.location.origin>/p/<id>`
  (form per question 1), on desktop (`isTauri()`) with null the text "Ask your admin to set the app
  address"; whole org disabled with its reason when `orgSharing` is false; "Who opened it" lists
  `readers` (name, last opened, count). Unit: R34, R35, R36.

**Coverage:** W1 R1 to R14, R16 (delete), R17 to R21, R37 to R39; W2 R15, R16 (erase), R22 to R26;
W3 R27 to R31, R40; W4 R32 to R36. R6 is coded in W1 and proven by W2's scenario. All 40 ids placed.

**Waves**

VAM PRs run the fast tier plus their `CI:` scenarios. Squrell-App's `CI:` line names what the wave
turns green; `pr-tests.yml` always runs tsc, vitest and the mocked `E2E_SPECS`. One wave at a time.
No wave touches a VM path (`lane=no` throughout).

| Wave | Items | Turns green | Requirements | Repo | Model | Lane | Budget | Depends on | CI | Status | PR |
|---|---|---|---|---|---|---|---|---|---|---|---|
| 0 | SL-3.0, 3.0b | none (11 red, right reason) | none | VAM PR + Squrell-App draft PR (stays open for W3) | Sonnet 5.5 low (scenarios and mocks in existing styles) | no | ~150K tokens, 60 min | approval | VAM `CI: scenarios=a-page-shared-with-named-people-reads-for-them-only,an-org-page-reads-for-every-active-member,turning-org-sharing-off-hides-org-pages,a-removed-reader-gets-not-found-on-the-next-read,a-viewer-cannot-see-or-change-the-audience,the-owner-sees-who-opened-a-shared-page,a-bad-audience-is-refused` (pending); App: draft, no run | [ ] | |
| 1 | SL-3.1 to 3.5 | 6 VAM process scenarios (all but org sharing off) | R1 to R14, R16 delete, R17 to R21, R37 to R39 | VAM | Sonnet 5.5 high (auth boundary: the check decides who reads a page; playbook §2) plus an Opus 5.5 high review agent on `page_share.rs` and the two read handlers (question 10) | no | ~500K tokens, 240 min | 0 | `CI: scenarios=a-page-shared-with-named-people-reads-for-them-only,an-org-page-reads-for-every-active-member,a-removed-reader-gets-not-found-on-the-next-read,a-viewer-cannot-see-or-change-the-audience,the-owner-sees-who-opened-a-shared-page,a-bad-audience-is-refused,a-page-another-member-owns-reads-as-missing lane=no` | [ ] | |
| 2 | SL-3.6, 3.7 | `turning-org-sharing-off-hides-org-pages` | R15, R16 erase, R22 to R26 | VAM | Sonnet 5.5 high (admin-scoped node setting, sweeper, erase path) | no | ~250K tokens, 120 min | 1 | `CI: scenarios=turning-org-sharing-off-hides-org-pages,an-org-page-reads-for-every-active-member lane=no` | [ ] | |
| 3 | SL-3.8, 3.9 | `a-shared-link-opens-read-only-with-a-banner`, `a-link-the-reader-may-not-see-shows-not-found`, `an-unsigned-reader-signs-in-and-lands-on-the-page` | R27 to R31, R40 | Squrell-App (the W0 draft PR, marked ready) | Sonnet 5.5 high (router and frame filter on the security edge of the frame) | no | ~300K tokens, 150 min | VAM W1 (route shape); **lane 2 2a W3 (PG-2a.7) merged into `feat/artifacts-dashboard` and that merged into Squrell-App `feat/share-links`** (fallback below) | `CI: e2e=a-shared-link-opens-read-only-with-a-banner,a-link-the-reader-may-not-see-shows-not-found,an-unsigned-reader-signs-in-and-lands-on-the-page unit=src/pageframe/PageFrame.test.tsx,src/routes/AppRoutes.test.tsx` | [ ] | |
| 4 | SL-3.10 | `the-owner-shares-a-page-from-the-share-dialog` | R32 to R36 | Squrell-App | Sonnet 5.5 high (as briefed; a dialog in an existing style, medium would do) | no | ~250K tokens, 120 min | 3; VAM W1 (audience route shape) | `CI: e2e=the-owner-shares-a-page-from-the-share-dialog unit=src/components/pages/ShareDialog.test.tsx` | [ ] | |

**Lane 2 dependency and fallback (W3, W4).** W3's owner view (R28: "same view as `/pages/:pageId`")
and viewer view (R29: "lane 2's viewer") are lane 2's `PageView`; W4's Share button sits in its
header. Default: W3 starts only after PG-2a.7 is merged into this lane. Fallback, on the owner's word
only if lane 2 W3 slips: W3 builds `/p/:pageId` that loads `GET /v1/pages/{id}`, turns assets into
`data:` URLs and renders `PageFrame` (with `viewer` for viewers) directly, under the file names
PG-2a.7 plans (`src/services/pages.ts`, `src/components/pages/PageView.tsx`) so lane 2 builds on it
rather than conflicting; no Print, slides or side panel (those stay lane 2's). R28 is then met only
when lane 2 lands `/pages/:pageId` on the same `PageView`. W4 needs the same `PageView` header.

Decide lines (playbook §11):
- W1: `Decide: NOW — proof 3 (the check and audience routes are the phase), cost 2`.
- W2: `Decide: NOW — proof 2 (admin switch and retention are the spec's safety floor), cost 1`.
- W3: `Decide: NOW — proof 3 (no reader sees a link without it), cost 1; trigger: PG-2a.7 merged`.
- W4: `Decide: NOW — proof 3 (owners cannot share without it), cost 1`.

**Order and cost.** W0 → W1 → W2 → W3 → W4. Five PRs: three VAM (free Actions), two Squrell-App
(two billed runs of about 25 minutes). About 1.45M tokens in all. W3 may start beside W2 only if the
orchestrator allows (different repo, no shared file) and lane 2 W3 has landed.

**Open questions** (each with a default)

1. **The app uses a `HashRouter` (`App.tsx:353`), so `<appUrl>/p/<pageId>` (SL-R9) does not reach a
   `/p/:pageId` route.** Default: keep the spec's link; at boot, before the router mounts, the app
   rewrites a path `/p/<id>` to `#/p/<id>` with `history.replaceState` (precedent: OAuth callback
   path check, `App.tsx:343-345`); nginx already serves the app for `/p/...`. Web fallback copy
   (R35) uses the same `<origin>/p/<id>` form. Alternative: vamd builds `<appUrl>/#/p/<pageId>`
   (spec change to R9, R35).
2. **Bridge allow-list (SL-R30) names height, print, theme and open, but the frame also sends
   `ready` (handshake) and `scroll` (restore), and `print`/`theme` are host-to-frame.** Default: in
   viewer mode keep `ready`, `size`, `scroll` and `open`; drop `action` with a `console.warn` and no
   `result` reply (today `readOnly` replies "Actions are not available here", `PageFrame.tsx:217`).
   Alternative: keep the reply and only add the log.
3. **SL-R10 names `refresh` and `cleanReport`, which `GET /v1/pages/{id}` does not return today; the
   cleaner warnings travel inside `version.clean.warnings`.** Default: viewers get `clean` with
   `warnings: []`; `page.spaceId` and `page.path` removed; tests assert `refresh`, `cleanReport` and
   any run id absent. Alternative: leave `clean` whole.
4. **SL-R7 says 404 for a deactivated user and an App key, but neither reaches the handler:** a
   deactivated user's keys are revoked and refused at auth (401, `keys.rs:715`, `:817`), and an App
   key is refused by the allowlist (403, `api/auth.rs:325`). Default: the check also refuses both
   (unit tests), the edges keep their 401 and 403; the org scenario proves R7 with the seeded
   `operator` (bootstrap key) reading a member's org page as 404. Record a spec changes row.
5. **SL-R39 says "the existing per-user API rate limit"; the existing limit is per key
   (`rate_limit.rs:475` charges every authenticated request).** Default: no code; a test shows a
   viewer read is charged to the reader's key bucket and refused with 429 once spent.
6. **No daily sweep exists; the store sweeper ticks every 60 s and prunes notifications by age.**
   Default: `prune_page_reads` runs in that sweeper beside `prune_notifications` (`bin/vamd.rs:1012`),
   an indexed delete on `day`. Alternative: run it at most once per UTC day (a last-run timestamp).
7. **Viewer side panel vs `/p/:pageId` (lane 2 locked decision 5).** No conflict: the side panel is
   the in-chat surface; `/pages/:pageId` is already a full-width deep link in the signed-in layout,
   and `/p/:pageId` matches it (R28). A viewer has no thread for the page, so full width is the only
   form for them. Default: `/p/:pageId` never opens the chat side panel; the Share button sits in
   `PageView`'s owner header, so it shows in the side panel and on both full-page routes.
8. **Space erase.** `erase_space_rows` has no page rows yet (PG-R28, lane 2 W2, unmerged). Default:
   W2 adds the audience and read deletes by subquery on `pages.space_id`, placed before PG-R28's
   page delete; whichever merges second resolves the order in that one function.
9. **People picker.** `MentionPicker` shows "can't receive requests yet" for people with no
   assistant, which is wrong for sharing. Default: reuse `searchPeople` and `MentionPicker` with a
   new optional prop that hides the assistant hint. Alternative: a small list in the dialog.
10. **Model for W1.** The brief allows Opus high for a security-heavy wave; playbook §2 keeps Opus
    for the breakdown and review agents. Default: Sonnet 5.5 high for the build, an Opus 5.5 high
    review agent on `page_share.rs` and the two read handlers before merge. W2 to W4 run Sonnet high
    as briefed (playbook would pick medium; cheaper).
11. **Scenario count is 11, playbook cap is 8.** Default: keep the spec's 11 (7 process, 4 mocked UI
    titles in another repo); 2a precedent (question 2 there).
12. **Who owns pages in scenarios.** The Owner identity is the bootstrap key, owned by the seeded
    `operator` row, so most scenarios share an `operator`-owned page. Default: keep (lane 2 does the
    same); the org scenario publishes as a member (`chat as: author`) so `operator` can be tested as a
    reader. W0 confirms a member can run `agent-that-publishes-pages`; if not, R7's `operator` half
    moves to the `page_share.rs` unit test.
13. **Two Squrell-App PRs.** Default: W3 and W4 separate (two billed runs). Alternative: one PR for
    both (one run, bigger context).

**Phase close:** all waves merged into the lane; the 11 scenarios `active` and green; SL-R lines
`met` with PR links; questions 1, 2, 4 and 5 recorded in the spec changes table if taken; team
checklist (share a page with a colleague, open the link signed out, remove them, turn org sharing
off); release on the owner's word, after lane 2.

**Team checklist — Phase 3** (written at the close from the scenarios above)

## Explicitly later

- Anyone-with-the-link, "shared with me", pinning shared cards, viewer refresh and actions, groups,
  comments, edit rights, expiry, a vamd-served viewer page, share to Slack or email.

## Progress log

| Date | Phase | What landed |
|---|---|---|
| 2026-12-08 | 3 | Tracker opened; phase 3 breakdown written (5 waves, 5 PRs) |
| 2026-12-08 | 3 | W0+W1+W2 in VAM PR 361 (one CI run): 7 VAM scenarios active; SL-R1 to R26, R37 to R39 met (R9 waits on app W4). a-bad-audience-is-refused then.5 removed (bootstrap key has no account; own-id case = then.3 + unit test), coordinator OK 22:21Z. Viewer assets `private, no-store` (review finding). Fix cycles 0. |
| 2026-12-08 | 3 | App W0+W3+W4 in Squrell-App PR 87 (one billed run, 57 e2e + 1733 unit green; merge 7af312d). All 40 SL requirements met; spec verified. Follow-ups: PageView should treat any viewerMode other than `owner` as viewer (today opt-in; safe because PageView passes readOnly and no onAction); SL-R30 requirement line still has the old message list (the spec-changes row has the right one); the /p/ rewrite drops a query string. Fix cycles 0. |
