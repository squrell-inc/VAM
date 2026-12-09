# Workstream: page-apps (Pages lane 4)

```yaml
status: verified
slug: page-apps
current_phase: 4
design_docs:
  - design/pages-apps.md
```

Design: `design/pages-apps.md` (sections 2, 3, 4.1, 4.2, 4.4 to 4.6, 5, 6, 8 phase 1, 9). Plan:
https://claude.ai/artifact/CF1jcYoZCJuyuKh6TQWMMB

## Goal

An agent publishes a Blocks app page (`page.blocks` + `page.json` + a handler). The owner presses a
button; vamd checks the call and forwards it to the Space's machine; the handler runs once with no
network and no secrets; the app shows the page again with the new data. The owner can share the app
as an org template that other members copy and change.

## Out of scope

- Data folder entry, rollback exemption, checkpoint after each call, `durable` (lane 5c).
- `effects` (lane 6; refused here). Long-running app servers, viewer or multi-user calls (Later).
- A run adopting a live app session; memory snapshot of an idle app session (Later).
- Marketplace catalog kind `page` (owner's open choice; not planned here).

## Locked decisions

Do not re-litigate without editing this list.

1. Cards and app pages are Blocks (`page.blocks` + `page.json`); documents and decks are HTML (Roshan, 8 Dec 07:36Z).
2. No snapshot route: vamd renders the app page through lane 2's page-version GET (Blocks research, approved 8 Dec 09:05Z).
3. A person's click reaches the machine through vamd, deviating from the runtime placement rule (`design/agent-runtime.md:667`), approved 8 Dec.
4. New vsock method `RunAppHandler`; `ExecuteTool` unchanged. One-shot handler per call.
5. Handlers get no network and no secrets; a Landlock network rule (ABI 4) denies TCP connect.
6. `VAMD_APP_IDLE_SECS` default 300. Templates are org-only. Calls join a live run's session.
7. New column `sessions.origin` and new table `page_app_calls` (one shared call-record table; lanes 6b and 6c add nullable columns and kinds).
8. A run start ends and commits a live app session first. A template copy uses the template's `agentUrn`. Marketplace later.

## Status legend

- `[ ]` not started
- `[~]` in progress
- `[x]` done (code + tests, or merged)

## Phases

### Done phases

| Phase | Name | Done |
|---|---|---|

### Phase 4 — Page apps

**Goal:** `page_publish` kind `app`, the call route with its gate and call records, app sessions
(start, join a live run, end on idle or run start), the guest `RunAppHandler`, server render of the
app page with its newest snapshot, the template routes, and in Squrell-App the action wiring, error
display, templates list, "Use this copy" and "Change this".  
**Status:** breakdown written 2026-12-08, not approved.  
**Depends on:** lane 2 2a W1 (merged here at `7116ae7`: `page_publish`, `pages`/`page_versions`,
page routes); lane 1 1c W2 Blocks checker (merged here at `5453e06`: `vam_spec::blocks::check`).
W6 only: lane 1 1c W3 `blocks::render` (not built), lane 2 2a W4 (Blocks GET render) and 2a W2
(image read of a microVM commit). Squrell-App build PR: lane 1 1b frame (on
`origin/feat/artifacts-dashboard` `efdc6a9`) and lane 2 2a W3 (side panel, `PageView`; not built)
merged into Squrell-App `feat/page-apps` (today equal to `main`).  
**Spec:** `spec/features/page-apps/1-page-apps.md` (approved 2026-12-08 09:50Z; AP-R1 to AP-R51).  
**Plan:** not approved (breakdown below).  
**Waits on this phase:** lane 6 (6b, 6c) adds columns and kinds to `page_app_calls`: the table lands
in **W1**. Lane 5c extends the call path (data folder, checkpoint, `durable`): the **call path lands
in W3**; lane 5's idle and commit work should start from W4. Lane 2's deferred PG-R47 is delivered by
AP-R35 in W6.  
**Exit:** every wave merged with CI green; the 20 scenarios below `active` and green (14 VAM process
in the wave PRs' `CI:` runs, 2 VAM firecracker in the advisory lane, 4 Squrell-App titles strict-green
in `E2E_SPECS`); every AP-R `Status: met`.

**Code map** (VAM `5453e06`, Squrell-App `origin/feat/artifacts-dashboard` `efdc6a9` and `main` `d61e7f6`)

VAM, publish and store:
- `page_publish`: guest tool spec `vam-runtime/src/skills.rs:571` (`kind` enum `card document deck`
  at `:576`; adding `app` is a guest change, `lane=yes`). Host: `orchestrator/src/page_publish.rs:108`
  `parse_args`, kind gate `:137` (`kind_not_supported` for anything but document/deck), `:192`
  `CommitFiles` (a `FileSource` over the newest complete turn commit), `:284` `store_page` (page
  manifest `page-<hash>`), `:387` `run`, `:627` `read_version` (expects `index.html` and
  `clean.json`: an app version without them would make the GET fail). Dispatch `host_tools.rs:885`.
- Blocks checker: `vam-spec/src/blocks/mod.rs:92` `check(program, manifest, snapshot, opts)`,
  `Checked.actions` `:81`; action names against `actions`/`effects` already checked
  (`blocks/check.rs:1989-2039`, `Code::UnknownAction`), and an app with no schema and no snapshot is
  refused (`mod.rs:186`). Feature `blocks` already on in `vam-orchestrator/Cargo.toml:57`.
- Tables: `pages.rs:16` `KINDS` (has `app`), `:21` `pages` (no `template_scope`), `:44`
  `page_versions` (`run_id`, `call_id` NOT NULL). `sessions` `session.rs:1024` (no `origin`). Column
  add helper `spaces.rs:355` `add_column_if_missing`. Schema init list `workflow.rs:679-705`.
- Page routes `api/pages.rs:24` (scope `runs:write`), `:26` routes, `:48` `page_json` (add
  `templateScope`), `:153` `get_page`. App key default deny `api/auth.rs:156` (new routes are 403 to an
  App key with no row). OpenAPI `docs/api/openapi.yaml:544-660` (pages); TS SDK regen
  (`sdk/typescript`, `npm run gen`); route sweep `tests/apps_api.rs:602`.

VAM, call path:
- Scope check `api/auth.rs:88` `PolicyEngine::authorize`; `require_idempotency_key` `:896`.
  Idempotent create precedent `spaces.rs:525` `create_space_once` (`space_create_keys`).
- Rate limit `api/rate_limit.rs:236` `PerUserLimiter` (burst equals per-minute; AP-R16 needs burst 10
  at 30 a minute, keyed by user and page).
- Agent runnable: `catalog_resolve.rs:43` `load_agent_for_run`, as `run_start.rs:277`
  `require_agent_admission` uses it; visibility `catalog.rs:954` `get_agent_visible`.
- Live session on a Space: `api/mod.rs:3901` `find_active_session_on_workspace`; `api/inbox.rs:102`
  `busy_run_on` (a live app session would read as a busy run with run id `unknown`: AP-R25 must end it
  before `inbox::admit` at `run_start.rs:505`).
- Session start: `run_start.rs:901` `create_session_with_owner` (`session.rs:170`), image and VM size
  `run_start.rs:913-932`; boot `api/mod.rs:3098` `manager.create_session` (`manager.rs:810`), golden or
  cold `manager.rs:1518-1565`. Node cap `golden_queue.rs:32` `SESSION_CAP = 64`; the live count query
  `bin/vamd.rs:810-822` (run start does not enforce 64 today; app sessions must).
- Egress: `brokers.rs:608` `spawn_session_brokers`; owner's secret bindings and allowed domains
  `:1068-1084`; `SessionEgressAuthorizer::build` `:1372`. An app session gets none (AP-R49).
- vsock: `proto/vam/v1/vsock_rpc.proto:152` `ExecuteTool` rpc, `:168` its request; host dial pattern
  `driver.rs:109` (`host_dial(.., 52)`, one frame out, one back). Guest: listener
  `vam-runtime/src/bin/vam-runtime.rs:281`, a task per connection `:374` (a call can reach a busy run's
  guest), dispatcher `:472`, `ExecuteTool` arm `:509`.
- Guest exec: `vam-runtime/src/exec.rs:412` `execute_tool_subprocess_with_token`; `env_clear` `:582`,
  proxy env `:598-623`, `VAM_SECRET_*`/placeholder copy `:629-634`, default limits `:521-530`, rlimits,
  Landlock and uid 1000 in `pre_exec` `:674-760`, group kill `:58`. `landlock.rs:164`
  `apply_landlock_sandbox` (filesystem only; ABI probe `:71`). Builtin `read_file`
  `primitives.rs:286`. The guest image has `python3` (`scripts/build-rootfs.sh:365`).
- Session end and commit: `session_end.rs:370` `Disposition` (`Live` commits the tree);
  `manager.rs:872` `prepare_session_end`, `:837` `terminate_session`; run end precedent
  `api/mod.rs:3274-3445`.
- Sweeps: `ttl.rs:37` `idle_sessions` (24 h, matches any session with no live run), driven every 60 s
  at `bin/vamd.rs:1030`; env names `daemon.rs:220`. Startup `reconcile.rs:107`
  `run_startup_reconciliation` (called `bin/vamd.rs:634`).
- Receipt: page lines precedent `receipt.rs:533` and `:1120`.

VAM, render and templates:
- HEAD read: `vam-storage/src/workspace_read.rs:136` `read_workspace_file_from_head`; image commits
  store a token (`turn_commit.rs:213`), read by lane 2 2a W2's image path (not built). No host-to-guest
  file read exists today (vsock methods: Ping, ExecuteTool, ExecuteTask, CancelTask, Shutdown,
  ResumeFromSnapshot): see gap G5.
- Space create: `spaces.rs:525` `create_space_once` (writes `created_via = 'api'`); route
  `api/spaces.rs:164` (scope `sessions:write`). First commit with no session:
  `vam-storage/src/manifest.rs:320` `commit_manifest`.
- Retention: `app_retention.rs:324` `erase_space_rows` (add `page_app_calls` rows of the Space).

Squrell-App:
- Frame (on `origin/feat/artifacts-dashboard`): `src/pageframe/PageFrame.tsx:61` `onAction` prop
  (answers `result {clickId, ok, message}`), `:216` handler, `:20` `reload()` with `restore`.
  Runtime `src/pageframe/spec/runtime.js:245` `startAction` (disables controls, keeps a snapshot),
  `:272` `finishAction` (restores controls on `ok: false`), `:81` `ACTION_TIMEOUT = 30000`. The
  runtime is lane 1's file (digest-checked); this lane does not change it (gap G6).
- Viewer: lane 2 2a W3 (`PageSidePanel`, `PageView`, `src/services/pages.ts`) not built yet; app pages
  open there.
- Routes `src/routes/AppRoutes.tsx:165` (thread), `:176` `/apps`. Idempotency key helper
  `src/hooks/useSubmitKey.ts`. e2e pattern `e2e/page-frame.spec.ts` (strict env flag);
  `E2E_SPECS` in `.github/workflows/pr-tests.yml:26`. Private repo: every PR run is billed.

**Scenario delta** (from the spec's "Scenarios to add"; none existing is changed or retired)

Shared world: one agent piece `agent-that-builds-apps` (`builtin:read_file`, `write_file`,
`page_publish` allow; default deny), one fixture app folder `e2e/world/fixtures/apps/counter/`
(`page.json`, `page.blocks`, `handler.py`, `snapshot.json`; actions `add {by: integer}`, `fail`,
`crash`, `sleep`, `slow`, `probe`), plus existing `org-member`/`org-admin` pieces and a guarded-tool
agent to hold a run live on an approval. 14 process scenarios share this world, so the spec's 20 cost
little more than 8. Each process scenario's W0 red step is the first step that needs kind `app` (today
`kind_not_supported`) or the call route (404), class `product`; later waves may move `expectFail.step`
forward, never a `then`.

| # | Scenario | Repo, kind | AP ids | Green in | Red for the right reason (W0) |
|---|---|---|---|---|---|
| 1 | `an-owner-presses-an-app-button-and-the-data-changes` | VAM process | R8, R10, R22, R27, R30, R50 | W3 | publish kind `app` answers `kind_not_supported` |
| 2 | `an-app-manifest-that-breaks-the-rules-is-not-published` | VAM process | R1, R2, R4 | W1 | same; the step expects `manifest_invalid` with a pointer |
| 3 | `an-app-call-with-bad-input-is-refused-and-recorded` | VAM process | R9, R11, R14, R20 | W3 | publish refused; after W1, `POST .../calls` is 404 (no route) |
| 4 | `an-app-call-by-someone-other-than-the-owner-is-refused` | VAM process | R12 | W3 | same |
| 5 | `an-app-call-repeated-with-the-same-key-returns-the-stored-reply` | VAM process | R18, R19 | W3 | same |
| 6 | `app-calls-over-the-queue-are-refused-as-busy` | VAM process | R17 | W4 | same; needs the `flood` POST extension (W0) |
| 7 | `an-app-handler-that-fails-returns-its-error-and-no-state` | VAM process | R31, R32 | W3 | same |
| 8 | `an-app-handler-that-runs-too-long-is-stopped` | VAM process | R33 | W3 | same |
| 9 | `an-app-call-during-a-live-run-uses-that-runs-machine` | VAM process | R24 | W4 | same (run parked on an approval holds the session) |
| 10 | `a-run-start-ends-the-idle-app-machine-first` | VAM process | R25 | W4 | same; after W3, the chat is refused as busy |
| 11 | `an-idle-app-machine-ends-and-the-workspace-is-committed` | VAM process, `nodeEnv: VAMD_APP_IDLE_SECS: 5` | R26 | W4 | same |
| 12 | `an-app-page-opens-with-its-newest-data-and-no-machine` | VAM process | R35 | W6 | same; after W1, GET has no `html` |
| 13 | `an-owner-marks-an-app-as-an-org-template-and-a-member-copies-it` | VAM process | R6, R39, R42, R43 | W5 | same; after W1, `PUT .../template` is 404 |
| 14 | `a-member-who-may-not-run-the-agent-cannot-copy-the-template` | VAM process | R44 | W5 | same |
| 15 | `an-app-handler-cannot-reach-the-network-or-secrets` | VAM firecracker | R28, R49 | W3 | same (advisory lane) |
| 16 | `an-app-call-in-a-live-run-cannot-dial-the-guest-proxy` | VAM firecracker | R29 | W4 | same |
| 17 | `an-app-button-shows-a-tick-and-the-new-data` | Squrell-App Playwright, mocked | R36 | SA | strict: no app action wiring, the click gets "Actions are not available here" |
| 18 | `an-app-error-rolls-back-the-tick-and-shows-under-the-frame` | Squrell-App, mocked | R37, R38 | SA | strict: no error line under the frame |
| 19 | `a-member-uses-a-template-and-asks-for-a-change` | Squrell-App, mocked | R45, R51 | SA | strict: no templates list |
| 20 | `an-owner-sees-the-files-a-template-will-share` | Squrell-App, mocked | R40 | SA | strict: no "Share as template" action |

Sketches (the W0 agent writes the YAML and Playwright; a build wave may not edit a `then`):

- **1 data changes.** Chat step 1 writes the counter folder, step 2 publishes `apps/counter/page.json`
  kind `app`. `POST /v1/pages/{id}/calls {action: add, input: {by: "2"}}` with a key: 200,
  `status: ok`, `coldStart: true`, `state.count: 2`, `result.message` present, `durationMs` present.
  A second call with a new key: `coldStart: false`, `state.count: 4`.
- **2 manifest.** Publishes of folders whose `page.json` has `v: 2`, an action name `Add!`, and a
  Button naming `remove` not in `actions`: each result has `manifest_invalid` (pointer `/v`, pointer
  `/actions/Add!`, the name `remove`); `GET /v1/pages?kind=app` is empty.
- **3 bad input.** No key: 400 `idempotency_key_missing`. `by: "x"`, missing `by`, unknown field:
  400 `input_invalid` with `field`. Action `nope`: 404 `action_not_found`. Unknown page: 404
  `page_not_found`. A document page id: 404 `not_an_app`. A repeat of the `input_invalid` call with its
  key returns the same answer (the record exists; gap G1).
- **4 not owner.** As `org-member` and as `org-admin`: 403 `owner_only`; as owner: 200.
- **5 same key.** Same key and input twice: same `callId`, `state.count` unchanged on the second;
  same key, other input: 409 `idempotency_conflict`; a `fail` call repeated returns the same 422.
- **6 busy.** `slow` (handler sleeps 4 s): 6 parallel POSTs with distinct keys: 5 answer 200 in turn,
  1 answers 429 `app_busy` with `Retry-After`.
- **7 fails.** `fail`: 422 `app_error`, `appCode`, `appMessage`, no `state`; `crash` (exit 3 with
  stderr): 422 `handler_exit`; junk stdout: 422 `handler_bad_output`; then `add` shows the count did not
  move.
- **8 too long.** `sleep` with `timeoutSecs: 2`: 504 `handler_timeout`; the next `add` answers 200.
- **9 live run.** The guarded agent's run waits on an approval; a call answers 200 with
  `coldStart: false`; approve; the run's receipt lists "app call by owner, reported by the guest".
- **10 run start.** A call (count 2); then a chat that reads `apps/counter/snapshot.json`: the run
  starts (not busy) and the thread contains `"count": 2`.
- **11 idle.** A call (count 2); wait up to 30 s; the next call has `coldStart: true` and `count: 4`.
- **12 open.** After a call, `GET /v1/pages/{id}` with no live session: `version.html` contains the
  new count; a fresh app with no snapshot shows its empty-state text.
- **13 template.** Owner `PUT .../template {scope: org}`: page has `templateScope: org`; member
  `GET /v1/page-templates` lists it with `ownerName`, `agentUrn`; member copy with a key returns
  `{spaceId, pageId}`; the copy's first call answers `count` from zero (no snapshot copied); the copy's
  GET lists no `data/` file.
- **14 may not run.** The template's agent is not visible to the member: copy is 404
  `agent_not_runnable`; the member's `GET /v1/spaces` lists no new Space.
- **15 network and secrets.** `probe` reports its env names, whether `HTTP_PROXY`/`VAM_SECRET_*`
  exist, and a TCP connect result to an outside address: no proxy names, no secret names, connect
  refused.
- **16 guest proxy.** During a live run, `probe` dials the guest proxy address: connect denied.
- **17 to 20** (mocked vamd): a press posts the call with a fresh key, the frame gets `result ok`
  with `result.message`, the page is read again and rebuilt with `restore`; on a mocked 422 the
  pressed control returns to its old value and code and message show as text under the frame with
  "Details" holding `stderrTail`; "Use this copy" copies and opens the new app empty; "Change this"
  opens the new Space's thread with the message pre-filled; "Share as template" shows the file list
  before the PUT is sent.

**Benchmark delta:** none (no `design/benchmark.md` line measures pages).

**Items**

- [ ] **AP-4.0** (W0, VAM; no requirement) The 16 VAM scenarios above as `pending` with
  `expectFail`, world piece `agent-that-builds-apps`, fixtures under `e2e/world/fixtures/apps/`
  (python3 handler), and one runner change in `crates/vam-e2e`: `flood` takes `method`, `body` and a
  fresh `Idempotency-Key` per request, and its expect counts answers by status and `errorCode`.
  Check: `cargo run -p vam-e2e -- check`; `scripts/e2e/run.sh --scenarios <the 14 process>`, each red
  at its step, class `product`.
- [ ] **AP-4.0b** (W0, Squrell-App, draft PR that stays open for SA; no requirement)
  `e2e/page-apps.spec.ts` with the 4 titles, `pending()` unless `PAGE_APPS_STRICT=1`;
  `e2e/fixtures/pageAppsMock.ts` (page GET for an app, call route answers, templates, copy); added to
  `E2E_SPECS`. Check: `yarn tsc --noEmit`; strict run fails all 4 at the step in the table.
- [x] **AP-4.1** (W1; AP-R7, R46, R47) Schema at start: `page_app_calls` (design section 3 columns
  plus `kind` with `app_call`; `page_id`, `session_id`, `version` nullable for other kinds;
  UNIQUE `(page_id, user_id, idempotency_key)`), `sessions.origin` (NOT NULL DEFAULT `'run'`, CHECK),
  `pages.template_scope` (NULL or `'org'`). Tests: the three migrations, run twice.
- [x] **AP-4.2** (W1; AP-R1, R2, R3, R4, R5, R6) `page_publish` kind `app` (guest enum gets `app`):
  read `page.json` from the newest commit, check every design section 3 rule with a JSON pointer
  (`manifest_invalid`); non-empty `effects` `effects_not_supported`; `blocks::check` with kind App,
  the manifest and the snapshot (unknown action names and no schema or snapshot are refused); pin the
  app folder's files minus `dataFolder` and `snapshot` in the page manifest; GET on an app version
  answers page and version without `html` until W6 (question 4). Tests: each manifest rule, effects,
  the pinned file list.
- [x] **AP-4.3** (W2; AP-R28, R29, R30) Guest `RunAppHandler` (proto messages, design 4.2): dispatcher
  arm beside `ExecuteTool`; a subprocess variant of `exec.rs` that takes argv and cwd from the request,
  sets no proxy and no `VAM_SECRET_*` or placeholder variables, keeps uid 1000, rlimits, Landlock and
  group kill, caps stdout at `max_output_bytes`, keeps the last 4 KiB of stderr; a Landlock network
  rule (ABI 4) denying TCP connect, and a typed "unsupported" answer when the kernel lacks it; on exit 0
  with `ok: true` and a `state` object, write `snapshot_path` by temp file and rename. Tests: env has
  no proxy or secret names, connect denied, timeout kills the group, snapshot written only on ok.
- [x] **AP-4.4** (W3; AP-R8, R9, R10, R11, R12, R13, R14, R18, R19, R20, R48) `api/page_calls.rs`
  `POST /v1/pages/{pageId}/calls` (scope `sessions:write`): key required; page, kind and action checks
  against the pinned manifest; owner only (an org admin too is refused); agent still runnable; string
  to number, integer, boolean conversion then the input check; one row per call that reaches the gate
  (input hash and size, never the input); same key and hash replays the stored answer (waits while
  `running`), other hash 409. OpenAPI path and schemas, SDK regen, route sweep.
- [x] **AP-4.5** (W3; AP-R22, R23, R49, R50, R27, R31, R32, R33) App sessions and forwarding: no live
  session starts one (`origin = 'app'`, the agent's image and VM size, golden snapshot when present)
  under the node cap of 64 (`node_full`, `Retry-After: 10`; boot failure `machine_unavailable`, session
  failed); no egress grant and no secret bindings for an app session; `coldStart` marked; send
  `RunAppHandler` with argv from the pinned manifest, cwd the app folder, stdin per design 4.5, the
  timeout and output cap; map answers to 200, 422 `app_error`/`handler_exit`/`handler_bad_output`,
  504 `handler_timeout`; a guest without the network rule answers `machine_unavailable`.
- [x] **AP-4.6** (W4; AP-R15, R16, R17, R21) Caps 413 (input 64 KiB, stdout 256 KiB); 30 calls a
  minute per user per page, burst 10, 429 `rate_limited`; one running call per Space, 4 waiting in
  order up to 15 s each, the next 429 `app_busy`, both with `Retry-After`; row retention (24 h
  `response_json`, 7 days `stderr_tail`) in the 60 s sweeper.
- [x] **AP-4.7** (W4; AP-R24, R25, R26, R34) A live run's session takes the call and the run's
  receipt lists it; a run start in a Space with a live app session waits for the current call, commits
  and ends the app session, then boots as today; the app idle sweep ends only `origin = 'app'`
  sessions with no run after `VAMD_APP_IDLE_SECS` and commits first; `running` rows from before
  start, or whose guest died, become `failed`.
- [x] **AP-4.8** (W5; AP-R39, R41, R42, R43, R44) `PUT`/`DELETE /v1/pages/{pageId}/template`,
  `GET /v1/page-templates` (paged), `POST /v1/page-templates/{pageId}/copy` (key; new Space with the
  template's `agentUrn`, `created_via = 'api'`; the pinned version's app files as the first commit,
  no data folder files, no snapshot; publish the copy; 404 `agent_not_runnable` makes nothing);
  `templateScope` on the page JSON; template rows erased with the Space. OpenAPI, SDK, route sweep.
- [x] **AP-4.9** (W6; AP-R35, closes lane 2 PG-R47) On `GET /v1/pages/{id}` for an app: read the
  snapshot from the workspace HEAD (no VM; through 2a W2's image read on microVM), or from the live
  session (gap G5), or none for the empty state; render with `blocks::render` from the version's
  pinned `page.blocks` and files. Tests: HEAD read, live read, empty state.
  Done: `page_publish::read_app_rendered` (pinned `page.blocks` and `page.json`, `blocks::render`, org
  theme, lane 1's cleaner; same `html` + `clean` shape as a card, `version.files` kept); data is the
  snapshot at workspace HEAD, or the newest successful call's `state` while a session is live in the
  Space (HEAD when none is kept), else the empty state. Hook for lane 5: `AppData` and
  `head_snapshot` (a declared data folder moves the snapshot there).
  **Known gap (follow-up, approved):** a live agent run that edits the snapshot file shows older data
  until it commits.
- [ ] **AP-4.10** (SA; AP-R36, R37, R38, R40, R45, R51) Squrell-App: `src/services/pageApps.ts`
  (call with a fresh key, templates, copy); `PageView` passes `onAction` for kind `app`, answers
  `result` with `result.message` as text, re-reads the page GET and rebuilds with `restore`; error line
  under the frame (code, message, "Details" with `stderrTail`), plain text only; tick per gap G6;
  "Share as template" dialog with the file list before the PUT; templates list with "Use this copy";
  "Change this" on a copy. Unit tests for the service and the error line.

**Coverage:** W1 R1 to R7, R46, R47 (9); W2 R28 to R30 (3); W3 R8 to R14, R18 to R20, R22, R23, R27,
R31 to R33, R48 to R50 (19); W4 R15 to R17, R21, R24 to R26, R34 (8); W5 R39, R41 to R44 (5); W6 R35
(1); SA R36 to R38, R40, R45, R51 (6). All 51 ids placed once.

**Waves**

One wave at a time. VAM PRs run the fast tier plus their `CI:` line (free). Squrell-App: one PR (the
W0 draft, marked ready for SA), one billed run, at most one re-run. Push once, fixes batched.

| Wave | Items | Turns green | Requirements | Repo | Model | Budget | Depends on | Local check | CI | Status | PR |
|---|---|---|---|---|---|---|---|---|---|---|---|
| 0 | AP-4.0, 4.0b | none (20 red, right reason) | none | VAM PR + Squrell-App draft | Sonnet 5.5 low (scenarios, fixtures, one small runner step) | ~200K tokens, 90 min | approval | `cargo run -p vam-e2e -- check`; `scripts/e2e/run.sh --scenarios <14>`; App `yarn tsc --noEmit` | VAM `CI: scenarios=<the 14 process> lane=yes` (pending; `lane=yes` lists the 2 firecracker); App draft, no run | [ ] | |
| 1 | AP-4.1, 4.2 | 2 | R1 to R7, R46, R47 | VAM | Sonnet 5.5 medium (three schema changes, publish path, guest enum) | ~400K, 180 min | 0 | `scripts/ci/local.sh --fast --base origin/feat/page-apps`; `--scenarios an-app-manifest-that-breaks-the-rules-is-not-published` | `CI: scenarios=an-app-manifest-that-breaks-the-rules-is-not-published lane=yes` | [x] | local branch w3-local (W1 commit) |
| 2 | AP-4.3 | unit only | R28, R29, R30 | VAM | Sonnet 5.5 high (guest exec, env scrub, Landlock network rule) | ~300K, 150 min | 0 | `scripts/ci/local.sh --fast --base origin/feat/page-apps` | `CI: tests=workspace lane=yes` (proto change forces workspace) | [x] | local branch w2-local; unit tests only (R28-R30 stay pending: their Proves are W3 scenarios) |
| 3 | AP-4.4, 4.5 | 1, 3, 4, 5, 7, 8, 15 | R8 to R14, R18 to R20, R22, R23, R27, R31 to R33, R48 to R50 | VAM | Sonnet 5.5 high (owner and scope checks, idempotent replay under concurrency, session boot with no egress) | ~650K, 300 min | 1, 2 | `local.sh --fast`; `--scenarios` the 6 process ones | `CI: scenarios=an-owner-presses-an-app-button-and-the-data-changes,an-app-call-with-bad-input-is-refused-and-recorded,an-app-call-by-someone-other-than-the-owner-is-refused,an-app-call-repeated-with-the-same-key-returns-the-stored-reply,an-app-handler-that-fails-returns-its-error-and-no-state,an-app-handler-that-runs-too-long-is-stopped lane=yes` | [x] | local branch w3-local; 6 process scenarios green locally (run through `vam-e2e` directly: `run.sh` stops at its bun guard); firecracker scenario 15 active, first run in CI's microVM lane |
| 4 | AP-4.6, 4.7 | 6, 9, 10, 11, 16 | R15 to R17, R21, R24 to R26, R34 | VAM | Sonnet 5.5 high (per-Space queue, run start and idle end racing a call) | ~450K, 210 min | 3 | `local.sh --fast`; `--scenarios` the 4 process ones plus 1 | `CI: scenarios=app-calls-over-the-queue-are-refused-as-busy,an-app-call-during-a-live-run-uses-that-runs-machine,a-run-start-ends-the-idle-app-machine-first,an-idle-app-machine-ends-and-the-workspace-is-committed,an-owner-presses-an-app-button-and-the-data-changes lane=yes` | [x] | local branch w4-local; scenarios 6, 9, 10, 11 green locally (1, 2, 3, 4, 5, 7, 8 re-run green); 16 active for the microVM lane |
| 5 | AP-4.8 | 13, 14 | R39, R41 to R44 | VAM | Sonnet 5.5 medium (four routes, host-side first commit, OpenAPI and SDK) | ~300K, 150 min | 1 (3 for the copy's first call in scenario 13) | `local.sh --fast`; `--scenarios` 13, 14 | `CI: scenarios=an-owner-marks-an-app-as-an-org-template-and-a-member-copies-it,a-member-who-may-not-run-the-agent-cannot-copy-the-template` | [x] | local branch w5-local; scenarios 13, 14 green locally with all 56 app-tagged scenarios (run through `vam-e2e` directly); 14 needed `spaces: { absent: true }` (the list omits an empty `spaces`); copy writes HEAD and publishes with no re-check, no run, no chat card |
| 6 | AP-4.9 | 12 | R35 | VAM | Sonnet 5.5 medium (render wiring, HEAD and live read) | ~250K, 120 min | 3; **1c W3 render, 2a W4 and 2a W2 merged into this lane** | `local.sh --fast`; `--scenarios` 12, 1 | `CI: scenarios=an-app-page-opens-with-its-newest-data-and-no-machine,an-owner-presses-an-app-button-and-the-data-changes tests=workspace lane=yes` (`lane=yes` only if G5 adds a guest method) | [x] | local; 56 apps scenarios green |
| SA | AP-4.10 | 17 to 20 | R36 to R38, R40, R45, R51 | Squrell-App (the W0 PR, marked ready) | Sonnet 5.5 medium (frame wiring, two dialogs, list, service) | ~350K, 180 min | W0b; VAM 3 and 5 (route shapes); **Squrell-App 2a W3 and 1b merged into `feat/page-apps`** | `yarn tsc --noEmit`; `yarn test`; strict `npx playwright test --project='Desktop Web' e2e/page-apps.spec.ts`; non-strict `E2E_SPECS` | `CI: e2e=an-app-button-shows-a-tick-and-the-new-data,an-app-error-rolls-back-the-tick-and-shows-under-the-frame,a-member-uses-a-template-and-asks-for-a-change,an-owner-sees-the-files-a-template-will-share unit=src/services/pageApps.test.ts` | [ ] | |

**Order and cost.** W0 → W1 → W2 → W3 (**call path lands**) → W4 → W5 → W6 (last: waits on 1c W3
and 2a W4). W2 needs only W0 and could swap with W1. SA runs once its Squrell-App dependencies are in
(any time after VAM W5). Seven VAM PRs (free Actions), one Squrell-App PR (one billed run). About
2.9M tokens in all. Lane 6 can add columns after W1; lane 5c can build on W3.

Decide lines (playbook §11):
- W1: `Decide: NOW — proof 2 (lane 6 needs the table), cost 1`.
- W2, W3: `Decide: NOW — proof 3 (no app works without the call path; lane 5c waits), cost 2`.
- W4: `Decide: NOW — proof 2 (busy, run start and idle are safety rules), cost 1`.
- W5: `Decide: NOW — proof 2, cost 1`. W6: `Decide: NOW — proof 3 (no page shows new data), cost 1; trigger: 1c W3 and 2a W4 merged`.

**Open questions** (each with a default)

1. **Item prefix.** `PA-` is already used by the primary-agent workstream (`PA-3.7`, `PA-R215` in
   code). Default: `AP-4.n`, matching the spec code `AP`.
2. **20 scenarios against the playbook's 3 to 8.** Default: keep the spec's 20; 14 process scenarios
   share one agent and one fixture app, and the 4 UI titles are one spec file.
3. **Busy scenario needs parallel POSTs.** Default: W0 extends the runner's `flood` step (method,
   body, fresh key per request); no other runner change.
4. **GET on an app version before W6.** Default: 200 with `page` and `version {version, createdAt}`
   and no `html` (interim on the lane branch only; released together with W6).
5. **Idle sweep timing.** Default: the app sweep runs on its own 10 s tick so scenario 11 finishes in
   about 30 s with `VAMD_APP_IDLE_SECS=5`.
6. **Templates list and "Change this" in Squrell-App.** Default: an "Org templates" section on
   `/apps`; "Use this copy" opens the new app in the lane 2 page view; "Change this" opens the new
   Space's default thread with "Change this app: " in the composer.
7. **Copy has no run.** Default: the copy's `page_versions` row has `run_id` empty and `call_id`
   `copy:<key>`; no `outbox.card`.
8. **Template route scopes** (spec names none). Default: `runs:write` for PUT, DELETE and the list
   (as lane 2's page routes); `sessions:write` for copy (as `POST /v1/spaces`).

**Spec gaps found** (proposals only; nothing added to the build until approved)

- **G1 (class A)** AP-R20: no route reads call rows, so "recorded" is not visible through the API.
  Default: scenario 3 proves it by replaying the refused call with its key (AP-R18); unit tests check
  the row.
- **G2 (class A)** AP-R18/R20: whether a gate refusal is replayed, and what row a call with no key gets.
  Default: gate refusals store their answer and replay; a call with no key gets a row with a NULL key
  (no replay).
- **G3 (class B)** AP-R38 needs `stderr_tail` in the app, but no answer carries it. Default: the 422
  `handler_exit`/`handler_bad_output` body adds `stderrTail` (the caller is always the owner).
- **G4 (class B)** AP-R40 needs the list of shared files, but the page GET lists only assets. Default:
  an app version's GET adds `version.files: [{path, bytes}]`.
- **G5 (class A, may be B)** AP-R35 reads the snapshot "through the guest `read_file` builtin" when a
  session is live, but vamd has no way to call a guest builtin. Default: a small read-only vsock method
  on port 52 that runs the builtin's code (`primitives.rs:286`), capped at 1 MiB, workspace only. Class
  B if the owner counts a new vsock method as a new interface.
- **G6 (class A)** AP-R37 "tick": lane 1's runtime already keeps the pressed control's new state and
  restores it on `ok: false` (`runtime.js:272`), with no separate tick mark. Default: that is the tick;
  no runtime change. Also, the runtime gives up after 30 s while a queued, cold call can take longer;
  the late result is dropped and the AP-R36 re-read shows the true data. A visible tick mark would be a
  lane 1 (PP) change.
- **G7 (class A)** `page_publish` `path` for kind `app`. Default: it names the app folder's
  `page.json`; the app folder is its directory; lane 2's version caps (40 files, 20 MiB) count every
  pinned file.
- **G8 (class A, note)** AP-R12 and AP-R39 answer 403 `owner_only` to a member, while lane 2 answers
  404 for another member's page (PG-R27). Default: follow the AP spec as written.
- **Risk, not a gap:** AP-R29 refuses calls on a kernel without Landlock ABI 4. Process scenarios run
  the handler on the CI host kernel (ubuntu-latest is 6.8 or later, so fine); a Lima or older dev kernel
  would answer `machine_unavailable`.

**Phase close:** all waves merged; the 20 scenarios `active` and green; AP-R lines `met` with PR
links; G-rows recorded in the spec's changes table; lane 2 told PG-R47 is met; team checklist (publish
the counter app, press a button, see the count, idle end, share and copy as a member); release on the
owner's word, after lanes 1 and 2.

**Team checklist — Phase 4** (written at the close from the scenarios above)

## Explicitly later

- Long-running app servers; viewer and multi-user calls; a run adopting an app session; memory
  snapshot of an idle app session; marketplace kind `page`; template versions; batch calls.

## Progress log

| Date | Phase | What landed |
|---|---|---|
| 2026-12-08 | 4 | Tracker opened; phase 4 breakdown written (7 VAM waves, 1 Squrell-App PR) |
| 2026-12-08 | 4 | W3 call path: `POST /v1/pages/{id}/calls` (`api/page_calls.rs`, `app_call.rs`, `page_calls.rs`), app sessions with `origin = 'app'` and no egress grant; scenarios 1, 3, 4, 5, 7, 8 green (process), 15 active (microVM lane); AP-R8 to R14, R18 to R20, R22, R23, R27, R30 to R33, R48, R50 met |
| 2026-12-09 | 4 | W4 per-Space queue (`app_queue.rs`: one running, 4 waiting, 15 s once next in line, `app_busy`), caps and rate limit in the gate (413 `input_too_large`, 30 a minute burst 10, `rate_limited`), call into a live run's session listed on its receipt (`receipt.appCalls`), run start ends and commits an app session first (`app_idle.rs`), idle sweep every 10 s (`VAMD_APP_IDLE_SECS`), retention sweep, `running` rows failed at start; scenarios 6, 9, 10, 11 green; AP-R15 to R17, R21, R24 to R26, R34 met |
| 2026-12-09 | 4 | W0 VAM #362; W1-W5 VAM #365 (call path, templates); W6 VAM #370 (render at open, PG-R47); Squrell-App #84 (buttons, errors, templates). AP-R28, R29, R49 wait on the microVM proof (image-backend publish in a live microVM session). |
| 2026-12-09 | 4 | Phase 4 VERIFIED (spec status verified). Follow-ups: microVM proof scenarios for AP-R28/R49 (lane 2 microVM publish); live agent run editing the snapshot file shows older data until it commits. Release after lane 3. |
